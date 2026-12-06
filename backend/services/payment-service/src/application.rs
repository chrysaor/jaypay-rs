use std::{collections::HashMap, time::Duration};
use time::format_description::well_known::Rfc3339;

use tracing::{error, info, warn};

use crate::domain::{
    API_KEY_RANDOM_BYTES, ApiKey, BankAccount, BankAnswer, Charge, Checkout, CheckoutSession,
    Debit, FeeRate, IssuedKey, KeyDigest, LedgerAnswer, Membership, MembershipId, Merchant,
    NewPayment, NewSession, Payment, PaymentStatus, Payout, PayoutAttempt, PayoutStatus,
    PayoutStop, PayoutsToHandle, RECONCILIATION_UNREAD, Reason, Reconciliation, Refusal, RequestId,
    SESSION_RANDOM_BYTES, SessionId, SettlementHold, UnpaidPayment,
};

pub const HISTORY_SIZE: i64 = 50;
pub const PAYOUT_LIST_SIZE: i64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionRefused {
    NotWaiting,
    NotHeld,
    PayoutsStopped,
    LedgerNotRead,
    BankAnswered,
    StoreFailed,
}

impl From<StoreFailed> for ActionRefused {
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
    ) -> impl Future<Output = Result<Payment, StoreFailed>> + Send;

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
    ) -> impl Future<Output = Result<Merchant, StoreFailed>> + Send;
}

pub trait Payouts {
    fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Result<(PayoutAttempt, PayoutStatus), StoreFailed>> + Send;

    fn last_attempt(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Option<(PayoutAttempt, PayoutStatus)>, StoreFailed>> + Send;

    fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
        review_after: Duration,
    ) -> impl Future<Output = Result<PayoutStatus, StoreFailed>> + Send;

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

    fn to_handle(
        &self,
        processing_alert: Duration,
    ) -> impl Future<Output = Result<Vec<PayoutsToHandle>, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payout>, StoreFailed>> + Send;

    fn payout(&self, id: i64) -> impl Future<Output = Result<Option<Payout>, StoreFailed>> + Send;

    fn note_ask(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<(PayoutAttempt, Payment)>, StoreFailed>> + Send;

    fn note_new_attempt(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<(i64, PayoutAttempt, Payment)>, StoreFailed>> + Send;

    fn acknowledge(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn close(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn note_settle_again(
        &self,
        payment_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;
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
    ) -> impl Future<Output = Result<IssuedKey, StoreFailed>> + Send;

    fn keys_of(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
    ) -> impl Future<Output = Result<Option<IssuedKey>, StoreFailed>> + Send;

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
}

pub trait Bank {
    fn registered_account(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Option<BankAccount>, BankNotAnswered>> + Send;

    fn pay(
        &self,
        request_id: &str,
        account: &BankAccount,
        amount: i64,
    ) -> impl Future<Output = BankAnswer> + Send;

    fn inquire(&self, request_id: &str) -> impl Future<Output = BankAnswer> + Send;
}

pub trait FlowSteps {
    fn requested(&self, payment: &Payment);

    fn refused(&self, request: &NewPayment, refusal: Refusal);

    fn concluded(&self, payment: &Payment);

    fn waiting_for_account(&self, payment: &Payment);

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
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn send_new_attempt(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn acknowledge(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn close_payout(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, ActionRefused>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Merchant, MerchantRefused>> + Send;

    fn change_merchant(
        &self,
        merchant: Merchant,
    ) -> impl Future<Output = Result<Merchant, MerchantRefused>> + Send;

    fn issue_key(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<(ApiKey, IssuedKey), MerchantRefused>> + Send;

    fn keys(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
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

    fn lift_payout_stop(
        &self,
        lifted_by: &str,
        reason: &str,
    ) -> impl Future<Output = Result<PayoutStop, LiftRefused>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutPolicy {
    pub processing_alert: Duration,
    pub review_after: Duration,
}

impl Default for PayoutPolicy {
    fn default() -> Self {
        Self {
            processing_alert: Duration::from_secs(3600),
            review_after: Duration::from_secs(3600),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SweepPolicy {
    pub retry_after: Duration,
    pub attempts: i32,
}

pub trait Store: Payments + Merchants + Payouts + PayoutStops + ApiKeys + Sessions {}

impl<T: Payments + Merchants + Payouts + PayoutStops + ApiKeys + Sessions> Store for T {}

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
    payouts: PayoutPolicy,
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
    pub fn new(
        store: S,
        members: M,
        wallet: W,
        bank: B,
        flow: F,
        fee_rate: FeeRate,
        sweep: SweepPolicy,
    ) -> Self {
        Self {
            store,
            members,
            wallet,
            bank,
            flow,
            fee_rate,
            sweep,
            payouts: PayoutPolicy::default(),
            #[cfg(feature = "failpoints")]
            failpoints: Default::default(),
        }
    }

    pub fn with_payouts(self, payouts: PayoutPolicy) -> Self {
        Self { payouts, ..self }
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
        let payable = self.store.payable().await?;
        if payable.is_empty() {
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
        let mut accounts: HashMap<MembershipId, Option<BankAccount>> = HashMap::new();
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
                Some(account) => self.settle(&payment, &account).await?,
                None => {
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
            }
        }
        Ok(())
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
                    .release(payment.id, &[SettlementHold::NoBankAccount])
                    .await?;
                return Ok(());
            }
        }
        self.flow.settlement_started(payment);
        let status = match self.store.last_attempt(payment.id).await? {
            None => self.send_attempt(payment, 1, account).await?,
            Some((attempt, status)) => self.carry_on(payment, attempt, status, account).await?,
        };
        self.after_the_bank_answered(payment, status).await
    }

    async fn carry_on(
        &self,
        payment: &Payment,
        attempt: PayoutAttempt,
        status: PayoutStatus,
        account: &BankAccount,
    ) -> Result<PayoutStatus, StoreFailed> {
        let status = if status.open() {
            self.inquire(&attempt, payment, true).await?
        } else {
            status
        };
        let replaced = match status {
            PayoutStatus::Refused => attempt.account != *account,
            status => status.allows_a_new_attempt(),
        };
        if replaced {
            return self
                .send_attempt(payment, attempt.attempt + 1, account)
                .await;
        }
        Ok(status)
    }

    async fn send_attempt(
        &self,
        payment: &Payment,
        number: i32,
        account: &BankAccount,
    ) -> Result<PayoutStatus, StoreFailed> {
        let wanted = PayoutAttempt {
            payment_id: payment.id,
            attempt: number,
            account: account.clone(),
        };
        failpoint!(self, SETTLEMENT_BEFORE_ATTEMPT);
        let (attempt, status) = self
            .store
            .attempt(&wanted, &payment.request.merchant, payment.charge.payout)
            .await?;
        failpoint!(self, SETTLEMENT_AFTER_ATTEMPT);
        if status == PayoutStatus::Unconfirmed {
            return self.pay(&attempt, payment).await;
        }
        Ok(status)
    }

    async fn inquire(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
        may_send: bool,
    ) -> Result<PayoutStatus, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_INQUIRY);
        let answer = self.bank.inquire(&attempt.request_id()).await;
        failpoint!(self, SETTLEMENT_AFTER_INQUIRY);
        if answer == BankAnswer::NoTransfer && may_send {
            return self.pay(attempt, payment).await;
        }
        self.record(attempt, &answer).await
    }

    async fn record(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
    ) -> Result<PayoutStatus, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_ANSWER);
        let status = self
            .store
            .answered(attempt, answer, self.payouts.review_after)
            .await?;
        failpoint!(self, SETTLEMENT_AFTER_ANSWER);
        Ok(status)
    }

    async fn after_the_bank_answered(
        &self,
        payment: &Payment,
        payout: PayoutStatus,
    ) -> Result<(), StoreFailed> {
        self.flow.paid_out(payment, payout);
        match payout {
            status if status.moved_money() => {
                if status == PayoutStatus::PaidDespiteRefusal {
                    error!(
                        payment_id = payment.id,
                        merchant_id = payment.request.merchant.as_str(),
                        "The bank refused the payout of payment {} to merchant {} but its money moved, so it is settled, never sent again and listed until a person acknowledges it",
                        payment.id,
                        payment.request.merchant.as_str()
                    );
                }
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
                "The bank refused the payout of payment {} to merchant {}, so it stays paid until the merchant registers another account or a person sends a new attempt",
                payment.id,
                payment.request.merchant.as_str()
            ),
            PayoutStatus::Processing => warn!(
                payment_id = payment.id,
                "The bank still processes the payout of payment {}, so the next run asks again",
                payment.id
            ),
            PayoutStatus::NeedsReview => error!(
                payment_id = payment.id,
                "Nobody could ask the bank about the payout of payment {} for too long, so it needs review and the next run asks again",
                payment.id
            ),
            PayoutStatus::NotSent | PayoutStatus::ClosedAsNotPaid => warn!(
                payment_id = payment.id,
                "The bank never received the payout of payment {}, so the next run sends a new attempt",
                payment.id
            ),
            _ => warn!(
                payment_id = payment.id,
                "The bank did not confirm the payout of payment {}, so the next run asks again",
                payment.id
            ),
        }
        Ok(())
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
        if answer.status().is_none() {
            return Ok(PayoutStatus::Unconfirmed);
        }
        self.record(attempt, &answer).await
    }

    async fn payouts_may_move(&self) -> Result<(), ActionRefused> {
        if self.store.latest().await?.is_some_and(|stop| stop.active()) {
            return Err(ActionRefused::PayoutsStopped);
        }
        match self.ledger_reconciles().await? {
            Some(true) => Ok(()),
            Some(false) => Err(ActionRefused::PayoutsStopped),
            None => Err(ActionRefused::LedgerNotRead),
        }
    }

    async fn payout_now(&self, payout_id: i64) -> Result<Payout, ActionRefused> {
        self.store
            .payout(payout_id)
            .await?
            .ok_or(ActionRefused::StoreFailed)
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
        if claimed.same_request_as(requested) {
            self.flow.requested(&claimed);
        }
        Ok(claimed)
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
        let unpaid = self.store.unpaid().await?;
        self.store.to_handle(self.payouts.processing_alert).await?;
        Ok(unpaid)
    }

    async fn payouts(&self, status: PayoutStatus) -> Result<Vec<Payout>, StoreFailed> {
        self.store.payouts(status, PAYOUT_LIST_SIZE).await
    }

    async fn ask_bank_again(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        self.payouts_may_move().await?;
        failpoint!(self, ASK_BEFORE_NOTE);
        let noted = self.store.note_ask(payout_id, &reason).await?;
        failpoint!(self, ASK_AFTER_NOTE);
        let (attempt, payment) = noted.ok_or(ActionRefused::NotWaiting)?;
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
        let status = self.inquire(&attempt, &payment, false).await?;
        self.after_the_bank_answered(&payment, status).await?;
        self.payout_now(payout_id).await
    }

    async fn send_new_attempt(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        self.payouts_may_move().await?;
        failpoint!(self, ACTION_BEFORE_NOTE);
        let noted = self.store.note_new_attempt(payout_id, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let (new_payout, attempt, payment) = noted.ok_or(ActionRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member sent attempt {} of the payout of payment {} after the bank refused the payout {}",
            attempt.attempt,
            payment.id,
            payout_id
        );
        let status = self.pay(&attempt, &payment).await?;
        self.after_the_bank_answered(&payment, status).await?;
        self.payout_now(new_payout).await
    }

    async fn acknowledge(&self, payout_id: i64, reason: Reason) -> Result<Payout, ActionRefused> {
        failpoint!(self, ACTION_BEFORE_NOTE);
        let acknowledged = self.store.acknowledge(payout_id, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        if !acknowledged {
            return Err(ActionRefused::NotWaiting);
        }
        info!(
            payout_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member acknowledged the payout {} that the bank refused although its money moved",
            payout_id
        );
        self.payout_now(payout_id).await
    }

    async fn close_payout(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        let payout = self
            .store
            .payout(payout_id)
            .await?
            .filter(|payout| payout.status == PayoutStatus::NeedsReview && payout.last_attempt)
            .ok_or(ActionRefused::NotWaiting)?;
        failpoint!(self, SETTLEMENT_BEFORE_INQUIRY);
        let answer = self.bank.inquire(&payout.attempt.request_id()).await;
        failpoint!(self, SETTLEMENT_AFTER_INQUIRY);
        if answer != BankAnswer::NotAnswered {
            let status = self.record(&payout.attempt, &answer).await?;
            if let Some(payment) = self.store.find(payout.attempt.payment_id).await? {
                self.after_the_bank_answered(&payment, status).await?;
            }
            return Err(ActionRefused::BankAnswered);
        }
        failpoint!(self, ACTION_BEFORE_NOTE);
        let closed = self.store.close(payout_id, closed_as, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let payment = closed.ok_or(ActionRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member closed the payout {} of payment {} as {}",
            payout_id,
            payment.id,
            closed_as.as_str()
        );
        self.after_the_bank_answered(&payment, closed_as).await?;
        self.payout_now(payout_id).await
    }

    async fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> Result<Payment, ActionRefused> {
        self.payouts_may_move().await?;
        failpoint!(self, ACTION_BEFORE_NOTE);
        let noted = self.store.note_settle_again(payment_id, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let payment = noted.ok_or(ActionRefused::NotHeld)?;
        info!(
            payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member settles payment {} again after the ledger refused its payout",
            payment_id
        );
        match self
            .bank
            .registered_account(&payment.request.merchant)
            .await
        {
            Ok(Some(account)) => self.settle(&payment, &account).await?,
            Ok(None) => {
                self.store
                    .hold(payment.id, SettlementHold::NoBankAccount)
                    .await?
            }
            Err(BankNotAnswered) => {}
        }
        self.store
            .find(payment_id)
            .await?
            .ok_or(ActionRefused::StoreFailed)
    }

    async fn merchant(&self, id: &MembershipId) -> Result<Merchant, MerchantRefused> {
        self.store
            .merchant(id)
            .await?
            .ok_or(MerchantRefused::NotFound)
    }

    async fn change_merchant(&self, merchant: Merchant) -> Result<Merchant, MerchantRefused> {
        if !self.members.membership(&merchant.id).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        Ok(self.store.save_merchant(&merchant).await?)
    }

    async fn issue_key(
        &self,
        merchant: &MembershipId,
    ) -> Result<(ApiKey, IssuedKey), MerchantRefused> {
        if !self.members.membership(merchant).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        let key = ApiKey::from_random(random::<API_KEY_RANDOM_BYTES>());
        let issued = self
            .store
            .issue(merchant, key.prefix(), &key.digest())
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

    async fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
    ) -> Result<IssuedKey, KeyRefused> {
        let revoked = self
            .store
            .revoke(merchant, key_id)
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
