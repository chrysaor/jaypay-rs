use super::{
    BUDGET, ControlResult, Ended, Money, OTHER_SLOT, PRICE, PgReconciliations, ReconciliationBooks,
    RunOutcome, SLOT, YEAR, approve_limit, checked_owner, control, deciding_owner, enforcing,
    instance, lift_the_stop, new_member, posted, published_round, rounds, stop_every_payout,
    zero_limits,
};
use std::time::Duration;

use money_service::{
    RECONCILIATION_TIMING, Reconciliations,
    application::{PayoutRounds, ReconciliationTiming, SlotRun},
};

async fn owner(store: &PgReconciliations) -> Option<i64> {
    sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
        .fetch_one(store.writes())
        .await
        .unwrap()
}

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

async fn published(worker: &Reconciliations) -> bool {
    matches!(worker.run_slot().await.unwrap(), SlotRun::Published(_))
}

async fn check(store: &PgReconciliations, runs: i64, published: bool) {
    let limits: Vec<(i64, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT round_id, round_count, round_amount, unresolved_count, unresolved_amount
         FROM payout_budget_limit",
    )
    .fetch_all(store.writes())
    .await
    .unwrap();
    let expected = i64::from(published);
    assert_eq!(limits, [(1 + expected, 0, 0, 0, 0); 2]);
    let audit: (i64, i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), count(payout_round_id), max(payout_round_id)
         FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED'",
    )
    .fetch_one(store.writes())
    .await
    .unwrap();
    assert_eq!(audit, (runs, expected, published.then_some(2)));
    assert_eq!(owner(store).await.is_none(), published);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_publish_the_same_slot_only_once() {
    let (_postgres, _admin, store, peer) = zero_limits().await;
    let store = scheduler(store, SLOT);
    let peer = scheduler(peer, SLOT);
    let (one, two) = tokio::join!(published(&store), published(&peer));
    assert_ne!(one, two);
    assert!(!published(&peer).await);
    check(store.store(), 1, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_publishes_a_kept_pass_without_claiming_another_slot() {
    let (_postgres, _admin, store, peer) = zero_limits().await;
    let old = checked_owner(&store).await;
    check(&store, 1, false).await;
    let worker = scheduler(peer, OTHER_SLOT);
    assert_eq!(
        worker.run_slot().await.unwrap(),
        SlotRun::Published(old.run_id)
    );
    assert_eq!(published_round(&store, old.run_id).await, Some(2));
    check(&store, 1, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_owner_is_swept_and_replaced_once() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    let old = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let late = store.read(&old).await.unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = now() - interval '2 seconds',
         deadline_at = now() - interval '1 second' WHERE run_id = $1",
    )
    .bind(old.run_id)
    .execute(admin.pool())
    .await
    .unwrap();
    let store = scheduler(store, OTHER_SLOT);
    let peer = scheduler(peer, OTHER_SLOT);
    let (one, two) = tokio::join!(published(&store), published(&peer));
    let store = store.store();
    assert_ne!(one, two);
    assert_eq!(store.finish(&old, &late).await.unwrap(), Ended::Fenced);
    assert_eq!(published_round(store, old.run_id).await, None);
    check(store, 2, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_read_keeps_the_owner_but_allows_later_monitoring() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    sqlx::query("ALTER TABLE ledger_line RENAME TO unavailable_ledger_line")
        .execute(admin.pool())
        .await
        .unwrap();
    let worker = scheduler(store, SLOT);
    assert!(!published(&worker).await);
    let store = worker.store();
    let run = owner(store).await.unwrap();
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM ledger_reconciliation_run WHERE run_id = $1")
            .bind(run)
            .fetch_one(store.writes())
            .await
            .unwrap();
    assert_eq!(outcome, "FAILED");
    sqlx::query("ALTER TABLE unavailable_ledger_line RENAME TO ledger_line")
        .execute(admin.pool())
        .await
        .unwrap();
    check(store, 1, false).await;
    let peer = scheduler(peer, OTHER_SLOT);
    assert_eq!(
        peer.run_slot().await.unwrap(),
        SlotRun::Ended(Ended::Kept(RunOutcome::Completed, ControlResult::Pass))
    );
    assert_eq!(owner(peer.store()).await, Some(run));
    check(store, 2, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_pass_needs_a_fresh_read_and_cannot_cover_a_mismatch() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    let old = checked_owner(&store).await;
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = now() - interval '4 minutes',
         read_at = now() - interval '3 minutes', ended_at = now() - interval '2 minutes',
         deadline_at = now() - interval '1 minute' WHERE run_id = $1",
    )
    .bind(old.run_id)
    .execute(admin.pool())
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now());
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency)
         VALUES ('lopsided', 'BANK', '', 1, 'KRW')",
    )
    .execute(admin.pool())
    .await
    .unwrap();
    assert!(!published(&scheduler(peer, OTHER_SLOT)).await);
    let fresh = owner(&store).await.unwrap();
    assert_ne!(fresh, old.run_id);
    let result: String =
        sqlx::query_scalar("SELECT result FROM ledger_reconciliation_run WHERE run_id = $1")
            .bind(fresh)
            .fetch_one(store.writes())
            .await
            .unwrap();
    assert_eq!(result, "MISMATCH");
    check(&store, 2, false).await;
    let worker = scheduler(store, Duration::from_secs(40 * YEAR));
    assert_eq!(
        worker.run_slot().await.unwrap(),
        SlotRun::Ended(Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch))
    );
    assert_eq!(owner(worker.store()).await, Some(fresh));
    check(worker.store(), 3, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_ledger_keeps_its_hold_while_one_worker_monitors_the_next_slot() {
    let (_postgres, _admin, store, peer) = super::limits_without_entries().await;
    let claim = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let read = store.read(&claim).await.unwrap();
    let empty = Ended::Kept(RunOutcome::Completed, ControlResult::NotApplicable);
    assert_eq!(store.finish(&claim, &read).await.unwrap(), empty);
    let one = scheduler(store, OTHER_SLOT);
    let two = scheduler(peer, OTHER_SLOT);
    let (left, right) = tokio::join!(one.run_slot(), two.run_slot());
    let mut outcomes = [left.unwrap(), right.unwrap()];
    outcomes.sort_by_key(|outcome| !matches!(outcome, SlotRun::Ended(_)));
    assert_eq!(outcomes[0], SlotRun::Ended(empty));
    assert!(!matches!(outcomes[1], SlotRun::Published(_)));
    assert_eq!(owner(one.store()).await, Some(claim.run_id));
    check(one.store(), 2, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn before_enforcement_the_scheduler_only_monitors() {
    let postgres = super::super::support::Postgres::start_used_before_the_handover().await;
    let worker = scheduler(super::instance(&postgres.database().await), SLOT);
    assert!(matches!(
        worker.run_slot().await.unwrap(),
        SlotRun::Ended(Ended::Kept(RunOutcome::Completed, _))
    ));
    assert_eq!(owner(worker.store()).await, None);
    let published: i64 =
        sqlx::query_scalar("SELECT count(payout_round_id) FROM ledger_reconciliation_run")
            .fetch_one(worker.store().writes())
            .await
            .unwrap();
    assert_eq!(published, 0);
}

const CLEAN: SlotRun = SlotRun::Ended(Ended::Kept(RunOutcome::Completed, ControlResult::Pass));

async fn slot(money: &Money, years: u64) -> SlotRun {
    scheduler(instance(&money.database), Duration::from_secs(years * YEAR))
        .run_slot()
        .await
        .unwrap()
}

async fn enforcing_with_a_payout() -> (Money, String) {
    let money = enforcing().await;
    let merchant = new_member();
    posted(&money, &merchant).await;
    (money, merchant)
}

#[tokio::test(flavor = "multi_thread")]
async fn without_limits_three_slots_reconcile_and_a_slot_with_limits_then_publishes() {
    let (money, merchant) = enforcing_with_a_payout().await;
    let before = control(&money).await;
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, CLEAN);
        assert_eq!(deciding_owner(&money).await, None);
    }
    assert_eq!(control(&money).await, before);
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    assert_eq!(rounds(&money).await, [1, 1]);
    assert!(matches!(slot(&money, 30).await, SlotRun::Published(_)));
    assert_eq!(rounds(&money).await, [2, 2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_a_deciding_read_is_followed_by_a_successor_that_ends_the_hold() {
    let (money, merchant) = enforcing_with_a_payout().await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let store = instance(&money.database);
    let old = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let read = store.read(&old).await.unwrap();
    stop_every_payout(&money).await;
    store.finish(&old, &read).await.unwrap();
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    assert_eq!(deciding_owner(&money).await, Some(old.run_id));
    assert!(matches!(slot(&money, 10).await, SlotRun::Published(_)));
    assert_eq!(deciding_owner(&money).await, None);
    assert_eq!(rounds(&money).await, [2, 2]);
    let published = control(&money).await;
    assert_eq!(slot(&money, 40).await, CLEAN);
    assert_eq!(deciding_owner(&money).await, None);
    assert_eq!(control(&money).await, published);
}

#[tokio::test(flavor = "multi_thread")]
async fn under_a_stop_three_slots_leave_the_control_and_the_rounds_and_the_lift_resumes_them() {
    let (money, merchant) = enforcing_with_a_payout().await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let stopped = stop_every_payout(&money).await;
    let under_the_stop = control(&money).await;
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, CLEAN);
        assert_eq!(deciding_owner(&money).await, None);
    }
    assert_eq!(control(&money).await, under_the_stop);
    assert_eq!(rounds(&money).await, [1, 1]);
    lift_the_stop(&money, &stopped).await;
    assert!(matches!(slot(&money, 30).await, SlotRun::Published(_)));
    assert_eq!(deciding_owner(&money).await, None);
    assert_eq!(rounds(&money).await, [2, 2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_for_the_limits_of_the_batches_is_approved_three_slots_later() {
    let (money, _) = enforcing_with_a_payout().await;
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
    .bind(PRICE)
    .execute(money.postgres.signed_in_as("maker").await.pool())
    .await
    .unwrap();
    for years in [100, 10, 40] {
        assert_eq!(slot(&money, years).await, CLEAN);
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
    assert_eq!(approved, (PRICE, PRICE));
}
