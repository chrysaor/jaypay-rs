mod support;

use axum::{
    Extension, Json, Router,
    http::{HeaderValue, StatusCode},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT},
    metrics::Metrics,
    server::at_most,
    service_identity::{DirectPeer, Guard, Settings, TOKEN_HEADER, Verifier, guard},
};
use remittance_service::{
    AMOUNT_MAX, NAME,
    adapter::banking::BankingService,
    application::Bank,
    domain::{BankAccount, BankAnswer},
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::{Value, json};
use std::{fs, sync::Arc, time::Duration};
use support::{Remittance, request_id, serve, to_bank, to_member, url};
use tokio::{sync::Barrier, time::timeout};
use uuid::Uuid;

const BANKING: &str = "banking-service";
const PROOF: &str = "/remittance/transfer-proof";

async fn identities<const N: usize>(
    audience: &'static str,
    callers: [&str; N],
) -> (Guard, [HeaderValue; N]) {
    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let document = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, document.as_ref(), &rng).unwrap();
    let point = pair.public_key().as_ref();
    let keys = json!({"keys": [{
        "kty":"EC", "crv":"P-256", "alg":"ES256", "use":"sig",
        "x": BASE64.encode(&point[1..33]), "y": BASE64.encode(&point[33..])
    }]});
    let listener = support::listener().await;
    let api = format!("http://{}", listener.local_addr().unwrap());
    let discovery = json!({"issuer":api});
    let router = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|| async move { Json(discovery) }),
        )
        .route("/openid/v1/jwks", get(|| async move { Json(keys) }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let verifier = Verifier::new(Settings {
        audience: audience.into(),
        namespace: "local".into(),
        gateway: "system:serviceaccount:local:gateway-".into(),
        api: api.parse().unwrap(),
        api_token: None,
        ca: None,
        keys_kept: Duration::from_secs(300),
        refetch_gap: Duration::ZERO,
    })
    .unwrap();
    let signed = callers.map(|caller| {
        let claims = json!({
            "iss":api, "aud":audience, "sub":format!("system:serviceaccount:local:{caller}"),
            "exp":time::OffsetDateTime::now_utc().unix_timestamp()+300
        });
        let message = format!(
            "{}.{}",
            BASE64.encode(json!({"alg":"ES256"}).to_string()),
            BASE64.encode(claims.to_string())
        );
        let signature = pair.sign(&rng, message.as_bytes()).unwrap();
        let mut value =
            HeaderValue::from_str(&format!("{message}.{}", BASE64.encode(signature.as_ref())))
                .unwrap();
        value.set_sensitive(true);
        value
    });
    (
        Guard::proven(audience, &Metrics::default(), verifier),
        signed,
    )
}

fn routes(service: &Remittance, enabled: bool) -> Router {
    let gate = remittance_service::staff_gate(
        service.approvals.clone(),
        support::owner_tiers(),
        service.others.parse().unwrap(),
        &Metrics::default(),
    )
    .unwrap();
    remittance_service::router(
        service.remittances.clone(),
        AMOUNT_MAX,
        service.approvals.clone(),
        gate,
        enabled,
        service.database.pool().clone(),
        remittance_service::ledger_pass(
            service.database.pool().clone(),
            service.others.parse().unwrap(),
            &Metrics::default(),
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn only_banking_can_read_a_committed_transfer_until_its_outcome_is_known() {
    let service = Remittance::start().await;
    let sender = service.jaypay.member_with_balance(10000);
    let account = request_id();
    let request = request_id();
    let body = to_bank(&request, &sender, "jay-bank", &account, "2500");
    service
        .jaypay
        .with(|ledger| ledger.failing_accounts.insert(account.clone()));
    assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);
    let id = service.stored_remittance_id(&request).await;
    let transfer = format!("remittance-{id}-transfer");
    assert_eq!(service.stored_status(&request).await, "TRANSFERRING");
    assert_eq!(service.jaypay.balance(&sender), 7500);
    assert!(service.jaypay.with(|ledger| {
        ledger
            .bank_transfer_debits
            .contains(&format!("remittance-{id}-decrease"))
    }));
    let (identity, [banking, payment, gateway]) =
        identities(NAME, [BANKING, "payment-service", "gateway-0"]).await;
    let address = serve(guard(routes(&service, true), identity.clone())).await;
    let ask = || {
        service
            .client()
            .post(format!("http://{address}{PROOF}"))
            .json(&json!({"remittanceId":id}))
    };
    let proof = || ask().header(TOKEN_HEADER, banking.clone()).send();
    let expected = json!({
        "remittanceId":id, "requestId":transfer,
        "destinationBank":"jay-bank", "destinationAccount":account, "amount":2500
    });
    for _ in 0..2 {
        let answer = proof().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.json::<Value>().await.unwrap(), expected);
    }
    assert_eq!(
        ask().send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    for denied in [
        ask().header(TOKEN_HEADER, payment),
        ask().header(TOKEN_HEADER, gateway),
        ask()
            .header(TOKEN_HEADER, banking.clone())
            .header(TOKEN_HEADER, banking.clone()),
    ] {
        assert_eq!(denied.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    }
    let disabled = serve(guard(routes(&service, false), identity)).await;
    assert_eq!(
        service
            .client()
            .post(format!("http://{disabled}{PROOF}"))
            .header(TOKEN_HEADER, banking.clone())
            .json(&json!({"remittanceId":id}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let declared = serve(guard(
        routes(&service, true),
        Guard::declared(NAME, &Metrics::default()),
    ))
    .await;
    assert_eq!(
        service
            .client()
            .post(format!("http://{declared}{PROOF}"))
            .header("x-jaypay-service", BANKING)
            .header("x-jaypay-service-proof", "PROVEN")
            .json(&json!({"remittanceId":id}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    for invalid in [
        json!({"remittanceId":"AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA"}),
        json!({"remittanceId":id.replace('-', "")}),
        json!({"remittanceId":id,"amount":1}),
        json!({"remittanceId":123}),
    ] {
        let reply = ask()
            .header(TOKEN_HEADER, banking.clone())
            .json(&invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(service.jaypay.asked_ids(&account), [transfer.as_str()]);
    service
        .jaypay
        .with(|ledger| ledger.failing_accounts.remove(&account));
    assert_eq!(service.remit(&body).await["remittanceStatus"], "COMPLETED");
    assert_eq!(
        service.jaypay.asked_ids(&account),
        [transfer.as_str(), transfer.as_str()]
    );
    assert_eq!(service.jaypay.inquired(&transfer), 1);
    assert_eq!(service.jaypay.transfers_to(&account).len(), 1);
    assert_eq!(service.jaypay.balance(&sender), 7500);
    assert_eq!(proof().await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_busy_remittance_service_withholds_the_proof_until_a_slot_is_free() {
    let service = Remittance::start().await;
    let sender = service.jaypay.member_with_balance(10000);
    let account = request_id();
    let request = request_id();
    service
        .jaypay
        .with(|ledger| ledger.failing_accounts.insert(account.clone()));
    let body = to_bank(&request, &sender, "jay-bank", &account, "2500");
    assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);
    let id = service.stored_remittance_id(&request).await;
    let (identity, [banking, gateway]) = identities(NAME, [BANKING, "gateway-0"]).await;
    let slot = Arc::new(Barrier::new(2));
    let occupied = slot.clone();
    let routes = routes(&service, true).route(
        "/busy",
        get(move || async move {
            occupied.wait().await;
            occupied.wait().await;
        }),
    );
    let address = serve(at_most(guard(routes, identity), 1, &Metrics::default())).await;
    let proof = || {
        service
            .client()
            .post(format!("http://{address}{PROOF}"))
            .header(TOKEN_HEADER, banking.clone())
            .json(&json!({"remittanceId":id}))
            .timeout(Duration::from_secs(5))
            .send()
    };
    let first = proof().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(first["requestId"], format!("remittance-{id}-transfer"));
    let busy = tokio::spawn(
        service
            .client()
            .get(format!("http://{address}/busy"))
            .header(TOKEN_HEADER, gateway)
            .send(),
    );
    timeout(Duration::from_secs(5), slot.wait()).await.unwrap();
    let refused = proof().await.unwrap();
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        refused.json::<Value>().await.unwrap()["error"],
        "SERVICE_BUSY"
    );
    slot.wait().await;
    assert_eq!(busy.await.unwrap().unwrap().status(), StatusCode::OK);
    let retry = proof().await.unwrap();
    assert_eq!(retry.status(), StatusCode::OK);
    assert_eq!(retry.json::<Value>().await.unwrap(), first);
    assert_eq!(service.stored_status(&request).await, "TRANSFERRING");
    assert_eq!(service.jaypay.balance(&sender), 7500);
    assert_eq!(service.jaypay.asked_ids(&account).len(), 1);
}

#[tokio::test]
async fn no_proof_for_missing_member_or_uncommitted_transfers() {
    let service = Remittance::start().await;
    let (identity, [banking]) = identities(NAME, [BANKING]).await;
    let address = serve(guard(routes(&service, true), identity)).await;
    let proof = |id: &str| {
        service
            .client()
            .post(format!("http://{address}{PROOF}"))
            .header(TOKEN_HEADER, banking.clone())
            .json(&json!({"remittanceId":id}))
            .send()
    };
    assert_eq!(
        proof(&Uuid::new_v4().to_string()).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let sender = service.jaypay.member_with_balance(10000);
    let receiver = service.jaypay.member_with_balance(0);
    let member = service
        .remit(&to_member(&request_id(), &sender, &receiver, "100"))
        .await;
    let member_id = member["remittanceId"].as_str().unwrap();
    let bank = service
        .remit(&to_bank(
            &request_id(),
            &sender,
            "jay-bank",
            &request_id(),
            "300",
        ))
        .await;
    let bank_id = bank["remittanceId"].as_str().unwrap();
    for (id, state) in [
        (member_id, "TRANSFERRING"),
        (bank_id, "REQUESTED"),
        (bank_id, "DEBITED"),
        (bank_id, "FAILED"),
        (bank_id, "REFUNDING"),
        (bank_id, "REFUNDED"),
        (bank_id, "REFUND_CLOSED"),
    ] {
        sqlx::query("UPDATE remittance SET remittance_status = $2 WHERE remittance_id = $1::uuid")
            .bind(id)
            .bind(state)
            .execute(service.database.pool())
            .await
            .unwrap();
        assert_eq!(proof(id).await.unwrap().status(), StatusCode::NOT_FOUND);
    }
    let mut tx = service.database.pool().begin().await.unwrap();
    sqlx::query(
        "UPDATE remittance SET remittance_status = 'TRANSFERRING' WHERE remittance_id = $1::uuid",
    )
    .bind(bank_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        proof(bank_id).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    tx.rollback().await.unwrap();
    for (state, bank, amount) in [
        ("TRANSFERRING", "", 300),
        ("TRANSFERRING", "jay-bank", AMOUNT_MAX + 1),
        ("UNKNOWN", "jay-bank", 300),
    ] {
        sqlx::query(
            "UPDATE remittance SET remittance_status = $2, to_bank_name = $3, amount = $4 WHERE remittance_id = $1::uuid",
        )
        .bind(bank_id)
        .bind(state)
        .bind(bank)
        .bind(amount)
        .execute(service.database.pool())
        .await
        .unwrap();
        let answer = proof(bank_id).await.unwrap();
        assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(answer.bytes().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn remittance_attaches_its_banking_token_to_the_transfer() {
    let (identity, [remittance]) = identities(BANKING, [NAME]).await;
    let routes = Router::new().route(
        "/banking/firmbanking/request",
        post(
            |Extension(peer): Extension<DirectPeer>, Json(body): Json<Value>| async move {
                assert!(peer.matches(BANKING, NAME));
                Json(json!({"requestId":body["requestId"],"transferStatus":"SUCCEEDED"}))
            },
        ),
    );
    let base = url(serve(guard(routes, identity)).await);
    let files = std::env::temp_dir().join(format!("remittance-{}", Uuid::new_v4()));
    fs::create_dir(&files).unwrap();
    let file = files.join(base.host_str().unwrap());
    fs::write(&file, remittance.as_bytes()).unwrap();
    let client = HttpClient::direct(NAME, Metrics::default(), REQUEST_TIMEOUT)
        .unwrap()
        .with_tokens(&files);
    let bank = BankingService::new(client, base);
    let account = BankAccount {
        bank_name: "jay-bank".into(),
        account_number: request_id(),
    };
    let outcome = bank
        .transfer(
            &format!("remittance-{}-transfer", Uuid::new_v4()),
            &account,
            100,
        )
        .await;
    fs::remove_file(file).unwrap();
    fs::remove_dir(files).unwrap();
    assert_eq!(outcome, BankAnswer::Applied);
}

#[tokio::test]
async fn a_redirect_cannot_forward_a_transfer_or_its_identity() {
    let service = Remittance::start().await;
    let sender = service.jaypay.member_with_balance(10000);
    let account = request_id();
    let request = request_id();
    service
        .jaypay
        .with(|ledger| ledger.redirect_next_transfer = true);
    let body = to_bank(&request, &sender, "jay-bank", &account, "2500");
    assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(service.stored_status(&request).await, "TRANSFERRING");
    assert_eq!(service.jaypay.asked_ids(&account).len(), 1);
}

#[test]
fn malformed_proof_switch_stops_startup() {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_remittance-service"))
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("REMITTANCE_TRANSFER_PROOFS", "yes")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let log = [result.stdout, result.stderr].concat();
    assert!(
        String::from_utf8_lossy(&log).contains("REMITTANCE_TRANSFER_PROOFS must be true or false")
    );
}
