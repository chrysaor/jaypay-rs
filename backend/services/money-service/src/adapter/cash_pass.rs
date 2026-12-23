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
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use time::{Date, OffsetDateTime};
use tokio::time::{sleep, timeout};
use tracing::{info, warn};
use uuid::Uuid;

use super::banking_statements::{Asked, InForce, StatementReads};
use crate::domain::{
    CURRENCY,
    statement::{
        Controls, Issued, Line, Statement, StatementId,
        intake::{Incomplete, Issue, Listed, Plan, Said, Watch, plan, verified_through},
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
const FINAL_DAYS_ASKED_AGAIN: i64 = 31;

#[derive(Clone, Copy, Debug)]
pub struct CashTiming {
    pub leased_for: Duration,
    pub a_step_takes_at_most: Duration,
    pub watch: Watch,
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

enum Step {
    Pinned(usize),
    Settled,
    Stopped {
        pinned: usize,
        reason: Incomplete,
        day: Option<Date>,
    },
    Overtaken,
    LeaseLost,
}

fn stopped(reason: Incomplete, day: Option<Date>) -> Step {
    Step::Stopped {
        pinned: 0,
        reason,
        day,
    }
}

enum Written {
    Pinned(usize),
    Overtaken,
    NotVerified(Date),
}

struct Start {
    account: String,
    issue: Issue,
}

struct Received {
    statements: Vec<Issued>,
    heads: Vec<InForce>,
    stopped: Option<Incomplete>,
}

enum Fetched {
    Statement(Box<(InForce, Issued)>),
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

const RECORD: &str = "UPDATE cash_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL, \
     looked_at = now(), incomplete_reason = $2, incomplete_day = $3, \
     incomplete_since = CASE WHEN $2::text IS NULL THEN NULL ELSE coalesce(incomplete_since, now()) END \
     WHERE lease_id = $1";

const RECORD_UNLEASED: &str = "UPDATE cash_pass SET looked_at = now(), incomplete_reason = $1, \
     incomplete_day = $2, \
     incomplete_since = CASE WHEN $1::text IS NULL THEN NULL ELSE coalesce(incomplete_since, now()) END";

const START: &str = "SELECT account, statement_day, revision, document, digest, \
     bank_close AS closing FROM cash_genesis";

const NEWEST_PINS: &str = "SELECT DISTINCT ON (statement_day) statement_day, revision, document, digest, \
     closing_balance AS closing FROM cash_statement_pin WHERE account = $1 AND currency = $2 \
     ORDER BY statement_day DESC, revision DESC LIMIT $3";

const COMPARED_DAYS: &str =
    "SELECT DISTINCT day FROM bank_balance_accepted_basis ORDER BY day DESC LIMIT $1";

const OWED_THROUGH: &str = "SELECT max(day) FROM bank_balance_comparison";

const LOCK_DAY: &str = "SELECT pg_advisory_xact_lock(hashtext('cash-statement'), \
     hashtext($1::text || ':' || $2::text || ':' || ($3::date - DATE '2000-01-01')::text))";

const NEWEST_PIN_OF_A_DAY: &str = "SELECT revision, digest FROM cash_statement_pin \
     WHERE account = $1 AND currency = $2 AND statement_day = $3 ORDER BY revision DESC LIMIT 1";

const PIN: &str = "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
     document, digest, opening_balance, closing_balance, line_count, listed_at) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT DO NOTHING";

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

fn days_before(day: Date, days: i64) -> Date {
    day.checked_sub(time::Duration::days(days))
        .unwrap_or(Date::MIN)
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
            .await?;
        Ok(taken.map(|_| Lease(lease)))
    }

    async fn renewed(&self, lease: Option<Lease>) -> Result<bool, sqlx::Error> {
        let Some(Lease(lease)) = lease else {
            return Ok(true);
        };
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

    async fn record(&self, lease: Option<Lease>, looked: &Looked) -> Result<(), sqlx::Error> {
        let (reason, day) = match looked {
            Looked::Whole { .. } => (None, None),
            Looked::Incomplete { reason, day, .. } => (Some(reason.name()), *day),
            Looked::Overtaken => {
                if let Some(Lease(lease)) = lease {
                    self.within(sqlx::query(RELEASE).bind(lease).execute(&self.pool))
                        .await?;
                }
                return Ok(());
            }
            Looked::LeaseLost => return Ok(()),
        };
        let record = match lease {
            Some(Lease(lease)) => sqlx::query(RECORD).bind(lease),
            None => sqlx::query(RECORD_UNLEASED),
        };
        self.within(record.bind(reason).bind(day).execute(&self.pool))
            .await?;
        Ok(())
    }

    pub async fn turn(&self) -> Result<Option<Looked>, sqlx::Error> {
        let Some(lease) = self.leased().await? else {
            return Ok(None);
        };
        let looked = self.looked(Some(lease)).await;
        self.record(Some(lease), &looked).await?;
        Ok(Some(looked))
    }

    pub async fn look(&self) -> Result<Looked, sqlx::Error> {
        let looked = self.looked(None).await;
        self.record(None, &looked).await?;
        Ok(looked)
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

    async fn looked(&self, lease: Option<Lease>) -> Looked {
        let mut pinned = 0;
        loop {
            let step = match self.step(lease).await {
                Ok(step) => step,
                Err(failure) => {
                    jaypay_common::database::noted(&failure);
                    warn!(error = %failure, "The store of the statements of the bank failed");
                    stopped(Incomplete::StoreFailed, None)
                }
            };
            match step {
                Step::Pinned(days) => pinned += days,
                Step::Settled => return Looked::Whole { pinned },
                Step::Stopped {
                    pinned: days,
                    reason,
                    day,
                } => {
                    return Looked::Incomplete {
                        pinned: pinned + days,
                        reason,
                        day,
                    };
                }
                Step::Overtaken => return Looked::Overtaken,
                Step::LeaseLost => return Looked::LeaseLost,
            }
        }
    }

    async fn step(&self, lease: Option<Lease>) -> Result<Step, sqlx::Error> {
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
        let kept = i64::try_from(watch.days_at_once())
            .unwrap_or(i64::MAX)
            .saturating_add(FINAL_DAYS_ASKED_AGAIN);
        let pins = self.newest_pins(&start.account, kept).await?;
        let owed_through: Option<Date> = self
            .within(sqlx::query_scalar(OWED_THROUGH).fetch_one(&self.pool))
            .await?;
        let settled = pins.first().map_or(start.issue.day, |pin| pin.day);
        let from = days_before(settled, kept).max(start.issue.day);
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
            owed_through,
        };
        let (anchor, days) = match plan(&start.issue, &pins, said, watch, OffsetDateTime::now_utc())
        {
            Plan::NothingNew => return Ok(Step::Settled),
            Plan::Incomplete(reason, day) => return Ok(stopped(reason, Some(day))),
            Plan::Verify { anchor, days } => (anchor, days),
        };
        let Some(received) = self.received(lease, &start.account, &days).await? else {
            return Ok(Step::LeaseLost);
        };
        let verified = verified_through(
            STATEMENT_SOURCE,
            &start.account,
            &anchor,
            &days,
            &received.statements,
        );
        let reason = if verified < received.statements.len() {
            Some(Incomplete::ChainNotVerified)
        } else {
            received.stopped
        };
        let stopped_at = days.get(verified).map(|listed| listed.issue.day);
        let mut pinned = 0;
        if verified > 0 {
            if !self.renewed(lease).await? {
                return Ok(Step::LeaseLost);
            }
            let (Some(days), Some(heads)) = (days.get(..verified), received.heads.get(..verified))
            else {
                return Ok(stopped(Incomplete::ChainNotVerified, stopped_at));
            };
            match self.within(self.pin(&start, &anchor, days, heads)).await? {
                Written::Pinned(days) => pinned = days,
                Written::Overtaken => return Ok(Step::Overtaken),
                Written::NotVerified(day) => {
                    return Ok(stopped(Incomplete::ChainNotVerified, Some(day)));
                }
            }
        }
        Ok(match reason {
            Some(reason) => Step::Stopped {
                pinned,
                reason,
                day: stopped_at,
            },
            None => {
                info!(days = pinned, "Verified and pinned statements of the bank");
                Step::Pinned(pinned)
            }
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

    async fn newest_pins(&self, account: &str, days: i64) -> Result<Vec<Issue>, sqlx::Error> {
        let rows = self
            .within(
                sqlx::query(NEWEST_PINS)
                    .bind(account)
                    .bind(CURRENCY)
                    .bind(days)
                    .fetch_all(&self.pool),
            )
            .await?;
        rows.iter().map(issue_of).collect()
    }

    async fn begin(&self, lease: Option<Lease>) -> Result<Step, sqlx::Error> {
        let most = i64::try_from(self.timing.watch.days_at_once()).unwrap_or(i64::MAX);
        let compared: Vec<Date> = self
            .within(
                sqlx::query_scalar(COMPARED_DAYS)
                    .bind(most)
                    .fetch_all(&self.pool),
            )
            .await?;
        let (Some(newest), Some(oldest)) = (compared.first(), compared.last()) else {
            return Ok(stopped(Incomplete::NoAnchor, None));
        };
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        let Asked::Answered(list) = self.asked(self.issues(*oldest, *newest)).await else {
            return Ok(stopped(Incomplete::BankingDidNotAnswer, None));
        };
        let Some(listed) = list
            .issues
            .iter()
            .filter(|listed| compared.contains(&listed.issue.day))
            .max_by_key(|listed| listed.issue.day)
        else {
            return Ok(stopped(Incomplete::NoAnchor, None));
        };
        let day = listed.issue.day;
        if OffsetDateTime::now_utc() - listed.listed_at > self.timing.watch.fresh_for {
            return Ok(stopped(Incomplete::ListIsStale, Some(day)));
        }
        if !self.renewed(lease).await? {
            return Ok(Step::LeaseLost);
        }
        self.within(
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
                .execute(&self.pool),
        )
        .await?;
        if self.start().await?.is_none() {
            return Ok(stopped(Incomplete::NoAnchor, Some(day)));
        }
        info!(%day, "The statements of the bank are matched to the ledger from the close of this day on");
        Ok(Step::Pinned(0))
    }

    async fn received(
        &self,
        lease: Option<Lease>,
        account: &str,
        days: &[Listed],
    ) -> Result<Option<Received>, sqlx::Error> {
        let mut received = Received {
            statements: Vec::with_capacity(days.len()),
            heads: Vec::with_capacity(days.len()),
            stopped: None,
        };
        for listed in days {
            match self.fetched(lease, account, &listed.issue).await? {
                Fetched::Statement(statement) => {
                    let (head, issued) = *statement;
                    received.heads.push(head);
                    received.statements.push(issued);
                }
                Fetched::Stopped(reason) => {
                    received.stopped = Some(reason);
                    break;
                }
                Fetched::LeaseLost => return Ok(None),
            }
        }
        Ok(Some(received))
    }

    async fn fetched(
        &self,
        lease: Option<Lease>,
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
                        .lines_in_force(listed.day, &listed.document, after.as_deref()),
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
        start: &Start,
        anchor: &Issue,
        days: &[Listed],
        heads: &[InForce],
    ) -> Result<Written, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        for listed in days {
            sqlx::query(LOCK_DAY)
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(listed.issue.day)
                .execute(&mut *transaction)
                .await?;
        }
        if anchor.day != start.issue.day {
            let newest = newest_pin(&mut transaction, &start.account, anchor.day).await?;
            if newest != Some((anchor.revision, anchor.digest)) {
                return Ok(Written::Overtaken);
            }
        }
        let mut pinned = 0;
        for (listed, head) in days.iter().zip(heads) {
            let issue = &listed.issue;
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
                .bind(head.opening)
                .bind(head.closing)
                .bind(i64::try_from(head.line_count).unwrap_or(i64::MAX))
                .bind(listed.listed_at)
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            if added == 0 {
                return Ok(Written::NotVerified(issue.day));
            }
            pinned += 1;
        }
        transaction.commit().await?;
        Ok(Written::Pinned(pinned))
    }
}

async fn newest_pin(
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
