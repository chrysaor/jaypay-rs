mod support;

use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

use jaypay_common::metrics::Metrics;

use payment_service::failpoints::{
    FailPointRegistry, OF_A_REQUEST, OF_A_REVIEW_RETRY, OF_A_SWEEP, PAYMENT_BEFORE_CLAIM,
    PAYMENT_BEFORE_DEBIT, REVIEW_BEFORE_NOTE, REVIEW_BEFORE_VOID, SETTLEMENT_AFTER_RECONCILIATION,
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

async fn dying_at<T>(
    failpoints: &Arc<FailPointRegistry>,
    point: &str,
    how: &str,
    work: impl Future<Output = T>,
) -> T {
    fail_parallel::cfg(failpoints.clone(), point, how).unwrap();
    let done = work.await;
    fail_parallel::remove(failpoints.clone(), point);
    done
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

    async fn dying_at<T>(&self, point: &str, how: &str, work: impl Future<Output = T>) -> T {
        dying_at(&self.failpoints, point, how, work).await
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
        self.payment.the_next_payout_day_begins().await;
        let settlement = self.payment.settlement.clone();
        let died = dying_at(&settlement.failpoints(), point, how, async move {
            tokio::spawn(async move {
                settlement
                    .pay_merchants_by_batch(&support::batches::tokyo(), &support::Unleased)
                    .await
            })
            .await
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
        let sent_by_the_dead = stack.payment.jaypay.sent();
        stack.payment.settle().await;
        stack.payment.settle().await;

        assert_eq!(sent_by_the_dead, Vec::<String>::new(), "{point}");
        assert_eq!(stack.payment.status_of(payment_id).await, "PAID", "{point}");
        assert_eq!(stack.payment.jaypay.sent(), Vec::<String>::new(), "{point}");
        assert_eq!(
            stack.payment.jaypay.payout_records(),
            Vec::<String>::new(),
            "{point}"
        );
        assert_eq!(
            stack
                .payment
                .jaypay
                .with(|ledger| ledger.batches_made.len()),
            0,
            "{point}"
        );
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
async fn the_sweep_that_panics_once_runs_again_and_is_counted() {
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
    fail_parallel::cfg(stack.failpoints.clone(), SWEEP_BEFORE_PICK, "1*panic").unwrap();
    let metrics = Metrics::default();

    run_in_background(
        &stack.payment.payments,
        &stack.payment.settlement,
        &metrics,
        &payment_service::SettlementGauges::new(&metrics),
        Background {
            sweep_every: Duration::from_millis(50),
            watch_unpaid_every: Duration::from_millis(50),
            merchant_reconcile_check_every: Duration::from_secs(3600),
            restart_after: Duration::from_millis(10),
        },
    );

    let swept = stack.id_of(&asked).await;
    let mut status = String::new();
    for _ in 0..300 {
        status = stack.payment.status_of(swept).await;
        if status != "REQUESTED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let served = metrics.encode();
    assert_ne!(status, "REQUESTED", "the sweep never ran again");
    assert!(
        served.contains("\njaypay_worker_panics_total{worker=\"sweep\"} 1\n"),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_late_answer_of_a_close_does_not_block_a_payment_a_staff_member_tried_again_since() {
    let stack = Stack::start().await;
    let asked = stack.asked_with_balance(PRICE + 500).await;
    let payment_id = stack.waits_in_review(&asked).await;
    let silence = |silent: bool| {
        stack.payment.jaypay.with(|ledger| {
            if silent {
                ledger.money_silent.insert(asked.payer.clone());
            } else {
                ledger.money_silent.remove(&asked.payer);
            }
        });
    };
    silence(true);
    let started = Arc::new(Barrier::new(2));
    let goes_on = Arc::new(Barrier::new(2));
    let (reached, released) = (started.clone(), goes_on.clone());
    fail_parallel::cfg_callback(stack.failpoints.clone(), REVIEW_BEFORE_VOID, move || {
        tokio::task::block_in_place(|| {
            reached.wait();
            released.wait();
        });
    })
    .unwrap();

    let (closed, retried) = tokio::join!(stack.close(payment_id), async {
        tokio::task::block_in_place(|| started.wait());
        let retried = stack.retry(payment_id).await;
        tokio::task::block_in_place(|| goes_on.wait());
        retried
    });
    fail_parallel::remove(stack.failpoints.clone(), REVIEW_BEFORE_VOID);
    silence(false);
    let repeated = stack.ask(&asked).await.unwrap();

    let (status, closed) = closed.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{closed}");
    assert_eq!(closed["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(retried, Some(StatusCode::OK));
    assert_eq!(repeated.0, StatusCode::OK, "{}", repeated.1);
    assert_eq!(repeated.1["paymentStatus"], "PAID");
    let left = stack.left(&asked).await;
    assert_eq!(left.debits_applied, 1);
    assert_eq!(left.balance, 500);
    let kept: Vec<String> = sqlx::query_scalar(
        "SELECT action || ' ' || coalesce(outcome, '-') FROM review_action \
         WHERE payment_id = $1 ORDER BY action_id",
    )
    .bind(payment_id)
    .fetch_all(stack.payment.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        ["CLOSE STARTED", "RETRY -", "CLOSE VOID_NOT_CONFIRMED"]
    );
}
