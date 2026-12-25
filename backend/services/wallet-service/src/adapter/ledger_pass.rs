use std::{collections::BTreeMap, time::Duration};

use jaypay_common::{
    database::{POOL_WAIT, STATEMENT},
    http_client::REQUEST_TIMEOUT,
    metrics::{Gauge, Metrics},
};
use outlast::saga::Saga;
use sqlx::{FromRow, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use tokio::time::sleep;
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{
    ledger::{ENTRIES_WALKED_AT_ONCE, Ledger, TOP_UPS_ASKED_AT_ONCE},
    ledger_findings::counted,
    top_up::{TopUp as TopUpSaga, TopUpTiming},
    top_up_reads::{own_among, read_after, read_left, read_these},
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

pub const START_A_PASS_EVERY: Duration = Duration::from_secs(60 * 60);
pub const LOOK_FOR_THE_PASS_EVERY: Duration = Duration::from_secs(60);
pub const PASS_LEASED_FOR: Duration = Duration::from_secs(5 * 60);
pub const WALK_WAITS_AT_MOST: Duration = Duration::from_secs(30 * 60);
pub const FINDINGS_CLEARED_AT_ONCE: i64 = 1_000;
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
}

impl Default for PassTiming {
    fn default() -> Self {
        Self {
            start_every: START_A_PASS_EVERY,
            leased_for: PASS_LEASED_FOR,
            walk_waits_at_most: WALK_WAITS_AT_MOST,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    pub pass_id: i64,
    pub phase: Phase,
    lease_id: Uuid,
    walk_after: Option<String>,
    walk_until: Option<String>,
    walk_verified: bool,
    walked_whole: bool,
    compare_after: Option<String>,
    compare_until: Option<String>,
    asks_failed: i16,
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
            walk_after: row.try_get("walk_after")?,
            walk_until: row.try_get("walk_until")?,
            walk_verified: row.try_get("walk_verified")?,
            walked_whole: row.try_get("walked_whole")?,
            compare_after: row.try_get("compare_after")?,
            compare_until: row.try_get("compare_until")?,
            asks_failed: row.try_get("asks_failed")?,
        })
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

macro_rules! leased {
    () => {
        "pass_id, phase, lease_id, walk_after, walk_until, walk_verified, \
         walk_verified AND NOT ledger_went_back AS walked_whole, compare_after, compare_until, asks_failed"
    };
}

const LEASE: &str = concat!(
    "UPDATE top_up_ledger_pass SET lease_id = $1, leased_by = $2, leased_until = now() + make_interval(secs => $3) \
     WHERE ended_at IS NULL AND (leased_until IS NULL OR leased_until <= now()) RETURNING ",
    leased!()
);

const START: &str = concat!(
    "INSERT INTO top_up_ledger_pass (lease_id, leased_by, leased_until, ledger_watermark) \
     SELECT $1, $2, now() + make_interval(secs => $3), \
     (SELECT ledger_watermark FROM top_up_ledger_pass ORDER BY pass_id DESC LIMIT 1) \
     WHERE NOT EXISTS (SELECT 1 FROM top_up_ledger_pass WHERE started_at > now() - make_interval(secs => $4)) \
     ON CONFLICT DO NOTHING RETURNING ",
    leased!()
);

const MOVE: &str = concat!(
    "UPDATE top_up_ledger_pass SET leased_until = now() + make_interval(secs => $3), moved_at = now(), \
     phase = $4, walk_after = $5, walk_until = $6, walk_verified = $7, compare_after = $8, \
     compare_until = CASE WHEN $9 THEN (SELECT max(request_id) FROM top_up WHERE copied_status IS NULL) \
         ELSE compare_until END, \
     asks_failed = $10, \
     ledger_went_back = ledger_went_back OR coalesce($11::text::numeric < ledger_watermark::numeric, false), \
     ledger_watermark = coalesce($11::text, ledger_watermark), \
     entries_walked = entries_walked + $12, entries_of_top_ups = entries_of_top_ups + $13, \
     top_ups_read = top_ups_read + $14, matched = matched + $15, in_progress = in_progress + $16, \
     refused = refused + $17, differing = differing + $18, not_compared = not_compared + $19 \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL RETURNING ",
    leased!()
);

const END: &str = "UPDATE top_up_ledger_pass pass SET phase = 'ENDED', ended_at = now(), \
     lease_id = NULL, leased_by = NULL, leased_until = NULL, findings = seen.findings, \
     result = CASE WHEN pass.ledger_went_back OR NOT pass.walk_verified OR pass.not_compared > 0 THEN 'INCOMPLETE' \
         WHEN seen.findings > 0 THEN 'MISMATCH' ELSE 'PASS' END \
     FROM (SELECT count(*) AS findings FROM top_up_ledger_finding \
         WHERE last_pass_id = $1 AND kind <> 'NOT_COMPARED') seen \
     WHERE pass.pass_id = $1 AND pass.lease_id = $2 AND pass.ended_at IS NULL \
     RETURNING pass.pass_id, pass.result, pass.findings";

const RELEASE: &str = "UPDATE top_up_ledger_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL \
     WHERE pass_id = $1 AND lease_id = $2 AND ended_at IS NULL";

const WALK_WAITED_TOO_LONG: &str = "SELECT moved_at <= now() - make_interval(secs => $2) FROM top_up_ledger_pass WHERE pass_id = $1";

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

const CLEAR_ENTRIES_THE_WALK_NO_LONGER_SHOWS: &str = "UPDATE top_up_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE finding_id IN (SELECT finding_id FROM top_up_ledger_finding \
         WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL AND last_pass_id < $1 \
         ORDER BY last_pass_id, finding_id LIMIT $2)";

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
        bounds_the_comparison: bool,
        watermark: Option<u64>,
        counted: Counted,
    ) -> Result<Option<Pass>, sqlx::Error> {
        sqlx::query_as(MOVE)
            .bind(next.pass_id)
            .bind(next.lease_id)
            .bind(self.timing.leased_for.as_secs_f64())
            .bind(next.phase.name())
            .bind(&next.walk_after)
            .bind(&next.walk_until)
            .bind(next.walk_verified)
            .bind(&next.compare_after)
            .bind(bounds_the_comparison)
            .bind(next.asks_failed)
            .bind(watermark.map(|watermark| watermark.to_string()))
            .bind(counted.entries_walked)
            .bind(counted.entries_of_top_ups)
            .bind(counted.top_ups_read)
            .bind(counted.matched)
            .bind(counted.in_progress)
            .bind(counted.refused)
            .bind(counted.differing)
            .bind(counted.not_compared)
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
        next: &Pass,
        bounds_the_comparison: bool,
        watermark: Option<u64>,
        counted: Counted,
        evidence: &Evidence,
        judged: &[String],
    ) -> Result<Stepped, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self
            .moved(
                &mut transaction,
                next,
                bounds_the_comparison,
                watermark,
                counted,
            )
            .await?
        else {
            return Ok(Stepped::Lost);
        };
        let kept = Self::seen(&mut transaction, next.pass_id, evidence).await?;
        if !judged.is_empty() {
            let (ids, kinds): (Vec<&str>, Vec<&str>) = evidence
                .keys()
                .map(|(request_id, finding)| (request_id.as_str(), finding.name()))
                .unzip();
            sqlx::query(CLEAR_WHAT_A_JUDGED_TOP_UP_NO_LONGER_SHOWS)
                .bind(next.pass_id)
                .bind(judged)
                .bind(ids)
                .bind(kinds)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        log(next.pass_id, &kept);
        Ok(Stepped::Moved(moved))
    }

    pub async fn step(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let size = (TOP_UPS_ASKED_AT_ONCE >> pass.asks_failed).max(1);
        match pass.phase {
            Phase::Walking => self.walk_a_page(pass).await,
            Phase::Comparing => {
                let first = match pass.compare_until.as_deref() {
                    Some(until) => {
                        read_after(&self.pool, pass.compare_after.as_deref(), until, size).await?
                    }
                    None => Vec::new(),
                };
                self.compare(pass, first).await
            }
            Phase::LookingAgain => {
                let left = read_left(
                    &self.pool,
                    pass.pass_id,
                    pass.compare_after.as_deref(),
                    size,
                )
                .await?;
                self.compare(pass, left).await
            }
        }
    }

    async fn walk_a_page(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let page = match self
            .ledger
            .entries_after(
                pass.walk_after.as_deref(),
                pass.walk_until.as_deref(),
                ENTRIES_WALKED_AT_ONCE,
            )
            .await
        {
            Ok(page) => page,
            Err(why) => return self.walk_stopped(pass, why.to_string()).await,
        };
        let mut shown: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for entry in &page.entries {
            shown
                .entry(entry.request_id.as_str())
                .or_default()
                .push(entry);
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
        let ends = page.next.is_none();
        let next = Pass {
            walk_until: page.until.clone(),
            walk_after: page.next.clone().or_else(|| pass.walk_after.clone()),
            walk_verified: ends,
            phase: if ends {
                Phase::Comparing
            } else {
                Phase::Walking
            },
            ..pass.clone()
        };
        let counted = Counted {
            entries_walked: i64::try_from(page.read).unwrap_or(i64::MAX),
            entries_of_top_ups: i64::try_from(page.entries.len()).unwrap_or(i64::MAX),
            ..Counted::default()
        };
        self.commit(&next, ends, Some(page.watermark), counted, &evidence, &[])
            .await
    }

    async fn walk_stopped(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let too_long: bool = sqlx::query_scalar(WALK_WAITED_TOO_LONG)
            .bind(pass.pass_id)
            .bind(self.timing.walk_waits_at_most.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        if !too_long {
            return Ok(Stepped::Waits(why));
        }
        warn!(
            pass_id = pass.pass_id,
            why,
            "The walk over the entries of the ledger did not move for too long, so the pass goes on to its own top-ups and ends INCOMPLETE"
        );
        let next = Pass {
            phase: Phase::Comparing,
            ..pass.clone()
        };
        self.commit(&next, true, None, Counted::default(), &Evidence::new(), &[])
            .await
    }

    async fn compare(
        &self,
        pass: &Pass,
        first: Vec<(String, Look)>,
    ) -> Result<Stepped, sqlx::Error> {
        let Some((last, _)) = first.last() else {
            return self.next_phase(pass).await;
        };
        let ids: Vec<String> = first.iter().map(|(id, _)| id.clone()).collect();
        let answers = match self.ledger.records(&ids).await {
            Ok(answers) => answers,
            Err(why) => return self.ask_failed(pass, &ids, why.to_string()).await,
        };
        let second = read_these(&self.pool, &ids).await?;
        let (mut counted, mut evidence, mut judged) =
            (Counted::default(), Evidence::new(), Vec::new());
        for (id, look) in &first {
            let Some(kept) = answers.top_ups.get(id) else {
                let why = format!("money-service left out the top-up {id}");
                return self.ask_failed(pass, &ids, why).await;
            };
            let verdict = judge(look, kept, second.get(id));
            counted.judged(&verdict);
            match verdict {
                Verdict::Deferred => {
                    evidence.insert(
                        (id.clone(), Finding::NotCompared),
                        Found::moved_between_the_two_looks(),
                    );
                }
                Verdict::Agrees(_) => judged.push(id.clone()),
                Verdict::Differs(found) => {
                    judged.push(id.clone());
                    evidence.insert((id.clone(), found.finding), found);
                }
            }
        }
        let counted = match pass.phase {
            Phase::LookingAgain => Counted {
                not_compared: -i64::try_from(judged.len()).unwrap_or(i64::MAX),
                ..counted
            },
            Phase::Walking | Phase::Comparing => Counted {
                top_ups_read: i64::try_from(first.len()).unwrap_or(i64::MAX),
                ..counted
            },
        };
        let next = Pass {
            compare_after: Some(last.clone()),
            asks_failed: 0,
            ..pass.clone()
        };
        self.commit(
            &next,
            false,
            Some(answers.watermark),
            counted,
            &evidence,
            &judged,
        )
        .await
    }

    async fn ask_failed(
        &self,
        pass: &Pass,
        ids: &[String],
        why: String,
    ) -> Result<Stepped, sqlx::Error> {
        let none = Evidence::new();
        let [alone] = ids else {
            let next = Pass {
                asks_failed: pass.asks_failed + 1,
                ..pass.clone()
            };
            return self
                .commit(&next, false, None, Counted::default(), &none, &[])
                .await;
        };
        let unknown = Uuid::new_v4().to_string();
        let alive = match self.ledger.records(std::slice::from_ref(&unknown)).await {
            Ok(answer)
                if answer.top_ups.len() == 1
                    && answer.top_ups.get(&unknown) == Some(&Records::Nothing) =>
            {
                answer.watermark
            }
            _ if pass.asks_failed == ASKS_FAILED_AND_THE_LEDGER_IS_SILENT => {
                return Ok(Stepped::Waits(why));
            }
            _ => {
                let silent = Pass {
                    asks_failed: ASKS_FAILED_AND_THE_LEDGER_IS_SILENT,
                    ..pass.clone()
                };
                return Ok(
                    match self
                        .commit(&silent, false, None, Counted::default(), &none, &[])
                        .await?
                    {
                        Stepped::Moved(_) => Stepped::Waits(why),
                        other => other,
                    },
                );
            }
        };
        let counted = match pass.phase {
            Phase::LookingAgain => Counted::default(),
            Phase::Walking | Phase::Comparing => Counted {
                top_ups_read: 1,
                not_compared: 1,
                ..Counted::default()
            },
        };
        let evidence = Evidence::from([(
            (alone.clone(), Finding::NotCompared),
            Found::not_answered_for(&why),
        )]);
        let next = Pass {
            compare_after: Some(alone.clone()),
            ..pass.clone()
        };
        self.commit(&next, false, Some(alive), counted, &evidence, &[])
            .await
    }

    async fn next_phase(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if pass.phase == Phase::LookingAgain {
            return self.end(pass).await;
        }
        let next = Pass {
            phase: Phase::LookingAgain,
            compare_after: None,
            asks_failed: 0,
            ..pass.clone()
        };
        self.commit(
            &next,
            false,
            None,
            Counted::default(),
            &Evidence::new(),
            &[],
        )
        .await
    }

    async fn end(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        let Some(held) = self
            .moved(&mut transaction, pass, false, None, Counted::default())
            .await?
        else {
            return Ok(Stepped::Lost);
        };
        if held.walked_whole {
            let cleared = sqlx::query(CLEAR_ENTRIES_THE_WALK_NO_LONGER_SHOWS)
                .bind(pass.pass_id)
                .bind(FINDINGS_CLEARED_AT_ONCE)
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            if i64::try_from(cleared).unwrap_or(i64::MAX) >= FINDINGS_CLEARED_AT_ONCE {
                transaction.commit().await?;
                return Ok(Stepped::Moved(held));
            }
        }
        let ended: Option<Ended> = sqlx::query_as(END)
            .bind(pass.pass_id)
            .bind(pass.lease_id)
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(ended) = ended else {
            return Ok(Stepped::Lost);
        };
        transaction.commit().await?;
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

    pub async fn turn_every(self, every: Duration, gauges: PassGauges) {
        loop {
            if let Err(failure) = gauges.read(&self.pool).await {
                warn!(error = %failure, "Could not read the passes over the top-ups and the ledger");
            }
            if let Err(failure) = self.turn().await {
                warn!(error = %failure, "Could not go on with the pass over the top-ups and the ledger");
            }
            sleep(every).await;
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(PASS_LEASED_FOR >= 4 * LONGEST_STEP);
        assert_eq!((TOP_UPS_ASKED_AT_ONCE >> 7).max(1), 1);
        assert_eq!(ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, 8);
    }
}
