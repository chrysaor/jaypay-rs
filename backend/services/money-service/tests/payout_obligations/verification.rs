use std::time::Duration;

use jaypay_common::metrics::Metrics;
use money_service::{
    adapter::reconciliation::PgReconciliations,
    application::{Claim, Ended, PayoutRounds, ReconciliationBooks, Unread},
    domain::{ControlResult, RunOutcome},
};

use serde_json::json;

use super::{
    Money, PRICE, Reservation, StatusCode, approve_limit, blocked_by, control, enforcing,
    entries_of, generated, new_member, paid_by, payout, posted, recorded_usage, reserve,
    stop_every_payout,
};

#[path = "verification/scheduler.rs"]
mod scheduler;

pub(super) struct Run {
    id: i64,
    block: i64,
}

pub(super) async fn begin_run(money: &Money) -> Run {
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
        "UPDATE payout_budget_limit SET round_id = round_id + 1
         WHERE incarnation = (SELECT incarnation FROM payout_control) AND currency = 'KRW'",
    )
    .execute(&mut *tx)
    .await?;
    assert_eq!(limits.rows_affected(), 2);
    tx.commit().await?;
    Ok(true)
}

async fn rounds(money: &Money) -> Vec<i64> {
    sqlx::query_scalar("SELECT round_id FROM payout_budget_limit ORDER BY merchant_id")
        .fetch_all(money.owner.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deciding_run_holds_new_entries_and_reservations_before_the_deadline() {
    let money = enforcing().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
    let second = paid_by(&money, &merchant, PRICE).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let run = begin_run(&money).await;
    assert!(!publish(&money, &run).await);
    assert_eq!(rounds(&money).await, [1, 1]);
    let result = reserve(
        &money.database,
        control(&money).await,
        &first,
        &new_member(),
    )
    .await
    .unwrap();
    let (status, body) = payout(&money, &second, PRICE).await;
    assert_eq!(
        (result, status),
        (Reservation::Refused, StatusCode::CONFLICT),
        "{body}"
    );
    assert_eq!(body["error"], "PAYOUTS_BLOCKED");
    assert_eq!(entries_of(&money, &second).await, 0);
    assert_eq!(recorded_usage(&money).await, (0, 0));
    complete(&money, &run, "PASS").await;
    assert!(publish(&money, &run).await);
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(payout(&money, &second, PRICE).await.0, StatusCode::OK);
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &first,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Recorded
    );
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
        assert_eq!(rounds(&money).await, [1, 1]);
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
async fn competing_publishers_advance_once_and_do_not_release_outstanding_usage() {
    let money = enforcing().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
    let second = posted(&money, &merchant).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &first,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Recorded
    );
    let run = begin_run(&money).await;
    complete(&money, &run, "PASS").await;
    let mut hold = money.owner.begin().await.unwrap();
    sqlx::query("LOCK TABLE payout_budget_limit IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    let one = publish(&money, &run);
    tokio::pin!(one);
    let worker = tokio::select! {
        result = &mut one => panic!("publisher bypassed the limit update lock {result:?}"),
        pid = blocked_by(money.database.pool(), blocker) => pid,
    };
    let two = publish(&money, &run);
    tokio::pin!(two);
    tokio::select! {
        result = &mut two => panic!("peer bypassed the budget lock {result:?}"),
        _ = blocked_by(money.database.pool(), worker) => {}
    }
    hold.commit().await.unwrap();
    assert!(one.await);
    assert!(!two.await);
    assert_eq!(rounds(&money).await, [2, 2]);
    let seen = control(&money).await;
    let key = new_member();
    assert_eq!(
        reserve(&money.database, seen, &second, &key).await.unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    sqlx::query("UPDATE payout_budget_limit SET unresolved_count = 2, unresolved_amount = $1")
        .bind(2 * PRICE)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        reserve(&money.database, seen, &second, &key).await.unwrap(),
        Reservation::Recorded
    );
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupted_run_keeps_the_gate_until_a_fresh_verification_publishes_once() {
    let money = enforcing().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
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
    assert_eq!(rounds(&money).await, [1, 1]);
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
    let key = new_member();
    assert_eq!(
        reserve(&money.database, control(&money).await, &first, &key)
            .await
            .unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (0, 0));
    complete(&money, &next, "PASS").await;
    assert!(publish(&money, &next).await);
    assert!(!publish(&money, &old).await);
    assert!(!publish(&money, &next).await);
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(payout(&money, &second, PRICE).await.0, StatusCode::OK);
    assert_eq!(
        reserve(&money.database, control(&money).await, &first, &key)
            .await
            .unwrap(),
        Reservation::Recorded
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_publication_commit_preserves_the_hold_and_usage_until_retry() {
    let money = enforcing().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
    let second = posted(&money, &merchant).await;
    approve_limit(&money, None, 2).await;
    approve_limit(&money, Some(&merchant), 2).await;
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &first,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Recorded
    );
    let run = begin_run(&money).await;
    complete(&money, &run, "PASS").await;
    let before = control(&money).await;
    sqlx::raw_sql(
        "CREATE FUNCTION fail_publication() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'publication commit failed'; END; $$;
         CREATE CONSTRAINT TRIGGER fail_publication AFTER UPDATE ON payout_budget_limit
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_publication()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let error = try_publish(&money, &run).await.unwrap_err();
    let db = error.as_database_error().unwrap();
    assert_eq!(db.code().as_deref(), Some("P0001"));
    assert_eq!(db.message(), "publication commit failed");
    let open: bool =
        sqlx::query_scalar("SELECT closed_at IS NULL FROM payout_block WHERE block_id = $1")
            .bind(run.block)
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert!(open);
    assert_eq!(control(&money).await, before);
    assert_eq!(rounds(&money).await, [1, 1]);
    let key = new_member();
    assert_eq!(
        reserve(&money.database, before, &second, &key)
            .await
            .unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    sqlx::query("DROP TRIGGER fail_publication ON payout_budget_limit")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(publish(&money, &run).await);
    assert!(!publish(&money, &run).await);
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    assert_eq!(
        reserve(&money.database, control(&money).await, &second, &key)
            .await
            .unwrap(),
        Reservation::Recorded
    );
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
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
    assert_eq!(rounds(&money).await, [1, 1]);
    assert_eq!(control(&money).await, before);
    let open: bool =
        sqlx::query_scalar("SELECT closed_at IS NULL FROM payout_block WHERE block_id = $1")
            .bind(owner.block)
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert!(open);
    assert!(publish(&money, &owner).await);
    assert_eq!(rounds(&money).await, [2, 2]);
}

const YEAR: u64 = 365 * 24 * 60 * 60;
const SLOT: Duration = Duration::from_secs(100 * YEAR);
const OTHER_SLOT: Duration = Duration::from_secs(10 * YEAR);
const BUDGET: Duration = Duration::from_secs(300);

fn worker(money: &Money) -> money_service::Reconciliations {
    money_service::reconciliations(
        &money.database,
        &money.settings,
        &Metrics::default(),
        &new_member(),
        2,
        super::support::RECONCILIATION_TIMING,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn deciding_slot_holds_both_new_writes_but_keeps_inquiry_and_ledger_reads() {
    let money = enforcing().await;
    let merchant = new_member();
    let reserved = posted(&money, &merchant).await;
    let pending = posted(&money, &merchant).await;
    let fresh = paid_by(&money, &merchant, PRICE).await;
    approve_limit(&money, None, 2).await;
    approve_limit(&money, Some(&merchant), 2).await;
    let key = new_member();
    let db = &money.database;
    assert_eq!(
        reserve(db, control(&money).await, &reserved, &key)
            .await
            .unwrap(),
        Reservation::Recorded
    );
    let claim = money
        .reconciliations
        .store()
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let current = control(&money).await;
    let first = payout(&money, &fresh, PRICE).await;
    let second = reserve(db, current, &pending, &new_member()).await.unwrap();
    assert_eq!(
        (first.0, second),
        (StatusCode::CONFLICT, Reservation::Refused)
    );
    assert_eq!(first.1["error"], "PAYOUTS_BLOCKED");
    assert_eq!(entries_of(&money, &fresh).await, 0);
    assert_eq!(
        reserve(db, current, &reserved, &key).await.unwrap(),
        Reservation::InquireOnly
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    assert_eq!(money.get("/ledger/reconciliation").await.0, StatusCode::OK);
    assert_eq!(deciding_owner(&money).await, Some(claim.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
    assert!(claim.left() > Duration::ZERO);
}

async fn deciding_owner(money: &Money) -> Option<i64> {
    sqlx::query_scalar("SELECT deciding_run_id FROM payout_control")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn deciding_slots_compete_for_one_owner_and_a_failed_read_keeps_the_hold() {
    let money = enforcing().await;
    let merchant = new_member();
    let pending = posted(&money, &merchant).await;
    let fresh = paid_by(&money, &merchant, PRICE).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let before = control(&money).await;
    let peer = worker(&money);
    let store = money.reconciliations.store();
    let (left, right) = tokio::join!(
        store.claim_deciding_slot(SLOT, BUDGET),
        peer.store().claim_deciding_slot(OTHER_SLOT, BUDGET),
    );
    let (winner, loser, other_slot) = match (left.unwrap(), right.unwrap()) {
        (Some(owner), None) => (owner, peer.store(), OTHER_SLOT),
        (None, Some(owner)) => (owner, store, SLOT),
        result => panic!("Expected a single deciding run, got {result:?}"),
    };
    assert_eq!(deciding_owner(&money).await, Some(winner.run_id));
    assert_eq!(control(&money).await.revision, before.revision + 1);
    let unread = Unread::Failed("The ledger could not be read".to_owned());
    store.not_read(&winner, &unread).await.unwrap();
    assert_eq!(money.get("/ledger/reconciliation").await.0, StatusCode::OK);
    assert!(
        loser
            .claim_deciding_slot(other_slot, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(deciding_owner(&money).await, Some(winner.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
    assert_eq!(payout(&money, &fresh, PRICE).await.0, StatusCode::CONFLICT);
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &pending,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Refused
    );
    assert_eq!(entries_of(&money, &fresh).await, 0);
    assert_eq!(recorded_usage(&money).await, (0, 0));
    assert!(
        loser
            .claim_slot(other_slot, BUDGET)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deciding_slot_commit_failure_rolls_back_the_owner_control_and_run() {
    let money = enforcing().await;
    let merchant = new_member();
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    let before = control(&money).await;
    let store = money.reconciliations.store();
    sqlx::raw_sql(
        "CREATE FUNCTION fail_deciding_claim() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'deciding commit failed'; END; $$;
         CREATE CONSTRAINT TRIGGER fail_claim AFTER UPDATE ON payout_control
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
         WHEN (NEW.deciding_run_id IS NOT NULL)
         EXECUTE FUNCTION fail_deciding_claim()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert!(store.claim_deciding_slot(SLOT, BUDGET).await.is_err());
    assert_eq!(deciding_owner(&money).await, None);
    assert_eq!(control(&money).await, before);
    assert_eq!(rounds(&money).await, [1, 1]);
    sqlx::query("DROP TRIGGER fail_claim ON payout_control")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let retried = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(deciding_owner(&money).await, Some(retried.run_id));
    assert_eq!(control(&money).await.revision, before.revision + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn deciding_slot_stops_waiting_for_registration_before_it_stalls_other_payouts() {
    use money_service::adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::PgReconciliations,
    };
    let postgres = super::support::Postgres::start().await;
    let owner = postgres.owner().await;
    let state = || async {
        sqlx::query_as::<_, (uuid::Uuid, i64, Option<i64>)>(
            "SELECT incarnation, revision, deciding_run_id FROM payout_control",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap()
    };
    let before = state().await;
    let metrics = Metrics::default();
    let db = jaypay_common::database::Database::connect_sized(
        &postgres.url,
        None,
        &metrics,
        Duration::from_secs(10),
        jaypay_common::database::Pool {
            lock_wait: Duration::from_secs(8),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let store = PgReconciliations::new(
        db.pool().clone(),
        db.pool().clone(),
        &new_member(),
        LedgerGauges::new(&metrics),
        ReconciliationMetrics::new(&metrics),
    );
    let mut blocker = owner.begin().await.unwrap();
    sqlx::query("LOCK TABLE ledger_reconciliation_run IN SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *blocker)
        .await
        .unwrap();
    let claim = store.claim_deciding_slot(SLOT, Duration::from_secs(2));
    tokio::pin!(claim);
    tokio::select! {
        result = &mut claim => panic!("The run never waited for registration {result:?}"),
        _ = blocked_by(owner.pool(), pid) => {}
    }
    let result = tokio::time::timeout(Duration::from_secs(4), claim)
        .await
        .expect("A blocked registration kept the payout locks beyond its budget");
    assert!(result.is_err());
    assert_eq!(state().await, before);
    blocker.rollback().await.unwrap();
    assert!(
        store
            .claim_deciding_slot(SLOT, BUDGET)
            .await
            .unwrap()
            .is_some()
    );
}

async fn checked_pass(store: &PgReconciliations, claim: &Claim) {
    let read = store.read(claim).await.unwrap();
    assert_eq!(
        store.finish(claim, &read).await.unwrap(),
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );
}

async fn published_round(store: &PgReconciliations, run: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT payout_round_id FROM ledger_reconciliation_run WHERE run_id = $1")
        .bind(run)
        .fetch_one(store.writes())
        .await
        .unwrap()
}

async fn ready_to_publish(money: &Money) -> Claim {
    let merchant = new_member();
    posted(money, &merchant).await;
    approve_limit(money, None, 1).await;
    approve_limit(money, Some(&merchant), 1).await;
    checked_owner(money.reconciliations.store()).await
}

async fn checked_owner(store: &PgReconciliations) -> Claim {
    let claim = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    checked_pass(store, &claim).await;
    claim
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_a_clean_owner_advances_both_limits_once() {
    let money = enforcing().await;
    let merchant = new_member();
    let reserved = posted(&money, &merchant).await;
    let pending = posted(&money, &merchant).await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&merchant), 1).await;
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &reserved,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Recorded
    );
    let store = money.reconciliations.store();
    let peer = worker(&money);
    let claim = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let held = control(&money).await;
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    checked_pass(store, &claim).await;
    assert_eq!(rounds(&money).await, [1, 1]);
    let (one, two) = tokio::join!(
        store.publish_deciding_round(claim.run_id),
        peer.store().publish_deciding_round(claim.run_id)
    );
    assert_ne!(one.unwrap(), two.unwrap());
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(deciding_owner(&money).await, None);
    assert_eq!(control(&money).await.revision, held.revision + 1);
    assert_eq!(published_round(store, claim.run_id).await, Some(2));
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(
        reserve(
            &money.database,
            control(&money).await,
            &pending,
            &new_member()
        )
        .await
        .unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_one_successor_of_an_abandoned_run_keeps_the_hold() {
    recover_with_gap(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_replaces_a_pass_when_another_run_closed_the_gap() {
    recover_with_gap(true).await;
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
        "INSERT INTO payout_budget_limit (incarnation, round_id, currency, merchant_id, round_count,
              round_amount, unresolved_count, unresolved_amount)
         SELECT incarnation, 1, 'KRW', merchant, 0, 0, 0, 0 FROM payout_control
         CROSS JOIN (VALUES (NULL::bigint), (1)) AS merchants(merchant)",
    )
    .execute(owner.pool())
    .await
    .unwrap();
    (postgres, owner, store, peer)
}

async fn recover_with_gap(another_closes: bool) {
    let (_postgres, owner, store, peer) = zero_limits().await;
    let old = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let late = store.read(&old).await.unwrap();
    assert!(
        peer.recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query("UPDATE ledger_reconciliation_run SET started_at = clock_timestamp() - interval '2 seconds', deadline_at = clock_timestamp() - interval '1 second' WHERE run_id = $1")
        .bind(old.run_id).execute(owner.pool()).await.unwrap();
    assert_eq!(store.sweep(Duration::ZERO).await.unwrap(), 1);
    let gaps = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM payout_block WHERE cause='EVIDENCE_GAP' AND closed_at IS NULL",
        )
        .fetch_one(owner.pool())
        .await
        .unwrap()
    };
    assert_eq!(gaps().await, 1);
    let (left, right) = tokio::join!(
        store.recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET),
        peer.recover_deciding_slot(old.run_id, Duration::from_secs(3 * YEAR), BUDGET)
    );
    let fresh = match (left.unwrap(), right.unwrap()) {
        (Some(claim), None) | (None, Some(claim)) => claim,
        result => panic!("Expected one recovery, got {result:?}"),
    };
    assert_ne!(old.run_id, fresh.run_id);
    assert_eq!(store.finish(&old, &late).await.unwrap(), Ended::Fenced);
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    assert_eq!(published_round(&store, old.run_id).await, None);
    let held = || async {
        sqlx::query_scalar::<_, Option<i64>>("SELECT deciding_run_id FROM payout_control")
            .fetch_one(owner.pool())
            .await
            .unwrap()
    };
    assert_eq!(held().await, Some(fresh.run_id));
    let fresh = if another_closes {
        let snapshot = store.read(&fresh).await.unwrap();
        let ordinary = peer.start(BUDGET).await.unwrap();
        checked_pass(&peer, &ordinary).await;
        assert_eq!(gaps().await, 0);
        assert_eq!(
            store.finish(&fresh, &snapshot).await.unwrap(),
            Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
        );
        assert!(!store.publish_deciding_round(fresh.run_id).await.unwrap());
        assert_eq!(published_round(&store, fresh.run_id).await, None);
        peer.recover_deciding_slot(fresh.run_id, Duration::from_secs(13 * YEAR), BUDGET)
            .await
            .unwrap()
            .unwrap()
    } else {
        fresh
    };
    checked_pass(&store, &fresh).await;
    assert!(
        peer.recover_deciding_slot(fresh.run_id, Duration::from_secs(12 * YEAR), BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(gaps().await, 0);
    assert_eq!(held().await, Some(fresh.run_id));
    assert!(peer.publish_deciding_round(fresh.run_id).await.unwrap());
    assert_eq!(held().await, None);
    assert_eq!(published_round(&store, fresh.run_id).await, Some(2));
    let limits: Vec<(i64,i64,i64,i64,i64)> = sqlx::query_as("SELECT round_id, round_count, round_amount, unresolved_count, unresolved_amount FROM payout_budget_limit")
        .fetch_all(owner.pool()).await.unwrap();
    assert_eq!(limits, [(2, 0, 0, 0, 0); 2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_an_unrelated_pass_or_a_later_stop_cannot_publish() {
    let money = enforcing().await;
    let claim = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    let other = store.claim_slot(OTHER_SLOT, BUDGET).await.unwrap().unwrap();
    checked_pass(store, &other).await;
    assert!(!store.publish_deciding_round(other.run_id).await.unwrap());
    assert_eq!(published_round(store, other.run_id).await, None);
    stop_every_payout(&money).await;
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(published_round(store, claim.run_id).await, None);
    assert_eq!(deciding_owner(&money).await, Some(claim.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_a_split_round_or_expired_pass_keeps_the_hold() {
    let money = enforcing().await;
    let claim = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2 WHERE merchant_id IS NOT NULL")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(rounds(&money).await, [2, 1]);
    assert_eq!(published_round(store, claim.run_id).await, None);
    sqlx::query("UPDATE payout_budget_limit SET round_id = 1")
        .execute(money.owner.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE ledger_reconciliation_run SET started_at = now() - interval '2 seconds', deadline_at = now() - interval '1 second' WHERE run_id = $1")
        .bind(claim.run_id).execute(money.owner.pool()).await.unwrap();
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(deciding_owner(&money).await, Some(claim.run_id));
    assert_eq!(published_round(store, claim.run_id).await, None);
    assert_eq!(rounds(&money).await, [1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_publication_commit_failure_rolls_back_the_audit_and_both_limits() {
    let money = enforcing().await;
    let claim = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    let before = control(&money).await;
    sqlx::raw_sql(
        "CREATE FUNCTION fail_round() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'round commit failed'; END; $$;
         CREATE CONSTRAINT TRIGGER fail_round AFTER UPDATE ON payout_budget_limit
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_round()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert!(store.publish_deciding_round(claim.run_id).await.is_err());
    assert_eq!(deciding_owner(&money).await, Some(claim.run_id));
    assert_eq!(control(&money).await, before);
    assert_eq!(published_round(store, claim.run_id).await, None);
    assert_eq!(rounds(&money).await, [1, 1]);
    sqlx::query("DROP TRIGGER fail_round ON payout_budget_limit")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(store.publish_deciding_round(claim.run_id).await.unwrap());
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(published_round(store, claim.run_id).await, Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_round_a_real_ledger_mismatch_keeps_the_hold_and_both_limits() {
    let money = enforcing().await;
    approve_limit(&money, None, 1).await;
    approve_limit(&money, Some(&new_member()), 1).await;
    let store = money.reconciliations.store();
    let claim = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now());
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency)
         VALUES ('lopsided', 'BANK', '', 1, 'KRW')",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let read = store.read(&claim).await.unwrap();
    assert_eq!(
        store.finish(&claim, &read).await.unwrap(),
        Ended::Kept(RunOutcome::Completed, ControlResult::Mismatch)
    );
    assert!(
        store
            .recover_deciding_slot(claim.run_id, OTHER_SLOT, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(published_round(store, claim.run_id).await, None);
    assert_eq!(deciding_owner(&money).await, Some(claim.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
}

async fn expire_pass(money: &Money, run: i64, deadline: bool) {
    let changed = sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = now() - interval '2 hours',
         read_at = now() - CASE WHEN $2 THEN interval '5 minutes' ELSE interval '90 minutes' END,
         ended_at = now() - interval '2 minutes',
         deadline_at = now() + CASE WHEN $2 THEN interval '-1 minute' ELSE interval '5 minutes' END
         WHERE run_id = $1 AND outcome = 'COMPLETED' AND result = 'PASS'",
    )
    .bind(run)
    .bind(deadline)
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_one_successor_of_an_expired_pass_must_read_again() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    let peer = worker(&money);
    let held = control(&money).await;
    assert!(
        store
            .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(control(&money).await, held);
    expire_pass(&money, old.run_id, true).await;
    let (left, right, late) = tokio::join!(
        store.recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET),
        peer.store()
            .recover_deciding_slot(old.run_id, Duration::from_secs(3 * YEAR), BUDGET),
        store.publish_deciding_round(old.run_id)
    );
    assert!(!late.unwrap());
    let fresh = match (left.unwrap(), right.unwrap()) {
        (Some(claim), None) | (None, Some(claim)) => claim,
        result => panic!("Expected one successor of the expired pass, got {result:?}"),
    };
    assert_ne!(old.run_id, fresh.run_id);
    assert_eq!(deciding_owner(&money).await, Some(fresh.run_id));
    assert_eq!(control(&money).await.revision, held.revision + 1);
    assert!(!store.publish_deciding_round(fresh.run_id).await.unwrap());
    assert_eq!(rounds(&money).await, [1, 1]);
    let pending = paid_by(&money, &new_member(), PRICE).await;
    assert_eq!(
        payout(&money, &pending, PRICE).await.0,
        StatusCode::CONFLICT
    );
    checked_pass(store, &fresh).await;
    let (one, two) = tokio::join!(
        store.publish_deciding_round(fresh.run_id),
        peer.store().publish_deciding_round(fresh.run_id)
    );
    assert_ne!(one.unwrap(), two.unwrap());
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    assert_eq!(published_round(store, old.run_id).await, None);
    assert_eq!(published_round(store, fresh.run_id).await, Some(2));
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(deciding_owner(&money).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_old_evidence_before_the_deadline_survives_a_failed_takeover() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    expire_pass(&money, old.run_id, false).await;
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    let held = control(&money).await;
    sqlx::raw_sql(
        "CREATE FUNCTION fail_takeover() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'takeover commit failed'; END; $$;
         CREATE CONSTRAINT TRIGGER fail_takeover AFTER UPDATE ON payout_control
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (OLD.deciding_run_id IS DISTINCT FROM NEW.deciding_run_id)
         EXECUTE FUNCTION fail_takeover()",
    ).execute(money.owner.pool()).await.unwrap();
    assert!(
        store
            .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
            .await
            .is_err()
    );
    assert_eq!(control(&money).await, held);
    assert_eq!(deciding_owner(&money).await, Some(old.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
    sqlx::query("DROP TRIGGER fail_takeover ON payout_control")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let fresh = store
        .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    checked_pass(store, &fresh).await;
    assert!(store.publish_deciding_round(fresh.run_id).await.unwrap());
    assert_eq!(rounds(&money).await, [2, 2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_an_expired_pass_cannot_cross_a_restore() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    expire_pass(&money, old.run_id, true).await;
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(
        store
            .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(deciding_owner(&money).await, Some(old.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_cannot_finish_with_another_runs_read_of_the_same_revision() {
    let money = enforcing().await;
    posted(&money, &new_member()).await;
    let store = money.reconciliations.store();
    let deciding = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let other = store.claim_slot(OTHER_SLOT, BUDGET).await.unwrap().unwrap();
    let other_read = store.read(&other).await.unwrap();
    let own_read = store.read(&deciding).await.unwrap();
    assert_eq!(other_read.control, own_read.control);
    assert!(store.finish(&deciding, &other_read).await.is_err());
    assert_eq!(deciding_owner(&money).await, Some(deciding.run_id));
    assert_eq!(
        store.finish(&deciding, &own_read).await.unwrap(),
        Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_after_a_control_change_keeps_a_staff_stop_in_force() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    stop_every_payout(&money).await;
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    let fresh = store
        .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    checked_pass(store, &fresh).await;
    assert!(store.publish_deciding_round(fresh.run_id).await.unwrap());
    assert_eq!(deciding_owner(&money).await, None);
    let pending = paid_by(&money, &new_member(), PRICE).await;
    let (code, answer) = payout(&money, &pending, PRICE).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(answer["error"], "PAYOUTS_BLOCKED");
    assert_eq!(entries_of(&money, &pending).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_a_future_completion_is_not_a_reason_to_replace_the_owner() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    sqlx::query("UPDATE ledger_reconciliation_run SET ended_at = now() + interval '1 minute' WHERE run_id = $1")
        .bind(old.run_id).execute(money.owner.pool()).await.unwrap();
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    assert!(
        store
            .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(deciding_owner(&money).await, Some(old.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_verification_a_pass_finished_just_after_deadline_only_allows_a_new_read() {
    let money = enforcing().await;
    let old = ready_to_publish(&money).await;
    let store = money.reconciliations.store();
    expire_pass(&money, old.run_id, true).await;
    sqlx::query("UPDATE ledger_reconciliation_run SET ended_at = deadline_at + interval '1 microsecond' WHERE run_id = $1")
        .bind(old.run_id)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert!(!store.publish_deciding_round(old.run_id).await.unwrap());
    let fresh = store
        .recover_deciding_slot(old.run_id, OTHER_SLOT, BUDGET)
        .await
        .unwrap()
        .expect("A late finish needs fresh verification");
    assert_eq!(deciding_owner(&money).await, Some(fresh.run_id));
    assert_eq!(rounds(&money).await, [1, 1]);
    assert!(!store.publish_deciding_round(fresh.run_id).await.unwrap());
    checked_pass(store, &fresh).await;
    assert!(store.publish_deciding_round(fresh.run_id).await.unwrap());
    assert_eq!(rounds(&money).await, [2, 2]);
}

async fn apply_budget(money: &Money, merchant: &str, count: i64) {
    let stopped = stop_every_payout(money).await;
    let key = generated(12);
    let requested = money.postgres.signed_in_as("budget_proposer").await;
    let approved = money.postgres.signed_in_as("budget_reviewer").await;
    sqlx::query(
        "SELECT request_payout_limit($1, $2, $3, $3, 'Check reservation capacity', 'CASE-1')",
    )
    .bind(&key)
    .bind(merchant.parse::<i64>().unwrap())
    .bind(vec![count, count * PRICE, count, count * PRICE])
    .execute(requested.pool())
    .await
    .unwrap();
    sqlx::query("SELECT approve_payout_limit($1)")
        .bind(&key)
        .execute(approved.pool())
        .await
        .unwrap();
    let (status, answer) = money
        .send_once(
            money
                .client()
                .post(format!(
                    "{}/ledger/payout-blocks/{}/lift",
                    money.service, stopped["blockId"]
                ))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12),
                        "revision": stopped["revision"],
                        "incarnation": stopped["incarnation"],
                        "staff": "lee",
                        "reasonCode": "OTHER",
                        "reason": "The budget was checked.",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "LIFTED", "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn approved_limits_reach_reservations_without_erasing_usage() {
    let money = enforcing().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
    let second = posted(&money, &merchant).await;
    let key = new_member();
    let next = new_member();
    sqlx::raw_sql("CREATE ROLE budget_proposer LOGIN;
         CREATE ROLE budget_reviewer LOGIN;
         GRANT CONNECT ON DATABASE money TO budget_proposer, budget_reviewer;
         GRANT EXECUTE ON FUNCTION request_payout_limit(text,bigint,bigint[],bigint[],text,text) TO budget_proposer;
         GRANT EXECUTE ON FUNCTION approve_payout_limit(text) TO budget_reviewer;")
        .execute(money.owner.pool()).await.unwrap();
    apply_budget(&money, &merchant, 1).await;
    let seen = control(&money).await;
    assert_eq!(
        reserve(&money.database, seen, &first, &key).await.unwrap(),
        Reservation::Recorded
    );
    for count in [0, 1] {
        apply_budget(&money, &merchant, count).await;
        let seen = control(&money).await;
        assert_eq!(
            reserve(&money.database, seen, &second, &next)
                .await
                .unwrap(),
            Reservation::Refused
        );
        assert_eq!(recorded_usage(&money).await, (1, PRICE));
    }
    apply_budget(&money, &merchant, 2).await;
    let seen = control(&money).await;
    assert_eq!(
        reserve(&money.database, seen, &second, &next)
            .await
            .unwrap(),
        Reservation::Recorded
    );
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
    let store = money.reconciliations.store();
    let claim = checked_owner(store).await;
    assert!(store.publish_deciding_round(claim.run_id).await.unwrap());
    apply_budget(&money, &merchant, 0).await;
    assert_eq!(rounds(&money).await, [2, 2]);
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
}
