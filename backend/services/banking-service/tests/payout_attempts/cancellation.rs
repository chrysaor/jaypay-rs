use super::super::{delivery::delayed, observe, payment};
use super::{
    INQUIRE, PREPARE, Simulator, counts, evidence, preparation, register, registered, support,
};
use axum::{Json, Router, routing::post};
use banking_service::{
    adapter::{bank::PretendBank, movement_delivery::Delivery},
    application::Bank,
    domain::{BankDecision, BankLookup},
};
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::timeout};

const CANCEL: &str = "/ledger/payouts/cancellations";
const HOLD: &str = "/ledger/payouts/evidence-holds";
const ATTEMPT: &str = "settlement-10";

async fn processing() -> (support::Banking, Simulator, Value) {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    let account = register(&banking, "100-1-processing").await;
    let body = preparation(10, account);
    assert_eq!(
        simulator.request(PREPARE, &body).await,
        StatusCode::ACCEPTED
    );
    (banking, simulator, body)
}

async fn confirmed() -> (support::Banking, Value) {
    let (banking, simulator, mut body) = processing().await;
    let db = &banking.database;
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    assert_eq!(bank.cancel(ATTEMPT).await, Some(BankLookup::Cancelled));
    let inquiry = json!({"attemptKey":body["attemptKey"]});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(evidence(&banking, 10).await, ["NO_ANSWER", "CANCELLED"]);
    let number:i64 = sqlx::query_scalar("SELECT transaction_number FROM pretend_bank_received_transfer WHERE cancelled AND NOT money_moved").fetch_one(db.pool()).await.unwrap();
    body["transactionNumber"] = number.to_string().into();
    body["outcome"] = "CANCELLED".into();
    (banking, body)
}

async fn ledger(route: &'static str, status: StatusCode) -> (Url, mpsc::UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let ledger = Router::new().route(
        route,
        post(move |Json(payload): Json<Value>| async move {
            tx.send(payload).unwrap();
            status
        }),
    );
    (support::url(support::serve(ledger).await), rx)
}

fn worker(db: &Database, base: Url) -> Delivery {
    Delivery::new(
        db.clone(),
        Metrics::default(),
        base,
        crate::support::business_zone(),
    )
    .unwrap()
    .with_simulated_returns(true)
}

async fn state(db: &Database) -> (String, bool, bool) {
    sqlx::query_as("SELECT state, acknowledged_at IS NOT NULL, hold_acknowledged_at IS NOT NULL FROM payout_cancellation_delivery").fetch_one(db.pool()).await.unwrap()
}

async fn expire(db: &Database) {
    sqlx::query("UPDATE payout_cancellation_delivery SET due_at=statement_timestamp()")
        .execute(db.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_confirmed_cancellation_reaches_money_with_the_original_grant() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let disabled = Delivery::new(
        db.clone(),
        Metrics::default(),
        base.clone(),
        crate::support::business_zone(),
    )
    .unwrap();
    assert!(!disabled.deliver_once().await.unwrap());
    let sender = worker(db, base);
    assert!(
        sender.deliver_once().await.unwrap(),
        "confirmed cancellation never scheduled for delivery"
    );
    assert_eq!(rx.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    assert!(!sender.deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
    assert_eq!(counts(&banking).await, (0, 1, 2, 0));
}

#[tokio::test]
async fn neither_uncertainty_nor_a_cancellation_answer_without_a_matching_booking_releases_money() {
    let (banking, simulator, body) = processing().await;
    let db = &banking.database;
    let inquiry = json!({"attemptKey":ATTEMPT});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    let mut attempt = payment(ATTEMPT);
    attempt.account_id = body["accountId"].as_str().unwrap().parse().unwrap();
    assert!(
        observe(db, &attempt, Some(&BankLookup::NeverReceived))
            .await
            .unwrap()
    );
    assert_eq!(
        evidence(&banking, 10).await,
        ["NO_ANSWER", "STILL_PROCESSING", "NEVER_RECEIVED"]
    );
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(!sender.deliver_once().await.unwrap());
    assert!(
        observe(db, &attempt, Some(&BankLookup::Cancelled))
            .await
            .unwrap()
    );
    sender.deliver_once().await.unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(counts(&banking).await, (0, 1, 4, 0));
}

#[tokio::test]
async fn a_failed_enqueue_rolls_back_the_observation_and_two_inquiries_recover_one_delivery() {
    let (banking, simulator, _) = processing().await;
    let db = &banking.database;
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    assert_eq!(bank.cancel(ATTEMPT).await, Some(BankLookup::Cancelled));
    let inquiry = json!({"attemptKey":ATTEMPT});
    sqlx::query(
        "ALTER TABLE payout_cancellation_delivery ADD CONSTRAINT unavailable CHECK (false)",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert!(simulator.request(INQUIRE, &inquiry).await.is_server_error());
    assert_eq!(evidence(&banking, 10).await, ["NO_ANSWER"]);
    sqlx::query("ALTER TABLE payout_cancellation_delivery DROP CONSTRAINT unavailable")
        .execute(db.pool())
        .await
        .unwrap();
    let replies = tokio::join!(
        simulator.request(INQUIRE, &inquiry),
        simulator.request(INQUIRE, &inquiry)
    );
    assert_eq!(replies, (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payout_cancellation_delivery WHERE state='PENDING'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn a_crash_after_submit_and_two_replicas_retry_the_same_proof_once() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed(CANCEL).await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (proof, lost) = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof, body);
    sending.abort();
    assert!(sending.await.unwrap_err().is_cancelled());
    drop(lost);
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let one = worker(db, base.clone());
    let two = worker(&peer, base);
    assert!(!two.deliver_once().await.unwrap());
    expire(db).await;
    let (left, right) = tokio::join!(one.deliver_once(), two.deliver_once());
    assert_ne!(left.unwrap(), right.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    assert!(rx.try_recv().is_err());
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    assert_eq!(counts(&banking).await, (0, 1, 2, 0));
}

#[tokio::test]
async fn a_different_transaction_number_on_retry_never_replaces_the_original() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::SERVICE_UNAVAILABLE).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("PENDING".into(), false, false));
    sqlx::query(
        "UPDATE pretend_bank_received_transfer SET transaction_number = transaction_number + 1",
    )
    .execute(db.pool())
    .await
    .unwrap();
    expire(db).await;
    assert!(sender.deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
    assert_eq!(state(db).await, ("HELD".into(), false, false));
    let pinned: i64 =
        sqlx::query_scalar("SELECT transaction_number FROM payout_cancellation_delivery")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(body["transactionNumber"], pinned.to_string());
}

async fn contradict(db: &Database, body: &Value) {
    let mut attempt = payment(ATTEMPT);
    attempt.account_id = body["accountId"].as_str().unwrap().parse().unwrap();
    let landed = BankLookup::Received {
        decision: BankDecision::Accepted,
        money_moved: true,
    };
    assert!(observe(db, &attempt, Some(&landed)).await.unwrap());
}

#[tokio::test]
async fn a_concurrent_landed_answer_survives_a_successful_cancellation_response() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut incoming) = delayed(CANCEL).await;
    let sender = worker(db, base);
    let sending = tokio::spawn(async move { sender.deliver_once().await });
    let (proof, reply) = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof, body);
    timeout(Duration::from_secs(5), contradict(db, &body))
        .await
        .unwrap();
    reply.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());
    assert_eq!(state(db).await, ("HELD".into(), false, false));
}

#[tokio::test]
async fn a_contradiction_after_acknowledgement_retries_only_the_hold() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    contradict(db, &body).await;
    assert_eq!(state(db).await, ("HELD".into(), true, false));
    for code in [StatusCode::SERVICE_UNAVAILABLE, StatusCode::OK] {
        let (base, mut holds) = ledger(HOLD, code).await;
        let peer = worker(db, base);
        assert!(peer.deliver_once().await.unwrap());
        assert_eq!(
            holds.try_recv().unwrap(),
            json!({"paymentId":"10","merchantId":"1","accountId":body["accountId"],"attemptKey":ATTEMPT,"amount":5000,"currency":"KRW"})
        );
        assert_eq!(state(db).await, ("HELD".into(), true, code.is_success()));
        assert!(!peer.deliver_once().await.unwrap());
        expire(db).await;
    }
    contradict(db, &body).await;
    assert!(!sender.deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
    assert_eq!(counts(&banking).await, (0, 1, 4, 0));
}

#[tokio::test]
async fn a_legacy_attempt_without_the_original_versions_cannot_release_money() {
    let (banking, simulator, _) = processing().await;
    let db = &banking.database;
    sqlx::query("UPDATE payout_attempt SET control_incarnation=NULL, control_revision=NULL, obligation_revision=NULL").execute(db.pool()).await.unwrap();
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    assert_eq!(bank.cancel(ATTEMPT).await, Some(BankLookup::Cancelled));
    let inquiry = json!({"attemptKey":ATTEMPT});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(evidence(&banking, 10).await, ["NO_ANSWER", "CANCELLED"]);
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    assert!(!worker(db, base).deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn another_control_revision_cannot_authorize_the_pinned_cancellation() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    sqlx::query("UPDATE payout_attempt SET control_revision=control_revision+1")
        .execute(db.pool())
        .await
        .unwrap();
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    assert!(worker(db, base).deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
    assert_eq!(state(db).await, ("HELD".into(), false, false));
    let revision: i64 =
        sqlx::query_scalar("SELECT control_revision FROM payout_cancellation_delivery")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(body["controlRevision"], revision);
}

#[tokio::test]
async fn a_changed_booking_after_acknowledgement_is_rechecked_without_another_inquiry() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    sqlx::query("UPDATE pretend_bank_received_transfer SET amount=amount+1")
        .execute(db.pool())
        .await
        .unwrap();
    expire(db).await;
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(state(db).await, ("HELD".into(), true, false));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_late_success_cannot_acknowledge_another_workers_lease() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed(CANCEL).await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (proof, reply) = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof, body);
    expire(db).await;
    let (base, mut rx) = ledger(CANCEL, StatusCode::SERVICE_UNAVAILABLE).await;
    assert!(worker(&peer, base).deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    reply.send(StatusCode::OK).unwrap();
    assert!(sending.await.unwrap().unwrap());
    assert_eq!(state(db).await, ("PENDING".into(), false, false));
}

#[tokio::test]
async fn a_due_recheck_does_not_delay_the_next_pending_cancellation() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    expire(db).await;
    let simulator = Simulator::start(&banking, None).await;
    let account = body["accountId"].as_str().unwrap().parse().unwrap();
    let second = preparation(11, account);
    assert_eq!(
        simulator.request(PREPARE, &second).await,
        StatusCode::ACCEPTED
    );
    let bank = PretendBank::new(db.clone(), crate::support::business_zone());
    assert_eq!(
        bank.cancel("settlement-11").await,
        Some(BankLookup::Cancelled)
    );
    let inquiry = json!({"attemptKey":second["attemptKey"]});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    assert!(
        sender.deliver_once().await.unwrap(),
        "older recheck delayed pending cancellation"
    );
    assert_eq!(rx.try_recv().unwrap()["attemptKey"], second["attemptKey"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_healthy_recheck_keeps_the_worker_draining_without_resubmitting() {
    let (banking, body) = confirmed().await;
    let db = &banking.database;
    let (base, mut rx) = ledger(CANCEL, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert_eq!(rx.try_recv().unwrap(), body);
    expire(db).await;
    assert!(
        sender.deliver_once().await.unwrap(),
        "healthy recheck put the worker to sleep"
    );
    assert!(!sender.deliver_once().await.unwrap());
    assert!(rx.try_recv().is_err());
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
}
