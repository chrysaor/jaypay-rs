use super::{Money, bank_binding, generated, grant_identity, recorded_usage, support};
use axum::{
    Json, Router,
    extract::Request,
    middleware::{Next, from_fn},
    routing::get,
};
use banking_service::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    adapter::{bank::PretendBank, dispatch_grant::Client, movement_delivery::Delivery},
    application::{Bank, StatementAnswer, Statements},
    domain::BankLookup,
};
use jaypay_common::{
    approval::Tiers,
    database::Database,
    flow::FlowEvents,
    http_client::Url,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use payment_service::adapter::encryption::Aes;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use support::{clock::Clock, new_request_id, serve, url};
use time::{OffsetDateTime, Time};
use uuid::Uuid;

const RETURNED_IN_PART: i64 = 9200;

pub(super) async fn proof(app: Router, audience: &'static str, caller: &str) -> Router {
    let (verifier, headers) = grant_identity::identity_for(audience, caller).await;
    let token = headers[TOKEN_HEADER].clone();
    guard(app, Guard::proven(audience, &Metrics::default(), verifier)).layer(from_fn(
        move |mut r: Request, next: Next| {
            let token = token.clone();
            async move {
                r.headers_mut().insert(TOKEN_HEADER, token);
                next.run(r).await
            }
        },
    ))
}

pub(super) async fn other(m: &Money, name: &str) -> Database {
    let (server, _) = m.postgres.owner_url.rsplit_once('/').unwrap();
    Database::connect(&format!("{server}/{name}"), None, &Metrics::default())
        .await
        .unwrap()
}

#[derive(Clone, Copy, PartialEq)]
enum Ending {
    Returned,
    ReturnedInPart,
    Cancelled,
}

async fn exercise(ending: Ending) {
    let cancel = ending == Ending::Cancelled;
    let m = Money::start().await;
    let db = m.database.clone();
    let bank = m.postgres.banking_database().await;
    let pay = other(&m, "payment").await;
    pay.migrate(payment_service::adapter::persistence::migrations())
        .await
        .unwrap();
    let remit = other(&m, "remittance").await;
    remit
        .migrate(remittance_service::adapter::persistence::migrations())
        .await
        .unwrap();
    let merchant = "42";
    let account = bank_binding::register(&bank, merchant).await;
    if cancel {
        sqlx::query("UPDATE registered_bank_account SET bank_account_number='100-1-processing' WHERE registered_bank_account_id=$1").bind(account).execute(bank.pool()).await.unwrap();
    }
    sqlx::raw_sql("CREATE ROLE maker LOGIN;
            CREATE ROLE checker LOGIN;
            GRANT CONNECT ON DATABASE money TO maker, checker;
            GRANT USAGE ON SCHEMA public TO maker, checker;
            GRANT EXECUTE ON FUNCTION public.request_payout_limit(text,bigint,bigint[],bigint[],text,text)
                TO maker;
            GRANT EXECUTE ON FUNCTION public.approve_payout_limit(text) TO maker, checker")
            .execute(m.owner.pool()).await.unwrap();

    let maker = m.postgres.signed_in_as("maker").await;
    let checker = m.postgres.signed_in_as("checker").await;
    sqlx::query("INSERT INTO payout_block
    (scope, cause, opened_incarnation, opened_at, opened_revision,
     last_observed_incarnation, last_observed_revision)
    SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision FROM payout_control").execute(m.owner.pool()).await.unwrap();
    let cmd = generated(32);
    sqlx::query("SELECT public.request_payout_limit($1,42,ARRAY[2,19400,1,9700]::bigint[],ARRAY[2,19400,1,9700]::bigint[],'E2E test','CASE-995')").bind(&cmd).execute(maker.pool()).await.unwrap();
    sqlx::query("SELECT public.approve_payout_limit($1)")
        .bind(&cmd)
        .execute(checker.pool())
        .await
        .unwrap();
    sqlx::query("DELETE FROM payout_block WHERE cause='STAFF'")
        .execute(m.owner.pool())
        .await
        .unwrap();

    async fn member(axum::extract::Path(id): axum::extract::Path<String>) -> Json<Value> {
        Json(json!({
            "membershipId": id, "name": "Member", "email": "member@example.com",
            "address": "Seocho", "valid": true, "corp": id == "42"
        }))
    }
    let members = url(serve(Router::new().route("/memberships/{id}", get(member))).await);
    let routes = money_service::payout_routes(db.clone(), true);
    let losses = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let faults = losses.clone();
    let interrupt = from_fn(move |r: Request, next: Next| {
        let counter = faults.clone();
        async move {
            let receipt = matches!(
                r.uri().path(),
                "/ledger/payouts/movements"
                    | "/ledger/payouts/returns"
                    | "/ledger/payouts/cancellations"
            );
            let reply = next.run(r).await;
            if receipt
                && reply.status() == StatusCode::OK
                && counter
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    .is_multiple_of(2)
            {
                return axum::response::IntoResponse::into_response(StatusCode::BAD_GATEWAY);
            }
            reply
        }
    });
    let bankledger = url(serve(
        proof(routes.clone(), "money-service", "banking-service")
            .await
            .layer(interrupt),
    )
    .await);
    let paymentledger = money_service::router(m.ledger.clone(), m.approvals.clone(), &m.settings)
        .merge(money_service::adapter::web::reconciliation_routes(
            m.reconciliations.clone(),
        ))
        .merge(routes);
    let wallet = url(serve(proof(paymentledger, "money-service", "payment-service").await).await);
    let listener = support::listener().await;
    let remurl = url(listener.local_addr().unwrap());
    let bankapp = || {
        let b = banking_service::banking_with_remittance(
            bank.clone(),
            members.clone(),
            PretendBank::new(bank.clone(), crate::support::business_zone()),
            Metrics::default(),
            Duration::from_secs(10),
            Some(remurl.clone()),
        )
        .unwrap();
        let c = Client::new(
            bank.clone(),
            Metrics::default(),
            bankledger.clone(),
            crate::support::business_zone(),
        )
        .unwrap()
        .with_simulated_payouts();
        banking_service::banking_routes(Arc::new(b), Some(c))
    };
    let paymentbank =
        url(serve(proof(bankapp(), "banking-service", "payment-service").await).await);
    let remitbank =
        url(serve(proof(bankapp(), "banking-service", "remittance-service").await).await);
    let metrics = Metrics::default();
    let tiers = || Tiers::new(100000, 1000000, 1000000).unwrap();
    let (flow, _rx) = FlowEvents::waiting_on(&metrics);
    let rem = Arc::new(
        remittance_service::remittances(
            remit.clone(),
            remittance_service::Neighbours {
                membership: members.clone(),
                money: m.service.parse().unwrap(),
                banking: remitbank,
            },
            flow,
            metrics.clone(),
            remittance_service::SWEEP,
        )
        .unwrap(),
    );
    let apps = remittance_service::approvals(
        rem.clone(),
        remit.pool().clone(),
        &metrics,
        Duration::from_secs(3600),
    );
    let gate =
        remittance_service::staff_gate(apps.clone(), tiers(), wallet.clone(), &metrics).unwrap();
    let remroutes = remittance_service::router(
        rem,
        remittance_service::AMOUNT_MAX,
        apps,
        gate,
        true,
        remit.pool().clone(),
        remittance_service::ledger_pass(remit.pool().clone(), m.service.parse().unwrap(), &metrics)
            .unwrap(),
    );
    let public_remit = serve(remroutes.clone()).await;
    let app = proof(remroutes, "remittance-service", "banking-service").await;
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let enc = Uuid::new_v4().simple().to_string();
    let receivers = std::sync::Mutex::new(Vec::new());
    let instance = |connection: Database| {
        let metrics = Metrics::default();
        let (flow, rx) = FlowEvents::waiting_on(&metrics);
        receivers.lock().unwrap().push(rx);
        let mut policy = payment_service::Policy::default();
        policy.payouts.prepare_only = true;
        Arc::new(
            payment_service::payments(
                connection,
                payment_service::Neighbours {
                    membership: members.clone(),
                    money: wallet.clone(),
                    banking: paymentbank.clone(),
                },
                flow,
                metrics,
                policy,
                Aes::new(&enc).unwrap(),
            )
            .unwrap(),
        )
    };
    let p = instance(pay.clone());
    let auth = p.authority_after_its_first_control().await.unwrap();
    assert_eq!(
        auth.state,
        payment_service::domain::PayoutAuthorityState::Money
    );
    let metrics = Metrics::default();
    let approvals = payment_service::approvals(
        p.clone(),
        pay.pool().clone(),
        &metrics,
        Duration::from_secs(3600),
    );
    let gate =
        payment_service::staff_gate(approvals.clone(), tiers(), wallet.clone(), &metrics).unwrap();
    let checked = payment_service::ledger_pass(
        pay.pool().clone(),
        wallet.clone(),
        &metrics,
        "payment-service-under-test".to_owned(),
        payment_service::adapter::ledger_pass::PassTiming::default(),
    )
    .unwrap();
    let read =
        payment_service::read_model(&metrics, Url::parse("http://127.0.0.1:9").unwrap(), &enc)
            .unwrap();
    let base = serve(payment_service::router(
        p.clone(),
        payment_service::AMOUNT_MAX,
        approvals,
        gate,
        read,
        pay.pool().clone(),
        checked,
    ))
    .await;
    bank_binding::admit(base, merchant).await;
    let payer = m.member_with_balance(20000).await;
    let sender = m.member_with_balance(20000).await;
    let payment = json!({
        "requestId": new_request_id(), "requestMembershipId": payer,
        "franchiseId": merchant, "requestPrice": 10000
    });
    let http = reqwest::Client::new();
    let post = || {
        http.post(format!("http://{base}/payment/request"))
            .json(&payment)
            .send()
    };
    let response = post().await.unwrap();
    let code = response.status();
    let paid: Value = response.json().await.unwrap();
    assert_eq!(code, StatusCode::OK, "{paid}");
    let id = paid["paymentId"].as_i64().unwrap();
    let key = format!("settlement-{id}");
    let state = || {
        sqlx::query_scalar::<_, String>("SELECT payment_status FROM payment WHERE payment_id=$1")
            .bind(id)
            .fetch_one(pay.pool())
    };
    assert_eq!(state().await.unwrap(), "PAID");

    let replay: Value = post().await.unwrap().json().await.unwrap();
    assert_eq!(replay["paymentId"], id);
    let transfer = json!({
        "requestId": new_request_id(), "fromMembershipId": sender, "toBankName": "KB bank",
        "toBankAccountNumber": "200-1", "remittanceType": 1, "amount": 2500
    });
    let send = || {
        http.post(format!("http://{public_remit}/remittance/request"))
            .json(&transfer)
            .send()
    };
    let (a, b) = tokio::join!(p.settle_paid_payments(), send());
    a.unwrap();
    let response = b.unwrap();
    let code = response.status();
    let answer: Value = response.json().await.unwrap();
    assert_eq!(code, StatusCode::OK, "{answer}");
    assert_eq!(answer["remittanceStatus"], "COMPLETED", "{answer}");
    assert_eq!(recorded_usage(&m).await, (1, 9700));

    let count = |q: &'static str| sqlx::query_scalar::<_, i64>(q).fetch_one(bank.pool());
    assert_eq!(
        count("SELECT count(*) FROM approved_remittance")
            .await
            .unwrap(),
        1
    );
    let repeated: Value = send().await.unwrap().json().await.unwrap();
    assert_eq!(repeated["remittanceId"], answer["remittanceId"]);
    assert_eq!(
        count("SELECT count(*) FROM admitted_remittance")
            .await
            .unwrap(),
        1
    );
    let rid = answer["remittanceId"].as_str().unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM ledger_entry WHERE entry_key=$1")
            .bind(format!("confirmed:remittance-{rid}-decrease"))
            .fetch_one(db.pool())
            .await
            .unwrap(),
        1
    );
    assert_eq!(state().await.unwrap(), "PAID");
    let p2 = instance(other(&m, "payment").await);
    if cancel {
        assert_eq!(
            PretendBank::new(bank.clone(), crate::support::business_zone())
                .cancel(&key)
                .await,
            Some(BankLookup::Cancelled)
        );
        p2.settle_paid_payments().await.unwrap();
        deliver_after_lost_reply(&m, &bank, &bankledger, &losses).await;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_cancellation")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            1
        );
        assert_eq!(state().await.unwrap(), "PAID");
        assert_eq!(recorded_usage(&m).await, (1, 9700));
        assert_eq!(
            count("SELECT count(*) FROM payout_cancellation_delivery WHERE state='ACKNOWLEDGED'")
                .await
                .unwrap(),
            1
        );
        let next = json!({"requestId":new_request_id(),"requestMembershipId":payer,"franchiseId":merchant,"requestPrice":10000});
        let paid2: Value = http
            .post(format!("http://{base}/payment/request"))
            .json(&next)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(paid2["paymentId"].as_i64().unwrap(), id);
        assert_eq!(paid2["paymentStatus"], "PAID", "{paid2}");
        instance(other(&m, "payment").await)
            .settle_paid_payments()
            .await
            .unwrap();
        assert_eq!(recorded_usage(&m).await, (2, 19400));
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_cancellation")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM payout_attempt").await.unwrap(),
            2
        );
        assert_eq!(state().await.unwrap(), "PAID");
        assert_eq!(
            count("SELECT count(*) FROM pretend_bank_received_transfer WHERE money_moved")
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM ledger_entry WHERE entry_key=$1")
                .bind(format!("confirmed:payout:{id}"))
                .fetch_one(db.pool())
                .await
                .unwrap(),
            0
        );
        assert_eq!(losses.load(std::sync::atomic::Ordering::SeqCst), 2);
    } else {
        deliver_after_lost_reply(&m, &bank, &bankledger, &losses).await;
        let (a, b) = tokio::join!(p.settle_paid_payments(), p2.settle_paid_payments());
        a.unwrap();
        b.unwrap();
        assert_eq!(state().await.unwrap(), "SETTLED");
        let before = sqlx::query_scalar::<_, String>(
            "SELECT settled_at::text FROM payment WHERE payment_id=$1",
        )
        .bind(id)
        .fetch_one(pay.pool())
        .await
        .unwrap();
        if ending == Ending::ReturnedInPart {
            waits_after_a_partial_return(&m, &bank, &bankledger, &key, id).await;
            for _ in 0..2 {
                instance(other(&m, "payment").await)
                    .settle_paid_payments()
                    .await
                    .unwrap();
            }
            let kept = sqlx::query_as::<_, (String, String, Option<i64>)>(
                "SELECT payment_status, settled_at::text, return_number FROM payment
                 JOIN payout_preparation USING(payment_id) WHERE payment_id=$1",
            )
            .bind(id)
            .fetch_one(pay.pool())
            .await
            .unwrap();
            assert_eq!(kept, ("SETTLED".to_owned(), before, None));
            assert_eq!(recorded_usage(&m).await, (1, 9700));
            booked_once_and_returned_in_part(&m, &bank, &key).await;
            return;
        }
        let returned = linked_return(&bank, &key, 9700).await;
        expire(&bank).await;
        deliver_after_lost_reply(&m, &bank, &bankledger, &losses).await;
        instance(other(&m, "payment").await)
            .settle_paid_payments()
            .await
            .unwrap();
        let after = sqlx::query_as::<_, (String, i64)>(
            "SELECT settled_at::text, return_number FROM payment
             JOIN payout_preparation USING(payment_id) WHERE payment_id=$1",
        )
        .bind(id)
        .fetch_one(pay.pool())
        .await
        .unwrap();
        assert_eq!(after, (before, returned));
        assert_eq!(state().await.unwrap(), "SETTLED");
        assert_eq!(recorded_usage(&m).await, (1, 9700));
        assert_eq!(
            count(
                "SELECT count(*) FROM payout_movement_delivery
             WHERE state='ACKNOWLEDGED' AND return_acknowledged_at IS NOT NULL"
            )
            .await
            .unwrap(),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM payout_attempt").await.unwrap(),
            1
        );
        assert_eq!(losses.load(std::sync::atomic::Ordering::SeqCst), 4);
        let entries = sqlx::query_as::<_, (i64, i64)>(
            "SELECT count(*) FILTER(WHERE entry_key=$1),
                    count(*) FILTER(WHERE entry_key=$2) FROM ledger_entry",
        )
        .bind(format!("confirmed:payout:{id}"))
        .bind(format!("returned:payout:{id}"))
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(entries, (1, 1));
    }
    let unbalanced = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM (SELECT entry_key FROM ledger_line
             GROUP BY entry_key, currency HAVING sum(amount)<>0) b",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(unbalanced, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn settlement_and_return_survive_lost_receipts_beside_a_remittance() {
    exercise(Ending::Returned).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_frees_only_unresolved_capacity_beside_a_remittance() {
    exercise(Ending::Cancelled).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_the_bank_returned_in_part_waits_for_a_person_and_is_not_sent_or_reversed_again() {
    exercise(Ending::ReturnedInPart).await;
}

pub(super) async fn linked_return(db: &Database, key: &str, amount: i64) -> i64 {
    sqlx::query_scalar(
        "WITH receipt AS (
           INSERT INTO pretend_bank_received_transfer
             (request_id, bank_decision, money_moved, amount, from_account, to_account)
           SELECT $2, 'ACCEPTED', true, $3, to_account, from_account
           FROM pretend_bank_received_transfer WHERE request_id = $1 RETURNING transaction_number
         ) INSERT INTO pretend_bank_return (original_number, return_number)
         SELECT o.transaction_number, receipt.transaction_number
         FROM pretend_bank_received_transfer o, receipt WHERE o.request_id = $1
         RETURNING return_number",
    )
    .bind(key)
    .bind(new_request_id())
    .bind(amount)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

async fn waits_after_a_partial_return(
    m: &Money,
    bank: &Database,
    bankledger: &Url,
    key: &str,
    payment_id: i64,
) {
    linked_return(bank, key, RETURNED_IN_PART).await;
    let restarted = async || {
        Delivery::new(
            other(m, "banking").await,
            Metrics::default(),
            bankledger.clone(),
            crate::support::business_zone(),
        )
        .unwrap()
        .with_simulated_returns(true)
    };
    let mut seen = Vec::new();
    for _ in 0..3 {
        expire(bank).await;
        while restarted().await.deliver_once().await.unwrap() {}
        let delivery = sqlx::query_as::<_, (String, bool, bool, bool, Option<i64>)>(
            "SELECT state, acknowledged_at IS NOT NULL, hold_acknowledged_at IS NOT NULL,
                    return_acknowledged_at IS NOT NULL, return_number
             FROM payout_movement_delivery WHERE attempt_key=$1",
        )
        .bind(key)
        .fetch_one(bank.pool())
        .await
        .unwrap();
        let ledger = sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM ledger_entry WHERE entry_key=$1),
                    (SELECT count(*) FROM ledger_entry WHERE entry_key=$2),
                    (SELECT count(*) FROM payout_return),
                    (SELECT count(*) FROM payout_evidence_hold)",
        )
        .bind(format!("confirmed:payout:{payment_id}"))
        .bind(format!("returned:payout:{payment_id}"))
        .fetch_one(m.database.pool())
        .await
        .unwrap();
        seen.push((delivery, ledger));
    }
    assert_eq!(
        seen,
        vec![(("HELD".to_owned(), true, true, false, None), (1, 0, 0, 1)); 3]
    );
}

async fn booked_once_and_returned_in_part(m: &Money, bank: &Database, key: &str) {
    let zone = crate::support::business_zone();
    let booked: Vec<OffsetDateTime> = sqlx::query_scalar(
        "SELECT received_at FROM pretend_bank_received_transfer ORDER BY received_at",
    )
    .fetch_all(bank.pool())
    .await
    .unwrap();
    let mut days: Vec<_> = booked
        .into_iter()
        .map(|at| zone.day_of(at).unwrap())
        .collect();
    days.dedup();
    let after = days.last().unwrap().next_day().unwrap();
    Clock::showing(bank, zone.clone(), after, Time::MIDNIGHT).await;
    let reader = PretendBank::new(other(m, "banking").await, zone);
    let mut of_the_payout = Vec::new();
    for day in days {
        let StatementAnswer::Issued(statement, _) =
            reader.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await
        else {
            panic!("the bank issues the statement of {day}");
        };
        of_the_payout.extend(
            statement
                .lines
                .into_iter()
                .filter(|line| line.request_id == key || line.amount > 0)
                .map(|line| line.amount),
        );
    }
    assert_eq!(of_the_payout, [-9700, RETURNED_IN_PART]);
    let sent: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_attempt),
                (SELECT count(*) FROM pretend_bank_received_transfer sent
                 JOIN pretend_bank_received_transfer payout ON payout.request_id=$1
                 WHERE sent.to_account=payout.to_account AND sent.money_moved)",
    )
    .bind(key)
    .fetch_one(bank.pool())
    .await
    .unwrap();
    assert_eq!(sent, (1, 1));
}

async fn expire(db: &Database) {
    sqlx::query("UPDATE payout_movement_delivery SET due_at=statement_timestamp()")
        .execute(db.pool())
        .await
        .unwrap();
}

async fn deliver_after_lost_reply(
    m: &Money,
    bank: &Database,
    bankledger: &Url,
    losses: &std::sync::atomic::AtomicUsize,
) {
    let sender = |connection| {
        Delivery::new(
            connection,
            Metrics::default(),
            bankledger.clone(),
            crate::support::business_zone(),
        )
        .unwrap()
        .with_simulated_returns(true)
    };
    assert!(
        sender(other(m, "banking").await)
            .deliver_once()
            .await
            .unwrap()
    );
    assert_eq!(losses.load(std::sync::atomic::Ordering::SeqCst) % 2, 1);
    expire(bank).await;
    sqlx::query("UPDATE payout_cancellation_delivery SET due_at=statement_timestamp()")
        .execute(bank.pool())
        .await
        .unwrap();
    let worker1 = sender(other(m, "banking").await);
    let worker2 = sender(other(m, "banking").await);
    let (one, two) = tokio::join!(worker1.deliver_once(), worker2.deliver_once());
    assert_ne!(one.unwrap(), two.unwrap());
    assert_eq!(losses.load(std::sync::atomic::Ordering::SeqCst) % 2, 0);
}
