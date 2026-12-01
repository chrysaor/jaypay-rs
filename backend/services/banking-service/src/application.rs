use tracing::{error, info, warn};

use crate::domain::{
    BankTransfer, ChargeStatus, CompanyAccount, ExternalBankingInfo, RecordedTransfer,
    RegisteredBankAccount, Registration, RollbackOutcome, TransferStatus, charge_request_id,
    refund_request_id,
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

pub trait Transfers: Send + Sync {
    type Work: TransferWork;

    fn begin(&self) -> impl Future<Output = Result<Self::Work, StoreFailed>> + Send;
}

pub trait TransferWork: Send {
    fn claim(
        &mut self,
        transfer: &BankTransfer,
        status: TransferStatus,
    ) -> impl Future<Output = Result<RecordedTransfer, StoreFailed>> + Send;

    fn settle(
        &mut self,
        request_id: &str,
        status: TransferStatus,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), StoreFailed>> + Send;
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
}

impl<S: Accounts + Transfers, B: Bank, M: Members> BankingService<S, B, M> {
    pub fn new(store: S, bank: B, members: M, company: CompanyAccount) -> Self {
        Self {
            store,
            bank,
            members,
            company,
        }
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
        let mut work = self.store.begin().await?;
        let recorded = work.claim(transfer, TransferStatus::Pending).await?;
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
        let sent = self.send(&mut work, recorded).await?;
        work.commit().await?;
        Ok(sent)
    }

    pub async fn reverse(
        &self,
        request_id: &str,
        reversal_request_id: &str,
    ) -> Result<TransferStatus, StoreFailed> {
        let mut work = self.store.begin().await?;
        let claimed = work
            .claim(
                &BankTransfer::cancelled(request_id),
                TransferStatus::Cancelled,
            )
            .await?;
        let original = self.send(&mut work, claimed).await?;
        let status = if !original.is_final() {
            TransferStatus::Pending
        } else if original.status != TransferStatus::Succeeded {
            TransferStatus::Cancelled
        } else {
            let reversal = original.transfer.reversed(reversal_request_id);
            let claimed = work.claim(&reversal, TransferStatus::Pending).await?;
            self.send(&mut work, claimed).await?.status
        };
        work.commit().await?;
        Ok(status)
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

    async fn send(
        &self,
        work: &mut S::Work,
        recorded: RecordedTransfer,
    ) -> Result<RecordedTransfer, StoreFailed> {
        if recorded.is_final() {
            return Ok(recorded);
        }
        let status = match self.bank.send(&recorded.transfer).await {
            BankAnswer::NoAnswer => {
                warn!(
                    request_id = recorded.transfer.request_id,
                    "the bank did not answer a transfer"
                );
                return Ok(recorded);
            }
            BankAnswer::Accepted => TransferStatus::Succeeded,
            BankAnswer::Refused => TransferStatus::Failed,
        };
        work.settle(&recorded.transfer.request_id, status).await?;
        Ok(RecordedTransfer {
            transfer: recorded.transfer,
            status,
        })
    }
}
