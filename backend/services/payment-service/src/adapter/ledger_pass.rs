use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use jaypay_common::{
    database::{POOL_WAIT, STATEMENT},
    http_client::REQUEST_TIMEOUT,
    metrics::{Gauge, Metrics},
};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use sqlx::{FromRow, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

mod walk;

use super::{
    ledger::{Ledger, PAYMENTS_ASKED_AT_ONCE},
    ledger_findings::{Counted, counted},
    payment_reads::{Look, read_after, read_these},
};
use walk::{Walked, log_entries};

use crate::domain::{
    debit_request_id,
    ledger_check::{Finding, Kept, PaymentSeen, Verdict, cut, judge},
};

pub const FINDINGS: &str = "jaypay_payment_ledger_findings";
pub const FINDINGS_HELP: &str = "Open findings of the passes that check the payments of payment-service against the ledger and that nobody accepted as they are now, by kind, without the payments that are still open or that a pass could not compare";
pub const ACCEPTED: &str = "jaypay_payment_ledger_findings_accepted";
pub const ACCEPTED_HELP: &str = "Open findings of the passes that check the payments of payment-service against the ledger that a person accepted and that still show what was accepted, by kind";
pub const CHECKED: &str = "jaypay_payment_ledger_checked_timestamp_seconds";
pub const CHECKED_HELP: &str = "Unix time at which the newest pass over the payments and the ledger ended as PASS or MISMATCH, the start of the oldest pass when none ended so, 0 when there is no pass";
pub const OLDEST_OPEN: &str = "jaypay_payment_ledger_oldest_open_payment_age_seconds";
pub const OLDEST_OPEN_HELP: &str = "Time since the request of the oldest payment that a pass over the payments and the ledger left open and that is still open, 0 when there is none";

pub const WALK_HELD_BACK: &str = "jaypay_payment_ledger_walk_held_back_seconds";
pub const WALK_HELD_BACK_HELP: &str = "Time since the ledger first told the walk of its new entries the bound that the newest pass over the payments was told again, because a transaction there stays open, 0 when the bound moved";

pub const WENT_BACK: &str = "jaypay_payment_ledger_went_back";
pub const WENT_BACK_HELP: &str = "1 when the newest pass over the payments saw that the ledger is behind its journal or has another incarnation, as after a restore, else 0";

pub const START_A_PASS_EVERY: Duration = Duration::from_secs(60 * 60);
pub const LOOK_FOR_THE_PASS_EVERY: Duration = Duration::from_secs(60);
pub const PASS_LEASED_FOR: Duration = Duration::from_secs(5 * 60);
pub const CEILING_WAITS_FOR: Duration = Duration::from_secs(6 * 60);
pub const LEDGER_SILENT_AT_MOST: Duration = Duration::from_secs(30 * 60);
pub const FINDINGS_LOGGED_AT_ONCE: usize = 20;
pub const LONGEST_BETWEEN_TWO_RENEWALS: Duration = Duration::from_secs(
    3 * (POOL_WAIT.as_secs() + STATEMENT.as_secs())
        + REQUEST_TIMEOUT.as_secs()
        + POOL_WAIT.as_secs()
        + 4 * STATEMENT.as_secs(),
);
const ASKS_FAILED_AND_THE_LEDGER_IS_SILENT: i16 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTiming {
    pub start_every: Duration,
    pub leased_for: Duration,
    pub ceiling_waits_for: Duration,
    pub ledger_silent_at_most: Duration,
}

impl Default for PassTiming {
    fn default() -> Self {
        Self {
            start_every: START_A_PASS_EVERY,
            leased_for: PASS_LEASED_FOR,
            ceiling_waits_for: CEILING_WAITS_FOR,
            ledger_silent_at_most: LEDGER_SILENT_AT_MOST,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Walking,
    LookingAtEntries,
    LookingBack,
    Comparing,
    LookingAgain,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Walking => "WALKING",
            Self::LookingAtEntries => "LOOKING_AT_ENTRIES",
            Self::LookingBack => "LOOKING_BACK",
            Self::Comparing => "COMPARING",
            Self::LookingAgain => "LOOKING_AGAIN",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [
            Self::Walking,
            Self::LookingAtEntries,
            Self::LookingBack,
            Self::Comparing,
            Self::LookingAgain,
        ]
        .into_iter()
        .find(|phase| phase.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Differs(Finding),
    StillOpen,
    NotCompared,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Differs(finding) => finding.name(),
            Self::StillOpen => "STILL_OPEN",
            Self::NotCompared => "NOT_COMPARED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    pub pass_id: i64,
    pub phase: Phase,
    lease_id: Uuid,
    steps: i64,
    compare_from: i64,
    compare_until: i64,
    compared_to: i64,
    looked_after: i64,
    asks_failed: i16,
    walk_from: Option<String>,
    walk_until: Option<String>,
    walk_after: Option<String>,
    entry_asked_after: Option<String>,
    ledger_incarnation: Option<String>,
    walked: bool,
    walk_stopped_by: Option<String>,
    ledger_went_back: bool,
}

impl<'r> FromRow<'r, PgRow> for Pass {
    fn from_row(row: &'r PgRow) -> Result<Self, sqlx::Error> {
        let phase: String = row.try_get("phase")?;
        Ok(Self {
            pass_id: row.try_get("pass_id")?,
            phase: Phase::named(&phase).ok_or_else(|| sqlx::Error::ColumnDecode {
                index: "phase".to_owned(),
                source: format!("a pass that is leased is in the phase {phase}").into(),
            })?,
            lease_id: row.try_get("lease_id")?,
            steps: row.try_get("steps")?,
            compare_from: row.try_get("compare_from")?,
            compare_until: row.try_get("compare_until")?,
            compared_to: row.try_get("compared_to")?,
            looked_after: row.try_get("looked_after")?,
            asks_failed: row.try_get("asks_failed")?,
            walk_from: row.try_get("walk_from")?,
            walk_until: row.try_get("walk_until")?,
            walk_after: row.try_get("walk_after")?,
            entry_asked_after: row.try_get("entry_asked_after")?,
            ledger_incarnation: row.try_get("ledger_incarnation")?,
            walked: row.try_get("walked")?,
            walk_stopped_by: row.try_get("walk_stopped_by")?,
            ledger_went_back: row.try_get("ledger_went_back")?,
        })
    }
}

impl Pass {
    fn asks_at_once(&self) -> usize {
        (PAYMENTS_ASKED_AT_ONCE >> self.asks_failed).max(1)
    }

    fn past(&self, last: i64) -> Self {
        match self.phase {
            Phase::Comparing => Self {
                compared_to: last,
                ..self.clone()
            },
            _ => Self {
                looked_after: last,
                ..self.clone()
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Ended {
    pub pass_id: i64,
    pub result: String,
    pub findings: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stepped {
    Moved(Pass),
    Ended(Ended),
    Waits(String),
    Lost,
}

#[derive(Debug)]
struct Shown {
    payment_id: i64,
    kind: Kind,
    payment_service: String,
    ledger: String,
}

#[derive(Debug, Default)]
struct Looked {
    payments_read: i64,
    matched: i64,
    still_open: i64,
    differing: i64,
    not_compared: i64,
    shown: Vec<Shown>,
    judged: Vec<i64>,
    walked: Walked,
}

impl Looked {
    fn matches(&mut self, payment_id: i64) {
        self.payments_read += 1;
        self.matched += 1;
        self.judged.push(payment_id);
    }

    fn shows(&mut self, shown: Shown) {
        self.payments_read += 1;
        match shown.kind {
            Kind::Differs(_) => self.differing += 1,
            Kind::StillOpen => self.still_open += 1,
            Kind::NotCompared => self.not_compared += 1,
        }
        if shown.kind != Kind::NotCompared {
            self.judged.push(shown.payment_id);
        }
        self.shown.push(shown);
    }

    fn counted_once_in(self, phase: Phase) -> Self {
        match phase {
            Phase::LookingAgain => Self {
                payments_read: 0,
                not_compared: self.not_compared - self.payments_read,
                ..self
            },
            _ => self,
        }
    }
}

fn evidence_of(payment: Option<&PaymentSeen>) -> String {
    payment.map_or_else(|| "no payment".to_owned(), PaymentSeen::evidence)
}

fn compared(payment_id: i64, before: Option<Look>, kept: &Kept, after: Option<Look>) -> Compared {
    let not_compared = |payment_service: String, ledger: String| {
        Compared::Shows(Shown {
            payment_id,
            kind: Kind::NotCompared,
            payment_service,
            ledger,
        })
    };
    let (before, after) = match (before.transpose(), after.transpose()) {
        (Ok(before), Ok(after)) => (before, after),
        (Err(why), _) | (_, Err(why)) => return not_compared(why.to_string(), kept.evidence()),
    };
    match judge(before.as_ref(), kept, after.as_ref()) {
        Verdict::Agrees => Compared::Matches,
        Verdict::Deferred => not_compared(
            format!(
                "{} before the ledger was asked and {} after it",
                evidence_of(before.as_ref()),
                evidence_of(after.as_ref())
            ),
            kept.evidence(),
        ),
        Verdict::Open => Compared::Shows(Shown {
            payment_id,
            kind: Kind::StillOpen,
            payment_service: evidence_of(before.as_ref()),
            ledger: kept.evidence(),
        }),
        Verdict::Differs(found) => Compared::Shows(Shown {
            payment_id,
            kind: Kind::Differs(found.finding),
            payment_service: found.payment_service,
            ledger: found.ledger,
        }),
    }
}

enum Compared {
    Matches,
    Shows(Shown),
}

#[derive(Debug, FromRow)]
struct Written {
    payment_id: i64,
    kind: String,
    first_seen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Logged<'a> {
    pub differing: Vec<(i64, &'a str)>,
    pub not_compared: Vec<i64>,
    pub others: usize,
}

pub fn logged<'a>(first_seen: impl IntoIterator<Item = (i64, &'a str)>) -> Logged<'a> {
    let mut logged = Logged {
        differing: Vec::new(),
        not_compared: Vec::new(),
        others: 0,
    };
    for (payment_id, kind) in first_seen {
        if kind == Kind::StillOpen.name() {
            continue;
        }
        if logged.differing.len() + logged.not_compared.len() == FINDINGS_LOGGED_AT_ONCE {
            logged.others += 1;
        } else if kind == Kind::NotCompared.name() {
            logged.not_compared.push(payment_id);
        } else {
            logged.differing.push((payment_id, kind));
        }
    }
    logged
}

fn log(pass_id: i64, written: &[Written]) {
    let logged = logged(
        written
            .iter()
            .filter(|written| written.first_seen)
            .map(|written| (written.payment_id, written.kind.as_str())),
    );
    for (payment_id, kind) in logged.differing {
        error!(
            pass_id,
            payment_id, kind, "A payment differs between payment-service and the ledger"
        );
    }
    for payment_id in logged.not_compared {
        warn!(
            pass_id,
            payment_id, "A payment could not be compared with the ledger in this pass"
        );
    }
    if logged.others > 0 {
        error!(
            pass_id,
            others = logged.others,
            "More payments were found for the first time in the same step and are in payment_ledger_finding"
        );
    }
}

macro_rules! leased {
    () => {
        "pass_id, phase, lease_id, steps, compare_from, compare_until, compared_to, looked_after, asks_failed, \
         walk_from, walk_until, walk_after, entry_asked_after, ledger_incarnation, walked, walk_stopped_by, \
         ledger_went_back"
    };
}

const LEASE: &str = concat!(
    "UPDATE payment_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    leased!()
);

const START: &str = concat!(
    "INSERT INTO payment_ledger_pass (lease_id, leased_by, leased_until, compare_from, compared_to, \
         compare_until, ceiling_id, ceiling_read_at, walk_from, walk_bound_since, ledger_incarnation) \
     SELECT $1, $2, now() + make_interval(secs => $3), \
         coalesce(before.compared_to, 0), coalesce(before.compared_to, 0), \
         CASE WHEN before.waited THEN before.ceiling_id ELSE coalesce(before.compare_until, 0) END, \
         CASE WHEN before.waited IS NOT FALSE THEN greatest(newest.payment_id, before.ceiling_id, 0) \
             ELSE before.ceiling_id END, \
         CASE WHEN before.waited IS NOT FALSE THEN now() ELSE before.ceiling_read_at END, \
         before.place, CASE WHEN before.place IS NOT NULL THEN before.walk_bound_since END, \
         CASE WHEN before.place IS NOT NULL THEN before.ledger_incarnation END \
     FROM (SELECT max(payment_id) AS payment_id FROM payment) newest \
     LEFT JOIN (SELECT compared_to, compare_until, ceiling_id, ceiling_read_at, \
             walk_bound_since, ledger_incarnation, CASE WHEN walked THEN walk_until ELSE walk_from END AS place, \
             ceiling_read_at <= now() - make_interval(secs => $5) AS waited \
         FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1) before ON true \
     WHERE NOT EXISTS (SELECT 1 FROM payment_ledger_pass WHERE started_at > now() - make_interval(secs => $4)) \
     ON CONFLICT DO NOTHING RETURNING ",
    leased!()
);

const MOVE: &str = concat!(
    "UPDATE payment_ledger_pass SET leased_until = now() + make_interval(secs => $4), moved_at = now(), \
     steps = steps + 1, phase = $5, compared_to = $6, looked_after = $7, asks_failed = $8, \
     payments_read = payments_read + $9, matched = matched + $10, still_open = still_open + $11, \
     differing = differing + $12, not_compared = not_compared + $13, \
     compare_from = $14, walk_from = $15, walk_until = $16, walk_after = $17, ledger_incarnation = $18, \
     walked = $19, walk_stopped_by = $20, ledger_went_back = $21, \
     walk_bound_since = CASE \
         WHEN $16 IS NULL AND $15 IS NULL THEN NULL \
         WHEN $16 IS NULL THEN walk_bound_since \
         WHEN walk_until IS NULL AND $16 IS DISTINCT FROM $15 THEN now() \
         ELSE coalesce(walk_bound_since, now()) END, \
     entries_read = entries_read + $22, payment_entries = payment_entries + $23, \
     entries_not_asked = entries_not_asked + $24, \
     entries_without_a_transaction_id = entries_without_a_transaction_id OR $25, \
     entry_asked_after = $26 \
     WHERE pass_id = $1 AND lease_id = $2 AND steps = $3 AND ended_at IS NULL RETURNING ",
    leased!()
);

const END: &str = "UPDATE payment_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, gave_up = $4, findings = seen.findings, \
     result = CASE WHEN $4 OR pass.not_compared > 0 OR pass.entries_not_asked > 0 \
             OR NOT pass.walked OR pass.ledger_went_back OR pass.walk_until = pass.walk_from THEN 'INCOMPLETE' \
         WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM payment_ledger_finding \
         WHERE last_pass_id = $1 AND kind NOT IN ('STILL_OPEN', 'NOT_COMPARED')) seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.steps = $3 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";

const RELEASE: &str = "UPDATE payment_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";

const SILENT_TOO_LONG: &str = "SELECT moved_at <= now() - make_interval(secs => $2) FROM payment_ledger_pass WHERE pass_id = $1";

const KEPT_OPEN_OR_DEBITED_LATE: &str = "(SELECT DISTINCT payment_id FROM payment_ledger_finding kept \
         WHERE cleared_at IS NULL AND payment_id > $1 AND (payment_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM payment WHERE payment.payment_id = kept.payment_id)) \
         ORDER BY payment_id LIMIT $3) \
     UNION (SELECT payment_id FROM payment_ledger_late_debit late \
         WHERE payment_id > $1 AND (payment_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM payment WHERE payment.payment_id = late.payment_id)) \
         ORDER BY payment_id LIMIT $3) \
     ORDER BY payment_id LIMIT $3";

const LEFT_BY_THE_PASS: &str = "SELECT payment_id FROM payment_ledger_finding \
     WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL AND payment_id > $1 AND last_pass_id = $2 \
     ORDER BY payment_id LIMIT $3";

const SEEN: &str = "INSERT INTO payment_ledger_finding (payment_id, kind, first_pass_id, last_pass_id, payment_service, ledger) \
     SELECT shown.payment_id, shown.kind, $1, $1, shown.payment_service, shown.ledger \
     FROM unnest($2::bigint[], $3::text[], $4::text[], $5::text[]) AS shown (payment_id, kind, payment_service, ledger) \
     ON CONFLICT (payment_id, kind) WHERE cleared_at IS NULL DO UPDATE SET \
         passes_seen = payment_ledger_finding.passes_seen \
             + (payment_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         payment_service = EXCLUDED.payment_service, ledger = EXCLUDED.ledger \
     RETURNING payment_id, kind, (xmax = 0) AS first_seen";

const CLEAR_WHAT_A_JUDGED_PAYMENT_NO_LONGER_SHOWS: &str = "UPDATE payment_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE payment_id = ANY($2) AND cleared_at IS NULL \
     AND (payment_id, kind) NOT IN (SELECT shown.payment_id, shown.kind \
         FROM unnest($3::bigint[], $4::text[]) AS shown (payment_id, kind))";

const NO_LONGER_LATE: &str = "DELETE FROM payment_ledger_late_debit WHERE payment_id = ANY($1)";

#[derive(Clone)]
pub struct LedgerPass {
    pool: PgPool,
    ledger: Ledger,
    instance: String,
    timing: PassTiming,
}

impl LedgerPass {
    pub fn new(pool: PgPool, ledger: Ledger, instance: String, timing: PassTiming) -> Self {
        Self {
            pool,
            ledger,
            instance,
            timing,
        }
    }

    pub async fn leased(&self) -> Result<Option<Pass>, sqlx::Error> {
        let lease = Uuid::new_v4();
        let open: Option<Pass> = sqlx::query_as(LEASE)
            .bind(lease)
            .bind(&self.instance)
            .bind(self.timing.leased_for.as_secs_f64())
            .fetch_optional(&self.pool)
            .await?;
        if open.is_some() {
            return Ok(open);
        }
        sqlx::query_as(START)
            .bind(lease)
            .bind(&self.instance)
            .bind(self.timing.leased_for.as_secs_f64())
            .bind(self.timing.start_every.as_secs_f64())
            .bind(self.timing.ceiling_waits_for.as_secs_f64())
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn release(&self, pass: &Pass) -> Result<(), sqlx::Error> {
        sqlx::query(RELEASE)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn moved(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        next: &Pass,
        looked: &Looked,
    ) -> Result<Option<Pass>, sqlx::Error> {
        sqlx::query_as(MOVE)
            .bind(next.pass_id)
            .bind(next.lease_id)
            .bind(next.steps)
            .bind(self.timing.leased_for.as_secs_f64())
            .bind(next.phase.name())
            .bind(next.compared_to)
            .bind(next.looked_after)
            .bind(next.asks_failed)
            .bind(looked.payments_read)
            .bind(looked.matched)
            .bind(looked.still_open)
            .bind(looked.differing)
            .bind(looked.not_compared)
            .bind(next.compare_from)
            .bind(&next.walk_from)
            .bind(&next.walk_until)
            .bind(&next.walk_after)
            .bind(&next.ledger_incarnation)
            .bind(next.walked)
            .bind(&next.walk_stopped_by)
            .bind(next.ledger_went_back)
            .bind(looked.walked.entries_read)
            .bind(looked.walked.payment_entries)
            .bind(looked.walked.entries_not_asked)
            .bind(looked.walked.some_have_no_transaction_id)
            .bind(&next.entry_asked_after)
            .fetch_optional(&mut **transaction)
            .await
    }

    async fn commit(&self, next: &Pass, looked: &Looked) -> Result<Stepped, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self.moved(&mut transaction, next, looked).await? else {
            return Ok(Stepped::Lost);
        };
        let ids: Vec<i64> = looked.shown.iter().map(|shown| shown.payment_id).collect();
        let kinds: Vec<&str> = looked.shown.iter().map(|shown| shown.kind.name()).collect();
        let mut written: Vec<Written> = Vec::new();
        if !looked.shown.is_empty() {
            let payment_service: Vec<&str> = looked
                .shown
                .iter()
                .map(|shown| shown.payment_service.as_str())
                .collect();
            let ledger: Vec<&str> = looked
                .shown
                .iter()
                .map(|shown| shown.ledger.as_str())
                .collect();
            written = sqlx::query_as(SEEN)
                .bind(next.pass_id)
                .bind(&ids)
                .bind(&kinds)
                .bind(payment_service)
                .bind(ledger)
                .fetch_all(&mut *transaction)
                .await?;
        }
        if !looked.judged.is_empty() {
            sqlx::query(CLEAR_WHAT_A_JUDGED_PAYMENT_NO_LONGER_SHOWS)
                .bind(next.pass_id)
                .bind(&looked.judged)
                .bind(&ids)
                .bind(&kinds)
                .execute(&mut *transaction)
                .await?;
        }
        let looked_at: Vec<i64> = ids.iter().chain(&looked.judged).copied().collect();
        if !looked_at.is_empty() {
            sqlx::query(NO_LONGER_LATE)
                .bind(looked_at)
                .execute(&mut *transaction)
                .await?;
        }
        let new_entries = looked.walked.write(&mut transaction, next.pass_id).await?;
        transaction.commit().await?;
        log(next.pass_id, &written);
        log_entries(next.pass_id, &new_entries);
        Ok(Stepped::Moved(moved))
    }

    async fn kept(
        &self,
        pass: &Pass,
        which: &'static str,
        within: i64,
    ) -> Result<Vec<(i64, Option<Look>)>, sqlx::Error> {
        let ids: Vec<i64> = sqlx::query_scalar(which)
            .bind(pass.looked_after)
            .bind(within)
            .bind(i64::try_from(pass.asks_at_once()).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut looks = read_these(&self.pool, &ids).await?;
        Ok(ids.into_iter().map(|id| (id, looks.remove(&id))).collect())
    }

    pub async fn step(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let first = match pass.phase {
            Phase::Walking => return self.walk(pass).await,
            Phase::LookingAtEntries => return self.ask_for_an_entry(pass).await,
            Phase::LookingBack => {
                self.kept(pass, KEPT_OPEN_OR_DEBITED_LATE, pass.compare_from)
                    .await?
            }
            Phase::Comparing => read_after(
                &self.pool,
                pass.compared_to,
                pass.compare_until,
                pass.asks_at_once(),
            )
            .await?
            .into_iter()
            .map(|(id, look)| (id, Some(look)))
            .collect(),
            Phase::LookingAgain => self.kept(pass, LEFT_BY_THE_PASS, pass.pass_id).await?,
        };
        self.look(pass, first).await
    }

    async fn look(
        &self,
        pass: &Pass,
        first: Vec<(i64, Option<Look>)>,
    ) -> Result<Stepped, sqlx::Error> {
        let Some((last, _)) = first.last() else {
            return self.next_phase(pass).await;
        };
        let last = *last;
        let asked: Vec<i64> = first
            .iter()
            .filter(|(_, look)| !matches!(look, Some(Err(_))))
            .map(|(id, _)| *id)
            .collect();
        let (mut answers, mut second) = (BTreeMap::new(), BTreeMap::new());
        if !asked.is_empty() {
            let debits: Vec<String> = asked.iter().map(|id| debit_request_id(*id)).collect();
            answers = match self.ledger.records(&debits).await {
                Ok(read) => read.payments,
                Err(why) => return self.ask_failed(pass, first, why.to_string()).await,
            };
            second = read_these(&self.pool, &asked).await?;
        }
        let mut looked = Looked::default();
        for (id, before) in first {
            let Some(kept) = answers.get(&debit_request_id(id)) else {
                looked.shows(Shown {
                    payment_id: id,
                    kind: Kind::NotCompared,
                    payment_service: before
                        .and_then(Result::err)
                        .map_or_else(String::new, |why| why.to_string()),
                    ledger: "not asked".to_owned(),
                });
                continue;
            };
            match compared(id, before, kept, second.remove(&id)) {
                Compared::Matches => looked.matches(id),
                Compared::Shows(shown) => looked.shows(shown),
            }
        }
        let next = Pass {
            asks_failed: 0,
            ..pass.past(last)
        };
        self.commit(&next, &looked.counted_once_in(pass.phase))
            .await
    }

    async fn ask_failed(
        &self,
        pass: &Pass,
        first: Vec<(i64, Option<Look>)>,
        why: String,
    ) -> Result<Stepped, sqlx::Error> {
        let [(alone, look)] = &first[..] else {
            let half = Pass {
                asks_failed: pass.asks_failed + 1,
                ..pass.clone()
            };
            return self.commit(&half, &Looked::default()).await;
        };
        if !self.the_ledger_answers().await {
            return self.wait_for_the_ledger(pass, why).await;
        }
        let mut looked = Looked::default();
        looked.shows(Shown {
            payment_id: *alone,
            kind: Kind::NotCompared,
            payment_service: evidence_of(look.as_ref().and_then(|look| look.as_ref().ok())),
            ledger: cut(why),
        });
        self.commit(&pass.past(*alone), &looked.counted_once_in(pass.phase))
            .await
    }

    async fn the_ledger_answers(&self) -> bool {
        let unknown = Uuid::new_v4().to_string();
        self.ledger
            .records(std::slice::from_ref(&unknown))
            .await
            .is_ok_and(|read| read.payments.get(&unknown) == Some(&Kept::Nothing))
    }

    async fn wait_for_the_ledger(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let mut waiting = pass.clone();
        if pass.asks_failed < ASKS_FAILED_AND_THE_LEDGER_IS_SILENT {
            let silent = Pass {
                asks_failed: ASKS_FAILED_AND_THE_LEDGER_IS_SILENT,
                ..pass.clone()
            };
            waiting = match self.commit(&silent, &Looked::default()).await? {
                Stepped::Moved(moved) => moved,
                other => return Ok(other),
            };
        }
        let too_long: bool = sqlx::query_scalar(SILENT_TOO_LONG)
            .bind(pass.pass_id)
            .bind(self.timing.ledger_silent_at_most.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        if !too_long {
            return Ok(Stepped::Waits(why));
        }
        warn!(
            pass_id = pass.pass_id,
            why,
            "The ledger did not answer for too long, so the pass over the payments ends INCOMPLETE and the next one goes on from where it got to"
        );
        self.end(&waiting, true).await
    }

    async fn next_phase(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let next = match pass.phase {
            Phase::Walking | Phase::LookingAtEntries => Pass {
                phase: Phase::LookingBack,
                ..pass.clone()
            },
            Phase::LookingBack => Pass {
                phase: Phase::Comparing,
                ..pass.clone()
            },
            Phase::Comparing => Pass {
                phase: Phase::LookingAgain,
                compared_to: pass.compare_until,
                ..pass.clone()
            },
            Phase::LookingAgain => return self.end(pass, false).await,
        };
        let next = Pass {
            looked_after: 0,
            asks_failed: 0,
            ..next
        };
        self.commit(&next, &Looked::default()).await
    }

    async fn end(&self, pass: &Pass, gave_up: bool) -> Result<Stepped, sqlx::Error> {
        let ended: Option<Ended> = sqlx::query_as(END)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .bind(pass.steps)
            .bind(gave_up)
            .fetch_optional(&self.pool)
            .await?;
        let Some(ended) = ended else {
            return Ok(Stepped::Lost);
        };
        info!(
            pass_id = ended.pass_id,
            result = %ended.result,
            findings = ended.findings,
            compared_from = pass.compare_from,
            compared_to = pass.compared_to,
            walked_from = pass.walk_from,
            walked_until = pass.walk_until,
            walked = pass.walked,
            "A pass over the payments and the ledger ended"
        );
        Ok(Stepped::Ended(ended))
    }

    pub async fn turn(&self) -> Result<Option<Stepped>, sqlx::Error> {
        let Some(mut pass) = self.leased().await? else {
            return Ok(None);
        };
        loop {
            match self.step(&pass).await {
                Ok(Stepped::Moved(next)) => pass = next,
                Ok(Stepped::Waits(why)) => {
                    self.release(&pass).await?;
                    warn!(
                        pass_id = pass.pass_id,
                        why, "The pass over the payments and the ledger waits for the ledger"
                    );
                    return Ok(Some(Stepped::Waits(why)));
                }
                Ok(stepped) => return Ok(Some(stepped)),
                Err(failure) => {
                    let _ = self.release(&pass).await;
                    return Err(failure);
                }
            }
        }
    }

    pub async fn turn_every(self, every: Duration) {
        loop {
            if let Err(failure) = self.turn().await {
                warn!(error = %failure, "Could not go on with the pass over the payments and the ledger");
            }
            sleep(every).await;
        }
    }
}

#[derive(Clone, Debug, Default)]
struct FindingsByKind(Arc<Mutex<Option<Vec<Counted>>>>);

fn encode_by_kind(
    encoder: &mut DescriptorEncoder,
    (name, help): (&str, &str),
    counted: &[Counted],
    many: impl Fn(&Counted) -> i64,
) -> Result<(), fmt::Error> {
    let mut family = encoder.encode_descriptor(name, help, None, MetricType::Gauge)?;
    for finding in Finding::ALL {
        let count = counted
            .iter()
            .find(|counted| counted.kind == finding.name())
            .map_or(0, &many);
        ConstGauge::new(count).encode(family.encode_family(&[("kind", finding.name())])?)?;
    }
    Ok(())
}

impl Collector for FindingsByKind {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let read = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(counted) = read.as_ref() else {
            return Ok(());
        };
        encode_by_kind(&mut encoder, (FINDINGS, FINDINGS_HELP), counted, |of| {
            of.open
        })?;
        encode_by_kind(&mut encoder, (ACCEPTED, ACCEPTED_HELP), counted, |of| {
            of.accepted
        })
    }
}

#[derive(Clone)]
pub struct PassGauges {
    findings: FindingsByKind,
    checked: Gauge,
    oldest_open: Gauge,
    walk_held_back: Gauge,
    went_back: Gauge,
}

impl PassGauges {
    pub fn new(metrics: &Metrics) -> Self {
        let findings = FindingsByKind::default();
        metrics.collect(findings.clone());
        Self {
            findings,
            checked: metrics.gauge(CHECKED, CHECKED_HELP),
            oldest_open: metrics.gauge(OLDEST_OPEN, OLDEST_OPEN_HELP),
            walk_held_back: metrics.gauge(WALK_HELD_BACK, WALK_HELD_BACK_HELP),
            went_back: metrics.gauge(WENT_BACK, WENT_BACK_HELP),
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let findings = counted(pool).await?;
        let (checked, oldest_open, walk_held_back, went_back): (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT floor(coalesce( \
                 (SELECT extract(epoch FROM max(ended_at)) FROM payment_ledger_pass WHERE result IN ('PASS', 'MISMATCH')), \
                 (SELECT extract(epoch FROM min(started_at)) FROM payment_ledger_pass), 0))::bigint, \
             (SELECT floor(coalesce(extract(epoch FROM now() - min(payment.requested_at)), 0))::bigint \
                 FROM payment_ledger_finding finding JOIN payment USING (payment_id) \
                 WHERE finding.kind = 'STILL_OPEN' AND finding.cleared_at IS NULL \
                 AND payment.payment_status = 'REQUESTED'), \
             coalesce((SELECT CASE WHEN walk_until = walk_from \
                     THEN floor(extract(epoch FROM now() - walk_bound_since)) ELSE 0 END \
                 FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1), 0)::bigint, \
             coalesce((SELECT ledger_went_back::int FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1), 0)::bigint",
        )
        .fetch_one(pool)
        .await?;
        *self
            .findings
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(findings);
        self.checked.set(checked);
        self.oldest_open.set(oldest_open);
        self.walk_held_back.set(walk_held_back);
        self.went_back.set(went_back);
        Ok(())
    }

    pub async fn read_every(self, pool: PgPool, every: Duration) {
        loop {
            if let Err(failure) = self.read(&pool).await {
                warn!(error = %failure, "Could not read the passes over the payments and the ledger");
            }
            sleep(every).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use jaypay_common::database::TRANSACTION;

    use super::*;

    #[test]
    fn a_step_logs_twenty_of_what_it_saw_first_counts_the_others_and_leaves_out_open_payments() {
        let first_seen = (0..50).flat_map(|id| {
            let kind = if id % 10 == 0 {
                Kind::NotCompared
            } else {
                Kind::Differs(Finding::DebitDiffers)
            };
            [(id, kind.name()), (100 + id, Kind::StillOpen.name())]
        });

        let logged = logged(first_seen);

        assert_eq!(
            logged.differing.len() + logged.not_compared.len(),
            FINDINGS_LOGGED_AT_ONCE
        );
        assert_eq!(logged.not_compared, [0, 10]);
        assert_eq!(logged.others, 30);
    }

    #[test]
    fn the_lease_of_a_pass_is_three_times_the_longest_time_between_two_renewals() {
        assert_eq!(LONGEST_BETWEEN_TWO_RENEWALS, Duration::from_secs(92));
        assert!(PASS_LEASED_FOR >= 3 * LONGEST_BETWEEN_TWO_RENEWALS);
        assert_eq!((PAYMENTS_ASKED_AT_ONCE >> 7).max(1), 1);
        assert_eq!(ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, 8);
    }

    #[test]
    fn a_ceiling_waits_until_no_transaction_that_was_open_when_it_was_read_can_still_commit() {
        assert!(CEILING_WAITS_FOR >= TRANSACTION + Duration::from_secs(60));
    }
}
