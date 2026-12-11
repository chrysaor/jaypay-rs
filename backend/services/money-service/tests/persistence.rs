mod support;

use money_service::adapter::persistence::migrations;
use money_service::application::Books;
use money_service::domain::{Entry, NotPostable};
use support::{Money, Postgres};

#[tokio::test]
async fn an_entry_that_moves_nothing_has_no_lines_and_is_not_recorded() {
    let money = Money::start().await;
    let nothing = Entry::bank_to_wallet("nothing", "7", 0);
    let mut work = money.database.pool().begin().await.unwrap();

    let recorded = Books::record(&mut *work, &nothing).await;
    work.commit().await.unwrap();

    assert_eq!(nothing.postable(), Err(NotPostable::FewerThanTwoLines));
    assert!(recorded.is_err());
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                "nothing"
            )
            .await,
        0
    );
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
async fn an_empty_database_gets_the_tables_the_service_uses_and_no_others() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;

    database.migrate(migrations()).await.unwrap();
    database.migrate(migrations()).await.unwrap();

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
            "account_balance",
            "account_balance_recount",
            "approval_decision",
            "approval_request",
            "bank_balance_comparison",
            "bank_balance_difference",
            "bank_balance_difference_change",
            "bank_claim",
            "durably_deadline",
            "durably_event",
            "durably_inbox",
            "durably_outbox",
            "durably_saga",
            "ledger_adjustment",
            "ledger_command",
            "ledger_entry",
            "ledger_line",
            "outlast_deadline",
            "outlast_event",
            "outlast_inbox",
            "outlast_outbox",
            "outlast_projection",
            "outlast_saga",
            "payment_refund",
            "review_action",
            "staff_alone_action",
            "wallet",
            "wallet_change",
            "wallet_recharged_set_aside",
        ]
    );
}
