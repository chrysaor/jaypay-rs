use outlast::{outbox::BoxError, saga::Saga};
use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;

use super::{top_up::TopUp as TopUpSaga, top_up_reads::Row};
use crate::domain::top_up_check::{Boundary, Controls, TopUp};

pub struct TopUpSnapshot {
    transaction: Transaction<'static, Postgres>,
    controls: Controls,
    copied: i64,
    page_size: i64,
}

pub struct TopUpExport {
    pub controls: Controls,
    pub top_ups: Vec<TopUp>,
    pub copied: i64,
}

async fn read(
    transaction: &mut Transaction<'static, Postgres>,
    after: Option<&str>,
    count: i64,
) -> Result<Vec<TopUp>, BoxError> {
    sqlx::query_as::<_, Row>(
        "SELECT top_up.request_id, top_up.membership_id, top_up.amount, top_up.requested_at, saga.state, \
         pending.action AS pending, \
         ARRAY(SELECT outcome FROM top_up_review_action action WHERE action.request_id = top_up.request_id \
         AND action.observed IS NULL ORDER BY action_id) AS settled \
         FROM top_up LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = top_up.request_id \
         LEFT JOIN top_up_review_pending pending ON pending.request_id = top_up.request_id \
         WHERE top_up.copied_status IS NULL AND ($2::text IS NULL OR top_up.request_id > $2) \
         ORDER BY top_up.request_id LIMIT $3",
    )
    .bind(TopUpSaga::KIND)
    .bind(after)
    .bind(count)
    .fetch_all(&mut **transaction)
    .await?
    .into_iter()
    .map(|row| row.top_up().map_err(BoxError::from))
    .collect()
}

impl TopUpSnapshot {
    pub async fn begin(
        pool: &PgPool,
        generation: u64,
        limit: u32,
        page_size: u32,
    ) -> Result<Self, BoxError> {
        if generation == 0 || limit == 0 || page_size == 0 {
            return Err("a snapshot of the top-ups needs a generation, a limit and a page".into());
        }
        let mut transaction = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await?;
        let (cutoff, horizon): (OffsetDateTime, String) = sqlx::query_as(
            "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text",
        )
        .fetch_one(&mut *transaction)
        .await?;
        let boundary = Boundary {
            cutoff,
            generation,
            watermark: horizon.parse()?,
        };
        let astray: Option<String> = sqlx::query_scalar(
            "SELECT saga.id FROM outlast_saga saga LEFT JOIN top_up ON top_up.request_id = saga.id \
             WHERE saga.kind = $1 AND (top_up.request_id IS NULL OR top_up.copied_status IS NOT NULL) LIMIT 1",
        )
        .bind(TopUpSaga::KIND)
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(id) = astray {
            return Err(
                format!("the saga of the top-up {id} has no history row of its own").into(),
            );
        }
        let copied =
            sqlx::query_scalar("SELECT count(*) FROM top_up WHERE copied_status IS NOT NULL")
                .fetch_one(&mut *transaction)
                .await?;
        let top_ups = read(&mut transaction, None, i64::from(limit) + 1).await?;
        if top_ups.len() > usize::try_from(limit)? {
            return Err(format!("there are more than {limit} top-ups to compare").into());
        }
        let controls = Controls::of(boundary, &top_ups)
            .map_err(|_| "a top-up cannot be read or is not before the cutoff")?;
        Ok(Self {
            transaction,
            controls,
            copied,
            page_size: i64::from(page_size),
        })
    }

    pub async fn finish(mut self) -> Result<TopUpExport, BoxError> {
        let mut top_ups: Vec<TopUp> = Vec::with_capacity(self.controls.digests.len());
        loop {
            let after = top_ups.last().map(|top_up| top_up.request_id.as_str());
            let page = read(&mut self.transaction, after, self.page_size).await?;
            if page.is_empty() {
                break;
            }
            top_ups.extend(page);
            if top_ups.len() > self.controls.digests.len() {
                break;
            }
        }
        if Controls::of(self.controls.boundary, &top_ups).as_ref() != Ok(&self.controls) {
            return Err("the pages of the top-ups differ from their controls".into());
        }
        self.transaction.commit().await?;
        Ok(TopUpExport {
            controls: self.controls,
            top_ups,
            copied: self.copied,
        })
    }
}
