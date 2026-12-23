mod support;

use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::Refunds,
    domain::{RefundAttempt, RefundLineActivation, RefundLineMode, RefundLineWaits},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id};
use uuid::Uuid;

const PRICE: i64 = 10_000;
const FEE: i64 = 250;
const AS_ASKED: &str = "/ledger/refunds";
const DECIDED: &str = "/ledger/refund-decisions";

async fn where_the_ledger_does_not_decide_refunds() -> Payment {
    let service = Payment::start().await;
    sqlx::query("UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL")
        .execute(service.database.pool())
        .await
        .unwrap();
    service
}

struct Paid {
    merchant: String,
    credential: String,
    payment_id: i64,
}

async fn paid(service: &Payment) -> Paid {
    let payer = service.jaypay.member_with_balance(100_000);
    let merchant = service
        .jaypay
        .merchant_with_account("KB", &account_number());
    let answer = service
        .pay(&payment(
            &request_id(),
            &payer,
            &merchant,
            &PRICE.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    assert_eq!(answer["fee"], FEE, "{answer}");
    let (status, issued) = service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    Paid {
        merchant,
        credential: issued["key"].as_str().unwrap().to_owned(),
        payment_id: answer["paymentId"].as_i64().unwrap(),
    }
}

fn account_number() -> String {
    format!("acct-{}", Uuid::new_v4().simple())
}

fn idempotency() -> String {
    Uuid::new_v4().to_string()
}

async fn refunded(paid: &Paid, service: &Payment, body: Value) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid.payment_id
                ))
                .bearer_auth(&paid.credential)
                .header("Idempotency-Key", idempotency())
                .json(&body),
        )
        .await
}

async fn status_of_refund(service: &Payment, refund_id: i64) -> String {
    sqlx::query_scalar("SELECT refund_status FROM refund WHERE refund_id = $1")
        .bind(refund_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn quote_of(service: &Payment, payment_id: i64) -> (Option<i64>, i64, bool) {
    sqlx::query_as(
        "SELECT payout_owed, payout_quote, payout_posted_at IS NOT NULL FROM payment WHERE payment_id = $1",
    )
    .bind(payment_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn the_ledger_decides(service: &Payment) {
    assert_eq!(
        service.payments.activate_refund_line().await,
        Ok(RefundLineActivation::Activated)
    );
}

async fn line_of(service: &Payment, refund_id: i64) -> (Option<String>, Option<bool>, bool, i32) {
    sqlx::query_as(
        "SELECT line_mode, asked_after_payout, after_payout, ledger_attempts FROM refund WHERE refund_id = $1",
    )
    .bind(refund_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn refunds_asked(service: &Payment) -> Vec<(String, bool)> {
    service.jaypay.with(|ledger| {
        ledger
            .refund_routes
            .iter()
            .cloned()
            .zip(ledger.refund_hints.iter().copied())
            .collect()
    })
}

async fn a_payout_that_only_started(service: &Payment) -> Paid {
    let paid = paid(service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    assert_eq!(
        quote_of(service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    paid
}

#[tokio::test]
async fn while_the_ledger_does_not_decide_a_refund_is_sent_with_the_side_this_service_chose_and_its_row_keeps_that()
 {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let paid = a_payout_that_only_started(&service).await;

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(true)),
        "{refund}"
    );
    assert_eq!(refunds_asked(&service), [(AS_ASKED.to_owned(), true)]);
    assert_eq!(
        line_of(&service, refund["refundId"].as_i64().unwrap()).await,
        (Some("LEGACY".to_owned()), Some(true), true, 1)
    );
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    assert_eq!(
        service.payments.refund_line_mode().await,
        Ok(RefundLineMode::Legacy)
    );
}

#[tokio::test]
async fn a_stale_quote_is_kept_and_the_payment_held_while_a_refund_counts_on_it() {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], true, "{refund}");
    service.jaypay.with(|ledger| {
        ledger.ledger_silent.remove(&paid.merchant);
        ledger
            .ledger_refusing_with
            .insert(paid.merchant.clone(), "PAYOUT_QUOTE_STALE".to_owned())
    });

    service.settle().await;

    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    let hold: Option<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
            .bind(paid.payment_id)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert_eq!(hold.as_deref(), Some("LEDGER_REFUSED"));
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
}

#[tokio::test]
async fn the_ledger_does_not_take_over_while_a_refund_sent_with_the_side_this_service_chose_is_open_or_counts_on_a_payout_the_ledger_did_not_answer()
 {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, lost) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = lost["refundId"].as_i64().unwrap();
    assert_eq!(lost["refundStatus"], "REQUESTED", "{lost}");

    let while_open = service.payments.activate_refund_line().await;
    service.sweep_refunds().await;
    let while_the_payout_is_not_answered = service.payments.activate_refund_line().await;
    let still = service.payments.refund_line_mode().await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.remove(&paid.merchant));
    service.settle().await;
    let once_recorded = service.payments.activate_refund_line().await;
    let again = service.payments.activate_refund_line().await;

    assert_eq!(
        while_open,
        Ok(RefundLineActivation::Waits(RefundLineWaits {
            refunds: vec![refund_id],
            payments: vec![paid.payment_id],
        }))
    );
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(
        while_the_payout_is_not_answered,
        Ok(RefundLineActivation::Waits(RefundLineWaits {
            refunds: vec![],
            payments: vec![paid.payment_id],
        }))
    );
    assert_eq!(still, Ok(RefundLineMode::Legacy));
    assert_eq!(once_recorded, Ok(RefundLineActivation::Activated));
    assert_eq!(again, Ok(RefundLineActivation::Active));
    assert_eq!(
        refunds_asked(&service),
        [(AS_ASKED.to_owned(), true), (AS_ASKED.to_owned(), true)]
    );
}

#[tokio::test]
async fn a_refund_taken_before_the_ledger_decides_and_never_sent_is_asked_of_the_ledger_at_its_first_attempt()
 {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, waiting) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = waiting["refundId"].as_i64().unwrap();
    sqlx::query(
        "UPDATE refund SET ledger_attempts = 0, line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
    )
    .bind(refund_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    service.jaypay.with(|ledger| {
        ledger.refund_routes.clear();
        ledger.refund_hints.clear()
    });
    the_ledger_decides(&service).await;

    service.sweep_refunds().await;

    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), false)]);
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEDGER".to_owned()), Some(false), false, 1)
    );
}

#[tokio::test]
async fn a_refund_an_earlier_release_sent_without_an_answer_is_sent_again_with_the_side_it_was_sent_with()
 {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, lost) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = lost["refundId"].as_i64().unwrap();
    sqlx::query(
        "UPDATE refund SET line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
    )
    .bind(refund_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE refund_line_authority SET mode = 'LEDGER', activated_at = now()")
        .execute(service.database.pool())
        .await
        .unwrap();

    service.sweep_refunds().await;

    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(
        refunds_asked(&service),
        [(AS_ASKED.to_owned(), true), (AS_ASKED.to_owned(), true)]
    );
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEGACY".to_owned()), Some(true), true, 2)
    );
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_that_begin_the_first_attempt_of_a_refund_while_the_ledger_takes_over_send_it_with_one_mode_and_one_hint()
 {
    let service = where_the_ledger_does_not_decide_refunds().await;
    let store = || {
        PgStore::new(
            service.database.clone(),
            jaypay_common::metrics::Gauge::default(),
            UnpaidGauges::default(),
            MerchantReconciliationGauges::default(),
        )
    };
    let (one, other) = (store(), store());
    let mut modes = Vec::new();
    for round in 0..12 {
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| {
            ledger.refunds_lost = 1;
            ledger.refunds_decided_by_ledger = false
        });
        let (_, waiting) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        let refund_id = waiting["refundId"].as_i64().unwrap();
        sqlx::query(
            "UPDATE refund SET ledger_attempts = 0, line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
        )
        .bind(refund_id)
        .execute(service.database.pool())
        .await
        .unwrap();
        sqlx::query("UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL")
            .execute(service.database.pool())
            .await
            .unwrap();

        let (first, activation, second) = match round % 3 {
            0 => tokio::join!(
                one.begin_refund_attempt(refund_id),
                service.payments.activate_refund_line(),
                other.begin_refund_attempt(refund_id)
            ),
            1 => {
                let (activation, first, second) = tokio::join!(
                    service.payments.activate_refund_line(),
                    one.begin_refund_attempt(refund_id),
                    other.begin_refund_attempt(refund_id)
                );
                (first, activation, second)
            }
            _ => {
                let (first, second, activation) = tokio::join!(
                    one.begin_refund_attempt(refund_id),
                    other.begin_refund_attempt(refund_id),
                    service.payments.activate_refund_line()
                );
                (first, activation, second)
            }
        };

        let (Ok(RefundAttempt::Begun(first)), Ok(RefundAttempt::Begun(second))) = (first, second)
        else {
            panic!("round {round}: an attempt of a requested refund did not begin");
        };
        assert_eq!(
            (first.mode, first.asked_after_payout),
            (second.mode, second.asked_after_payout),
            "round {round}"
        );
        let mut attempts = [first.attempt, second.attempt];
        attempts.sort_unstable();
        assert_eq!(attempts, [1, 2], "round {round}");
        assert_eq!(
            activation == Ok(RefundLineActivation::Activated),
            first.mode == RefundLineMode::Ledger,
            "round {round}: {activation:?}"
        );
        modes.push(first.mode);
        service.sweep_refunds().await;
        assert_eq!(
            status_of_refund(&service, refund_id).await,
            "SUCCEEDED",
            "round {round}"
        );
    }
    assert_eq!(modes.len(), 12);
}
