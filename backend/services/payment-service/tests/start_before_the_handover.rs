mod support;

use std::{process::Stdio, time::Duration};

use payment_service::domain::digest_of_the_stops;
use support::{
    Postgres, decided_payouts_before_the_handover,
    money::{BALANCED, Money},
    serve, url,
};
use tokio::{process::Command, time::timeout};

const NOBODY_ANSWERS: &str = "http://127.0.0.1:9";
const IT_ENDS_WITHIN: Duration = Duration::from_secs(60);
const STILL_THE_STOPS_OF_THIS_SERVICE: &str = "NOT_HANDED_OVER";
const IN_THE_MIDDLE_OF_THE_HANDOVER: &str = "HANDOVER_NOT_ENDED";
const HANDOVER: &str = "blob/v0.21.0/docs/runbooks/payout-authority-cutover.md";
const KEPT: &str = "\
SELECT jsonb_build_array((SELECT to_jsonb(kept) FROM payout_authority kept), \
  (SELECT to_jsonb(kept) FROM refund_line_authority kept), \
  (SELECT jsonb_agg(kept ORDER BY refund_id) FROM refund kept))::text";
const TURN_OF_THE_REFUNDS: &str = "blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md";
const THE_LINE_WAS_NOT_TURNED: &str = "REFUND_LINE_NOT_TURNED";
const A_REFUND_OF_BEFORE_IS_OPEN: &str = "REFUND_SENT_BEFORE_THE_TURN";
const THE_SWITCH_OF_THE_RELEASE_BEFORE: &str = "PAYMENT_REFUND_LINE_BY_LEDGER";
const READ_AFTER_THE_REFUNDS: &str = "APPROVAL_WAITS_AT_MOST_SECONDS";
const BEFORE_THE_TURN: &str =
    "UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL";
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

async fn started_on(postgres: &Postgres, with: &[(&str, &str)]) -> Ended {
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
        .envs(with.iter().copied())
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

async fn does_not_start_on(postgres: &Postgres, with: &[(&str, &str)], says: &[&str]) {
    let database = postgres.database().await;
    let before: String = sqlx::query_scalar(KEPT)
        .fetch_one(database.pool())
        .await
        .unwrap();

    let ended = started_on(postgres, with).await;

    assert!(!ended.started, "{}", ended.output);
    for said in says {
        assert!(ended.output.contains(said), "{said}: {}", ended.output);
    }
    let after: String = sqlx::query_scalar(KEPT)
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

        does_not_start_on(&postgres, &[], &[STILL_THE_STOPS_OF_THIS_SERVICE, HANDOVER]).await;
    }
    let postgres = migrated().await;
    decided_payouts_before_the_handover(&postgres.database().await).await;

    does_not_start_on(&postgres, &[], &[STILL_THE_STOPS_OF_THIS_SERVICE, HANDOVER]).await;
}

#[tokio::test]
async fn the_service_in_the_middle_of_a_handover_does_not_start() {
    let postgres = migrated().await;
    sqlx::query(PAUSED)
        .bind(digest_of_the_stops(&[]))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    does_not_start_on(&postgres, &[], &[IN_THE_MIDDLE_OF_THE_HANDOVER, HANDOVER]).await;
}

async fn refund_sent(postgres: &Postgres, status: &str, line_mode: Option<&str>) -> i64 {
    sqlx::query_scalar(
        "WITH paid AS ( \
           INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
             fee_rate_basis_points, fee, payout, payment_status, requested_at) \
           VALUES (gen_random_uuid()::text, 1, 2, 10000, 250, 250, 9750, 'PAID', now()) RETURNING payment_id) \
         INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
           merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
           ledger_attempts, line_mode, asked_after_payout) \
         SELECT payment_id, 2, 1, gen_random_uuid()::text, 2000, 50, 1950, 'DUPLICATE', 'STAFF', 'kim', \
           $1, now(), 1, $2, CASE WHEN $2 IS NOT NULL THEN false END FROM paid RETURNING refund_id",
    )
    .bind(status)
    .bind(line_mode)
    .fetch_one(postgres.database().await.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn the_service_on_a_database_whose_refunds_it_would_still_place_itself_does_not_start_and_no_switch_turns_it()
 {
    let postgres = migrated().await;
    sqlx::raw_sql(BEFORE_THE_TURN)
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    for switch in [
        &[][..],
        &[(THE_SWITCH_OF_THE_RELEASE_BEFORE, "true")],
        &[(THE_SWITCH_OF_THE_RELEASE_BEFORE, "false")],
    ] {
        does_not_start_on(
            &postgres,
            switch,
            &[
                "ERROR",
                THE_LINE_WAS_NOT_TURNED,
                TURN_OF_THE_REFUNDS,
                "PAYMENT_REFUND_LINE_BY_LEDGER=true",
            ],
        )
        .await;
    }
}

#[tokio::test]
async fn the_service_beside_open_refunds_that_were_sent_the_earlier_way_starts_and_names_them_once()
{
    let postgres = migrated().await;
    let refunds = [
        refund_sent(&postgres, "REQUESTED", Some("LEGACY")).await,
        refund_sent(&postgres, "REQUESTED", None).await,
        refund_sent(&postgres, "NO_WALLET_TO_RECEIVE", Some("LEGACY")).await,
    ];
    refund_sent(&postgres, "REQUESTED", Some("LEDGER")).await;
    refund_sent(&postgres, "SUCCEEDED", Some("LEGACY")).await;

    let ended = started_on(&postgres, &[(READ_AFTER_THE_REFUNDS, "never")]).await;

    assert!(
        ended.output.contains(READ_AFTER_THE_REFUNDS),
        "{}",
        ended.output
    );
    let named: Vec<&str> = ended
        .output
        .lines()
        .filter(|line| line.contains(&format!("{refunds:?}")))
        .collect();
    assert_eq!(named.len(), 1, "{}", ended.output);
    assert!(
        named[0].contains("ERROR") && named[0].contains(A_REFUND_OF_BEFORE_IS_OPEN),
        "{}",
        named[0]
    );
}

#[tokio::test]
async fn the_service_that_does_not_start_for_its_refunds_names_the_open_ones_that_were_sent() {
    let postgres = migrated().await;
    let refund = refund_sent(&postgres, "REQUESTED", Some("LEGACY")).await;
    sqlx::raw_sql(BEFORE_THE_TURN)
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    does_not_start_on(
        &postgres,
        &[],
        &[
            THE_LINE_WAS_NOT_TURNED,
            TURN_OF_THE_REFUNDS,
            &format!("[{refund}]"),
        ],
    )
    .await;
}

#[tokio::test]
async fn the_service_that_does_not_start_for_its_refunds_adopts_no_payout_control_of_a_money_service_that_answers()
 {
    let postgres = migrated().await;
    let money = Money::beside(&postgres, BALANCED).await;
    money.reconciles().await;
    let answering = url(serve(money.routes()).await).to_string();
    sqlx::raw_sql(BEFORE_THE_TURN)
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    does_not_start_on(
        &postgres,
        &[("SERVICE_MONEY_URL", &answering)],
        &[THE_LINE_WAS_NOT_TURNED],
    )
    .await;

    sqlx::raw_sql("UPDATE refund_line_authority SET mode = 'LEDGER', activated_at = now()")
        .execute(postgres.database().await.pool())
        .await
        .unwrap();
    let ended = started_on(
        &postgres,
        &[
            ("SERVICE_MONEY_URL", &answering),
            (READ_AFTER_THE_REFUNDS, "never"),
        ],
    )
    .await;
    let adopted: String = sqlx::query_scalar("SELECT state FROM payout_authority")
        .fetch_one(postgres.database().await.pool())
        .await
        .unwrap();
    assert_eq!(adopted, "MONEY", "{}", ended.output);
}

#[tokio::test]
async fn the_service_goes_on_beside_concluded_refunds_of_before_and_reads_no_switch_of_the_refunds()
{
    let postgres = migrated().await;
    refund_sent(&postgres, "SUCCEEDED", Some("LEGACY")).await;
    refund_sent(&postgres, "REFUSED", None).await;
    refund_sent(&postgres, "REQUESTED", Some("LEDGER")).await;

    for switch in ["true", "false", "neither"] {
        let ended = started_on(
            &postgres,
            &[
                (THE_SWITCH_OF_THE_RELEASE_BEFORE, switch),
                (READ_AFTER_THE_REFUNDS, "never"),
            ],
        )
        .await;

        assert!(!ended.started, "{switch}: {}", ended.output);
        assert!(
            ended.output.contains(READ_AFTER_THE_REFUNDS),
            "{switch}: {}",
            ended.output
        );
        assert!(
            !ended.output.contains(THE_SWITCH_OF_THE_RELEASE_BEFORE),
            "{switch}: {}",
            ended.output
        );
    }
}
