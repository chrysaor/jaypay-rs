use std::{collections::HashMap, time::Duration};
use time::format_description::well_known::Rfc3339;

use tracing::{error, info, warn};

use crate::domain::{
    BankAccount, Charge, Debit, FeeRate, Membership, MembershipId, Merchant, NewPayment, Payment,
    PaymentStatus, PayoutAttempt, PayoutStatus, PayoutStop, RECONCILIATION_UNREAD, Reconciliation,
    Refusal, RequestId,
};

pub const HISTORY_SIZE: i64 = 50;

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

    fn sweep(
        &self,
        retry_after: Duration,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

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
    ) -> impl Future<Output = Result<PayoutAttempt, StoreFailed>> + Send;

    fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: PayoutStatus,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;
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

pub trait Members {
    fn membership(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Membership, MembershipNotConfirmed>> + Send;
}

pub trait Wallet {
    fn debit(&self, payment: &Payment) -> impl Future<Output = Debit> + Send;

    fn record_payout(&self, payment: &Payment) -> impl Future<Output = bool> + Send;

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
    ) -> impl Future<Output = PayoutStatus> + Send;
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

    fn finish_settlement(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Settled, SettlementRefused>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Merchant, MerchantRefused>> + Send;

    fn change_merchant(
        &self,
        merchant: Merchant,
    ) -> impl Future<Output = Result<Merchant, MerchantRefused>> + Send;

    fn payout_stop(&self) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;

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

pub trait Store: Payments + Merchants + Payouts + PayoutStops {}

impl<T: Payments + Merchants + Payouts + PayoutStops> Store for T {}

pub struct PaymentService<S, M, W, B, F> {
    store: S,
    members: M,
    wallet: W,
    bank: B,
    flow: F,
    fee_rate: FeeRate,
    sweep: SweepPolicy,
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
        }
    }

    pub async fn sweep(&self) -> Result<(), StoreFailed> {
        for swept in self
            .store
            .sweep(self.sweep.retry_after, self.sweep.attempts)
            .await?
        {
            let payment = swept.payment;
            match self.resume(&payment).await? {
                Some(concluded) => info!(
                    payment_id = concluded.id,
                    status = concluded.status.as_str(),
                    "The sweep finished payment {} as {}",
                    concluded.id,
                    concluded.status.as_str()
                ),
                None if swept.attempt >= self.sweep.attempts => error!(
                    payment_id = payment.id,
                    debit_request_id = payment.debit_request_id(),
                    "Payment {} stays REQUESTED: money-service did not confirm the debit {} after {} sweeps",
                    payment.id,
                    payment.debit_request_id(),
                    swept.attempt
                ),
                None => {}
            }
        }
        Ok(())
    }

    pub async fn settle_paid_payments(&self) -> Result<(), RunStopped> {
        if self.store.latest().await?.is_some_and(|stop| stop.active()) {
            return Ok(());
        }
        let payable = self.store.payable().await?;
        if payable.is_empty() {
            return Ok(());
        }
        let Some(reconciliation) = self.wallet.reconcile().await else {
            warn!("Settlement pays nothing out in this run, because {RECONCILIATION_UNREAD}");
            return Ok(());
        };
        if !reconciliation.balanced() {
            let reason = reconciliation.problem();
            error!(
                "Settlement pays nothing out until an admin lifts the payout stop, because {reason}"
            );
            self.store.stop(&reason).await?;
            return Ok(());
        }
        let mut accounts: HashMap<MembershipId, Option<BankAccount>> = HashMap::new();
        for payment in payable {
            let merchant = &payment.request.merchant;
            let account = match accounts.get(merchant) {
                Some(account) => account.clone(),
                None => {
                    let account = self.bank.registered_account(merchant).await?;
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
                    self.flow.waiting_for_account(&payment);
                }
            }
        }
        Ok(())
    }

    async fn settle(&self, payment: &Payment, account: &BankAccount) -> Result<(), StoreFailed> {
        if !self.wallet.record_payout(payment).await {
            warn!(
                payment_id = payment.id,
                "The ledger did not record the payout of payment {} as sent, so nothing is sent and the next run asks again",
                payment.id
            );
            return Ok(());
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
        self.flow.paid_out(payment, payout);
        match payout {
            PayoutStatus::Paid => {
                if self.wallet.confirm_payout(payment).await
                    && self.store.settle(payment.id).await?
                {
                    self.flow.settled(payment);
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
        self.store
            .attempt(attempt, &payment.request.merchant, payment.charge.payout)
            .await
    }

    async fn pay(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
    ) -> Result<PayoutStatus, StoreFailed> {
        let answer = self
            .bank
            .pay(
                &attempt.request_id(),
                &attempt.account,
                payment.charge.payout,
            )
            .await;
        if answer != PayoutStatus::Unconfirmed {
            self.store.answered(attempt, answer).await?;
        }
        Ok(answer)
    }

    async fn resume(&self, payment: &Payment) -> Result<Option<Payment>, StoreFailed> {
        let Some(outcome) = self.wallet.debit(payment).await.concludes() else {
            return Ok(None);
        };
        let moved = self.store.conclude(payment.id, outcome).await?;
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
        let claimed = self
            .store
            .claim(requested, merchant.fee_rate, charge)
            .await?;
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

    async fn finish_settlement(&self, payment_id: i64) -> Result<Settled, SettlementRefused> {
        let paid = self
            .store
            .find(payment_id)
            .await?
            .ok_or(SettlementRefused::PaymentNotFound)?;
        if paid.status == PaymentStatus::Paid
            && !(self.wallet.record_payout(&paid).await && self.wallet.confirm_payout(&paid).await)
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
