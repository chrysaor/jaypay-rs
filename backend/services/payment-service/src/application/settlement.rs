use std::time::Duration;

use time::OffsetDateTime;
use tracing::{info, warn};

use super::{
    AdoptionUseCases, Adoptions, LiftCommand, LiftRefused, MerchantReconciliations, MoneyLedger,
    MoneyRefusal, PaymentById, PayoutAuthority, PayoutControl, PayoutLimitUseCases, PayoutLimits,
    PayoutPolicy, PayoutStandings, Payouts, ReconcileRefused, ScheduleRefused, SettleAgainRefused,
    StopRefused, StoreFailed, UnpaidPage,
};
use crate::domain::{
    Asked, ControlReceipt, MembershipId, MerchantPayout, MerchantReconciliation, MoneyControl,
    NegativeBalance, OpenPermit, Payment, Payout, PayoutAuthorityNow, PayoutPage, PayoutStatus,
    PayoutsListed, Period, Reason, ReconcileEvery, ReconcileSchedule, ScheduleChange,
    UnpaidOfReason, UnpaidReason,
};

const LEDGER_NOT_READ: &str = "LEDGER_NOT_READ";

pub trait SettlementUseCases: AdoptionUseCases + PayoutLimitUseCases {
    fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> impl Future<Output = Result<ControlReceipt, StopRefused>> + Send;

    fn payout_control_now(
        &self,
    ) -> impl Future<Output = Result<Option<MoneyControl>, StoreFailed>> + Send;

    fn lift_payout_stop(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command: LiftCommand,
    ) -> impl Future<Output = Result<ControlReceipt, LiftRefused>> + Send;

    fn payout_authority(
        &self,
    ) -> impl Future<Output = Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed>> + Send;

    fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<Payment>, i64), StoreFailed>> + Send;

    fn unpaid_by_reason(
        &self,
    ) -> impl Future<Output = Result<Vec<UnpaidOfReason>, StoreFailed>> + Send;

    fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<UnpaidPage, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        page: PayoutPage,
    ) -> impl Future<Output = Result<PayoutsListed<Payout>, StoreFailed>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: PayoutPage,
    ) -> impl Future<Output = Result<PayoutsListed<MerchantPayout>, StoreFailed>> + Send;

    fn negative_balances(
        &self,
    ) -> impl Future<Output = Result<Vec<NegativeBalance>, StoreFailed>> + Send;

    fn merchant_mismatches(
        &self,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn merchant_reconciliation(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, SettleAgainRefused>> + Send;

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

    fn reconcile_schedule_changes_page(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct SettlementRules {
    pub given_up_after: i32,
    pub reconcile_every: ReconcileEvery,
    pub negative_balance_overdue_after: Duration,
    pub payouts: PayoutPolicy,
}

pub struct SettlementService<S, L, B, F> {
    pub(super) store: S,
    pub(super) money: L,
    pub(super) bank: B,
    pub(super) flow: F,
    pub(super) given_up_after: i32,
    pub(super) reconcile_every: ReconcileEvery,
    pub(super) payouts: PayoutPolicy,
    negative_balance_overdue_after: Duration,
    #[cfg(feature = "failpoints")]
    pub(super) failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<S, L, B, F> SettlementService<S, L, B, F> {
    pub fn new(store: S, money: L, bank: B, flow: F, rules: SettlementRules) -> Self {
        Self {
            store,
            money,
            bank,
            flow,
            given_up_after: rules.given_up_after,
            reconcile_every: rules.reconcile_every,
            payouts: rules.payouts,
            negative_balance_overdue_after: rules.negative_balance_overdue_after,
            #[cfg(feature = "failpoints")]
            failpoints: Default::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn failpoints(&self) -> std::sync::Arc<crate::failpoints::FailPointRegistry> {
        self.failpoints.clone()
    }
}

impl<S, L, B, F> SettlementService<S, L, B, F>
where
    S: Payouts + PayoutAuthority + MerchantReconciliations,
{
    pub async fn read_what_the_gauges_show(&self) {
        let _ = self.store.unpaid_by_reason().await;
        let _ = self.store.authority().await;
        let _ = self.store.merchant_reconciliation(None).await;
    }
}

impl<S, L, B, F> SettlementUseCases for SettlementService<S, L, B, F>
where
    S: PaymentById
        + Payouts
        + PayoutAuthority
        + MerchantReconciliations
        + Adoptions
        + PayoutStandings
        + Send
        + Sync
        + 'static,
    L: MoneyLedger + PayoutControl + PayoutLimits + Send + Sync + 'static,
    B: Send + Sync + 'static,
    F: Send + Sync + 'static,
{
    async fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> Result<ControlReceipt, StopRefused> {
        let authority = self.authority_after_its_first_control().await?;
        if authority.adopted().is_none() {
            return Err(StopRefused::ControlNotRead);
        }
        let key = command_key.ok_or(StopRefused::CommandNotNamed)?;
        match self.money.stop(&key, merchant.as_ref(), &reason).await {
            Asked::Answered(receipt) if receipt.outcome == "OPENED" => {
                warn!(
                    merchant_id = merchant.as_ref().map(MembershipId::as_str),
                    staff = reason.staff,
                    block_id = receipt.block_id,
                    "{} stopped payouts in money-service, which opened block {} for it",
                    reason.staff,
                    receipt.block_id
                );
                Ok(receipt)
            }
            Asked::Answered(_) => Err(StopRefused::AlreadyStopped),
            Asked::NotAnswered => Err(StopRefused::ControlNotRead),
            Asked::Refused {
                status,
                error,
                message,
            } => Err(StopRefused::RefusedByMoney(MoneyRefusal {
                status,
                error,
                message,
            })),
        }
    }

    async fn payout_control_now(&self) -> Result<Option<MoneyControl>, StoreFailed> {
        self.control_now().await
    }

    async fn lift_payout_stop(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command: LiftCommand,
    ) -> Result<ControlReceipt, LiftRefused> {
        let authority = self.authority_after_its_first_control().await?;
        if authority.adopted().is_none() {
            return Err(LiftRefused::ControlNotRead);
        }
        let (Some(key), Some(block_id)) = (command.key, command.block_id) else {
            return Err(LiftRefused::CommandNotNamed);
        };
        let control = self
            .control_in_force(&authority)
            .await
            .ok_or(LiftRefused::ControlNotRead)?;
        let Some(block) = control.blocks.iter().find(|block| {
            block.block_id == block_id
                && match &merchant {
                    Some(merchant) => block.of_merchant(merchant),
                    None => block.of_every_merchant(),
                }
        }) else {
            return match self.money.receipt(&key).await {
                Asked::Answered(Some(receipt))
                    if receipt.block_id == block_id && receipt.outcome == "LIFTED" =>
                {
                    Ok(receipt)
                }
                Asked::NotAnswered => Err(LiftRefused::ControlNotRead),
                _ => Err(LiftRefused::NotStopped),
            };
        };
        let seen = match (block.by_staff(), command.seen) {
            (true, None) => return Err(LiftRefused::CommandNotNamed),
            (true, seen) => seen,
            (false, _) => None,
        };
        match self
            .money
            .lift(&key, block_id, seen.as_ref(), &reason)
            .await
        {
            Asked::Answered(receipt) => {
                info!(
                    lifted_by = reason.staff,
                    block_id,
                    cause = receipt.cause,
                    "{} lifted block {} of the payouts in money-service",
                    reason.staff,
                    block_id
                );
                Ok(receipt)
            }
            Asked::NotAnswered => Err(LiftRefused::ControlNotRead),
            Asked::Refused {
                status,
                error,
                message,
            } => Err(LiftRefused::RefusedByMoney(MoneyRefusal {
                status,
                error,
                message,
            })),
        }
    }

    async fn payout_authority(&self) -> Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed> {
        Ok((
            self.store.authority().await?,
            self.store.open_permits().await?,
        ))
    }

    async fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<(Vec<Payment>, i64), StoreFailed> {
        let found = self.store.payable_after(after, limit).await?;
        Ok((found, self.store.payable_count().await?))
    }

    async fn unpaid_by_reason(&self) -> Result<Vec<UnpaidOfReason>, StoreFailed> {
        self.store.unpaid_by_reason().await
    }

    async fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<UnpaidPage, StoreFailed> {
        self.store.unpaid_page(reason, after, limit).await
    }

    async fn payouts(
        &self,
        status: PayoutStatus,
        page: PayoutPage,
    ) -> Result<PayoutsListed<Payout>, StoreFailed> {
        let batches = match page.batches_before() {
            Some(before) => {
                self.store
                    .batch_payouts(status, before, page.one_more())
                    .await?
            }
            None => Vec::new(),
        };
        let room = page.room_after(&batches);
        let of_the_old_sender = if room > 0 {
            self.store
                .payouts(status, page.of_the_old_sender_before(), room)
                .await?
        } else {
            Vec::new()
        };
        Ok(page.cut(batches, of_the_old_sender, |payout| payout.id))
    }

    async fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: PayoutPage,
    ) -> Result<PayoutsListed<MerchantPayout>, StoreFailed> {
        let batches = match page.batches_before() {
            Some(before) => {
                self.store
                    .batch_payouts_of(merchant, period, before, page.one_more())
                    .await?
            }
            None => Vec::new(),
        };
        let room = page.room_after(&batches);
        let of_the_old_sender = if room > 0 {
            self.store
                .payouts_of(merchant, period, page.of_the_old_sender_before(), room)
                .await?
        } else {
            Vec::new()
        };
        Ok(page.cut(batches, of_the_old_sender, |payout| payout.id))
    }

    async fn negative_balances(&self) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.store
            .negative_balances(self.negative_balance_overdue_after)
            .await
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

    async fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> Result<Payment, SettleAgainRefused> {
        let control = self
            .control_now()
            .await?
            .ok_or(SettleAgainRefused::ControlNotRead)?;
        let merchant = self
            .store
            .find(payment_id)
            .await?
            .map(|payment| payment.request.merchant);
        if control.stops_every_merchant()
            || merchant.is_some_and(|merchant| control.stops(&merchant))
        {
            return Err(SettleAgainRefused::PayoutsStopped);
        }
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Err(SettleAgainRefused::PayoutsStopped),
            None => return Err(SettleAgainRefused::LedgerNotRead),
        }
        let payment = self
            .store
            .note_settle_again(payment_id, &reason)
            .await?
            .ok_or(SettleAgainRefused::NotHeld)?;
        info!(
            payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member lets the next payout run take payment {} again after the ledger refused its payout",
            payment_id
        );
        Ok(payment)
    }

    async fn reconcile_merchant_again(
        &self,
        merchant: &MembershipId,
        reason: Reason,
    ) -> Result<MerchantReconciliation, ReconcileRefused> {
        let before = self.store.merchant_reconciliation(Some(merchant)).await?;
        let after = match self.reconcile_merchants().await? {
            Some(_) => Some(self.store.merchant_reconciliation(Some(merchant)).await?),
            None => None,
        };
        let outcome = after
            .as_ref()
            .map_or(LEDGER_NOT_READ, |after| after.state().as_str());
        self.store
            .note_reconcile_again(merchant, before.state().as_str(), outcome, &reason)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            outcome,
            "A staff member reconciled the payments of merchant {} again, with the outcome {}",
            merchant.as_str(),
            outcome
        );
        after.ok_or(ReconcileRefused::LedgerNotRead)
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

    async fn reconcile_schedule_changes_page(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<ScheduleChange>, StoreFailed> {
        self.store.schedule_changes(before, limit).await
    }
}
