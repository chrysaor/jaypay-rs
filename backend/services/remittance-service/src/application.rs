use std::time::Duration;

use tracing::{error, info};
use uuid::Uuid;

use crate::domain::{
    Arrival, BankAccount, MembershipId, NewRemittance, Outcome, Reason, Receiver, Refusal,
    Remittance, RequestId, ReviewAction, ReviewActionKind, ReviewOutcome, Status, Step, Voiding,
};

pub const HISTORY_SIZE: i64 = 50;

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
}

pub trait Remittances {
    fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> impl Future<Output = Result<Option<Remittance>, StoreFailed>> + Send;

    fn claim(
        &self,
        request: &NewRemittance,
    ) -> impl Future<Output = Result<Remittance, StoreFailed>> + Send;

    fn advance(
        &self,
        id: Uuid,
        from: Status,
        to: Status,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Remittance, StoreFailed>> + Send;

    fn sent_or_received_by(
        &self,
        membership_id: &MembershipId,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn sweep_next(
        &self,
        retry_after: Duration,
        attempts: i32,
        swept: &[Uuid],
    ) -> impl Future<Output = Result<Option<Swept>, StoreFailed>> + Send;

    fn given_up(&self, attempts: i32) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn reviews(
        &self,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<Review>, StoreFailed>> + Send;

    fn act(&self, action: &ReviewAction) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRefused {
    NotInReview,
    DebitNotConfirmed,
    Arrived(Status),
    BankAnswerUnknown,
    VoidNotConfirmed,
    StoreFailed,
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
    ) -> impl Future<Output = Outcome> + Send;

    fn void_transfer(&self, request_id: &str) -> impl Future<Output = Voiding> + Send;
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

    fn refund(
        &self,
        request_id: &str,
        refunded_request_id: &str,
    ) -> impl Future<Output = Outcome> + Send;

    fn confirm_transfer(&self, debit_request_id: &str) -> impl Future<Output = bool> + Send;
}

pub trait FlowSteps {
    fn requested(&self, remittance: &Remittance);

    fn refused(&self, request: &NewRemittance, refusal: Refusal);

    fn advanced(&self, remittance: &Remittance, to: Status);
}

pub trait RemittanceUseCases: Send + Sync + 'static {
    fn request(
        &self,
        requested: NewRemittance,
    ) -> impl Future<Output = Result<Remittance, RemittanceRefused>> + Send;

    fn history(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Vec<Remittance>, StoreFailed>> + Send;

    fn reviews(&self) -> impl Future<Output = Result<Vec<Review>, StoreFailed>> + Send;

    fn act_on_review(
        &self,
        id: Uuid,
        kind: ReviewActionKind,
        reason: Reason,
    ) -> impl Future<Output = Result<Remittance, ReviewRefused>> + Send;
}

#[derive(Clone, Copy, Debug)]
pub struct SweepPolicy {
    pub retry_after: Duration,
    pub attempts: i32,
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
    F: FlowSteps + Sync,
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
        let remittance = match self
            .remittances
            .find_by_request_id(&requested.request_id)
            .await?
        {
            Some(remittance) => remittance,
            None => self.claim(&requested).await?,
        };
        if !remittance.same_request_as(&requested) {
            return Err(RemittanceRefused::RequestIdReused);
        }
        let reached = self.drive(remittance).await?;
        if !reached.status.finished() {
            return Err(RemittanceRefused::NotConfirmed);
        }
        Ok(reached)
    }

    pub async fn given_up(&self) -> Result<i64, StoreFailed> {
        self.remittances.given_up(self.sweep.attempts).await
    }

    pub async fn sweep(&self) -> Result<(), StoreFailed> {
        let mut swept = Vec::new();
        let mut every_drive_ended = true;
        loop {
            failpoint!(self, SWEEP_BEFORE_COMMIT);
            let next = self
                .remittances
                .sweep_next(self.sweep.retry_after, self.sweep.attempts, &swept)
                .await?;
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
        if every_drive_ended {
            Ok(())
        } else {
            Err(StoreFailed)
        }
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

    async fn claim(&self, requested: &NewRemittance) -> Result<Remittance, RemittanceRefused> {
        if let Some(refusal) = self.refusal(requested).await? {
            self.flow.refused(requested, refusal);
            return Err(RemittanceRefused::Refused(refusal));
        }
        failpoint!(self, CLAIM_BEFORE_COMMIT);
        let claimed = self.remittances.claim(requested).await?;
        failpoint!(self, CLAIM_AFTER_COMMIT);
        if claimed.same_request_as(requested) {
            self.flow.requested(&claimed);
        }
        Ok(claimed)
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
        while let Some(step) = current.next_step() {
            let Some(next) = self.take(step, &current).await else {
                break;
            };
            failpoint!(self, before_commit(&step));
            let advanced = self
                .remittances
                .advance(current.id, current.status, next)
                .await?;
            failpoint!(self, after_commit(&step));
            if advanced {
                self.flow.advanced(&current, next);
            }
            current = self.remittances.find(current.id).await?;
        }
        Ok(current)
    }

    async fn take(&self, step: Step<'_>, remittance: &Remittance) -> Option<Status> {
        let request = &remittance.request;
        let outcome = match step {
            Step::Debit => {
                let to_bank_account = matches!(request.receiver, Receiver::BankAccount(_));
                failpoint!(self, DEBIT_BEFORE_CALL);
                let debit = self
                    .wallet
                    .decrease(
                        &remittance.debit_request_id(),
                        &request.from,
                        request.amount,
                        to_bank_account,
                    )
                    .await;
                failpoint!(self, DEBIT_AFTER_CALL);
                debit
            }
            Step::Credit(member) => {
                failpoint!(self, CREDIT_BEFORE_CALL);
                let credit = self
                    .wallet
                    .increase(&remittance.credit_request_id(), member, request.amount)
                    .await;
                failpoint!(self, CREDIT_AFTER_CALL);
                credit
            }
            Step::StartTransfer => Outcome::Succeeded,
            Step::Transfer(account) => {
                failpoint!(self, TRANSFER_BEFORE_CALL);
                let transfer = self
                    .bank
                    .transfer(&remittance.transfer_request_id(), account, request.amount)
                    .await;
                failpoint!(self, TRANSFER_AFTER_CALL);
                if transfer == Outcome::Succeeded {
                    self.confirmed(remittance).await
                } else {
                    transfer
                }
            }
            Step::Refund => {
                failpoint!(self, REFUND_BEFORE_CALL);
                let refund = self
                    .wallet
                    .refund(
                        &remittance.refund_request_id(),
                        &remittance.debit_request_id(),
                    )
                    .await;
                failpoint!(self, REFUND_AFTER_CALL);
                refund
            }
        };
        step.after(outcome)
    }

    async fn void(&self, waiting: &Remittance, arrival: Arrival<'_>, request_id: &str) -> Voiding {
        failpoint!(self, VOID_BEFORE_CALL);
        let voiding = match arrival {
            Arrival::Credit(member) => {
                self.wallet
                    .void_increase(request_id, member, waiting.request.amount)
                    .await
            }
            Arrival::Transfer => self.bank.void_transfer(request_id).await,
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
            let moves_nothing = action.outcome != ReviewOutcome::Accepted
                || matches!(now, Status::Refunding | Status::Refunded);
            if now == action.status_before || !moves_nothing {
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
    F: FlowSteps + Send + Sync + 'static,
{
    async fn request(&self, requested: NewRemittance) -> Result<Remittance, RemittanceRefused> {
        self.request_once(requested).await
    }

    async fn history(&self, membership_id: &MembershipId) -> Result<Vec<Remittance>, StoreFailed> {
        self.remittances
            .sent_or_received_by(membership_id, HISTORY_SIZE)
            .await
    }

    async fn reviews(&self) -> Result<Vec<Review>, StoreFailed> {
        self.remittances.reviews(self.sweep.attempts).await
    }

    async fn act_on_review(
        &self,
        id: Uuid,
        kind: ReviewActionKind,
        reason: Reason,
    ) -> Result<Remittance, ReviewRefused> {
        let waiting = self
            .remittances
            .reviews(self.sweep.attempts)
            .await?
            .into_iter()
            .map(|review| review.remittance)
            .find(|remittance| remittance.id == id)
            .ok_or(ReviewRefused::NotInReview)?;
        if kind == ReviewActionKind::Refund && waiting.status == Status::Requested {
            return Err(ReviewRefused::DebitNotConfirmed);
        }
        let arrival = match kind {
            ReviewActionKind::Refund => waiting.may_have_arrived_by(),
            ReviewActionKind::Retry => None,
        };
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
        };
        if let (Some(arrival), Some(request_id)) = (arrival, action.voided_request_id.clone()) {
            action.outcome = ReviewOutcome::Started;
            if !self.remittances.act(&action).await? {
                return Err(ReviewRefused::NotInReview);
            }
            action.outcome =
                ReviewOutcome::of_a_refund(self.void(&waiting, arrival, &request_id).await);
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
            ReviewOutcome::Accepted | ReviewOutcome::Started => {}
            ReviewOutcome::Arrived => {
                let current = self.remittances.find(id).await?;
                let reached = self.drive(current).await?;
                return Err(ReviewRefused::Arrived(reached.status));
            }
            ReviewOutcome::BankAnswerUnknown => return Err(ReviewRefused::BankAnswerUnknown),
            ReviewOutcome::VoidNotConfirmed => return Err(ReviewRefused::VoidNotConfirmed),
        }
        if let Some(moved) = action.moves_to() {
            self.flow.advanced(&waiting, moved);
        }
        let current = self.remittances.find(id).await?;
        Ok(self.drive(current).await?)
    }
}
