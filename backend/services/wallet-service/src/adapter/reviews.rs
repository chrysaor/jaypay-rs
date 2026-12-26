use std::{sync::Arc, time::Duration};

use jaypay_common::{
    approval_book::{ApprovalRequest, CarriedOut, CarryOut},
    instant,
    metrics::{Gauge, Metrics},
    paging::{Mark, QueuePage},
    staff::{REASON_CODES, StaffReason},
};
use jaypay_top_up_review::{
    Approval, ChargeEvidence, Entered, Facts, OnTheLedger, Owner, Pending, RefundObserved,
    RefundSafety, Refusal, Resolution, Review as ReviewOpen, decide, refund_safety,
};
use outlast::saga::Saga;
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool, PgTransaction};
use time::OffsetDateTime;
use tokio::time::timeout;
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{
    NotAnswered,
    banking::{BankingService, ChargeSeen, RefundAnswer},
    history::Listed,
    ledger::{Held, Ledger, LedgerAnswer, LedgerStep, LedgerTopUp},
    money::{MoneyService, Started},
    top_up::{Review, Stage, TopUp, TopUpOrder, TopUpState},
};

pub const SERVICE: &str = "wallet-service";
pub const RESOLVE: &str = "RESOLVE";
pub const ASK_AGAIN: &str = "ASK_AGAIN";
pub const UNOWNED_CHECKED_AT_ONCE: i64 = 50;
const ACTED_WITHIN: Duration = Duration::from_secs(60);
pub const ACTION_LEASED_FOR: Duration = Duration::from_secs(5 * 60);
const SUBJECT_PREFIX: &str = "wallet:top-up:";
const REFUNDED: &str = "REFUNDED";
const CHARGED: &str = "CHARGED";

pub const WAITING_FOR_A_PERSON: &str = "jaypay_wallet_top_ups_waiting_for_a_person";
pub const WAITING_FOR_A_PERSON_HELP: &str = "Top-ups of wallet-service that ended as REVIEW_NEEDED and wait for a person to resolve them or to ask the bank again";
pub const LEDGER_REFUSED: &str = "jaypay_wallet_top_ups_ledger_refused";
pub const LEDGER_REFUSED_HELP: &str = "Top-ups of wallet-service that ended because the ledger refused one of their steps, which no route settles";
pub const REFUND_CONFLICTS: &str = "jaypay_wallet_top_up_refund_evidence_conflicts";
pub const REFUND_CONFLICTS_HELP: &str = "Top-ups of wallet-service about whose refund the bank answered both that it finished and that it refused, which no route settles";
pub const ACTIONS_NOT_FINISHED: &str = "jaypay_wallet_top_up_review_actions_not_finished";
pub const ACTIONS_NOT_FINISHED_HELP: &str = "Actions on a top-up in review of wallet-service that began, did not end and whose lease is over, which only the same action finishes";
pub const MOVED_WITHOUT_AN_OWNER: &str = "jaypay_wallet_top_ups_moved_without_an_owner";
pub const MOVED_WITHOUT_AN_OWNER_HELP: &str = "Top-ups of wallet-service the ledger refused whose charge moved money at the bank when it last answered, which the ledger does not keep for wallet-service and which money-service did not start with that amount or ended as failed";
pub const NOT_CHECKED_FOR_AN_OWNER: &str = "jaypay_wallet_top_ups_not_checked_for_an_owner";
pub const NOT_CHECKED_FOR_AN_OWNER_HELP: &str = "Top-ups of wallet-service the ledger refused whose owner is not settled and about which the ledger, banking-service or money-service did not answer when they were last asked, or whose charge the bank had not settled";

pub fn subject(request_id: &str) -> String {
    format!("{SUBJECT_PREFIX}{request_id}")
}

pub fn resolution_named(name: &str) -> Option<Resolution> {
    Resolution::ALL
        .into_iter()
        .find(|resolution| resolution_name(*resolution) == name)
}

pub fn resolution_name(resolution: Resolution) -> &'static str {
    match resolution {
        Resolution::Charged => CHARGED,
        Resolution::Refunded => REFUNDED,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Resolve(Resolution),
    AskAgain,
}

impl Action {
    fn pending_name(self) -> &'static str {
        match self {
            Self::Resolve(resolution) => resolution_name(resolution),
            Self::AskAgain => ASK_AGAIN,
        }
    }
}

pub(super) fn held_for(reason: Review) -> Held {
    match reason {
        Review::ChargeRefusedButMoved => Held::RefusedCharge,
        Review::RefundRefused | Review::RefundUnconfirmed => Held::RefundUnconfirmed,
    }
}

fn entered(reason: Review) -> Entered {
    match reason {
        Review::ChargeRefusedButMoved => Entered::ChargeRefusedButMoved,
        Review::RefundRefused => Entered::RefundRefused,
        Review::RefundUnconfirmed => Entered::RefundUnconfirmed,
    }
}

fn reason_name(reason: Review) -> &'static str {
    match reason {
        Review::ChargeRefusedButMoved => "CHARGE_REFUSED_BUT_MOVED",
        Review::RefundRefused => "REFUND_REFUSED",
        Review::RefundUnconfirmed => "REFUND_UNCONFIRMED",
    }
}

fn on_the_ledger(top_up: Option<&LedgerTopUp>) -> OnTheLedger {
    match top_up {
        Some(LedgerTopUp { amount, status }) => match status.as_str() {
            "CHARGE_REFUSED_BUT_MOVED" | "ROLLBACK_UNCONFIRMED" => {
                OnTheLedger::Held { amount: *amount }
            }
            "SUCCEEDED" => OnTheLedger::Credited { amount: *amount },
            "FAILED" => OnTheLedger::Released { amount: *amount },
            _ => OnTheLedger::Unknown,
        },
        None => OnTheLedger::Unknown,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Unknown,
    Decided(Refusal),
    Running,
    ByTheLedger(String),
    RefundNotReleased(String),
    NotConfirmed(String),
    Unavailable,
}

impl From<sqlx::Error> for Refused {
    fn from(failure: sqlx::Error) -> Self {
        jaypay_common::database::noted(&failure);
        error!(error = %failure, "A review of a top-up could not be read or recorded");
        Self::Unavailable
    }
}

impl From<NotAnswered> for Refused {
    fn from(failure: NotAnswered) -> Self {
        warn!(%failure, "An action on a top-up in review was not confirmed");
        Self::NotConfirmed(failure.to_string())
    }
}

impl From<serde_json::Error> for Refused {
    fn from(failure: serde_json::Error) -> Self {
        error!(error = %failure, "The stored state of a top-up could not be read");
        Self::Unavailable
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Acted {
    pub request_id: String,
    pub action: &'static str,
    pub outcome: &'static str,
    pub status: &'static str,
    pub attempts: u32,
}

#[derive(Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ActionTaken {
    action: String,
    outcome: String,
    observed: Option<String>,
    staff: String,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    approval_id: Option<i64>,
    #[serde(serialize_with = "instant_text")]
    acted_at: OffsetDateTime,
}

#[derive(Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PendingAction {
    action: String,
    staff: String,
    #[serde(serialize_with = "instant_text")]
    started_at: OffsetDateTime,
    #[serde(serialize_with = "instant_text")]
    leased_until: OffsetDateTime,
}

pub(super) fn instant_text<S: serde::Serializer>(
    at: &OffsetDateTime,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&instant::text(*at))
}

pub(super) fn instant_text_or_none<S: serde::Serializer>(
    at: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    at.map(instant::text).serialize(serializer)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InReview {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
    reason: Option<&'static str>,
    attempts: Option<u32>,
    step: Option<String>,
    error: Option<String>,
    requested_at: String,
    #[serde(serialize_with = "instant_text")]
    waiting_since: OffsetDateTime,
    refund_safety: Option<&'static str>,
    approval_id: Option<i64>,
    pending: Option<PendingAction>,
    actions: Vec<ActionTaken>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewList {
    pub reviews: Vec<InReview>,
    pub next_after: Option<String>,
    pub total: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnTheLedgerNow {
    owned_by_wallet_service: bool,
    status: Option<String>,
    amount: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AtTheBank {
    charge: &'static str,
    amount: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AtMoneyService {
    started: bool,
    status: Option<&'static str>,
    amount: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Investigated {
    #[serde(flatten)]
    review: InReview,
    ledger: Option<OnTheLedgerNow>,
    money_service: Option<AtMoneyService>,
    bank: Option<AtTheBank>,
    moved_without_an_owner: Option<bool>,
}

#[derive(FromRow)]
struct ReviewRow {
    id: String,
    state: Value,
    started_at: OffsetDateTime,
    ended_at: OffsetDateTime,
    approval_id: Option<i64>,
}

#[derive(Clone)]
struct Waiting {
    order: TopUpOrder,
    attempts: u32,
    reason: Review,
}

struct Seen {
    charge: ChargeEvidence,
    ledger: Option<LedgerTopUp>,
}

struct Begun {
    waiting: Waiting,
    lease: Uuid,
    seen: Seen,
}

struct Closing<'a> {
    request_id: &'a str,
    lease: Uuid,
    resolution: Resolution,
    charge: ChargeEvidence,
    action: &'static str,
    by: &'a StaffReason,
    approval: Option<i64>,
}

async fn within<T>(asked: impl Future<Output = Result<T, NotAnswered>>) -> Result<T, NotAnswered> {
    timeout(ACTED_WITHIN, asked).await.unwrap_or_else(|_| {
        Err(NotAnswered(format!(
            "an action on a top-up in review got no answer within {} seconds",
            ACTED_WITHIN.as_secs()
        )))
    })
}

#[derive(Clone)]
pub struct ReviewGauges {
    waiting: Gauge,
    ledger_refused: Gauge,
    conflicts: Gauge,
    not_finished: Gauge,
    moved_without_an_owner: Gauge,
    not_checked_for_an_owner: Gauge,
}

impl ReviewGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            waiting: metrics.gauge(WAITING_FOR_A_PERSON, WAITING_FOR_A_PERSON_HELP),
            ledger_refused: metrics.gauge(LEDGER_REFUSED, LEDGER_REFUSED_HELP),
            conflicts: metrics.gauge(REFUND_CONFLICTS, REFUND_CONFLICTS_HELP),
            not_finished: metrics.gauge(ACTIONS_NOT_FINISHED, ACTIONS_NOT_FINISHED_HELP),
            moved_without_an_owner: metrics
                .gauge(MOVED_WITHOUT_AN_OWNER, MOVED_WITHOUT_AN_OWNER_HELP),
            not_checked_for_an_owner: metrics
                .gauge(NOT_CHECKED_FOR_AN_OWNER, NOT_CHECKED_FOR_AN_OWNER_HELP),
        }
    }

    pub async fn read(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let (waiting, ledger_refused): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE jsonb_exists(state -> 'stage', 'ReviewNeeded')), \
             count(*) FILTER (WHERE jsonb_exists(state -> 'stage', 'LedgerRefused')) \
             FROM outlast_saga WHERE kind = $1 AND ended_at IS NOT NULL \
             AND jsonb_typeof(state -> 'stage') = 'object'",
        )
        .bind(TopUp::KIND)
        .fetch_one(pool)
        .await?;
        let conflicts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT request_id FROM top_up_review_action \
             WHERE observed IN ('FINISHED', 'REFUSED') GROUP BY request_id \
             HAVING count(DISTINCT observed) = 2) AS conflicting",
        )
        .fetch_one(pool)
        .await?;
        let not_finished: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM top_up_review_pending WHERE leased_until <= now()",
        )
        .fetch_one(pool)
        .await?;
        let owners = owners_counted(pool).await?;
        self.waiting.set(waiting);
        self.ledger_refused.set(ledger_refused);
        self.conflicts.set(conflicts);
        self.not_finished.set(not_finished);
        self.moved_without_an_owner.set(owners.found);
        self.not_checked_for_an_owner.set(owners.not_checked);
        Ok(())
    }
}

pub async fn owners_counted(pool: &PgPool) -> Result<LookedForOwners, sqlx::Error> {
    let (found, not_checked): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE verdict = $1), \
         count(*) FILTER (WHERE failure IS NOT NULL AND verdict = ANY($2)) FROM top_up_owner_check",
    )
    .bind(Owned::BY_NOBODY)
    .bind(Owned::ASKED_AGAIN.as_slice())
    .fetch_one(pool)
    .await?;
    Ok(LookedForOwners { found, not_checked })
}

pub struct Reviews {
    pool: PgPool,
    ledger: Ledger,
    banking: BankingService,
    money: MoneyService,
}

fn has_an_owner(started: &Started, moved: i64) -> bool {
    match started {
        Started::ByMoneyService(top_up) => {
            top_up.amount == moved && top_up.status != Listed::Failed
        }
        Started::ByWalletService => true,
        Started::ByNobody => false,
    }
}

impl Reviews {
    pub fn new(pool: PgPool, ledger: Ledger, banking: BankingService, money: MoneyService) -> Self {
        Self {
            pool,
            ledger,
            banking,
            money,
        }
    }

    async fn waiting(&self, request_id: &str) -> Result<Waiting, Refused> {
        let stored: Option<(Value, bool)> = sqlx::query_as(
            "SELECT state, ended_at IS NOT NULL FROM outlast_saga WHERE kind = $1 AND id = $2",
        )
        .bind(TopUp::KIND)
        .bind(request_id)
        .fetch_optional(&self.pool)
        .await?;
        match stored {
            Some((state, true)) => match serde_json::from_value(state)? {
                TopUpState {
                    order,
                    stage: Stage::ReviewNeeded { attempts, reason },
                } => Ok(Waiting {
                    order,
                    attempts,
                    reason,
                }),
                _ => Err(Refused::Decided(Refusal::NotInReview)),
            },
            Some((_, false)) => Err(Refused::Decided(Refusal::NotInReview)),
            None => Err(Refused::Unknown),
        }
    }

    async fn locked(
        transaction: &mut PgTransaction<'_>,
        request_id: &str,
    ) -> Result<Waiting, Refused> {
        let stored: Option<Value> = sqlx::query_scalar(
            "SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2 AND ended_at IS NOT NULL FOR UPDATE",
        )
        .bind(TopUp::KIND)
        .bind(request_id)
        .fetch_optional(&mut **transaction)
        .await?;
        match stored
            .map(serde_json::from_value::<TopUpState>)
            .transpose()?
        {
            Some(TopUpState {
                order,
                stage: Stage::ReviewNeeded { attempts, reason },
            }) => Ok(Waiting {
                order,
                attempts,
                reason,
            }),
            _ => Err(Refused::Decided(Refusal::NotInReview)),
        }
    }

    async fn keep(
        transaction: &mut PgTransaction<'_>,
        order: TopUpOrder,
        stage: Stage,
    ) -> Result<(), Refused> {
        let request_id = order.request_id.clone();
        let state = serde_json::to_value(TopUpState { order, stage })?;
        sqlx::query(
            "UPDATE outlast_saga SET state = $3, version = version + 1, updated_at = now() \
             WHERE kind = $1 AND id = $2",
        )
        .bind(TopUp::KIND)
        .bind(request_id)
        .bind(state)
        .execute(&mut **transaction)
        .await?;
        Ok(())
    }

    async fn audit(
        connection: &mut sqlx::PgConnection,
        request_id: &str,
        action: &str,
        outcome: &str,
        observed: Option<RefundObserved>,
        by: &StaffReason,
        approval: Option<i64>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO top_up_review_action (request_id, action, outcome, observed, staff, reason_code, reason, reference, approval_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(request_id)
        .bind(action)
        .bind(outcome)
        .bind(observed.map(RefundObserved::name))
        .bind(&by.staff)
        .bind(by.code)
        .bind(&by.note)
        .bind(by.reference.as_deref())
        .bind(approval)
        .execute(connection)
        .await?;
        Ok(())
    }

    async fn refund_safety_in(
        connection: &mut sqlx::PgConnection,
        request_id: &str,
        reason: Review,
    ) -> Result<RefundSafety, sqlx::Error> {
        let observed: Vec<String> = sqlx::query_scalar(
            "SELECT observed FROM top_up_review_action WHERE request_id = $1 AND observed IS NOT NULL \
             ORDER BY action_id",
        )
        .bind(request_id)
        .fetch_all(connection)
        .await?;
        Ok(refund_safety(
            entered(reason),
            observed.iter().map(|name| RefundObserved::kept(name)),
        ))
    }

    async fn pending_in(
        transaction: &mut PgTransaction<'_>,
        request_id: &str,
        action: Action,
    ) -> Result<Result<Pending, Refused>, sqlx::Error> {
        let left: Option<(String, bool)> = sqlx::query_as(
            "SELECT action, leased_until > now() FROM top_up_review_pending WHERE request_id = $1 FOR UPDATE",
        )
        .bind(request_id)
        .fetch_optional(&mut **transaction)
        .await?;
        Ok(match left {
            None => Ok(Pending::Nothing),
            Some((_, true)) => Err(Refused::Running),
            Some((left, false)) if left == action.pending_name() => Ok(Pending::ThisAction),
            Some(_) => Ok(Pending::AnotherAction),
        })
    }

    async fn seen(&self, request_id: &str, charge: bool) -> Result<Seen, Refused> {
        let ledger = within(self.ledger.top_up(request_id)).await?;
        let charge = if charge {
            match within(self.banking.charge_evidence(request_id)).await {
                Ok(evidence) => evidence,
                Err(failure) => {
                    warn!(request_id, %failure, "The bank did not say whether the charge of a top-up in review moved money");
                    ChargeEvidence::Unknown
                }
            }
        } else {
            ChargeEvidence::Unknown
        };
        Ok(Seen { charge, ledger })
    }

    fn facts(
        waiting: &Waiting,
        seen: &Seen,
        pending: Pending,
        refund: RefundSafety,
        approval: Option<i64>,
    ) -> Facts {
        Facts {
            amount: waiting.order.amount,
            owner: match seen.ledger {
                Some(_) => Owner::Here,
                None => Owner::Elsewhere,
            },
            review: ReviewOpen::Open,
            pending,
            approval: match approval {
                Some(_) => Approval::Given,
                None => Approval::NotNeeded,
            },
            refund,
            charge: seen.charge,
            ledger: on_the_ledger(seen.ledger.as_ref()),
        }
    }

    fn may_ask(facts: &Facts) -> Result<(), Refusal> {
        if facts.owner != Owner::Here {
            return Err(Refusal::NotOwnedHere);
        }
        if facts.pending == Pending::AnotherAction {
            return Err(Refusal::AnotherActionPending);
        }
        if facts.refund == RefundSafety::Conflict {
            return Err(Refusal::EvidenceConflicts);
        }
        match facts.ledger {
            OnTheLedger::Held { amount } if amount == facts.amount => Ok(()),
            OnTheLedger::Released { amount }
                if amount == facts.amount && facts.pending == Pending::ThisAction =>
            {
                Ok(())
            }
            _ => Err(Refusal::NotHeldOnTheLedger),
        }
    }

    async fn decided(
        transaction: &mut PgTransaction<'_>,
        request_id: &str,
        action: Action,
        seen: &Seen,
        approval: Option<i64>,
    ) -> Result<Waiting, Refused> {
        let waiting = Self::locked(transaction, request_id).await?;
        let pending = Self::pending_in(transaction, request_id, action).await??;
        let refund = Self::refund_safety_in(transaction, request_id, waiting.reason).await?;
        let facts = Self::facts(&waiting, seen, pending, refund, approval);
        match action {
            Action::Resolve(resolution) => decide(resolution, &facts),
            Action::AskAgain => Self::may_ask(&facts),
        }
        .map_err(Refused::Decided)?;
        Ok(waiting)
    }

    async fn begin(
        &self,
        request_id: &str,
        action: Action,
        by: &StaffReason,
        approval: Option<i64>,
    ) -> Result<Begun, Refused> {
        self.waiting(request_id).await?;
        let seen = self
            .seen(request_id, action == Action::Resolve(Resolution::Charged))
            .await?;
        let mut transaction = self.pool.begin().await?;
        let waiting = Self::decided(&mut transaction, request_id, action, &seen, approval).await?;
        let lease = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO top_up_review_pending (request_id, action, lease_id, leased_until, staff) \
             VALUES ($1, $2, $3, now() + make_interval(secs => $4), $5) \
             ON CONFLICT (request_id) DO UPDATE SET lease_id = EXCLUDED.lease_id, \
             leased_until = EXCLUDED.leased_until, staff = EXCLUDED.staff",
        )
        .bind(request_id)
        .bind(action.pending_name())
        .bind(lease)
        .bind(ACTION_LEASED_FOR.as_secs_f64())
        .bind(&by.staff)
        .execute(&mut *transaction)
        .await?;
        if action == Action::AskAgain {
            Self::audit(
                &mut transaction,
                request_id,
                ASK_AGAIN,
                RefundObserved::Requested.name(),
                Some(RefundObserved::Requested),
                by,
                None,
            )
            .await?;
        }
        transaction.commit().await?;
        Ok(Begun {
            waiting,
            lease,
            seen,
        })
    }

    async fn give_up(&self, request_id: &str, lease: Uuid) -> Result<(), Refused> {
        sqlx::query("DELETE FROM top_up_review_pending WHERE request_id = $1 AND lease_id = $2")
            .bind(request_id)
            .bind(lease)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn close(&self, closing: Closing<'_>) -> Result<(), Refused> {
        let Closing {
            request_id,
            lease,
            resolution,
            charge,
            action,
            by,
            approval,
        } = closing;
        let mut transaction = self.pool.begin().await?;
        let still = Self::locked(&mut transaction, request_id).await;
        let mine = sqlx::query(
            "DELETE FROM top_up_review_pending WHERE request_id = $1 AND lease_id = $2",
        )
        .bind(request_id)
        .bind(lease)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
            == 1;
        if !mine {
            warn!(
                request_id,
                action,
                staff = by.staff,
                "An action on a top-up in review ended after its lease was over and another one took it, so this one changes nothing"
            );
            return Err(Refused::Running);
        }
        let waiting = still?;
        let refund = Self::refund_safety_in(&mut transaction, request_id, waiting.reason).await?;
        let amount = waiting.order.amount;
        let facts = Facts {
            amount,
            owner: Owner::Here,
            review: ReviewOpen::Open,
            pending: Pending::ThisAction,
            approval: match approval {
                Some(_) => Approval::Given,
                None => Approval::NotNeeded,
            },
            refund,
            charge,
            ledger: match resolution {
                Resolution::Charged => OnTheLedger::Credited { amount },
                Resolution::Refunded => OnTheLedger::Released { amount },
            },
        };
        if let Err(refusal) = decide(resolution, &facts) {
            error!(
                request_id,
                action,
                staff = by.staff,
                refusal = refusal.name(),
                "The ledger settled a top-up in review and what is known about it changed meanwhile, so the top-up stays in review with its action not finished"
            );
            return Err(Refused::Decided(refusal));
        }
        let stage = match resolution {
            Resolution::Charged => Stage::Recharged,
            Resolution::Refunded => Stage::RolledBack,
        };
        Self::keep(&mut transaction, waiting.order, stage).await?;
        Self::audit(
            &mut transaction,
            request_id,
            action,
            resolution_name(resolution),
            None,
            by,
            approval,
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn amount_to_resolve(
        &self,
        request_id: &str,
        resolution: Resolution,
    ) -> Result<i64, Refused> {
        self.waiting(request_id).await?;
        let seen = self
            .seen(request_id, resolution == Resolution::Charged)
            .await?;
        let mut transaction = self.pool.begin().await?;
        let waiting = Self::decided(
            &mut transaction,
            request_id,
            Action::Resolve(resolution),
            &seen,
            None,
        )
        .await?;
        Ok(waiting.order.amount)
    }

    pub async fn resolve(
        &self,
        request_id: &str,
        resolution: Resolution,
        by: &StaffReason,
        approval: Option<i64>,
    ) -> Result<Acted, Refused> {
        let Begun {
            waiting,
            lease,
            seen,
        } = self
            .begin(request_id, Action::Resolve(resolution), by, approval)
            .await?;
        let held = held_for(waiting.reason);
        let order = &waiting.order;
        let answer = within(async {
            match resolution {
                Resolution::Refunded => {
                    self.ledger
                        .carry(
                            LedgerStep::Release(held),
                            request_id,
                            &order.member,
                            order.amount,
                        )
                        .await
                }
                Resolution::Charged => {
                    self.ledger
                        .credit_held(held, request_id, &order.member, order.amount)
                        .await
                }
            }
        })
        .await;
        match answer? {
            LedgerAnswer::Carried => {}
            LedgerAnswer::Refused(refusal) => {
                warn!(
                    request_id,
                    staff = by.staff,
                    resolution = resolution_name(resolution),
                    refusal,
                    "The ledger refused to settle a top-up in review, so nothing changed"
                );
                self.give_up(request_id, lease).await?;
                return Err(Refused::ByTheLedger(refusal));
            }
        }
        self.close(Closing {
            request_id,
            lease,
            resolution,
            charge: seen.charge,
            action: RESOLVE,
            by,
            approval,
        })
        .await?;
        info!(
            request_id,
            staff = by.staff,
            resolution = resolution_name(resolution),
            reason_code = by.code,
            "A person resolved a top-up in review and the ledger settled what it held"
        );
        Ok(Acted {
            request_id: request_id.to_owned(),
            action: RESOLVE,
            outcome: resolution_name(resolution),
            status: match resolution {
                Resolution::Charged => Stage::Recharged.status(),
                Resolution::Refunded => Stage::RolledBack.status(),
            },
            attempts: waiting.attempts,
        })
    }

    async fn asked_and_still_in_review(
        &self,
        request_id: &str,
        lease: Uuid,
    ) -> Result<u32, Refused> {
        let mut transaction = self.pool.begin().await?;
        let still = Self::locked(&mut transaction, request_id).await;
        let mine = sqlx::query(
            "DELETE FROM top_up_review_pending WHERE request_id = $1 AND lease_id = $2",
        )
        .bind(request_id)
        .bind(lease)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
            == 1;
        if !mine {
            return Err(Refused::Running);
        }
        let Waiting {
            order,
            attempts,
            reason,
        } = still?;
        let attempts = attempts + 1;
        Self::keep(
            &mut transaction,
            order,
            Stage::ReviewNeeded { attempts, reason },
        )
        .await?;
        transaction.commit().await?;
        Ok(attempts)
    }

    pub async fn ask_again(&self, request_id: &str, by: &StaffReason) -> Result<Acted, Refused> {
        let Begun {
            waiting,
            lease,
            seen: _,
        } = self.begin(request_id, Action::AskAgain, by, None).await?;
        let (observed, unanswered) = match within(self.banking.roll_back(request_id)).await {
            Ok(RefundAnswer::Finished) => (RefundObserved::Finished, None),
            Ok(RefundAnswer::Refused) => (RefundObserved::Refused, None),
            Ok(RefundAnswer::Unconfirmed) => (RefundObserved::Unconfirmed, None),
            Err(unanswered) => (RefundObserved::NotAnswered, Some(unanswered)),
        };
        let mut connection = self.pool.acquire().await?;
        Self::audit(
            &mut connection,
            request_id,
            ASK_AGAIN,
            observed.name(),
            Some(observed),
            by,
            None,
        )
        .await?;
        let safety = Self::refund_safety_in(&mut connection, request_id, waiting.reason).await?;
        drop(connection);
        match safety {
            RefundSafety::RollbackCompleted => {
                let order = &waiting.order;
                let released = within(self.ledger.carry(
                    LedgerStep::Release(held_for(waiting.reason)),
                    request_id,
                    &order.member,
                    order.amount,
                ))
                .await;
                match released {
                    Ok(LedgerAnswer::Carried) => {}
                    Ok(LedgerAnswer::Refused(refusal)) => {
                        warn!(
                            request_id,
                            staff = by.staff,
                            refusal,
                            "The bank finished the refund of a top-up in review and the ledger refused to release what it held"
                        );
                        self.give_up(request_id, lease).await?;
                        return Err(Refused::RefundNotReleased(refusal));
                    }
                    Err(unanswered) => {
                        warn!(
                            request_id,
                            staff = by.staff,
                            failure = %unanswered,
                            "The bank finished the refund of a top-up in review and the ledger did not answer the release, so the same action finishes it"
                        );
                        return Err(Refused::RefundNotReleased(unanswered.to_string()));
                    }
                }
                self.close(Closing {
                    request_id,
                    lease,
                    resolution: Resolution::Refunded,
                    charge: ChargeEvidence::Unknown,
                    action: ASK_AGAIN,
                    by,
                    approval: None,
                })
                .await?;
                info!(
                    request_id,
                    staff = by.staff,
                    "The bank finished the refund of a top-up in review and the ledger released what it held"
                );
                Ok(Acted {
                    request_id: request_id.to_owned(),
                    action: ASK_AGAIN,
                    outcome: observed.name(),
                    status: Stage::RolledBack.status(),
                    attempts: waiting.attempts,
                })
            }
            RefundSafety::Conflict => {
                error!(
                    request_id,
                    staff = by.staff,
                    "The bank answered about the refund of a top-up in review both that it finished and that it refused, so no route settles the top-up"
                );
                self.give_up(request_id, lease).await?;
                Err(Refused::Decided(Refusal::EvidenceConflicts))
            }
            _ => {
                let attempts = self.asked_and_still_in_review(request_id, lease).await?;
                if let Some(unanswered) = unanswered {
                    return Err(unanswered.into());
                }
                info!(
                    request_id,
                    staff = by.staff,
                    outcome = observed.name(),
                    "A person asked the bank again to refund a top-up in review"
                );
                Ok(Acted {
                    request_id: request_id.to_owned(),
                    action: ASK_AGAIN,
                    outcome: observed.name(),
                    status: Stage::ReviewNeeded {
                        attempts,
                        reason: waiting.reason,
                    }
                    .status(),
                    attempts,
                })
            }
        }
    }

    async fn carried_under(&self, approval_id: i64) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT outcome FROM top_up_review_action WHERE approval_id = $1 AND action = $2",
        )
        .bind(approval_id)
        .bind(RESOLVE)
        .fetch_optional(&self.pool)
        .await
    }

    async fn shown(
        &self,
        only: Option<&str>,
        after: Option<&Mark<String>>,
        limit: i64,
    ) -> Result<Vec<InReview>, Refused> {
        let rows: Vec<ReviewRow> = sqlx::query_as(
            "SELECT saga.id, saga.state, saga.started_at, saga.ended_at, \
             (SELECT approval.approval_id FROM approval_request approval \
                 WHERE approval.subject = $2 || saga.id AND approval.status IN ('WAITING', 'APPROVED')) AS approval_id \
             FROM outlast_saga saga WHERE saga.kind = $1 AND saga.ended_at IS NOT NULL \
             AND jsonb_typeof(saga.state -> 'stage') = 'object' \
             AND (jsonb_exists(saga.state -> 'stage', 'ReviewNeeded') OR jsonb_exists(saga.state -> 'stage', 'LedgerRefused')) \
             AND ($3::text IS NULL OR saga.id = $3) \
             AND ($4::timestamptz IS NULL OR (saga.ended_at, saga.id) > ($4, $5)) \
             ORDER BY saga.ended_at, saga.id LIMIT $6",
        )
        .bind(TopUp::KIND)
        .bind(SUBJECT_PREFIX)
        .bind(only)
        .bind(after.map(|mark| mark.since))
        .bind(after.map(|mark| mark.id.as_str()))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let mut reviews = Vec::new();
        for row in rows {
            let TopUpState { order, stage } = serde_json::from_value(row.state)?;
            let actions: Vec<ActionTaken> = sqlx::query_as(
                "SELECT action, outcome, observed, staff, reason_code, reason, reference, approval_id, acted_at \
                 FROM top_up_review_action WHERE request_id = $1 ORDER BY action_id",
            )
            .bind(&row.id)
            .fetch_all(&self.pool)
            .await?;
            let pending: Option<PendingAction> = sqlx::query_as(
                "SELECT action, staff, started_at, leased_until FROM top_up_review_pending WHERE request_id = $1",
            )
            .bind(&row.id)
            .fetch_optional(&self.pool)
            .await?;
            let (reason, attempts, step, error, refund_safety) = match &stage {
                Stage::ReviewNeeded { attempts, reason } => {
                    let mut connection = self.pool.acquire().await?;
                    let safety = Self::refund_safety_in(&mut connection, &row.id, *reason).await?;
                    (
                        Some(reason_name(*reason)),
                        Some(*attempts),
                        None,
                        None,
                        Some(safety.name()),
                    )
                }
                Stage::LedgerRefused { step, error } => (
                    None,
                    None,
                    Some(format!("{step:?}")),
                    Some(error.clone()),
                    None,
                ),
                _ => continue,
            };
            reviews.push(InReview {
                request_id: row.id,
                membership_id: order.member,
                amount: order.amount,
                status: stage.status(),
                reason,
                attempts,
                step,
                error,
                requested_at: instant::text(row.started_at),
                waiting_since: row.ended_at,
                refund_safety,
                approval_id: row.approval_id,
                pending,
                actions,
            });
        }
        Ok(reviews)
    }

    pub async fn listed(&self, page: &QueuePage<String>) -> Result<ReviewList, Refused> {
        let found = self
            .shown(None, page.after.as_ref(), page.one_more())
            .await?;
        let queued = page.cut(found, |review| Mark {
            since: review.waiting_since,
            id: review.request_id.clone(),
        });
        let total = sqlx::query_scalar(
            "SELECT count(*) FROM outlast_saga WHERE kind = $1 AND ended_at IS NOT NULL \
             AND jsonb_typeof(state -> 'stage') = 'object' \
             AND (jsonb_exists(state -> 'stage', 'ReviewNeeded') OR jsonb_exists(state -> 'stage', 'LedgerRefused'))",
        )
        .bind(TopUp::KIND)
        .fetch_one(&self.pool)
        .await?;
        Ok(ReviewList {
            reviews: queued.items,
            next_after: queued.next_after,
            total,
        })
    }

    pub async fn investigated(&self, request_id: &str) -> Result<Investigated, Refused> {
        let Some(review) = self.shown(Some(request_id), None, 1).await?.pop() else {
            return Err(match self.waiting(request_id).await {
                Err(Refused::Unknown) => Refused::Unknown,
                _ => Refused::Decided(Refusal::NotInReview),
            });
        };
        let ledger = match within(self.ledger.top_up(request_id)).await {
            Ok(top_up) => Some(OnTheLedgerNow {
                owned_by_wallet_service: top_up.as_ref().is_some_and(|entry| entry.keeps_money()),
                status: top_up.as_ref().map(|top_up| top_up.status.clone()),
                amount: top_up.as_ref().map(|top_up| top_up.amount),
            }),
            Err(failure) => {
                warn!(request_id, %failure, "The ledger did not answer about a top-up a person looks into");
                None
            }
        };
        let bank = match within(self.banking.charge_evidence(request_id)).await {
            Ok(ChargeEvidence::Moved { amount }) => Some(AtTheBank {
                charge: "MOVED",
                amount: Some(amount),
            }),
            Ok(ChargeEvidence::NotMoved) => Some(AtTheBank {
                charge: "NOT_MOVED",
                amount: None,
            }),
            Ok(ChargeEvidence::Unknown) => Some(AtTheBank {
                charge: "UNKNOWN",
                amount: None,
            }),
            Err(failure) => {
                warn!(request_id, %failure, "The bank did not answer about a top-up a person looks into");
                None
            }
        };
        let started = match within(self.money.started(request_id)).await {
            Ok(started) => Some(started),
            Err(failure) => {
                warn!(request_id, %failure, "money-service did not answer about a top-up a person looks into");
                None
            }
        };
        let moved_without_an_owner = match (&ledger, &bank, &started) {
            (Some(ledger), Some(bank), Some(started)) => Some(match bank.amount {
                Some(moved) if bank.charge == "MOVED" => {
                    !ledger.owned_by_wallet_service && !has_an_owner(started, moved)
                }
                _ => false,
            }),
            _ => None,
        };
        let money_service = started.map(|started| match started {
            Started::ByMoneyService(top_up) => AtMoneyService {
                started: true,
                status: Some(top_up.status.name()),
                amount: Some(top_up.amount),
            },
            Started::ByWalletService | Started::ByNobody => AtMoneyService {
                started: false,
                status: None,
                amount: None,
            },
        });
        Ok(Investigated {
            review,
            ledger,
            money_service,
            bank,
            moved_without_an_owner,
        })
    }

    pub async fn look_for_owners(&self) -> Result<OwnersRound, Refused> {
        let mut alone = self.pool.acquire().await?;
        let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext($1))")
            .bind(OWNERS_ROUND)
            .fetch_one(&mut *alone)
            .await?;
        if !taken {
            return Ok(OwnersRound::LeftToAnother);
        }
        alone.close_on_drop();
        let asked = self.asked_about_owners().await;
        if let Err(failure) = sqlx::query("SELECT pg_advisory_unlock(hashtext($1))")
            .bind(OWNERS_ROUND)
            .execute(&mut *alone)
            .await
        {
            warn!(error = %failure, "Could not give back the round of the look for money moved without an owner, so it is given back when its connection closes");
        }
        Ok(OwnersRound::Looked { asked: asked? })
    }

    async fn asked_about_owners(&self) -> Result<i64, Refused> {
        let mut asked = 0;
        let mut after: Option<(OffsetDateTime, String)> = None;
        loop {
            let refused: Vec<(OffsetDateTime, String)> = sqlx::query_as(
                "SELECT saga.ended_at, saga.id FROM outlast_saga saga \
                 LEFT JOIN top_up_owner_check checked ON checked.request_id = saga.id \
                 WHERE saga.kind = $1 AND saga.ended_at IS NOT NULL \
                 AND jsonb_typeof(saga.state -> 'stage') = 'object' AND jsonb_exists(saga.state -> 'stage', 'LedgerRefused') \
                 AND (checked.verdict IS NULL OR checked.verdict = ANY($5)) \
                 AND ($3::timestamptz IS NULL OR (saga.ended_at, saga.id) > ($3, $4)) \
                 ORDER BY saga.ended_at, saga.id LIMIT $2",
            )
            .bind(TopUp::KIND)
            .bind(UNOWNED_CHECKED_AT_ONCE)
            .bind(after.as_ref().map(|(ended_at, _)| *ended_at))
            .bind(after.as_ref().map(|(_, id)| id.as_str()))
            .bind(Owned::ASKED_AGAIN.as_slice())
            .fetch_all(&self.pool)
            .await?;
            let Some(last) = refused.last().cloned() else {
                return Ok(asked);
            };
            for (_, request_id) in refused {
                asked += 1;
                match self.owner_of_what_moved(&request_id).await {
                    Ok(owned) => {
                        if let Owned::ByNobody(amount) = owned {
                            warn!(
                                request_id,
                                amount,
                                "The bank moved the money of a top-up that the ledger does not keep for wallet-service and that money-service did not start with that amount or ended as failed, so a person looks into it"
                            );
                        }
                        self.owner_learned(&request_id, owned).await?;
                    }
                    Err(failure) => {
                        warn!(
                            request_id,
                            %failure,
                            "Could not learn whether the bank moved the money of a top-up the ledger refused, so what was known of it stays and it is looked at again next round"
                        );
                        self.owner_not_learned(&request_id, &failure).await?;
                    }
                }
            }
            after = Some(last);
        }
    }

    async fn owner_learned(&self, request_id: &str, owned: Owned) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO top_up_owner_check AS checked (request_id, verdict, moved_amount, checked_at) \
             VALUES ($1, $2, $3, now()) ON CONFLICT (request_id) DO UPDATE SET verdict = EXCLUDED.verdict, \
             moved_amount = EXCLUDED.moved_amount, checked_at = EXCLUDED.checked_at, failure = NULL, failed_at = NULL \
             WHERE checked.verdict = ANY($4)",
        )
        .bind(request_id)
        .bind(owned.name())
        .bind(owned.moved())
        .bind(Owned::ASKED_AGAIN.as_slice())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn owner_not_learned(&self, request_id: &str, failure: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO top_up_owner_check AS checked (request_id, verdict, failure, failed_at) \
             VALUES ($1, $2, $3, now()) ON CONFLICT (request_id) DO UPDATE SET failure = EXCLUDED.failure, \
             failed_at = EXCLUDED.failed_at WHERE checked.verdict = ANY($4)",
        )
        .bind(request_id)
        .bind(NOT_KNOWN)
        .bind(failure)
        .bind(Owned::ASKED_AGAIN.as_slice())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn owner_of_what_moved(&self, request_id: &str) -> Result<Owned, String> {
        if within(self.ledger.top_up(request_id))
            .await
            .map_err(|failure| format!("{failure:?}"))?
            .is_some_and(|entry| entry.keeps_money())
        {
            return Ok(Owned::KeptByTheLedger);
        }
        let amount = match within(self.banking.charge_seen(request_id))
            .await
            .map_err(|failure| format!("{failure:?}"))?
        {
            ChargeSeen::Moved { amount } => amount,
            ChargeSeen::NotMovedForGood => return Ok(Owned::NotMoved),
            ChargeSeen::NoTransfer => return Ok(Owned::NoTransfer),
            ChargeSeen::NotSettled => {
                return Err("the bank has not settled the charge".to_owned());
            }
        };
        let started = within(self.money.started(request_id))
            .await
            .map_err(|failure| format!("{failure:?}"))?;
        Ok(match started {
            Started::ByWalletService => Owned::KeptByTheLedger,
            Started::ByMoneyService(top_up) if top_up.amount == amount => match top_up.status {
                Listed::Succeeded => Owned::KeptByMoneyService(amount),
                Listed::Failed => Owned::ByNobody(amount),
                Listed::Pending | Listed::RollbackUnconfirmed | Listed::ChargeRefusedButMoved => {
                    Owned::RunByMoneyService(amount)
                }
            },
            Started::ByMoneyService(_) | Started::ByNobody => Owned::ByNobody(amount),
        })
    }
}

const OWNERS_ROUND: &str = "wallet_top_up_owner_check";
const NOT_KNOWN: &str = "NOT_KNOWN";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnersRound {
    Looked { asked: i64 },
    LeftToAnother,
}

#[derive(Clone, Copy)]
enum Owned {
    KeptByTheLedger,
    NotMoved,
    NoTransfer,
    KeptByMoneyService(i64),
    RunByMoneyService(i64),
    ByNobody(i64),
}

impl Owned {
    const BY_NOBODY: &str = "BY_NOBODY";
    const NO_TRANSFER: &str = "NO_TRANSFER";
    const RUN_BY_MONEY_SERVICE: &str = "RUN_BY_MONEY_SERVICE";
    const ASKED_AGAIN: [&str; 4] = [
        NOT_KNOWN,
        Self::NO_TRANSFER,
        Self::RUN_BY_MONEY_SERVICE,
        Self::BY_NOBODY,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::KeptByTheLedger => "KEPT_BY_THE_LEDGER",
            Self::NotMoved => "NOT_MOVED",
            Self::NoTransfer => Self::NO_TRANSFER,
            Self::KeptByMoneyService(_) => "KEPT_BY_MONEY_SERVICE",
            Self::RunByMoneyService(_) => Self::RUN_BY_MONEY_SERVICE,
            Self::ByNobody(_) => Self::BY_NOBODY,
        }
    }

    fn moved(self) -> Option<i64> {
        match self {
            Self::KeptByTheLedger | Self::NotMoved | Self::NoTransfer => None,
            Self::KeptByMoneyService(amount)
            | Self::RunByMoneyService(amount)
            | Self::ByNobody(amount) => Some(amount),
        }
    }
}

fn asked(request: &ApprovalRequest) -> Option<(&str, Resolution)> {
    let request_id = request.subject.strip_prefix(SUBJECT_PREFIX)?;
    let resolution = resolution_named(request.detail["outcome"].as_str()?)?;
    (request.action == RESOLVE).then_some((request_id, resolution))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LookedForOwners {
    pub found: i64,
    pub not_checked: i64,
}

pub struct ReviewCarry {
    pub reviews: Arc<Reviews>,
}

impl CarryOut for ReviewCarry {
    async fn carry_out(&self, request: &ApprovalRequest) -> CarriedOut {
        let Some((request_id, resolution)) = asked(request) else {
            return CarriedOut::Overtaken("ACTION_UNREADABLE".to_owned());
        };
        let by = request.carried_by();
        if !REASON_CODES.contains(&by.code) {
            return CarriedOut::Overtaken("ACTION_UNREADABLE".to_owned());
        }
        match self
            .reviews
            .resolve(request_id, resolution, &by, Some(request.id))
            .await
        {
            Ok(acted) => CarriedOut::Done(acted.outcome.to_owned()),
            Err(Refused::Decided(Refusal::NotInReview) | Refused::Unknown) => {
                match self.reviews.carried_under(request.id).await {
                    Ok(Some(outcome)) => CarriedOut::Done(outcome),
                    Ok(None) => CarriedOut::Overtaken(Refusal::NotInReview.name().to_owned()),
                    Err(failure) => CarriedOut::NotYet(failure.to_string()),
                }
            }
            Err(Refused::Decided(refusal)) if refusal.may_pass_without_a_person() => {
                CarriedOut::NotYet(refusal.name().to_owned())
            }
            Err(Refused::Decided(refusal)) => CarriedOut::Overtaken(refusal.name().to_owned()),
            Err(Refused::ByTheLedger(refusal)) => CarriedOut::Overtaken(refusal),
            Err(refused) => CarriedOut::NotYet(format!("{refused:?}")),
        }
    }

    async fn still_fits(&self, request: &ApprovalRequest) -> Option<bool> {
        let (request_id, _) = asked(request)?;
        match self.reviews.waiting(request_id).await {
            Ok(_) => Some(true),
            Err(Refused::Decided(Refusal::NotInReview) | Refused::Unknown) => Some(false),
            Err(_) => None,
        }
    }
}
