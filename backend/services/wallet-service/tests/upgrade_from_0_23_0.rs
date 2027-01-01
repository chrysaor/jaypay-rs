mod support;

use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::Postgres;
use wallet_service::adapter::top_up::Failure;

const THE_RELEASE_BEFORE: i64 = 20;
const APPLIED: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";
const STORED_BY_0_22_0: &str = "\
    INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES \
      ('top-up', 'waits', '{\"order\": {\"member\": \"7\"}, \"stage\": {\"Voiding\": \"NoBankAccount\"}}', 1, NULL), \
      ('top-up', 'ended', '{\"order\": {\"member\": \"7\"}, \"stage\": {\"Failed\": \"NoBankAccount\"}}', 2, now()), \
      ('top-up', 'other', '{\"order\": {\"member\": \"7\"}, \"stage\": {\"Failed\": \"ChargeRefused\"}}', 2, now()), \
      ('top-up', 'runs', '{\"order\": {\"member\": \"NoBankAccount\"}, \"stage\": \"Charging\"}', 1, NULL), \
      ('another', 'waits', '{\"stage\": {\"Voiding\": \"NoBankAccount\"}}', 1, NULL); \
    INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES \
      (gen_random_uuid(), 'waits', 'ledger-step', '{\"order\": {\"member\": \"7\"}, \"step\": \"Void\", \"failure\": \"NoBankAccount\"}'), \
      (gen_random_uuid(), 'other', 'ledger-step', '{\"order\": {\"member\": \"7\"}, \"step\": \"Void\", \"failure\": \"ChargeRefused\"}'), \
      (gen_random_uuid(), 'runs', 'ledger-step', '{\"order\": {\"member\": \"7\"}, \"step\": \"Open\", \"failure\": null}'), \
      (gen_random_uuid(), 'waits', 'another', '{\"failure\": \"NoBankAccount\"}')";
const STAGES: &str =
    "SELECT jsonb_object_agg(kind || '/' || id, state -> 'stage') FROM outlast_saga";
const FAILURES: &str =
    "SELECT jsonb_object_agg(kind || '/' || key, payload -> 'failure') FROM outlast_outbox";
const VERSIONS: &str = "SELECT jsonb_object_agg(kind || '/' || id, version) FROM outlast_saga";
const PASSES: &str = "SELECT coalesce(jsonb_agg(to_jsonb(pass) ORDER BY pass_id), '[]') FROM top_up_ledger_pass pass";

async fn of_the_release_before(name: &str) -> (Postgres, PgConnection) {
    let postgres = Postgres::start().await;
    let mut maker = PgConnection::connect(&postgres.url("wallet"))
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut maker)
        .await
        .unwrap();
    let mut connection = PgConnection::connect(&postgres.url(name)).await.unwrap();
    wallet_service::migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    (postgres, connection)
}

async fn read(connection: &mut PgConnection, query: &'static str) -> Value {
    sqlx::query_scalar(query)
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_word_0_22_0_stored_for_a_top_up_without_an_account_is_written_as_the_one_that_is_read()
{
    let (_postgres, mut connection) = of_the_release_before("words").await;
    sqlx::raw_sql(STORED_BY_0_22_0)
        .execute(&mut connection)
        .await
        .unwrap();
    let versions = read(&mut connection, VERSIONS).await;

    wallet_service::migrations()
        .run(&mut connection)
        .await
        .unwrap();

    assert_eq!(
        read(&mut connection, STAGES).await,
        json!({
            "top-up/waits": {"Voiding": "BankAccountNotConfirmed"},
            "top-up/ended": {"Failed": "BankAccountNotConfirmed"},
            "top-up/other": {"Failed": "ChargeRefused"},
            "top-up/runs": "Charging",
            "another/waits": {"Voiding": "NoBankAccount"},
        })
    );
    assert_eq!(
        read(&mut connection, FAILURES).await,
        json!({
            "ledger-step/waits": "BankAccountNotConfirmed",
            "ledger-step/other": "ChargeRefused",
            "ledger-step/runs": null,
            "another/waits": "NoBankAccount",
        })
    );
    assert_eq!(read(&mut connection, VERSIONS).await, versions);
    let member: String =
        sqlx::query_scalar("SELECT state #>> '{order,member}' FROM outlast_saga WHERE id = 'runs'")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert_eq!(member, "NoBankAccount");
}

#[test]
fn the_word_0_22_0_stored_for_a_top_up_without_an_account_is_no_failure_that_is_read() {
    assert!(serde_json::from_value::<Failure>(json!("NoBankAccount")).is_err());
    assert_eq!(
        serde_json::from_value::<Failure>(json!("BankAccountNotConfirmed")).unwrap(),
        Failure::BankAccountNotConfirmed
    );
}

#[tokio::test]
async fn a_database_with_an_open_pass_that_0_22_0_moved_is_refused_and_left_as_it_is() {
    let (_postgres, mut connection) = of_the_release_before("moved").await;
    sqlx::raw_sql(
        "INSERT INTO top_up_ledger_pass (started_at, moved_at, ended_at, phase, result, findings) VALUES \
           (now() - interval '3 hours', now() - interval '2 hours', now() - interval '2 hours', 'ENDED', 'INCOMPLETE', 0); \
         INSERT INTO top_up_ledger_pass (started_at, moved_at) \
         VALUES (now() - interval '1 hour', now() - interval '30 minutes'); \
         INSERT INTO outlast_saga (kind, id, state, version) VALUES \
           ('top-up', 'waits', '{\"stage\": {\"Voiding\": \"NoBankAccount\"}}', 1)",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let before = [
        read(&mut connection, PASSES).await,
        read(&mut connection, STAGES).await,
    ];

    let refused = wallet_service::migrations()
        .run(&mut connection)
        .await
        .expect_err("a pass that 0.22.0 moved was taken")
        .to_string();

    assert!(
        refused.contains("TOP_UP_LEDGER_PASS_MOVED_BY_0_22_0: 1 pass"),
        "{refused}"
    );
    assert!(refused.contains("Nothing was changed"), "{refused}");
    assert!(
        refused.contains("https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/flow-states.md"),
        "{refused}"
    );
    assert_eq!(
        [
            read(&mut connection, PASSES).await,
            read(&mut connection, STAGES).await
        ],
        before
    );
    let applied: i64 = sqlx::query_scalar(APPLIED)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(applied, THE_RELEASE_BEFORE);
}

#[tokio::test]
async fn a_database_whose_open_pass_was_moved_by_0_23_0_passes() {
    let (_postgres, mut connection) = of_the_release_before("own").await;
    sqlx::raw_sql(
        "INSERT INTO top_up_ledger_pass (started_at, moved_at, own_moved_at) \
         VALUES (now() - interval '1 hour', now() - interval '30 minutes', now() - interval '30 minutes')",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let before = read(&mut connection, PASSES).await;

    wallet_service::migrations()
        .run(&mut connection)
        .await
        .unwrap();

    assert_eq!(read(&mut connection, PASSES).await, before);
}
