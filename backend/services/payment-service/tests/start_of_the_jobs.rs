mod support;

use std::{process::Stdio, time::Duration};

use support::{Postgres, decided_payouts_before_the_handover};
use tokio::{process::Command, time::timeout};

const NOBODY_ANSWERS: &str = "http://127.0.0.1:9";
const IT_ENDS_WITHIN: Duration = Duration::from_secs(60);
const RUN_IN: &str = "PAYMENT_PAYOUTS_RUN_IN";
const IN_THE_JOBS: (&str, &str) = (RUN_IN, "jobs");
const WHAT_THE_PAYOUTS_READ: [(&str, &str); 3] = [
    ("SERVICE_BANKING_URL", NOBODY_ANSWERS),
    ("KAFKA_BOOTSTRAP_SERVERS", "127.0.0.1:9"),
    ("BUSINESS_TIME_ZONE", "Asia/Tokyo"),
];
const READ_AFTER_THE_OTHER_SETTINGS: &str = "DATABASE_URL is not set";
const A_PLACE_THAT_IS_NONE: &str =
    "PAYMENT_PAYOUTS_RUN_IN must be service or jobs, and it is service when it is not set";

async fn said(command: &[&str], with: &[(&str, &str)]) -> String {
    let process = Command::new(env!("CARGO_BIN_EXE_payment-service"))
        .args(command)
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", NOBODY_ANSWERS)
        .env("SERVICE_MONEY_URL", NOBODY_ANSWERS)
        .envs(with.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ended = timeout(IT_ENDS_WITHIN, process.wait_with_output())
        .await
        .expect("the process did not end, so it started")
        .unwrap();
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&ended.stdout),
        String::from_utf8_lossy(&ended.stderr)
    );
    assert!(!ended.status.success(), "{output}");
    output
}

#[tokio::test]
async fn neither_process_starts_when_the_place_of_the_payouts_is_none_it_knows() {
    for command in [&[][..], &["jobs"]] {
        for place in ["", "both", "true"] {
            let output = said(command, &[(RUN_IN, place)]).await;

            assert!(output.contains(A_PLACE_THAT_IS_NONE), "{place}: {output}");
        }
    }
}

#[tokio::test]
async fn the_jobs_without_the_payouts_ask_for_no_setting_of_the_payouts() {
    for with in [&[][..], &[(RUN_IN, "service")]] {
        let output = said(&["jobs"], with).await;

        assert!(output.contains(READ_AFTER_THE_OTHER_SETTINGS), "{output}");
    }
}

#[tokio::test]
async fn the_jobs_with_the_payouts_ask_for_the_bank_and_kafka_and_for_nothing_of_the_members_or_the_webhooks()
 {
    let output = said(
        &["jobs"],
        &[&[IN_THE_JOBS][..], &WHAT_THE_PAYOUTS_READ].concat(),
    )
    .await;
    assert!(output.contains(READ_AFTER_THE_OTHER_SETTINGS), "{output}");

    for missing in ["SERVICE_BANKING_URL", "KAFKA_BOOTSTRAP_SERVERS"] {
        let with: Vec<(&str, &str)> = WHAT_THE_PAYOUTS_READ
            .into_iter()
            .filter(|(name, _)| *name != missing)
            .chain([IN_THE_JOBS])
            .collect();

        let output = said(&["jobs"], &with).await;

        assert!(
            output.contains(&format!("{missing} is not set")),
            "{output}"
        );
    }
}

#[tokio::test]
async fn the_jobs_with_the_payouts_do_not_start_in_a_zone_that_is_none() {
    let output = said(
        &["jobs"],
        &[
            &WHAT_THE_PAYOUTS_READ[..],
            &[IN_THE_JOBS, ("BUSINESS_TIME_ZONE", "Asia/Nowhere")],
        ]
        .concat(),
    )
    .await;

    assert!(output.contains("BUSINESS_TIME_ZONE"), "{output}");
    assert!(!output.contains(READ_AFTER_THE_OTHER_SETTINGS), "{output}");
}

#[tokio::test]
async fn the_jobs_with_the_payouts_do_not_start_on_payouts_of_before_the_handover() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    decided_payouts_before_the_handover(&database).await;
    let generated = uuid::Uuid::new_v4().simple().to_string();

    let output = said(
        &["jobs"],
        &[
            &WHAT_THE_PAYOUTS_READ[..],
            &[
                IN_THE_JOBS,
                ("DATABASE_URL", &postgres.url),
                ("DATABASE_PASSWORD", &generated),
            ],
        ]
        .concat(),
    )
    .await;

    assert!(output.contains("NOT_HANDED_OVER"), "{output}");
}
