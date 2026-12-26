use std::collections::BTreeMap;

use sqlx::PgPool;
use time::OffsetDateTime;

use super::{
    cursor::LONGEST_ENTRY_KEY,
    new_entries::{self, NewEntries, NotWalked, Walk, entries_between},
    top_up_entries::{
        TopUpEntry, WalkedRow, adjusted, counted_of, failed, lines_of, named_of, of_another_flow,
        snapshot_of, walked_of,
    },
};
use crate::{application::StoreFailed, domain::checkpoint::PostingXid};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTopUpEntry {
    pub entry: TopUpEntry,
    pub posting_xid: PostingXid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesRead {
    pub entries: Vec<NewTopUpEntry>,
    pub of_another_flow: usize,
    pub read: usize,
    pub counted: i64,
    pub counted_of_top_ups: i64,
    pub walked: NewEntries,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesOfARequest {
    pub request_id: String,
    pub entries: Vec<TopUpEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesNamed {
    pub top_ups: Vec<EntriesOfARequest>,
    pub read_at: OffsetDateTime,
    pub watermark: String,
    pub incarnation: Option<String>,
}

pub const WALKED_AMONG: &str = walked_of!(
    "SELECT entry.entry_key, entry.recorded_at FROM unnest($1::text[]) AS walked (entry_key) \
     JOIN ledger_entry entry ON entry.entry_key = walked.entry_key",
    "$2"
);

pub const COUNTED_BETWEEN: &str = counted_of!(
    concat!(
        "SELECT posted.entry_key, NULL::timestamptz AS recorded_at FROM (",
        entries_between!(),
        ") posted"
    ),
    "$5"
);

pub const NAMED_BY: &str = concat!(
    walked_of!(
        "SELECT entry_key, recorded_at FROM ledger_entry WHERE entry_key = ANY($1::text[]) \
         UNION SELECT entry.entry_key, entry.recorded_at FROM ledger_line line \
         JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
         WHERE line.account_type = 'RECHARGE_SUSPENSE' AND line.account_owner = ANY($1::text[])",
        "$2"
    ),
    " WHERE named.request_id = ANY($1::text[]) ORDER BY named.entry_key"
);

const LEDGER_READ: &str = "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text, \
     (SELECT incarnation::text FROM payout_control)";

pub fn a_walk_can_name(request_id: &str) -> bool {
    !request_id.contains('\0') && request_id.chars().count() <= LONGEST_ENTRY_KEY
}

pub async fn entries_after(
    pool: &PgPool,
    caller: &str,
    walk: &Walk,
) -> Result<EntriesRead, NotWalked> {
    let (mut snapshot, mut walked) = new_entries::read(pool, walk).await?;
    let posted = std::mem::take(&mut walked.entries);
    let keys: Vec<&str> = posted.iter().map(|entry| entry.key.as_str()).collect();
    let rows: Vec<WalkedRow> = sqlx::query_as(WALKED_AMONG)
        .bind(&keys)
        .bind(caller)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let (counted, counted_of_top_ups): (i64, i64) =
        new_entries::between(COUNTED_BETWEEN, &walked.from, &walked.read_to())
            .bind(caller)
            .fetch_one(&mut *snapshot)
            .await
            .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    let read = posted.len();
    let of_another_flow = rows.iter().filter(|row| row.of_another_flow).count();
    let mut named: BTreeMap<String, WalkedRow> = rows
        .into_iter()
        .map(|row| (row.key().to_owned(), row))
        .collect();
    let mut entries = Vec::new();
    for posted in posted {
        let row = named.remove(&posted.key).ok_or_else(|| {
            tracing::error!(
                entry_key = posted.key,
                "an entry of the walk is not in the snapshot that read it"
            );
            StoreFailed
        })?;
        if let Some(entry) = row.told() {
            entries.push(NewTopUpEntry {
                entry,
                posting_xid: posted.posting_xid,
            });
        }
    }
    Ok(EntriesRead {
        entries,
        of_another_flow,
        read,
        counted,
        counted_of_top_ups,
        walked,
    })
}

pub async fn entries_named(
    pool: &PgPool,
    caller: &str,
    request_ids: &[String],
) -> Result<EntriesNamed, StoreFailed> {
    let mut snapshot = snapshot_of(pool).await?;
    let (read_at, watermark, incarnation): (OffsetDateTime, String, Option<String>) =
        sqlx::query_as(LEDGER_READ)
            .fetch_one(&mut *snapshot)
            .await
            .map_err(failed)?;
    let rows: Vec<WalkedRow> = sqlx::query_as(NAMED_BY)
        .bind(request_ids)
        .bind(caller)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    let mut named: BTreeMap<String, Vec<TopUpEntry>> = BTreeMap::new();
    for entry in rows.into_iter().filter_map(WalkedRow::told) {
        named
            .entry(entry.request_id.clone())
            .or_default()
            .push(entry);
    }
    Ok(EntriesNamed {
        top_ups: request_ids
            .iter()
            .map(|request_id| EntriesOfARequest {
                entries: named.remove(request_id).unwrap_or_default(),
                request_id: request_id.clone(),
            })
            .collect(),
        read_at,
        watermark,
        incarnation,
    })
}
