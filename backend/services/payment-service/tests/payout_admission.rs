mod support;

use payment_service::failpoints::{
    ACTION_AFTER_NOTE, ACTION_BEFORE_NOTE, ASK_BEFORE_NOTE, SETTLEMENT_BEFORE_ACCOUNT,
    SETTLEMENT_BEFORE_RECORD,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const ACCOUNT: (&str, &str) = ("jay-bank", "100-1");
const STAFF: &str = "operator-1";
const MANAGER: &str = "manager-kim";
const STOP_BY_STAFF: &str = "INSERT INTO payout_stop (reason, stopped_at, cause, stopped_by, reason_code) \
     VALUES ('a bank holiday', now(), 'STAFF', 'manager-lee', 'OTHER') ON CONFLICT DO NOTHING";
const LIFT: &str = r#"{"reasonCode":"OTHER","reason":"the holiday is over"}"#;

fn every_payout_is_stopped_at(service: &Payment, point: &'static str) {
    let pool = service.database.pool().clone();
    let runtime = tokio::runtime::Handle::current();
    fail_parallel::cfg_callback(service.payments.failpoints(), point, move || {
        tokio::task::block_in_place(|| {
            runtime.block_on(async {
                sqlx::query(STOP_BY_STAFF).execute(&pool).await.unwrap();
            })
        });
    })
    .unwrap();
}

fn no_longer_at(service: &Payment, point: &'static str) {
    fail_parallel::remove(service.payments.failpoints(), point);
}

async fn act(service: &Payment, path: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank confirmed it by phone", "reference": "BANK-STATEMENT-686"})),
        )
        .await
}

async fn last_payout_of(service: &Payment, payment: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1",
    )
    .bind(payment)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn payout_started(service: &Payment, payment: i64) -> bool {
    sqlx::query_scalar("SELECT payout_started_at IS NOT NULL FROM payment WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn actions_noted(service: &Payment) -> i64 {
    service.count("SELECT count(*) FROM review_action").await
}

async fn attempts_of(service: &Payment, payment: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM payout_payment WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_written_after_a_run_read_what_to_pay_keeps_the_run_from_starting_a_payout() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let payment = service.paid(&merchant, 9700).await;
    every_payout_is_stopped_at(&service, SETTLEMENT_BEFORE_ACCOUNT);

    service.settle().await;
    no_longer_at(&service, SETTLEMENT_BEFORE_ACCOUNT);

    assert_eq!(service.jaypay.with(|ledger| ledger.reconciliation_reads), 1);
    assert!(service.jaypay.recorded().is_empty());
    assert!(service.jaypay.asked_ids().is_empty());
    assert!(!payout_started(&service, payment).await);
    assert_eq!(service.status_of(payment).await, "PAID");

    let (lifted, answer) = service.lift(Some(MANAGER), LIFT).await;
    service.settle().await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_that_started_and_was_not_sent_waits_while_a_stop_written_after_it_is_in_force() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let payment = service.paid(&merchant, 9700).await;
    let failpoints = service.payments.failpoints();
    fail_parallel::cfg(failpoints.clone(), SETTLEMENT_BEFORE_RECORD, "panic").unwrap();
    let payments = service.payments.clone();
    let died = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
    fail_parallel::remove(failpoints, SETTLEMENT_BEFORE_RECORD);
    assert!(died.is_err_and(|death| death.is_panic()));
    assert!(payout_started(&service, payment).await);
    every_payout_is_stopped_at(&service, SETTLEMENT_BEFORE_ACCOUNT);

    service.settle().await;
    no_longer_at(&service, SETTLEMENT_BEFORE_ACCOUNT);

    assert!(service.jaypay.recorded().is_empty());
    assert!(service.jaypay.asked_ids().is_empty());
    assert_eq!(attempts_of(&service, payment).await, 0);
    assert_eq!(service.status_of(payment).await, "PAID");

    let (lifted, answer) = service.lift(Some(MANAGER), LIFT).await;
    service.settle().await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_written_after_the_ledger_was_read_keeps_a_person_from_asking_the_bank_again() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let payment = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
    let payout = last_payout_of(&service, payment).await;
    every_payout_is_stopped_at(&service, ASK_BEFORE_NOTE);

    let (refused, answer) = act(&service, &format!("/settlement/payouts/{payout}/ask-again")).await;
    no_longer_at(&service, ASK_BEFORE_NOTE);

    assert_eq!(refused, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUTS_STOPPED");
    assert_eq!(actions_noted(&service).await, 0);
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(service.status_of(payment).await, "PAID");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_written_after_the_ledger_was_read_keeps_a_person_from_sending_a_new_attempt() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let payment = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.clear());
    let refused_payout = last_payout_of(&service, payment).await;
    every_payout_is_stopped_at(&service, ACTION_BEFORE_NOTE);

    let (refused, answer) = act(
        &service,
        &format!("/settlement/payouts/{refused_payout}/new-attempt"),
    )
    .await;
    no_longer_at(&service, ACTION_BEFORE_NOTE);

    assert_eq!(refused, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUTS_STOPPED");
    assert_eq!(actions_noted(&service).await, 0);
    assert_eq!(attempts_of(&service, payment).await, 1);
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert!(
        service
            .jaypay
            .sent()
            .iter()
            .all(|sent| !sent.ends_with("SUCCEEDED"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_written_after_the_ledger_was_read_keeps_a_person_from_settling_a_payment_again() {
    for point in [ACTION_BEFORE_NOTE, ACTION_AFTER_NOTE] {
        let service = Payment::start().await;
        let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
        let payment = service.paid(&merchant, 9700).await;
        service.jaypay.with(|ledger| {
            ledger
                .ledger_refusing_with
                .insert(merchant.clone(), "PAYMENT_DEBIT_NOT_IN_LEDGER".to_owned())
        });
        service.settle().await;
        service
            .jaypay
            .with(|ledger| ledger.ledger_refusing_with.clear());
        let recorded_before = service.jaypay.recorded().len();
        every_payout_is_stopped_at(&service, point);

        let (status, answer) = act(
            &service,
            &format!("/settlement/unpaid-payments/{payment}/settle-again"),
        )
        .await;
        no_longer_at(&service, point);

        if point == ACTION_BEFORE_NOTE {
            assert_eq!(status, StatusCode::CONFLICT, "{answer}");
            assert_eq!(error(&answer), "PAYOUTS_STOPPED");
            assert_eq!(actions_noted(&service).await, 0);
        } else {
            assert_eq!(status, StatusCode::OK, "{answer}");
            assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
        }
        assert_eq!(service.jaypay.recorded().len(), recorded_before, "{point}");
        assert!(service.jaypay.asked_ids().is_empty(), "{point}");
        assert_eq!(service.status_of(payment).await, "PAID", "{point}");
    }
}
