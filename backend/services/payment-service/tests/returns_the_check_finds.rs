mod support;

use jaypay_common::metrics::Metrics;
use payment_service::adapter::ledger_pass::PassGauges;
use serde_json::Value;
use support::{
    beside::{FEE, PRICE},
    passes::{Stack, count, named},
};

const NONE: [i64; 0] = [];
const PAID_OUT: i64 = PRICE - FEE;
const FOUND: &str = "ENTRY_OF_A_PAYOUT_NOT_MADE";
const JUST_NOW: i32 = 0;
const WITHIN_THE_HOUR: i32 = 50;
const LONGER_THAN_AN_HOUR_AGO: i32 = 61;

async fn agreed(stack: &Stack) {
    let pass = stack.ended(&stack.worker("a")).await;
    assert_eq!(stack.findings().await, [], "{pass}");
    assert_eq!(stack.waiting_for_their_payout().await, NONE, "{pass}");
}

async fn started() -> (Stack, i64) {
    let stack = Stack::start().await;
    let id = stack.settled_by_the_new_sender().await;
    stack.every_entry_is_behind_the_bound().await;
    stack.compared(&stack.worker("a")).await;
    agreed(&stack).await;
    (stack, id)
}

async fn an_hour_passes(stack: &Stack) {
    let aged = sqlx::query(
        "UPDATE payment_ledger_late_payout SET returned_at = returned_at - interval '61 minutes' \
         WHERE returned_at IS NOT NULL",
    )
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(aged.rows_affected(), 1);
}

async fn the_return_is_recorded(stack: &Stack, id: i64) {
    sqlx::query(
        "UPDATE payout_batch SET return_number = 102 FROM payout_batch_payment linked \
         WHERE linked.batch_id = payout_batch.batch_id AND linked.payment_id = $1",
    )
    .bind(id)
    .execute(stack.pool())
    .await
    .unwrap();
}

async fn the_check_finds_it(stack: &Stack, id: i64) -> Value {
    let pass = stack.ended(&stack.worker("a")).await;
    assert_eq!(stack.open().await, named(&[(id, FOUND)]), "{pass}");
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    pass
}

async fn the_check_passes(stack: &Stack) {
    let pass = stack.ended(&stack.worker("a")).await;
    assert_eq!(stack.open().await, [], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_return_the_ledger_booked_more_than_an_hour_ago_is_a_finding_until_payment_records_it() {
    let (stack, id) = started().await;
    stack.the_ledger_booked_the_return(id, JUST_NOW).await;
    for _ in 0..2 {
        the_check_passes(&stack).await;
        assert_eq!(stack.waiting_for_their_payout().await, [id]);
    }

    an_hour_passes(&stack).await;
    for passes_seen in 1..=2 {
        the_check_finds_it(&stack, id).await;
        let (payment_service, ledger) = stack.evidence(id).await;
        assert!(
            payment_service.ends_with(&format!("sent {PAID_OUT}, paid by the bank")),
            "{payment_service}"
        );
        assert!(ledger.ends_with(", confirmed, returned"), "{ledger}");
        let seen = stack.findings().await;
        assert_eq!(seen[0].passes_seen, passes_seen);
        assert_eq!(stack.waiting_for_their_payout().await, [id]);
    }
    let metrics = Metrics::default();
    PassGauges::new(&metrics).read(stack.pool()).await.unwrap();
    assert!(metrics.encode().contains(&format!(
        "jaypay_payment_ledger_findings{{kind=\"{FOUND}\"}} 1"
    )));

    the_return_is_recorded(&stack, id).await;
    the_check_passes(&stack).await;
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hour_of_a_return_counts_from_when_the_ledger_booked_it_and_not_from_the_pass() {
    for (minutes_ago, found) in [(WITHIN_THE_HOUR, false), (LONGER_THAN_AN_HOUR_AGO, true)] {
        let (stack, id) = started().await;
        stack.the_ledger_booked_the_return(id, minutes_ago).await;
        if found {
            the_check_finds_it(&stack, id).await;
        } else {
            the_check_passes(&stack).await;
        }
        assert_eq!(stack.waiting_for_their_payout().await, [id]);
        the_return_is_recorded(&stack, id).await;
        the_check_passes(&stack).await;
        assert_eq!(stack.waiting_for_their_payout().await, NONE);
    }
}

async fn read_past_without_a_mark(stack: &Stack, id: i64) {
    stack.beside.service.follow_batches().await;
    let forgotten = sqlx::query(
        "UPDATE payout_batch SET return_told_at = NULL FROM payout_batch_payment linked \
         WHERE linked.batch_id = payout_batch.batch_id AND linked.payment_id = $1 \
           AND return_told_at IS NOT NULL AND return_number IS NULL",
    )
    .bind(id)
    .execute(stack.pool())
    .await
    .unwrap();
    assert_eq!(forgotten.rows_affected(), 1);
    stack.beside.service.follow_batches().await;
    assert_eq!(marked(stack).await, 0);
}

async fn marked(stack: &Stack) -> i64 {
    stack
        .beside
        .service
        .count("SELECT count(*) FROM payout_batch WHERE return_told_at IS NOT NULL")
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_return_settlement_read_past_without_a_mark_is_found_by_the_check() {
    let (stack, id) = started().await;
    stack
        .the_ledger_booked_the_return(id, LONGER_THAN_AN_HOUR_AGO)
        .await;
    read_past_without_a_mark(&stack, id).await;
    the_check_finds_it(&stack, id).await;
}

async fn nobody_waits_for_it(stack: &Stack, id: i64) {
    read_past_without_a_mark(stack, id).await;
    the_check_passes(stack).await;
    let forgotten = sqlx::query("DELETE FROM payment_ledger_late_payout WHERE payment_id = $1")
        .bind(id)
        .execute(stack.pool())
        .await
        .unwrap();
    assert_eq!(forgotten.rows_affected(), 1);
    let quiet = stack.ended(&stack.worker("a")).await;
    assert_eq!(count(&quiet, "payments_read"), 0, "{quiet}");
    assert_eq!(stack.open().await, [], "{quiet}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_ledger_is_restored_the_check_and_settlement_read_the_old_entries_again() {
    let (stack, id) = started().await;
    stack
        .the_ledger_booked_the_return(id, WITHIN_THE_HOUR)
        .await;
    nobody_waits_for_it(&stack, id).await;
    stack
        .in_the_ledger(
            "UPDATE ledger_entry SET recorded_at = recorded_at - interval '1 hour' WHERE entry_key = $1",
            &format!("returned:payout:{id}"),
        )
        .await;

    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(stack.beside.money.pool())
        .await
        .unwrap();
    let pass = stack.ended(&stack.worker("a")).await;
    assert_eq!(pass["ledger_went_back"], true, "{pass}");
    assert_eq!(stack.open().await, named(&[(id, FOUND)]), "{pass}");

    assert_eq!(marked(&stack).await, 0);
    for _ in 0..2 {
        stack.beside.service.follow_batches().await;
    }
    assert_eq!(marked(&stack).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_return_no_walk_can_read_any_more_is_found_an_hour_after_the_lap_saw_it() {
    let (stack, id) = started().await;
    stack
        .the_ledger_booked_the_return(id, WITHIN_THE_HOUR)
        .await;
    nobody_waits_for_it(&stack, id).await;

    let lapped = stack.ended(&stack.reader("a")).await;
    assert_eq!(stack.open().await, [], "{lapped}");
    assert_eq!(stack.waiting_for_their_payout().await, [id], "{lapped}");
    an_hour_passes(&stack).await;
    the_check_finds_it(&stack, id).await;
    assert_eq!(marked(&stack).await, 0);
}
