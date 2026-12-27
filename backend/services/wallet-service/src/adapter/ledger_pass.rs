use std::{collections::BTreeMap, time::Duration};

use jaypay_common::{
    database::{POOL_WAIT, STATEMENT},
    http_client::REQUEST_TIMEOUT,
    jobs::{Begun, Definition, Every, Job, LastRun, OpenRun, Standing},
    metrics::{Gauge, Metrics},
};
use outlast::saga::Saga;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{
    ledger::{ENTRIES_WALKED_AT_ONCE, Ledger, NotWalked, TOP_UPS_ASKED_AT_ONCE, Walk},
    ledger_findings::counted,
    top_up::{TopUp as TopUpSaga, TopUpTiming},
    top_up_reads::{own_among, read_due, read_left, read_these},
};
use crate::domain::top_up_check::{
    Entry, Finding, Found, LONGEST_LEDGER_EVIDENCE, Look, Progress, Records, Verdict, judge,
};

pub const FINDINGS: &str = "jaypay_wallet_top_up_ledger_findings";
pub const FINDINGS_HELP: &str = "Open findings of the passes that check the top-ups of wallet-service against the ledger that nobody accepted as they are now, without the top-ups a pass could not compare";
pub const ACCEPTED: &str = "jaypay_wallet_top_up_ledger_findings_accepted";
pub const ACCEPTED_HELP: &str = "Open findings of the passes that check the top-ups of wallet-service against the ledger that a person accepted and that still show what was accepted";
pub const CHECKED: &str = "jaypay_wallet_top_up_ledger_checked_timestamp_seconds";
pub const CHECKED_HELP: &str = "Unix time at which the newest pass over the top-ups and the ledger ended as PASS or MISMATCH, the start of the oldest pass when none ended so, 0 when there is no pass";
pub const RUNNING_TOO_LONG: &str = "jaypay_wallet_top_ups_running_too_long";
pub const RUNNING_TOO_LONG_HELP: &str = "Top-ups whose saga has not ended after the longest wait a saga plans for and the time between two passes";

pub const JOB: &str = "check-top-ups-against-the-ledger";
pub const START_A_PASS_EVERY: Duration = Duration::from_secs(60 * 60);
pub const LOOK_FOR_THE_PASS_EVERY: Duration = Duration::from_secs(60);
pub const PASS_LEASED_FOR: Duration = Duration::from_secs(5 * 60);
pub const WALK_WAITS_AT_MOST: Duration = Duration::from_secs(30 * 60);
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
    pub leased_for: Duration,
    pub walk_waits_at_most: Duration,
    pub reads_again_for: Duration,
    pub reads_again_until_it_is: Duration,
}

impl Default for PassTiming {
    fn default() -> Self {
        Self {
            start_every: START_A_PASS_EVERY,
            leased_for: PASS_LEASED_FOR,
            walk_waits_at_most: WALK_WAITS_AT_MOST,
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
    looked_after: Option<String>,
    looked_until: Option<String>,
    asks_failed: i16,
    ledger_went_back: bool,
    moved_by_another_build: bool,
    lap_id: Option<i64>,
    stop_asked: bool,
}

impl Pass {
    fn looks_again_at_what_it_left(&self) -> bool {
        self.phase == Phase::LookingAgain && self.lap_id.is_none()
    }
}

impl TryFrom<String> for Phase {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::named(&name).ok_or_else(|| format!("a pass that is leased is in the phase {name}"))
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
    entries_of_top_ups: i64,
    top_ups_read: i64,
    matched: i64,
    in_progress: i64,
    refused: i64,
    differing: i64,
    not_compared: i64,
}

impl Counted {
    fn judged(&mut self, verdict: &Verdict) {
        match verdict {
            Verdict::Deferred => self.not_compared += 1,
            Verdict::Agrees(Progress::Settled) => self.matched += 1,
            Verdict::Agrees(Progress::Open) => self.in_progress += 1,
            Verdict::Agrees(Progress::Refused) => self.refused += 1,
            Verdict::Differs(_) => self.differing += 1,
        }
    }
}

type Evidence = BTreeMap<(String, Finding), Found>;

#[derive(Debug, FromRow)]
struct Kept {
    request_id: String,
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
    for (request_id, kind) in first_seen {
        if logged.differing.len() + logged.not_compared.len() == FINDINGS_LOGGED_AT_ONCE {
            logged.others += 1;
        } else if kind == Finding::NotCompared.name() {
            logged.not_compared.push((request_id, kind));
        } else {
            logged.differing.push((request_id, kind));
        }
    }
    logged
}

fn log(pass_id: i64, kept: &[Kept]) {
    let logged = logged(
        kept.iter()
            .filter(|kept| kept.first_seen)
            .map(|kept| (kept.request_id.as_str(), kept.kind.as_str())),
    );
    for (request_id, kind) in logged.differing {
        error!(
            pass_id,
            request_id, kind, "A top-up differs between wallet-service and the ledger"
        );
    }
    for (request_id, kind) in logged.not_compared {
        warn!(
            pass_id,
            request_id, kind, "A top-up could not be compared with the ledger in this pass"
        );
    }
    if logged.others > 0 {
        error!(
            pass_id,
            others = logged.others,
            "More top-ups were found for the first time in the same step and are in top_up_ledger_finding"
        );
    }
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
    listed: &'a [String],
    agreed_for_good: &'a [String],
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
            listed: &[],
            agreed_for_good: &[],
            lap: None,
        }
    }
}

macro_rules! leased {
    () => {
        "pass_id, phase, lease_id, entries_from, entries_until, entries_after, walked, entries_asked_after, \
         looked_after, looked_until, asks_failed, ledger_went_back, \
         moved_at <> coalesce(own_moved_at, started_at) AS moved_by_another_build, lap_id, \
         stop_asked_by_change IS NOT NULL AS stop_asked"
    };
}

macro_rules! shown_whole {
    () => {
        "pass.walked AND pass.entries_until <> pass.entries_from AND pass.entries_not_asked = 0 \
         AND pass.moved_at = coalesce(pass.own_moved_at, pass.started_at)"
    };
}

mod lap;

pub use lap::Lap;
use lap::{BEGIN, GIVEN_UP_AS_THE_LEDGER_WENT_BACK, LapMoved};

const LEASE: &str = concat!(
    "UPDATE top_up_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    leased!()
);

const STANDING: &str = "SELECT EXISTS (SELECT 1 FROM top_up_ledger_pass WHERE ended_at IS NULL) AS open, \
     (SELECT started_at FROM top_up_ledger_pass ORDER BY pass_id DESC LIMIT 1) AS started_last";

const START: &str = "INSERT INTO top_up_ledger_pass (started_at, moved_at, started_by, asked_by_change, ledger_watermark) \
     SELECT $1, $1, $2, $3, (SELECT ledger_watermark FROM top_up_ledger_pass ORDER BY pass_id DESC LIMIT 1) \
     ON CONFLICT DO NOTHING";

const OPEN_RUN: &str = "SELECT pass_id AS run_id, started_at, started_by, moved_at, stop_asked_by_change, \
         leased_by, leased_until \
     FROM top_up_ledger_pass WHERE ended_at IS NULL";

const LAST_RUN: &str = "SELECT pass_id AS run_id, started_at, ended_at, started_by, result, \
         stop_asked_by_change IS NOT NULL AND result = 'INCOMPLETE' AS stopped, NULL::text AS failure \
     FROM top_up_ledger_pass WHERE ended_at IS NOT NULL ORDER BY pass_id DESC LIMIT 1";

const ASK_TO_STOP: &str = "UPDATE top_up_ledger_pass SET stop_asked_by_change = $1 \
     WHERE ended_at IS NULL AND stop_asked_by_change IS NULL";

const STOP_ASKED: &str =
    "SELECT stop_asked_by_change IS NOT NULL FROM top_up_ledger_pass WHERE pass_id = $1";

const MOVE: &str = concat!(
    "WITH moved AS (UPDATE top_up_ledger_pass SET leased_until = now() + make_interval(secs => $3), \
     moved_at = now(), own_moved_at = now(), phase = $4, asks_failed = $5, \
     entries_from = $6, entries_until = $7, entries_after = $8, walked = $9, entries_asked_after = $10, \
     looked_after = $11, \
     looked_until = CASE WHEN $12 THEN greatest( \
             (SELECT max(request_id) FROM top_up_ledger_to_compare), \
             (SELECT max(request_id) FROM top_up_ledger_finding \
                 WHERE cleared_at IS NULL AND kind <> 'ENTRY_WITHOUT_A_TOP_UP')) \
         ELSE looked_until END, \
     entries_not_asked = entries_not_asked + $13, \
     ledger_went_back = ledger_went_back OR $14 \
         OR coalesce($15::text::numeric < ledger_watermark::numeric, false), \
     ledger_watermark = coalesce($15::text, ledger_watermark), \
     entries_walked = entries_walked + $16, entries_of_top_ups = entries_of_top_ups + $17, \
     top_ups_read = top_ups_read + $18, matched = matched + $19, in_progress = in_progress + $20, \
     refused = refused + $21, differing = differing + $22, not_compared = not_compared + $23 \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL RETURNING ",
    leased!(),
    "), agreed_for_good AS (DELETE FROM top_up_ledger_to_compare \
         WHERE request_id = ANY($24) AND EXISTS (SELECT 1 FROM moved)), \
     listed AS (INSERT INTO top_up_ledger_to_compare (request_id) \
         SELECT request_id FROM top_up \
         WHERE request_id = ANY($25) AND copied_status IS NULL AND EXISTS (SELECT 1 FROM moved) \
         ON CONFLICT (request_id) DO NOTHING), \
     lap_moved AS (UPDATE top_up_ledger_lap SET top_ups_read_to = $29, entries_until = $30, entries_read_to = $31, \
         top_ups_read = top_ups_read + $18, entries_read = entries_read + $16, held_by = left($32::text, 4000), \
         moved_at = CASE WHEN $32::text IS NULL THEN now() ELSE moved_at END, \
         ended_at = CASE WHEN $33 THEN now() END \
         WHERE lap_id = $26 AND top_ups_read_to = $27 AND entries_read_to IS NOT DISTINCT FROM $28 \
         AND ended_at IS NULL AND EXISTS (SELECT 1 FROM moved) RETURNING lap_id) \
     SELECT * FROM moved WHERE $26::bigint IS NULL OR EXISTS (SELECT 1 FROM lap_moved)"
);

const END: &str = concat!(
    "UPDATE top_up_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, findings = seen.findings, \
     walk_verified = pass.stop_asked_by_change IS NULL AND ",
    shown_whole!(),
    ", result = CASE WHEN pass.stop_asked_by_change IS NOT NULL OR pass.ledger_went_back \
         OR pass.not_compared > 0 OR NOT (",
    shown_whole!(),
    ") THEN 'INCOMPLETE' WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM top_up_ledger_finding \
         WHERE last_pass_id = $1 AND kind <> 'NOT_COMPARED' AND cleared_at IS NULL) seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings"
);

const RELEASE: &str = "UPDATE top_up_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";

const WAITED_TOO_LONG: &str = "SELECT moved_at <= now() - make_interval(secs => $2), \
     (SELECT count(*) FROM top_up_ledger_finding \
         WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL AND finding_id > $3) \
     FROM top_up_ledger_pass WHERE pass_id = $1";

const PLACE: &str = "SELECT walk_from, ledger_incarnation FROM top_up_ledger_place";

const PLACE_MOVED: &str = "UPDATE top_up_ledger_place SET walk_from = $1, ledger_incarnation = $2, moved_at = now() \
     WHERE walk_from IS NOT DISTINCT FROM $3";

const PLACE_GIVEN_UP: &str = "WITH given_up AS (UPDATE top_up_ledger_place \
         SET walk_from = NULL, ledger_incarnation = NULL, moved_at = now() WHERE walk_from IS NOT NULL RETURNING only_row), \
     lap_given_up AS (UPDATE top_up_ledger_lap SET ended_at = now(), given_up_by = $1, held_by = NULL \
         WHERE ended_at IS NULL AND EXISTS (SELECT 1 FROM given_up)) \
     SELECT count(*) FROM given_up";

const SEEN: &str = "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id, wallet_service, ledger) \
     SELECT found.request_id, found.kind, $1, $1, found.wallet_service, found.ledger \
     FROM unnest($2::text[], $3::text[], $4::text[], $5::text[]) AS found (request_id, kind, wallet_service, ledger) \
     ON CONFLICT (request_id, kind) WHERE cleared_at IS NULL DO UPDATE SET \
         passes_seen = top_up_ledger_finding.passes_seen \
             + (top_up_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         wallet_service = EXCLUDED.wallet_service, \
         ledger_walked_whole = CASE WHEN EXCLUDED.kind = 'ENTRY_WITHOUT_A_TOP_UP' \
                 AND top_up_ledger_finding.last_pass_id < EXCLUDED.last_pass_id \
                 AND (SELECT before.walk_verified FROM top_up_ledger_pass before \
                     WHERE before.pass_id = top_up_ledger_finding.last_pass_id) \
             THEN top_up_ledger_finding.ledger ELSE top_up_ledger_finding.ledger_walked_whole END, \
         ledger = CASE WHEN EXCLUDED.kind = 'ENTRY_WITHOUT_A_TOP_UP' \
                 AND top_up_ledger_finding.last_pass_id = EXCLUDED.last_pass_id \
             THEN left(concat_ws('; ', top_up_ledger_finding.ledger, EXCLUDED.ledger), $6) \
             ELSE EXCLUDED.ledger END \
     RETURNING request_id, kind, (xmax = 0) AS first_seen";

const CLEAR_WHAT_A_JUDGED_TOP_UP_NO_LONGER_SHOWS: &str = "UPDATE top_up_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE request_id = ANY($2) AND kind <> 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL \
     AND (request_id, kind) NOT IN (SELECT found.request_id, found.kind \
         FROM unnest($3::text[], $4::text[]) AS found (request_id, kind))";

const ENTRIES_ALONE: &str = "SELECT finding_id, request_id FROM top_up_ledger_finding \
     WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL AND finding_id > $1 \
     ORDER BY finding_id LIMIT $2";

const STILL_ALONE: &str = "UPDATE top_up_ledger_finding finding SET \
     passes_seen = finding.passes_seen + (finding.last_pass_id < $1)::int, \
     last_pass_id = $1, last_seen_at = now(), wallet_service = told.wallet_service, \
     ledger = told.ledger, ledger_walked_whole = told.ledger \
     FROM unnest($2::bigint[], $3::text[], $4::text[]) AS told (finding_id, wallet_service, ledger) \
     WHERE finding.finding_id = told.finding_id AND finding.cleared_at IS NULL";

const CLEAR_ENTRIES_NO_LONGER_ALONE: &str = "UPDATE top_up_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE finding_id = ANY($2) AND cleared_at IS NULL";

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
            .bind(&next.looked_after)
            .bind(moving.bounds_the_look)
            .bind(moving.entries_not_asked)
            .bind(moving.ledger_went_back)
            .bind(moving.watermark.map(|watermark| watermark.to_string()))
            .bind(counted.entries_walked)
            .bind(counted.entries_of_top_ups)
            .bind(counted.top_ups_read)
            .bind(counted.matched)
            .bind(counted.in_progress)
            .bind(counted.refused)
            .bind(counted.differing)
            .bind(counted.not_compared)
            .bind(moving.agreed_for_good)
            .bind(moving.listed)
            .bind(moving.lap.map(|lap| lap.from.lap_id))
            .bind(moving.lap.map(|lap| lap.from.top_ups_read_to.as_str()))
            .bind(
                moving
                    .lap
                    .and_then(|lap| lap.from.entries_read_to.as_deref()),
            )
            .bind(moving.lap.map(|lap| lap.to.top_ups_read_to.as_str()))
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
        let (mut ids, mut kinds, mut wallet_service, mut ledger) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for ((request_id, finding), found) in evidence {
            ids.push(request_id.as_str());
            kinds.push(finding.name());
            wallet_service.push(found.wallet_service.as_str());
            ledger.push(found.ledger.as_str());
        }
        sqlx::query_as(SEEN)
            .bind(pass_id)
            .bind(ids)
            .bind(kinds)
            .bind(wallet_service)
            .bind(ledger)
            .bind(i32::try_from(LONGEST_LEDGER_EVIDENCE).unwrap_or(i32::MAX))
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
                .map(|(request_id, finding)| (request_id.as_str(), finding.name()))
                .unzip();
            sqlx::query(CLEAR_WHAT_A_JUDGED_TOP_UP_NO_LONGER_SHOWS)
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
        if pass.moved_by_another_build {
            warn!(
                pass_id = pass.pass_id,
                "A build that does not keep the list of the top-ups moved this pass, so the pass ends INCOMPLETE"
            );
            return self.end(pass).await;
        }
        let size = (TOP_UPS_ASKED_AT_ONCE >> pass.asks_failed).max(1);
        match (pass.phase, pass.entries_asked_after) {
            (Phase::Walking, None) => self.walk(pass).await,
            (Phase::Walking, Some(after)) => self.ask_about_the_entries_alone(pass, after).await,
            (Phase::Comparing, _) => {
                let Some(until) = pass.looked_until.as_deref() else {
                    return self.next_phase(pass).await;
                };
                let due = read_due(&self.pool, pass.looked_after.as_deref(), until, size).await?;
                let Some((last, _)) = due.last() else {
                    return self.next_phase(pass).await;
                };
                let last = last.clone();
                let own = due
                    .into_iter()
                    .filter_map(|(id, look)| Some((id, look?)))
                    .collect();
                self.compare(pass, own, last, None).await
            }
            (Phase::LookingAgain, _) if pass.lap_id.is_some() => self.read_again(pass, size).await,
            (Phase::LookingAgain, _) => {
                let left =
                    read_left(&self.pool, pass.pass_id, pass.looked_after.as_deref(), size).await?;
                let Some((last, _)) = left.last() else {
                    return self.next_phase(pass).await;
                };
                let last = last.clone();
                self.compare(pass, left, last, None).await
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
        let mut shown: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for entry in &page.entries {
            shown
                .entry(entry.request_id.as_str())
                .or_default()
                .push(entry);
        }
        for entries in shown.values_mut() {
            entries.sort_by(|one, other| one.key.cmp(&other.key));
        }
        let ids: Vec<String> = shown.keys().map(|id| (*id).to_owned()).collect();
        let own = own_among(&self.pool, &ids).await?;
        let evidence: Evidence = shown
            .iter()
            .filter(|(id, _)| !own.contains(**id))
            .map(|(id, entries)| {
                (
                    ((*id).to_owned(), Finding::EntryWithoutATopUp),
                    Found::entries_without_a_top_up(entries),
                )
            })
            .collect();
        let counted = Counted {
            entries_walked: i64::try_from(page.read).unwrap_or(i64::MAX),
            entries_of_top_ups: i64::try_from(page.entries.len()).unwrap_or(i64::MAX),
            ..Counted::default()
        };
        let listed: Vec<String> = own.into_iter().collect();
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
            "The ledger is behind the place of the walk or is another ledger, so the place is given up, the old top-ups and entries are read again from the first and the pass ends INCOMPLETE"
        );
        Ok(Stepped::Moved(moved))
    }

    async fn stops_asking(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let (too_long, not_asked): (bool, i64) = sqlx::query_as(WAITED_TOO_LONG)
            .bind(pass.pass_id)
            .bind(self.timing.walk_waits_at_most.as_secs_f64())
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
            "The ledger did not answer about its entries for too long, so the pass goes on to its own top-ups and ends INCOMPLETE"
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
            .bind(i64::try_from(TOP_UPS_ASKED_AT_ONCE).unwrap_or(i64::MAX))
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
        let ids: Vec<String> = open.iter().map(|(_, id)| id.clone()).collect();
        let told = match self.ledger.entries_named(&ids).await {
            Ok(told) => told,
            Err(why) => return self.stops_asking(pass, why.to_string()).await,
        };
        let own = own_among(&self.pool, &ids).await?;
        let (mut still, mut wallet_service, mut ledger) = (Vec::new(), Vec::new(), Vec::new());
        let (mut no_longer, mut listed) = (Vec::new(), Vec::new());
        for ((finding_id, id), entries) in open.iter().zip(&told.top_ups) {
            if own.contains(id) {
                no_longer.push(*finding_id);
                listed.push(id.clone());
            } else if entries.is_empty() {
                no_longer.push(*finding_id);
            } else {
                let mut entries: Vec<&Entry> = entries.iter().collect();
                entries.sort_by(|one, other| one.key.cmp(&other.key));
                let found = Found::entries_without_a_top_up(&entries);
                still.push(*finding_id);
                wallet_service.push(found.wallet_service);
                ledger.push(found.ledger);
            }
        }
        let next = Pass {
            entries_asked_after: Some(*last),
            ..pass.clone()
        };
        let moving = Moving {
            watermark: Some(told.watermark),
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
            .bind(wallet_service)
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
        first: Vec<(String, Look)>,
        last: String,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let read = match &lap {
            Some(_) => Pass {
                asks_failed: 0,
                ..pass.clone()
            },
            None => Pass {
                looked_after: Some(last.clone()),
                asks_failed: 0,
                ..pass.clone()
            },
        };
        if first.is_empty() {
            return self.commit(&Moving::to(&read), &Evidence::new(), &[]).await;
        }
        let ids: Vec<String> = first.iter().map(|(id, _)| id.clone()).collect();
        let answers = match self.ledger.records(&ids).await {
            Ok(answers) => answers,
            Err(why) => return self.ask_failed(pass, &ids, why.to_string(), lap).await,
        };
        let second = read_these(&self.pool, &ids).await?;
        let (mut counted, mut evidence, mut judged) =
            (Counted::default(), Evidence::new(), Vec::new());
        let (mut listed, mut agreed_for_good) = (Vec::new(), Vec::new());
        for (id, look) in &first {
            let Some(kept) = answers.top_ups.get(id) else {
                let why = format!("money-service left out the top-up {id}");
                return self.ask_failed(pass, &ids, why, lap).await;
            };
            let verdict = judge(look, kept, second.get(id));
            counted.judged(&verdict);
            match verdict {
                Verdict::Deferred => {
                    listed.push(id.clone());
                    evidence.insert(
                        (id.clone(), Finding::NotCompared),
                        Found::moved_between_the_two_looks(),
                    );
                }
                Verdict::Agrees(_) => {
                    judged.push(id.clone());
                    if look.moves_no_more() {
                        agreed_for_good.push(id.clone());
                    } else {
                        listed.push(id.clone());
                    }
                }
                Verdict::Differs(found) => {
                    judged.push(id.clone());
                    listed.push(id.clone());
                    evidence.insert((id.clone(), found.finding), found);
                }
            }
        }
        let counted = if pass.looks_again_at_what_it_left() {
            Counted {
                not_compared: -i64::try_from(judged.len()).unwrap_or(i64::MAX),
                ..counted
            }
        } else {
            Counted {
                top_ups_read: i64::try_from(first.len()).unwrap_or(i64::MAX),
                ..counted
            }
        };
        let lap = lap.map(|lap| lap.past_top_up(last));
        let moving = Moving {
            watermark: Some(answers.watermark),
            counted,
            listed: &listed,
            agreed_for_good: &agreed_for_good,
            lap: lap.as_ref(),
            ..Moving::to(&read)
        };
        self.commit(&moving, &evidence, &judged).await
    }

    async fn ask_failed(
        &self,
        pass: &Pass,
        ids: &[String],
        why: String,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let none = Evidence::new();
        let [alone] = ids else {
            let next = Pass {
                asks_failed: pass.asks_failed + 1,
                ..pass.clone()
            };
            return self.commit(&Moving::to(&next), &none, &[]).await;
        };
        let stop_asked: bool = sqlx::query_scalar(STOP_ASKED)
            .bind(pass.pass_id)
            .fetch_one(&self.pool)
            .await?;
        if stop_asked {
            return self.end(pass).await;
        }
        let unknown = Uuid::new_v4().to_string();
        let alive = match self.ledger.records(std::slice::from_ref(&unknown)).await {
            Ok(answer)
                if answer.top_ups.len() == 1
                    && answer.top_ups.get(&unknown) == Some(&Records::Nothing) =>
            {
                answer.watermark
            }
            _ => return self.finds_the_ledger_silent(pass, why, lap).await,
        };
        let counted = if pass.looks_again_at_what_it_left() {
            Counted::default()
        } else {
            Counted {
                top_ups_read: 1,
                not_compared: 1,
                ..Counted::default()
            }
        };
        let evidence = Evidence::from([(
            (alone.clone(), Finding::NotCompared),
            Found::not_answered_for(&why),
        )]);
        let next = match &lap {
            Some(_) => pass.clone(),
            None => Pass {
                looked_after: Some(alone.clone()),
                ..pass.clone()
            },
        };
        let lap = lap.map(|lap| lap.past_top_up(alone.clone()));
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
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        if let Some(lap) = lap {
            return self.hold_the_lap(pass, lap, why).await;
        }
        if pass.asks_failed == ASKS_FAILED_AND_THE_LEDGER_IS_SILENT {
            return Ok(Stepped::Waits(why));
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
        let ended: Option<Ended> = sqlx::query_as(END)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(ended) = ended else {
            return Ok(Stepped::Lost);
        };
        info!(
            pass_id = ended.pass_id,
            result = %ended.result,
            findings = ended.findings,
            "A pass over the top-ups and the ledger ended"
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
                        why, "The pass over the top-ups and the ledger waits for the ledger"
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
                offset: Duration::ZERO,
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

#[derive(Clone)]
pub struct PassGauges {
    findings: Gauge,
    accepted: Gauge,
    checked: Gauge,
    running_too_long: Gauge,
    too_long: Duration,
}

impl PassGauges {
    pub fn new(metrics: &Metrics, saga: TopUpTiming, pass: PassTiming) -> Self {
        Self {
            findings: metrics.gauge(FINDINGS, FINDINGS_HELP),
            accepted: metrics.gauge(ACCEPTED, ACCEPTED_HELP),
            checked: metrics.gauge(CHECKED, CHECKED_HELP),
            running_too_long: metrics.gauge(RUNNING_TOO_LONG, RUNNING_TOO_LONG_HELP),
            too_long: saga.longest_planned_wait() + pass.start_every,
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let findings = counted(pool).await?;
        let (checked, running_too_long): (i64, i64) = sqlx::query_as(
            "SELECT floor(coalesce( \
                 (SELECT extract(epoch FROM max(ended_at)) FROM top_up_ledger_pass WHERE result IN ('PASS', 'MISMATCH')), \
                 (SELECT extract(epoch FROM min(started_at)) FROM top_up_ledger_pass), 0))::bigint, \
             (SELECT count(*) FROM outlast_saga WHERE kind = $1 AND ended_at IS NULL \
                 AND started_at < now() - make_interval(secs => $2))",
        )
        .bind(TopUpSaga::KIND)
        .bind(self.too_long.as_secs_f64())
        .fetch_one(pool)
        .await?;
        self.findings.set(findings.open);
        self.accepted.set(findings.accepted);
        self.checked.set(checked);
        self.running_too_long.set(running_too_long);
        Ok(())
    }

    pub async fn read_every(self, pool: PgPool, every: Duration) {
        loop {
            if let Err(failure) = self.read(&pool).await {
                warn!(error = %failure, "Could not read the passes over the top-ups and the ledger");
            }
            sleep(every).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::top_up_reads::READ_BY_THE_LAP;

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
    fn the_lease_of_a_pass_is_four_times_its_longest_step() {
        assert_eq!(LONGEST_STEP, Duration::from_secs(69));
        let (reads_before_the_writes, writes) = (2, 3);
        let steps: [&[&str]; 8] = [
            &[PLACE, "own_among", "", PLACE_MOVED, MOVE, SEEN],
            &[PLACE, "", PLACE_GIVEN_UP, BEGIN, MOVE],
            &[
                ENTRIES_ALONE,
                "own_among",
                "",
                MOVE,
                STILL_ALONE,
                CLEAR_ENTRIES_NO_LONGER_ALONE,
            ],
            &[
                "read_due",
                "read_these",
                "",
                MOVE,
                SEEN,
                CLEAR_WHAT_A_JUDGED_TOP_UP_NO_LONGER_SHOWS,
            ],
            &[lap::TO_BEGIN, "", MOVE, BEGIN, lap::READ_BY_THE_PASS],
            &[
                READ_BY_THE_LAP,
                "read_these",
                "",
                MOVE,
                SEEN,
                CLEAR_WHAT_A_JUDGED_TOP_UP_NO_LONGER_SHOWS,
            ],
            &[
                READ_BY_THE_LAP,
                "own_among",
                "",
                MOVE,
                lap::FOUND_BY_THE_LAP,
            ],
            &[READ_BY_THE_LAP, "", MOVE, END],
        ];
        for statements_of_a_step in steps {
            let mut halves = statements_of_a_step.split(|statement| statement.is_empty());
            assert!(halves.next().unwrap().len() <= reads_before_the_writes);
            assert!(halves.next().unwrap().len() <= writes);
        }
        assert!(
            MOVE.contains("UPDATE top_up_ledger_lap") && MOVE.contains("top_up_ledger_to_compare")
        );
        assert!(PASS_LEASED_FOR >= 4 * LONGEST_STEP);
        assert_eq!((TOP_UPS_ASKED_AT_ONCE >> 7).max(1), 1);
        assert_eq!(ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, 8);
    }
}
