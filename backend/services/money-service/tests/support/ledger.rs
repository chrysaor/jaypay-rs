use super::{Money, Postgres};
use sqlx::PgConnection;
use std::time::{Duration, Instant};

pub const LOCK_WAIT: Duration = Duration::from_secs(30);
const SEEN_WITHIN: Duration = Duration::from_secs(10);

pub async fn waiting_money() -> Money {
    Money::start_waiting_for_locks_on(Postgres::start().await, LOCK_WAIT).await
}

pub async fn backend_pid(connection: &mut PgConnection) -> i32 {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn waiting(money: &Money) -> Vec<(i32, Vec<i32>)> {
    sqlx::query_as(
        "SELECT pid, pg_blocking_pids(pid) FROM pg_stat_activity \
         WHERE cardinality(pg_blocking_pids(pid)) > 0 ORDER BY pid",
    )
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

pub async fn until_waiting(money: &Money, count: usize, on: i32) {
    let deadline = Instant::now() + SEEN_WITHIN;
    loop {
        let waiting = waiting(money).await;
        if waiting.len() >= count && waiting.iter().any(|(_, blockers)| blockers.contains(&on)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{count} transactions, one behind {on}, were not seen waiting: {waiting:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
