use sqlx::{
    FromRow, PgConnection, PgPool, Postgres, Transaction,
    postgres::{PgArguments, PgRow},
    query::QueryAs,
};
use time::OffsetDateTime;

use super::{
    cursor::{cursor_of, key_of_cursor},
    top_up_entries::{failed, snapshot_of},
};
use crate::{application::StoreFailed, domain::checkpoint::PostingXid};

const BETWEEN_THE_ID_AND_THE_KEY: char = '.';

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    transaction: PostingXid,
    entry_key: Option<String>,
}

impl Place {
    pub fn before(transaction: PostingXid) -> Self {
        Self {
            transaction,
            entry_key: None,
        }
    }

    pub fn behind(transaction: PostingXid, entry_key: &str) -> Self {
        Self {
            transaction,
            entry_key: Some(entry_key.to_owned()),
        }
    }

    pub fn named(text: &str) -> Option<Self> {
        let place = match text.split_once(BETWEEN_THE_ID_AND_THE_KEY) {
            Some((transaction, key)) => {
                Self::behind(PostingXid::named(transaction)?, &key_of_cursor(key)?)
            }
            None => Self::before(PostingXid::named(text)?),
        };
        (place.text() == text).then_some(place)
    }

    pub fn text(&self) -> String {
        let transaction = self.transaction.text();
        match &self.entry_key {
            Some(key) => format!(
                "{transaction}{BETWEEN_THE_ID_AND_THE_KEY}{}",
                cursor_of(key)
            ),
            None => transaction,
        }
    }

    pub fn before_a_transaction(self) -> Option<PostingXid> {
        self.entry_key.is_none().then_some(self.transaction)
    }

    fn is_past(&self, until: PostingXid) -> bool {
        self.transaction > until || (self.transaction == until && self.entry_key.is_some())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Walk {
    pub after: Option<Place>,
    pub until: Option<PostingXid>,
    pub size: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotWalked {
    EndsBeforeItStarts,
    LedgerWentBack,
    StoreFailed,
}

impl From<StoreFailed> for NotWalked {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEntry {
    pub key: String,
    pub posting_xid: PostingXid,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEntries {
    pub entries: Vec<NewEntry>,
    pub from: Place,
    pub until: PostingXid,
    pub next: Option<Place>,
    pub watermark: PostingXid,
    pub incarnation: Option<String>,
    pub some_have_no_transaction_id: bool,
}

impl NewEntries {
    pub fn read_to(&self) -> Place {
        self.next
            .clone()
            .unwrap_or_else(|| Place::before(self.until))
    }
}

const FINISHED_ALSO_AFTER_A_CRASH: &str = "SELECT pg_snapshot_xmin(pg_current_snapshot())::text, \
     set_config('synchronous_commit', 'on', true), \
     pg_logical_emit_message(true, 'jaypay.ledger.walk', '')::text";

const LEDGER_AS_IT_IS: &str = "SELECT (SELECT incarnation::text FROM payout_control) AS incarnation, \
     coalesce((SELECT posting_xid FROM ledger_entry WHERE posting_xid IS NOT NULL \
         ORDER BY posting_xid DESC LIMIT 1) >= pg_snapshot_xmax(seen), false) AS has_ids_never_given, \
     coalesce((SELECT posting_xid IS NULL FROM ledger_entry \
         ORDER BY posting_xid DESC NULLS FIRST LIMIT 1), false) AS some_have_no_transaction_id \
     FROM pg_current_snapshot() seen";

const ENTRIES_AFTER: &str = "SELECT entry.entry_key, entry.posting_xid::text AS posting_xid, entry.recorded_at \
     FROM ledger_entry entry \
     WHERE entry.posting_xid >= $1::text::xid8 AND entry.posting_xid < $3::text::xid8 \
     AND (entry.posting_xid > $1::text::xid8 OR $2::text IS NULL OR entry.entry_key > $2::text) \
     ORDER BY entry.posting_xid, entry.entry_key LIMIT $4";

macro_rules! entries_between {
    () => {
        "SELECT entry.entry_key FROM ledger_entry entry \
         WHERE entry.posting_xid BETWEEN $1::text::xid8 AND $3::text::xid8 \
         AND NOT (entry.posting_xid = $1::text::xid8 AND coalesce(entry.entry_key <= $2::text, false)) \
         AND NOT (entry.posting_xid = $3::text::xid8 AND coalesce(entry.entry_key > $4::text, true))"
    };
}
pub(super) use entries_between;

#[derive(FromRow)]
struct LedgerRow {
    incarnation: Option<String>,
    has_ids_never_given: bool,
    some_have_no_transaction_id: bool,
}

#[derive(FromRow)]
struct EntryRow {
    entry_key: String,
    posting_xid: String,
    recorded_at: OffsetDateTime,
}

fn transaction_id(text: &str) -> Result<PostingXid, StoreFailed> {
    PostingXid::named(text).ok_or(StoreFailed)
}

async fn finished_also_after_a_crash(pool: &PgPool) -> Result<PostingXid, StoreFailed> {
    let mut written = pool.begin().await.map_err(failed)?;
    let (watermark, _, _): (String, String, String) = sqlx::query_as(FINISHED_ALSO_AFTER_A_CRASH)
        .fetch_one(&mut *written)
        .await
        .map_err(failed)?;
    written.commit().await.map_err(failed)?;
    transaction_id(&watermark)
}

pub async fn read(
    pool: &PgPool,
    walk: &Walk,
) -> Result<(Transaction<'static, Postgres>, NewEntries), NotWalked> {
    let from = walk
        .after
        .clone()
        .unwrap_or_else(|| Place::before(PostingXid::new(0)));
    if walk.until.is_some_and(|until| from.is_past(until)) {
        return Err(NotWalked::EndsBeforeItStarts);
    }
    let watermark = finished_also_after_a_crash(pool).await?;
    let until = walk.until.unwrap_or(watermark);
    let mut snapshot = snapshot_of(pool).await?;
    let ledger: LedgerRow = sqlx::query_as(LEDGER_AS_IT_IS)
        .fetch_one(&mut *snapshot)
        .await
        .map_err(failed)?;
    if ledger.has_ids_never_given || until > watermark || from.is_past(watermark) {
        tracing::warn!(
            after = from.text(),
            until = until.text(),
            watermark = watermark.text(),
            has_ids_never_given = ledger.has_ids_never_given,
            "A walk of the new entries is refused, because the ledger is behind the transaction ids it names"
        );
        return Err(NotWalked::LedgerWentBack);
    }
    let rows: Vec<EntryRow> = sqlx::query_as(ENTRIES_AFTER)
        .bind(from.transaction.text())
        .bind(&from.entry_key)
        .bind(until.text())
        .bind(walk.size)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let entries = rows
        .into_iter()
        .map(|row| {
            Ok(NewEntry {
                posting_xid: transaction_id(&row.posting_xid)?,
                key: row.entry_key,
                recorded_at: row.recorded_at,
            })
        })
        .collect::<Result<Vec<_>, StoreFailed>>()?;
    let full = i64::try_from(entries.len()).is_ok_and(|read| read == walk.size);
    let walked = NewEntries {
        next: entries
            .last()
            .filter(|_| full)
            .map(|last| Place::behind(last.posting_xid, &last.key)),
        entries,
        from,
        until,
        watermark,
        incarnation: ledger.incarnation,
        some_have_no_transaction_id: ledger.some_have_no_transaction_id,
    };
    Ok((snapshot, walked))
}

pub fn between<Counts>(
    counts_between: &'static str,
    from: &Place,
    to: &Place,
) -> QueryAs<'static, Postgres, Counts, PgArguments>
where
    Counts: for<'row> FromRow<'row, PgRow>,
{
    sqlx::query_as(counts_between)
        .bind(from.transaction.text())
        .bind(from.entry_key.clone())
        .bind(to.transaction.text())
        .bind(to.entry_key.clone())
}

pub async fn counted(
    snapshot: &mut PgConnection,
    counts_between: &'static str,
    from: &Place,
    to: &Place,
) -> Result<(i64, i64, i64), StoreFailed> {
    between(counts_between, from, to)
        .fetch_one(snapshot)
        .await
        .map_err(failed)
}
