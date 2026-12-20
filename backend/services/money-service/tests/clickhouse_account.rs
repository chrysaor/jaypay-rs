mod support;

use sqlx::{PgPool, postgres::PgPoolOptions};
use support::Postgres;

async fn refused(pool: &PgPool, statement: &'static str) {
    let failure = sqlx::query(statement)
        .execute(pool)
        .await
        .expect_err(statement)
        .to_string();
    assert!(
        failure.contains("permission denied") || failure.contains("must be owner"),
        "{statement}: {failure}"
    );
}

#[tokio::test]
async fn the_account_of_clickhouse_reads_the_ledger_and_nothing_else_and_writes_nothing() {
    let postgres = Postgres::start_without_roles().await;
    let owner = PgPool::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("CREATE ROLE money_service NOLOGIN")
        .execute(&owner)
        .await
        .unwrap();
    postgres.migrations().run(&owner).await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('one', now())")
        .execute(&owner)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (amount, account_owner, account_type, entry_key) \
         VALUES (-700, '1000042', 'MERCHANT_PAYABLES', 'one'), (700, '7', 'WALLET', 'one')",
    )
    .execute(&owner)
    .await
    .unwrap();
    let as_clickhouse = postgres.url_of("clickhouse_money");
    assert!(
        PgPoolOptions::new().connect(&as_clickhouse).await.is_err(),
        "the migration leaves an account that cannot log in until the stack sets its password"
    );
    sqlx::query("ALTER ROLE clickhouse_money LOGIN")
        .execute(&owner)
        .await
        .unwrap();
    let account = PgPoolOptions::new()
        .max_connections(1)
        .connect(&as_clickhouse)
        .await
        .unwrap();

    let payable: i64 = sqlx::query_scalar(
        "SELECT -sum(amount)::bigint FROM ledger_line JOIN ledger_entry USING (entry_key) \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = '1000042' AND recorded_at <= now()",
    )
    .fetch_one(&account)
    .await
    .unwrap();
    assert_eq!(payable, 700);

    for statement in [
        "SELECT * FROM wallet",
        "SELECT * FROM wallet_change",
        "SELECT * FROM payment_refund",
        "SELECT * FROM ledger_adjustment",
        "SELECT * FROM bank_claim",
        "SELECT * FROM approval_request",
        "SELECT * FROM outlast_outbox",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('mine', now())",
        "INSERT INTO ledger_line (amount, account_owner, account_type, entry_key) VALUES (1, '1', 'BANK', 'one')",
        "UPDATE ledger_line SET amount = 1",
        "DELETE FROM ledger_line",
        "TRUNCATE ledger_line, ledger_entry",
        "CREATE TABLE mine (id bigint)",
        "ALTER TABLE ledger_line ADD COLUMN mine bigint",
        "DROP TABLE ledger_line",
        "CREATE ROLE another",
    ] {
        refused(&account, statement).await;
    }
}
