use banking_service::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    adapter::bank::PretendBank,
    application::{StatementAnswer, Statements},
};
use jaypay_common::database::Database;
use money_service::{adapter::cash_pass::bank_movements, domain::cash_match::expected::Unnamed};
use time::{Duration, OffsetDateTime};

pub async fn named_by_the_ledger(
    database: &Database,
) -> Vec<(String, Result<String, Unnamed>, i64)> {
    let mut connection = database.pool().acquire().await.unwrap();
    let keys: Vec<String> = sqlx::query_scalar("SELECT entry_key FROM ledger_entry")
        .fetch_all(&mut *connection)
        .await
        .unwrap();
    let mut named: Vec<_> = bank_movements(&mut connection, &keys)
        .await
        .unwrap()
        .into_iter()
        .map(|movement| (movement.entry_key, movement.request, movement.amount))
        .collect();
    named.sort_by(|one, other| one.0.cmp(&other.0));
    named
}

pub async fn booked_by_the_bank(banking: &Database) -> Vec<(String, i64)> {
    booked_on(banking, COMPANY_BANK_ACCOUNT_NUMBER).await
}

pub async fn booked_on(banking: &Database, account: &str) -> Vec<(String, i64)> {
    let two_days_ago = OffsetDateTime::now_utc() - Duration::days(2);
    sqlx::query("UPDATE pretend_bank_received_transfer SET received_at = $1")
        .bind(two_days_ago)
        .execute(banking.pool())
        .await
        .unwrap();
    let statement = PretendBank::new(banking.clone(), crate::support::business_zone())
        .statement(
            account,
            super::business_zone().day_of(two_days_ago).unwrap(),
        )
        .await;
    let StatementAnswer::Issued(statement, _) = statement else {
        panic!("the bank issued no statement");
    };
    let mut booked: Vec<_> = statement
        .lines
        .into_iter()
        .map(|line| (line.request_id, line.amount))
        .collect();
    booked.sort();
    booked
}
