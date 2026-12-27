use super::{
    Money, PRICE, PayoutObligation, Reservation, StatusCode, Value, approve_limit, control,
    enforcing, json, new_member, posted, recorded_usage, reserve, verification::begin_run,
};

pub(super) const BEFORE_RESERVATION: (&str, &str) = (
    "LOCK TABLE payout_reservation IN SHARE MODE",
    "INSERT INTO payout_reservation ",
);
const BEFORE_CONFIRMATION: (&str, &str) = (
    "LOCK TABLE ledger_entry IN SHARE MODE",
    "INSERT INTO ledger_entry ",
);
const OBLIGATION_LOCK: &str = "pg_advisory_xact_lock(hashtext('payout-obligation')";
pub(super) const BUDGET_LOCK: &str = "pg_advisory_xact_lock(hashtext('payout-budget')";
const VERIFYING: &str =
    "INSERT INTO payout_block (scope, cause, opened_incarnation, opened_revision, opened_at,";

async fn waiting_for(money: &Money, blocker: i32, statement: &str) -> i32 {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let pid = sqlx::query_scalar(
                "SELECT a.pid FROM pg_stat_activity a JOIN pg_locks l ON l.pid = a.pid
                 WHERE a.datname = current_database() AND a.wait_event_type = 'Lock'
                 AND NOT l.granted AND $1 = ANY(pg_blocking_pids(a.pid))
                 AND strpos(a.query, $2) > 0",
            )
            .bind(blocker)
            .bind(statement)
            .fetch_optional(money.owner.pool())
            .await
            .unwrap();
            if let Some(pid) = pid {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no waiter for {statement} behind {blocker}"))
}

async fn prepared() -> (Money, PayoutObligation, String) {
    let money = enforcing().await;
    let payout = posted(&money, &new_member()).await;
    approve_limit(&money, None, 2).await;
    approve_limit(&money, Some(&payout.merchant_id), 2).await;
    (money, payout, new_member())
}

pub(super) async fn overlap<A: Future, B: Future>(
    money: &Money,
    (barrier, first_query): (&'static str, &str),
    second_query: &str,
    first: A,
    second: B,
) -> (A::Output, B::Output)
where
    B::Output: std::fmt::Debug,
{
    let mut hold = money.owner.begin().await.unwrap();
    sqlx::query(barrier).execute(&mut *hold).await.unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    tokio::pin!(first);
    let worker = tokio::select! {
        _ = &mut first => panic!("first operation bypassed {barrier}"),
        pid = waiting_for(money, blocker, first_query) => pid,
    };
    tokio::pin!(second);
    tokio::select! {
        result = &mut second => panic!("second operation completed before the first transaction committed at {barrier}: {result:?}"),
        _ = waiting_for(money, worker, second_query) => {}
    }
    hold.commit().await.unwrap();
    tokio::join!(first, second)
}

async fn confirm(money: &Money, payout: &PayoutObligation) -> (StatusCode, Value) {
    money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({"paymentId": payout.payment_id}).to_string(),
        )
        .await
}

async fn confirmations(money: &Money, payout: &PayoutObligation) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1",
            &payout.entry_key,
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn confirmation_by_payment_id_waits_for_the_reservation_then_requires_evidence() {
    let (money, payout, key) = prepared().await;
    let seen = control(&money).await;
    let (reservation, (status, body)) = overlap(
        &money,
        BEFORE_RESERVATION,
        OBLIGATION_LOCK,
        reserve(&money.database, seen, &payout, &key),
        confirm(&money, &payout),
    )
    .await;
    assert_eq!(reservation.unwrap(), Reservation::Recorded);
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "PAYOUT_EVIDENCE_REQUIRED");
    assert_eq!(confirm(&money, &payout).await.0, StatusCode::CONFLICT);
    assert_eq!(confirmations(&money, &payout).await, 0);
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn reservation_rechecks_for_confirmation_after_waiting_for_its_commit() {
    let (money, payout, key) = prepared().await;
    let seen = control(&money).await;
    let ((status, body), reservation) = overlap(
        &money,
        BEFORE_CONFIRMATION,
        OBLIGATION_LOCK,
        confirm(&money, &payout),
        reserve(&money.database, seen, &payout, &key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(reservation.unwrap(), Reservation::Refused);
    assert_eq!(confirm(&money, &payout).await.0, StatusCode::OK);
    assert_eq!(confirmations(&money, &payout).await, 1);
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_calls_for_the_same_attempt_share_one_reservation_and_charge_once() {
    let (money, payout, key) = prepared().await;
    let seen = control(&money).await;
    let peer = money.postgres.database().await;
    let (first, second) = overlap(
        &money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        reserve(&money.database, seen, &payout, &key),
        reserve(&peer, seen, &payout, &key),
    )
    .await;
    assert_eq!(first.unwrap(), Reservation::Recorded);
    assert_eq!(
        second.unwrap(),
        Reservation::StillOpen {
            control_revision: seen.revision
        }
    );
    assert_eq!(
        reserve(&peer, seen, &payout, &new_member()).await.unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deciding_run_waits_for_a_reservation_and_then_refuses_it_and_the_next_one() {
    let (money, payout, key) = prepared().await;
    let next = posted(&money, &payout.merchant_id).await;
    let seen = control(&money).await;
    let (first, _) = overlap(
        &money,
        BEFORE_RESERVATION,
        VERIFYING,
        reserve(&money.database, seen, &payout, &key),
        async {
            begin_run(&money).await;
        },
    )
    .await;
    assert_eq!(first.unwrap(), Reservation::Recorded);
    let current = control(&money).await;
    assert_ne!(current, seen);
    assert_eq!(
        reserve(&money.database, current, &payout, &key)
            .await
            .unwrap(),
        Reservation::Refused
    );
    assert_eq!(
        reserve(&money.database, current, &next, &new_member())
            .await
            .unwrap(),
        Reservation::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}
