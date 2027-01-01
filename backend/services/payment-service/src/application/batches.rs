use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use jaypay_business_zone::BusinessZone;
use time::{Date, OffsetDateTime};
use tracing::{error, info, warn};

use super::{
    BankNotAnswered, FlowSteps, MerchantReconciliations, MoneyLedger, PayoutAuthority, PayoutBank,
    PayoutControl, PayoutFindings, Payouts, SettlementRun, SettlementService, StoreFailed,
    ledger_answers::LedgerTook,
};
use crate::domain::{
    LedgerAnswer, MembershipId, MoneyControl, Payment, PayoutAccountId, PayoutStatus,
    RECONCILIATION_UNREAD,
    payout_batch::{
        ACCOUNT_NOT_ANSWERED, ACCOUNT_NOT_REGISTERED, BALANCE_NEGATIVE, BLOCKED, BatchAnswer,
        BatchAsked, BatchFollowed, BatchKept, BatchOutcome, BatchStage, BatchTold, BatchWait,
        HOLIDAYS_NOT_LISTED, LEDGER_NOT_ANSWERED, MerchantDue, OPEN_BATCH, PAYOUTS_NOT_RECORDED,
        PageSettled, PayoutBatch, QuotedForBatch,
    },
    payout_day::payout_day_at,
    payout_doubt::PayoutsInDoubt,
};

pub trait HeldRun {
    fn goes_on(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn recorded_payouts(&self, payouts: usize);
}

pub trait PayoutBatches {
    fn now(&self) -> impl Future<Output = Result<OffsetDateTime, StoreFailed>> + Send;

    fn merchants_due(
        &self,
        payout_day: Date,
        zone: &BusinessZone,
    ) -> impl Future<Output = Result<Vec<MerchantDue>, StoreFailed>> + Send;

    fn due_of(
        &self,
        merchant: &MembershipId,
        payout_day: Date,
        zone: &BusinessZone,
    ) -> impl Future<Output = Result<Option<MerchantDue>, StoreFailed>> + Send;

    fn payouts_to_ask_again(
        &self,
        merchant: &MembershipId,
        after: i64,
        limit: u16,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn quote_for_a_batch(
        &self,
        merchant: &MembershipId,
        payout_day: Date,
        zone: &BusinessZone,
        limit: u16,
    ) -> impl Future<Output = Result<QuotedForBatch, StoreFailed>> + Send;

    fn note_what_the_ledger_took(
        &self,
        permits: &[i64],
        recorded: &[&Payment],
    ) -> impl Future<Output = Result<HashSet<i64>, StoreFailed>> + Send;

    fn payouts_without_an_answer(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn keep_batch(
        &self,
        batch: &PayoutBatch,
    ) -> impl Future<Output = Result<BatchKept, StoreFailed>> + Send;

    fn link_payments(
        &self,
        batch: &PayoutBatch,
        payments: &[i64],
    ) -> impl Future<Output = Result<Option<Vec<Payment>>, StoreFailed>> + Send;

    fn linked_whole(
        &self,
        batch: &PayoutBatch,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn settle_what_the_offset_took_whole(
        &self,
        payment: i64,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn settle_payments(
        &self,
        batch: &PayoutBatch,
        limit: u16,
    ) -> impl Future<Output = Result<PageSettled, StoreFailed>> + Send;

    fn any_batch(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn batches_to_follow(
        &self,
    ) -> impl Future<Output = Result<Vec<BatchFollowed>, StoreFailed>> + Send;

    fn conclude_batch(
        &self,
        batch: &PayoutBatch,
        outcome: BatchOutcome,
    ) -> impl Future<Output = Result<BatchKept, StoreFailed>> + Send;

    fn note_return(
        &self,
        batch: &PayoutBatch,
        transaction_number: i64,
        return_number: i64,
    ) -> impl Future<Output = Result<BatchKept, StoreFailed>> + Send;

    fn keep_waiting(
        &self,
        merchant: &MembershipId,
        wait: &BatchWait,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn stop_waiting(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn only_these_wait(
        &self,
        merchants: &[MerchantDue],
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn a_merchant_is_held(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

struct PayoutDay<'a, R> {
    day: Date,
    zone: &'a BusinessZone,
    control: MoneyControl,
    in_doubt: &'a PayoutsInDoubt,
    run: &'a R,
}

#[derive(Default)]
struct Silence {
    of_the_bank: Duration,
    of_the_ledger: Duration,
    of_the_accounts: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Went {
    On,
    WithoutTheLedger,
    WithoutTheAccount,
    Stopped,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Followed {
    Told,
    MoreToSettle,
    NotAnswered,
    Stopped,
}

impl<S, L, B, F> SettlementService<S, L, B, F>
where
    S: Payouts + PayoutBatches + PayoutAuthority + PayoutFindings + MerchantReconciliations + Sync,
    L: MoneyLedger + PayoutControl + Sync,
    B: PayoutBank + Sync,
    F: FlowSteps + Sync,
{
    pub async fn pay_merchants_by_batch(
        &self,
        zone: &BusinessZone,
        run: &(impl HeldRun + Sync),
    ) -> Result<SettlementRun, StoreFailed> {
        let mut silence = Silence::default();
        let in_doubt = self.stop_the_merchants_in_doubt().await?;
        if !self.follow_batches(&in_doubt, run, &mut silence).await? {
            return Ok(SettlementRun::Stopped);
        }
        let paid = self.pay_the_day(zone, &in_doubt, run, &mut silence).await?;
        let quiet = matches!(
            paid,
            SettlementRun::NothingToPay | SettlementRun::NotAPayoutTime | SettlementRun::PaidOut
        );
        Ok(if quiet && self.store.return_walk_is_held().await? {
            SettlementRun::ReturnsUnread
        } else if quiet && self.silent_for_too_long(&silence) {
            SettlementRun::PayoutsLeftToALaterRun
        } else {
            paid
        })
    }

    fn silent_for_too_long(&self, silence: &Silence) -> bool {
        silence.of_the_bank >= self.payouts.unanswered_inquiries
            || silence.of_the_ledger >= self.payouts.unanswered_confirmations
    }

    async fn pay_the_day(
        &self,
        zone: &BusinessZone,
        in_doubt: &PayoutsInDoubt,
        run: &(impl HeldRun + Sync),
        silence: &mut Silence,
    ) -> Result<SettlementRun, StoreFailed> {
        let now = self.store.now().await?;
        let day = match payout_day_at(zone, now) {
            Ok(Some(day)) => day,
            Ok(None) => return Ok(SettlementRun::NotAPayoutTime),
            Err(missing) => {
                error!(
                    year = missing.year,
                    "The bank holidays of {} are not listed in this release, so no merchant is paid until a release lists them",
                    missing.year
                );
                if let Some(today) = zone.day_of(now) {
                    let due = self.store.merchants_due(today, zone).await?;
                    self.store.only_these_wait(&due).await?;
                    for of in &due {
                        self.waits(of, HOLIDAYS_NOT_LISTED).await?;
                    }
                }
                return Ok(SettlementRun::HolidaysNotListed);
            }
        };
        let Some(control) = self.control_now().await? else {
            return Ok(SettlementRun::ControlUnread);
        };
        if control.stops_every_merchant() || in_doubt.of_every_merchant() {
            return Ok(SettlementRun::PayoutsStopped);
        }
        if self.store.merchants_due(day, zone).await?.is_empty()
            && !self.store.a_merchant_is_held().await?
        {
            self.store.only_these_wait(&[]).await?;
            return Ok(SettlementRun::NothingToPay);
        }
        if let Some(unread) = self.what_the_books_hold().await? {
            return Ok(unread);
        }
        let due = self.store.merchants_due(day, zone).await?;
        self.store.only_these_wait(&due).await?;
        if due.is_empty() {
            return Ok(SettlementRun::NothingToPay);
        }
        let today = PayoutDay {
            day,
            zone,
            control,
            in_doubt,
            run,
        };
        let mut accounts_unanswered = false;
        for of in &due {
            if silence.of_the_ledger >= self.payouts.unanswered_confirmations {
                warn!(
                    "The ledger did not answer about the batches of the day for {:?} in this run, so the merchants that are left wait for the next run",
                    silence.of_the_ledger
                );
                return Ok(SettlementRun::PayoutsLeftToALaterRun);
            }
            let started = Instant::now();
            match self.pay_the_merchant(of, &today, silence).await? {
                Went::On => {}
                Went::WithoutTheLedger => silence.of_the_ledger += started.elapsed(),
                Went::WithoutTheAccount => accounts_unanswered = true,
                Went::Stopped => return Ok(SettlementRun::Stopped),
            }
        }
        Ok(if accounts_unanswered {
            SettlementRun::AccountsUnanswered
        } else {
            SettlementRun::PaidOut
        })
    }

    async fn what_the_books_hold(&self) -> Result<Option<SettlementRun>, StoreFailed> {
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Ok(Some(SettlementRun::LedgerNotReconciled)),
            None => {
                warn!("Settlement pays nothing out in this run, because {RECONCILIATION_UNREAD}");
                return Ok(Some(SettlementRun::LedgerUnread));
            }
        }
        if self.reconcile_merchants().await?.is_none() {
            warn!(
                "Settlement pays nothing out in this run, because the ledger of each merchant could not be read"
            );
            return Ok(Some(SettlementRun::MerchantLedgersUnread));
        }
        Ok(None)
    }

    async fn waits(&self, of: &MerchantDue, reason: &'static str) -> Result<(), StoreFailed> {
        let wait = BatchWait::because(reason, of.amount());
        self.waits_as(&of.merchant, &wait).await
    }

    async fn waits_as(&self, merchant: &MembershipId, wait: &BatchWait) -> Result<(), StoreFailed> {
        warn!(
            merchant_id = merchant.as_str(),
            reason = wait.reason.as_ref(),
            amount = wait.amount,
            "Merchant {} is not paid in this run, for {}",
            merchant.as_str(),
            wait.reason
        );
        self.store.keep_waiting(merchant, wait).await
    }

    async fn pay_the_merchant(
        &self,
        of: &MerchantDue,
        today: &PayoutDay<'_, impl HeldRun + Sync>,
        silence: &mut Silence,
    ) -> Result<Went, StoreFailed> {
        let merchant = &of.merchant;
        if today.control.stops(merchant) || today.in_doubt.of_merchant(merchant) {
            self.waits(of, BLOCKED).await?;
            return Ok(Went::On);
        }
        if of.open_batch {
            self.waits(of, OPEN_BATCH).await?;
            return Ok(Went::On);
        }
        let mut asked_again_to = 0;
        loop {
            let started_before = self
                .store
                .payouts_to_ask_again(merchant, asked_again_to, self.payouts.payouts_a_request)
                .await?;
            let Some(last) = started_before.last() else {
                break;
            };
            asked_again_to = last.id;
            if let Some(went) = self
                .record_for_the_batch(of, &started_before, today)
                .await?
            {
                return Ok(went);
            }
        }
        let Some(of) = self.store.due_of(merchant, today.day, today.zone).await? else {
            self.store.stop_waiting(merchant).await?;
            return Ok(Went::On);
        };
        let account = match self.payout_account_of(merchant, silence).await {
            Ok(Some(account)) => account,
            Ok(None) => {
                self.waits(&of, ACCOUNT_NOT_REGISTERED).await?;
                return Ok(Went::WithoutTheAccount);
            }
            Err(BankNotAnswered) => {
                self.waits(&of, ACCOUNT_NOT_ANSWERED).await?;
                return Ok(Went::WithoutTheAccount);
            }
        };
        let asked = BatchAsked {
            merchant,
            payout_day: today.day,
            account,
        };
        let ready = self.money.batch_readiness(&asked, &of).await;
        if ready != BatchAnswer::Ready {
            return self
                .answered_about_the_batch(&of, account, ready, today.run, silence)
                .await;
        }
        loop {
            let quoted = match self
                .store
                .quote_for_a_batch(
                    merchant,
                    today.day,
                    today.zone,
                    self.payouts.payouts_a_request,
                )
                .await?
            {
                QuotedForBatch::Payouts(quoted) => quoted,
                QuotedForBatch::NothingLeft => break,
                QuotedForBatch::BalanceNegative => {
                    self.waits(&of, BALANCE_NEGATIVE).await?;
                    return Ok(Went::On);
                }
                QuotedForBatch::AnotherRunQuotes => return Ok(Went::On),
            };
            failpoint!(self, BATCH_AFTER_QUOTE);
            if let Some(went) = self.record_for_the_batch(&of, &quoted, today).await? {
                return Ok(went);
            }
        }
        if self.store.payouts_without_an_answer(merchant).await? > 0 {
            self.waits(&of, PAYOUTS_NOT_RECORDED).await?;
            return Ok(Went::On);
        }
        if !today.run.goes_on().await? {
            return Ok(Went::Stopped);
        }
        failpoint!(self, BATCH_BEFORE_MAKE);
        let made = self.money.make_batch(&asked).await;
        failpoint!(self, BATCH_AFTER_MAKE);
        self.answered_about_the_batch(&of, account, made, today.run, silence)
            .await
    }

    async fn record_for_the_batch(
        &self,
        of: &MerchantDue,
        payouts: &[Payment],
        today: &PayoutDay<'_, impl HeldRun + Sync>,
    ) -> Result<Option<Went>, StoreFailed> {
        if !today.run.goes_on().await? {
            return Ok(Some(Went::Stopped));
        }
        failpoint!(self, SETTLEMENT_BEFORE_PERMIT_TO_RECORD);
        let Some(permits) = self.store.permits_to_record(payouts).await? else {
            warn!(
                merchant_id = of.merchant.as_str(),
                "No payout of merchant {} is recorded, because this service does not follow the payout control of money-service any more, although it did when this run began",
                of.merchant.as_str()
            );
            return self.payouts_not_recorded(of, Went::WithoutTheLedger).await;
        };
        failpoint!(self, SETTLEMENT_BEFORE_RECORD);
        let answers = self.money.record_batch_payouts(&of.merchant, payouts).await;
        failpoint!(self, SETTLEMENT_AFTER_RECORD);
        let Some(answers) = answers else {
            return self.payouts_not_recorded(of, Went::WithoutTheLedger).await;
        };
        let answered: Vec<i64> = permits
            .into_iter()
            .zip(&answers)
            .filter(|(_, answer)| **answer != LedgerAnswer::NotAnswered)
            .map(|(permit, _)| permit)
            .collect();
        let recorded: Vec<&Payment> = payouts
            .iter()
            .zip(&answers)
            .filter(|(_, answer)| matches!(answer, LedgerAnswer::Recorded(_)))
            .map(|(payment, _)| payment)
            .collect();
        let in_force = self
            .store
            .note_what_the_ledger_took(&answered, &recorded)
            .await?;
        today.run.recorded_payouts(in_force.len());
        failpoint!(self, BATCH_AFTER_RECORDED_PAGE);
        let mut left = None;
        for (payment, answer) in payouts.iter().zip(answers) {
            let in_force = in_force.contains(&payment.id);
            match self.what_the_ledger_took(payment, answer, in_force).await? {
                LedgerTook::ThePayout if payment.payout_sent() == 0 => {
                    self.settle_what_the_offset_took_whole(payment).await?;
                }
                LedgerTook::ThePayout | LedgerTook::Nothing => {}
                LedgerTook::AnotherQuote => left = left.or(Some(Went::On)),
                LedgerTook::NoAnswer => left = Some(Went::WithoutTheLedger),
            }
        }
        match left {
            Some(went) => self.payouts_not_recorded(of, went).await,
            None => Ok(None),
        }
    }

    async fn payouts_not_recorded(
        &self,
        of: &MerchantDue,
        went: Went,
    ) -> Result<Option<Went>, StoreFailed> {
        self.waits(of, PAYOUTS_NOT_RECORDED).await?;
        Ok(Some(went))
    }

    async fn settle_what_the_offset_took_whole(
        &self,
        payment: &Payment,
    ) -> Result<(), StoreFailed> {
        if self
            .store
            .settle_what_the_offset_took_whole(payment.id)
            .await?
        {
            self.flow.settlement_started(payment);
            self.flow.paid_out(payment, PayoutStatus::Paid);
            self.flow.settled(payment);
        }
        Ok(())
    }

    async fn payout_account_of(
        &self,
        merchant: &MembershipId,
        silence: &mut Silence,
    ) -> Result<Option<PayoutAccountId>, BankNotAnswered> {
        if silence.of_the_accounts >= self.payouts.account_lookups {
            return Err(BankNotAnswered);
        }
        let started = Instant::now();
        let account = self.bank.payout_account(merchant).await;
        match account {
            Ok(None) => warn!(
                merchant_id = merchant.as_str(),
                "Merchant {} has no payout account, so no batch of it is made until one is designated",
                merchant.as_str()
            ),
            Ok(Some(_)) => {}
            Err(BankNotAnswered) => silence.of_the_accounts += started.elapsed(),
        }
        account
    }

    async fn answered_about_the_batch(
        &self,
        of: &MerchantDue,
        asked_for: PayoutAccountId,
        answer: BatchAnswer,
        run: &(impl HeldRun + Sync),
        silence: &mut Silence,
    ) -> Result<Went, StoreFailed> {
        match answer {
            BatchAnswer::Batch(told) => {
                let batch = told.batch;
                if batch.merchant != of.merchant
                    || self.store.keep_batch(&batch).await? == BatchKept::OfOtherFacts
                {
                    error!(
                        merchant_id = of.merchant.as_str(),
                        batch_id = %batch.batch_id,
                        "The ledger answered batch {} with other facts than the ones kept here, so nothing is sent for it and a person looks",
                        batch.batch_id
                    );
                    self.waits(of, LEDGER_NOT_ANSWERED).await?;
                    return Ok(Went::On);
                }
                failpoint!(self, BATCH_AFTER_KEEP);
                self.store.stop_waiting(&of.merchant).await?;
                let followed = BatchFollowed {
                    batch,
                    stage: BatchStage::Linking { after: None },
                    may_be_sent: true,
                };
                self.follow_a_batch(&followed, &mut false, run, silence)
                    .await
                    .map(|goes_on| if goes_on { Went::On } else { Went::Stopped })
            }
            BatchAnswer::Ready | BatchAnswer::NothingToSend => {
                self.store.stop_waiting(&of.merchant).await?;
                Ok(Went::On)
            }
            BatchAnswer::Making(wait) => {
                info!(
                    merchant_id = of.merchant.as_str(),
                    batch_id = wait.waits_for.map(tracing::field::display),
                    amount = wait.amount,
                    "The ledger makes the batch of merchant {}, so the next run asks for it again and sends it",
                    of.merchant.as_str()
                );
                self.store.keep_waiting(&of.merchant, &wait).await?;
                Ok(Went::On)
            }
            BatchAnswer::Waits(wait) => {
                let wait = BatchWait {
                    account: Some(asked_for),
                    ..wait
                };
                self.waits_as(&of.merchant, &wait).await?;
                Ok(Went::On)
            }
            BatchAnswer::Blocked => {
                self.waits(of, BLOCKED).await?;
                Ok(Went::On)
            }
            BatchAnswer::NotAnswered => {
                self.waits(of, LEDGER_NOT_ANSWERED).await?;
                Ok(Went::WithoutTheLedger)
            }
        }
    }

    async fn follow_batches(
        &self,
        in_doubt: &PayoutsInDoubt,
        run: &(impl HeldRun + Sync),
        silence: &mut Silence,
    ) -> Result<bool, StoreFailed> {
        if !self.store.any_batch().await? {
            return Ok(true);
        }
        let mut returns = self.payouts.unanswered_confirmations;
        self.read_the_returns_the_journal_tells(&mut returns)
            .await?;
        let mut held_for_every_merchant = false;
        for mut followed in self.store.batches_to_follow().await? {
            followed.may_be_sent &= !in_doubt.of_merchant(&followed.batch.merchant);
            if !run.goes_on().await? {
                return Ok(false);
            }
            if self.silent_for_too_long(silence) {
                warn!(
                    "The batches that are still open are left to the next run, because the ledger did not answer for {:?} and the bank for {:?} in this one",
                    silence.of_the_ledger, silence.of_the_bank
                );
                break;
            }
            if !self
                .follow_a_batch(&followed, &mut held_for_every_merchant, run, silence)
                .await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn follow_a_batch(
        &self,
        followed: &BatchFollowed,
        held_for_every_merchant: &mut bool,
        run: &(impl HeldRun + Sync),
        silence: &mut Silence,
    ) -> Result<bool, StoreFailed> {
        let started = Instant::now();
        let batch = &followed.batch;
        let ended_early = match followed.stage {
            BatchStage::Linking { after } => self.link_the_payments(batch, after, run).await?,
            BatchStage::Open | BatchStage::Settling | BatchStage::Settled => None,
        };
        let answered = match ended_early {
            Some(answered) => answered,
            None => {
                self.read_the_batch_until_it_settled(
                    followed,
                    held_for_every_merchant,
                    run,
                    silence,
                )
                .await?
            }
        };
        if answered == Followed::NotAnswered {
            silence.of_the_ledger += started.elapsed();
        }
        Ok(answered != Followed::Stopped)
    }

    async fn link_the_payments(
        &self,
        batch: &PayoutBatch,
        mut after: Option<i64>,
        run: &(impl HeldRun + Sync),
    ) -> Result<Option<Followed>, StoreFailed> {
        loop {
            if !run.goes_on().await? {
                return Ok(Some(Followed::Stopped));
            }
            let Some(page) = self
                .money
                .batch(batch.batch_id, after, self.payouts.payments_a_page)
                .await
            else {
                return Ok(Some(Followed::NotAnswered));
            };
            if page.told.batch != *batch {
                self.disagrees(batch, "with other facts than the ones kept here");
                return Ok(Some(Followed::Told));
            }
            let Some(linked) = self.store.link_payments(batch, &page.payments).await? else {
                self.disagrees(batch, "with a payment that waits for no payout here");
                return Ok(Some(Followed::Told));
            };
            for payment in &linked {
                self.flow.settlement_started(payment);
            }
            failpoint!(self, BATCH_AFTER_LINKED_PAGE);
            match page.next {
                Some(next) if after.is_none_or(|after| next > after) => after = Some(next),
                Some(_) => return Ok(Some(Followed::NotAnswered)),
                None => break,
            }
        }
        if !self.store.linked_whole(batch).await? {
            self.disagrees(
                batch,
                "with payments whose number or sum is not the one of the batch",
            );
            return Ok(Some(Followed::Told));
        }
        failpoint!(self, BATCH_AFTER_LINK);
        info!(
            batch_id = %batch.batch_id,
            merchant_id = batch.merchant.as_str(),
            payout_day = %batch.payout_day,
            amount = batch.amount,
            payments = batch.payments,
            "Batch {} pays merchant {} {} won for {} payments",
            batch.batch_id,
            batch.merchant.as_str(),
            batch.amount,
            batch.payments
        );
        Ok(None)
    }

    async fn settle_a_page(&self, batch: &PayoutBatch) -> Result<Followed, StoreFailed> {
        let page = self
            .store
            .settle_payments(batch, self.payouts.payments_a_page)
            .await?;
        let PageSettled::Page { settled, more } = page else {
            self.disagrees(batch, "as moved, which does not fit its payments here");
            return Ok(Followed::Told);
        };
        for payment in &settled {
            self.flow.paid_out(payment, PayoutStatus::Paid);
            self.flow.settled(payment);
        }
        failpoint!(self, BATCH_AFTER_SETTLED_PAGE);
        Ok(if more {
            Followed::MoreToSettle
        } else {
            Followed::Told
        })
    }

    fn disagrees(&self, batch: &PayoutBatch, how: &str) {
        error!(
            batch_id = %batch.batch_id,
            merchant_id = batch.merchant.as_str(),
            "The ledger answered batch {} {how}, so the answer is not used, nothing is sent on it and a person looks",
            batch.batch_id
        );
    }

    async fn read_the_batch_until_it_settled(
        &self,
        followed: &BatchFollowed,
        held_for_every_merchant: &mut bool,
        run: &(impl HeldRun + Sync),
        silence: &mut Silence,
    ) -> Result<Followed, StoreFailed> {
        let mut answered = self
            .read_the_batch(followed, held_for_every_merchant, silence)
            .await?;
        let settling = BatchFollowed {
            stage: BatchStage::Settling,
            ..followed.clone()
        };
        while answered == Followed::MoreToSettle {
            if !run.goes_on().await? {
                return Ok(Followed::Stopped);
            }
            answered = self
                .read_the_batch(&settling, held_for_every_merchant, silence)
                .await?;
        }
        Ok(answered)
    }

    async fn read_the_batch(
        &self,
        followed: &BatchFollowed,
        held_for_every_merchant: &mut bool,
        silence: &mut Silence,
    ) -> Result<Followed, StoreFailed> {
        let batch = &followed.batch;
        let Some(page) = self.money.batch(batch.batch_id, None, 1).await else {
            return Ok(Followed::NotAnswered);
        };
        let may_settle = page.told.payments_may_settle();
        let BatchTold {
            batch: told,
            outcome,
            held_for,
            ..
        } = page.told;
        if told != *batch {
            self.disagrees(batch, "with other facts than the ones kept here");
            return Ok(Followed::Told);
        }
        if let Some(reason) = held_for {
            error!(
                batch_id = %batch.batch_id,
                merchant_id = batch.merchant.as_str(),
                reason,
                "The ledger holds batch {} for evidence it did not expect, so its merchant gets no further batch and a person looks",
                batch.batch_id
            );
        }
        match outcome {
            None if followed.moved_before() => {
                self.disagrees(batch, "as open, although it moved before");
            }
            None => {
                let started = Instant::now();
                if silence.of_the_bank < self.payouts.unanswered_inquiries
                    && !self
                        .ask_the_bank_for(followed, held_for_every_merchant)
                        .await?
                {
                    silence.of_the_bank += started.elapsed();
                }
            }
            Some(BatchOutcome::Moved {
                transaction_number,
                return_number,
            }) if followed.moved_before() => {
                if let Some(return_number) = return_number {
                    self.returned(batch, transaction_number, return_number)
                        .await?;
                }
            }
            Some(outcome) => {
                if self.conclude(batch, outcome).await? == BatchKept::OfOtherFacts {
                    return Ok(Followed::Told);
                }
            }
        }
        if may_settle && followed.stage != BatchStage::Settled {
            return self.settle_a_page(batch).await;
        }
        Ok(Followed::Told)
    }

    async fn ask_the_bank_for(
        &self,
        followed: &BatchFollowed,
        held_for_every_merchant: &mut bool,
    ) -> Result<bool, StoreFailed> {
        let batch = &followed.batch;
        if followed.may_be_sent && !*held_for_every_merchant {
            match self.control_or_what_holds_the_send(&batch.merchant).await? {
                Ok(control) => {
                    failpoint!(self, BATCH_BEFORE_SEND);
                    let answered = self.bank.prepare_batch(batch, &control).await;
                    failpoint!(self, BATCH_AFTER_SEND);
                    return Ok(answered);
                }
                Err(held) => {
                    *held_for_every_merchant = held.for_every_merchant;
                    warn!(
                        batch_id = %batch.batch_id,
                        merchant_id = batch.merchant.as_str(),
                        held_by = held.by.as_str(),
                        "Batch {} is not sent to the bank now, because the payout control of money-service holds it, for {}, so the bank is only asked about it",
                        batch.batch_id,
                        held.by.as_str()
                    );
                }
            }
        }
        Ok(self.bank.inquire_batch(batch.batch_id).await)
    }

    async fn conclude(
        &self,
        batch: &PayoutBatch,
        outcome: BatchOutcome,
    ) -> Result<BatchKept, StoreFailed> {
        failpoint!(self, BATCH_BEFORE_CONCLUDE);
        let kept = self.store.conclude_batch(batch, outcome).await?;
        failpoint!(self, BATCH_AFTER_CONCLUDE);
        match (&kept, outcome) {
            (BatchKept::OfOtherFacts, _) => {
                self.disagrees(batch, "with another outcome than the one kept here")
            }
            (BatchKept::Changed, BatchOutcome::Moved { return_number, .. }) => {
                if let Some(return_number) = return_number {
                    self.tell_of_the_return(batch, return_number);
                }
            }
            (BatchKept::KnownBefore, _) => {}
            (BatchKept::Changed, BatchOutcome::NotSent) => {
                warn!(
                    batch_id = %batch.batch_id,
                    merchant_id = batch.merchant.as_str(),
                    "Batch {} was closed before it went to the bank, so its payments stay paid and the next batch of merchant {} takes them",
                    batch.batch_id,
                    batch.merchant.as_str()
                );
            }
            (BatchKept::Changed, BatchOutcome::Refused { .. } | BatchOutcome::Cancelled { .. }) => {
                error!(
                    batch_id = %batch.batch_id,
                    merchant_id = batch.merchant.as_str(),
                    outcome = outcome.name(),
                    "Batch {} ended as {}, so its payments stay paid and the next batch of merchant {} takes them",
                    batch.batch_id,
                    outcome.name(),
                    batch.merchant.as_str()
                );
            }
        }
        Ok(kept)
    }

    async fn returned(
        &self,
        batch: &PayoutBatch,
        transaction_number: i64,
        return_number: i64,
    ) -> Result<(), StoreFailed> {
        match self
            .store
            .note_return(batch, transaction_number, return_number)
            .await?
        {
            BatchKept::Changed => self.tell_of_the_return(batch, return_number),
            BatchKept::KnownBefore => {}
            BatchKept::OfOtherFacts => self.disagrees(
                batch,
                "as returned under another transfer than the one kept here",
            ),
        }
        Ok(())
    }

    fn tell_of_the_return(&self, batch: &PayoutBatch, return_number: i64) {
        error!(
            batch_id = %batch.batch_id,
            merchant_id = batch.merchant.as_str(),
            return_number,
            "The bank returned batch {} of {} won, so merchant {} does not have the money, and a later batch takes its payments once a statement of the bank shows the return and the merchant has another account",
            batch.batch_id,
            batch.amount,
            batch.merchant.as_str()
        );
    }
}
