use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use jaypay_common::{
    database::{POOL_WAIT, STATEMENT},
    http_client::REQUEST_TIMEOUT,
    jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing},
    metrics::{Gauge, Metrics},
};
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, gauge::ConstGauge},
};
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

macro_rules! leased {
    () => {
        "pass_id, phase, lease_id, steps, compare_from, compare_until, compared_to, \
         refund_compare_from, refund_compare_until, refund_compared_to, looked_after, looked_after_payment, asks_failed, \
         walk_from, walk_until, walk_after, entry_asked_after, ledger_incarnation, walked, walk_stopped_by, \
         ledger_went_back, lap_id, stop_asked_by_change IS NOT NULL AS stop_asked"
    };
}

mod lap;
mod refunds;
mod walk;

use super::{
    ledger::{Ledger, PAYMENTS_ASKED_AT_ONCE},
    ledger_findings::{Counted, counted},
    payment_reads::{Look, read_after, read_these},
};
use lap::{Lap, LapMoved, PAYOUTS_NOT_TOLD};
use refunds::RefundsLooked;
use walk::{Walked, log_entries};

use crate::domain::{
    debit_request_id,
    ledger_check::{Finding, Found, Kept, PaymentSeen, Verdict, cut, judge},
    payout_check::{
        self, A_RETURN_IS_RECORDED_WITHIN, PayoutKept, PayoutTold, PayoutVerdict, ReturnEntry,
    },
    refund_check::RefundNamed,
};

pub const FINDINGS: &str = "jaypay_payment_ledger_findings";
pub const FINDINGS_HELP: &str = "Open findings of the passes that check the payments of payment-service and their refunds against the ledger and that nobody accepted as they are now, by kind, without the payments and refunds that are still open or that a pass could not compare";
pub const ACCEPTED: &str = "jaypay_payment_ledger_findings_accepted";
pub const ACCEPTED_HELP: &str = "Open findings of the passes that check the payments of payment-service and their refunds against the ledger that a person accepted and that still show what was accepted, by kind";
pub const CHECKED: &str = "jaypay_payment_ledger_checked_timestamp_seconds";
pub const CHECKED_HELP: &str = "Unix time at which the newest pass over the payments and the ledger ended as PASS or MISMATCH, the start of the oldest pass when none ended so, 0 when there is no pass";
pub const OLDEST_OPEN: &str = "jaypay_payment_ledger_oldest_open_payment_age_seconds";
pub const OLDEST_OPEN_HELP: &str = "Time since the request of the oldest payment that a pass over the payments and the ledger left open and that is still open, 0 when there is none";

pub const OLDEST_OPEN_REFUND: &str = "jaypay_payment_ledger_oldest_open_refund_age_seconds";
pub const OLDEST_OPEN_REFUND_HELP: &str = "Time since the request of the oldest refund that a pass over the payments and the ledger left open and that is still open, 0 when there is none";

pub const WALK_HELD_BACK: &str = "jaypay_payment_ledger_walk_held_back_seconds";
pub const WALK_HELD_BACK_HELP: &str = "Time since the ledger first told the walk of its new entries the bound that the newest pass over the payments was told again, because a transaction there stays open, 0 when the bound moved";

pub const WENT_BACK: &str = "jaypay_payment_ledger_went_back";
pub const WENT_BACK_HELP: &str = "1 when the newest pass over the payments saw that the ledger is behind its journal or has another incarnation, as after a restore, else 0";

pub const JOB: &str = "check-payments-against-the-ledger";
pub const START_A_PASS_EVERY: Duration = Duration::from_secs(60 * 60);
pub const START_A_PASS_AFTER: Duration = Duration::from_secs(30 * 60);
pub const LOOK_FOR_THE_PASS_EVERY: Duration = Duration::from_secs(60);
pub const PASS_LEASED_FOR: Duration = Duration::from_secs(6 * 60);
pub const CEILING_WAITS_FOR: Duration = Duration::from_secs(6 * 60);
pub const LEDGER_SILENT_AT_MOST: Duration = Duration::from_secs(30 * 60);
pub const READ_AGAIN_FOR: Duration = Duration::from_secs(20 * 60);
pub const READ_AGAIN_UNTIL_THE_PASS_IS: Duration = Duration::from_secs(55 * 60);
pub const FINDINGS_LOGGED_AT_ONCE: usize = 20;
pub const LONGEST_BETWEEN_TWO_RENEWALS: Duration = longest_of(&LONGEST_STEPS);
const ASKS_FAILED_AND_THE_LEDGER_IS_SILENT: i16 = 8;
const NOT_ASKED: &str = "not asked";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepTaken {
    pub written_by_the_step_before: u64,
    pub reads: u64,
    pub questions: u64,
}

const A_BATCH_IS_COMPARED: StepTaken = StepTaken {
    written_by_the_step_before: 5,
    reads: 4,
    questions: 1,
};
const A_QUESTION_IS_NOT_ANSWERED: StepTaken = StepTaken {
    written_by_the_step_before: 5,
    reads: 3,
    questions: 2,
};
const A_SILENT_LEDGER_ENDS_THE_PASS: StepTaken = StepTaken {
    written_by_the_step_before: 1,
    reads: 5,
    questions: 2,
};
pub const LONGEST_STEPS: [StepTaken; 3] = [
    A_BATCH_IS_COMPARED,
    A_QUESTION_IS_NOT_ANSWERED,
    A_SILENT_LEDGER_ENDS_THE_PASS,
];

impl StepTaken {
    pub const fn at_most(self) -> Duration {
        Duration::from_secs(
            self.written_by_the_step_before * STATEMENT.as_secs()
                + self.reads * (POOL_WAIT.as_secs() + STATEMENT.as_secs())
                + self.questions * REQUEST_TIMEOUT.as_secs()
                + POOL_WAIT.as_secs(),
        )
    }
}

const fn longest_of(steps: &[StepTaken]) -> Duration {
    let mut longest = Duration::ZERO;
    let mut at = 0;
    while at < steps.len() {
        if steps[at].at_most().as_nanos() > longest.as_nanos() {
            longest = steps[at].at_most();
        }
        at += 1;
    }
    longest
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTiming {
    pub start_every: Duration,
    pub start_after: Duration,
    pub leased_for: Duration,
    pub ceiling_waits_for: Duration,
    pub ledger_silent_at_most: Duration,
    pub reads_again_for: Duration,
    pub reads_again_until_it_is: Duration,
}

impl Default for PassTiming {
    fn default() -> Self {
        Self {
            start_every: START_A_PASS_EVERY,
            start_after: START_A_PASS_AFTER,
            leased_for: PASS_LEASED_FOR,
            ceiling_waits_for: CEILING_WAITS_FOR,
            ledger_silent_at_most: LEDGER_SILENT_AT_MOST,
            reads_again_for: READ_AGAIN_FOR,
            reads_again_until_it_is: READ_AGAIN_UNTIL_THE_PASS_IS,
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
    LookingBackAtRefunds,
    ComparingRefunds,
    LookingAgainAtRefunds,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Walking => "WALKING",
            Self::LookingAtEntries => "LOOKING_AT_ENTRIES",
            Self::LookingBack => "LOOKING_BACK",
            Self::Comparing => "COMPARING",
            Self::LookingAgain => "LOOKING_AGAIN",
            Self::LookingBackAtRefunds => "LOOKING_BACK_AT_REFUNDS",
            Self::ComparingRefunds => "COMPARING_REFUNDS",
            Self::LookingAgainAtRefunds => "LOOKING_AGAIN_AT_REFUNDS",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [
            Self::Walking,
            Self::LookingAtEntries,
            Self::LookingBack,
            Self::Comparing,
            Self::LookingAgain,
            Self::LookingBackAtRefunds,
            Self::ComparingRefunds,
            Self::LookingAgainAtRefunds,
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
    RefundStillOpen,
    RefundNotCompared,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Differs(finding) => finding.name(),
            Self::StillOpen => "STILL_OPEN",
            Self::NotCompared => "NOT_COMPARED",
            Self::RefundStillOpen => "REFUND_STILL_OPEN",
            Self::RefundNotCompared => "REFUND_NOT_COMPARED",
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
    refund_compare_from: i64,
    refund_compare_until: i64,
    refund_compared_to: i64,
    looked_after: i64,
    looked_after_payment: i64,
    asks_failed: i16,
    walk_from: Option<String>,
    walk_until: Option<String>,
    walk_after: Option<String>,
    entry_asked_after: Option<String>,
    ledger_incarnation: Option<String>,
    walked: bool,
    walk_stopped_by: Option<String>,
    ledger_went_back: bool,
    lap_id: Option<i64>,
    stop_asked: bool,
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
            refund_compare_from: row.try_get("refund_compare_from")?,
            refund_compare_until: row.try_get("refund_compare_until")?,
            refund_compared_to: row.try_get("refund_compared_to")?,
            looked_after: row.try_get("looked_after")?,
            looked_after_payment: row.try_get("looked_after_payment")?,
            asks_failed: row.try_get("asks_failed")?,
            walk_from: row.try_get("walk_from")?,
            walk_until: row.try_get("walk_until")?,
            walk_after: row.try_get("walk_after")?,
            entry_asked_after: row.try_get("entry_asked_after")?,
            ledger_incarnation: row.try_get("ledger_incarnation")?,
            walked: row.try_get("walked")?,
            walk_stopped_by: row.try_get("walk_stopped_by")?,
            ledger_went_back: row.try_get("ledger_went_back")?,
            lap_id: row.try_get("lap_id")?,
            stop_asked: row.try_get("stop_asked")?,
        })
    }
}

impl Pass {
    fn asks_at_once(&self, most: usize) -> usize {
        (most >> self.asks_failed).max(1)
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

    fn past_refund(&self, last: RefundNamed) -> Self {
        match self.phase {
            Phase::ComparingRefunds => Self {
                refund_compared_to: last.refund_id,
                ..self.clone()
            },
            _ => Self {
                looked_after: last.refund_id,
                looked_after_payment: last.payment_id,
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
    Moved(Box<Pass>),
    Ended(Ended),
    Waits(String),
    Lost,
}

#[derive(Debug)]
struct Shown {
    payment_id: i64,
    refund_id: Option<i64>,
    kind: Kind,
    payment_service: String,
    ledger: String,
    ledger_merchant: Option<i64>,
}

impl Shown {
    fn found(payment_id: i64, refund_id: Option<i64>, found: Found) -> Self {
        Self {
            payment_id,
            refund_id,
            kind: Kind::Differs(found.finding),
            payment_service: found.payment_service,
            ledger: found.ledger,
            ledger_merchant: None,
        }
    }

    fn payout(payment_id: i64, ledger_merchant: Option<i64>, found: Found) -> Self {
        Self {
            ledger_merchant,
            ..Self::found(payment_id, None, found)
        }
    }

    fn entry_key(&self) -> Option<String> {
        let refund_id = self
            .refund_id
            .filter(|_| self.kind == Kind::Differs(Finding::RefundEntryWithoutARefund))?;
        Some(
            RefundNamed {
                payment_id: self.payment_id,
                refund_id,
            }
            .entry_key(),
        )
    }
}

#[derive(Debug, Default)]
struct Counts {
    read: i64,
    matched: i64,
    still_open: i64,
    differing: i64,
    not_compared: i64,
}

impl Counts {
    fn matches(&mut self) {
        self.read += 1;
        self.matched += 1;
    }

    fn differs(&mut self) {
        self.read += 1;
        self.differing += 1;
    }

    fn shows(&mut self, kind: Kind) {
        match kind {
            Kind::Differs(_) => return self.differs(),
            Kind::StillOpen | Kind::RefundStillOpen => self.still_open += 1,
            Kind::NotCompared | Kind::RefundNotCompared => self.not_compared += 1,
        }
        self.read += 1;
    }

    fn of_a_second_look(self) -> Self {
        Self {
            read: 0,
            not_compared: self.not_compared - self.read,
            ..self
        }
    }
}

#[derive(Debug, Default)]
struct Looked {
    counts: Counts,
    shown: Vec<Shown>,
    judged: Vec<i64>,
    payouts_judged: Vec<i64>,
    payouts_agreed: Vec<i64>,
    payouts_differing: Vec<i64>,
    payouts_returned: Vec<i64>,
    refunds: RefundsLooked,
    walked: Walked,
    lap: Option<LapMoved>,
}

struct SeenByTheStep<'a> {
    payment_ids: Vec<i64>,
    refund_ids: Vec<Option<i64>>,
    kinds: Vec<&'static str>,
    payment_service: Vec<&'a str>,
    ledger: Vec<&'a str>,
    entry_keys: Vec<Option<String>>,
    ledger_merchants: Vec<Option<i64>>,
}

impl Looked {
    fn matches(&mut self, payment_id: i64) {
        self.counts.matches();
        self.judged.push(payment_id);
    }

    fn shows(&mut self, shown: Shown) {
        self.counts.shows(shown.kind);
        if shown.kind != Kind::NotCompared {
            self.judged.push(shown.payment_id);
        }
        self.shown.push(shown);
    }

    fn compares(&mut self, payment_id: i64, compared: Compared) {
        let differing = match compared.payout {
            PayoutVerdict::NotJudged => None,
            PayoutVerdict::CanStillStart | PayoutVerdict::InProgress => {
                self.payouts_judged.push(payment_id);
                None
            }
            PayoutVerdict::Agrees => {
                self.payouts_judged.push(payment_id);
                self.payouts_agreed.push(payment_id);
                None
            }
            PayoutVerdict::Differs(found) => {
                self.payouts_judged.push(payment_id);
                self.payouts_differing.push(payment_id);
                Some(Shown::payout(payment_id, compared.ledger_merchant, found))
            }
        };
        match (compared.payment, differing) {
            (None, None) => self.matches(payment_id),
            (None, Some(shown)) | (Some(shown), None) => self.shows(shown),
            (Some(payment), Some(payout)) => {
                let (counted, beside) = match payment.kind {
                    Kind::Differs(_) => (payment, payout),
                    _ => (payout, payment),
                };
                self.shows(counted);
                self.shown.push(beside);
            }
        }
    }

    fn counted_once_in(self, phase: Phase) -> Self {
        match phase {
            Phase::LookingAgain => Self {
                counts: self.counts.of_a_second_look(),
                ..self
            },
            _ => self,
        }
    }

    fn payments_looked_at(&self) -> Vec<i64> {
        let shown = self.shown.iter().map(|shown| shown.payment_id);
        shown.chain(self.judged.iter().copied()).collect()
    }

    fn seen(&self) -> SeenByTheStep<'_> {
        let shown = || self.shown.iter().chain(&self.refunds.shown);
        SeenByTheStep {
            payment_ids: shown().map(|shown| shown.payment_id).collect(),
            refund_ids: shown().map(|shown| shown.refund_id).collect(),
            kinds: shown().map(|shown| shown.kind.name()).collect(),
            payment_service: shown()
                .map(|shown| shown.payment_service.as_str())
                .collect(),
            ledger: shown().map(|shown| shown.ledger.as_str()).collect(),
            entry_keys: shown().map(Shown::entry_key).collect(),
            ledger_merchants: shown().map(|shown| shown.ledger_merchant).collect(),
        }
    }
}

fn evidence_of(payment: Option<&PaymentSeen>) -> String {
    payment.map_or_else(|| "no payment".to_owned(), PaymentSeen::evidence)
}

fn evidence_with_the_payout(payment: Option<&PaymentSeen>) -> String {
    payment.map_or_else(
        || "no payment".to_owned(),
        |payment| {
            format!(
                "{}, {}",
                payment.evidence(),
                payout_check::payout_evidence(&payment.payout)
            )
        },
    )
}

fn compared(
    payment_id: i64,
    before: Option<Look>,
    told: (&Kept, &PayoutTold, ReturnEntry),
    after: Option<Look>,
) -> Compared {
    let (kept, payout, entry) = told;
    let not_compared = |payment_service: String, ledger: String| Compared {
        payment: Some(Shown {
            payment_id,
            refund_id: None,
            kind: Kind::NotCompared,
            payment_service,
            ledger,
            ledger_merchant: None,
        }),
        payout: PayoutVerdict::NotJudged,
        ledger_merchant: None,
    };
    let (before, after) = match (before.transpose(), after.transpose()) {
        (Ok(before), Ok(after)) => (before, after),
        (Err(why), _) | (_, Err(why)) => return not_compared(why.to_string(), kept.evidence()),
    };
    let payment = match judge(before.as_ref(), kept, after.as_ref()) {
        Verdict::Agrees => None,
        Verdict::Deferred => {
            return not_compared(
                format!(
                    "{} before the ledger was asked and {} after it",
                    evidence_with_the_payout(before.as_ref()),
                    evidence_with_the_payout(after.as_ref())
                ),
                kept.evidence(),
            );
        }
        Verdict::Open => Some(Shown {
            payment_id,
            refund_id: None,
            kind: Kind::StillOpen,
            payment_service: evidence_of(before.as_ref()),
            ledger: kept.evidence(),
            ledger_merchant: None,
        }),
        Verdict::Differs(found) => Some(Shown::found(payment_id, None, found)),
    };
    Compared {
        payment,
        payout: payout_check::judge(before.as_ref(), payout, entry, after.as_ref()),
        ledger_merchant: payout.merchant(),
    }
}

struct Compared {
    payment: Option<Shown>,
    payout: PayoutVerdict,
    ledger_merchant: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub struct SeenOf {
    pub payment_id: i64,
    pub refund_id: Option<i64>,
}

#[derive(Debug, FromRow)]
struct Written {
    #[sqlx(flatten)]
    of: SeenOf,
    kind: String,
    first_seen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Logged<'a> {
    pub differing: Vec<(SeenOf, &'a str)>,
    pub not_compared: Vec<SeenOf>,
    pub others: usize,
}

pub fn logged<'a>(first_seen: impl IntoIterator<Item = (SeenOf, &'a str)>) -> Logged<'a> {
    let is_one_of = |kind: &str, kinds: [Kind; 2]| kinds.iter().any(|one| one.name() == kind);
    let mut logged = Logged {
        differing: Vec::new(),
        not_compared: Vec::new(),
        others: 0,
    };
    for (of, kind) in first_seen {
        if is_one_of(kind, [Kind::StillOpen, Kind::RefundStillOpen]) {
            continue;
        }
        if logged.differing.len() + logged.not_compared.len() == FINDINGS_LOGGED_AT_ONCE {
            logged.others += 1;
        } else if is_one_of(kind, [Kind::NotCompared, Kind::RefundNotCompared]) {
            logged.not_compared.push(of);
        } else {
            logged.differing.push((of, kind));
        }
    }
    logged
}

fn log(pass_id: i64, written: &[Written]) {
    let logged = logged(
        written
            .iter()
            .filter(|written| written.first_seen)
            .map(|written| (written.of, written.kind.as_str())),
    );
    for (of, kind) in logged.differing {
        error!(
            pass_id,
            payment_id = of.payment_id,
            refund_id = of.refund_id,
            kind,
            "A payment or its refund differs between payment-service and the ledger"
        );
    }
    for of in logged.not_compared {
        warn!(
            pass_id,
            payment_id = of.payment_id,
            refund_id = of.refund_id,
            "A payment or its refund could not be compared with the ledger in this pass"
        );
    }
    if logged.others > 0 {
        error!(
            pass_id,
            others = logged.others,
            "More payments and refunds were found for the first time in the same step and are in payment_ledger_finding"
        );
    }
}

const LEASE: &str = concat!(
    "UPDATE payment_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    leased!()
);

const STANDING: &str = "SELECT EXISTS (SELECT 1 FROM payment_ledger_pass WHERE ended_at IS NULL) AS open, \
     (SELECT started_at FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1) AS started_last";

const START: &str = "INSERT INTO payment_ledger_pass (started_at, moved_at, started_by, asked_by_change, \
         compare_from, compared_to, \
         compare_until, ceiling_id, refund_compare_from, refund_compared_to, refund_compare_until, \
         refund_ceiling_id, ceiling_read_at, walk_from, walk_bound_since, ledger_incarnation) \
     SELECT began.at, began.at, $2, $3, \
         coalesce(before.compared_to, 0), coalesce(before.compared_to, 0), \
         CASE WHEN before.waited THEN before.ceiling_id ELSE coalesce(before.compare_until, 0) END, \
         CASE WHEN before.waited IS NOT FALSE THEN greatest(newest.payment_id, before.ceiling_id, 0) \
             ELSE before.ceiling_id END, \
         coalesce(before.refund_compared_to, 0), coalesce(before.refund_compared_to, 0), \
         CASE WHEN before.waited THEN before.refund_ceiling_id ELSE coalesce(before.refund_compare_until, 0) END, \
         CASE WHEN before.waited IS NOT FALSE THEN greatest(newest.refund_id, before.refund_ceiling_id, 0) \
             ELSE before.refund_ceiling_id END, \
         CASE WHEN before.waited IS NOT FALSE THEN clock_timestamp() ELSE before.ceiling_read_at END, \
         before.place, CASE WHEN before.place IS NOT NULL THEN before.walk_bound_since END, \
         CASE WHEN before.place IS NOT NULL THEN before.ledger_incarnation END \
     FROM (SELECT $1::timestamptz AS at) began \
     CROSS JOIN (SELECT (SELECT max(payment_id) FROM payment) AS payment_id, \
             (SELECT max(refund_id) FROM refund) AS refund_id) newest \
     LEFT JOIN (SELECT compared_to, compare_until, ceiling_id, ceiling_read_at, \
             refund_compared_to, refund_compare_until, refund_ceiling_id, \
             walk_bound_since, ledger_incarnation, CASE WHEN walked THEN walk_until ELSE walk_from END AS place, \
             ceiling_read_at <= $1::timestamptz - make_interval(secs => $4) AS waited \
         FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1) before ON true \
     ON CONFLICT DO NOTHING";

const STOP_ASKED: &str =
    "SELECT stop_asked_by_change IS NOT NULL FROM payment_ledger_pass WHERE pass_id = $1";

const OPEN_RUN: &str = "SELECT pass_id AS run_id, started_at, started_by, moved_at, stop_asked_by_change, \
         leased_by, leased_until \
     FROM payment_ledger_pass WHERE ended_at IS NULL";

const LAST_RUN: &str = "SELECT pass_id AS run_id, started_at, ended_at, started_by, result, \
         stop_asked_by_change IS NOT NULL AND result = 'INCOMPLETE' AS stopped, NULL::text AS failure \
     FROM payment_ledger_pass WHERE ended_at IS NOT NULL ORDER BY pass_id DESC LIMIT 1";

const ASK_TO_STOP: &str = "UPDATE payment_ledger_pass SET stop_asked_by_change = $1 \
     WHERE ended_at IS NULL AND stop_asked_by_change IS NULL";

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
     entry_asked_after = $26, refund_compared_to = $27, \
     refunds_read = refunds_read + $28, refunds_matched = refunds_matched + $29, \
     refunds_open = refunds_open + $30, refunds_differing = refunds_differing + $31, \
     refunds_not_compared = refunds_not_compared + $32, \
     refund_compare_from = $33, refund_entries = refund_entries + $34, looked_after_payment = $35 \
     WHERE pass_id = $1 AND lease_id = $2 AND steps = $3 AND ended_at IS NULL RETURNING ",
    leased!()
);

const END: &str = "UPDATE payment_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, \
     gave_up = $4 OR pass.stop_asked_by_change IS NOT NULL, findings = seen.findings, \
     result = CASE WHEN $4 OR pass.stop_asked_by_change IS NOT NULL OR pass.not_compared > 0 OR pass.refunds_not_compared > 0 \
             OR pass.entries_not_asked > 0 \
             OR NOT pass.walked OR pass.ledger_went_back OR pass.walk_until = pass.walk_from THEN 'INCOMPLETE' \
         WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM payment_ledger_finding \
         WHERE last_pass_id = $1 \
             AND kind NOT IN ('STILL_OPEN', 'NOT_COMPARED', 'REFUND_STILL_OPEN', 'REFUND_NOT_COMPARED')) seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.steps = $3 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";

const RELEASE: &str = "UPDATE payment_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";

const SILENT_TOO_LONG: &str = "SELECT moved_at <= now() - make_interval(secs => $2) FROM payment_ledger_pass WHERE pass_id = $1";

const KEPT_OPEN_OR_DEBITED_LATE: &str = "(SELECT DISTINCT payment_id FROM payment_ledger_finding kept \
         WHERE cleared_at IS NULL AND refund_id IS NULL AND kind <> 'REFUNDS_OVER_THE_PAYMENT' \
             AND payment_id > $1 AND (payment_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM payment WHERE payment.payment_id = kept.payment_id)) \
         ORDER BY payment_id LIMIT $3) \
     UNION (SELECT payment_id FROM payment_ledger_late_debit late \
         WHERE payment_id > $1 AND (payment_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM payment WHERE payment.payment_id = late.payment_id)) \
         ORDER BY payment_id LIMIT $3) \
     UNION (SELECT payment_id FROM payment_ledger_late_payout late \
         WHERE payment_id > $1 AND (payment_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM payment WHERE payment.payment_id = late.payment_id)) \
         ORDER BY payment_id LIMIT $3) \
     ORDER BY payment_id LIMIT $3";

const LEFT_BY_THE_PASS: &str = "SELECT payment_id FROM payment_ledger_finding \
     WHERE kind = 'NOT_COMPARED' AND cleared_at IS NULL AND payment_id > $1 AND last_pass_id = $2 \
     ORDER BY payment_id LIMIT $3";

const SEEN: &str = "INSERT INTO payment_ledger_finding \
         (payment_id, refund_id, entry_key, kind, first_pass_id, last_pass_id, payment_service, ledger, ledger_merchant) \
     SELECT shown.payment_id, shown.refund_id, shown.entry_key, shown.kind, $1, $1, shown.payment_service, shown.ledger, shown.ledger_merchant \
     FROM unnest($2::bigint[], $3::bigint[], $4::text[], $5::text[], $6::text[], $7::text[], $8::bigint[]) \
         AS shown (payment_id, refund_id, kind, payment_service, ledger, entry_key, ledger_merchant) \
     ON CONFLICT (payment_id, refund_id, kind) WHERE cleared_at IS NULL AND payment_id IS NOT NULL DO UPDATE SET \
         passes_seen = payment_ledger_finding.passes_seen \
             + (payment_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         payment_service = EXCLUDED.payment_service, ledger = EXCLUDED.ledger, \
         ledger_merchant = EXCLUDED.ledger_merchant \
     RETURNING payment_id, refund_id, kind, (xmax = 0) AS first_seen";

const CLEAR_WHAT_A_JUDGED_PAYMENT_NO_LONGER_SHOWS: &str = "UPDATE payment_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE payment_id = ANY($2) AND cleared_at IS NULL \
     AND refund_id IS NULL AND kind <> 'REFUNDS_OVER_THE_PAYMENT' \
     AND (kind <> ALL($5) OR payment_id = ANY($6)) \
     AND (payment_id, kind) NOT IN (SELECT shown.payment_id, shown.kind \
         FROM unnest($3::bigint[], $4::text[]) AS shown (payment_id, kind))";

const NO_LONGER_LATE: &str = "WITH paid_out AS (DELETE FROM payment_ledger_late_payout WHERE payment_id = ANY($2)), \
     found AS (INSERT INTO payment_ledger_late_payout (payment_id) SELECT unnest($3::bigint[]) \
         ON CONFLICT DO NOTHING), \
     returned AS (INSERT INTO payment_ledger_late_payout AS late (payment_id, returned_at) \
         SELECT unnest($4::bigint[]), now() \
         ON CONFLICT (payment_id) DO UPDATE SET returned_at = EXCLUDED.returned_at \
             WHERE late.returned_at IS NULL) \
     DELETE FROM payment_ledger_late_debit WHERE payment_id = ANY($1)";

const RETURNED_LONG_AGO: &str = "SELECT payment_id FROM payment_ledger_late_payout \
     WHERE payment_id = ANY($1) AND returned_at <= now() - make_interval(secs => $2)";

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
        sqlx::query_as(LEASE)
            .bind(Uuid::new_v4())
            .bind(&self.instance)
            .bind(self.timing.leased_for.as_secs_f64())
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
            .bind(looked.counts.read)
            .bind(looked.counts.matched)
            .bind(looked.counts.still_open)
            .bind(looked.counts.differing)
            .bind(looked.counts.not_compared)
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
            .bind(next.refund_compared_to)
            .bind(looked.refunds.counts.read)
            .bind(looked.refunds.counts.matched)
            .bind(looked.refunds.counts.still_open)
            .bind(looked.refunds.counts.differing)
            .bind(looked.refunds.counts.not_compared)
            .bind(next.refund_compare_from)
            .bind(looked.walked.refund_entries)
            .bind(next.looked_after_payment)
            .fetch_optional(&mut **transaction)
            .await
    }

    async fn commit(&self, next: &Pass, looked: &Looked) -> Result<Stepped, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self.moved(&mut transaction, next, looked).await? else {
            return Ok(Stepped::Lost);
        };
        if let Some(lap) = &looked.lap
            && !lap
                .write(
                    &mut transaction,
                    looked.counts.read,
                    looked.refunds.counts.read,
                )
                .await?
        {
            return Ok(Stepped::Lost);
        }
        let seen = looked.seen();
        let mut written: Vec<Written> = Vec::new();
        if !seen.payment_ids.is_empty() {
            written = sqlx::query_as(SEEN)
                .bind(next.pass_id)
                .bind(&seen.payment_ids)
                .bind(&seen.refund_ids)
                .bind(&seen.kinds)
                .bind(&seen.payment_service)
                .bind(&seen.ledger)
                .bind(&seen.entry_keys)
                .bind(&seen.ledger_merchants)
                .fetch_all(&mut *transaction)
                .await?;
        }
        if !looked.judged.is_empty() {
            sqlx::query(CLEAR_WHAT_A_JUDGED_PAYMENT_NO_LONGER_SHOWS)
                .bind(next.pass_id)
                .bind(&looked.judged)
                .bind(&seen.payment_ids)
                .bind(&seen.kinds)
                .bind(Finding::OF_A_PAYOUT.map(Finding::name).as_slice())
                .bind(&looked.payouts_judged)
                .execute(&mut *transaction)
                .await?;
        }
        looked
            .refunds
            .clear(&mut transaction, next.pass_id, &seen)
            .await?;
        let looked_at = looked.payments_looked_at();
        if !looked_at.is_empty() {
            sqlx::query(NO_LONGER_LATE)
                .bind(looked_at)
                .bind(&looked.payouts_agreed)
                .bind(&looked.payouts_differing)
                .bind(&looked.payouts_returned)
                .execute(&mut *transaction)
                .await?;
        }
        let new_entries = looked.walked.write(&mut transaction, next.pass_id).await?;
        transaction.commit().await?;
        log(next.pass_id, &written);
        log_entries(next.pass_id, &new_entries);
        Ok(Stepped::Moved(Box::new(moved)))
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
            .bind(i64::try_from(pass.asks_at_once(PAYMENTS_ASKED_AT_ONCE)).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut looks = read_these(&self.pool, &ids).await?;
        Ok(ids.into_iter().map(|id| (id, looks.remove(&id))).collect())
    }

    pub async fn step(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if pass.stop_asked {
            info!(
                pass_id = pass.pass_id,
                "The pass over the payments and the ledger was asked to stop, so it ends INCOMPLETE and the next one goes on from where it got to"
            );
            return self.end(pass, true).await;
        }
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
                pass.asks_at_once(PAYMENTS_ASKED_AT_ONCE),
            )
            .await?
            .into_iter()
            .map(|(id, look)| (id, Some(look)))
            .collect(),
            Phase::LookingAgain => self.kept(pass, LEFT_BY_THE_PASS, pass.pass_id).await?,
            Phase::LookingBackAtRefunds => return self.look_back_at_refunds(pass).await,
            Phase::ComparingRefunds => return self.compare_refunds(pass).await,
            Phase::LookingAgainAtRefunds if pass.lap_id.is_some() => {
                return self.read_again(pass).await;
            }
            Phase::LookingAgainAtRefunds => return self.look_again_at_refunds(pass).await,
        };
        self.look(pass, first, None).await
    }

    async fn look(
        &self,
        pass: &Pass,
        first: Vec<(i64, Option<Look>)>,
        lap: Option<Lap>,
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
        let (mut answers, mut payouts, mut second) =
            (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        if !asked.is_empty() {
            let debits: Vec<String> = asked.iter().map(|id| debit_request_id(*id)).collect();
            (answers, payouts) = match self.ledger.records(&debits).await {
                Ok(read) => (read.payments, read.payouts),
                Err(why) => return self.ask_failed(pass, first, why.to_string(), lap).await,
            };
            if let Some(lap) = lap
                && payouts.values().any(|told| *told == PayoutTold::NotTold)
            {
                return self.hold_the_lap(pass, lap, PAYOUTS_NOT_TOLD).await;
            }
            second = read_these(&self.pool, &asked).await?;
        }
        let returned: BTreeSet<i64> = asked
            .iter()
            .copied()
            .filter(|id| {
                matches!(
                    payouts.get(&debit_request_id(*id)),
                    Some(PayoutTold::Kept(PayoutKept { returned: true, .. }))
                )
            })
            .collect();
        let long_ago = self.returned_long_ago(&returned).await?;
        let mut looked = Looked::default();
        for (id, before) in first {
            let debit = debit_request_id(id);
            let Some(kept) = answers.get(&debit) else {
                looked.shows(Shown {
                    payment_id: id,
                    refund_id: None,
                    kind: Kind::NotCompared,
                    payment_service: before
                        .and_then(Result::err)
                        .map_or_else(String::new, |why| why.to_string()),
                    ledger: NOT_ASKED.to_owned(),
                    ledger_merchant: None,
                });
                continue;
            };
            let payout = payouts.get(&debit).unwrap_or(&PayoutTold::NotTold);
            let entry = if long_ago.contains(&id) {
                ReturnEntry::ShouldHaveBeenRead
            } else {
                ReturnEntry::CanStillBeRead
            };
            let compared = compared(id, before, (kept, payout, entry), second.remove(&id));
            if returned.contains(&id) && compared.payout == PayoutVerdict::InProgress {
                looked.payouts_returned.push(id);
            }
            looked.compares(id, compared);
        }
        self.commit_payments(pass, (last, 0), looked, lap).await
    }

    async fn returned_long_ago(
        &self,
        returned: &BTreeSet<i64>,
    ) -> Result<BTreeSet<i64>, sqlx::Error> {
        if returned.is_empty() {
            return Ok(BTreeSet::new());
        }
        let long_ago: Vec<i64> = sqlx::query_scalar(RETURNED_LONG_AGO)
            .bind(returned.iter().copied().collect::<Vec<i64>>())
            .bind(A_RETURN_IS_RECORDED_WITHIN.as_secs_f64())
            .fetch_all(&self.pool)
            .await?;
        Ok(long_ago.into_iter().collect())
    }

    async fn commit_payments(
        &self,
        pass: &Pass,
        (last, asks_failed): (i64, i16),
        looked: Looked,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let asks_again = |next: Pass| Pass {
            asks_failed,
            ..next
        };
        let Some(lap) = lap else {
            let looked = looked.counted_once_in(pass.phase);
            return self.commit(&asks_again(pass.past(last)), &looked).await;
        };
        let read_again = Looked {
            lap: Some(lap.past_payment(last)),
            ..looked
        };
        self.commit(&asks_again(pass.clone()), &read_again).await
    }

    async fn ask_failed(
        &self,
        pass: &Pass,
        first: Vec<(i64, Option<Look>)>,
        why: String,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let [(alone, look)] = &first[..] else {
            return self.ask_for_half(pass).await;
        };
        if self.was_asked_to_stop(pass).await? {
            return self.end(pass, true).await;
        }
        if !self.the_ledger_answers().await {
            return self.wait_for_the_ledger(pass, why).await;
        }
        let mut looked = Looked::default();
        looked.shows(Shown {
            payment_id: *alone,
            refund_id: None,
            kind: Kind::NotCompared,
            payment_service: evidence_of(look.as_ref().and_then(|look| look.as_ref().ok())),
            ledger: cut(why),
            ledger_merchant: None,
        });
        self.commit_payments(pass, (*alone, pass.asks_failed), looked, lap)
            .await
    }

    async fn ask_for_half(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let half = Pass {
            asks_failed: pass.asks_failed + 1,
            ..pass.clone()
        };
        self.commit(&half, &Looked::default()).await
    }

    async fn was_asked_to_stop(&self, pass: &Pass) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(STOP_ASKED)
            .bind(pass.pass_id)
            .fetch_one(&self.pool)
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
                Stepped::Moved(moved) => *moved,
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
            Phase::LookingAgain => Pass {
                phase: Phase::LookingBackAtRefunds,
                ..pass.clone()
            },
            Phase::LookingBackAtRefunds => Pass {
                phase: Phase::ComparingRefunds,
                ..pass.clone()
            },
            Phase::ComparingRefunds => Pass {
                phase: Phase::LookingAgainAtRefunds,
                refund_compared_to: pass.refund_compare_until,
                ..pass.clone()
            },
            Phase::LookingAgainAtRefunds => return self.begin_to_read_again(pass).await,
        };
        let next = Pass {
            looked_after: 0,
            looked_after_payment: 0,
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
            refunds_compared_from = pass.refund_compare_from,
            refunds_compared_to = pass.refund_compared_to,
            walked_from = pass.walk_from,
            walked_until = pass.walk_until,
            walked = pass.walked,
            lap_id = pass.lap_id,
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
                Ok(Stepped::Moved(next)) => pass = *next,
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
}

impl Job for LedgerPass {
    fn definition(&self) -> Definition {
        Definition {
            name: JOB,
            schedule: Every {
                period: self.timing.start_every,
                offset: self.timing.start_after,
            },
        }
    }

    async fn standing(&self, holding_the_job: &mut PgConnection) -> Result<Standing, sqlx::Error> {
        let (open, started_last) = sqlx::query_as(STANDING).fetch_one(holding_the_job).await?;
        Ok(Standing { open, started_last })
    }

    async fn begin(
        &self,
        holding_the_job: &mut PgConnection,
        begun: Begun,
    ) -> Result<bool, sqlx::Error> {
        let started = sqlx::query(START)
            .bind(begun.at)
            .bind(begun.by.name())
            .bind(begun.by.change())
            .bind(self.timing.ceiling_waits_for.as_secs_f64())
            .execute(holding_the_job)
            .await?;
        Ok(started.rows_affected() == 1)
    }

    async fn ask_to_stop(
        &self,
        holding_the_job: &mut PgConnection,
        change: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(ASK_TO_STOP)
            .bind(change)
            .execute(holding_the_job)
            .await?;
        Ok(())
    }

    async fn turn(&self) -> Result<(), sqlx::Error> {
        LedgerPass::turn(self).await.map(|_| ())
    }

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        sqlx::query_as(OPEN_RUN).fetch_optional(reading).await
    }

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        sqlx::query_as(LAST_RUN).fetch_optional(reading).await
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
    oldest_open_refund: Gauge,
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
            oldest_open_refund: metrics.gauge(OLDEST_OPEN_REFUND, OLDEST_OPEN_REFUND_HELP),
            walk_held_back: metrics.gauge(WALK_HELD_BACK, WALK_HELD_BACK_HELP),
            went_back: metrics.gauge(WENT_BACK, WENT_BACK_HELP),
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let findings = counted(pool).await?;
        let (checked, oldest_open, oldest_open_refund, walk_held_back, went_back): (
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = sqlx::query_as(
            "SELECT floor(coalesce( \
                 (SELECT extract(epoch FROM max(ended_at)) FROM payment_ledger_pass WHERE result IN ('PASS', 'MISMATCH')), \
                 (SELECT extract(epoch FROM min(started_at)) FROM payment_ledger_pass), 0))::bigint, \
             (SELECT floor(coalesce(extract(epoch FROM now() - min(payment.requested_at)), 0))::bigint \
                 FROM payment_ledger_finding finding JOIN payment USING (payment_id) \
                 WHERE finding.kind = 'STILL_OPEN' AND finding.cleared_at IS NULL \
                 AND payment.payment_status = 'REQUESTED'), \
             (SELECT floor(coalesce(extract(epoch FROM now() - min(refund.requested_at)), 0))::bigint \
                 FROM payment_ledger_finding finding JOIN refund USING (refund_id) \
                 WHERE finding.kind = 'REFUND_STILL_OPEN' AND finding.cleared_at IS NULL \
                 AND refund.refund_status IN ('REQUESTED', 'AWAITING_APPROVAL')), \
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
        self.oldest_open_refund.set(oldest_open_refund);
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
        let of = |payment_id: i64| SeenOf {
            payment_id,
            refund_id: (payment_id % 2 == 0).then_some(payment_id),
        };
        let first_seen = (0..50).flat_map(|id| {
            let [kind, open] = match id % 20 {
                0 => [Kind::NotCompared, Kind::StillOpen],
                10 => [Kind::RefundNotCompared, Kind::RefundStillOpen],
                _ => [Kind::Differs(Finding::DebitDiffers), Kind::StillOpen],
            };
            [(of(id), kind.name()), (of(100 + id), open.name())]
        });

        let logged = logged(first_seen);

        assert_eq!(
            logged.differing.len() + logged.not_compared.len(),
            FINDINGS_LOGGED_AT_ONCE
        );
        assert_eq!(logged.not_compared, [of(0), of(10)]);
        assert_eq!(logged.others, 30);
    }

    #[test]
    fn the_lease_of_a_pass_is_three_times_the_longest_time_between_two_renewals() {
        assert_eq!(
            LONGEST_STEPS.map(|step| step.at_most().as_secs()),
            [115, 112, 98]
        );
        assert_eq!(LONGEST_BETWEEN_TWO_RENEWALS, Duration::from_secs(115));
        assert!(PASS_LEASED_FOR >= 3 * LONGEST_BETWEEN_TWO_RENEWALS);
        assert_eq!((PAYMENTS_ASKED_AT_ONCE >> 7).max(1), 1);
        assert_eq!(ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, 8);
    }

    #[test]
    fn a_ceiling_waits_until_no_transaction_that_was_open_when_it_was_read_can_still_commit() {
        assert!(CEILING_WAITS_FOR >= TRANSACTION + Duration::from_secs(60));
    }
}
