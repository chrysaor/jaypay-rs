use std::{collections::HashMap, time::Duration};
use time::format_description::well_known::Rfc3339;

use tracing::{error, info, warn};

use crate::domain::{
    API_KEY_RANDOM_BYTES, AccountOnFile, ApiKey, BankAccount, ChangedBy, Charge, Checkout,
    CheckoutSession, Debit, FeeRate, IssuedKey, KeyChange, KeyDigest, LedgerAnswer, LedgerBooks,
    Listed, Membership, MembershipId, Merchant, MerchantLedger, MerchantPayout,
    MerchantReconciliation, MerchantStanding, Mismatch, NewPayment, NewSession, Page, Payment,
    PaymentBooks, PaymentStatus, Payout, PayoutAttempt, PayoutStatus, PayoutStop, Period,
    RECONCILIATION_UNREAD, Reason, ReceivedFilter, ReceivedPayment, ReconcileEvery,
    ReconcileSchedule, Reconciliation, RecordedChange, Refusal, RequestId, SESSION_RANDOM_BYTES,
    Sales, ScheduleChange, SessionId, SettlementHold, UnpaidPayment, mismatches,
};

pub const HISTORY_SIZE: i64 = 50;
pub const PAYOUT_LIST_SIZE: i64 = 200;
pub const SCHEDULE_CHANGE_LIST_SIZE: i64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduledReconciliation {
    NotDue,
    Reconciled,
    LedgerNotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleRefused {
    Unchanged,
    StoreFailed,
}

impl From<StoreFailed> for ScheduleRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileRefused {
    LedgerNotRead,
    StoreFailed,
}

impl From<StoreFailed> for ReconcileRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub struct LedgerPage {
    pub fee_revenue: i64,
    pub merchants: Vec<(i64, MerchantLedger)>,
    pub next_after: Option<String>,
}

pub enum AskRefused {
    NotWaiting,
    PayoutsStopped,
    LedgerNotRead,
    StoreFailed,
}

impl From<StoreFailed> for AskRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRefused {
    NotInReview,
    StoreFailed,
}

impl From<StoreFailed> for ReviewRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub struct BankNotAnswered;

#[derive(Debug, PartialEq, Eq)]
pub enum PaymentRefused {
    Refused(Refusal),
    RequestIdReused,
    NotConfirmed,
    MembershipNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for PaymentRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for PaymentRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SettlementRefused {
    PaymentNotFound,
    PaymentNotPaid,
    PayoutNotRecorded,
    StoreFailed,
}

impl From<StoreFailed> for SettlementRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MerchantRefused {
    NotFound,
    MembershipNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for MerchantRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for MerchantRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LiftRefused {
    NotStopped,
    StoreFailed,
}

impl From<StoreFailed> for LiftRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyRefused {
    NotFound,
    StoreFailed,
}

impl From<StoreFailed> for KeyRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionRefused {
    NotFound,
    MerchantSuspended,
    OrderIdReused,
    StoreFailed,
}

impl From<StoreFailed> for SessionRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalRefused {
    NotFound,
    Expired,
    AlreadyApproved,
    Payment(PaymentRefused),
}

impl From<StoreFailed> for ApprovalRefused {
    fn from(_: StoreFailed) -> Self {
        Self::Payment(PaymentRefused::StoreFailed)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunStopped {
    StoreFailed,
    BankNotAnswered,
}

impl From<StoreFailed> for RunStopped {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<BankNotAnswered> for RunStopped {
    fn from(_: BankNotAnswered) -> Self {
        Self::BankNotAnswered
    }
}

pub struct Swept {
    pub payment: Payment,
    pub attempt: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claimed {
    pub payment: Payment,
    pub stored_by_this_claim: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Settled {
    pub payment: Payment,
    pub already_settled: bool,
}

pub trait Payments {
    fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn claim(
        &self,
        request: &NewPayment,
        fee_rate: FeeRate,
        charge: Charge,
    ) -> impl Future<Output = Result<Claimed, StoreFailed>> + Send;

    fn conclude(
        &self,
        id: i64,
        outcome: PaymentStatus,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn find(&self, id: i64) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn paid_by(
        &self,
        membership_id: &MembershipId,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn sweep_next(
        &self,
        retry_after: Duration,
        attempts: i32,
        swept: &[i64],
    ) -> impl Future<Output = Result<Option<Swept>, StoreFailed>> + Send;

    fn given_up(&self, attempts: i32) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn reviews(
        &self,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

    fn note_retry(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn payable(&self) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn settle(&self, id: i64) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn received(
        &self,
        filter: &ReceivedFilter,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ReceivedPayment>, StoreFailed>> + Send;

    fn sales(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> impl Future<Output = Result<Sales, StoreFailed>> + Send;
}

pub trait Merchants {
    fn enroll(
        &self,
        id: &MembershipId,
        fee_rate: FeeRate,
    ) -> impl Future<Output = Result<Merchant, StoreFailed>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Option<Merchant>, StoreFailed>> + Send;

    fn save_merchant(
        &self,
        merchant: &Merchant,
        reason: &Reason,
    ) -> impl Future<Output = Result<Merchant, StoreFailed>> + Send;

    fn standing(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Option<MerchantStanding>, StoreFailed>> + Send;

    fn changes_of(
        &self,
        id: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<RecordedChange>, StoreFailed>> + Send;
}

pub trait Payouts {
    fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Result<PayoutAttempt, StoreFailed>> + Send;

    fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: PayoutStatus,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn hold(
        &self,
        payment_id: i64,
        hold: SettlementHold,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn release(
        &self,
        payment_id: i64,
        held: &[SettlementHold],
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn unpaid(&self) -> impl Future<Output = Result<Vec<UnpaidPayment>, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payout>, StoreFailed>> + Send;

    fn payout(&self, id: i64) -> impl Future<Output = Result<Option<Payout>, StoreFailed>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<MerchantPayout>, StoreFailed>> + Send;

    fn note_ask(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<(PayoutAttempt, Payment)>, StoreFailed>> + Send;
}

pub trait MerchantReconciliations {
    fn payment_books(&self) -> impl Future<Output = Result<PaymentBooks, StoreFailed>> + Send;

    fn note_reconciliation(
        &self,
        up_to: i64,
        found: &[Mismatch],
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn merchant_reconciliation(
        &self,
        merchant: Option<&MembershipId>,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn note_reconcile_again(
        &self,
        merchant: &MembershipId,
        state_before: &str,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn schedule(
        &self,
        starting: ReconcileEvery,
    ) -> impl Future<Output = Result<ReconcileSchedule, StoreFailed>> + Send;

    fn change_schedule(
        &self,
        starting: ReconcileEvery,
        every: ReconcileEvery,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<ReconcileSchedule>, StoreFailed>> + Send;

    fn schedule_changes(
        &self,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;
}

pub trait PayoutStops {
    fn latest(&self) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;

    fn stop(&self, reason: &str) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn lift(
        &self,
        lifted_by: &str,
        reason: &str,
    ) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;
}

pub trait ApiKeys {
    fn issue(
        &self,
        merchant: &MembershipId,
        prefix: &str,
        digest: &KeyDigest,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<IssuedKey, StoreFailed>> + Send;

    fn keys_of(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<Option<IssuedKey>, StoreFailed>> + Send;

    fn key_changes_of(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<KeyChange>, StoreFailed>> + Send;

    fn holder(
        &self,
        digest: &KeyDigest,
    ) -> impl Future<Output = Result<Option<MembershipId>, StoreFailed>> + Send;
}

pub trait Sessions {
    fn open(
        &self,
        id: &SessionId,
        order: &NewSession,
        lifetime: Duration,
    ) -> impl Future<Output = Result<CheckoutSession, StoreFailed>> + Send;

    fn session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<CheckoutSession>, StoreFailed>> + Send;
}

pub trait Members {
    fn membership(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Membership, MembershipNotConfirmed>> + Send;
}

pub trait Wallet {
    fn debit(&self, payment: &Payment) -> impl Future<Output = Debit> + Send;

    fn record_payout(&self, payment: &Payment) -> impl Future<Output = LedgerAnswer> + Send;

    fn confirm_payout(&self, payment: &Payment) -> impl Future<Output = bool> + Send;

    fn reconcile(&self) -> impl Future<Output = Option<Reconciliation>> + Send;

    fn merchant_ledgers(
        &self,
        up_to: i64,
        after: Option<&str>,
    ) -> impl Future<Output = Option<LedgerPage>> + Send;
}

pub trait Bank {
    fn registered_account(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<AccountOnFile, BankNotAnswered>> + Send;

    fn pay(
        &self,
        request_id: &str,
        account: &BankAccount,
        amount: i64,
    ) -> impl Future<Output = PayoutStatus> + Send;
}

pub trait FlowSteps {
    fn requested(&self, payment: &Payment);

    fn refused(&self, request: &NewPayment, refusal: Refusal);

    fn concluded(&self, payment: &Payment);

    fn waiting_for_account(&self, payment: &Payment);

    fn waiting_for_a_valid_account(&self, payment: &Payment);

    fn settlement_started(&self, payment: &Payment);

    fn paid_out(&self, payment: &Payment, payout: PayoutStatus);

    fn settled(&self, payment: &Payment);
}

pub trait PaymentUseCases: Send + Sync + 'static {
    fn request(
        &self,
        requested: NewPayment,
    ) -> impl Future<Output = Result<Payment, PaymentRefused>> + Send;

    fn history(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable(&self) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn reviews(&self) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

    fn retry_review(
        &self,
        id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, ReviewRefused>> + Send;

    fn finish_settlement(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Settled, SettlementRefused>> + Send;

    fn unpaid(&self) -> impl Future<Output = Result<Vec<UnpaidPayment>, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
    ) -> impl Future<Output = Result<Vec<Payout>, StoreFailed>> + Send;

    fn ask_bank_again(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, AskRefused>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<MerchantStanding, MerchantRefused>> + Send;

    fn merchant_changes(
        &self,
        id: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<RecordedChange>, MerchantRefused>> + Send;

    fn received(
        &self,
        filter: &ReceivedFilter,
        page: Page,
    ) -> impl Future<Output = Result<Listed<ReceivedPayment>, StoreFailed>> + Send;

    fn sales(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> impl Future<Output = Result<Sales, StoreFailed>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: Page,
    ) -> impl Future<Output = Result<Listed<MerchantPayout>, StoreFailed>> + Send;

    fn change_merchant(
        &self,
        merchant: Merchant,
        reason: Reason,
    ) -> impl Future<Output = Result<MerchantStanding, MerchantRefused>> + Send;

    fn issue_key(
        &self,
        merchant: &MembershipId,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<(ApiKey, IssuedKey), MerchantRefused>> + Send;

    fn key_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<KeyChange>, StoreFailed>> + Send;

    fn keys(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<IssuedKey, KeyRefused>> + Send;

    fn key_holder(
        &self,
        key: &ApiKey,
    ) -> impl Future<Output = Result<Option<MembershipId>, StoreFailed>> + Send;

    fn open_session(
        &self,
        order: NewSession,
    ) -> impl Future<Output = Result<Checkout, SessionRefused>> + Send;

    fn session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Checkout, SessionRefused>> + Send;

    fn approve_session(
        &self,
        id: &SessionId,
        payer: MembershipId,
    ) -> impl Future<Output = Result<Checkout, ApprovalRefused>> + Send;

    fn payout_stop(&self) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;

    fn merchant_mismatches(
        &self,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn merchant_reconciliation(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn reconcile_merchant_again(
        &self,
        merchant: &MembershipId,
        reason: Reason,
    ) -> impl Future<Output = Result<MerchantReconciliation, ReconcileRefused>> + Send;

    fn reconcile_schedule(
        &self,
    ) -> impl Future<Output = Result<ReconcileSchedule, StoreFailed>> + Send;

    fn change_reconcile_schedule(
        &self,
        every: ReconcileEvery,
        reason: Reason,
    ) -> impl Future<Output = Result<ReconcileSchedule, ScheduleRefused>> + Send;

    fn reconcile_schedule_changes(
        &self,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;

    fn lift_payout_stop(
        &self,
        lifted_by: &str,
        reason: &str,
    ) -> impl Future<Output = Result<PayoutStop, LiftRefused>> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct SweepPolicy {
    pub retry_after: Duration,
    pub attempts: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub reconcile_every: ReconcileEvery,
}

pub trait Store:
    Payments + Merchants + Payouts + PayoutStops + MerchantReconciliations + ApiKeys + Sessions
{
}

impl<T: Payments + Merchants + Payouts + PayoutStops + MerchantReconciliations + ApiKeys + Sessions>
    Store for T
{
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system gives random bytes");
    bytes
}

pub struct PaymentService<S, M, W, B, F> {
    store: S,
    members: M,
    wallet: W,
    bank: B,
    flow: F,
    fee_rate: FeeRate,
    sweep: SweepPolicy,
    reconcile_every: ReconcileEvery,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<S, M, W, B, F> PaymentService<S, M, W, B, F>
where
    S: Store + Sync,
    M: Members + Sync,
    W: Wallet + Sync,
    B: Bank + Sync,
    F: FlowSteps + Sync,
{
    pub fn new(store: S, members: M, wallet: W, bank: B, flow: F, rules: Rules) -> Self {
        Self {
            store,
            members,
            wallet,
            bank,
            flow,
            fee_rate: rules.fee_rate,
            sweep: rules.sweep,
            reconcile_every: rules.reconcile_every,
            #[cfg(feature = "failpoints")]
            failpoints: Default::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn failpoints(&self) -> std::sync::Arc<crate::failpoints::FailPointRegistry> {
        self.failpoints.clone()
    }

    pub async fn given_up(&self) -> Result<i64, StoreFailed> {
        self.store.given_up(self.sweep.attempts).await
    }

    pub async fn sweep(&self) -> Result<(), StoreFailed> {
        let mut swept = Vec::new();
        let mut every_payment_resumed = true;
        loop {
            failpoint!(self, SWEEP_BEFORE_PICK);
            let next = self
                .store
                .sweep_next(self.sweep.retry_after, self.sweep.attempts, &swept)
                .await?;
            failpoint!(self, SWEEP_AFTER_PICK);
            let Some(Swept { payment, attempt }) = next else {
                break;
            };
            swept.push(payment.id);
            match self.resume(&payment).await {
                Ok(Some(concluded)) => info!(
                    payment_id = concluded.id,
                    status = concluded.status.as_str(),
                    "The sweep finished payment {} as {}",
                    concluded.id,
                    concluded.status.as_str()
                ),
                Ok(None) if attempt >= self.sweep.attempts => error!(
                    payment_id = payment.id,
                    debit_request_id = payment.debit_request_id(),
                    "Payment {} stays REQUESTED: money-service did not confirm the debit {} after {} sweeps",
                    payment.id,
                    payment.debit_request_id(),
                    attempt
                ),
                Ok(None) => {}
                Err(StoreFailed) => {
                    every_payment_resumed = false;
                    error!(
                        payment_id = payment.id,
                        debit_request_id = payment.debit_request_id(),
                        "The sweep could not conclude payment {} in sweep {} of {}: the store failed after the debit {} was answered",
                        payment.id,
                        attempt,
                        self.sweep.attempts,
                        payment.debit_request_id()
                    );
                    if attempt >= self.sweep.attempts {
                        error!(
                            payment_id = payment.id,
                            debit_request_id = payment.debit_request_id(),
                            "Payment {} may stay REQUESTED: the store failed in the last of its {} sweeps",
                            payment.id,
                            attempt
                        );
                    }
                }
            }
        }
        if every_payment_resumed {
            Ok(())
        } else {
            Err(StoreFailed)
        }
    }

    pub async fn settle_paid_payments(&self) -> Result<(), RunStopped> {
        if self.store.latest().await?.is_some_and(|stop| stop.active()) {
            return Ok(());
        }
        if self.store.payable().await?.is_empty()
            && !self
                .store
                .merchant_reconciliation(None)
                .await?
                .mismatches
                .iter()
                .any(|mismatch| mismatch.holds_payouts())
        {
            return Ok(());
        }
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Ok(()),
            None => {
                warn!("Settlement pays nothing out in this run, because {RECONCILIATION_UNREAD}");
                return Ok(());
            }
        }
        if self.reconcile_merchants().await?.is_none() {
            warn!(
                "Settlement pays nothing out in this run, because the ledger of each merchant could not be read"
            );
            return Ok(());
        }
        let payable = self.store.payable().await?;
        let mut accounts: HashMap<MembershipId, AccountOnFile> = HashMap::new();
        for payment in payable {
            let merchant = &payment.request.merchant;
            let account = match accounts.get(merchant) {
                Some(account) => account.clone(),
                None => {
                    failpoint!(self, SETTLEMENT_BEFORE_ACCOUNT);
                    let account = self.bank.registered_account(merchant).await;
                    failpoint!(self, SETTLEMENT_AFTER_ACCOUNT);
                    let account = account?;
                    accounts.insert(merchant.clone(), account.clone());
                    account
                }
            };
            match account {
                AccountOnFile::Valid(account) => self.settle(&payment, &account).await?,
                AccountOnFile::Missing => {
                    error!(
                        merchant_id = merchant.as_str(),
                        payment_id = payment.id,
                        "Merchant {} has no bank account, so payment {} stays paid",
                        merchant.as_str(),
                        payment.id
                    );
                    self.store
                        .hold(payment.id, SettlementHold::NoBankAccount)
                        .await?;
                    self.flow.waiting_for_account(&payment);
                }
                AccountOnFile::NotValid(account) => {
                    error!(
                        merchant_id = merchant.as_str(),
                        payment_id = payment.id,
                        bank_name = account.bank_name,
                        "The bank account of merchant {} is not valid, so nothing of payment {} is recorded or sent and it stays paid",
                        merchant.as_str(),
                        payment.id
                    );
                    self.store
                        .hold(payment.id, SettlementHold::BankAccountNotValid)
                        .await?;
                    self.flow.waiting_for_a_valid_account(&payment);
                }
            }
        }
        Ok(())
    }

    pub async fn reconcile_merchants_when_due(
        &self,
    ) -> Result<ScheduledReconciliation, StoreFailed> {
        if !self.store.schedule(self.reconcile_every).await?.due {
            return Ok(ScheduledReconciliation::NotDue);
        }
        Ok(match self.reconcile_merchants().await? {
            Some(_) => ScheduledReconciliation::Reconciled,
            None => ScheduledReconciliation::LedgerNotRead,
        })
    }

    pub async fn reconcile_merchants(&self) -> Result<Option<MerchantReconciliation>, StoreFailed> {
        let payments = self.store.payment_books().await?;
        let mut ledger = LedgerBooks::default();
        let mut after: Option<String> = None;
        loop {
            let Some(page) = self
                .wallet
                .merchant_ledgers(payments.up_to, after.as_deref())
                .await
            else {
                return Ok(None);
            };
            ledger.fee_revenue = page.fee_revenue;
            ledger.merchants.extend(page.merchants);
            match page.next_after {
                Some(next) if after.as_ref() != Some(&next) => after = Some(next),
                Some(_) => return Ok(None),
                None => break,
            }
        }
        let found = mismatches(&payments, &ledger);
        for mismatch in &found {
            let merchant = mismatch
                .merchant
                .map_or_else(|| "the whole ledger".to_owned(), |id| id.to_string());
            error!(
                merchant_id = mismatch.merchant,
                equation = mismatch.equation.as_str(),
                expected = mismatch.expected,
                in_flight = mismatch.in_flight,
                found = mismatch.found,
                "The payments of {} do not reconcile in {}: payment-service expects {} and up to {} more in flight, and finds {}",
                merchant,
                mismatch.equation.as_str(),
                mismatch.expected,
                mismatch.in_flight,
                mismatch.found
            );
        }
        self.store
            .note_reconciliation(payments.up_to, &found)
            .await?;
        Ok(Some(self.store.merchant_reconciliation(None).await?))
    }

    async fn ledger_reconciles(&self) -> Result<Option<bool>, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_RECONCILIATION);
        let reconciliation = self.wallet.reconcile().await;
        failpoint!(self, SETTLEMENT_AFTER_RECONCILIATION);
        let Some(reconciliation) = reconciliation else {
            return Ok(None);
        };
        if reconciliation.balanced() {
            return Ok(Some(true));
        }
        let reason = reconciliation.problem();
        error!(
            "Settlement pays nothing out until an admin lifts the payout stop, because {reason}"
        );
        failpoint!(self, SETTLEMENT_BEFORE_STOP);
        self.store.stop(&reason).await?;
        failpoint!(self, SETTLEMENT_AFTER_STOP);
        Ok(Some(false))
    }

    async fn settle(&self, payment: &Payment, account: &BankAccount) -> Result<(), StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_RECORD);
        let recorded = self.wallet.record_payout(payment).await;
        failpoint!(self, SETTLEMENT_AFTER_RECORD);
        match recorded {
            LedgerAnswer::Recorded => {
                self.store.release(payment.id, &SettlementHold::ALL).await?;
            }
            LedgerAnswer::Refused(hold) => {
                error!(
                    payment_id = payment.id,
                    merchant_id = payment.request.merchant.as_str(),
                    reason = hold.as_str(),
                    "The ledger refused to record the payout of payment {} as sent, for {}, so nothing is sent and it stays paid until the ledger takes it",
                    payment.id,
                    hold.as_str()
                );
                self.store.hold(payment.id, hold).await?;
                return Ok(());
            }
            LedgerAnswer::NotAnswered => {
                warn!(
                    payment_id = payment.id,
                    "The ledger did not record the payout of payment {} as sent, so nothing is sent and the next run asks again",
                    payment.id
                );
                self.store
                    .release(payment.id, &SettlementHold::OF_THE_ACCOUNT)
                    .await?;
                return Ok(());
            }
        }
        self.flow.settlement_started(payment);
        let first = PayoutAttempt {
            payment_id: payment.id,
            attempt: 1,
            account: account.clone(),
        };
        let mut attempt = self.payout_attempt(&first, payment).await?;
        let mut payout = self.pay(&attempt, payment).await?;
        if payout == PayoutStatus::Refused && attempt.account != *account {
            let next = PayoutAttempt {
                payment_id: payment.id,
                attempt: attempt.attempt + 1,
                account: account.clone(),
            };
            attempt = self.payout_attempt(&next, payment).await?;
            payout = self.pay(&attempt, payment).await?;
        }
        self.after_the_bank_answered(payment, payout).await
    }

    async fn after_the_bank_answered(
        &self,
        payment: &Payment,
        payout: PayoutStatus,
    ) -> Result<(), StoreFailed> {
        self.flow.paid_out(payment, payout);
        match payout {
            PayoutStatus::Paid => {
                failpoint!(self, SETTLEMENT_BEFORE_CONFIRM);
                let confirmed = self.wallet.confirm_payout(payment).await;
                failpoint!(self, SETTLEMENT_AFTER_CONFIRM);
                if confirmed {
                    failpoint!(self, SETTLEMENT_BEFORE_SETTLE);
                    let settled = self.store.settle(payment.id).await?;
                    failpoint!(self, SETTLEMENT_AFTER_SETTLE);
                    if settled {
                        self.flow.settled(payment);
                    }
                }
            }
            PayoutStatus::Refused => error!(
                payment_id = payment.id,
                merchant_id = payment.request.merchant.as_str(),
                "The bank refused the payout of payment {} to merchant {}, so it stays paid until the merchant registers another account",
                payment.id,
                payment.request.merchant.as_str()
            ),
            PayoutStatus::Unconfirmed => warn!(
                payment_id = payment.id,
                "The bank did not confirm the payout of payment {}, so the next run asks again",
                payment.id
            ),
        }
        Ok(())
    }

    async fn payout_attempt(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
    ) -> Result<PayoutAttempt, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_ATTEMPT);
        let stored = self
            .store
            .attempt(attempt, &payment.request.merchant, payment.charge.payout)
            .await?;
        failpoint!(self, SETTLEMENT_AFTER_ATTEMPT);
        Ok(stored)
    }

    async fn pay(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
    ) -> Result<PayoutStatus, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_TRANSFER);
        let answer = self
            .bank
            .pay(
                &attempt.request_id(),
                &attempt.account,
                payment.charge.payout,
            )
            .await;
        failpoint!(self, SETTLEMENT_AFTER_TRANSFER);
        if answer != PayoutStatus::Unconfirmed {
            failpoint!(self, SETTLEMENT_BEFORE_ANSWER);
            self.store.answered(attempt, answer).await?;
            failpoint!(self, SETTLEMENT_AFTER_ANSWER);
        }
        Ok(answer)
    }

    async fn resume(&self, payment: &Payment) -> Result<Option<Payment>, StoreFailed> {
        failpoint!(self, PAYMENT_BEFORE_DEBIT);
        let debit = self.wallet.debit(payment).await;
        failpoint!(self, PAYMENT_AFTER_DEBIT);
        let Some(outcome) = debit.concludes() else {
            return Ok(None);
        };
        failpoint!(self, PAYMENT_BEFORE_CONCLUDE);
        let moved = self.store.conclude(payment.id, outcome).await?;
        failpoint!(self, PAYMENT_AFTER_CONCLUDE);
        let concluded = self.store.find(payment.id).await?.ok_or(StoreFailed)?;
        if moved {
            self.flow.concluded(&concluded);
        }
        Ok(Some(concluded))
    }

    async fn claim(&self, requested: &NewPayment) -> Result<Payment, PaymentRefused> {
        let merchant = match self.payee(requested).await? {
            Ok(merchant) => merchant,
            Err(refusal) => {
                self.flow.refused(requested, refusal);
                return Err(PaymentRefused::Refused(refusal));
            }
        };
        let charge = merchant.fee_rate.charge(requested.price);
        failpoint!(self, PAYMENT_BEFORE_CLAIM);
        let claimed = self
            .store
            .claim(requested, merchant.fee_rate, charge)
            .await?;
        failpoint!(self, PAYMENT_AFTER_CLAIM);
        if claimed.stored_by_this_claim {
            self.flow.requested(&claimed.payment);
        }
        Ok(claimed.payment)
    }

    async fn payee(
        &self,
        requested: &NewPayment,
    ) -> Result<Result<Merchant, Refusal>, PaymentRefused> {
        if !self.members.membership(&requested.payer).await?.valid {
            return Ok(Err(Refusal::InvalidPayer));
        }
        let member = self.members.membership(&requested.merchant).await?;
        if !member.valid || !member.corp {
            return Ok(Err(Refusal::InvalidMerchant));
        }
        let merchant = self
            .store
            .enroll(&requested.merchant, self.fee_rate)
            .await?;
        if !merchant.switched_on() {
            return Ok(Err(Refusal::MerchantSuspended));
        }
        Ok(Ok(merchant))
    }

    async fn checkout(&self, session: CheckoutSession) -> Result<Checkout, StoreFailed> {
        let taken_by = self
            .store
            .find_by_request_id(&session.id.request_id())
            .await?;
        Ok(Checkout { session, taken_by })
    }
}

impl<S, M, W, B, F> PaymentUseCases for PaymentService<S, M, W, B, F>
where
    S: Store + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + Send + Sync + 'static,
    B: Bank + Send + Sync + 'static,
    F: FlowSteps + Send + Sync + 'static,
{
    async fn request(&self, requested: NewPayment) -> Result<Payment, PaymentRefused> {
        let payment = match self.store.find_by_request_id(&requested.request_id).await? {
            Some(payment) => payment,
            None => self.claim(&requested).await?,
        };
        if !payment.same_request_as(&requested) {
            return Err(PaymentRefused::RequestIdReused);
        }
        if payment.status != PaymentStatus::Requested {
            return Ok(payment);
        }
        self.resume(&payment)
            .await?
            .ok_or(PaymentRefused::NotConfirmed)
    }

    async fn history(&self, membership_id: &MembershipId) -> Result<Vec<Payment>, StoreFailed> {
        self.store.paid_by(membership_id, HISTORY_SIZE).await
    }

    async fn payable(&self) -> Result<Vec<Payment>, StoreFailed> {
        self.store.payable().await
    }

    async fn reviews(&self) -> Result<Vec<Swept>, StoreFailed> {
        self.store.reviews(self.sweep.attempts).await
    }

    async fn retry_review(&self, id: i64, reason: Reason) -> Result<Payment, ReviewRefused> {
        failpoint!(self, REVIEW_BEFORE_NOTE);
        let noted = self
            .store
            .note_retry(id, self.sweep.attempts, &reason)
            .await?;
        failpoint!(self, REVIEW_AFTER_NOTE);
        let payment = noted.ok_or(ReviewRefused::NotInReview)?;
        info!(
            payment_id = id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member tried payment {id} that waited for review again"
        );
        Ok(self.resume(&payment).await?.unwrap_or(payment))
    }

    async fn finish_settlement(&self, payment_id: i64) -> Result<Settled, SettlementRefused> {
        let paid = self
            .store
            .find(payment_id)
            .await?
            .ok_or(SettlementRefused::PaymentNotFound)?;
        if paid.status == PaymentStatus::Paid
            && !(self.wallet.record_payout(&paid).await == LedgerAnswer::Recorded
                && self.wallet.confirm_payout(&paid).await)
        {
            return Err(SettlementRefused::PayoutNotRecorded);
        }
        let settled_now = self.store.settle(payment_id).await?;
        let payment = self
            .store
            .find(payment_id)
            .await?
            .ok_or(SettlementRefused::PaymentNotFound)?;
        if payment.status != PaymentStatus::Settled {
            return Err(SettlementRefused::PaymentNotPaid);
        }
        Ok(Settled {
            payment,
            already_settled: !settled_now,
        })
    }

    async fn unpaid(&self) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        self.store.unpaid().await
    }

    async fn payouts(&self, status: PayoutStatus) -> Result<Vec<Payout>, StoreFailed> {
        self.store.payouts(status, PAYOUT_LIST_SIZE).await
    }

    async fn ask_bank_again(&self, payout_id: i64, reason: Reason) -> Result<Payout, AskRefused> {
        if self.store.latest().await?.is_some_and(|stop| stop.active()) {
            return Err(AskRefused::PayoutsStopped);
        }
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Err(AskRefused::PayoutsStopped),
            None => return Err(AskRefused::LedgerNotRead),
        }
        failpoint!(self, ASK_BEFORE_NOTE);
        let noted = self.store.note_ask(payout_id, &reason).await?;
        failpoint!(self, ASK_AFTER_NOTE);
        let (attempt, payment) = noted.ok_or(AskRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member asked the bank again about the payout {} of payment {} under the request id {}",
            payout_id,
            payment.id,
            attempt.request_id()
        );
        let answer = self.pay(&attempt, &payment).await?;
        self.after_the_bank_answered(&payment, answer).await?;
        self.store
            .payout(payout_id)
            .await?
            .ok_or(AskRefused::StoreFailed)
    }

    async fn merchant(&self, id: &MembershipId) -> Result<MerchantStanding, MerchantRefused> {
        self.store
            .standing(id)
            .await?
            .ok_or(MerchantRefused::NotFound)
    }

    async fn merchant_changes(
        &self,
        id: &MembershipId,
        page: Page,
    ) -> Result<Listed<RecordedChange>, MerchantRefused> {
        if self.store.merchant(id).await?.is_none() {
            return Err(MerchantRefused::NotFound);
        }
        let found = self
            .store
            .changes_of(id, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn received(
        &self,
        filter: &ReceivedFilter,
        page: Page,
    ) -> Result<Listed<ReceivedPayment>, StoreFailed> {
        let found = self
            .store
            .received(filter, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |received| received.payment.id))
    }

    async fn sales(&self, merchant: &MembershipId, period: Period) -> Result<Sales, StoreFailed> {
        self.store.sales(merchant, period).await
    }

    async fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: Page,
    ) -> Result<Listed<MerchantPayout>, StoreFailed> {
        let found = self
            .store
            .payouts_of(merchant, period, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |payout| payout.id))
    }

    async fn change_merchant(
        &self,
        merchant: Merchant,
        reason: Reason,
    ) -> Result<MerchantStanding, MerchantRefused> {
        if !self.members.membership(&merchant.id).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        let saved = self.store.save_merchant(&merchant, &reason).await?;
        info!(
            merchant_id = saved.id.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            fee_rate_basis_points = saved.fee_rate.basis_points(),
            merchant_status = saved.status.as_str(),
            "A staff member saved the fee rate and the status of merchant {}",
            saved.id.as_str()
        );
        self.store
            .standing(&saved.id)
            .await?
            .ok_or(MerchantRefused::StoreFailed)
    }

    async fn issue_key(
        &self,
        merchant: &MembershipId,
        by: &ChangedBy,
    ) -> Result<(ApiKey, IssuedKey), MerchantRefused> {
        if !self.members.membership(merchant).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        let key = ApiKey::from_random(random::<API_KEY_RANDOM_BYTES>());
        let issued = self
            .store
            .issue(merchant, key.prefix(), &key.digest(), by)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            key_id = issued.id,
            "Merchant {} got the API key {}",
            merchant.as_str(),
            issued.id
        );
        Ok((key, issued))
    }

    async fn keys(&self, merchant: &MembershipId) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.store.keys_of(merchant).await
    }

    async fn key_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> Result<Listed<KeyChange>, StoreFailed> {
        let found = self
            .store
            .key_changes_of(merchant, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> Result<IssuedKey, KeyRefused> {
        let revoked = self
            .store
            .revoke(merchant, key_id, by)
            .await?
            .ok_or(KeyRefused::NotFound)?;
        info!(
            merchant_id = merchant.as_str(),
            key_id,
            "The API key {} of merchant {} is revoked",
            key_id,
            merchant.as_str()
        );
        Ok(revoked)
    }

    async fn key_holder(&self, key: &ApiKey) -> Result<Option<MembershipId>, StoreFailed> {
        self.store.holder(&key.digest()).await
    }

    async fn open_session(&self, order: NewSession) -> Result<Checkout, SessionRefused> {
        let merchant = self.store.enroll(&order.merchant, self.fee_rate).await?;
        if !merchant.switched_on() {
            return Err(SessionRefused::MerchantSuspended);
        }
        let id = SessionId::from_random(random::<SESSION_RANDOM_BYTES>());
        let session = self
            .store
            .open(&id, &order, CheckoutSession::LIFETIME)
            .await?;
        if session.order.price != order.price {
            return Err(SessionRefused::OrderIdReused);
        }
        Ok(self.checkout(session).await?)
    }

    async fn session(&self, id: &SessionId) -> Result<Checkout, SessionRefused> {
        let session = self
            .store
            .session(id)
            .await?
            .ok_or(SessionRefused::NotFound)?;
        Ok(self.checkout(session).await?)
    }

    async fn approve_session(
        &self,
        id: &SessionId,
        payer: MembershipId,
    ) -> Result<Checkout, ApprovalRefused> {
        let session = self
            .store
            .session(id)
            .await?
            .ok_or(ApprovalRefused::NotFound)?;
        let requested = session.payment_by(payer);
        let taken = self.store.find_by_request_id(&requested.request_id).await?;
        if taken.is_none() && session.lapsed {
            return Err(ApprovalRefused::Expired);
        }
        match self.request(requested).await {
            Ok(payment) => Ok(Checkout {
                session,
                taken_by: Some(payment),
            }),
            Err(PaymentRefused::RequestIdReused) => Err(ApprovalRefused::AlreadyApproved),
            Err(refused) => Err(ApprovalRefused::Payment(refused)),
        }
    }

    async fn payout_stop(&self) -> Result<Option<PayoutStop>, StoreFailed> {
        self.store.latest().await
    }

    async fn merchant_mismatches(&self) -> Result<MerchantReconciliation, StoreFailed> {
        self.store.merchant_reconciliation(None).await
    }

    async fn merchant_reconciliation(
        &self,
        merchant: &MembershipId,
    ) -> Result<MerchantReconciliation, StoreFailed> {
        self.store.merchant_reconciliation(Some(merchant)).await
    }

    async fn reconcile_merchant_again(
        &self,
        merchant: &MembershipId,
        reason: Reason,
    ) -> Result<MerchantReconciliation, ReconcileRefused> {
        let before = self.store.merchant_reconciliation(Some(merchant)).await?;
        self.store
            .note_reconcile_again(merchant, before.state().as_str(), &reason)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member reconciles the payments of merchant {} again",
            merchant.as_str()
        );
        self.reconcile_merchants()
            .await?
            .ok_or(ReconcileRefused::LedgerNotRead)?;
        Ok(self.store.merchant_reconciliation(Some(merchant)).await?)
    }

    async fn reconcile_schedule(&self) -> Result<ReconcileSchedule, StoreFailed> {
        self.store.schedule(self.reconcile_every).await
    }

    async fn change_reconcile_schedule(
        &self,
        every: ReconcileEvery,
        reason: Reason,
    ) -> Result<ReconcileSchedule, ScheduleRefused> {
        let changed = self
            .store
            .change_schedule(self.reconcile_every, every, &reason)
            .await?
            .ok_or(ScheduleRefused::Unchanged)?;
        info!(
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            every_seconds = every.seconds(),
            "A staff member changed the schedule of the reconciliation of each merchant to every {} seconds",
            every.seconds()
        );
        Ok(changed)
    }

    async fn reconcile_schedule_changes(&self) -> Result<Vec<ScheduleChange>, StoreFailed> {
        self.store.schedule_changes(SCHEDULE_CHANGE_LIST_SIZE).await
    }

    async fn lift_payout_stop(
        &self,
        lifted_by: &str,
        reason: &str,
    ) -> Result<PayoutStop, LiftRefused> {
        let lifted = self
            .store
            .lift(lifted_by, reason)
            .await?
            .ok_or(LiftRefused::NotStopped)?;
        info!(
            lifted_by,
            "{} lifted the payout stop of {}, so the next settlement run pays out",
            lifted_by,
            lifted.stopped_at.format(&Rfc3339).unwrap_or_default()
        );
        Ok(lifted)
    }
}
