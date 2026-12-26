mod support;

use std::time::Duration;

use jaypay_common::{flow::FlowEvents, http_client::Url, metrics::Metrics};
use support::Postgres;
use wallet_service::{
    Settings,
    adapter::ledger_pass::{CHECKED, JOB, PassTiming},
};

const WATCH: &str = "watch-the-check-against-the-ledger";

fn workers_of(metrics: &Metrics) -> Vec<String> {
    let mut workers: Vec<String> = metrics
        .encode()
        .lines()
        .filter(|line| line.starts_with("jaypay_worker_panics"))
        .filter_map(|line| line.split("worker=\"").nth(1))
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_owned)
        .collect();
    workers.sort();
    workers
}

fn nowhere() -> Url {
    Url::parse("http://127.0.0.1:9").unwrap()
}

fn settings() -> Settings {
    Settings {
        membership: nowhere(),
        banking: nowhere(),
        money: nowhere(),
        request_timeout: jaypay_common::http_client::REQUEST_TIMEOUT,
        timing: Default::default(),
        deadline_attempts: wallet_service::DEADLINE_ATTEMPTS,
        approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
        approval_waits_at_most: Duration::from_secs(3600),
        ledger_pass: Default::default(),
    }
}

async fn passes(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_pass")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_service_begins_no_pass_and_still_tells_when_the_top_ups_were_checked_and_the_jobs_run_the_check_alone()
 {
    let postgres = Postgres::start().await;
    let metrics = Metrics::default();
    let database = postgres.database(&metrics).await;
    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();
    let pool = database.pool().clone();
    wallet_service::running(
        metrics.clone(),
        database,
        &settings(),
        FlowEvents::waiting().0,
    )
    .unwrap();

    let service = workers_of(&metrics);
    assert!(service.iter().all(|worker| worker != JOB), "{service:?}");
    assert!(service.iter().any(|worker| worker == WATCH), "{service:?}");
    let checked = format!("{CHECKED} 0");
    let mut told = false;
    for _ in 0..100 {
        told = metrics.encode().lines().any(|line| line == checked);
        if told {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(told, "{}", metrics.encode());
    assert_eq!(passes(&pool).await, 0);

    let jobs = Metrics::default();
    wallet_service::check_the_top_ups(&jobs, pool.clone(), nowhere(), PassTiming::default())
        .unwrap();
    assert_eq!(workers_of(&jobs), [JOB]);
    for _ in 0..100 {
        if passes(&pool).await == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the jobs began no pass");
}
