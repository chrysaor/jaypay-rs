use jaypay_common::{
    metrics::Metrics,
    producer::Producer,
    trace_context::{carried, continued},
};
use outlast::outbox::{BoxError, Message, Transport};
use outlast::saga::{Delivery, Saga, Step, deliver};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, PgTransaction};
use std::{collections::HashMap, time::Duration};
use time::OffsetDateTime;
use tracing::{Instrument, error, info, info_span, warn};
use uuid::Uuid;

use crate::{
    adapter::{
        banking::{BankingService, ChargeAnswer, ChargeInquiry, RefundAnswer},
        flow::Flow,
        membership::MembershipService,
    },
    application::{
        Held, Members, TopUpAnswer, TopUpCommand, TopUpStep, Unrecorded, carry_top_up, need_review,
    },
    domain::{RechargeFailure, RefundAsked, RegisteredAccount, WalletChange},
};

pub const CHECK_MEMBERSHIP: &str = "check-membership";
pub const CHECK_ACCOUNT: &str = "check-registered-bank-account";
pub const CHARGE: &str = "request-firm-banking";
pub const ROLL_BACK: &str = "rollback-firm-banking";
pub const ASK_ABOUT_CHARGE: &str = "inquire-firm-banking";
pub const WALLET_RECHARGED: &str = "wallet-recharged";
pub const STEPS: [&str; 5] = [
    CHECK_MEMBERSHIP,
    CHECK_ACCOUNT,
    CHARGE,
    ASK_ABOUT_CHARGE,
    ROLL_BACK,
];
pub const TIMEOUT: &str = "durably-saga:recharge";
pub const TOPIC: &str = "jaypay.wallet.recharged";

#[derive(Clone, Copy, Debug)]
pub struct RechargeTiming {
    pub deadline: Duration,
    pub rollback_retry_after: Duration,
    pub rollback_attempts: u32,
    pub ask_after: Duration,
    pub asks: u32,
}

impl Default for RechargeTiming {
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
pub struct RechargeOrder {
    pub recharge_id: String,
    pub member: String,
    pub amount: i64,
    pub bank_name: String,
    pub bank_account: String,
    #[serde(default)]
    pub trace: HashMap<String, String>,
}

impl RechargeOrder {
    pub fn of(recharge: &WalletChange, account: &RegisteredAccount) -> Self {
        Self {
            recharge_id: recharge.request_id.clone(),
            member: recharge.membership_id.clone(),
            amount: recharge.amount,
            bank_name: account.bank_name.clone(),
            bank_account: account.bank_account_number.clone(),
            trace: carried(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RechargeState {
    CheckingMembership(RechargeOrder),
    CheckingAccount(RechargeOrder),
    Charging(RechargeOrder),
    AskingAboutCharge(RechargeOrder),
    RollingBack { order: RechargeOrder, sent: u32 },
    Asking { order: RechargeOrder, asked: u32 },
    Recharged,
    Failed,
    RolledBack,
    RollbackUnconfirmed,
    ReviewNeeded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RechargeMessage {
    Requested(RechargeOrder),
    MembershipChecked {
        recharge_id: String,
        valid: bool,
    },
    AccountChecked {
        recharge_id: String,
        valid: bool,
    },
    Charged {
        recharge_id: String,
        answer: ChargeAnswer,
    },
    ChargeInquired {
        recharge_id: String,
        answer: ChargeInquiry,
    },
    RolledBack {
        recharge_id: String,
        answer: RefundAnswer,
    },
}

impl RechargeMessage {
    fn recharge_id(&self) -> &str {
        match self {
            Self::Requested(order) => &order.recharge_id,
            Self::MembershipChecked { recharge_id, .. }
            | Self::AccountChecked { recharge_id, .. }
            | Self::Charged { recharge_id, .. }
            | Self::ChargeInquired { recharge_id, .. }
            | Self::RolledBack { recharge_id, .. } => recharge_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RechargeEffect {
    Fail {
        order: RechargeOrder,
        failure: RechargeFailure,
    },
    Credit {
        order: RechargeOrder,
    },
    HoldInSuspense {
        order: RechargeOrder,
    },
    HoldRefusedCharge {
        order: RechargeOrder,
    },
    ReleaseFromSuspense {
        order: RechargeOrder,
    },
    NeedReview {
        order: RechargeOrder,
        attempts: u32,
        error: RefundAsked,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WalletRecharged {
    pub recharging_request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub recharged_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

#[derive(Clone)]
pub struct Recharge {
    timing: RechargeTiming,
    flow: Flow,
    defects: sqlx::PgPool,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

type RechargeStep = Step<RechargeState, RechargeEffect>;

impl Recharge {
    pub fn new(timing: RechargeTiming, flow: Flow, defects: sqlx::PgPool) -> Self {
        Self {
            timing,
            flow,
            defects,
            #[cfg(feature = "failpoints")]
            failpoints: std::sync::Arc::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn with_failpoints(
        mut self,
        registry: std::sync::Arc<crate::failpoints::FailPointRegistry>,
    ) -> Self {
        self.failpoints = registry;
        self
    }

    pub async fn start(
        &self,
        transaction: &mut PgTransaction<'_>,
        order: RechargeOrder,
    ) -> Result<(), outlast::saga::Error> {
        let delivery = deliver(
            transaction,
            self,
            Uuid::new_v4(),
            &RechargeMessage::Requested(order),
        )
        .await?;
        if delivery != Delivery::Started {
            warn!(
                ?delivery,
                "A recharge that was only just claimed already had a saga"
            );
        }
        Ok(())
    }

    fn give_up_charging(&self, order: RechargeOrder) -> RechargeStep {
        let failed = RechargeEffect::Fail {
            order: order.clone(),
            failure: RechargeFailure::DeadlinePassed,
        };
        self.roll_back(order, 0).effect(failed)
    }

    fn roll_back(&self, order: RechargeOrder, sent: u32) -> RechargeStep {
        let retry_after = self.timing.rollback_retry_after * (1 << sent.min(16));
        Step::to(RechargeState::RollingBack {
            order: order.clone(),
            sent: sent + 1,
        })
        .send(ROLL_BACK, &order)
        .deadline(retry_after)
    }

    fn wait_to_ask(&self, order: RechargeOrder, asked: u32) -> RechargeStep {
        let doubled = if asked < self.timing.asks {
            asked.saturating_sub(1).min(16)
        } else {
            0
        };
        Step::to(RechargeState::Asking { order, asked })
            .deadline(self.timing.ask_after * (1 << doubled))
    }

    fn hold(&self, order: RechargeOrder) -> RechargeStep {
        let held = RechargeEffect::HoldInSuspense {
            order: order.clone(),
        };
        self.wait_to_ask(order, 0).effect(held)
    }

    fn ask(&self, order: RechargeOrder, asked: u32) -> RechargeStep {
        self.wait_to_ask(order.clone(), asked + 1)
            .send(ROLL_BACK, &order)
    }
}

fn credit(order: RechargeOrder) -> RechargeStep {
    Step::end(RechargeState::Recharged).effect(RechargeEffect::Credit { order })
}

fn hold_refused_charge(order: RechargeOrder) -> RechargeStep {
    Step::end(RechargeState::ReviewNeeded).effect(RechargeEffect::HoldRefusedCharge { order })
}

fn fail(order: &RechargeOrder, failure: RechargeFailure) -> RechargeStep {
    Step::end(RechargeState::Failed).effect(RechargeEffect::Fail {
        order: order.clone(),
        failure,
    })
}

fn review(order: &RechargeOrder, attempts: u32, error: RefundAsked) -> RechargeStep {
    Step::end(RechargeState::ReviewNeeded).effect(RechargeEffect::NeedReview {
        order: order.clone(),
        attempts,
        error,
    })
}

pub fn key_of_the_notices(membership_id: &str) -> String {
    format!("{WALLET_RECHARGED}:{membership_id}")
}

impl Saga for Recharge {
    const KIND: &'static str = "recharge";
    type State = RechargeState;
    type Message = RechargeMessage;
    type Effect = RechargeEffect;

    fn id(&self, message: &RechargeMessage) -> String {
        message.recharge_id().to_owned()
    }

    fn start(&self, message: &RechargeMessage) -> Option<RechargeStep> {
        let RechargeMessage::Requested(order) = message else {
            return None;
        };
        Some(
            Step::to(RechargeState::CheckingMembership(order.clone()))
                .send(CHECK_MEMBERSHIP, order)
                .deadline(self.timing.deadline),
        )
    }

    fn handle(&self, state: RechargeState, message: &RechargeMessage) -> RechargeStep {
        use RechargeMessage as M;
        use RechargeState as S;
        match (state, message) {
            (S::CheckingMembership(order), M::MembershipChecked { valid: true, .. }) => {
                Step::to(S::CheckingAccount(order.clone())).send(CHECK_ACCOUNT, &order)
            }
            (S::CheckingMembership(order), M::MembershipChecked { valid: false, .. }) => {
                fail(&order, RechargeFailure::MemberNotConfirmed)
            }
            (S::CheckingAccount(order), M::AccountChecked { valid: true, .. }) => {
                Step::to(S::Charging(order.clone())).send(CHARGE, &order)
            }
            (S::CheckingAccount(order), M::AccountChecked { valid: false, .. }) => {
                fail(&order, RechargeFailure::BankAccountNotConfirmed)
            }
            (S::Charging(order), M::Charged { answer, .. }) => match answer {
                ChargeAnswer::Succeeded => credit(order),
                ChargeAnswer::Refused => fail(&order, RechargeFailure::ChargeRefused),
                ChargeAnswer::Unconfirmed => Step::to(S::Charging(order)),
                ChargeAnswer::RefusedButMoved => hold_refused_charge(order),
            },
            (S::AskingAboutCharge(order), M::Charged { answer, .. }) => match answer {
                ChargeAnswer::Succeeded => credit(order),
                ChargeAnswer::Refused => fail(&order, RechargeFailure::ChargeRefused),
                ChargeAnswer::Unconfirmed => Step::to(S::AskingAboutCharge(order)),
                ChargeAnswer::RefusedButMoved => hold_refused_charge(order),
            },
            (S::AskingAboutCharge(order), M::ChargeInquired { answer, .. }) => match answer {
                ChargeInquiry::Applied => credit(order),
                ChargeInquiry::RefusedButMoved => hold_refused_charge(order),
                ChargeInquiry::NotSettled => self.give_up_charging(order),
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
            ) => Step::end(S::RolledBack).effect(RechargeEffect::ReleaseFromSuspense { order }),
            (
                S::RollingBack { order, sent },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => review(&order, sent, RefundAsked::Refused),
            (
                S::Asking { order, asked },
                M::RolledBack {
                    answer: RefundAnswer::Refused,
                    ..
                },
            ) => review(
                &order,
                self.timing.rollback_attempts + asked,
                RefundAsked::Refused,
            ),
            (state, _) => Step::to(state),
        }
    }

    fn timeout(&self, state: RechargeState) -> RechargeStep {
        use RechargeState as S;
        match state {
            S::CheckingMembership(order) | S::CheckingAccount(order) => {
                fail(&order, RechargeFailure::DeadlinePassed)
            }
            S::Charging(order) => Step::to(S::AskingAboutCharge(order.clone()))
                .send(ASK_ABOUT_CHARGE, &order)
                .deadline(self.timing.rollback_retry_after),
            S::AskingAboutCharge(order) => self.give_up_charging(order),
            S::RollingBack { order, sent } if sent < self.timing.rollback_attempts => {
                self.roll_back(order, sent)
            }
            S::RollingBack { order, .. } => self.hold(order),
            S::Asking { order, asked } if asked < self.timing.asks => self.ask(order, asked),
            S::Asking { order, asked } => review(
                &order,
                self.timing.rollback_attempts + asked,
                RefundAsked::Unconfirmed,
            ),
            state => Step::to(state),
        }
    }

    async fn perform(
        &self,
        connection: &mut PgConnection,
        effect: RechargeEffect,
    ) -> Result<(), BoxError> {
        let met_at = effect.met_at();
        match self.carry_out(connection, effect).await {
            Ok(()) => Ok(()),
            Err(Unrecorded::NotPosted(defect)) => {
                crate::adapter::defects::note(&self.defects, &defect, met_at).await;
                Err(store(Unrecorded::NotPosted(defect)))
            }
            Err(unrecorded) => Err(store(unrecorded)),
        }
    }

    #[cfg(feature = "failpoints")]
    fn failpoints(&self) -> std::sync::Arc<crate::failpoints::FailPointRegistry> {
        self.failpoints.clone()
    }
}

impl Recharge {
    async fn carry_out(
        &self,
        connection: &mut PgConnection,
        effect: RechargeEffect,
    ) -> Result<(), Unrecorded> {
        match effect {
            RechargeEffect::Fail { order, failure } => {
                let recharge_id = &order.recharge_id;
                match carry_top_up(connection, &ledger(TopUpStep::Void, &order)).await? {
                    TopUpAnswer::Now(change) => {
                        info!(recharge_id, reason = failure.reason(), "A recharge failed");
                        self.flow.recharge_failed(&change, failure);
                    }
                    TopUpAnswer::Before(_) => {}
                    other => error!(
                        recharge_id,
                        ?other,
                        "The ledger did not void a recharge that failed, so a person has to look at it"
                    ),
                }
            }
            RechargeEffect::Credit { order } => {
                let recharge_id = &order.recharge_id;
                match carry_top_up(connection, &ledger(TopUpStep::Credit, &order)).await? {
                    TopUpAnswer::Now(change) => {
                        info!(recharge_id, "A recharge credited the wallet");
                        self.flow.wallet_increased(&change);
                    }
                    TopUpAnswer::Before(_) => {
                        info!(recharge_id, "The ledger had credited the recharge before");
                    }
                    other => error!(
                        recharge_id,
                        ?other,
                        "The bank confirmed a recharge that the ledger did not credit, so the wallet stays as it is"
                    ),
                }
            }
            RechargeEffect::HoldInSuspense { order } => {
                let held = carry_top_up(
                    connection,
                    &ledger(TopUpStep::Hold(Held::RefundUnconfirmed), &order),
                )
                .await?;
                if let TopUpAnswer::Now(_) = held {
                    error!(
                        recharge_id = order.recharge_id,
                        "The bank did not confirm the refund of a failed recharge, so its amount is held in suspense and the bank is asked again"
                    );
                }
                not_carried(&order, &held, "hold in suspense");
            }
            RechargeEffect::HoldRefusedCharge { order } => {
                let recharge_id = &order.recharge_id;
                let held = need_review(
                    connection,
                    &ledger(TopUpStep::Hold(Held::RefusedCharge), &order),
                    0,
                    crate::domain::CHARGE_REFUSED_BUT_MOVED,
                )
                .await?;
                if let TopUpAnswer::Now(_) = held {
                    error!(
                        recharge_id,
                        "The bank refused the charge of a recharge although the money moved, so its amount is held in suspense and a person has to settle it"
                    );
                }
                not_carried(&order, &held, "hold the refused charge");
            }
            RechargeEffect::ReleaseFromSuspense { order } => {
                let released = carry_top_up(
                    connection,
                    &ledger(TopUpStep::Release(Held::RefundUnconfirmed), &order),
                )
                .await?;
                if let TopUpAnswer::Now(_) = released {
                    info!(
                        recharge_id = order.recharge_id,
                        "The bank confirmed the refund of a failed recharge late, so its amount left the suspense account"
                    );
                }
                not_carried(&order, &released, "release from suspense");
            }
            RechargeEffect::NeedReview {
                order,
                attempts,
                error: asked,
            } => {
                let held = need_review(
                    connection,
                    &ledger(TopUpStep::Hold(Held::RefundUnconfirmed), &order),
                    attempts,
                    asked.error(),
                )
                .await?;
                if matches!(held, TopUpAnswer::Now(_) | TopUpAnswer::Before(_)) {
                    error!(
                        recharge_id = order.recharge_id,
                        "Nobody knows whether the charge of a failed recharge was refunded, so a person has to settle it"
                    );
                }
                not_carried(&order, &held, "hold for review");
            }
        }
        Ok(())
    }
}

fn ledger(step: TopUpStep, order: &RechargeOrder) -> TopUpCommand {
    TopUpCommand::new(step, &order.recharge_id, &order.member, order.amount)
}

fn not_carried(order: &RechargeOrder, answer: &TopUpAnswer, step: &str) {
    if !matches!(answer, TopUpAnswer::Now(_) | TopUpAnswer::Before(_)) {
        error!(
            recharge_id = order.recharge_id,
            step,
            ?answer,
            "The ledger did not carry a step of a recharge, so a person has to look at it"
        );
    }
}

impl RechargeEffect {
    fn met_at(&self) -> &'static str {
        match self {
            Self::Fail { .. } => "recharge saga: Fail",
            Self::Credit { .. } => "recharge saga: Credit",
            Self::HoldInSuspense { .. } => "recharge saga: HoldInSuspense",
            Self::HoldRefusedCharge { .. } => "recharge saga: HoldRefusedCharge",
            Self::ReleaseFromSuspense { .. } => "recharge saga: ReleaseFromSuspense",
            Self::NeedReview { .. } => "recharge saga: NeedReview",
        }
    }
}

fn store(unrecorded: impl Into<Unrecorded>) -> BoxError {
    use crate::domain::ENTRY_NOT_POSTABLE;

    match unrecorded.into() {
        Unrecorded::Store => "The money store failed".into(),
        Unrecorded::NotPosted(defect) => format!(
            "{ENTRY_NOT_POSTABLE}: the entry {} cannot be posted, {}",
            defect.entry_key,
            defect.reason.name()
        )
        .into(),
    }
}

pub struct Calls {
    pool: PgPool,
    saga: Recharge,
    membership: MembershipService,
    banking: BankingService,
    flow: Flow,
}

impl Calls {
    pub fn new(
        pool: PgPool,
        saga: Recharge,
        membership: MembershipService,
        banking: BankingService,
    ) -> Self {
        let flow = saga.flow.clone();
        Self {
            pool,
            saga,
            membership,
            banking,
            flow,
        }
    }

    async fn call(&self, kind: &str, order: &RechargeOrder) -> Result<RechargeMessage, BoxError> {
        let recharge_id = order.recharge_id.clone();
        Ok(match kind {
            CHECK_MEMBERSHIP => {
                let valid = self
                    .membership
                    .is_valid(&order.member)
                    .await
                    .map_err(|_| "membership-service did not answer the member check")?;
                self.flow.membership_checked(order, valid);
                RechargeMessage::MembershipChecked { recharge_id, valid }
            }
            CHECK_ACCOUNT => {
                let valid = self
                    .banking
                    .check_account(&order.bank_name, &order.bank_account)
                    .await?;
                self.flow.account_checked(order, valid);
                RechargeMessage::AccountChecked { recharge_id, valid }
            }
            CHARGE => {
                let answer = self
                    .banking
                    .charge(
                        &order.recharge_id,
                        &order.bank_name,
                        &order.bank_account,
                        order.amount,
                    )
                    .await?;
                self.flow.charged(order, answer);
                RechargeMessage::Charged {
                    recharge_id,
                    answer,
                }
            }
            ASK_ABOUT_CHARGE => {
                let answer = self.banking.inquire_charge(&order.recharge_id).await?;
                RechargeMessage::ChargeInquired {
                    recharge_id,
                    answer,
                }
            }
            ROLL_BACK => {
                let answer = self.banking.roll_back(&order.recharge_id).await?;
                self.flow.rolled_back(order, answer);
                RechargeMessage::RolledBack {
                    recharge_id,
                    answer,
                }
            }
            other => return Err(format!("{other} is no step of a recharge").into()),
        })
    }
}

impl Transport for Calls {
    fn kinds(&self) -> Vec<String> {
        STEPS.map(str::to_owned).to_vec()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        let order: RechargeOrder = message.payload()?;
        let span = continued(
            info_span!(
                "recharge step",
                otel.name = %format_args!("recharge {}", message.kind),
                recharge_id = %order.recharge_id,
                attempt = message.attempt,
            ),
            &order.trace,
        );
        async {
            failpoint!(self.saga, RECHARGE_BEFORE_CALL);
            let reply = self.call(&message.kind, &order).await?;
            failpoint!(self.saga, RECHARGE_AFTER_CALL);
            let mut transaction = self.pool.begin().await?;
            let delivery = deliver(&mut transaction, &self.saga, message.id, &reply).await?;
            failpoint!(self.saga, RECHARGE_BEFORE_COMMIT);
            transaction.commit().await?;
            failpoint!(self.saga, RECHARGE_AFTER_COMMIT);
            if delivery == Delivery::Ended {
                info!(
                    recharge_id = order.recharge_id,
                    step = message.kind,
                    "An answer came after its recharge ended, so it changes nothing"
                );
            }
            Ok(())
        }
        .instrument(span)
        .await
    }
}

pub struct WalletRecharges {
    producer: Producer,
}

impl WalletRecharges {
    pub fn new(bootstrap_servers: &str, metrics: &Metrics) -> Self {
        Self {
            producer: Producer::new(bootstrap_servers, TOPIC, metrics),
        }
    }
}

impl Transport for WalletRecharges {
    fn kinds(&self) -> Vec<String> {
        vec![WALLET_RECHARGED.to_owned()]
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        let recharged: WalletRecharged = message.payload()?;
        let mut value = serde_json::to_value(&recharged)?;
        if let Value::Object(fields) = &mut value {
            fields.insert(
                "messageId".to_owned(),
                Value::String(
                    recharged
                        .message_id
                        .clone()
                        .unwrap_or_else(|| message.id.to_string()),
                ),
            );
        }
        self.producer
            .send(
                recharged.membership_id.as_bytes(),
                serde_json::to_vec(&value)?,
                OffsetDateTime::now_utc(),
                &carried(),
            )
            .await?;
        Ok(())
    }
}
