use tracing::{error, warn};

use super::{
    Bank, Encryption, FlowSteps, Members, MoneyLedger, PaymentService, PayoutBank, PayoutControl,
    RefundLedger, RepeatedRequests, ScheduledReconciliation, Store, StoreFailed, Wallet,
    WebhookSender,
};
use crate::domain::{LedgerBooks, MerchantReconciliation, mismatches};

impl<S, M, W, B, F, H, E> PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Sync,
    M: Members + Sync,
    W: Wallet + MoneyLedger + RefundLedger + PayoutControl + Sync,
    B: Bank + PayoutBank + Sync,
    F: FlowSteps + RepeatedRequests + Sync,
    H: WebhookSender + Sync,
    E: Encryption + Sync,
{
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
        let payments = self.store.payment_books(self.sweep.attempts).await?;
        let mut ledger = LedgerBooks::default();
        let mut after: Option<String> = None;
        loop {
            let Some(page) = self
                .money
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
                given_up = mismatch.given_up,
                found = mismatch.found,
                "The payments of {} do not reconcile in {}: payment-service expects {} and up to {} more in flight, and finds {}, while payments of {} the sweep gave up on are not in flight",
                merchant,
                mismatch.equation.as_str(),
                mismatch.expected,
                mismatch.in_flight,
                mismatch.found,
                mismatch.given_up
            );
        }
        if !self.store.note_reconciliation(&payments, &found).await? {
            warn!(
                up_to = payments.up_to,
                "A reconciliation of the merchants read the payments before the run stored last, so it wrote nothing"
            );
        }
        Ok(Some(self.store.merchant_reconciliation(None).await?))
    }

    pub(super) async fn ledger_reconciles(&self) -> Result<Option<bool>, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_RECONCILIATION);
        let reconciliation = self.money.reconcile().await;
        failpoint!(self, SETTLEMENT_AFTER_RECONCILIATION);
        let Some(reconciliation) = reconciliation else {
            return Ok(None);
        };
        if reconciliation.balanced() {
            return Ok(Some(true));
        }
        let reason = reconciliation.problem();
        error!(
            "This run pays nothing out, because {reason}. money-service opens its own block for a ledger that does not reconcile"
        );
        Ok(Some(false))
    }
}
