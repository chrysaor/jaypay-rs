use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use jaypay_common::{
    database::{POOL_WAIT, STATEMENT},
    http_client::REQUEST_TIMEOUT,
    jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing},
    metrics::{Gauge, Metrics},
};
use serde_json::Value;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{
    ledger::{
        ENTRIES_WALKED_AT_ONCE, Ledger, NotWalked, REMITTANCES_ASKED_AT_ONCE, Walk, can_be_asked,
    },
    ledger_findings,
    remittance_reads::{Read, as_the_check_reads_it, own_among, read_due, read_left, read_these},
};
use crate::domain::ledger_check::{
    Finding, Found, LONGEST_LEDGER_EVIDENCE, Progress, Verdict, WALKED, judge,
};

pub const FINDINGS: &str = "jaypay_remittance_ledger_findings";
pub const FINDINGS_HELP: &str = "Open findings of the passes that check the remittances of remittance-service against the ledger that nobody accepted as they are now, without the remittances a pass could not compare";
pub const ACCEPTED: &str = "jaypay_remittance_ledger_findings_accepted";
pub const ACCEPTED_HELP: &str = "Open findings of the passes that check the remittances of remittance-service against the ledger that a person accepted and that still show what was accepted";
pub const CHECKED: &str = "jaypay_remittance_ledger_checked_timestamp_seconds";
pub const CHECKED_HELP: &str = "Unix time at which the newest pass over the remittances and the ledger ended as PASS or MISMATCH, the start of the oldest pass when none ended so, 0 when there is no pass";
pub const RUNNING_TOO_LONG: &str = "jaypay_remittance_ledger_pass_running_too_long";
pub const RUNNING_TOO_LONG_HELP: &str = "1 while the open pass over the remittances and the ledger started longer ago than the time between two passes, 0 otherwise";

pub const JOB: &str = "check-remittances-against-the-ledger";
pub const START_A_PASS_EVERY: Duration = Duration::from_secs(60 * 60);
pub const START_A_PASS_AFTER: Duration = Duration::from_secs(15 * 60);
pub const LOOK_FOR_THE_PASS_EVERY: Duration = Duration::from_secs(60);
pub const PASS_LEASED_FOR: Duration = Duration::from_secs(5 * 60);
pub const LEDGER_WAITED_FOR_AT_MOST: Duration = Duration::from_secs(30 * 60);
pub const READ_AGAIN_FOR: Duration = Duration::from_secs(20 * 60);
pub const READ_AGAIN_UNTIL_THE_PASS_IS: Duration = Duration::from_secs(55 * 60);
pub const FINDINGS_LOGGED_AT_ONCE: usize = 20;
pub const LONGEST_STEP: Duration = Duration::from_secs(
    2 * (POOL_WAIT.as_secs() + STATEMENT.as_secs())
        + REQUEST_TIMEOUT.as_secs()
        + POOL_WAIT.as_secs()
        + 3 * STATEMENT.as_secs(),
);
const ASKS_FAILED_AND_THE_LEDGER_IS_SILENT: i16 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassTiming {
    pub start_every: Duration,
    pub start_after: Duration,
    pub leased_for: Duration,
    pub ledger_waited_for_at_most: Duration,
    pub reads_again_for: Duration,
    pub reads_again_until_it_is: Duration,
}

impl Default for PassTiming {
    fn default() -> Self {
        Self {
            start_every: START_A_PASS_EVERY,
            start_after: START_A_PASS_AFTER,
            leased_for: PASS_LEASED_FOR,
            ledger_waited_for_at_most: LEDGER_WAITED_FOR_AT_MOST,
            reads_again_for: READ_AGAIN_FOR,
            reads_again_until_it_is: READ_AGAIN_UNTIL_THE_PASS_IS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Walking,
    Comparing,
    LookingAgain,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Walking => "WALKING",
            Self::Comparing => "COMPARING",
            Self::LookingAgain => "LOOKING_AGAIN",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [Self::Walking, Self::Comparing, Self::LookingAgain]
            .into_iter()
            .find(|phase| phase.name() == name)
    }
}

impl TryFrom<String> for Phase {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::named(&name).ok_or_else(|| format!("a pass that is leased is in the phase {name}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Pass {
    pub pass_id: i64,
    #[sqlx(try_from = "String")]
    pub phase: Phase,
    lease_id: Uuid,
    entries_from: Option<String>,
    entries_until: Option<String>,
    entries_after: Option<String>,
    walked: bool,
    entries_asked_after: Option<i64>,
    looked_after: Option<Uuid>,
    looked_until: Option<Uuid>,
    asks_failed: i16,
    ledger_went_back: bool,
    lap_id: Option<i64>,
    stop_asked: bool,
}

impl Pass {
    fn looks_again_at_what_it_left(&self) -> bool {
        self.phase == Phase::LookingAgain && self.lap_id.is_none()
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counted {
    entries_walked: i64,
    entries_of_remittances: i64,
    remittances_read: i64,
    matched: i64,
    in_progress: i64,
    differing: i64,
    not_compared: i64,
}

type Evidence = BTreeMap<(String, Finding), Found>;

#[derive(Debug, FromRow)]
struct Kept {
    named_id: String,
    kind: String,
    first_seen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Logged<'a> {
    pub differing: Vec<(&'a str, &'a str)>,
    pub not_compared: Vec<(&'a str, &'a str)>,
    pub others: usize,
}

pub fn logged<'a>(first_seen: impl IntoIterator<Item = (&'a str, &'a str)>) -> Logged<'a> {
    let mut logged = Logged {
        differing: Vec::new(),
        not_compared: Vec::new(),
        others: 0,
    };
    for (named_id, kind) in first_seen {
        if logged.differing.len() + logged.not_compared.len() == FINDINGS_LOGGED_AT_ONCE {
            logged.others += 1;
        } else if kind == Finding::NotCompared.name() {
            logged.not_compared.push((named_id, kind));
        } else {
            logged.differing.push((named_id, kind));
        }
    }
    logged
}

fn log(pass_id: i64, kept: &[Kept]) {
    let logged = logged(
        kept.iter()
            .filter(|kept| kept.first_seen)
            .map(|kept| (kept.named_id.as_str(), kept.kind.as_str())),
    );
    for (named_id, kind) in logged.differing {
        error!(
            pass_id,
            named_id, kind, "A remittance differs between remittance-service and the ledger"
        );
    }
    for (named_id, kind) in logged.not_compared {
        warn!(
            pass_id,
            named_id, kind, "A remittance could not be compared with the ledger in this pass"
        );
    }
    if logged.others > 0 {
        error!(
            pass_id,
            others = logged.others,
            "More remittances were found for the first time in the same step and are in remittance_ledger_finding"
        );
    }
}

fn told_as_ended(ended: Option<Ended>) -> Stepped {
    let Some(ended) = ended else {
        return Stepped::Lost;
    };
    info!(
        pass_id = ended.pass_id,
        result = %ended.result,
        findings = ended.findings,
        "A pass over the remittances and the ledger ended"
    );
    Stepped::Ended(ended)
}

fn many(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

fn of_a_remittance(named_id: &str) -> Option<Uuid> {
    Uuid::parse_str(named_id)
        .ok()
        .filter(|id| id.to_string() == named_id)
}

#[derive(FromRow)]
struct Place {
    walk_from: Option<String>,
    ledger_incarnation: Option<String>,
}

struct Moving<'a> {
    next: &'a Pass,
    bounds_the_look: bool,
    watermark: Option<u64>,
    ledger_went_back: bool,
    entries_not_asked: i64,
    counted: Counted,
    settled: &'a [(Uuid, Value)],
    gone: &'a [Uuid],
    listed: &'a [Uuid],
    lap: Option<&'a LapMoved>,
}

impl<'a> Moving<'a> {
    fn to(next: &'a Pass) -> Self {
        Self {
            next,
            bounds_the_look: false,
            watermark: None,
            ledger_went_back: false,
            entries_not_asked: 0,
            counted: Counted::default(),
            settled: &[],
            gone: &[],
            listed: &[],
            lap: None,
        }
    }
}

macro_rules! leased {
    () => {
        "pass_id, phase, lease_id, entries_from, entries_until, entries_after, walked, entries_asked_after, \
         looked_after, looked_until, asks_failed, ledger_went_back, lap_id, \
         stop_asked_by_change IS NOT NULL AS stop_asked"
    };
}

mod lap;

pub use lap::Lap;
use lap::{BEGIN, GIVEN_UP_AS_THE_LEDGER_WENT_BACK, LapMoved};

const LEASE: &str = concat!(
    "UPDATE remittance_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    leased!()
);

const STANDING: &str = "SELECT EXISTS (SELECT 1 FROM remittance_ledger_pass WHERE ended_at IS NULL) AS open, \
     (SELECT started_at FROM remittance_ledger_pass ORDER BY pass_id DESC LIMIT 1) AS started_last";

const START: &str = "INSERT INTO remittance_ledger_pass (started_at, moved_at, started_by, asked_by_change, ledger_watermark) \
     SELECT $1, $1, $2, $3, (SELECT ledger_watermark FROM remittance_ledger_pass ORDER BY pass_id DESC LIMIT 1) \
     ON CONFLICT DO NOTHING";

const OPEN_RUN: &str = "SELECT pass_id AS run_id, started_at, started_by, moved_at, stop_asked_by_change, \
         leased_by, leased_until \
     FROM remittance_ledger_pass WHERE ended_at IS NULL";

const LAST_RUN: &str = "SELECT pass_id AS run_id, started_at, ended_at, started_by, result, \
         stop_asked_by_change IS NOT NULL AND result = 'INCOMPLETE' AS stopped, NULL::text AS failure \
     FROM remittance_ledger_pass WHERE ended_at IS NOT NULL ORDER BY pass_id DESC LIMIT 1";

const ASK_TO_STOP: &str = "UPDATE remittance_ledger_pass SET stop_asked_by_change = $1 \
     WHERE ended_at IS NULL AND stop_asked_by_change IS NULL";

const BEFORE_IT_ASKS_AGAIN: &str = "SELECT pass.stop_asked_by_change IS NOT NULL, pass.moved_at <= now() - make_interval(secs => $2), \
     (SELECT count(*) FROM remittance_ledger_to_compare listed \
         WHERE pass.phase = 'COMPARING' AND listed.remittance_id <= pass.looked_until \
         AND (pass.looked_after IS NULL OR listed.remittance_id > pass.looked_after)) \
     FROM remittance_ledger_pass pass WHERE pass.pass_id = $1";

const MOVE: &str = concat!(
    "WITH moved AS (UPDATE remittance_ledger_pass SET leased_until = now() + make_interval(secs => $3), \
     moved_at = now(), phase = $4, asks_failed = $5, \
     entries_from = $6, entries_until = $7, entries_after = $8, walked = $9, entries_asked_after = $10, \
     looked_after = $11, \
     looked_until = CASE WHEN $12 THEN (SELECT remittance_id FROM remittance_ledger_to_compare \
             ORDER BY remittance_id DESC LIMIT 1) \
         ELSE looked_until END, \
     entries_not_asked = entries_not_asked + $13, \
     ledger_went_back = ledger_went_back OR $14 \
         OR coalesce($15::text::numeric < ledger_watermark::numeric, false), \
     ledger_watermark = coalesce($15::text, ledger_watermark), \
     entries_walked = entries_walked + $16, entries_of_remittances = entries_of_remittances + $17, \
     remittances_read = remittances_read + $18, matched = matched + $19, in_progress = in_progress + $20, \
     differing = differing + $21, not_compared = not_compared + $22 \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL RETURNING ",
    leased!(),
    "), agreed_for_good AS (DELETE FROM remittance_ledger_to_compare listed \
         USING unnest($23::uuid[], $24::jsonb[]) AS settled (remittance_id, as_read) \
         WHERE listed.remittance_id = settled.remittance_id AND EXISTS (SELECT 1 FROM moved) \
         AND settled.as_read = (SELECT to_jsonb(seen) FROM (",
    as_the_check_reads_it!(),
    " WHERE remittance.remittance_id = settled.remittance_id) seen) \
         AND NOT EXISTS (SELECT 1 FROM remittance_ledger_finding alone \
             WHERE alone.named_id = settled.remittance_id::text \
             AND alone.kind = 'ENTRY_WITHOUT_A_REMITTANCE' AND alone.cleared_at IS NULL)), \
     gone AS (DELETE FROM remittance_ledger_to_compare listed \
         WHERE listed.remittance_id = ANY($25) AND EXISTS (SELECT 1 FROM moved) \
         AND NOT EXISTS (SELECT 1 FROM remittance WHERE remittance.remittance_id = listed.remittance_id)), \
     listed AS (INSERT INTO remittance_ledger_to_compare (remittance_id) \
         SELECT remittance_id FROM remittance \
         WHERE remittance_id = ANY($26) AND EXISTS (SELECT 1 FROM moved) \
         ON CONFLICT (remittance_id) DO NOTHING), \
     lap_moved AS (UPDATE remittance_ledger_lap SET remittances_read_to = $30::uuid, \
         entries_until = $31, entries_read_to = $32, \
         remittances_read = remittances_read + $18, entries_read = entries_read + $16, \
         held_by = left($33::text, 4000), \
         moved_at = CASE WHEN $33::text IS NULL THEN now() ELSE moved_at END, \
         ended_at = CASE WHEN $34 THEN now() END \
         WHERE lap_id = $27 AND remittances_read_to IS NOT DISTINCT FROM $28::uuid \
         AND entries_read_to IS NOT DISTINCT FROM $29 \
         AND ended_at IS NULL AND EXISTS (SELECT 1 FROM moved) RETURNING lap_id) \
     SELECT * FROM moved WHERE $27::bigint IS NULL OR EXISTS (SELECT 1 FROM lap_moved)"
);

const END: &str = "UPDATE remittance_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, findings = seen.findings, \
     result = CASE WHEN pass.stop_asked_by_change IS NOT NULL OR pass.ledger_went_back OR NOT pass.walked \
         OR pass.entries_until = pass.entries_from OR pass.entries_not_asked > 0 OR pass.not_compared > 0 \
         THEN 'INCOMPLETE' WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM remittance_ledger_finding \
         WHERE last_pass_id = $1 AND kind <> 'NOT_COMPARED' AND cleared_at IS NULL) seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";

const RELEASE: &str = "UPDATE remittance_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";

const WAITED_TOO_LONG: &str = "SELECT moved_at <= now() - make_interval(secs => $2), \
     (SELECT count(*) FROM remittance_ledger_finding \
         WHERE kind = 'ENTRY_WITHOUT_A_REMITTANCE' AND cleared_at IS NULL AND finding_id > $3) \
     FROM remittance_ledger_pass WHERE pass_id = $1";

const PLACE: &str = "SELECT walk_from, ledger_incarnation FROM remittance_ledger_place";

const PLACE_MOVED: &str = "UPDATE remittance_ledger_place SET walk_from = $1, ledger_incarnation = $2, moved_at = now() \
     WHERE walk_from IS NOT DISTINCT FROM $3";

const PLACE_GIVEN_UP: &str = "WITH given_up AS (UPDATE remittance_ledger_place \
         SET walk_from = NULL, ledger_incarnation = NULL, moved_at = now() WHERE walk_from IS NOT NULL RETURNING only_row), \
     lap_given_up AS (UPDATE remittance_ledger_lap SET ended_at = now(), given_up_by = $1, held_by = NULL \
         WHERE ended_at IS NULL AND EXISTS (SELECT 1 FROM given_up)) \
     SELECT count(*) FROM given_up";

const SEEN: &str = "INSERT INTO remittance_ledger_finding (named_id, kind, first_pass_id, last_pass_id, remittance_service, ledger) \
     SELECT found.named_id, found.kind, $1, $1, found.remittance_service, found.ledger \
     FROM unnest($2::text[], $3::text[], $4::text[], $5::text[]) AS found (named_id, kind, remittance_service, ledger) \
     ON CONFLICT (named_id, kind) WHERE cleared_at IS NULL DO UPDATE SET \
         passes_seen = remittance_ledger_finding.passes_seen \
             + (remittance_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         remittance_service = EXCLUDED.remittance_service, \
         ledger = CASE WHEN EXCLUDED.kind = 'ENTRY_WITHOUT_A_REMITTANCE' \
                 AND starts_with(remittance_ledger_finding.ledger, $7) \
             THEN left(concat_ws('; ', remittance_ledger_finding.ledger, EXCLUDED.ledger), $6) \
             ELSE EXCLUDED.ledger END \
     RETURNING named_id, kind, (xmax = 0) AS first_seen";

const CLEAR_WHAT_A_JUDGED_REMITTANCE_NO_LONGER_SHOWS: &str = "UPDATE remittance_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE named_id = ANY($2) AND kind <> 'ENTRY_WITHOUT_A_REMITTANCE' AND cleared_at IS NULL \
     AND (named_id, kind) NOT IN (SELECT found.named_id, found.kind \
         FROM unnest($3::text[], $4::text[]) AS found (named_id, kind))";

const ENTRIES_ALONE: &str = "SELECT finding_id, named_id FROM remittance_ledger_finding \
     WHERE kind = 'ENTRY_WITHOUT_A_REMITTANCE' AND cleared_at IS NULL AND finding_id > $1 \
     ORDER BY finding_id LIMIT $2";

const STILL_ALONE: &str = "UPDATE remittance_ledger_finding finding SET \
     passes_seen = finding.passes_seen + (finding.last_pass_id < $1)::int, \
     last_pass_id = $1, last_seen_at = now(), ledger = coalesce(told.ledger, finding.ledger) \
     FROM unnest($2::bigint[], $3::text[]) AS told (finding_id, ledger) \
     WHERE finding.finding_id = told.finding_id AND finding.cleared_at IS NULL";

const CLEAR_ENTRIES_NO_LONGER_ALONE: &str = "UPDATE remittance_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE finding_id = ANY($2) AND cleared_at IS NULL";

const CHECKED_AND_RUNNING: &str = "SELECT floor(coalesce( \
         (SELECT extract(epoch FROM max(ended_at)) FROM remittance_ledger_pass WHERE result IN ('PASS', 'MISMATCH')), \
         (SELECT extract(epoch FROM min(started_at)) FROM remittance_ledger_pass), 0))::bigint, \
     (SELECT count(*) FROM remittance_ledger_pass WHERE ended_at IS NULL \
         AND started_at < now() - make_interval(secs => $1))";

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
        moving: &Moving<'_>,
    ) -> Result<Option<Pass>, sqlx::Error> {
        let Moving { next, counted, .. } = moving;
        let (settled, as_read): (Vec<Uuid>, Vec<&Value>) = moving
            .settled
            .iter()
            .map(|(id, as_read)| (*id, as_read))
            .unzip();
        sqlx::query_as(MOVE)
            .bind(next.pass_id)
            .bind(next.lease_id)
            .bind(self.timing.leased_for.as_secs_f64())
            .bind(next.phase.name())
            .bind(next.asks_failed)
            .bind(&next.entries_from)
            .bind(&next.entries_until)
            .bind(&next.entries_after)
            .bind(next.walked)
            .bind(next.entries_asked_after)
            .bind(next.looked_after)
            .bind(moving.bounds_the_look)
            .bind(moving.entries_not_asked)
            .bind(moving.ledger_went_back)
            .bind(moving.watermark.map(|watermark| watermark.to_string()))
            .bind(counted.entries_walked)
            .bind(counted.entries_of_remittances)
            .bind(counted.remittances_read)
            .bind(counted.matched)
            .bind(counted.in_progress)
            .bind(counted.differing)
            .bind(counted.not_compared)
            .bind(settled)
            .bind(as_read)
            .bind(moving.gone)
            .bind(moving.listed)
            .bind(moving.lap.map(|lap| lap.from.lap_id))
            .bind(moving.lap.and_then(|lap| lap.from.remittances_read_to))
            .bind(
                moving
                    .lap
                    .and_then(|lap| lap.from.entries_read_to.as_deref()),
            )
            .bind(moving.lap.and_then(|lap| lap.to.remittances_read_to))
            .bind(moving.lap.and_then(|lap| lap.to.entries_until.as_deref()))
            .bind(moving.lap.and_then(|lap| lap.to.entries_read_to.as_deref()))
            .bind(moving.lap.and_then(|lap| lap.held_by.as_deref()))
            .bind(moving.lap.is_some_and(|lap| lap.ends))
            .fetch_optional(&mut **transaction)
            .await
    }

    async fn seen(
        transaction: &mut Transaction<'static, Postgres>,
        pass_id: i64,
        evidence: &Evidence,
    ) -> Result<Vec<Kept>, sqlx::Error> {
        if evidence.is_empty() {
            return Ok(Vec::new());
        }
        let (mut ids, mut kinds, mut remittance_service, mut ledger) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for ((named_id, finding), found) in evidence {
            ids.push(named_id.as_str());
            kinds.push(finding.name());
            remittance_service.push(found.remittance_service.as_str());
            ledger.push(found.ledger.as_str());
        }
        sqlx::query_as(SEEN)
            .bind(pass_id)
            .bind(ids)
            .bind(kinds)
            .bind(remittance_service)
            .bind(ledger)
            .bind(i32::try_from(LONGEST_LEDGER_EVIDENCE).unwrap_or(i32::MAX))
            .bind(WALKED)
            .fetch_all(&mut **transaction)
            .await
    }

    async fn commit(
        &self,
        moving: &Moving<'_>,
        evidence: &Evidence,
        judged: &[String],
    ) -> Result<Stepped, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self.moved(&mut transaction, moving).await? else {
            return Ok(Stepped::Lost);
        };
        let pass_id = moved.pass_id;
        let kept = Self::seen(&mut transaction, pass_id, evidence).await?;
        if !judged.is_empty() {
            let (ids, kinds): (Vec<&str>, Vec<&str>) = evidence
                .keys()
                .map(|(named_id, finding)| (named_id.as_str(), finding.name()))
                .unzip();
            sqlx::query(CLEAR_WHAT_A_JUDGED_REMITTANCE_NO_LONGER_SHOWS)
                .bind(pass_id)
                .bind(judged)
                .bind(ids)
                .bind(kinds)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        log(pass_id, &kept);
        Ok(Stepped::Moved(moved))
    }

    pub async fn step(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if pass.stop_asked {
            info!(
                pass_id = pass.pass_id,
                "A pause of the check asked this pass to stop, so the pass ends INCOMPLETE and the next one reads what it left"
            );
            return self.end(pass).await;
        }
        let size = (REMITTANCES_ASKED_AT_ONCE >> pass.asks_failed).max(1);
        match (pass.phase, pass.entries_asked_after) {
            (Phase::Walking, None) => self.walk(pass).await,
            (Phase::Walking, Some(after)) => self.ask_about_the_entries_alone(pass, after).await,
            (Phase::Comparing, _) => {
                let Some(until) = pass.looked_until else {
                    return self.next_phase(pass).await;
                };
                let due = read_due(&self.pool, pass.looked_after, until, size).await?;
                self.compare(pass, due, None).await
            }
            (Phase::LookingAgain, _) if pass.lap_id.is_some() => self.read_again(pass, size).await,
            (Phase::LookingAgain, _) => {
                let left = read_left(&self.pool, pass.pass_id, pass.looked_after, size).await?;
                self.compare(pass, left, None).await
            }
        }
    }

    async fn walk(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let place: Place = sqlx::query_as(PLACE).fetch_one(&self.pool).await?;
        let Some(from) = pass.entries_from.as_deref().or(place.walk_from.as_deref()) else {
            return self.find_a_place(pass, &place).await;
        };
        let asked = Walk {
            after: Some(pass.entries_after.as_deref().unwrap_or(from)),
            until: pass.entries_until.as_deref(),
            size: ENTRIES_WALKED_AT_ONCE,
        };
        let page = match self.ledger.new_entries(&asked).await {
            Ok(page)
                if place.walk_from.is_some() && page.incarnation != place.ledger_incarnation =>
            {
                return self.gives_its_place_up(pass, &place).await;
            }
            Ok(page) => page,
            Err(NotWalked::WentBack) => return self.gives_its_place_up(pass, &place).await,
            Err(NotWalked::NotAnswered(why)) => {
                return self.stops_asking(pass, why.to_string()).await;
            }
        };
        let mut shown: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for entry in &page.entries {
            shown
                .entry(entry.remittance_id.as_str())
                .or_default()
                .insert(entry.key.as_str());
        }
        let named: Vec<Uuid> = shown.keys().filter_map(|id| of_a_remittance(id)).collect();
        let own = own_among(&self.pool, &named).await?;
        let evidence: Evidence = shown
            .iter()
            .filter(|(id, _)| !of_a_remittance(id).is_some_and(|id| own.contains(&id)))
            .map(|(id, keys)| {
                let keys: Vec<&str> = keys.iter().copied().collect();
                (
                    ((*id).to_owned(), Finding::EntryWithoutARemittance),
                    Found::walked_without_a_remittance(&keys),
                )
            })
            .collect();
        let counted = Counted {
            entries_walked: many(page.read),
            entries_of_remittances: many(page.entries.len()),
            ..Counted::default()
        };
        let listed: Vec<Uuid> = own.into_iter().collect();
        let mut transaction = self.pool.begin().await?;
        let reached = match page.next {
            Some(_) => false,
            None => {
                let moved = sqlx::query(PLACE_MOVED)
                    .bind(&page.until)
                    .bind(&page.incarnation)
                    .bind(from)
                    .execute(&mut *transaction)
                    .await?;
                moved.rows_affected() == 1
            }
        };
        let ends = page.next.is_none();
        let next = Pass {
            entries_from: Some(from.to_owned()),
            entries_until: Some(page.until),
            entries_after: page.next.or_else(|| pass.entries_after.clone()),
            walked: reached,
            entries_asked_after: ends.then_some(0),
            ..pass.clone()
        };
        let moving = Moving {
            watermark: Some(page.watermark),
            counted,
            listed: &listed,
            ..Moving::to(&next)
        };
        let Some(moved) = self.moved(&mut transaction, &moving).await? else {
            return Ok(Stepped::Lost);
        };
        let kept = Self::seen(&mut transaction, next.pass_id, &evidence).await?;
        transaction.commit().await?;
        log(next.pass_id, &kept);
        if ends && !reached {
            warn!(
                pass_id = next.pass_id,
                from,
                "The place of the walk over the new entries is no longer where this pass read it, so the pass keeps its own range and ends INCOMPLETE"
            );
        }
        Ok(Stepped::Moved(moved))
    }

    async fn find_a_place(&self, pass: &Pass, place: &Place) -> Result<Stepped, sqlx::Error> {
        let bound = Walk {
            after: None,
            until: None,
            size: 1,
        };
        let told = match self.ledger.new_entries(&bound).await {
            Ok(told) => told,
            Err(NotWalked::WentBack) => return self.gives_its_place_up(pass, place).await,
            Err(NotWalked::NotAnswered(why)) => {
                return self.stops_asking(pass, why.to_string()).await;
            }
        };
        let mut transaction = self.pool.begin().await?;
        sqlx::query(PLACE_MOVED)
            .bind(&told.until)
            .bind(&told.incarnation)
            .bind(None::<&str>)
            .execute(&mut *transaction)
            .await?;
        let moving = Moving {
            watermark: Some(told.watermark),
            ..Moving::to(pass)
        };
        let Some(moved) = self.moved(&mut transaction, &moving).await? else {
            return Ok(Stepped::Lost);
        };
        transaction.commit().await?;
        info!(
            pass_id = pass.pass_id,
            from = %told.until,
            "The walk over the new entries of the ledger has no place and starts at the bound the ledger told"
        );
        Ok(Stepped::Moved(moved))
    }

    async fn gives_its_place_up(&self, pass: &Pass, place: &Place) -> Result<Stepped, sqlx::Error> {
        let without_a_range = Pass {
            entries_from: None,
            entries_until: None,
            entries_after: None,
            walked: false,
            ..pass.clone()
        };
        if place.walk_from.is_none() && pass.ledger_went_back {
            warn!(
                pass_id = pass.pass_id,
                "The ledger refuses a walk without a place too, so this pass walks no new entry and ends INCOMPLETE"
            );
            let next = Pass {
                entries_asked_after: Some(0),
                ..without_a_range
            };
            return self.commit(&Moving::to(&next), &Evidence::new(), &[]).await;
        }
        let mut transaction = self.pool.begin().await?;
        let given_up: i64 = sqlx::query_scalar(PLACE_GIVEN_UP)
            .bind(GIVEN_UP_AS_THE_LEDGER_WENT_BACK)
            .fetch_one(&mut *transaction)
            .await?;
        if given_up == 1 {
            sqlx::query(BEGIN)
                .bind(true)
                .execute(&mut *transaction)
                .await?;
        }
        let moving = Moving {
            ledger_went_back: true,
            ..Moving::to(&without_a_range)
        };
        let Some(moved) = self.moved(&mut transaction, &moving).await? else {
            return Ok(Stepped::Lost);
        };
        transaction.commit().await?;
        error!(
            pass_id = pass.pass_id,
            place = place.walk_from.as_deref(),
            "The ledger is behind the place of the walk or is another ledger, so the place is given up, the old remittances are read again from the first and the pass ends INCOMPLETE"
        );
        Ok(Stepped::Moved(moved))
    }

    async fn stops_asking(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let (too_long, not_asked): (bool, i64) = sqlx::query_as(WAITED_TOO_LONG)
            .bind(pass.pass_id)
            .bind(self.timing.ledger_waited_for_at_most.as_secs_f64())
            .bind(pass.entries_asked_after.unwrap_or(0))
            .fetch_one(&self.pool)
            .await?;
        if !too_long {
            return Ok(Stepped::Waits(why));
        }
        warn!(
            pass_id = pass.pass_id,
            why,
            not_asked,
            "The ledger did not answer about its entries for too long, so the pass goes on to its own remittances and ends INCOMPLETE"
        );
        let next = Pass {
            phase: Phase::Comparing,
            ..pass.clone()
        };
        let moving = Moving {
            bounds_the_look: true,
            entries_not_asked: not_asked,
            ..Moving::to(&next)
        };
        self.commit(&moving, &Evidence::new(), &[]).await
    }

    async fn ask_about_the_entries_alone(
        &self,
        pass: &Pass,
        after: i64,
    ) -> Result<Stepped, sqlx::Error> {
        let open: Vec<(i64, String)> = sqlx::query_as(ENTRIES_ALONE)
            .bind(after)
            .bind(many(REMITTANCES_ASKED_AT_ONCE))
            .fetch_all(&self.pool)
            .await?;
        let Some((last, _)) = open.last() else {
            let next = Pass {
                phase: Phase::Comparing,
                ..pass.clone()
            };
            let moving = Moving {
                bounds_the_look: true,
                ..Moving::to(&next)
            };
            return self.commit(&moving, &Evidence::new(), &[]).await;
        };
        let asked: Vec<String> = open
            .iter()
            .filter(|(_, id)| can_be_asked(id))
            .map(|(_, id)| id.clone())
            .collect();
        let (told, watermark) = if asked.is_empty() {
            (BTreeMap::new(), None)
        } else {
            match self.ledger.kept_of(&asked).await {
                Ok(told) => (
                    asked
                        .iter()
                        .map(String::as_str)
                        .zip(told.remittances)
                        .collect(),
                    Some(told.watermark),
                ),
                Err(why) => return self.stops_asking(pass, why.to_string()).await,
            }
        };
        let named: Vec<Uuid> = open
            .iter()
            .filter_map(|(_, id)| of_a_remittance(id))
            .collect();
        let own = own_among(&self.pool, &named).await?;
        let (mut still, mut ledger) = (Vec::new(), Vec::new());
        let (mut no_longer, mut listed) = (Vec::new(), Vec::new());
        for (finding_id, id) in &open {
            match (of_a_remittance(id), told.get(id.as_str())) {
                (Some(remittance), _) if own.contains(&remittance) => {
                    no_longer.push(*finding_id);
                    listed.push(remittance);
                }
                (_, Some(kept)) if kept.keeps_nothing() => no_longer.push(*finding_id),
                (_, kept) => {
                    still.push(*finding_id);
                    ledger.push(kept.map(|kept| Found::kept_without_a_remittance(kept).ledger));
                }
            }
        }
        let next = Pass {
            entries_asked_after: Some(*last),
            ..pass.clone()
        };
        let moving = Moving {
            watermark,
            listed: &listed,
            ..Moving::to(&next)
        };
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self.moved(&mut transaction, &moving).await? else {
            return Ok(Stepped::Lost);
        };
        sqlx::query(STILL_ALONE)
            .bind(pass.pass_id)
            .bind(still)
            .bind(ledger)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(CLEAR_ENTRIES_NO_LONGER_ALONE)
            .bind(pass.pass_id)
            .bind(no_longer)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Stepped::Moved(moved))
    }

    async fn compare(
        &self,
        pass: &Pass,
        first: Vec<(Uuid, Option<Read>)>,
        lap: Option<LapMoved>,
    ) -> Result<Stepped, sqlx::Error> {
        let Some((last, _)) = first.last() else {
            return self.next_phase(pass).await;
        };
        let read = Pass {
            looked_after: if lap.is_some() {
                pass.looked_after
            } else {
                Some(*last)
            },
            asks_failed: 0,
            ..pass.clone()
        };
        let ids: Vec<Uuid> = first.iter().map(|(id, _)| *id).collect();
        let names: Vec<String> = ids.iter().map(Uuid::to_string).collect();
        let answers = match self.ledger.kept_of(&names).await {
            Ok(answers) => answers,
            Err(why) => return self.ask_failed(pass, &ids, why.to_string(), lap).await,
        };
        let second = read_these(&self.pool, &ids).await?;
        let (mut counted, mut evidence, mut judged) =
            (Counted::default(), Evidence::new(), Vec::new());
        let (mut listed, mut settled, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        let mut judged_now = 0;
        for (((id, first), name), kept) in first.iter().zip(names).zip(&answers.remittances) {
            let Some(first) = first else {
                gone.push(*id);
                if !kept.keeps_nothing() {
                    evidence.insert(
                        (name.clone(), Finding::EntryWithoutARemittance),
                        Found::kept_without_a_remittance(kept),
                    );
                }
                judged.push(name);
                continue;
            };
            counted.remittances_read += 1;
            let verdict = if second.get(id) == Some(first) {
                let look = first.row.clone().look();
                judge(&look, kept, &look)
            } else {
                Verdict::Deferred
            };
            match verdict {
                Verdict::Deferred => {
                    counted.not_compared += 1;
                    listed.push(*id);
                    evidence.insert(
                        (name, Finding::NotCompared),
                        Found::moved_between_the_two_looks(),
                    );
                }
                Verdict::Differs(found) if found.finding == Finding::NotCompared => {
                    counted.not_compared += 1;
                    listed.push(*id);
                    evidence.insert((name, found.finding), found);
                }
                Verdict::Agrees(progress) => {
                    judged_now += 1;
                    judged.push(name);
                    match progress {
                        Progress::Settled => {
                            counted.matched += 1;
                            settled.push((*id, first.as_read.clone()));
                        }
                        Progress::Open => {
                            counted.in_progress += 1;
                            if lap.is_some() {
                                listed.push(*id);
                            }
                        }
                    }
                }
                Verdict::Differs(found) => {
                    judged_now += 1;
                    counted.differing += 1;
                    listed.push(*id);
                    evidence.insert((name.clone(), found.finding), found);
                    judged.push(name);
                }
            }
        }
        let counted = if pass.looks_again_at_what_it_left() {
            Counted {
                remittances_read: 0,
                not_compared: -judged_now,
                ..counted
            }
        } else {
            counted
        };
        let moving = Moving {
            watermark: Some(answers.watermark),
            counted,
            settled: &settled,
            gone: &gone,
            listed: &listed,
            lap: lap.as_ref(),
            ..Moving::to(&read)
        };
        self.commit(&moving, &evidence, &judged).await
    }

    async fn ask_failed(
        &self,
        pass: &Pass,
        ids: &[Uuid],
        why: String,
        lap: Option<LapMoved>,
    ) -> Result<Stepped, sqlx::Error> {
        let none = Evidence::new();
        let [alone] = ids else {
            let next = Pass {
                asks_failed: pass.asks_failed + 1,
                ..pass.clone()
            };
            return self.commit(&Moving::to(&next), &none, &[]).await;
        };
        let (stop_asked, waited_too_long, left): (bool, bool, i64) =
            sqlx::query_as(BEFORE_IT_ASKS_AGAIN)
                .bind(pass.pass_id)
                .bind(self.timing.ledger_waited_for_at_most.as_secs_f64())
                .fetch_one(&self.pool)
                .await?;
        if stop_asked {
            return self.end(pass).await;
        }
        let unknown = Uuid::new_v4().to_string();
        let alive = match self.ledger.kept_of(std::slice::from_ref(&unknown)).await {
            Ok(answer) if answer.remittances.iter().all(|kept| kept.keeps_nothing()) => {
                answer.watermark
            }
            _ => {
                if let Some(lap) = lap {
                    return self.hold_the_lap(pass, lap.from, why).await;
                }
                let left = waited_too_long.then_some(left);
                return self.finds_the_ledger_silent(pass, why, left).await;
            }
        };
        let counted = if pass.looks_again_at_what_it_left() {
            Counted::default()
        } else {
            Counted {
                remittances_read: 1,
                not_compared: 1,
                ..Counted::default()
            }
        };
        let evidence = Evidence::from([(
            (alone.to_string(), Finding::NotCompared),
            Found::not_answered_for(&why),
        )]);
        let next = Pass {
            looked_after: if lap.is_some() {
                pass.looked_after
            } else {
                Some(*alone)
            },
            ..pass.clone()
        };
        let moving = Moving {
            watermark: Some(alive),
            counted,
            listed: ids,
            lap: lap.as_ref(),
            ..Moving::to(&next)
        };
        self.commit(&moving, &evidence, &[]).await
    }

    async fn finds_the_ledger_silent(
        &self,
        pass: &Pass,
        why: String,
        left_after_too_long_a_wait: Option<i64>,
    ) -> Result<Stepped, sqlx::Error> {
        if pass.asks_failed == ASKS_FAILED_AND_THE_LEDGER_IS_SILENT {
            return match left_after_too_long_a_wait {
                Some(left) => self.gives_the_ledger_up(pass, why, left).await,
                None => Ok(Stepped::Waits(why)),
            };
        }
        let silent = Pass {
            asks_failed: ASKS_FAILED_AND_THE_LEDGER_IS_SILENT,
            ..pass.clone()
        };
        let kept = self
            .commit(&Moving::to(&silent), &Evidence::new(), &[])
            .await?;
        Ok(match kept {
            Stepped::Moved(_) => Stepped::Waits(why),
            other => other,
        })
    }

    async fn gives_the_ledger_up(
        &self,
        pass: &Pass,
        why: String,
        left: i64,
    ) -> Result<Stepped, sqlx::Error> {
        warn!(
            pass_id = pass.pass_id,
            why,
            left,
            "The ledger did not answer about the remittances for too long, so the pass ends INCOMPLETE and the next one compares what it left"
        );
        let moving = Moving {
            counted: Counted {
                remittances_read: left,
                not_compared: left,
                ..Counted::default()
            },
            ..Moving::to(pass)
        };
        let mut transaction = self.pool.begin().await?;
        if self.moved(&mut transaction, &moving).await?.is_none() {
            return Ok(Stepped::Lost);
        }
        let ended = Self::ended(&mut transaction, pass).await?;
        transaction.commit().await?;
        Ok(told_as_ended(ended))
    }

    async fn next_phase(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if pass.phase == Phase::LookingAgain {
            return self.begin_to_read_again(pass).await;
        }
        let next = Pass {
            phase: Phase::LookingAgain,
            looked_after: None,
            asks_failed: 0,
            ..pass.clone()
        };
        self.commit(&Moving::to(&next), &Evidence::new(), &[]).await
    }

    async fn end(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let mut connection = self.pool.acquire().await?;
        Self::ended(&mut connection, pass).await.map(told_as_ended)
    }

    async fn ended(
        connection: &mut PgConnection,
        pass: &Pass,
    ) -> Result<Option<Ended>, sqlx::Error> {
        sqlx::query_as(END)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .fetch_optional(connection)
            .await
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
                        why, "The pass over the remittances and the ledger waits for the ledger"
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

    async fn open_run(&self, reading: &mut PgConnection) -> Result<Option<OpenRun>, sqlx::Error> {
        sqlx::query_as(OPEN_RUN).fetch_optional(reading).await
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

    async fn last_run(&self, reading: &mut PgConnection) -> Result<Option<LastRun>, sqlx::Error> {
        sqlx::query_as(LAST_RUN).fetch_optional(reading).await
    }
}

#[derive(Clone)]
pub struct PassGauges {
    findings: Gauge,
    accepted: Gauge,
    checked: Gauge,
    running_too_long: Gauge,
    too_long: Duration,
}

impl PassGauges {
    pub fn new(metrics: &Metrics, pass: PassTiming) -> Self {
        Self {
            findings: metrics.gauge(FINDINGS, FINDINGS_HELP),
            accepted: metrics.gauge(ACCEPTED, ACCEPTED_HELP),
            checked: metrics.gauge(CHECKED, CHECKED_HELP),
            running_too_long: metrics.gauge(RUNNING_TOO_LONG, RUNNING_TOO_LONG_HELP),
            too_long: pass.start_every,
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let counted = ledger_findings::counted(pool).await?;
        let (checked, running_too_long): (i64, i64) = sqlx::query_as(CHECKED_AND_RUNNING)
            .bind(self.too_long.as_secs_f64())
            .fetch_one(pool)
            .await?;
        self.findings.set(counted.open);
        self.accepted.set(counted.accepted);
        self.checked.set(checked);
        self.running_too_long.set(running_too_long);
        Ok(())
    }

    pub async fn read_every(self, pool: PgPool, every: Duration) {
        loop {
            if let Err(failure) = self.read(&pool).await {
                warn!(error = %failure, "Could not read the passes over the remittances and the ledger");
            }
            sleep(every).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::remittance_reads::{
        OWN_AMONG, READ_BY_THE_LAP, READ_DUE, READ_LEFT, READ_THESE,
    };

    #[test]
    fn a_step_logs_twenty_of_the_findings_it_saw_first_and_counts_the_others() {
        let ids: Vec<String> = (0..50).map(|number| format!("r-{number:02}")).collect();
        let first_seen = ids.iter().enumerate().map(|(number, id)| {
            let kind = if number % 10 == 0 {
                "NOT_COMPARED"
            } else {
                "MISSING"
            };
            (id.as_str(), kind)
        });

        let logged = logged(first_seen);

        assert_eq!(
            logged.differing.len() + logged.not_compared.len(),
            FINDINGS_LOGGED_AT_ONCE
        );
        assert_eq!(
            logged.not_compared,
            [("r-00", "NOT_COMPARED"), ("r-10", "NOT_COMPARED")]
        );
        assert_eq!(logged.others, 30);
        assert_eq!(super::logged([("r-1", "MISSING")]).others, 0);
    }

    #[test]
    fn a_step_reads_twice_asks_the_ledger_once_and_writes_three_statements_within_its_lease() {
        assert_eq!(LONGEST_STEP, Duration::from_secs(69));
        let (reads, writes) = (2, 3);
        let asks = "ask";
        let steps: [&[&str]; 17] = [
            &[PLACE, asks, OWN_AMONG, "", PLACE_MOVED, MOVE, SEEN],
            &[PLACE, asks, "", PLACE_MOVED, MOVE],
            &[PLACE, asks, "", PLACE_GIVEN_UP, BEGIN, MOVE],
            &[PLACE, asks, WAITED_TOO_LONG, "", MOVE],
            &[
                ENTRIES_ALONE,
                asks,
                OWN_AMONG,
                "",
                MOVE,
                STILL_ALONE,
                CLEAR_ENTRIES_NO_LONGER_ALONE,
            ],
            &[
                READ_DUE,
                asks,
                READ_THESE,
                "",
                MOVE,
                SEEN,
                CLEAR_WHAT_A_JUDGED_REMITTANCE_NO_LONGER_SHOWS,
            ],
            &[
                READ_LEFT,
                asks,
                READ_THESE,
                "",
                MOVE,
                SEEN,
                CLEAR_WHAT_A_JUDGED_REMITTANCE_NO_LONGER_SHOWS,
            ],
            &[READ_DUE, asks, BEFORE_IT_ASKS_AGAIN, asks, "", MOVE, SEEN],
            &[READ_DUE, asks, BEFORE_IT_ASKS_AGAIN, asks, "", MOVE, END],
            &[lap::TO_BEGIN, "", MOVE, BEGIN, lap::READ_BY_THE_PASS],
            &[
                READ_BY_THE_LAP,
                asks,
                READ_THESE,
                "",
                MOVE,
                SEEN,
                CLEAR_WHAT_A_JUDGED_REMITTANCE_NO_LONGER_SHOWS,
            ],
            &[
                READ_BY_THE_LAP,
                asks,
                BEFORE_IT_ASKS_AGAIN,
                asks,
                "",
                MOVE,
                SEEN,
            ],
            &[
                READ_BY_THE_LAP,
                asks,
                BEFORE_IT_ASKS_AGAIN,
                asks,
                "",
                MOVE,
                END,
            ],
            &[READ_BY_THE_LAP, "", END],
            &[READ_BY_THE_LAP, "", MOVE],
            &[
                READ_BY_THE_LAP,
                asks,
                OWN_AMONG,
                "",
                MOVE,
                lap::FOUND_BY_THE_LAP,
            ],
            &[READ_BY_THE_LAP, asks, "", MOVE, END],
        ];
        for (number, statements_of_a_step) in steps.into_iter().enumerate() {
            let mut halves = statements_of_a_step.split(|statement| statement.is_empty());
            let before: Vec<&str> = halves.next().unwrap().to_vec();
            let asked = before
                .iter()
                .filter(|statement| **statement == asks)
                .count();
            let after_the_stop_was_read_again = before
                .iter()
                .skip_while(|statement| **statement != BEFORE_IT_ASKS_AGAIN)
                .filter(|statement| **statement == asks)
                .count();
            assert!(asked - after_the_stop_was_read_again <= 1, "{number}");
            assert!(after_the_stop_was_read_again <= 1, "{number}");
            assert!(before.len() - asked <= reads, "{number}");
            assert!(halves.next().unwrap().len() <= writes, "{number}");
        }
        for writes_nothing_else in [MOVE, SEEN, STILL_ALONE, END, PLACE_MOVED, PLACE_GIVEN_UP] {
            assert!(!writes_nothing_else.contains("UPDATE remittance "));
            assert!(!writes_nothing_else.contains("INTO remittance "));
            assert!(!writes_nothing_else.contains("DELETE FROM remittance "));
        }
        for writes_nothing_else in [BEGIN, lap::READ_BY_THE_PASS, lap::FOUND_BY_THE_LAP] {
            assert!(!writes_nothing_else.contains("UPDATE remittance "));
            assert!(!writes_nothing_else.contains("INTO remittance "));
        }
        assert!(lap::FOUND_BY_THE_LAP.contains("DO NOTHING"));
        assert!(!lap::FOUND_BY_THE_LAP.contains("DO UPDATE"));
        assert!(MOVE.contains("DELETE FROM remittance_ledger_to_compare"));
        assert!(MOVE.contains("UPDATE remittance_ledger_lap"));
        let with_a_second_question = LONGEST_STEP + REQUEST_TIMEOUT + POOL_WAIT + STATEMENT;
        assert!(PASS_LEASED_FOR >= 3 * with_a_second_question);
        assert!(PASS_LEASED_FOR >= 4 * LONGEST_STEP);
        assert_eq!((REMITTANCES_ASKED_AT_ONCE >> 7).max(1), 1);
        assert_eq!(ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, 8);
    }
}
