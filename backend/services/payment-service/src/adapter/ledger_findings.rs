use jaypay_common::{
    instant,
    paging::{Listed, Page},
    staff::StaffReason,
};
use serde::{Serialize, Serializer};
use sqlx::{FromRow, PgPool, Row, postgres::PgRow};
use time::OffsetDateTime;
use tracing::info;

use super::settlement_site::SettlementRole;
use crate::domain::{
    ledger_check::{self, LONGEST_LEDGER_EVIDENCE},
    payout_doubt::PayoutsInDoubt,
};

const ACCEPT: &str = "ACCEPT";
const WITHDRAW: &str = "WITHDRAW";

macro_rules! with_the_last_action {
    () => {
        "payment_ledger_finding finding LEFT JOIN LATERAL ( \
             SELECT taken.action_id, taken.action, taken.staff, taken.reason_code, taken.reason, taken.reference, \
                 taken.payment_service AS accepted_payment_service, taken.ledger AS accepted_ledger, taken.acted_at \
             FROM payment_ledger_finding_action taken WHERE taken.finding_id = finding.finding_id \
             ORDER BY taken.action_id DESC LIMIT 1) latest ON true"
    };
}

macro_rules! state {
    () => {
        "CASE WHEN finding.cleared_at IS NOT NULL THEN 'CLEARED' \
         WHEN finding.kind IN ('NOT_COMPARED', 'REFUND_NOT_COMPARED') THEN 'NOT_COMPARED' \
         WHEN finding.kind IN ('STILL_OPEN', 'REFUND_STILL_OPEN') THEN 'STILL_OPEN' \
         WHEN latest.action = 'ACCEPT' AND latest.accepted_payment_service = finding.payment_service \
             AND latest.accepted_ledger = finding.ledger \
         THEN 'ACCEPTED' ELSE 'OPEN' END"
    };
}

macro_rules! findings {
    () => {
        concat!(
            "SELECT finding.finding_id, finding.payment_id, finding.refund_id, finding.entry_key, finding.posting_xid, finding.kind, ",
            state!(),
            " AS state, finding.passes_seen, finding.first_pass_id, finding.last_pass_id, \
             finding.first_seen_at, finding.last_seen_at, finding.payment_service, finding.ledger, \
             finding.cleared_pass_id, finding.cleared_at, latest.* FROM ",
            with_the_last_action!()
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
    "SELECT kind, count(*) FILTER (WHERE state = 'OPEN') AS open, \
         count(*) FILTER (WHERE state = 'ACCEPTED') AS accepted FROM (SELECT finding.kind, ",
    state!(),
    " AS state FROM ",
    with_the_last_action!(),
    " WHERE finding.cleared_at IS NULL AND finding.kind = ANY($1)) counted GROUP BY kind"
);

const PAYOUTS_IN_DOUBT: &str = concat!(
    "SELECT named.merchant, min(finding.finding_id) FROM ",
    with_the_last_action!(),
    " LEFT JOIN payment ON payment.payment_id = finding.payment_id \
     LEFT JOIN LATERAL (SELECT side.merchant \
         FROM (VALUES (payment.franchise_id), (finding.ledger_merchant)) side (merchant) \
         WHERE side.merchant IS NOT NULL) named ON true \
     WHERE finding.cleared_at IS NULL AND finding.kind = ANY($1) AND ",
    state!(),
    " = 'OPEN' GROUP BY named.merchant"
);

const HOLD: &str = "SELECT finding_id FROM payment_ledger_finding WHERE finding_id = $1 FOR UPDATE";

const KEEP: &str = "INSERT INTO payment_ledger_finding_action \
     (finding_id, action, staff, reason_code, reason, reference, payment_service, ledger) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Open,
    Accepted,
    NotCompared,
    StillOpen,
    All,
}

impl Shown {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "open" => Some(Self::Open),
            "accepted" => Some(Self::Accepted),
            "not-compared" => Some(Self::NotCompared),
            "still-open" => Some(Self::StillOpen),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    fn state(self) -> Option<&'static str> {
        match self {
            Self::Open => Some("OPEN"),
            Self::Accepted => Some("ACCEPTED"),
            Self::NotCompared => Some("NOT_COMPARED"),
            Self::StillOpen => Some("STILL_OPEN"),
            Self::All => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sides {
    pub payment_service: Option<String>,
    pub ledger: Option<String>,
}

fn instant_text<S: Serializer>(at: &OffsetDateTime, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&instant::text(*at))
}

fn instant_text_or_none<S: Serializer>(
    at: &Option<OffsetDateTime>,
    to: S,
) -> Result<S::Ok, S::Error> {
    at.map(instant::text).serialize(to)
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
    #[sqlx(rename = "accepted_payment_service")]
    payment_service: Option<String>,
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
    payment_id: Option<i64>,
    refund_id: Option<i64>,
    entry_key: Option<String>,
    posting_xid: Option<String>,
    kind: String,
    state: String,
    passes_seen: i64,
    first_pass_id: i64,
    last_pass_id: i64,
    #[serde(serialize_with = "instant_text")]
    first_seen_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text")]
    last_seen_at: OffsetDateTime,
    payment_service: String,
    ledger: String,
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

    fn is_a_difference(&self) -> bool {
        ledger_check::Finding::ALL
            .iter()
            .any(|finding| finding.name() == self.kind)
    }

    fn stops_payouts(&self) -> bool {
        ledger_check::Finding::OF_A_PAYOUT
            .iter()
            .any(|finding| finding.name() == self.kind)
    }

    fn acceptable(&self, shown: &Sides, role: Option<SettlementRole>) -> Result<(), Refused> {
        if self.stops_payouts() && role < Some(SettlementRole::Manager) {
            return Err(Refused::NeedsASettlementManager);
        }
        if self.cleared_at.is_some() {
            return Err(Refused::Cleared);
        }
        if !self.is_a_difference() {
            return Err(Refused::NoDifference);
        }
        if self.ledger.chars().count() >= LONGEST_LEDGER_EVIDENCE {
            return Err(Refused::EvidenceCut);
        }
        if shown.payment_service.as_ref() != Some(&self.payment_service)
            || shown.ledger.as_ref() != Some(&self.ledger)
        {
            return Err(Refused::Changed);
        }
        if self.state == "ACCEPTED" {
            return Err(Refused::AlreadyAccepted);
        }
        Ok(())
    }

    fn withdrawable(&self) -> Result<(), Refused> {
        if self.cleared_at.is_some() {
            return Err(Refused::Cleared);
        }
        self.last_action
            .as_ref()
            .filter(|action| action.action == ACCEPT)
            .map(|_| ())
            .ok_or(Refused::NotAccepted)
    }
}

#[derive(Debug)]
pub enum Refused {
    Unknown,
    NeedsASettlementManager,
    Cleared,
    NoDifference,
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
    #[serde(serialize_with = "instant_text")]
    moved_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text_or_none")]
    ended_at: Option<OffsetDateTime>,
    started_by: String,
    asked_by_change: Option<i64>,
    stop_asked_by_change: Option<i64>,
    stopped: bool,
    gave_up: bool,
    asks_failed: i16,
    leased_by: Option<String>,
    #[serde(serialize_with = "instant_text_or_none")]
    leased_until: Option<OffsetDateTime>,
    walk_from: Option<String>,
    walk_until: Option<String>,
    walk_after: Option<String>,
    #[serde(serialize_with = "instant_text_or_none")]
    walk_bound_since: Option<OffsetDateTime>,
    walked: bool,
    walk_stopped_by: Option<String>,
    ledger_went_back: bool,
    entries_read: i64,
    payment_entries: i64,
    refund_entries: i64,
    entries_not_asked: i64,
    entries_without_a_transaction_id: bool,
    compare_from: i64,
    compared_to: i64,
    compare_until: i64,
    payments_read: i64,
    matched: i64,
    still_open: i64,
    differing: i64,
    not_compared: i64,
    refund_compare_from: i64,
    refund_compared_to: i64,
    refund_compare_until: i64,
    refunds_read: i64,
    refunds_matched: i64,
    refunds_open: i64,
    refunds_differing: i64,
    refunds_not_compared: i64,
    findings: Option<i64>,
    lap_id: Option<i64>,
    #[serde(serialize_with = "instant_text_or_none")]
    lap_read_since: Option<OffsetDateTime>,
    #[serde(serialize_with = "instant_text_or_none")]
    lap_started_at: Option<OffsetDateTime>,
    #[serde(serialize_with = "instant_text_or_none")]
    lap_moved_at: Option<OffsetDateTime>,
    #[serde(serialize_with = "instant_text_or_none")]
    lap_ended_at: Option<OffsetDateTime>,
    lap_payments_read_to: Option<i64>,
    lap_payments_until: Option<i64>,
    lap_refunds_read_to: Option<i64>,
    lap_refunds_until: Option<i64>,
    lap_held_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Counted {
    pub kind: String,
    pub open: i64,
    pub accepted: i64,
}

pub async fn counted(pool: &PgPool) -> Result<Vec<Counted>, sqlx::Error> {
    sqlx::query_as(COUNTED)
        .bind(ledger_check::Finding::ALL.map(ledger_check::Finding::name))
        .fetch_all(pool)
        .await
}

pub async fn payouts_in_doubt(pool: &PgPool) -> Result<PayoutsInDoubt, sqlx::Error> {
    let named: Vec<(Option<i64>, i64)> = sqlx::query_as(PAYOUTS_IN_DOUBT)
        .bind(ledger_check::Finding::OF_A_PAYOUT.map(ledger_check::Finding::name))
        .fetch_all(pool)
        .await?;
    Ok(PayoutsInDoubt::of(named))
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
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM payment_ledger_finding WHERE finding_id = $1)",
        )
        .bind(finding_id)
        .fetch_one(&self.pool)
        .await?;
        if !known {
            return Err(Refused::Unknown);
        }
        let taken: Vec<ActionTaken> = sqlx::query_as(
            "SELECT action_id, action, staff, reason_code, reason, reference, \
             payment_service AS accepted_payment_service, ledger AS accepted_ledger, acted_at \
             FROM payment_ledger_finding_action \
             WHERE finding_id = $1 AND ($2::bigint IS NULL OR action_id < $2) ORDER BY action_id DESC LIMIT $3",
        )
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

    pub async fn passes(&self, page: &Page) -> Result<Listed<PassKept>, sqlx::Error> {
        let passes = sqlx::query_as(
            "SELECT pass.pass_id, pass.phase, pass.result, pass.started_at, pass.moved_at, pass.ended_at, \
             pass.started_by, pass.asked_by_change, pass.stop_asked_by_change, \
             coalesce(pass.result = 'INCOMPLETE' AND pass.stop_asked_by_change IS NOT NULL, false) AS stopped, \
             pass.gave_up AND pass.stop_asked_by_change IS NULL AS gave_up, pass.asks_failed, pass.leased_by, pass.leased_until, pass.walk_from, pass.walk_until, \
             pass.walk_after, pass.walk_bound_since, pass.walked, pass.walk_stopped_by, pass.ledger_went_back, \
             pass.entries_read, pass.payment_entries, pass.refund_entries, pass.entries_not_asked, \
             pass.entries_without_a_transaction_id, pass.compare_from, pass.compared_to, pass.compare_until, \
             pass.payments_read, pass.matched, pass.still_open, pass.differing, pass.not_compared, \
             pass.refund_compare_from, pass.refund_compared_to, pass.refund_compare_until, pass.refunds_read, \
             pass.refunds_matched, pass.refunds_open, pass.refunds_differing, pass.refunds_not_compared, \
             pass.findings, pass.lap_id, pass.lap_read_since, lap.started_at AS lap_started_at, \
             lap.moved_at AS lap_moved_at, lap.ended_at AS lap_ended_at, \
             lap.payments_read_to AS lap_payments_read_to, lap.payments_until AS lap_payments_until, \
             lap.refunds_read_to AS lap_refunds_read_to, lap.refunds_until AS lap_refunds_until, \
             lap.held_by AS lap_held_by \
             FROM payment_ledger_pass pass LEFT JOIN payment_ledger_lap lap USING (lap_id) \
             WHERE ($1::bigint IS NULL OR pass.pass_id < $1) ORDER BY pass.pass_id DESC LIMIT $2",
        )
        .bind(page.before)
        .bind(page.one_more())
        .fetch_all(&self.pool)
        .await?;
        Ok(page.cut(passes, |pass: &PassKept| pass.pass_id))
    }

    pub async fn accept(
        &self,
        finding_id: i64,
        shown: &Sides,
        by: &StaffReason,
        role: Option<SettlementRole>,
    ) -> Result<Finding, Refused> {
        self.act(finding_id, ACCEPT, Some(shown), by, |finding| {
            finding.acceptable(shown, role)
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
            .bind(shown.and_then(|shown| shown.payment_service.as_deref()))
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
            payment_id = acted.payment_id,
            refund_id = acted.refund_id,
            entry_key = acted.entry_key,
            kind = acted.kind,
            action,
            "A person acted on a finding of the check of the payments against the ledger"
        );
        Ok(acted)
    }
}
