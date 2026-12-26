use std::collections::{BTreeMap, BTreeSet};

use jaypay_top_up_review::Resolution;
use outlast::saga::Saga;
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::{
    reviews::{ASK_AGAIN, resolution_named},
    top_up::{TopUp as TopUpSaga, TopUpState},
    top_up_evidence::{ReviewTrail, standing},
};
use crate::domain::top_up_check::{Look, Mark, Seen, TopUp};

#[derive(FromRow)]
struct Row {
    request_id: String,
    membership_id: String,
    amount: i64,
    state: Option<Value>,
    pending: Option<String>,
    settled: Vec<String>,
}

impl Row {
    fn top_up(self) -> Result<TopUp, String> {
        let id = self.request_id;
        let state = self
            .state
            .ok_or_else(|| format!("the top-up {id} has neither a saga nor a copied status"))?;
        let TopUpState { order, stage } = serde_json::from_value(state)
            .map_err(|error| format!("the saga of the top-up {id} cannot be read: {error}"))?;
        if (&order.request_id, &order.member, order.amount)
            != (&id, &self.membership_id, self.amount)
        {
            return Err(format!(
                "the top-up {id} differs from the order of its saga"
            ));
        }
        let resolution = |name: &str| {
            resolution_named(name)
                .ok_or_else(|| format!("the review of the top-up {id} names {name}"))
        };
        let settling = match self.pending.as_deref() {
            Some(ASK_AGAIN) => Some(Resolution::Refunded),
            Some(name) => Some(resolution(name)?),
            None => None,
        };
        let settled = match self.settled.as_slice() {
            [] => None,
            [name] => Some(resolution(name)?),
            _ => return Err(format!("the review of the top-up {id} was settled twice")),
        };
        let standing = standing(&stage, ReviewTrail { settling, settled })
            .map_err(|_| format!("the review of the top-up {id} contradicts its saga"))?;
        Ok(TopUp {
            request_id: id,
            member: self.membership_id,
            amount: self.amount,
            standing,
        })
    }
}

#[derive(FromRow)]
struct MarkedRow {
    #[sqlx(flatten)]
    row: Row,
    version: Option<i64>,
    lease_id: Option<Uuid>,
}

impl MarkedRow {
    fn look(self) -> (String, Look) {
        let id = self.row.request_id.clone();
        let read = self.row.top_up().and_then(|top_up| {
            let version = self
                .version
                .ok_or_else(|| format!("the saga of the top-up {id} has no version"))?;
            Ok(Seen {
                top_up,
                mark: Mark {
                    version,
                    lease: self.lease_id,
                },
            })
        });
        (id, read.map_or_else(Look::Unreadable, Look::Read))
    }
}

macro_rules! looks_at {
    ($own:literal) => {
        concat!(
            "SELECT own.request_id, own.membership_id, own.amount, saga.state, saga.version, \
             pending.action AS pending, pending.lease_id, \
             ARRAY(SELECT outcome FROM top_up_review_action action WHERE action.request_id = own.request_id \
             AND action.observed IS NULL ORDER BY action_id) AS settled \
             FROM (SELECT request_id, membership_id, amount FROM top_up \
             WHERE copied_status IS NULL AND ",
            $own,
            ") own LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = own.request_id \
             LEFT JOIN top_up_review_pending pending ON pending.request_id = own.request_id \
             ORDER BY own.request_id"
        )
    };
}

const READ_THESE: &str = looks_at!("request_id = ANY($2)");
const READ_LEFT: &str = looks_at!(
    "request_id IN (SELECT request_id FROM top_up_ledger_finding \
     WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL AND last_pass_id = $2 AND request_id > $3 \
     ORDER BY request_id LIMIT $4)"
);

pub const READ_DUE: &str = "SELECT due.request_id, own.membership_id, own.amount, saga.state, saga.version, \
     pending.action AS pending, pending.lease_id, \
     ARRAY(SELECT outcome FROM top_up_review_action action WHERE action.request_id = own.request_id \
     AND action.observed IS NULL ORDER BY action_id) AS settled \
     FROM (SELECT request_id FROM ( \
         (SELECT request_id FROM top_up_ledger_to_compare \
         WHERE request_id > $2 AND request_id <= $3 ORDER BY request_id LIMIT $4) \
         UNION \
         (SELECT DISTINCT request_id FROM top_up_ledger_finding \
         WHERE cleared_at IS NULL AND kind <> 'ENTRY_WITHOUT_A_TOP_UP' \
         AND request_id > $2 AND request_id <= $3 ORDER BY request_id LIMIT $4) \
     ) listed_or_found ORDER BY request_id LIMIT $4) due \
     LEFT JOIN top_up own ON own.request_id = due.request_id AND own.copied_status IS NULL \
     LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = own.request_id \
     LEFT JOIN top_up_review_pending pending ON pending.request_id = own.request_id \
     ORDER BY due.request_id";

#[derive(FromRow)]
struct DueRow {
    request_id: String,
    membership_id: Option<String>,
    amount: Option<i64>,
    state: Option<Value>,
    pending: Option<String>,
    settled: Vec<String>,
    version: Option<i64>,
    lease_id: Option<Uuid>,
}

impl DueRow {
    fn look(self) -> (String, Option<Look>) {
        let (Some(membership_id), Some(amount)) = (self.membership_id, self.amount) else {
            return (self.request_id, None);
        };
        let (id, look) = MarkedRow {
            row: Row {
                request_id: self.request_id,
                membership_id,
                amount,
                state: self.state,
                pending: self.pending,
                settled: self.settled,
            },
            version: self.version,
            lease_id: self.lease_id,
        }
        .look();
        (id, Some(look))
    }
}

pub async fn read_due(
    pool: &PgPool,
    after: Option<&str>,
    until: &str,
    size: usize,
) -> Result<Vec<(String, Option<Look>)>, sqlx::Error> {
    let rows: Vec<DueRow> = sqlx::query_as(READ_DUE)
        .bind(TopUpSaga::KIND)
        .bind(after.unwrap_or_default())
        .bind(until)
        .bind(i64::try_from(size).unwrap_or(i64::MAX))
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(DueRow::look).collect())
}

pub async fn read_left(
    pool: &PgPool,
    pass_id: i64,
    after: Option<&str>,
    size: usize,
) -> Result<Vec<(String, Look)>, sqlx::Error> {
    let rows: Vec<MarkedRow> = sqlx::query_as(READ_LEFT)
        .bind(TopUpSaga::KIND)
        .bind(pass_id)
        .bind(after.unwrap_or_default())
        .bind(i64::try_from(size).unwrap_or(i64::MAX))
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(MarkedRow::look).collect())
}

pub async fn read_these(
    pool: &PgPool,
    request_ids: &[String],
) -> Result<BTreeMap<String, Look>, sqlx::Error> {
    let rows: Vec<MarkedRow> = sqlx::query_as(READ_THESE)
        .bind(TopUpSaga::KIND)
        .bind(request_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(MarkedRow::look).collect())
}

pub async fn own_among(
    pool: &PgPool,
    request_ids: &[String],
) -> Result<BTreeSet<String>, sqlx::Error> {
    let own: Vec<String> = sqlx::query_scalar(
        "SELECT request_id FROM top_up WHERE request_id = ANY($1) AND copied_status IS NULL",
    )
    .bind(request_ids)
    .fetch_all(pool)
    .await?;
    Ok(own.into_iter().collect())
}
