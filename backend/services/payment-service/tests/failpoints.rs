mod support;

use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

use jaypay_common::metrics::Metrics;

use payment_service::failpoints::{
    ACTION_BEFORE_NOTE, FailPointRegistry, OF_A_CLOSE_AS_NOT_PAID, OF_A_NEW_ATTEMPT, OF_A_REQUEST,
    OF_A_REVIEW_RETRY, OF_A_SETTLEMENT, OF_A_SWEEP, OF_AN_INQUIRY, PAYMENT_BEFORE_CLAIM,
    PAYMENT_BEFORE_DEBIT, REVIEW_BEFORE_NOTE, REVIEW_BEFORE_VOID, SETTLEMENT_AFTER_CLOSE_BY_HAND,
    SETTLEMENT_AFTER_RECONCILIATION, SETTLEMENT_AFTER_VOID, SETTLEMENT_BEFORE_CONFIRM,
    SETTLEMENT_BEFORE_RECONCILIATION, SWEEP_AFTER_PICK, SWEEP_BEFORE_PICK,
};
use payment_service::{Background, run_in_background};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, TEST_SWEEP, jaypay::BALANCED, payment, request_id};

const PRICE: i64 = 1000;
const FEE: i64 = 25;
const PAYOUT: i64 = 700;
const DIES: &str = "panic";
const STAFF: &str = "operator-1";

struct Stack {
    payment: Payment,
    failpoints: Arc<FailPointRegistry>,
}

struct Asked {
    request_id: String,
    payer: String,
    merchant: String,
}

struct Left {
    status: Option<String>,
    sweeps: Option<i32>,
    balance: i64,
    debits_applied: usize,
    retries_noted: i64,
}

struct PaidOut {
    status: String,
    landed: Vec<(String, String, i64)>,
    asked: usize,
    recorded: usize,
    confirmed: usize,
    attempts: Vec<String>,
}

impl Stack {
    async fn start() -> Self {
        let payment = Payment::start().await;
        let failpoints = payment.payments.failpoints();
        Self {
            payment,
            failpoints,
        }
    }

    async fn asked_with_balance(&self, balance: i64) -> Asked {
        Asked {
            request_id: request_id(),
            payer: self.payment.jaypay.member_with_balance(balance),
            merchant: self.payment.merchant().await,
        }
    }

    async fn ask(&self, asked: &Asked) -> Option<(StatusCode, Value)> {
        let answer = self
            .payment
            .client()
            .post(format!("{}/payment/request", self.payment.service))
            .header("content-type", "application/json")
            .body(payment(
                &asked.request_id,
                &asked.payer,
                &asked.merchant,
                &PRICE.to_string(),
            ))
            .send()
            .await
            .ok()?;
        let status = answer.status();
        let body = serde_json::from_str(&answer.text().await.ok()?).unwrap_or(Value::Null);
        Some((status, body))
    }

    async fn close(&self, payment_id: i64) -> Option<(StatusCode, Value)> {
        let answer = self
            .payment
            .client()
            .post(format!(
                "{}/payment/reviews/{payment_id}/close",
                self.payment.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the customer asked to cancel"}))
            .send()
            .await
            .ok()?;
        let status = answer.status();
        let body = serde_json::from_str(&answer.text().await.ok()?).unwrap_or(Value::Null);
        Some((status, body))
    }

    async fn retry(&self, payment_id: i64) -> Option<StatusCode> {
        self.payment
            .client()
            .post(format!(
                "{}/payment/reviews/{payment_id}/retry",
                self.payment.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "money-service answers again"}))
            .send()
            .await
            .ok()
            .map(|answer| answer.status())
    }

    async fn new_attempt(&self, payout_id: i64) -> Option<StatusCode> {
        self.payment
            .client()
            .post(format!(
                "{}/settlement/payouts/{payout_id}/new-attempt",
                self.payment.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "the bank accepts the account again"}))
            .send()
            .await
            .ok()
            .map(|answer| answer.status())
    }

    async fn close_as_not_paid(&self, payout_id: i64) -> Option<StatusCode> {
        self.payment
            .client()
            .post(format!(
                "{}/settlement/payouts/{payout_id}/close-as-not-paid",
                self.payment.service
            ))
            .header("x-jaypay-staff", STAFF)
            .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "the bank cannot find the transfer", "reference": "BANK-CASE-7"}))
            .send()
            .await
            .ok()
            .map(|answer| answer.status())
    }

    async fn needs_review(&self, number: &str) -> i64 {
        let merchant = self.payment.merchant_with_account("jay-bank", number).await;
        let payment_id = self.payment.paid(&merchant, PAYOUT).await;
        self.payment
            .jaypay
            .with(|ledger| ledger.silent_accounts.insert(number.to_owned()));
        self.payment.settle().await;
        self.payment.settle().await;
        sqlx::query(
            "UPDATE payout SET unanswered_since = unanswered_since - interval '2 hours' \
             WHERE request_id = $1",
        )
        .bind(format!("settlement-{payment_id}"))
        .execute(self.payment.database.pool())
        .await
        .unwrap();
        self.payment.settle().await;
        let payout_id = self.payout_id(payment_id, 1).await;
        self.payment.jaypay.with(|ledger| {
            ledger
                .transfers
                .get_mut(&format!("settlement-{payment_id}"))
                .unwrap()
                .1 = "PENDING".to_owned();
        });
        payout_id
    }

    async fn closes_of(&self, payout_id: i64) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action || ' ' || coalesce(outcome, '-') FROM review_action WHERE payout_id = $1 ORDER BY action_id",
        )
        .bind(payout_id)
        .fetch_all(self.payment.database.pool())
        .await
        .unwrap()
    }

    async fn payout_id(&self, payment_id: i64, attempt: i32) -> i64 {
        sqlx::query_scalar(
            "SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = $2",
        )
        .bind(payment_id)
        .bind(attempt)
        .fetch_one(self.payment.database.pool())
        .await
        .unwrap()
    }

    async fn dying_at<T>(&self, point: &str, how: &str, work: impl Future<Output = T>) -> T {
        fail_parallel::cfg(self.failpoints.clone(), point, how).unwrap();
        let done = work.await;
        fail_parallel::remove(self.failpoints.clone(), point);
        done
    }

    async fn the_sweep_dies_at(&self, point: &str) {
        self.payment.requests_grow_half_a_minute_older().await;
        let payments = self.payment.payments.clone();
        let died = self
            .dying_at(point, DIES, async move {
                tokio::spawn(async move { payments.sweep().await }).await
            })
            .await;
        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the sweep did not die at {point}"
        );
    }

    async fn the_settlement_dies_at(&self, point: &str, how: &str) {
        let payments = self.payment.payments.clone();
        let died = self
            .dying_at(point, how, async move {
                tokio::spawn(async move { payments.settle_paid_payments().await }).await
            })
            .await;
        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the settlement did not die at {point} with {how}"
        );
    }

    async fn id_of(&self, asked: &Asked) -> i64 {
        sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
            .bind(&asked.request_id)
            .fetch_one(self.payment.database.pool())
            .await
            .unwrap()
    }

    async fn left(&self, asked: &Asked) -> Left {
        let pool = self.payment.database.pool();
        let stored: Option<(i64, String, i32)> = sqlx::query_as(
            "SELECT payment_id, payment_status, sweep_attempts FROM payment WHERE request_id = $1",
        )
        .bind(&asked.request_id)
        .fetch_optional(pool)
        .await
        .unwrap();
        let payment_id = stored.as_ref().map(|(id, _, _)| *id);
        let debit = payment_id.map(|id| format!("payment-{id}-decrease"));
        let retries_noted =
            sqlx::query_scalar("SELECT count(*) FROM review_action WHERE payment_id = $1")
                .bind(payment_id.unwrap_or_default())
                .fetch_one(pool)
                .await
                .unwrap();
        self.payment.jaypay.with(|ledger| Left {
            status: stored.as_ref().map(|(_, status, _)| status.clone()),
            sweeps: stored.as_ref().map(|(_, _, sweeps)| *sweeps),
            balance: ledger.balances[&asked.payer],
            debits_applied: ledger
                .money_results
                .iter()
                .filter(|(id, result)| {
                    Some(*id) == debit.as_ref()
                        && result.contains(r#""moneyChangingResultStatus":1"#)
                })
                .count(),
            retries_noted,
        })
    }

    async fn waits_for_its_debit(&self) -> Asked {
        let asked = self.asked_with_balance(PRICE + 500).await;
        self.payment
            .jaypay
            .with(|ledger| ledger.money_silent.insert(asked.payer.clone()));
        let (status, _) = self.ask(&asked).await.unwrap();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        self.payment
            .jaypay
            .with(|ledger| ledger.money_silent.remove(&asked.payer));
        asked
    }

    async fn statuses(&self, waiting: &[Asked]) -> Vec<String> {
        let mut statuses = Vec::new();
        for asked in waiting {
            statuses.push(self.left(asked).await.status.unwrap());
        }
        statuses.sort();
        statuses
    }

    async fn sweeps_counted(&self, waiting: &[Asked]) -> Vec<i32> {
        let mut counted = Vec::new();
        for asked in waiting {
            counted.push(self.left(asked).await.sweeps.unwrap());
        }
        counted.sort();
        counted
    }

    async fn debits_applied(&self, waiting: &[Asked]) -> Vec<usize> {
        let mut applied = Vec::new();
        for asked in waiting {
            applied.push(self.left(asked).await.debits_applied);
        }
        applied
    }

    async fn waits_in_review(&self, asked: &Asked) -> i64 {
        self.payment
            .jaypay
            .with(|ledger| ledger.money_silent.insert(asked.payer.clone()));
        let (status, _) = self.ask(asked).await.unwrap();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        for _ in 0..TEST_SWEEP.attempts {
            self.payment.sweep().await;
        }
        self.payment
            .jaypay
            .with(|ledger| ledger.money_silent.remove(&asked.payer));
        self.id_of(asked).await
    }

    async fn in_review(&self) -> Vec<i64> {
        let (status, listed) = self.payment.get("/payment/reviews").await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        listed["reviews"]
            .as_array()
            .unwrap()
            .iter()
            .map(|review| review["paymentId"].as_i64().unwrap())
            .collect()
    }

    async fn paid_out(&self, payment_id: i64) -> PaidOut {
        let first = format!("settlement-{payment_id}");
        let later = format!("settlement-{payment_id}-");
        let of_the_payment = |id: &str| id == first || id.starts_with(&later);
        let attempts = sqlx::query_scalar(
            "SELECT payout_payment.attempt || ' ' || payout.bank_account_number || ' ' || payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout_payment.payment_id = $1 ORDER BY payout_payment.attempt",
        )
        .bind(payment_id)
        .fetch_all(self.payment.database.pool())
        .await
        .unwrap();
        let status = self.payment.status_of(payment_id).await;
        let id = payment_id.to_string();
        self.payment.jaypay.with(|ledger| {
            let mut landed: Vec<(String, String, i64)> = ledger
                .transfers
                .iter()
                .filter(|(id, (_, status))| of_the_payment(id) && status == "SUCCEEDED")
                .map(|(id, (transfer, _))| {
                    (
                        id.clone(),
                        transfer["toBankAccountNumber"].as_str().unwrap().to_owned(),
                        transfer["moneyAmount"].as_i64().unwrap(),
                    )
                })
                .collect();
            landed.sort();
            PaidOut {
                status,
                landed,
                asked: ledger
                    .asked
                    .iter()
                    .filter(|transfer| of_the_payment(transfer["requestId"].as_str().unwrap()))
                    .count(),
                recorded: ledger.recorded.iter().filter(|paid| **paid == id).count(),
                confirmed: ledger
                    .confirmed_payouts
                    .iter()
                    .filter(|paid| **paid == id)
                    .count(),
                attempts,
            }
        })
    }
}

fn account(of: &str, point: &str) -> String {
    format!("{of}-{point}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_whose_process_dies_at_any_point_of_the_request_is_finished_by_its_repeat_and_debits_once()
 {
    let stack = Stack::start().await;
    for (balance, ends, debits) in [(PRICE + 500, "PAID", 1), (PRICE - 1, "FAILED", 0)] {
        for point in OF_A_REQUEST {
            let asked = stack.asked_with_balance(balance).await;

            let answer = stack.dying_at(point, DIES, stack.ask(&asked)).await;
            let left_by_the_dead = stack.left(&asked).await;
            let repeat = stack.ask(&asked).await;

            assert!(
                answer.is_none_or(|(status, _)| status != StatusCode::OK),
                "{point}"
            );
            assert_eq!(
                left_by_the_dead.status.is_some(),
                *point != PAYMENT_BEFORE_CLAIM,
                "{point}"
            );
            let (status, repeated) = repeat.unwrap();
            assert_eq!(status, StatusCode::OK, "{point} {repeated}");
            assert_eq!(repeated["paymentStatus"], ends, "{point}");
            assert_eq!(repeated["fee"], FEE, "{point}");
            assert_eq!(repeated["payout"], PRICE - FEE, "{point}");
            let left = stack.left(&asked).await;
            assert_eq!(left.status.as_deref(), Some(ends), "{point}");
            assert_eq!(left.debits_applied, debits, "{point}");
            assert_eq!(left.balance, balance - PRICE * debits as i64, "{point}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_whose_process_dies_at_any_point_of_the_request_is_finished_by_the_sweep_and_debits_once()
 {
    let stack = Stack::start().await;
    for point in OF_A_REQUEST {
        let asked = stack.asked_with_balance(PRICE + 500).await;

        let _ = stack.dying_at(point, DIES, stack.ask(&asked)).await;
        stack.payment.sweep().await;

        let left = stack.left(&asked).await;
        if *point == PAYMENT_BEFORE_CLAIM {
            assert_eq!(left.status, None, "{point}");
            assert_eq!(left.balance, PRICE + 500, "{point}");
        } else {
            assert_eq!(left.status.as_deref(), Some("PAID"), "{point}");
            assert_eq!(left.debits_applied, 1, "{point}");
            assert_eq!(left.balance, 500, "{point}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_first_copies_of_a_request_that_meet_at_the_claim_publish_the_request_once() {
    let stack = Stack::start().await;
    let asked = stack.asked_with_balance(PRICE + 500).await;
    let both_found_no_payment = Arc::new(Barrier::new(2));
    let meets_the_other_copy = both_found_no_payment.clone();
    fail_parallel::cfg_callback(stack.failpoints.clone(), PAYMENT_BEFORE_CLAIM, move || {
        tokio::task::block_in_place(|| meets_the_other_copy.wait());
    })
    .unwrap();

    let (one, other) = tokio::join!(stack.ask(&asked), stack.ask(&asked));
    fail_parallel::remove(stack.failpoints.clone(), PAYMENT_BEFORE_CLAIM);

    assert!(
        [&one, &other].iter().any(|answer| answer
            .as_ref()
            .is_some_and(|(status, _)| *status == StatusCode::OK)),
        "{one:?} {other:?}"
    );
    let (status, repeated) = stack.ask(&asked).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated["paymentStatus"], "PAID");
    let mut in_any_order = stack.payment.steps_and_outcomes(&asked.request_id);
    in_any_order.sort();
    assert_eq!(
        in_any_order,
        ["PAYER_DEBITED SUCCEEDED", "PAYMENT_REQUESTED SUCCEEDED"]
    );
    let left = stack.left(&asked).await;
    assert_eq!(left.debits_applied, 1);
    assert_eq!(left.balance, 500);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_that_dies_at_any_of_its_points_leaves_the_payment_to_the_next_sweep_which_debits_once()
 {
    let stack = Stack::start().await;
    for point in OF_A_SWEEP {
        let asked = stack.asked_with_balance(PRICE + 500).await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.money_silent.insert(asked.payer.clone()));
        let (status, _) = stack.ask(&asked).await.unwrap();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{point}");
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.money_silent.remove(&asked.payer));

        stack.payment.clock_steps_back().await;
        stack.the_sweep_dies_at(point).await;
        let left_by_the_dead = stack.left(&asked).await;
        stack.payment.sweep().await;

        assert_eq!(
            left_by_the_dead.sweeps,
            Some(i32::from(*point != SWEEP_BEFORE_PICK)),
            "{point}"
        );
        let left = stack.left(&asked).await;
        assert_eq!(left.status.as_deref(), Some("PAID"), "{point}");
        assert_eq!(left.debits_applied, 1, "{point}");
        assert_eq!(left.balance, 500, "{point}");
        assert!(left.sweeps <= Some(TEST_SWEEP.attempts), "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_process_dies_counts_no_attempt_for_a_payment_it_did_not_resume() {
    let stack = Stack::start().await;
    for point in [SWEEP_AFTER_PICK, PAYMENT_BEFORE_DEBIT] {
        let waiting = [
            stack.waits_for_its_debit().await,
            stack.waits_for_its_debit().await,
        ];

        stack.the_sweep_dies_at(point).await;
        let counted_by_the_dead = stack.sweeps_counted(&waiting).await;
        let left_by_the_dead = stack.statuses(&waiting).await;
        let debited_by_the_dead = stack.debits_applied(&waiting).await;
        stack.payment.sweep().await;

        assert_eq!(left_by_the_dead, ["REQUESTED", "REQUESTED"], "{point}");
        assert_eq!(debited_by_the_dead, [0, 0], "{point}");
        assert_eq!(counted_by_the_dead, [0, 1], "{point}");
        assert_eq!(stack.statuses(&waiting).await, ["PAID", "PAID"], "{point}");
        assert_eq!(stack.sweeps_counted(&waiting).await, [1, 2], "{point}");
        assert_eq!(stack.debits_applied(&waiting).await, [1, 1], "{point}");
        for asked in &waiting {
            assert_eq!(stack.left(asked).await.balance, 500, "{point}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_store_fails_for_one_payment_still_resumes_the_others() {
    let stack = Stack::start().await;
    let waiting = [
        stack.waits_for_its_debit().await,
        stack.waits_for_its_debit().await,
    ];
    stack.payment.the_store_fails_the_next_status_change().await;

    let swept = stack.payment.payments.sweep().await;
    let left_by_the_failure = stack.statuses(&waiting).await;
    let counted = stack.sweeps_counted(&waiting).await;
    stack.payment.sweep().await;

    assert!(swept.is_err());
    assert_eq!(left_by_the_failure, ["PAID", "REQUESTED"]);
    assert_eq!(counted, [1, 1]);
    assert_eq!(stack.statuses(&waiting).await, ["PAID", "PAID"]);
    assert_eq!(stack.sweeps_counted(&waiting).await, [1, 2]);
    assert_eq!(stack.debits_applied(&waiting).await, [1, 1]);
    for asked in &waiting {
        assert_eq!(stack.left(asked).await.balance, 500);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_retry_that_dies_at_any_of_its_points_leaves_the_payment_listed_or_finished_and_debits_once()
 {
    let stack = Stack::start().await;
    for point in OF_A_REVIEW_RETRY {
        let asked = stack.asked_with_balance(PRICE + 500).await;
        let payment_id = stack.waits_in_review(&asked).await;
        assert!(stack.in_review().await.contains(&payment_id), "{point}");

        let answer = stack.dying_at(point, DIES, stack.retry(payment_id)).await;
        let left_by_the_dead = stack.left(&asked).await;
        let listed = stack.in_review().await.contains(&payment_id);
        let again = stack.retry(payment_id).await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(
            left_by_the_dead.retries_noted,
            i64::from(*point != REVIEW_BEFORE_NOTE),
            "{point}"
        );
        assert_eq!(
            listed,
            left_by_the_dead.status.as_deref() == Some("REQUESTED"),
            "{point}"
        );
        assert_eq!(
            again,
            Some(if listed {
                StatusCode::OK
            } else {
                StatusCode::CONFLICT
            }),
            "{point}"
        );
        let left = stack.left(&asked).await;
        assert_eq!(left.status.as_deref(), Some("PAID"), "{point}");
        assert_eq!(left.debits_applied, 1, "{point}");
        assert_eq!(left.balance, 500, "{point}");
        assert!(!stack.in_review().await.contains(&payment_id), "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settlement_run_that_dies_at_any_of_its_points_is_carried_on_by_the_next_run_and_pays_out_once()
 {
    let stack = Stack::start().await;
    for point in OF_A_SETTLEMENT {
        let number = account("paid", point);
        let merchant = stack
            .payment
            .merchant_with_account("jay-bank", &number)
            .await;
        let payment_id = stack.payment.paid(&merchant, PAYOUT).await;

        stack.the_settlement_dies_at(point, DIES).await;
        let left_by_the_dead = stack.paid_out(payment_id).await;
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert!(left_by_the_dead.landed.len() <= 1, "{point}");
        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.landed,
            [(format!("settlement-{payment_id}"), number.clone(), PAYOUT)],
            "{point}"
        );
        assert_eq!(paid_out.recorded, 1, "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
        assert_eq!(paid_out.attempts, [format!("1 {number} PAID")], "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_while_the_answer_of_the_bank_is_lost_never_sends_the_payout_to_a_second_account()
 {
    let stack = Stack::start().await;
    let reached_without_an_answer = OF_AN_INQUIRY
        .iter()
        .take_while(|point| **point != SETTLEMENT_BEFORE_CONFIRM);
    for point in reached_without_an_answer {
        let first = account("silent", point);
        let second = account("changed", point);
        let merchant = stack
            .payment
            .merchant_with_account("jay-bank", &first)
            .await;
        let payment_id = stack.payment.paid(&merchant, PAYOUT).await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.silent_accounts.insert(first.clone()));
        stack.payment.settle().await;
        stack.payment.jaypay.with(|ledger| {
            ledger
                .accounts
                .insert(merchant.clone(), ("jay-bank".to_owned(), second.clone()));
        });

        stack.the_settlement_dies_at(point, DIES).await;
        let left_by_the_dead = stack.paid_out(payment_id).await;
        stack.payment.settle().await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.silent_accounts.remove(&first));
        stack.payment.settle().await;

        assert_eq!(
            left_by_the_dead.attempts,
            [format!("1 {first} UNCONFIRMED")],
            "{point}"
        );
        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.landed,
            [(format!("settlement-{payment_id}"), first.clone(), PAYOUT)],
            "{point}"
        );
        assert_eq!(paid_out.asked, 1, "{point}");
        assert_eq!(paid_out.attempts, [format!("1 {first} PAID")], "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_between_the_answer_of_an_inquiry_and_its_commit_asks_again_and_never_sends_twice()
 {
    let stack = Stack::start().await;
    for point in OF_AN_INQUIRY {
        let number = account("lost", point);
        let merchant = stack
            .payment
            .merchant_with_account("jay-bank", &number)
            .await;
        let payment_id = stack.payment.paid(&merchant, PAYOUT).await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.silent_accounts.insert(number.clone()));
        stack.payment.settle().await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.silent_accounts.remove(&number));

        stack.the_settlement_dies_at(point, DIES).await;
        let left_by_the_dead = stack.paid_out(payment_id).await;
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert_eq!(left_by_the_dead.asked, 1, "{point}");
        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.landed,
            [(format!("settlement-{payment_id}"), number.clone(), PAYOUT)],
            "{point}"
        );
        assert_eq!(paid_out.asked, 1, "{point}");
        assert_eq!(paid_out.attempts, [format!("1 {number} PAID")], "{point}");
        assert_eq!(paid_out.recorded, 1, "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_while_it_replaces_a_refused_payout_sends_the_next_attempt_once_to_the_new_account()
 {
    let stack = Stack::start().await;
    for point in OF_A_SETTLEMENT {
        let refused = account("refused", point);
        let accepted = account("accepted", point);
        let merchant = stack
            .payment
            .merchant_with_account("jay-bank", &refused)
            .await;
        let payment_id = stack.payment.paid(&merchant, PAYOUT).await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.refused_accounts.insert(refused.clone()));
        stack.payment.settle().await;
        stack.payment.jaypay.with(|ledger| {
            ledger
                .accounts
                .insert(merchant.clone(), ("jay-bank".to_owned(), accepted.clone()));
        });

        stack.the_settlement_dies_at(point, DIES).await;
        let left_by_the_dead = stack.paid_out(payment_id).await;
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert!(left_by_the_dead.landed.len() <= 1, "{point}");
        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.landed,
            [(
                format!("settlement-{payment_id}-2"),
                accepted.clone(),
                PAYOUT
            )],
            "{point}"
        );
        assert_eq!(
            paid_out.attempts,
            [format!("1 {refused} REFUSED"), format!("2 {accepted} PAID")],
            "{point}"
        );
        assert_eq!(paid_out.asked, 2, "{point}");
        assert_eq!(paid_out.recorded, 1, "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_attempt_whose_process_dies_at_any_of_its_points_is_sent_once_and_never_followed_by_another()
 {
    let stack = Stack::start().await;
    for point in OF_A_NEW_ATTEMPT {
        let number = account("refused-once", point);
        let merchant = stack
            .payment
            .merchant_with_account("jay-bank", &number)
            .await;
        let payment_id = stack.payment.paid(&merchant, PAYOUT).await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.refused_accounts.insert(number.clone()));
        stack.payment.settle().await;
        stack
            .payment
            .jaypay
            .with(|ledger| ledger.refused_accounts.remove(&number));
        let refused = stack.payout_id(payment_id, 1).await;

        let answer = stack
            .dying_at(point, DIES, stack.new_attempt(refused))
            .await;
        let left_by_the_dead = stack.paid_out(payment_id).await;
        let repeated = stack.new_attempt(refused).await;
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert!(left_by_the_dead.landed.len() <= 1, "{point}");
        let paid_out = stack.paid_out(payment_id).await;
        let repeat_answers = if left_by_the_dead.attempts.len() == 1 {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(repeated, Some(repeat_answers), "{point}");
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.landed,
            [(format!("settlement-{payment_id}-2"), number.clone(), PAYOUT)],
            "{point}"
        );
        assert_eq!(
            paid_out.attempts,
            [format!("1 {number} REFUSED"), format!("2 {number} PAID")],
            "{point}"
        );
        assert_eq!(paid_out.asked, 2, "{point}");
        assert_eq!(paid_out.recorded, 1, "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_around_the_read_of_a_ledger_that_is_off_sends_nothing_and_one_block_is_kept()
 {
    let stack = Stack::start().await;
    let merchant = stack
        .payment
        .merchant_with_account("jay-bank", "stopped-1")
        .await;
    let payment_id = stack.payment.paid(&merchant, PAYOUT).await;
    for point in [
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
    ] {
        stack.payment.jaypay.reconciliation_answers(
            200,
            r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#,
        );
        stack.the_settlement_dies_at(point, DIES).await;
        let asked_by_the_dead = stack.paid_out(payment_id).await.asked;
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert_eq!(asked_by_the_dead, 0, "{point}");
        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "PAID", "{point}");
        assert_eq!(paid_out.asked, 0, "{point}");
        assert_eq!(paid_out.recorded, 0, "{point}");
        assert_eq!(
            stack.payment.money().open_blocks().await.len(),
            1,
            "{point}"
        );
        assert_eq!(
            stack.payment.payout_stop().await["stopped"],
            true,
            "{point}"
        );
        stack.payment.jaypay.reconciliation_answers(200, BALANCED);
        let (status, answer) = stack
            .payment
            .lift(
                Some(STAFF),
                r#"{"reasonCode":"OTHER","reason":"The next point stops again"}"#,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{point}: {answer}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_as_not_paid_whose_process_dies_at_any_of_its_points_closes_the_payout_once_and_its_late_payment_is_named()
 {
    let stack = Stack::start().await;
    for point in OF_A_CLOSE_AS_NOT_PAID {
        let number = account("closed-by-hand", point);
        let payout_id = stack.needs_review(&number).await;
        let payment_id = sqlx::query_scalar::<_, i64>(
            "SELECT payment_id FROM payout_payment WHERE payout_id = $1",
        )
        .bind(payout_id)
        .fetch_one(stack.payment.database.pool())
        .await
        .unwrap();
        assert_eq!(
            stack.paid_out(payment_id).await.attempts,
            [format!("1 {number} NEEDS_REVIEW")],
            "{point}"
        );

        let answer = stack
            .dying_at(point, DIES, stack.close_as_not_paid(payout_id))
            .await;
        let left_by_the_dead = stack.closes_of(payout_id).await;
        let repeated = stack.close_as_not_paid(payout_id).await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        let repeat_answers = if left_by_the_dead.is_empty() {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(repeated, Some(repeat_answers), "{point}");
        assert_eq!(
            stack.closes_of(payout_id).await,
            ["CLOSE_AS_NOT_PAID CLOSED_WITHOUT_THE_BANK"],
            "{point}"
        );

        stack.payment.jaypay.with(|ledger| {
            ledger.silent_accounts.remove(&number);
            ledger
                .transfers
                .get_mut(&format!("settlement-{payment_id}"))
                .unwrap()
                .1 = "SUCCEEDED".to_owned();
        });
        stack.payment.settle().await;
        stack.payment.settle().await;

        let paid_out = stack.paid_out(payment_id).await;
        assert_eq!(paid_out.status, "SETTLED", "{point}");
        assert_eq!(
            paid_out.attempts,
            [format!("1 {number} CLOSED_BUT_PAID")],
            "{point}"
        );
        assert_eq!(
            paid_out.landed,
            [(format!("settlement-{payment_id}"), number.clone(), PAYOUT)],
            "{point}"
        );
        assert_eq!(paid_out.asked, 1, "{point}");
        assert_eq!(paid_out.confirmed, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_as_not_paid_whose_process_dies_after_the_bank_closed_it_leaves_who_closed_it_and_why_with_banking()
 {
    let stack = Stack::start().await;
    for (point, calls) in [
        (SETTLEMENT_AFTER_VOID, &["void"][..]),
        (
            SETTLEMENT_AFTER_CLOSE_BY_HAND,
            &["void", "close-as-not-paid"][..],
        ),
        (ACTION_BEFORE_NOTE, &["void", "close-as-not-paid"][..]),
    ] {
        let number = account("recorded-by-banking", point);
        let payout_id = stack.needs_review(&number).await;
        let request_id =
            sqlx::query_scalar::<_, String>("SELECT request_id FROM payout WHERE payout_id = $1")
                .bind(payout_id)
                .fetch_one(stack.payment.database.pool())
                .await
                .unwrap();

        let answer = stack
            .dying_at(point, DIES, stack.close_as_not_paid(payout_id))
            .await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(
            stack.closes_of(payout_id).await,
            Vec::<String>::new(),
            "{point}"
        );
        let recorded: Vec<String> = stack.payment.jaypay.with(|ledger| {
            ledger
                .closings
                .iter()
                .filter(|closing| closing.contains(&request_id))
                .cloned()
                .collect()
        });
        assert_eq!(
            recorded,
            calls
                .iter()
                .map(|call| format!(
                    "{call} {request_id} {STAFF} CONFIRMED_WITH_THE_OTHER_SIDE the bank cannot find the transfer"
                ))
                .collect::<Vec<_>>(),
            "{point}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_and_the_settlement_that_panic_once_run_again_and_are_counted() {
    let stack = Stack::start().await;
    let asked = stack.asked_with_balance(PRICE + 500).await;
    stack
        .payment
        .jaypay
        .with(|ledger| ledger.money_silent.insert(asked.payer.clone()));
    let (status, _) = stack.ask(&asked).await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    stack
        .payment
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&asked.payer));
    stack.payment.requests_grow_half_a_minute_older().await;
    let merchant = stack
        .payment
        .merchant_with_account("jay-bank", "100-77")
        .await;
    let paid = stack.payment.paid(&merchant, PAYOUT).await;
    fail_parallel::cfg(stack.failpoints.clone(), SWEEP_BEFORE_PICK, "1*panic").unwrap();
    fail_parallel::cfg(
        stack.failpoints.clone(),
        SETTLEMENT_BEFORE_RECONCILIATION,
        "1*panic",
    )
    .unwrap();
    let metrics = Metrics::default();

    run_in_background(
        &stack.payment.payments,
        &metrics,
        &payment_service::SettlementGauges::new(&metrics),
        Background {
            sweep_every: Duration::from_millis(50),
            settle_every: Duration::from_millis(50),
            merchant_reconcile_check_every: Duration::from_secs(3600),
            restart_after: Duration::from_millis(10),
        },
    );

    let swept = stack.id_of(&asked).await;
    let mut statuses = (String::new(), String::new());
    for _ in 0..300 {
        statuses = (
            stack.payment.status_of(swept).await,
            stack.payment.status_of(paid).await,
        );
        if statuses.0 != "REQUESTED" && statuses.1 == "SETTLED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let served = metrics.encode();
    assert_ne!(statuses.0, "REQUESTED", "the sweep never ran again");
    assert_eq!(statuses.1, "SETTLED", "the settlement never ran again");
    assert!(
        served.contains("\njaypay_worker_panics_total{worker=\"sweep\"} 1\n"),
        "{served}"
    );
    assert!(
        served.contains("\njaypay_worker_panics_total{worker=\"settle\"} 1\n"),
        "{served}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_that_dies_before_its_void_keeps_a_repeated_request_from_paying_until_a_second_close_ends_it()
 {
    let stack = Stack::start().await;
    let asked = stack.asked_with_balance(PRICE + 500).await;
    let payment_id = stack.waits_in_review(&asked).await;

    let died = stack
        .dying_at(REVIEW_BEFORE_VOID, DIES, stack.close(payment_id))
        .await;
    let repeated = stack.ask(&asked).await.unwrap();
    let left_by_the_repeat = stack.left(&asked).await;
    let closed = stack.close(payment_id).await.unwrap();
    let repeated_after = stack.ask(&asked).await.unwrap();

    assert_ne!(died.map(|(status, _)| status), Some(StatusCode::OK));
    assert_eq!(repeated.0, StatusCode::CONFLICT, "{}", repeated.1);
    assert_eq!(repeated.1["error"], "PAYMENT_BEING_CLOSED");
    assert_eq!(left_by_the_repeat.status.as_deref(), Some("REQUESTED"));
    assert_eq!(left_by_the_repeat.debits_applied, 0);
    assert_eq!(left_by_the_repeat.balance, PRICE + 500);
    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(closed.1["debit"], "VOIDED");
    assert_eq!(repeated_after.0, StatusCode::OK, "{}", repeated_after.1);
    assert_eq!(repeated_after.1["paymentStatus"], "FAILED");
    let left = stack.left(&asked).await;
    assert_eq!(left.debits_applied, 0);
    assert_eq!(left.balance, PRICE + 500);
    assert!(!stack.in_review().await.contains(&payment_id));
}
