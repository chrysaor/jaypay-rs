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
    ledger_answers::LedgerTook, payout_control::SendHeld, reconciliation::ReadingOfTheRun,
};
use crate::domain::{
    LedgerAnswer, MembershipId, MoneyControl, NewPayoutsHeldBy, Payment, PayoutAccountId,
    PayoutStatus,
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
    may_move_money: bool,
    in_doubt: &'a PayoutsInDoubt,
    run: &'a R,
}

#[derive(Default)]
struct Silence {
    of_the_bank: Duration,
    of_the_ledger: Duration,
    of_the_accounts: Duration,
}

#[derive(Default)]
struct SoFar {
    silence: Silence,
    reading: ReadingOfTheRun,
}

struct KeptBack {
    by: &'static str,
    for_every_merchant: bool,
}

impl From<SendHeld> for KeptBack {
    fn from(held: SendHeld) -> Self {
        Self {
            by: held.by.as_str(),
            for_every_merchant: held.for_every_merchant,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Went {
    On,
    WithoutTheLedger,
    WithoutTheAccount,
    Ends(SettlementRun),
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
        let mut so_far = SoFar::default();
        let in_doubt = self.stop_the_merchants_in_doubt().await?;
        if !self.follow_batches(&in_doubt, run, &mut so_far).await? {
            return Ok(SettlementRun::Stopped);
        }
        let paid = self.pay_the_day(zone, &in_doubt, run, &mut so_far).await?;
        let quiet = matches!(
            paid,
            SettlementRun::NothingToPay | SettlementRun::NotAPayoutTime | SettlementRun::PaidOut
        );
        Ok(
            if (quiet || paid == SettlementRun::PayoutsStopped)
                && let Some(no_proof) = so_far.reading.failed()
            {
                no_proof.ends_the_run_as()
            } else if quiet && self.store.return_walk_is_held().await? {
                SettlementRun::ReturnsUnread
            } else if quiet && self.silent_for_too_long(&so_far.silence) {
                SettlementRun::PayoutsLeftToALaterRun
            } else {
                paid
            },
        )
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
        so_far: &mut SoFar,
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
        if self.reconcile_merchants().await?.is_none() {
            warn!(
                "Settlement pays nothing out in this run, because the ledger of each merchant could not be read"
            );
            return Ok(SettlementRun::MerchantLedgersUnread);
        }
        let due = self.store.merchants_due(day, zone).await?;
        self.store.only_these_wait(&due).await?;
        if due.is_empty() {
            return Ok(SettlementRun::NothingToPay);
        }
        let mut today = PayoutDay {
            day,
            zone,
            control,
            may_move_money: false,
            in_doubt,
            run,
        };
        let mut accounts_unanswered = false;
        for of in &due {
            if so_far.silence.of_the_ledger >= self.payouts.unanswered_confirmations {
                warn!(
                    "The ledger did not answer about the batches of the day for {:?} in this run, so the merchants that are left wait for the next run",
                    so_far.silence.of_the_ledger
                );
                return Ok(SettlementRun::PayoutsLeftToALaterRun);
            }
            let started = Instant::now();
            match self.pay_the_merchant(of, &mut today, so_far).await? {
                Went::On => {}
                Went::WithoutTheLedger => so_far.silence.of_the_ledger += started.elapsed(),
                Went::WithoutTheAccount => accounts_unanswered = true,
                Went::Ends(run) => return Ok(run),
            }
        }
        Ok(if accounts_unanswered {
            SettlementRun::AccountsUnanswered
        } else {
            SettlementRun::PaidOut
        })
    }

    async fn before_the_money_of(
        &self,
        of: &MerchantDue,
        today: &mut PayoutDay<'_, impl HeldRun + Sync>,
        so_far: &mut SoFar,
    ) -> Result<Option<Went>, StoreFailed> {
        if !today.may_move_money {
            if let Err(no_proof) = self.read_the_ledger_once(&mut so_far.reading).await? {
                return Ok(Some(Went::Ends(no_proof.ends_the_run_as())));
            }
            let Some(control) = self.control_now().await? else {
                return Ok(Some(Went::Ends(SettlementRun::ControlUnread)));
            };
            if let Some(by) = NewPayoutsHeldBy::of(Some(&control), OffsetDateTime::now_utc()) {
                warn!(
                    held_by = by.as_str(),
                    "This run pays nothing more out, because the payout control that money-service answered after the reading holds every payout, for {}",
                    by.as_str()
                );
                return Ok(Some(Went::Ends(match by {
                    NewPayoutsHeldBy::Block => SettlementRun::PayoutsStopped,
                    NewPayoutsHeldBy::ControlNotRead => SettlementRun::ControlUnread,
                    NewPayoutsHeldBy::RunPastItsDeadline | NewPayoutsHeldBy::EvidenceTooOld => {
                        SettlementRun::LedgerUnread
                    }
                })));
            }
            today.control = control;
            today.may_move_money = true;
        }
        if today.control.stops(&of.merchant) {
            self.waits(of, BLOCKED).await?;
            return Ok(Some(Went::On));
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
        today: &mut PayoutDay<'_, impl HeldRun + Sync>,
        so_far: &mut SoFar,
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
                .record_for_the_batch(of, &started_before, today, so_far)
                .await?
            {
                return Ok(went);
            }
        }
        let Some(of) = self.store.due_of(merchant, today.day, today.zone).await? else {
            self.store.stop_waiting(merchant).await?;
            return Ok(Went::On);
        };
        let account = match self.payout_account_of(merchant, so_far).await {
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
        let mut ready = self.money.batch_readiness(&asked, &of).await;
        if ready.a_reading_may_release() && !so_far.reading.was_asked() {
            if let Some(went) = self.before_the_money_of(&of, today, so_far).await? {
                return Ok(went);
            }
            ready = self.money.batch_readiness(&asked, &of).await;
        }
        if ready != BatchAnswer::Ready {
            return self
                .answered_about_the_batch(&of, account, ready, today.run, so_far)
                .await;
        }
        if let Some(went) = self.before_the_money_of(&of, today, so_far).await? {
            return Ok(went);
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
            if let Some(went) = self
                .record_for_the_batch(&of, &quoted, today, so_far)
                .await?
            {
                return Ok(went);
            }
        }
        if self.store.payouts_without_an_answer(merchant).await? > 0 {
            self.waits(&of, PAYOUTS_NOT_RECORDED).await?;
            return Ok(Went::On);
        }
        if !today.run.goes_on().await? {
            return Ok(Went::Ends(SettlementRun::Stopped));
        }
        failpoint!(self, BATCH_BEFORE_MAKE);
        let made = self.money.make_batch(&asked).await;
        failpoint!(self, BATCH_AFTER_MAKE);
        self.answered_about_the_batch(&of, account, made, today.run, so_far)
            .await
    }

    async fn record_for_the_batch(
        &self,
        of: &MerchantDue,
        payouts: &[Payment],
        today: &mut PayoutDay<'_, impl HeldRun + Sync>,
        so_far: &mut SoFar,
    ) -> Result<Option<Went>, StoreFailed> {
        if let Some(went) = self.before_the_money_of(of, today, so_far).await? {
            return Ok(Some(went));
        }
        if !today.run.goes_on().await? {
            return Ok(Some(Went::Ends(SettlementRun::Stopped)));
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
        so_far: &mut SoFar,
    ) -> Result<Option<PayoutAccountId>, BankNotAnswered> {
        if so_far.silence.of_the_accounts >= self.payouts.account_lookups {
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
            Err(BankNotAnswered) => so_far.silence.of_the_accounts += started.elapsed(),
        }
        account
    }

    async fn answered_about_the_batch(
        &self,
        of: &MerchantDue,
        asked_for: PayoutAccountId,
        answer: BatchAnswer,
        run: &(impl HeldRun + Sync),
        so_far: &mut SoFar,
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
                self.follow_a_batch(&followed, &mut false, run, so_far)
                    .await
                    .map(|goes_on| {
                        if goes_on {
                            Went::On
                        } else {
                            Went::Ends(SettlementRun::Stopped)
                        }
                    })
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
        so_far: &mut SoFar,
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
            if self.silent_for_too_long(&so_far.silence) {
                warn!(
                    "The batches that are still open are left to the next run, because the ledger did not answer for {:?} and the bank for {:?} in this one",
                    so_far.silence.of_the_ledger, so_far.silence.of_the_bank
                );
                break;
            }
            if !self
                .follow_a_batch(&followed, &mut held_for_every_merchant, run, so_far)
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
        so_far: &mut SoFar,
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
                self.read_the_batch_until_it_settled(followed, held_for_every_merchant, run, so_far)
                    .await?
            }
        };
        if answered == Followed::NotAnswered {
            so_far.silence.of_the_ledger += started.elapsed();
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
        so_far: &mut SoFar,
    ) -> Result<Followed, StoreFailed> {
        let mut answered = self
            .read_the_batch(followed, held_for_every_merchant, so_far)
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
                .read_the_batch(&settling, held_for_every_merchant, so_far)
                .await?;
        }
        Ok(answered)
    }

    async fn read_the_batch(
        &self,
        followed: &BatchFollowed,
        held_for_every_merchant: &mut bool,
        so_far: &mut SoFar,
    ) -> Result<Followed, StoreFailed> {
        let batch = &followed.batch;
        let Some(page) = self.money.batch(batch.batch_id, None, 1).await else {
            return Ok(Followed::NotAnswered);
        };
        let may_settle = page.told.payments_may_settle();
        let may_be_sent = followed.may_be_sent && page.told.held_for.is_none();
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
                if so_far.silence.of_the_bank < self.payouts.unanswered_inquiries {
                    self.ask_the_bank_for(batch, may_be_sent, held_for_every_merchant, so_far)
                        .await?;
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
        batch: &PayoutBatch,
        may_be_sent: bool,
        held_for_every_merchant: &mut bool,
        so_far: &mut SoFar,
    ) -> Result<(), StoreFailed> {
        let mut control = None;
        if may_be_sent && !*held_for_every_merchant {
            match self
                .control_read_after_the_ledger(&batch.merchant, so_far)
                .await?
            {
                Ok(read) => control = Some(read),
                Err(held) => {
                    *held_for_every_merchant = held.for_every_merchant;
                    warn!(
                        batch_id = %batch.batch_id,
                        merchant_id = batch.merchant.as_str(),
                        held_by = held.by,
                        "Batch {} is not sent to the bank now, because the payout control or the reading of the ledger holds it, for {}, so the bank is only asked about it",
                        batch.batch_id,
                        held.by
                    );
                }
            }
        }
        let started = Instant::now();
        let answered = match control {
            Some(control) => {
                failpoint!(self, BATCH_BEFORE_SEND);
                let answered = self.bank.prepare_batch(batch, &control).await;
                failpoint!(self, BATCH_AFTER_SEND);
                answered
            }
            None => self.bank.inquire_batch(batch.batch_id).await,
        };
        if !answered {
            so_far.silence.of_the_bank += started.elapsed();
        }
        Ok(())
    }

    async fn control_read_after_the_ledger(
        &self,
        merchant: &MembershipId,
        so_far: &mut SoFar,
    ) -> Result<Result<MoneyControl, KeptBack>, StoreFailed> {
        if !so_far.reading.was_asked()
            && let Err(held) = self.control_or_what_holds_the_send(merchant).await?
            && !held.by.a_reading_may_release()
        {
            return Ok(Err(held.into()));
        }
        match self.read_the_ledger_once(&mut so_far.reading).await? {
            Ok(()) => Ok(self
                .control_or_what_holds_the_send(merchant)
                .await?
                .map_err(KeptBack::from)),
            Err(no_proof) => Ok(Err(KeptBack {
                by: no_proof.ends_the_run_as().as_str(),
                for_every_merchant: true,
            })),
        }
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
