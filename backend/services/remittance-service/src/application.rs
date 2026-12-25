use std::time::Duration;

use time::OffsetDateTime;
use tracing::{error, info};
use uuid::Uuid;

use crate::domain::{
    Arrival, BankAccount, BankAnswer, MembershipId, NewRemittance, Outcome, Reason, Receiver,
    RefundAnswer, RefundRefusal, Refusal, Remittance, RequestId, ReviewAction, ReviewActionKind,
    ReviewOutcome, ReviewReason, Settles, Status, Step, Voiding,
};

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub struct BankAccountNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub enum RemittanceRefused {
    Refused(Refusal),
    RequestIdReused,
    NotConfirmed,
    MembershipNotConfirmed,
    BankAccountNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for RemittanceRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for RemittanceRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

impl From<BankAccountNotConfirmed> for RemittanceRefused {
    fn from(_: BankAccountNotConfirmed) -> Self {
        Self::BankAccountNotConfirmed
    }
}

pub struct Swept {
    pub remittance: Remittance,
    pub attempt: i32,
}

pub struct Review {
    pub remittance: Remittance,
    pub attempt: i32,
    pub last_outcome: Option<ReviewOutcome>,
    pub reason: ReviewReason,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watched {
    pub given_up: i64,
    pub bank_still_processing: i64,
    pub bank_not_reached: i64,
    pub bank_answer_mismatches: i64,
    pub refunded_but_paid: i64,
    pub refunds_refused: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claimed {
    pub remittance: Remittance,
    pub stored_by_this_claim: bool,
}

pub struct TransferProof {
    pub request_id: String,
    pub destination: BankAccount,
    pub amount: i64,
}

pub trait Remittances {
    fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> impl Future<Output = Result<Option<Remittance>, StoreFailed>> + Send;

    fn claim(
        &self,
        request: &NewRemittance,
    ) -> impl Future<Output = Result<Claimed, StoreFailed>> + Send;

    fn advance(
        &self,
        id: Uuid,
        from: Status,
        to: Status,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn note_bank(
        &self,
        id: Uuid,
        from: Status,
        answer: &BankAnswer,
        to: Option<Status>,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn note_refund(
        &self,
        id: Uuid,
        answer: &RefundAnswer,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Remittance, StoreFailed>> + Send;

    fn lookup(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Remittance>, StoreFailed>> + Send;

    fn sent_or_received_by(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn sweep_next(
        &self,
        sweep: SweepPolicy,
        swept: &[Uuid],
    ) -> impl Future<Output = Result<Option<Swept>, StoreFailed>> + Send;

    fn watched(
        &self,
        sweep: SweepPolicy,
    ) -> impl Future<Output = Result<Watched, StoreFailed>> + Send;

    fn reviews(
        &self,
        sweep: SweepPolicy,
    ) -> impl Future<Output = Result<Vec<Review>, StoreFailed>> + Send;

    fn reviews_after(
        &self,
        sweep: SweepPolicy,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: Option<i64>,
    ) -> impl Future<Output = Result<Vec<Review>, StoreFailed>> + Send;

    fn reviews_count(
        &self,
        sweep: SweepPolicy,
    ) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn act(&self, action: &ReviewAction) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn closed_without_the_bank(
        &self,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn was_closed_without_the_bank(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn claims_the_bank_answered(
        &self,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn claim_answered(&self, id: Uuid) -> impl Future<Output = Result<(), StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRefused {
    NotInReview,
    DebitNotConfirmed,
    Arrived(Status),
    BankAnswerUnknown,
    VoidNotConfirmed,
    ActionDoesNotFit,
    LedgerNotConfirmed,
    TransferNeverSent,
    RefundNotConfirmed,
    EntryNotPostable,
    BankClaimNotRecovered,
    StoreFailed,
}

pub struct Acted {
    pub remittance: Remittance,
    pub outcome: ReviewOutcome,
}

impl From<StoreFailed> for ReviewRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait Members {
    fn is_valid(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<bool, MembershipNotConfirmed>> + Send;
}

pub trait Bank {
    fn is_valid(
        &self,
        account: &BankAccount,
    ) -> impl Future<Output = Result<bool, BankAccountNotConfirmed>> + Send;

    fn transfer(
        &self,
        request_id: &str,
        account: &BankAccount,
        amount: i64,
    ) -> impl Future<Output = BankAnswer> + Send;

    fn inquire(&self, request_id: &str) -> impl Future<Output = BankAnswer> + Send;

    fn void_transfer(
        &self,
        request_id: &str,
        reason: &Reason,
    ) -> impl Future<Output = Voiding> + Send;

    fn close_transfer_as_not_paid(
        &self,
        request_id: &str,
        reason: &Reason,
    ) -> impl Future<Output = Voiding> + Send;
}

pub trait Wallet {
    fn decrease(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
        to_bank_account: bool,
    ) -> impl Future<Output = Outcome> + Send;

    fn increase(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Outcome> + Send;

    fn void_increase(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Voiding> + Send;

    fn void_decrease(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Voiding> + Send;

    fn refund(
        &self,
        request_id: &str,
        refunded_request_id: &str,
        ahead_of_bank: bool,
    ) -> impl Future<Output = RefundAnswer> + Send;

    fn answer_bank_claim(
        &self,
        debit_request_id: &str,
        bank_paid: bool,
    ) -> impl Future<Output = bool> + Send;

    fn recover_bank_claim(
        &self,
        debit_request_id: &str,
        reason: &Reason,
    ) -> impl Future<Output = bool> + Send;

    fn confirm_transfer(&self, debit_request_id: &str) -> impl Future<Output = bool> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeatable {
    Remittance,
}

impl Repeatable {
    pub fn name(self) -> &'static str {
        match self {
            Self::Remittance => "REMITTANCE",
        }
    }
}

pub trait RepeatedRequests {
    fn same_request(&self, request: Repeatable);

    fn other_content(&self, request: Repeatable);
}

pub trait FlowSteps {
    fn requested(&self, remittance: &Remittance);

    fn refused(&self, request: &NewRemittance, refusal: Refusal);

    fn advanced(&self, remittance: &Remittance, to: Status);
}

pub trait RemittanceUseCases: Send + Sync + 'static {
    fn transfer_proof(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<TransferProof>, StoreFailed>> + Send;

    fn request(
        &self,
        requested: NewRemittance,
    ) -> impl Future<Output = Result<Remittance, RemittanceRefused>> + Send;

    fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn review_page(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<Review>, i64), StoreFailed>> + Send;

    fn in_review(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Review>, StoreFailed>> + Send;

    fn act_on_review(
        &self,
        id: Uuid,
        kind: ReviewActionKind,
        reason: Reason,
        approval: Option<i64>,
    ) -> impl Future<Output = Result<Acted, ReviewRefused>> + Send;
}

struct Taken {
    next: Option<Status>,
    bank: Option<BankAnswer>,
    refund: Option<RefundAnswer>,
}

#[derive(Clone, Copy, Debug)]
pub struct SweepPolicy {
    pub retry_after: Duration,
    pub attempts: i32,
    pub bank_processing_review_after: Duration,
}

pub struct RemittanceService<R, M, W, B, F> {
    remittances: R,
    members: M,
    wallet: W,
    bank: B,
    flow: F,
    sweep: SweepPolicy,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<R, M, W, B, F> RemittanceService<R, M, W, B, F>
where
    R: Remittances + Sync,
    M: Members + Sync,
    W: Wallet + Sync,
    B: Bank + Sync,
    F: FlowSteps + RepeatedRequests + Sync,
{
    pub fn new(
        remittances: R,
        members: M,
        wallet: W,
        bank: B,
        flow: F,
        sweep: SweepPolicy,
    ) -> Self {
        Self {
            remittances,
            members,
            wallet,
            bank,
            flow,
            sweep,
            #[cfg(feature = "failpoints")]
            failpoints: std::sync::Arc::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    pub fn failpoints(&self) -> std::sync::Arc<crate::failpoints::FailPointRegistry> {
        self.failpoints.clone()
    }

    #[cfg(feature = "failpoints")]
    pub fn with_failpoints(
        mut self,
        registry: std::sync::Arc<crate::failpoints::FailPointRegistry>,
    ) -> Self {
        self.failpoints = registry;
        self
    }

    async fn request_once(
        &self,
        requested: NewRemittance,
    ) -> Result<Remittance, RemittanceRefused> {
        let (remittance, earlier) = match self
            .remittances
            .find_by_request_id(&requested.request_id)
            .await?
        {
            Some(remittance) => (remittance, true),
            None => self.claim(&requested).await?,
        };
        if !remittance.same_request_as(&requested) {
            self.flow.other_content(Repeatable::Remittance);
            return Err(RemittanceRefused::RequestIdReused);
        }
        if earlier {
            self.flow.same_request(Repeatable::Remittance);
        }
        let reached = self.drive(remittance).await?;
        if !reached.status.finished() {
            return Err(RemittanceRefused::NotConfirmed);
        }
        Ok(reached)
    }

    pub async fn watched(&self) -> Result<Watched, StoreFailed> {
        self.remittances.watched(self.sweep).await
    }

    pub async fn sweep(&self) -> Result<(), StoreFailed> {
        let mut swept = Vec::new();
        let mut every_drive_ended = true;
        loop {
            failpoint!(self, SWEEP_BEFORE_COMMIT);
            let next = self.remittances.sweep_next(self.sweep, &swept).await?;
            failpoint!(self, SWEEP_AFTER_COMMIT);
            let Some(Swept {
                remittance,
                attempt,
            }) = next
            else {
                break;
            };
            let id = remittance.id;
            swept.push(id);
            match self.drive(remittance).await {
                Ok(reached) => self.log_swept(&reached, attempt),
                Err(StoreFailed) => {
                    every_drive_ended = false;
                    error!(
                        remittance_id = %id,
                        "The sweep could not carry remittance {id} on in its attempt {attempt}: the store failed"
                    );
                }
            }
        }
        self.asks_about_the_closed_without_the_bank().await?;
        if every_drive_ended {
            Ok(())
        } else {
            Err(StoreFailed)
        }
    }

    async fn asks_about_the_closed_without_the_bank(&self) -> Result<(), StoreFailed> {
        for closed in self.remittances.closed_without_the_bank().await? {
            let answer = self.inquire(&closed).await;
            self.remittances
                .note_bank(closed.id, closed.status, &answer, None)
                .await?;
            if answer.settles() == Settles::Arrived {
                error!(
                    remittance_id = %closed.id,
                    "A person closed the transfer of remittance {} as not paid and refunded the sender, and the bank then paid the receiver, so the money went out twice",
                    closed.id
                );
            }
        }
        for answered in self.remittances.claims_the_bank_answered().await? {
            let bank_paid = answered.bank.answer.as_deref().is_some_and(|answer| {
                BankAnswer::of_an_inquiry(answer, None).settles() == Settles::Arrived
            });
            if self
                .wallet
                .answer_bank_claim(&answered.debit_request_id(), bank_paid)
                .await
            {
                self.remittances.claim_answered(answered.id).await?;
            }
        }
        Ok(())
    }

    fn log_swept(&self, reached: &Remittance, attempt: i32) {
        if reached.status.finished() {
            info!(
                remittance_id = %reached.id,
                status = reached.status.as_str(),
                "The sweep finished remittance {} as {}",
                reached.id,
                reached.status.as_str()
            );
        } else if attempt >= self.sweep.attempts {
            error!(
                remittance_id = %reached.id,
                status = reached.status.as_str(),
                "Remittance {} stays {}: the call that moves it on was not confirmed after {} sweeps",
                reached.id,
                reached.status.as_str(),
                attempt
            );
        }
    }

    async fn claim(
        &self,
        requested: &NewRemittance,
    ) -> Result<(Remittance, bool), RemittanceRefused> {
        if let Some(refusal) = self.refusal(requested).await? {
            self.flow.refused(requested, refusal);
            return Err(RemittanceRefused::Refused(refusal));
        }
        failpoint!(self, CLAIM_BEFORE_COMMIT);
        let claimed = self.remittances.claim(requested).await?;
        failpoint!(self, CLAIM_AFTER_COMMIT);
        if claimed.stored_by_this_claim {
            self.flow.requested(&claimed.remittance);
        }
        Ok((claimed.remittance, !claimed.stored_by_this_claim))
    }

    async fn refusal(
        &self,
        requested: &NewRemittance,
    ) -> Result<Option<Refusal>, RemittanceRefused> {
        failpoint!(self, SENDER_CHECK_BEFORE_CALL);
        let sender = self.members.is_valid(&requested.from).await?;
        failpoint!(self, SENDER_CHECK_AFTER_CALL);
        if !sender {
            return Ok(Some(Refusal::InvalidSender));
        }
        Ok(match &requested.receiver {
            Receiver::Member(member) => {
                failpoint!(self, RECEIVER_CHECK_BEFORE_CALL);
                let receiver = self.members.is_valid(member).await?;
                failpoint!(self, RECEIVER_CHECK_AFTER_CALL);
                (!receiver).then_some(Refusal::InvalidReceiver)
            }
            Receiver::BankAccount(account) => {
                failpoint!(self, ACCOUNT_CHECK_BEFORE_CALL);
                let known = self.bank.is_valid(account).await?;
                failpoint!(self, ACCOUNT_CHECK_AFTER_CALL);
                (!known).then_some(Refusal::InvalidBankAccount)
            }
        })
    }

    async fn drive(&self, mut current: Remittance) -> Result<Remittance, StoreFailed> {
        let mut started_here = false;
        while let Some(step) = current.next_step() {
            let taken = self.take(step, &current, !started_here).await;
            let advanced = match (&taken.refund, &taken.bank, taken.next) {
                (Some(RefundAnswer::Unconfirmed), _, _) | (None, None, None) => break,
                (Some(answer), _, None) => {
                    self.remittances.note_refund(current.id, answer).await?;
                    if let Some(refused) = answer.refusal() {
                        error!(
                            remittance_id = %current.id,
                            reason = refused.why.as_str(),
                            "money-service refuses the refund of remittance {}, so the sender stays debited and the remittance waits for a person in the review list",
                            current.id
                        );
                    }
                    current = self.remittances.find(current.id).await?;
                    break;
                }
                (Some(answer), _, Some(next)) => {
                    failpoint!(self, before_commit(&step));
                    let noted = self.remittances.note_refund(current.id, answer).await?;
                    failpoint!(self, after_commit(&step));
                    if let Some(refused) = answer.refusal().filter(|_| noted) {
                        info!(
                            remittance_id = %current.id,
                            refunded_by = refused.refunded_by.as_deref(),
                            "money-service answered that another request already refunded the debit of remittance {}, so it ends as refunded",
                            current.id
                        );
                    }
                    noted.then_some(next)
                }
                (None, Some(answer), None) => {
                    self.remittances
                        .note_bank(current.id, current.status, answer, None)
                        .await?;
                    break;
                }
                (None, bank, Some(next)) => {
                    failpoint!(self, before_commit(&step));
                    let advanced = match bank {
                        Some(answer) => {
                            self.remittances
                                .note_bank(current.id, current.status, answer, Some(next))
                                .await?
                        }
                        None => {
                            self.remittances
                                .advance(current.id, current.status, next)
                                .await?
                        }
                    };
                    failpoint!(self, after_commit(&step));
                    advanced.then_some(next)
                }
            };
            if let Some(next) = advanced {
                started_here |= step == Step::StartTransfer;
                self.flow.advanced(&current, next);
                if taken
                    .bank
                    .as_ref()
                    .is_some_and(BankAnswer::contradicts_the_money)
                {
                    error!(
                        remittance_id = %current.id,
                        "The bank refused the transfer of remittance {} and its money moved, so it completed and waits for a person to confirm it",
                        current.id
                    );
                }
            }
            current = self.remittances.find(current.id).await?;
        }
        Ok(current)
    }

    async fn take(&self, step: Step<'_>, remittance: &Remittance, may_inquire: bool) -> Taken {
        let request = &remittance.request;
        let outcome = match step {
            Step::Debit => {
                let to_bank_account = matches!(request.receiver, Receiver::BankAccount(_));
                let request_id = remittance.debit_request_id();
                failpoint!(self, DEBIT_BEFORE_CALL);
                let debit = self
                    .wallet
                    .decrease(&request_id, &request.from, request.amount, to_bank_account)
                    .await;
                failpoint!(self, DEBIT_AFTER_CALL);
                match debit {
                    Outcome::NotPostable => {
                        let voiding = self
                            .wallet
                            .void_decrease(&request_id, &request.from, request.amount)
                            .await;
                        self.concluded_by_the_void(remittance, &request_id, voiding)
                    }
                    debit => debit,
                }
            }
            Step::Credit(member) => {
                let request_id = remittance.credit_request_id();
                failpoint!(self, CREDIT_BEFORE_CALL);
                let credit = self
                    .wallet
                    .increase(&request_id, member, request.amount)
                    .await;
                failpoint!(self, CREDIT_AFTER_CALL);
                match credit {
                    Outcome::NotPostable => {
                        let voiding = self
                            .wallet
                            .void_increase(&request_id, member, request.amount)
                            .await;
                        self.concluded_by_the_void(remittance, &request_id, voiding)
                    }
                    credit => credit,
                }
            }
            Step::StartTransfer => Outcome::Succeeded,
            Step::Transfer(account) => {
                return self.transfer(remittance, account, may_inquire).await;
            }
            Step::Refund => {
                let Ok(ahead_of_bank) = self
                    .remittances
                    .was_closed_without_the_bank(remittance.id)
                    .await
                else {
                    return Taken {
                        next: None,
                        bank: None,
                        refund: None,
                    };
                };
                let refund = self.refund(remittance, ahead_of_bank).await;
                return Taken {
                    next: refund.ends_as(),
                    bank: None,
                    refund: Some(refund),
                };
            }
        };
        Taken {
            next: step.after(outcome),
            bank: None,
            refund: None,
        }
    }

    fn concluded_by_the_void(
        &self,
        remittance: &Remittance,
        request_id: &str,
        voiding: Voiding,
    ) -> Outcome {
        let outcome = Outcome::of_the_void(voiding);
        error!(
            remittance_id = %remittance.id,
            request_id,
            outcome = ?outcome,
            "The ledger cannot post the entry of {request_id}, so its change was voided and the answer of the void concludes the step"
        );
        outcome
    }

    async fn refund(&self, remittance: &Remittance, ahead_of_bank: bool) -> RefundAnswer {
        failpoint!(self, REFUND_BEFORE_CALL);
        let refund = self
            .wallet
            .refund(
                &remittance.refund_request_id(),
                &remittance.debit_request_id(),
                ahead_of_bank,
            )
            .await;
        failpoint!(self, REFUND_AFTER_CALL);
        refund
    }

    async fn inquire(&self, remittance: &Remittance) -> BankAnswer {
        failpoint!(self, INQUIRY_BEFORE_CALL);
        let answer = self.bank.inquire(&remittance.transfer_request_id()).await;
        failpoint!(self, INQUIRY_AFTER_CALL);
        info!(
            remittance_id = %remittance.id,
            answer = answer.as_str(),
            "The bank was asked about the transfer of remittance {}",
            remittance.id
        );
        answer
    }

    async fn transfer(
        &self,
        remittance: &Remittance,
        account: &BankAccount,
        may_inquire: bool,
    ) -> Taken {
        let inquired = if may_inquire {
            Some(self.inquire(remittance).await)
        } else {
            None
        };
        let answer = match inquired {
            Some(answer) if answer.settles() != Settles::MaySend => answer,
            _ => {
                failpoint!(self, TRANSFER_BEFORE_CALL);
                let sent = self
                    .bank
                    .transfer(
                        &remittance.transfer_request_id(),
                        account,
                        remittance.request.amount,
                    )
                    .await;
                failpoint!(self, TRANSFER_AFTER_CALL);
                sent
            }
        };
        let next = match answer.settles() {
            Settles::Arrived => (self.confirmed(remittance).await == Outcome::Succeeded)
                .then_some(Status::Completed),
            Settles::NeverArrives => Some(Status::Refunding),
            Settles::Waits | Settles::MaySend => None,
        };
        Taken {
            next,
            bank: Some(answer),
            refund: None,
        }
    }

    async fn refund_outcome(
        &self,
        waiting: &Remittance,
        arrival: Arrival<'_>,
        request_id: &str,
        reason: &Reason,
    ) -> Result<ReviewOutcome, StoreFailed> {
        if arrival == Arrival::Transfer {
            let answer = self.inquire(waiting).await;
            self.remittances
                .note_bank(waiting.id, waiting.status, &answer, None)
                .await?;
            if let Some(waits) = answer.why_a_refund_waits() {
                return Ok(waits);
            }
            if answer.settles() == Settles::Arrived {
                return Ok(ReviewOutcome::Arrived);
            }
        }
        Ok(ReviewOutcome::of_a_refund(
            self.void(waiting, arrival, request_id, reason).await,
        ))
    }

    async fn closing_outcome(
        &self,
        waiting: &Remittance,
        kind: ReviewActionKind,
        reason: &Reason,
    ) -> Result<ReviewOutcome, StoreFailed> {
        let answer = self.inquire(waiting).await;
        self.remittances
            .note_bank(waiting.id, waiting.status, &answer, None)
            .await?;
        let completes = |decided| async move {
            if self.confirmed(waiting).await == Outcome::Succeeded {
                decided
            } else {
                ReviewOutcome::LedgerNotConfirmed
            }
        };
        Ok(match (answer.settles(), kind) {
            (Settles::Arrived, _) => completes(ReviewOutcome::BankSaidPaid).await,
            (Settles::NeverArrives, _) => ReviewOutcome::BankSaidNotPaid,
            (Settles::MaySend, ReviewActionKind::CloseAsPaid) => ReviewOutcome::NoTransfer,
            (Settles::Waits, ReviewActionKind::CloseAsPaid) => {
                completes(ReviewOutcome::Accepted).await
            }
            _ => match ReviewOutcome::of_closing_as_not_paid(
                self.void_or_close_by_hand(waiting, reason).await,
            ) {
                ReviewOutcome::BankSaidPaid => completes(ReviewOutcome::BankSaidPaid).await,
                outcome => outcome,
            },
        })
    }

    async fn void_or_close_by_hand(&self, waiting: &Remittance, reason: &Reason) -> Voiding {
        let request_id = waiting.transfer_request_id();
        match self
            .void(waiting, Arrival::Transfer, &request_id, reason)
            .await
        {
            Voiding::BankAnswerUnknown => {
                failpoint!(self, CLOSE_BY_HAND_BEFORE_CALL);
                let closed = self
                    .bank
                    .close_transfer_as_not_paid(&request_id, reason)
                    .await;
                failpoint!(self, CLOSE_BY_HAND_AFTER_CALL);
                closed
            }
            voided => voided,
        }
    }

    async fn void(
        &self,
        waiting: &Remittance,
        arrival: Arrival<'_>,
        request_id: &str,
        reason: &Reason,
    ) -> Voiding {
        failpoint!(self, VOID_BEFORE_CALL);
        let voiding = match arrival {
            Arrival::Credit(member) => {
                self.wallet
                    .void_increase(request_id, member, waiting.request.amount)
                    .await
            }
            Arrival::Transfer => self.bank.void_transfer(request_id, reason).await,
        };
        failpoint!(self, VOID_AFTER_CALL);
        voiding
    }

    async fn record(&self, action: &mut ReviewAction) -> Result<bool, StoreFailed> {
        loop {
            if self.remittances.act(action).await? {
                return Ok(true);
            }
            let now = self.remittances.find(action.remittance_id).await?.status;
            if now == action.status_before || !action.already_reached(now) {
                return Ok(false);
            }
            action.status_before = now;
        }
    }

    async fn confirmed(&self, remittance: &Remittance) -> Outcome {
        failpoint!(self, CONFIRMATION_BEFORE_CALL);
        let confirmed = self
            .wallet
            .confirm_transfer(&remittance.debit_request_id())
            .await;
        failpoint!(self, CONFIRMATION_AFTER_CALL);
        if confirmed {
            Outcome::Succeeded
        } else {
            Outcome::Unconfirmed
        }
    }
}

impl<R, M, W, B, F> RemittanceUseCases for RemittanceService<R, M, W, B, F>
where
    R: Remittances + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + Send + Sync + 'static,
    B: Bank + Send + Sync + 'static,
    F: FlowSteps + RepeatedRequests + Send + Sync + 'static,
{
    async fn transfer_proof(&self, id: Uuid) -> Result<Option<TransferProof>, StoreFailed> {
        let Some(remittance) = self.remittances.lookup(id).await? else {
            return Ok(None);
        };
        let Some(Step::Transfer(account)) = remittance.next_step() else {
            return Ok(None);
        };
        Ok(Some(TransferProof {
            request_id: remittance.transfer_request_id(),
            destination: account.clone(),
            amount: remittance.request.amount,
        }))
    }

    async fn request(&self, requested: NewRemittance) -> Result<Remittance, RemittanceRefused> {
        self.request_once(requested).await
    }

    async fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Remittance>, StoreFailed> {
        self.remittances
            .sent_or_received_by(membership_id, before, limit)
            .await
    }

    async fn review_page(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<Review>, i64), StoreFailed> {
        let found = self
            .remittances
            .reviews_after(self.sweep, after, Some(limit))
            .await?;
        Ok((found, self.remittances.reviews_count(self.sweep).await?))
    }

    async fn in_review(&self, id: Uuid) -> Result<Option<Review>, StoreFailed> {
        Ok(self
            .remittances
            .reviews(self.sweep)
            .await?
            .into_iter()
            .find(|review| review.remittance.id == id))
    }

    async fn act_on_review(
        &self,
        id: Uuid,
        kind: ReviewActionKind,
        reason: Reason,
        approval: Option<i64>,
    ) -> Result<Acted, ReviewRefused> {
        let review = self
            .in_review(id)
            .await?
            .ok_or(ReviewRefused::NotInReview)?;
        if !kind.fits(review.reason) {
            return Err(ReviewRefused::ActionDoesNotFit);
        }
        let waiting = review.remittance;
        if kind == ReviewActionKind::Refund && waiting.status == Status::Requested {
            return Err(ReviewRefused::DebitNotConfirmed);
        }
        let arrival = match kind {
            ReviewActionKind::Refund => waiting.may_have_arrived_by(),
            ReviewActionKind::CloseAsNotPaid => Some(Arrival::Transfer),
            ReviewActionKind::Retry
            | ReviewActionKind::ConfirmBankMismatch
            | ReviewActionKind::CloseAsPaid
            | ReviewActionKind::AcknowledgeRefundedButPaid
            | ReviewActionKind::CloseRefusedRefund => None,
        };
        if kind == ReviewActionKind::AcknowledgeRefundedButPaid
            && !self
                .wallet
                .recover_bank_claim(&waiting.debit_request_id(), &reason)
                .await
        {
            return Err(ReviewRefused::BankClaimNotRecovered);
        }
        let asks_the_ledger = kind == ReviewActionKind::CloseRefusedRefund;
        let mut action = ReviewAction {
            remittance_id: id,
            kind,
            status_before: waiting.status,
            reason,
            outcome: ReviewOutcome::Accepted,
            voided_request_id: arrival.map(|arrival| match arrival {
                Arrival::Credit(_) => waiting.credit_request_id(),
                Arrival::Transfer => waiting.transfer_request_id(),
            }),
            approval,
            refund: None,
        };
        if kind.closes() || arrival.is_some() || asks_the_ledger {
            action.outcome = ReviewOutcome::Started;
            if !self.remittances.act(&action).await? {
                return Err(ReviewRefused::NotInReview);
            }
            action.outcome = match (kind.closes(), arrival, action.voided_request_id.clone()) {
                _ if asks_the_ledger => {
                    let ahead_of_bank = self.remittances.was_closed_without_the_bank(id).await?;
                    let answer = self.refund(&waiting, ahead_of_bank).await;
                    let outcome = ReviewOutcome::of_closing_a_refused_refund(&answer);
                    action.refund = Some(answer);
                    outcome
                }
                (true, _, _) => self.closing_outcome(&waiting, kind, &action.reason).await?,
                (false, Some(arrival), Some(request_id)) => {
                    self.refund_outcome(&waiting, arrival, &request_id, &action.reason)
                        .await?
                }
                _ => ReviewOutcome::Accepted,
            };
        }
        failpoint!(self, REVIEW_BEFORE_COMMIT);
        let acted = self.record(&mut action).await?;
        failpoint!(self, REVIEW_AFTER_COMMIT);
        if !acted {
            return Err(ReviewRefused::NotInReview);
        }
        info!(
            remittance_id = %id,
            action = kind.as_str(),
            outcome = action.outcome.as_str(),
            voided_request_id = action.voided_request_id.as_deref(),
            staff = action.reason.staff,
            reason_code = action.reason.code.as_str(),
            "A staff member acted on remittance {id} that waited for review"
        );
        match action.outcome {
            ReviewOutcome::Accepted
            | ReviewOutcome::Started
            | ReviewOutcome::BankSaidPaid
            | ReviewOutcome::BankSaidNotPaid
            | ReviewOutcome::BankVoided
            | ReviewOutcome::ClosedWithoutTheBank
            | ReviewOutcome::RefundClosed
            | ReviewOutcome::LedgerRefunded
            | ReviewOutcome::AlreadyRefunded => {}
            ReviewOutcome::RefundNotConfirmed => {
                let defect = action
                    .refund
                    .as_ref()
                    .and_then(RefundAnswer::refusal)
                    .map(|refused| refused.why)
                    == Some(RefundRefusal::EntryNotPostable);
                return Err(if defect {
                    ReviewRefused::EntryNotPostable
                } else {
                    ReviewRefused::RefundNotConfirmed
                });
            }
            ReviewOutcome::Arrived => {
                let current = self.remittances.find(id).await?;
                let reached = self.drive(current).await?;
                return Err(ReviewRefused::Arrived(reached.status));
            }
            ReviewOutcome::VoidNotConfirmed => return Err(ReviewRefused::VoidNotConfirmed),
            ReviewOutcome::LedgerNotConfirmed => return Err(ReviewRefused::LedgerNotConfirmed),
            ReviewOutcome::NoTransfer => return Err(ReviewRefused::TransferNeverSent),
            ReviewOutcome::BankAnswerUnknown
            | ReviewOutcome::BankStillProcessing
            | ReviewOutcome::BankNotReached
            | ReviewOutcome::TransferBeingSent => return Err(ReviewRefused::BankAnswerUnknown),
        }
        if let Some(moved) = action.moves_to() {
            self.flow.advanced(&waiting, moved);
        }
        let current = self.remittances.find(id).await?;
        Ok(Acted {
            remittance: self.drive(current).await?,
            outcome: action.outcome,
        })
    }
}
