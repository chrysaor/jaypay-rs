use std::{collections::HashMap, convert::Infallible, fmt, time::Duration};

use jaypay_common::trace_context::{carried, continued};
use outlast::inbox::Receipt;
use outlast::outbox::{BoxError, Message, Transport};
use outlast::saga::{Delivery, Saga, Step, deliver};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, PgTransaction};
use tracing::{Instrument, error, info, info_span, warn};
use uuid::Uuid;

use super::{
    banking::{
        AccountAnswer, BankRefusal, BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer,
    },
    flow::Flow,
    history,
    ledger::{Held, Ledger, LedgerAnswer, LedgerStep},
    membership::MembershipService,
};

pub const CHECK_MEMBERSHIP: &str = "check-membership";
pub const CHECK_ACCOUNT: &str = "check-registered-bank-account";
pub const CLAIM: &str = "claim-top-up";
pub const CHARGE: &str = "request-firm-banking";
pub const ROLL_BACK: &str = "rollback-firm-banking";
pub const ASK_ABOUT_CHARGE: &str = "inquire-firm-banking";
pub const LEDGER_STEP: &str = "ledger-step";

#[derive(Clone, Copy, Debug)]
pub struct TopUpTiming {
    pub deadline: Duration,
    pub rollback_retry_after: Duration,
    pub rollback_attempts: u32,
    pub ask_after: Duration,
    pub asks: u32,
}

impl Default for TopUpTiming {
    fn default() -> Self {
        Self {
            deadline: Duration::from_secs(60),
            rollback_retry_after: Duration::from_secs(30),
            rollback_attempts: 5,
            ask_after: Duration::from_secs(300),
            asks: 9,
        }
    }
}

impl TopUpTiming {
    fn waits_for_a_rollback(&self, sent: u32) -> Duration {
        self.rollback_retry_after * (1 << sent.min(16))
    }

    fn waits_to_ask(&self, asked: u32) -> Duration {
        let doubled = if asked < self.asks {
            asked.saturating_sub(1).min(16)
        } else {
            0
        };
        self.ask_after * (1 << doubled)
    }

    pub fn longest_planned_wait(&self) -> Duration {
        let rollbacks: Duration = (0..self.rollback_attempts)
            .map(|sent| self.waits_for_a_rollback(sent))
            .sum();
        let asks: Duration = (0..=self.asks).map(|asked| self.waits_to_ask(asked)).sum();
        self.deadline + self.rollback_retry_after + rollbacks + asks
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TopUpOrder {
    pub request_id: String,
    pub member: String,
    pub amount: i64,
    pub bank_name: String,
    pub bank_account: String,
    #[serde(default)]
    pub trace: HashMap<String, String>,
}

impl TopUpOrder {
    pub fn is_the_same_order_as(&self, other: &TopUpOrder) -> bool {
        (
            &self.request_id,
            &self.member,
            self.amount,
            &self.bank_name,
            &self.bank_account,
        ) == (
            &other.request_id,
            &other.member,
            other.amount,
            &other.bank_name,
            &other.bank_account,
        )
    }

    pub fn new(
        request_id: &str,
        member: &str,
        amount: i64,
        bank_name: &str,
        bank_account: &str,
    ) -> Self {
        Self {
            request_id: request_id.to_owned(),
            member: member.to_owned(),
            amount,
            bank_name: bank_name.to_owned(),
            bank_account: bank_account.to_owned(),
            trace: carried(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    MemberNotConfirmed,
    #[serde(alias = "NoBankAccount")]
    BankAccountNotConfirmed,
    RequestIdReused,
    ChargeRefused,
    DeadlinePassed,
}

impl Failure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::MemberNotConfirmed => "membership-service did not confirm the member",
            Self::BankAccountNotConfirmed => "The bank did not confirm the account",
            Self::RequestIdReused => "The ledger did not grant this top-up its request ID",
            Self::ChargeRefused => "The bank refused the charge",
            Self::DeadlinePassed => "The recharge did not finish before its deadline",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    ChargeRefusedButMoved,
    RefundRefused,
    RefundUnconfirmed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TopUpState {
    pub order: TopUpOrder,
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<BankRefusal>,
}

impl TopUpState {
    pub fn new(order: TopUpOrder, stage: Stage) -> Self {
        Self {
            order,
            stage,
            refusal: None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    CheckingMembership,
    CheckingAccount,
    Charging,
    AskingAboutCharge,
    Crediting,
    Voiding(Failure),
    VoidingBeforeRollback,
    RollingBack { sent: u32 },
    HoldingToAsk,
    Asking { asked: u32 },
    Releasing,
    HoldingForReview { attempts: u32, reason: Review },
    Recharged,
    Failed(Failure),
    RolledBack,
    ReviewNeeded { attempts: u32, reason: Review },
    LedgerRefused { step: LedgerStep, error: String },
}

impl Stage {
    pub fn awaits(&self, message: &TopUpMessage) -> bool {
        use Stage as S;
        use TopUpMessage as M;
        match message {
            M::MembershipChecked { .. } => matches!(self, S::CheckingMembership),
            M::AccountChecked { .. } | M::Claimed { .. } => matches!(self, S::CheckingAccount),
            M::Charged { .. } => matches!(self, S::Charging | S::AskingAboutCharge),
            M::ChargeInquired { .. } => matches!(self, S::AskingAboutCharge),
            M::RolledBack { .. } => matches!(self, S::RollingBack { .. } | S::Asking { .. }),
            M::LedgerAnswered { step, .. } => waits_for_the_ledger(self, *step),
            M::EntryPosted { posted, .. } => posted.awaited_by(self).is_some(),
            _ => false,
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Recharged => "SUCCEEDED",
            Self::Failed(_) | Self::RolledBack => "FAILED",
            Self::ReviewNeeded { .. } => "REVIEW_NEEDED",
            Self::LedgerRefused { .. } => "LEDGER_REFUSED",
            _ => "PENDING",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LedgerOrder {
    pub order: TopUpOrder,
    pub step: LedgerStep,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Posted {
    Credit,
    Hold,
    Release,
}

impl Posted {
    pub fn awaited_by(self, stage: &Stage) -> Option<LedgerStep> {
        use Stage as S;
        match (self, stage) {
            (Self::Credit, S::Crediting) => Some(LedgerStep::Credit),
            (Self::Hold, S::HoldingToAsk) => Some(LedgerStep::Hold(Held::RefundUnconfirmed)),
            (
                Self::Hold,
                S::HoldingForReview {
                    reason: Review::ChargeRefusedButMoved,
                    ..
                },
            ) => Some(LedgerStep::Hold(Held::RefusedCharge)),
            (Self::Hold, S::HoldingForReview { .. }) => {
                Some(LedgerStep::Hold(Held::RefundUnconfirmed))
            }
            (Self::Release, S::Releasing) => Some(LedgerStep::Release(Held::RefundUnconfirmed)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopUpFact {
    pub request_id: String,
    pub posted: Posted,
    pub member: Option<String>,
    pub amount: i64,
}

impl TopUpOrder {
    pub fn told_by(&self, fact: &TopUpFact) -> bool {
        self.amount == fact.amount
            && fact
                .member
                .as_ref()
                .is_none_or(|member| *member == self.member)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopUpMessage {
    Requested(TopUpOrder),
    MembershipChecked {
        request_id: String,
        valid: bool,
    },
    AccountChecked {
        request_id: String,
        answer: AccountAnswer,
    },
    Claimed {
        request_id: String,
        answer: LedgerAnswer,
    },
    Charged {
        request_id: String,
        answer: ChargeAnswer,
    },
    ChargeInquired {
        request_id: String,
        answer: ChargeInquiry,
    },
    RolledBack {
        request_id: String,
        answer: RefundAnswer,
    },
    LedgerAnswered {
        request_id: String,
        step: LedgerStep,
        answer: LedgerAnswer,
    },
    EntryPosted {
        request_id: String,
        posted: Posted,
    },
}

impl TopUpMessage {
    fn request_id(&self) -> &str {
        match self {
            Self::Requested(order) => &order.request_id,
            Self::MembershipChecked { request_id, .. }
            | Self::AccountChecked { request_id, .. }
            | Self::Claimed { request_id, .. }
            | Self::Charged { request_id, .. }
            | Self::ChargeInquired { request_id, .. }
            | Self::RolledBack { request_id, .. }
            | Self::LedgerAnswered { request_id, .. }
            | Self::EntryPosted { request_id, .. } => request_id,
        }
    }

    fn refusal(&self) -> Option<BankRefusal> {
        match self {
            Self::AccountChecked {
                answer: AccountAnswer::Refused(refusal),
                ..
            }
            | Self::Charged {
                answer: ChargeAnswer::Refused(refusal) | ChargeAnswer::RefusedButMoved(refusal),
                ..
            }
            | Self::ChargeInquired {
                answer: ChargeInquiry::Refused(refusal) | ChargeInquiry::RefusedButMoved(refusal),
                ..
            } => *refusal,
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begun {
    Started,
    Repeated(TopUpState),
}

#[derive(Debug)]
pub enum StartError {
    RequestIdReused { first: Box<TopUpOrder> },
    RunByMoneyService,
    Saga(outlast::saga::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestIdReused { first } => write!(
                f,
                "the request id {} was already used for another top-up",
                first.request_id
            ),
            Self::RunByMoneyService => {
                f.write_str("the request id names a top-up that money-service started")
            }
            Self::Saga(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RequestIdReused { .. } | Self::RunByMoneyService => None,
            Self::Saga(error) => Some(error),
        }
    }
}

impl From<outlast::saga::Error> for StartError {
    fn from(error: outlast::saga::Error) -> Self {
        Self::Saga(error)
    }
}

impl From<sqlx::Error> for StartError {
    fn from(error: sqlx::Error) -> Self {
        Self::Saga(error.into())
    }
}

type TopUpStep = Step<TopUpState, Infallible>;

#[derive(Clone)]
pub struct TopUp {
    timing: TopUpTiming,
}

impl TopUp {
    pub fn new(timing: TopUpTiming) -> Self {
        Self { timing }
    }

    pub async fn start(
        &self,
        transaction: &mut PgTransaction<'_>,
        order: TopUpOrder,
    ) -> Result<Begun, StartError> {
        let requested = TopUpMessage::Requested(order.clone());
        if history::opened(transaction, &order).await?
            && deliver(transaction, self, Uuid::new_v4(), &requested).await? == Delivery::Started
        {
            return Ok(Begun::Started);
        }
        let stored: Option<Value> =
            sqlx::query_scalar("SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2")
                .bind(Self::KIND)
                .bind(&order.request_id)
                .fetch_optional(&mut **transaction)
                .await?;
        let Some(stored) = stored else {
            return Err(StartError::RunByMoneyService);
        };
        let first: TopUpState = serde_json::from_value(stored).map_err(|source| {
            outlast::saga::Error::UnknownState {
                kind: Self::KIND,
                id: order.request_id.clone(),
                source,
            }
        })?;
        if first.order.is_the_same_order_as(&order) {
            Ok(Begun::Repeated(first))
        } else {
            Err(StartError::RequestIdReused {
                first: Box::new(first.order),
            })
        }
    }

    fn roll_back(&self, top_up: TopUpState, sent: u32) -> TopUpStep {
        let retry_after = self.timing.waits_for_a_rollback(sent);
        let command = top_up.order.clone();
        Step::to(at(top_up, Stage::RollingBack { sent: sent + 1 }))
            .send(ROLL_BACK, &command)
            .deadline(retry_after)
    }

    fn wait_to_ask(&self, top_up: TopUpState, asked: u32) -> TopUpStep {
        Step::to(at(top_up, Stage::Asking { asked })).deadline(self.timing.waits_to_ask(asked))
    }

    fn ask(&self, top_up: TopUpState, asked: u32) -> TopUpStep {
        let command = top_up.order.clone();
        self.wait_to_ask(top_up, asked + 1)
            .send(ROLL_BACK, &command)
    }

    fn carried(&self, top_up: TopUpState, stage: Stage, step: LedgerStep) -> TopUpStep {
        use Stage as S;
        match (stage, step) {
            (S::Crediting, LedgerStep::Credit) => Step::end(at(top_up, S::Recharged)),
            (S::Voiding(failure), LedgerStep::Void) => Step::end(at(top_up, S::Failed(failure))),
            (S::VoidingBeforeRollback, LedgerStep::Void) => self.roll_back(top_up, 0),
            (S::HoldingToAsk, LedgerStep::Hold(Held::RefundUnconfirmed)) => {
                self.wait_to_ask(top_up, 0)
            }
            (S::Releasing, LedgerStep::Release(Held::RefundUnconfirmed)) => {
                Step::end(at(top_up, S::RolledBack))
            }
            (S::HoldingForReview { attempts, reason }, LedgerStep::Hold(_)) => {
                Step::end(at(top_up, S::ReviewNeeded { attempts, reason }))
            }
            (stage, _) => Step::to(at(top_up, stage)),
        }
    }
}

fn at(top_up: TopUpState, stage: Stage) -> TopUpState {
    TopUpState { stage, ..top_up }
}

fn on_the_ledger(top_up: TopUpState, stage: Stage, step: LedgerStep) -> TopUpStep {
    let failure = match stage {
        Stage::Voiding(failure) => Some(failure),
        Stage::VoidingBeforeRollback => Some(Failure::DeadlinePassed),
        _ => None,
    };
    let command = LedgerOrder {
        order: top_up.order.clone(),
        step,
        failure,
    };
    Step::to(at(top_up, stage))
        .send(LEDGER_STEP, &command)
        .clear_deadline()
}

fn credit(top_up: TopUpState) -> TopUpStep {
    on_the_ledger(top_up, Stage::Crediting, LedgerStep::Credit)
}

fn void(top_up: TopUpState, failure: Failure) -> TopUpStep {
    on_the_ledger(top_up, Stage::Voiding(failure), LedgerStep::Void)
}

fn give_up_charging(top_up: TopUpState) -> TopUpStep {
    on_the_ledger(top_up, Stage::VoidingBeforeRollback, LedgerStep::Void)
}

fn hold_to_ask(top_up: TopUpState) -> TopUpStep {
    on_the_ledger(
        top_up,
        Stage::HoldingToAsk,
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn release(top_up: TopUpState) -> TopUpStep {
    on_the_ledger(
        top_up,
        Stage::Releasing,
        LedgerStep::Release(Held::RefundUnconfirmed),
    )
}

fn hold_refused_charge(top_up: TopUpState) -> TopUpStep {
    on_the_ledger(
        top_up,
        Stage::HoldingForReview {
            attempts: 0,
            reason: Review::ChargeRefusedButMoved,
        },
        LedgerStep::Hold(Held::RefusedCharge),
    )
}

fn hold_for_review(top_up: TopUpState, attempts: u32, reason: Review) -> TopUpStep {
    on_the_ledger(
        top_up,
        Stage::HoldingForReview { attempts, reason },
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn charged(answer: ChargeAnswer, top_up: TopUpState, waiting: Stage) -> TopUpStep {
    match answer {
        ChargeAnswer::Succeeded => credit(top_up),
        ChargeAnswer::Refused(_) => void(top_up, Failure::ChargeRefused),
        ChargeAnswer::RefusedButMoved(_) => hold_refused_charge(top_up),
        ChargeAnswer::Unconfirmed => Step::to(at(top_up, waiting)),
    }
}

fn waits_for_the_ledger(stage: &Stage, step: LedgerStep) -> bool {
    use Stage as S;
    matches!(
        (stage, step),
        (S::Crediting, LedgerStep::Credit)
            | (S::Voiding(_) | S::VoidingBeforeRollback, LedgerStep::Void)
            | (S::HoldingToAsk, LedgerStep::Hold(Held::RefundUnconfirmed))
            | (S::Releasing, LedgerStep::Release(Held::RefundUnconfirmed))
            | (S::HoldingForReview { .. }, LedgerStep::Hold(_))
    )
}

impl Saga for TopUp {
    const KIND: &'static str = "top-up";
    type State = TopUpState;
    type Message = TopUpMessage;
    type Effect = Infallible;

    fn id(&self, message: &TopUpMessage) -> String {
        message.request_id().to_owned()
    }

    fn start(&self, message: &TopUpMessage) -> Option<TopUpStep> {
        let TopUpMessage::Requested(order) = message else {
            return None;
        };
        Some(
            Step::to(TopUpState::new(order.clone(), Stage::CheckingMembership))
                .send(CHECK_MEMBERSHIP, order)
                .deadline(self.timing.deadline),
        )
    }

    fn handle(&self, state: TopUpState, message: &TopUpMessage) -> TopUpStep {
        use Stage as S;
        use TopUpMessage as M;
        if !state.stage.awaits(message) {
            return Step::to(state);
        }
        let stage = state.stage.clone();
        let top_up = TopUpState {
            refusal: message.refusal().or(state.refusal),
            ..state
        };
        match (stage, message) {
            (S::CheckingMembership, M::MembershipChecked { valid: true, .. }) => {
                let command = top_up.order.clone();
                Step::to(at(top_up, S::CheckingAccount)).send(CHECK_ACCOUNT, &command)
            }
            (S::CheckingMembership, M::MembershipChecked { valid: false, .. }) => {
                void(top_up, Failure::MemberNotConfirmed)
            }
            (
                S::CheckingAccount,
                M::AccountChecked {
                    answer: AccountAnswer::Confirmed,
                    ..
                },
            ) => {
                let command = top_up.order.clone();
                Step::to(at(top_up, S::CheckingAccount)).send(CLAIM, &command)
            }
            (
                S::CheckingAccount,
                M::Claimed {
                    answer: LedgerAnswer::Carried,
                    ..
                },
            ) => {
                let command = top_up.order.clone();
                Step::to(at(top_up, S::Charging)).send(CHARGE, &command)
            }
            (
                S::CheckingAccount,
                M::Claimed {
                    answer: LedgerAnswer::Refused(_),
                    ..
                },
            ) => Step::end(at(top_up, S::Failed(Failure::RequestIdReused))),
            (
                S::CheckingAccount,
                M::AccountChecked {
                    answer: AccountAnswer::Refused(_),
                    ..
                },
            ) => void(top_up, Failure::BankAccountNotConfirmed),
            (waiting @ (S::Charging | S::AskingAboutCharge), M::Charged { answer, .. }) => {
                charged(*answer, top_up, waiting)
            }
            (S::AskingAboutCharge, M::ChargeInquired { answer, .. }) => match answer {
                ChargeInquiry::Applied => credit(top_up),
                ChargeInquiry::RefusedButMoved(_) => hold_refused_charge(top_up),
                ChargeInquiry::Refused(_) | ChargeInquiry::NotSettled => give_up_charging(top_up),
            },
            (
                S::RollingBack { .. },
                M::RolledBack {
                    answer: RefundAnswer::Finished,
                    ..
                },
            ) => Step::end(at(top_up, S::RolledBack)),
            (
                S::Asking { .. },
                M::RolledBack {
                    answer: RefundAnswer::Finished,
                    ..
                },
            ) => release(top_up),
            (
                S::RollingBack { sent },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(top_up, sent, Review::RefundRefused),
            (
                S::Asking { asked },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(
                top_up,
                self.timing.rollback_attempts + asked,
                Review::RefundRefused,
            ),
            (
                S::Voiding(
                    Failure::DeadlinePassed
                    | Failure::MemberNotConfirmed
                    | Failure::BankAccountNotConfirmed,
                ),
                M::LedgerAnswered {
                    step: LedgerStep::Void,
                    answer: LedgerAnswer::Refused(error),
                    ..
                },
            ) if error == "TOP_UP_OPENED_ELSEWHERE" => {
                Step::end(at(top_up, S::Failed(Failure::RequestIdReused)))
            }
            (stage, M::LedgerAnswered { step, answer, .. }) => match answer {
                LedgerAnswer::Carried => self.carried(top_up, stage, *step),
                LedgerAnswer::Refused(error) => Step::end(at(
                    top_up,
                    S::LedgerRefused {
                        step: *step,
                        error: error.clone(),
                    },
                )),
            },
            (stage, M::EntryPosted { posted, .. }) => match posted.awaited_by(&stage) {
                Some(step) => self.carried(top_up, stage, step),
                None => Step::to(at(top_up, stage)),
            },
            (stage, _) => Step::to(at(top_up, stage)),
        }
    }

    fn timeout(&self, state: TopUpState) -> TopUpStep {
        use Stage as S;
        let stage = state.stage.clone();
        let top_up = state;
        match stage {
            S::CheckingMembership | S::CheckingAccount => void(top_up, Failure::DeadlinePassed),
            S::Charging => {
                let command = top_up.order.clone();
                Step::to(at(top_up, S::AskingAboutCharge))
                    .send(ASK_ABOUT_CHARGE, &command)
                    .deadline(self.timing.rollback_retry_after)
            }
            S::AskingAboutCharge => give_up_charging(top_up),
            S::RollingBack { sent } if sent < self.timing.rollback_attempts => {
                self.roll_back(top_up, sent)
            }
            S::RollingBack { .. } => hold_to_ask(top_up),
            S::Asking { asked } if asked < self.timing.asks => self.ask(top_up, asked),
            S::Asking { asked } => hold_for_review(
                top_up,
                self.timing.rollback_attempts + asked,
                Review::RefundUnconfirmed,
            ),
            stage => Step::to(at(top_up, stage)),
        }
    }

    async fn perform(
        &self,
        _connection: &mut PgConnection,
        effect: Infallible,
    ) -> Result<(), BoxError> {
        match effect {}
    }
}

pub struct Calls {
    pool: PgPool,
    saga: TopUp,
    membership: MembershipService,
    banking: BankingService,
    ledger: Ledger,
    flow: Flow,
}

pub struct Answered {
    pub order: TopUpOrder,
    pub failure: Option<Failure>,
    pub reply: TopUpMessage,
}

impl Calls {
    pub fn new(
        pool: PgPool,
        saga: TopUp,
        membership: MembershipService,
        banking: BankingService,
        ledger: Ledger,
        flow: Flow,
    ) -> Self {
        Self {
            pool,
            saga,
            membership,
            banking,
            ledger,
            flow,
        }
    }

    async fn call(&self, message: &Message) -> Result<Answered, BoxError> {
        if message.kind == LEDGER_STEP {
            let LedgerOrder {
                order,
                step,
                failure,
            } = message.payload()?;
            let answer = self
                .ledger
                .carry(step, &order.request_id, &order.member, order.amount)
                .await?;
            if let LedgerAnswer::Refused(refusal) = &answer {
                error!(
                    request_id = order.request_id,
                    ?step,
                    refusal,
                    "The ledger refused a step of a top-up, so the top-up stops and a person has to look at it"
                );
            }
            return Ok(Answered {
                reply: TopUpMessage::LedgerAnswered {
                    request_id: order.request_id.clone(),
                    step,
                    answer,
                },
                order,
                failure,
            });
        }
        let order: TopUpOrder = message.payload()?;
        let request_id = order.request_id.clone();
        let reply = match message.kind.as_str() {
            CHECK_MEMBERSHIP => TopUpMessage::MembershipChecked {
                request_id,
                valid: self.membership.is_valid(&order.member).await?,
            },
            CHECK_ACCOUNT => TopUpMessage::AccountChecked {
                request_id,
                answer: self
                    .banking
                    .check_account(&order.bank_name, &order.bank_account)
                    .await?,
            },
            CLAIM => TopUpMessage::Claimed {
                answer: self
                    .ledger
                    .claim(&request_id, &order.member, order.amount)
                    .await?,
                request_id,
            },
            CHARGE => TopUpMessage::Charged {
                answer: self
                    .banking
                    .charge(
                        &order.request_id,
                        &order.bank_name,
                        &order.bank_account,
                        order.amount,
                    )
                    .await?,
                request_id,
            },
            ASK_ABOUT_CHARGE => TopUpMessage::ChargeInquired {
                answer: self.banking.inquire_charge(&order.request_id).await?,
                request_id,
            },
            ROLL_BACK => TopUpMessage::RolledBack {
                answer: self.banking.roll_back(&order.request_id).await?,
                request_id,
            },
            other => return Err(format!("{other} is no step of a top-up").into()),
        };
        Ok(Answered {
            order,
            failure: None,
            reply,
        })
    }
}

fn trace_of(message: &Message) -> HashMap<String, String> {
    let carried = if message.kind == LEDGER_STEP {
        &message.payload["order"]["trace"]
    } else {
        &message.payload["trace"]
    };
    serde_json::from_value(carried.clone()).unwrap_or_default()
}

impl Transport for Calls {
    fn kinds(&self) -> Vec<String> {
        [
            CHECK_MEMBERSHIP,
            CHECK_ACCOUNT,
            CLAIM,
            CHARGE,
            ASK_ABOUT_CHARGE,
            ROLL_BACK,
            LEDGER_STEP,
        ]
        .map(str::to_owned)
        .to_vec()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        let span = continued(
            info_span!(
                "top-up step",
                otel.name = %format_args!("top-up {}", message.kind),
                request_id = %message.key,
                attempt = message.attempt,
            ),
            &trace_of(message),
        );
        async {
            let answered = self.call(message).await.inspect_err(|failure| {
                warn!(step = message.kind, %failure, "A step of a top-up did not get its answer and is sent again");
            })?;
            let mut transaction = self.pool.begin().await?;
            let awaited = awaited(&mut transaction, &answered).await?;
            if awaited && matches!(answered.reply, TopUpMessage::Claimed { answer: LedgerAnswer::Carried, .. }) {
                let live: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM outlast_saga s JOIN outlast_deadline d ON d.id = s.deadline_id \
                     WHERE s.kind = $1 AND s.id = $2 AND LEAST(d.first_due_at, d.due_at) > clock_timestamp() AND d.failed_at IS NULL)"
                ).bind(TopUp::KIND).bind(&answered.order.request_id).fetch_one(&mut *transaction).await?;
                if !live {
                    return Ok(());
                }
            }
            let delivery =
                deliver(&mut transaction, &self.saga, message.id, &answered.reply).await?;
            transaction.commit().await?;
            match delivery {
                Delivery::Handled if awaited => self.flow.told(&answered),
                Delivery::Ended => info!(
                    step = message.kind,
                    "An answer came after its top-up ended, so it changes nothing"
                ),
                _ => {}
            }
            Ok(())
        }
        .instrument(span)
        .await
    }
}

async fn awaited(
    transaction: &mut PgTransaction<'_>,
    answered: &Answered,
) -> Result<bool, BoxError> {
    let Some(state) = locked(transaction, &answered.order.request_id).await? else {
        return Ok(false);
    };
    if matches!(answered.reply, TopUpMessage::Claimed { .. })
        && !state.order.is_the_same_order_as(&answered.order)
    {
        return Err("The top-up claim belongs to another order".into());
    }
    Ok(state.stage.awaits(&answered.reply))
}

async fn locked(
    transaction: &mut PgTransaction<'_>,
    request_id: &str,
) -> Result<Option<TopUpState>, BoxError> {
    let stored: Option<Value> =
        sqlx::query_scalar("SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2 FOR UPDATE")
            .bind(TopUp::KIND)
            .bind(request_id)
            .fetch_optional(&mut **transaction)
            .await?;
    Ok(match stored {
        Some(stored) => Some(serde_json::from_value(stored)?),
        None => None,
    })
}

pub const INBOX_CONSUMER: &str = "ledger-entries";
pub const STEPS_CONSUMER: &str = "durably-saga:top-up";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    Moved,
    Ignored,
    Repeated,
}

#[derive(Clone)]
pub struct Facts {
    pool: PgPool,
    saga: TopUp,
    flow: Flow,
}

impl Facts {
    pub fn new(pool: PgPool, saga: TopUp, flow: Flow) -> Self {
        Self { pool, saga, flow }
    }

    pub async fn take(&self, event_id: Uuid, fact: Option<TopUpFact>) -> Result<Taken, BoxError> {
        let mut transaction = self.pool.begin().await?;
        if outlast::inbox::receive(&mut *transaction, INBOX_CONSUMER, event_id).await?
            == Receipt::AlreadyProcessed
        {
            return Ok(Taken::Repeated);
        }
        let Some(fact) = fact else {
            transaction.commit().await?;
            return Ok(Taken::Ignored);
        };
        let reply = TopUpMessage::EntryPosted {
            request_id: fact.request_id.clone(),
            posted: fact.posted,
        };
        let awaited = match locked(&mut transaction, &fact.request_id).await? {
            Some(state) if !state.order.told_by(&fact) => {
                warn!(
                    request_id = fact.request_id,
                    %event_id,
                    posted = ?fact.posted,
                    amount = fact.amount,
                    member = fact.member,
                    "An entry of the ledger names a top-up with another amount or member, so it moves nothing"
                );
                None
            }
            Some(state) if state.stage.awaits(&reply) => Some(state.order),
            _ => None,
        };
        let Some(order) = awaited else {
            transaction.commit().await?;
            return Ok(Taken::Ignored);
        };
        let delivery = deliver(&mut transaction, &self.saga, event_id, &reply).await?;
        transaction.commit().await?;
        if delivery != Delivery::Handled {
            return Ok(Taken::Ignored);
        }
        info!(
            request_id = order.request_id,
            %event_id,
            posted = ?fact.posted,
            "The fact of an entry of the ledger moved a top-up before the answer of the ledger did"
        );
        self.flow.told(&Answered {
            order,
            failure: None,
            reply,
        });
        Ok(Taken::Moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(posted: Posted) -> TopUpMessage {
        TopUpMessage::EntryPosted {
            request_id: "r-1".to_owned(),
            posted,
        }
    }

    fn fact(member: Option<&str>, amount: i64) -> TopUpFact {
        TopUpFact {
            request_id: "r-1".to_owned(),
            posted: Posted::Credit,
            member: member.map(str::to_owned),
            amount,
        }
    }

    #[test]
    fn each_fact_moves_only_the_stage_that_waits_for_its_step_and_as_that_step() {
        use Stage as S;
        let review = |reason| S::HoldingForReview {
            attempts: 2,
            reason,
        };
        let awaited = [
            (Posted::Credit, S::Crediting, LedgerStep::Credit),
            (
                Posted::Hold,
                S::HoldingToAsk,
                LedgerStep::Hold(Held::RefundUnconfirmed),
            ),
            (
                Posted::Hold,
                review(Review::ChargeRefusedButMoved),
                LedgerStep::Hold(Held::RefusedCharge),
            ),
            (
                Posted::Hold,
                review(Review::RefundRefused),
                LedgerStep::Hold(Held::RefundUnconfirmed),
            ),
            (
                Posted::Hold,
                review(Review::RefundUnconfirmed),
                LedgerStep::Hold(Held::RefundUnconfirmed),
            ),
            (
                Posted::Release,
                S::Releasing,
                LedgerStep::Release(Held::RefundUnconfirmed),
            ),
        ];
        for (posted, stage, step) in &awaited {
            assert_eq!(
                posted.awaited_by(stage),
                Some(*step),
                "{posted:?} {stage:?}"
            );
            assert!(stage.awaits(&told(*posted)), "{posted:?} {stage:?}");
            assert!(waits_for_the_ledger(stage, *step), "{posted:?} {stage:?}");
        }
        let stages = [
            S::CheckingMembership,
            S::CheckingAccount,
            S::Charging,
            S::AskingAboutCharge,
            S::Crediting,
            S::Voiding(Failure::ChargeRefused),
            S::VoidingBeforeRollback,
            S::RollingBack { sent: 1 },
            S::HoldingToAsk,
            S::Asking { asked: 1 },
            S::Releasing,
            review(Review::RefundRefused),
            S::Recharged,
            S::Failed(Failure::ChargeRefused),
            S::RolledBack,
            S::ReviewNeeded {
                attempts: 1,
                reason: Review::RefundRefused,
            },
            S::LedgerRefused {
                step: LedgerStep::Credit,
                error: "TOP_UP_STEP_REFUSED".to_owned(),
            },
        ];
        for posted in [Posted::Credit, Posted::Hold, Posted::Release] {
            for stage in &stages {
                let listed = awaited
                    .iter()
                    .any(|(fact, waiting, _)| *fact == posted && waiting == stage);
                assert_eq!(stage.awaits(&told(posted)), listed, "{posted:?} {stage:?}");
            }
        }
    }

    #[test]
    fn a_fact_with_another_amount_or_member_does_not_tell_the_order() {
        let order = TopUpOrder::new("r-1", "42", 7000, "bank", "1234");

        assert!(order.told_by(&fact(Some("42"), 7000)));
        assert!(order.told_by(&fact(None, 7000)));
        assert!(!order.told_by(&fact(Some("43"), 7000)));
        assert!(!order.told_by(&fact(Some("42"), 7001)));
        assert!(!order.told_by(&fact(None, 6999)));
    }
}
