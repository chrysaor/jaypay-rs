mod support;

use std::time::Duration;

use jaypay_common::{jobs, metrics::Metrics};
use remittance_service::{
    adapter::ledger_pass::{JOB, LOOK_FOR_THE_PASS_EVERY},
    check_the_remittances, watch_the_check_against_the_ledger,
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
async fn the_service_starts_no_check_and_the_jobs_start_the_check_alone() {
    let stack = Stack::start().await;

    let service = Metrics::default();
    watch_the_check_against_the_ledger(stack.pool.clone(), &service);
    assert_eq!(workers_of(&service), [WATCH]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(stack.passes().await, 0);

    let jobs = Metrics::default();
    check_the_remittances(stack.pool.clone(), (*stack.worker("a")).clone(), &jobs);
    assert_eq!(workers_of(&jobs), [JOB]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_processes_of_the_jobs_and_a_service_that_still_runs_the_check_begin_one_pass_and_end_it_once()
 {
    let stack = Stack::start().await;
    stack.completed(support::passes::AMOUNT).await;
    for instance in ["jobs-a", "jobs-b"] {
        check_the_remittances(
            stack.pool.clone(),
            (*stack.worker(instance)).clone(),
            &Metrics::default(),
        );
    }
    tokio::spawn(jobs::look_every(
        stack.pool.clone(),
        (*stack.worker("service-of-the-build-before")).clone(),
        LOOK_FOR_THE_PASS_EVERY,
    ));

    for _ in 0..200 {
        if stack.passes().await == 1 && stack.pass().await["result"] == "PASS" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(stack.passes().await, 1);
    let pass = stack.pass().await;
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(pass["started_by"], "TIMER");
}

fn ended(arguments: &[&str]) -> (bool, String) {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_remittance-service"))
        .args(arguments)
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .output()
        .unwrap();
    let log = [result.stdout, result.stderr].concat();
    (
        result.status.success(),
        String::from_utf8_lossy(&log).into_owned(),
    )
}

#[test]
fn a_command_the_service_does_not_know_stops_startup() {
    let (started, log) = ended(&["job"]);
    assert!(!started);
    assert!(log.contains("knows no command job; it knows jobs"), "{log}");
}
