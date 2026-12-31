pub mod payout_accounts;

use jaypay_business_zone::BusinessZone;
use std::{collections::HashMap, time::Duration};

use tokio::time::{Instant, sleep, timeout};
use tracing::{error, info, warn};

use time::{Date, OffsetDateTime, PrimitiveDateTime, Time};
use uuid::Uuid;

use crate::domain::{
    AccountChange, AccountCheck, AccountOfNow, AccountRefusal, BalanceOfADay, BankBalance,
    BankLookup, BankTransfer, BusinessNumber, ChangedBy, ChargeStatus, ClosedBy, Closing,
    CompanyAccount, Difference, DifferenceAction, DifferenceChange, DifferenceState, Evidence,
    Finding, Inquiry, IssuesInForce, LinesInForce, OldSenderClosure, OldTransferProof,
    RecordedTransfer, Refusal, Registered, RegisteredBankAccount, Registration, RollbackOutcome,
    RunOutcome, Settlement, StaffReason, Statement, StatementControls, StatementInForce,
    StatementIssue, StatementRevision, StatementRun, TransferStatus, Voiding, charge_request_id,
    judge, last_due_day, lists_each_day_once, refund_request_id,
};

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub enum RegisterFailed {
    MembershipNotConfirmed,
    NoMember,
    AccountRefused(AccountRefusal),
    AccountNotConfirmed,
    StoreFailed,
    MemberNotValidYet,
    ChangedMeanwhile(Box<AccountOfNow>),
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
    CompanyAccountOnBothSides,
    RequestIdReused,
    OldPayoutSenderClosed,
    StoreFailed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NotSent {
    OldPayoutSenderClosed,
    StoreFailed,
}

impl From<StoreFailed> for NotSent {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<NotSent> for TransferFailed {
    fn from(not_sent: NotSent) -> Self {
        match not_sent {
            NotSent::OldPayoutSenderClosed => Self::OldPayoutSenderClosed,
            NotSent::StoreFailed => Self::StoreFailed,
        }
    }
}

impl From<StoreFailed> for TransferFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

fn not_reversed(not_sent: NotSent) -> StoreFailed {
    if not_sent == NotSent::OldPayoutSenderClosed {
        error!("A reversal was taken for a payout of the old sender, which is closed");
    }
    StoreFailed
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankAnswer {
    Accepted,
    Refused(Refusal),
    NoAnswer,
}

pub trait Bank: Send + Sync {
    fn check_account(
        &self,
        bank_name: &str,
        bank_account_number: &str,
        holder: Option<&BusinessNumber>,
    ) -> AccountCheck;

    fn send(&self, transfer: &BankTransfer) -> impl Future<Output = BankAnswer> + Send;

    fn send_while_the_old_sender_is_open(
        &self,
        transfer: &BankTransfer,
    ) -> impl Future<Output = Option<BankAnswer>> + Send {
        async move { Some(self.send(transfer).await) }
    }

    fn inquire(&self, request_id: &str) -> impl Future<Output = Option<BankLookup>> + Send;

    fn cancel(&self, request_id: &str) -> impl Future<Output = Option<BankLookup>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Member {
    Valid,
    NotValid,
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    Taken,
    Unknown,
    NotTaken,
    NotAnswered,
}

pub trait Members: Send + Sync {
    fn find(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<Member, MembershipNotConfirmed>> + Send;

    fn tell_of_a_confirmed_account(&self, membership_id: &str)
    -> impl Future<Output = Told> + Send;
}

pub trait Accounts: Send + Sync {
    fn add(
        &self,
        registration: &Registration,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<Registered, StoreFailed>> + Send;

    fn changes_of(
        &self,
        membership_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<AccountChange>, StoreFailed>> + Send;

    fn current_of(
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
    Settled(Settlement),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inquired {
    pub inquiry: Inquiry,
    pub settlement: Option<Settlement>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Standard,
    ApprovedRemittance,
    ProvenRemittance(Uuid),
}

pub trait Remittances: Send + Sync {
    fn prove(
        &self,
        transfer: &BankTransfer,
    ) -> impl Future<Output = Result<Uuid, StoreFailed>> + Send;
}

pub trait Transfers: Send + Sync {
    fn record(
        &self,
        transfer: &BankTransfer,
        status: TransferStatus,
        admission: Admission,
    ) -> impl Future<Output = Result<RecordedTransfer, NotSent>> + Send;

    fn take(
        &self,
        transfer: &BankTransfer,
        lease: Duration,
        admission: Admission,
    ) -> impl Future<Output = Result<Taken, StoreFailed>> + Send;

    fn hold(
        &self,
        request_id: &str,
        lease: Duration,
    ) -> impl Future<Output = Result<Option<Taken>, StoreFailed>> + Send;

    fn note_inquiry(
        &self,
        request_id: &str,
        lease: &Lease,
        lookup: &BankLookup,
        settlement: &Settlement,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn recount_refused_but_moved(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn close(
        &self,
        request_id: &str,
        closing: Closing,
        by: &ClosedBy,
    ) -> impl Future<Output = Result<TransferStatus, StoreFailed>> + Send;

    fn settle(
        &self,
        request_id: &str,
        settlement: &Settlement,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn release(
        &self,
        request_id: &str,
        lease: &Lease,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn cancel_unsent(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn amount_of(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<i64>, StoreFailed>> + Send;

    fn kept_of_the_old_sender(
        &self,
        request_ids: &[String],
    ) -> impl Future<Output = Result<KeptOfTheOldSender, StoreFailed>> + Send;

    fn close_the_old_sender(
        &self,
        by: &StaffReason,
        service: &str,
    ) -> impl Future<Output = Result<OldSenderClosure, StoreFailed>> + Send;

    fn closure_of_the_old_sender(
        &self,
    ) -> impl Future<Output = Result<Option<OldSenderClosure>, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptOfTheOldSender {
    pub closed: bool,
    pub transfers: HashMap<String, TransferStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldTransfer {
    pub request_id: String,
    pub kept: Option<TransferStatus>,
    pub bank: Option<BankLookup>,
    pub proved: OldTransferProof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldTransfers {
    pub closed: bool,
    pub transfers: Vec<OldTransfer>,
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
            lease: Duration::from_secs(60),
            bank_answer: Duration::from_secs(30),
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
    pub settlement: Settlement,
}

pub struct BankingService<S, B, M, R> {
    store: S,
    bank: B,
    members: M,
    remittances: Option<R>,
    company: CompanyAccount,
    timing: SendTiming,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<S: Accounts + Transfers, B: Bank, M: Members, R: Remittances> BankingService<S, B, M, R> {
    pub fn new(
        store: S,
        bank: B,
        members: M,
        company: CompanyAccount,
        remittances: Option<R>,
    ) -> Self {
        Self {
            store,
            bank,
            members,
            remittances,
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

    pub fn check_account(
        &self,
        bank_name: &str,
        bank_account_number: &str,
        holder: Option<&BusinessNumber>,
    ) -> AccountCheck {
        if self.company.is_written_as(bank_account_number) {
            AccountCheck::Refused(AccountRefusal::CompanyAccount)
        } else {
            self.bank
                .check_account(bank_name, bank_account_number, holder)
        }
    }

    pub async fn register(
        &self,
        registration: &Registration,
        by: &ChangedBy,
    ) -> Result<RegisteredBankAccount, RegisterFailed> {
        let bank_name = registration.bank_name.as_deref().unwrap_or_default();
        let bank_account_number = registration
            .bank_account_number
            .as_deref()
            .unwrap_or_default();
        if self.company.is_written_as(bank_account_number) {
            return Err(RegisterFailed::AccountRefused(
                AccountRefusal::CompanyAccount,
            ));
        }
        let membership_id = registration.membership_id.as_deref().unwrap_or_default();
        if self.members.find(membership_id).await? == Member::NotFound {
            return Err(RegisterFailed::NoMember);
        }
        match self
            .bank
            .check_account(bank_name, bank_account_number, None)
        {
            AccountCheck::Confirmed => {}
            AccountCheck::Refused(refusal) => return Err(RegisterFailed::AccountRefused(refusal)),
            AccountCheck::NoAnswer => return Err(RegisterFailed::AccountNotConfirmed),
        }
        let account = match self.store.add(registration, by).await? {
            Registered::Current(account) => account,
            Registered::ChangedMeanwhile(now) => {
                return Err(RegisterFailed::ChangedMeanwhile(Box::new(now)));
            }
        };
        failpoint!(self, REGISTER_AFTER_STORE);
        self.members
            .tell_of_a_confirmed_account(membership_id)
            .await;
        match self.members.find(membership_id).await {
            Ok(Member::Valid) => Ok(account),
            Ok(Member::NotValid | Member::NotFound) | Err(MembershipNotConfirmed) => {
                Err(RegisterFailed::MemberNotValidYet)
            }
        }
    }

    pub async fn account_changes(
        &self,
        membership_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<AccountChange>, StoreFailed> {
        self.store.changes_of(membership_id, before, limit).await
    }

    pub async fn account_of(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredBankAccount>, StoreFailed> {
        self.store.current_of(membership_id).await
    }

    pub async fn transfer(
        &self,
        transfer: &BankTransfer,
    ) -> Result<RecordedTransfer, TransferFailed> {
        self.transfer_with(transfer, Admission::Standard).await
    }

    pub(crate) async fn transfer_with(
        &self,
        transfer: &BankTransfer,
        admission: Admission,
    ) -> Result<RecordedTransfer, TransferFailed> {
        if self.company.is_the_other_side_of(transfer)
            && self.store.amount_of(&transfer.request_id).await?.is_none()
        {
            return Err(TransferFailed::CompanyAccountOnBothSides);
        }
        let recording = if admission == Admission::ApprovedRemittance
            && self.store.amount_of(&transfer.request_id).await?.is_none()
        {
            let remittances = self.remittances.as_ref().ok_or(StoreFailed)?;
            Admission::ProvenRemittance(remittances.prove(transfer).await?)
        } else {
            admission
        };
        let recorded = self
            .store
            .record(transfer, TransferStatus::Pending, recording)
            .await?;
        if recorded.status() == TransferStatus::Cancelled {
            return Ok(RecordedTransfer {
                transfer: transfer.clone(),
                settlement: recorded.settlement,
            });
        }
        if recorded.transfer != *transfer && !self.company.sends_again(&recorded.transfer, transfer)
        {
            return Err(TransferFailed::RequestIdReused);
        }
        Ok(self.sent(recorded, admission).await?)
    }

    pub async fn void(&self, request_id: &str, by: &ClosedBy) -> Result<Voiding, StoreFailed> {
        let status = self.store.close(request_id, Closing::Void, by).await?;
        let voiding = if status == TransferStatus::Pending {
            self.cancel_with_the_bank(request_id).await?
        } else {
            Voiding::of(status)
        };
        info!(
            request_id,
            outcome = voiding.name(),
            closed_by = by.kind(),
            service = by.service,
            staff = by.staff.as_ref().map(|staff| staff.staff.as_str()),
            "A transfer was asked to be void"
        );
        Ok(voiding)
    }

    pub async fn close_as_not_paid(
        &self,
        request_id: &str,
        by: &ClosedBy,
    ) -> Result<Voiding, StoreFailed> {
        let voiding = match self
            .store
            .close(request_id, Closing::CloseAsNotPaid, by)
            .await?
        {
            TransferStatus::Pending => Voiding::ClosedAsNotPaid,
            settled => Voiding::of(settled),
        };
        warn!(
            request_id,
            outcome = voiding.name(),
            service = by.service,
            staff = by.staff.as_ref().map(|staff| staff.staff.as_str()),
            "A person closed a transfer as not paid without an answer of the bank"
        );
        Ok(voiding)
    }

    async fn cancel_with_the_bank(&self, request_id: &str) -> Result<Voiding, StoreFailed> {
        let lease = match self.store.hold(request_id, self.timing.lease).await? {
            Some(Taken::Ours(lease)) => lease,
            Some(Taken::Settled(settlement)) => return Ok(Voiding::of(settlement.status)),
            Some(Taken::Theirs) | None => return Ok(Voiding::BankAnswerUnknown),
        };
        let answer = timeout(self.timing.bank_answer, self.bank.cancel(request_id))
            .await
            .ok()
            .flatten();
        let Some(lookup) = answer else {
            warn!(
                request_id,
                "the bank did not answer the cancel of a transfer"
            );
            self.store.release(request_id, &lease).await?;
            return Ok(Voiding::BankAnswerUnknown);
        };
        let settlement = Settlement::after(&lookup);
        if !self
            .store
            .note_inquiry(request_id, &lease, &lookup, &settlement)
            .await?
        {
            return Ok(Voiding::BankAnswerUnknown);
        }
        if settlement.status == TransferStatus::RefusedButMoved {
            error!(
                request_id,
                "The bank refused a transfer and moved its money, so it must never be sent again"
            );
            self.store.recount_refused_but_moved().await?;
        }
        Ok(Voiding::of(settlement.status))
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
                Admission::Standard,
            )
            .await
            .map_err(not_reversed)?;
        if !recorded.is_final() && self.store.cancel_unsent(request_id).await? {
            info!(
                request_id,
                "A transfer that was never sent to the bank was cancelled instead of reversed"
            );
            return Ok(TransferStatus::Cancelled);
        }
        let original = self
            .sent(recorded, Admission::Standard)
            .await
            .map_err(not_reversed)?;
        if !original.is_final() {
            return Ok(TransferStatus::Pending);
        }
        if original.status().moved_money() != Some(true) {
            return Ok(TransferStatus::Cancelled);
        }
        let reversal = original.transfer.reversed(reversal_request_id);
        let recorded = self
            .store
            .record(&reversal, TransferStatus::Pending, Admission::Standard)
            .await
            .map_err(not_reversed)?;
        Ok(self
            .sent(recorded, Admission::Standard)
            .await
            .map_err(not_reversed)?
            .status())
    }

    pub async fn recount_refused_but_moved(&self) -> Result<i64, StoreFailed> {
        self.store.recount_refused_but_moved().await
    }

    pub async fn amount_of(&self, request_id: &str) -> Result<Option<i64>, StoreFailed> {
        self.store.amount_of(request_id).await
    }

    pub async fn close_the_old_sender(
        &self,
        by: &StaffReason,
        service: &str,
    ) -> Result<OldSenderClosure, StoreFailed> {
        let kept = self.store.close_the_old_sender(by, service).await?;
        warn!(
            asked_by = by.staff,
            closed_by = kept.staff,
            closed_at = %kept.closed_at,
            "The old payout sender is closed for good, and no payout of one payment is booked or sent again"
        );
        Ok(kept)
    }

    pub async fn closure_of_the_old_sender(&self) -> Result<Option<OldSenderClosure>, StoreFailed> {
        self.store.closure_of_the_old_sender().await
    }

    pub async fn old_transfers(&self, request_ids: &[String]) -> Result<OldTransfers, StoreFailed> {
        let kept = self.store.kept_of_the_old_sender(request_ids).await?;
        let mut transfers = Vec::with_capacity(request_ids.len());
        for request_id in request_ids {
            let bank = timeout(self.timing.bank_answer, self.bank.inquire(request_id))
                .await
                .ok()
                .flatten();
            let of = kept.transfers.get(request_id).copied();
            transfers.push(OldTransfer {
                request_id: request_id.clone(),
                kept: of,
                proved: OldTransferProof::of(kept.closed, of, bank.as_ref()),
                bank,
            });
        }
        Ok(OldTransfers {
            closed: kept.closed,
            transfers,
        })
    }

    pub async fn inquire(&self, request_id: &str) -> Result<Inquired, StoreFailed> {
        let gives_up_at = Instant::now() + self.timing.another_sender;
        let inquired = loop {
            match self.store.hold(request_id, self.timing.lease).await? {
                None => {
                    break Inquired {
                        inquiry: Inquiry::NoTransfer,
                        settlement: None,
                    };
                }
                Some(Taken::Settled(settlement)) => {
                    break Inquired {
                        inquiry: Inquiry::of(&settlement),
                        settlement: Some(settlement),
                    };
                }
                Some(Taken::Ours(lease)) => {
                    if let Some(inquired) = self.look_up(request_id, &lease).await? {
                        break inquired;
                    }
                }
                Some(Taken::Theirs) if Instant::now() >= gives_up_at => {
                    break Inquired {
                        inquiry: Inquiry::BeingSent,
                        settlement: None,
                    };
                }
                Some(Taken::Theirs) => sleep(self.timing.look_again).await,
            }
        };
        info!(
            request_id,
            outcome = inquired.inquiry.name(),
            "The bank was asked about a transfer"
        );
        Ok(inquired)
    }

    async fn look_up(
        &self,
        request_id: &str,
        lease: &Lease,
    ) -> Result<Option<Inquired>, StoreFailed> {
        failpoint!(self, INQUIRY_BEFORE_BANK);
        let answer = timeout(self.timing.bank_answer, self.bank.inquire(request_id))
            .await
            .ok()
            .flatten();
        failpoint!(self, INQUIRY_AFTER_BANK);
        let lookup = match answer {
            Some(BankLookup::NeverReceived) => self.cancel_what_never_arrived(request_id).await,
            answered => answered,
        };
        let Some(lookup) = lookup else {
            warn!(request_id, "the bank did not answer an inquiry");
            self.store.release(request_id, lease).await?;
            return Ok(Some(Inquired {
                inquiry: Inquiry::BankDidNotAnswer,
                settlement: None,
            }));
        };
        let settlement = Settlement::after(&lookup);
        if !self
            .store
            .note_inquiry(request_id, lease, &lookup, &settlement)
            .await?
        {
            return Ok(None);
        }
        failpoint!(self, INQUIRY_AFTER_NOTE);
        if settlement.status == TransferStatus::RefusedButMoved {
            error!(
                request_id,
                "The bank refused a transfer and moved its money, so it must never be sent again"
            );
            self.store.recount_refused_but_moved().await?;
        }
        Ok(Some(Inquired {
            inquiry: Inquiry::of(&settlement),
            settlement: Some(settlement),
        }))
    }

    async fn cancel_what_never_arrived(&self, request_id: &str) -> Option<BankLookup> {
        let cancelled = timeout(self.timing.bank_answer, self.bank.cancel(request_id))
            .await
            .ok()
            .flatten();
        match cancelled {
            Some(BankLookup::Cancelled) => Some(BankLookup::NeverReceived),
            Some(arrived) => {
                warn!(
                    request_id,
                    outcome = arrived.name(),
                    "A transfer the bank had not received reached it before the cancel"
                );
                Some(arrived)
            }
            None => {
                warn!(
                    request_id,
                    "the bank did not answer the cancel of a transfer it had not received"
                );
                None
            }
        }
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
            status: ChargeStatus::of(recorded.status()),
            settlement: recorded.settlement,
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

    async fn sent(
        &self,
        recorded: RecordedTransfer,
        admission: Admission,
    ) -> Result<RecordedTransfer, NotSent> {
        if recorded.is_final() {
            return Ok(recorded);
        }
        let gives_up_at = Instant::now() + self.timing.another_sender;
        let settlement = loop {
            match self
                .store
                .take(&recorded.transfer, self.timing.lease, admission)
                .await?
            {
                Taken::Ours(lease) => break self.send(&recorded.transfer, &lease).await?,
                Taken::Settled(settlement) => break settlement,
                Taken::Theirs if Instant::now() >= gives_up_at => break recorded.settlement,
                Taken::Theirs => sleep(self.timing.look_again).await,
            }
        };
        Ok(RecordedTransfer {
            transfer: recorded.transfer,
            settlement,
        })
    }

    async fn send(&self, transfer: &BankTransfer, lease: &Lease) -> Result<Settlement, NotSent> {
        failpoint!(self, TRANSFER_BEFORE_BANK);
        let Some(answer) = timeout(
            self.timing.bank_answer,
            self.bank.send_while_the_old_sender_is_open(transfer),
        )
        .await
        .unwrap_or(Some(BankAnswer::NoAnswer)) else {
            warn!(
                request_id = transfer.request_id,
                "a payout of the old sender was not sent, because the old sender is closed"
            );
            self.store.release(&transfer.request_id, lease).await?;
            return Err(NotSent::OldPayoutSenderClosed);
        };
        failpoint!(self, TRANSFER_AFTER_BANK);
        let settlement = match answer {
            BankAnswer::NoAnswer => {
                warn!(
                    request_id = transfer.request_id,
                    "the bank did not answer a transfer"
                );
                self.store.release(&transfer.request_id, lease).await?;
                return Ok(Settlement::of(TransferStatus::Pending));
            }
            BankAnswer::Accepted => Settlement::accepted(),
            BankAnswer::Refused(refusal) => Settlement::refused(refusal),
        };
        self.store.settle(&transfer.request_id, &settlement).await?;
        failpoint!(self, TRANSFER_AFTER_SETTLE);
        Ok(settlement)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatementAnswer {
    Issued(Statement, StatementControls),
    NotIssued,
    NoAnswer,
}

pub trait Statements: Send + Sync {
    fn statement(&self, account: &str, day: Date) -> impl Future<Output = StatementAnswer> + Send;

    fn issues(
        &self,
        account: &str,
        from: Date,
        to: Date,
    ) -> impl Future<Output = Option<Vec<StatementIssue>>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    Kept,
    Issued {
        statement: Statement,
        controls: StatementControls,
        asked_at: OffsetDateTime,
    },
    Missing(RunOutcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    BySchedule,
    ByAPerson,
    ToRecheck { revision: i32, rechecks: i32 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ActFailed {
    NotFound,
    NotAllowed(DifferenceState),
    StoreFailed,
}

impl From<StoreFailed> for ActFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait StatementBooks: Send + Sync {
    fn has_statement(&self, day: Date) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn reconcile_day(
        &self,
        day: Date,
        fetched: Fetched,
        account: &str,
        asked: Asked,
        judge: fn(&Evidence) -> Finding,
    ) -> impl Future<Output = Result<Option<StatementRun>, StoreFailed>> + Send;

    fn local_now(&self) -> impl Future<Output = Result<PrimitiveDateTime, StoreFailed>> + Send;

    fn days_to_reconcile(
        &self,
        last_due: Date,
    ) -> impl Future<Output = Result<Vec<Date>, StoreFailed>> + Send;

    fn days_to_list(
        &self,
        account: &str,
        last_due: Date,
        recheck_days: u32,
    ) -> impl Future<Output = Result<Vec<(Date, Date)>, StoreFailed>> + Send;

    fn keep_issues(
        &self,
        account: &str,
        from: Date,
        to: Date,
        issues: &[StatementIssue],
        asked_at: OffsetDateTime,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn list_was_not_read(
        &self,
        account: &str,
        from: Date,
        to: Date,
        asked_at: OffsetDateTime,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn recheck_got_no_statement(
        &self,
        day: Date,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn clock(&self) -> impl Future<Output = Result<OffsetDateTime, StoreFailed>> + Send;

    fn issues(
        &self,
        account: &str,
        from: Date,
        to: Date,
    ) -> impl Future<Output = Result<IssuesInForce, StoreFailed>> + Send;

    fn in_force(
        &self,
        account: &str,
        day: Date,
    ) -> impl Future<Output = Result<Option<StatementInForce>, StoreFailed>> + Send;

    fn lines_in_force(
        &self,
        account: &str,
        day: Date,
        revision: i32,
        after: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<LinesInForce, StoreFailed>> + Send;

    fn recount(&self, last_due: Date) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn runs(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<StatementRun>, StoreFailed>> + Send;

    fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Difference>, StoreFailed>> + Send;

    fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Option<Vec<DifferenceChange>>, StoreFailed>> + Send;

    fn act(
        &self,
        difference_id: i64,
        action: DifferenceAction,
        by: &StaffReason,
    ) -> impl Future<Output = Result<Difference, ActFailed>> + Send;

    fn first_day(&self) -> impl Future<Output = Result<Option<Date>, StoreFailed>> + Send;

    fn days_to_recheck(
        &self,
        last_due: Date,
        days: u32,
    ) -> impl Future<Output = Result<Vec<(Date, i32, i32)>, StoreFailed>> + Send;

    fn revisions(
        &self,
        day: Date,
    ) -> impl Future<Output = Result<Vec<StatementRevision>, StoreFailed>> + Send;

    fn outcome_of(
        &self,
        day: Date,
    ) -> impl Future<Output = Result<Option<RunOutcome>, StoreFailed>> + Send;

    fn balance_of(
        &self,
        day: Date,
        account: &str,
    ) -> impl Future<Output = Result<Option<BankBalance>, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementSchedule {
    pub reconcile_at: Time,
    pub bank_answer: Duration,
    pub recheck_days: u32,
    pub zone: BusinessZone,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReconcileFailed {
    DayNotClosed(Date),
    StoreFailed,
}

impl From<StoreFailed> for ReconcileFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub struct StatementReconciliation<S, T> {
    store: S,
    bank: T,
    account: String,
    schedule: StatementSchedule,
}

impl<S: StatementBooks, T: Statements> StatementReconciliation<S, T> {
    pub fn new(store: S, bank: T, account: &str, schedule: StatementSchedule) -> Self {
        Self {
            store,
            bank,
            account: account.to_owned(),
            schedule,
        }
    }

    pub async fn last_due_day(&self) -> Result<Date, StoreFailed> {
        let now = self.store.local_now().await?;
        Ok(last_due_day(now, self.schedule.reconcile_at))
    }

    pub async fn reconcile(&self, day: Date) -> Result<Option<StatementRun>, ReconcileFailed> {
        let last_due = self.last_due_day().await?;
        if day > last_due {
            return Err(ReconcileFailed::DayNotClosed(last_due));
        }
        let run = self.reconcile_day(day, Asked::ByAPerson).await?;
        self.store.recount(last_due).await?;
        Ok(run)
    }

    pub async fn balance_after(&self, after: Option<Date>) -> Result<BalanceOfADay, StoreFailed> {
        let day = match after {
            Some(after) => after.next_day(),
            None => self.store.first_day().await?,
        };
        let Some(day) = day else {
            return Ok(BalanceOfADay::NothingYet);
        };
        if day > self.last_due_day().await? {
            return Ok(BalanceOfADay::NotDueYet(day));
        }
        Ok(match self.store.balance_of(day, &self.account).await? {
            Some(balance) => BalanceOfADay::Reconciled(day, balance),
            None => BalanceOfADay::NotReconciled(day, self.store.outcome_of(day).await?),
        })
    }

    pub async fn reconcile_due_days(&self) -> Result<Vec<StatementRun>, StoreFailed> {
        let last_due = self.last_due_day().await?;
        let mut runs = Vec::new();
        for day in self.store.days_to_reconcile(last_due).await? {
            if let Some(run) = self.reconcile_day(day, Asked::BySchedule).await? {
                runs.push(run);
            }
        }
        for (day, revision, rechecks) in self
            .store
            .days_to_recheck(last_due, self.schedule.recheck_days)
            .await?
        {
            let asked = Asked::ToRecheck { revision, rechecks };
            if let Some(run) = self.reconcile_day(day, asked).await? {
                runs.push(run);
            }
        }
        self.list_issues(last_due).await?;
        self.store.recount(last_due).await?;
        Ok(runs)
    }

    async fn list_issues(&self, last_due: Date) -> Result<(), StoreFailed> {
        for (from, to) in self
            .store
            .days_to_list(&self.account, last_due, self.schedule.recheck_days)
            .await?
        {
            let asked_at = self.store.clock().await?;
            let answer = timeout(
                self.schedule.bank_answer,
                self.bank.issues(&self.account, from, to),
            )
            .await
            .ok()
            .flatten();
            match answer {
                Some(issues) if lists_each_day_once(&issues, from, to) => {
                    self.store
                        .keep_issues(&self.account, from, to, &issues, asked_at)
                        .await?;
                    continue;
                }
                Some(issues) => {
                    error!(%from, %to, ?issues, "The bank gave a list that does not name each day once with a document and a number, so it is not read and the bank is asked again later");
                }
                None => {
                    warn!(%from, %to, "The bank did not list the statements it issued, so it is asked again later");
                }
            }
            self.store
                .list_was_not_read(&self.account, from, to, asked_at)
                .await?;
        }
        Ok(())
    }

    async fn reconcile_day(
        &self,
        day: Date,
        asked: Asked,
    ) -> Result<Option<StatementRun>, StoreFailed> {
        let recheck = matches!(asked, Asked::ToRecheck { .. });
        let fetched = if !recheck && self.store.has_statement(day).await? {
            Fetched::Kept
        } else {
            let asked_at = self.store.clock().await?;
            let answer = timeout(
                self.schedule.bank_answer,
                self.bank.statement(&self.account, day),
            )
            .await
            .unwrap_or(StatementAnswer::NoAnswer);
            match answer {
                StatementAnswer::Issued(statement, controls)
                    if statement.verified_by(
                        &controls,
                        &self.account,
                        day,
                        &self.schedule.zone,
                    ) =>
                {
                    Fetched::Issued {
                        statement,
                        controls,
                        asked_at,
                    }
                }
                StatementAnswer::Issued(statement, _) => {
                    error!(
                        day = %day,
                        opening_balance = statement.opening_balance,
                        closing_balance = statement.closing_balance,
                        lines = statement.lines.len(),
                        "The statement of the bank does not add up, so the day is not reconciled"
                    );
                    Fetched::Missing(RunOutcome::StatementDoesNotAddUp)
                }
                StatementAnswer::NotIssued => Fetched::Missing(RunOutcome::StatementNotIssued),
                StatementAnswer::NoAnswer => Fetched::Missing(RunOutcome::BankDidNotAnswer),
            }
        };
        if recheck && let Fetched::Missing(outcome) = fetched {
            warn!(day = %day, outcome = outcome.name(), "The bank gave no statement to check a reconciled day again, so it is asked again later");
            self.store.recheck_got_no_statement(day).await?;
            return Ok(None);
        }
        let run = self
            .store
            .reconcile_day(day, fetched, &self.account, asked, judge)
            .await?;
        if let Some(run) = &run
            && run.outcome == RunOutcome::DifferencesFound
        {
            warn!(
                day = %day,
                differences = run.differences,
                "The statement of the bank and the transfers of banking-service differ"
            );
        }
        Ok(run)
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub async fn issues(&self, from: Date, to: Date) -> Result<IssuesInForce, StoreFailed> {
        self.store.issues(&self.account, from, to).await
    }

    pub async fn in_force(&self, day: Date) -> Result<Option<StatementInForce>, StoreFailed> {
        self.store.in_force(&self.account, day).await
    }

    pub async fn lines_in_force(
        &self,
        day: Date,
        revision: i32,
        after: Option<i64>,
        limit: i64,
    ) -> Result<LinesInForce, StoreFailed> {
        self.store
            .lines_in_force(&self.account, day, revision, after, limit)
            .await
    }

    pub async fn revisions(&self, day: Date) -> Result<Vec<StatementRevision>, StoreFailed> {
        self.store.revisions(day).await
    }

    pub async fn runs(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<StatementRun>, StoreFailed> {
        self.store.runs(before, limit).await
    }

    pub async fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<Difference>, StoreFailed> {
        self.store.differences(unresolved_only, before, limit).await
    }

    pub async fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<DifferenceChange>>, StoreFailed> {
        self.store
            .difference_changes(difference_id, before, limit)
            .await
    }

    pub async fn act(
        &self,
        difference_id: i64,
        action: DifferenceAction,
        by: &StaffReason,
    ) -> Result<Difference, ActFailed> {
        self.store.act(difference_id, action, by).await
    }
}
