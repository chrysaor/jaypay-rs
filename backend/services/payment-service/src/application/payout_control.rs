use time::OffsetDateTime;
use tracing::{error, info, warn};

use super::{Adopted, PayoutAuthority, PayoutControl, SettlementService, StoreFailed};
use crate::domain::{
    Asked, FirstControl, MembershipId, MoneyControl, NewPayoutsHeldBy, PayoutAuthorityNow,
};

pub(super) struct SendHeld {
    pub(super) by: NewPayoutsHeldBy,
    pub(super) for_every_merchant: bool,
}

impl<S, L, B, F> SettlementService<S, L, B, F>
where
    S: PayoutAuthority + Sync,
    L: PayoutControl + Sync,
    B: Sync,
    F: Sync,
{
    pub async fn authority_after_its_first_control(
        &self,
    ) -> Result<PayoutAuthorityNow, StoreFailed> {
        let now = self.store.authority().await?;
        if let Some(left) = now.left_before_the_handover() {
            let left = left.as_str();
            error!(
                authority = now.state.as_str(),
                left,
                "The database of this service holds payouts of before the handover, for {left}, so nothing new of a payout starts here. This service does not start again on it until 0.21.0 ended the handover"
            );
        }
        if !now.awaits_its_first_control() {
            return Ok(now);
        }
        if let Some(first) = self.first_control().await
            && let Adopted::Now(activation) = self.store.adopt(&first).await?
        {
            info!(
                incarnation = activation.incarnation,
                revision = activation.activation_revision,
                "This service adopted the payout control that money-service enforces since its database was made, so the stops of the payouts are those of money-service from now on"
            );
        }
        let now = self.store.authority().await?;
        if now.awaits_its_first_control() {
            self.store.every_payout_stopped_by_money(true);
        }
        Ok(now)
    }

    async fn first_control(&self) -> Option<FirstControl> {
        match self.money.control().await {
            Asked::Answered(control) => match control.of_a_new_database() {
                Ok(first) => Some(first),
                Err(why) => {
                    let why = why.as_str();
                    error!(
                        incarnation = control.incarnation,
                        enforced = control.enforced,
                        why,
                        "This service never decided a payout, and the payout control that money-service answered is not the one of a new database, for {why}, so it is not adopted and nothing of a payout starts here until the stops are handed over"
                    );
                    None
                }
            },
            Asked::NotAnswered | Asked::Refused { .. } => {
                warn!(
                    "This service never decided a payout, and money-service did not answer its payout control in a form that is read, so no control is adopted and nothing of a payout starts here"
                );
                None
            }
        }
    }

    pub(super) async fn control_now(&self) -> Result<Option<MoneyControl>, StoreFailed> {
        let authority = self.authority_after_its_first_control().await?;
        Ok(self.control_in_force(&authority).await)
    }

    pub async fn watch_the_payout_stops(&self) -> Result<(), StoreFailed> {
        let authority = self.store.authority().await?;
        if let Some(control) = self.control_read(&authority).await {
            self.store
                .every_payout_stopped_by_money(control.stops_every_merchant());
        }
        Ok(())
    }

    pub(super) async fn control_in_force(
        &self,
        authority: &PayoutAuthorityNow,
    ) -> Option<MoneyControl> {
        let control = self.control_read(authority).await;
        self.store.every_payout_stopped_by_money(
            control
                .as_ref()
                .is_none_or(MoneyControl::stops_every_merchant),
        );
        if let Some(read) = &control
            && self.store.blocks_read(read).await.is_err()
        {
            warn!(
                revision = read.revision,
                "The blocks of the merchants that money-service answered were not kept, so the reason of an unpaid payment shows the blocks of the read before until the next one"
            );
        }
        control
    }

    pub(super) async fn control_or_what_holds_the_send(
        &self,
        merchant: &MembershipId,
    ) -> Result<Result<MoneyControl, SendHeld>, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND);
        let authority = self.store.authority().await?;
        let control = self.control_read(&authority).await;
        let held = |by, for_every_merchant| SendHeld {
            by,
            for_every_merchant,
        };
        Ok(
            match (
                NewPayoutsHeldBy::of(control.as_ref(), OffsetDateTime::now_utc()),
                control,
            ) {
                (Some(by), _) => Err(held(by, true)),
                (None, Some(control)) if !control.stops(merchant) => Ok(control),
                (None, _) => Err(held(NewPayoutsHeldBy::Block, false)),
            },
        )
    }

    async fn control_read(&self, authority: &PayoutAuthorityNow) -> Option<MoneyControl> {
        let activation = authority.adopted()?;
        match self.money.control().await {
            Asked::Answered(control) if control.in_force(activation) => Some(control),
            Asked::Answered(control) => {
                error!(
                    incarnation = control.incarnation,
                    enforced = control.enforced,
                    activated_incarnation = activation.incarnation,
                    "money-service answered a payout control that is not the one this service handed its stops over to, or does not enforce it, so nothing new of a payout starts here"
                );
                None
            }
            Asked::NotAnswered | Asked::Refused { .. } => {
                warn!(
                    "money-service did not answer the payout control in a form that is read, so nothing new of a payout starts here"
                );
                None
            }
        }
    }
}
