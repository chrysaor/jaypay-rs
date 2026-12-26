use std::collections::BTreeMap;

use sqlx::{FromRow, PgPool, types::Json};
use time::OffsetDateTime;

use super::{
    cursor::{LONGEST_ENTRY_KEY, key_of_cursor},
    facts::PostedLine,
    payment_records::MOST_SHOWN,
    top_up_entries::{WALK_STARTS, Walk, WalkStart, failed, snapshot_of},
};
use crate::{
    application::StoreFailed,
    domain::{
        CONFIRMED_PREFIX, CREDIT_PREFIX, CREDIT_SUFFIX, DEBIT_SUFFIX, NOT_PAID_PREFIX,
        RECOVERED_PREFIX,
    },
};

const REFUND_SUFFIX: &str = "-refund";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Debit,
    Credit,
    Refund,
    Confirmed,
    NotPaid,
    Recovered,
    RefundByAnother,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Debit => "DEBIT",
            Self::Credit => "CREDIT",
            Self::Refund => "REFUND",
            Self::Confirmed => "CONFIRMED",
            Self::NotPaid => "NOT_PAID",
            Self::Recovered => "RECOVERED",
            Self::RefundByAnother => "REFUND_BY_ANOTHER",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
}

impl Asked {
    pub fn named(id: String) -> Option<Self> {
        let around_the_id = RECOVERED_PREFIX.len() + CREDIT_PREFIX.len() + DEBIT_SUFFIX.len();
        let well_formed = !id.is_empty()
            && !id.contains('\0')
            && id.chars().count() <= LONGEST_ENTRY_KEY - around_the_id;
        well_formed.then_some(Self { id })
    }

    fn debit(&self) -> String {
        format!("{CREDIT_PREFIX}{}{DEBIT_SUFFIX}", self.id)
    }

    fn entries(&self, refunded_by: Option<&String>) -> Vec<(Role, String)> {
        let (id, debit) = (&self.id, self.debit());
        let mut entries = vec![
            (Role::Debit, debit.clone()),
            (Role::Credit, format!("{CREDIT_PREFIX}{id}{CREDIT_SUFFIX}")),
            (Role::Refund, format!("{CREDIT_PREFIX}{id}{REFUND_SUFFIX}")),
            (Role::Confirmed, format!("{CONFIRMED_PREFIX}{debit}")),
            (Role::NotPaid, format!("{NOT_PAID_PREFIX}{debit}")),
            (Role::Recovered, format!("{RECOVERED_PREFIX}{debit}")),
        ];
        if let Some(request_id) = refunded_by
            && entries.iter().all(|(_, key)| key != request_id)
        {
            entries.push((Role::RefundByAnother, request_id.clone()));
        }
        entries
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemittanceEntry {
    pub role: Role,
    pub key: String,
    pub recorded_at: OffsetDateTime,
    pub lines: Vec<PostedLine>,
    pub line_count: i64,
    pub refunds: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ClaimKept {
    pub status: String,
    pub refund_request_id: Option<String>,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesOfARemittance {
    pub id: String,
    pub entries: Vec<RemittanceEntry>,
    pub bank_claim: Option<ClaimKept>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesNamed {
    pub remittances: Vec<EntriesOfARemittance>,
    pub read_at: OffsetDateTime,
    pub watermark: String,
    pub incarnation: Option<String>,
}

macro_rules! named_of {
    ($page:expr) => {
        concat!(
            "WITH page AS (",
            $page,
            "), named AS ( \
             SELECT page.entry_key, coalesce( \
                 substring(page.entry_key from '^(?:confirmed:|not-paid:|recovered:)remittance-(.+)-decrease$'), \
                 substring(page.entry_key from '^remittance-(.+)-(?:decrease|increase|refund)$'), \
                 (SELECT min(substring(line.account_owner from '^remittance-(.+)-decrease$')) \
                     FROM ledger_line line WHERE line.entry_key = page.entry_key \
                     AND line.account_type IN ('BANK_TRANSFER_CLEARING', 'PAID_AHEAD_OF_BANK')), \
                 (SELECT substring(change.refunded_request_id from '^remittance-(.+)-decrease$') \
                     FROM wallet_change change WHERE change.request_id = page.entry_key) \
             ) AS remittance_id FROM page \
         ) "
        )
    };
}

pub(super) use named_of;

pub const ENTRIES_AFTER: &str = concat!(
    named_of!(
        "SELECT entry_key FROM ledger_entry \
         WHERE entry_key > coalesce($1::text, '') AND entry_key <= $2::text ORDER BY entry_key LIMIT $3"
    ),
    "SELECT named.entry_key::text, named.remittance_id FROM named ORDER BY named.entry_key"
);

pub const COUNTED_AFTER: &str = concat!(
    named_of!(
        "SELECT entry_key FROM ledger_entry \
         WHERE entry_key > coalesce($1::text, '') AND entry_key <= $2::text"
    ),
    "SELECT count(*), count(named.remittance_id) FROM named"
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldEntry {
    pub key: String,
    pub remittance_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldEntriesRead {
    pub entries: Vec<OldEntry>,
    pub until: Option<String>,
    pub next: Option<String>,
    pub read: usize,
    pub counted: i64,
    pub counted_of_remittances: i64,
    pub watermark: String,
}

pub async fn entries_after(
    pool: &PgPool,
    walk: &Walk,
    cursor_of: impl Fn(&str) -> String,
) -> Result<Option<OldEntriesRead>, StoreFailed> {
    let mut snapshot = snapshot_of(pool).await?;
    let start: WalkStart = sqlx::query_as(WALK_STARTS)
        .bind(&walk.after)
        .bind(&walk.until)
        .fetch_one(&mut *snapshot)
        .await
        .map_err(failed)?;
    if start.ends_before_it_starts {
        return Ok(None);
    }
    let walked: Vec<(String, Option<String>)> = sqlx::query_as(ENTRIES_AFTER)
        .bind(&walk.after)
        .bind(&start.until)
        .bind(walk.size)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let full = i64::try_from(walked.len()).is_ok_and(|read| read == walk.size);
    let next = walked
        .last()
        .filter(|_| full)
        .map(|(last, _)| cursor_of(last));
    let read_to = match &next {
        Some(next) => Some(key_of_cursor(next).ok_or_else(|| {
            tracing::error!(next, "the cursor of the next page cannot be read back");
            StoreFailed
        })?),
        None => start.until.clone(),
    };
    let (counted, counted_of_remittances): (i64, i64) = sqlx::query_as(COUNTED_AFTER)
        .bind(&walk.after)
        .bind(&read_to)
        .fetch_one(&mut *snapshot)
        .await
        .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    Ok(Some(OldEntriesRead {
        read: walked.len(),
        entries: walked
            .into_iter()
            .filter_map(|(key, remittance_id)| {
                Some(OldEntry {
                    key,
                    remittance_id: remittance_id?,
                })
            })
            .collect(),
        until: start.until,
        next,
        counted,
        counted_of_remittances,
        watermark: start.watermark,
    }))
}

pub const ENTRIES_KEPT: &str = "SELECT entry.entry_key, entry.recorded_at, \
     (SELECT count(*) FROM ledger_line line WHERE line.entry_key = entry.entry_key) AS line_count, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = entry.entry_key ORDER BY line_id LIMIT $2) line) AS lines \
     FROM ledger_entry entry WHERE entry.entry_key = ANY($1::text[])";

pub const REFUNDS_KEPT: &str = "SELECT refunded_request_id, request_id FROM wallet_change \
     WHERE refunded_request_id = ANY($1::text[])";

pub const CLAIMS_KEPT: &str = "SELECT debit_request_id::text, status, refund_request_id::text, amount \
     FROM bank_claim WHERE debit_request_id = ANY($1::text[])";

const LEDGER_READ: &str = "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text, \
     (SELECT incarnation::text FROM payout_control)";

#[derive(FromRow)]
struct EntryRow {
    entry_key: String,
    recorded_at: OffsetDateTime,
    line_count: i64,
    lines: Json<Vec<PostedLine>>,
}

#[derive(FromRow)]
struct ClaimRow {
    debit_request_id: String,
    #[sqlx(flatten)]
    claim: ClaimKept,
}

pub async fn entries_named(pool: &PgPool, asked: &[Asked]) -> Result<EntriesNamed, StoreFailed> {
    let debits: Vec<String> = asked.iter().map(Asked::debit).collect();
    let mut snapshot = snapshot_of(pool).await?;
    let (read_at, watermark, incarnation): (OffsetDateTime, String, Option<String>) =
        sqlx::query_as(LEDGER_READ)
            .fetch_one(&mut *snapshot)
            .await
            .map_err(failed)?;
    let refunded_by: BTreeMap<String, String> = sqlx::query_as(REFUNDS_KEPT)
        .bind(&debits)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?
        .into_iter()
        .collect();
    let named: Vec<Vec<(Role, String)>> = asked
        .iter()
        .zip(&debits)
        .map(|(asked, debit)| asked.entries(refunded_by.get(debit)))
        .collect();
    let keys: Vec<&str> = named
        .iter()
        .flatten()
        .map(|(_, key)| key.as_str())
        .collect();
    let rows: Vec<EntryRow> = sqlx::query_as(ENTRIES_KEPT)
        .bind(&keys)
        .bind(MOST_SHOWN)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let claims: Vec<ClaimRow> = sqlx::query_as(CLAIMS_KEPT)
        .bind(&debits)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    let kept: BTreeMap<&str, &EntryRow> = rows
        .iter()
        .map(|row| (row.entry_key.as_str(), row))
        .collect();
    let mut claims: BTreeMap<String, ClaimKept> = claims
        .into_iter()
        .map(|row| (row.debit_request_id, row.claim))
        .collect();
    let remittances = asked
        .iter()
        .zip(&named)
        .zip(&debits)
        .map(|((asked, named), debit)| EntriesOfARemittance {
            id: asked.id.clone(),
            entries: named
                .iter()
                .filter_map(|(role, key)| {
                    let row = kept.get(key.as_str())?;
                    Some(RemittanceEntry {
                        role: *role,
                        key: key.clone(),
                        recorded_at: row.recorded_at,
                        lines: row.lines.0.clone(),
                        line_count: row.line_count,
                        refunds: (*role == Role::RefundByAnother).then(|| debit.clone()),
                    })
                })
                .collect(),
            bank_claim: claims.remove(debit),
        })
        .collect();
    Ok(EntriesNamed {
        remittances,
        read_at,
        watermark,
        incarnation,
    })
}
