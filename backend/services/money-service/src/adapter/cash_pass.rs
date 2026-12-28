use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Metrics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use time::{Date, OffsetDateTime};
use tokio::time::{Instant, sleep, timeout};
use tracing::{info, warn};
use uuid::Uuid;

mod batches;
pub(crate) mod days;
mod entries;
mod inside;
mod lines;
mod pairs;

pub use entries::{Movement, bank_movements};

use super::banking_statements::{Asked, InForce, StatementReads};
use crate::domain::{
    CURRENCY,
    checkpoint::PostingXid,
    statement::{
        self, Controls, ExpectedIssue, Issued, Line, Statement, StatementId,
        intake::{Incomplete, Issue, Kept, Listed, Pinned, Said, Watch, is_the_listed, plan},
        verify_alone,
    },
};

pub const STATEMENT_SOURCE: &str = "pretend-bank";
pub const A_STEP_TAKES_AT_MOST: Duration = Duration::from_secs(15);
pub const STEPS_BETWEEN_TWO_RENEWALS: u64 = 4;
pub const LONGEST_BETWEEN_TWO_RENEWALS: Duration =
    Duration::from_secs(STEPS_BETWEEN_TWO_RENEWALS * A_STEP_TAKES_AT_MOST.as_secs());
pub const CASH_PASS_LEASED_FOR: Duration = Duration::from_secs(180);
pub const THE_LIST_STAYS_FRESH_FOR: time::Duration = time::Duration::hours(26);
pub const WATCHED_DAYS: u32 = 5;
pub const MOST_WATCHED_DAYS: u32 = 31;
pub const MOST_LINES_OF_A_DAY: usize = 50_000;
pub const ENTRIES_OF_A_PAGE: i64 = 1000;
pub const MOST_PAGES_OF_A_LOOK: usize = 20;
pub const MOST_PAIRS_OF_A_LOOK: usize = 5000;
pub const A_JUDGEMENT_READS_AT_ONCE: i64 = 5000;
pub const READS_AGAIN_AFTER: Duration = Duration::from_secs(60);
pub const READS_AGAIN_AT_MOST_AFTER: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug)]
pub struct CashTiming {
    pub leased_for: Duration,
    pub a_step_takes_at_most: Duration,
    pub watch: Watch,
    pub most_lines_of_a_day: usize,
    pub entries_of_a_page: i64,
    pub most_pages_of_a_look: usize,
    pub most_pairs_of_a_look: usize,
    pub a_judgement_reads_at_once: i64,
    pub reads_again_after: Duration,
    pub reads_again_at_most_after: Duration,
}

impl CashTiming {
    pub fn watching(days: u32) -> Self {
        Self {
            leased_for: CASH_PASS_LEASED_FOR,
            a_step_takes_at_most: A_STEP_TAKES_AT_MOST,
            watch: Watch {
                days,
                fresh_for: THE_LIST_STAYS_FRESH_FOR,
            },
            most_lines_of_a_day: MOST_LINES_OF_A_DAY,
            entries_of_a_page: ENTRIES_OF_A_PAGE,
            most_pages_of_a_look: MOST_PAGES_OF_A_LOOK,
            most_pairs_of_a_look: MOST_PAIRS_OF_A_LOOK,
            a_judgement_reads_at_once: A_JUDGEMENT_READS_AT_ONCE,
            reads_again_after: READS_AGAIN_AFTER,
            reads_again_at_most_after: READS_AGAIN_AT_MOST_AFTER,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    Whole {
        pinned: usize,
    },
    Incomplete {
        pinned: usize,
        reason: Incomplete,
        day: Option<Date>,
    },
    Overtaken,
    LeaseLost,
}

#[derive(Clone, Copy, Debug)]
struct Lease(Uuid);

#[derive(Clone, Copy)]
enum Reading {
    NotTried,
    Waited,
    Failed([u8; 32]),
}

enum Step {
    Pinned(usize),
    Seen(Sight),
    NotSeen {
        reason: Incomplete,
        day: Option<Date>,
    },
    Overtaken,
    LeaseLost,
}

fn not_seen(reason: Incomplete, day: Option<Date>) -> Step {
    Step::NotSeen { reason, day }
}

struct Sight {
    stop: Option<(Incomplete, Date)>,
    not_in_force: BTreeSet<Date>,
    reading: Reading,
    start_is_not_the_ledger: Option<Date>,
    account: String,
    read_from: Date,
}

#[derive(Default)]
struct Tried {
    from: Option<Date>,
    failed: BTreeMap<Date, Incomplete>,
    banking_did_not_answer: bool,
}

fn earlier(
    one: Option<(Incomplete, Date)>,
    other: Option<(Incomplete, Date)>,
) -> Option<(Incomplete, Date)> {
    match (one, other) {
        (Some(one), Some(other)) if other.1 < one.1 => Some(other),
        (one, other) => one.or(other),
    }
}

enum Written {
    Pinned { days: usize, refused: Vec<Date> },
    Overtaken,
    LeaseLost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    TheEnd(PostingXid),
    TheMostPages,
}

enum Walked {
    To(Reached),
    LedgerWentBack,
    LeaseLost,
}

enum Matching {
    Done,
    Stopped(Incomplete, Date),
    LedgerWentBack,
    Overtaken,
    LeaseLost,
}

struct Start {
    account: String,
    issue: Issue,
}

struct Known {
    owed_through: Option<Date>,
    settled: Option<Date>,
    stopped_on: Option<Vec<u8>>,
    waits: bool,
    reason: Option<String>,
    day: Option<Date>,
    starts_as_accepted: bool,
}

struct Verified {
    listed: Listed,
    opening: i64,
    closing: i64,
    lines: usize,
    kept_revision: i32,
}

enum Fetched {
    Statement(Box<(InForce, Issued)>),
    Stopped(Incomplete),
    LeaseLost,
}

struct KeptStatement {
    expected: ExpectedIssue,
    issued: Issued,
    zone: BusinessZone,
}

impl KeptStatement {
    fn verified(&self) -> Option<statement::Verified<'_>> {
        verify_alone(STATEMENT_SOURCE, &self.expected, &self.issued, &self.zone)
    }
}

enum ReadAgain {
    Kept(Box<KeptStatement>),
    Stopped(Incomplete),
    LeaseLost,
}

const LEASE: &str = "UPDATE cash_pass SET lease_id = $1, leased_by = $2, \
     leased_until = now() + make_interval(secs => $3) \
     WHERE leased_until IS NULL OR leased_until <= now() RETURNING lease_id";

const RENEW: &str = "UPDATE cash_pass SET leased_until = now() + make_interval(secs => $2) \
     WHERE lease_id = $1 RETURNING lease_id";

const RELEASE: &str = "UPDATE cash_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE lease_id = $1";

const HELD_IN_READ_COMMITTED: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";

const LOCK_NOT_GIVEN: &str = "55P03";

fn waited_too_long_for_a_lock(failure: &sqlx::Error) -> bool {
    failure
        .as_database_error()
        .and_then(|refused| refused.code())
        .as_deref()
        == Some(LOCK_NOT_GIVEN)
}

const HOLD: &str = "SELECT 1 FROM cash_pass WHERE lease_id = $1 FOR UPDATE";

const RECORD: &str = "UPDATE cash_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL, \
     looked_at = now(), incomplete_reason = $2, \
     incomplete_day = CASE WHEN $2::text IS NULL THEN NULL \
       WHEN incomplete_reason = 'START_NOT_THE_LEDGER' THEN $3 \
       ELSE coalesce($3, incomplete_day) END, \
     incomplete_since = CASE WHEN $2::text IS NULL THEN NULL ELSE coalesce(incomplete_since, now()) END, \
     stopped_on = CASE WHEN $5 THEN stopped_on ELSE $4 END, \
     stopped_times = CASE WHEN $5 THEN stopped_times WHEN $4::bytea IS NULL THEN 0 \
       WHEN stopped_on = $4 THEN stopped_times + 1 ELSE 1 END, \
     read_again_at = CASE WHEN $5 THEN read_again_at WHEN $4::bytea IS NULL THEN NULL \
       ELSE now() + make_interval(secs => least($7::double precision, $6::double precision \
         * power(2, CASE WHEN stopped_on = $4 THEN least(stopped_times, 30) ELSE 0 END))) END \
     WHERE lease_id = $1";

const SEEN: &str = "SELECT (SELECT max(day) FROM bank_balance_comparison) AS owed_through, \
       (SELECT max(statement_day) FROM cash_statement_pin \
         WHERE account = $1 AND currency = $2) AS settled, \
       pass.stopped_on, coalesce(pass.read_again_at > now(), false) AS waits, \
       pass.incomplete_reason, pass.incomplete_day, \
       coalesce((SELECT basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
                   - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4] \
                   = genesis.ledger_balance \
                 AND basis.cut_off = genesis.ledger_cut_off \
                 AND basis.watermark = genesis.ledger_watermark \
          FROM cash_genesis genesis JOIN LATERAL ( \
            SELECT total, tail, cut_off, watermark FROM bank_balance_accepted_basis \
            WHERE day = genesis.statement_day ORDER BY number DESC LIMIT 1) basis ON true), false) \
         AS starts_as_accepted \
     FROM cash_pass pass";

const START: &str = "SELECT account, statement_day, revision, document, digest, \
     bank_close AS closing FROM cash_genesis";

const NEWEST_PINS_FROM: &str = "SELECT DISTINCT ON (statement_day) statement_day, revision, document, \
     digest, opening_balance AS opening, closing_balance AS closing FROM cash_statement_pin \
     WHERE account = $1 AND currency = $2 AND statement_day >= $3 \
     ORDER BY statement_day, revision DESC";

const COMPARED_DAYS: &str =
    "SELECT DISTINCT day FROM bank_balance_accepted_basis ORDER BY day DESC LIMIT $1";

const LOCK_DAY: &str = "SELECT pg_advisory_xact_lock(hashtext('cash-statement'), \
     hashtext($1::text || ':' || $2::text || ':' || ($3::date - DATE '2000-01-01')::text))";

const PIN_IN_FORCE: &str = "SELECT statement_day, revision, document, digest, closing_balance AS closing \
     FROM cash_statement_pin WHERE account = $1 AND currency = $2 AND statement_day = $3 \
     ORDER BY revision DESC LIMIT 1";

const NEWEST_PIN_OF_A_DAY: &str = "SELECT revision, digest FROM cash_statement_pin \
     WHERE account = $1 AND currency = $2 AND statement_day = $3 ORDER BY revision DESC LIMIT 1";

const PIN: &str = "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
     document, digest, opening_balance, closing_balance, line_count, listed_at, kept_revision) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING";

const BEGIN: &str = "INSERT INTO cash_genesis (account, currency, source, statement_day, revision, \
     document, digest, bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, \
     ledger_balance, walk_from) \
     SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, basis.basis_id, basis.cut_off, basis.watermark, \
            basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
            - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4], \
            least(basis.watermark, (SELECT min(posting_xid) FROM ledger_entry \
                                    WHERE recorded_at >= basis.cut_off)) \
     FROM (SELECT basis_id, cut_off, watermark, total, tail FROM bank_balance_accepted_basis \
           WHERE day = $4 ORDER BY number DESC LIMIT 1) basis \
     WHERE NOT EXISTS (SELECT 1 FROM ledger_entry \
                       WHERE posting_xid IS NULL AND recorded_at >= basis.cut_off) \
     ON CONFLICT DO NOTHING";

fn issue_of(row: &PgRow) -> Result<Issue, sqlx::Error> {
    let digest: Vec<u8> = row.try_get("digest")?;
    Ok(Issue {
        day: row.try_get("statement_day")?,
        revision: row.try_get("revision")?,
        document: row.try_get("document")?,
        digest: digest
            .try_into()
            .map_err(|_| sqlx::Error::Decode("a digest of another length than 32 bytes".into()))?,
        closing: row.try_get("closing")?,
    })
}

#[derive(Clone)]
pub struct CashPass {
    pool: PgPool,
    banking: StatementReads,
    instance: String,
    timing: CashTiming,
    zone: BusinessZone,
}

impl CashPass {
    pub fn new(
        pool: PgPool,
        banking: StatementReads,
        instance: String,
        timing: CashTiming,
        zone: BusinessZone,
    ) -> Self {
        Self {
            pool,
            banking,
            instance,
            timing,
            zone,
        }
    }

    async fn within<T>(
        &self,
        step: impl Future<Output = Result<T, sqlx::Error>>,
    ) -> Result<T, sqlx::Error> {
        timeout(self.timing.a_step_takes_at_most, step)
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
    }

    async fn while_leased<T>(
        &self,
        steps: impl Future<Output = Result<T, sqlx::Error>>,
    ) -> Result<T, sqlx::Error> {
        timeout(self.timing.leased_for, steps)
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
    }

    async fn asked<T>(&self, ask: impl Future<Output = Asked<T>>) -> Asked<T> {
        timeout(self.timing.a_step_takes_at_most, ask)
            .await
            .unwrap_or(Asked::NotAnswered)
    }

    async fn leased(&self) -> Result<Option<Lease>, sqlx::Error> {
        let lease = Uuid::new_v4();
        let taken = self
            .within(
                sqlx::query(LEASE)
                    .bind(lease)
                    .bind(&self.instance)
                    .bind(self.timing.leased_for.as_secs_f64())
                    .fetch_optional(&self.pool),
            )
            .await;
        match taken {
            Ok(taken) => Ok(taken.map(|_| Lease(lease))),
            Err(failure) if waited_too_long_for_a_lock(&failure) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    async fn renewed(&self, Lease(lease): Lease) -> Result<bool, sqlx::Error> {
        let kept = self
            .within(
                sqlx::query(RENEW)
                    .bind(lease)
                    .bind(self.timing.leased_for.as_secs_f64())
                    .fetch_optional(&self.pool),
            )
            .await?;
        Ok(kept.is_some())
    }

    async fn held(
        &self,
        Lease(lease): Lease,
    ) -> Result<Option<Transaction<'static, Postgres>>, sqlx::Error> {
        let mut transaction = self.pool.begin_with(HELD_IN_READ_COMMITTED).await?;
        let held = sqlx::query(HOLD)
            .bind(lease)
            .fetch_optional(&mut *transaction)
            .await?;
        Ok(held.map(|_| transaction))
    }

    async fn record(
        &self,
        Lease(lease): Lease,
        looked: &Looked,
        reading: Reading,
    ) -> Result<(), sqlx::Error> {
        let (reason, day) = match looked {
            Looked::Whole { .. } => (None, None),
            Looked::Incomplete { reason, day, .. } => (Some(reason.name()), *day),
            Looked::Overtaken => {
                return self
                    .written_past_a_write_that_was_cut_off(|| {
                        sqlx::query(RELEASE).bind(lease).execute(&self.pool)
                    })
                    .await;
            }
            Looked::LeaseLost => return Ok(()),
        };
        let (told, waited) = match reading {
            Reading::Failed(told) if reason.is_some() => (Some(told), false),
            Reading::Waited if reason.is_some() => (None, true),
            _ => (None, false),
        };
        self.written_past_a_write_that_was_cut_off(|| {
            sqlx::query(RECORD)
                .bind(lease)
                .bind(reason)
                .bind(day)
                .bind(told.as_ref().map(<[u8; 32]>::as_slice))
                .bind(waited)
                .bind(self.timing.reads_again_after.as_secs_f64())
                .bind(self.timing.reads_again_at_most_after.as_secs_f64())
                .execute(&self.pool)
        })
        .await
    }

    async fn written_past_a_write_that_was_cut_off<W, T>(
        &self,
        write: impl Fn() -> W,
    ) -> Result<(), sqlx::Error>
    where
        W: Future<Output = Result<T, sqlx::Error>>,
    {
        let gives_up_at = Instant::now() + self.timing.a_step_takes_at_most;
        loop {
            match self.within(write()).await {
                Err(failure)
                    if waited_too_long_for_a_lock(&failure) && Instant::now() < gives_up_at => {}
                written => return written.map(|_| ()),
            }
        }
    }

    pub async fn turn(&self) -> Result<Option<Looked>, sqlx::Error> {
        let Some(lease) = self.leased().await? else {
            return Ok(None);
        };
        let (looked, reading) = self.looked(lease).await;
        self.record(lease, &looked, reading).await?;
        Ok(Some(looked))
    }

    pub async fn turn_every(self, every: Duration) {
        loop {
            match self.turn().await {
                Ok(Some(Looked::Incomplete { reason, day, .. })) => warn!(
                    reason = reason.name(),
                    day = day.map(|day| day.to_string()),
                    "The statements of the bank are not verified"
                ),
                Ok(_) => {}
                Err(failure) => {
                    warn!(error = %failure, "Could not look at the statements of the bank");
                }
            }
            sleep(every).await;
        }
    }

    async fn looked(&self, lease: Lease) -> (Looked, Reading) {
        let mut walked = None;
        let (pinned, sight) = match self.statements_looked_at(lease, &mut walked).await {
            Ok(seen) => seen,
            Err(not_seen) => return (not_seen, Reading::NotTried),
        };
        let Sight {
            stop,
            mut not_in_force,
            reading,
            start_is_not_the_ledger,
            account,
            read_from,
        } = sight;
        let mut every_item_looked_at_through = None;
        let matching = match self
            .matched(
                lease,
                &mut not_in_force,
                walked,
                &mut every_item_looked_at_through,
            )
            .await
        {
            Ok(Matching::Done) => None,
            Ok(Matching::Overtaken) => return (Looked::Overtaken, reading),
            Ok(Matching::LeaseLost) => return (Looked::LeaseLost, reading),
            Ok(Matching::Stopped(reason, day)) => Some((reason, Some(day))),
            Ok(Matching::LedgerWentBack) => Some((Incomplete::LedgerWentBack, None)),
            Err(failure) => {
                jaypay_common::database::noted(&failure);
                warn!(error = %failure, "The store of the matching of the bank failed");
                Some((Incomplete::StoreFailed, None))
            }
        };
        let stop = match matching {
            Some((reason, None)) => Some((reason, None)),
            Some((reason, Some(day))) => {
                earlier(stop, Some((reason, day))).map(|(reason, day)| (reason, Some(day)))
            }
            None => stop.map(|(reason, day)| (reason, Some(day))),
        }
        .or(start_is_not_the_ledger.map(|day| (Incomplete::StartNotTheLedger, Some(day))));
        let judges_before = match stop {
            None => Some(None),
            Some((_, Some(day))) if start_is_not_the_ledger.is_none() => Some(Some(day)),
            Some(_) => None,
        };
        let stop = match judges_before.zip(every_item_looked_at_through) {
            None => stop,
            Some((before, walked_through)) => match self
                .while_leased(self.days_judged(lease, &account, read_from, before, walked_through))
                .await
            {
                Ok(Some(_)) => stop,
                Ok(None) => return (Looked::LeaseLost, reading),
                Err(failure) => {
                    jaypay_common::database::noted(&failure);
                    warn!(error = %failure, "The store of the results of the days failed");
                    stop.or(Some((Incomplete::StoreFailed, None)))
                }
            },
        };
        let looked = match stop {
            Some((reason, day)) => Looked::Incomplete {
                pinned,
                reason,
                day,
            },
            None => Looked::Whole { pinned },
        };
        (looked, reading)
    }

    async fn matched(
        &self,
        lease: Lease,
        not_in_force: &mut BTreeSet<Date>,
        walked: Option<Reached>,
        every_item_looked_at_through: &mut Option<PostingXid>,
    ) -> Result<Matching, sqlx::Error> {
        let Some(start) = self.start().await? else {
            return Ok(Matching::Done);
        };
        let taken = self.lines_taken(lease, &start, not_in_force).await?;
        if !matches!(walked, Some(Reached::TheEnd(_)))
            || matches!(taken, Matching::Overtaken | Matching::LeaseLost)
        {
            return Ok(taken);
        }
        let walked_through = match self.entries_walked(lease).await? {
            Walked::To(Reached::TheEnd(through)) => through,
            Walked::To(Reached::TheMostPages) => return Ok(taken),
            Walked::LedgerWentBack => return Ok(Matching::LedgerWentBack),
            Walked::LeaseLost => return Ok(Matching::LeaseLost),
        };
        let stop_of = |matching: &Matching| match matching {
            Matching::Stopped(reason, day) => Some((*reason, *day)),
            _ => None,
        };
        if !self.batches_named(lease, &start).await? {
            return Ok(Matching::LeaseLost);
        }
        let mut left_some = false;
        let not_read_again = match self
            .inside_paired(lease, &start, not_in_force, &mut left_some)
            .await?
        {
            paired @ (Matching::Done | Matching::Stopped(..)) => stop_of(&paired),
            stopped => return Ok(stopped),
        };
        let matched = self
            .pairs_matched(lease, &start, not_in_force, &mut left_some)
            .await?;
        if !matches!(matched, Matching::Done | Matching::Stopped(..)) {
            return Ok(matched);
        }
        *every_item_looked_at_through = (!left_some).then_some(walked_through);
        let stop = earlier(earlier(stop_of(&taken), not_read_again), stop_of(&matched));
        Ok(stop.map_or(Matching::Done, |(reason, day)| {
            Matching::Stopped(reason, day)
        }))
    }

    async fn statements_looked_at(
        &self,
        lease: Lease,
        walked: &mut Option<Reached>,
    ) -> Result<(usize, Sight), Looked> {
        let mut pinned = 0;
        let mut tried = Tried::default();
        loop {
            let step = match self.step(lease, walked, &mut tried).await {
                Ok(step) => step,
                Err(failure) => {
                    jaypay_common::database::noted(&failure);
                    warn!(error = %failure, "The store of the statements of the bank failed");
                    not_seen(Incomplete::StoreFailed, None)
                }
            };
            match step {
                Step::Pinned(days) => pinned += days,
                Step::Seen(sight) => return Ok((pinned, sight)),
                Step::NotSeen { reason, day } => {
                    return Err(Looked::Incomplete {
                        pinned,
                        reason,
                        day,
                    });
                }
                Step::Overtaken => return Err(Looked::Overtaken),
                Step::LeaseLost => return Err(Looked::LeaseLost),
            }
        }
    }

    async fn step(
        &self,
        lease: Lease,
        walked: &mut Option<Reached>,
        tried: &mut Tried,
    ) -> Result<Step, sqlx::Error> {
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Some(start) = self.start().await? else {
            return self.begin(lease).await;
        };
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let watch = &self.timing.watch;
        let seen = self.seen(&start.account).await?;
        if walked.is_none() {
            match self.entries_walked(lease).await? {
                Walked::To(reached) => *walked = Some(reached),
                Walked::LedgerWentBack => {
                    return Ok(not_seen(Incomplete::LedgerWentBack, None));
                }
                Walked::LeaseLost => return Ok(Step::LeaseLost),
            }
            if !self.renewed(lease).await? {
                return Ok(Step::LeaseLost);
            }
        }
        let stopped_before = seen
            .reason
            .as_deref()
            .and_then(Incomplete::named)
            .filter(|reason| *reason != Incomplete::StartNotTheLedger)
            .zip(seen.day);
        let from = *tried.from.get_or_insert_with(|| {
            watch.kept_from(
                start.issue.day,
                seen.settled.unwrap_or(start.issue.day),
                stopped_before.map(|(_, day)| day),
            )
        });
        let pins = self
            .newest_pins_from(&start.account, from.previous_day().unwrap_or(from))
            .await?;
        let to = OffsetDateTime::now_utc()
            .date()
            .next_day()
            .unwrap_or(Date::MAX);
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Asked::Answered(list) = self.asked(self.issues(from, to)).await else {
            return Ok(not_seen(Incomplete::BankingDidNotAnswer, None));
        };
        if list.account != start.account {
            return Ok(not_seen(Incomplete::ChainNotVerified, None));
        }
        let said = Said {
            listed: &list.issues,
            disputed: &list.disputed,
            owed_through: seen.owed_through,
        };
        let kept = Kept { from, pins: &pins };
        let plan = plan(&start.issue, kept, said, watch, OffsetDateTime::now_utc());
        let told = said.told(&start.issue);
        let not_read: BTreeSet<Date> = plan.read.iter().map(|listed| listed.issue.day).collect();
        let first_not_read = not_read.first().copied();
        let stopped_at_or_before_them = stopped_before.filter(|(reason, day)| {
            !matches!(reason, Incomplete::StoreFailed | Incomplete::LedgerWentBack)
                && first_not_read.is_some_and(|first| *day <= first)
        });
        let waits = tried.failed.is_empty()
            && seen.waits
            && seen.stopped_on.as_deref() == Some(told.as_slice())
            && stopped_at_or_before_them.is_some();
        let days = plan.next(
            &tried.failed.keys().copied().collect(),
            watch.days_at_once(),
        );
        if waits || days.is_empty() || tried.banking_did_not_answer {
            let failed = if waits {
                stopped_at_or_before_them
            } else {
                tried
                    .failed
                    .iter()
                    .find(|(day, _)| not_read.contains(day))
                    .map(|(day, why)| (*why, *day))
            };
            let reading = match (waits, failed) {
                (true, _) => Reading::Waited,
                (false, Some(_)) => Reading::Failed(told),
                (false, None) => Reading::NotTried,
            };
            let mut not_in_force = not_read;
            not_in_force.extend(plan.held.keys());
            return Ok(Step::Seen(Sight {
                stop: earlier(plan.stop(), failed),
                not_in_force,
                reading,
                start_is_not_the_ledger: (!seen.starts_as_accepted).then_some(start.issue.day),
                account: start.account,
                read_from: from,
            }));
        }
        let mut verified = Vec::with_capacity(days.len());
        for listed in &days {
            let day = listed.issue.day;
            let (head, issued) = match self.fetched(lease, &start.account, &listed.issue).await? {
                Fetched::Statement(statement) => *statement,
                Fetched::Stopped(why) => {
                    tried.failed.insert(day, why);
                    if why == Incomplete::BankingDidNotAnswer {
                        tried.banking_did_not_answer = true;
                        break;
                    }
                    continue;
                }
                Fetched::LeaseLost => return Ok(Step::LeaseLost),
            };
            let (account, issue) = (start.account.clone(), listed.issue.clone());
            let zone = self.zone.clone();
            let is_the_listed = tokio::task::spawn_blocking(move || {
                is_the_listed(STATEMENT_SOURCE, &account, &issue, &issued, &zone)
            })
            .await
            .unwrap_or(false);
            if !is_the_listed {
                tried.failed.insert(day, Incomplete::ChainNotVerified);
                continue;
            }
            verified.push(Verified {
                listed: listed.clone(),
                opening: head.opening,
                closing: head.closing,
                lines: head.line_count,
                kept_revision: head.revision,
            });
        }
        if verified.is_empty() {
            return Ok(Step::Pinned(0));
        }
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        match self.within(self.pin(lease, &start, &verified)).await? {
            Written::Pinned { days, refused } => {
                for day in refused {
                    tried.failed.insert(day, Incomplete::ChainNotVerified);
                }
                info!(days, "Verified and pinned statements of the bank");
                Ok(Step::Pinned(days))
            }
            Written::Overtaken => Ok(Step::Overtaken),
            Written::LeaseLost => Ok(Step::LeaseLost),
        }
    }

    async fn seen(&self, account: &str) -> Result<Known, sqlx::Error> {
        let row = self
            .within(
                sqlx::query(SEEN)
                    .bind(account)
                    .bind(CURRENCY)
                    .fetch_one(&self.pool),
            )
            .await?;
        Ok(Known {
            owed_through: row.try_get("owed_through")?,
            settled: row.try_get("settled")?,
            stopped_on: row.try_get("stopped_on")?,
            waits: row.try_get("waits")?,
            reason: row.try_get("incomplete_reason")?,
            day: row.try_get("incomplete_day")?,
            starts_as_accepted: row.try_get("starts_as_accepted")?,
        })
    }

    async fn issues(&self, from: Date, to: Date) -> Asked<super::banking_statements::IssueList> {
        match self.banking.issues(from, to).await {
            Some(list) => Asked::Answered(list),
            None => Asked::NotAnswered,
        }
    }

    async fn start(&self) -> Result<Option<Start>, sqlx::Error> {
        let row = self
            .within(sqlx::query(START).fetch_optional(&self.pool))
            .await?;
        row.map(|row| {
            Ok(Start {
                account: row.try_get("account")?,
                issue: issue_of(&row)?,
            })
        })
        .transpose()
    }

    async fn newest_pins_from(
        &self,
        account: &str,
        from: Date,
    ) -> Result<Vec<Pinned>, sqlx::Error> {
        let rows = self
            .within(
                sqlx::query(NEWEST_PINS_FROM)
                    .bind(account)
                    .bind(CURRENCY)
                    .bind(from)
                    .fetch_all(&self.pool),
            )
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Pinned {
                    issue: issue_of(row)?,
                    opening: row.try_get("opening")?,
                })
            })
            .collect()
    }

    async fn kept_issue(&self, start: &Start, day: Date) -> Result<Option<Issue>, sqlx::Error> {
        if day == start.issue.day {
            return Ok(Some(start.issue.clone()));
        }
        self.within(
            sqlx::query(PIN_IN_FORCE)
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(day)
                .fetch_optional(&self.pool),
        )
        .await?
        .map(|row| issue_of(&row))
        .transpose()
    }

    async fn read_again(
        &self,
        lease: Lease,
        start: &Start,
        issue: &Issue,
    ) -> Result<ReadAgain, sqlx::Error> {
        let issued = match self.fetched(lease, &start.account, issue).await? {
            Fetched::Statement(statement) => statement.1,
            Fetched::Stopped(why) => return Ok(ReadAgain::Stopped(why)),
            Fetched::LeaseLost => return Ok(ReadAgain::LeaseLost),
        };
        let kept = KeptStatement {
            expected: ExpectedIssue {
                id: issued.statement.id.clone(),
                document: issue.document.clone(),
                digest: issue.digest,
            },
            issued,
            zone: self.zone.clone(),
        };
        Ok(if kept.verified().is_some() {
            ReadAgain::Kept(Box::new(kept))
        } else {
            ReadAgain::Stopped(Incomplete::ChainNotVerified)
        })
    }

    async fn begin(&self, lease: Lease) -> Result<Step, sqlx::Error> {
        let most = i64::try_from(self.timing.watch.days_at_once()).unwrap_or(i64::MAX);
        let compared: Vec<Date> = self
            .within(
                sqlx::query_scalar(COMPARED_DAYS)
                    .bind(most)
                    .fetch_all(&self.pool),
            )
            .await?;
        let (Some(newest), Some(oldest)) = (compared.first(), compared.last()) else {
            return Ok(not_seen(Incomplete::NoAnchor, None));
        };
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Asked::Answered(list) = self.asked(self.issues(*oldest, *newest)).await else {
            return Ok(not_seen(Incomplete::BankingDidNotAnswer, None));
        };
        let Some(listed) = list
            .issues
            .iter()
            .filter(|listed| compared.contains(&listed.issue.day))
            .max_by_key(|listed| listed.issue.day)
        else {
            return Ok(not_seen(Incomplete::NoAnchor, None));
        };
        let day = listed.issue.day;
        if OffsetDateTime::now_utc() - listed.listed_at > self.timing.watch.fresh_for {
            return Ok(not_seen(Incomplete::ListIsStale, Some(day)));
        }
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let begun = self
            .within(async {
                let Some(mut transaction) = self.held(lease).await? else {
                    return Ok(false);
                };
                sqlx::query(BEGIN)
                    .bind(&list.account)
                    .bind(CURRENCY)
                    .bind(STATEMENT_SOURCE)
                    .bind(day)
                    .bind(listed.issue.revision)
                    .bind(&listed.issue.document)
                    .bind(listed.issue.digest.as_slice())
                    .bind(listed.issue.closing)
                    .bind(listed.listed_at)
                    .execute(&mut *transaction)
                    .await?;
                transaction.commit().await?;
                Ok(true)
            })
            .await?;
        if !begun {
            return Ok(Step::LeaseLost);
        }
        if self.start().await?.is_none() {
            return Ok(not_seen(Incomplete::NoAnchor, Some(day)));
        }
        info!(%day, "The statements of the bank are matched to the ledger from the close of this day on");
        Ok(Step::Pinned(0))
    }

    async fn fetched(
        &self,
        lease: Lease,
        account: &str,
        listed: &Issue,
    ) -> Result<Fetched, sqlx::Error> {
        if !self.renewed(lease).await? {
            return Ok(Fetched::LeaseLost);
        }
        let head = match self.asked(self.banking.in_force(listed.day)).await {
            Asked::Answered(head) => head,
            Asked::NotKept => return Ok(Fetched::Stopped(Incomplete::StatementNotKept)),
            Asked::NotAnswered => return Ok(Fetched::Stopped(Incomplete::BankingDidNotAnswer)),
        };
        if head.account != account
            || head.day != listed.day
            || head.document != listed.document
            || head.sequence != listed.revision
        {
            return Ok(Fetched::Stopped(Incomplete::StatementNotKept));
        }
        if head.line_count > self.timing.most_lines_of_a_day {
            return Ok(Fetched::Stopped(Incomplete::StatementTooLarge));
        }
        let id = StatementId {
            account: account.to_owned(),
            currency: CURRENCY.to_owned(),
            day: listed.day,
            revision: listed.revision,
        };
        let mut lines = Vec::with_capacity(head.line_count);
        let mut after: Option<String> = None;
        loop {
            if !self.renewed(lease).await? {
                return Ok(Fetched::LeaseLost);
            }
            let page = match self
                .asked(
                    self.banking
                        .lines_in_force(listed.day, head.revision, after.as_deref()),
                )
                .await
            {
                Asked::Answered(page) => page,
                Asked::NotKept => return Ok(Fetched::Stopped(Incomplete::StatementNotKept)),
                Asked::NotAnswered => {
                    return Ok(Fetched::Stopped(Incomplete::BankingDidNotAnswer));
                }
            };
            let nothing_more = page.lines.is_empty();
            lines.extend(page.lines.into_iter().map(|line| Line {
                source: id.clone(),
                transaction_number: line.transaction_number,
                request_id: line.request_id,
                amount: line.amount,
                booked_at: line.booked_at,
            }));
            if lines.len() > head.line_count {
                return Ok(Fetched::Stopped(Incomplete::ChainNotVerified));
            }
            match page.next_after {
                Some(next) if !nothing_more => after = Some(next),
                Some(_) => return Ok(Fetched::Stopped(Incomplete::ChainNotVerified)),
                None => break,
            }
        }
        let issued = Issued {
            source: STATEMENT_SOURCE.to_owned(),
            document: head.document.clone(),
            controls: Controls {
                id: id.clone(),
                count: head.line_count,
                credits: head.credits,
                debits: head.debits,
            },
            statement: Statement {
                id,
                opening: head.opening,
                closing: head.closing,
                lines,
            },
        };
        Ok(Fetched::Statement(Box::new((head, issued))))
    }

    async fn pin(
        &self,
        lease: Lease,
        start: &Start,
        days: &[Verified],
    ) -> Result<Written, sqlx::Error> {
        let Some(mut transaction) = self.held(lease).await? else {
            return Ok(Written::LeaseLost);
        };
        for verified in days {
            lock_day(&mut transaction, &start.account, verified.listed.issue.day).await?;
        }
        let mut pinned = 0;
        let mut refused = Vec::new();
        for verified in days {
            let issue = &verified.listed.issue;
            match newest_pin(&mut transaction, &start.account, issue.day).await? {
                Some((revision, _)) if revision > issue.revision => return Ok(Written::Overtaken),
                Some((revision, _)) if revision == issue.revision => continue,
                _ => {}
            }
            let added = sqlx::query(PIN)
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(issue.day)
                .bind(issue.revision)
                .bind(STATEMENT_SOURCE)
                .bind(&issue.document)
                .bind(issue.digest.as_slice())
                .bind(verified.opening)
                .bind(verified.closing)
                .bind(i64::try_from(verified.lines).unwrap_or(i64::MAX))
                .bind(verified.listed.listed_at)
                .bind(verified.kept_revision)
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            if added == 0 {
                refused.push(issue.day);
            } else {
                pinned += 1;
            }
        }
        transaction.commit().await?;
        Ok(Written::Pinned {
            days: pinned,
            refused,
        })
    }
}

pub(super) async fn lock_day(
    connection: &mut PgConnection,
    account: &str,
    day: Date,
) -> Result<(), sqlx::Error> {
    sqlx::query(LOCK_DAY)
        .bind(account)
        .bind(CURRENCY)
        .bind(day)
        .execute(connection)
        .await?;
    Ok(())
}

pub(super) async fn newest_pin(
    connection: &mut PgConnection,
    account: &str,
    day: Date,
) -> Result<Option<(i32, [u8; 32])>, sqlx::Error> {
    let row: Option<(i32, Vec<u8>)> = sqlx::query_as(NEWEST_PIN_OF_A_DAY)
        .bind(account)
        .bind(CURRENCY)
        .bind(day)
        .fetch_optional(connection)
        .await?;
    row.map(|(revision, digest)| {
        let digest = digest
            .try_into()
            .map_err(|_| sqlx::Error::Decode("a digest of another length than 32 bytes".into()))?;
        Ok((revision, digest))
    })
    .transpose()
}

#[derive(Clone, Debug, PartialEq)]
struct Seen {
    reason: Option<String>,
    incomplete_seconds: f64,
    looked_at_seconds: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct CashPassGauges(Arc<Mutex<Option<Seen>>>);

impl CashPassGauges {
    pub fn register(metrics: &Metrics) -> Self {
        let gauges = Self::default();
        metrics.collect(gauges.clone());
        gauges
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let row = sqlx::query(
            "SELECT incomplete_reason, \
             coalesce(EXTRACT(EPOCH FROM now() - incomplete_since), 0)::double precision AS incomplete_seconds, \
             EXTRACT(EPOCH FROM looked_at)::double precision AS looked_at_seconds FROM cash_pass",
        )
        .fetch_one(pool)
        .await?;
        let seen = Seen {
            reason: row.try_get("incomplete_reason")?,
            incomplete_seconds: row.try_get("incomplete_seconds")?,
            looked_at_seconds: row.try_get("looked_at_seconds")?,
        };
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(seen);
        Ok(())
    }

    pub async fn read_every(self, pool: PgPool, every: Duration) {
        loop {
            if let Err(failure) = self.read(&pool).await {
                warn!(error = %failure, "Could not read the state of the pass over the statements of the bank");
            }
            sleep(every).await;
        }
    }
}

impl Collector for CashPassGauges {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some(seen) = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return Ok(());
        };
        {
            let mut family = encoder.encode_descriptor(
                "jaypay_cash_source_incomplete_seconds",
                "Seconds for which the statements of the bank have not been verified up to the newest listed day, under the reason that holds now; 0 under every other reason and when they are verified",
                None,
                MetricType::Gauge,
            )?;
            for reason in Incomplete::ALL {
                let seconds = if seen.reason.as_deref() == Some(reason.name()) {
                    seen.incomplete_seconds.max(0.0)
                } else {
                    0.0
                };
                ConstGauge::new(seconds)
                    .encode(family.encode_family(&[("reason", reason.name())])?)?;
            }
        }
        if let Some(looked_at) = seen.looked_at_seconds {
            ConstGauge::new(looked_at).encode(encoder.encode_descriptor(
                "jaypay_cash_pass_looked_timestamp_seconds",
                "When an instance last looked at the list of the statements of the bank and recorded what it found, in seconds since 1970",
                None,
                MetricType::Gauge,
            )?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lease_outlasts_three_of_the_longest_times_between_two_renewals() {
        assert_eq!(LONGEST_BETWEEN_TWO_RENEWALS, Duration::from_secs(60));
        assert!(CASH_PASS_LEASED_FOR >= 3 * LONGEST_BETWEEN_TWO_RENEWALS);
    }

    #[test]
    fn a_step_has_the_time_of_one_statement_and_one_wait_for_a_connection() {
        assert!(
            A_STEP_TAKES_AT_MOST
                >= jaypay_common::database::STATEMENT + jaypay_common::database::POOL_WAIT
        );
    }
}
