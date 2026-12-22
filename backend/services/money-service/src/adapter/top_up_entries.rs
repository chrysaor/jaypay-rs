use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use jaypay_common::database::Database;
use outlast::saga::Saga;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, Transaction, types::Json};
use time::OffsetDateTime;

use super::{facts::PostedLine, recharge::Recharge};
use crate::{
    domain::{CURRENCY, ChangeStatus, Entry},
    ledger::{Command, Recorded},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controls {
    pub generation: u64,
    pub watermark: u64,
    pub cutoff: OffsetDateTime,
    pub credited: i128,
    pub held: i128,
    pub digests: BTreeMap<String, [u8; 32]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUpEntry {
    pub key: String,
    pub request_id: String,
    pub lines: Vec<PostedLine>,
    pub recorded_at: OffsetDateTime,
}

pub struct Reader {
    transaction: Transaction<'static, Postgres>,
    controls: Controls,
    found: Vec<(String, String)>,
    left_out: i64,
    page_size: usize,
}

pub struct Snapshot {
    pub controls: Controls,
    pub entries: Vec<TopUpEntry>,
    pub left_out: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NotTaken {
    Bounds,
    Store,
    TooMany,
    Unreadable(String),
    TopUp(String),
    PagesDiffer,
}

impl fmt::Display for NotTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bounds => f.write_str("a snapshot needs a generation, a limit and a page"),
            Self::Store => f.write_str("the ledger did not answer"),
            Self::TooMany => f.write_str("there are more top-ups or entries than the limit"),
            Self::Unreadable(key) => write!(f, "the entry {key} cannot be told apart or dated"),
            Self::TopUp(id) => write!(f, "the records of the top-up {id} disagree"),
            Self::PagesDiffer => f.write_str("the pages of the entries differ from their controls"),
        }
    }
}

impl std::error::Error for NotTaken {}

impl From<sqlx::Error> for NotTaken {
    fn from(error: sqlx::Error) -> Self {
        jaypay_common::database::noted(&error);
        Self::Store
    }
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

    fn owed_to(&self, account: &str) -> i128 {
        self.lines
            .iter()
            .filter(|line| line.account_type == account && line.currency == CURRENCY)
            .map(|line| -i128::from(line.amount))
            .sum()
    }

    pub fn digest(&self) -> [u8; 32] {
        fn text(hash: &mut Sha256, value: &str) {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }

        let mut hash = Sha256::new();
        hash.update(b"jaypay.ledger-top-up.v1\0");
        text(&mut hash, &self.key);
        text(&mut hash, &self.request_id);
        hash.update(self.recorded_at.unix_timestamp_nanos().to_be_bytes());
        let mut lines: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                (
                    &line.account_type,
                    &line.account_owner,
                    &line.currency,
                    line.amount,
                )
            })
            .collect();
        lines.sort_unstable();
        for (account, owner, currency, amount) in lines {
            text(&mut hash, account);
            text(&mut hash, owner);
            text(&mut hash, currency);
            hash.update(amount.to_be_bytes());
        }
        hash.finalize().into()
    }
}

impl Controls {
    fn of(
        generation: u64,
        watermark: u64,
        cutoff: OffsetDateTime,
        entries: &[TopUpEntry],
    ) -> Result<Self, NotTaken> {
        let mut controls = Self {
            generation,
            watermark,
            cutoff,
            credited: 0,
            held: 0,
            digests: BTreeMap::new(),
        };
        for entry in entries {
            if entry.recorded_at >= cutoff
                || controls
                    .digests
                    .insert(entry.key.clone(), entry.digest())
                    .is_some()
            {
                return Err(NotTaken::Unreadable(entry.key.clone()));
            }
            controls.credited += entry.owed_to("WALLET");
            controls.held += entry.owed_to("RECHARGE_SUSPENSE");
        }
        Ok(controls)
    }
}

macro_rules! candidates {
    () => {
        "WITH named AS ( \
             SELECT entry_key, coalesce(max(account_owner) FILTER (WHERE account_type = 'RECHARGE_SUSPENSE'), entry_key) AS request_id \
             FROM ledger_line GROUP BY entry_key \
             HAVING bool_or(account_type = 'RECHARGE_SUSPENSE') \
             OR (bool_or(account_type = 'BANK' AND amount > 0) AND bool_or(account_type = 'WALLET' AND amount < 0)) \
             UNION SELECT entry.entry_key, entry.entry_key FROM ledger_entry entry \
             JOIN ledger_top_up_opened opened ON opened.request_id = entry.entry_key \
             WHERE NOT EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = entry.entry_key \
                 AND line.account_type = 'RECHARGE_SUSPENSE') \
         ), judged AS ( \
             SELECT named.entry_key, named.request_id, \
             EXISTS (SELECT 1 FROM ledger_adjustment adjustment JOIN ledger_command command \
                 ON command.scope = 'ADJUSTMENT' AND command.business_id = adjustment.entry_key \
                 WHERE adjustment.entry_key = named.entry_key AND command.operation = 'ADJUSTMENT' \
                 AND command.result = 'RECORDED' AND command.entry_keys = ARRAY[adjustment.entry_key]::text[]) \
             OR EXISTS (SELECT 1 FROM ledger_line line WHERE line.entry_key = named.entry_key \
                 AND line.account_type = 'WALLET' AND line.entry_key = 'opening:' || line.account_owner) \
             OR (NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = named.request_id) \
                 AND EXISTS (SELECT 1 FROM wallet_change change WHERE change.request_id = named.request_id \
                 AND change.change_type = 'INCREASE')) AS of_another_flow \
             FROM named \
         ) "
    };
}

const LEFT_OUT: &str = concat!(
    candidates!(),
    "SELECT count(*) FROM judged WHERE of_another_flow"
);

const ENTRIES: &str = concat!(
    candidates!(),
    "SELECT judged.entry_key, judged.request_id, entry.recorded_at, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = judged.entry_key ORDER BY line_id) line) AS lines \
     FROM judged JOIN ledger_entry entry ON entry.entry_key = judged.entry_key \
     WHERE NOT judged.of_another_flow ORDER BY judged.entry_key LIMIT $1"
);

const PAGE: &str = "SELECT found.entry_key, found.request_id, entry.recorded_at, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = found.entry_key ORDER BY line_id) line) AS lines \
     FROM unnest($1::text[], $2::text[]) AS found (entry_key, request_id) \
     JOIN ledger_entry entry ON entry.entry_key = found.entry_key ORDER BY found.entry_key";

const OPENED: &str = "SELECT opened.request_id, opened.opened_by, change.membership_id::text AS member, \
     change.amount, change.change_type, change.status, command.operation, command.fingerprint, \
     command.fingerprint_version, command.result, command.entry_keys, \
     change.refunded_request_id IS NOT NULL AS refunds_another, \
     EXISTS (SELECT 1 FROM outlast_saga saga WHERE saga.kind = $2 AND saga.id = opened.request_id) AS run_by_a_saga \
     FROM ledger_top_up_opened opened \
     LEFT JOIN wallet_change change ON change.request_id = opened.request_id \
     LEFT JOIN ledger_command command ON command.scope = 'CHANGE' AND command.business_id = opened.request_id \
     ORDER BY opened.request_id LIMIT $1";

const COMMAND_OF_NOTHING: &str = "SELECT business_id FROM ledger_command command \
     WHERE scope = 'CHANGE' AND operation = 'TOP_UP' \
     AND NOT EXISTS (SELECT 1 FROM wallet_change WHERE request_id = command.business_id) LIMIT 1";

#[derive(FromRow)]
struct EntryRow {
    entry_key: String,
    request_id: String,
    recorded_at: OffsetDateTime,
    lines: Json<Vec<PostedLine>>,
}

#[derive(FromRow)]
struct Opened {
    request_id: String,
    opened_by: String,
    member: Option<String>,
    amount: Option<i64>,
    change_type: Option<String>,
    status: Option<String>,
    operation: Option<String>,
    fingerprint: Option<String>,
    fingerprint_version: Option<i16>,
    result: Option<String>,
    entry_keys: Option<Vec<String>>,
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

impl Opened {
    fn agrees(self, caller: &str, entries: &[&TopUpEntry]) -> bool {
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
        self.opened_by == caller
            && self.change_type.as_deref() == Some("INCREASE")
            && self.operation.as_deref() == Some("TOP_UP")
            && same_result
            && entry_keys.len() == entries.len()
            && entry_keys
                .iter()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                == keys
            && Command::top_up(&self.request_id, &member, amount).is(&Recorded {
                fingerprint,
                fingerprint_version,
                result,
            }) == Some(true)
    }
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

pub async fn begin(
    database: &Database,
    caller: &str,
    generation: u64,
    limit: u32,
    page_size: u32,
) -> Result<Reader, NotTaken> {
    if generation == 0 || limit == 0 || page_size == 0 {
        return Err(NotTaken::Bounds);
    }
    let most = usize::try_from(limit).map_err(|_| NotTaken::Bounds)?;
    let mut transaction = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *transaction)
        .await?;
    let (cutoff, horizon): (OffsetDateTime, String) = sqlx::query_as(
        "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text",
    )
    .fetch_one(&mut *transaction)
    .await?;
    let watermark = horizon.parse().map_err(|_| NotTaken::Store)?;
    let entries: Vec<TopUpEntry> = sqlx::query_as::<_, EntryRow>(ENTRIES)
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *transaction)
        .await?
        .into_iter()
        .map(TopUpEntry::from)
        .collect();
    let opened: Vec<Opened> = sqlx::query_as(OPENED)
        .bind(i64::from(limit) + 1)
        .bind(Recharge::KIND)
        .fetch_all(&mut *transaction)
        .await?;
    if entries.len() > most || opened.len() > most {
        return Err(NotTaken::TooMany);
    }
    let controls = Controls::of(generation, watermark, cutoff, &entries)?;
    let mut posted: BTreeMap<&str, Vec<&TopUpEntry>> = BTreeMap::new();
    for entry in &entries {
        posted.entry(&entry.request_id).or_default().push(entry);
    }
    for top_up in opened {
        let id = top_up.request_id.clone();
        let of_it = posted.remove(id.as_str()).unwrap_or_default();
        if !top_up.agrees(caller, &of_it) {
            return Err(NotTaken::TopUp(id));
        }
    }
    let astray: Option<String> = sqlx::query_scalar(COMMAND_OF_NOTHING)
        .fetch_optional(&mut *transaction)
        .await?;
    if let Some(id) = astray {
        return Err(NotTaken::TopUp(id));
    }
    let left_out = sqlx::query_scalar(LEFT_OUT)
        .fetch_one(&mut *transaction)
        .await?;
    Ok(Reader {
        transaction,
        controls,
        found: entries
            .into_iter()
            .map(|entry| (entry.key, entry.request_id))
            .collect(),
        left_out,
        page_size: usize::try_from(page_size).map_err(|_| NotTaken::Bounds)?,
    })
}

impl Reader {
    pub async fn finish(mut self) -> Result<Snapshot, NotTaken> {
        let mut entries: Vec<TopUpEntry> = Vec::with_capacity(self.found.len());
        for page in self.found.chunks(self.page_size) {
            let (keys, ids): (Vec<&str>, Vec<&str>) = page
                .iter()
                .map(|(key, id)| (key.as_str(), id.as_str()))
                .unzip();
            let rows = sqlx::query_as::<_, EntryRow>(PAGE)
                .bind(keys)
                .bind(ids)
                .fetch_all(&mut *self.transaction)
                .await?;
            entries.extend(rows.into_iter().map(TopUpEntry::from));
        }
        let read = Controls::of(
            self.controls.generation,
            self.controls.watermark,
            self.controls.cutoff,
            &entries,
        )?;
        if read != self.controls {
            return Err(NotTaken::PagesDiffer);
        }
        self.transaction.commit().await?;
        Ok(Snapshot {
            controls: self.controls,
            entries,
            left_out: self.left_out,
        })
    }
}
