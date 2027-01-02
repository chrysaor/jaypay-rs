use std::time::Duration;

use jaypay_common::metrics::Metrics;
use money_service::{
    adapter::reconciliation::PgReconciliations,
    application::{Claim, Ended, ReconciliationBooks},
    domain::{ControlResult, RunOutcome},
};

use super::{
    Money, PRICE, StatusCode, approve_limit, blocked_by, control, enforcing, entries_of,
    lift_the_stop, new_member, paid_by, payout, posted, stop_every_payout,
};

#[path = "verification/scheduler.rs"]
mod scheduler;

struct Run {
    id: i64,
    block: i64,
}

async fn begin_run(money: &Money) -> Run {
    let mut tx = money.owner.begin().await.unwrap();
    let block = sqlx::query_scalar(
        "WITH changed AS (
           UPDATE payout_control SET revision = revision + 1, changed_at = now()
           RETURNING incarnation, revision
         )
         INSERT INTO payout_block (scope, cause, opened_incarnation, opened_revision, opened_at,
                                   last_observed_incarnation, last_observed_revision)
         SELECT 'GLOBAL', 'LEDGER', incarnation, revision, now(), incarnation, revision
         FROM changed RETURNING block_id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TABLE verification_owner (
            block_id bigint PRIMARY KEY REFERENCES payout_block,
            run_id bigint UNIQUE NOT NULL REFERENCES ledger_reconciliation_run
        )",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let id = register(&mut tx, block).await;
    sqlx::query("INSERT INTO verification_owner (block_id, run_id) VALUES ($1, $2)")
        .bind(block)
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    Run { id, block }
}

async fn register(tx: &mut sqlx::PgConnection, block: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ledger_reconciliation_run
         (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at)
         SELECT 'SCHEDULED', date_trunc('milliseconds', now()) +
             (SELECT count(*) + 1 FROM ledger_reconciliation_run WHERE instance = $1) * interval '1 microsecond',
         algorithm_version, $1, 'RUNNING', now(),
         now() + interval '10 minutes' FROM payout_control RETURNING run_id",
    )
    .bind(format!("verification-{block}"))
    .fetch_one(tx)
    .await
    .unwrap()
}

async fn recover(money: &Money, old: &Run) -> Option<Run> {
    let mut tx = money.owner.begin().await.unwrap();
    let block: Option<i64> = sqlx::query_scalar(
        "SELECT v.block_id FROM verification_owner v
         JOIN ledger_reconciliation_run r USING (run_id)
         JOIN payout_block b USING (block_id)
         CROSS JOIN payout_control c
         WHERE v.block_id = $1 AND v.run_id = $2 AND r.outcome = 'ABANDONED'
         AND b.closed_at IS NULL AND b.opened_incarnation = c.incarnation
         AND b.opened_revision = c.revision
         FOR UPDATE OF v",
    )
    .bind(old.block)
    .bind(old.id)
    .fetch_optional(&mut *tx)
    .await
    .unwrap();
    let Some(block) = block else {
        tx.rollback().await.unwrap();
        return None;
    };
    let id = register(&mut tx, block).await;
    sqlx::query("UPDATE verification_owner SET run_id = $1 WHERE block_id = $2")
        .bind(id)
        .bind(block)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    Some(Run { id, block })
}

async fn complete(money: &Money, run: &Run, result: &str) {
    assert!(try_complete(money, run, result).await);
}

async fn try_complete(money: &Money, run: &Run, result: &str) -> bool {
    let changed = sqlx::query(
        "UPDATE ledger_reconciliation_run SET outcome = 'COMPLETED', result = $2,
         scope = CASE WHEN $2 = 'PASS' THEN 'CLEAN' ELSE 'GLOBAL' END,
         merchant_overflow = false, merchant_differences = 0,
         read_at = now(), ended_at = now(), snapshot_xmin = 1, entries_counted = 0,
         lines_counted = 0, wallet_balances = 0, bank_claims = 0,
         observed_incarnation = c.incarnation, observed_revision = c.revision
         FROM payout_control c WHERE run_id = $1 AND outcome = 'RUNNING'",
    )
    .bind(run.id)
    .bind(result)
    .execute(money.owner.pool())
    .await
    .unwrap();
    changed.rows_affected() == 1
}

async fn publish(money: &Money, run: &Run) -> bool {
    try_publish(money, run).await.unwrap()
}

async fn try_publish(money: &Money, run: &Run) -> Result<bool, sqlx::Error> {
    let mut tx = money.owner.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'))")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT revision FROM payout_control FOR UPDATE")
        .execute(&mut *tx)
        .await?;
    let changed = sqlx::query(
        "UPDATE payout_block b SET closed_incarnation = c.incarnation, closed_at = now(),
         closed_revision = c.revision + 1
         FROM ledger_reconciliation_run r JOIN verification_owner v USING (run_id), payout_control c
         WHERE b.block_id = $1 AND v.block_id = b.block_id AND b.closed_at IS NULL AND b.cause = 'LEDGER'
         AND b.opened_revision = c.revision AND b.opened_incarnation = c.incarnation
         AND r.run_id = $2 AND r.instance = 'verification-' || b.block_id::text AND r.reason = 'SCHEDULED'
         AND r.outcome = 'COMPLETED' AND r.result = 'PASS'
         AND r.observed_incarnation = c.incarnation AND r.observed_revision = c.revision
         AND r.algorithm_version = c.algorithm_version AND r.read_at >= b.opened_at
         AND clock_timestamp() < r.deadline_at",
    )
    .bind(run.block)
    .bind(run.id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query("UPDATE payout_control SET revision = revision + 1, changed_at = now()")
        .execute(&mut *tx)
        .await?;
    let limits = sqlx::query(
        "UPDATE payout_usage SET round_id = round_id + 1
         WHERE incarnation = (SELECT incarnation FROM payout_control) AND currency = 'KRW'",
    )
    .execute(&mut *tx)
    .await?;
    assert_eq!(limits.rows_affected(), 1);
    tx.commit().await?;
    Ok(true)
}

async fn rounds(money: &Money) -> Vec<i64> {
    sqlx::query_scalar("SELECT round_id FROM payout_usage")
        .fetch_all(money.owner.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deciding_run_holds_new_entries_before_the_deadline() {
    let money = enforcing().await;
    let merchant = new_member();
    posted(&money, &merchant).await;
    let second = paid_by(&money, &merchant, PRICE).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let run = begin_run(&money).await;
    assert!(!publish(&money, &run).await);
    assert_eq!(rounds(&money).await, [1]);
    let (status, body) = payout(&money, &second, PRICE).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "PAYOUTS_BLOCKED");
    assert_eq!(entries_of(&money, &second).await, 0);
    complete(&money, &run, "PASS").await;
    assert!(publish(&money, &run).await);
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(payout(&money, &second, PRICE).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_or_a_stale_pass_keeps_the_hold_and_both_limits() {
    for result in ["MISMATCH", "PASS"] {
        let money = enforcing().await;
        let merchant = new_member();
        approve_limit(&money, None, 1).await;
        approve_limit(&money, Some(&merchant), 1).await;
        let run = begin_run(&money).await;
        complete(&money, &run, result).await;
        if result == "PASS" {
            stop_every_payout(&money).await;
        }
        let before = control(&money).await;
        assert!(!publish(&money, &run).await);
        assert_eq!(control(&money).await, before);
        assert_eq!(rounds(&money).await, [1]);
        let open: bool =
            sqlx::query_scalar("SELECT closed_at IS NULL FROM payout_block WHERE block_id = $1")
                .bind(run.block)
                .fetch_one(money.owner.pool())
                .await
                .unwrap();
        assert!(open);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_run_keeps_the_gate_until_a_fresh_verification_publishes_once() {
    let money = enforcing().await;
    let merchant = new_member();
    posted(&money, &merchant).await;
    let second = paid_by(&money, &merchant, PRICE).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let old = begin_run(&money).await;
    let abandoned = sqlx::query(
        "UPDATE ledger_reconciliation_run SET outcome = 'ABANDONED', result = 'INCOMPLETE',
         ended_at = now(), failure = 'interrupted' WHERE run_id = $1 AND outcome = 'RUNNING'",
    )
    .bind(old.id)
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(abandoned.rows_affected(), 1);
    assert!(!publish(&money, &old).await);
    assert_eq!(rounds(&money).await, [1]);
    let mut hold = money.owner.begin().await.unwrap();
    sqlx::query("LOCK TABLE verification_owner IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    let one = recover(&money, &old);
    tokio::pin!(one);
    let worker = tokio::select! {
        _ = &mut one => panic!("recovery bypassed the ownership update lock"),
        pid = blocked_by(money.database.pool(), blocker) => pid,
    };
    let two = recover(&money, &old);
    tokio::pin!(two);
    tokio::select! {
        _ = &mut two => panic!("peer bypassed the owner of the abandoned run"),
        _ = blocked_by(money.database.pool(), worker) => {}
    }
    hold.commit().await.unwrap();
    let next = one.await.unwrap();
    assert!(two.await.is_none());
    assert!(recover(&money, &old).await.is_none());
    assert!(!try_complete(&money, &old, "PASS").await);
    let abandoned: bool = sqlx::query_scalar(
        "SELECT outcome = 'ABANDONED' AND result = 'INCOMPLETE' FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(old.id)
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    assert!(abandoned);
    assert_eq!(next.block, old.block);
    assert_ne!(next.id, old.id);
    assert!(!publish(&money, &old).await);
    assert_eq!(payout(&money, &second, PRICE).await.0, StatusCode::CONFLICT);
    assert_eq!(entries_of(&money, &second).await, 0);
    complete(&money, &next, "PASS").await;
    assert!(publish(&money, &next).await);
    assert!(!publish(&money, &old).await);
    assert!(!publish(&money, &next).await);
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(payout(&money, &second, PRICE).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_matching_pass_from_another_run_cannot_release_the_owners_hold() {
    let money = enforcing().await;
    let merchant = new_member();
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let owner = begin_run(&money).await;
    let before = control(&money).await;
    complete(&money, &owner, "PASS").await;
    let mut tx = money.owner.begin().await.unwrap();
    let other = Run {
        id: register(&mut tx, owner.block).await,
        block: owner.block,
    };
    tx.commit().await.unwrap();
    assert_ne!(other.id, owner.id);
    complete(&money, &other, "PASS").await;
    assert!(!publish(&money, &other).await);
    assert_eq!(rounds(&money).await, [1]);
    assert_eq!(control(&money).await, before);
    let open: bool =
        sqlx::query_scalar("SELECT closed_at IS NULL FROM payout_block WHERE block_id = $1")
            .bind(owner.block)
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert!(open);
    assert!(publish(&money, &owner).await);
    assert_eq!(rounds(&money).await, [2]);
}

const YEAR: u64 = 365 * 24 * 60 * 60;
const SLOT: Duration = Duration::from_secs(100 * YEAR);
const BUDGET: Duration = Duration::from_secs(300);
const PASS: Ended = Ended::Kept(RunOutcome::Completed, ControlResult::Pass);

async fn checked_pass(store: &PgReconciliations, claim: &Claim) {
    let read = store.read(claim).await.unwrap();
    assert_eq!(store.finish(claim, &read).await.unwrap(), PASS);
}

async fn round_opened_by(store: &PgReconciliations, run: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT payout_round_id FROM ledger_reconciliation_run WHERE run_id = $1")
        .bind(run)
        .fetch_one(store.writes())
        .await
        .unwrap()
}

async fn hold_of_0_23_0(money: &Money) -> Option<i64> {
    sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn enforcing_with_limits() -> (Money, String) {
    let money = enforcing().await;
    let merchant = new_member();
    posted(&money, &merchant).await;
    approve_limit(&money, None, 2).await;
    approve_limit(&money, Some(&merchant), 2).await;
    (money, merchant)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_reading_holds_no_payout_while_it_reads_and_opens_the_round_at_its_end() {
    let (money, merchant) = enforcing_with_limits().await;
    let fresh = paid_by(&money, &merchant, PRICE).await;
    let store = money.reconciliations.store();
    let before = control(&money).await;

    let claim = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    let read = store.read(&claim).await.unwrap();
    let (status, recorded) = payout(&money, &fresh, PRICE).await;
    let while_it_reads = (
        control(&money).await,
        hold_of_0_23_0(&money).await,
        rounds(&money).await,
    );
    let ended = store.finish(&claim, &read).await.unwrap();

    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(while_it_reads, (before, None, vec![1]));
    assert_eq!(ended, PASS);
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(round_opened_by(store, claim.run_id).await, Some(2));
    assert_eq!(control(&money).await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_finds_a_mismatch_opens_no_round_and_stops_the_payouts() {
    let (money, merchant) = enforcing_with_limits().await;
    let fresh = paid_by(&money, &merchant, PRICE).await;
    let store = money.reconciliations.store();
    let claim = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now());
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency)
         VALUES ('lopsided', 'BANK', '', 1, 'KRW')",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();

    let read = store.read(&claim).await.unwrap();
    let ended = store.finish(&claim, &read).await.unwrap();

    assert_eq!(
        ended,
        Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch)
    );
    assert_eq!(round_opened_by(store, claim.run_id).await, None);
    assert_eq!(rounds(&money).await, [1]);
    let (status, refused) = payout(&money, &fresh, PRICE).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED");
    assert_eq!(entries_of(&money, &fresh).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_that_fails_at_the_end_of_a_reading_keeps_neither_its_round_nor_its_result() {
    let (money, _) = enforcing_with_limits().await;
    let store = money.reconciliations.store();
    let before = control(&money).await;
    let claim = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    let read = store.read(&claim).await.unwrap();
    sqlx::raw_sql(
        "CREATE FUNCTION fail_round() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'round commit failed'; END; $$;
         CREATE CONSTRAINT TRIGGER fail_round AFTER UPDATE ON payout_usage
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_round()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();

    let failed = store.finish(&claim, &read).await;

    assert!(failed.is_err());
    assert_eq!(rounds(&money).await, [1]);
    assert_eq!(control(&money).await, before);
    let kept: (String, Option<i64>) = sqlx::query_as(
        "SELECT outcome, payout_round_id FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(claim.run_id)
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(kept, ("RUNNING".to_owned(), None));
    sqlx::query("DROP TRIGGER fail_round ON payout_usage")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(store.finish(&claim, &read).await.unwrap(), PASS);
    assert_eq!(rounds(&money).await, [2]);
    assert_eq!(round_opened_by(store, claim.run_id).await, Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_of_a_usage_of_another_restore_opens_no_round() {
    let (money, _) = enforcing_with_limits().await;
    let store = money.reconciliations.store();
    sqlx::query("UPDATE payout_usage SET incarnation = gen_random_uuid()")
        .execute(money.owner.pool())
        .await
        .unwrap();

    let claim = store.claim_slot(SLOT, BUDGET).await.unwrap().unwrap();
    checked_pass(store, &claim).await;

    assert_eq!(rounds(&money).await, [1]);
    assert_eq!(round_opened_by(store, claim.run_id).await, None);
}

async fn zero_limits() -> (
    super::support::Postgres,
    jaypay_common::database::Database,
    PgReconciliations,
    PgReconciliations,
) {
    let (postgres, owner, store, peer) = limits_without_entries().await;
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('balanced', now());
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency)
         VALUES ('balanced', 'BANK', '', 1, 'KRW'), ('balanced', 'FEE_REVENUE', '', -1, 'KRW')",
    )
    .execute(owner.pool())
    .await
    .unwrap();
    (postgres, owner, store, peer)
}

fn instance(db: &jaypay_common::database::Database) -> PgReconciliations {
    use money_service::adapter::metrics::{LedgerGauges, ReconciliationMetrics};
    let metrics = Metrics::default();
    PgReconciliations::new(
        db.pool().clone(),
        db.pool().clone(),
        &new_member(),
        LedgerGauges::new(&metrics),
        ReconciliationMetrics::new(&metrics),
        crate::support::business_zone(),
    )
}

async fn limits_without_entries() -> (
    super::support::Postgres,
    jaypay_common::database::Database,
    PgReconciliations,
    PgReconciliations,
) {
    let postgres = super::support::Postgres::start().await;
    let owner = postgres.owner().await;
    let store = instance(&postgres.database().await);
    let peer = instance(&postgres.database().await);
    sqlx::raw_sql(
        "INSERT INTO payout_usage (currency, incarnation, round_id, round_amount, unresolved_amount)
         SELECT 'KRW', incarnation, 1, 0, 0 FROM payout_control;
         INSERT INTO payout_total_limit (currency, round_amount, unresolved_amount) VALUES ('KRW', 0, 0)",
    )
    .execute(owner.pool())
    .await
    .unwrap();
    (postgres, owner, store, peer)
}
