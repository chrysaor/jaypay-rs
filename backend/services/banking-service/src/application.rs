use std::time::Duration;

use tokio::time::{Instant, sleep, timeout};
use tracing::{error, info, warn};

use crate::domain::{
    BankTransfer, ChargeStatus, CompanyAccount, ExternalBankingInfo, RecordedTransfer,
    RegisteredBankAccount, Registration, RollbackOutcome, TransferStatus, Voiding,
    charge_request_id, refund_request_id,
};

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub enum RegisterFailed {
    MembershipNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for RegisterFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for RegisterFailed {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TransferFailed {
    RequestIdReused,
    StoreFailed,
}

impl From<StoreFailed> for TransferFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BankAnswer {
    Accepted,
    Refused,
    NoAnswer,
}

pub trait Bank: Send + Sync {
    fn account_info(
        &self,
        bank_name: Option<String>,
        bank_account_number: Option<String>,
    ) -> ExternalBankingInfo;

    fn send(&self, transfer: &BankTransfer) -> impl Future<Output = BankAnswer> + Send;
}

pub trait Members: Send + Sync {
    fn is_valid(
        &self,
        membership_id: Option<&str>,
    ) -> impl Future<Output = Result<bool, MembershipNotConfirmed>> + Send;
}

pub trait Accounts: Send + Sync {
    fn add(
        &self,
        registration: &Registration,
    ) -> impl Future<Output = Result<RegisteredBankAccount, StoreFailed>> + Send;

    fn latest_of(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<Option<RegisteredBankAccount>, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub until: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    Ours(Lease),
    Theirs,
    Settled(TransferStatus),
}

pub trait Transfers: Send + Sync {
    fn record(
        &self,
        transfer: &BankTransfer,
        status: TransferStatus,
    ) -> impl Future<Output = Result<RecordedTransfer, StoreFailed>> + Send;

    fn take(
        &self,
        request_id: &str,
        lease: Duration,
    ) -> impl Future<Output = Result<Taken, StoreFailed>> + Send;

    fn cancel_unasked(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<TransferStatus, StoreFailed>> + Send;

    fn settle(
        &self,
        request_id: &str,
        status: TransferStatus,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn release(
        &self,
        request_id: &str,
        lease: &Lease,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendTiming {
    pub lease: Duration,
    pub bank_answer: Duration,
    pub another_sender: Duration,
    pub look_again: Duration,
}

impl Default for SendTiming {
    fn default() -> Self {
        Self {
            lease: Duration::from_secs(30),
            bank_answer: Duration::from_secs(10),
            another_sender: Duration::from_secs(5),
            look_again: Duration::from_millis(50),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recharge {
    pub recharge_request_id: String,
    pub from_bank_name: String,
    pub from_bank_account_number: String,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Charge {
    pub transfer: BankTransfer,
    pub status: ChargeStatus,
}

pub struct BankingService<S, B, M> {
    store: S,
    bank: B,
    members: M,
    company: CompanyAccount,
    timing: SendTiming,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<S: Accounts + Transfers, B: Bank, M: Members> BankingService<S, B, M> {
    pub fn new(store: S, bank: B, members: M, company: CompanyAccount) -> Self {
        Self {
            store,
            bank,
            members,
            company,
            timing: SendTiming::default(),
            #[cfg(feature = "failpoints")]
            failpoints: std::sync::Arc::default(),
        }
    }

    pub fn with_timing(mut self, timing: SendTiming) -> Self {
        self.timing = timing;
        self
    }

    #[cfg(feature = "failpoints")]
    pub fn with_failpoints(
        mut self,
        registry: std::sync::Arc<crate::failpoints::FailPointRegistry>,
    ) -> Self {
        self.failpoints = registry;
        self
    }

    pub fn company(&self) -> &CompanyAccount {
        &self.company
    }

    pub fn banking_info(
        &self,
        bank_name: Option<String>,
        bank_account_number: Option<String>,
    ) -> ExternalBankingInfo {
        self.bank.account_info(bank_name, bank_account_number)
    }

    pub async fn register(
        &self,
        registration: &Registration,
    ) -> Result<Option<RegisteredBankAccount>, RegisterFailed> {
        if !self
            .members
            .is_valid(registration.membership_id.as_deref())
            .await?
        {
            return Ok(None);
        }
        let account = self.bank.account_info(
            registration.bank_name.clone(),
            registration.bank_account_number.clone(),
        );
        if !account.valid {
            return Ok(None);
        }
        Ok(Some(self.store.add(registration).await?))
    }

    pub async fn register_unchecked(
        &self,
        registration: &Registration,
    ) -> Result<RegisteredBankAccount, StoreFailed> {
        self.store.add(registration).await.inspect_err(|_| {
            error!(
                membership_id = registration.membership_id.as_deref(),
                "The bank account of a member was not registered"
            )
        })
    }

    pub async fn account_of(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredBankAccount>, StoreFailed> {
        self.store.latest_of(membership_id).await
    }

    pub async fn transfer(
        &self,
        transfer: &BankTransfer,
    ) -> Result<RecordedTransfer, TransferFailed> {
        let recorded = self.store.record(transfer, TransferStatus::Pending).await?;
        if recorded.status == TransferStatus::Cancelled {
            return Ok(RecordedTransfer {
                transfer: transfer.clone(),
                status: TransferStatus::Cancelled,
            });
        }
        if recorded.transfer != *transfer && !self.company.sends_again(&recorded.transfer, transfer)
        {
            return Err(TransferFailed::RequestIdReused);
        }
        Ok(self.sent(recorded).await?)
    }

    pub async fn void(&self, request_id: &str) -> Result<Voiding, StoreFailed> {
        let recorded = self
            .store
            .record(
                &BankTransfer::cancelled(request_id),
                TransferStatus::Cancelled,
            )
            .await?;
        let status = if recorded.is_final() {
            recorded.status
        } else {
            self.store.cancel_unasked(request_id).await?
        };
        let voiding = Voiding::of(status);
        info!(
            request_id,
            outcome = voiding.name(),
            "A transfer was asked to be void"
        );
        Ok(voiding)
    }

    pub async fn reverse(
        &self,
        request_id: &str,
        reversal_request_id: &str,
    ) -> Result<TransferStatus, StoreFailed> {
        let recorded = self
            .store
            .record(
                &BankTransfer::cancelled(request_id),
                TransferStatus::Cancelled,
            )
            .await?;
        let original = self.sent(recorded).await?;
        if !original.is_final() {
            return Ok(TransferStatus::Pending);
        }
        if original.status != TransferStatus::Succeeded {
            return Ok(TransferStatus::Cancelled);
        }
        let reversal = original.transfer.reversed(reversal_request_id);
        let recorded = self
            .store
            .record(&reversal, TransferStatus::Pending)
            .await?;
        Ok(self.sent(recorded).await?.status)
    }

    pub async fn charge(&self, recharge: &Recharge) -> Result<Charge, TransferFailed> {
        let transfer = self.company.receive(
            &charge_request_id(&recharge.recharge_request_id),
            Some(recharge.from_bank_name.clone()),
            Some(recharge.from_bank_account_number.clone()),
            recharge.amount,
        );
        let recorded = self.transfer(&transfer).await?;
        Ok(Charge {
            transfer,
            status: ChargeStatus::of(recorded.status),
        })
    }

    pub async fn roll_back(
        &self,
        recharge_request_id: &str,
    ) -> Result<RollbackOutcome, StoreFailed> {
        let refund = self
            .reverse(
                &charge_request_id(recharge_request_id),
                &refund_request_id(recharge_request_id),
            )
            .await?;
        if refund == TransferStatus::Failed {
            error!(
                recharge_request_id,
                "The bank refused the refund of a recharge, so the charge is not returned"
            );
        } else {
            info!(
                recharge_request_id,
                status = refund.name(),
                "rolled back a recharge"
            );
        }
        Ok(RollbackOutcome::of(refund))
    }

    async fn sent(&self, recorded: RecordedTransfer) -> Result<RecordedTransfer, StoreFailed> {
        if recorded.is_final() {
            return Ok(recorded);
        }
        let request_id = &recorded.transfer.request_id;
        let gives_up_at = Instant::now() + self.timing.another_sender;
        let status = loop {
            match self.store.take(request_id, self.timing.lease).await? {
                Taken::Ours(lease) => break self.send(&recorded.transfer, &lease).await?,
                Taken::Settled(status) => break status,
                Taken::Theirs if Instant::now() >= gives_up_at => break TransferStatus::Pending,
                Taken::Theirs => sleep(self.timing.look_again).await,
            }
        };
        Ok(RecordedTransfer {
            transfer: recorded.transfer,
            status,
        })
    }

    async fn send(
        &self,
        transfer: &BankTransfer,
        lease: &Lease,
    ) -> Result<TransferStatus, StoreFailed> {
        failpoint!(self, TRANSFER_BEFORE_BANK);
        let answer = timeout(self.timing.bank_answer, self.bank.send(transfer))
            .await
            .unwrap_or(BankAnswer::NoAnswer);
        failpoint!(self, TRANSFER_AFTER_BANK);
        let status = match answer {
            BankAnswer::NoAnswer => {
                warn!(
                    request_id = transfer.request_id,
                    "the bank did not answer a transfer"
                );
                self.store.release(&transfer.request_id, lease).await?;
                return Ok(TransferStatus::Pending);
            }
            BankAnswer::Accepted => TransferStatus::Succeeded,
            BankAnswer::Refused => TransferStatus::Failed,
        };
        self.store.settle(&transfer.request_id, status).await?;
        failpoint!(self, TRANSFER_AFTER_SETTLE);
        Ok(status)
    }
}
