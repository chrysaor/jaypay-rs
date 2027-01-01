use std::time::{Duration, Instant};

use tracing::{error, info, warn};

use super::{
    Bank, Encryption, FlowSteps, Members, MoneyLedger, PaymentService, PayoutBank, PayoutControl,
    RefundLedger, RepeatedRequests, Store, StoreFailed, Wallet, WebhookSender,
};
use crate::domain::{
    JournalRead, LedgerAnswer, Payment, Posted, QuoteDiscard, ReturnWalkPlace, SettlementHold,
};

const OF_ANOTHER_LEDGER: &str =
    "the incarnation of the ledger is not the one the place in its journal was told with";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LedgerTook {
    ThePayout,
    AnotherQuote,
    Nothing,
    NoAnswer,
}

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
    pub(super) async fn what_the_ledger_took(
        &self,
        payment: &Payment,
        answer: LedgerAnswer,
        in_force: bool,
    ) -> Result<LedgerTook, StoreFailed> {
        match answer {
            LedgerAnswer::Recorded(posted) => {
                if posted == Posted::Before {
                    info!(
                        payment_id = payment.id,
                        "The ledger recorded the payout of payment {} before this request, so whether it is sent is asked of the payout control and of what the bank holds, and not of this answer",
                        payment.id
                    );
                }
                if in_force {
                    return Ok(LedgerTook::ThePayout);
                }
                warn!(
                    payment_id = payment.id,
                    quote = payment.payout_quote(),
                    "The ledger answered about quote {} of the payout of payment {}, which is no longer the quote of that payment, so nothing is sent on this answer and the next run asks about the quote in force",
                    payment.payout_quote(),
                    payment.id
                );
                Ok(LedgerTook::AnotherQuote)
            }
            LedgerAnswer::QuoteStale => self.quote_gone_stale(payment).await,
            LedgerAnswer::Refused(hold) => {
                error!(
                    payment_id = payment.id,
                    merchant_id = payment.request.merchant.as_str(),
                    reason = hold.as_str(),
                    "The ledger refused to record the payout of payment {} as sent, for {}, so nothing is sent and it stays paid until the ledger takes it",
                    payment.id,
                    hold.as_str()
                );
                if !self
                    .store
                    .hold_the_quote(payment.id, payment.payout_quote(), hold)
                    .await?
                {
                    warn!(
                        payment_id = payment.id,
                        quote = payment.payout_quote(),
                        "The refusal of the ledger was about quote {} of the payout of payment {}, which is no longer the quote of that payment, so the payment is not held on it and the next run asks about the quote in force",
                        payment.payout_quote(),
                        payment.id
                    );
                }
                Ok(LedgerTook::Nothing)
            }
            LedgerAnswer::NotAnswered => {
                warn!(
                    payment_id = payment.id,
                    "The ledger did not record the payout of payment {} as sent, so nothing is sent and the next run asks again",
                    payment.id
                );
                Ok(LedgerTook::NoAnswer)
            }
        }
    }

    async fn quote_gone_stale(&self, payment: &Payment) -> Result<LedgerTook, StoreFailed> {
        let quote = payment.payout_quote();
        match self.store.discard_quote(payment.id, quote).await? {
            QuoteDiscard::Discarded => {
                info!(
                    payment_id = payment.id,
                    quote,
                    owed = payment.payout_owed(),
                    "The ledger holds a refund of payment {} that quote {} of its payout left out, so the quote is dropped, nothing is sent, and a later run starts the payout again with what is owed then",
                    payment.id,
                    quote
                );
                Ok(LedgerTook::AnotherQuote)
            }
            QuoteDiscard::Replaced => {
                info!(
                    payment_id = payment.id,
                    quote,
                    "The ledger answered that quote {} of the payout of payment {} is stale, and the payment holds another quote by now, so this answer changes nothing",
                    quote,
                    payment.id
                );
                Ok(LedgerTook::AnotherQuote)
            }
            QuoteDiscard::Kept => {
                error!(
                    payment_id = payment.id,
                    quote,
                    "The ledger answered that quote {} of the payout of payment {} is stale, although the ledger recorded that payout, the bank was asked for it, a refund after the payout counts on it or the quote before it was dropped for the same amount, so the quote is kept, nothing is sent, and a person looks",
                    quote,
                    payment.id
                );
                self.store
                    .hold_the_quote(payment.id, quote, SettlementHold::LedgerRefused)
                    .await?;
                Ok(LedgerTook::Nothing)
            }
        }
    }

    pub(super) async fn read_the_returns_the_journal_tells(
        &self,
        remaining: &mut Duration,
    ) -> Result<(), StoreFailed> {
        while !remaining.is_zero() {
            let started = Instant::now();
            let goes_on = self.read_a_page_of_returns().await?;
            *remaining = remaining.saturating_sub(started.elapsed());
            if !goes_on {
                break;
            }
        }
        Ok(())
    }

    async fn read_a_page_of_returns(&self) -> Result<bool, StoreFailed> {
        let place = self.store.return_walk_place().await?;
        let read = self
            .money
            .returns_told(place.after.as_deref(), place.until.as_deref())
            .await;
        let told = match read {
            JournalRead::Told(told) if place.is_of_another_ledger(told.incarnation.as_ref()) => {
                return self
                    .read_the_returns_from_the_start(&place, OF_ANOTHER_LEDGER)
                    .await;
            }
            JournalRead::Told(told) => told,
            JournalRead::WentBack(why) => {
                return self.read_the_returns_from_the_start(&place, &why).await;
            }
            JournalRead::NotRead(why) => {
                self.store.hold_the_return_walk(&place, &why).await?;
                warn!(
                    why,
                    "Settlement did not read what the journal of the ledger tells of returned payouts in this run, so the next run reads from the same place and a payout that settled is asked about only after its return is read"
                );
                return Ok(false);
            }
        };
        failpoint!(self, SETTLEMENT_BEFORE_RETURNS_TOLD);
        let moved = self.store.keep_the_returns_told(&place, &told).await?;
        failpoint!(self, SETTLEMENT_AFTER_RETURNS_TOLD);
        Ok(moved && told.next.is_some())
    }

    async fn read_the_returns_from_the_start(
        &self,
        place: &ReturnWalkPlace,
        why: &str,
    ) -> Result<bool, StoreFailed> {
        self.store.give_up_the_return_walk_place(place, why).await?;
        warn!(
            why,
            "The ledger went back, so the place settlement kept in its journal is given up for good and the next run reads the returns of payouts from the first entry"
        );
        Ok(false)
    }
}
