use super::{
    BUDGET_LOCK, Bank, BankAnswer, Grant, Money, Outcome, PRICE, PretendBank, attempt, bound,
    confirmed_movement, control, enforcing, grant, identity, limits, mock_transfer, new_member,
    observe, offset_payout, overlap, prepared, prove_movement, record, register,
};
use crate::support::serve;
use axum::http::{HeaderMap, StatusCode};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, guard},
    staff::SERVICE_HEADER,
};
use money_service::adapter::web::movement_routes;
use serde_json::{Value, json};
use std::net::SocketAddr;

async fn send(money: &Money, address: SocketAddr, headers: &HeaderMap, body: &Value) -> StatusCode {
    money
        .client()
        .post(format!("http://{address}/ledger/payouts/movements"))
        .headers(headers.clone())
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
        .status()
}

async fn hold(money: &Money, address: SocketAddr, headers: &HeaderMap, body: &Value) -> StatusCode {
    let response = money
        .client()
        .post(format!("http://{address}/ledger/payouts/evidence-holds"))
        .headers(headers.clone())
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    if status == StatusCode::OK {
        assert!(response.bytes().await.unwrap().is_empty());
    }
    status
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_return_receipt_reverses_the_original_net_once_across_ledger_instances() {
    use money_service::payout_routes;

    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = format!("settlement-{}", payout.payment_id);
    let original = attempt(&payout, account, &key);
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let seen = control(&money).await;
    let request = prepared(&original);
    let reserve = || grant(db, seen, &payout, &request, &verifier, &headers);
    assert_eq!(reserve().await.unwrap(), Grant::GrantedNow);
    let metrics = Metrics::default();
    let direct = Guard::proven("money-service", &metrics, verifier.clone());
    let first = serve(guard(payout_routes(db.clone(), true), direct.clone())).await;
    let second = serve(guard(
        payout_routes(money.postgres.database().await, true),
        direct.clone(),
    ))
    .await;
    let disabled = serve(payout_routes(db.clone(), false)).await;
    let declared = serve(guard(
        payout_routes(db.clone(), true),
        Guard::declared("money-service", &metrics),
    ))
    .await;
    let body = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": account.to_string(), "attemptKey": key, "amount": original.amount,
        "currency": "KRW", "transactionNumber": "71", "returnNumber": "72",
        "outcome": "RETURNED"
    });
    let returned = async |address: SocketAddr, body: &Value| {
        let response = money
            .client()
            .post(format!("http://{address}/ledger/payouts/returns"))
            .headers(headers.clone())
            .json(body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        if status == StatusCode::OK {
            assert!(response.bytes().await.unwrap().is_empty());
        }
        status
    };
    assert_eq!(returned(disabled, &body).await, StatusCode::NOT_FOUND);
    assert_eq!(returned(declared, &body).await, StatusCode::FORBIDDEN);
    assert_eq!(returned(first, &body).await, StatusCode::CONFLICT);
    let mut landed = body.clone();
    landed.as_object_mut().unwrap().remove("returnNumber");
    landed["outcome"] = json!("LANDED");
    assert_eq!(send(&money, first, &headers, &landed).await, StatusCode::OK);
    for (field, value) in [
        ("returnNumber", json!("71")),
        ("returnNumber", json!("072")),
        ("returnNumber", json!(72)),
        ("transactionNumber", json!("0")),
        ("outcome", json!("LANDED")),
        ("extra", json!(true)),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            returned(first, &wrong).await,
            StatusCode::BAD_REQUEST,
            "{field}"
        );
    }
    for (field, value) in [
        ("transactionNumber", json!("73")),
        ("paymentId", json!(new_member())),
        ("merchantId", json!(new_member())),
        ("accountId", json!((account + 1).to_string())),
        ("attemptKey", json!(new_member())),
        ("amount", json!(original.amount - 1)),
        ("amount", json!(payout.owed)),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            returned(first, &wrong).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    let count =
        || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_return").fetch_one(db.pool());
    assert_eq!(count().await.unwrap(), 0);
    let (one, two) = overlap(
        &money,
        (
            "LOCK TABLE payout_return IN SHARE MODE",
            "INSERT INTO payout_return",
        ),
        BUDGET_LOCK,
        returned(first, &body),
        returned(second, &body),
    )
    .await;
    assert_eq!((one, two), (StatusCode::OK, StatusCode::OK));
    let restarted = serve(guard(
        payout_routes(money.postgres.database().await, true),
        direct,
    ))
    .await;
    assert_eq!(returned(restarted, &body).await, StatusCode::OK);
    for (field, value) in [
        ("returnNumber", json!("73")),
        ("transactionNumber", json!("73")),
        ("amount", json!(original.amount - 1)),
        ("accountId", json!((account + 1).to_string())),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            returned(restarted, &wrong).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    assert_eq!(count().await.unwrap(), 1);
    let lines: Vec<(String, i64)> = sqlx::query_as(
        "SELECT account_type, amount FROM ledger_line WHERE entry_key = $1 ORDER BY account_type",
    )
    .bind(format!("returned:{}", payout.entry_key))
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        lines,
        [
            ("BANK".into(), original.amount),
            ("BANK_TRANSFER_CLEARING".into(), -original.amount)
        ]
    );
    assert_eq!(reserve().await.unwrap(), Grant::InquireOnly);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_proven_bank_can_hold_an_exact_reservation_before_a_receipt() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let db = &money.database;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let (verifier, mut headers) = identity().await;
    headers.insert(SERVICE_HEADER, "banking-service".parse().unwrap());
    let metrics = Metrics::default();
    let direct = Guard::proven("money-service", &metrics, verifier.clone());
    let first = serve(guard(movement_routes(db.clone()), direct.clone())).await;
    let peer = money.postgres.database().await;
    let second = serve(guard(movement_routes(peer.clone()), direct)).await;
    let body = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": account.to_string(), "attemptKey": key, "amount": original.amount,
        "currency": original.currency
    });
    assert_eq!(
        hold(&money, first, &headers, &body).await,
        StatusCode::CONFLICT
    );
    let seen = control(&money).await;
    let request = prepared(&original);
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let declared = serve(guard(
        movement_routes(db.clone()),
        Guard::declared("money-service", &metrics),
    ))
    .await;
    assert_eq!(
        hold(&money, declared, &headers, &body).await,
        StatusCode::FORBIDDEN
    );
    assert!(matches!(
        hold(&money, first, &HeaderMap::new(), &body).await,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ));
    for (field, value) in [
        ("paymentId", json!(format!("0{}", payout.payment_id))),
        ("merchantId", json!("0")),
        ("accountId", json!(account)),
        ("amount", json!(original.amount.to_string())),
        ("currency", json!("USD")),
        ("attemptKey", json!("")),
        ("transactionNumber", json!("1")),
        ("outcome", json!("LANDED")),
    ] {
        let mut malformed = body.clone();
        malformed[field] = value;
        assert_eq!(
            hold(&money, first, &headers, &malformed).await,
            StatusCode::BAD_REQUEST,
            "{field}"
        );
    }
    for (field, value) in [
        ("paymentId", json!(new_member())),
        ("merchantId", json!(new_member())),
        ("accountId", json!((account + 1).to_string())),
        ("attemptKey", json!(new_member())),
        ("amount", json!(payout.owed)),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            hold(&money, first, &headers, &wrong).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    let count = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_evidence_hold")
            .fetch_one(db.pool())
    };
    assert_eq!(count().await.unwrap(), 0);
    let transfer = mock_transfer(&bank, &original, "").await;
    let company = transfer.from_bank_account_number.as_deref().unwrap();
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let lookup = mock.inquire(&key).await.unwrap();
    assert!(observe(&bank, &original, Some(&lookup)).await.unwrap());
    let proof = prove_movement(&bank, &original, company)
        .await
        .unwrap()
        .unwrap();
    let mut stale = body.clone();
    stale["transactionNumber"] = json!(proof.transaction_number().to_string());
    stale["outcome"] = json!("LANDED");
    let (held, refused) = overlap(
        &money,
        (
            "LOCK TABLE payout_evidence_hold IN SHARE MODE",
            "INSERT INTO payout_evidence_hold",
        ),
        BUDGET_LOCK,
        hold(&money, first, &headers, &body),
        send(&money, second, &headers, &stale),
    )
    .await;
    assert_eq!((held, refused), (StatusCode::OK, StatusCode::CONFLICT));
    assert_eq!(hold(&money, second, &headers, &body).await, StatusCode::OK);
    assert_eq!(count().await.unwrap(), 1);
    assert_eq!(
        grant(&peer, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    let effects: (i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM payout_movement), (SELECT count(*) FROM ledger_line WHERE entry_key = $1)")
        .bind(format!("confirmed:{}", payout.entry_key)).fetch_one(db.pool()).await.unwrap();
    assert_eq!(effects, (0, 0));
    assert_eq!(
        super::recorded_usage(&money).await,
        (1, payout.owed - payout.offset)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_proven_bank_can_repeat_an_exact_payout_movement() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let db = &money.database;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let (verifier, mut headers) = identity().await;
    headers.insert(SERVICE_HEADER, "banking-service".parse().unwrap());
    let seen = control(&money).await;
    assert_eq!(
        grant(db, seen, &payout, &prepared(&original), &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let transfer = mock_transfer(&bank, &original, "").await;
    let company = transfer.from_bank_account_number.as_deref().unwrap();
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let lookup = mock.inquire(&key).await.unwrap();
    assert!(observe(&bank, &original, Some(&lookup)).await.unwrap());
    let proof = prove_movement(&bank, &original, company)
        .await
        .unwrap()
        .unwrap();
    let number = proof.transaction_number();
    let body = json!({
        "paymentId": payout.payment_id,
        "merchantId": payout.merchant_id,
        "accountId": account.to_string(),
        "transactionNumber": number.to_string(),
        "attemptKey": key,
        "amount": original.amount,
        "currency": original.currency,
        "outcome": "LANDED"
    });
    let metrics = Metrics::default();
    let declared = serve(guard(
        movement_routes(db.clone()),
        Guard::declared("money-service", &metrics),
    ))
    .await;
    assert_eq!(
        send(&money, declared, &headers, &body).await,
        StatusCode::FORBIDDEN
    );
    let direct = Guard::proven("money-service", &metrics, verifier);
    let first = serve(guard(movement_routes(db.clone()), direct.clone())).await;
    let second = serve(guard(
        movement_routes(money.postgres.database().await),
        direct,
    ))
    .await;
    for (field, value) in [
        ("attemptKey", json!(new_member())),
        ("amount", json!(payout.owed)),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            send(&money, first, &headers, &wrong).await,
            StatusCode::CONFLICT
        );
    }
    for (field, value) in [
        ("paymentId", json!(format!("0{}", payout.payment_id))),
        ("merchantId", json!("0")),
        ("accountId", json!(account)),
        ("transactionNumber", json!("-1")),
        ("extra", json!(true)),
    ] {
        let mut malformed = body.clone();
        malformed[field] = value;
        assert!(
            send(&money, first, &headers, &malformed)
                .await
                .is_client_error()
        );
    }
    let mut absent = body.clone();
    absent.as_object_mut().unwrap().remove("attemptKey");
    assert!(
        send(&money, first, &headers, &absent)
            .await
            .is_client_error()
    );
    let confirmation = format!("confirmed:{}", payout.entry_key);
    assert!(
        confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
            .await
            .unwrap()
            .is_none()
    );
    let (one, two) = overlap(
        &money,
        (
            "LOCK TABLE payout_movement IN SHARE MODE",
            "INSERT INTO payout_movement",
        ),
        BUDGET_LOCK,
        send(&money, first, &headers, &body),
        send(&money, second, &headers, &body),
    )
    .await;
    assert_eq!((one, two), (StatusCode::OK, StatusCode::OK));
    assert_eq!(send(&money, second, &headers, &body).await, StatusCode::OK);
    let mut different = body.clone();
    different["transactionNumber"] = json!((number + 1).to_string());
    assert_eq!(
        send(&money, first, &headers, &different).await,
        StatusCode::CONFLICT
    );
    let linked = confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(linked.attempt_key, key);
    assert_eq!(linked.amount, payout.owed - payout.offset);
    assert_eq!(linked.transaction_number, number);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_movement")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_sender_delivers_the_same_receipt_after_the_ledger_commits_without_a_reply() {
    use axum::{
        extract::Request,
        middleware::{Next, from_fn},
        response::IntoResponse,
    };
    use banking_service::{COMPANY_BANK_ACCOUNT_NUMBER, adapter::movement_delivery::Delivery};
    use jaypay_common::service_identity::TOKEN_HEADER;

    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let db = &money.database;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let (verifier, mut headers) = identity().await;
    headers.insert(SERVICE_HEADER, "banking-service".parse().unwrap());
    let seen = control(&money).await;
    assert_eq!(
        grant(db, seen, &payout, &prepared(&original), &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let mut transfer = mock_transfer(&bank, &original, "").await;
    transfer.from_bank_account_number = Some(COMPANY_BANK_ACCOUNT_NUMBER.into());
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let lookup = mock.inquire(&key).await.unwrap();
    assert!(observe(&bank, &original, Some(&lookup)).await.unwrap());
    let metrics = Metrics::default();
    let direct = Guard::proven("money-service", &metrics, verifier);
    let routes = guard(movement_routes(db.clone()), direct);
    let mut addresses = Vec::new();
    for lose in [true, false] {
        let credential = headers[TOKEN_HEADER].clone();
        let proxy = from_fn(move |mut request: Request, next: Next| {
            let credential = credential.clone();
            async move {
                request.headers_mut().insert(TOKEN_HEADER, credential);
                let response = next.run(request).await;
                if lose && response.status() == StatusCode::OK {
                    return StatusCode::BAD_GATEWAY.into_response();
                }
                response
            }
        });
        addresses.push(serve(routes.clone().layer(proxy)).await);
    }
    let delivery = |database, address| {
        Delivery::new(
            database,
            Metrics::default(),
            format!("http://{address}").parse().unwrap(),
            crate::support::business_zone(),
        )
        .unwrap()
    };
    assert!(
        delivery(bank.clone(), addresses[0])
            .deliver_once()
            .await
            .unwrap()
    );
    let confirmation = format!("confirmed:{}", payout.entry_key);
    let movement = confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(movement.attempt_key, key);
    let due = sqlx::query("UPDATE payout_movement_delivery SET due_at = statement_timestamp() WHERE attempt_key = $1 AND state = 'PENDING'")
        .bind(&key).execute(bank.pool()).await.unwrap();
    assert_eq!(due.rows_affected(), 1);
    let peer = money.postgres.banking_database().await;
    assert!(delivery(peer, addresses[1]).deliver_once().await.unwrap());
    let acknowledged: i64 = sqlx::query_scalar("SELECT transaction_number FROM payout_movement_delivery WHERE attempt_key = $1 AND state = 'ACKNOWLEDGED'")
        .bind(&key).fetch_one(bank.pool()).await.unwrap();
    assert_eq!(acknowledged, movement.transaction_number);
    mock.correct_booking(&key, Some(original.amount + 1)).await;
    assert!(
        delivery(bank.clone(), addresses[0])
            .deliver_once()
            .await
            .unwrap()
    );
    assert!(
        confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
            .await
            .unwrap()
            .is_none()
    );
    let due = sqlx::query(
        "UPDATE payout_movement_delivery SET due_at = statement_timestamp()
        WHERE attempt_key = $1 AND state = 'HELD' AND acknowledged_at IS NOT NULL
          AND hold_acknowledged_at IS NULL",
    )
    .bind(&key)
    .execute(bank.pool())
    .await
    .unwrap();
    assert_eq!(due.rows_affected(), 1);
    let replacement = delivery(money.postgres.banking_database().await, addresses[1]);
    assert!(replacement.deliver_once().await.unwrap());
    let holds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payout_evidence_hold WHERE attempt_key = $1 AND prior_grant",
    )
    .bind(&key)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(holds, 1);
    let held: i64 = sqlx::query_scalar(
        "SELECT transaction_number FROM payout_movement_delivery
        WHERE attempt_key = $1 AND state = 'HELD' AND acknowledged_at IS NOT NULL
          AND hold_acknowledged_at IS NOT NULL",
    )
    .bind(&key)
    .fetch_one(bank.pool())
    .await
    .unwrap();
    assert_eq!(held, acknowledged);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_movement")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receipt_releases_only_unresolved_capacity_for_the_next_round() {
    receipt_budget_after_restart(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_evidence_hold_keeps_the_charge_after_a_receipt_and_a_round_change() {
    receipt_budget_after_restart(true).await;
}

async fn receipt_budget_after_restart(held: bool) {
    use crate::support::bank_evidence::{evidence_case, open_evidence_case};
    use money_service::adapter::payout_reservation::{HoldResult, apply_evidence_hold};
    use time::{Duration, OffsetDateTime};

    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, super::posted(&money, &new_member()).await).await;
    let next = bound(&money, super::posted(&money, &payout.merchant_id).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let next_key = new_member();
    let another = attempt(&next, account, &next_key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    assert_eq!(record(&bank, &another).await.unwrap(), Outcome::Recorded);
    let (verifier, mut headers) = identity().await;
    headers.insert(SERVICE_HEADER, "banking-service".parse().unwrap());
    let seen = control(&money).await;
    let first = prepared(&original);
    assert_eq!(
        grant(&money.database, seen, &payout, &first, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let transfer = mock_transfer(&bank, &original, "").await;
    let company = transfer.from_bank_account_number.as_deref().unwrap();
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let lookup = mock.inquire(&key).await.unwrap();
    assert!(observe(&bank, &original, Some(&lookup)).await.unwrap());
    let proof = prove_movement(&bank, &original, company)
        .await
        .unwrap()
        .unwrap();
    let body = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": account.to_string(), "transactionNumber": proof.transaction_number().to_string(),
        "attemptKey": key, "amount": original.amount, "currency": original.currency, "outcome": "LANDED"
    });
    let peer = money.postgres.database().await;
    let address = serve(guard(
        movement_routes(peer.clone()),
        Guard::proven("money-service", &Metrics::default(), verifier.clone()),
    ))
    .await;
    assert_eq!(send(&money, address, &headers, &body).await, StatusCode::OK);
    let second = prepared(&another);
    let request = || grant(&peer, seen, &next, &second, &verifier, &headers);
    assert_eq!(request().await.unwrap(), Grant::Refused);
    if held {
        assert!(
            observe(&bank, &original, Some(&super::BankLookup::Cancelled))
                .await
                .unwrap()
        );
        let due = OffsetDateTime::now_utc() + Duration::hours(1);
        assert!(
            open_evidence_case(&bank, &original, company, &new_member(), due)
                .await
                .unwrap()
        );
        let mut dispute = body.clone();
        dispute.as_object_mut().unwrap().remove("outcome");
        dispute.as_object_mut().unwrap().remove("transactionNumber");
        assert_eq!(
            hold(&money, address, &headers, &dispute).await,
            StatusCode::OK
        );
        let case = evidence_case(&bank, &original).await.unwrap().unwrap();
        assert_eq!(
            apply_evidence_hold(&peer, &payout, &case, &verifier, &headers)
                .await
                .unwrap(),
            HoldResult::PriorGrant
        );
        assert_eq!(
            send(&money, address, &headers, &body).await,
            StatusCode::CONFLICT
        );
    }
    let lines: Vec<i64> =
        sqlx::query_scalar("SELECT amount FROM ledger_line WHERE entry_key = $1 ORDER BY amount")
            .bind(format!("confirmed:{}", payout.entry_key))
            .fetch_all(peer.pool())
            .await
            .unwrap();
    assert_eq!(lines, [-PRICE, PRICE]);
    let number: i64 = sqlx::query_scalar("SELECT transaction_number FROM payout_movement")
        .fetch_one(peer.pool())
        .await
        .unwrap();
    assert_eq!(number, proof.transaction_number());
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        grant(&peer, seen, &payout, &first, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    assert_eq!(super::recorded_usage(&money).await, (1, PRICE));
    assert_eq!(
        request().await.unwrap(),
        if held {
            Grant::Refused
        } else {
            Grant::GrantedNow
        }
    );
    if !held {
        let mut dispute = body.clone();
        dispute.as_object_mut().unwrap().remove("outcome");
        dispute.as_object_mut().unwrap().remove("transactionNumber");
        assert_eq!(
            hold(&money, address, &headers, &dispute).await,
            StatusCode::OK
        );
        assert_eq!(
            request().await.unwrap(),
            Grant::GrantedAgain {
                control_revision: seen.revision
            }
        );
        assert_eq!(super::recorded_usage(&money).await, (2, 2 * PRICE));
        let third = bound(&money, super::posted(&money, &payout.merchant_id).await).await;
        let third_key = new_member();
        let last = attempt(&third, account, &third_key);
        assert_eq!(record(&bank, &last).await.unwrap(), Outcome::Recorded);
        sqlx::query("UPDATE payout_budget_limit SET round_id = 3, unresolved_count = 2, unresolved_amount = $1")
            .bind(2 * PRICE).execute(money.owner.pool()).await.unwrap();
        assert_eq!(
            grant(&peer, seen, &third, &prepared(&last), &verifier, &headers)
                .await
                .unwrap(),
            Grant::Refused
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_checks_the_direct_peer_the_live_obligation_and_the_original_control() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let seen = control(&money).await;
    let (verifier, mut headers) = identity().await;
    headers.insert(SERVICE_HEADER, "banking-service".parse().unwrap());
    let metrics = Metrics::default();
    let routes = money_service::adapter::web::dispatch_routes(money.database.clone());
    let address = serve(guard(
        routes.clone(),
        Guard::proven("money-service", &metrics, verifier),
    ))
    .await;
    let declared = serve(guard(routes, Guard::declared("money-service", &metrics))).await;
    let body = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": account.to_string(), "attemptKey": key, "amount": original.amount,
        "currency": original.currency, "controlIncarnation": seen.incarnation.to_string(),
        "controlRevision": seen.revision, "obligationRevision": payout.control_revision,
        "callId": uuid::Uuid::new_v4().to_string()
    });
    let post = |at: SocketAddr, data: Value| {
        money
            .client()
            .post(format!("http://{at}/ledger/payouts/dispatch-grants"))
            .headers(headers.clone())
            .json(&data)
            .send()
    };
    assert_eq!(
        money
            .client()
            .post(format!("{}/ledger/payouts/dispatch-grants", money.service))
            .headers(headers.clone())
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(declared, body.clone()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for (field, value, expected) in [
        ("callId", json!(""), StatusCode::BAD_REQUEST),
        ("outcome", json!("LANDED"), StatusCode::BAD_REQUEST),
        ("accountId", json!("01"), StatusCode::BAD_REQUEST),
        ("amount", json!(original.amount + 1), StatusCode::CONFLICT),
        (
            "controlIncarnation",
            json!(uuid::Uuid::new_v4().to_string()),
            StatusCode::CONFLICT,
        ),
        (
            "controlRevision",
            json!(seen.revision + 1),
            StatusCode::CONFLICT,
        ),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        assert_eq!(
            post(address, wrong).await.unwrap().status(),
            expected,
            "{field}"
        );
    }
    assert_eq!(super::recorded_usage(&money).await, (0, 0));
    super::stop_every_payout(&money).await;
    assert_eq!(
        post(address, body).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(super::recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn payout_outcome_is_only_for_payment_and_stops_on_a_late_hold() {
    read_payout_outcome(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn payout_outcome_first_read_after_return_requires_both_exact_entries() {
    read_payout_outcome(true).await;
}

async fn read_payout_outcome(returned: bool) {
    use crate::grant_identity::identity_for;
    use money_service::payout_routes;
    use payment_service::application::Wallet;

    let money = enforcing().await;
    let db = &money.database;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let seen = control(&money).await;
    let key = format!("settlement-{}", payout.payment_id);
    let original = attempt(&payout, 17, &key);
    let (verifier, bank) = identity().await;
    assert_eq!(
        grant(db, seen, &payout, &prepared(&original), &verifier, &bank)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let metrics = Metrics::default();
    let routes = payout_routes(db.clone(), true);
    let writer = serve(guard(
        routes.clone(),
        Guard::proven("money-service", &metrics, verifier),
    ))
    .await;
    let (proof, payment) = identity_for("money-service", "payment-service").await;
    let guarded = guard(
        routes.clone(),
        Guard::proven("money-service", &metrics, proof),
    );
    let reader = serve(guarded.clone()).await;
    let wallet = payment_wallet(guarded, &payment).await;
    let inquire = || wallet.prepared_outcome(original.payment_id);
    let request = json!({"paymentId": payout.payment_id});
    let read = |address: SocketAddr, headers: &HeaderMap, body: &Value| {
        money.send_once(
            money
                .client()
                .post(format!("http://{address}/ledger/payouts/outcome"))
                .headers(headers.clone())
                .json(body),
        )
    };
    let lookup = || read(reader, &payment, &request);
    let terms = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": original.account_id.to_string(), "attemptKey": key, "amount": original.amount,
        "currency": original.currency
    });
    if !returned {
        assert_eq!(lookup().await.0, StatusCode::CONFLICT);
        assert!(inquire().await.is_none());
        assert_eq!(
            read(reader, &payment, &json!({"paymentId": new_member()}))
                .await
                .0,
            StatusCode::CONFLICT
        );
        let disabled = serve(payout_routes(db.clone(), false)).await;
        assert_eq!(
            read(disabled, &payment, &request).await.0,
            StatusCode::NOT_FOUND
        );
        let declared = serve(guard(routes, Guard::declared("money-service", &metrics))).await;
        let mut claimed = payment.clone();
        claimed.insert(SERVICE_HEADER, "payment-service".parse().unwrap());
        assert_eq!(
            read(declared, &claimed, &request).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(read(writer, &bank, &request).await.0, StatusCode::FORBIDDEN);
        for wrong in [
            json!({"paymentId": "01"}),
            json!({"paymentId": "0"}),
            json!({"paymentId": original.payment_id}),
            terms.clone(),
        ] {
            assert_eq!(
                read(reader, &payment, &wrong).await.0,
                StatusCode::BAD_REQUEST
            );
        }
    }
    let mut receipt = terms.clone();
    receipt["transactionNumber"] = json!("71");
    receipt["outcome"] = json!("LANDED");
    assert_eq!(send(&money, writer, &bank, &receipt).await, StatusCode::OK);
    if returned {
        receipt["outcome"] = json!("RETURNED");
        receipt["returnNumber"] = json!("72");
        assert_eq!(
            money
                .send_once(
                    money
                        .client()
                        .post(format!("http://{writer}/ledger/payouts/returns"))
                        .headers(bank.clone())
                        .json(&receipt)
                )
                .await
                .0,
            StatusCode::OK
        );
    } else {
        receipt["outcome"] = json!("CONFIRMED");
    }
    receipt["controlIncarnation"] = json!(seen.incarnation.to_string());
    receipt["obligationRevision"] = json!(payout.control_revision);
    let (one, parsed) = tokio::join!(lookup(), inquire());
    assert_eq!(one, (StatusCode::OK, receipt));
    let Some(payment_service::domain::LedgerOutcome::Moved(parsed)) = parsed else {
        panic!("{parsed:?}");
    };
    assert_eq!(parsed.payout.payment_id, original.payment_id);
    assert_eq!(parsed.payout.merchant_id, original.merchant_id);
    assert_eq!(parsed.payout.amount, original.amount);
    assert_eq!(parsed.payout.fence.incarnation, seen.incarnation);
    assert_eq!(Some(parsed.payout.fence.revision), payout.control_revision);
    assert_eq!(parsed.attempt_key, key);
    assert_eq!(parsed.currency, original.currency);
    assert_eq!(parsed.transaction_number, 71);
    assert_eq!(parsed.return_number, returned.then_some(72));
    assert_eq!(
        inquire().await,
        Some(payment_service::domain::LedgerOutcome::Moved(parsed))
    );
    if returned {
        money
            .execute("UPDATE payout_return SET return_number = 71")
            .await;
        assert_eq!(lookup().await.0, StatusCode::CONFLICT);
        money
            .execute("UPDATE payout_return SET return_number = 72")
            .await;
        assert_eq!(lookup().await, one);
        for prefix in ["confirmed", "returned"] {
            for status in [StatusCode::CONFLICT, StatusCode::OK] {
                sqlx::query("UPDATE ledger_line SET amount = -amount WHERE entry_key = $1")
                    .bind(format!("{prefix}:{}", payout.entry_key))
                    .execute(money.owner.pool())
                    .await
                    .unwrap();
                assert_eq!(lookup().await.0, status, "{prefix}");
            }
        }
    }
    assert_eq!(hold(&money, writer, &bank, &terms).await, StatusCode::OK);
    assert_eq!(lookup().await.0, StatusCode::CONFLICT);
    assert!(inquire().await.is_none());
}

async fn payment_wallet(
    routes: axum::Router,
    payment: &HeaderMap,
) -> payment_service::adapter::money::MoneyService {
    use axum::{
        extract::Request,
        middleware::{Next, from_fn},
    };
    use jaypay_common::{
        http_client::{HttpClient, REQUEST_TIMEOUT},
        service_identity::TOKEN_HEADER,
    };
    use payment_service::{NAME, adapter::money::MoneyService};

    let credential = payment[TOKEN_HEADER].clone();
    let proxy = from_fn(move |mut request: Request, next: Next| {
        request
            .headers_mut()
            .insert(TOKEN_HEADER, credential.clone());
        next.run(request)
    });
    let address = serve(routes.layer(proxy)).await;
    MoneyService::new(
        HttpClient::direct(NAME, Metrics::default(), REQUEST_TIMEOUT).unwrap(),
        crate::support::url(address),
    )
}
