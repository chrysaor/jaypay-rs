use jaypay_top_up_review::{
    Approval, ChargeEvidence, Entered, Facts, OnTheLedger, Owner, Pending, RefundObserved,
    RefundSafety, Refusal, decide, refund_safety,
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use time::{Date, OffsetDateTime};
use tokio::sync::watch;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::domain::{
    AccountType, BalanceComparison, BalanceDifference, BalanceDifferenceAction,
    BalanceDifferenceChange, BalanceRow, BankClaim, BankDay, BankSide, ChangeStatus, ChangeType,
    ClaimOf, ClaimStatus, ComparedDay, ControlResult, ControlSeen, DayCompared, DeadlineRunAgain,
    DebitMismatch, Entry, Finding, KeptRun, LateDeadline, LateMessage, LateWork, LedgerRead,
    LegacyNotice, LegacyNotices, LiftOf, MerchantLedgerPage, MerchantLedgers, MessageCancelled,
    MessageNamed, MessageSentAgain, MessageSetAside, NotPosted, NotRefundable,
    ObligationProvenance, ObligationUnproven, OldTopUp, OpenedTopUp, PaidTwice, PayableCover,
    Payee, PaymentRefund, PayoutFact, PayoutGate, PayoutObligation, PayoutRecordedWhen, Posting,
    RETIREMENT_OF_THE_TOP_UPS, Reason, RechargeFailure, Reconciliation, RefundAsked,
    RefundMismatch, RegisteredAccount, Resolution, Review, ReviewAction, ReviewActionKept,
    ReviewActionKind, ReviewEvidence, RunOutcome, RunReason, Scoped, SetAsideMessage, SumsRun,
    TopUp, VerifyWhen, Voiding, Wallet, WalletChange, WalletEvent, WalletEventMismatches,
    debit_of_the_remittance, holds_the_recharge_of,
};
use crate::domain::{
    checkpoint::RevisionRun,
    repair::{CheckpointView, Owed, Owing, RepairRun},
};
use crate::ledger::{Command, Operation, Recorded, Scope, staff_named};

pub const MISMATCHES_SHOWN: i64 = 50;
pub const TOP_UPS_SHOWN: i64 = 50;
pub const LATE_AFTER: Duration = Duration::from_secs(60);
pub const LATE_WORK_SHOWN: i64 = 100;
pub const DEADLINE_SCHEDULED: &str = "SCHEDULED";
pub const MESSAGE_CANCELLED: &str = "CANCELLED";
pub const MESSAGE_SET_ASIDE: &str = "SET_ASIDE";
pub const MESSAGE_WAITING: &str = "WAITING";
pub const NOTICE_OF_A_TOP_UP: &str = "wallet-recharged";

#[derive(Debug, PartialEq, Eq)]
pub struct StoreFailed;

#[derive(Debug, PartialEq, Eq)]
pub enum Unrecorded {
    Store,
    NotPosted(NotPosted),
}

impl From<StoreFailed> for Unrecorded {
    fn from(_: StoreFailed) -> Self {
        Self::Store
    }
}

impl From<NotPosted> for Unrecorded {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

pub(crate) fn posting(entry: &Entry) -> Result<Posting<'_>, NotPosted> {
    #[cfg(feature = "failpoints")]
    if crate::failpoints::not_postable(entry.key()) {
        return Err(NotPosted {
            entry_key: entry.key().to_owned(),
            reason: crate::domain::NotPostable::NotBalanced,
        });
    }
    entry.posting().map_err(|reason| {
        error!(
            entry_key = entry.key(),
            ?reason,
            "An entry that cannot be posted was not recorded"
        );
        NotPosted {
            entry_key: entry.key().to_owned(),
            reason,
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct MembershipNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub struct AccountNotConfirmed;

#[derive(Debug, PartialEq, Eq)]
pub enum ChangeFailed {
    RequestIdReused,
    TopUpsMoved,
    NotRefundable(NotRefundable),
    MoneyHeld,
    MembershipNotConfirmed,
    AccountNotConfirmed,
    StoreFailed,
    NotPosted(NotPosted),
}

impl From<NotPosted> for ChangeFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<StoreFailed> for ChangeFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for ChangeFailed {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

impl From<AccountNotConfirmed> for ChangeFailed {
    fn from(_: AccountNotConfirmed) -> Self {
        Self::AccountNotConfirmed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum VoidFailed {
    RequestIdReused,
    StoreFailed,
}

impl From<StoreFailed> for VoidFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PayoutFailed {
    RecordedOtherwise,
    DebitMismatch(DebitMismatch),
    OffsetOverTheReceivable,
    MoneyHeld,
    PayableShort,
    QuoteStale,
    NotRecorded,
    EvidenceRequired,
    PayoutsBlocked,
    ControlNotRead,
    StoreFailed,
    NotPosted(NotPosted),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutRequest {
    pub payment_id: String,
    pub debit_request_id: String,
    pub merchant_id: String,
    pub amount: i64,
    pub fee: Option<i64>,
    pub offset: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundLineBy {
    Caller,
    Ledger,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RefundFailed {
    RecordedOtherwise,
    DecidedByLedger,
    PayoutRecorded,
    LineUnproven,
    RefundedWhole,
    Voided,
    Mismatch(RefundMismatch),
    NoWalletToReceive,
    MoneyHeld,
    MembershipNotConfirmed,
    StoreFailed,
    NotPosted(NotPosted),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundVoiding {
    Voided,
    Recorded,
}

impl RefundVoiding {
    pub fn name(self) -> &'static str {
        match self {
            Self::Voided => "VOIDED",
            Self::Recorded => RECORDED,
        }
    }
}

impl From<NotPosted> for RefundFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<StoreFailed> for RefundFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<MembershipNotConfirmed> for RefundFailed {
    fn from(_: MembershipNotConfirmed) -> Self {
        Self::MembershipNotConfirmed
    }
}

impl From<NotPosted> for PayoutFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<StoreFailed> for PayoutFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait Members: Send + Sync {
    fn is_valid(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<bool, MembershipNotConfirmed>> + Send;
}

pub trait Accounts: Send + Sync {
    fn registered_account(
        &self,
        membership_id: &str,
    ) -> impl Future<Output = Result<Option<RegisteredAccount>, AccountNotConfirmed>> + Send;
}

pub trait Refunds: Send + Sync {
    fn ask_refund(&self, request_id: &str) -> impl Future<Output = RefundAsked> + Send;

    fn charge_of(&self, request_id: &str) -> impl Future<Output = ChargeEvidence> + Send;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewFailed {
    NotInReview,
    Refused(Refusal),
    StoreFailed,
    NotPosted(NotPosted),
    TopUpsRetired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimFailed {
    NotFound,
    AnsweredOtherwise(ClaimStatus),
    StoreFailed,
    NotPosted(NotPosted),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaidTwiceFailed {
    PayoutNotConfirmed,
    NotTheAmount,
    NotTheMerchant,
    RecordedOtherwise,
    StoreFailed,
    NotPosted(NotPosted),
}

impl From<NotPosted> for PaidTwiceFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<StoreFailed> for PaidTwiceFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<NotPosted> for ClaimFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<StoreFailed> for ClaimFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl From<NotPosted> for ReviewFailed {
    fn from(defect: NotPosted) -> Self {
        Self::NotPosted(defect)
    }
}

impl From<Unrecorded> for ReviewFailed {
    fn from(unrecorded: Unrecorded) -> Self {
        match unrecorded {
            Unrecorded::Store => Self::StoreFailed,
            Unrecorded::NotPosted(defect) => Self::NotPosted(defect),
        }
    }
}

impl From<StoreFailed> for ReviewFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LateWorkFailed {
    DeadlineNotFailed,
    DeadlineNamesNoTopUp,
    MessageNotWaiting,
    MessageBeingSent,
    MessageIsNoCall,
    MessageIsNoNotice,
    MessageNotSetAside,
    TopUpHasNoDeadline,
    TopUpsRetired,
    StoreFailed,
}

impl From<StoreFailed> for LateWorkFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeatable {
    Recharge,
    Increase,
    Decrease,
    IncreaseVoid,
    DecreaseVoid,
    Refund,
    Payout,
    PayoutConfirmation,
    TransferConfirmation,
}

impl Repeatable {
    pub fn name(self) -> &'static str {
        match self {
            Self::Recharge => "RECHARGE",
            Self::Increase => "INCREASE",
            Self::Decrease => "DECREASE",
            Self::IncreaseVoid => "INCREASE_VOID",
            Self::DecreaseVoid => "DECREASE_VOID",
            Self::Refund => "REFUND",
            Self::Payout => "PAYOUT",
            Self::PayoutConfirmation => "PAYOUT_CONFIRMATION",
            Self::TransferConfirmation => "TRANSFER_CONFIRMATION",
        }
    }
}

pub trait RepeatedRequests: Send + Sync {
    fn same_request(&self, request: Repeatable);

    fn other_content(&self, request: Repeatable);
}

pub trait RechargeSteps: Send + Sync {
    fn requested(&self, recharge: &WalletChange);

    fn request_failed(&self, recharge: &WalletChange, failure: RechargeFailure);
}

pub trait Store: Send + Sync {
    type Work: Work;

    fn begin(&self) -> impl Future<Output = Result<Self::Work, StoreFailed>> + Send;

    fn find_change(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<WalletChange>, StoreFailed>> + Send;

    fn payouts_without_an_obligation(
        &self,
        at_most: i64,
    ) -> impl Future<Output = Result<Vec<String>, StoreFailed>> + Send;

    fn admits_top_ups(&self) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn close_top_ups(&self, by: &str) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn command(
        &self,
        scope: Scope,
        business_id: &str,
    ) -> impl Future<Output = Result<Option<Recorded>, StoreFailed>> + Send;

    fn wallets(
        &self,
        membership_ids: &[String],
    ) -> impl Future<Output = Result<Vec<Wallet>, StoreFailed>> + Send;

    fn top_ups(
        &self,
        membership_id: &str,
        before: Option<(OffsetDateTime, String)>,
        shown: i64,
    ) -> impl Future<Output = Result<Vec<TopUp>, StoreFailed>> + Send;

    fn old_top_ups(
        &self,
        asked: &OldTopUpsAsked,
        shown: i64,
    ) -> impl Future<Output = Result<Vec<OldTopUp>, StoreFailed>> + Send;

    fn top_up_drain(&self) -> impl Future<Output = Result<TopUpDrain, StoreFailed>> + Send;

    fn retirement(&self) -> impl Future<Output = Result<RetirementState, StoreFailed>> + Send;

    fn legacy_notices(&self) -> impl Future<Output = Result<LegacyNotices, StoreFailed>> + Send;

    fn request_id_records(
        &self,
        asked: RecordsAsked<'_>,
    ) -> impl Future<Output = Result<Vec<RequestIdRecords>, StoreFailed>> + Send;

    fn top_ups_opened_by(
        &self,
        caller: &str,
        after: Option<&str>,
        only: Option<&str>,
        shown: i64,
    ) -> impl Future<Output = Result<Vec<OpenedTopUp>, StoreFailed>> + Send;

    fn review_evidence(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<ReviewEvidence>, StoreFailed>> + Send;

    fn request_id_taken(
        &self,
        request_id: &str,
        caller: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn reviews(
        &self,
        after: Option<(OffsetDateTime, String)>,
        limit: Option<i64>,
    ) -> impl Future<Output = Result<Vec<Review>, StoreFailed>> + Send;

    fn reviews_count(&self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn late_deadlines(
        &self,
        longer_than: Duration,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<LateDeadline>, i64), StoreFailed>> + Send;

    fn late_messages(
        &self,
        longer_than: Duration,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<LateMessage>, i64), StoreFailed>> + Send;

    fn set_aside_messages(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> impl Future<Output = Result<(Vec<SetAsideMessage>, i64), StoreFailed>> + Send;

    fn wallets_not_matching_events(
        &self,
        after: Option<i64>,
        shown: i64,
    ) -> impl Future<Output = Result<WalletEventMismatches, StoreFailed>> + Send;

    fn merchant_ledgers(
        &self,
        page: &MerchantLedgerPage,
    ) -> impl Future<Output = Result<MerchantLedgers, StoreFailed>> + Send;
}

pub trait Work: Send {
    type Books: Books;

    fn books(&mut self) -> &mut Self::Books;

    fn start_recharge(
        &mut self,
        recharge: &WalletChange,
        account: &RegisteredAccount,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn run_deadline_again(
        &mut self,
        deadline_id: &str,
    ) -> impl Future<Output = Result<DeadlineRunAgain, StoreFailed>> + Send;

    fn cancel_message(
        &mut self,
        message_id: &str,
    ) -> impl Future<Output = Result<MessageCancelled, StoreFailed>> + Send;

    fn set_message_aside(
        &mut self,
        message_id: &str,
    ) -> impl Future<Output = Result<MessageSetAside, StoreFailed>> + Send;

    fn send_message_again(
        &mut self,
        message_id: &str,
    ) -> impl Future<Output = Result<MessageSentAgain, StoreFailed>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), StoreFailed>> + Send;
}

pub trait Books: Send {
    fn claim(
        &mut self,
        change: &WalletChange,
    ) -> impl Future<Output = Result<Option<WalletChange>, StoreFailed>> + Send;

    fn find_for_update(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<WalletChange>, StoreFailed>> + Send;

    fn find(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<WalletChange>, StoreFailed>> + Send;

    fn run_by_the_saga(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn opened_by(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<Option<String>, StoreFailed>> + Send;

    fn note_opened(
        &mut self,
        request_id: &str,
        caller: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn command(
        &mut self,
        scope: Scope,
        business_id: &str,
    ) -> impl Future<Output = Result<Option<Recorded>, StoreFailed>> + Send;

    fn record_command(
        &mut self,
        command: &Command,
        result: &str,
        entry_keys: &[&str],
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn settle(
        &mut self,
        request_id: &str,
        status: ChangeStatus,
    ) -> impl Future<Output = Result<WalletChange, StoreFailed>> + Send;

    fn settle_refund(
        &mut self,
        request_id: &str,
        refunded_request_id: &str,
    ) -> impl Future<Output = Result<WalletChange, StoreFailed>> + Send;

    fn refund_of(
        &mut self,
        refunded_request_id: &str,
    ) -> impl Future<Output = Result<Option<String>, StoreFailed>> + Send;

    fn apply(
        &mut self,
        membership_id: &str,
        event: &WalletEvent,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn open_wallet(
        &mut self,
        membership_id: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn record(
        &mut self,
        posting: Posting<'_>,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn admits_top_ups_until_the_commit(
        &mut self,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn retired_until_the_commit(
        &mut self,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn admission_closed_at_for_good(
        &mut self,
    ) -> impl Future<Output = Result<Option<OffsetDateTime>, StoreFailed>> + Send;

    fn kept_retirement(
        &mut self,
    ) -> impl Future<Output = Result<Option<Retirement>, StoreFailed>> + Send;

    fn top_up_drain(&mut self) -> impl Future<Output = Result<TopUpDrain, StoreFailed>> + Send;

    fn legacy_notices(
        &mut self,
    ) -> impl Future<Output = Result<Vec<LegacyNotice>, StoreFailed>> + Send;

    fn legacy_top_ups(&mut self) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn record_retirement(
        &mut self,
        retirement: &NewRetirement<'_>,
    ) -> impl Future<Output = Result<Retirement, StoreFailed>> + Send;

    fn need_review(
        &mut self,
        request_id: &str,
        attempts: u32,
        error: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn in_review(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn note_review(
        &mut self,
        request_id: &str,
        error: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn audit(
        &mut self,
        action: &ReviewAction,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn audit_refund(
        &mut self,
        action: &ReviewAction,
        observed: RefundObserved,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn refund_observed(
        &mut self,
        request_id: &str,
    ) -> impl Future<Output = Result<Vec<RefundObserved>, StoreFailed>> + Send;

    fn find_entry(
        &mut self,
        key: &str,
    ) -> impl Future<Output = Result<Option<Entry>, StoreFailed>> + Send;

    fn open_bank_claim(
        &mut self,
        claim: &BankClaim,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn bank_claim_for_update(
        &mut self,
        debit_request_id: &str,
    ) -> impl Future<Output = Result<Option<BankClaim>, StoreFailed>> + Send;

    fn answer_bank_claim(
        &mut self,
        debit_request_id: &str,
        status: ClaimStatus,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn recover_bank_claim(
        &mut self,
        debit_request_id: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn approval_carried_out(
        &mut self,
        approval_id: i64,
        outcome: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn refunds_of(
        &mut self,
        debit_request_id: &str,
    ) -> impl Future<Output = Result<Vec<Entry>, StoreFailed>> + Send;

    fn note_refund(
        &mut self,
        refund: &PaymentRefund,
        asked_after_payout: Option<bool>,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn line_of_the_refund_recorded(
        &mut self,
        entry_key: &str,
    ) -> impl Future<Output = Result<Option<bool>, StoreFailed>> + Send;

    fn note_refund_line_unproven(
        &mut self,
        entry_key: &str,
        payment_id: &str,
        reason: ObligationUnproven,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn forget_refund_line_unproven(
        &mut self,
        entry_key: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn refund_lines_by_ledger(
        &mut self,
        asked: RefundLineBy,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn refunds_before_payout_of(
        &mut self,
        debit_request_id: &str,
    ) -> impl Future<Output = Result<Vec<Entry>, StoreFailed>> + Send;

    fn lock_payout_and_check_reservation(
        &mut self,
        entry_key: &str,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn payout_gate_until_the_commit(
        &mut self,
        merchant_id: &str,
    ) -> impl Future<Output = Result<PayoutGate, StoreFailed>> + Send;

    fn receivable_of(
        &mut self,
        merchant_id: &str,
    ) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn obligation_of_payment(
        &mut self,
        payment_id: &str,
    ) -> impl Future<Output = Result<Option<PayoutObligation>, StoreFailed>> + Send;

    fn obligation_of_debit(
        &mut self,
        debit_request_id: &str,
    ) -> impl Future<Output = Result<Option<PayoutObligation>, StoreFailed>> + Send;

    fn note_obligation(
        &mut self,
        obligation: &PayoutObligation,
        provenance: ObligationProvenance,
        fee: Option<i64>,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;

    fn note_obligation_unproven(
        &mut self,
        entry_key: &str,
        reason: ObligationUnproven,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn payable_covers(
        &mut self,
        merchant_id: &str,
        owed: i64,
    ) -> impl Future<Output = Result<PayableCover, StoreFailed>> + Send;

    fn claim_balance_rows(
        &mut self,
        entry: &Entry,
    ) -> impl Future<Output = Result<Vec<BalanceRow>, StoreFailed>> + Send;

    fn lock_wallet(
        &mut self,
        membership_id: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;
}

pub async fn takes_what_a_hold_set_aside(
    books: &mut impl Books,
    entry: &Entry,
) -> Result<bool, StoreFailed> {
    let rows = books.claim_balance_rows(entry).await?;
    entry.held_back_in(&rows).ok_or_else(|| {
        error!(
            entry_key = entry.key(),
            "The balance rows claimed for the entry {} are not the rows it writes",
            entry.key()
        );
        StoreFailed
    })
}

pub struct MoneyService<S, M, A, F> {
    store: S,
    members: M,
    accounts: A,
    steps: F,
}

pub const DRAIN_VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetirementMethod {
    Certified,
    FreshInstall,
}

impl RetirementMethod {
    pub fn name(self) -> &'static str {
        match self {
            Self::Certified => "CERTIFIED",
            Self::FreshInstall => "FRESH_INSTALL",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Certified, Self::FreshInstall]
            .into_iter()
            .find(|method| method.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetirementAsked {
    pub reason: Reason,
    pub notices_expected: i64,
    pub notice_set_digest: String,
    pub notice_evidence_digest: String,
    pub notice_evidence_reference: String,
}

#[derive(Clone, Copy, Debug)]
pub struct NewRetirement<'a> {
    pub retirement_id: Uuid,
    pub method: RetirementMethod,
    pub admission_closed_at: OffsetDateTime,
    pub drain: TopUpDrain,
    pub legacy_top_ups: i64,
    pub asked: &'a RetirementAsked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retirement {
    pub retirement_id: Uuid,
    pub method: RetirementMethod,
    pub drain_version: i32,
    pub admission_closed_at: OffsetDateTime,
    pub certified_at: OffsetDateTime,
    pub certified_by: String,
    pub reason_code: String,
    pub reason_note: String,
    pub reason_reference: Option<String>,
    pub legacy_top_ups: i64,
    pub notices_expected: i64,
    pub notice_set_digest: String,
    pub notice_evidence_digest: String,
    pub notice_evidence_reference: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetirementState {
    pub admission_closed_at: Option<OffsetDateTime>,
    pub record: Option<Retirement>,
    pub drain: TopUpDrain,
}

impl RetirementState {
    pub fn safe_now(&self) -> bool {
        self.record.is_some() && self.drain.drained()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetirementFailed {
    NotClosed,
    NotDrained(TopUpDrain),
    NoticesChanged { count: i64, digest: String },
    StoreFailed,
}

impl From<StoreFailed> for RetirementFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

impl RetirementFailed {
    fn outcome(&self) -> &'static str {
        match self {
            Self::NotClosed => "REFUSED_TOP_UPS_NOT_CLOSED",
            Self::NotDrained(_) => "REFUSED_TOP_UPS_NOT_DRAINED",
            Self::NoticesChanged { .. } => "REFUSED_NOTICES_CHANGED",
            Self::StoreFailed => "FAILED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopUpDrain {
    pub running: i64,
    pub in_review: i64,
    pub unsettled: i64,
    pub held: i64,
    pub refunds: i64,
    pub messages: i64,
    pub deadlines: i64,
    pub approvals: i64,
    pub set_aside: i64,
    pub notices: i64,
    pub unknown: i64,
    pub starts_top_ups: bool,
}

impl TopUpDrain {
    pub fn by_name(self) -> [(&'static str, i64); 12] {
        [
            ("running", self.running),
            ("in_review", self.in_review),
            ("unsettled", self.unsettled),
            ("held", self.held),
            ("refunds", self.refunds),
            ("messages", self.messages),
            ("deadlines", self.deadlines),
            ("approvals", self.approvals),
            ("set_aside", self.set_aside),
            ("notices", self.notices),
            ("unknown", self.unknown),
            ("starts_top_ups", i64::from(self.starts_top_ups)),
        ]
    }

    pub fn left_of_the_old_top_ups(self) -> Vec<(&'static str, i64)> {
        self.by_name()
            .into_iter()
            .filter(|(what, left)| *what != "unknown" && *left != 0)
            .collect()
    }

    pub fn drained(self) -> bool {
        !self.starts_top_ups
            && [
                self.running,
                self.in_review,
                self.unsettled,
                self.held,
                self.refunds,
                self.messages,
                self.deadlines,
                self.approvals,
                self.set_aside,
                self.notices,
                self.unknown,
            ]
            .iter()
            .all(|left| *left == 0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OldTopUpsAsked {
    After(Option<String>),
    Only(String),
    OfMember { member: i64, after: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyTopUps {
    pub top_ups: Vec<RequestIdUsed>,
    pub next: Option<String>,
}

pub const RECORDS_READ_AT_ONCE: i64 = 500;
pub const RECORDS_READ_FOR_A_PAGE: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordsAsked<'a> {
    Of(&'a str),
    After(Option<&'a str>, i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeKept {
    pub membership_id: String,
    pub change_type: String,
    pub amount: i64,
    pub status: String,
    pub refunds_another: bool,
    pub requested_at: SystemTime,
    pub review_needed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandKept {
    pub scope: String,
    pub operation: String,
    pub recorded: Recorded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineKept {
    pub account_type: String,
    pub account_owner: String,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestIdRecords {
    pub request_id: String,
    pub change: Option<ChangeKept>,
    pub opened_by: Option<String>,
    pub commands: Vec<CommandKept>,
    pub saga_running: Option<bool>,
    pub lines: Vec<LineKept>,
    pub suspense: Vec<SuspenseKept>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuspenseKept {
    pub entry_key: String,
    pub amount: i64,
}

impl RequestIdRecords {
    pub fn none(request_id: &str) -> Self {
        Self {
            request_id: request_id.to_owned(),
            change: None,
            opened_by: None,
            commands: Vec::new(),
            saga_running: None,
            lines: Vec::new(),
            suspense: Vec::new(),
        }
    }

    fn held(&self) -> impl Iterator<Item = i64> + '_ {
        self.suspense
            .iter()
            .filter(|line| holds_the_recharge_of(&line.entry_key, &self.request_id))
            .map(|line| line.amount)
    }

    fn known_to_the_journal(&self) -> bool {
        !self.lines.is_empty() || !self.suspense.is_empty()
    }

    fn names_a_top_up_from_the_bank(&self) -> bool {
        let moves = |account: AccountType| {
            self.lines
                .iter()
                .any(|line| line.account_type == account.name())
        };
        (moves(AccountType::Wallet) && moves(AccountType::Bank)) || !self.suspense.is_empty()
    }

    fn shown_as_a_top_up_by_the_journal(&self) -> bool {
        self.lines
            .iter()
            .any(|line| line.account_type == AccountType::Wallet.name())
            || self.held().next().is_some()
    }

    fn of_the_change(&self) -> Option<&CommandKept> {
        self.commands
            .iter()
            .find(|command| command.scope == Scope::Change.name())
    }

    fn operation(&self) -> Option<String> {
        self.of_the_change()
            .or_else(|| self.commands.first())
            .map(|command| command.operation.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyRecord {
    LedgerCommand,
    Saga,
    WalletChangeOnly,
}

impl LegacyRecord {
    pub fn name(self) -> &'static str {
        match self {
            Self::LedgerCommand => "LEDGER_COMMAND",
            Self::Saga => "SAGA",
            Self::WalletChangeOnly => "WALLET_CHANGE_ONLY",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestIdUse {
    None,
    WalletTopUp,
    LegacyTopUp(LegacyRecord),
    OtherChange,
    Unknown,
    Contradictory,
}

impl RequestIdUse {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::WalletTopUp => "WALLET_TOP_UP",
            Self::LegacyTopUp(_) => "LEGACY_TOP_UP",
            Self::OtherChange => "OTHER_CHANGE",
            Self::Unknown => "UNKNOWN",
            Self::Contradictory => "CONTRADICTORY",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordProblem {
    OpenedAndRunByTheSaga,
    NotAnIncrease,
    CommandOfAnotherOperation,
    CommandContentDiffers,
    ResultDiffers,
    JournalDiffers,
    ChangeMissing,
    ChangeTypeUnknown,
    StatusUnknown,
    OperationUnknown,
    ScopeUnknown,
    FingerprintVersionUnknown,
    CommandMissing,
    JournalMissing,
    KindNotProvable,
}

impl RecordProblem {
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenedAndRunByTheSaga => "OPENED_AND_RUN_BY_THE_SAGA",
            Self::NotAnIncrease => "NOT_AN_INCREASE",
            Self::CommandOfAnotherOperation => "COMMAND_OF_ANOTHER_OPERATION",
            Self::CommandContentDiffers => "COMMAND_CONTENT_DIFFERS",
            Self::ResultDiffers => "RESULT_DIFFERS",
            Self::JournalDiffers => "JOURNAL_DIFFERS",
            Self::ChangeMissing => "CHANGE_MISSING",
            Self::ChangeTypeUnknown => "CHANGE_TYPE_UNKNOWN",
            Self::StatusUnknown => "STATUS_UNKNOWN",
            Self::OperationUnknown => "OPERATION_UNKNOWN",
            Self::ScopeUnknown => "SCOPE_UNKNOWN",
            Self::FingerprintVersionUnknown => "FINGERPRINT_VERSION_UNKNOWN",
            Self::CommandMissing => "COMMAND_MISSING",
            Self::JournalMissing => "JOURNAL_MISSING",
            Self::KindNotProvable => "KIND_NOT_PROVABLE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestIdUsed {
    pub records: RequestIdRecords,
    pub used_as: RequestIdUse,
    pub operation: Option<String>,
    pub problems: Vec<RecordProblem>,
}

#[derive(Default)]
struct Problems {
    contradicting: Vec<RecordProblem>,
    unknown: Vec<RecordProblem>,
}

impl Problems {
    fn into_use(self, sound: RequestIdUse) -> (RequestIdUse, Vec<RecordProblem>) {
        let used_as = if !self.contradicting.is_empty() {
            RequestIdUse::Contradictory
        } else if !self.unknown.is_empty() {
            RequestIdUse::Unknown
        } else {
            sound
        };
        let mut problems = self.contradicting;
        problems.extend(self.unknown);
        (used_as, problems)
    }
}

impl RequestIdUsed {
    pub fn of(records: RequestIdRecords) -> Self {
        let (used_as, problems) = classified(&records);
        let operation = match used_as {
            RequestIdUse::WalletTopUp | RequestIdUse::LegacyTopUp(_) => {
                Some(Operation::TopUp.name().to_owned())
            }
            _ => records.operation(),
        };
        Self {
            records,
            used_as,
            operation,
            problems,
        }
    }

    pub fn listed_as_legacy(&self) -> bool {
        matches!(
            self.used_as,
            RequestIdUse::LegacyTopUp(_) | RequestIdUse::Unknown | RequestIdUse::Contradictory
        )
    }

    pub fn in_review(&self) -> bool {
        self.records.change.as_ref().is_some_and(|change| {
            change.review_needed
                && matches!(
                    ChangeStatus::named(&change.status),
                    Some(ChangeStatus::RollbackUnconfirmed | ChangeStatus::ChargeRefusedButMoved)
                )
        })
    }

    pub fn running(&self) -> bool {
        self.records.saga_running == Some(true)
    }
}

fn classified(records: &RequestIdRecords) -> (RequestIdUse, Vec<RecordProblem>) {
    if records
        .commands
        .iter()
        .any(|command| Scope::named(&command.scope).is_none())
    {
        return (RequestIdUse::Unknown, vec![RecordProblem::ScopeUnknown]);
    }
    let of_the_change = records.of_the_change();
    let named_a_top_up =
        of_the_change.is_some_and(|command| command.operation == Operation::TopUp.name());
    let claimed = records.opened_by.is_some() || named_a_top_up || records.saga_running.is_some();
    let Some(change) = &records.change else {
        return if claimed || of_the_change.is_some() || records.names_a_top_up_from_the_bank() {
            (RequestIdUse::Unknown, vec![RecordProblem::ChangeMissing])
        } else if !records.commands.is_empty() || records.known_to_the_journal() {
            (RequestIdUse::OtherChange, Vec::new())
        } else {
            (RequestIdUse::None, Vec::new())
        };
    };
    let change_type = ChangeType::named(&change.change_type);
    let status = ChangeStatus::named(&change.status);
    let mut problems = Problems::default();
    if change_type.is_none() {
        problems.unknown.push(RecordProblem::ChangeTypeUnknown);
    }
    if status.is_none() {
        problems.unknown.push(RecordProblem::StatusUnknown);
    }
    if of_the_change.is_some_and(|command| Operation::named(&command.operation).is_none()) {
        problems.unknown.push(RecordProblem::OperationUnknown);
    }
    if !claimed {
        if !problems.unknown.is_empty() {
            return problems.into_use(RequestIdUse::Unknown);
        }
        if of_the_change.is_some() || !may_be_a_top_up(records, change, change_type, status) {
            return (RequestIdUse::OtherChange, Vec::new());
        }
        if let Some(status) = status {
            let held = records.held().next().is_some();
            journal_checked(records, change, status, held, &mut problems);
        }
        if problems.contradicting.is_empty() && !records.shown_as_a_top_up_by_the_journal() {
            problems.unknown.push(RecordProblem::KindNotProvable);
        }
        return problems.into_use(RequestIdUse::LegacyTopUp(LegacyRecord::WalletChangeOnly));
    }
    if records.opened_by.is_some() && records.saga_running.is_some() {
        problems
            .contradicting
            .push(RecordProblem::OpenedAndRunByTheSaga);
    }
    if change_type == Some(ChangeType::Decrease) || change.refunds_another {
        problems.contradicting.push(RecordProblem::NotAnIncrease);
    }
    match of_the_change {
        Some(_) if !named_a_top_up => problems
            .contradicting
            .push(RecordProblem::CommandOfAnotherOperation),
        Some(command) => {
            let top_up = Command::top_up(&records.request_id, &change.membership_id, change.amount);
            match top_up.is(&command.recorded) {
                None => problems
                    .unknown
                    .push(RecordProblem::FingerprintVersionUnknown),
                Some(false) => problems
                    .contradicting
                    .push(RecordProblem::CommandContentDiffers),
                Some(true) => {}
            }
            if command.recorded.result != change.status {
                problems.contradicting.push(RecordProblem::ResultDiffers);
            }
        }
        None if records.opened_by.is_some() => problems.unknown.push(RecordProblem::CommandMissing),
        None => {}
    }
    if let (Some(ChangeType::Increase), Some(status)) = (change_type, status) {
        journal_checked(records, change, status, true, &mut problems);
    }
    let sound = if records.opened_by.is_some() {
        RequestIdUse::WalletTopUp
    } else if named_a_top_up {
        RequestIdUse::LegacyTopUp(LegacyRecord::LedgerCommand)
    } else {
        RequestIdUse::LegacyTopUp(LegacyRecord::Saga)
    };
    problems.into_use(sound)
}

fn may_be_a_top_up(
    records: &RequestIdRecords,
    change: &ChangeKept,
    change_type: Option<ChangeType>,
    status: Option<ChangeStatus>,
) -> bool {
    change_type == Some(ChangeType::Increase)
        && !change.refunds_another
        && status != Some(ChangeStatus::Voided)
        && debit_of_the_remittance(&records.request_id).is_none()
        && !records
            .lines
            .iter()
            .any(|line| line.account_type == AccountType::DirectTopUpClearing.name())
}

fn journal_checked(
    records: &RequestIdRecords,
    change: &ChangeKept,
    status: ChangeStatus,
    required: bool,
    problems: &mut Problems,
) {
    let (wallet, counter): (Vec<&LineKept>, Vec<&LineKept>) = records
        .lines
        .iter()
        .partition(|line| line.account_type == AccountType::Wallet.name());
    let credited = -wallet
        .iter()
        .map(|line| i128::from(line.amount))
        .sum::<i128>();
    let debited = counter
        .iter()
        .map(|line| i128::from(line.amount))
        .sum::<i128>();
    let as_posted = if wallet.is_empty() {
        counter.is_empty()
    } else {
        status == ChangeStatus::Succeeded
            && wallet
                .iter()
                .all(|line| line.account_owner == change.membership_id)
            && counter
                .iter()
                .all(|line| line.account_type == AccountType::Bank.name())
            && credited == i128::from(change.amount)
            && debited == i128::from(change.amount)
    };
    let held_as_asked = records
        .held()
        .all(|amount| i128::from(amount).abs() == i128::from(change.amount));
    if !as_posted || !held_as_asked {
        problems.contradicting.push(RecordProblem::JournalDiffers);
    } else if wallet.is_empty() && status == ChangeStatus::Succeeded && required {
        problems.unknown.push(RecordProblem::JournalMissing);
    }
}

impl<S: Store, M: Members, A: Accounts, F: RechargeSteps + RepeatedRequests>
    MoneyService<S, M, A, F>
{
    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn new(store: S, members: M, accounts: A, steps: F) -> Self {
        Self {
            store,
            members,
            accounts,
            steps,
        }
    }

    pub async fn starts_top_ups(&self) -> Result<bool, StoreFailed> {
        self.store.admits_top_ups().await
    }

    pub async fn close_top_ups_for_good(&self, by: &str) -> Result<(), StoreFailed> {
        if self.store.close_top_ups(by).await? {
            warn!(
                by,
                "money-service starts no top-up from now on, and nothing opens it again"
            );
        }
        Ok(())
    }

    pub async fn recharge(
        &self,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<WalletChange, ChangeFailed> {
        let pending =
            WalletChange::pending(request_id, membership_id, ChangeType::Increase, amount);
        if let Some(stored) = self.store.find_change(request_id).await? {
            return if stored.same_change_as(&pending)
                && !self.opened_by_the_top_up_steps(request_id).await?
            {
                self.steps.same_request(Repeatable::Recharge);
                Ok(stored)
            } else {
                self.steps.other_content(Repeatable::Recharge);
                Err(ChangeFailed::RequestIdReused)
            };
        }
        let moved = || {
            info!(
                request_id,
                membership_id,
                "A new top-up was refused, because wallet-service starts the top-ups now"
            );
            ChangeFailed::TopUpsMoved
        };
        if !self.store.admits_top_ups().await? {
            return Err(moved());
        }
        let account = self.accounts.registered_account(membership_id).await?;
        let mut work = self.store.begin().await?;
        let admitted = work.books().admits_top_ups_until_the_commit().await?;
        if let Some(earlier) = self
            .earlier(work.books(), &pending, None, Repeatable::Recharge)
            .await?
        {
            return Ok(earlier);
        }
        if !admitted {
            return Err(moved());
        }
        let Some(account) = account else {
            let books = work.books();
            let failed = books.settle(request_id, ChangeStatus::Failed).await?;
            top_up_recorded(books, &failed, &[]).await?;
            work.commit().await?;
            info!(
                request_id,
                membership_id, "The member has no registered bank account, so the recharge fails"
            );
            self.steps
                .request_failed(&failed, RechargeFailure::NoBankAccount);
            return Ok(failed);
        };
        work.books().open_wallet(membership_id).await?;
        work.start_recharge(&pending, &account).await?;
        work.commit().await?;
        self.steps.requested(&pending);
        Ok(pending)
    }

    pub async fn increase(
        &self,
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<WalletChange, ChangeFailed> {
        let command = Command::credit(caller, request_id, membership_id, amount);
        let pending =
            WalletChange::pending(request_id, membership_id, ChangeType::Increase, amount);
        let valid = match self
            .member_checked(&pending, &command, Repeatable::Increase)
            .await?
        {
            Checked::Stored(stored) => return Ok(stored),
            Checked::Valid(valid) => valid,
        };
        let mut work = self.store.begin().await?;
        let books = work.books();
        let credit_of_a_remittance = match debit_of_the_remittance(request_id) {
            Some(debit) => books
                .find_entry(&debit)
                .await?
                .is_some_and(|debit| debit.credits_the_bank(amount)),
            None => false,
        };
        let request_id_of_the_event = request_id.to_owned();
        let (entry, event) = if credit_of_a_remittance {
            (
                Entry::bank_to_wallet(request_id, membership_id, amount),
                WalletEvent::RemittanceReceived {
                    request_id: request_id_of_the_event,
                    amount,
                },
            )
        } else {
            (
                Entry::direct_top_up(request_id, membership_id, amount),
                WalletEvent::ToppedUp {
                    request_id: request_id_of_the_event,
                    amount,
                },
            )
        };
        let changed = self
            .change(books, &pending, &command, &entry, &event, valid)
            .await?;
        work.commit().await?;
        Ok(changed)
    }

    pub async fn decrease(
        &self,
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<WalletChange, ChangeFailed> {
        self.decrease_into(
            Command::debit_to_bank(caller, request_id, membership_id, amount),
            membership_id,
            amount,
            Entry::wallet_to_bank(request_id, membership_id, amount),
            WalletEvent::Withdrawn {
                request_id: request_id.to_owned(),
                amount,
            },
        )
        .await
    }

    pub async fn transfer_to_bank_account(
        &self,
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<WalletChange, ChangeFailed> {
        self.decrease_into(
            Command::transfer_to_bank(caller, request_id, membership_id, amount),
            membership_id,
            amount,
            Entry::wallet_to_bank_transfer(request_id, membership_id, amount),
            WalletEvent::TransferredToBank {
                request_id: request_id.to_owned(),
                amount,
            },
        )
        .await
    }

    pub async fn pay_merchant(
        &self,
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
        payee: &Payee,
    ) -> Result<WalletChange, ChangeFailed> {
        self.decrease_into(
            Command::payment(caller, request_id, membership_id, amount, payee),
            membership_id,
            amount,
            Entry::payment(request_id, membership_id, amount, payee),
            WalletEvent::Paid {
                request_id: request_id.to_owned(),
                merchant_id: payee.merchant_id.clone(),
                amount,
            },
        )
        .await
    }

    async fn decrease_into(
        &self,
        command: Command,
        membership_id: &str,
        amount: i64,
        entry: Entry,
        event: WalletEvent,
    ) -> Result<WalletChange, ChangeFailed> {
        let pending = WalletChange::pending(
            command.business_id(),
            membership_id,
            ChangeType::Decrease,
            amount,
        );
        let valid = match self
            .member_checked(&pending, &command, Repeatable::Decrease)
            .await?
        {
            Checked::Stored(stored) => return Ok(stored),
            Checked::Valid(valid) => valid,
        };
        let mut work = self.store.begin().await?;
        let changed = self
            .change(work.books(), &pending, &command, &entry, &event, valid)
            .await?;
        work.commit().await?;
        Ok(changed)
    }

    async fn member_checked(
        &self,
        pending: &WalletChange,
        command: &Command,
        request: Repeatable,
    ) -> Result<Checked, ChangeFailed> {
        match self.store.find_change(&pending.request_id).await? {
            Some(stored)
                if stored.same_change_as(pending)
                    && !recorded_otherwise(
                        self.store
                            .command(command.operation().scope(), command.business_id())
                            .await?,
                        command,
                    ) =>
            {
                self.steps.same_request(request);
                Ok(Checked::Stored(stored))
            }
            Some(_) => {
                self.steps.other_content(request);
                Err(ChangeFailed::RequestIdReused)
            }
            None => Ok(Checked::Valid(
                self.members.is_valid(&pending.membership_id).await?,
            )),
        }
    }

    async fn change<B: Books>(
        &self,
        books: &mut B,
        pending: &WalletChange,
        command: &Command,
        entry: &Entry,
        event: &WalletEvent,
        valid: bool,
    ) -> Result<WalletChange, ChangeFailed> {
        let request = match pending.change_type {
            ChangeType::Increase => Repeatable::Increase,
            ChangeType::Decrease => Repeatable::Decrease,
        };
        if let Some(earlier) = self.earlier(books, pending, Some(command), request).await? {
            return Ok(earlier);
        }
        let applied = valid && books.apply(&pending.membership_id, event).await?;
        if applied {
            post(books, entry).await??;
        }
        let settled = books
            .settle(&pending.request_id, ChangeStatus::of_applied(applied))
            .await?;
        let entries = if applied { vec![entry.key()] } else { vec![] };
        books
            .record_command(command, settled.status.name(), &entries)
            .await?;
        Ok(settled)
    }

    pub async fn void(
        &self,
        caller: Option<&str>,
        change_type: ChangeType,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<Voiding, VoidFailed> {
        let command = Command::reversal(caller, change_type, request_id, membership_id, amount);
        let request = match change_type {
            ChangeType::Increase => Repeatable::IncreaseVoid,
            ChangeType::Decrease => Repeatable::DecreaseVoid,
        };
        let mut work = self.store.begin().await?;
        let void = WalletChange::voided(request_id, membership_id, change_type, amount);
        let stored = match work.books().claim(&void).await? {
            None => void,
            Some(earlier)
                if !earlier.same_change_as(&void)
                    || recorded_otherwise(
                        work.books()
                            .command(command.operation().scope(), request_id)
                            .await?,
                        &command,
                    ) =>
            {
                self.steps.other_content(request);
                return Err(VoidFailed::RequestIdReused);
            }
            Some(earlier) => {
                self.steps.same_request(request);
                earlier
            }
        };
        let voiding = Voiding::of(stored.status);
        work.books()
            .record_command(&command, voiding.name(), &[])
            .await?;
        work.commit().await?;
        info!(
            request_id,
            outcome = voiding.name(),
            change_type = change_type.code(),
            "A change of a wallet was asked to be void"
        );
        Ok(voiding)
    }

    pub async fn refund(
        &self,
        caller: Option<&str>,
        request_id: &str,
        refunded_request_id: &str,
        ahead_of_bank: bool,
    ) -> Result<WalletChange, ChangeFailed> {
        let command = Command::refund(caller, request_id, refunded_request_id, ahead_of_bank);
        let mut work = self.store.begin().await?;
        let books = work.books();
        let refundable = match books.find_for_update(refunded_request_id).await? {
            Some(decrease) if decrease.change_type == ChangeType::Decrease => {
                if decrease.status != ChangeStatus::Succeeded {
                    Err(NotRefundable::DecreaseNotApplied)
                } else if !books.refunds_of(refunded_request_id).await?.is_empty() {
                    Err(NotRefundable::RefundedInPart)
                } else {
                    match books.refund_of(refunded_request_id).await? {
                        Some(refund) if refund != request_id => {
                            Err(NotRefundable::AlreadyRefunded {
                                refunded_by: refund,
                            })
                        }
                        _ => Ok(decrease),
                    }
                }
            }
            _ => Err(NotRefundable::NoDecrease),
        };
        let refunded = match refundable {
            Ok(refunded) => refunded,
            Err(why) => {
                info!(
                    request_id,
                    refunded_request_id,
                    reason = why.name(),
                    "A refund is refused because it names no decrease that can still be refunded"
                );
                return Err(ChangeFailed::NotRefundable(why));
            }
        };
        let pending = WalletChange::pending(
            request_id,
            &refunded.membership_id,
            ChangeType::Increase,
            refunded.amount,
        );
        if let Some(earlier) = self
            .earlier(books, &pending, Some(&command), Repeatable::Refund)
            .await?
            && earlier.status != ChangeStatus::Failed
        {
            work.commit().await?;
            return Ok(earlier);
        }
        books
            .apply(
                &pending.membership_id,
                &WalletEvent::Refunded {
                    request_id: request_id.to_owned(),
                    refunded_request_id: refunded.request_id.clone(),
                    amount: pending.amount,
                },
            )
            .await?;
        let decrease = books.find_entry(&refunded.request_id).await?;
        let sent = decrease.as_ref().map_or(0, Entry::sent_to_the_bank);
        let entry = match decrease {
            Some(_) if ahead_of_bank && sent == pending.amount => {
                books
                    .open_bank_claim(&BankClaim {
                        debit_request_id: refunded.request_id.clone(),
                        of: ClaimOf::RefundAheadOfBank {
                            refund_request_id: request_id.to_owned(),
                            membership_id: pending.membership_id.clone(),
                        },
                        amount: pending.amount,
                        status: ClaimStatus::Open,
                    })
                    .await?;
                Entry::paid_ahead_of_bank(
                    request_id,
                    &refunded.request_id,
                    &pending.membership_id,
                    pending.amount,
                )
            }
            _ if ahead_of_bank => {
                info!(
                    request_id,
                    refunded_request_id,
                    "A refund ahead of the bank is refused because the decrease waits for no answer of the bank"
                );
                return Err(ChangeFailed::NotRefundable(
                    NotRefundable::NotWaitingForTheBank,
                ));
            }
            Some(decrease) => decrease.reversed_as(request_id),
            None => Entry::bank_to_wallet(request_id, &pending.membership_id, pending.amount),
        };
        if takes_what_a_hold_set_aside(books, &entry).await? {
            info!(
                request_id,
                refunded_request_id,
                "A refund is refused, because it takes what an open hold set aside of what a merchant is owed"
            );
            return Err(ChangeFailed::MoneyHeld);
        }
        post(books, &entry).await??;
        let refund = books
            .settle_refund(request_id, &refunded.request_id)
            .await?;
        books
            .record_command(&command, refund.status.name(), &[entry.key()])
            .await?;
        work.commit().await?;
        Ok(refund)
    }

    pub async fn create_member_money(&self, membership_id: &str) -> Result<(), StoreFailed> {
        let mut work = self.store.begin().await?;
        work.books().open_wallet(membership_id).await?;
        work.commit().await
    }

    pub async fn member_money(
        &self,
        membership_ids: &[String],
    ) -> Result<Vec<Wallet>, StoreFailed> {
        self.store.wallets(membership_ids).await
    }

    pub async fn top_ups(&self, membership_id: &str) -> Result<Vec<TopUp>, StoreFailed> {
        self.store.top_ups(membership_id, None, TOP_UPS_SHOWN).await
    }

    pub async fn old_top_ups(
        &self,
        asked: &OldTopUpsAsked,
        shown: i64,
    ) -> Result<Vec<OldTopUp>, StoreFailed> {
        self.store.old_top_ups(asked, shown).await
    }

    pub async fn top_ups_opened_by(
        &self,
        caller: &str,
        after: Option<&str>,
        only: Option<&str>,
        shown: i64,
    ) -> Result<Vec<OpenedTopUp>, StoreFailed> {
        self.store
            .top_ups_opened_by(caller, after, only, shown)
            .await
    }

    pub async fn top_up_drain(&self) -> Result<TopUpDrain, StoreFailed> {
        self.store.top_up_drain().await
    }

    pub async fn retirement(&self) -> Result<RetirementState, StoreFailed> {
        self.store.retirement().await
    }

    pub async fn legacy_notices(&self) -> Result<LegacyNotices, StoreFailed> {
        self.store.legacy_notices().await
    }

    pub async fn retire_top_ups(
        &self,
        asked: &RetirementAsked,
    ) -> Result<RetirementState, RetirementFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        let closed_at = books.admission_closed_at_for_good().await?;
        if let Some(record) = books.kept_retirement().await? {
            let drain = books.top_up_drain().await?;
            return Ok(RetirementState {
                admission_closed_at: closed_at,
                record: Some(record),
                drain,
            });
        }
        let refused = match closed_at {
            None => Err(RetirementFailed::NotClosed),
            Some(closed_at) => {
                let drain = books.top_up_drain().await?;
                let notices = LegacyNotices::of(books.legacy_notices().await?);
                if !drain.drained() {
                    Err(RetirementFailed::NotDrained(drain))
                } else if !notices.bound_by(asked.notices_expected, &asked.notice_set_digest) {
                    Err(RetirementFailed::NoticesChanged {
                        count: notices.count(),
                        digest: notices.digest,
                    })
                } else {
                    Ok((closed_at, drain))
                }
            }
        };
        let (closed_at, drain) = match refused {
            Ok(kept) => kept,
            Err(failed) => {
                drop(work);
                self.keep_the_refusal(asked, &failed).await?;
                return Err(failed);
            }
        };
        let legacy_top_ups = books.legacy_top_ups().await?;
        let record = books
            .record_retirement(&NewRetirement {
                retirement_id: Uuid::now_v7(),
                method: RetirementMethod::Certified,
                admission_closed_at: closed_at,
                drain,
                legacy_top_ups,
                asked,
            })
            .await?;
        books
            .audit(&ReviewAction {
                request_id: RETIREMENT_OF_THE_TOP_UPS.to_owned(),
                action: ReviewActionKind::RetireTopUps,
                outcome: "RETIRED",
                reason: asked.reason.clone(),
                subject: Some(format!(
                    "retirement {} evidence {} {}",
                    record.retirement_id,
                    asked.notice_evidence_digest,
                    asked.notice_evidence_reference
                )),
            })
            .await?;
        work.commit().await?;
        warn!(
            retirement_id = %record.retirement_id,
            staff = asked.reason.staff,
            legacy_top_ups,
            notices = asked.notices_expected,
            "The old top-ups of money-service were retired, and no action of staff starts their work again"
        );
        Ok(RetirementState {
            admission_closed_at: Some(closed_at),
            record: Some(record),
            drain,
        })
    }

    async fn keep_the_refusal(
        &self,
        asked: &RetirementAsked,
        failed: &RetirementFailed,
    ) -> Result<(), StoreFailed> {
        let mut work = self.store.begin().await?;
        work.books()
            .audit(&ReviewAction {
                request_id: RETIREMENT_OF_THE_TOP_UPS.to_owned(),
                action: ReviewActionKind::RetireTopUps,
                outcome: failed.outcome(),
                reason: asked.reason.clone(),
                subject: None,
            })
            .await?;
        work.commit().await?;
        info!(
            staff = asked.reason.staff,
            outcome = failed.outcome(),
            "The old top-ups of money-service were not retired"
        );
        Ok(())
    }

    pub async fn request_id_used(&self, request_id: &str) -> Result<RequestIdUsed, StoreFailed> {
        let records = self
            .store
            .request_id_records(RecordsAsked::Of(request_id))
            .await?
            .pop()
            .unwrap_or_else(|| RequestIdRecords::none(request_id));
        Ok(RequestIdUsed::of(records))
    }

    pub async fn legacy_top_ups(
        &self,
        after: Option<&str>,
        size: usize,
    ) -> Result<LegacyTopUps, StoreFailed> {
        let mut read_after = after.map(str::to_owned);
        let mut listed = Vec::new();
        let mut read = 0;
        loop {
            let records = self
                .store
                .request_id_records(RecordsAsked::After(
                    read_after.as_deref(),
                    RECORDS_READ_AT_ONCE,
                ))
                .await?;
            let last = records.len() < usize::try_from(RECORDS_READ_AT_ONCE).unwrap_or(0);
            for records in records {
                read += 1;
                read_after = Some(records.request_id.clone());
                let used = RequestIdUsed::of(records);
                if used.listed_as_legacy() {
                    listed.push(used);
                    if listed.len() >= size {
                        return Ok(LegacyTopUps {
                            top_ups: listed,
                            next: read_after,
                        });
                    }
                }
            }
            if last {
                return Ok(LegacyTopUps {
                    top_ups: listed,
                    next: None,
                });
            }
            if read >= RECORDS_READ_FOR_A_PAGE {
                return Ok(LegacyTopUps {
                    top_ups: listed,
                    next: read_after,
                });
            }
        }
    }

    pub async fn request_id_taken(
        &self,
        request_id: &str,
        caller: &str,
    ) -> Result<bool, StoreFailed> {
        self.store.request_id_taken(request_id, caller).await
    }

    pub async fn top_up_page(
        &self,
        membership_id: &str,
        before: Option<(OffsetDateTime, String)>,
        limit: i64,
    ) -> Result<Vec<TopUp>, StoreFailed> {
        self.store.top_ups(membership_id, before, limit).await
    }

    pub async fn record_payout(
        &self,
        caller: Option<&str>,
        asked: &PayoutRequest,
    ) -> Result<PayoutFact, PayoutFailed> {
        let command = Command::payout(
            caller,
            &asked.payment_id,
            &asked.debit_request_id,
            &asked.merchant_id,
            asked.amount,
            asked.offset,
            asked.fee,
        );
        let payout = Entry::payout(
            &asked.payment_id,
            &asked.merchant_id,
            asked.amount,
            asked.offset,
        );
        let obligation = PayoutObligation::asked(
            &asked.payment_id,
            &asked.debit_request_id,
            &asked.merchant_id,
            asked.amount,
            asked.offset,
        );
        let mut work = self.store.begin().await?;
        let books = work.books();
        if let Some(recorded) = books.find_entry(payout.key()).await? {
            let before = self
                .recorded_before(books, asked, &recorded, &payout, &command, obligation)
                .await?;
            if before.wrote {
                work.commit().await?;
            }
            return self.recorded_payout(before);
        }
        let gate = books
            .payout_gate_until_the_commit(&asked.merchant_id)
            .await?;
        if gate == PayoutGate::NotRead {
            warn!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                "The payout of payment {} is refused, because the control row of the payouts was not read",
                asked.payment_id
            );
            return Err(PayoutFailed::ControlNotRead);
        }
        if books
            .find_for_update(&asked.debit_request_id)
            .await?
            .is_none()
        {
            info!(
                payment_id = asked.payment_id,
                debit_request_id = asked.debit_request_id,
                "The payout of payment {} is refused, because the ledger holds no debit under {} to lock",
                asked.payment_id,
                asked.debit_request_id
            );
            return Err(PayoutFailed::DebitMismatch(DebitMismatch::NotInLedger));
        }
        let of_the_debit = books.obligation_of_debit(&asked.debit_request_id).await?;
        if of_the_debit
            .as_ref()
            .is_some_and(|kept| kept.payment_id != asked.payment_id)
        {
            info!(
                payment_id = asked.payment_id,
                debit_request_id = asked.debit_request_id,
                "The payout of payment {} is refused, because the debit {} already backs the payout of another payment",
                asked.payment_id,
                asked.debit_request_id
            );
            return self.recorded_payout(RecordedBefore::otherwise(obligation));
        }
        if let Some(recorded) = books.find_entry(payout.key()).await? {
            let before = self
                .recorded_before(books, asked, &recorded, &payout, &command, obligation)
                .await?;
            if before.wrote {
                work.commit().await?;
            }
            return self.recorded_payout(before);
        }
        if self
            .debit_of_another_recorded_payout(books, &asked.payment_id, &asked.debit_request_id)
            .await?
        {
            info!(
                payment_id = asked.payment_id,
                debit_request_id = asked.debit_request_id,
                "The payout of payment {} is refused, because the debit {} is the one of another payment, whose payout is recorded",
                asked.payment_id,
                asked.debit_request_id
            );
            return self.recorded_payout(RecordedBefore::otherwise(obligation));
        }
        if let PayoutGate::Blocked(by) = gate {
            info!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                blocked_by = by.name(),
                "The payout of payment {} is refused, because the payouts of merchant {} or every payout are blocked",
                asked.payment_id,
                asked.merchant_id
            );
            return Err(PayoutFailed::PayoutsBlocked);
        }
        if let Err(mismatch) = self.backs(books, asked, asked.fee).await? {
            info!(
                payment_id = asked.payment_id,
                debit_request_id = asked.debit_request_id,
                merchant_id = asked.merchant_id,
                ?mismatch,
                "The payout of payment {} is refused, because the ledger does not hold its debit as it was asked",
                asked.payment_id
            );
            return Err(mismatch);
        }
        if asked.offset > 0 && books.receivable_of(&asked.merchant_id).await? < asked.offset {
            info!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                offset = asked.offset,
                "The payout of payment {} is refused, because merchant {} owes less than the offset {}",
                asked.payment_id,
                asked.merchant_id,
                asked.offset
            );
            return Err(PayoutFailed::OffsetOverTheReceivable);
        }
        let cover = books
            .payable_covers(&asked.merchant_id, asked.amount)
            .await?;
        if cover != PayableCover::Covered {
            info!(
                payment_id = asked.payment_id,
                merchant_id = asked.merchant_id,
                owed = asked.amount,
                ?cover,
                "The payout of payment {} is refused, because what merchant {} is owed and no hold set aside does not cover {}",
                asked.payment_id,
                asked.merchant_id,
                asked.amount
            );
            return Err(match cover {
                PayableCover::Held => PayoutFailed::MoneyHeld,
                _ => PayoutFailed::PayableShort,
            });
        }
        if !books.record(posting(&payout)?).await? {
            let Some(recorded) = books.find_entry(payout.key()).await? else {
                return Err(PayoutFailed::StoreFailed);
            };
            let before = self
                .recorded_before(books, asked, &recorded, &payout, &command, obligation)
                .await?;
            if before.wrote {
                work.commit().await?;
            }
            return self.recorded_payout(before);
        }
        if !books
            .note_obligation(&obligation, ObligationProvenance::Live, asked.fee)
            .await?
        {
            return self.recorded_payout(RecordedBefore::otherwise(obligation));
        }
        books
            .record_command(&command, RECORDED, &[payout.key()])
            .await?;
        if recorded_otherwise(
            books
                .command(command.operation().scope(), command.business_id())
                .await?,
            &command,
        ) {
            return self.recorded_payout(RecordedBefore::otherwise(obligation));
        }
        let Some(kept) = books.obligation_of_payment(&asked.payment_id).await? else {
            return Err(PayoutFailed::StoreFailed);
        };
        work.commit().await?;
        Ok(PayoutFact {
            recorded: PayoutRecordedWhen::Now,
            obligation: kept,
            debit_proved: true,
        })
    }

    pub async fn prove_the_payouts_recorded_before(
        &self,
        at_most: i64,
    ) -> Result<ObligationsProved, StoreFailed> {
        let mut round = ObligationsProved::default();
        for entry_key in self.store.payouts_without_an_obligation(at_most).await? {
            let mut work = self.store.begin().await?;
            let books = work.books();
            let looked_at = match self.look_at_the_payout(books, &entry_key).await {
                Ok(proved) => work.commit().await.map(|()| proved),
                Err(failed) => Err(failed),
            };
            match looked_at {
                Ok(Some(true)) => round.proved += 1,
                Ok(Some(false)) => round.unproven += 1,
                Ok(None) => {}
                Err(_) => {
                    warn!(
                        entry_key,
                        "Could not look at the recorded payout {entry_key}, which has no obligation, so the round goes on with the next and comes back to it"
                    );
                    round.not_read += 1;
                }
            }
        }
        Ok(round)
    }

    async fn look_at_the_payout<B: Books>(
        &self,
        books: &mut B,
        entry_key: &str,
    ) -> Result<Option<bool>, StoreFailed> {
        let proof = match Entry::payment_of_the_payout(entry_key) {
            Some(payment_id) => {
                let debit = Entry::debit_of_the_payment(payment_id);
                self.prove_the_obligation(books, entry_key, payment_id, &debit)
                    .await?
            }
            None => {
                books
                    .note_obligation_unproven(entry_key, ObligationUnproven::KeyNotOfAPayment)
                    .await?;
                ObligationProof::Unproven(ObligationUnproven::KeyNotOfAPayment)
            }
        };
        Ok(match proof {
            ObligationProof::Proved(_) => Some(true),
            ObligationProof::Kept(_) => None,
            ObligationProof::Unproven(reason) => {
                warn!(
                    entry_key,
                    reason = reason.name(),
                    "The recorded payout {entry_key} has no obligation and the ledger does not prove one, for {}, so it is kept apart to be looked at",
                    reason.name()
                );
                Some(false)
            }
        })
    }

    async fn prove_the_obligation<B: Books>(
        &self,
        books: &mut B,
        entry_key: &str,
        payment_id: &str,
        debit_request_id: &str,
    ) -> Result<ObligationProof, StoreFailed> {
        let proof = self
            .proof_of_the_obligation(books, entry_key, payment_id, debit_request_id)
            .await?;
        if let ObligationProof::Unproven(reason) = &proof {
            books.note_obligation_unproven(entry_key, *reason).await?;
        }
        Ok(proof)
    }

    async fn proof_of_the_obligation<B: Books>(
        &self,
        books: &mut B,
        entry_key: &str,
        payment_id: &str,
        debit_request_id: &str,
    ) -> Result<ObligationProof, StoreFailed> {
        let unproven = match self
            .obligation_proved_by(books, entry_key, payment_id, debit_request_id)
            .await?
        {
            Ok(None) => None,
            Ok(Some(obligation)) => {
                if books
                    .note_obligation(&obligation, ObligationProvenance::VerifiedLegacy, None)
                    .await?
                {
                    return Ok(ObligationProof::Proved(obligation));
                }
                Some(ObligationUnproven::DebitOfAnotherObligation)
            }
            Err(reason) => Some(reason),
        };
        if let Some(kept) = books.obligation_of_payment(payment_id).await? {
            return Ok(ObligationProof::Kept(kept));
        }
        Ok(ObligationProof::Unproven(
            unproven.unwrap_or(ObligationUnproven::DebitOfAnotherObligation),
        ))
    }

    async fn obligation_proved_by<B: Books>(
        &self,
        books: &mut B,
        entry_key: &str,
        payment_id: &str,
        debit_request_id: &str,
    ) -> Result<Result<Option<PayoutObligation>, ObligationUnproven>, StoreFailed> {
        if books.find_for_update(debit_request_id).await?.is_none() {
            return Ok(Err(ObligationUnproven::NoDebitUnderThePayment));
        }
        if books.obligation_of_payment(payment_id).await?.is_some() {
            return Ok(Ok(None));
        }
        let Some((merchant_id, owed, offset)) = books
            .find_entry(entry_key)
            .await?
            .and_then(|entry| entry.payout_asked(payment_id))
        else {
            return Ok(Err(ObligationUnproven::EntryNotAPayout));
        };
        if books.obligation_of_debit(debit_request_id).await?.is_some()
            || self
                .debit_of_another_recorded_payout(books, payment_id, debit_request_id)
                .await?
        {
            return Ok(Err(ObligationUnproven::DebitOfAnotherObligation));
        }
        let asked = PayoutRequest {
            payment_id: payment_id.to_owned(),
            debit_request_id: debit_request_id.to_owned(),
            merchant_id: merchant_id.clone(),
            amount: owed,
            fee: None,
            offset,
        };
        if self.backs(books, &asked, None).await?.is_err() {
            return Ok(Err(ObligationUnproven::DebitDoesNotBackThePayout));
        }
        let command = Command::payout(
            None,
            payment_id,
            debit_request_id,
            &merchant_id,
            owed,
            offset,
            None,
        );
        if recorded_otherwise(
            books
                .command(command.operation().scope(), command.business_id())
                .await?,
            &command,
        ) {
            return Ok(Err(ObligationUnproven::CommandRecordedOtherwise));
        }
        Ok(Ok(Some(PayoutObligation::asked(
            payment_id,
            debit_request_id,
            &merchant_id,
            owed,
            offset,
        ))))
    }

    async fn debit_of_another_recorded_payout<B: Books>(
        &self,
        books: &mut B,
        payment_id: &str,
        debit_request_id: &str,
    ) -> Result<bool, StoreFailed> {
        match Entry::payment_of_the_debit(debit_request_id) {
            Some(of_the_debit) if of_the_debit != payment_id => Ok(books
                .find_entry(&Entry::payout_key(of_the_debit))
                .await?
                .is_some()),
            _ => Ok(false),
        }
    }

    async fn recorded_before<B: Books>(
        &self,
        books: &mut B,
        asked: &PayoutRequest,
        recorded: &Entry,
        payout: &Entry,
        command: &Command,
        obligation: PayoutObligation,
    ) -> Result<RecordedBefore, StoreFailed> {
        let of_the_command = books
            .command(command.operation().scope(), command.business_id())
            .await?
            .and_then(|kept| command.is(&kept));
        if recorded != payout || of_the_command == Some(false) {
            return Ok(RecordedBefore::otherwise(obligation));
        }
        if let Some(kept) = books.obligation_of_payment(&asked.payment_id).await? {
            return Ok(RecordedBefore::kept(kept, &obligation));
        }
        let debit_named_by_the_ledger = of_the_command == Some(true)
            || asked.debit_request_id == Entry::debit_of_the_payment(&asked.payment_id);
        if !debit_named_by_the_ledger {
            return Ok(RecordedBefore::without_a_proof_of_the_debit(obligation));
        }
        let proof = self
            .prove_the_obligation(
                books,
                payout.key(),
                &asked.payment_id,
                &asked.debit_request_id,
            )
            .await?;
        Ok(match proof {
            ObligationProof::Kept(kept) => RecordedBefore::kept(kept, &obligation),
            ObligationProof::Proved(proved) => {
                info!(
                    payment_id = asked.payment_id,
                    "The recorded payout of payment {} got the obligation it was recorded without",
                    asked.payment_id
                );
                RecordedBefore {
                    as_asked: proved.same_obligation_as(&obligation),
                    obligation: proved,
                    debit_proved: true,
                    wrote: true,
                }
            }
            ObligationProof::Unproven(reason) => {
                warn!(
                    payment_id = asked.payment_id,
                    debit_request_id = asked.debit_request_id,
                    reason = reason.name(),
                    "The recorded payout of payment {} has no obligation and the debit {} does not prove one, for {}, so it is kept apart to be looked at",
                    asked.payment_id,
                    asked.debit_request_id,
                    reason.name()
                );
                RecordedBefore {
                    as_asked: reason != ObligationUnproven::DebitOfAnotherObligation,
                    obligation,
                    debit_proved: false,
                    wrote: true,
                }
            }
        })
    }

    async fn backs<B: Books>(
        &self,
        books: &mut B,
        asked: &PayoutRequest,
        fee: Option<i64>,
    ) -> Result<Result<(), PayoutFailed>, StoreFailed> {
        let Some(debit) = books.find_entry(&asked.debit_request_id).await? else {
            return Ok(Err(PayoutFailed::DebitMismatch(DebitMismatch::NotInLedger)));
        };
        let refunds = books
            .refunds_before_payout_of(&asked.debit_request_id)
            .await?;
        let net = debit.less(&refunds);
        let backed = net.backs_the_payout(&asked.merchant_id, asked.amount, fee);
        let stale = !refunds.is_empty()
            && matches!(
                backed,
                Err(DebitMismatch::OfAnotherAmount | DebitMismatch::NotInLedger)
            )
            && debit
                .backs_the_payout(&asked.merchant_id, debit.owes(&asked.merchant_id), None)
                .is_ok()
            && net.owes(&asked.merchant_id) < asked.amount
            && asked.amount <= debit.owes(&asked.merchant_id);
        Ok(match backed {
            Ok(()) => Ok(()),
            Err(_) if stale => Err(PayoutFailed::QuoteStale),
            Err(mismatch) => Err(PayoutFailed::DebitMismatch(mismatch)),
        })
    }

    pub async fn record_refund(
        &self,
        caller: Option<&str>,
        hinted: &PaymentRefund,
        line: RefundLineBy,
    ) -> Result<bool, RefundFailed> {
        let payer_valid = self.members.is_valid(&hinted.payer_id).await;
        let mut work = self.store.begin().await?;
        let books = work.books();
        let refused = |failed: RefundFailed| {
            info!(
                payment_id = hinted.payment_id,
                refund_id = hinted.refund_id,
                debit_request_id = hinted.debit_request_id,
                ?failed,
                "A refund of payment {} is refused and the ledger is unchanged",
                hinted.payment_id
            );
            Err(failed)
        };
        let outcome: Result<bool, RefundFailed> = async {
        let by_ledger = books.refund_lines_by_ledger(line).await?;
        if by_ledger && line == RefundLineBy::Caller {
            warn!(
                payment_id = hinted.payment_id,
                refund_id = hinted.refund_id,
                caller,
                "A refund of payment {} was asked with the side its caller chose, and the ledger decides the side of a refund here by now, so nothing is recorded and the caller asks on the route of the ledger",
                hinted.payment_id
            );
            return Err(RefundFailed::DecidedByLedger);
        }
        let debit_locked = books
            .find_for_update(&hinted.debit_request_id)
            .await?
            .is_some();
        if let Some(recorded) = books.find_entry(&hinted.key()).await? {
            let kept = books.line_of_the_refund_recorded(&hinted.key()).await?;
            let asked = PaymentRefund {
                after_payout: match line {
                    RefundLineBy::Ledger => kept.unwrap_or(hinted.after_payout),
                    RefundLineBy::Caller => hinted.after_payout,
                },
                ..hinted.clone()
            };
            let command = Command::payment_refund(caller, &asked);
            let otherwise = recorded_otherwise(
                books
                    .command(command.operation().scope(), command.business_id())
                    .await?,
                &command,
            );
            return if recorded == Entry::refund(&asked) && !otherwise {
                Ok(asked.after_payout)
            } else {
                Err(RefundFailed::RecordedOtherwise)
            };
        }
        if books
            .command(Scope::PaymentRefundVoid, &hinted.key())
            .await?
            .is_some()
        {
            return refused(RefundFailed::Voided);
        }
        if line == RefundLineBy::Caller
            && !hinted.after_payout
            && books
                .find_entry(&Entry::payout_key(&hinted.payment_id))
                .await?
                .is_some()
        {
            return refused(RefundFailed::PayoutRecorded);
        }
        if line == RefundLineBy::Ledger && !debit_locked {
            return refused(RefundFailed::Mismatch(RefundMismatch::DebitNotInLedger));
        }
        if books.refund_of(&hinted.debit_request_id).await?.is_some() {
            return refused(RefundFailed::RefundedWhole);
        }
        let Some(debit) = books.find_entry(&hinted.debit_request_id).await? else {
            return refused(RefundFailed::Mismatch(RefundMismatch::DebitNotInLedger));
        };
        let earlier = books.refunds_of(&hinted.debit_request_id).await?;
        if let Err(mismatch) = debit.backs_the_refund(&earlier, hinted) {
            return refused(RefundFailed::Mismatch(mismatch));
        }
        if !payer_valid? {
            return refused(RefundFailed::NoWalletToReceive);
        }
        let after_payout = match line {
            RefundLineBy::Caller => hinted.after_payout,
            RefundLineBy::Ledger => match self.line_of_the_refund(books, hinted).await? {
                Ok(after_payout) => after_payout,
                Err(unproven) => {
                    books
                        .note_refund_line_unproven(&hinted.key(), &hinted.payment_id, unproven)
                        .await?;
                    error!(
                        payment_id = hinted.payment_id,
                        refund_id = hinted.refund_id,
                        debit_request_id = hinted.debit_request_id,
                        reason = unproven.name(),
                        "The refund {} of payment {} is not recorded, because the ledger does not prove whether the payout of that payment under the debit {} is recorded, for {}, so no line is guessed and a person looks",
                        hinted.refund_id,
                        hinted.payment_id,
                        hinted.debit_request_id,
                        unproven.name()
                    );
                    return Err(RefundFailed::LineUnproven);
                }
            },
        };
        if after_payout != hinted.after_payout {
            info!(
                payment_id = hinted.payment_id,
                refund_id = hinted.refund_id,
                after_payout,
                "The refund {} of payment {} was asked as one {} the payout and the ledger holds it as one {} the payout, so it is recorded by what the ledger holds",
                hinted.refund_id,
                hinted.payment_id,
                before_or_after(hinted.after_payout),
                before_or_after(after_payout)
            );
        }
        let asked = &PaymentRefund {
            after_payout,
            ..hinted.clone()
        };
        let command = Command::payment_refund(caller, asked);
        let refund = Entry::refund(asked);
        books.lock_wallet(&asked.payer_id).await?;
        if takes_what_a_hold_set_aside(books, &refund).await? {
            info!(
                payment_id = asked.payment_id,
                refund_id = asked.refund_id,
                merchant_id = asked.merchant_id,
                "A refund of payment {} is refused, because it takes what an open hold set aside of what merchant {} is owed",
                asked.payment_id,
                asked.merchant_id
            );
            return Err(RefundFailed::MoneyHeld);
        }
        let event = WalletEvent::Refunded {
            request_id: refund.key().to_owned(),
            refunded_request_id: asked.debit_request_id.clone(),
            amount: asked.amount,
        };
        if !books.apply(&asked.payer_id, &event).await? || !books.record(posting(&refund)?).await? {
            return Err(RefundFailed::StoreFailed);
        }
        books
            .note_refund(
                asked,
                (line == RefundLineBy::Ledger).then_some(hinted.after_payout),
            )
            .await?;
        books
            .record_command(&command, RECORDED, &[refund.key()])
            .await?;
        Ok(after_payout)
        }
        .await;
        match &outcome {
            Err(RefundFailed::LineUnproven) => {}
            Ok(_)
            | Err(
                RefundFailed::RecordedOtherwise
                | RefundFailed::PayoutRecorded
                | RefundFailed::RefundedWhole
                | RefundFailed::Voided
                | RefundFailed::Mismatch(_)
                | RefundFailed::NoWalletToReceive
                | RefundFailed::MoneyHeld,
            ) => {
                books.forget_refund_line_unproven(&hinted.key()).await?;
            }
            Err(
                RefundFailed::MembershipNotConfirmed
                | RefundFailed::DecidedByLedger
                | RefundFailed::StoreFailed
                | RefundFailed::NotPosted(_),
            ) => return outcome,
        }
        work.commit().await?;
        outcome
    }

    pub async fn void_refund(
        &self,
        caller: Option<&str>,
        payment_id: &str,
        refund_id: &str,
    ) -> Result<RefundVoiding, RefundFailed> {
        let key = Entry::refund_key(payment_id, refund_id);
        let mut work = self.store.begin().await?;
        let books = work.books();
        if books
            .find_for_update(&Entry::debit_of_the_payment(payment_id))
            .await?
            .is_none()
        {
            return Err(RefundFailed::Mismatch(RefundMismatch::DebitNotInLedger));
        }
        let voiding = if books.find_entry(&key).await?.is_some() {
            RefundVoiding::Recorded
        } else {
            books
                .record_command(
                    &Command::payment_refund_void(caller, &key),
                    RefundVoiding::Voided.name(),
                    &[],
                )
                .await?;
            books.forget_refund_line_unproven(&key).await?;
            RefundVoiding::Voided
        };
        work.commit().await?;
        info!(
            payment_id,
            refund_id,
            outcome = voiding.name(),
            "A refund of payment {payment_id} was asked to be void"
        );
        Ok(voiding)
    }

    async fn line_of_the_refund<B: Books>(
        &self,
        books: &mut B,
        asked: &PaymentRefund,
    ) -> Result<Result<bool, ObligationUnproven>, StoreFailed> {
        if Entry::payment_of_the_debit(&asked.debit_request_id)
            .is_some_and(|of_the_debit| of_the_debit != asked.payment_id)
        {
            return Ok(Err(ObligationUnproven::DebitOfAnotherObligation));
        }
        let of_the_asked = |obligation: &PayoutObligation| {
            obligation.debit_request_id == asked.debit_request_id
                && obligation.merchant_id == asked.merchant_id
        };
        if let Some(kept) = books.obligation_of_payment(&asked.payment_id).await? {
            return Ok(if of_the_asked(&kept) {
                Ok(true)
            } else {
                Err(ObligationUnproven::DebitOfAnotherObligation)
            });
        }
        if books
            .obligation_of_debit(&asked.debit_request_id)
            .await?
            .is_some()
        {
            return Ok(Err(ObligationUnproven::DebitOfAnotherObligation));
        }
        let payout_key = Entry::payout_key(&asked.payment_id);
        if books.find_entry(&payout_key).await?.is_none() {
            return Ok(Ok(false));
        }
        if asked.debit_request_id != Entry::debit_of_the_payment(&asked.payment_id) {
            return Ok(Err(ObligationUnproven::NoDebitUnderThePayment));
        }
        Ok(
            match self
                .proof_of_the_obligation(
                    books,
                    &payout_key,
                    &asked.payment_id,
                    &asked.debit_request_id,
                )
                .await?
            {
                ObligationProof::Proved(obligation) | ObligationProof::Kept(obligation)
                    if of_the_asked(&obligation) =>
                {
                    Ok(true)
                }
                ObligationProof::Proved(_) | ObligationProof::Kept(_) => {
                    Err(ObligationUnproven::DebitOfAnotherObligation)
                }
                ObligationProof::Unproven(reason) => Err(reason),
            },
        )
    }

    pub async fn confirm_payout(
        &self,
        caller: Option<&str>,
        payment_id: &str,
    ) -> Result<(), PayoutFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        let entry_key = Entry::payout_key(payment_id);
        if books.lock_payout_and_check_reservation(&entry_key).await? {
            return Err(PayoutFailed::EvidenceRequired);
        }
        let payout = books
            .find_entry(&entry_key)
            .await?
            .ok_or(PayoutFailed::NotRecorded)?;
        if let Some(confirmed) = payout.confirmed_by_the_bank() {
            if !books.record(posting(&confirmed)?).await? {
                self.steps.same_request(Repeatable::PayoutConfirmation);
            }
            books
                .record_command(
                    &Command::payout_confirmation(caller, payment_id),
                    CONFIRMED,
                    &[confirmed.key()],
                )
                .await?;
        }
        work.commit().await?;
        Ok(())
    }

    pub async fn confirm_transfer(
        &self,
        caller: Option<&str>,
        debit_request_id: &str,
    ) -> Result<(), Unrecorded> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        if books
            .bank_claim_for_update(debit_request_id)
            .await?
            .is_some()
        {
            drop(work);
            return match self.answer_bank_claim(caller, debit_request_id, true).await {
                Ok(_) | Err(ClaimFailed::NotFound) => Ok(()),
                Err(ClaimFailed::AnsweredOtherwise(status)) => {
                    warn!(
                        debit_request_id,
                        status = status.name(),
                        "The bank confirmed a transfer whose claim was settled as not paid, so the ledger is left for review"
                    );
                    Ok(())
                }
                Err(ClaimFailed::StoreFailed) => Err(Unrecorded::Store),
                Err(ClaimFailed::NotPosted(defect)) => Err(Unrecorded::NotPosted(defect)),
            };
        }
        if let Some(confirmed) = books
            .find_entry(debit_request_id)
            .await?
            .and_then(|debit| debit.confirmed_by_the_bank())
        {
            if !books.record(posting(&confirmed)?).await? {
                self.steps.same_request(Repeatable::TransferConfirmation);
            }
            books
                .record_command(
                    &Command::transfer_confirmation(caller, debit_request_id),
                    CONFIRMED,
                    &[confirmed.key()],
                )
                .await?;
        }
        Ok(work.commit().await?)
    }

    pub async fn claim_payout_paid_twice(
        &self,
        caller: Option<&str>,
        paid: &PaidTwice,
    ) -> Result<ClaimStatus, PaidTwiceFailed> {
        let command = Command::bank_claim_paid_twice(caller, paid);
        let mut work = self.store.begin().await?;
        let books = work.books();
        if let Some(claim) = books.bank_claim_for_update(&paid.debit_request_id).await? {
            if recorded_otherwise(
                books
                    .command(command.operation().scope(), command.business_id())
                    .await?,
                &command,
            ) {
                return Err(PaidTwiceFailed::RecordedOtherwise);
            }
            work.commit().await?;
            return Ok(claim.status);
        }
        let payout_key = Entry::payout_key(&paid.payment_id);
        let payout = books
            .find_entry(&payout_key)
            .await?
            .ok_or(PaidTwiceFailed::PayoutNotConfirmed)?;
        let confirmed = payout
            .confirmed_by_the_bank()
            .ok_or(PaidTwiceFailed::PayoutNotConfirmed)?;
        if books.find_entry(confirmed.key()).await?.is_none() {
            return Err(PaidTwiceFailed::PayoutNotConfirmed);
        }
        if !payout.pays(&paid.merchant_id) {
            return Err(PaidTwiceFailed::NotTheMerchant);
        }
        if payout.sent_to_the_bank() != paid.amount {
            return Err(PaidTwiceFailed::NotTheAmount);
        }
        let again = Entry::paid_twice(&paid.payment_id, &paid.debit_request_id, paid.amount);
        post(books, &again).await??;
        books
            .record_command(&command, ClaimStatus::Recoverable.name(), &[again.key()])
            .await?;
        books
            .open_bank_claim(&BankClaim {
                debit_request_id: paid.debit_request_id.clone(),
                of: ClaimOf::PayoutPaidTwice {
                    payment_id: paid.payment_id.clone(),
                    merchant_id: paid.merchant_id.clone(),
                },
                amount: paid.amount,
                status: ClaimStatus::Recoverable,
            })
            .await?;
        work.commit().await?;
        warn!(
            payment_id = paid.payment_id,
            merchant_id = paid.merchant_id,
            debit_request_id = paid.debit_request_id,
            amount = paid.amount,
            "The bank paid a payout twice, so the second transfer is a claim on the merchant"
        );
        Ok(ClaimStatus::Recoverable)
    }

    pub async fn recover_bank_claim(
        &self,
        debit_request_id: &str,
        reason: &Reason,
    ) -> Result<ClaimStatus, ClaimFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        let claim = books
            .bank_claim_for_update(debit_request_id)
            .await?
            .ok_or(ClaimFailed::NotFound)?;
        match claim.status {
            ClaimStatus::Recoverable => {}
            ClaimStatus::Recovered => {
                work.commit().await?;
                return Ok(ClaimStatus::Recovered);
            }
            status => return Err(ClaimFailed::AnsweredOtherwise(status)),
        }
        let recovered = Entry::recovered(debit_request_id, claim.amount);
        post(books, &recovered).await??;
        books
            .record_command(
                &Command::bank_claim_recovery(Some(&staff_named(&reason.staff)), debit_request_id),
                ClaimStatus::Recovered.name(),
                &[recovered.key()],
            )
            .await?;
        books.recover_bank_claim(debit_request_id).await?;
        books
            .audit(&ReviewAction {
                request_id: debit_request_id.to_owned(),
                action: ReviewActionKind::RecoverBankClaim,
                outcome: ClaimStatus::Recovered.name(),
                reason: reason.clone(),
                subject: Some(claim.of.name().to_owned()),
            })
            .await?;
        work.commit().await?;
        info!(
            debit_request_id,
            staff = reason.staff,
            amount = claim.amount,
            "A staff member marked a claim as recovered"
        );
        Ok(ClaimStatus::Recovered)
    }

    pub async fn answer_bank_claim(
        &self,
        caller: Option<&str>,
        debit_request_id: &str,
        bank_paid: bool,
    ) -> Result<ClaimStatus, ClaimFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        let claim = books
            .bank_claim_for_update(debit_request_id)
            .await?
            .ok_or(ClaimFailed::NotFound)?;
        let answer = ClaimStatus::answered(bank_paid);
        match claim.status {
            ClaimStatus::Open => {}
            status if status == answer => {
                work.commit().await?;
                return Ok(status);
            }
            status => return Err(ClaimFailed::AnsweredOtherwise(status)),
        }
        let entry = if bank_paid {
            books
                .find_entry(debit_request_id)
                .await?
                .and_then(|debit| debit.confirmed_by_the_bank())
        } else {
            Some(Entry::not_paid_by_the_bank(debit_request_id, claim.amount))
        };
        if let Some(entry) = &entry {
            post(books, entry).await??;
        }
        let entries: Vec<&str> = entry.iter().map(|entry| entry.key()).collect();
        books
            .record_command(
                &Command::bank_claim_answer(caller, debit_request_id, bank_paid),
                answer.name(),
                &entries,
            )
            .await?;
        books.answer_bank_claim(debit_request_id, answer).await?;
        work.commit().await?;
        info!(
            debit_request_id,
            status = answer.name(),
            amount = claim.amount,
            "The bank answered a transfer that was refunded ahead of it"
        );
        Ok(answer)
    }

    pub async fn in_review(&self, request_id: &str) -> Result<Option<WalletChange>, StoreFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        let change = match books.find_for_update(request_id).await? {
            Some(change) if books.in_review(request_id).await? => Some(change),
            _ => None,
        };
        work.commit().await?;
        Ok(change)
    }

    pub async fn review_evidence(
        &self,
        request_id: &str,
    ) -> Result<Option<(ReviewEvidence, RefundSafety)>, StoreFailed> {
        Ok(self
            .store
            .review_evidence(request_id)
            .await?
            .map(|evidence| {
                let safety = refund_safety_of(evidence.change.status, &evidence.actions);
                (evidence, safety)
            }))
    }

    pub async fn reviews(&self) -> Result<Vec<Review>, StoreFailed> {
        self.store.reviews(None, None).await
    }

    pub async fn review_page(
        &self,
        after: Option<(OffsetDateTime, String)>,
        limit: i64,
    ) -> Result<(Vec<Review>, i64), StoreFailed> {
        let found = self.store.reviews(after, Some(limit)).await?;
        Ok((found, self.store.reviews_count().await?))
    }

    pub async fn late_work(&self) -> Result<LateWork, StoreFailed> {
        Ok(LateWork {
            deadlines: self.late_deadlines(None, LATE_WORK_SHOWN).await?.0,
            messages: self.late_messages(None, LATE_WORK_SHOWN).await?.0,
            set_aside: self.set_aside_messages(None, LATE_WORK_SHOWN).await?.0,
        })
    }

    pub async fn late_deadlines(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<LateDeadline>, i64), StoreFailed> {
        self.store.late_deadlines(LATE_AFTER, after, limit).await
    }

    pub async fn late_messages(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<LateMessage>, i64), StoreFailed> {
        self.store.late_messages(LATE_AFTER, after, limit).await
    }

    pub async fn set_aside_messages(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<(Vec<SetAsideMessage>, i64), StoreFailed> {
        self.store.set_aside_messages(after, limit).await
    }

    pub async fn run_deadline_again(
        &self,
        deadline_id: &str,
        reason: &Reason,
    ) -> Result<String, LateWorkFailed> {
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(LateWorkFailed::TopUpsRetired);
        }
        let request_id = match work.run_deadline_again(deadline_id).await? {
            DeadlineRunAgain::Scheduled { request_id } => request_id,
            DeadlineRunAgain::NotFailed => return Err(LateWorkFailed::DeadlineNotFailed),
            DeadlineRunAgain::NamesNoTopUp => return Err(LateWorkFailed::DeadlineNamesNoTopUp),
        };
        work.books()
            .audit(&ReviewAction {
                request_id: request_id.clone(),
                action: ReviewActionKind::RunDeadlineAgain,
                outcome: DEADLINE_SCHEDULED,
                reason: reason.clone(),
                subject: Some(format!("deadline {deadline_id}")),
            })
            .await?;
        work.commit().await?;
        info!(
            request_id,
            deadline_id,
            staff = reason.staff,
            "A failed deadline of a top-up runs again"
        );
        Ok(request_id)
    }

    pub async fn cancel_message(
        &self,
        message_id: &str,
        reason: &Reason,
    ) -> Result<String, LateWorkFailed> {
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(LateWorkFailed::TopUpsRetired);
        }
        let (request_id, kind) = match work.cancel_message(message_id).await? {
            MessageCancelled::Cancelled { request_id, kind } => (request_id, kind),
            MessageCancelled::NotWaiting => return Err(LateWorkFailed::MessageNotWaiting),
            MessageCancelled::BeingSent => return Err(LateWorkFailed::MessageBeingSent),
            MessageCancelled::NoCall => return Err(LateWorkFailed::MessageIsNoCall),
            MessageCancelled::TopUpHasNoDeadline => {
                return Err(LateWorkFailed::TopUpHasNoDeadline);
            }
        };
        work.books()
            .audit(&ReviewAction {
                request_id: request_id.clone(),
                action: ReviewActionKind::CancelMessage,
                outcome: MESSAGE_CANCELLED,
                reason: reason.clone(),
                subject: Some(format!("message {message_id} {kind}")),
            })
            .await?;
        work.commit().await?;
        info!(
            request_id,
            message_id,
            kind,
            staff = reason.staff,
            "A call of a top-up was cancelled"
        );
        Ok(request_id)
    }

    pub async fn set_message_aside(
        &self,
        message_id: &str,
        reason: &Reason,
    ) -> Result<MessageNamed, LateWorkFailed> {
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(LateWorkFailed::TopUpsRetired);
        }
        let named = match work.set_message_aside(message_id).await? {
            MessageSetAside::SetAside(named) => named,
            MessageSetAside::NotWaiting => return Err(LateWorkFailed::MessageNotWaiting),
            MessageSetAside::BeingSent => return Err(LateWorkFailed::MessageBeingSent),
            MessageSetAside::NoNotice => return Err(LateWorkFailed::MessageIsNoNotice),
        };
        work.books()
            .audit(&ReviewAction {
                request_id: named.request_id.clone(),
                action: ReviewActionKind::SetMessageAside,
                outcome: MESSAGE_SET_ASIDE,
                reason: reason.clone(),
                subject: Some(format!("message {} {NOTICE_OF_A_TOP_UP}", named.message_id)),
            })
            .await?;
        work.commit().await?;
        info!(
            request_id = named.request_id,
            message_id = named.message_id,
            staff = reason.staff,
            "The notice of a credited top-up was set aside, and the later ones of its member go on"
        );
        Ok(named)
    }

    pub async fn send_message_again(
        &self,
        message_id: &str,
        reason: &Reason,
    ) -> Result<MessageNamed, LateWorkFailed> {
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(LateWorkFailed::TopUpsRetired);
        }
        let named = match work.send_message_again(message_id).await? {
            MessageSentAgain::Waiting(named) => named,
            MessageSentAgain::NotSetAside => return Err(LateWorkFailed::MessageNotSetAside),
        };
        work.books()
            .audit(&ReviewAction {
                request_id: named.request_id.clone(),
                action: ReviewActionKind::SendMessageAgain,
                outcome: MESSAGE_WAITING,
                reason: reason.clone(),
                subject: Some(format!("message {} {NOTICE_OF_A_TOP_UP}", named.message_id)),
            })
            .await?;
        work.commit().await?;
        info!(
            request_id = named.request_id,
            message_id = named.message_id,
            staff = reason.staff,
            "The notice of a credited top-up that was set aside waits to be sent again"
        );
        Ok(named)
    }

    pub async fn wallets_not_matching_events(&self) -> Result<WalletEventMismatches, StoreFailed> {
        self.store
            .wallets_not_matching_events(None, MISMATCHES_SHOWN)
            .await
    }

    pub async fn wallets_not_matching_events_after(
        &self,
        after: Option<i64>,
        shown: i64,
    ) -> Result<WalletEventMismatches, StoreFailed> {
        self.store.wallets_not_matching_events(after, shown).await
    }

    fn recorded_payout(&self, before: RecordedBefore) -> Result<PayoutFact, PayoutFailed> {
        if before.as_asked {
            self.steps.same_request(Repeatable::Payout);
            Ok(PayoutFact {
                recorded: PayoutRecordedWhen::Before,
                obligation: before.obligation,
                debit_proved: before.debit_proved,
            })
        } else {
            self.steps.other_content(Repeatable::Payout);
            Err(PayoutFailed::RecordedOtherwise)
        }
    }

    async fn earlier<B: Books>(
        &self,
        books: &mut B,
        pending: &WalletChange,
        command: Option<&Command>,
        request: Repeatable,
    ) -> Result<Option<WalletChange>, ChangeFailed> {
        let earlier = books.claim(pending).await?;
        let recorded_otherwise = match (&earlier, command) {
            (Some(found), Some(command)) if found.same_change_as(pending) => recorded_otherwise(
                books
                    .command(command.operation().scope(), command.business_id())
                    .await?,
                command,
            ),
            _ => false,
        };
        let opened_by_the_top_up_steps = match &earlier {
            Some(_) => books.opened_by(&pending.request_id).await?.is_some(),
            None => false,
        };
        match &earlier {
            Some(found)
                if !found.same_change_as(pending)
                    || recorded_otherwise
                    || opened_by_the_top_up_steps =>
            {
                self.steps.other_content(request);
                return Err(ChangeFailed::RequestIdReused);
            }
            Some(_) => self.steps.same_request(request),
            None => {}
        }
        Ok(earlier)
    }

    pub async fn merchant_ledgers(
        &self,
        page: &MerchantLedgerPage,
    ) -> Result<MerchantLedgers, StoreFailed> {
        self.store.merchant_ledgers(page).await
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObligationsProved {
    pub proved: u64,
    pub unproven: u64,
    pub not_read: u64,
}

struct RecordedBefore {
    as_asked: bool,
    obligation: PayoutObligation,
    debit_proved: bool,
    wrote: bool,
}

impl RecordedBefore {
    fn otherwise(obligation: PayoutObligation) -> Self {
        Self {
            as_asked: false,
            obligation,
            debit_proved: false,
            wrote: false,
        }
    }

    fn kept(kept: PayoutObligation, asked: &PayoutObligation) -> Self {
        Self {
            as_asked: kept.same_obligation_as(asked),
            obligation: kept,
            debit_proved: true,
            wrote: false,
        }
    }

    fn without_a_proof_of_the_debit(obligation: PayoutObligation) -> Self {
        Self {
            as_asked: true,
            obligation,
            debit_proved: false,
            wrote: false,
        }
    }
}

enum ObligationProof {
    Proved(PayoutObligation),
    Kept(PayoutObligation),
    Unproven(ObligationUnproven),
}

const RECORDED: &str = "RECORDED";
const CONFIRMED: &str = "CONFIRMED";

fn recorded_otherwise(recorded: Option<Recorded>, command: &Command) -> bool {
    recorded.is_some_and(|recorded| command.is(&recorded) == Some(false))
}

async fn top_up_recorded<B: Books>(
    books: &mut B,
    change: &WalletChange,
    entry_keys: &[&str],
) -> Result<(), StoreFailed> {
    books
        .record_command(
            &Command::top_up(&change.request_id, &change.membership_id, change.amount),
            change.status.name(),
            entry_keys,
        )
        .await
}

enum Checked {
    Stored(WalletChange),
    Valid(bool),
}

async fn reviewed<B: Books>(books: &mut B, request_id: &str) -> Result<WalletChange, ReviewFailed> {
    match books.find_for_update(request_id).await? {
        Some(change) if books.in_review(request_id).await? => Ok(change),
        _ => Err(ReviewFailed::NotInReview),
    }
}

pub fn refund_safety_of(status: ChangeStatus, actions: &[ReviewActionKept]) -> RefundSafety {
    let entered = match status {
        ChangeStatus::ChargeRefusedButMoved => Entered::ChargeRefusedButMoved,
        _ => Entered::RefundUnconfirmed,
    };
    refund_safety(
        entered,
        actions
            .iter()
            .filter(|kept| kept.action == "ASK_AGAIN")
            .map(|kept| match &kept.observed {
                Some(observed) => RefundObserved::kept(observed),
                None => RefundObserved::kept_by_money_service_without_evidence(&kept.outcome),
            }),
    )
}

async fn refund_safety_in<B: Books>(
    books: &mut B,
    change: &WalletChange,
) -> Result<RefundSafety, StoreFailed> {
    let entered = match change.status {
        ChangeStatus::ChargeRefusedButMoved => Entered::ChargeRefusedButMoved,
        _ => Entered::RefundUnconfirmed,
    };
    Ok(refund_safety(
        entered,
        books.refund_observed(&change.request_id).await?,
    ))
}

async fn facts_of<B: Books>(
    books: &mut B,
    change: &WalletChange,
    charge: ChargeEvidence,
    approval: Option<i64>,
) -> Result<Facts, StoreFailed> {
    Ok(Facts {
        amount: change.amount,
        owner: match books.opened_by(&change.request_id).await? {
            None => Owner::Here,
            Some(_) => Owner::Elsewhere,
        },
        review: jaypay_top_up_review::Review::Open,
        pending: Pending::Nothing,
        approval: match approval {
            Some(_) => Approval::Given,
            None => Approval::NotNeeded,
        },
        refund: refund_safety_in(books, change).await?,
        charge,
        ledger: match Held::of(change.status) {
            Some(_) => OnTheLedger::Held {
                amount: change.amount,
            },
            None => OnTheLedger::Unknown,
        },
    })
}

async fn settle_review<W: Work>(
    work: &mut W,
    change: &WalletChange,
    resolution: Resolution,
) -> Result<(), ReviewFailed> {
    let held = Held::of(change.status).ok_or(ReviewFailed::NotInReview)?;
    let step = match resolution {
        Resolution::Refunded => TopUpStep::Release(held),
        Resolution::Charged => TopUpStep::CreditHeld(held),
    };
    let command = TopUpCommand::new(
        step,
        &change.request_id,
        &change.membership_id,
        change.amount,
    );
    match carry_top_up(work.books(), &command).await? {
        TopUpAnswer::Now(_) => Ok(()),
        other => {
            error!(
                request_id = change.request_id,
                ?other,
                "A recharge in review was not settled as resolved"
            );
            Err(ReviewFailed::NotInReview)
        }
    }
}

impl<S: Store, M: Members, A: Accounts + Refunds, F: RechargeSteps + RepeatedRequests>
    MoneyService<S, M, A, F>
{
    pub async fn resolve_review(
        &self,
        request_id: &str,
        resolution: Resolution,
        reason: &Reason,
        approval: Option<i64>,
    ) -> Result<(), ReviewFailed> {
        let charge = match resolution {
            Resolution::Charged => self.accounts.charge_of(request_id).await,
            Resolution::Refunded => ChargeEvidence::Unknown,
        };
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(ReviewFailed::TopUpsRetired);
        }
        let change = reviewed(work.books(), request_id).await?;
        let facts = facts_of(work.books(), &change, charge, approval).await?;
        if let Err(refusal) = decide(resolution.asked(), &facts) {
            warn!(
                request_id,
                resolution = resolution.name(),
                refusal = refusal.name(),
                refund = facts.refund.name(),
                "A review was not resolved, because what is known about the bank does not allow it"
            );
            return Err(ReviewFailed::Refused(refusal));
        }
        settle_review(&mut work, &change, resolution).await?;
        if let Some(approval_id) = approval {
            work.books()
                .approval_carried_out(approval_id, resolution.name())
                .await?;
        }
        work.books()
            .audit(&ReviewAction {
                request_id: request_id.to_owned(),
                action: ReviewActionKind::Resolve,
                outcome: resolution.name(),
                reason: reason.clone(),
                subject: None,
            })
            .await?;
        work.commit().await?;
        Ok(())
    }

    pub async fn may_resolve(
        &self,
        request_id: &str,
        resolution: Resolution,
    ) -> Result<WalletChange, ReviewFailed> {
        let charge = match resolution {
            Resolution::Charged => self.accounts.charge_of(request_id).await,
            Resolution::Refunded => ChargeEvidence::Unknown,
        };
        let mut work = self.store.begin().await?;
        if work.books().retired_until_the_commit().await? {
            return Err(ReviewFailed::TopUpsRetired);
        }
        let change = reviewed(work.books(), request_id).await?;
        let facts = facts_of(work.books(), &change, charge, None).await?;
        decide(resolution.asked(), &facts).map_err(ReviewFailed::Refused)?;
        Ok(change)
    }

    pub async fn ask_again(
        &self,
        request_id: &str,
        reason: &Reason,
    ) -> Result<RefundAsked, ReviewFailed> {
        let asking = |outcome: &'static str| ReviewAction {
            request_id: request_id.to_owned(),
            action: ReviewActionKind::AskAgain,
            outcome,
            reason: reason.clone(),
            subject: None,
        };
        {
            let mut work = self.store.begin().await?;
            if work.books().retired_until_the_commit().await? {
                return Err(ReviewFailed::TopUpsRetired);
            }
            let change = reviewed(work.books(), request_id).await?;
            if work.books().opened_by(request_id).await?.is_some() {
                return Err(ReviewFailed::Refused(Refusal::NotOwnedHere));
            }
            if refund_safety_in(work.books(), &change).await? == RefundSafety::Conflict {
                return Err(ReviewFailed::Refused(Refusal::EvidenceConflicts));
            }
            work.books()
                .audit_refund(
                    &asking(RefundObserved::Requested.name()),
                    RefundObserved::Requested,
                )
                .await?;
            work.commit().await?;
        }
        let asked = self.accounts.ask_refund(request_id).await;
        let mut work = self.store.begin().await?;
        let retired = work.books().retired_until_the_commit().await?;
        let change = work.books().find_for_update(request_id).await?;
        work.books()
            .audit_refund(&asking(asked.name()), asked.observed())
            .await?;
        match change {
            Some(_) if retired => warn!(
                request_id,
                outcome = asked.name(),
                "The bank answered about the refund of a top-up after the old top-ups were retired, so the answer was kept and nothing else changed"
            ),
            Some(change) if work.books().in_review(request_id).await? => {
                match refund_safety_in(work.books(), &change).await? {
                    RefundSafety::RollbackCompleted => {
                        settle_review(&mut work, &change, Resolution::Refunded).await?;
                    }
                    RefundSafety::Conflict => {
                        error!(
                            request_id,
                            "The bank said that the refund of a top-up in review finished and that it was refused, so nobody resolves it until a person has looked"
                        );
                        work.books()
                            .note_review(request_id, crate::domain::REFUND_EVIDENCE_CONFLICTS)
                            .await?;
                    }
                    _ => work.books().note_review(request_id, asked.error()).await?,
                }
            }
            _ => warn!(
                request_id,
                outcome = asked.name(),
                "The bank answered about the refund of a top-up that is no longer in review, so the answer was kept and nothing else changed"
            ),
        }
        work.commit().await?;
        Ok(asked)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    RefusedCharge,
    RefundUnconfirmed,
}

impl Held {
    fn status(self) -> ChangeStatus {
        match self {
            Self::RefusedCharge => ChangeStatus::ChargeRefusedButMoved,
            Self::RefundUnconfirmed => ChangeStatus::RollbackUnconfirmed,
        }
    }

    pub fn of(status: ChangeStatus) -> Option<Self> {
        match status {
            ChangeStatus::ChargeRefusedButMoved => Some(Self::RefusedCharge),
            ChangeStatus::RollbackUnconfirmed => Some(Self::RefundUnconfirmed),
            _ => None,
        }
    }
}

impl<S: Store, M: Members, A: Accounts, F: RechargeSteps + RepeatedRequests>
    MoneyService<S, M, A, F>
{
    pub async fn carry_top_up_asked(
        &self,
        caller: &str,
        command: &TopUpCommand,
    ) -> Result<WalletStep, Unrecorded> {
        let request_id = command.request_id.as_str();
        let mut work = self.store.begin().await?;
        let books = work.books();
        if books.find_for_update(request_id).await?.is_some() {
            if books.opened_by(request_id).await?.as_deref() != Some(caller) {
                return Ok(WalletStep::OpenedElsewhere);
            }
        } else if !command.step.may_open_the_top_up() {
            return Ok(WalletStep::Answered(TopUpAnswer::Unknown));
        } else if books.claim(&command.pending()).await?.is_none() {
            books.note_opened(request_id, caller).await?;
        } else if books.opened_by(request_id).await?.as_deref() != Some(caller) {
            return Ok(WalletStep::OpenedElsewhere);
        }
        let answer = carry_top_up(books, command).await?;
        if books.run_by_the_saga(request_id).await? {
            return Ok(WalletStep::OpenedElsewhere);
        }
        work.commit().await?;
        Ok(WalletStep::Answered(answer))
    }

    async fn opened_by_the_top_up_steps(&self, request_id: &str) -> Result<bool, StoreFailed> {
        let mut work = self.store.begin().await?;
        Ok(work.books().opened_by(request_id).await?.is_some())
    }

    pub async fn top_up(
        &self,
        caller: &str,
        request_id: &str,
    ) -> Result<Option<WalletChange>, StoreFailed> {
        let mut work = self.store.begin().await?;
        let books = work.books();
        if books.opened_by(request_id).await?.as_deref() != Some(caller) {
            return Ok(None);
        }
        books.find(request_id).await
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletStep {
    Answered(TopUpAnswer),
    OpenedElsewhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopUpStep {
    Credit,
    Void,
    Hold(Held),
    CreditHeld(Held),
    Release(Held),
}

impl TopUpStep {
    fn may_open_the_top_up(self) -> bool {
        matches!(
            self,
            Self::Credit | Self::Void | Self::Hold(Held::RefusedCharge)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUpCommand {
    pub step: TopUpStep,
    pub request_id: String,
    pub membership_id: String,
    pub amount: i64,
}

impl TopUpCommand {
    pub fn new(step: TopUpStep, request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self {
            step,
            request_id: request_id.to_owned(),
            membership_id: membership_id.to_owned(),
            amount,
        }
    }

    fn pending(&self) -> WalletChange {
        WalletChange::pending(
            &self.request_id,
            &self.membership_id,
            ChangeType::Increase,
            self.amount,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopUpAnswer {
    Now(WalletChange),
    Before(WalletChange),
    Refused(WalletChange),
    OtherContent(WalletChange),
    Unknown,
}

enum TopUpMove {
    Credit { from_suspense: bool },
    Void,
    Hold(ChangeStatus),
    Release,
}

enum TopUpRule {
    Move(TopUpMove),
    Before,
    Refused,
}

fn top_up_rule(step: TopUpStep, status: ChangeStatus, released_before: bool) -> TopUpRule {
    use ChangeStatus as S;
    use TopUpRule::{Before, Move, Refused};
    use TopUpStep as T;
    match (step, status) {
        (T::Credit, S::Pending) => Move(TopUpMove::Credit {
            from_suspense: false,
        }),
        (T::Credit, S::Succeeded) => Before,
        (T::Void, S::Pending) => Move(TopUpMove::Void),
        (T::Void, S::Failed | S::RollbackUnconfirmed) => Before,
        (T::Hold(Held::RefusedCharge), S::Pending) => {
            Move(TopUpMove::Hold(S::ChargeRefusedButMoved))
        }
        (T::Hold(Held::RefundUnconfirmed), S::Failed) if !released_before => {
            Move(TopUpMove::Hold(S::RollbackUnconfirmed))
        }
        (T::Hold(held) | T::CreditHeld(held) | T::Release(held), status)
            if status == held.status() =>
        {
            match step {
                T::Hold(_) => Before,
                T::CreditHeld(_) => Move(TopUpMove::Credit {
                    from_suspense: true,
                }),
                _ => Move(TopUpMove::Release),
            }
        }
        (T::CreditHeld(_), S::Succeeded) if released_before => Before,
        (T::Release(_), S::Failed) if released_before => Before,
        _ => Refused,
    }
}

pub async fn carry_top_up<B: Books>(
    books: &mut B,
    command: &TopUpCommand,
) -> Result<TopUpAnswer, Unrecorded> {
    let request_id = command.request_id.as_str();
    let change = match books.find_for_update(request_id).await? {
        Some(change)
            if change.change_type != ChangeType::Increase
                || !change.same_change_as(&command.pending()) =>
        {
            return Ok(TopUpAnswer::OtherContent(change));
        }
        Some(change) => change,
        None if !command.step.may_open_the_top_up() => {
            return Ok(TopUpAnswer::Unknown);
        }
        None => {
            let pending = command.pending();
            match books.claim(&pending).await? {
                None => pending,
                Some(earlier) if !earlier.same_change_as(&pending) => {
                    return Ok(TopUpAnswer::OtherContent(earlier));
                }
                Some(_) => match books.find_for_update(request_id).await? {
                    Some(change) => change,
                    None => return Ok(TopUpAnswer::Unknown),
                },
            }
        }
    };
    let released = Entry::recharge_released(request_id, change.amount);
    let released_before = matches!(
        change.status,
        ChangeStatus::Failed | ChangeStatus::Succeeded
    ) && (stored_as(books, &released).await?
        || stored_as(
            books,
            &Entry::recharge_released_by_the_release_before(request_id, change.amount),
        )
        .await?);
    let step = match top_up_rule(command.step, change.status, released_before) {
        TopUpRule::Before => return Ok(TopUpAnswer::Before(change)),
        TopUpRule::Refused => return Ok(TopUpAnswer::Refused(change)),
        TopUpRule::Move(step) => step,
    };
    let (status, entry_keys) = match step {
        TopUpMove::Credit { from_suspense } => {
            let mut entry_keys = Vec::new();
            if from_suspense {
                post(books, &released).await??;
                entry_keys.push(released.key().to_owned());
            }
            books.open_wallet(&change.membership_id).await?;
            books
                .apply(
                    &change.membership_id,
                    &WalletEvent::ChargedFromBank {
                        request_id: request_id.to_owned(),
                        amount: change.amount,
                    },
                )
                .await?;
            post(
                books,
                &Entry::bank_to_wallet(request_id, &change.membership_id, change.amount),
            )
            .await??;
            entry_keys.push(request_id.to_owned());
            (ChangeStatus::Succeeded, entry_keys)
        }
        TopUpMove::Void => (ChangeStatus::Failed, Vec::new()),
        TopUpMove::Hold(status) => {
            let held_before = Entry::recharge_held_by_the_release_before(request_id, change.amount);
            if stored_as(books, &held_before).await? {
                (status, vec![held_before.key().to_owned()])
            } else {
                let held = Entry::recharge_held(request_id, change.amount);
                post(books, &held).await??;
                (status, vec![held.key().to_owned()])
            }
        }
        TopUpMove::Release => {
            post(books, &released).await??;
            (ChangeStatus::Failed, vec![released.key().to_owned()])
        }
    };
    let settled = books.settle(request_id, status).await?;
    let keys: Vec<&str> = entry_keys.iter().map(String::as_str).collect();
    top_up_recorded(books, &settled, &keys).await?;
    Ok(TopUpAnswer::Now(settled))
}

async fn post<B: Books>(
    books: &mut B,
    entry: &Entry,
) -> Result<Result<(), NotPosted>, StoreFailed> {
    let posting = match posting(entry) {
        Ok(posting) => posting,
        Err(defect) => return Ok(Err(defect)),
    };
    if books.record(posting).await? {
        return Ok(Ok(()));
    }
    Ok(match books.find_entry(entry.key()).await? {
        Some(stored) if stored.same_as(entry) => Ok(()),
        stored => Err(held_by_another(entry, stored)),
    })
}

async fn stored_as<B: Books>(books: &mut B, entry: &Entry) -> Result<bool, StoreFailed> {
    Ok(books
        .find_entry(entry.key())
        .await?
        .is_some_and(|stored| stored.same_as(entry)))
}

fn held_by_another(entry: &Entry, stored: Option<Entry>) -> NotPosted {
    error!(
        entry_key = entry.key(),
        ?stored,
        "Another entry holds the key of this one, so it was not recorded"
    );
    NotPosted {
        entry_key: entry.key().to_owned(),
        reason: crate::domain::NotPostable::KeyOfAnotherEntry,
    }
}

pub async fn need_review<B: Books>(
    books: &mut B,
    command: &TopUpCommand,
    attempts: u32,
    error: &str,
) -> Result<TopUpAnswer, Unrecorded> {
    let held = carry_top_up(books, command).await?;
    if matches!(held, TopUpAnswer::Now(_) | TopUpAnswer::Before(_)) {
        books
            .need_review(&command.request_id, attempts, error)
            .await?;
    }
    Ok(held)
}

pub const DAYS_COMPARED_AT_ONCE: usize = 31;

#[derive(Debug, PartialEq, Eq)]
pub struct BankingNotAnswered;

#[derive(Debug, PartialEq, Eq)]
pub enum BalanceActFailed {
    NotFound,
    StateConflict,
    EvidenceRequired,
    StoreFailed,
}

impl From<StoreFailed> for BalanceActFailed {
    fn from(_: StoreFailed) -> Self {
        Self::StoreFailed
    }
}

pub trait BankBalanceSource: Send + Sync {
    fn balance_after(
        &self,
        after: Option<Date>,
    ) -> impl Future<Output = Result<BankDay, BankingNotAnswered>> + Send;
}

pub trait BalanceBooks: Send + Sync {
    fn last_compared(&self) -> impl Future<Output = Result<Option<Date>, StoreFailed>> + Send;

    fn not_reconciled(&self, day: Date) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn banking_did_not_answer(&self) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn compare(
        &self,
        day: Date,
        cut_off: OffsetDateTime,
        bank: BankSide,
    ) -> impl Future<Output = Result<DayCompared, StoreFailed>> + Send;

    fn recount(&self) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn revise(&self) -> impl Future<Output = RevisionRun> + Send;

    fn repair(&self) -> impl Future<Output = Result<RepairRun, StoreFailed>> + Send;

    fn verify_sums(
        &self,
        when: VerifyWhen,
    ) -> impl Future<Output = Result<SumsRun, StoreFailed>> + Send;

    fn comparisons(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ComparedDay>, StoreFailed>> + Send;

    fn checkpoint(
        &self,
        findings_before: Option<i64>,
        findings_at_most: i64,
    ) -> impl Future<Output = Result<CheckpointView, StoreFailed>> + Send;

    fn owed_works(
        &self,
        after: Option<(OffsetDateTime, Owing, i64)>,
        at_most: i64,
    ) -> impl Future<Output = Result<(Vec<Owed>, i64), StoreFailed>> + Send;

    fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<BalanceDifference>, StoreFailed>> + Send;

    fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Option<Vec<BalanceDifferenceChange>>, StoreFailed>> + Send;

    fn act(
        &self,
        difference_id: i64,
        action: BalanceDifferenceAction,
        by: &Reason,
    ) -> impl Future<Output = Result<BalanceDifference, BalanceActFailed>> + Send;

    fn days_recounted(
        &self,
    ) -> impl Future<Output = Result<crate::domain::steps::RecountRun, StoreFailed>> + Send;

    fn step(
        &self,
        asked: &crate::domain::steps::StepAsked,
        sent: &crate::domain::steps::StepSent,
    ) -> impl Future<
        Output = Result<crate::domain::steps::StepAnswer, crate::domain::steps::StepFailed>,
    > + Send;
}

pub struct BankBalances<S, B> {
    store: S,
    bank: B,
}

impl<S: BalanceBooks, B: BankBalanceSource> BankBalances<S, B> {
    pub fn new(store: S, bank: B) -> Self {
        Self { store, bank }
    }

    pub async fn compare_due_days(&self) -> Result<Vec<BalanceComparison>, StoreFailed> {
        let compared = self.compare_each_due_day().await;
        self.store.recount().await?;
        compared
    }

    async fn compare_each_due_day(&self) -> Result<Vec<BalanceComparison>, StoreFailed> {
        let mut compared = Vec::new();
        for _ in 0..DAYS_COMPARED_AT_ONCE {
            let last = self.store.last_compared().await?;
            match self.bank.balance_after(last).await {
                Err(BankingNotAnswered) => {
                    warn!("banking-service did not answer the balance of its statement");
                    self.store.banking_did_not_answer().await?;
                    break;
                }
                Ok(BankDay::NothingYet | BankDay::NotDueYet) => break,
                Ok(BankDay::NotReconciled(day)) => {
                    self.store.not_reconciled(day).await?;
                    break;
                }
                Ok(BankDay::Reconciled { day, cut_off, bank }) => {
                    match self.store.compare(day, cut_off, bank).await? {
                        DayCompared::Compared(comparison) => {
                            info!(%day, outcome = comparison.outcome.name(), unexplained = comparison.unexplained, "Compared the balance of the bank with the ledger");
                            compared.push(comparison);
                        }
                        DayCompared::AlreadyCompared => {}
                        DayCompared::Superseded => break,
                    }
                }
            }
        }
        Ok(compared)
    }

    pub async fn revise(&self) -> RevisionRun {
        let run = self.store.revise().await;
        if self.store.recount().await.is_err() {
            warn!("Could not count the gauges of the bank balance after its revisions");
        }
        run
    }

    pub async fn repair(&self) -> Result<RepairRun, StoreFailed> {
        let run = self.store.repair().await;
        if self.store.recount().await.is_err() {
            warn!(
                "Could not count the gauges of the bank balance after the repair of its checkpoint"
            );
        }
        run
    }

    pub async fn verify_sums(&self, when: VerifyWhen) -> Result<SumsRun, StoreFailed> {
        let run = self.store.verify_sums(when).await;
        if self.store.recount().await.is_err() {
            warn!(
                "Could not count the gauges of the bank balance after the verification of its sums"
            );
        }
        run
    }

    pub async fn comparisons(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ComparedDay>, StoreFailed> {
        self.store.comparisons(before, limit).await
    }

    pub async fn checkpoint(
        &self,
        findings_before: Option<i64>,
        findings_at_most: i64,
    ) -> Result<CheckpointView, StoreFailed> {
        self.store
            .checkpoint(findings_before, findings_at_most)
            .await
    }

    pub async fn owed_works(
        &self,
        after: Option<(OffsetDateTime, Owing, i64)>,
        at_most: i64,
    ) -> Result<(Vec<Owed>, i64), StoreFailed> {
        self.store.owed_works(after, at_most).await
    }

    pub async fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<BalanceDifference>, StoreFailed> {
        self.store.differences(unresolved_only, before, limit).await
    }

    pub async fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<BalanceDifferenceChange>>, StoreFailed> {
        self.store
            .difference_changes(difference_id, before, limit)
            .await
    }

    pub async fn act(
        &self,
        difference_id: i64,
        action: BalanceDifferenceAction,
        by: &Reason,
    ) -> Result<BalanceDifference, BalanceActFailed> {
        if action == BalanceDifferenceAction::Resolve && by.reference.is_none() {
            return Err(BalanceActFailed::EvidenceRequired);
        }
        let acted = self.store.act(difference_id, action, by).await?;
        self.store.recount().await?;
        Ok(acted)
    }

    pub async fn recount_days(&self) -> Result<crate::domain::steps::RecountRun, StoreFailed> {
        let run = self.store.days_recounted().await;
        if self.store.recount().await.is_err() {
            warn!(
                "The gauges of the bank balance were not counted again after a recount of its days"
            );
        }
        run
    }

    pub async fn step(
        &self,
        asked: &crate::domain::steps::StepAsked,
        sent: &crate::domain::steps::StepSent,
    ) -> Result<crate::domain::steps::StepAnswer, crate::domain::steps::StepFailed> {
        let answer = self.store.step(asked, sent).await?;
        if self.store.recount().await.is_err() {
            warn!("The gauges of the bank balance were not counted again after a step of a person");
        }
        Ok(answer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconciliationTiming {
    pub every: Duration,
    pub scheduled_budget: Duration,
    pub on_demand_budget: Duration,
    pub abandoned_after: Duration,
    pub asked: AskedReads,
}

impl ReconciliationTiming {
    pub fn shortest_asked_wait(&self) -> Duration {
        self.asked.headroom + self.on_demand_budget + self.asked.headroom
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskedReads {
    pub spacing: Duration,
    pub callers: usize,
    pub callers_not_a_service: usize,
    pub caller_deadline: Duration,
    pub headroom: Duration,
}

impl AskedReads {
    pub fn deadline(&self, arrived: Instant, asked: Option<Duration>) -> Instant {
        let waits = asked.map_or(self.caller_deadline, |asked| {
            asked.min(self.caller_deadline)
        });
        arrived + waits.saturating_sub(self.headroom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Freshness {
    Shared,
    Strict,
}

impl Freshness {
    pub fn name(self) -> &'static str {
        match self {
            Self::Shared => "SHARED",
            Self::Strict => "STRICT",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub run_id: i64,
    pub reason: RunReason,
    pub started: Instant,
    pub budget: Duration,
    pub lift: Option<LiftOf>,
    pub decides_payout_round: bool,
}

impl Claim {
    pub fn left(&self) -> Duration {
        self.budget.saturating_sub(self.started.elapsed())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub(crate) run_id: i64,
    pub ledger: LedgerRead,
    pub read_at: OffsetDateTime,
    pub snapshot_xmin: i64,
    pub control: Option<ControlSeen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unread {
    TimedOut(String),
    Busy(String),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Kept(RunOutcome, ControlResult),
    Fenced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRun {
    ClaimedElsewhere,
    Published(i64),
    NoDecision,
    Ended(Ended),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnDemand {
    pub run_id: i64,
    pub read_at: OffsetDateTime,
    pub result: ControlResult,
    pub reconciliation: Reconciliation,
    pub findings: Vec<Finding>,
    pub scoped: Scoped,
    pub freshness: Freshness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadRefused {
    Busy,
    TimedOut,
    Failed,
    Overloaded(Duration),
}

pub trait PayoutRounds {
    fn deciding_owner(&self) -> impl Future<Output = Result<Option<i64>, StoreFailed>> + Send;

    fn claim_round_or_monitor(
        &self,
        previous: Option<i64>,
        every: Duration,
        budget: Duration,
    ) -> impl Future<Output = Result<Option<Claim>, StoreFailed>> + Send;

    fn publish_deciding_round(
        &self,
        run_id: i64,
    ) -> impl Future<Output = Result<bool, StoreFailed>> + Send;
}

pub trait ReconciliationBooks: PayoutRounds + Send + Sync + 'static {
    fn sweep(
        &self,
        abandoned_after: Duration,
    ) -> impl Future<Output = Result<u64, StoreFailed>> + Send;

    fn claim_slot(
        &self,
        every: Duration,
        budget: Duration,
    ) -> impl Future<Output = Result<Option<Claim>, StoreFailed>> + Send;

    fn start(&self, budget: Duration) -> impl Future<Output = Result<Claim, StoreFailed>> + Send;

    fn read(&self, claim: &Claim) -> impl Future<Output = Result<Read, Unread>> + Send;

    fn finish(
        &self,
        claim: &Claim,
        read: &Read,
    ) -> impl Future<Output = Result<Ended, StoreFailed>> + Send;

    fn not_read(
        &self,
        claim: &Claim,
        unread: &Unread,
    ) -> impl Future<Output = Result<Ended, StoreFailed>> + Send;

    fn recount(&self, every: Duration) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn answered(&self, freshness: Freshness, refused: Option<ReadRefused>);

    fn kept(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<KeptRun>, StoreFailed>> + Send;

    fn kept_run(
        &self,
        run_id: i64,
    ) -> impl Future<Output = Result<Option<KeptRun>, StoreFailed>> + Send;
}

type Told = watch::Receiver<Option<Result<OnDemand, ReadRefused>>>;
type Tell = watch::Sender<Option<Result<OnDemand, ReadRefused>>>;

type Started = Arc<std::sync::OnceLock<Instant>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Spaced,
    AtOnce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Service,
    NotAService,
}

#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub freshness: Freshness,
    pub deadline: Instant,
    pub pace: Pace,
    pub caller: Caller,
}

struct Generation {
    number: u64,
    told: Told,
    started: Started,
    seats: Vec<(Instant, Caller)>,
    at_once: bool,
}

impl Generation {
    fn new(number: u64, told: Told, pace: Pace) -> Self {
        Self {
            number,
            told,
            started: Started::default(),
            seats: Vec::new(),
            at_once: pace == Pace::AtOnce,
        }
    }

    fn joined(&mut self, asked: Asked) -> (u64, Told, Started) {
        self.seats.push((asked.deadline, asked.caller));
        self.at_once |= asked.pace == Pace::AtOnce;
        (self.number, self.told.clone(), self.started.clone())
    }

    fn left(&mut self, seat: (Instant, Caller)) {
        if let Some(place) = self.seats.iter().position(|kept| *kept == seat) {
            self.seats.swap_remove(place);
        }
    }

    fn latest_deadline(&self) -> Option<Instant> {
        self.seats.iter().map(|(deadline, _)| *deadline).max()
    }
}

#[derive(Default)]
struct Generations {
    made: u64,
    active: Option<Generation>,
    queued: Option<Generation>,
    last_start: Option<Instant>,
}

impl Generations {
    fn outstanding(&self, of: impl Fn(Caller) -> bool) -> usize {
        [&self.active, &self.queued]
            .into_iter()
            .flatten()
            .flat_map(|generation| &generation.seats)
            .filter(|(_, caller)| of(*caller))
            .count()
    }

    fn numbered(&mut self, number: u64) -> Option<&mut Generation> {
        [&mut self.active, &mut self.queued]
            .into_iter()
            .flatten()
            .find(|generation| generation.number == number)
    }

    fn earliest_start(&self, now: Instant, spacing: Duration, pace: Pace) -> Instant {
        match (self.last_start, pace) {
            (Some(last), Pace::Spaced) => (last + spacing).max(now),
            _ => now,
        }
    }

    fn queued_pace(&self) -> Pace {
        if self.queued.as_ref().is_some_and(|queued| queued.at_once) {
            Pace::AtOnce
        } else {
            Pace::Spaced
        }
    }
}

enum Turn {
    AfterTheActive(Told),
    At(Instant),
}

pub struct LedgerReconciliations<S> {
    store: S,
    timing: ReconciliationTiming,
    decides_payout_rounds: bool,
    generations: Mutex<Generations>,
    hurried: tokio::sync::Notify,
    lifting: Arc<tokio::sync::Semaphore>,
    #[cfg(feature = "failpoints")]
    failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
}

struct Seat<S: ReconciliationBooks> {
    reconciliations: Arc<LedgerReconciliations<S>>,
    number: u64,
    asked: Asked,
}

impl<S: ReconciliationBooks> Drop for Seat<S> {
    fn drop(&mut self) {
        if let Some(generation) = self.reconciliations.generations().numbered(self.number) {
            generation.left((self.asked.deadline, self.asked.caller));
        }
    }
}

struct ActiveEnds<S: ReconciliationBooks> {
    reconciliations: Arc<LedgerReconciliations<S>>,
    number: u64,
}

impl<S: ReconciliationBooks> Drop for ActiveEnds<S> {
    fn drop(&mut self) {
        let mut generations = self.reconciliations.generations();
        if generations
            .active
            .as_ref()
            .is_some_and(|active| active.number == self.number)
        {
            generations.active = None;
        }
    }
}

fn whole_seconds(wait: Duration) -> Duration {
    Duration::from_secs(wait.as_secs() + u64::from(wait.subsec_nanos() > 0))
        .max(Duration::from_secs(1))
}

impl<S: ReconciliationBooks> LedgerReconciliations<S> {
    pub fn new(store: S, timing: ReconciliationTiming) -> Self {
        Self {
            store,
            timing,
            decides_payout_rounds: false,
            generations: Mutex::default(),
            hurried: tokio::sync::Notify::new(),
            lifting: Arc::new(tokio::sync::Semaphore::new(1)),
            #[cfg(feature = "failpoints")]
            failpoints: std::sync::Arc::default(),
        }
    }

    #[cfg(feature = "failpoints")]
    #[must_use]
    pub fn with_failpoints(
        mut self,
        failpoints: std::sync::Arc<crate::failpoints::FailPointRegistry>,
    ) -> Self {
        self.failpoints = failpoints;
        self
    }

    #[must_use]
    pub fn with_deciding_rounds(mut self, enabled: bool) -> Self {
        self.decides_payout_rounds = enabled;
        self
    }

    pub fn timing(&self) -> ReconciliationTiming {
        self.timing
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub async fn run_slot(&self) -> Result<SlotRun, StoreFailed> {
        let abandoned = self.store.sweep(self.timing.abandoned_after).await?;
        if abandoned > 0 {
            error!(
                abandoned,
                "Reconciliations of the ledger did not end by their deadline and are marked abandoned"
            );
        }
        let every = self.timing.every;
        let budget = self.timing.scheduled_budget;
        let claim = if self.decides_payout_rounds {
            let owner = self.store.deciding_owner().await?;
            if let Some(run_id) = owner
                && self.store.publish_deciding_round(run_id).await?
            {
                return Ok(SlotRun::Published(run_id));
            }
            let Some(claim) = self
                .store
                .claim_round_or_monitor(owner, every, budget)
                .await?
            else {
                return Ok(SlotRun::NoDecision);
            };
            claim
        } else {
            let Some(claim) = self.store.claim_slot(every, budget).await? else {
                return Ok(SlotRun::ClaimedElsewhere);
            };
            claim
        };
        failpoint_in!(self.failpoints, RECONCILE_AFTER_CLAIM);
        let ended = self.read_and_keep(&claim).await?.0;
        if claim.decides_payout_round
            && ended == Ended::Kept(RunOutcome::Completed, ControlResult::Pass)
            && self.store.publish_deciding_round(claim.run_id).await?
        {
            return Ok(SlotRun::Published(claim.run_id));
        }
        Ok(SlotRun::Ended(ended))
    }

    pub async fn recount(&self) -> Result<(), StoreFailed> {
        self.store.recount(self.timing.every).await
    }

    pub fn lift_seat(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.lifting.clone().try_acquire_owned().ok()
    }

    pub async fn read_for_a_lift(&self, lift: LiftOf) -> Result<Ended, StoreFailed> {
        let claim = Claim {
            lift: Some(lift),
            ..self.store.start(self.timing.on_demand_budget).await?
        };
        Ok(self.read_and_keep(&claim).await?.0)
    }

    fn generations(&self) -> std::sync::MutexGuard<'_, Generations> {
        self.generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn read_now(
        self: &Arc<Self>,
        freshness: Freshness,
        deadline: Instant,
    ) -> Result<OnDemand, ReadRefused> {
        self.read(Asked {
            freshness,
            deadline,
            pace: Pace::Spaced,
            caller: Caller::Service,
        })
        .await
    }

    pub async fn read(self: &Arc<Self>, asked: Asked) -> Result<OnDemand, ReadRefused> {
        let Asked {
            freshness,
            deadline,
            ..
        } = asked;
        let (number, mut told, started) = match self.seated(asked) {
            Ok(seated) => seated,
            Err(refused) => {
                self.store.answered(freshness, Some(refused));
                return Err(refused);
            }
        };
        let seat = Seat {
            reconciliations: self.clone(),
            number,
            asked,
        };
        let answer =
            match tokio::time::timeout_at(deadline.into(), told.wait_for(Option::is_some)).await {
                Ok(Ok(read)) => read.clone().unwrap_or(Err(ReadRefused::Failed)),
                Ok(Err(_)) => Err(ReadRefused::Failed),
                Err(_) => Err(self.too_late(&started, deadline)),
            };
        drop(seat);
        self.store
            .answered(freshness, answer.as_ref().err().copied());
        answer.map(|read| OnDemand { freshness, ..read })
    }

    fn too_late(&self, started: &Started, deadline: Instant) -> ReadRefused {
        match started.get() {
            Some(start) if *start + self.timing.on_demand_budget <= deadline => {
                ReadRefused::TimedOut
            }
            _ => ReadRefused::Overloaded(whole_seconds(self.timing.asked.spacing)),
        }
    }

    fn seated(self: &Arc<Self>, wanted: Asked) -> Result<(u64, Told, Started), ReadRefused> {
        let Asked {
            freshness,
            deadline,
            pace,
            caller,
        } = wanted;
        let asked = self.timing.asked;
        let budget = self.timing.on_demand_budget;
        let now = Instant::now();
        let mut generations = self.generations();
        let full = generations.outstanding(|_| true) >= asked.callers
            || (caller == Caller::NotAService
                && generations.outstanding(|seated| seated == Caller::NotAService)
                    >= asked.callers_not_a_service);
        if full {
            return Err(ReadRefused::Overloaded(whole_seconds(asked.spacing)));
        }
        if freshness == Freshness::Shared
            && let Some(active) = generations.active.as_mut()
        {
            let ends = active.started.get().map_or(now, |start| *start + budget);
            if ends > deadline {
                return Err(ReadRefused::Overloaded(whole_seconds(
                    ends.saturating_duration_since(now),
                )));
            }
            return Ok(active.joined(wanted));
        }
        let start = generations.earliest_start(now, asked.spacing, pace);
        if start + budget > deadline {
            return Err(ReadRefused::Overloaded(whole_seconds(
                start.saturating_duration_since(now),
            )));
        }
        if let Some(queued) = generations.queued.as_mut() {
            let hurries = pace == Pace::AtOnce && !queued.at_once;
            let seated = queued.joined(wanted);
            drop(generations);
            if hurries {
                self.hurried.notify_waiters();
            }
            return Ok(seated);
        }
        generations.made += 1;
        let number = generations.made;
        let (tell, told) = watch::channel(None);
        let mut generation = Generation::new(number, told, pace);
        let seated = generation.joined(wanted);
        generations.queued = Some(generation);
        drop(generations);
        tokio::spawn(self.clone().drive(number, tell));
        Ok(seated)
    }

    async fn drive(self: Arc<Self>, number: u64, tell: Tell) {
        let spacing = self.timing.asked.spacing;
        loop {
            let hurried = self.hurried.notified();
            tokio::pin!(hurried);
            hurried.as_mut().enable();
            let turn = {
                let generations = self.generations();
                match &generations.active {
                    Some(active) => Turn::AfterTheActive(active.told.clone()),
                    None => Turn::At(generations.earliest_start(
                        Instant::now(),
                        spacing,
                        generations.queued_pace(),
                    )),
                }
            };
            match turn {
                Turn::AfterTheActive(mut told) => {
                    if told.wait_for(Option::is_some).await.is_err() {
                        tokio::task::yield_now().await;
                    }
                }
                Turn::At(start) => {
                    tokio::select! {
                        () = tokio::time::sleep_until(start.into()) => {}
                        () = &mut hurried => continue,
                    }
                    let now = Instant::now();
                    let mut generations = self.generations();
                    let pace = generations.queued_pace();
                    if generations.active.is_some()
                        || generations.earliest_start(now, spacing, pace) > now
                    {
                        continue;
                    }
                    let Some(queued) = generations.queued.take_if(|queued| queued.number == number)
                    else {
                        return;
                    };
                    let Some(latest) = queued.latest_deadline() else {
                        return;
                    };
                    if latest <= now {
                        drop(generations);
                        let _ =
                            tell.send(Some(Err(ReadRefused::Overloaded(whole_seconds(spacing)))));
                        return;
                    }
                    generations.last_start = Some(now);
                    let _ = queued.started.set(now);
                    generations.active = Some(queued);
                    break;
                }
            }
        }
        let ends = ActiveEnds {
            reconciliations: self.clone(),
            number,
        };
        let read = self.read_on_demand().await;
        drop(ends);
        let _ = tell.send(Some(read));
    }

    async fn read_on_demand(&self) -> Result<OnDemand, ReadRefused> {
        let claim = self
            .store
            .start(self.timing.on_demand_budget)
            .await
            .map_err(|StoreFailed| ReadRefused::Failed)?;
        let (ended, read) = self
            .read_and_keep(&claim)
            .await
            .map_err(|StoreFailed| ReadRefused::Failed)?;
        match (ended, read) {
            (Ended::Kept(RunOutcome::Completed, result), Ok(read)) => {
                let findings = read.ledger.findings();
                Ok(OnDemand {
                    run_id: claim.run_id,
                    read_at: read.read_at,
                    result,
                    reconciliation: read.ledger.reconciliation(),
                    scoped: read.ledger.scoped(&findings),
                    findings,
                    freshness: Freshness::Strict,
                })
            }
            (_, Err(Unread::Busy(_))) => Err(ReadRefused::Busy),
            (_, Err(Unread::Failed(_))) => Err(ReadRefused::Failed),
            _ => Err(ReadRefused::TimedOut),
        }
    }

    async fn read_and_keep(
        &self,
        claim: &Claim,
    ) -> Result<(Ended, Result<Read, Unread>), StoreFailed> {
        match self.store.read(claim).await {
            Ok(read) => {
                failpoint_in!(self.failpoints, RECONCILE_AFTER_READ);
                let ended = match self.store.finish(claim, &read).await {
                    Ok(ended) => ended,
                    Err(not_kept) => {
                        let unkept =
                            Unread::Failed("The result of the read could not be kept".to_owned());
                        if self.store.not_read(claim, &unkept).await.is_err() {
                            warn!(
                                run_id = claim.run_id,
                                "A reconciliation of the ledger could not be marked failed after its result was not kept"
                            );
                        }
                        return Err(not_kept);
                    }
                };
                if ended == Ended::Fenced {
                    warn!(
                        run_id = claim.run_id,
                        "A reconciliation of the ledger read the ledger after it was marked abandoned, so its result is not kept"
                    );
                }
                Ok((ended, Ok(read)))
            }
            Err(unread) => {
                warn!(
                    run_id = claim.run_id,
                    reason = claim.reason.name(),
                    unread = ?unread,
                    "A reconciliation of the ledger did not read the ledger"
                );
                Ok((self.store.not_read(claim, &unread).await?, Err(unread)))
            }
        }
    }

    pub async fn kept(&self, before: Option<i64>, limit: i64) -> Result<Vec<KeptRun>, StoreFailed> {
        self.store.kept(before, limit).await
    }

    pub async fn kept_run(&self, run_id: i64) -> Result<Option<KeptRun>, StoreFailed> {
        self.store.kept_run(run_id).await
    }
}

fn before_or_after(after_payout: bool) -> &'static str {
    if after_payout { "after" } else { "before" }
}
