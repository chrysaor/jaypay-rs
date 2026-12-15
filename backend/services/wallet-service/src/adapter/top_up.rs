use std::{collections::HashMap, convert::Infallible, time::Duration};

use jaypay_common::trace_context::{carried, continued};
use outlast::outbox::{BoxError, Message, Transport};
use outlast::saga::{Delivery, Saga, Step, deliver};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, PgTransaction};
use tracing::{Instrument, error, info, info_span, warn};
use uuid::Uuid;

use super::{
    banking::{BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer},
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

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    ChargeRefusedButMoved,
    RefundRefused,
    RefundUnconfirmed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum TopUpState {
    CheckingMembership(TopUpOrder),
    CheckingAccount(TopUpOrder),
    Charging(TopUpOrder),
    AskingAboutCharge(TopUpOrder),
    Crediting(TopUpOrder),
    Voiding {
        order: TopUpOrder,
        failure: Failure,
    },
    VoidingBeforeRollback(TopUpOrder),
    RollingBack {
        order: TopUpOrder,
        sent: u32,
    },
    HoldingToAsk(TopUpOrder),
    Asking {
        order: TopUpOrder,
        asked: u32,
    },
    Releasing(TopUpOrder),
    HoldingForReview {
        order: TopUpOrder,
        attempts: u32,
        reason: Review,
    },
    Recharged,
    Failed(Failure),
    RolledBack,
    ReviewNeeded {
        attempts: u32,
        reason: Review,
    },
    LedgerRefused {
        step: LedgerStep,
        error: String,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LedgerOrder {
    pub order: TopUpOrder,
    pub step: LedgerStep,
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
    ) -> Result<Delivery, outlast::saga::Error> {
        deliver(
            transaction,
            self,
            Uuid::new_v4(),
            &TopUpMessage::Requested(order),
        )
        .await
    }

    fn roll_back(&self, order: TopUpOrder, sent: u32) -> TopUpStep {
        let retry_after = self.timing.rollback_retry_after * (1 << sent.min(16));
        Step::to(TopUpState::RollingBack {
            order: order.clone(),
            sent: sent + 1,
        })
        .send(ROLL_BACK, &order)
        .deadline(retry_after)
    }

    fn wait_to_ask(&self, order: TopUpOrder, asked: u32) -> TopUpStep {
        let doubled = if asked < self.timing.asks {
            asked.saturating_sub(1).min(16)
        } else {
            0
        };
        Step::to(TopUpState::Asking { order, asked })
            .deadline(self.timing.ask_after * (1 << doubled))
    }

    fn ask(&self, order: TopUpOrder, asked: u32) -> TopUpStep {
        self.wait_to_ask(order.clone(), asked + 1)
            .send(ROLL_BACK, &order)
    }

    fn carried(&self, state: TopUpState, step: LedgerStep) -> TopUpStep {
        use TopUpState as S;
        match (state, step) {
            (S::Crediting(_), LedgerStep::Credit) => Step::end(S::Recharged),
            (S::Voiding { failure, .. }, LedgerStep::Void) => Step::end(S::Failed(failure)),
            (S::VoidingBeforeRollback(order), LedgerStep::Void) => self.roll_back(order, 0),
            (S::HoldingToAsk(order), LedgerStep::Hold(Held::RefundUnconfirmed)) => {
                self.wait_to_ask(order, 0)
            }
            (S::Releasing(_), LedgerStep::Release(Held::RefundUnconfirmed)) => {
                Step::end(S::RolledBack)
            }
            (
                S::HoldingForReview {
                    attempts, reason, ..
                },
                LedgerStep::Hold(_),
            ) => Step::end(S::ReviewNeeded { attempts, reason }),
            (state, _) => Step::to(state),
        }
    }
}

fn on_the_ledger(state: TopUpState, order: &TopUpOrder, step: LedgerStep) -> TopUpStep {
    Step::to(state)
        .send(
            LEDGER_STEP,
            &LedgerOrder {
                order: order.clone(),
                step,
            },
        )
        .clear_deadline()
}

fn credit(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        TopUpState::Crediting(order.clone()),
        &order,
        LedgerStep::Credit,
    )
}

fn void(order: TopUpOrder, failure: Failure) -> TopUpStep {
    on_the_ledger(
        TopUpState::Voiding {
            order: order.clone(),
            failure,
        },
        &order,
        LedgerStep::Void,
    )
}

fn give_up_charging(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        TopUpState::VoidingBeforeRollback(order.clone()),
        &order,
        LedgerStep::Void,
    )
}

fn hold_to_ask(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        TopUpState::HoldingToAsk(order.clone()),
        &order,
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn release(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        TopUpState::Releasing(order.clone()),
        &order,
        LedgerStep::Release(Held::RefundUnconfirmed),
    )
}

fn hold_refused_charge(order: TopUpOrder) -> TopUpStep {
    on_the_ledger(
        TopUpState::HoldingForReview {
            order: order.clone(),
            attempts: 0,
            reason: Review::ChargeRefusedButMoved,
        },
        &order,
        LedgerStep::Hold(Held::RefusedCharge),
    )
}

fn hold_for_review(order: TopUpOrder, attempts: u32, reason: Review) -> TopUpStep {
    on_the_ledger(
        TopUpState::HoldingForReview {
            order: order.clone(),
            attempts,
            reason,
        },
        &order,
        LedgerStep::Hold(Held::RefundUnconfirmed),
    )
}

fn charged(
    answer: ChargeAnswer,
    order: TopUpOrder,
    waiting: fn(TopUpOrder) -> TopUpState,
) -> TopUpStep {
    match answer {
        ChargeAnswer::Succeeded => credit(order),
        ChargeAnswer::Refused => void(order, Failure::ChargeRefused),
        ChargeAnswer::RefusedButMoved => hold_refused_charge(order),
        ChargeAnswer::Unconfirmed => Step::to(waiting(order)),
    }
}

fn waits_for_the_ledger(state: &TopUpState, step: LedgerStep) -> bool {
    use TopUpState as S;
    matches!(
        (state, step),
        (S::Crediting(_), LedgerStep::Credit)
            | (
                S::Voiding { .. } | S::VoidingBeforeRollback(_),
                LedgerStep::Void
            )
            | (
                S::HoldingToAsk(_),
                LedgerStep::Hold(Held::RefundUnconfirmed)
            )
            | (
                S::Releasing(_),
                LedgerStep::Release(Held::RefundUnconfirmed)
            )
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
            Step::to(TopUpState::CheckingMembership(order.clone()))
                .send(CHECK_MEMBERSHIP, order)
                .deadline(self.timing.deadline),
        )
    }

    fn handle(&self, state: TopUpState, message: &TopUpMessage) -> TopUpStep {
        use TopUpMessage as M;
        use TopUpState as S;
        match (state, message) {
            (S::CheckingMembership(order), M::MembershipChecked { valid: true, .. }) => {
                Step::to(S::CheckingAccount(order.clone())).send(CHECK_ACCOUNT, &order)
            }
            (S::CheckingMembership(order), M::MembershipChecked { valid: false, .. }) => {
                void(order, Failure::MemberNotConfirmed)
            }
            (S::CheckingAccount(order), M::AccountChecked { valid: true, .. }) => {
                Step::to(S::Charging(order.clone())).send(CHARGE, &order)
            }
            (S::CheckingAccount(order), M::AccountChecked { valid: false, .. }) => {
                void(order, Failure::BankAccountNotConfirmed)
            }
            (S::Charging(order), M::Charged { answer, .. }) => charged(*answer, order, S::Charging),
            (S::AskingAboutCharge(order), M::Charged { answer, .. }) => {
                charged(*answer, order, S::AskingAboutCharge)
            }
            (S::AskingAboutCharge(order), M::ChargeInquired { answer, .. }) => match answer {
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
            ) => Step::end(S::RolledBack),
            (
                S::Asking { order, .. },
                M::RolledBack {
                    answer: RefundAnswer::Finished,
                    ..
                },
            ) => release(order),
            (
                S::RollingBack { order, sent },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(order, sent, Review::RefundRefused),
            (
                S::Asking { order, asked },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => hold_for_review(
                order,
                self.timing.rollback_attempts + asked,
                Review::RefundRefused,
            ),
            (state, M::LedgerAnswered { step, answer, .. })
                if waits_for_the_ledger(&state, *step) =>
            {
                match answer {
                    LedgerAnswer::Carried => self.carried(state, *step),
                    LedgerAnswer::Refused(error) => Step::end(S::LedgerRefused {
                        step: *step,
                        error: error.clone(),
                    }),
                }
            }
            (state, _) => Step::to(state),
        }
    }

    fn timeout(&self, state: TopUpState) -> TopUpStep {
        use TopUpState as S;
        match state {
            S::CheckingMembership(order) | S::CheckingAccount(order) => {
                void(order, Failure::DeadlinePassed)
            }
            S::Charging(order) => Step::to(S::AskingAboutCharge(order.clone()))
                .send(ASK_ABOUT_CHARGE, &order)
                .deadline(self.timing.rollback_retry_after),
            S::AskingAboutCharge(order) => give_up_charging(order),
            S::RollingBack { order, sent } if sent < self.timing.rollback_attempts => {
                self.roll_back(order, sent)
            }
            S::RollingBack { order, .. } => hold_to_ask(order),
            S::Asking { order, asked } if asked < self.timing.asks => self.ask(order, asked),
            S::Asking { order, asked } => hold_for_review(
                order,
                self.timing.rollback_attempts + asked,
                Review::RefundUnconfirmed,
            ),
            state => Step::to(state),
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
}

impl Calls {
    pub fn new(
        pool: PgPool,
        saga: TopUp,
        membership: MembershipService,
        banking: BankingService,
        ledger: Ledger,
    ) -> Self {
        Self {
            pool,
            saga,
            membership,
            banking,
            ledger,
        }
    }

    async fn call(&self, message: &Message) -> Result<TopUpMessage, BoxError> {
        if message.kind == LEDGER_STEP {
            let LedgerOrder { order, step } = message.payload()?;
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
            return Ok(TopUpMessage::LedgerAnswered {
                request_id: order.request_id,
                step,
                answer,
            });
        }
        let order: TopUpOrder = message.payload()?;
        let request_id = order.request_id.clone();
        Ok(match message.kind.as_str() {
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
            let reply = self.call(message).await.inspect_err(|failure| {
                warn!(step = message.kind, %failure, "A step of a top-up did not get its answer and is sent again");
            })?;
            let mut transaction = self.pool.begin().await?;
            let delivery = deliver(&mut transaction, &self.saga, message.id, &reply).await?;
            transaction.commit().await?;
            if delivery == Delivery::Ended {
                info!(
                    step = message.kind,
                    "An answer came after its top-up ended, so it changes nothing"
                );
            }
            Ok(())
        }
        .instrument(span)
        .await
    }
}
