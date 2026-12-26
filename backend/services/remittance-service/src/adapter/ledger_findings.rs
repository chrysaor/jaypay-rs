use jaypay_common::{
    instant,
    paging::{Listed, Page},
    staff::StaffReason,
};
use serde::Serialize;
use sqlx::{FromRow, PgPool, Row, postgres::PgRow};
use time::OffsetDateTime;
use tracing::info;

use crate::domain::ledger_check::{
    Finding as Kind, LONGEST_LEDGER_EVIDENCE, LONGEST_REMITTANCE_EVIDENCE,
    tells_only_what_was_walked,
};

const ACCEPT: &str = "ACCEPT";
const WITHDRAW: &str = "WITHDRAW";

macro_rules! with_its_last_action {
    () => {
        "remittance_ledger_finding finding \
         LEFT JOIN LATERAL ( \
             SELECT taken.action_id, taken.action, taken.staff, taken.reason_code, taken.reason, taken.reference, \
                 taken.remittance_service AS accepted_remittance_service, taken.ledger AS accepted_ledger, \
                 taken.acted_at \
             FROM remittance_ledger_finding_action taken WHERE taken.finding_id = finding.finding_id \
             ORDER BY taken.action_id DESC LIMIT 1) latest ON true"
    };
}

macro_rules! state {
    () => {
        "CASE WHEN finding.cleared_at IS NOT NULL THEN 'CLEARED' \
         WHEN finding.kind = 'NOT_COMPARED' THEN 'NOT_COMPARED' \
         WHEN latest.action = 'ACCEPT' \
             AND latest.accepted_remittance_service IS NOT DISTINCT FROM finding.remittance_service \
             AND latest.accepted_ledger IS NOT DISTINCT FROM finding.ledger \
         THEN 'ACCEPTED' ELSE 'OPEN' END"
    };
}

macro_rules! findings {
    () => {
        concat!(
            "SELECT finding.finding_id, finding.named_id, finding.kind, ",
            state!(),
            " AS state, finding.passes_seen, finding.first_pass_id, finding.last_pass_id, \
             finding.first_seen_at, finding.last_seen_at, finding.remittance_service, finding.ledger, \
             finding.cleared_pass_id, finding.cleared_at, latest.* FROM ",
            with_its_last_action!()
        )
    };
}

const EVERY_FINDING: &str = concat!(
    findings!(),
    " WHERE ($1::bigint IS NULL OR finding.finding_id < $1) ORDER BY finding.finding_id DESC LIMIT $2"
);

const FINDINGS_IN_A_STATE: &str = concat!(
    findings!(),
    " WHERE finding.cleared_at IS NULL AND ($1::bigint IS NULL OR finding.finding_id < $1) AND ",
    state!(),
    " = $3 ORDER BY finding.finding_id DESC LIMIT $2"
);

const ONE_FINDING: &str = concat!(findings!(), " WHERE finding.finding_id = $1");

const COUNTED: &str = concat!(
    "SELECT count(*) FILTER (WHERE state = 'OPEN'), count(*) FILTER (WHERE state = 'ACCEPTED') FROM (SELECT ",
    state!(),
    " AS state FROM ",
    with_its_last_action!(),
    " WHERE finding.cleared_at IS NULL) counted"
);

const KNOWN: &str = "SELECT EXISTS (SELECT 1 FROM remittance_ledger_finding WHERE finding_id = $1)";

const ACTIONS: &str = "SELECT action_id, action, staff, reason_code, reason, reference, \
     remittance_service AS accepted_remittance_service, ledger AS accepted_ledger, acted_at \
     FROM remittance_ledger_finding_action \
     WHERE finding_id = $1 AND ($2::bigint IS NULL OR action_id < $2) ORDER BY action_id DESC LIMIT $3";

const PASSES: &str = "SELECT pass_id, phase, result, started_at, started_by, asked_by_change, moved_at, ended_at, walked, \
     entries_from, entries_until, entries_not_asked, stop_asked_by_change, \
     coalesce(result = 'INCOMPLETE' AND stop_asked_by_change IS NOT NULL, false) AS stopped, \
     ledger_went_back, asks_failed, leased_by, leased_until, entries_walked, entries_of_remittances, \
     remittances_read, matched, in_progress, differing, not_compared, findings, lap_id, lap_read_since \
     FROM remittance_ledger_pass WHERE ($1::bigint IS NULL OR pass_id < $1) ORDER BY pass_id DESC LIMIT $2";

const LAPS: &str = "SELECT lap_id, started_at, moved_at, ended_at, after_the_ledger_went_back, \
     CASE WHEN remittances_read_to IS DISTINCT FROM remittances_until THEN 'REMITTANCES' ELSE 'ENTRIES' END AS reads, \
     remittances_read, entries_read, held_by, given_up_by FROM remittance_ledger_lap WHERE lap_id = ANY($1)";

const WAITING: &str = "SELECT count(*) AS remittances, min(listed_at) AS oldest_listed_at FROM remittance_ledger_to_compare";

const HOLD: &str =
    "SELECT finding_id FROM remittance_ledger_finding WHERE finding_id = $1 FOR UPDATE";

const KEEP: &str = "INSERT INTO remittance_ledger_finding_action \
     (finding_id, action, staff, reason_code, reason, reference, remittance_service, ledger) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";

fn instant_text<S: serde::Serializer>(
    at: &OffsetDateTime,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&instant::text(*at))
}

fn instant_text_or_none<S: serde::Serializer>(
    at: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    at.map(instant::text).serialize(serializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Open,
    Accepted,
    NotCompared,
    All,
}

impl Shown {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "open" => Some(Self::Open),
            "accepted" => Some(Self::Accepted),
            "not-compared" => Some(Self::NotCompared),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    fn state(self) -> Option<&'static str> {
        match self {
            Self::Open => Some("OPEN"),
            Self::Accepted => Some("ACCEPTED"),
            Self::NotCompared => Some("NOT_COMPARED"),
            Self::All => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sides {
    pub remittance_service: Option<String>,
    pub ledger: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ActionTaken {
    action_id: i64,
    action: String,
    staff: Option<String>,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    #[sqlx(rename = "accepted_remittance_service")]
    remittance_service: Option<String>,
    #[sqlx(rename = "accepted_ledger")]
    ledger: Option<String>,
    #[serde(serialize_with = "instant_text")]
    acted_at: OffsetDateTime,
}

impl ActionTaken {
    fn for_a_reader(self, names_staff: bool) -> Self {
        Self {
            staff: self.staff.filter(|_| names_staff),
            ..self
        }
    }
}

#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    finding_id: i64,
    named_id: String,
    kind: String,
    state: String,
    passes_seen: i64,
    first_pass_id: i64,
    last_pass_id: i64,
    #[serde(serialize_with = "instant_text")]
    first_seen_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text")]
    last_seen_at: OffsetDateTime,
    remittance_service: Option<String>,
    ledger: Option<String>,
    cleared_pass_id: Option<i64>,
    #[serde(serialize_with = "instant_text_or_none")]
    cleared_at: Option<OffsetDateTime>,
    #[sqlx(skip)]
    last_action: Option<ActionTaken>,
}

impl Finding {
    fn of(row: &PgRow) -> Result<Self, sqlx::Error> {
        let taken: Option<i64> = row.try_get("action_id")?;
        Ok(Self {
            last_action: taken.map(|_| ActionTaken::from_row(row)).transpose()?,
            ..Self::from_row(row)?
        })
    }

    pub fn for_a_reader(self, names_staff: bool) -> Self {
        Self {
            last_action: self
                .last_action
                .map(|action| action.for_a_reader(names_staff)),
            ..self
        }
    }

    fn last_accepted(&self) -> Option<&ActionTaken> {
        self.last_action
            .as_ref()
            .filter(|action| action.action == ACCEPT)
    }

    fn acceptable(&self, shown: &Sides) -> Result<(), Refused> {
        let cut = |side: &Option<String>, longest: usize| {
            side.as_ref()
                .is_some_and(|side| side.chars().count() >= longest)
        };
        if self.cleared_at.is_some() {
            return Err(Refused::Cleared);
        }
        if self.kind == Kind::NotCompared.name() {
            return Err(Refused::NotJudged);
        }
        if self.kind == Kind::EntryWithoutARemittance.name()
            && self
                .ledger
                .as_deref()
                .is_none_or(tells_only_what_was_walked)
        {
            return Err(Refused::NotShownWhole);
        }
        if cut(&self.remittance_service, LONGEST_REMITTANCE_EVIDENCE)
            || cut(&self.ledger, LONGEST_LEDGER_EVIDENCE)
        {
            return Err(Refused::EvidenceCut);
        }
        if self.remittance_service != shown.remittance_service || self.ledger != shown.ledger {
            return Err(Refused::Changed);
        }
        if self.last_accepted().is_some_and(|accepted| {
            accepted.remittance_service == self.remittance_service && accepted.ledger == self.ledger
        }) {
            return Err(Refused::AlreadyAccepted);
        }
        Ok(())
    }

    fn withdrawable(&self) -> Result<(), Refused> {
        if self.cleared_at.is_some() {
            return Err(Refused::Cleared);
        }
        self.last_accepted().map(|_| ()).ok_or(Refused::NotAccepted)
    }
}

#[derive(Debug)]
pub enum Refused {
    Unknown,
    Cleared,
    NotJudged,
    NotShownWhole,
    EvidenceCut,
    Changed,
    AlreadyAccepted,
    NotAccepted,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for Refused {
    fn from(failure: sqlx::Error) -> Self {
        Self::Database(failure)
    }
}

#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PassKept {
    pass_id: i64,
    phase: String,
    result: Option<String>,
    #[serde(serialize_with = "instant_text")]
    started_at: OffsetDateTime,
    started_by: String,
    asked_by_change: Option<i64>,
    #[serde(serialize_with = "instant_text")]
    moved_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text_or_none")]
    ended_at: Option<OffsetDateTime>,
    walked: bool,
    entries_from: Option<String>,
    entries_until: Option<String>,
    entries_not_asked: i64,
    stop_asked_by_change: Option<i64>,
    stopped: bool,
    ledger_went_back: bool,
    asks_failed: i16,
    leased_by: Option<String>,
    #[serde(serialize_with = "instant_text_or_none")]
    leased_until: Option<OffsetDateTime>,
    entries_walked: i64,
    entries_of_remittances: i64,
    remittances_read: i64,
    matched: i64,
    in_progress: i64,
    differing: i64,
    not_compared: i64,
    findings: Option<i64>,
    #[serde(skip)]
    lap_id: Option<i64>,
    #[serde(serialize_with = "instant_text_or_none")]
    lap_read_since: Option<OffsetDateTime>,
    #[sqlx(skip)]
    lap: Option<LapKept>,
}

#[derive(Clone, Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct LapKept {
    lap_id: i64,
    #[serde(serialize_with = "instant_text")]
    started_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text")]
    moved_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text_or_none")]
    ended_at: Option<OffsetDateTime>,
    after_the_ledger_went_back: bool,
    reads: String,
    remittances_read: i64,
    entries_read: i64,
    held_by: Option<String>,
    given_up_by: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    remittances: i64,
    #[serde(serialize_with = "instant_text_or_none")]
    oldest_listed_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counted {
    pub open: i64,
    pub accepted: i64,
}

pub async fn counted(pool: &PgPool) -> Result<Counted, sqlx::Error> {
    let (open, accepted) = sqlx::query_as(COUNTED).fetch_one(pool).await?;
    Ok(Counted { open, accepted })
}

pub struct LedgerFindings {
    pool: PgPool,
}

impl LedgerFindings {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn listed(&self, shown: Shown, page: &Page) -> Result<Listed<Finding>, sqlx::Error> {
        let rows = match shown.state() {
            Some(state) => sqlx::query(FINDINGS_IN_A_STATE)
                .bind(page.before)
                .bind(page.one_more())
                .bind(state),
            None => sqlx::query(EVERY_FINDING)
                .bind(page.before)
                .bind(page.one_more()),
        }
        .fetch_all(&self.pool)
        .await?;
        let found = rows.iter().map(Finding::of).collect::<Result<_, _>>()?;
        Ok(page.cut(found, |finding| finding.finding_id))
    }

    pub async fn actions(
        &self,
        finding_id: i64,
        page: &Page,
        names_staff: bool,
    ) -> Result<Listed<ActionTaken>, Refused> {
        let known: bool = sqlx::query_scalar(KNOWN)
            .bind(finding_id)
            .fetch_one(&self.pool)
            .await?;
        if !known {
            return Err(Refused::Unknown);
        }
        let taken: Vec<ActionTaken> = sqlx::query_as(ACTIONS)
            .bind(finding_id)
            .bind(page.before)
            .bind(page.one_more())
            .fetch_all(&self.pool)
            .await?;
        let taken = taken
            .into_iter()
            .map(|action| action.for_a_reader(names_staff))
            .collect();
        Ok(page.cut(taken, |action| action.action_id))
    }

    pub async fn passes(&self, page: &Page) -> Result<(Listed<PassKept>, Waiting), sqlx::Error> {
        let mut passes: Vec<PassKept> = sqlx::query_as(PASSES)
            .bind(page.before)
            .bind(page.one_more())
            .fetch_all(&self.pool)
            .await?;
        let read: Vec<i64> = passes.iter().filter_map(|pass| pass.lap_id).collect();
        let laps: Vec<LapKept> = sqlx::query_as(LAPS)
            .bind(read)
            .fetch_all(&self.pool)
            .await?;
        for pass in &mut passes {
            pass.lap = laps
                .iter()
                .find(|lap| Some(lap.lap_id) == pass.lap_id)
                .cloned();
        }
        let waiting = sqlx::query_as(WAITING).fetch_one(&self.pool).await?;
        Ok((page.cut(passes, |pass: &PassKept| pass.pass_id), waiting))
    }

    pub async fn accept(
        &self,
        finding_id: i64,
        shown: &Sides,
        by: &StaffReason,
    ) -> Result<Finding, Refused> {
        self.act(finding_id, ACCEPT, Some(shown), by, |finding| {
            finding.acceptable(shown)
        })
        .await
    }

    pub async fn withdraw(&self, finding_id: i64, by: &StaffReason) -> Result<Finding, Refused> {
        self.act(finding_id, WITHDRAW, None, by, Finding::withdrawable)
            .await
    }

    async fn act(
        &self,
        finding_id: i64,
        action: &'static str,
        shown: Option<&Sides>,
        by: &StaffReason,
        allowed: impl FnOnce(&Finding) -> Result<(), Refused>,
    ) -> Result<Finding, Refused> {
        let mut transaction = self.pool.begin().await?;
        let held = sqlx::query(HOLD)
            .bind(finding_id)
            .fetch_optional(&mut *transaction)
            .await?;
        if held.is_none() {
            return Err(Refused::Unknown);
        }
        let row = sqlx::query(ONE_FINDING)
            .bind(finding_id)
            .fetch_one(&mut *transaction)
            .await?;
        allowed(&Finding::of(&row)?)?;
        sqlx::query(KEEP)
            .bind(finding_id)
            .bind(action)
            .bind(&by.staff)
            .bind(by.code)
            .bind(&by.note)
            .bind(&by.reference)
            .bind(shown.and_then(|shown| shown.remittance_service.as_deref()))
            .bind(shown.and_then(|shown| shown.ledger.as_deref()))
            .execute(&mut *transaction)
            .await?;
        let row = sqlx::query(ONE_FINDING)
            .bind(finding_id)
            .fetch_one(&mut *transaction)
            .await?;
        let acted = Finding::of(&row)?;
        transaction.commit().await?;
        info!(
            finding_id,
            named_id = acted.named_id,
            kind = acted.kind,
            action,
            "A person acted on a finding of the check of the remittances against the ledger"
        );
        Ok(acted)
    }
}
