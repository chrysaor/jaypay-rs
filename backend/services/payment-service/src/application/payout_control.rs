use time::OffsetDateTime;
use tracing::{error, info, warn};

use super::{
    Adopted, PayoutAuthority, PayoutControl, PayoutFindings, SettlementService, StoreFailed,
};
use crate::domain::{
    Asked, ControlReceipt, ControlSeen, FirstControl, MembershipId, MoneyControl, NewPayoutsHeldBy,
    PayoutAuthorityNow, Reason, ReasonCode, payout_doubt::PayoutsInDoubt,
};

const THIS_SERVICE: &str = "payment-service";

fn by_the_payment_check(note: String, finding: Option<i64>) -> Reason {
    Reason {
        code: ReasonCode::Other,
        note,
        reference: finding.map(|finding| format!("payment-ledger-finding-{finding}")),
        staff: THIS_SERVICE.to_owned(),
    }
}

fn seen_after(seen: ControlSeen, receipt: &ControlReceipt) -> ControlSeen {
    let only_this_command_since =
        receipt.incarnation == seen.incarnation && receipt.revision == seen.revision + 1;
    ControlSeen {
        revision: seen.revision + i64::from(only_this_command_since),
        ..seen
    }
}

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

impl<S, L, B, F> SettlementService<S, L, B, F>
where
    S: PayoutAuthority + PayoutFindings + Sync,
    L: PayoutControl + Sync,
    B: Sync,
    F: Sync,
{
    pub(super) async fn stop_the_merchants_in_doubt(&self) -> Result<PayoutsInDoubt, StoreFailed> {
        let control = self.control_now().await?;
        let in_doubt = self.store.payouts_in_doubt().await?;
        if let Some(control) = control {
            self.match_the_stops(&in_doubt, &control).await;
        }
        Ok(in_doubt)
    }

    async fn match_the_stops(&self, in_doubt: &PayoutsInDoubt, control: &MoneyControl) {
        let mut seen = ControlSeen {
            incarnation: control.incarnation.clone(),
            revision: control.revision,
        };
        for due in in_doubt.stops_due(control) {
            let of = due
                .merchant
                .map_or_else(|| "all".to_owned(), |merchant| merchant.to_string());
            let key = format!("payment-check-stop-{}-{of}", seen.revision);
            let by = by_the_payment_check(
                format!(
                    "Finding {} of the check of the payments against the ledger is open",
                    due.finding
                ),
                Some(due.finding),
            );
            match self
                .money
                .stop_for_the_payment_check(&key, due.merchant, &by)
                .await
            {
                Asked::Answered(receipt) => {
                    warn!(
                        merchant_id = due.merchant,
                        finding_id = due.finding,
                        block_id = receipt.block_id,
                        outcome = receipt.outcome,
                        "The payouts of this merchant, or of every merchant when none is named, are stopped until no open finding of a payout names it"
                    );
                    seen = seen_after(seen, &receipt);
                }
                Asked::Refused { status, error, .. } => warn!(
                    merchant_id = due.merchant,
                    finding_id = due.finding,
                    status,
                    error,
                    "money-service refused to stop a merchant that a finding names, so this run pays it nothing and the next run asks again"
                ),
                Asked::NotAnswered => {
                    warn!(
                        merchant_id = due.merchant,
                        finding_id = due.finding,
                        "money-service did not answer whether it stopped a merchant that a finding names, so this run pays it nothing and the next run asks again"
                    );
                    return;
                }
            }
        }
        for block_id in in_doubt.lifts_due(control) {
            let key = format!("payment-check-lift-{}-{block_id}", seen.revision);
            let by = by_the_payment_check(
                "No open finding of the check of the payments against the ledger names this merchant any more".to_owned(),
                None,
            );
            match self
                .money
                .lift_for_the_payment_check(&key, block_id, &seen, &by)
                .await
            {
                Asked::Answered(receipt) => {
                    info!(
                        block_id,
                        merchant_id = receipt.merchant_id,
                        "The stop of the payment check is lifted, because its findings are resolved or accepted"
                    );
                    seen = seen_after(seen, &receipt);
                }
                Asked::Refused { .. } | Asked::NotAnswered => {
                    warn!(
                        block_id,
                        "money-service did not lift a stop of the payment check, so the next run reads its control and asks again"
                    );
                    return;
                }
            }
        }
    }
}
