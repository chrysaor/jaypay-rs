use std::time::Duration;

use axum::{Json, Router, routing::post};
use banking_service::{
    adapter::{bank::PretendBank, movement_delivery::Delivery},
    application::Bank,
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    Banking, Outcome, evidence_case::landed, new_request_id, observe, payment, record, registered,
    support,
};

async fn ready() -> (Banking, String, Value) {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    let number: i64 =
        sqlx::query_scalar("SELECT transaction_number FROM pretend_bank_received_transfer")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let receipt = json!({"paymentId":"10","merchantId":"1","accountId":"1","transactionNumber":number.to_string(),"attemptKey":key,"amount":5000,"currency":"KRW","outcome":"LANDED"});
    (banking, key, receipt)
}

async fn ledger(status: StatusCode) -> (Url, mpsc::UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = Router::new().route(
        "/ledger/payouts/movements",
        post(move |Json(body): Json<Value>| async move {
            tx.send(body).unwrap();
            status
        }),
    );
    (support::url(support::serve(server).await), rx)
}

fn worker(db: &Database, url: Url) -> Delivery {
    Delivery::new(
        db.clone(),
        Metrics::default(),
        url,
        crate::support::business_zone(),
    )
    .unwrap()
}

async fn status(db: &Database) -> String {
    sqlx::query_scalar("SELECT state FROM payout_movement_delivery")
        .fetch_one(db.pool())
        .await
        .unwrap()
}

async fn expire(db: &Database) {
    sqlx::query("UPDATE payout_movement_delivery SET due_at=statement_timestamp()")
        .execute(db.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn only_the_same_proof_reaches_the_ledger_after_an_unavailable_reply() {
    let (banking, _, receipt) = ready().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut requests) = ledger(StatusCode::SERVICE_UNAVAILABLE).await;
    let first = worker(db, base);
    assert!(first.deliver_once().await.unwrap());
    assert_eq!(requests.try_recv().unwrap(), receipt);
    assert_eq!(status(db).await, "PENDING");
    let (base, mut requests) = ledger(StatusCode::OK).await;
    let next = worker(&peer, base);
    assert!(!next.deliver_once().await.unwrap());
    expire(db).await;
    let (one, two) = tokio::join!(next.deliver_once(), next.deliver_once());
    assert_ne!(one.unwrap(), two.unwrap());
    assert_eq!(requests.try_recv().unwrap(), receipt);
    assert!(requests.try_recv().is_err());
    assert_eq!(status(db).await, "ACKNOWLEDGED");
    assert!(!next.deliver_once().await.unwrap());
    let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM pretend_bank_received_transfer),(SELECT count(*) FROM bank_transfer)").fetch_one(db.pool()).await.unwrap();
    assert_eq!(counts, (1, 0));
}

pub(super) async fn delayed(
    route: &'static str,
) -> (
    Url,
    mpsc::UnboundedReceiver<(Value, tokio::sync::oneshot::Sender<StatusCode>)>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let server = Router::new().route(
        route,
        post(move |Json(body): Json<Value>| async move {
            let (reply, answer) = tokio::sync::oneshot::channel();
            tx.send((body, reply)).unwrap();
            answer.await.unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
        }),
    );
    (support::url(support::serve(server).await), rx)
}

#[tokio::test]
async fn a_crash_after_submit_leaves_the_same_proof_for_another_instance() {
    let (banking, _, receipt) = ready().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed("/ledger/payouts/movements").await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (payload, unanswered) = tokio::time::timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(payload, receipt);
    sending.abort();
    assert!(sending.await.unwrap_err().is_cancelled());
    drop(unanswered);
    let (base, mut requests) = ledger(StatusCode::CONFLICT).await;
    let next = worker(&peer, base);
    assert!(!next.deliver_once().await.unwrap());
    expire(db).await;
    assert!(next.deliver_once().await.unwrap());
    assert_eq!(requests.try_recv().unwrap(), receipt);
    assert_eq!(status(db).await, "HELD");
    expire(db).await;
    assert!(next.deliver_once().await.unwrap());
    assert!(requests.try_recv().is_err());
    assert!(!next.deliver_once().await.unwrap());
}

#[tokio::test]
async fn disagreement_arriving_during_a_post_outlives_the_successful_response() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    let (base, mut incoming) = delayed("/ledger/payouts/movements").await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (_, reply) = tokio::time::timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        observe(db, &payment(&key), Some(&super::BankLookup::Cancelled))
            .await
            .unwrap()
    );
    reply.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());
    assert_eq!(status(db).await, "HELD");
}

#[tokio::test]
async fn a_late_contradiction_survives_an_earlier_acknowledgement() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_ok());
    assert!(
        observe(db, &payment(&key), Some(&super::BankLookup::Cancelled))
            .await
            .unwrap()
    );
    assert_eq!(status(db).await, "HELD");
    let acknowledged: bool =
        sqlx::query_scalar("SELECT acknowledged_at IS NOT NULL FROM payout_movement_delivery")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert!(acknowledged);
    let (base, mut holds) = delayed("/ledger/payouts/evidence-holds").await;
    let peer = worker(db, base);
    let send = tokio::spawn(async move { peer.deliver_once().await });
    let (sent, reply) = tokio::time::timeout(Duration::from_secs(5), holds.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent["attemptKey"], key);
    reply.send(StatusCode::OK).unwrap();
    assert!(send.await.unwrap().unwrap());
    let acks:(bool,bool) = sqlx::query_as("SELECT acknowledged_at IS NOT NULL,hold_acknowledged_at IS NOT NULL FROM payout_movement_delivery").fetch_one(db.pool()).await.unwrap();
    assert_eq!(acks, (true, true));
    assert_eq!(status(db).await, "HELD");
    assert!(
        observe(db, &payment(&key), Some(&super::BankLookup::Cancelled))
            .await
            .unwrap()
    );
    expire(db).await;
    assert!(!delivery.deliver_once().await.unwrap());
}

#[tokio::test]
async fn a_conflicting_bank_answer_prevents_the_first_submission() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    assert!(
        observe(db, &payment(&key), Some(&super::BankLookup::Cancelled))
            .await
            .unwrap()
    );
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    assert!(delivery.deliver_once().await.unwrap());
    assert_eq!(status(db).await, "HELD");
    assert!(incoming.try_recv().is_err());
}

#[tokio::test]
async fn a_redirect_cannot_forward_the_proof_or_acknowledge_it() {
    let (banking, _, _) = ready().await;
    let db = &banking.database;
    let (other, mut incoming) = ledger(StatusCode::OK).await;
    let url = other.join("/ledger/payouts/movements").unwrap();
    let server = Router::new().route(
        "/ledger/payouts/movements",
        post(move || async move { axum::response::Redirect::temporary(url.as_str()) }),
    );
    let delivery = worker(db, support::url(support::serve(server).await));
    assert!(delivery.deliver_once().await.unwrap());
    assert_eq!(status(db).await, "PENDING");
    assert!(incoming.try_recv().is_err());
}

#[tokio::test]
async fn a_late_success_cannot_finish_the_next_instances_lease() {
    let (banking, _, receipt) = ready().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed("/ledger/payouts/movements").await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (payload, reply) = tokio::time::timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(payload, receipt);
    expire(db).await;
    let (base, mut requests) = ledger(StatusCode::SERVICE_UNAVAILABLE).await;
    let next = worker(&peer, base);
    assert!(next.deliver_once().await.unwrap());
    assert_eq!(requests.try_recv().unwrap(), receipt);
    reply.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());
    assert_eq!(status(db).await, "PENDING");
}

#[tokio::test]
async fn a_changed_transaction_number_is_never_substituted_on_retry() {
    let (banking, _, receipt) = ready().await;
    let db = &banking.database;
    let (base, mut incoming) = ledger(StatusCode::SERVICE_UNAVAILABLE).await;
    let first = worker(db, base);
    assert!(first.deliver_once().await.unwrap());
    assert_eq!(incoming.try_recv().unwrap(), receipt);
    sqlx::query(
        "UPDATE pretend_bank_received_transfer SET transaction_number = transaction_number + 1",
    )
    .execute(db.pool())
    .await
    .unwrap();
    expire(db).await;
    assert!(first.deliver_once().await.unwrap());
    assert_eq!(status(db).await, "HELD");
    assert!(incoming.try_recv().is_err());
    let kept: i64 = sqlx::query_scalar("SELECT transaction_number FROM payout_movement_delivery")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(receipt["transactionNumber"], kept.to_string());
}

#[tokio::test]
async fn an_unavailable_delivery_store_rolls_back_the_landed_observation() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE payout_movement_delivery ADD CONSTRAINT fail_delivery CHECK (false)")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.is_err());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_evidence")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn a_booking_correction_holds_acknowledged_evidence_even_if_the_bank_still_says_landed() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    assert!(delivery.deliver_once().await.unwrap());
    assert_eq!(status(db).await, "ACKNOWLEDGED");
    assert!(incoming.try_recv().is_ok());
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    bank.correct_booking(&key, Some(4500)).await;
    assert_eq!(status(db).await, "HELD");
    let answer = bank.inquire(&key).await.unwrap();
    assert_eq!(answer.name(), "LANDED");
    assert!(observe(db, &payment(&key), Some(&answer)).await.unwrap());
    assert_eq!(status(db).await, "HELD");
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_err());
    assert!(!delivery.deliver_once().await.unwrap());
}

#[tokio::test]
async fn a_repeat_observation_checks_the_previously_acknowledged_proof() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_ok());
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    let answer = bank.inquire(&key).await.unwrap();
    assert!(observe(db, &payment(&key), Some(&answer)).await.unwrap());
    assert_eq!(status(db).await, "ACKNOWLEDGED");
    sqlx::query(
        "UPDATE pretend_bank_received_transfer SET transaction_number = transaction_number + 1",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert!(observe(db, &payment(&key), Some(&answer)).await.unwrap());
    assert_eq!(status(db).await, "HELD");
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_err());
    assert!(!delivery.deliver_once().await.unwrap());
}

#[tokio::test]
async fn a_blocked_correction_cannot_miss_a_concurrent_first_observation() {
    let banking = registered().await;
    let db = &banking.database;
    let key = new_request_id();
    let attempt = payment(&key);
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    let answer = bank.inquire(&key).await.unwrap();
    let mut barrier = db.begin().await.unwrap();
    sqlx::query("SELECT transaction_number FROM pretend_bank_received_transfer FOR UPDATE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let correction = bank.correct_booking(&key, Some(4500));
    tokio::pin!(correction);
    let waiting = async {
        loop {
            let blocked:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))").fetch_one(&mut *barrier).await.unwrap();
            if blocked {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        ()=&mut correction=>panic!("correction did not wait for the bank row"),
        guarded=tokio::time::timeout(Duration::from_secs(5),waiting)=>guarded.unwrap(),
    }
    let peer = banking.postgres.database().await;
    let observation = observe(&peer, &attempt, Some(&answer));
    tokio::pin!(observation);
    let blocked = async {
        loop {
            let waiting:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_locks a JOIN pg_locks b ON a.pid = ANY(pg_blocking_pids(b.pid)) WHERE NOT a.granted AND NOT b.granted AND pg_backend_pid() = ANY(pg_blocking_pids(a.pid)))").fetch_one(&mut *barrier).await.unwrap();
            if waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    let observed = tokio::select! {
        result=&mut observation=>{
            assert!(result.unwrap());
            assert!(delivery.deliver_once().await.unwrap());
            assert_eq!(status(db).await,"ACKNOWLEDGED");
            true
        },
        guarded=tokio::time::timeout(Duration::from_secs(5),blocked)=>{
            guarded.unwrap();
            false
        }
    };
    barrier.commit().await.unwrap();
    correction.await;
    if !observed {
        assert!(observation.await.unwrap());
        assert!(delivery.deliver_once().await.unwrap());
    }
    assert_eq!(status(db).await, "HELD");
    assert!(incoming.try_recv().is_err());
}

async fn held() -> (Banking, Value) {
    let (banking, key, _) = ready().await;
    assert!(
        observe(
            &banking.database,
            &payment(&key),
            Some(&super::BankLookup::Cancelled)
        )
        .await
        .unwrap()
    );
    let hold = json!({"paymentId":"10","merchantId":"1","accountId":"1","attemptKey":key,"amount":5000,"currency":"KRW"});
    (banking, hold)
}

#[tokio::test]
async fn only_an_empty_ok_acknowledges_a_hold_without_resending_money() {
    let (banking, expected) = held().await;
    let db = &banking.database;
    for (status_code, body) in [
        (StatusCode::NOT_FOUND, ""),
        (StatusCode::CONFLICT, ""),
        (StatusCode::OK, "unexpected"),
        (StatusCode::OK, ""),
    ] {
        let (tx, mut incoming) = mpsc::unbounded_channel();
        let server = Router::new().route(
            "/ledger/payouts/evidence-holds",
            post(
                move |headers: axum::http::HeaderMap, Json(payload): Json<Value>| async move {
                    assert_eq!(headers["x-jaypay-service"], banking_service::NAME);
                    tx.send(payload).unwrap();
                    (status_code, body)
                },
            ),
        );
        let delivery = worker(db, support::url(support::serve(server).await));
        assert!(delivery.deliver_once().await.unwrap());
        assert_eq!(incoming.try_recv().unwrap(), expected);
        assert_eq!(status(db).await, "HELD");
        assert!(!delivery.deliver_once().await.unwrap());
        expire(db).await;
    }
    let (base, mut requests) = ledger(StatusCode::OK).await;
    assert!(!worker(db, base).deliver_once().await.unwrap());
    assert!(requests.try_recv().is_err());
    let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM pretend_bank_received_transfer),(SELECT count(*) FROM bank_transfer)").fetch_one(db.pool()).await.unwrap();
    assert_eq!(counts, (1, 0));
}

#[tokio::test]
async fn another_instance_replays_the_hold_after_a_crash_and_fences_a_stale_success() {
    let (banking, hold) = held().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut requests) = delayed("/ledger/payouts/evidence-holds").await;
    let first = worker(db, base.clone());
    let next = worker(&peer, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (body, lost) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body, hold);
    sending.abort();
    assert!(sending.await.unwrap_err().is_cancelled());
    drop(lost);
    assert!(!next.deliver_once().await.unwrap());
    expire(db).await;
    let second = next.clone();
    let sending = tokio::spawn(async move { second.deliver_once().await });
    let (body, stale) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body, hold);
    expire(db).await;
    let third = next.clone();
    let latest = tokio::spawn(async move { third.deliver_once().await });
    let (body, reply) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body, hold);
    stale.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());
    reply.send(StatusCode::CONFLICT).unwrap();
    assert!(latest.await.unwrap().unwrap());
    let acks:(bool,bool) = sqlx::query_as("SELECT acknowledged_at IS NOT NULL,hold_acknowledged_at IS NOT NULL FROM payout_movement_delivery").fetch_one(db.pool()).await.unwrap();
    assert_eq!(acks, (false, false));
    assert_eq!(status(db).await, "HELD");
    assert!(!next.deliver_once().await.unwrap());
}

#[tokio::test]
async fn a_hold_redirect_does_not_forward_the_attempt_or_acknowledge_the_hold() {
    let (banking, _) = held().await;
    let db = &banking.database;
    let (other, mut incoming) = ledger(StatusCode::OK).await;
    let url = other.join("/ledger/payouts/movements").unwrap();
    let server = Router::new().route(
        "/ledger/payouts/evidence-holds",
        post(move || async move { axum::response::Redirect::temporary(url.as_str()) }),
    );
    let delivery = worker(db, support::url(support::serve(server).await));
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_err());
    expire(db).await;
    assert!(delivery.deliver_once().await.unwrap());
}

#[tokio::test]
async fn old_held_rows_are_not_queued_by_the_upgrade_or_a_repeat() {
    let postgres = super::Postgres::start().await;
    let db = postgres.database().await;
    let mut connection = db.pool().acquire().await.unwrap();
    postgres
        .migrations()
        .run_to(18, &mut *connection)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid)
         VALUES (1,'1','KB bank','100-1',true);
         INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by)
         VALUES ('1',NULL,1,'MEMBER')",
    ).execute(&mut *connection).await.unwrap();
    drop(connection);
    let key = new_request_id();
    let attempt = payment(&key);
    let inserted = sqlx::query(super::PAYOUT)
        .bind(&key)
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(inserted.rows_affected(), 1);
    sqlx::query("INSERT INTO payout_movement_delivery (attempt_key,state) VALUES ($1,'HELD')")
        .bind(&key)
        .execute(db.pool())
        .await
        .unwrap();
    db.migrate(postgres.migrations()).await.unwrap();
    assert!(
        observe(&db, &attempt, Some(&super::BankLookup::Cancelled))
            .await
            .unwrap()
    );
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    assert!(!worker(&db, base).deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_err());
    assert_eq!(status(&db).await, "HELD");
}

#[tokio::test]
async fn a_hold_waiting_for_a_receiver_does_not_block_another_movement() {
    let (banking, _) = held().await;
    let db = &banking.database;
    let key = new_request_id();
    let mut attempt = payment(&key);
    attempt.payment_id += 1;
    assert_eq!(record(db, &attempt).await.unwrap(), Outcome::Recorded);
    landed(&banking, &attempt).await;
    let answer = PretendBank::new(db.clone(), crate::support::business_zone())
        .inquire(&key)
        .await
        .unwrap();
    assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    let (base, mut incoming) = ledger(StatusCode::OK).await;
    let delivery = worker(db, base);
    assert!(delivery.deliver_once().await.unwrap());
    assert!(incoming.try_recv().is_err());
    assert!(delivery.deliver_once().await.unwrap());
    assert_eq!(incoming.try_recv().unwrap()["attemptKey"], key);
    assert!(!delivery.deliver_once().await.unwrap());
}

async fn linked_return(db: &Database, key: &str, amount: i64) -> i64 {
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

#[tokio::test]
async fn a_linked_return_is_delivered_only_after_confirmation_and_retries_the_same_proof() {
    let (banking, key, mut receipt) = ready().await;
    let db = &banking.database;
    let number = linked_return(db, &key, 5000).await;
    let (base, mut movements) = ledger(StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(movements.try_recv().unwrap(), receipt);
    assert!(!sender.deliver_once().await.unwrap());
    receipt["returnNumber"] = number.to_string().into();
    receipt["outcome"] = "RETURNED".into();
    for code in [StatusCode::SERVICE_UNAVAILABLE, StatusCode::OK] {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let server = Router::new().route(
            "/ledger/payouts/returns",
            post(move |Json(body): Json<Value>| async move {
                tx.send(body).unwrap();
                code
            }),
        );
        let peer = banking.postgres.database().await;
        let delivery =
            worker(&peer, support::url(support::serve(server).await)).with_simulated_returns(true);
        expire(db).await;
        assert!(delivery.deliver_once().await.unwrap());
        assert_eq!(rx.try_recv().unwrap(), receipt);
        assert!(!delivery.deliver_once().await.unwrap());
    }
    expire(db).await;
    assert_eq!(status(db).await, "ACKNOWLEDGED");
    let returned: String = sqlx::query_scalar(
        "SELECT request_id FROM pretend_bank_received_transfer WHERE transaction_number = $1",
    )
    .bind(number)
    .fetch_one(db.pool())
    .await
    .unwrap();
    PretendBank::new(db.clone(), crate::support::business_zone())
        .correct_booking(&returned, Some(4999))
        .await;
    assert_eq!(status(db).await, "HELD");
}

#[tokio::test]
async fn a_partial_linked_return_is_held_without_a_reversal() {
    let (banking, key, _) = ready().await;
    let db = &banking.database;
    let (base, mut movements) = ledger(StatusCode::OK).await;
    let sender = worker(db, base).with_simulated_returns(true);
    assert!(sender.deliver_once().await.unwrap());
    movements.try_recv().unwrap();
    linked_return(db, &key, 4999).await;
    expire(db).await;
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(status(db).await, "HELD");
    assert!(movements.try_recv().is_err());
}
