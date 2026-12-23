mod support;

use std::{process::Stdio, time::Duration};

use payment_service::domain::digest_of_the_stops;
use support::{Postgres, decided_payouts_before_the_handover};
use tokio::{process::Command, time::timeout};

const NOBODY_ANSWERS: &str = "http://127.0.0.1:9";
const IT_ENDS_WITHIN: Duration = Duration::from_secs(60);
const STILL_THE_STOPS_OF_THIS_SERVICE: &str = "NOT_HANDED_OVER";
const IN_THE_MIDDLE_OF_THE_HANDOVER: &str = "HANDOVER_NOT_ENDED";
const A_STOP_IN_FORCE: &str = "\
INSERT INTO payout_stop (reason, stopped_at) VALUES ('The ledger does not reconcile', now())";
const A_HANDOVER_THAT_WAS_RESUMED: &str = "\
INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
VALUES (gen_random_uuid(), 'RESUMED', 'admin-kim', '{}')";
const A_PAYOUT_THAT_WAS_PAID: &str = "\
INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, \
  requested_at, answered_at, public_id) \
VALUES ('settlement-of-before', 7, 1, 'jaybank', '100-1', 'PAID', now() - interval '1 day', \
  now() - interval '1 day', gen_random_uuid())";
const PAUSED: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = $1, environment = 'test', paused_at = now(), paused_by = 'admin-kim', \
  pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops'";

struct Ended {
    started: bool,
    output: String,
}

async fn started_on(postgres: &Postgres) -> Ended {
    let generated = || uuid::Uuid::new_v4().simple().to_string();
    let process = Command::new(env!("CARGO_BIN_EXE_payment-service"))
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", NOBODY_ANSWERS)
        .env("KAFKA_BOOTSTRAP_SERVERS", "127.0.0.1:9")
        .env("SERVICE_MEMBERSHIP_URL", NOBODY_ANSWERS)
        .env("SERVICE_BANKING_URL", NOBODY_ANSWERS)
        .env("SERVICE_MONEY_URL", NOBODY_ANSWERS)
        .env("SETTLEMENT_READ_MODEL_URL", NOBODY_ANSWERS)
        .env("SETTLEMENT_READ_MODEL_PASSWORD", generated())
        .env("PAYMENT_WEBHOOK_ENCRYPTION_KEY", generated())
        .env("DATABASE_URL", &postgres.url)
        .env("DATABASE_PASSWORD", generated())
        .env("PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS", "3600")
        .env("PAYMENT_REFUND_WINDOW_DAYS", "180")
        .env("PAYMENT_REFUND_LIMIT_PER_PAYMENT", "10")
        .env("PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS", "3600")
        .env("APPROVAL_SECOND_PERSON_ABOVE", "100000")
        .env("APPROVAL_ADMIN_ABOVE", "1000000")
        .env("APPROVAL_ALONE_DAILY_LIMIT", "1000000")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ended = timeout(IT_ENDS_WITHIN, process.wait_with_output())
        .await
        .expect("payment-service did not end, so it started")
        .unwrap();
    Ended {
        started: ended.status.success(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&ended.stdout),
            String::from_utf8_lossy(&ended.stderr)
        ),
    }
}

async fn does_not_start_on(postgres: &Postgres, why: &str) {
    let database = postgres.database().await;
    let kept = "SELECT to_jsonb(kept)::text FROM payout_authority kept";
    let before: String = sqlx::query_scalar(kept)
        .fetch_one(database.pool())
        .await
        .unwrap();

    let ended = started_on(postgres).await;

    assert!(!ended.started, "{}", ended.output);
    assert!(ended.output.contains(why), "{}", ended.output);
    assert!(
        ended
            .output
            .contains("blob/v0.21.0/docs/runbooks/payout-authority-cutover.md"),
        "{}",
        ended.output
    );
    let after: String = sqlx::query_scalar(kept)
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(after, before);
}

async fn migrated() -> Postgres {
    let postgres = Postgres::start().await;
    postgres
        .database()
        .await
        .migrate(postgres.migrations())
        .await
        .unwrap();
    postgres
}

#[tokio::test]
async fn the_service_on_a_database_that_decided_a_payout_before_the_handover_does_not_start() {
    for of_before in [
        A_STOP_IN_FORCE,
        A_HANDOVER_THAT_WAS_RESUMED,
        A_PAYOUT_THAT_WAS_PAID,
    ] {
        let postgres = migrated().await;
        sqlx::raw_sql(of_before)
            .execute(postgres.database().await.pool())
            .await
            .unwrap();

        does_not_start_on(&postgres, STILL_THE_STOPS_OF_THIS_SERVICE).await;
    }
    let postgres = migrated().await;
    decided_payouts_before_the_handover(&postgres.database().await).await;

    does_not_start_on(&postgres, STILL_THE_STOPS_OF_THIS_SERVICE).await;
}

#[tokio::test]
async fn the_service_in_the_middle_of_a_handover_does_not_start() {
    let postgres = migrated().await;
    sqlx::query(PAUSED)
        .bind(digest_of_the_stops(&[]))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    does_not_start_on(&postgres, IN_THE_MIDDLE_OF_THE_HANDOVER).await;
}
