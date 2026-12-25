use super::{
    BUDGET, ControlResult, Ended, OTHER_SLOT, PgReconciliations, ReconciliationBooks, RunOutcome,
    SLOT, YEAR, checked_owner, published_round, zero_limits,
};
use std::time::Duration;

use money_service::{
    RECONCILIATION_TIMING, Reconciliations,
    application::{ReconciliationTiming, SlotRun},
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
    .with_deciding_rounds(true)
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
async fn ordinary_reconciliation_preserves_a_pending_hold_on_rollback() {
    let (_postgres, _admin, store, peer) = zero_limits().await;
    let old = checked_owner(&store).await;
    let worker = Reconciliations::new(
        peer,
        ReconciliationTiming {
            every: OTHER_SLOT,
            ..RECONCILIATION_TIMING
        },
    );
    assert!(matches!(
        worker.run_slot().await.unwrap(),
        SlotRun::Ended(_)
    ));
    assert_eq!(published_round(&store, old.run_id).await, None);
    assert_eq!(owner(&store).await, Some(old.run_id));
    check(&store, 2, false).await;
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
