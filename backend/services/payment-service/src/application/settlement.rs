use tracing::{info, warn};

use super::{
    AdoptionUseCases, Bank, Encryption, FlowSteps, LiftCommand, LiftRefused, Members, MoneyLedger,
    MoneyRefusal, PaymentService, PayoutBank, PayoutControl, RefundLedger, RepeatedRequests,
    StopRefused, Store, StoreFailed, Wallet, WebhookSender,
};
use crate::domain::{
    Asked, ControlReceipt, MembershipId, MoneyControl, OpenPermit, PayoutAuthorityNow, Reason,
};

pub trait SettlementUseCases: AdoptionUseCases {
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
}

impl<S, M, W, B, F, H, E> SettlementUseCases for PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + MoneyLedger + RefundLedger + PayoutControl + Send + Sync + 'static,
    B: Bank + PayoutBank + Send + Sync + 'static,
    F: FlowSteps + RepeatedRequests + Send + Sync + 'static,
    H: WebhookSender + Send + Sync + 'static,
    E: Encryption + Send + Sync + 'static,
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
}
