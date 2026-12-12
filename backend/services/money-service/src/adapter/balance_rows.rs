use jaypay_common::staff::StaffReason;
use serde::Serialize;
use sqlx::PgConnection;

use crate::domain::Account;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recounted {
    pub recount_id: i64,
    pub account_type: &'static str,
    pub account_owner: String,
    pub currency: String,
    pub booked_before: Option<i64>,
    pub booked_after: i64,
    pub reserved_before: i64,
    pub reserved_after: i64,
}

pub async fn recount(
    connection: &mut PgConnection,
    account: &Account,
    currency: &str,
    by: &StaffReason,
) -> Result<Option<Recounted>, sqlx::Error> {
    let kind = account.kind.name();
    let (held, reserved, opened): (i64, i64, bool) = sqlx::query_as(
        "INSERT INTO account_balance (account_type, account_owner, currency, booked) \
         VALUES ($1, $2, $3, 0) \
         ON CONFLICT (account_type, account_owner, currency) \
         DO UPDATE SET changed_at = account_balance.changed_at \
         RETURNING booked, reserved, xmax = 0",
    )
    .bind(kind)
    .bind(&account.owner)
    .bind(currency)
    .fetch_one(&mut *connection)
    .await?;
    let in_the_journal: i64 = sqlx::query_scalar(
        "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line \
         WHERE account_type = $1 AND account_owner = $2 AND currency = $3",
    )
    .bind(kind)
    .bind(&account.owner)
    .bind(currency)
    .fetch_one(&mut *connection)
    .await?;
    let open_holds: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(authorized - captured - released), 0)::bigint FROM ledger_hold \
         WHERE status = 'OPEN' AND account_type = $1 AND account_owner = $2 AND $3 = 'KRW'",
    )
    .bind(kind)
    .bind(&account.owner)
    .bind(currency)
    .fetch_one(&mut *connection)
    .await?;
    if held == in_the_journal && reserved == open_holds {
        return Ok(None);
    }
    let booked_before = (!opened).then_some(held);
    sqlx::query(
        "UPDATE account_balance SET booked = $4, reserved = $5, changed_at = now() \
         WHERE account_type = $1 AND account_owner = $2 AND currency = $3",
    )
    .bind(kind)
    .bind(&account.owner)
    .bind(currency)
    .bind(in_the_journal)
    .bind(open_holds)
    .execute(&mut *connection)
    .await?;
    let recount_id: i64 = sqlx::query_scalar(
        "INSERT INTO account_balance_recount \
         (account_type, account_owner, currency, booked_before, booked_after, \
          staff, reason_code, reason, reference, reserved_before, reserved_after) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING recount_id",
    )
    .bind(kind)
    .bind(&account.owner)
    .bind(currency)
    .bind(booked_before)
    .bind(in_the_journal)
    .bind(&by.staff)
    .bind(by.code)
    .bind(&by.note)
    .bind(&by.reference)
    .bind(reserved)
    .bind(open_holds)
    .fetch_one(&mut *connection)
    .await?;
    Ok(Some(Recounted {
        recount_id,
        account_type: kind,
        account_owner: account.owner.clone(),
        currency: currency.to_owned(),
        booked_before,
        booked_after: in_the_journal,
        reserved_before: reserved,
        reserved_after: open_holds,
    }))
}
