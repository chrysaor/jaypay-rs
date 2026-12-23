use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use tracing::{error, info, warn};

mod exports;
mod webhooks;

pub use exports::{ExportUseCases, Exports};
pub use webhooks::{
    AttemptResult, ClaimedDelivery, Encryption, EndpointActed, OutgoingWebhook, ResendActed,
    SendOutcome, StatementRefused, WebhookBacklog, WebhookRefused, WebhookSender, WebhookStore,
    WebhookUseCases,
};

use crate::domain::{
    API_KEY_RANDOM_BYTES, AccountOnFile, Activation, ActivationAsked, ApiKey, ApprovalDecision,
    Asked, AskedRefund, BankAccount, BankAnswer, Bucket, ChangedBy, Charge, Checkout,
    CheckoutSession, CloseOutcome, ClosedReview, ControlReceipt, ControlSeen, Cutover, Debit,
    DebitVoiding, FeeRate, FirstControl, FrozenStop, HandoverRun, IssuedKey, KeyChange, KeyDigest,
    KeyHolder, KeyScope, LARGEST_PAGE, LONGEST_STATISTICS, LastPayout, LedgerAnswer, LedgerBooks,
    Listed, Membership, MembershipId, Merchant, MerchantLedger, MerchantPayout,
    MerchantReconciliation, MerchantStanding, Mismatch, MoneyControl,
    NEGATIVE_BALANCE_OVERDUE_AFTER, NegativeBalance, NewPayment, NewPayoutsHeldBy, NewSession,
    OpenPermit, OpenRefunds, Page, PaidTwice, Payment, PaymentBooks, PaymentStatus, Payout,
    PayoutAttempt, PayoutAuthorityNow, PayoutAuthorityState, PayoutEffect, PayoutStatus,
    PayoutStop, PayoutsToHandle, Period, Posted, QuoteDiscard, RECONCILIATION_UNREAD, Reason,
    ReceivedFilter, ReceivedPayment, ReconcileEvery, ReconcileSchedule, Reconciliation,
    RecordedChange, Refund, RefundAsked, RefundAttempt, RefundControlChange, RefundControls,
    RefundDispatch, RefundLedgerAnswer, RefundLineActivation, RefundLineMode, RefundPolicy,
    RefundStatus, Refusal, RequestId, SESSION_RANDOM_BYTES, Sales, ScheduleChange, SessionId,
    SettlementHold, Statistics, StatisticsUnit, TimeZoneName, TransferCancel, UnpaidPayment,
    UnpaidReason, mismatches, webhook::WebhookPolicy,
};

pub const HISTORY_SIZE: i64 = 50;
pub const SCHEDULE_CHANGE_LIST_SIZE: i64 = 200;
const LEDGER_NOT_READ: &str = "LEDGER_NOT_READ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduledReconciliation {
    NotDue,
    Reconciled,
    LedgerNotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleRefused {
    Unchanged,
    StoreFailed,
}

impl From<StoreFailed> for ScheduleRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileRefused {
    LedgerNotRead,
    StoreFailed,
}

impl From<StoreFailed> for ReconcileRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub struct LedgerPage {
    pub fee_revenue: i64,
    pub merchants: Vec<(i64, MerchantLedger)>,
    pub next_after: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Inquired {
    attempt: i32,
    status: PayoutStatus,
    bank_holds_no_transfer: bool,
    bank_answered: bool,
}

#[derive(Default)]
struct Followed {
    asked: HashMap<i64, Inquired>,
    left_for_a_later_run: HashSet<i64>,
}

#[derive(Debug)]
pub enum ActionRefused {
    NotWaiting,
    NotHeld,
    PayoutsStopped,
    AuthorityInCutover,
    ControlNotRead,
    LedgerNotRead,
    BankAnswered,
    TransferNotCancelled,
    BankClaimNotRecovered,
    StoreFailed,
}

impl From<StoreFailed> for ActionRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRefused {
    NotInReview,
    VoidNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for ReviewRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatisticsRefused {
    PeriodRequired,
    PeriodTooLong,
    TimeZoneUnknown,
    StoreFailed,
}

impl From<StoreFailed> for StatisticsRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub struct BankNotAnswered;

#[derive(Debug, PartialEq, Eq)]
pub enum PaymentRefused {
    Refused(Refusal),
    RequestIdReused,
    NotConfirmed,
    BeingClosed,
    MembershipNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for PaymentRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for PaymentRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SettlementRefused {
    PaymentNotFound,
    PaymentNotPaid,
    PayoutNotPaid,
    PayoutNotRecorded,
    RefundInProgress,
    StoreFailed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RefundRefused {
    NotFound,
    NotWaiting,
    EvidenceRequired,
    ApproverIsRequester,
    StoreFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundActed {
    Acted(Box<Refund>),
    NotWaiting,
    EvidenceRequired,
    ApproverIsRequester,
}

fn acted(acted: RefundActed) -> Result<Refund, RefundRefused> {
    match acted {
        RefundActed::Acted(refund) => Ok(*refund),
        RefundActed::NotWaiting => Err(RefundRefused::NotWaiting),
        RefundActed::EvidenceRequired => Err(RefundRefused::EvidenceRequired),
        RefundActed::ApproverIsRequester => Err(RefundRefused::ApproverIsRequester),
    }
}

impl From<StoreFailed> for RefundRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaffRefundAction {
    AskAgain,
    Close,
}

impl StaffRefundAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AskAgain => "REFUND_ASK_AGAIN",
            Self::Close => "REFUND_CLOSE",
        }
    }
}

impl From<StoreFailed> for SettlementRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MerchantRefused {
    NotFound,
    MembershipNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for MerchantRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for MerchantRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopRefused {
    AlreadyStopped,
    NotTheAuthority(PayoutAuthorityState),
    CommandNotNamed,
    ControlNotRead,
    RefusedByMoney(MoneyRefusal),
    StoreFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyRefusal {
    pub status: u16,
    pub error: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Here(PayoutStop),
    ByMoney(ControlReceipt),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiftCommand {
    pub key: Option<String>,
    pub block_id: Option<i64>,
    pub seen: Option<ControlSeen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlNow {
    Legacy,
    Cutover,
    Money(Option<Box<MoneyControl>>),
}

#[derive(Clone, Copy)]
enum Moved {
    Payout(i64),
    Payment(i64),
}

impl From<StoreFailed> for StopRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LiftRefused {
    NotStopped,
    NotTheAuthority(PayoutAuthorityState),
    CommandNotNamed,
    ControlNotRead,
    RefusedByMoney(MoneyRefusal),
    StoreFailed,
}

impl From<StoreFailed> for LiftRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyRefused {
    NotFound,
    StoreFailed,
}

impl From<StoreFailed> for KeyRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionRefused {
    NotFound,
    MerchantSuspended,
    OrderIdReused,
    StoreFailed,
}

impl From<StoreFailed> for SessionRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalRefused {
    NotFound,
    Expired,
    AlreadyApproved,
    Payment(PaymentRefused),
}

impl From<StoreFailed> for ApprovalRefused {
    fn from(_: StoreFailed) -> Self {
        Self::Payment(PaymentRefused::StoreFailed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettlementRun {
    NothingToPay,
    PayoutsStopped,
    AuthorityInCutover,
    ControlUnread,
    LedgerNotReconciled,
    LedgerUnread,
    MerchantLedgersUnread,
    PaidOut,
    AccountsUnanswered,
    PayoutsLeftToALaterRun,
    StoreFailed,
}

impl SettlementRun {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NothingToPay => "NOTHING_TO_PAY",
            Self::PayoutsStopped => "PAYOUTS_STOPPED",
            Self::AuthorityInCutover => "AUTHORITY_IN_CUTOVER",
            Self::ControlUnread => "CONTROL_UNREAD",
            Self::LedgerNotReconciled => "LEDGER_NOT_RECONCILED",
            Self::LedgerUnread => "LEDGER_UNREAD",
            Self::MerchantLedgersUnread => "MERCHANT_LEDGERS_UNREAD",
            Self::PaidOut => "PAID_OUT",
            Self::AccountsUnanswered => "ACCOUNTS_UNANSWERED",
            Self::PayoutsLeftToALaterRun => "PAYOUTS_LEFT_TO_A_LATER_RUN",
            Self::StoreFailed => "STORE_FAILED",
        }
    }
}

pub struct Swept {
    pub payment: Payment,
    pub attempt: i32,
    pub close_unfinished: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claimed {
    pub payment: Payment,
    pub stored_by_this_claim: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Settled {
    pub payment: Payment,
    pub already_settled: bool,
}

pub trait Payments {
    fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn claim(
        &self,
        request: &NewPayment,
        fee_rate: FeeRate,
        charge: Charge,
    ) -> impl Future<Output = Result<Claimed, StoreFailed>> + Send;

    fn conclude(
        &self,
        id: i64,
        outcome: PaymentStatus,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn find(&self, id: i64) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn paid_by(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn sweep_next(
        &self,
        retry_after: Duration,
        attempts: i32,
        swept: &[i64],
    ) -> impl Future<Output = Result<Option<Swept>, StoreFailed>> + Send;

    fn given_up(&self, attempts: i32) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn reviews(
        &self,
        attempts: i32,
    ) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

    fn reviews_after(
        &self,
        attempts: i32,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

    fn reviews_count(&self, attempts: i32)
    -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn note_retry(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn note_close(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn close_unfinished(&self, id: i64) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn close_rules_disagree(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn close_review(
        &self,
        payment: &Payment,
        debit: DebitVoiding,
        reason: &Reason,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn payable(&self) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable_after(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable_count(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn settle(&self, id: i64) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn payout_posted(
        &self,
        id: i64,
        quote: i64,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn discard_quote(
        &self,
        id: i64,
        quote: i64,
    ) -> impl Future<Output = Result<QuoteDiscard, StoreFailed>> + Send;

    fn received(
        &self,
        filter: &ReceivedFilter,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ReceivedPayment>, StoreFailed>> + Send;

    fn sales(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> impl Future<Output = Result<Sales, StoreFailed>> + Send;

    fn sales_by(
        &self,
        merchant: &MembershipId,
        period: Period,
        unit: StatisticsUnit,
        zone: &TimeZoneName,
    ) -> impl Future<Output = Result<Option<Vec<Bucket>>, StoreFailed>> + Send;
}

pub trait Merchants {
    fn enroll(
        &self,
        id: &MembershipId,
        fee_rate: FeeRate,
    ) -> impl Future<Output = Result<Merchant, StoreFailed>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Option<Merchant>, StoreFailed>> + Send;

    fn save_merchant(
        &self,
        merchant: &Merchant,
        reason: &Reason,
    ) -> impl Future<Output = Result<Merchant, StoreFailed>> + Send;

    fn standing(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Option<MerchantStanding>, StoreFailed>> + Send;

    fn changes_of(
        &self,
        id: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<RecordedChange>, StoreFailed>> + Send;
}

pub trait Payouts {
    fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> impl Future<Output = Result<(PayoutAttempt, PayoutStatus, bool), StoreFailed>> + Send;

    fn last_attempt(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Option<(PayoutAttempt, LastPayout)>, StoreFailed>> + Send;

    fn payments_whose_payout_awaits_the_bank_or_the_ledger(
        &self,
    ) -> impl Future<Output = Result<Vec<i64>, StoreFailed>> + Send;

    fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
        review_after: Duration,
    ) -> impl Future<Output = Result<(PayoutStatus, bool), StoreFailed>> + Send;

    fn hold(
        &self,
        payment_id: i64,
        hold: SettlementHold,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn hold_the_quote(
        &self,
        payment_id: i64,
        quote: i64,
        hold: SettlementHold,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn release(
        &self,
        payment_id: i64,
        held: &[SettlementHold],
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn unpaid(&self) -> impl Future<Output = Result<Vec<UnpaidPayment>, StoreFailed>> + Send;

    fn to_handle(
        &self,
        processing_alert: Duration,
    ) -> impl Future<Output = Result<Vec<PayoutsToHandle>, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payout>, StoreFailed>> + Send;

    fn payout(&self, id: i64) -> impl Future<Output = Result<Option<Payout>, StoreFailed>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<MerchantPayout>, StoreFailed>> + Send;

    fn note_ask(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<(PayoutAttempt, Payment)>, StoreFailed>> + Send;

    fn note_new_attempt(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<(i64, PayoutAttempt, Payment)>, StoreFailed>> + Send;

    fn acknowledge(
        &self,
        payout_id: i64,
        acknowledged: PayoutStatus,
        reason: &Reason,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn close(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        outcome: Option<CloseOutcome>,
        reason: &Reason,
        approval: Option<i64>,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn closed_without_the_bank(
        &self,
    ) -> impl Future<Output = Result<Vec<PayoutAttempt>, StoreFailed>> + Send;

    fn answered_after_close(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn paid_after_close(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn paid_twice(
        &self,
        payout_id: Option<i64>,
    ) -> impl Future<Output = Result<Vec<PaidTwice>, StoreFailed>> + Send;

    fn claim_booked(&self, payout_id: i64) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn note_settle_again(
        &self,
        payment_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;
}

pub trait MerchantReconciliations {
    fn payment_books(
        &self,
        given_up_after: i32,
    ) -> impl Future<Output = Result<PaymentBooks, StoreFailed>> + Send;

    fn note_reconciliation(
        &self,
        books: &PaymentBooks,
        found: &[Mismatch],
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn merchant_reconciliation(
        &self,
        merchant: Option<&MembershipId>,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn note_reconcile_again(
        &self,
        merchant: &MembershipId,
        state_before: &str,
        outcome: &str,
        reason: &Reason,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn schedule(
        &self,
        starting: ReconcileEvery,
    ) -> impl Future<Output = Result<ReconcileSchedule, StoreFailed>> + Send;

    fn change_schedule(
        &self,
        starting: ReconcileEvery,
        every: ReconcileEvery,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<ReconcileSchedule>, StoreFailed>> + Send;

    fn schedule_changes(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;
}

pub trait Refunds {
    fn ask_refund(
        &self,
        asked: &AskedRefund,
        merchant: Option<&MembershipId>,
        policy: RefundPolicy,
    ) -> impl Future<Output = Result<RefundAsked, StoreFailed>> + Send;

    fn begin_refund_attempt(
        &self,
        id: i64,
    ) -> impl Future<Output = Result<RefundAttempt, StoreFailed>> + Send;

    fn activate_refund_line(
        &self,
    ) -> impl Future<Output = Result<RefundLineActivation, StoreFailed>> + Send;

    fn refund_line_mode(&self) -> impl Future<Output = Result<RefundLineMode, StoreFailed>> + Send;

    fn conclude_refund(
        &self,
        id: i64,
        attempt: i32,
        answer: &RefundLedgerAnswer,
    ) -> impl Future<Output = Result<Option<(Refund, bool)>, StoreFailed>> + Send;

    fn refund_sweep_next(
        &self,
        retry_after: Duration,
        swept: &[i64],
    ) -> impl Future<Output = Result<Option<Refund>, StoreFailed>> + Send;

    fn refunds_of_payment(
        &self,
        payment_id: i64,
        merchant: Option<&MembershipId>,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Option<Vec<Refund>>, StoreFailed>> + Send;

    fn refunds_of_merchant(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Refund>, StoreFailed>> + Send;

    fn refunds_in(
        &self,
        status: RefundStatus,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Refund>, StoreFailed>> + Send;

    fn oldest_refunds_in(
        &self,
        status: RefundStatus,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Refund>, StoreFailed>> + Send;

    fn open_refunds(&self) -> impl Future<Output = Result<OpenRefunds, StoreFailed>> + Send;

    fn note_refund_action(
        &self,
        id: i64,
        action: StaffRefundAction,
        reason: &Reason,
    ) -> impl Future<Output = Result<RefundActed, StoreFailed>> + Send;

    fn decide_approval(
        &self,
        id: i64,
        decision: ApprovalDecision,
        reason: &Reason,
    ) -> impl Future<Output = Result<RefundActed, StoreFailed>> + Send;

    fn refund_controls(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<RefundControls, StoreFailed>> + Send;

    fn change_refund_controls(
        &self,
        merchant: &MembershipId,
        controls: RefundControls,
        reason: &Reason,
    ) -> impl Future<Output = Result<RefundControlChange, StoreFailed>> + Send;

    fn refund_control_changes(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<RefundControlChange>, StoreFailed>> + Send;

    fn start_payout(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn refund_open(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn negative_balances(
        &self,
        overdue_after: Duration,
    ) -> impl Future<Output = Result<Vec<NegativeBalance>, StoreFailed>> + Send;
}

pub trait PayoutStops {
    fn latest(&self) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;

    fn merchant_stops(&self) -> impl Future<Output = Result<Vec<PayoutStop>, StoreFailed>> + Send;

    fn merchant_stops_before(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<PayoutStop>, StoreFailed>> + Send;

    fn stop(&self, reason: &str) -> impl Future<Output = Result<Legacy<()>, StoreFailed>> + Send;

    fn stop_by_staff(
        &self,
        merchant: Option<&MembershipId>,
        reason: &Reason,
    ) -> impl Future<Output = Result<Legacy<Option<PayoutStop>>, StoreFailed>> + Send;

    fn lift(
        &self,
        merchant: Option<&MembershipId>,
        reason: &Reason,
    ) -> impl Future<Output = Result<Legacy<Option<PayoutStop>>, StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Legacy<T> {
    Written(T),
    NotTheAuthority(PayoutAuthorityState),
    BeforeTheFirstControl,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Adopted {
    Now(Activation),
    NotAwaited,
}

pub struct Pause<'a> {
    pub cutover_id: uuid::Uuid,
    pub environment: &'a str,
    pub by: &'a Reason,
    pub evidence: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paused {
    Now(Cutover),
    Before(Cutover),
    HandedOver,
}

pub trait PayoutControl {
    fn control(&self) -> impl Future<Output = Asked<MoneyControl>> + Send;

    fn receipt(
        &self,
        command_key: &str,
    ) -> impl Future<Output = Asked<Option<ControlReceipt>>> + Send;

    fn import(
        &self,
        stop: &FrozenStop,
        by: &Reason,
    ) -> impl Future<Output = Asked<ControlReceipt>> + Send;

    fn stop(
        &self,
        command_key: &str,
        merchant: Option<&MembershipId>,
        by: &Reason,
    ) -> impl Future<Output = Asked<ControlReceipt>> + Send;

    fn lift(
        &self,
        command_key: &str,
        block_id: i64,
        seen: Option<&ControlSeen>,
        by: &Reason,
    ) -> impl Future<Output = Asked<ControlReceipt>> + Send;

    fn reconcile_for(&self, cutover: &Cutover) -> impl Future<Output = Asked<HandoverRun>> + Send;

    fn activate(
        &self,
        asked: &ActivationAsked<'_>,
    ) -> impl Future<Output = Asked<Activation>> + Send;
}

pub trait PayoutAuthority {
    fn authority(&self) -> impl Future<Output = Result<PayoutAuthorityNow, StoreFailed>> + Send;

    fn adopt(
        &self,
        control: &FirstControl,
    ) -> impl Future<Output = Result<Adopted, StoreFailed>> + Send;

    fn permit(
        &self,
        effect: PayoutEffect,
        payment_id: i64,
        request_id: &str,
        under: PayoutAuthorityState,
    ) -> impl Future<Output = Result<Option<i64>, StoreFailed>> + Send;

    fn returned(&self, permit: i64) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn permits_answered(
        &self,
        effect: PayoutEffect,
        request_id: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn every_payout_stopped_by_money(&self, stopped: bool);

    fn blocks_read(
        &self,
        control: &MoneyControl,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn open_permits(&self) -> impl Future<Output = Result<Vec<OpenPermit>, StoreFailed>> + Send;

    fn pause(&self, pause: &Pause<'_>) -> impl Future<Output = Result<Paused, StoreFailed>> + Send;

    fn hold_the_handover(
        &self,
        held: bool,
        by: &Reason,
    ) -> impl Future<Output = Result<Option<Cutover>, StoreFailed>> + Send;

    fn close_permit(
        &self,
        permit: i64,
        closed: PermitClosed<'_>,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn keep_receipt(
        &self,
        cutover_id: uuid::Uuid,
        receipt: &ControlReceipt,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn note_refused(
        &self,
        cutover_id: uuid::Uuid,
        by: &Reason,
        refusal: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn finalize(
        &self,
        cutover_id: uuid::Uuid,
        activation: &Activation,
        receipts: &[ControlReceipt],
        by: &Reason,
    ) -> impl Future<Output = Result<Finalized, StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermitClosed<'a> {
    HeldByTheReceiver,
    RetiredByStaff(&'a Reason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finalized {
    Now,
    Before(Activation),
    NotThisHandover,
    Held,
}

pub trait ApiKeys {
    fn issue(
        &self,
        merchant: &MembershipId,
        prefix: &str,
        digest: &KeyDigest,
        scopes: &[KeyScope],
        by: &ChangedBy,
    ) -> impl Future<Output = Result<IssuedKey, StoreFailed>> + Send;

    fn keys_of(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn keys_before(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<Option<IssuedKey>, StoreFailed>> + Send;

    fn key_changes_of(
        &self,
        merchant: &MembershipId,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<KeyChange>, StoreFailed>> + Send;

    fn holder(
        &self,
        digest: &KeyDigest,
    ) -> impl Future<Output = Result<Option<KeyHolder>, StoreFailed>> + Send;
}

pub trait Sessions {
    fn open(
        &self,
        id: &SessionId,
        order: &NewSession,
        lifetime: Duration,
    ) -> impl Future<Output = Result<CheckoutSession, StoreFailed>> + Send;

    fn session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<CheckoutSession>, StoreFailed>> + Send;
}

pub trait Members {
    fn membership(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Membership, MembershipNotConfirmed>> + Send;
}

pub trait Wallet {
    fn debit(&self, payment: &Payment) -> impl Future<Output = Debit> + Send;

    fn void_debit(&self, payment: &Payment) -> impl Future<Output = DebitVoiding> + Send;

    fn record_payout(&self, payment: &Payment) -> impl Future<Output = LedgerAnswer> + Send;

    fn confirm_payout(&self, payment: &Payment) -> impl Future<Output = bool> + Send;

    fn claim_paid_twice(&self, paid: &PaidTwice) -> impl Future<Output = bool> + Send;

    fn recover_claim(&self, request_id: &str, reason: &Reason)
    -> impl Future<Output = bool> + Send;

    fn record_refund(
        &self,
        refund: &Refund,
        dispatch: &RefundDispatch,
    ) -> impl Future<Output = RefundLedgerAnswer> + Send;

    fn reconcile(&self) -> impl Future<Output = Option<Reconciliation>> + Send;

    fn merchant_ledgers(
        &self,
        up_to: i64,
        after: Option<&str>,
    ) -> impl Future<Output = Option<LedgerPage>> + Send;
}

pub trait Bank {
    fn registered_account(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<AccountOnFile, BankNotAnswered>> + Send;

    fn pay(
        &self,
        request_id: &str,
        account: &BankAccount,
        amount: i64,
    ) -> impl Future<Output = BankAnswer> + Send;

    fn inquire(&self, request_id: &str) -> impl Future<Output = BankAnswer> + Send;

    fn void(
        &self,
        request_id: &str,
        reason: &Reason,
    ) -> impl Future<Output = Option<TransferCancel>> + Send;

    fn close_as_not_paid(
        &self,
        request_id: &str,
        reason: &Reason,
    ) -> impl Future<Output = Option<TransferCancel>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeatable {
    Payment,
}

impl Repeatable {
    pub fn name(self) -> &'static str {
        match self {
            Self::Payment => "PAYMENT",
        }
    }
}

pub trait RepeatedRequests {
    fn same_request(&self, request: Repeatable);

    fn other_content(&self, request: Repeatable);
}

pub trait FlowSteps {
    fn requested(&self, payment: &Payment);

    fn refused(&self, request: &NewPayment, refusal: Refusal);

    fn concluded(&self, payment: &Payment);

    fn waiting_for_account(&self, payment: &Payment);

    fn waiting_for_a_valid_account(&self, payment: &Payment);

    fn settlement_started(&self, payment: &Payment);

    fn paid_out(&self, payment: &Payment, payout: PayoutStatus);

    fn settled(&self, payment: &Payment);

    fn refund_asked(&self, refund: &Refund);

    fn refund_concluded(&self, refund: &Refund);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpaidPage {
    pub payments: Vec<UnpaidPayment>,
    pub total: i64,
    pub by_reason: Vec<(UnpaidReason, i64)>,
}

impl UnpaidPage {
    fn of(
        mut unpaid: Vec<UnpaidPayment>,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Self {
        let count = |of: UnpaidReason, unpaid: &[UnpaidPayment]| {
            i64::try_from(unpaid.iter().filter(|payment| payment.reason == of).count())
                .unwrap_or(i64::MAX)
        };
        let by_reason = UnpaidReason::ALL
            .into_iter()
            .map(|of| (of, count(of, &unpaid)))
            .filter(|(_, payments)| *payments > 0)
            .collect();
        unpaid.retain(|payment| reason.is_none_or(|reason| payment.reason == reason));
        unpaid.sort_by_key(|unpaid| (unpaid.payment.requested_at, unpaid.payment.id));
        let total = i64::try_from(unpaid.len()).unwrap_or(i64::MAX);
        let payments = unpaid
            .into_iter()
            .filter(|unpaid| {
                after.is_none_or(|after| (unpaid.payment.requested_at, unpaid.payment.id) > after)
            })
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect();
        Self {
            payments,
            total,
            by_reason,
        }
    }
}

pub trait PaymentUseCases: WebhookUseCases + ExportUseCases + Send + Sync + 'static {
    fn review_after_attempts(&self) -> i32;

    fn request(
        &self,
        requested: NewPayment,
    ) -> impl Future<Output = Result<Payment, PaymentRefused>> + Send;

    fn history(
        &self,
        membership_id: &MembershipId,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable(&self) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<Payment>, i64), StoreFailed>> + Send;

    fn reviews(&self) -> impl Future<Output = Result<Vec<Swept>, StoreFailed>> + Send;

    fn review_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<Swept>, i64), StoreFailed>> + Send;

    fn retry_review(
        &self,
        id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, ReviewRefused>> + Send;

    fn close_review(
        &self,
        id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<ClosedReview, ReviewRefused>> + Send;

    fn finish_settlement(
        &self,
        payment_id: i64,
    ) -> impl Future<Output = Result<Settled, SettlementRefused>> + Send;

    fn unpaid(&self) -> impl Future<Output = Result<Vec<UnpaidPayment>, StoreFailed>> + Send;

    fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<UnpaidPage, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        page: Page,
    ) -> impl Future<Output = Result<Listed<Payout>, StoreFailed>> + Send;

    fn ask_bank_again(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn send_new_attempt(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn acknowledge(
        &self,
        payout_id: i64,
        acknowledged: PayoutStatus,
        reason: Reason,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn payout_in_review(
        &self,
        payout_id: i64,
    ) -> impl Future<Output = Result<Option<Payout>, StoreFailed>> + Send;

    fn close_payout(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: Reason,
        approval: Option<i64>,
    ) -> impl Future<Output = Result<Payout, ActionRefused>> + Send;

    fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, ActionRefused>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<MerchantStanding, MerchantRefused>> + Send;

    fn merchant_changes(
        &self,
        id: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<RecordedChange>, MerchantRefused>> + Send;

    fn received(
        &self,
        filter: &ReceivedFilter,
        page: Page,
    ) -> impl Future<Output = Result<Listed<ReceivedPayment>, StoreFailed>> + Send;

    fn sales(
        &self,
        merchant: &MembershipId,
        period: Period,
    ) -> impl Future<Output = Result<Sales, StoreFailed>> + Send;

    fn statistics(
        &self,
        merchant: &MembershipId,
        period: Period,
        unit: StatisticsUnit,
        zone: &TimeZoneName,
    ) -> impl Future<Output = Result<Statistics, StatisticsRefused>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: Page,
    ) -> impl Future<Output = Result<Listed<MerchantPayout>, StoreFailed>> + Send;

    fn change_merchant(
        &self,
        merchant: Merchant,
        reason: Reason,
    ) -> impl Future<Output = Result<MerchantStanding, MerchantRefused>> + Send;

    fn issue_key(
        &self,
        merchant: &MembershipId,
        scopes: &[KeyScope],
        by: &ChangedBy,
    ) -> impl Future<Output = Result<(ApiKey, IssuedKey), MerchantRefused>> + Send;

    fn key_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<KeyChange>, StoreFailed>> + Send;

    fn key_page(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<IssuedKey>, StoreFailed>> + Send;

    fn keys(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Vec<IssuedKey>, StoreFailed>> + Send;

    fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> impl Future<Output = Result<IssuedKey, KeyRefused>> + Send;

    fn key_holder(
        &self,
        key: &ApiKey,
    ) -> impl Future<Output = Result<Option<KeyHolder>, StoreFailed>> + Send;

    fn open_session(
        &self,
        order: NewSession,
    ) -> impl Future<Output = Result<Checkout, SessionRefused>> + Send;

    fn session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Checkout, SessionRefused>> + Send;

    fn approve_session(
        &self,
        id: &SessionId,
        payer: MembershipId,
    ) -> impl Future<Output = Result<Checkout, ApprovalRefused>> + Send;

    fn payout_stop(&self) -> impl Future<Output = Result<Option<PayoutStop>, StoreFailed>> + Send;

    fn ask_refund(
        &self,
        asked: AskedRefund,
        merchant: Option<MembershipId>,
    ) -> impl Future<Output = Result<RefundAsked, StoreFailed>> + Send;

    fn refunds_of_payment(
        &self,
        payment_id: i64,
        merchant: Option<&MembershipId>,
        page: Page,
    ) -> impl Future<Output = Result<Option<Listed<Refund>>, StoreFailed>> + Send;

    fn refunds_of_merchant(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<Refund>, StoreFailed>> + Send;

    fn negative_balances(
        &self,
    ) -> impl Future<Output = Result<Vec<NegativeBalance>, StoreFailed>> + Send;

    fn refunds_in(
        &self,
        status: RefundStatus,
        page: Page,
    ) -> impl Future<Output = Result<Listed<Refund>, StoreFailed>> + Send;

    fn oldest_refunds_in(
        &self,
        status: RefundStatus,
    ) -> impl Future<Output = Result<Vec<Refund>, StoreFailed>> + Send;

    fn act_on_refund(
        &self,
        id: i64,
        action: StaffRefundAction,
        reason: Reason,
    ) -> impl Future<Output = Result<Refund, RefundRefused>> + Send;

    fn decide_approval(
        &self,
        id: i64,
        decision: ApprovalDecision,
        reason: Reason,
    ) -> impl Future<Output = Result<Refund, RefundRefused>> + Send;

    fn refund_controls(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<RefundControls, StoreFailed>> + Send;

    fn change_refund_controls(
        &self,
        merchant: &MembershipId,
        controls: RefundControls,
        reason: Reason,
    ) -> impl Future<Output = Result<RefundControlChange, StoreFailed>> + Send;

    fn refund_control_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> impl Future<Output = Result<Listed<RefundControlChange>, StoreFailed>> + Send;

    fn merchant_payout_stops(
        &self,
    ) -> impl Future<Output = Result<Vec<PayoutStop>, StoreFailed>> + Send;

    fn merchant_payout_stop_page(
        &self,
        page: Page,
    ) -> impl Future<Output = Result<Listed<PayoutStop>, StoreFailed>> + Send;

    fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> impl Future<Output = Result<Stopped, StopRefused>> + Send;

    fn payout_control_now(&self) -> impl Future<Output = Result<ControlNow, StoreFailed>> + Send;

    fn merchant_mismatches(
        &self,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn merchant_reconciliation(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<MerchantReconciliation, StoreFailed>> + Send;

    fn reconcile_merchant_again(
        &self,
        merchant: &MembershipId,
        reason: Reason,
    ) -> impl Future<Output = Result<MerchantReconciliation, ReconcileRefused>> + Send;

    fn reconcile_schedule(
        &self,
    ) -> impl Future<Output = Result<ReconcileSchedule, StoreFailed>> + Send;

    fn change_reconcile_schedule(
        &self,
        every: ReconcileEvery,
        reason: Reason,
    ) -> impl Future<Output = Result<ReconcileSchedule, ScheduleRefused>> + Send;

    fn reconcile_schedule_changes(
        &self,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;

    fn reconcile_schedule_changes_page(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ScheduleChange>, StoreFailed>> + Send;

    fn lift_payout_stop(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command: LiftCommand,
    ) -> impl Future<Output = Result<Stopped, LiftRefused>> + Send;

    fn payout_authority(
        &self,
    ) -> impl Future<Output = Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed>> + Send;

    fn pause_payout_authority(
        &self,
        environment: String,
        evidence: String,
        reason: Reason,
    ) -> impl Future<Output = Result<Paused, StoreFailed>> + Send;

    fn hand_payout_authority_over(
        &self,
        terms: HandoverTerms,
        reason: Reason,
    ) -> impl Future<Output = Result<HandedOver, StoreFailed>> + Send;

    fn hold_payout_handover(
        &self,
        held: bool,
        reason: Reason,
    ) -> impl Future<Output = Result<Option<Cutover>, StoreFailed>> + Send;

    fn retire_payout_permit(
        &self,
        permit: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverTerms {
    pub evidence_max_age_seconds: i32,
    pub empty_ledger_accepted: bool,
    pub preflight: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoverStep {
    Recovery,
    Import,
    Reconciliation,
    Activation,
}

impl HandoverStep {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recovery => "RECOVERY",
            Self::Import => "IMPORT",
            Self::Reconciliation => "RECONCILIATION",
            Self::Activation => "ACTIVATION",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandedOver {
    Finalized(Box<Activation>),
    NotPaused,
    Held,
    PermitsOpen(Vec<OpenPermit>),
    ActivatedForAnotherHandover(Box<Activation>),
    NotAnswered(HandoverStep),
    Refused {
        step: HandoverStep,
        status: u16,
        error: String,
        message: String,
    },
}

pub const HANDOVER_ACTIVATION_ATTEMPTS: usize = 3;
const PERMIT_CLOSE_ATTEMPTS: usize = 3;
pub const HANDOVER_ACTIVATION_BUDGET: Duration = Duration::from_secs(15);
const HANDOVER_RETRY_AFTER: Duration = Duration::from_millis(500);
const ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION: &str = "ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutPolicy {
    pub processing_alert: Duration,
    pub review_after: Duration,
    pub account_lookups: Duration,
    pub unanswered_inquiries: Duration,
    pub unanswered_confirmations: Duration,
}

impl Default for PayoutPolicy {
    fn default() -> Self {
        Self {
            processing_alert: Duration::from_secs(3600),
            review_after: Duration::from_secs(3600),
            account_lookups: Duration::from_secs(30),
            unanswered_inquiries: Duration::from_secs(30),
            unanswered_confirmations: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SweepPolicy {
    pub retry_after: Duration,
    pub attempts: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub reconcile_every: ReconcileEvery,
}

pub trait Store:
    Payments
    + Merchants
    + Payouts
    + PayoutStops
    + PayoutAuthority
    + MerchantReconciliations
    + ApiKeys
    + Sessions
    + Refunds
    + WebhookStore
    + Exports
{
}

impl<
    T: Payments
        + Merchants
        + Payouts
        + PayoutStops
        + PayoutAuthority
        + MerchantReconciliations
        + ApiKeys
        + Sessions
        + Refunds
        + WebhookStore
        + Exports,
> Store for T
{
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system gives random bytes");
    bytes
}

pub struct PaymentService<S, M, W, B, F, H, E> {
    store: S,
    members: M,
    wallet: W,
    bank: B,
    flow: F,
    sender: H,
    encryption: E,
    webhooks: WebhookPolicy,
    fee_rate: FeeRate,
    sweep: SweepPolicy,
    refund_policy: RefundPolicy,
    negative_balance_overdue_after: Duration,
    payouts: PayoutPolicy,
    reconcile_every: ReconcileEvery,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

impl<S, M, W, B, F, H, E> PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Sync,
    M: Members + Sync,
    W: Wallet + PayoutControl + Sync,
    B: Bank + Sync,
    F: FlowSteps + RepeatedRequests + Sync,
    H: WebhookSender + Sync,
    E: Encryption + Sync,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: S,
        members: M,
        wallet: W,
        bank: B,
        flow: F,
        sender: H,
        encryption: E,
        rules: Rules,
    ) -> Self {
        Self {
            store,
            members,
            wallet,
            bank,
            flow,
            sender,
            encryption,
            webhooks: WebhookPolicy::default(),
            fee_rate: rules.fee_rate,
            sweep: rules.sweep,
            reconcile_every: rules.reconcile_every,
            refund_policy: RefundPolicy::default(),
            negative_balance_overdue_after: NEGATIVE_BALANCE_OVERDUE_AFTER,
            payouts: PayoutPolicy::default(),
            #[cfg(feature = "failpoints")]
            failpoints: Default::default(),
        }
    }

    pub fn with_webhook_policy(self, webhooks: WebhookPolicy) -> Self {
        Self { webhooks, ..self }
    }

    pub fn with_refund_policy(self, refund_policy: RefundPolicy) -> Self {
        Self {
            refund_policy,
            ..self
        }
    }

    pub fn with_negative_balance_overdue_after(self, overdue_after: Duration) -> Self {
        Self {
            negative_balance_overdue_after: overdue_after,
            ..self
        }
    }

    pub fn with_payouts(self, payouts: PayoutPolicy) -> Self {
        Self { payouts, ..self }
    }

    #[cfg(feature = "failpoints")]
    pub fn failpoints(&self) -> std::sync::Arc<crate::failpoints::FailPointRegistry> {
        self.failpoints.clone()
    }

    pub async fn given_up(&self) -> Result<i64, StoreFailed> {
        self.store.given_up(self.sweep.attempts).await
    }

    pub async fn close_rules_disagree(&self) -> Result<i64, StoreFailed> {
        self.store.close_rules_disagree().await
    }

    pub async fn sweep(&self) -> Result<(), StoreFailed> {
        let mut swept = Vec::new();
        let mut every_payment_resumed = true;
        loop {
            failpoint!(self, SWEEP_BEFORE_PICK);
            let next = self
                .store
                .sweep_next(self.sweep.retry_after, self.sweep.attempts, &swept)
                .await?;
            failpoint!(self, SWEEP_AFTER_PICK);
            let Some(Swept {
                payment, attempt, ..
            }) = next
            else {
                break;
            };
            swept.push(payment.id);
            match self.resume(&payment).await {
                Ok(Some(concluded)) => info!(
                    payment_id = concluded.id,
                    status = concluded.status.as_str(),
                    "The sweep finished payment {} as {}",
                    concluded.id,
                    concluded.status.as_str()
                ),
                Ok(None) if attempt >= self.sweep.attempts => error!(
                    payment_id = payment.id,
                    debit_request_id = payment.debit_request_id(),
                    "Payment {} stays REQUESTED: money-service did not confirm the debit {} after {} sweeps",
                    payment.id,
                    payment.debit_request_id(),
                    attempt
                ),
                Ok(None) => {}
                Err(StoreFailed) => {
                    every_payment_resumed = false;
                    error!(
                        payment_id = payment.id,
                        debit_request_id = payment.debit_request_id(),
                        "The sweep could not conclude payment {} in sweep {} of {}: the store failed after the debit {} was answered",
                        payment.id,
                        attempt,
                        self.sweep.attempts,
                        payment.debit_request_id()
                    );
                    if attempt >= self.sweep.attempts {
                        error!(
                            payment_id = payment.id,
                            debit_request_id = payment.debit_request_id(),
                            "Payment {} may stay REQUESTED: the store failed in the last of its {} sweeps",
                            payment.id,
                            attempt
                        );
                    }
                }
            }
        }
        if every_payment_resumed {
            Ok(())
        } else {
            Err(StoreFailed)
        }
    }

    pub async fn sweep_refunds(&self) -> Result<(), StoreFailed> {
        let mut swept = Vec::new();
        let mut every_refund_resumed = true;
        loop {
            failpoint!(self, REFUND_SWEEP_BEFORE_PICK);
            let next = self
                .store
                .refund_sweep_next(self.sweep.retry_after, &swept)
                .await?;
            failpoint!(self, REFUND_SWEEP_AFTER_PICK);
            let Some(refund) = next else {
                break;
            };
            swept.push(refund.id);
            match self.send_refund(refund).await {
                Ok(sent) if sent.ledger_defect_at.is_some() => error!(
                    refund_id = sent.id,
                    payment_id = sent.payment_id,
                    "Refund {} of payment {} stays REQUESTED and is not swept again: the ledger cannot post its entry, so it waits for staff to ask again once the defect is fixed",
                    sent.id,
                    sent.payment_id
                ),
                Ok(sent) if sent.status == RefundStatus::Requested => warn!(
                    refund_id = sent.id,
                    payment_id = sent.payment_id,
                    "Refund {} of payment {} stays REQUESTED after {} sweeps: money-service did not answer, so the next sweep asks again",
                    sent.id,
                    sent.payment_id,
                    sent.sweep_attempts
                ),
                Ok(sent) => info!(
                    refund_id = sent.id,
                    payment_id = sent.payment_id,
                    status = sent.status.as_str(),
                    "The sweep finished refund {} of payment {} as {}",
                    sent.id,
                    sent.payment_id,
                    sent.status.as_str()
                ),
                Err(StoreFailed) => {
                    every_refund_resumed = false;
                    error!(
                        "The sweep could not conclude a refund: the store failed after the ledger answered, so the next sweep asks again"
                    );
                }
            }
        }
        if every_refund_resumed {
            Ok(())
        } else {
            Err(StoreFailed)
        }
    }

    pub async fn activate_refund_line(&self) -> Result<RefundLineActivation, StoreFailed> {
        let activation = self.store.activate_refund_line().await?;
        match &activation {
            RefundLineActivation::Activated => info!(
                "The ledger decides whether a refund is before or after the payout from now on: every refund that was not sent to the ledger yet is asked on the route of the ledger, and this is not turned back"
            ),
            RefundLineActivation::Active => {}
            RefundLineActivation::Waits(waits) => error!(
                refunds = ?waits.refunds,
                payments = ?waits.payments,
                "The ledger does not decide the side of a refund yet, although this instance was started to turn that on: refunds that were sent with the side this service chose are not concluded, or payments hold such a refund after a payout the ledger did not answer as recorded, so refunds go on as before until those are concluded and this service is started again"
            ),
        }
        Ok(activation)
    }

    pub async fn refund_line_mode(&self) -> Result<RefundLineMode, StoreFailed> {
        self.store.refund_line_mode().await
    }

    pub async fn open_refunds(&self) -> Result<OpenRefunds, StoreFailed> {
        self.store.open_refunds().await
    }

    async fn send_refund(&self, refund: Refund) -> Result<Refund, StoreFailed> {
        let dispatch = match self.store.begin_refund_attempt(refund.id).await? {
            RefundAttempt::Begun(dispatch) => dispatch,
            RefundAttempt::NotRequested(left) => {
                info!(
                    refund_id = left.id,
                    payment_id = left.payment_id,
                    status = left.status.as_str(),
                    "Refund {} of payment {} is {} by now, so the ledger is not asked about it again",
                    left.id,
                    left.payment_id,
                    left.status.as_str()
                );
                return Ok(*left);
            }
        };
        let attempt = dispatch.attempt;
        failpoint!(self, REFUND_BEFORE_LEDGER);
        let answer = self.wallet.record_refund(&refund, &dispatch).await;
        failpoint!(self, REFUND_AFTER_LEDGER);
        failpoint!(self, REFUND_BEFORE_CONCLUDE);
        let concluded = self
            .store
            .conclude_refund(refund.id, attempt, &answer)
            .await?;
        failpoint!(self, REFUND_AFTER_CONCLUDE);
        let Some((concluded, moved)) = concluded else {
            return Err(StoreFailed);
        };
        if moved {
            self.flow.refund_concluded(&concluded);
            if concluded.status == RefundStatus::NoWalletToReceive {
                error!(
                    refund_id = concluded.id,
                    payment_id = concluded.payment_id,
                    payer_id = concluded.payer.as_str(),
                    "Refund {} of payment {} waits for staff: the payer {} has no wallet to receive it, so the ledger is unchanged",
                    concluded.id,
                    concluded.payment_id,
                    concluded.payer.as_str()
                );
            }
        }
        Ok(concluded)
    }

    pub async fn settle_paid_payments(&self) -> Result<SettlementRun, StoreFailed> {
        self.ask_about_payouts_closed_without_the_bank().await?;
        self.claim_payouts_paid_twice().await?;
        let followed = self.follow_payouts_that_were_sent().await?;
        let authority = self.authority_after_its_first_control().await?;
        let control = match authority.state {
            PayoutAuthorityState::Cutover => return Ok(SettlementRun::AuthorityInCutover),
            PayoutAuthorityState::Legacy if authority.awaits_its_first_control() => {
                return Ok(SettlementRun::ControlUnread);
            }
            PayoutAuthorityState::Legacy => {
                if self.store.latest().await?.is_some_and(|stop| stop.active()) {
                    return Ok(SettlementRun::PayoutsStopped);
                }
                None
            }
            PayoutAuthorityState::Money => {
                let Some(control) = self.control_in_force(&authority).await else {
                    return Ok(SettlementRun::ControlUnread);
                };
                if control.stops_every_merchant() {
                    return Ok(SettlementRun::PayoutsStopped);
                }
                Some(control)
            }
        };
        if self.store.payable().await?.is_empty()
            && !self
                .store
                .merchant_reconciliation(None)
                .await?
                .mismatches
                .iter()
                .any(|mismatch| mismatch.holds_payouts())
        {
            return Ok(SettlementRun::NothingToPay);
        }
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Ok(SettlementRun::LedgerNotReconciled),
            None => {
                warn!("Settlement pays nothing out in this run, because {RECONCILIATION_UNREAD}");
                return Ok(SettlementRun::LedgerUnread);
            }
        }
        if self.reconcile_merchants().await?.is_none() {
            warn!(
                "Settlement pays nothing out in this run, because the ledger of each merchant could not be read"
            );
            return Ok(SettlementRun::MerchantLedgersUnread);
        }
        let payable = self.store.payable().await?;
        let mut accounts: HashMap<MembershipId, Option<AccountOnFile>> = HashMap::new();
        let mut unanswered_for = Duration::ZERO;
        for payment in payable {
            if followed.left_for_a_later_run.contains(&payment.id) {
                continue;
            }
            let merchant = &payment.request.merchant;
            if control
                .as_ref()
                .is_some_and(|control| control.stops(merchant))
            {
                continue;
            }
            let account = match accounts.get(merchant) {
                Some(account) => account.clone(),
                None if unanswered_for >= self.payouts.account_lookups => {
                    warn!(
                        merchant_id = merchant.as_str(),
                        "Settlement did not ask about the account of merchant {}, because the lookups banking-service did not answer in this run took {:?}, so no payment of it is paid out in this run",
                        merchant.as_str(),
                        unanswered_for
                    );
                    accounts.insert(merchant.clone(), None);
                    None
                }
                None => {
                    failpoint!(self, SETTLEMENT_BEFORE_ACCOUNT);
                    let asked = Instant::now();
                    let account = self.bank.registered_account(merchant).await;
                    failpoint!(self, SETTLEMENT_AFTER_ACCOUNT);
                    let account = account.ok();
                    if account.is_none() {
                        unanswered_for += asked.elapsed();
                        warn!(
                            merchant_id = merchant.as_str(),
                            "banking-service did not answer about the account of merchant {}, so no payment of it is paid out in this run",
                            merchant.as_str()
                        );
                    }
                    accounts.insert(merchant.clone(), account.clone());
                    account
                }
            };
            match account {
                None => {}
                Some(AccountOnFile::Valid(account)) => {
                    self.settle(
                        &payment,
                        &account,
                        followed.asked.get(&payment.id).copied(),
                        authority.state,
                    )
                    .await?
                }
                Some(AccountOnFile::Missing) => {
                    error!(
                        merchant_id = merchant.as_str(),
                        payment_id = payment.id,
                        "Merchant {} has no bank account, so payment {} stays paid",
                        merchant.as_str(),
                        payment.id
                    );
                    self.store
                        .hold(payment.id, SettlementHold::NoBankAccount)
                        .await?;
                    self.flow.waiting_for_account(&payment);
                }
                Some(AccountOnFile::NotValid(account)) => {
                    error!(
                        merchant_id = merchant.as_str(),
                        payment_id = payment.id,
                        bank_name = account.bank_name,
                        "The bank account of merchant {} is not valid, so nothing of payment {} is recorded or sent and it stays paid",
                        merchant.as_str(),
                        payment.id
                    );
                    self.store
                        .hold(payment.id, SettlementHold::BankAccountNotValid)
                        .await?;
                    self.flow.waiting_for_a_valid_account(&payment);
                }
            }
        }
        Ok(if accounts.values().any(Option::is_none) {
            SettlementRun::AccountsUnanswered
        } else if !followed.left_for_a_later_run.is_empty() {
            SettlementRun::PayoutsLeftToALaterRun
        } else {
            SettlementRun::PaidOut
        })
    }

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
                .wallet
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

    async fn ask_about_payouts_closed_without_the_bank(&self) -> Result<(), StoreFailed> {
        for attempt in self.store.closed_without_the_bank().await? {
            failpoint!(self, SETTLEMENT_BEFORE_INQUIRY);
            let answer = self.ask_the_bank(&attempt.request_id()).await;
            failpoint!(self, SETTLEMENT_AFTER_INQUIRY);
            if self.store.answered_after_close(&attempt, &answer).await? {
                error!(
                    payment_id = attempt.payment_id,
                    request_id = attempt.request_id(),
                    "A person closed attempt {} of the payout of payment {} as not paid without the bank, and the bank paid it later, so it is CLOSED_BUT_PAID, no new attempt is sent for the payment and it is listed until a person acknowledges it",
                    attempt.attempt,
                    attempt.payment_id
                );
            }
        }
        Ok(())
    }

    async fn claim_payouts_paid_twice(&self) -> Result<(), StoreFailed> {
        for paid in self.store.paid_twice(None).await? {
            self.book_claim(&paid).await?;
        }
        Ok(())
    }

    async fn book_claim(&self, paid: &PaidTwice) -> Result<bool, StoreFailed> {
        if !self.wallet.claim_paid_twice(paid).await {
            warn!(
                payment_id = paid.payment_id,
                request_id = paid.request_id.as_str(),
                "The ledger did not book the second transfer of the payout of payment {} as a claim on merchant {}, so the next run asks again",
                paid.payment_id,
                paid.merchant_id
            );
            return Ok(false);
        }
        self.store.claim_booked(paid.payout_id).await?;
        Ok(true)
    }

    async fn ledger_reconciles(&self) -> Result<Option<bool>, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_RECONCILIATION);
        let reconciliation = self.wallet.reconcile().await;
        failpoint!(self, SETTLEMENT_AFTER_RECONCILIATION);
        let Some(reconciliation) = reconciliation else {
            return Ok(None);
        };
        if reconciliation.balanced() {
            return Ok(Some(true));
        }
        let reason = reconciliation.problem();
        failpoint!(self, SETTLEMENT_BEFORE_STOP);
        match self.store.stop(&reason).await? {
            Legacy::Written(()) => error!(
                "Settlement pays nothing out until a settlement manager lifts the payout stop, because {reason}"
            ),
            Legacy::NotTheAuthority(state) => error!(
                authority = state.as_str(),
                "This run pays nothing out, because {reason}. No stop was written here, because the authority over the stops is {}: money-service opens its own block for a ledger that does not reconcile",
                state.as_str()
            ),
            Legacy::BeforeTheFirstControl => error!(
                "This run pays nothing out, because {reason}. No stop was written here, because this service never decided a payout and adopted no payout control of money-service yet"
            ),
        }
        failpoint!(self, SETTLEMENT_AFTER_STOP);
        Ok(Some(false))
    }

    async fn settle(
        &self,
        payable: &Payment,
        account: &BankAccount,
        asked: Option<Inquired>,
        under: PayoutAuthorityState,
    ) -> Result<(), StoreFailed> {
        let Some(payment) = &self.store.start_payout(payable.id).await? else {
            info!(
                payment_id = payable.id,
                "Payment {} is not paid out in this run, because a refund of it or of its merchant is open, its merchant owes more than it is owed, it is refunded in full, or another run is starting a payout of its merchant",
                payable.id
            );
            return Ok(());
        };
        failpoint!(self, SETTLEMENT_BEFORE_PERMIT_TO_RECORD);
        let Some(permit) = self
            .store
            .permit(
                PayoutEffect::LedgerEntry,
                payment.id,
                &format!("payout-{}", payment.id),
                under,
            )
            .await?
        else {
            self.not_permitted(payment, PayoutEffect::LedgerEntry);
            self.store
                .release(payment.id, &SettlementHold::OF_THE_ACCOUNT)
                .await?;
            return Ok(());
        };
        failpoint!(self, SETTLEMENT_BEFORE_RECORD);
        let recorded = self.wallet.record_payout(payment).await;
        failpoint!(self, SETTLEMENT_AFTER_RECORD);
        if recorded != LedgerAnswer::NotAnswered {
            self.close_permit_returned(permit, payment).await;
        }
        match recorded {
            LedgerAnswer::Recorded(posted) => {
                if posted == Posted::Before {
                    info!(
                        payment_id = payment.id,
                        "The ledger recorded the payout of payment {} before this request, so whether it is sent is asked of the payout control and of what the bank holds, and not of this answer",
                        payment.id
                    );
                }
                if !self
                    .store
                    .payout_posted(payment.id, payment.payout_quote())
                    .await?
                {
                    warn!(
                        payment_id = payment.id,
                        quote = payment.payout_quote(),
                        "The ledger answered about quote {} of the payout of payment {}, which is no longer the quote of that payment, so nothing is sent on this answer and the next run asks about the quote in force",
                        payment.payout_quote(),
                        payment.id
                    );
                    return Ok(());
                }
                self.store.release(payment.id, &SettlementHold::ALL).await?;
            }
            LedgerAnswer::QuoteStale => {
                return self.quote_gone_stale(payment).await;
            }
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
                return Ok(());
            }
            LedgerAnswer::NotAnswered => {
                warn!(
                    payment_id = payment.id,
                    "The ledger did not record the payout of payment {} as sent, so nothing is sent and the next run asks again",
                    payment.id
                );
                self.store
                    .release(payment.id, &SettlementHold::OF_THE_ACCOUNT)
                    .await?;
                return Ok(());
            }
        }
        if payment.payout_sent() == 0 {
            if self.held_before_the_send(payment, under).await? {
                return Ok(());
            }
            info!(
                payment_id = payment.id,
                merchant_id = payment.request.merchant.as_str(),
                offset = payment.payout_offset(),
                "The payout of payment {} keeps back all of it for what merchant {} owes, so nothing is sent to the bank",
                payment.id,
                payment.request.merchant.as_str()
            );
            return self
                .after_the_bank_answered(payment, PayoutStatus::Paid)
                .await;
        }
        let status = match self.store.last_attempt(payment.id).await? {
            None => self.send_attempt(payment, 1, account, under).await?,
            Some((attempt, last)) => {
                self.carry_on(payment, attempt, last, account, asked, under)
                    .await?
            }
        };
        self.after_the_bank_answered(payment, status).await
    }

    async fn quote_gone_stale(&self, payment: &Payment) -> Result<(), StoreFailed> {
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
                Ok(())
            }
            QuoteDiscard::Replaced => {
                info!(
                    payment_id = payment.id,
                    quote,
                    "The ledger answered that quote {} of the payout of payment {} is stale, and the payment holds another quote by now, so this answer changes nothing",
                    quote,
                    payment.id
                );
                Ok(())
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
                Ok(())
            }
        }
    }

    async fn carry_on(
        &self,
        payment: &Payment,
        attempt: PayoutAttempt,
        last: LastPayout,
        account: &BankAccount,
        asked: Option<Inquired>,
        under: PayoutAuthorityState,
    ) -> Result<PayoutStatus, StoreFailed> {
        let paid_after_close =
            !last.status.moved_money() && self.store.paid_after_close(payment.id).await?;
        let status = if last.status.open() {
            let asked_before = asked.filter(|asked| asked.attempt == attempt.attempt);
            let may_be_sent =
                |inquired: Inquired| inquired.bank_holds_no_transfer && inquired.status.open();
            let inquired = match asked_before {
                Some(asked) if !may_be_sent(asked) => asked,
                _ => self.inquire(&attempt, payment).await?,
            };
            if inquired.bank_holds_no_transfer && inquired.status.open() && !paid_after_close {
                self.pay(&attempt, payment, under).await?
            } else {
                inquired.status
            }
        } else {
            last.status
        };
        if paid_after_close && !status.open() && !status.moved_money() {
            return Ok(PayoutStatus::ClosedButPaid);
        }
        let replaced = match status {
            PayoutStatus::Refused => attempt.account != *account,
            status => LastPayout {
                status,
                bank_silent_since_close: last.bank_silent_since_close,
            }
            .allows_a_new_attempt(),
        };
        if replaced {
            return self
                .send_attempt(payment, attempt.attempt + 1, account, under)
                .await;
        }
        Ok(status)
    }

    async fn send_attempt(
        &self,
        payment: &Payment,
        number: i32,
        account: &BankAccount,
        under: PayoutAuthorityState,
    ) -> Result<PayoutStatus, StoreFailed> {
        let wanted = PayoutAttempt {
            payment_id: payment.id,
            attempt: number,
            account: account.clone(),
        };
        if self.held_before_the_send(payment, under).await? {
            return Ok(PayoutStatus::Unconfirmed);
        }
        failpoint!(self, SETTLEMENT_BEFORE_ATTEMPT);
        let (attempt, status, claimed) = self
            .store
            .attempt(&wanted, &payment.request.merchant, payment.payout_sent())
            .await?;
        failpoint!(self, SETTLEMENT_AFTER_ATTEMPT);
        if claimed && number == 1 {
            self.flow.settlement_started(payment);
        }
        if status == PayoutStatus::Unconfirmed {
            return self.transfer(&attempt, payment, under).await;
        }
        Ok(status)
    }

    async fn inquire(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
    ) -> Result<Inquired, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_INQUIRY);
        let answer = self.ask_the_bank(&attempt.request_id()).await;
        failpoint!(self, SETTLEMENT_AFTER_INQUIRY);
        Ok(Inquired {
            attempt: attempt.attempt,
            status: self.record(attempt, Some(payment), &answer).await?,
            bank_holds_no_transfer: answer == BankAnswer::NoTransfer,
            bank_answered: answer != BankAnswer::NotAnswered,
        })
    }

    async fn follow_payouts_that_were_sent(&self) -> Result<Followed, StoreFailed> {
        let mut followed = Followed::default();
        let mut bank_silent_for = Duration::ZERO;
        let mut ledger_silent_for = Duration::ZERO;
        for payment_id in self
            .store
            .payments_whose_payout_awaits_the_bank_or_the_ledger()
            .await?
        {
            let Some(payment) = self.store.find(payment_id).await? else {
                continue;
            };
            let Some((attempt, last)) = self.store.last_attempt(payment_id).await? else {
                continue;
            };
            if payment.status != PaymentStatus::Paid
                || !(last.status.open() || last.status.moved_money())
            {
                continue;
            }
            let status = if last.status.open() {
                if bank_silent_for >= self.payouts.unanswered_inquiries {
                    followed.left_for_a_later_run.insert(payment_id);
                    continue;
                }
                let started = Instant::now();
                let inquired = self.inquire(&attempt, &payment).await?;
                followed.asked.insert(payment_id, inquired);
                if !inquired.bank_answered {
                    bank_silent_for += started.elapsed();
                }
                inquired.status
            } else {
                last.status
            };
            if status.moved_money() {
                if ledger_silent_for >= self.payouts.unanswered_confirmations {
                    followed.left_for_a_later_run.insert(payment_id);
                    continue;
                }
                let started = Instant::now();
                if !self.settle_what_moved(&payment, status).await? {
                    ledger_silent_for += started.elapsed();
                }
            } else if !status.open() {
                self.after_the_bank_answered(&payment, status).await?;
            }
        }
        if !followed.left_for_a_later_run.is_empty() {
            warn!(
                payouts = followed.left_for_a_later_run.len(),
                "Settlement left {} payouts that wait for the bank or the ledger to a later run and pays none of them in this one, because the inquiries the bank did not answer in this run took {:?} and the payouts the ledger did not confirm took {:?}",
                followed.left_for_a_later_run.len(),
                bank_silent_for,
                ledger_silent_for
            );
        }
        Ok(followed)
    }

    async fn follow_the_bank(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
    ) -> Result<Payout, ActionRefused> {
        let payment = self.store.find(attempt.payment_id).await?;
        let status = self.record(attempt, payment.as_ref(), answer).await?;
        if let Some(payment) = payment {
            self.after_the_bank_answered(&payment, status).await?;
        }
        Err(ActionRefused::BankAnswered)
    }

    async fn record(
        &self,
        attempt: &PayoutAttempt,
        payment: Option<&Payment>,
        answer: &BankAnswer,
    ) -> Result<PayoutStatus, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_ANSWER);
        let (status, changed) = self
            .store
            .answered(attempt, answer, self.payouts.review_after)
            .await?;
        failpoint!(self, SETTLEMENT_AFTER_ANSWER);
        if let Some(payment) = payment
            && changed
            && status == PayoutStatus::Refused
        {
            self.flow.paid_out(payment, status);
        }
        Ok(status)
    }

    async fn settle_what_moved(
        &self,
        payment: &Payment,
        payout: PayoutStatus,
    ) -> Result<bool, StoreFailed> {
        if payout == PayoutStatus::PaidDespiteRefusal {
            error!(
                payment_id = payment.id,
                merchant_id = payment.request.merchant.as_str(),
                "The bank refused the payout of payment {} to merchant {} but its money moved, so it is settled, never sent again and listed until a person acknowledges it",
                payment.id,
                payment.request.merchant.as_str()
            );
        }
        failpoint!(self, SETTLEMENT_BEFORE_CONFIRM);
        let confirmed = self.wallet.confirm_payout(payment).await;
        failpoint!(self, SETTLEMENT_AFTER_CONFIRM);
        if confirmed {
            failpoint!(self, SETTLEMENT_BEFORE_SETTLE);
            let settled = self.store.settle(payment.id).await?;
            failpoint!(self, SETTLEMENT_AFTER_SETTLE);
            if settled {
                if payment.payout_sent() == 0 {
                    self.flow.settlement_started(payment);
                }
                self.flow.paid_out(payment, payout);
                self.flow.settled(payment);
            }
        }
        Ok(confirmed)
    }

    async fn after_the_bank_answered(
        &self,
        payment: &Payment,
        payout: PayoutStatus,
    ) -> Result<(), StoreFailed> {
        match payout {
            status if status.moved_money() => {
                self.settle_what_moved(payment, status).await?;
            }
            PayoutStatus::Refused => error!(
                payment_id = payment.id,
                merchant_id = payment.request.merchant.as_str(),
                "The bank refused the payout of payment {} to merchant {}, so it stays paid until the merchant registers another account or a person sends a new attempt",
                payment.id,
                payment.request.merchant.as_str()
            ),
            PayoutStatus::Processing => warn!(
                payment_id = payment.id,
                "The bank still processes the payout of payment {}, so the next run asks again",
                payment.id
            ),
            PayoutStatus::NeedsReview => error!(
                payment_id = payment.id,
                "Nobody could ask the bank about the payout of payment {} for too long, so it needs review and the next run asks again",
                payment.id
            ),
            PayoutStatus::NotSent => warn!(
                payment_id = payment.id,
                "The bank never received the payout of payment {}, so the next run sends a new attempt",
                payment.id
            ),
            PayoutStatus::ClosedAsNotPaid => warn!(
                payment_id = payment.id,
                "A person closed the payout of payment {} as not paid, so a run sends a new attempt once the bank answered that it did not pay it",
                payment.id
            ),
            _ => warn!(
                payment_id = payment.id,
                "The bank did not confirm the payout of payment {}, so the next run asks again",
                payment.id
            ),
        }
        Ok(())
    }

    async fn pay(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
        under: PayoutAuthorityState,
    ) -> Result<PayoutStatus, StoreFailed> {
        if self.held_before_the_send(payment, under).await? {
            return Ok(PayoutStatus::Unconfirmed);
        }
        self.transfer(attempt, payment, under).await
    }

    async fn held_before_the_send(
        &self,
        payment: &Payment,
        under: PayoutAuthorityState,
    ) -> Result<bool, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND);
        Ok(under == PayoutAuthorityState::Money && !self.money_lets_send(payment).await?)
    }

    async fn transfer(
        &self,
        attempt: &PayoutAttempt,
        payment: &Payment,
        under: PayoutAuthorityState,
    ) -> Result<PayoutStatus, StoreFailed> {
        failpoint!(self, SETTLEMENT_BEFORE_PERMIT_TO_SEND);
        let Some(permit) = self
            .store
            .permit(
                PayoutEffect::BankSend,
                payment.id,
                &attempt.request_id(),
                under,
            )
            .await?
        else {
            self.not_permitted(payment, PayoutEffect::BankSend);
            return Ok(PayoutStatus::Unconfirmed);
        };
        failpoint!(self, SETTLEMENT_BEFORE_TRANSFER);
        let answer = self
            .bank
            .pay(
                &attempt.request_id(),
                &attempt.account,
                payment.payout_sent(),
            )
            .await;
        failpoint!(self, SETTLEMENT_AFTER_TRANSFER);
        if answer.status().is_none() {
            return Ok(PayoutStatus::Unconfirmed);
        }
        self.close_permit_returned(permit, payment).await;
        self.record(attempt, Some(payment), &answer).await
    }

    async fn ask_the_bank(&self, request_id: &str) -> BankAnswer {
        let answer = self.bank.inquire(request_id).await;
        if answer.status().is_some()
            && self
                .store
                .permits_answered(PayoutEffect::BankSend, request_id)
                .await
                .is_err()
        {
            warn!(
                request_id,
                "The permits of bank send {request_id} were not closed although the bank answered for it, so the next answer or a handover closes them"
            );
        }
        answer
    }

    async fn close_permit_returned(&self, permit: i64, payment: &Payment) {
        for _ in 0..PERMIT_CLOSE_ATTEMPTS {
            if self.store.returned(permit).await.is_ok() {
                return;
            }
        }
        error!(
            permit_id = permit,
            payment_id = payment.id,
            "Permit {} of payment {} was not closed although its effect reported back, so a handover waits for it until an admin retires it",
            permit,
            payment.id
        );
    }

    fn not_permitted(&self, payment: &Payment, effect: PayoutEffect) {
        warn!(
            payment_id = payment.id,
            effect = effect.as_str(),
            "Nothing of the payout of payment {} is started as {}, because the authority over the stops of the payouts is being handed over or changed hands since this work read it",
            payment.id,
            effect.as_str()
        );
    }

    async fn finalize_handover(
        &self,
        cutover: &Cutover,
        activation: Activation,
        receipts: &[ControlReceipt],
        reason: &Reason,
    ) -> Result<HandedOver, StoreFailed> {
        failpoint!(self, HANDOVER_BEFORE_FINALIZE);
        Ok(
            match self
                .store
                .finalize(cutover.id, &activation, receipts, reason)
                .await?
            {
                Finalized::Now => {
                    warn!(
                        cutover_id = cutover.id.to_string(),
                        staff = reason.staff,
                        activation_revision = activation.activation_revision,
                        "The authority over the stops of the payouts is handed over to money-service, which enforces its blocks from revision {} on",
                        activation.activation_revision
                    );
                    HandedOver::Finalized(Box::new(activation))
                }
                Finalized::Before(kept) => HandedOver::Finalized(Box::new(kept)),
                Finalized::Held => HandedOver::Held,
                Finalized::NotThisHandover => HandedOver::NotPaused,
            },
        )
    }

    async fn drain_permits(&self) -> Result<Vec<OpenPermit>, StoreFailed> {
        for permit in self.store.open_permits().await? {
            if permit.effect != PayoutEffect::BankSend {
                continue;
            }
            let held = matches!(
                self.bank.inquire(&permit.request_id).await,
                BankAnswer::Landed
                    | BankAnswer::LandedDespiteRefusal(_)
                    | BankAnswer::Refused(_)
                    | BankAnswer::StillProcessing
            );
            if held {
                self.store
                    .close_permit(permit.id, PermitClosed::HeldByTheReceiver)
                    .await?;
            }
        }
        self.store.open_permits().await
    }

    async fn activation_kept_by_money(
        &self,
        cutover: &Cutover,
    ) -> Result<Option<Activation>, HandedOver> {
        match self.wallet.control().await {
            Asked::Answered(control) => match control.activation {
                Some(kept) if kept.of(cutover) && control.in_force(&kept) => Ok(Some(kept)),
                Some(kept) => Err(HandedOver::ActivatedForAnotherHandover(Box::new(kept))),
                None => Ok(None),
            },
            Asked::NotAnswered => Err(HandedOver::NotAnswered(HandoverStep::Recovery)),
            Asked::Refused {
                status,
                error,
                message,
            } => Err(HandedOver::Refused {
                step: HandoverStep::Recovery,
                status,
                error,
                message,
            }),
        }
    }

    async fn receipts_of(
        &self,
        cutover: &Cutover,
        reason: &Reason,
        import: bool,
    ) -> Result<Result<Vec<ControlReceipt>, HandedOver>, StoreFailed> {
        let mut receipts = Vec::with_capacity(cutover.source.len());
        for stop in &cutover.source {
            let asked = if import {
                self.wallet.import(stop, reason).await
            } else {
                match self.wallet.receipt(&stop.command_key()).await {
                    Asked::Answered(Some(receipt)) => Asked::Answered(receipt),
                    Asked::Answered(None) => Asked::Refused {
                        status: 404,
                        error: "PAYOUT_COMMAND_NOT_COMMITTED".to_owned(),
                        message: String::new(),
                    },
                    Asked::NotAnswered => Asked::NotAnswered,
                    Asked::Refused {
                        status,
                        error,
                        message,
                    } => Asked::Refused {
                        status,
                        error,
                        message,
                    },
                }
            };
            match asked {
                Asked::Answered(receipt) => {
                    self.store.keep_receipt(cutover.id, &receipt).await?;
                    receipts.push(receipt);
                }
                Asked::NotAnswered => {
                    return Ok(Err(HandedOver::NotAnswered(HandoverStep::Import)));
                }
                Asked::Refused {
                    status,
                    error,
                    message,
                } => {
                    return Ok(Err(HandedOver::Refused {
                        step: HandoverStep::Import,
                        status,
                        error,
                        message,
                    }));
                }
            }
        }
        Ok(Ok(receipts))
    }

    async fn activate_handover(
        &self,
        cutover: &Cutover,
        receipts: &[ControlReceipt],
        terms: &HandoverTerms,
        reason: &Reason,
    ) -> Result<Activation, HandedOver> {
        let command_key = format!("payment-handover-{}", cutover.id);
        let started = Instant::now();
        let mut last = HandedOver::NotAnswered(HandoverStep::Reconciliation);
        for attempt in 0..HANDOVER_ACTIVATION_ATTEMPTS {
            if attempt > 0 {
                if started.elapsed() + HANDOVER_RETRY_AFTER >= HANDOVER_ACTIVATION_BUDGET {
                    break;
                }
                tokio::time::sleep(HANDOVER_RETRY_AFTER).await;
            }
            failpoint!(self, HANDOVER_BEFORE_RECONCILIATION);
            let run = match self.wallet.reconcile_for(cutover).await {
                Asked::Answered(run) => run,
                Asked::NotAnswered => {
                    last = HandedOver::NotAnswered(HandoverStep::Reconciliation);
                    continue;
                }
                Asked::Refused {
                    status,
                    error,
                    message,
                } => {
                    return Err(HandedOver::Refused {
                        step: HandoverStep::Reconciliation,
                        status,
                        error,
                        message,
                    });
                }
            };
            if !run.completed() {
                last = HandedOver::Refused {
                    step: HandoverStep::Reconciliation,
                    status: 409,
                    error: ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION.to_owned(),
                    message: format!(
                        "The run {} for the handover ended as {} and proves nothing.",
                        run.run_id, run.outcome
                    ),
                };
                continue;
            }
            failpoint!(self, HANDOVER_BEFORE_ACTIVATION);
            match self.store.authority().await {
                Ok(now)
                    if now
                        .cutover
                        .as_ref()
                        .is_some_and(|now| now.held_by.is_some()) =>
                {
                    return Err(HandedOver::Held);
                }
                Ok(_) => {}
                Err(StoreFailed) => {
                    last = HandedOver::NotAnswered(HandoverStep::Activation);
                    continue;
                }
            }
            let asked = self
                .wallet
                .activate(&ActivationAsked {
                    command_key: &command_key,
                    cutover,
                    run_id: run.run_id,
                    evidence_max_age_seconds: terms.evidence_max_age_seconds,
                    empty_ledger_accepted: terms.empty_ledger_accepted,
                    covered: receipts,
                    preflight: &terms.preflight,
                    by: reason,
                })
                .await;
            failpoint!(self, HANDOVER_AFTER_ACTIVATION);
            match asked {
                Asked::Answered(activation) if activation.of(cutover) => return Ok(activation),
                Asked::Answered(activation) => {
                    return Err(HandedOver::ActivatedForAnotherHandover(Box::new(
                        activation,
                    )));
                }
                Asked::NotAnswered => {
                    if let Some(kept) = self.activation_kept_by_money(cutover).await? {
                        return Ok(kept);
                    }
                    last = HandedOver::NotAnswered(HandoverStep::Activation);
                }
                Asked::Refused {
                    status,
                    error,
                    message,
                } => {
                    let again = error == ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION;
                    last = HandedOver::Refused {
                        step: HandoverStep::Activation,
                        status,
                        error,
                        message,
                    };
                    if !again {
                        return Err(last);
                    }
                }
            }
        }
        Err(last)
    }

    pub async fn authority_after_its_first_control(
        &self,
    ) -> Result<PayoutAuthorityNow, StoreFailed> {
        let now = self.store.authority().await?;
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
        match self.wallet.control().await {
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

    async fn control_in_force(&self, authority: &PayoutAuthorityNow) -> Option<MoneyControl> {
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

    async fn money_lets_send(&self, payment: &Payment) -> Result<bool, StoreFailed> {
        let authority = self.store.authority().await?;
        let merchant = &payment.request.merchant;
        let control = self.control_read(&authority).await;
        let held_by = match NewPayoutsHeldBy::of(control.as_ref(), OffsetDateTime::now_utc()) {
            Some(held_by) => held_by,
            None if control.is_some_and(|control| control.stops(merchant)) => {
                NewPayoutsHeldBy::Block
            }
            None => return Ok(true),
        };
        let held_by = held_by.as_str();
        warn!(
            payment_id = payment.id,
            merchant_id = merchant.as_str(),
            held_by,
            "The payout of payment {} is not sent to the bank now, because the payout control of money-service was read again before the send and holds it, for {held_by}",
            payment.id
        );
        Ok(false)
    }

    async fn control_read(&self, authority: &PayoutAuthorityNow) -> Option<MoneyControl> {
        let activation = authority.activation.as_ref()?;
        match self.wallet.control().await {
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

    async fn payouts_may_move(&self, moved: Moved) -> Result<PayoutAuthorityState, ActionRefused> {
        let authority = self.authority_after_its_first_control().await?;
        match authority.state {
            PayoutAuthorityState::Cutover => return Err(ActionRefused::AuthorityInCutover),
            PayoutAuthorityState::Legacy if authority.awaits_its_first_control() => {
                return Err(ActionRefused::ControlNotRead);
            }
            PayoutAuthorityState::Legacy => {
                if self.store.latest().await?.is_some_and(|stop| stop.active()) {
                    return Err(ActionRefused::PayoutsStopped);
                }
            }
            PayoutAuthorityState::Money => {
                let control = self
                    .control_in_force(&authority)
                    .await
                    .ok_or(ActionRefused::ControlNotRead)?;
                let merchant = match moved {
                    Moved::Payout(id) => self.store.payout(id).await?.map(|payout| payout.merchant),
                    Moved::Payment(id) => self
                        .store
                        .find(id)
                        .await?
                        .map(|payment| payment.request.merchant),
                };
                if control.stops_every_merchant()
                    || merchant.is_some_and(|merchant| control.stops(&merchant))
                {
                    return Err(ActionRefused::PayoutsStopped);
                }
            }
        }
        match self.ledger_reconciles().await? {
            Some(true) => Ok(authority.state),
            Some(false) => Err(ActionRefused::PayoutsStopped),
            None => Err(ActionRefused::LedgerNotRead),
        }
    }

    async fn payout_now(&self, payout_id: i64) -> Result<Payout, ActionRefused> {
        self.store
            .payout(payout_id)
            .await?
            .ok_or(ActionRefused::StoreFailed)
    }

    async fn resume(&self, payment: &Payment) -> Result<Option<Payment>, StoreFailed> {
        failpoint!(self, PAYMENT_BEFORE_DEBIT);
        let debit = self.wallet.debit(payment).await;
        failpoint!(self, PAYMENT_AFTER_DEBIT);
        let concluded = match debit {
            Debit::NotPostable => self.void_debit_not_postable(payment).await,
            debit => debit.concludes(),
        };
        let Some(outcome) = concluded else {
            return Ok(None);
        };
        failpoint!(self, PAYMENT_BEFORE_CONCLUDE);
        let moved = self.store.conclude(payment.id, outcome).await?;
        failpoint!(self, PAYMENT_AFTER_CONCLUDE);
        let concluded = self.store.find(payment.id).await?.ok_or(StoreFailed)?;
        if moved {
            self.flow.concluded(&concluded);
        }
        Ok(Some(concluded))
    }

    async fn void_debit_not_postable(&self, payment: &Payment) -> Option<PaymentStatus> {
        let voiding = self.wallet.void_debit(payment).await;
        error!(
            payment_id = payment.id,
            debit_request_id = payment.debit_request_id(),
            outcome = voiding.as_str(),
            "The ledger cannot post the debit of payment {}, so its debit was voided and the answer of the void concludes the payment",
            payment.id
        );
        voiding.concludes()
    }

    async fn claim(&self, requested: &NewPayment) -> Result<(Payment, bool), PaymentRefused> {
        let merchant = match self.payee(requested).await? {
            Ok(merchant) => merchant,
            Err(refusal) => {
                self.flow.refused(requested, refusal);
                return Err(PaymentRefused::Refused(refusal));
            }
        };
        let charge = merchant.fee_rate.charge(requested.price);
        failpoint!(self, PAYMENT_BEFORE_CLAIM);
        let claimed = self
            .store
            .claim(requested, merchant.fee_rate, charge)
            .await?;
        failpoint!(self, PAYMENT_AFTER_CLAIM);
        if claimed.stored_by_this_claim {
            self.flow.requested(&claimed.payment);
        }
        Ok((claimed.payment, !claimed.stored_by_this_claim))
    }

    async fn payee(
        &self,
        requested: &NewPayment,
    ) -> Result<Result<Merchant, Refusal>, PaymentRefused> {
        if !self.members.membership(&requested.payer).await?.valid {
            return Ok(Err(Refusal::InvalidPayer));
        }
        let member = self.members.membership(&requested.merchant).await?;
        if !member.valid || !member.corp {
            return Ok(Err(Refusal::InvalidMerchant));
        }
        let merchant = self
            .store
            .enroll(&requested.merchant, self.fee_rate)
            .await?;
        if !merchant.switched_on() {
            return Ok(Err(Refusal::MerchantSuspended));
        }
        Ok(Ok(merchant))
    }

    async fn checkout(&self, session: CheckoutSession) -> Result<Checkout, StoreFailed> {
        let taken_by = self
            .store
            .find_by_request_id(&session.id.request_id())
            .await?;
        Ok(Checkout { session, taken_by })
    }
}

impl<S, M, W, B, F, H, E> PaymentUseCases for PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + PayoutControl + Send + Sync + 'static,
    B: Bank + Send + Sync + 'static,
    F: FlowSteps + RepeatedRequests + Send + Sync + 'static,
    H: WebhookSender + Send + Sync + 'static,
    E: Encryption + Send + Sync + 'static,
{
    fn review_after_attempts(&self) -> i32 {
        self.sweep.attempts
    }

    async fn request(&self, requested: NewPayment) -> Result<Payment, PaymentRefused> {
        let (payment, earlier) = match self.store.find_by_request_id(&requested.request_id).await? {
            Some(payment) => (payment, true),
            None => self.claim(&requested).await?,
        };
        if !payment.same_request_as(&requested) {
            self.flow.other_content(Repeatable::Payment);
            return Err(PaymentRefused::RequestIdReused);
        }
        if earlier {
            self.flow.same_request(Repeatable::Payment);
        }
        if payment.status != PaymentStatus::Requested {
            return Ok(payment);
        }
        if earlier && self.store.close_unfinished(payment.id).await? {
            return Err(PaymentRefused::BeingClosed);
        }
        let concluded = self
            .resume(&payment)
            .await?
            .ok_or(PaymentRefused::NotConfirmed)?;
        if earlier
            && concluded.status == PaymentStatus::Paid
            && self.store.close_unfinished(concluded.id).await?
        {
            error!(
                payment_id = concluded.id,
                debit_request_id = concluded.debit_request_id(),
                "A repeated request paid payment {} while a staff member started to close it, so the close did not stop it: check the reason of the close and refund the payment when the close was meant to stop it",
                concluded.id
            );
        }
        Ok(concluded)
    }

    async fn history(&self, membership_id: &MembershipId) -> Result<Vec<Payment>, StoreFailed> {
        self.store.paid_by(membership_id, None, HISTORY_SIZE).await
    }

    async fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.store.paid_by(membership_id, before, limit).await
    }

    async fn payable(&self) -> Result<Vec<Payment>, StoreFailed> {
        self.store.payable().await
    }

    async fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<(Vec<Payment>, i64), StoreFailed> {
        let found = self.store.payable_after(after, limit).await?;
        Ok((found, self.store.payable_count().await?))
    }

    async fn reviews(&self) -> Result<Vec<Swept>, StoreFailed> {
        self.store.reviews(self.sweep.attempts).await
    }

    async fn review_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<(Vec<Swept>, i64), StoreFailed> {
        let found = self
            .store
            .reviews_after(self.sweep.attempts, after, limit)
            .await?;
        Ok((found, self.store.reviews_count(self.sweep.attempts).await?))
    }

    async fn retry_review(&self, id: i64, reason: Reason) -> Result<Payment, ReviewRefused> {
        failpoint!(self, REVIEW_BEFORE_NOTE);
        let noted = self
            .store
            .note_retry(id, self.sweep.attempts, &reason)
            .await?;
        failpoint!(self, REVIEW_AFTER_NOTE);
        let payment = noted.ok_or(ReviewRefused::NotInReview)?;
        info!(
            payment_id = id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member tried payment {id} that waited for review again"
        );
        Ok(self.resume(&payment).await?.unwrap_or(payment))
    }

    async fn close_review(&self, id: i64, reason: Reason) -> Result<ClosedReview, ReviewRefused> {
        let noted = self
            .store
            .note_close(id, self.sweep.attempts, &reason)
            .await?;
        let payment = noted.ok_or(ReviewRefused::NotInReview)?;
        failpoint!(self, REVIEW_BEFORE_VOID);
        let debit = self.wallet.void_debit(&payment).await;
        let moved = self.store.close_review(&payment, debit, &reason).await?;
        info!(
            payment_id = id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            debit_request_id = payment.debit_request_id(),
            debit = debit.as_str(),
            "A staff member asked to close payment {id} that waited for review, and money-service answered {} for its debit",
            debit.as_str()
        );
        if debit.concludes().is_none() {
            return Err(ReviewRefused::VoidNotConfirmed);
        }
        let payment = self.store.find(id).await?.ok_or(StoreFailed)?;
        if moved {
            self.flow.concluded(&payment);
        }
        Ok(ClosedReview { payment, debit })
    }

    async fn finish_settlement(&self, payment_id: i64) -> Result<Settled, SettlementRefused> {
        let paid = self
            .store
            .find(payment_id)
            .await?
            .ok_or(SettlementRefused::PaymentNotFound)?;
        let last_payout = self
            .store
            .last_attempt(payment_id)
            .await?
            .map(|(_, last)| last.status);
        if paid.status == PaymentStatus::Paid {
            if !last_payout.is_some_and(PayoutStatus::moved_money) {
                let held_by_a_refund = paid.payout.is_none()
                    && (!paid.owes_a_payout() || self.store.refund_open(payment_id).await?);
                return Err(if held_by_a_refund {
                    SettlementRefused::RefundInProgress
                } else {
                    SettlementRefused::PayoutNotPaid
                });
            }
            if !self.wallet.confirm_payout(&paid).await {
                return Err(SettlementRefused::PayoutNotRecorded);
            }
        }
        let settled_now = self.store.settle(payment_id).await?;
        let payment = self
            .store
            .find(payment_id)
            .await?
            .ok_or(SettlementRefused::PaymentNotFound)?;
        if payment.status != PaymentStatus::Settled {
            return Err(SettlementRefused::PaymentNotPaid);
        }
        if settled_now {
            if let Some(payout) = last_payout {
                self.flow.paid_out(&payment, payout);
            }
            self.flow.settled(&payment);
        }
        Ok(Settled {
            payment,
            already_settled: !settled_now,
        })
    }

    async fn unpaid(&self) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        let unpaid = self.store.unpaid().await?;
        self.store.to_handle(self.payouts.processing_alert).await?;
        Ok(unpaid)
    }

    async fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<UnpaidPage, StoreFailed> {
        Ok(UnpaidPage::of(self.unpaid().await?, reason, after, limit))
    }

    async fn payouts(
        &self,
        status: PayoutStatus,
        page: Page,
    ) -> Result<Listed<Payout>, StoreFailed> {
        let found = self
            .store
            .payouts(status, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |payout| payout.id))
    }

    async fn ask_bank_again(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        failpoint!(self, ASK_BEFORE_NOTE);
        let noted = self.store.note_ask(payout_id, &reason).await?;
        failpoint!(self, ASK_AFTER_NOTE);
        let (attempt, payment) = noted.ok_or(ActionRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member asked the bank again about the payout {} of payment {} under the request id {}",
            payout_id,
            payment.id,
            attempt.request_id()
        );
        let status = self.inquire(&attempt, &payment).await?.status;
        self.after_the_bank_answered(&payment, status).await?;
        self.payout_now(payout_id).await
    }

    async fn send_new_attempt(
        &self,
        payout_id: i64,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        let under = self.payouts_may_move(Moved::Payout(payout_id)).await?;
        failpoint!(self, ACTION_BEFORE_NOTE);
        let noted = self.store.note_new_attempt(payout_id, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let (new_payout, attempt, payment) = noted.ok_or(ActionRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member sent attempt {} of the payout of payment {} after the bank refused the payout {}",
            attempt.attempt,
            payment.id,
            payout_id
        );
        let status = self.pay(&attempt, &payment, under).await?;
        self.after_the_bank_answered(&payment, status).await?;
        self.payout_now(new_payout).await
    }

    async fn acknowledge(
        &self,
        payout_id: i64,
        status: PayoutStatus,
        reason: Reason,
    ) -> Result<Payout, ActionRefused> {
        if status == PayoutStatus::ClosedButPaid {
            let twice: Vec<PaidTwice> = self.store.paid_twice(Some(payout_id)).await?;
            if let Some(paid) = twice.first()
                && !(self.book_claim(paid).await?
                    && self.wallet.recover_claim(&paid.request_id, &reason).await)
            {
                return Err(ActionRefused::BankClaimNotRecovered);
            }
        }
        failpoint!(self, ACTION_BEFORE_NOTE);
        let acknowledged = self.store.acknowledge(payout_id, status, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        if !acknowledged {
            return Err(ActionRefused::NotWaiting);
        }
        info!(
            payout_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member acknowledged the payout {} that is {}",
            payout_id,
            status.as_str()
        );
        self.payout_now(payout_id).await
    }

    async fn payout_in_review(&self, payout_id: i64) -> Result<Option<Payout>, StoreFailed> {
        Ok(self
            .store
            .payout(payout_id)
            .await?
            .filter(|payout| payout.status == PayoutStatus::NeedsReview && payout.last_attempt))
    }

    async fn close_payout(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: Reason,
        approval: Option<i64>,
    ) -> Result<Payout, ActionRefused> {
        let payout = self
            .payout_in_review(payout_id)
            .await?
            .ok_or(ActionRefused::NotWaiting)?;
        let request_id = payout.attempt.request_id();
        failpoint!(self, SETTLEMENT_BEFORE_INQUIRY);
        let answer = self.ask_the_bank(&request_id).await;
        failpoint!(self, SETTLEMENT_AFTER_INQUIRY);
        if answer != BankAnswer::NotAnswered {
            return self.follow_the_bank(&payout.attempt, &answer).await;
        }
        let mut outcome = None;
        if closed_as == PayoutStatus::ClosedAsNotPaid {
            failpoint!(self, SETTLEMENT_BEFORE_VOID);
            let voided = self.bank.void(&request_id, &reason).await;
            failpoint!(self, SETTLEMENT_AFTER_VOID);
            let cancel = match voided {
                Some(TransferCancel::BankAnswerUnknown) => {
                    failpoint!(self, SETTLEMENT_BEFORE_CLOSE_BY_HAND);
                    let closed = self.bank.close_as_not_paid(&request_id, &reason).await;
                    failpoint!(self, SETTLEMENT_AFTER_CLOSE_BY_HAND);
                    closed
                }
                cancel => cancel,
            };
            match cancel.and_then(TransferCancel::closed_as) {
                Some(closed) => {
                    outcome = Some(closed);
                    info!(
                        payout_id,
                        request_id,
                        outcome = closed.as_str(),
                        "banking-service never sends the transfer of payout {} after it was closed as not paid, {}",
                        payout_id,
                        closed.as_str()
                    );
                }
                None => match cancel {
                    Some(TransferCancel::Applied) => {
                        let answer = match self.ask_the_bank(&request_id).await {
                            BankAnswer::NotAnswered => BankAnswer::Landed,
                            answer => answer,
                        };
                        return self.follow_the_bank(&payout.attempt, &answer).await;
                    }
                    _ => return Err(ActionRefused::TransferNotCancelled),
                },
            }
        }
        failpoint!(self, ACTION_BEFORE_NOTE);
        let closed = self
            .store
            .close(payout_id, closed_as, outcome, &reason, approval)
            .await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let payment = closed.ok_or(ActionRefused::NotWaiting)?;
        info!(
            payout_id,
            payment_id = payment.id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member closed the payout {} of payment {} as {}",
            payout_id,
            payment.id,
            closed_as.as_str()
        );
        self.after_the_bank_answered(&payment, closed_as).await?;
        self.payout_now(payout_id).await
    }

    async fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> Result<Payment, ActionRefused> {
        let under = self.payouts_may_move(Moved::Payment(payment_id)).await?;
        failpoint!(self, ACTION_BEFORE_NOTE);
        let noted = self.store.note_settle_again(payment_id, &reason).await?;
        failpoint!(self, ACTION_AFTER_NOTE);
        let payment = noted.ok_or(ActionRefused::NotHeld)?;
        info!(
            payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member settles payment {} again after the ledger refused its payout",
            payment_id
        );
        match self
            .bank
            .registered_account(&payment.request.merchant)
            .await
        {
            Ok(AccountOnFile::Valid(account)) => {
                self.settle(&payment, &account, None, under).await?
            }
            Ok(AccountOnFile::Missing) => {
                self.store
                    .hold(payment.id, SettlementHold::NoBankAccount)
                    .await?
            }
            Ok(AccountOnFile::NotValid(_)) => {
                self.store
                    .hold(payment.id, SettlementHold::BankAccountNotValid)
                    .await?
            }
            Err(BankNotAnswered) => {}
        }
        self.store
            .find(payment_id)
            .await?
            .ok_or(ActionRefused::StoreFailed)
    }

    async fn merchant(&self, id: &MembershipId) -> Result<MerchantStanding, MerchantRefused> {
        self.store
            .standing(id)
            .await?
            .ok_or(MerchantRefused::NotFound)
    }

    async fn merchant_changes(
        &self,
        id: &MembershipId,
        page: Page,
    ) -> Result<Listed<RecordedChange>, MerchantRefused> {
        if self.store.merchant(id).await?.is_none() {
            return Err(MerchantRefused::NotFound);
        }
        let found = self
            .store
            .changes_of(id, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn received(
        &self,
        filter: &ReceivedFilter,
        page: Page,
    ) -> Result<Listed<ReceivedPayment>, StoreFailed> {
        let found = self
            .store
            .received(filter, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |received| received.payment.id))
    }

    async fn sales(&self, merchant: &MembershipId, period: Period) -> Result<Sales, StoreFailed> {
        self.store.sales(merchant, period).await
    }

    async fn statistics(
        &self,
        merchant: &MembershipId,
        period: Period,
        unit: StatisticsUnit,
        zone: &TimeZoneName,
    ) -> Result<Statistics, StatisticsRefused> {
        let (Some(from), Some(to)) = (period.from, period.to) else {
            return Err(StatisticsRefused::PeriodRequired);
        };
        if to - from > LONGEST_STATISTICS {
            return Err(StatisticsRefused::PeriodTooLong);
        }
        let buckets = self
            .store
            .sales_by(merchant, period, unit, zone)
            .await?
            .ok_or(StatisticsRefused::TimeZoneUnknown)?;
        let total = self.store.sales(merchant, period).await?;
        Ok(Statistics { buckets, total })
    }

    async fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        page: Page,
    ) -> Result<Listed<MerchantPayout>, StoreFailed> {
        let found = self
            .store
            .payouts_of(merchant, period, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |payout| payout.id))
    }

    async fn change_merchant(
        &self,
        merchant: Merchant,
        reason: Reason,
    ) -> Result<MerchantStanding, MerchantRefused> {
        if !self.members.membership(&merchant.id).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        let saved = self.store.save_merchant(&merchant, &reason).await?;
        info!(
            merchant_id = saved.id.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            fee_rate_basis_points = saved.fee_rate.basis_points(),
            merchant_status = saved.status.as_str(),
            "A staff member saved the fee rate and the status of merchant {}",
            saved.id.as_str()
        );
        self.store
            .standing(&saved.id)
            .await?
            .ok_or(MerchantRefused::StoreFailed)
    }

    async fn issue_key(
        &self,
        merchant: &MembershipId,
        scopes: &[KeyScope],
        by: &ChangedBy,
    ) -> Result<(ApiKey, IssuedKey), MerchantRefused> {
        if !self.members.membership(merchant).await?.corp {
            return Err(MerchantRefused::NotFound);
        }
        let key = ApiKey::from_random(random::<API_KEY_RANDOM_BYTES>());
        let issued = self
            .store
            .issue(merchant, key.prefix(), &key.digest(), scopes, by)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            key_id = issued.id,
            "Merchant {} got the API key {}",
            merchant.as_str(),
            issued.id
        );
        Ok((key, issued))
    }

    async fn keys(&self, merchant: &MembershipId) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.store.keys_of(merchant).await
    }

    async fn key_page(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> Result<Listed<IssuedKey>, StoreFailed> {
        let found = self
            .store
            .keys_before(merchant, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |key| key.id))
    }

    async fn key_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> Result<Listed<KeyChange>, StoreFailed> {
        let found = self
            .store
            .key_changes_of(merchant, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn revoke_key(
        &self,
        merchant: &MembershipId,
        key_id: i64,
        by: &ChangedBy,
    ) -> Result<IssuedKey, KeyRefused> {
        let revoked = self
            .store
            .revoke(merchant, key_id, by)
            .await?
            .ok_or(KeyRefused::NotFound)?;
        info!(
            merchant_id = merchant.as_str(),
            key_id,
            "The API key {} of merchant {} is revoked",
            key_id,
            merchant.as_str()
        );
        Ok(revoked)
    }

    async fn key_holder(&self, key: &ApiKey) -> Result<Option<KeyHolder>, StoreFailed> {
        self.store.holder(&key.digest()).await
    }

    async fn open_session(&self, order: NewSession) -> Result<Checkout, SessionRefused> {
        let merchant = self.store.enroll(&order.merchant, self.fee_rate).await?;
        if !merchant.switched_on() {
            return Err(SessionRefused::MerchantSuspended);
        }
        let id = SessionId::from_random(random::<SESSION_RANDOM_BYTES>());
        let session = self
            .store
            .open(&id, &order, CheckoutSession::LIFETIME)
            .await?;
        if session.order != order {
            return Err(SessionRefused::OrderIdReused);
        }
        Ok(self.checkout(session).await?)
    }

    async fn session(&self, id: &SessionId) -> Result<Checkout, SessionRefused> {
        let session = self
            .store
            .session(id)
            .await?
            .ok_or(SessionRefused::NotFound)?;
        Ok(self.checkout(session).await?)
    }

    async fn approve_session(
        &self,
        id: &SessionId,
        payer: MembershipId,
    ) -> Result<Checkout, ApprovalRefused> {
        let session = self
            .store
            .session(id)
            .await?
            .ok_or(ApprovalRefused::NotFound)?;
        let requested = session.payment_by(payer);
        let taken = self.store.find_by_request_id(&requested.request_id).await?;
        if taken.is_none() && session.lapsed {
            return Err(ApprovalRefused::Expired);
        }
        match self.request(requested).await {
            Ok(payment) => Ok(Checkout {
                session,
                taken_by: Some(payment),
            }),
            Err(PaymentRefused::RequestIdReused) => Err(ApprovalRefused::AlreadyApproved),
            Err(refused) => Err(ApprovalRefused::Payment(refused)),
        }
    }

    async fn payout_stop(&self) -> Result<Option<PayoutStop>, StoreFailed> {
        self.store.latest().await
    }

    async fn ask_refund(
        &self,
        asked: AskedRefund,
        merchant: Option<MembershipId>,
    ) -> Result<RefundAsked, StoreFailed> {
        failpoint!(self, REFUND_BEFORE_ASK);
        let answer = self
            .store
            .ask_refund(&asked, merchant.as_ref(), self.refund_policy)
            .await?;
        failpoint!(self, REFUND_AFTER_ASK);
        Ok(match answer {
            RefundAsked::Taken(refund) => {
                info!(
                    refund_id = refund.id,
                    payment_id = refund.payment_id,
                    requester_kind = refund.requester.kind(),
                    requester = refund.requester.name(),
                    amount = refund.split.amount,
                    "{} {} asked refund {} of {} from payment {}",
                    refund.requester.kind(),
                    refund.requester.name(),
                    refund.id,
                    refund.split.amount,
                    refund.payment_id
                );
                self.flow.refund_asked(&refund);
                if refund.status == RefundStatus::AwaitingApproval {
                    warn!(
                        refund_id = refund.id,
                        payment_id = refund.payment_id,
                        merchant_id = refund.merchant.as_str(),
                        approval_reason = refund.approval_reason.map(|reason| reason.as_str()),
                        "Refund {} of payment {} waits for an operator to approve it, because it goes over the limit of a day of merchant {}",
                        refund.id,
                        refund.payment_id,
                        refund.merchant.as_str()
                    );
                    RefundAsked::Taken(refund)
                } else {
                    RefundAsked::Taken(self.send_refund(refund).await?)
                }
            }
            RefundAsked::Refused(refund) => {
                info!(
                    refund_id = refund.id,
                    payment_id = refund.payment_id,
                    reason = refund.refusal.map(|refusal| refusal.as_str()),
                    "Refund {} of payment {} is refused",
                    refund.id,
                    refund.payment_id
                );
                self.flow.refund_concluded(&refund);
                RefundAsked::Refused(refund)
            }
            RefundAsked::Repeated(refund) if refund.status == RefundStatus::Requested => {
                RefundAsked::Repeated(self.send_refund(refund).await?)
            }
            other => other,
        })
    }

    async fn refunds_of_payment(
        &self,
        payment_id: i64,
        merchant: Option<&MembershipId>,
        page: Page,
    ) -> Result<Option<Listed<Refund>>, StoreFailed> {
        Ok(self
            .store
            .refunds_of_payment(payment_id, merchant, page.before, page.one_more())
            .await?
            .map(|found| page.cut(found, |refund| refund.id)))
    }

    async fn negative_balances(&self) -> Result<Vec<NegativeBalance>, StoreFailed> {
        self.store
            .negative_balances(self.negative_balance_overdue_after)
            .await
    }

    async fn refunds_of_merchant(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> Result<Listed<Refund>, StoreFailed> {
        let found = self
            .store
            .refunds_of_merchant(merchant, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |refund| refund.id))
    }

    async fn refunds_in(
        &self,
        status: RefundStatus,
        page: Page,
    ) -> Result<Listed<Refund>, StoreFailed> {
        let found = self
            .store
            .refunds_in(status, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |refund| refund.id))
    }

    async fn oldest_refunds_in(&self, status: RefundStatus) -> Result<Vec<Refund>, StoreFailed> {
        self.store.oldest_refunds_in(status, LARGEST_PAGE).await
    }

    async fn act_on_refund(
        &self,
        id: i64,
        action: StaffRefundAction,
        reason: Reason,
    ) -> Result<Refund, RefundRefused> {
        failpoint!(self, REFUND_BEFORE_STAFF);
        let noted = self.store.note_refund_action(id, action, &reason).await?;
        failpoint!(self, REFUND_AFTER_STAFF);
        let refund = acted(noted)?;
        info!(
            refund_id = id,
            payment_id = refund.payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            action = action.as_str(),
            "A staff member took the action {} on refund {} of payment {}",
            action.as_str(),
            id,
            refund.payment_id
        );
        match action {
            StaffRefundAction::AskAgain => Ok(self.send_refund(refund).await?),
            StaffRefundAction::Close => {
                self.flow.refund_concluded(&refund);
                Ok(refund)
            }
        }
    }

    async fn decide_approval(
        &self,
        id: i64,
        decision: ApprovalDecision,
        reason: Reason,
    ) -> Result<Refund, RefundRefused> {
        failpoint!(self, REFUND_BEFORE_STAFF);
        let decided = self.store.decide_approval(id, decision, &reason).await?;
        failpoint!(self, REFUND_AFTER_STAFF);
        let refund = acted(decided)?;
        info!(
            refund_id = id,
            payment_id = refund.payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            decision = decision.as_str(),
            "A staff member {} refund {} of payment {}",
            decision.as_str(),
            id,
            refund.payment_id
        );
        match decision {
            ApprovalDecision::Approve => Ok(self.send_refund(refund).await?),
            ApprovalDecision::Refuse => {
                self.flow.refund_concluded(&refund);
                Ok(refund)
            }
        }
    }

    async fn refund_controls(
        &self,
        merchant: &MembershipId,
    ) -> Result<RefundControls, StoreFailed> {
        self.store.refund_controls(merchant).await
    }

    async fn change_refund_controls(
        &self,
        merchant: &MembershipId,
        controls: RefundControls,
        reason: Reason,
    ) -> Result<RefundControlChange, StoreFailed> {
        let change = self
            .store
            .change_refund_controls(merchant, controls, &reason)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            refunds_enabled = controls.refunds_enabled,
            daily_amount_limit = controls.daily_amount_limit,
            daily_count_limit = controls.daily_count_limit,
            "A staff member changed the refund controls of merchant {}",
            merchant.as_str()
        );
        Ok(change)
    }

    async fn refund_control_changes(
        &self,
        merchant: &MembershipId,
        page: Page,
    ) -> Result<Listed<RefundControlChange>, StoreFailed> {
        let found = self
            .store
            .refund_control_changes(merchant, page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |change| change.id))
    }

    async fn merchant_payout_stops(&self) -> Result<Vec<PayoutStop>, StoreFailed> {
        self.store.merchant_stops().await
    }

    async fn merchant_payout_stop_page(
        &self,
        page: Page,
    ) -> Result<Listed<PayoutStop>, StoreFailed> {
        let found = self
            .store
            .merchant_stops_before(page.before, page.one_more())
            .await?;
        Ok(page.cut(found, |stop| stop.id))
    }

    async fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> Result<Stopped, StopRefused> {
        self.authority_after_its_first_control().await?;
        let stopped = match self.store.stop_by_staff(merchant.as_ref(), &reason).await? {
            Legacy::Written(stopped) => stopped.ok_or(StopRefused::AlreadyStopped)?,
            Legacy::BeforeTheFirstControl => return Err(StopRefused::ControlNotRead),
            Legacy::NotTheAuthority(PayoutAuthorityState::Money) => {
                let key = command_key.ok_or(StopRefused::CommandNotNamed)?;
                return match self.wallet.stop(&key, merchant.as_ref(), &reason).await {
                    Asked::Answered(receipt) if receipt.outcome == "OPENED" => {
                        warn!(
                            merchant_id = merchant.as_ref().map(MembershipId::as_str),
                            staff = reason.staff,
                            block_id = receipt.block_id,
                            "{} stopped payouts in money-service, which opened block {} for it",
                            reason.staff,
                            receipt.block_id
                        );
                        Ok(Stopped::ByMoney(receipt))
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
                };
            }
            Legacy::NotTheAuthority(state) => return Err(StopRefused::NotTheAuthority(state)),
        };
        let scope = merchant.as_ref().map_or_else(
            || "every merchant".to_owned(),
            |merchant| format!("merchant {}", merchant.as_str()),
        );
        warn!(
            merchant_id = merchant.as_ref().map(MembershipId::as_str),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "{} stopped the payouts of {}, so settlement pays nothing of it out until a settlement manager lifts the stop",
            reason.staff,
            scope
        );
        Ok(Stopped::Here(stopped))
    }

    async fn payout_control_now(&self) -> Result<ControlNow, StoreFailed> {
        let authority = self.authority_after_its_first_control().await?;
        Ok(match authority.state {
            PayoutAuthorityState::Legacy if authority.awaits_its_first_control() => {
                ControlNow::Money(None)
            }
            PayoutAuthorityState::Legacy => ControlNow::Legacy,
            PayoutAuthorityState::Cutover => ControlNow::Cutover,
            PayoutAuthorityState::Money => {
                ControlNow::Money(self.control_in_force(&authority).await.map(Box::new))
            }
        })
    }

    async fn merchant_mismatches(&self) -> Result<MerchantReconciliation, StoreFailed> {
        self.store.merchant_reconciliation(None).await
    }

    async fn merchant_reconciliation(
        &self,
        merchant: &MembershipId,
    ) -> Result<MerchantReconciliation, StoreFailed> {
        self.store.merchant_reconciliation(Some(merchant)).await
    }

    async fn reconcile_merchant_again(
        &self,
        merchant: &MembershipId,
        reason: Reason,
    ) -> Result<MerchantReconciliation, ReconcileRefused> {
        let before = self.store.merchant_reconciliation(Some(merchant)).await?;
        let after = match self.reconcile_merchants().await? {
            Some(_) => Some(self.store.merchant_reconciliation(Some(merchant)).await?),
            None => None,
        };
        let outcome = after
            .as_ref()
            .map_or(LEDGER_NOT_READ, |after| after.state().as_str());
        self.store
            .note_reconcile_again(merchant, before.state().as_str(), outcome, &reason)
            .await?;
        info!(
            merchant_id = merchant.as_str(),
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            outcome,
            "A staff member reconciled the payments of merchant {} again, with the outcome {}",
            merchant.as_str(),
            outcome
        );
        after.ok_or(ReconcileRefused::LedgerNotRead)
    }

    async fn reconcile_schedule(&self) -> Result<ReconcileSchedule, StoreFailed> {
        self.store.schedule(self.reconcile_every).await
    }

    async fn change_reconcile_schedule(
        &self,
        every: ReconcileEvery,
        reason: Reason,
    ) -> Result<ReconcileSchedule, ScheduleRefused> {
        let changed = self
            .store
            .change_schedule(self.reconcile_every, every, &reason)
            .await?
            .ok_or(ScheduleRefused::Unchanged)?;
        info!(
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            every_seconds = every.seconds(),
            "A staff member changed the schedule of the reconciliation of each merchant to every {} seconds",
            every.seconds()
        );
        Ok(changed)
    }

    async fn reconcile_schedule_changes(&self) -> Result<Vec<ScheduleChange>, StoreFailed> {
        self.store
            .schedule_changes(None, SCHEDULE_CHANGE_LIST_SIZE)
            .await
    }

    async fn reconcile_schedule_changes_page(
        &self,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<ScheduleChange>, StoreFailed> {
        self.store.schedule_changes(before, limit).await
    }

    async fn lift_payout_stop(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command: LiftCommand,
    ) -> Result<Stopped, LiftRefused> {
        self.authority_after_its_first_control().await?;
        let lifted = match self.store.lift(merchant.as_ref(), &reason).await? {
            Legacy::Written(lifted) => lifted.ok_or(LiftRefused::NotStopped)?,
            Legacy::BeforeTheFirstControl => return Err(LiftRefused::ControlNotRead),
            Legacy::NotTheAuthority(PayoutAuthorityState::Money) => {
                let (Some(key), Some(block_id)) = (command.key, command.block_id) else {
                    return Err(LiftRefused::CommandNotNamed);
                };
                let authority = self.store.authority().await?;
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
                    return match self.wallet.receipt(&key).await {
                        Asked::Answered(Some(receipt))
                            if receipt.block_id == block_id && receipt.outcome == "LIFTED" =>
                        {
                            Ok(Stopped::ByMoney(receipt))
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
                return match self
                    .wallet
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
                        Ok(Stopped::ByMoney(receipt))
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
                };
            }
            Legacy::NotTheAuthority(state) => return Err(LiftRefused::NotTheAuthority(state)),
        };
        let lifted_by = reason.staff.as_str();
        info!(
            lifted_by,
            reason_code = reason.code.as_str(),
            merchant_id = merchant.as_ref().map(MembershipId::as_str),
            cause = lifted.cause().as_str(),
            "{} lifted the payout stop of {}, so the next settlement run pays out",
            lifted_by,
            lifted.stopped_at.format(&Rfc3339).unwrap_or_default()
        );
        Ok(Stopped::Here(lifted))
    }

    async fn payout_authority(&self) -> Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed> {
        Ok((
            self.store.authority().await?,
            self.store.open_permits().await?,
        ))
    }

    async fn hand_payout_authority_over(
        &self,
        terms: HandoverTerms,
        reason: Reason,
    ) -> Result<HandedOver, StoreFailed> {
        let now = self.store.authority().await?;
        let cutover = match (now.state, now.cutover, now.activation) {
            (PayoutAuthorityState::Money, _, Some(kept)) => {
                return Ok(HandedOver::Finalized(Box::new(kept)));
            }
            (PayoutAuthorityState::Cutover, Some(cutover), _) => cutover,
            _ => return Ok(HandedOver::NotPaused),
        };
        if cutover.held_by.is_some() {
            return Ok(HandedOver::Held);
        }
        match self.activation_kept_by_money(&cutover).await {
            Ok(Some(kept)) => {
                let receipts = match self.receipts_of(&cutover, &reason, false).await? {
                    Ok(receipts) => receipts,
                    Err(stopped) => return Ok(stopped),
                };
                return self
                    .finalize_handover(&cutover, kept, &receipts, &reason)
                    .await;
            }
            Ok(None) => {}
            Err(stopped) => return Ok(stopped),
        }
        let open = self.drain_permits().await?;
        if !open.is_empty() {
            return Ok(HandedOver::PermitsOpen(open));
        }
        failpoint!(self, HANDOVER_BEFORE_IMPORT);
        let receipts = match self.receipts_of(&cutover, &reason, true).await? {
            Ok(receipts) => receipts,
            Err(stopped) => return Ok(stopped),
        };
        failpoint!(self, HANDOVER_AFTER_IMPORT);
        match self
            .activate_handover(&cutover, &receipts, &terms, &reason)
            .await
        {
            Ok(activation) => {
                self.finalize_handover(&cutover, activation, &receipts, &reason)
                    .await
            }
            Err(stopped) => {
                if let HandedOver::Refused { error, .. } = &stopped {
                    self.store.note_refused(cutover.id, &reason, error).await?;
                }
                Ok(stopped)
            }
        }
    }

    async fn hold_payout_handover(
        &self,
        held: bool,
        reason: Reason,
    ) -> Result<Option<Cutover>, StoreFailed> {
        self.store.hold_the_handover(held, &reason).await
    }

    async fn retire_payout_permit(&self, permit: i64, reason: Reason) -> Result<bool, StoreFailed> {
        let retired = self
            .store
            .close_permit(permit, PermitClosed::RetiredByStaff(&reason))
            .await?;
        if retired {
            warn!(
                permit,
                staff = reason.staff,
                "{} retired the permit {permit} of a payout effect whose executor never reported back",
                reason.staff
            );
        }
        Ok(retired)
    }

    async fn pause_payout_authority(
        &self,
        environment: String,
        evidence: String,
        reason: Reason,
    ) -> Result<Paused, StoreFailed> {
        let paused = self
            .store
            .pause(&Pause {
                cutover_id: uuid::Uuid::now_v7(),
                environment: &environment,
                by: &reason,
                evidence: &evidence,
            })
            .await?;
        if let Paused::Now(Cutover {
            id,
            source,
            source_digest,
            ..
        }) = &paused
        {
            warn!(
                cutover_id = id.to_string(),
                staff = reason.staff,
                stops = source.len(),
                source_digest,
                "{} paused the authority over the stops of the payouts to hand it over to money-service, so no stop is written or lifted here and nothing new is recorded or sent until the handover ends",
                reason.staff
            );
        }
        Ok(paused)
    }
}
