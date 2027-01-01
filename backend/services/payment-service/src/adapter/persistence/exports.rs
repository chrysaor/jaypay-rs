use std::time::Duration;

use sqlx::{Row, postgres::PgRow};

use super::{
    PgStore, failed,
    payouts::{PAID_AND_NOT_PAID_OUT, unpaid_payment},
};
use crate::{
    application::{Exports, StoreFailed},
    domain::{
        BatchPayout, NegativeBalance, StoredMismatch, UnpaidPayment,
        export::{ExportRecord, NewExport, Selected},
    },
};

const COLUMNS: &str = "export_id, staff, staff_role, staff_groups, view, list, filter, format, \
                       member_ids, outcome, row_count, file_name, exported_at";

fn export(row: &PgRow) -> Result<ExportRecord, StoreFailed> {
    Ok(ExportRecord {
        id: row.try_get("export_id").map_err(failed)?,
        staff: row.try_get("staff").map_err(failed)?,
        role: row.try_get("staff_role").map_err(failed)?,
        groups: row.try_get("staff_groups").map_err(failed)?,
        view: row.try_get("view").map_err(failed)?,
        list: row.try_get("list").map_err(failed)?,
        filter: row.try_get("filter").map_err(failed)?,
        format: row.try_get("format").map_err(failed)?,
        member_ids: row.try_get("member_ids").map_err(failed)?,
        outcome: row.try_get("outcome").map_err(failed)?,
        rows: row.try_get("row_count").map_err(failed)?,
        file_name: row.try_get("file_name").map_err(failed)?,
        exported_at: row.try_get("exported_at").map_err(failed)?,
    })
}

impl Exports for PgStore {
    async fn record_export(&self, new: &NewExport) -> Result<ExportRecord, StoreFailed> {
        let row = self
            .row(
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "INSERT INTO settlement_export \
                         (staff, staff_role, staff_groups, view, list, filter, format, member_ids, \
                          outcome, row_count, file_name) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING {COLUMNS}"
                )))
                .bind(&new.staff)
                .bind(&new.role)
                .bind(&new.groups)
                .bind(new.view)
                .bind(new.list)
                .bind(&new.filter)
                .bind(new.format)
                .bind(new.member_ids.as_str())
                .bind(new.outcome.as_str())
                .bind(new.rows)
                .bind(&new.file_name),
            )
            .await?
            .ok_or(StoreFailed)?;
        export(&row)
    }

    async fn exports(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ExportRecord>, StoreFailed> {
        self.rows(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM settlement_export \
                 WHERE ($1::bigint IS NULL OR export_id < $1) ORDER BY export_id DESC LIMIT $2"
            )))
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(export)
        .collect()
    }

    async fn unpaid_after(
        &self,
        after: Option<i64>,
        limit: i64,
    ) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        self.rows(sqlx::query(PAID_AND_NOT_PAID_OUT).bind(after).bind(limit))
            .await?
            .iter()
            .map(unpaid_payment)
            .collect()
    }

    async fn mismatches_up_to(&self, limit: i64) -> Result<Vec<StoredMismatch>, StoreFailed> {
        self.open_mismatches(None, Some(limit)).await
    }

    async fn negative_balances_up_to(
        &self,
        overdue_after: Duration,
        limit: i64,
    ) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.negative_listed(overdue_after, Some(limit)).await
    }

    async fn rows_selected(&self, selected: Selected) -> Result<i64, StoreFailed> {
        let query = match selected {
            Selected::Payouts(status) => sqlx::query(PAYOUTS_SELECTED)
                .bind(status.as_str())
                .bind(BatchPayout::outcome_under(status)),
            Selected::Refunds(status) => {
                sqlx::query("SELECT count(*) AS found FROM refund WHERE refund_status = $1")
                    .bind(status.as_str())
            }
            Selected::ScheduleChanges => {
                sqlx::query("SELECT count(*) AS found FROM merchant_reconciliation_schedule_change")
            }
            Selected::WebhookDeliveries(status) => sqlx::query(
                "SELECT count(*) AS found FROM webhook_delivery WHERE delivery_status = $1",
            )
            .bind(status.as_str()),
            Selected::Exports => sqlx::query("SELECT count(*) AS found FROM settlement_export"),
            Selected::Mismatches => sqlx::query(
                "SELECT count(*) AS found FROM merchant_reconciliation_mismatch \
                 WHERE resolved_at IS NULL",
            ),
            Selected::NegativeBalances => sqlx::query(
                "SELECT count(*) AS found FROM merchant WHERE negative_balance_since IS NOT NULL",
            ),
        };
        self.row(query)
            .await?
            .ok_or(StoreFailed)?
            .try_get("found")
            .map_err(failed)
    }
}

pub const PAYOUTS_SELECTED: &str = "SELECT (SELECT count(*) FROM old_payout WHERE payout_status = $1) \
                          + (SELECT count(*) FROM payout_batch \
                             WHERE coalesce(outcome, 'OPEN') = $2) AS found";
