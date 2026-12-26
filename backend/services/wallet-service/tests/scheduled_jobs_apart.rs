mod support;

use jaypay_common::{flow::FlowEvents, http_client::Url, jobs::Placement, metrics::Metrics};
use support::Postgres;
use wallet_service::{Settings, adapter::ledger_pass::JOB};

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

fn settings(jobs_run: Placement) -> Settings {
    let nowhere = Url::parse("http://127.0.0.1:9").unwrap();
    Settings {
        membership: nowhere.clone(),
        banking: nowhere.clone(),
        money: nowhere,
        request_timeout: jaypay_common::http_client::REQUEST_TIMEOUT,
        timing: Default::default(),
        deadline_attempts: wallet_service::DEADLINE_ATTEMPTS,
        approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
        approval_waits_at_most: std::time::Duration::from_secs(3600),
        ledger_pass: Default::default(),
        jobs_run,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_whose_jobs_run_apart_starts_no_check_and_the_jobs_start_the_check_alone() {
    let postgres = Postgres::start().await;
    let running = async |placement: Placement| {
        let metrics = Metrics::default();
        let database = postgres.database(&metrics).await;
        database
            .migrate(wallet_service::migrations())
            .await
            .unwrap();
        wallet_service::running(
            metrics.clone(),
            database,
            &settings(placement),
            FlowEvents::waiting().0,
        )
        .unwrap();
        workers_of(&metrics)
    };

    let here = running(Placement::Here).await;
    assert!(here.iter().any(|worker| worker == JOB), "{here:?}");
    let apart = running(Placement::Apart).await;
    assert!(apart.iter().all(|worker| worker != JOB), "{apart:?}");
    assert!(apart.iter().any(|worker| worker == WATCH), "{apart:?}");
    assert_eq!(apart.len() + 1, here.len(), "{apart:?} {here:?}");

    let metrics = Metrics::default();
    let database = postgres.database(&metrics).await;
    wallet_service::check_the_top_ups(
        &metrics,
        database.pool().clone(),
        &settings(Placement::Here),
    )
    .unwrap();
    assert_eq!(workers_of(&metrics), [JOB]);
}
