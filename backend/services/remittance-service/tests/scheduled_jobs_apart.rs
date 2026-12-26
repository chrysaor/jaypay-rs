mod support;

use jaypay_common::{jobs::Placement, metrics::Metrics};
use remittance_service::{
    adapter::ledger_pass::JOB, check_against_the_ledger, check_the_remittances,
};
use support::passes::Stack;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_whose_jobs_run_apart_starts_no_check_and_the_jobs_start_the_check_alone() {
    let stack = Stack::start().await;
    let pass = || (*stack.worker("a")).clone();

    let here = Metrics::default();
    check_against_the_ledger(Placement::Here, stack.pool.clone(), pass(), &here);
    assert_eq!(workers_of(&here), [JOB, WATCH]);

    let apart = Metrics::default();
    check_against_the_ledger(Placement::Apart, stack.pool.clone(), pass(), &apart);
    assert_eq!(workers_of(&apart), [WATCH]);

    let jobs = Metrics::default();
    check_the_remittances(stack.pool.clone(), pass(), &jobs);
    assert_eq!(workers_of(&jobs), [JOB]);
}

fn ended(with: &[(&str, &str)], arguments: &[&str]) -> (bool, String) {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_remittance-service"))
        .args(arguments)
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .envs(with.iter().copied())
        .output()
        .unwrap();
    let log = [result.stdout, result.stderr].concat();
    (
        result.status.success(),
        String::from_utf8_lossy(&log).into_owned(),
    )
}

#[test]
fn a_place_of_the_jobs_that_is_neither_here_nor_apart_stops_startup() {
    let (started, log) = ended(&[("SCHEDULED_JOBS", "elsewhere")], &[]);
    assert!(!started);
    assert!(
        log.contains("SCHEDULED_JOBS must be here or apart"),
        "{log}"
    );
}

#[test]
fn a_command_the_service_does_not_know_stops_startup() {
    let (started, log) = ended(&[], &["job"]);
    assert!(!started);
    assert!(log.contains("knows no command job; it knows jobs"), "{log}");
}
