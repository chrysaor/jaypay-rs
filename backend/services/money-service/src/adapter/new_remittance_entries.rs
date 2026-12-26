use std::collections::BTreeMap;

use sqlx::PgPool;

use super::{
    new_entries::{self, NewEntries, NotWalked, Walk, entries_between},
    remittance_entries::named_of,
    top_up_entries::failed,
};
use crate::{application::StoreFailed, domain::checkpoint::PostingXid};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRemittanceEntry {
    pub key: String,
    pub posting_xid: PostingXid,
    pub remittance_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesRead {
    pub entries: Vec<NewRemittanceEntry>,
    pub read: usize,
    pub counted: i64,
    pub counted_of_remittances: i64,
    pub walked: NewEntries,
}

pub const WALKED_AMONG: &str = concat!(
    named_of!(
        "SELECT entry.entry_key FROM unnest($1::text[]) AS walked (entry_key) \
         JOIN ledger_entry entry ON entry.entry_key = walked.entry_key"
    ),
    "SELECT named.entry_key::text, named.remittance_id FROM named"
);

pub const COUNTED_BETWEEN: &str = concat!(
    named_of!(concat!(
        "SELECT posted.entry_key FROM (",
        entries_between!(),
        ") posted"
    )),
    "SELECT count(*), count(named.remittance_id) FROM named"
);

pub async fn entries_after(pool: &PgPool, walk: &Walk) -> Result<EntriesRead, NotWalked> {
    let (mut snapshot, mut walked) = new_entries::read(pool, walk).await?;
    let posted = std::mem::take(&mut walked.entries);
    let keys: Vec<&str> = posted.iter().map(|entry| entry.key.as_str()).collect();
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(WALKED_AMONG)
        .bind(&keys)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let (counted, counted_of_remittances): (i64, i64) =
        new_entries::between(COUNTED_BETWEEN, &walked.from, &walked.read_to())
            .fetch_one(&mut *snapshot)
            .await
            .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    let read = posted.len();
    let mut named: BTreeMap<String, Option<String>> = rows.into_iter().collect();
    let mut entries = Vec::new();
    for posted in posted {
        let remittance_id = named.remove(&posted.key).ok_or_else(|| {
            tracing::error!(
                entry_key = posted.key,
                "an entry of the walk is not in the snapshot that read it"
            );
            StoreFailed
        })?;
        if let Some(remittance_id) = remittance_id {
            entries.push(NewRemittanceEntry {
                key: posted.key,
                posting_xid: posted.posting_xid,
                remittance_id,
            });
        }
    }
    Ok(EntriesRead {
        entries,
        read,
        counted,
        counted_of_remittances,
        walked,
    })
}
