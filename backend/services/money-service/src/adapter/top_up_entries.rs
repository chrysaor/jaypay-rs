use std::collections::{BTreeMap, BTreeSet};

use outlast::saga::Saga;
use sqlx::{FromRow, PgPool, types::Json};
use time::OffsetDateTime;

use super::{facts::PostedLine, recharge::Recharge};
use crate::{
    application::StoreFailed,
    domain::{AccountType, CURRENCY, ChangeStatus, Entry},
    ledger::{Command, Recorded},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Agrees,
    Disagrees,
}

impl Kept {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nothing => "NOTHING",
            Self::Agrees => "AGREES",
            Self::Disagrees => "DISAGREES",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUpEntry {
    pub key: String,
    pub request_id: String,
    pub lines: Vec<PostedLine>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUpRecords {
    pub request_id: String,
    pub kept: Kept,
    pub entries: Vec<TopUpEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordsRead {
    pub top_ups: Vec<TopUpRecords>,
    pub read_at: OffsetDateTime,
    pub watermark: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesRead {
    pub entries: Vec<TopUpEntry>,
    pub of_another_flow: usize,
    pub next: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Posting {
    Hold,
    Release,
    Credit,
}

impl TopUpEntry {
    fn is(&self, entry: &Entry) -> bool {
        self.key == entry.key()
            && self.lines.len() == entry.lines().len()
            && entry.lines().iter().all(|expected| {
                self.lines.iter().any(|line| {
                    line.account_type == expected.account.kind.name()
                        && line.account_owner == expected.account.owner
                        && line.currency == CURRENCY
                        && line.amount == expected.amount
                })
            })
    }

    fn moves_a_top_up(&self) -> bool {
        let is = |kind: AccountType, line: &PostedLine| line.account_type == kind.name();
        let any = |found: &dyn Fn(&PostedLine) -> bool| self.lines.iter().any(found);
        any(&|line| is(AccountType::RechargeSuspense, line))
            || (any(&|line| is(AccountType::Bank, line) && line.amount > 0)
                && any(&|line| is(AccountType::Wallet, line) && line.amount < 0))
    }

    fn posting(&self, id: &str, member: &str, amount: i64) -> Option<Posting> {
        [
            (Posting::Credit, Entry::bank_to_wallet(id, member, amount)),
            (Posting::Hold, Entry::recharge_held(id, amount)),
            (
                Posting::Hold,
                Entry::recharge_held_by_the_release_before(id, amount),
            ),
            (Posting::Release, Entry::recharge_released(id, amount)),
            (
                Posting::Release,
                Entry::recharge_released_by_the_release_before(id, amount),
            ),
        ]
        .into_iter()
        .find_map(|(posting, entry)| self.is(&entry).then_some(posting))
    }
}

macro_rules! lines_of {
    ($entry:literal) => {
        concat!(
            "(SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
             SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
             FROM ledger_line WHERE entry_key = ",
            $entry,
            " ORDER BY line_id) line) AS lines"
        )
    };
}

macro_rules! adjusted {
    ($entry:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM ledger_adjustment adjustment JOIN ledger_command command \
             ON command.scope = 'ADJUSTMENT' AND command.business_id = adjustment.entry_key \
             WHERE adjustment.entry_key = ",
            $entry,
            " AND command.operation = 'ADJUSTMENT' AND command.result = 'RECORDED' \
             AND command.entry_keys = ARRAY[adjustment.entry_key]::text[])"
        )
    };
}

const ENTRIES_OF: &str = concat!(
    "WITH asked AS (SELECT unnest($1::text[]) AS request_id), named AS ( \
         SELECT asked.request_id, entry.entry_key FROM asked JOIN ledger_entry entry ON entry.entry_key = asked.request_id \
         WHERE NOT EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = entry.entry_key \
             AND line.account_type = 'RECHARGE_SUSPENSE') \
         UNION SELECT asked.request_id, line.entry_key FROM asked JOIN ledger_line line \
             ON line.account_type = 'RECHARGE_SUSPENSE' AND line.account_owner = asked.request_id \
         UNION SELECT asked.request_id, entry.entry_key FROM asked \
             CROSS JOIN LATERAL (VALUES ('held:' || asked.request_id), ('released:' || asked.request_id)) own (entry_key) \
             JOIN ledger_entry entry ON entry.entry_key = own.entry_key \
     ) \
     SELECT named.entry_key, named.request_id, entry.recorded_at, ",
    lines_of!("named.entry_key"),
    " FROM named JOIN ledger_entry entry ON entry.entry_key = named.entry_key WHERE NOT ",
    adjusted!("named.entry_key"),
    " ORDER BY named.request_id, named.entry_key"
);

const RECORDS_OF: &str = "SELECT asked.request_id, opened.opened_by, change.membership_id::text AS member, \
     change.amount, change.change_type, change.status, command.operation, command.fingerprint, \
     command.fingerprint_version, command.result, command.entry_keys, \
     change.refunded_request_id IS NOT NULL AS refunds_another, \
     EXISTS (SELECT 1 FROM outlast_saga saga WHERE saga.kind = $2 AND saga.id = asked.request_id) AS run_by_a_saga \
     FROM unnest($1::text[]) AS asked (request_id) \
     LEFT JOIN ledger_top_up_opened opened ON opened.request_id = asked.request_id \
     LEFT JOIN wallet_change change ON change.request_id = asked.request_id \
     LEFT JOIN ledger_command command ON command.scope = 'CHANGE' AND command.business_id = asked.request_id \
     ORDER BY asked.request_id";

const ENTRIES_AFTER: &str = concat!(
    "WITH page AS ( \
         SELECT entry_key, recorded_at FROM ledger_entry \
         WHERE entry_key > coalesce($1::text, '') ORDER BY entry_key LIMIT $2 \
     ), shaped AS ( \
         SELECT page.entry_key, page.recorded_at, \
         (SELECT max(account_owner) FROM ledger_line line WHERE line.entry_key = page.entry_key \
             AND line.account_type = 'RECHARGE_SUSPENSE') AS suspense_of, \
         EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = page.entry_key \
             AND line.account_type = 'BANK' AND line.amount > 0) \
         AND EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = page.entry_key \
             AND line.account_type = 'WALLET' AND line.amount < 0) AS from_the_bank \
         FROM page \
     ), named AS ( \
         SELECT entry_key, recorded_at, suspense_of IS NOT NULL OR from_the_bank AS of_a_top_up, \
         coalesce(suspense_of, entry_key) AS request_id FROM shaped \
     ) \
     SELECT named.entry_key, named.recorded_at, named.request_id, named.of_a_top_up, \
     named.of_a_top_up AND (",
    adjusted!("named.entry_key"),
    " OR EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = named.entry_key \
          AND line.account_type = 'WALLET' AND line.entry_key = 'opening:' || line.account_owner) \
      OR EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = named.request_id \
          AND opened.opened_by <> $3) \
      OR (NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = named.request_id) \
          AND EXISTS (SELECT 1 FROM wallet_change change WHERE change.request_id = named.request_id \
          AND change.change_type = 'INCREASE'))) AS of_another_flow, ",
    lines_of!("named.entry_key"),
    " FROM named ORDER BY named.entry_key"
);

#[derive(FromRow)]
struct EntryRow {
    entry_key: String,
    request_id: String,
    recorded_at: OffsetDateTime,
    lines: Json<Vec<PostedLine>>,
}

impl From<EntryRow> for TopUpEntry {
    fn from(row: EntryRow) -> Self {
        Self {
            key: row.entry_key,
            request_id: row.request_id,
            lines: row.lines.0,
            recorded_at: row.recorded_at,
        }
    }
}

#[derive(FromRow)]
struct WalkedRow {
    #[sqlx(flatten)]
    entry: EntryRow,
    of_a_top_up: bool,
    of_another_flow: bool,
}

#[derive(FromRow)]
struct RecordRow {
    request_id: String,
    opened_by: Option<String>,
    member: Option<String>,
    amount: Option<i64>,
    change_type: Option<String>,
    status: Option<String>,
    operation: Option<String>,
    fingerprint: Option<String>,
    fingerprint_version: Option<i16>,
    result: Option<String>,
    entry_keys: Option<Vec<Option<String>>>,
    refunds_another: bool,
    run_by_a_saga: bool,
}

fn carried(result: &str, postings: &[Posting]) -> bool {
    use Posting::{Credit, Hold, Release};
    let is = |status: ChangeStatus| result == status.name();
    match postings {
        [] | [Hold, Release] => is(ChangeStatus::Failed),
        [Credit] | [Hold, Release, Credit] => is(ChangeStatus::Succeeded),
        [Hold] => is(ChangeStatus::RollbackUnconfirmed) || is(ChangeStatus::ChargeRefusedButMoved),
        _ => false,
    }
}

impl RecordRow {
    fn of_another_flow(&self, caller: &str) -> bool {
        self.opened_by.as_deref() != Some(caller)
            && (self.opened_by.is_some() || self.change_type.is_some())
    }

    fn kept(self, caller: &str, entries: &[TopUpEntry]) -> Kept {
        let nothing = self.opened_by.is_none()
            && self.amount.is_none()
            && self.fingerprint.is_none()
            && !self.run_by_a_saga
            && entries.is_empty();
        if nothing {
            Kept::Nothing
        } else if self.agrees(caller, entries) {
            Kept::Agrees
        } else {
            Kept::Disagrees
        }
    }

    fn agrees(self, caller: &str, entries: &[TopUpEntry]) -> bool {
        let (
            Some(member),
            Some(amount),
            Some(status),
            Some(fingerprint),
            Some(fingerprint_version),
            Some(result),
            Some(entry_keys),
        ) = (
            self.member,
            self.amount,
            self.status,
            self.fingerprint,
            self.fingerprint_version,
            self.result,
            self.entry_keys,
        )
        else {
            return false;
        };
        if amount <= 0 || self.refunds_another || self.run_by_a_saga {
            return false;
        }
        let Some(mut postings) = entries
            .iter()
            .map(|entry| entry.posting(&self.request_id, &member, amount))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        postings.sort_unstable();
        let keys: BTreeSet<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        let same_result = status == result && carried(&result, &postings);
        self.opened_by.as_deref() == Some(caller)
            && self.change_type.as_deref() == Some("INCREASE")
            && self.operation.as_deref() == Some("TOP_UP")
            && same_result
            && entry_keys.len() == entries.len()
            && entry_keys
                .iter()
                .map(Option::as_deref)
                .collect::<Option<BTreeSet<_>>>()
                == Some(keys)
            && Command::top_up(&self.request_id, &member, amount).is(&Recorded {
                fingerprint,
                fingerprint_version,
                result,
            }) == Some(true)
    }
}

fn failed(error: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&error);
    StoreFailed
}

pub async fn records_of(
    pool: &PgPool,
    caller: &str,
    request_ids: &[String],
) -> Result<RecordsRead, StoreFailed> {
    let mut snapshot = pool.begin().await.map_err(failed)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *snapshot)
        .await
        .map_err(failed)?;
    let (read_at, watermark): (OffsetDateTime, String) = sqlx::query_as(
        "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text",
    )
    .fetch_one(&mut *snapshot)
    .await
    .map_err(failed)?;
    let records: Vec<RecordRow> = sqlx::query_as(RECORDS_OF)
        .bind(request_ids)
        .bind(Recharge::KIND)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let rows: Vec<EntryRow> = sqlx::query_as(ENTRIES_OF)
        .bind(request_ids)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    snapshot.commit().await.map_err(failed)?;
    let mut entries: BTreeMap<String, Vec<TopUpEntry>> = BTreeMap::new();
    for row in rows {
        entries
            .entry(row.request_id.clone())
            .or_default()
            .push(row.into());
    }
    Ok(RecordsRead {
        top_ups: records
            .into_iter()
            .map(|record| {
                let request_id = record.request_id.clone();
                let of_another_flow = record.of_another_flow(caller);
                let mut entries = entries.remove(&request_id).unwrap_or_default();
                let kept = record.kept(caller, &entries);
                entries.retain(|entry| !of_another_flow && entry.moves_a_top_up());
                TopUpRecords {
                    kept,
                    request_id,
                    entries,
                }
            })
            .collect(),
        read_at,
        watermark,
    })
}

pub async fn entries_after(
    pool: &PgPool,
    caller: &str,
    after: Option<&str>,
    size: i64,
) -> Result<EntriesRead, StoreFailed> {
    let walked: Vec<WalkedRow> = sqlx::query_as(ENTRIES_AFTER)
        .bind(after)
        .bind(size)
        .bind(caller)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    let full = i64::try_from(walked.len()).is_ok_and(|read| read == size);
    let next = full
        .then(|| walked.last().map(|last| last.entry.entry_key.clone()))
        .flatten();
    Ok(EntriesRead {
        of_another_flow: walked.iter().filter(|row| row.of_another_flow).count(),
        entries: walked
            .into_iter()
            .filter(|row| row.of_a_top_up && !row.of_another_flow)
            .map(|row| row.entry.into())
            .collect(),
        next,
    })
}
