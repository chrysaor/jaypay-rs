use std::time::Duration;

use durably_saga::{BoxError, Delivery, Error, Saga, Step, deliver};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgTransaction};
use uuid::Uuid;

pub const SCHEMA: &str = "\
CREATE TABLE wallet (member text PRIMARY KEY, balance bigint NOT NULL);
CREATE TABLE wallet_change (
    request_id text PRIMARY KEY,
    member text NOT NULL,
    amount bigint NOT NULL,
    status text NOT NULL,
    reason text
);";

pub const CHECK_MEMBERSHIP: &str = "check-membership";
pub const CHECK_REGISTERED_BANK_ACCOUNT: &str = "check-registered-bank-account";
pub const REQUEST_FIRM_BANKING: &str = "request-firm-banking";
pub const ROLLBACK_FIRM_BANKING: &str = "rollback-firm-banking";
pub const WALLET_RECHARGED: &str = "wallet-recharged";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RechargeRequest {
    pub recharge_id: String,
    pub member: String,
    pub amount: i64,
    pub bank_name: String,
    pub bank_account: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CheckMembership {
    pub recharge_id: String,
    pub member: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CheckRegisteredBankAccount {
    pub recharge_id: String,
    pub member: String,
    pub bank_name: String,
    pub bank_account: String,
    pub amount: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RequestFirmBanking {
    pub recharge_id: String,
    pub firm_banking_id: String,
    pub member: String,
    pub bank_name: String,
    pub bank_account: String,
    pub amount: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RollbackFirmBanking {
    pub recharge_id: String,
    pub attempt: u32,
    pub member: String,
    pub bank_name: String,
    pub bank_account: String,
    pub amount: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WalletRecharged {
    pub recharge_id: String,
    pub member: String,
    pub amount: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmBankingStatus {
    Succeeded,
    Refused,
    Unconfirmed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RechargeMessage {
    Requested(RechargeRequest),
    MembershipChecked {
        recharge_id: String,
        valid: bool,
    },
    AccountChecked {
        recharge_id: String,
        checked: bool,
        firm_banking_id: String,
    },
    ChargeFinished {
        recharge_id: String,
        status: FirmBankingStatus,
    },
    RollbackFinished {
        recharge_id: String,
    },
    RollbackUnconfirmed {
        recharge_id: String,
    },
    RollbackRefused {
        recharge_id: String,
    },
}

impl RechargeMessage {
    pub fn recharge_id(&self) -> &str {
        match self {
            RechargeMessage::Requested(request) => &request.recharge_id,
            RechargeMessage::MembershipChecked { recharge_id, .. }
            | RechargeMessage::AccountChecked { recharge_id, .. }
            | RechargeMessage::ChargeFinished { recharge_id, .. }
            | RechargeMessage::RollbackFinished { recharge_id }
            | RechargeMessage::RollbackUnconfirmed { recharge_id }
            | RechargeMessage::RollbackRefused { recharge_id } => recharge_id,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RechargeFailure {
    MemberNotConfirmed,
    BankAccountNotConfirmed,
    ChargeRefused,
    DeadlinePassed,
}

impl RechargeFailure {
    pub fn reason(self) -> &'static str {
        match self {
            RechargeFailure::MemberNotConfirmed => "membership-service did not confirm the member",
            RechargeFailure::BankAccountNotConfirmed => "The bank account did not pass the check",
            RechargeFailure::ChargeRefused => "The bank refused the charge",
            RechargeFailure::DeadlinePassed => "The recharge did not finish before its deadline",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RechargeState {
    CheckingMembership(RechargeRequest),
    CheckingAccount(RechargeRequest),
    Charging(RechargeRequest),
    RollingBack { request: RechargeRequest, sent: u32 },
    Recharged,
    Failed(RechargeFailure),
    RolledBack,
    RollbackUnconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalletEffect {
    Fail {
        recharge_id: String,
        failure: RechargeFailure,
    },
    Credit {
        recharge_id: String,
        member: String,
        amount: i64,
    },
    LeaveRollbackUnconfirmed {
        recharge_id: String,
    },
}

#[derive(Debug, Clone)]
pub struct Recharge {
    pub deadline: Duration,
    pub rollback_retry_after: Duration,
    pub rollback_attempts: u32,
}

impl Default for Recharge {
    fn default() -> Self {
        Recharge {
            deadline: Duration::from_secs(60),
            rollback_retry_after: Duration::from_secs(30),
            rollback_attempts: 5,
        }
    }
}

type RechargeStep = Step<RechargeState, WalletEffect>;

impl Recharge {
    fn roll_back(&self, request: RechargeRequest, sent: u32) -> RechargeStep {
        let command = RollbackFirmBanking {
            recharge_id: request.recharge_id.clone(),
            attempt: sent + 1,
            member: request.member.clone(),
            bank_name: request.bank_name.clone(),
            bank_account: request.bank_account.clone(),
            amount: request.amount,
        };
        let retry_after = self.rollback_retry_after * (1 << sent.min(16));
        Step::to(RechargeState::RollingBack {
            request,
            sent: sent + 1,
        })
        .send(ROLLBACK_FIRM_BANKING, &command)
        .deadline(retry_after)
    }
}

fn fail(request: &RechargeRequest, failure: RechargeFailure) -> RechargeStep {
    Step::end(RechargeState::Failed(failure)).effect(WalletEffect::Fail {
        recharge_id: request.recharge_id.clone(),
        failure,
    })
}

fn leave_rollback_unconfirmed(request: &RechargeRequest) -> RechargeStep {
    Step::end(RechargeState::RollbackUnconfirmed).effect(WalletEffect::LeaveRollbackUnconfirmed {
        recharge_id: request.recharge_id.clone(),
    })
}

fn check_account(request: RechargeRequest) -> RechargeStep {
    let command = CheckRegisteredBankAccount {
        recharge_id: request.recharge_id.clone(),
        member: request.member.clone(),
        bank_name: request.bank_name.clone(),
        bank_account: request.bank_account.clone(),
        amount: request.amount,
    };
    Step::to(RechargeState::CheckingAccount(request)).send(CHECK_REGISTERED_BANK_ACCOUNT, &command)
}

fn charge(request: RechargeRequest, firm_banking_id: &str) -> RechargeStep {
    let command = RequestFirmBanking {
        recharge_id: request.recharge_id.clone(),
        firm_banking_id: firm_banking_id.to_owned(),
        member: request.member.clone(),
        bank_name: request.bank_name.clone(),
        bank_account: request.bank_account.clone(),
        amount: request.amount,
    };
    Step::to(RechargeState::Charging(request)).send(REQUEST_FIRM_BANKING, &command)
}

fn credit(request: &RechargeRequest) -> RechargeStep {
    let recharged = WalletRecharged {
        recharge_id: request.recharge_id.clone(),
        member: request.member.clone(),
        amount: request.amount,
    };
    Step::end(RechargeState::Recharged)
        .effect(WalletEffect::Credit {
            recharge_id: request.recharge_id.clone(),
            member: request.member.clone(),
            amount: request.amount,
        })
        .send(WALLET_RECHARGED, &recharged)
}

impl Saga for Recharge {
    const KIND: &'static str = "recharge";
    type State = RechargeState;
    type Message = RechargeMessage;
    type Effect = WalletEffect;

    fn id(&self, message: &RechargeMessage) -> String {
        message.recharge_id().to_owned()
    }

    fn start(&self, message: &RechargeMessage) -> Option<RechargeStep> {
        let RechargeMessage::Requested(request) = message else {
            return None;
        };
        let command = CheckMembership {
            recharge_id: request.recharge_id.clone(),
            member: request.member.clone(),
        };
        Some(
            Step::to(RechargeState::CheckingMembership(request.clone()))
                .send(CHECK_MEMBERSHIP, &command)
                .deadline(self.deadline),
        )
    }

    fn handle(&self, state: RechargeState, message: &RechargeMessage) -> RechargeStep {
        use RechargeMessage as M;
        use RechargeState as S;
        match (state, message) {
            (S::CheckingMembership(request), M::MembershipChecked { valid: true, .. }) => {
                check_account(request)
            }
            (S::CheckingMembership(request), M::MembershipChecked { valid: false, .. }) => {
                fail(&request, RechargeFailure::MemberNotConfirmed)
            }
            (
                S::CheckingAccount(request),
                M::AccountChecked {
                    checked: true,
                    firm_banking_id,
                    ..
                },
            ) => charge(request, firm_banking_id),
            (S::CheckingAccount(request), M::AccountChecked { checked: false, .. }) => {
                fail(&request, RechargeFailure::BankAccountNotConfirmed)
            }
            (S::Charging(request), M::ChargeFinished { status, .. }) => match status {
                FirmBankingStatus::Succeeded => credit(&request),
                FirmBankingStatus::Refused => fail(&request, RechargeFailure::ChargeRefused),
                FirmBankingStatus::Unconfirmed => Step::to(S::Charging(request)),
            },
            (S::RollingBack { .. }, M::RollbackFinished { .. }) => Step::end(S::RolledBack),
            (S::RollingBack { request, .. }, M::RollbackRefused { .. }) => {
                leave_rollback_unconfirmed(&request)
            }
            (state, _) => Step::to(state),
        }
    }

    fn timeout(&self, state: RechargeState) -> RechargeStep {
        use RechargeState as S;
        match state {
            S::CheckingMembership(request) | S::CheckingAccount(request) => {
                fail(&request, RechargeFailure::DeadlinePassed)
            }
            S::Charging(request) => {
                let failed = WalletEffect::Fail {
                    recharge_id: request.recharge_id.clone(),
                    failure: RechargeFailure::DeadlinePassed,
                };
                self.roll_back(request, 0).effect(failed)
            }
            S::RollingBack { request, sent } if sent < self.rollback_attempts => {
                self.roll_back(request, sent)
            }
            S::RollingBack { request, .. } => leave_rollback_unconfirmed(&request),
            state => Step::to(state),
        }
    }

    async fn perform(&self, conn: &mut PgConnection, effect: WalletEffect) -> Result<(), BoxError> {
        match effect {
            WalletEffect::Fail {
                recharge_id,
                failure,
            } => {
                sqlx::query(
                    "UPDATE wallet_change SET status = 'failed', reason = $2 \
                     WHERE request_id = $1 AND status = 'pending'",
                )
                .bind(recharge_id)
                .bind(failure.reason())
                .execute(conn)
                .await?;
            }
            WalletEffect::Credit {
                recharge_id,
                member,
                amount,
            } => {
                sqlx::query(
                    "UPDATE wallet_change SET status = 'succeeded' \
                     WHERE request_id = $1 AND status = 'pending'",
                )
                .bind(recharge_id)
                .execute(&mut *conn)
                .await?;
                sqlx::query(
                    "INSERT INTO wallet (member, balance) VALUES ($1, $2) \
                     ON CONFLICT (member) DO UPDATE SET balance = wallet.balance + excluded.balance",
                )
                .bind(member)
                .bind(amount)
                .execute(conn)
                .await?;
            }
            WalletEffect::LeaveRollbackUnconfirmed { recharge_id } => {
                sqlx::query(
                    "UPDATE wallet_change SET status = 'rollback_unconfirmed' WHERE request_id = $1",
                )
                .bind(recharge_id)
                .execute(conn)
                .await?;
            }
        }
        Ok(())
    }
}

pub async fn request_recharge(
    tx: &mut PgTransaction<'_>,
    saga: &Recharge,
    request: &RechargeRequest,
) -> Result<(Delivery, String), Error> {
    sqlx::query(
        "INSERT INTO wallet_change (request_id, member, amount, status) \
         VALUES ($1, $2, $3, 'pending') ON CONFLICT (request_id) DO NOTHING",
    )
    .bind(&request.recharge_id)
    .bind(&request.member)
    .bind(request.amount)
    .execute(&mut **tx)
    .await?;
    let delivery = deliver(
        &mut *tx,
        saga,
        Uuid::new_v4(),
        &RechargeMessage::Requested(request.clone()),
    )
    .await?;
    let status = sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
        .bind(&request.recharge_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok((delivery, status))
}
