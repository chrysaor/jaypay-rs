use super::{
    Money, PRICE, Reservation, StatusCode, approve_limit, blocked_by, control, enforcing,
    entries_of, new_member, paid_by, payout, posted, recorded_usage, reserve, stop_every_payout,
};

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
    let id = sqlx::query_scalar(
        "INSERT INTO ledger_reconciliation_run
         (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at)
         SELECT 'SCHEDULED', now(), algorithm_version, $1, 'RUNNING', now(),
         now() + interval '10 minutes' FROM payout_control RETURNING run_id",
    )
    .bind(format!("verification-{block}"))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Run { id, block }
}

async fn complete(money: &Money, run: &Run, result: &str) {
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
    assert_eq!(changed.rows_affected(), 1);
}

async fn publish(money: &Money, run: &Run) -> bool {
    let mut tx = money.owner.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'))")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT revision FROM payout_control FOR UPDATE")
        .execute(&mut *tx)
        .await
        .unwrap();
    let changed = sqlx::query(
        "UPDATE payout_block b SET closed_incarnation = c.incarnation, closed_at = now(),
         closed_revision = c.revision + 1
         FROM ledger_reconciliation_run r, payout_control c
         WHERE b.block_id = $1 AND b.closed_at IS NULL AND b.cause = 'LEDGER'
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
    .await
    .unwrap();
    if changed.rows_affected() == 0 {
        tx.rollback().await.unwrap();
        return false;
    }
    sqlx::query("UPDATE payout_control SET revision = revision + 1, changed_at = now()")
        .execute(&mut *tx)
        .await
        .unwrap();
    let limits = sqlx::query(
        "UPDATE payout_budget_limit SET round_id = round_id + 1
         WHERE incarnation = (SELECT incarnation FROM payout_control) AND currency = 'KRW'",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(limits.rows_affected(), 2);
    tx.commit().await.unwrap();
    true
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
