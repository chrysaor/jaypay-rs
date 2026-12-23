use std::time::Duration;

use jaypay_common::metrics::Metrics;
use money_service::application::{ReconciliationBooks, Unread};

use super::{
    Money, PRICE, Reservation, StatusCode, approve_limit, blocked_by, control, enforcing,
    entries_of, new_member, paid_by, payout, posted, recorded_usage, reserve, stop_every_payout,
};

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
