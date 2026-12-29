use jaypay_common::paging::{Mark, QueuePage};
use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;

macro_rules! waits_where {
    ($condition:literal) => {
        concat!(
            "SELECT merchant_id, reason, since, amount, waits_for, noted_at, \
               reason <> 'BATCH_BEING_MADE' AS stuck \
             FROM payout_batch_wait WHERE (since, merchant_id) > ($1, $2) ",
            $condition,
            " ORDER BY since, merchant_id LIMIT $3"
        )
    };
}

pub const EVERY_WAIT: &str = waits_where!("");
pub const STUCK_WAITS: &str = waits_where!("AND reason <> 'BATCH_BEING_MADE'");

const SETTLED: &str = "SELECT batch_id, payments, linked_payments, linked_at, outcome, concluded_at, \
       settled_payments, settled_at, return_told_at, return_number \
     FROM payout_batch WHERE batch_id = ANY($1)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Every,
    Stuck,
}

#[derive(Clone, Debug, FromRow)]
pub struct MerchantWait {
    pub merchant_id: i64,
    pub reason: String,
    pub since: OffsetDateTime,
    pub amount: i64,
    pub waits_for: Option<Uuid>,
    pub noted_at: OffsetDateTime,
    pub stuck: bool,
}

impl MerchantWait {
    pub fn mark(&self) -> Mark {
        Mark {
            since: self.since,
            id: self.merchant_id,
        }
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct BatchSettled {
    pub batch_id: Uuid,
    pub payments: i64,
    pub linked_payments: i64,
    pub linked_at: Option<OffsetDateTime>,
    pub outcome: Option<String>,
    pub concluded_at: Option<OffsetDateTime>,
    pub settled_payments: i64,
    pub settled_at: Option<OffsetDateTime>,
    pub return_told_at: Option<OffsetDateTime>,
    pub return_number: Option<i64>,
}

pub async fn waits(
    pool: &PgPool,
    which: Which,
    page: &QueuePage,
) -> Result<Vec<MerchantWait>, sqlx::Error> {
    let after = page.after.unwrap_or(Mark {
        since: OffsetDateTime::UNIX_EPOCH,
        id: 0,
    });
    sqlx::query_as(match which {
        Which::Every => EVERY_WAIT,
        Which::Stuck => STUCK_WAITS,
    })
    .bind(after.since)
    .bind(after.id)
    .bind(page.one_more())
    .fetch_all(pool)
    .await
}

pub async fn settled(pool: &PgPool, batches: &[Uuid]) -> Result<Vec<BatchSettled>, sqlx::Error> {
    sqlx::query_as(SETTLED).bind(batches).fetch_all(pool).await
}
