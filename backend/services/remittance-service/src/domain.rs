use time::OffsetDateTime;
use uuid::Uuid;

pub mod ledger_check;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestId(String);

impl RequestId {
    pub fn parse(value: &str) -> Option<Self> {
        let usable = (1..=64).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        usable.then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MembershipId(String);

impl MembershipId {
    pub fn parse(value: &str) -> Option<Self> {
        let number =
            (1..=18).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit());
        number.then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn number(&self) -> i64 {
        self.0.parse().expect("1 to 18 digits fit in an i64")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankAccount {
    pub bank_name: String,
    pub account_number: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Receiver {
    Member(MembershipId),
    BankAccount(BankAccount),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRemittance {
    pub request_id: RequestId,
    pub from: MembershipId,
    pub receiver: Receiver,
    pub amount: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Requested,
    Debited,
    Transferring,
    Completed,
    Failed,
    Refunding,
    Refunded,
    RefundClosed,
}

impl Status {
    pub const UNFINISHED: [Status; 4] = [
        Status::Requested,
        Status::Debited,
        Status::Transferring,
        Status::Refunding,
    ];

    pub fn finished(self) -> bool {
        !Self::UNFINISHED.contains(&self)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Requested => "REQUESTED",
            Status::Debited => "DEBITED",
            Status::Transferring => "TRANSFERRING",
            Status::Completed => "COMPLETED",
            Status::Failed => "FAILED",
            Status::Refunding => "REFUNDING",
            Status::Refunded => "REFUNDED",
            Status::RefundClosed => "REFUND_CLOSED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Status::Requested,
            Status::Debited,
            Status::Transferring,
            Status::Completed,
            Status::Failed,
            Status::Refunding,
            Status::Refunded,
            Status::RefundClosed,
        ]
        .into_iter()
        .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewActionKind {
    Retry,
    Refund,
    ConfirmBankMismatch,
    CloseAsPaid,
    CloseAsNotPaid,
    AcknowledgeRefundedButPaid,
    CloseRefusedRefund,
}

impl ReviewActionKind {
    pub const ALL: [ReviewActionKind; 7] = [
        ReviewActionKind::Retry,
        ReviewActionKind::Refund,
        ReviewActionKind::ConfirmBankMismatch,
        ReviewActionKind::CloseAsPaid,
        ReviewActionKind::CloseAsNotPaid,
        ReviewActionKind::AcknowledgeRefundedButPaid,
        ReviewActionKind::CloseRefusedRefund,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retry => "RETRY",
            Self::Refund => "REFUND",
            Self::ConfirmBankMismatch => "CONFIRM_BANK_MISMATCH",
            Self::CloseAsPaid => "CLOSE_AS_PAID",
            Self::CloseAsNotPaid => "CLOSE_AS_NOT_PAID",
            Self::AcknowledgeRefundedButPaid => "ACKNOWLEDGE_REFUNDED_BUT_PAID",
            Self::CloseRefusedRefund => "CLOSE_REFUSED_REFUND",
        }
    }

    pub fn fits(self, reason: ReviewReason) -> bool {
        match self {
            Self::Retry | Self::Refund => !matches!(
                reason,
                ReviewReason::BankAnswerMismatch | ReviewReason::RefundedButPaid
            ),
            Self::ConfirmBankMismatch => reason == ReviewReason::BankAnswerMismatch,
            Self::CloseAsPaid | Self::CloseAsNotPaid => reason.waits_for_the_bank(),
            Self::AcknowledgeRefundedButPaid => reason == ReviewReason::RefundedButPaid,
            Self::CloseRefusedRefund => reason == ReviewReason::RefundRefused,
        }
    }

    pub fn closes(self) -> bool {
        matches!(self, Self::CloseAsPaid | Self::CloseAsNotPaid)
    }

    pub fn answers_who_decided(self) -> bool {
        self.closes() || self == Self::CloseRefusedRefund
    }

    pub fn needs_approval_by_amount(self) -> bool {
        matches!(self, Self::Refund) || self.closes()
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    pub fn needs_evidence(self) -> bool {
        matches!(
            self,
            Self::Refund
                | Self::ConfirmBankMismatch
                | Self::AcknowledgeRefundedButPaid
                | Self::CloseRefusedRefund
        ) || self.closes()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewReason {
    SweepGaveUp,
    BankStillProcessing,
    BankNotReached,
    BankAnswerMismatch,
    RefundedButPaid,
    RefundRefused,
}

impl ReviewReason {
    pub const ALL: [ReviewReason; 6] = [
        ReviewReason::SweepGaveUp,
        ReviewReason::BankStillProcessing,
        ReviewReason::BankNotReached,
        ReviewReason::BankAnswerMismatch,
        ReviewReason::RefundedButPaid,
        ReviewReason::RefundRefused,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SweepGaveUp => "SWEEP_GAVE_UP",
            Self::BankStillProcessing => "BANK_STILL_PROCESSING",
            Self::BankNotReached => "BANK_NOT_REACHED",
            Self::BankAnswerMismatch => "BANK_ANSWER_MISMATCH",
            Self::RefundedButPaid => "REFUNDED_BUT_PAID",
            Self::RefundRefused => "REFUND_REFUSED",
        }
    }

    pub fn waits_for_the_bank(self) -> bool {
        matches!(self, Self::BankStillProcessing | Self::BankNotReached)
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BankRefusal {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankAnswer {
    Applied,
    Refused(Option<BankRefusal>),
    RefusedButMoved(Option<BankRefusal>),
    NeverReceived,
    Voided,
    StillProcessing,
    BeingSent,
    BankDidNotAnswer,
    NoTransfer,
    BankingDidNotAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settles {
    Arrived,
    NeverArrives,
    Waits,
    MaySend,
}

impl BankAnswer {
    pub const STILL_PROCESSING: &'static str = "STILL_PROCESSING";

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Applied => "APPLIED",
            Self::Refused(_) => "REFUSED",
            Self::RefusedButMoved(_) => "REFUSED_BUT_MOVED",
            Self::NeverReceived => "NEVER_RECEIVED",
            Self::Voided => "VOIDED",
            Self::StillProcessing => Self::STILL_PROCESSING,
            Self::BeingSent => "BEING_SENT",
            Self::BankDidNotAnswer => "BANK_DID_NOT_ANSWER",
            Self::NoTransfer => "NO_TRANSFER",
            Self::BankingDidNotAnswer => "BANKING_DID_NOT_ANSWER",
        }
    }

    pub fn of_an_inquiry(outcome: &str, refusal: Option<BankRefusal>) -> Self {
        match outcome {
            "APPLIED" => Self::Applied,
            "REFUSED" => Self::Refused(refusal),
            "REFUSED_BUT_MOVED" => Self::RefusedButMoved(refusal),
            "NEVER_RECEIVED" => Self::NeverReceived,
            "VOIDED" => Self::Voided,
            "STILL_PROCESSING" => Self::StillProcessing,
            "BEING_SENT" => Self::BeingSent,
            "BANK_DID_NOT_ANSWER" => Self::BankDidNotAnswer,
            "NO_TRANSFER" => Self::NoTransfer,
            _ => Self::BankingDidNotAnswer,
        }
    }

    pub fn settles(&self) -> Settles {
        match self {
            Self::Applied | Self::RefusedButMoved(_) => Settles::Arrived,
            Self::Refused(_) | Self::NeverReceived | Self::Voided => Settles::NeverArrives,
            Self::StillProcessing
            | Self::BeingSent
            | Self::BankDidNotAnswer
            | Self::BankingDidNotAnswer => Settles::Waits,
            Self::NoTransfer => Settles::MaySend,
        }
    }

    pub fn refusal(&self) -> Option<&BankRefusal> {
        match self {
            Self::Refused(refusal) | Self::RefusedButMoved(refusal) => refusal.as_ref(),
            _ => None,
        }
    }

    pub fn contradicts_the_money(&self) -> bool {
        matches!(self, Self::RefusedButMoved(_))
    }

    pub fn did_not_reach_the_bank(&self) -> bool {
        matches!(
            self,
            Self::BeingSent | Self::BankDidNotAnswer | Self::BankingDidNotAnswer
        )
    }

    pub fn why_a_refund_waits(&self) -> Option<ReviewOutcome> {
        match self {
            Self::StillProcessing => Some(ReviewOutcome::BankStillProcessing),
            Self::BeingSent => Some(ReviewOutcome::TransferBeingSent),
            Self::BankDidNotAnswer | Self::BankingDidNotAnswer => {
                Some(ReviewOutcome::BankNotReached)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BankState {
    pub answer: Option<String>,
    pub answered_at: Option<OffsetDateTime>,
    pub processing_since: Option<OffsetDateTime>,
    pub refusal: Option<BankRefusal>,
    pub answer_mismatch: bool,
    pub unreached_since: Option<OffsetDateTime>,
    pub paid_after_refund: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundRefusal {
    NoDecrease,
    DecreaseNotApplied,
    AlreadyRefunded,
    RefundedInPart,
    NotWaitingForTheBank,
    NotRefundable,
    EntryNotPostable,
}

impl RefundRefusal {
    pub const ALL: [RefundRefusal; 7] = [
        RefundRefusal::NoDecrease,
        RefundRefusal::DecreaseNotApplied,
        RefundRefusal::AlreadyRefunded,
        RefundRefusal::RefundedInPart,
        RefundRefusal::NotWaitingForTheBank,
        RefundRefusal::NotRefundable,
        RefundRefusal::EntryNotPostable,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoDecrease => "NO_DECREASE",
            Self::DecreaseNotApplied => "DECREASE_NOT_APPLIED",
            Self::AlreadyRefunded => "ALREADY_REFUNDED",
            Self::RefundedInPart => "REFUNDED_IN_PART",
            Self::NotWaitingForTheBank => "NOT_WAITING_FOR_THE_BANK",
            Self::NotRefundable => "NOT_REFUNDABLE",
            Self::EntryNotPostable => "ENTRY_NOT_POSTABLE",
        }
    }

    pub fn named(name: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|refusal| Some(refusal.as_str()) == name)
            .unwrap_or(Self::NotRefundable)
    }

    pub fn means(self) -> &'static str {
        match self {
            Self::NoDecrease => "the ledger holds no debit of this remittance",
            Self::DecreaseNotApplied => "the ledger did not apply the debit of this remittance",
            Self::AlreadyRefunded => {
                "another request already refunded the debit of this remittance"
            }
            Self::RefundedInPart => "a part of the debit of this remittance was already refunded",
            Self::NotWaitingForTheBank => {
                "the refund was asked ahead of the bank and the debit of this remittance does not wait for the bank"
            }
            Self::NotRefundable => "the ledger gave no reason that this version reads",
            Self::EntryNotPostable => {
                "the ledger cannot post the entry of the refund, so it is asked again only once the defect is fixed"
            }
        }
    }

    pub fn leaves_nothing_to_refund(self) -> bool {
        self == Self::AlreadyRefunded
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundRefused {
    pub why: RefundRefusal,
    pub refunded_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundAnswer {
    Refunded,
    Refused(RefundRefused),
    Unconfirmed,
}

impl RefundAnswer {
    pub fn refused(why: RefundRefusal) -> Self {
        Self::Refused(RefundRefused {
            why,
            refunded_by: None,
        })
    }

    pub fn ends_as(&self) -> Option<Status> {
        match self {
            Self::Refunded => Some(Status::Refunded),
            Self::Refused(refused) if refused.why.leaves_nothing_to_refund() => {
                Some(Status::Refunded)
            }
            Self::Refused(_) | Self::Unconfirmed => None,
        }
    }

    pub fn refusal(&self) -> Option<&RefundRefused> {
        match self {
            Self::Refused(refused) => Some(refused),
            Self::Refunded | Self::Unconfirmed => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefundState {
    pub refusal: Option<RefundRefusal>,
    pub refused_at: Option<OffsetDateTime>,
    pub refunded_by: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReasonCode {
    SystemFault,
    ConfirmedWithTheOtherSide,
    CustomerRequest,
    Other,
}

impl ReasonCode {
    pub const ALL: [ReasonCode; 4] = [
        ReasonCode::SystemFault,
        ReasonCode::ConfirmedWithTheOtherSide,
        ReasonCode::CustomerRequest,
        ReasonCode::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SystemFault => "SYSTEM_FAULT",
            Self::ConfirmedWithTheOtherSide => "CONFIRMED_WITH_THE_OTHER_SIDE",
            Self::CustomerRequest => "CUSTOMER_REQUEST",
            Self::Other => "OTHER",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub code: ReasonCode,
    pub note: String,
    pub reference: Option<String>,
    pub staff: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voiding {
    Voided,
    Applied,
    BankAnswerUnknown,
    ClosedByHand,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewOutcome {
    Accepted,
    Started,
    Arrived,
    BankAnswerUnknown,
    VoidNotConfirmed,
    BankStillProcessing,
    BankNotReached,
    TransferBeingSent,
    BankSaidPaid,
    BankSaidNotPaid,
    BankVoided,
    ClosedWithoutTheBank,
    LedgerNotConfirmed,
    NoTransfer,
    RefundClosed,
    LedgerRefunded,
    AlreadyRefunded,
    RefundNotConfirmed,
}

impl ReviewOutcome {
    pub const ALL: [ReviewOutcome; 18] = [
        ReviewOutcome::Accepted,
        ReviewOutcome::Started,
        ReviewOutcome::Arrived,
        ReviewOutcome::BankAnswerUnknown,
        ReviewOutcome::VoidNotConfirmed,
        ReviewOutcome::BankStillProcessing,
        ReviewOutcome::BankNotReached,
        ReviewOutcome::TransferBeingSent,
        ReviewOutcome::BankSaidPaid,
        ReviewOutcome::BankSaidNotPaid,
        ReviewOutcome::BankVoided,
        ReviewOutcome::ClosedWithoutTheBank,
        ReviewOutcome::LedgerNotConfirmed,
        ReviewOutcome::NoTransfer,
        ReviewOutcome::RefundClosed,
        ReviewOutcome::LedgerRefunded,
        ReviewOutcome::AlreadyRefunded,
        ReviewOutcome::RefundNotConfirmed,
    ];

    pub fn of_closing_a_refused_refund(answer: &RefundAnswer) -> Self {
        match answer {
            RefundAnswer::Refunded => Self::LedgerRefunded,
            RefundAnswer::Refused(refused) if refused.why.leaves_nothing_to_refund() => {
                Self::AlreadyRefunded
            }
            RefundAnswer::Refused(refused) if refused.why == RefundRefusal::EntryNotPostable => {
                Self::RefundNotConfirmed
            }
            RefundAnswer::Refused(_) => Self::RefundClosed,
            RefundAnswer::Unconfirmed => Self::RefundNotConfirmed,
        }
    }

    pub fn of_a_refund(voiding: Voiding) -> Self {
        match voiding {
            Voiding::Voided => Self::Accepted,
            Voiding::Applied => Self::Arrived,
            Voiding::BankAnswerUnknown => Self::TransferBeingSent,
            Voiding::ClosedByHand | Voiding::Unconfirmed => Self::VoidNotConfirmed,
        }
    }

    pub fn of_closing_as_not_paid(voiding: Voiding) -> Self {
        match voiding {
            Voiding::Voided => Self::BankVoided,
            Voiding::Applied => Self::BankSaidPaid,
            Voiding::ClosedByHand => Self::ClosedWithoutTheBank,
            Voiding::BankAnswerUnknown | Voiding::Unconfirmed => Self::VoidNotConfirmed,
        }
    }

    pub fn took_effect(self) -> bool {
        matches!(
            self,
            Self::Accepted
                | Self::BankSaidPaid
                | Self::BankSaidNotPaid
                | Self::BankVoided
                | Self::ClosedWithoutTheBank
                | Self::RefundClosed
                | Self::LedgerRefunded
                | Self::AlreadyRefunded
        )
    }

    pub fn decided_by_the_bank(self) -> bool {
        matches!(self, Self::BankSaidPaid | Self::BankSaidNotPaid)
    }

    pub fn decided_by_the_ledger(self) -> bool {
        matches!(self, Self::LedgerRefunded | Self::AlreadyRefunded)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "ACCEPTED",
            Self::Started => "STARTED",
            Self::Arrived => "ARRIVED",
            Self::BankAnswerUnknown => "BANK_ANSWER_UNKNOWN",
            Self::VoidNotConfirmed => "VOID_NOT_CONFIRMED",
            Self::BankStillProcessing => "BANK_STILL_PROCESSING",
            Self::BankNotReached => "BANK_NOT_REACHED",
            Self::TransferBeingSent => "TRANSFER_BEING_SENT",
            Self::BankSaidPaid => "BANK_SAID_PAID",
            Self::BankSaidNotPaid => "BANK_SAID_NOT_PAID",
            Self::BankVoided => "BANK_VOIDED",
            Self::ClosedWithoutTheBank => "CLOSED_WITHOUT_THE_BANK",
            Self::LedgerNotConfirmed => "LEDGER_NOT_CONFIRMED",
            Self::NoTransfer => "NO_TRANSFER",
            Self::RefundClosed => "REFUND_CLOSED",
            Self::LedgerRefunded => "LEDGER_REFUNDED",
            Self::AlreadyRefunded => "ALREADY_REFUNDED",
            Self::RefundNotConfirmed => "REFUND_NOT_CONFIRMED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_str() == value)
    }

    pub fn why_an_action_was_refused(self) -> Option<&'static str> {
        match self {
            Self::Accepted
            | Self::BankSaidPaid
            | Self::BankSaidNotPaid
            | Self::BankVoided
            | Self::ClosedWithoutTheBank
            | Self::RefundClosed
            | Self::LedgerRefunded
            | Self::AlreadyRefunded => None,
            Self::RefundNotConfirmed => Some(
                "Closing the refused refund was refused because the ledger did not answer whether it still refuses the refund. Close it again",
            ),
            Self::Started => {
                Some("A refund was started and its outcome was not recorded. Refund again")
            }
            Self::Arrived => Some(
                "A refund was refused because the money arrived at the receiver. Try again to complete the remittance",
            ),
            Self::BankAnswerUnknown => Some(
                "A refund was refused because the bank may have been asked to send the transfer and its answer is not known. Try again to ask the bank",
            ),
            Self::VoidNotConfirmed => Some(
                "A refund was refused because the service that would move the money did not confirm that it never will. Refund again",
            ),
            Self::BankStillProcessing => Some(
                "A refund was refused because the bank answered that it still processes the transfer. The sweep asks the bank again",
            ),
            Self::BankNotReached => Some(
                "A refund was refused because the inquiry did not reach the bank. The sweep asks the bank again",
            ),
            Self::TransferBeingSent => Some(
                "A refund was refused because the transfer was being sent to the bank at that moment. The sweep asks the bank again",
            ),
            Self::LedgerNotConfirmed => Some(
                "Closing as paid was refused because the ledger did not confirm the transfer. Close it again",
            ),
            Self::NoTransfer => Some(
                "Closing as paid was refused because banking-service has no record of the transfer, so it never reached the bank. The sweep sends it under the same request id",
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewAction {
    pub remittance_id: Uuid,
    pub kind: ReviewActionKind,
    pub status_before: Status,
    pub reason: Reason,
    pub outcome: ReviewOutcome,
    pub voided_request_id: Option<String>,
    pub approval: Option<i64>,
    pub refund: Option<RefundAnswer>,
}

impl ReviewAction {
    pub fn moves_to(&self) -> Option<Status> {
        use ReviewActionKind::{CloseAsNotPaid, CloseAsPaid, CloseRefusedRefund, Refund};
        use ReviewOutcome::{
            Accepted, AlreadyRefunded, BankSaidNotPaid, BankSaidPaid, BankVoided,
            ClosedWithoutTheBank, LedgerRefunded, RefundClosed,
        };
        match (self.kind, self.outcome, self.status_before) {
            (CloseRefusedRefund, RefundClosed, Status::Refunding) => Some(Status::RefundClosed),
            (CloseRefusedRefund, LedgerRefunded | AlreadyRefunded, Status::Refunding) => {
                Some(Status::Refunded)
            }
            (Refund, Accepted, Status::Debited | Status::Transferring)
            | (CloseAsNotPaid, BankVoided | ClosedWithoutTheBank, Status::Transferring)
            | (CloseAsPaid | CloseAsNotPaid, BankSaidNotPaid, Status::Transferring) => {
                Some(Status::Refunding)
            }
            (CloseAsPaid, Accepted, Status::Transferring)
            | (CloseAsPaid | CloseAsNotPaid, BankSaidPaid, Status::Transferring) => {
                Some(Status::Completed)
            }
            _ => None,
        }
    }

    pub fn already_reached(&self, now: Status) -> bool {
        match self.moves_to() {
            None => true,
            Some(Status::Refunding) => matches!(now, Status::Refunding | Status::Refunded),
            Some(target) => now == target,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival<'a> {
    Credit(&'a MembershipId),
    Transfer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed,
    Unconfirmed,
    NotPostable,
}

impl Outcome {
    pub fn of_the_void(voiding: Voiding) -> Self {
        match voiding {
            Voiding::Voided => Self::Failed,
            Voiding::Applied => Self::Succeeded,
            Voiding::BankAnswerUnknown | Voiding::ClosedByHand | Voiding::Unconfirmed => {
                Self::Unconfirmed
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    Debit,
    Credit(&'a MembershipId),
    StartTransfer,
    Transfer(&'a BankAccount),
    Refund,
}

impl Step<'_> {
    pub fn after(self, outcome: Outcome) -> Option<Status> {
        match (self, outcome) {
            (Step::StartTransfer, _) => Some(Status::Transferring),
            (_, Outcome::Unconfirmed | Outcome::NotPostable) => None,
            (Step::Debit, Outcome::Succeeded) => Some(Status::Debited),
            (Step::Debit, Outcome::Failed) => Some(Status::Failed),
            (Step::Credit(_) | Step::Transfer(_), Outcome::Succeeded) => Some(Status::Completed),
            (Step::Credit(_) | Step::Transfer(_), Outcome::Failed) => Some(Status::Refunding),
            (Step::Refund, Outcome::Succeeded) => Some(Status::Refunded),
            (Step::Refund, Outcome::Failed) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remittance {
    pub id: Uuid,
    pub request: NewRemittance,
    pub status: Status,
    pub requested_at: OffsetDateTime,
    pub bank: BankState,
    pub refund: RefundState,
}

impl Remittance {
    pub fn next_step(&self) -> Option<Step<'_>> {
        match (self.status, &self.request.receiver) {
            (Status::Requested, _) => Some(Step::Debit),
            (Status::Debited, Receiver::Member(member)) => Some(Step::Credit(member)),
            (Status::Debited, Receiver::BankAccount(_)) => Some(Step::StartTransfer),
            (Status::Transferring, Receiver::BankAccount(account)) => Some(Step::Transfer(account)),
            (Status::Transferring, Receiver::Member(_)) => None,
            (Status::Refunding, _) => Some(Step::Refund),
            (Status::Completed | Status::Failed | Status::Refunded | Status::RefundClosed, _) => {
                None
            }
        }
    }

    pub fn may_have_arrived_by(&self) -> Option<Arrival<'_>> {
        match (self.status, &self.request.receiver) {
            (Status::Debited, Receiver::Member(member)) => Some(Arrival::Credit(member)),
            (Status::Transferring, Receiver::BankAccount(_)) => Some(Arrival::Transfer),
            _ => None,
        }
    }

    pub fn waits_for(&self) -> &'static str {
        match (self.status, &self.request.receiver) {
            (Status::Requested, _) => "The debit of the sender is not confirmed",
            (Status::Debited, Receiver::Member(_)) => {
                "The sender is debited and the credit of the receiver is not confirmed"
            }
            (Status::Transferring, _) if self.bank.answer.is_some() => {
                "The sender is debited and the bank has not settled the transfer"
            }
            (Status::Debited | Status::Transferring, _) => {
                "The sender is debited and the bank transfer is not confirmed"
            }
            (Status::Refunding, _) => "The refund of the sender is not confirmed",
            (Status::Completed | Status::Failed | Status::Refunded | Status::RefundClosed, _) => {
                "Nothing"
            }
        }
    }

    pub fn same_request_as(&self, request: &NewRemittance) -> bool {
        self.request == *request
    }

    pub fn debit_request_id(&self) -> String {
        self.money_request_id("decrease")
    }

    pub fn credit_request_id(&self) -> String {
        self.money_request_id("increase")
    }

    pub fn refund_request_id(&self) -> String {
        self.money_request_id("refund")
    }

    pub fn transfer_request_id(&self) -> String {
        self.money_request_id("transfer")
    }

    fn money_request_id(&self, move_name: &str) -> String {
        money_request_id(self.id, move_name)
    }
}

fn money_request_id(remittance_id: Uuid, move_name: &str) -> String {
    format!("remittance-{remittance_id}-{move_name}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    InvalidSender,
    InvalidReceiver,
    InvalidBankAccount,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remittance(status: Status, receiver: Receiver) -> Remittance {
        Remittance {
            id: Uuid::nil(),
            request: NewRemittance {
                request_id: RequestId::parse("r-1").unwrap(),
                from: MembershipId::parse("1").unwrap(),
                receiver,
                amount: 1000,
            },
            status,
            requested_at: OffsetDateTime::UNIX_EPOCH,
            bank: BankState::default(),
            refund: RefundState::default(),
        }
    }

    fn member() -> Receiver {
        Receiver::Member(MembershipId::parse("2").unwrap())
    }

    fn bank() -> Receiver {
        Receiver::BankAccount(BankAccount {
            bank_name: "Jay Bank".into(),
            account_number: "1002".into(),
        })
    }

    #[test]
    fn a_request_id_is_1_to_64_letters_digits_dashes_or_underscores() {
        assert!(RequestId::parse("a-Z_9").is_some());
        assert!(RequestId::parse(&"x".repeat(64)).is_some());
        for unusable in ["", "has spaces", "é", &"x".repeat(65)] {
            assert_eq!(RequestId::parse(unusable), None, "{unusable}");
        }
    }

    #[test]
    fn a_membership_id_is_1_to_18_digits() {
        assert_eq!(MembershipId::parse("007").unwrap().number(), 7);
        assert_eq!(
            MembershipId::parse("999999999999999999").unwrap().number(),
            999_999_999_999_999_999
        );
        for not_a_number in ["", "-1", "1.0", "not-a-number", "1234567890123456789", "١"] {
            assert_eq!(MembershipId::parse(not_a_number), None, "{not_a_number}");
        }
    }

    #[test]
    fn a_member_remittance_is_debited_then_credited_and_refunded_when_the_credit_fails() {
        let debit = remittance(Status::Requested, member());
        assert_eq!(debit.next_step(), Some(Step::Debit));
        assert_eq!(Step::Debit.after(Outcome::Succeeded), Some(Status::Debited));
        assert_eq!(Step::Debit.after(Outcome::Failed), Some(Status::Failed));

        let credit = remittance(Status::Debited, member());
        let receiver = MembershipId::parse("2").unwrap();
        assert_eq!(credit.next_step(), Some(Step::Credit(&receiver)));
        assert_eq!(
            Step::Credit(&receiver).after(Outcome::Succeeded),
            Some(Status::Completed)
        );
        assert_eq!(
            Step::Credit(&receiver).after(Outcome::Failed),
            Some(Status::Refunding)
        );

        assert_eq!(
            remittance(Status::Refunding, member()).next_step(),
            Some(Step::Refund)
        );
        assert_eq!(
            Step::Refund.after(Outcome::Succeeded),
            Some(Status::Refunded)
        );
    }

    #[test]
    fn a_bank_remittance_is_debited_then_transferred_and_refunded_when_the_bank_refuses() {
        assert_eq!(
            remittance(Status::Debited, bank()).next_step(),
            Some(Step::StartTransfer)
        );
        assert_eq!(
            Step::StartTransfer.after(Outcome::Succeeded),
            Some(Status::Transferring)
        );
        let transferring = remittance(Status::Transferring, bank());
        let Some(Step::Transfer(account)) = transferring.next_step() else {
            panic!("a transferring bank remittance transfers");
        };
        assert_eq!(account.account_number, "1002");
        assert_eq!(
            Step::Transfer(account).after(Outcome::Succeeded),
            Some(Status::Completed)
        );
        assert_eq!(
            Step::Transfer(account).after(Outcome::Failed),
            Some(Status::Refunding)
        );
    }

    #[test]
    fn nothing_moves_on_an_unconfirmed_call_or_a_refused_refund_or_a_finished_remittance() {
        let receiver = MembershipId::parse("2").unwrap();
        for step in [Step::Debit, Step::Credit(&receiver), Step::Refund] {
            assert_eq!(step.after(Outcome::Unconfirmed), None, "{step:?}");
            assert_eq!(step.after(Outcome::NotPostable), None, "{step:?}");
        }
        assert_eq!(Step::Refund.after(Outcome::Failed), None);
        for finished in [
            Status::Completed,
            Status::Failed,
            Status::Refunded,
            Status::RefundClosed,
        ] {
            assert!(finished.finished());
            assert_eq!(remittance(finished, member()).next_step(), None);
        }
    }

    #[test]
    fn only_a_credit_or_a_transfer_that_was_sent_may_have_arrived() {
        let receiver = MembershipId::parse("2").unwrap();
        assert_eq!(
            remittance(Status::Debited, member()).may_have_arrived_by(),
            Some(Arrival::Credit(&receiver))
        );
        assert_eq!(
            remittance(Status::Transferring, bank()).may_have_arrived_by(),
            Some(Arrival::Transfer)
        );
        assert_eq!(
            remittance(Status::Debited, bank()).may_have_arrived_by(),
            None
        );
        for status in [
            Status::Requested,
            Status::Refunding,
            Status::Completed,
            Status::Failed,
            Status::Refunded,
        ] {
            for receiver in [member(), bank()] {
                assert_eq!(
                    remittance(status, receiver).may_have_arrived_by(),
                    None,
                    "{status:?}"
                );
            }
        }
    }

    #[test]
    fn a_refund_by_hand_moves_a_remittance_only_once_its_arrival_is_void() {
        let action = |status_before, voiding| ReviewAction {
            remittance_id: Uuid::nil(),
            kind: ReviewActionKind::Refund,
            status_before,
            reason: Reason {
                code: ReasonCode::SystemFault,
                note: "why".into(),
                reference: None,
                staff: "staff".into(),
            },
            outcome: ReviewOutcome::of_a_refund(voiding),
            voided_request_id: None,
            approval: None,
            refund: None,
        };
        for status in [Status::Debited, Status::Transferring] {
            assert_eq!(
                action(status, Voiding::Voided).moves_to(),
                Some(Status::Refunding)
            );
            for refused in [
                Voiding::Applied,
                Voiding::BankAnswerUnknown,
                Voiding::ClosedByHand,
                Voiding::Unconfirmed,
            ] {
                assert_eq!(action(status, refused).moves_to(), None, "{refused:?}");
            }
        }
        for status in [Status::Refunding, Status::Refunded] {
            assert_eq!(action(status, Voiding::Voided).moves_to(), None);
        }
        for outcome in ReviewOutcome::ALL {
            assert_eq!(ReviewOutcome::parse(outcome.as_str()), Some(outcome));
            assert_eq!(
                outcome.why_an_action_was_refused().is_none(),
                matches!(
                    outcome,
                    ReviewOutcome::Accepted
                        | ReviewOutcome::BankVoided
                        | ReviewOutcome::ClosedWithoutTheBank
                        | ReviewOutcome::RefundClosed
                ) || outcome.decided_by_the_bank()
                    || outcome.decided_by_the_ledger()
            );
        }
    }

    #[test]
    fn a_closing_by_hand_moves_a_transfer_where_the_person_or_the_answer_of_the_bank_says_and_nowhere_else()
     {
        let action = |kind, status_before, outcome| ReviewAction {
            remittance_id: Uuid::nil(),
            kind,
            status_before,
            reason: Reason {
                code: ReasonCode::ConfirmedWithTheOtherSide,
                note: "why".into(),
                reference: Some("STATEMENT-7".into()),
                staff: "staff".into(),
            },
            outcome,
            voided_request_id: None,
            approval: None,
            refund: None,
        };
        let paid = ReviewActionKind::CloseAsPaid;
        let not_paid = ReviewActionKind::CloseAsNotPaid;
        let cases = [
            (paid, ReviewOutcome::Accepted, Some(Status::Completed)),
            (not_paid, ReviewOutcome::BankVoided, Some(Status::Refunding)),
            (
                not_paid,
                ReviewOutcome::ClosedWithoutTheBank,
                Some(Status::Refunding),
            ),
            (not_paid, ReviewOutcome::Accepted, None),
            (
                paid,
                ReviewOutcome::BankSaidNotPaid,
                Some(Status::Refunding),
            ),
            (
                not_paid,
                ReviewOutcome::BankSaidPaid,
                Some(Status::Completed),
            ),
            (paid, ReviewOutcome::BankSaidPaid, Some(Status::Completed)),
            (
                not_paid,
                ReviewOutcome::BankSaidNotPaid,
                Some(Status::Refunding),
            ),
        ];
        for (kind, outcome, to) in cases {
            assert_eq!(
                action(kind, Status::Transferring, outcome).moves_to(),
                to,
                "{kind:?} {outcome:?}"
            );
            for before in [Status::Completed, Status::Refunding, Status::Refunded] {
                assert_eq!(action(kind, before, outcome).moves_to(), None);
            }
        }
        for refused in [
            ReviewOutcome::Started,
            ReviewOutcome::Arrived,
            ReviewOutcome::VoidNotConfirmed,
            ReviewOutcome::LedgerNotConfirmed,
            ReviewOutcome::NoTransfer,
        ] {
            for kind in [paid, not_paid] {
                assert_eq!(action(kind, Status::Transferring, refused).moves_to(), None);
            }
        }
        let refunds = action(
            not_paid,
            Status::Transferring,
            ReviewOutcome::ClosedWithoutTheBank,
        );
        assert!(refunds.already_reached(Status::Refunded));
        assert!(!refunds.already_reached(Status::Completed));
        let completes = action(paid, Status::Transferring, ReviewOutcome::Accepted);
        assert!(completes.already_reached(Status::Completed));
        assert!(!completes.already_reached(Status::Refunded));
        assert_eq!(
            [
                Voiding::Voided,
                Voiding::Applied,
                Voiding::BankAnswerUnknown,
                Voiding::ClosedByHand,
                Voiding::Unconfirmed
            ]
            .map(ReviewOutcome::of_closing_as_not_paid),
            [
                ReviewOutcome::BankVoided,
                ReviewOutcome::BankSaidPaid,
                ReviewOutcome::VoidNotConfirmed,
                ReviewOutcome::ClosedWithoutTheBank,
                ReviewOutcome::VoidNotConfirmed
            ]
        );
    }

    #[test]
    fn each_answer_of_the_bank_settles_a_transfer_as_arrived_never_arriving_waiting_or_safe_to_send()
     {
        let refusal = Some(BankRefusal {
            code: "LIMIT_EXCEEDED".into(),
            message: "Daily limit exceeded".into(),
        });
        let cases = [
            (BankAnswer::Applied, Settles::Arrived, None),
            (
                BankAnswer::RefusedButMoved(refusal.clone()),
                Settles::Arrived,
                None,
            ),
            (
                BankAnswer::Refused(refusal.clone()),
                Settles::NeverArrives,
                None,
            ),
            (BankAnswer::NeverReceived, Settles::NeverArrives, None),
            (BankAnswer::Voided, Settles::NeverArrives, None),
            (
                BankAnswer::StillProcessing,
                Settles::Waits,
                Some(ReviewOutcome::BankStillProcessing),
            ),
            (
                BankAnswer::BeingSent,
                Settles::Waits,
                Some(ReviewOutcome::TransferBeingSent),
            ),
            (
                BankAnswer::BankDidNotAnswer,
                Settles::Waits,
                Some(ReviewOutcome::BankNotReached),
            ),
            (
                BankAnswer::BankingDidNotAnswer,
                Settles::Waits,
                Some(ReviewOutcome::BankNotReached),
            ),
            (BankAnswer::NoTransfer, Settles::MaySend, None),
        ];
        for (answer, settles, waits) in cases {
            assert_eq!(answer.settles(), settles, "{answer:?}");
            assert_eq!(answer.why_a_refund_waits(), waits, "{answer:?}");
            assert_eq!(
                BankAnswer::of_an_inquiry(answer.as_str(), answer.refusal().cloned()),
                answer
            );
            assert_eq!(
                answer.contradicts_the_money(),
                matches!(answer, BankAnswer::RefusedButMoved(_))
            );
        }
        assert_eq!(
            BankAnswer::of_an_inquiry("ADDED_IN_A_LATER_VERSION", None),
            BankAnswer::BankingDidNotAnswer
        );
    }

    #[test]
    fn a_mismatch_and_a_refund_the_bank_paid_each_fit_only_their_own_confirmation() {
        for reason in ReviewReason::ALL {
            assert_eq!(ReviewReason::parse(reason.as_str()), Some(reason));
            assert_eq!(
                ReviewActionKind::ConfirmBankMismatch.fits(reason),
                reason == ReviewReason::BankAnswerMismatch
            );
            assert_eq!(
                ReviewActionKind::AcknowledgeRefundedButPaid.fits(reason),
                reason == ReviewReason::RefundedButPaid
            );
            assert_eq!(
                ReviewActionKind::CloseRefusedRefund.fits(reason),
                reason == ReviewReason::RefundRefused
            );
            for kind in [ReviewActionKind::Retry, ReviewActionKind::Refund] {
                assert_eq!(
                    kind.fits(reason),
                    !matches!(
                        reason,
                        ReviewReason::BankAnswerMismatch | ReviewReason::RefundedButPaid
                    )
                );
            }
        }
    }

    #[test]
    fn a_closing_fits_only_a_transfer_the_bank_still_processes_or_that_does_not_reach_it_and_needs_evidence()
     {
        for reason in ReviewReason::ALL {
            for kind in [
                ReviewActionKind::CloseAsPaid,
                ReviewActionKind::CloseAsNotPaid,
            ] {
                assert_eq!(
                    kind.fits(reason),
                    matches!(
                        reason,
                        ReviewReason::BankStillProcessing | ReviewReason::BankNotReached
                    ),
                    "{kind:?} {reason:?}"
                );
            }
        }
        for kind in ReviewActionKind::ALL {
            assert_eq!(
                kind.needs_evidence(),
                kind != ReviewActionKind::Retry,
                "{kind:?}"
            );
        }
        for answer in [
            BankAnswer::BeingSent,
            BankAnswer::BankDidNotAnswer,
            BankAnswer::BankingDidNotAnswer,
        ] {
            assert!(answer.did_not_reach_the_bank(), "{answer:?}");
        }
        for answer in [
            BankAnswer::StillProcessing,
            BankAnswer::Applied,
            BankAnswer::NoTransfer,
            BankAnswer::NeverReceived,
        ] {
            assert!(!answer.did_not_reach_the_bank(), "{answer:?}");
        }
    }

    #[test]
    fn a_refused_refund_ends_by_itself_only_when_nothing_is_left_to_refund() {
        for why in RefundRefusal::ALL {
            assert_eq!(RefundRefusal::named(Some(why.as_str())), why);
            assert!(!why.means().is_empty());
            let answer = RefundAnswer::refused(why);
            let ends = why == RefundRefusal::AlreadyRefunded;
            assert_eq!(
                answer.ends_as(),
                ends.then_some(Status::Refunded),
                "{why:?}"
            );
            assert_eq!(
                ReviewOutcome::of_closing_a_refused_refund(&answer),
                match why {
                    RefundRefusal::AlreadyRefunded => ReviewOutcome::AlreadyRefunded,
                    RefundRefusal::EntryNotPostable => ReviewOutcome::RefundNotConfirmed,
                    _ => ReviewOutcome::RefundClosed,
                }
            );
        }
        for unnamed in [None, Some("ADDED_IN_A_LATER_VERSION")] {
            assert_eq!(RefundRefusal::named(unnamed), RefundRefusal::NotRefundable);
        }
        assert_eq!(RefundAnswer::Refunded.ends_as(), Some(Status::Refunded));
        assert_eq!(RefundAnswer::Unconfirmed.ends_as(), None);
        assert_eq!(
            ReviewOutcome::of_closing_a_refused_refund(&RefundAnswer::Refunded),
            ReviewOutcome::LedgerRefunded
        );
        assert_eq!(
            ReviewOutcome::of_closing_a_refused_refund(&RefundAnswer::Unconfirmed),
            ReviewOutcome::RefundNotConfirmed
        );
    }

    #[test]
    fn closing_a_refused_refund_moves_only_a_refunding_remittance_and_never_asks_for_approval() {
        let action = |status_before, outcome| ReviewAction {
            remittance_id: Uuid::nil(),
            kind: ReviewActionKind::CloseRefusedRefund,
            status_before,
            reason: Reason {
                code: ReasonCode::ConfirmedWithTheOtherSide,
                note: "why".into(),
                reference: Some("ADJ-7".into()),
                staff: "staff".into(),
            },
            outcome,
            voided_request_id: None,
            approval: None,
            refund: None,
        };
        let cases = [
            (ReviewOutcome::RefundClosed, Some(Status::RefundClosed)),
            (ReviewOutcome::LedgerRefunded, Some(Status::Refunded)),
            (ReviewOutcome::AlreadyRefunded, Some(Status::Refunded)),
            (ReviewOutcome::RefundNotConfirmed, None),
            (ReviewOutcome::Started, None),
        ];
        for (outcome, to) in cases {
            assert_eq!(action(Status::Refunding, outcome).moves_to(), to);
            assert_eq!(outcome.took_effect(), to.is_some(), "{outcome:?}");
            for before in [Status::Debited, Status::Refunded, Status::RefundClosed] {
                assert_eq!(action(before, outcome).moves_to(), None);
            }
        }
        let closes = ReviewActionKind::CloseRefusedRefund;
        assert!(!closes.needs_approval_by_amount());
        assert!(!closes.closes());
        assert!(closes.answers_who_decided());
        assert!(
            action(Status::Refunding, ReviewOutcome::LedgerRefunded)
                .already_reached(Status::Refunded)
        );
        assert!(
            !action(Status::Refunding, ReviewOutcome::RefundClosed)
                .already_reached(Status::Refunded)
        );
    }

    #[test]
    fn writes_and_reads_every_status_by_its_stored_name() {
        for status in Status::UNFINISHED.into_iter().chain([
            Status::Completed,
            Status::Failed,
            Status::Refunded,
            Status::RefundClosed,
        ]) {
            assert_eq!(Status::parse(status.as_str()), Some(status));
        }
        assert_eq!(Status::parse("ADDED_IN_A_LATER_VERSION"), None);
    }

    #[test]
    fn names_every_money_move_after_the_remittance() {
        let remittance = remittance(Status::Requested, member());

        assert_eq!(
            remittance.debit_request_id(),
            "remittance-00000000-0000-0000-0000-000000000000-decrease"
        );
        assert!(remittance.credit_request_id().ends_with("-increase"));
        assert!(remittance.refund_request_id().ends_with("-refund"));
        assert!(remittance.transfer_request_id().ends_with("-transfer"));
    }
}
