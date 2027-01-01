use std::time::{Duration, Instant};
use time::OffsetDateTime;
use tracing::{error, info, warn};
use uuid::Uuid;

mod adoption;
mod batches;
mod exports;
mod webhooks;

pub use adoption::{
    AdoptedAgain, AdoptionRefused, AdoptionUseCases, Adoptions, IncarnationAdoption,
};
pub use batches::{HeldRun, PayoutBatches};
pub use exports::{ExportUseCases, Exports};
pub use webhooks::{
    AttemptResult, ClaimedDelivery, Encryption, EndpointActed, OutgoingWebhook, ResendActed,
    SendOutcome, StatementRefused, WebhookBacklog, WebhookRefused, WebhookSender, WebhookStore,
    WebhookUseCases,
};

use crate::domain::{
    API_KEY_RANDOM_BYTES, AccountCheck, AccountOnFile, AccountRefusal, Activation,
    AdmissionRequest, ApiKey, ApprovalDecision, Asked, AskedRefund, BankAccount, BatchPayout,
    Bucket, BusinessNumber, ChangedBy, Charge, Checkout, CheckoutSession, ClosedReview,
    ControlReceipt, ControlSeen, CustomerPayment, Debit, DebitVoiding, FeeRate, FirstControl,
    IssuedKey, JournalRead, KeyChange, KeyDigest, KeyHolder, KeyScope, LONGEST_STATISTICS,
    LedgerAnswer, LedgerBooks, Listed, Membership, MembershipId, Merchant, MerchantLedger,
    MerchantPayout, MerchantReconciliation, MerchantStanding, Mismatch, MoneyControl,
    NEGATIVE_BALANCE_OVERDUE_AFTER, NegativeBalance, NewPayment, NewPayoutsHeldBy, NewSession,
    OpenPermit, OpenRefunds, Page, Payment, PaymentBooks, PaymentMethod, PaymentStatus, Payout,
    PayoutAccountId, PayoutAuthorityNow, PayoutPage, PayoutStatus, PayoutsListed, Period, Posted,
    QuoteDiscard, RECONCILIATION_UNREAD, REFUND_SENT_BEFORE_THE_TURN, Reason, ReceivedFilter,
    ReceivedPayment, ReconcileEvery, ReconcileSchedule, Reconciliation, RecordedChange, Refund,
    RefundAsked, RefundAttempt, RefundControlChange, RefundControls, RefundDispatch,
    RefundLedgerAnswer, RefundPolicy, RefundStatus, RefundVoiding, Refusal, RequestId,
    ReturnWalkPlace, ReturnsTold, SESSION_RANDOM_BYTES, Sales, ScheduleChange, SessionId,
    SettlementHold, Statistics, StatisticsUnit, TimeZoneName, UnpaidOfReason, UnpaidPayment,
    UnpaidReason, mismatches,
    payout_batch::{BatchAnswer, BatchAsked, BatchPage, MerchantDue, PayoutBatch},
    webhook::WebhookPolicy,
};

const LEDGER_NOT_READ: &str = "LEDGER_NOT_READ";
const OF_ANOTHER_LEDGER: &str =
    "the incarnation of the ledger is not the one the place in its journal was told with";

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
pub enum RefundRefused {
    NotFound,
    NotWaiting,
    EvidenceRequired,
    ApproverIsRequester,
    InTheLedger,
    NotVoided,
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

pub const REFUND_CLOSE_STARTED: &str = "REFUND_CLOSE_STARTED";

impl StaffRefundAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AskAgain => "REFUND_ASK_AGAIN",
            Self::Close => "REFUND_CLOSE",
        }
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
pub enum SettleAgainRefused {
    NotHeld,
    PayoutsStopped,
    ControlNotRead,
    LedgerNotRead,
    StoreFailed,
}

impl From<StoreFailed> for SettleAgainRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopRefused {
    AlreadyStopped,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiftCommand {
    pub key: Option<String>,
    pub block_id: Option<i64>,
    pub seen: Option<ControlSeen>,
}

impl From<StoreFailed> for StopRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LiftRefused {
    NotStopped,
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
pub enum AdmissionRefused {
    AlreadyAdmitted,
    InvalidMerchant,
    BusinessNumberTaken,
    NoBankAccount,
    AccountRefused(AccountRefusal),
    MembershipNotConfirmed,
    BankAccountNotConfirmed,
    StoreFailed,
}

impl From<StoreFailed> for AdmissionRefused {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for AdmissionRefused {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

impl From<BankNotAnswered> for AdmissionRefused {
    fn from(_: BankNotAnswered) -> Self {
        Self::BankAccountNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admitted {
    Stored,
    AdmittedBefore,
    BusinessNumberTaken,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionRefused {
    KeyNotValid,
    NotFound,
    InvalidMerchant,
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
    ControlUnread,
    LedgerNotReconciled,
    LedgerUnread,
    MerchantLedgersUnread,
    PaidOut,
    AccountsUnanswered,
    PayoutsLeftToALaterRun,
    StoreFailed,
    ReturnsUnread,
    NotAPayoutTime,
    HolidaysNotListed,
    Stopped,
}

impl SettlementRun {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NothingToPay => "NOTHING_TO_PAY",
            Self::PayoutsStopped => "PAYOUTS_STOPPED",
            Self::ControlUnread => "CONTROL_UNREAD",
            Self::LedgerNotReconciled => "LEDGER_NOT_RECONCILED",
            Self::LedgerUnread => "LEDGER_UNREAD",
            Self::MerchantLedgersUnread => "MERCHANT_LEDGERS_UNREAD",
            Self::PaidOut => "PAID_OUT",
            Self::AccountsUnanswered => "ACCOUNTS_UNANSWERED",
            Self::PayoutsLeftToALaterRun => "PAYOUTS_LEFT_TO_A_LATER_RUN",
            Self::StoreFailed => "STORE_FAILED",
            Self::ReturnsUnread => "RETURNS_UNREAD",
            Self::NotAPayoutTime => "NOT_A_PAYOUT_TIME",
            Self::HolidaysNotListed => "HOLIDAYS_NOT_LISTED",
            Self::Stopped => "STOPPED",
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

    fn payable_after(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable_count(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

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
    fn admit(
        &self,
        request: &AdmissionRequest,
        account_registration: i64,
        fee_rate: FeeRate,
    ) -> impl Future<Output = Result<Admitted, StoreFailed>> + Send;

    fn merchant(
        &self,
        id: &MembershipId,
    ) -> impl Future<Output = Result<Option<Merchant>, StoreFailed>> + Send;

    fn save_merchant(
        &self,
        merchant: &Merchant,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Merchant>, StoreFailed>> + Send;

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
    fn return_walk_place(
        &self,
    ) -> impl Future<Output = Result<ReturnWalkPlace, StoreFailed>> + Send;

    fn keep_the_returns_told(
        &self,
        read_at: &ReturnWalkPlace,
        told: &ReturnsTold,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn give_up_the_return_walk_place(
        &self,
        read_at: &ReturnWalkPlace,
        why: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn hold_the_return_walk(
        &self,
        read_at: &ReturnWalkPlace,
        why: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn return_walk_is_held(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn hold_the_quote(
        &self,
        payment_id: i64,
        quote: i64,
        hold: SettlementHold,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn note_settle_again(
        &self,
        payment_id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<Option<Payment>, StoreFailed>> + Send;

    fn unpaid_by_reason(
        &self,
    ) -> impl Future<Output = Result<Vec<UnpaidOfReason>, StoreFailed>> + Send;

    fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<UnpaidPage, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payout>, StoreFailed>> + Send;

    fn batch_payouts(
        &self,
        status: PayoutStatus,
        before: Option<Uuid>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<BatchPayout>, StoreFailed>> + Send;

    fn batch_payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<Uuid>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<BatchPayout>, StoreFailed>> + Send;

    fn payouts_of(
        &self,
        merchant: &MembershipId,
        period: Period,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<MerchantPayout>, StoreFailed>> + Send;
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

    fn refunds_sent_before(&self) -> impl Future<Output = Result<Vec<i64>, StoreFailed>> + Send;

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

    fn open_refunds(&self) -> impl Future<Output = Result<OpenRefunds, StoreFailed>> + Send;

    fn start_refund_close(
        &self,
        id: i64,
        reason: &Reason,
    ) -> impl Future<Output = Result<RefundActed, StoreFailed>> + Send;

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

    fn negative_balances(
        &self,
        overdue_after: Duration,
    ) -> impl Future<Output = Result<Vec<NegativeBalance>, StoreFailed>> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Adopted {
    Now(Activation),
    NotAwaited,
}

pub trait PayoutControl {
    fn control(&self) -> impl Future<Output = Asked<MoneyControl>> + Send;

    fn receipt(
        &self,
        command_key: &str,
    ) -> impl Future<Output = Asked<Option<ControlReceipt>>> + Send;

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
}

pub trait PayoutAuthority {
    fn authority(&self) -> impl Future<Output = Result<PayoutAuthorityNow, StoreFailed>> + Send;

    fn adopt(
        &self,
        control: &FirstControl,
    ) -> impl Future<Output = Result<Adopted, StoreFailed>> + Send;

    fn permits_to_record(
        &self,
        payouts: &[Payment],
    ) -> impl Future<Output = Result<Option<Vec<i64>>, StoreFailed>> + Send;

    fn returned(&self, permit: i64) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn every_payout_stopped_by_money(&self, stopped: bool);

    fn blocks_read(
        &self,
        control: &MoneyControl,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn open_permits(&self) -> impl Future<Output = Result<Vec<OpenPermit>, StoreFailed>> + Send;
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
        by: &KeyDigest,
        lifetime: Duration,
    ) -> impl Future<Output = Result<Option<CheckoutSession>, StoreFailed>> + Send;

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
}

pub trait MoneyLedger {
    fn returns_told(
        &self,
        after: Option<&str>,
        until: Option<&str>,
    ) -> impl Future<Output = JournalRead> + Send;

    fn record_batch_payouts(
        &self,
        merchant: &MembershipId,
        payouts: &[Payment],
    ) -> impl Future<Output = Option<Vec<LedgerAnswer>>> + Send;

    fn batch_readiness(
        &self,
        asked: &BatchAsked<'_>,
        due: &MerchantDue,
    ) -> impl Future<Output = BatchAnswer> + Send;

    fn make_batch(&self, asked: &BatchAsked<'_>) -> impl Future<Output = BatchAnswer> + Send;

    fn batch(
        &self,
        batch_id: Uuid,
        after: Option<i64>,
        limit: u16,
    ) -> impl Future<Output = Option<BatchPage>> + Send;

    fn record_refund(
        &self,
        refund: &Refund,
        dispatch: &RefundDispatch,
    ) -> impl Future<Output = RefundLedgerAnswer> + Send;

    fn void_refund(&self, refund: &Refund) -> impl Future<Output = RefundVoiding> + Send;

    fn reconcile(&self) -> impl Future<Output = Option<Reconciliation>> + Send;

    fn merchant_ledgers(
        &self,
        up_to: i64,
        after: Option<&str>,
    ) -> impl Future<Output = Option<LedgerPage>> + Send;
}

pub trait Bank {
    fn prepare_batch(
        &self,
        batch: &PayoutBatch,
        control: &MoneyControl,
    ) -> impl Future<Output = bool> + Send;

    fn inquire_batch(&self, batch_id: Uuid) -> impl Future<Output = bool> + Send;

    fn registered_account(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<AccountOnFile, BankNotAnswered>> + Send;

    fn payout_account(
        &self,
        merchant: &MembershipId,
    ) -> impl Future<Output = Result<Option<PayoutAccountId>, BankNotAnswered>> + Send;

    fn check_account(
        &self,
        account: &BankAccount,
        holder: &BusinessNumber,
    ) -> impl Future<Output = Result<AccountCheck, BankNotAnswered>> + Send;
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
    pub fn of(
        payments: Vec<UnpaidPayment>,
        reason: Option<UnpaidReason>,
        counted: &[UnpaidOfReason],
    ) -> Self {
        Self {
            payments,
            total: counted
                .iter()
                .filter(|counted| reason.is_none_or(|reason| counted.reason == reason))
                .map(|counted| counted.payments)
                .sum(),
            by_reason: counted
                .iter()
                .filter(|counted| counted.payments > 0)
                .map(|counted| (counted.reason, counted.payments))
                .collect(),
        }
    }
}

pub trait PaymentUseCases:
    WebhookUseCases + ExportUseCases + AdoptionUseCases + Send + Sync + 'static
{
    fn review_after_attempts(&self) -> i32;

    fn request(
        &self,
        requested: NewPayment,
    ) -> impl Future<Output = Result<Payment, PaymentRefused>> + Send;

    fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Payment>, StoreFailed>> + Send;

    fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<Payment>, i64), StoreFailed>> + Send;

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

    fn unpaid_by_reason(
        &self,
    ) -> impl Future<Output = Result<Vec<UnpaidOfReason>, StoreFailed>> + Send;

    fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> impl Future<Output = Result<UnpaidPage, StoreFailed>> + Send;

    fn payouts(
        &self,
        status: PayoutStatus,
        page: PayoutPage,
    ) -> impl Future<Output = Result<PayoutsListed<Payout>, StoreFailed>> + Send;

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
        page: PayoutPage,
    ) -> impl Future<Output = Result<PayoutsListed<MerchantPayout>, StoreFailed>> + Send;

    fn admit(
        &self,
        request: AdmissionRequest,
    ) -> impl Future<Output = Result<MerchantStanding, AdmissionRefused>> + Send;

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
        by: &ApiKey,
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

    fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> impl Future<Output = Result<ControlReceipt, StopRefused>> + Send;

    fn payout_control_now(
        &self,
    ) -> impl Future<Output = Result<Option<MoneyControl>, StoreFailed>> + Send;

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

    fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> impl Future<Output = Result<Payment, SettleAgainRefused>> + Send;

    fn reconcile_schedule(
        &self,
    ) -> impl Future<Output = Result<ReconcileSchedule, StoreFailed>> + Send;

    fn change_reconcile_schedule(
        &self,
        every: ReconcileEvery,
        reason: Reason,
    ) -> impl Future<Output = Result<ReconcileSchedule, ScheduleRefused>> + Send;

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
    ) -> impl Future<Output = Result<ControlReceipt, LiftRefused>> + Send;

    fn payout_authority(
        &self,
    ) -> impl Future<Output = Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutPolicy {
    pub payments_a_page: u16,
    pub payouts_a_request: u16,
    pub account_lookups: Duration,
    pub unanswered_inquiries: Duration,
    pub unanswered_confirmations: Duration,
}

impl Default for PayoutPolicy {
    fn default() -> Self {
        Self {
            payments_a_page: 1_000,
            payouts_a_request: 100,
            account_lookups: Duration::from_secs(30),
            unanswered_inquiries: Duration::from_secs(30),
            unanswered_confirmations: Duration::from_secs(30),
        }
    }
}

struct SendHeld {
    by: NewPayoutsHeldBy,
    for_every_merchant: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LedgerTook {
    ThePayout,
    AnotherQuote,
    Nothing,
    NoAnswer,
}

enum AskedAbout {
    Sent(Refund),
    Withheld(Refund),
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
    + PayoutBatches
    + PayoutAuthority
    + MerchantReconciliations
    + ApiKeys
    + Sessions
    + Refunds
    + WebhookStore
    + Exports
    + Adoptions
{
}

impl<
    T: Payments
        + Merchants
        + Payouts
        + PayoutBatches
        + PayoutAuthority
        + MerchantReconciliations
        + ApiKeys
        + Sessions
        + Refunds
        + WebhookStore
        + Exports
        + Adoptions,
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
    money: W,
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
    W: Wallet + MoneyLedger + PayoutControl + Sync,
    B: Bank + Sync,
    F: FlowSteps + RepeatedRequests + Sync,
    H: WebhookSender + Sync,
    E: Encryption + Sync,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: S,
        members: M,
        money: W,
        bank: B,
        flow: F,
        sender: H,
        encryption: E,
        rules: Rules,
    ) -> Self {
        Self {
            store,
            members,
            money,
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
            let sent = match self.ask_the_ledger_about(refund).await {
                Ok(AskedAbout::Withheld(_)) => continue,
                Ok(AskedAbout::Sent(sent)) => Ok(sent),
                Err(StoreFailed) => Err(StoreFailed),
            };
            match sent {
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
                    "Refund {} of payment {} stays REQUESTED after {} sweeps: the ledger did not conclude it, so the next sweep tries again",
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

    pub async fn refunds_sent_before(&self) -> Result<Vec<i64>, StoreFailed> {
        self.store.refunds_sent_before().await
    }

    pub async fn open_refunds(&self) -> Result<OpenRefunds, StoreFailed> {
        self.store.open_refunds().await
    }

    async fn void_the_refund_to_close(
        &self,
        id: i64,
        reason: &Reason,
    ) -> Result<(), RefundRefused> {
        let refund = acted(self.store.start_refund_close(id, reason).await?)?;
        match self.money.void_refund(&refund).await {
            RefundVoiding::Voided => Ok(()),
            RefundVoiding::Recorded => {
                error!(
                    refund_id = id,
                    payment_id = refund.payment_id,
                    staff = reason.staff,
                    "Refund {} of payment {} is not closed: the ledger recorded it. Asking the ledger again ends it as SUCCEEDED, and one that cannot be asked again goes to a developer",
                    id,
                    refund.payment_id
                );
                Err(RefundRefused::InTheLedger)
            }
            RefundVoiding::Unconfirmed => Err(RefundRefused::NotVoided),
        }
    }

    async fn send_refund(&self, refund: Refund) -> Result<Refund, StoreFailed> {
        match self.ask_the_ledger_about(refund).await? {
            AskedAbout::Sent(refund) | AskedAbout::Withheld(refund) => Ok(refund),
        }
    }

    async fn ask_the_ledger_about(&self, refund: Refund) -> Result<AskedAbout, StoreFailed> {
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
                return Ok(AskedAbout::Sent(*left));
            }
            RefundAttempt::SentBeforeTheTurn(held) => {
                error!(
                    refund_id = held.id,
                    payment_id = held.payment_id,
                    left = REFUND_SENT_BEFORE_THE_TURN,
                    "Refund {} of payment {} is not sent to the ledger: {REFUND_SENT_BEFORE_THE_TURN}, so it stays REQUESTED and a person looks",
                    held.id,
                    held.payment_id
                );
                return Ok(AskedAbout::Withheld(*held));
            }
        };
        let attempt = dispatch.attempt;
        failpoint!(self, REFUND_BEFORE_LEDGER);
        let answer = self.money.record_refund(&refund, &dispatch).await;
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
        Ok(AskedAbout::Sent(concluded))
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

    async fn ledger_reconciles(&self) -> Result<Option<bool>, StoreFailed> {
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

    async fn what_the_ledger_took(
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

    async fn read_the_returns_the_journal_tells(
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

    async fn control_now(&self) -> Result<Option<MoneyControl>, StoreFailed> {
        let authority = self.authority_after_its_first_control().await?;
        Ok(self.control_in_force(&authority).await)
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

    async fn control_or_what_holds_the_send(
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

    async fn resume(&self, payment: &Payment) -> Result<Option<Payment>, StoreFailed> {
        failpoint!(self, PAYMENT_BEFORE_DEBIT);
        let debit = match payment.request.method {
            PaymentMethod::Wallet => self.money.debit(payment).await,
        };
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

    async fn void_the_debit(&self, payment: &Payment) -> DebitVoiding {
        match payment.request.method {
            PaymentMethod::Wallet => self.money.void_debit(payment).await,
        }
    }

    async fn void_debit_not_postable(&self, payment: &Payment) -> Option<PaymentStatus> {
        let voiding = self.void_the_debit(payment).await;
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
        let Some(merchant) = self.store.merchant(&requested.merchant).await? else {
            return Ok(Err(Refusal::InvalidMerchant));
        };
        if !merchant.switched_on() {
            return Ok(Err(Refusal::MerchantSuspended));
        }
        Ok(Ok(merchant))
    }

    async fn admitted(
        &self,
        request: &AdmissionRequest,
    ) -> Result<Option<MerchantStanding>, AdmissionRefused> {
        match self.store.standing(&request.merchant).await? {
            Some(standing) if standing.admission.is_the_one_asked(request) => Ok(Some(standing)),
            Some(_) => Err(AdmissionRefused::AlreadyAdmitted),
            None => Ok(None),
        }
    }

    async fn admit_once(
        &self,
        request: &AdmissionRequest,
    ) -> Result<MerchantStanding, AdmissionRefused> {
        if let Some(standing) = self.admitted(request).await? {
            return Ok(standing);
        }
        let member = self.members.membership(&request.merchant).await?;
        if !member.valid || !member.corp {
            return Err(AdmissionRefused::InvalidMerchant);
        }
        let (account, registration) = match self.bank.registered_account(&request.merchant).await? {
            AccountOnFile::Missing => return Err(AdmissionRefused::NoBankAccount),
            AccountOnFile::Valid(_, None) => {
                return Err(AdmissionRefused::BankAccountNotConfirmed);
            }
            AccountOnFile::Valid(account, Some(registration)) => (account, registration),
        };
        if let AccountCheck::Refused(refusal) = self
            .bank
            .check_account(&account, &request.business_number)
            .await?
        {
            return Err(AdmissionRefused::AccountRefused(refusal));
        }
        match self
            .store
            .admit(request, registration, self.fee_rate)
            .await?
        {
            Admitted::BusinessNumberTaken => return Err(AdmissionRefused::BusinessNumberTaken),
            Admitted::AdmittedBefore => {}
            Admitted::Stored => info!(
                merchant_id = request.merchant.as_str(),
                admitted_by = request.by.name(),
                account_registration = registration,
                "Member {} was admitted as a merchant",
                request.merchant.as_str()
            ),
        }
        self.admitted(request)
            .await?
            .ok_or(AdmissionRefused::StoreFailed)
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
    W: Wallet + MoneyLedger + PayoutControl + Send + Sync + 'static,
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
            && concluded.status.customer_payment() == CustomerPayment::Received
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

    async fn history_page(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.store.paid_by(membership_id, before, limit).await
    }

    async fn payable_page(
        &self,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<(Vec<Payment>, i64), StoreFailed> {
        let found = self.store.payable_after(after, limit).await?;
        Ok((found, self.store.payable_count().await?))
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
        let debit = self.void_the_debit(&payment).await;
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

    async fn unpaid_by_reason(&self) -> Result<Vec<UnpaidOfReason>, StoreFailed> {
        self.store.unpaid_by_reason().await
    }

    async fn unpaid_page(
        &self,
        reason: Option<UnpaidReason>,
        after: Option<(OffsetDateTime, i64)>,
        limit: i64,
    ) -> Result<UnpaidPage, StoreFailed> {
        self.store.unpaid_page(reason, after, limit).await
    }

    async fn payouts(
        &self,
        status: PayoutStatus,
        page: PayoutPage,
    ) -> Result<PayoutsListed<Payout>, StoreFailed> {
        let batches = match page.batches_before() {
            Some(before) => {
                self.store
                    .batch_payouts(status, before, page.one_more())
                    .await?
            }
            None => Vec::new(),
        };
        let room = page.room_after(&batches);
        let of_the_old_sender = if room > 0 {
            self.store
                .payouts(status, page.of_the_old_sender_before(), room)
                .await?
        } else {
            Vec::new()
        };
        Ok(page.cut(batches, of_the_old_sender, |payout| payout.id))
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
        page: PayoutPage,
    ) -> Result<PayoutsListed<MerchantPayout>, StoreFailed> {
        let batches = match page.batches_before() {
            Some(before) => {
                self.store
                    .batch_payouts_of(merchant, period, before, page.one_more())
                    .await?
            }
            None => Vec::new(),
        };
        let room = page.room_after(&batches);
        let of_the_old_sender = if room > 0 {
            self.store
                .payouts_of(merchant, period, page.of_the_old_sender_before(), room)
                .await?
        } else {
            Vec::new()
        };
        Ok(page.cut(batches, of_the_old_sender, |payout| payout.id))
    }

    async fn admit(&self, request: AdmissionRequest) -> Result<MerchantStanding, AdmissionRefused> {
        let answer = self.admit_once(&request).await;
        if let Err(refused) = &answer {
            info!(
                merchant_id = request.merchant.as_str(),
                refusal = ?refused,
                "Member {} was not admitted as a merchant",
                request.merchant.as_str()
            );
        }
        answer
    }

    async fn change_merchant(
        &self,
        merchant: Merchant,
        reason: Reason,
    ) -> Result<MerchantStanding, MerchantRefused> {
        let saved = self
            .store
            .save_merchant(&merchant, &reason)
            .await?
            .ok_or(MerchantRefused::NotFound)?;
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
        if self.store.merchant(merchant).await?.is_none() {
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

    async fn open_session(
        &self,
        by: &ApiKey,
        order: NewSession,
    ) -> Result<Checkout, SessionRefused> {
        let Some(merchant) = self.store.merchant(&order.merchant).await? else {
            return Err(SessionRefused::InvalidMerchant);
        };
        if !merchant.switched_on() {
            return Err(SessionRefused::MerchantSuspended);
        }
        let id = SessionId::from_random(random::<SESSION_RANDOM_BYTES>());
        let session = self
            .store
            .open(&id, &order, &by.digest(), CheckoutSession::LIFETIME)
            .await?
            .ok_or(SessionRefused::KeyNotValid)?;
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

    async fn act_on_refund(
        &self,
        id: i64,
        action: StaffRefundAction,
        reason: Reason,
    ) -> Result<Refund, RefundRefused> {
        if action == StaffRefundAction::Close {
            self.void_the_refund_to_close(id, &reason).await?;
        }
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

    async fn stop_payouts(
        &self,
        merchant: Option<MembershipId>,
        reason: Reason,
        command_key: Option<String>,
    ) -> Result<ControlReceipt, StopRefused> {
        let authority = self.authority_after_its_first_control().await?;
        if authority.adopted().is_none() {
            return Err(StopRefused::ControlNotRead);
        }
        let key = command_key.ok_or(StopRefused::CommandNotNamed)?;
        match self.money.stop(&key, merchant.as_ref(), &reason).await {
            Asked::Answered(receipt) if receipt.outcome == "OPENED" => {
                warn!(
                    merchant_id = merchant.as_ref().map(MembershipId::as_str),
                    staff = reason.staff,
                    block_id = receipt.block_id,
                    "{} stopped payouts in money-service, which opened block {} for it",
                    reason.staff,
                    receipt.block_id
                );
                Ok(receipt)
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
        }
    }

    async fn payout_control_now(&self) -> Result<Option<MoneyControl>, StoreFailed> {
        self.control_now().await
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

    async fn settle_again(
        &self,
        payment_id: i64,
        reason: Reason,
    ) -> Result<Payment, SettleAgainRefused> {
        let control = self
            .control_now()
            .await?
            .ok_or(SettleAgainRefused::ControlNotRead)?;
        let merchant = self
            .store
            .find(payment_id)
            .await?
            .map(|payment| payment.request.merchant);
        if control.stops_every_merchant()
            || merchant.is_some_and(|merchant| control.stops(&merchant))
        {
            return Err(SettleAgainRefused::PayoutsStopped);
        }
        match self.ledger_reconciles().await? {
            Some(true) => {}
            Some(false) => return Err(SettleAgainRefused::PayoutsStopped),
            None => return Err(SettleAgainRefused::LedgerNotRead),
        }
        let payment = self
            .store
            .note_settle_again(payment_id, &reason)
            .await?
            .ok_or(SettleAgainRefused::NotHeld)?;
        info!(
            payment_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "A staff member lets the next payout run take payment {} again after the ledger refused its payout",
            payment_id
        );
        Ok(payment)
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
    ) -> Result<ControlReceipt, LiftRefused> {
        let authority = self.authority_after_its_first_control().await?;
        if authority.adopted().is_none() {
            return Err(LiftRefused::ControlNotRead);
        }
        let (Some(key), Some(block_id)) = (command.key, command.block_id) else {
            return Err(LiftRefused::CommandNotNamed);
        };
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
            return match self.money.receipt(&key).await {
                Asked::Answered(Some(receipt))
                    if receipt.block_id == block_id && receipt.outcome == "LIFTED" =>
                {
                    Ok(receipt)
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
        match self
            .money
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
                Ok(receipt)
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
        }
    }

    async fn payout_authority(&self) -> Result<(PayoutAuthorityNow, Vec<OpenPermit>), StoreFailed> {
        Ok((
            self.store.authority().await?,
            self.store.open_permits().await?,
        ))
    }
}
