mod support;

use money_service::adapter::payout_reservation::{Closing, close_single_grants};
use payment_service::failpoints::SETTLEMENT_BEFORE_RECORD;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    beside::{FEE, PRICE},
    faults::Lost,
    handovers::{closed, hand_over, kept},
    passes::{Stack, Worker, count},
};

const PAID_OUT: i64 = PRICE - FEE;

async fn in_the_ledger(stack: &Stack, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(stack.beside.money.pool())
        .await
        .unwrap()
}

async fn the_payouts_stop_after_the_closure(stack: &Stack) {
    close_single_grants(
        &stack.beside.money,
        &Closing {
            staff: "operator-kim",
            reason_code: "CUTOVER",
            reason: "The payouts leave in batches from now on",
            reference: Some("cutover-1073"),
            service: "payment-service",
        },
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO payout_block \
             (scope, cause, opened_incarnation, opened_at, opened_revision, \
              last_observed_incarnation, last_observed_revision) \
         SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision \
         FROM payout_control; \
         UPDATE payout_control SET revision = revision + 1",
    )
    .execute(stack.beside.money.pool())
    .await
    .unwrap();
}

async fn the_payouts_go_on(stack: &Stack) {
    sqlx::raw_sql(
        "UPDATE payout_block SET closed_at = now(), closed_revision = opened_revision + 1, \
             closed_incarnation = opened_incarnation WHERE closed_at IS NULL; \
         UPDATE payout_control SET revision = revision + 1",
    )
    .execute(stack.beside.money.pool())
    .await
    .unwrap();
}

async fn of_the_ledger(stack: &Stack, merchant: &str) -> [i64; 3] {
    let newest: i64 = sqlx::query_scalar("SELECT max(payment_id) FROM payment")
        .fetch_one(stack.pool())
        .await
        .unwrap();
    let service = &stack.beside.service;
    let (status, answer) = service
        .send(service.client().get(format!(
            "{}/ledger/merchants?upTo={newest}",
            stack.beside.ledger.as_str().trim_end_matches('/')
        )))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let held = answer["merchants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|held| held["merchantId"] == merchant)
        .unwrap_or_else(|| panic!("{answer}"));
    ["payables", "openPayouts", "confirmedPayouts"].map(|field| held[field].as_i64().unwrap())
}

async fn neither_check_finds_anything(stack: &Stack, worker: &Worker, id: i64, when: &str) {
    let pass = stack.compared(worker).await;
    assert_eq!(stack.findings().await, [], "{when}: {pass}");
    assert_eq!(stack.entries_found().await, [], "{when}");
    assert_eq!(pass["result"], "PASS", "{when}: {pass}");
    assert_eq!(
        [count(&pass, "payments_read"), count(&pass, "not_compared")],
        [1, 0],
        "{when}: {pass}"
    );
    assert_eq!(stack.waiting_for_their_payout().await, [id], "{when}");
    let service = &stack.beside.service;
    service
        .payments
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();
    let (status, listed) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{when}: {listed}");
    assert_eq!(listed["mismatches"], json!([]), "{when}: {listed}");
}

async fn both_keep_the_fee(stack: &Stack, id: i64) {
    let of_the_payment: Option<i64> =
        sqlx::query_scalar("SELECT payout_fee::bigint FROM payment WHERE payment_id = $1")
            .bind(id)
            .fetch_one(stack.pool())
            .await
            .unwrap();
    let of_the_ledger: Option<i64> =
        sqlx::query_scalar("SELECT fee FROM payout_obligation WHERE payment_id = $1")
            .bind(id)
            .fetch_one(stack.beside.money.pool())
            .await
            .unwrap();
    assert_eq!([of_the_payment, of_the_ledger], [Some(FEE); 2]);
}

async fn waits_for_the_ledger(stack: &Stack, id: i64) {
    let (status, answer) = hand_over(&stack.beside.service, id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["decision"].as_str(), answer["waitsFor"].as_str()),
        (Some("ASKED"), Some("LEDGER_NOT_ANSWERED")),
        "{answer}"
    );
    assert_eq!(
        kept(&stack.beside.service, id).await.as_deref(),
        Some("ASKED")
    );
}

async fn ends_as(stack: &Stack, id: i64, decision: &str) -> Value {
    let (status, answer) = hand_over(&stack.beside.service, id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], decision, "{answer}");
    assert_eq!(
        kept(&stack.beside.service, id).await.as_deref(),
        Some("HANDED_OVER")
    );
    let (status, again) = hand_over(&stack.beside.service, id).await;
    assert_eq!((status, &again), (StatusCode::OK, &answer));
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_that_stops_at_any_step_is_no_finding_of_either_check_and_ends_by_the_same_request()
 {
    let stack = Stack::start().await;
    let beside = &stack.beside;
    let worker = stack.worker("a");
    let account = "refused-by-the-bank";
    let merchant = beside.service.merchant_with_account("KB", account).await;
    beside
        .service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.to_owned()));
    let id = beside.paid_to(&merchant).await;
    beside.service.settle().await;
    assert_eq!(beside.service.status_of(id).await, "PAID");
    neither_check_finds_anything(&stack, &worker, id, "before the handover").await;
    both_keep_the_fee(&stack, id).await;
    the_payouts_stop_after_the_closure(&stack).await;
    closed(&beside.service);

    beside.faults.the_batches_lose(Lost::TheRequest);
    waits_for_the_ledger(&stack, id).await;
    assert_eq!(
        in_the_ledger(&stack, "SELECT count(*) FROM payout_handover").await,
        0
    );
    neither_check_finds_anything(&stack, &worker, id, "after the handover was only asked").await;

    beside.faults.the_batches_lose(Lost::TheAnswer);
    waits_for_the_ledger(&stack, id).await;
    assert_eq!(
        in_the_ledger(&stack, "SELECT count(*) FROM payout_handover").await,
        1
    );
    neither_check_finds_anything(&stack, &worker, id, "after the ledger took it unheard").await;
    assert_eq!(of_the_ledger(&stack, &merchant).await, [0, PAID_OUT, 0]);

    beside.faults.the_batches_lose(Lost::Nothing);
    ends_as(&stack, id, "HANDED_OVER").await;
    assert_eq!(
        in_the_ledger(
            &stack,
            "SELECT (SELECT count(*) FROM payout_handover) * 10 + (SELECT count(*) FROM payout_batch_input)"
        )
        .await,
        11
    );
    neither_check_finds_anything(&stack, &worker, id, "after the handover").await;
    assert_eq!(of_the_ledger(&stack, &merchant).await, [0, PAID_OUT, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_raise_that_stops_at_any_step_is_no_finding_of_either_check_and_its_payout_is_recorded_once()
 {
    let stack = Stack::start().await;
    let beside = &stack.beside;
    let worker = stack.worker("a");
    let merchant = beside.a_merchant().await;
    let id = beside.paid_to(&merchant).await;
    let payments = beside.service.payments.clone();
    fail_parallel::cfg(payments.failpoints(), SETTLEMENT_BEFORE_RECORD, "1*panic").unwrap();
    let interrupted = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
    assert!(interrupted.unwrap_err().is_panic());
    neither_check_finds_anything(&stack, &worker, id, "before the raise").await;
    the_payouts_stop_after_the_closure(&stack).await;
    closed(&beside.service);

    for lost in [Lost::TheRequest, Lost::TheAnswer] {
        beside.faults.the_batches_lose(lost);
        waits_for_the_ledger(&stack, id).await;
        neither_check_finds_anything(&stack, &worker, id, "after the raise was only asked").await;
    }

    beside.faults.the_batches_lose(Lost::Nothing);
    ends_as(&stack, id, "RAISED").await;
    neither_check_finds_anything(&stack, &worker, id, "after the raise").await;
    assert_eq!(of_the_ledger(&stack, &merchant).await, [PAID_OUT, 0, 0]);

    the_payouts_go_on(&stack).await;
    assert_eq!(beside.records_for_a_batch(&merchant, id, FEE).await, "NOW");
    neither_check_finds_anything(&stack, &worker, id, "after the ledger recorded it unheard").await;
    assert_eq!(of_the_ledger(&stack, &merchant).await, [0, PAID_OUT, 0]);

    assert_eq!(
        beside.records_for_a_batch(&merchant, id, FEE).await,
        "BEFORE"
    );
    assert_eq!(
        in_the_ledger(
            &stack,
            "SELECT (SELECT count(*) FROM payout_obligation) * 10 + (SELECT count(*) FROM payout_batch_input)"
        )
        .await,
        11
    );
    let posted = sqlx::query(
        "UPDATE payment SET payout_posted_at = now() \
         WHERE payment_id = $1 AND payout_posted_at IS NULL AND payout_fee = $2",
    )
    .bind(id)
    .bind(FEE)
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(posted.rows_affected(), 1);
    both_keep_the_fee(&stack, id).await;
    neither_check_finds_anything(&stack, &worker, id, "after the payment heard of it").await;
    assert_eq!(of_the_ledger(&stack, &merchant).await, [0, PAID_OUT, 0]);
}
