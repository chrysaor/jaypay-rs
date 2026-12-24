use std::{
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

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

mod entries;
mod lines;
mod pairs;

pub use entries::{Movement, bank_movements};

use super::banking_statements::{Asked, InForce, StatementReads};
use crate::domain::{
    CURRENCY,
    statement::{
        self, Anchor, Controls, ExpectedIssue, Issued, Line, PriorClose, Statement, StatementId,
        intake::{
            FINAL_DAYS_ASKED_AGAIN, Following, Incomplete, Issue, Kept, Listed, Pinned, Plan, Said,
            Watch, plan, start_among,
        },
        verify_chain,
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
    Settled,
    Stopped {
        pinned: usize,
        reason: Incomplete,
        day: Option<Date>,
        reading: Reading,
    },
    Overtaken,
    LeaseLost,
}

fn stopped(reason: Incomplete, day: Option<Date>) -> Step {
    Step::Stopped {
        pinned: 0,
        reason,
        day,
        reading: Reading::NotTried,
    }
}

enum Written {
    Pinned { days: usize, refused: Option<Date> },
    Overtaken,
    LeaseLost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    TheEnd,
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
    generation: i32,
    account: String,
    issue: Issue,
    first_day: Date,
}

struct Known {
    owed_through: Option<Date>,
    settled: Option<Date>,
    pinned_through: Option<Date>,
    stopped_on: Option<Vec<u8>>,
    waits: bool,
    reason: Option<String>,
    day: Option<Date>,
    starts_as_accepted: bool,
    ledger_day: Date,
}

struct Verified {
    listed: Listed,
    opening: i64,
    closing: i64,
    lines: usize,
}

enum Fetched {
    Statement(Box<(InForce, Issued)>),
    Stopped(Incomplete),
    LeaseLost,
}

struct KeptStatement {
    anchor: Anchor,
    expected: ExpectedIssue,
    issued: Issued,
}

impl KeptStatement {
    fn verified(&self) -> Option<statement::Verified<'_>> {
        verify_chain(
            STATEMENT_SOURCE,
            &self.expected.id,
            Some(&self.anchor),
            std::slice::from_ref(&self.expected),
            std::slice::from_ref(&self.issued),
        )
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
     looked_at = now(), incomplete_reason = $2, incomplete_day = $3, \
     incomplete_since = CASE WHEN $2::text IS NULL THEN NULL ELSE coalesce(incomplete_since, now()) END, \
     stopped_on = CASE WHEN $5 THEN stopped_on ELSE $4 END, \
     stopped_times = CASE WHEN $5 THEN stopped_times WHEN $4::bytea IS NULL THEN 0 \
       WHEN stopped_on = $4 THEN stopped_times + 1 ELSE 1 END, \
     read_again_at = CASE WHEN $5 THEN read_again_at WHEN $4::bytea IS NULL THEN NULL \
       ELSE now() + make_interval(secs => least($7::double precision, $6::double precision \
         * power(2, CASE WHEN stopped_on = $4 THEN least(stopped_times, 30) ELSE 0 END))) END \
     WHERE lease_id = $1";

pub(super) const PINNED_THROUGH: &str = "(SELECT max(statement_day) FROM cash_statement_pin \
       WHERE generation >= (SELECT max(generation) FROM cash_genesis \
         WHERE stopped_for IS DISTINCT FROM 'START_NOT_THE_LEDGER'))";

pub(super) const LEDGER_OF_THE_START: &str = "SELECT counted.day AS ledger_day, basis.basis_id, \
       basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
       - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4] AS accepted, \
       basis.cut_off = genesis.ledger_cut_off AND basis.watermark = genesis.ledger_watermark \
         AS same_boundary, \
       genesis.ledger_balance AS kept \
     FROM (SELECT * FROM cash_genesis ORDER BY generation DESC LIMIT 1) genesis \
     JOIN bank_balance_accepted_basis counted ON counted.basis_id = genesis.basis_id \
     JOIN LATERAL (SELECT basis_id, total, tail, cut_off, watermark FROM bank_balance_accepted_basis \
       WHERE day = counted.day ORDER BY number DESC LIMIT 1) basis ON true";

fn seen() -> String {
    format!(
        "SELECT (SELECT max(day) FROM bank_balance_comparison) AS owed_through, \
           (SELECT max(statement_day) FROM cash_statement_pin \
             WHERE account = $1 AND currency = $2) AS settled, \
           {PINNED_THROUGH} AS pinned_through, \
           pass.stopped_on, coalesce(pass.read_again_at > now(), false) AS waits, \
           pass.incomplete_reason, pass.incomplete_day, \
           ledger.accepted = ledger.kept AND ledger.same_boundary AS starts_as_accepted, \
           ledger.ledger_day \
         FROM cash_pass pass CROSS JOIN ({LEDGER_OF_THE_START}) ledger"
    )
}

const START: &str = "SELECT generation, account, statement_day, revision, document, digest, \
     bank_close AS closing, \
     (SELECT statement_day FROM cash_genesis ORDER BY generation LIMIT 1) AS first_day \
     FROM cash_genesis ORDER BY generation DESC LIMIT 1";

const NEWEST_PINS_FROM: &str = "SELECT DISTINCT ON (statement_day) statement_day, revision, document, \
     digest, opening_balance AS opening, closing_balance AS closing FROM cash_statement_pin \
     WHERE account = $1 AND currency = $2 AND statement_day >= $3 \
     ORDER BY statement_day, revision DESC";

const COMPARED_DAYS: &str = "SELECT (SELECT max(day) FROM bank_balance_comparison) AS owed_through, \
       array(SELECT DISTINCT day FROM bank_balance_accepted_basis \
         WHERE day >= (SELECT max(day) FROM bank_balance_accepted_basis) - $1::integer \
         ORDER BY day) AS compared";

const STARTS_UNDER: &str = "SELECT generation FROM cash_genesis ORDER BY generation DESC LIMIT 1";

const LOCK_DAY: &str = "SELECT pg_advisory_xact_lock(hashtext('cash-statement'), \
     hashtext($1::text || ':' || $2::text || ':' || ($3::date - DATE '2000-01-01')::text))";

pub(super) const KEPT_OF_A_DAY: &str = "SELECT statement_day, revision, document, digest, closing FROM ( \
       SELECT statement_day, revision, document, digest, closing_balance AS closing, true AS pinned \
       FROM cash_statement_pin WHERE account = $1 AND currency = $2 AND statement_day = $3 \
       UNION ALL \
       SELECT statement_day, revision, document, digest, bank_close, false \
       FROM cash_genesis WHERE account = $1 AND currency = $2 AND statement_day = $3) kept \
     ORDER BY pinned DESC, revision DESC LIMIT 1";

const NEWEST_PIN_OF_A_DAY: &str = "SELECT revision, digest FROM cash_statement_pin \
     WHERE account = $1 AND currency = $2 AND statement_day = $3 ORDER BY revision DESC LIMIT 1";

const PIN: &str = "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
     document, digest, opening_balance, closing_balance, line_count, listed_at, generation) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING";

const BEGIN: &str = "INSERT INTO cash_genesis (generation, account, currency, source, statement_day, \
     revision, document, digest, bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, \
     ledger_balance, walk_from) \
     SELECT 1, $1, $2, $3, $4, $5, $6, $7, $8, $9, basis.basis_id, basis.cut_off, basis.watermark, \
            basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
            - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4], \
            least(basis.watermark, (SELECT min(posting_xid) FROM ledger_entry \
                                    WHERE recorded_at >= basis.cut_off)) \
     FROM (SELECT basis_id, cut_off, watermark, total, tail FROM bank_balance_accepted_basis \
           WHERE day = $4 ORDER BY number DESC LIMIT 1) basis \
     WHERE NOT EXISTS (SELECT 1 FROM ledger_entry \
                       WHERE posting_xid IS NULL AND recorded_at >= basis.cut_off) \
     ON CONFLICT DO NOTHING";

pub(super) fn issue_of(row: &PgRow) -> Result<Issue, sqlx::Error> {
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
}

impl CashPass {
    pub fn new(
        pool: PgPool,
        banking: StatementReads,
        instance: String,
        timing: CashTiming,
    ) -> Self {
        Self {
            pool,
            banking,
            instance,
            timing,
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
        let (looked, reading) = self.statements_looked_at(lease, &mut walked).await;
        let trusted = match looked {
            Looked::Whole { .. } => Date::MAX,
            Looked::Incomplete { day: Some(day), .. } => day,
            _ => return (looked, reading),
        };
        let stop = match self.matched(lease, trusted, walked).await {
            Ok(Matching::Done) => return (looked, reading),
            Ok(Matching::Overtaken) => return (Looked::Overtaken, reading),
            Ok(Matching::LeaseLost) => return (Looked::LeaseLost, reading),
            Ok(Matching::Stopped(reason, day)) => (reason, Some(day)),
            Ok(Matching::LedgerWentBack) => (Incomplete::LedgerWentBack, None),
            Err(failure) => {
                jaypay_common::database::noted(&failure);
                warn!(error = %failure, "The store of the matching of the bank failed");
                (Incomplete::StoreFailed, None)
            }
        };
        match looked {
            Looked::Whole { pinned } => {
                let (reason, day) = stop;
                let looked = Looked::Incomplete {
                    pinned,
                    reason,
                    day,
                };
                (looked, reading)
            }
            looked => (looked, reading),
        }
    }

    async fn matched(
        &self,
        lease: Lease,
        before: Date,
        walked: Option<Reached>,
    ) -> Result<Matching, sqlx::Error> {
        let Some(start) = self.start().await? else {
            return Ok(Matching::Done);
        };
        let taken = self.lines_taken(lease, &start, before).await?;
        if walked != Some(Reached::TheEnd)
            || matches!(taken, Matching::Overtaken | Matching::LeaseLost)
        {
            return Ok(taken);
        }
        match self.entries_walked(lease).await? {
            Walked::To(Reached::TheEnd) => {}
            Walked::To(Reached::TheMostPages) => return Ok(taken),
            Walked::LedgerWentBack => return Ok(Matching::LedgerWentBack),
            Walked::LeaseLost => return Ok(Matching::LeaseLost),
        }
        match taken {
            Matching::Done => self.pairs_matched(lease, &start, before).await,
            Matching::Stopped(reason, day) => {
                Ok(match self.pairs_matched(lease, &start, day).await? {
                    Matching::Done | Matching::Stopped(..) => Matching::Stopped(reason, day),
                    stopped => stopped,
                })
            }
            stopped => Ok(stopped),
        }
    }

    async fn statements_looked_at(
        &self,
        lease: Lease,
        walked: &mut Option<Reached>,
    ) -> (Looked, Reading) {
        let mut pinned = 0;
        loop {
            let step = match self.step(lease, walked).await {
                Ok(step) => step,
                Err(failure) => {
                    jaypay_common::database::noted(&failure);
                    warn!(error = %failure, "The store of the statements of the bank failed");
                    stopped(Incomplete::StoreFailed, None)
                }
            };
            match step {
                Step::Pinned(days) => pinned += days,
                Step::Settled => return (Looked::Whole { pinned }, Reading::NotTried),
                Step::Stopped {
                    pinned: days,
                    reason,
                    day,
                    reading,
                } => {
                    let looked = Looked::Incomplete {
                        pinned: pinned + days,
                        reason,
                        day,
                    };
                    return (looked, reading);
                }
                Step::Overtaken => return (Looked::Overtaken, Reading::NotTried),
                Step::LeaseLost => return (Looked::LeaseLost, Reading::NotTried),
            }
        }
    }

    async fn step(&self, lease: Lease, walked: &mut Option<Reached>) -> Result<Step, sqlx::Error> {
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
        if !seen.starts_as_accepted {
            return Ok(stopped(
                Incomplete::StartNotTheLedger,
                Some(seen.ledger_day),
            ));
        }
        if walked.is_none() {
            match self.entries_walked(lease).await? {
                Walked::To(reached) => *walked = Some(reached),
                Walked::LedgerWentBack => {
                    return Ok(stopped(Incomplete::LedgerWentBack, None));
                }
                Walked::LeaseLost => return Ok(Step::LeaseLost),
            }
            if !self.renewed(lease).await? {
                return Ok(Step::LeaseLost);
            }
        }
        let from = watch.kept_from(start.issue.day, seen.settled.unwrap_or(start.issue.day));
        let pins = self.newest_pins_from(&start.account, from).await?;
        let to = OffsetDateTime::now_utc()
            .date()
            .next_day()
            .unwrap_or(Date::MAX);
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Asked::Answered(list) = self.asked(self.issues(from, to)).await else {
            return Ok(stopped(Incomplete::BankingDidNotAnswer, None));
        };
        if list.account != start.account {
            return Ok(stopped(Incomplete::ChainNotVerified, None));
        }
        let said = Said {
            listed: &list.issues,
            disputed: &list.disputed,
            owed_through: seen.owed_through,
        };
        let kept = Kept {
            from,
            pins: &pins,
            pinned_through: seen.pinned_through,
        };
        let (anchor, days) = match plan(&start.issue, kept, said, watch, OffsetDateTime::now_utc())
        {
            Plan::NothingNew => return Ok(Step::Settled),
            Plan::Incomplete(reason, day) => return Ok(stopped(reason, Some(day))),
            Plan::Verify { anchor, days } => (anchor, days),
        };
        let told = said.told(&anchor);
        let failed_before = seen.reason.as_deref().and_then(Incomplete::named);
        if let (true, Some(reason)) = (
            seen.waits && seen.stopped_on.as_deref() == Some(told.as_slice()),
            failed_before,
        ) {
            return Ok(Step::Stopped {
                pinned: 0,
                reason,
                day: seen.day,
                reading: Reading::Waited,
            });
        }
        let mut following = Following::from(STATEMENT_SOURCE, &start.account, &anchor);
        let mut verified = Vec::with_capacity(days.len());
        let mut reason = None;
        for listed in &days {
            let (head, issued) = match self.fetched(lease, &start.account, &listed.issue).await? {
                Fetched::Statement(statement) => *statement,
                Fetched::Stopped(why) => {
                    reason = Some(why);
                    break;
                }
                Fetched::LeaseLost => return Ok(Step::LeaseLost),
            };
            let (before, issue) = (following.take(), listed.issue.clone());
            following = tokio::task::spawn_blocking(move || {
                before.and_then(|before| before.followed_by(&issue, &issued))
            })
            .await
            .unwrap_or(None);
            if following.is_none() {
                reason = Some(Incomplete::ChainNotVerified);
                break;
            }
            verified.push(Verified {
                listed: listed.clone(),
                opening: head.opening,
                closing: head.closing,
                lines: head.line_count,
            });
        }
        let mut stopped_at = days.get(verified.len()).map(|listed| listed.issue.day);
        let mut pinned = 0;
        if !verified.is_empty() {
            if !self.renewed(lease).await? {
                return Ok(Step::LeaseLost);
            }
            match self
                .within(self.pin(lease, &start, &anchor, &verified))
                .await?
            {
                Written::Pinned { days, refused } => {
                    pinned = days;
                    if let Some(refused) = refused {
                        reason = Some(Incomplete::ChainNotVerified);
                        stopped_at = Some(refused);
                    }
                }
                Written::Overtaken => return Ok(Step::Overtaken),
                Written::LeaseLost => return Ok(Step::LeaseLost),
            }
        }
        Ok(match reason {
            Some(reason) => Step::Stopped {
                pinned,
                reason,
                day: stopped_at,
                reading: Reading::Failed(told),
            },
            None => {
                info!(days = pinned, "Verified and pinned statements of the bank");
                Step::Pinned(pinned)
            }
        })
    }

    async fn seen(&self, account: &str) -> Result<Known, sqlx::Error> {
        let row = self
            .within(
                sqlx::query(sqlx::AssertSqlSafe(seen()))
                    .bind(account)
                    .bind(CURRENCY)
                    .fetch_one(&self.pool),
            )
            .await?;
        Ok(Known {
            owed_through: row.try_get("owed_through")?,
            settled: row.try_get("settled")?,
            pinned_through: row.try_get("pinned_through")?,
            stopped_on: row.try_get("stopped_on")?,
            waits: row.try_get("waits")?,
            reason: row.try_get("incomplete_reason")?,
            day: row.try_get("incomplete_day")?,
            starts_as_accepted: row.try_get("starts_as_accepted")?,
            ledger_day: row.try_get("ledger_day")?,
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
                generation: row.try_get("generation")?,
                account: row.try_get("account")?,
                issue: issue_of(&row)?,
                first_day: row.try_get("first_day")?,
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
        self.within(
            sqlx::query(KEPT_OF_A_DAY)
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
        let before = match issue.day.previous_day() {
            Some(day) => self.kept_issue(start, day).await?,
            None => None,
        };
        let Some(before) = before else {
            return Ok(ReadAgain::Stopped(Incomplete::ChainNotVerified));
        };
        let issued = match self.fetched(lease, &start.account, issue).await? {
            Fetched::Statement(statement) => statement.1,
            Fetched::Stopped(why) => return Ok(ReadAgain::Stopped(why)),
            Fetched::LeaseLost => return Ok(ReadAgain::LeaseLost),
        };
        let kept = KeptStatement {
            anchor: Anchor {
                source: STATEMENT_SOURCE.to_owned(),
                reference: before.document,
                close: PriorClose {
                    account: start.account.clone(),
                    currency: CURRENCY.to_owned(),
                    day: before.day,
                    balance: before.closing,
                },
            },
            expected: ExpectedIssue {
                id: issued.statement.id.clone(),
                document: issue.document.clone(),
                digest: issue.digest,
            },
            issued,
        };
        Ok(if kept.verified().is_some() {
            ReadAgain::Kept(Box::new(kept))
        } else {
            ReadAgain::Stopped(Incomplete::ChainNotVerified)
        })
    }

    async fn begin(&self, lease: Lease) -> Result<Step, sqlx::Error> {
        let watch = &self.timing.watch;
        let back = watch
            .days
            .saturating_add(1)
            .saturating_add(FINAL_DAYS_ASKED_AGAIN);
        let row = self
            .within(
                sqlx::query(COMPARED_DAYS)
                    .bind(i32::try_from(back).unwrap_or(i32::MAX))
                    .fetch_one(&self.pool),
            )
            .await?;
        let compared: Vec<Date> = row.try_get("compared")?;
        let Some(oldest) = compared.first() else {
            return Ok(stopped(Incomplete::NoAnchor, None));
        };
        let to = OffsetDateTime::now_utc()
            .date()
            .next_day()
            .unwrap_or(Date::MAX);
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Asked::Answered(list) = self.asked(self.issues(*oldest, to)).await else {
            return Ok(stopped(Incomplete::BankingDidNotAnswer, None));
        };
        let said = Said {
            listed: &list.issues,
            disputed: &list.disputed,
            owed_through: row.try_get("owed_through")?,
        };
        let listed = match start_among(&compared, said, watch, OffsetDateTime::now_utc()) {
            Ok(listed) => listed,
            Err((reason, day)) => return Ok(stopped(reason, day)),
        };
        let day = listed.issue.day;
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
            return Ok(stopped(Incomplete::NoAnchor, Some(day)));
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
        anchor: &Issue,
        days: &[Verified],
    ) -> Result<Written, sqlx::Error> {
        let Some(mut transaction) = self.held(lease).await? else {
            return Ok(Written::LeaseLost);
        };
        for verified in days {
            lock_day(&mut transaction, &start.account, verified.listed.issue.day).await?;
        }
        let starts_under: i32 = sqlx::query_scalar(STARTS_UNDER)
            .fetch_one(&mut *transaction)
            .await?;
        if starts_under != start.generation {
            return Ok(Written::Overtaken);
        }
        if anchor.day != start.issue.day {
            let newest = newest_pin(&mut transaction, &start.account, anchor.day).await?;
            if newest != Some((anchor.revision, anchor.digest)) {
                return Ok(Written::Overtaken);
            }
        }
        let mut pinned = 0;
        let mut refused = None;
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
                .bind(start.generation)
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            if added == 0 {
                refused = Some(issue.day);
                break;
            }
            pinned += 1;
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
