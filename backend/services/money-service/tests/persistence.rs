mod support;

use money_service::adapter::persistence::migrations;
use support::{Money, Postgres};

const SCHEMA_OF_0_7_0: &str = include_str!("fixtures/schema-0.7.0.sql");

async fn baseline(postgres: &Postgres) -> Vec<(i32, String, String)> {
    sqlx::query_as(
        "SELECT installed_rank, version, type FROM flyway_schema_history ORDER BY installed_rank",
    )
    .fetch_all(postgres.database().await.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_member_has_one_wallet_whose_balance_never_goes_below_zero() {
    let money = Money::start().await;
    let pool = money.database.pool();
    sqlx::query(
        "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES (7, 0, '')",
    )
    .execute(pool)
    .await
    .unwrap();

    let second = sqlx::query(
        "INSERT INTO wallet (membership_id, balance, aggregate_identifier) VALUES (7, 0, 'other')",
    )
    .execute(pool)
    .await;
    let negative = sqlx::query("UPDATE wallet SET balance = -1 WHERE membership_id = 7")
        .execute(pool)
        .await;
    let zero_line = sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('zero', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ('zero', 'BANK', '', 0)",
    )
    .execute(pool)
    .await;

    assert!(
        second
            .unwrap_err()
            .to_string()
            .contains("wallet_membership_id_key")
    );
    assert!(
        negative
            .unwrap_err()
            .to_string()
            .contains("wallet_balance_not_negative")
    );
    assert!(
        zero_line
            .unwrap_err()
            .to_string()
            .contains("ledger_line_amount_not_zero")
    );
}

#[tokio::test]
async fn an_empty_database_gets_the_schema_of_java_0_9_0_and_a_flyway_baseline_at_version_3() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;

    database.migrate(migrations()).await.unwrap();
    database.migrate(migrations()).await.unwrap();

    assert_eq!(
        baseline(&postgres).await,
        [(1, "3".to_owned(), "BASELINE".to_owned())]
    );
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' ORDER BY 1",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(
        tables,
        [
            "_sqlx_migrations",
            "association_value_entry",
            "dead_letter_entry",
            "domain_event_entry",
            "durably_deadline",
            "durably_inbox",
            "durably_outbox",
            "durably_saga",
            "flyway_schema_history",
            "ledger_entry",
            "ledger_line",
            "saga_entry",
            "snapshot_event_entry",
            "token_entry",
            "wallet",
            "wallet_change",
        ]
    );
}

#[tokio::test]
async fn the_schema_of_0_7_0_is_taken_over_and_its_balances_open_the_ledger() {
    let postgres = Postgres::start().await;
    sqlx::raw_sql(SCHEMA_OF_0_7_0)
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    let money = Money::start_on(postgres).await;

    let reconciliation = money.reconciliation().await;
    for (account, value) in [
        ("bank", 1000),
        ("wallets", 1000),
        ("walletBalances", 1000),
        ("difference", 0),
        ("unbalancedEntries", 0),
        ("mismatchedWalletCount", 0),
    ] {
        assert_eq!(reconciliation[account], value, "{account} {reconciliation}");
    }
    assert_eq!(money.balance_of("1").await, 1000);
    assert_eq!(
        baseline(&money.postgres).await,
        [(1, "3".to_owned(), "BASELINE".to_owned())]
    );
    let (status, repeated) = money
        .post_json(
            "/money/increase",
            r#"{"requestId":"upgrade-1","targetMembershipId":"1","amount":1000}"#,
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(repeated["moneyChangingResultStatus"], 1);
    assert_eq!(money.balance_of("1").await, 1000);
    let aggregate: String =
        sqlx::query_scalar("SELECT aggregate_identifier FROM wallet WHERE membership_id = 1")
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(aggregate, "upgrade-wallet-1");
}

#[tokio::test]
async fn a_ledger_that_is_already_open_is_not_opened_again_and_flyway_keeps_its_rows() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    sqlx::raw_sql(SCHEMA_OF_0_7_0)
        .execute(database.pool())
        .await
        .unwrap();
    database.migrate(migrations()).await.unwrap();
    sqlx::raw_sql(
        "UPDATE flyway_schema_history SET version = '1'; \
         INSERT INTO flyway_schema_history (installed_rank, version, description, type, script, checksum, installed_by, execution_time, success) \
         VALUES (2, '2', 'ledger', 'SQL', 'V2__ledger.sql', 1, 'jaypay', 1, true); \
         DELETE FROM _sqlx_migrations WHERE version = 1",
    )
    .execute(database.pool())
    .await
    .unwrap();

    database.migrate(migrations()).await.unwrap();

    let openings: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'opening:%'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(openings, 1);
    assert_eq!(
        baseline(&postgres).await,
        [
            (1, "1".to_owned(), "BASELINE".to_owned()),
            (2, "2".to_owned(), "SQL".to_owned())
        ]
    );
}
