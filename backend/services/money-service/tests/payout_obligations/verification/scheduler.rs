use super::{
    BUDGET, ControlResult, Ended, OTHER_SLOT, PgReconciliations, ReconciliationBooks, RunOutcome,
    SLOT, checked_owner, published_round, zero_limits,
};
use std::time::Duration;

async fn owner(store: &PgReconciliations) -> Option<i64> {
    sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
        .fetch_one(store.writes())
        .await
        .unwrap()
}

async fn tick(store: &PgReconciliations, every: Duration) -> bool {
    store.sweep(Duration::ZERO).await.unwrap();
    let claim = match owner(store).await {
        Some(run) => {
            if store.publish_deciding_round(run).await.unwrap() {
                return true;
            }
            store
                .recover_deciding_slot(run, every, BUDGET)
                .await
                .unwrap()
        }
        None => store.claim_deciding_slot(every, BUDGET).await.unwrap(),
    };
    let Some(claim) = claim else {
        return false;
    };
    let read = match store.read(&claim).await {
        Ok(read) => read,
        Err(error) => {
            store.not_read(&claim, &error).await.unwrap();
            return false;
        }
    };
    store.finish(&claim, &read).await.unwrap()
        == Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
        && store.publish_deciding_round(claim.run_id).await.unwrap()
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
    let (one, two) = tokio::join!(tick(&store, SLOT), tick(&peer, SLOT));
    assert_ne!(one, two);
    assert!(!tick(&peer, SLOT).await);
    check(&store, 1, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_publishes_a_kept_pass_without_claiming_another_slot() {
    let (_postgres, _admin, store, peer) = zero_limits().await;
    let old = checked_owner(&store).await;
    check(&store, 1, false).await;
    assert!(tick(&peer, OTHER_SLOT).await);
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
    let (one, two) = tokio::join!(tick(&store, OTHER_SLOT), tick(&peer, OTHER_SLOT));
    assert_ne!(one, two);
    assert_eq!(store.finish(&old, &late).await.unwrap(), Ended::Fenced);
    assert_eq!(published_round(&store, old.run_id).await, None);
    check(&store, 2, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_read_keeps_the_owner_and_excludes_later_slots() {
    let (_postgres, admin, store, peer) = zero_limits().await;
    sqlx::query("ALTER TABLE ledger_line RENAME TO unavailable_ledger_line")
        .execute(admin.pool())
        .await
        .unwrap();
    assert!(!tick(&store, SLOT).await);
    let run = owner(&store).await.unwrap();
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
    assert!(!tick(&peer, OTHER_SLOT).await);
    assert_eq!(owner(&peer).await, Some(run));
    check(&store, 1, false).await;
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
    assert!(!tick(&peer, OTHER_SLOT).await);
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
}
