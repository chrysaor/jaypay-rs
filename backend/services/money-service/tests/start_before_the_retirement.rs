mod support;

use std::{process::Stdio, time::Duration};

use money_service::{OLD_TOP_UPS_NOT_RETIRED, RETIREMENT_OF_THE_RELEASE_BEFORE};
use support::{MIGRATOR, Postgres, generated};
use tokio::{process::Command, time::timeout};

const NOBODY_ANSWERS: &str = "http://127.0.0.1:9";
const IT_ENDS_WITHIN: Duration = Duration::from_secs(60);
const READ_AFTER_THE_OLD_TOP_UPS: &str = "DATABASE_RECONCILIATION_POOL_SIZE";
const THE_SWITCH_OF_THE_RELEASE_BEFORE: &str = "MONEY_TOP_UPS_CLOSED";
const KEPT: &str = "\
SELECT jsonb_build_array((SELECT to_jsonb(kept) FROM top_up_admission kept), \
  (SELECT jsonb_agg(kept) FROM top_up_retirement kept))::text";

struct Ended {
    succeeded: bool,
    output: String,
}

async fn ran(postgres: &Postgres, command: Option<&str>, with: &[(&str, &str)]) -> Ended {
    let url = match command {
        Some(_) => postgres.url_of(MIGRATOR),
        None => postgres.url.clone(),
    };
    let process = Command::new(env!("CARGO_BIN_EXE_money-service"))
        .args(command)
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", NOBODY_ANSWERS)
        .env("KAFKA_BOOTSTRAP_SERVERS", "127.0.0.1:9")
        .env("SERVICE_MEMBERSHIP_URL", NOBODY_ANSWERS)
        .env("SERVICE_BANKING_URL", NOBODY_ANSWERS)
        .env("DATABASE_URL", url)
        .env("DATABASE_PASSWORD", generated(24))
        .env("APPROVAL_SECOND_PERSON_ABOVE", "100000")
        .env("APPROVAL_ADMIN_ABOVE", "1000000")
        .env("APPROVAL_ALONE_DAILY_LIMIT", "1000000")
        .envs(with.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ended = timeout(IT_ENDS_WITHIN, process.wait_with_output())
        .await
        .expect("money-service did not end")
        .unwrap();
    Ended {
        succeeded: ended.status.success(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&ended.stdout),
            String::from_utf8_lossy(&ended.stderr)
        ),
    }
}

async fn kept(postgres: &Postgres) -> String {
    sqlx::query_scalar(KEPT)
        .fetch_one(postgres.owner().await.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_service_on_a_database_whose_old_top_ups_were_not_retired_does_not_start_and_no_switch_closes_them()
 {
    let postgres = Postgres::start().await;
    postgres.before_its_top_ups_were_retired().await;
    let before = kept(&postgres).await;

    for switch in [None, Some("true")] {
        let with: Vec<(&str, &str)> = switch
            .map(|set| (THE_SWITCH_OF_THE_RELEASE_BEFORE, set))
            .into_iter()
            .collect();

        let ended = ran(&postgres, None, &with).await;

        assert!(!ended.succeeded, "{}", ended.output);
        for said in [
            OLD_TOP_UPS_NOT_RETIRED,
            "starts_top_ups 1",
            "Nothing was changed",
            "money-service 0.21.0",
            RETIREMENT_OF_THE_RELEASE_BEFORE,
        ] {
            assert!(ended.output.contains(said), "{said}: {}", ended.output);
        }
        assert_eq!(kept(&postgres).await, before);
    }
}

#[tokio::test]
async fn the_migration_of_a_database_whose_old_top_ups_were_not_retired_ends_well_and_leaves_them()
{
    let postgres = Postgres::start().await;
    postgres.before_its_top_ups_were_retired().await;
    let before = kept(&postgres).await;

    let ended = ran(&postgres, Some("migrate"), &[]).await;

    assert!(ended.succeeded, "{}", ended.output);
    assert_eq!(kept(&postgres).await, before);
}

#[tokio::test]
async fn the_service_on_a_database_that_was_born_retired_goes_on_past_the_old_top_ups() {
    let postgres = Postgres::start().await;
    let before = kept(&postgres).await;

    let ended = ran(&postgres, None, &[(READ_AFTER_THE_OLD_TOP_UPS, "never")]).await;

    assert!(!ended.succeeded, "{}", ended.output);
    assert!(
        ended.output.contains(READ_AFTER_THE_OLD_TOP_UPS),
        "{}",
        ended.output
    );
    assert!(
        !ended.output.contains(OLD_TOP_UPS_NOT_RETIRED),
        "{}",
        ended.output
    );
    assert_eq!(kept(&postgres).await, before);
}

#[tokio::test]
async fn a_malformed_payout_round_switch_refuses_startup_before_the_retirement_check() {
    let postgres = Postgres::start().await;
    postgres.before_its_top_ups_were_retired().await;
    let ended = ran(&postgres, None, &[("PAYOUT_DECIDING_ROUNDS", "yes")]).await;

    assert!(!ended.succeeded);
    assert!(
        ended
            .output
            .contains("PAYOUT_DECIDING_ROUNDS must be true or false")
    );
    assert!(!ended.output.contains(OLD_TOP_UPS_NOT_RETIRED));
}
