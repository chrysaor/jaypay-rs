use super::{
    BUDGET, Ended, Money, PASS, PRICE, PgReconciliations, ReconciliationBooks, RunOutcome, SLOT,
    YEAR, control, enforcing_with_limits, hold_of_0_23_0, instance, lift_the_stop, rounds,
    stop_every_payout, zero_limits,
};
use std::time::Duration;

use money_service::{
    RECONCILIATION_TIMING, Reconciliations, application::ReconciliationTiming,
    domain::ControlResult,
};

fn scheduler(store: PgReconciliations, every: Duration) -> Reconciliations {
    Reconciliations::new(
        store,
        ReconciliationTiming {
            every,
            abandoned_after: Duration::ZERO,
            ..RECONCILIATION_TIMING
        },
    )
}

async fn check(store: &PgReconciliations, runs: i64, opened: bool) {
    let used: Vec<(i64, i64, i64)> =
        sqlx::query_as("SELECT round_id, round_amount, unresolved_amount FROM payout_usage")
            .fetch_all(store.writes())
            .await
            .unwrap();
    let expected = i64::from(opened);
    assert_eq!(used, [(1 + expected, 0, 0)]);
    let audit: (i64, i64, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT count(*), count(payout_round_id), max(payout_round_id), max(payout_round_carried)
         FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED'",
    )
    .fetch_one(store.writes())
    .await
    .unwrap();
    assert_eq!(
        audit,
        (runs, expected, opened.then_some(2), opened.then_some(0))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_open_the_round_of_one_slot_only_once() {
    let (_postgres, _admin, store, peer) = zero_limits().await;
    let store = scheduler(store, SLOT);
    let peer = scheduler(peer, SLOT);
    let (one, two) = tokio::join!(store.run_slot(), peer.run_slot());
    let mut ran = [one.unwrap(), two.unwrap()];
    ran.sort_by_key(Option::is_some);
    assert_eq!(ran, [None, Some(PASS)]);
    assert_eq!(peer.run_slot().await.unwrap(), None);
    check(store.store(), 1, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_the_sweep_abandoned_opens_no_round_and_the_next_slot_opens_it_once() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    let old = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    let late = store.read(&old).await.unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = now() - interval '2 seconds',
         deadline_at = now() - interval '1 second' WHERE run_id = $1",
    )
    .bind(old.run_id)
    .execute(admin.pool())
    .await
    .unwrap();
    let store = scheduler(store, Duration::from_secs(10 * YEAR));
    let peer = scheduler(peer, Duration::from_secs(10 * YEAR));
    let (one, two) = tokio::join!(store.run_slot(), peer.run_slot());
    let mut ran = [one.unwrap(), two.unwrap()];
    ran.sort_by_key(Option::is_some);
    let store = store.store();
    assert_eq!(ran, [None, Some(PASS)]);
    assert_eq!(store.finish(&old, &late).await.unwrap(), Ended::Fenced);
    assert_eq!(super::round_opened_by(store, old.run_id).await, None);
    check(store, 2, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slot_whose_read_failed_opens_no_block_and_the_next_slot_opens_the_round() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    sqlx::query("ALTER TABLE ledger_line RENAME TO unavailable_ledger_line")
        .execute(admin.pool())
        .await
        .unwrap();
    let worker = scheduler(store, SLOT);
    assert!(matches!(
        worker.run_slot().await.unwrap(),
        Some(Ended::Kept(RunOutcome::Failed, ControlResult::Incomplete))
    ));
    sqlx::query("ALTER TABLE unavailable_ledger_line RENAME TO ledger_line")
        .execute(admin.pool())
        .await
        .unwrap();
    let store = worker.store();
    check(store, 1, false).await;
    let blocks: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_block")
        .fetch_one(store.writes())
        .await
        .unwrap();
    assert_eq!(blocks, 0);
    let peer = scheduler(peer, Duration::from_secs(10 * YEAR));
    assert_eq!(peer.run_slot().await.unwrap(), Some(PASS));
    check(store, 2, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_ledger_opens_no_round() {
    let (_postgres, _admin, store, _peer) = super::limits_without_entries().await;
    let worker = scheduler(store, SLOT);
    assert_eq!(
        worker.run_slot().await.unwrap(),
        Some(Ended::Kept(
            RunOutcome::Completed,
            ControlResult::NotApplicable
        ))
    );
    check(worker.store(), 1, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn before_enforcement_a_slot_opens_no_round() {
    let postgres = super::super::support::Postgres::start_used_before_the_handover().await;
    let worker = scheduler(super::instance(&postgres.database().await), SLOT);
    assert!(matches!(
        worker.run_slot().await.unwrap(),
        Some(Ended::Kept(RunOutcome::Completed, _))
    ));
    let opened: i64 =
        sqlx::query_scalar("SELECT count(payout_round_id) FROM ledger_reconciliation_run")
            .fetch_one(worker.store().writes())
            .await
            .unwrap();
    assert_eq!(opened, 0);
}

async fn slot(money: &Money, years: u64) -> Option<Ended> {
    scheduler(instance(&money.database), Duration::from_secs(years * YEAR))
        .run_slot()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_limits_three_slots_reconcile_and_every_slot_with_limits_then_opens_a_round() {
    let money = super::enforcing().await;
    let merchant = super::new_member();
    super::posted(&money, &merchant).await;
    let before = control(&money).await;
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, Some(PASS));
    }
    super::approve_limit(&money, None, 1).await;
    super::approve_limit(&money, Some(&merchant), 1).await;
    assert_eq!(rounds(&money).await, [1]);
    assert_eq!(slot(&money, 30).await, Some(PASS));
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(slot(&money, 7).await, Some(PASS));
    assert_eq!(rounds(&money).await, [3]);
    assert_eq!(control(&money).await, before);
    assert_eq!(hold_of_0_23_0(&money).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_a_reading_keeps_its_round_closed_and_the_reading_after_the_lift_opens_it() {
    let (money, _) = enforcing_with_limits().await;
    let store = instance(&money.database);
    let old = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    let read = store.read(&old).await.unwrap();
    let stopped = stop_every_payout(&money).await;
    assert_eq!(store.finish(&old, &read).await.unwrap(), PASS);
    assert_eq!(super::round_opened_by(&store, old.run_id).await, None);
    assert_eq!(rounds(&money).await, [1]);
    lift_the_stop(&money, &stopped).await;
    let lifted = control(&money).await;
    assert_eq!(slot(&money, 10).await, Some(PASS));
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(control(&money).await, lifted);
}

#[tokio::test(flavor = "multi_thread")]
async fn under_a_stop_three_slots_leave_the_control_and_the_rounds_and_the_lift_resumes_them() {
    let (money, _) = enforcing_with_limits().await;
    let stopped = stop_every_payout(&money).await;
    let under_the_stop = control(&money).await;
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, Some(PASS));
    }
    assert_eq!(control(&money).await, under_the_stop);
    assert_eq!(rounds(&money).await, [1]);
    lift_the_stop(&money, &stopped).await;
    assert_eq!(slot(&money, 30).await, Some(PASS));
    assert_eq!(rounds(&money).await, [2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_for_the_limits_of_the_batches_is_approved_three_slots_later() {
    let (money, _) = enforcing_with_limits().await;
    stop_every_payout(&money).await;
    sqlx::raw_sql(
        "CREATE ROLE maker LOGIN;
         CREATE ROLE checker LOGIN;
         GRANT CONNECT ON DATABASE money TO maker, checker;
         GRANT EXECUTE ON FUNCTION request_payout_batch_limit(text,text,bigint,bigint[],text,text) TO maker;
         GRANT EXECUTE ON FUNCTION approve_payout_batch_limit(text) TO checker",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    sqlx::query(
        "SELECT request_payout_batch_limit('LATER', 'TOTAL', NULL, ARRAY[$1, $1]::bigint[], 'Review exposure', 'CASE-1')",
    )
    .bind(3 * PRICE)
    .execute(money.postgres.signed_in_as("maker").await.pool())
    .await
    .unwrap();
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, Some(PASS));
    }

    sqlx::query("SELECT approve_payout_batch_limit('LATER')")
        .execute(money.postgres.signed_in_as("checker").await.pool())
        .await
        .unwrap();

    let approved: (i64, i64) =
        sqlx::query_as("SELECT round_amount, unresolved_amount FROM payout_total_limit")
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert_eq!(approved, (3 * PRICE, 3 * PRICE));
}
