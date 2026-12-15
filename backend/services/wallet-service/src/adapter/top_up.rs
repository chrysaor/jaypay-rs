use std::{collections::HashMap, convert::Infallible, fmt, time::Duration};

use jaypay_common::trace_context::{carried, continued};
use outlast::outbox::{BoxError, Message, Transport};
use outlast::saga::{Delivery, Saga, Step, deliver};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, PgTransaction};
use tracing::{Instrument, error, info, info_span, warn};
use uuid::Uuid;

use super::{
    banking::{BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer},
    flow::Flow,
    ledger::{Held, Ledger, LedgerAnswer, LedgerStep},
    membership::MembershipService,
};

pub const CHECK_MEMBERSHIP: &str = "check-membership";
pub const CHECK_ACCOUNT: &str = "check-registered-bank-account";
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
    BankAccountNotConfirmed,
    ChargeRefused,
    DeadlinePassed,
}

impl Failure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::MemberNotConfirmed => "membership-service did not confirm the member",
            Self::BankAccountNotConfirmed => "The bank did not confirm the account",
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
            M::AccountChecked { .. } => matches!(self, S::CheckingAccount),
            M::Charged { .. } => matches!(self, S::Charging | S::AskingAboutCharge),
            M::ChargeInquired { .. } => matches!(self, S::AskingAboutCharge),
            M::RolledBack { .. } => matches!(self, S::RollingBack { .. } | S::Asking { .. }),
            M::LedgerAnswered { step, .. } => waits_for_the_ledger(self, *step),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopUpMessage {
    Requested(TopUpOrder),
    MembershipChecked {
        request_id: String,
        valid: bool,
    },
    AccountChecked {
        request_id: String,
        valid: bool,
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
}

impl TopUpMessage {
    fn request_id(&self) -> &str {
        match self {
            Self::Requested(order) => &order.request_id,
            Self::MembershipChecked { request_id, .. }
            | Self::AccountChecked { request_id, .. }
            | Self::Charged { request_id, .. }
            | Self::ChargeInquired { request_id, .. }
            | Self::RolledBack { request_id, .. }
            | Self::LedgerAnswered { request_id, .. } => request_id,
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
            Self::Saga(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RequestIdReused { .. } => None,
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
        if deliver(transaction, self, Uuid::new_v4(), &requested).await? == Delivery::Started {
            return Ok(Begun::Started);
        }
        let stored: Value =
            sqlx::query_scalar("SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2")
                .bind(Self::KIND)
                .bind(&order.request_id)
                .fetch_one(&mut **transaction)
                .await?;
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

    fn roll_back(&self, order: TopUpOrder, sent: u32) -> TopUpStep {
        let retry_after = self.timing.rollback_retry_after * (1 << sent.min(16));
        let command = order.clone();
        Step::to(at(order, Stage::RollingBack { sent: sent + 1 }))
            .send(ROLL_BACK, &command)
            .deadline(retry_after)
    }

    fn wait_to_ask(&self, order: TopUpOrder, asked: u32) -> TopUpStep {
        let doubled = if asked < self.timing.asks {
            asked.saturating_sub(1).min(16)
        } else {
            0
        };
        Step::to(at(order, Stage::Asking { asked }))
            .deadline(self.timing.ask_after * (1 << doubled))
    }

    fn ask(&self, order: TopUpOrder, asked: u32) -> TopUpStep {
        let command = order.clone();
        self.wait_to_ask(order, asked + 1).send(ROLL_BACK, &command)
    }

    fn carried(&self, order: TopUpOrder, stage: Stage, step: LedgerStep) -> TopUpStep {
        use Stage as S;
        match (stage, step) {
            (S::Crediting, LedgerStep::Credit) => Step::end(at(order, S::Recharged)),
            (S::Voiding(failure), LedgerStep::Void) => Step::end(at(order, S::Failed(failure))),
            (S::VoidingBeforeRollback, LedgerStep::Void) => self.roll_back(order, 0),
            (S::HoldingToAsk, LedgerStep::Hold(Held::RefundUnconfirmed)) => {
                self.wait_to_ask(order, 0)
            }
            (S::Releasing, LedgerStep::Release(Held::RefundUnconfirmed)) => {
                Step::end(at(order, S::RolledBack))
            }
            (S::HoldingForReview { attempts, reason }, LedgerStep::Hold(_)) => {
                Step::end(at(order, S::ReviewNeeded { attempts, reason }))
            }
            (stage, _) => Step::to(at(order, stage)),
        }
    }
}

fn at(order: TopUpOrder, stage: Stage) -> TopUpState {
    TopUpState { order, stage }
}

fn on_the_ledger(order: TopUpOrder, stage: Stage, step: LedgerStep) -> TopUpStep {
    let failure = match stage {
        Stage::Voiding(failure) => Some(failure),
        Stage::VoidingBeforeRollback => Some(Failure::DeadlinePassed),
        _ => None,
    };
    let command = LedgerOrder {
        order: order.clone(),
        step,
        failure,
    };
    Step::to(at(order, stage))
        .send(LEDGER_STEP, &command)
        .clear_deadline()
}

fn credit(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(order, Stage::Crediting, LedgerStep::Credit)
}

fn void(order: TopUpOrder, failure: Failure) -> TopUpStep {
    on_the_ledger(order, Stage::Voiding(failure), LedgerStep::Void)
}

fn give_up_charging(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(order, Stage::VoidingBeforeRollback, LedgerStep::Void)
}

fn hold_to_ask(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        order,
        Stage::HoldingToAsk,
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn release(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        order,
        Stage::Releasing,
        LedgerStep::Release(Held::RefundUnconfirmed),
    )
}

fn hold_refused_charge(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        order,
        Stage::HoldingForReview {
            attempts: 0,
            reason: Review::ChargeRefusedButMoved,
        },
        LedgerStep::Hold(Held::RefusedCharge),
    )
}

fn hold_for_review(order: TopUpOrder, attempts: u32, reason: Review) -> TopUpStep {
    on_the_ledger(
        order,
        Stage::HoldingForReview { attempts, reason },
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn charged(answer: ChargeAnswer, order: TopUpOrder, waiting: Stage) -> TopUpStep {
    match answer {
        ChargeAnswer::Succeeded => credit(order),
        ChargeAnswer::Refused => void(order, Failure::ChargeRefused),
        ChargeAnswer::RefusedButMoved => hold_refused_charge(order),
        ChargeAnswer::Unconfirmed => Step::to(at(order, waiting)),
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
            Step::to(at(order.clone(), Stage::CheckingMembership))
                .send(CHECK_MEMBERSHIP, order)
                .deadline(self.timing.deadline),
        )
    }

    fn handle(&self, state: TopUpState, message: &TopUpMessage) -> TopUpStep {
        use Stage as S;
        use TopUpMessage as M;
        let TopUpState { order, stage } = state;
        if !stage.awaits(message) {
            return Step::to(at(order, stage));
        }
        match (stage, message) {
            (S::CheckingMembership, M::MembershipChecked { valid: true, .. }) => {
                let command = order.clone();
                Step::to(at(order, S::CheckingAccount)).send(CHECK_ACCOUNT, &command)
            }
            (S::CheckingMembership, M::MembershipChecked { valid: false, .. }) => {
                void(order, Failure::MemberNotConfirmed)
            }
            (S::CheckingAccount, M::AccountChecked { valid: true, .. }) => {
                let command = order.clone();
                Step::to(at(order, S::Charging)).send(CHARGE, &command)
            }
            (S::CheckingAccount, M::AccountChecked { valid: false, .. }) => {
                void(order, Failure::BankAccountNotConfirmed)
            }
            (waiting @ (S::Charging | S::AskingAboutCharge), M::Charged { answer, .. }) => {
                charged(*answer, order, waiting)
            }
            (S::AskingAboutCharge, M::ChargeInquired { answer, .. }) => match answer {
                ChargeInquiry::Applied => credit(order),
                ChargeInquiry::RefusedButMoved => hold_refused_charge(order),
                ChargeInquiry::NotSettled => give_up_charging(order),
            },
            (
                S::RollingBack { .. },
                M::RolledBack {
                    answer: RefundAnswer::Finished,
                    ..
                },
            ) => Step::end(at(order, S::RolledBack)),
            (
                S::Asking { .. },
                M::RolledBack {
                    answer: RefundAnswer::Finished,
                    ..
                },
            ) => release(order),
            (
                S::RollingBack { sent },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(order, sent, Review::RefundRefused),
            (
                S::Asking { asked },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(
                order,
                self.timing.rollback_attempts + asked,
                Review::RefundRefused,
            ),
            (stage, M::LedgerAnswered { step, answer, .. }) => match answer {
                LedgerAnswer::Carried => self.carried(order, stage, *step),
                LedgerAnswer::Refused(error) => Step::end(at(
                    order,
                    S::LedgerRefused {
                        step: *step,
                        error: error.clone(),
                    },
                )),
            },
            (stage, _) => Step::to(at(order, stage)),
        }
    }

    fn timeout(&self, state: TopUpState) -> TopUpStep {
        use Stage as S;
        let TopUpState { order, stage } = state;
        match stage {
            S::CheckingMembership | S::CheckingAccount => void(order, Failure::DeadlinePassed),
            S::Charging => {
                let command = order.clone();
                Step::to(at(order, S::AskingAboutCharge))
                    .send(ASK_ABOUT_CHARGE, &command)
                    .deadline(self.timing.rollback_retry_after)
            }
            S::AskingAboutCharge => give_up_charging(order),
            S::RollingBack { sent } if sent < self.timing.rollback_attempts => {
                self.roll_back(order, sent)
            }
            S::RollingBack { .. } => hold_to_ask(order),
            S::Asking { asked } if asked < self.timing.asks => self.ask(order, asked),
            S::Asking { asked } => hold_for_review(
                order,
                self.timing.rollback_attempts + asked,
                Review::RefundUnconfirmed,
            ),
            stage => Step::to(at(order, stage)),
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
                valid: self
                    .banking
                    .check_account(&order.bank_name, &order.bank_account)
                    .await?,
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
    let stored: Option<Value> =
        sqlx::query_scalar("SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2 FOR UPDATE")
            .bind(TopUp::KIND)
            .bind(&answered.order.request_id)
            .fetch_optional(&mut **transaction)
            .await?;
    Ok(match stored {
        Some(stored) => serde_json::from_value::<TopUpState>(stored)?
            .stage
            .awaits(&answered.reply),
        None => false,
    })
}
