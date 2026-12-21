use sqlx::{Postgres, Transaction};
use time::OffsetDateTime;

use super::{Payment, PgStore, StoreFailed, failed, payment};
use crate::domain::debit_check::{Boundary, Controls};

pub struct DebitSnapshot {
    transaction: Transaction<'static, Postgres>,
    controls: Controls,
    page_size: i64,
}

pub struct DebitExport {
    pub controls: Controls,
    pub payments: Vec<Payment>,
}

impl PgStore {
    pub async fn begin_debit_snapshot(
        &self,
        generation: u64,
        limit: u32,
        page_size: u32,
    ) -> Result<DebitSnapshot, StoreFailed> {
        if generation == 0 || limit == 0 || page_size == 0 {
            return Err(StoreFailed);
        }
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let (cutoff, horizon): (OffsetDateTime, String) = sqlx::query_as(
            "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text",
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let watermark = horizon.parse::<u64>().map_err(|_| StoreFailed)?;
        if watermark == 0 {
            return Err(StoreFailed);
        }
        let boundary = Boundary {
            cutoff,
            generation,
            watermark,
        };
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM payment ORDER BY payment_id LIMIT $1"
        ))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        if rows.len() > usize::try_from(limit).map_err(|_| StoreFailed)? {
            return Err(StoreFailed);
        }
        let items = rows.iter().map(payment).collect::<Result<Vec<_>, _>>()?;
        if items.iter().any(|item| {
            item.id <= 0
                || item.requested_at >= cutoff
                || item.approved_at.is_some_and(|at| at >= cutoff)
        }) {
            return Err(StoreFailed);
        }
        let controls = Controls::payments(boundary, &items).map_err(|_| StoreFailed)?;
        Ok(DebitSnapshot {
            transaction,
            controls,
            page_size: i64::from(page_size.min(limit)),
        })
    }
}

impl DebitSnapshot {
    pub async fn finish(mut self) -> Result<DebitExport, StoreFailed> {
        let mut payments = Vec::with_capacity(self.controls.digests.len());
        let mut after = 0_i64;
        loop {
            let rows = sqlx::query(concat!(
                "SELECT ",
                columns!(),
                " FROM payment WHERE payment_id > $1 ORDER BY payment_id LIMIT $2"
            ))
            .bind(after)
            .bind(self.page_size)
            .fetch_all(&mut *self.transaction)
            .await
            .map_err(failed)?;
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                let item = payment(row)?;
                if item.id <= after || payments.len() >= self.controls.digests.len() {
                    return Err(StoreFailed);
                }
                after = item.id;
                payments.push(item);
            }
        }
        let actual =
            Controls::payments(self.controls.boundary, &payments).map_err(|_| StoreFailed)?;
        if actual != self.controls {
            return Err(StoreFailed);
        }
        self.transaction.commit().await.map_err(failed)?;
        Ok(DebitExport {
            controls: self.controls,
            payments,
        })
    }
}
