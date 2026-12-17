use jaypay_common::database::Database;
use jaypay_id::{PaymentPublicId, PayoutPublicId, RefundPublicId};
use uuid::Uuid;

use crate::adapter::metrics::PublicIdGauges;

struct Table {
    name: &'static str,
    last: &'static str,
    missing: &'static str,
    claim: &'static str,
    fill: &'static str,
    generate: fn() -> Uuid,
}

macro_rules! table {
    ($name:literal, $key:literal, $generate:expr) => {
        Table {
            name: $name,
            last: concat!("SELECT max(", $key, ") FROM ", $name),
            missing: concat!("SELECT count(*) FROM ", $name, " WHERE public_id IS NULL"),
            claim: concat!(
                "SELECT ",
                $key,
                " FROM ",
                $name,
                " WHERE ",
                $key,
                " > $1 AND ",
                $key,
                " <= $2 AND public_id IS NULL ORDER BY ",
                $key,
                " FOR UPDATE SKIP LOCKED"
            ),
            fill: concat!(
                "UPDATE ",
                $name,
                " SET public_id = made.public_id \
                 FROM unnest($1::bigint[], $2::uuid[]) AS made (id, public_id) WHERE ",
                $name,
                ".",
                $key,
                " = made.id AND ",
                $name,
                ".public_id IS NULL"
            ),
            generate: $generate,
        }
    };
}

const TABLES: [Table; 3] = [
    table!("payment", "payment_id", || PaymentPublicId::generate()
        .as_uuid()),
    table!("refund", "refund_id", || RefundPublicId::generate()
        .as_uuid()),
    table!("payout", "payout_id", || PayoutPublicId::generate()
        .as_uuid()),
];

#[derive(Clone, Copy, Default)]
struct Pass {
    after: i64,
    end: Option<i64>,
}

pub struct PublicIdFill {
    database: Database,
    gauges: PublicIdGauges,
    batch: i64,
    passes: [Pass; 3],
}

impl PublicIdFill {
    pub fn new(database: Database, gauges: PublicIdGauges, batch: i64) -> Self {
        Self {
            database,
            gauges,
            batch: batch.max(1),
            passes: [Pass::default(); 3],
        }
    }

    pub async fn step(&mut self) -> Result<u64, sqlx::Error> {
        let mut filled = 0;
        let mut failed = None;
        for (table, pass) in TABLES.iter().zip(self.passes.iter_mut()) {
            match step_of(&self.database, &self.gauges, self.batch, table, pass).await {
                Ok(rows) => filled += rows,
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
        failed.map_or(Ok(filled), Err)
    }
}

async fn step_of(
    database: &Database,
    gauges: &PublicIdGauges,
    batch: i64,
    table: &'static Table,
    pass: &mut Pass,
) -> Result<u64, sqlx::Error> {
    if pass.after == 0 {
        pass.end = sqlx::query_scalar(table.last)
            .fetch_one(database.pool())
            .await?;
    }
    let upto = pass.after.saturating_add(batch);
    let mut transaction = database.begin().await?;
    let without: Vec<i64> = sqlx::query_scalar(table.claim)
        .bind(pass.after)
        .bind(upto)
        .fetch_all(&mut *transaction)
        .await?;
    let filled = if without.is_empty() {
        0
    } else {
        let made: Vec<Uuid> = without.iter().map(|_| (table.generate)()).collect();
        sqlx::query(table.fill)
            .bind(&without)
            .bind(&made)
            .execute(&mut *transaction)
            .await?
            .rows_affected()
    };
    transaction.commit().await?;
    if pass.end.is_none_or(|end| upto >= end) {
        pass.after = 0;
        let missing: i64 = sqlx::query_scalar(table.missing)
            .fetch_one(database.pool())
            .await?;
        gauges.report(table.name, missing);
    } else {
        pass.after = upto;
    }
    Ok(filled)
}
