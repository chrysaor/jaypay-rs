use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::Duration,
};

use jaypay_id::{PaymentPublicId, PayoutPublicId, RefundPublicId};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use payout_batch::{BatchOutcome, PayoutBatch};
use payout_day::PayoutsDue;

pub mod adoption;
pub mod export;
pub mod ledger_check;
pub mod left_by_the_old_sender;
pub mod old_payout;
pub mod payout_batch;
pub mod payout_check;
pub mod payout_day;
pub mod refund_check;
pub mod report;
pub mod webhook;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestId(String);

fn is_an_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

impl RequestId {
    pub fn parse(value: &str) -> Option<Self> {
        is_an_id(value).then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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

const WHOLE: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Price(i64);

impl Price {
    pub fn new(amount: i64) -> Option<Self> {
        (amount > 0).then_some(Self(amount))
    }

    pub fn amount(self) -> i64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeeRate(i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charge {
    pub fee: i64,
    pub payout: i64,
}

impl FeeRate {
    pub fn new(basis_points: i64) -> Option<Self> {
        (0..=WHOLE)
            .contains(&basis_points)
            .then(|| Self(i32::try_from(basis_points).expect("0 to 10000 fits in an i32")))
    }

    pub fn basis_points(self) -> i32 {
        self.0
    }

    pub fn charge(self, price: Price) -> Charge {
        let amount = price.amount();
        let rate = i64::from(self.0);
        let fee = amount / WHOLE * rate + amount % WHOLE * rate / WHOLE;
        Charge {
            fee,
            payout: amount - fee,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentStatus {
    Requested,
    Paid,
    Failed,
    Settled,
}

impl PaymentStatus {
    const ALL: [PaymentStatus; 4] = [
        PaymentStatus::Requested,
        PaymentStatus::Paid,
        PaymentStatus::Failed,
        PaymentStatus::Settled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PaymentStatus::Requested => "REQUESTED",
            PaymentStatus::Paid => "PAID",
            PaymentStatus::Failed => "FAILED",
            PaymentStatus::Settled => "SETTLED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MerchantStatus {
    Active,
    Suspended,
}

impl MerchantStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MerchantStatus::Active => "ACTIVE",
            MerchantStatus::Suspended => "SUSPENDED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [MerchantStatus::Active, MerchantStatus::Suspended]
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutStatus {
    Unconfirmed,
    Processing,
    Paid,
    NotSent,
    Refused,
    PaidDespiteRefusal,
    NeedsReview,
    ClosedAsPaid,
    ClosedAsNotPaid,
    ClosedButPaid,
}

impl PayoutStatus {
    pub const ALL: [PayoutStatus; 10] = [
        PayoutStatus::Unconfirmed,
        PayoutStatus::Processing,
        PayoutStatus::Paid,
        PayoutStatus::NotSent,
        PayoutStatus::Refused,
        PayoutStatus::PaidDespiteRefusal,
        PayoutStatus::NeedsReview,
        PayoutStatus::ClosedAsPaid,
        PayoutStatus::ClosedAsNotPaid,
        PayoutStatus::ClosedButPaid,
    ];
    pub const OPEN: [PayoutStatus; 3] = [
        PayoutStatus::Unconfirmed,
        PayoutStatus::Processing,
        PayoutStatus::NeedsReview,
    ];
    pub const BEFORE_A_NEW_ATTEMPT: [PayoutStatus; 3] = [
        PayoutStatus::NotSent,
        PayoutStatus::Refused,
        PayoutStatus::ClosedAsNotPaid,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PayoutStatus::Unconfirmed => "UNCONFIRMED",
            PayoutStatus::Processing => "PROCESSING",
            PayoutStatus::Paid => "PAID",
            PayoutStatus::NotSent => "NOT_SENT",
            PayoutStatus::Refused => "REFUSED",
            PayoutStatus::PaidDespiteRefusal => "PAID_DESPITE_REFUSAL",
            PayoutStatus::NeedsReview => "NEEDS_REVIEW",
            PayoutStatus::ClosedAsPaid => "CLOSED_AS_PAID",
            PayoutStatus::ClosedAsNotPaid => "CLOSED_AS_NOT_PAID",
            PayoutStatus::ClosedButPaid => "CLOSED_BUT_PAID",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    pub fn open(self) -> bool {
        Self::OPEN.contains(&self)
    }

    pub fn moved_money(self) -> bool {
        matches!(
            self,
            PayoutStatus::Paid
                | PayoutStatus::PaidDespiteRefusal
                | PayoutStatus::ClosedAsPaid
                | PayoutStatus::ClosedButPaid
        )
    }

    pub fn allows_a_new_attempt(self) -> bool {
        Self::BEFORE_A_NEW_ATTEMPT.contains(&self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastPayout {
    pub status: PayoutStatus,
    pub bank_silent_since_close: bool,
}

impl LastPayout {
    pub fn allows_a_new_attempt(self) -> bool {
        self.status.allows_a_new_attempt() && !self.bank_silent_since_close
    }
}

impl From<PayoutStatus> for LastPayout {
    fn from(status: PayoutStatus) -> Self {
        Self {
            status,
            bank_silent_since_close: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankRefusal {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankAnswer {
    Landed,
    LandedDespiteRefusal(BankRefusal),
    Refused(BankRefusal),
    StillProcessing,
    NeverReceived,
    NoTransfer,
    NotAnswered,
}

impl BankAnswer {
    pub fn status(&self) -> Option<PayoutStatus> {
        match self {
            Self::Landed => Some(PayoutStatus::Paid),
            Self::LandedDespiteRefusal(_) => Some(PayoutStatus::PaidDespiteRefusal),
            Self::Refused(_) => Some(PayoutStatus::Refused),
            Self::StillProcessing => Some(PayoutStatus::Processing),
            Self::NeverReceived => Some(PayoutStatus::NotSent),
            Self::NoTransfer | Self::NotAnswered => None,
        }
    }

    pub fn refusal(&self) -> Option<&BankRefusal> {
        match self {
            Self::LandedDespiteRefusal(refusal) | Self::Refused(refusal) => Some(refusal),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferCancel {
    Voided,
    Failed,
    Applied,
    BankAnswerUnknown,
    ClosedAsNotPaid,
}

impl TransferCancel {
    pub fn named(outcome: &str) -> Option<Self> {
        match outcome {
            "VOIDED" => Some(Self::Voided),
            "FAILED" => Some(Self::Failed),
            "APPLIED" => Some(Self::Applied),
            "BANK_ANSWER_UNKNOWN" => Some(Self::BankAnswerUnknown),
            "CLOSED_AS_NOT_PAID" => Some(Self::ClosedAsNotPaid),
            _ => None,
        }
    }

    pub fn never_sends_it(self) -> bool {
        matches!(self, Self::Voided | Self::Failed | Self::ClosedAsNotPaid)
    }

    pub fn closed_as(self) -> Option<CloseOutcome> {
        match self {
            Self::Voided => Some(CloseOutcome::BankVoided),
            Self::Failed => Some(CloseOutcome::BankSaidNotPaid),
            Self::ClosedAsNotPaid => Some(CloseOutcome::ClosedWithoutTheBank),
            Self::Applied | Self::BankAnswerUnknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    BankVoided,
    BankSaidNotPaid,
    ClosedWithoutTheBank,
}

impl CloseOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BankVoided => "BANK_VOIDED",
            Self::BankSaidNotPaid => "BANK_SAID_NOT_PAID",
            Self::ClosedWithoutTheBank => "CLOSED_WITHOUT_THE_BANK",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::BankVoided,
            Self::BankSaidNotPaid,
            Self::ClosedWithoutTheBank,
        ]
        .into_iter()
        .find(|outcome| outcome.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutSituation {
    ClosedButPaid,
    ProcessingOverdue,
    NeedsReview,
    PaidDespiteRefusal,
}

impl PayoutSituation {
    pub const ALL: [PayoutSituation; 4] = [
        PayoutSituation::ClosedButPaid,
        PayoutSituation::ProcessingOverdue,
        PayoutSituation::NeedsReview,
        PayoutSituation::PaidDespiteRefusal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClosedButPaid => "CLOSED_BUT_PAID",
            Self::ProcessingOverdue => "PROCESSING_OVERDUE",
            Self::NeedsReview => "NEEDS_REVIEW",
            Self::PaidDespiteRefusal => "PAID_DESPITE_REFUSAL",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutsToHandle {
    pub situation: PayoutSituation,
    pub payouts: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerAnswer {
    Recorded(Posted),
    Refused(SettlementHold),
    QuoteStale,
    NotAnswered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteDiscard {
    Discarded,
    Replaced,
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Posted {
    Now,
    Before,
    NotSaid,
}

impl Posted {
    pub fn named(name: Option<&str>) -> Option<Self> {
        match name {
            None => Some(Self::NotSaid),
            Some("NOW") => Some(Self::Now),
            Some("BEFORE") => Some(Self::Before),
            Some(_) => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Now => "NOW",
            Self::Before => "BEFORE",
            Self::NotSaid => "NOT_SAID",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutAccountId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountOnFile {
    Missing,
    Valid(BankAccount, Option<i64>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnpaidReason {
    MerchantSwitchedOff,
    LedgerRefused,
    DebitNotInLedger,
    DebitForAnotherMerchant,
    DebitOfAnotherAmount,
    DebitOfAnotherFee,
    EntryNotPostable,
    PayoutUnconfirmed,
    PayoutProcessing,
    PayoutNeedsReview,
    PayoutNotSent,
    PayoutClosedWithoutTheBank,
    PayoutRefused,
    PayoutNotSettled,
    PayoutClosedButPaid,
    NotTried,
    MerchantNotReconciled,
    RefundInProgress,
    MerchantBalanceNegative,
    MerchantPayoutsStopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MerchantPayouts {
    Flow,
    NotReconciled,
    Stopped,
}

impl UnpaidReason {
    pub const ALL: [UnpaidReason; 20] = [
        UnpaidReason::MerchantSwitchedOff,
        UnpaidReason::MerchantPayoutsStopped,
        UnpaidReason::MerchantNotReconciled,
        UnpaidReason::RefundInProgress,
        UnpaidReason::MerchantBalanceNegative,
        UnpaidReason::LedgerRefused,
        UnpaidReason::DebitNotInLedger,
        UnpaidReason::DebitForAnotherMerchant,
        UnpaidReason::DebitOfAnotherAmount,
        UnpaidReason::DebitOfAnotherFee,
        UnpaidReason::EntryNotPostable,
        UnpaidReason::PayoutUnconfirmed,
        UnpaidReason::PayoutProcessing,
        UnpaidReason::PayoutNeedsReview,
        UnpaidReason::PayoutNotSent,
        UnpaidReason::PayoutClosedWithoutTheBank,
        UnpaidReason::PayoutRefused,
        UnpaidReason::PayoutClosedButPaid,
        UnpaidReason::PayoutNotSettled,
        UnpaidReason::NotTried,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MerchantSwitchedOff => "MERCHANT_SWITCHED_OFF",
            Self::LedgerRefused => "LEDGER_REFUSED",
            Self::DebitNotInLedger => "PAYMENT_DEBIT_NOT_IN_LEDGER",
            Self::DebitForAnotherMerchant => "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
            Self::DebitOfAnotherAmount => "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
            Self::DebitOfAnotherFee => "PAYMENT_DEBIT_OF_ANOTHER_FEE",
            Self::EntryNotPostable => ENTRY_NOT_POSTABLE,
            Self::PayoutUnconfirmed => "PAYOUT_UNCONFIRMED",
            Self::PayoutProcessing => "PAYOUT_PROCESSING",
            Self::PayoutNeedsReview => "PAYOUT_NEEDS_REVIEW",
            Self::PayoutNotSent => "PAYOUT_NOT_SENT",
            Self::PayoutClosedWithoutTheBank => "PAYOUT_CLOSED_WITHOUT_THE_BANK",
            Self::PayoutRefused => "PAYOUT_REFUSED",
            Self::PayoutNotSettled => "PAYOUT_NOT_SETTLED",
            Self::PayoutClosedButPaid => "PAYOUT_CLOSED_BUT_PAID",
            Self::NotTried => "NOT_TRIED",
            Self::MerchantNotReconciled => "MERCHANT_NOT_RECONCILED",
            Self::RefundInProgress => "REFUND_IN_PROGRESS",
            Self::MerchantBalanceNegative => "MERCHANT_BALANCE_NEGATIVE",
            Self::MerchantPayoutsStopped => "MERCHANT_PAYOUTS_STOPPED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }

    pub fn of(
        merchant_is_paid: bool,
        last_payout: Option<LastPayout>,
        hold: Option<SettlementHold>,
    ) -> Self {
        Self::of_merchant(merchant_is_paid, MerchantPayouts::Flow, last_payout, hold)
    }

    pub fn of_merchant(
        merchant_is_paid: bool,
        merchant: MerchantPayouts,
        last_payout: Option<LastPayout>,
        hold: Option<SettlementHold>,
    ) -> Self {
        let sent = last_payout.and_then(Self::of_a_payout_that_was_sent);
        if !merchant_is_paid && sent.is_none() {
            return Self::MerchantSwitchedOff;
        }
        match merchant {
            MerchantPayouts::Stopped => return Self::MerchantPayoutsStopped,
            MerchantPayouts::NotReconciled => return Self::MerchantNotReconciled,
            MerchantPayouts::Flow => {}
        }
        if let Some(sent) = sent {
            return sent;
        }
        match (last_payout.map(|last| last.status), hold) {
            (_, Some(hold)) => hold.reason(),
            (Some(PayoutStatus::Refused), None) => Self::PayoutRefused,
            (Some(_), None) => Self::PayoutNotSent,
            (None, None) => Self::NotTried,
        }
    }

    fn of_a_payout_that_was_sent(last: LastPayout) -> Option<Self> {
        if last.bank_silent_since_close {
            return Some(Self::PayoutClosedWithoutTheBank);
        }
        match last.status {
            PayoutStatus::Unconfirmed => Some(Self::PayoutUnconfirmed),
            PayoutStatus::Processing => Some(Self::PayoutProcessing),
            PayoutStatus::NeedsReview => Some(Self::PayoutNeedsReview),
            PayoutStatus::ClosedButPaid => Some(Self::PayoutClosedButPaid),
            status if status.moved_money() => Some(Self::PayoutNotSettled),
            _ => None,
        }
    }
}

pub const ENTRY_NOT_POSTABLE: &str = "ENTRY_NOT_POSTABLE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettlementHold {
    LedgerRefused,
    DebitNotInLedger,
    DebitForAnotherMerchant,
    DebitOfAnotherAmount,
    DebitOfAnotherFee,
    EntryNotPostable,
}

impl SettlementHold {
    pub const ALL: [SettlementHold; 6] = [
        SettlementHold::LedgerRefused,
        SettlementHold::DebitNotInLedger,
        SettlementHold::DebitForAnotherMerchant,
        SettlementHold::DebitOfAnotherAmount,
        SettlementHold::DebitOfAnotherFee,
        SettlementHold::EntryNotPostable,
    ];

    pub fn reason(self) -> UnpaidReason {
        match self {
            Self::LedgerRefused => UnpaidReason::LedgerRefused,
            Self::DebitNotInLedger => UnpaidReason::DebitNotInLedger,
            Self::DebitForAnotherMerchant => UnpaidReason::DebitForAnotherMerchant,
            Self::DebitOfAnotherAmount => UnpaidReason::DebitOfAnotherAmount,
            Self::DebitOfAnotherFee => UnpaidReason::DebitOfAnotherFee,
            Self::EntryNotPostable => UnpaidReason::EntryNotPostable,
        }
    }

    pub fn as_str(self) -> &'static str {
        self.reason().as_str()
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|hold| hold.as_str() == value)
    }

    pub fn of_the_ledger_refusal(error: Option<&str>) -> Self {
        error
            .and_then(Self::parse)
            .filter(|hold| hold.names_the_debit())
            .unwrap_or(Self::LedgerRefused)
    }

    fn names_the_debit(self) -> bool {
        matches!(
            self,
            Self::DebitNotInLedger
                | Self::DebitForAnotherMerchant
                | Self::DebitOfAnotherAmount
                | Self::DebitOfAnotherFee
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpaidPayment {
    pub payment: Payment,
    pub reason: UnpaidReason,
    pub last_payout: Option<(i64, PayoutStatus)>,
    pub payout_prepared: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnpaidOfReason {
    pub reason: UnpaidReason,
    pub payments: i64,
    pub oldest_age_seconds: i64,
    pub most_overdue_seconds: i64,
}

pub fn unpaid_by_reason(
    unpaid: &[UnpaidPayment],
    due: &PayoutsDue,
    now: OffsetDateTime,
) -> Vec<UnpaidOfReason> {
    UnpaidReason::ALL
        .into_iter()
        .map(|reason| {
            let waiting = unpaid
                .iter()
                .filter(|waiting| waiting.reason == reason)
                .map(|waiting| &waiting.payment);
            UnpaidOfReason {
                reason,
                payments: waiting.clone().count() as i64,
                oldest_age_seconds: waiting
                    .clone()
                    .map(|payment| payment.waiting_seconds(now))
                    .max()
                    .unwrap_or_default(),
                most_overdue_seconds: waiting
                    .map(|payment| due.overdue_seconds(payment.paid_at(), now))
                    .max()
                    .unwrap_or_default(),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payout {
    pub id: i64,
    pub public_id: Option<PayoutPublicId>,
    pub attempt: PayoutAttempt,
    pub merchant: MembershipId,
    pub amount: i64,
    pub status: PayoutStatus,
    pub refusal: Option<BankRefusal>,
    pub requested_at: OffsetDateTime,
    pub answered_at: Option<OffsetDateTime>,
    pub acknowledged_at: Option<OffsetDateTime>,
    pub payment_status: PaymentStatus,
    pub last_attempt: bool,
    pub outcome: Option<CloseOutcome>,
}

impl PayoutStatus {
    pub fn unpaid_reason(self) -> Option<UnpaidReason> {
        match self {
            PayoutStatus::Paid
            | PayoutStatus::PaidDespiteRefusal
            | PayoutStatus::ClosedAsPaid
            | PayoutStatus::ClosedButPaid => None,
            PayoutStatus::Unconfirmed => Some(UnpaidReason::PayoutUnconfirmed),
            PayoutStatus::Processing => Some(UnpaidReason::PayoutProcessing),
            PayoutStatus::NeedsReview => Some(UnpaidReason::PayoutNeedsReview),
            PayoutStatus::Refused => Some(UnpaidReason::PayoutRefused),
            PayoutStatus::NotSent | PayoutStatus::ClosedAsNotPaid => {
                Some(UnpaidReason::PayoutNotSent)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
}

impl Period {
    pub fn new(from: Option<OffsetDateTime>, to: Option<OffsetDateTime>) -> Option<Self> {
        match (from, to) {
            (Some(from), Some(to)) if from >= to => None,
            _ => Some(Self { from, to }),
        }
    }
}

pub const PAGE_SIZE: i64 = 50;
pub const LARGEST_PAGE: i64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub before: Option<i64>,
    pub size: i64,
}

impl Page {
    pub fn new(before: Option<i64>, size: Option<i64>) -> Option<Self> {
        let size = size.unwrap_or(PAGE_SIZE);
        ((1..=LARGEST_PAGE).contains(&size) && before.is_none_or(|before| before > 0))
            .then_some(Self { before, size })
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn cut<T>(&self, mut found: Vec<T>, id: impl Fn(&T) -> i64) -> Listed<T> {
        let more = found.len() > usize::try_from(self.size).unwrap_or(usize::MAX);
        found.truncate(usize::try_from(self.size).unwrap_or(usize::MAX));
        let next_before = more.then(|| found.last().map(&id)).flatten();
        Listed {
            items: found,
            next_before,
        }
    }

    pub fn of_every<T>(&self, mut every: Vec<T>, id: impl Fn(&T) -> i64) -> Listed<T> {
        every.retain(|item| self.before.is_none_or(|before| id(item) < before));
        every.sort_unstable_by_key(|item| std::cmp::Reverse(id(item)));
        self.cut(every, id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub next_before: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutMark {
    Batch(uuid::Uuid),
    OfTheOldSender(i64),
}

impl PayoutMark {
    const BATCH: &str = "batch-";

    pub fn parse(text: &str) -> Option<Self> {
        let mark = match text.strip_prefix(Self::BATCH) {
            Some(batch) => batch.parse().ok().map(Self::Batch),
            None => text
                .parse()
                .ok()
                .filter(|payout| *payout > 0)
                .map(Self::OfTheOldSender),
        };
        mark.filter(|mark| mark.to_string() == text)
    }
}

impl fmt::Display for PayoutMark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Batch(batch) => write!(f, "{}{batch}", Self::BATCH),
            Self::OfTheOldSender(payout) => write!(f, "{payout}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutPage {
    pub before: Option<PayoutMark>,
    pub size: i64,
}

impl PayoutPage {
    pub fn new(before: Option<PayoutMark>, size: Option<i64>) -> Option<Self> {
        let size = size.unwrap_or(PAGE_SIZE);
        (1..=LARGEST_PAGE)
            .contains(&size)
            .then_some(Self { before, size })
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn batches_before(&self) -> Option<Option<uuid::Uuid>> {
        match self.before {
            None => Some(None),
            Some(PayoutMark::Batch(batch)) => Some(Some(batch)),
            Some(PayoutMark::OfTheOldSender(_)) => None,
        }
    }

    pub fn of_the_old_sender_before(&self) -> Option<i64> {
        match self.before {
            Some(PayoutMark::OfTheOldSender(payout)) => Some(payout),
            _ => None,
        }
    }

    pub fn room_after(&self, batches: &[BatchPayout]) -> i64 {
        self.one_more() - i64::try_from(batches.len()).unwrap_or(i64::MAX)
    }

    pub fn cut<T>(
        &self,
        batches: Vec<BatchPayout>,
        of_the_old_sender: Vec<T>,
        id: impl Fn(&T) -> i64,
    ) -> PayoutsListed<T> {
        let mut found: Vec<BySender<T>> = batches
            .into_iter()
            .map(BySender::Batch)
            .chain(of_the_old_sender.into_iter().map(BySender::Old))
            .collect();
        let size = usize::try_from(self.size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        found.truncate(size);
        let next_before = more
            .then(|| {
                found.last().map(|last| match last {
                    BySender::Batch(payout) => PayoutMark::Batch(payout.batch.batch_id),
                    BySender::Old(payout) => PayoutMark::OfTheOldSender(id(payout)),
                })
            })
            .flatten();
        PayoutsListed {
            items: found,
            next_before,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BySender<T> {
    Batch(BatchPayout),
    Old(T),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutsListed<T> {
    pub items: Vec<BySender<T>>,
    pub next_before: Option<PayoutMark>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchPayout {
    pub batch: PayoutBatch,
    pub outcome: Option<BatchOutcome>,
    pub concluded_at: Option<OffsetDateTime>,
    pub first_payments: Vec<(i64, Option<PaymentPublicId>)>,
}

impl BatchPayout {
    pub const PAYMENTS_NAMED: i64 = 100;

    pub fn outcome_under(status: PayoutStatus) -> Option<&'static str> {
        match status {
            PayoutStatus::Unconfirmed => Some(BatchOutcome::OPEN),
            PayoutStatus::Paid => Some(BatchOutcome::MOVED),
            PayoutStatus::Refused => Some(BatchOutcome::REFUSED),
            PayoutStatus::NotSent => Some(BatchOutcome::NOT_SENT),
            PayoutStatus::ClosedAsNotPaid => Some(BatchOutcome::CANCELLED),
            PayoutStatus::Processing
            | PayoutStatus::PaidDespiteRefusal
            | PayoutStatus::NeedsReview
            | PayoutStatus::ClosedAsPaid
            | PayoutStatus::ClosedButPaid => None,
        }
    }

    pub fn status(&self) -> PayoutStatus {
        match self.outcome {
            None => PayoutStatus::Unconfirmed,
            Some(BatchOutcome::Moved { .. }) => PayoutStatus::Paid,
            Some(BatchOutcome::Refused { .. }) => PayoutStatus::Refused,
            Some(BatchOutcome::NotSent) => PayoutStatus::NotSent,
            Some(BatchOutcome::Cancelled { .. }) => PayoutStatus::ClosedAsNotPaid,
        }
    }

    pub fn close_outcome(&self) -> Option<CloseOutcome> {
        matches!(self.outcome, Some(BatchOutcome::Cancelled { .. }))
            .then_some(CloseOutcome::BankVoided)
    }

    pub fn request_id(&self) -> String {
        format!("payout-batch-{}", self.batch.batch_id)
    }

    pub fn transaction_number(&self) -> Option<i64> {
        self.outcome.and_then(BatchOutcome::transaction_number)
    }

    pub fn return_number(&self) -> Option<i64> {
        self.outcome.and_then(BatchOutcome::return_number)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedFilter {
    pub merchant: MembershipId,
    pub period: Period,
    pub status: Option<PaymentStatus>,
    pub order_id: Option<OrderId>,
    pub public_id: Option<PaymentPublicId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedPayment {
    pub payment: Payment,
    pub unpaid: Option<UnpaidReason>,
    pub payout_returned: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sales {
    pub count: i64,
    pub sales: i64,
    pub refunds: i64,
    pub fees: i64,
    pub gross_fees: i64,
    pub paid_out: i64,
    pub not_paid_out: i64,
    pub receivable: i64,
    pub payments: i64,
    pub failed: i64,
    pub waiting_for_payout: i64,
    pub timed_payouts: i64,
    pub seconds_to_payout: i64,
}

pub const LONGEST_STATISTICS: Duration = Duration::from_secs(366 * 24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatisticsUnit {
    Day,
    Week,
    Month,
}

impl StatisticsUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "DAY",
            Self::Week => "WEEK",
            Self::Month => "MONTH",
        }
    }

    pub fn field(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Day, Self::Week, Self::Month]
            .into_iter()
            .find(|unit| unit.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeZoneName(String);

impl TimeZoneName {
    pub const LONGEST: usize = 64;

    pub fn parse(value: &str) -> Option<Self> {
        (!value.is_empty()
            && value.len() <= Self::LONGEST
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+')))
        .then(|| Self(value.to_owned()))
    }

    pub fn utc() -> Self {
        Self("UTC".to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bucket {
    pub start: OffsetDateTime,
    pub sales: Sales,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statistics {
    pub buckets: Vec<Bucket>,
    pub total: Sales,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantPayout {
    pub id: i64,
    pub public_id: Option<PayoutPublicId>,
    pub request_id: String,
    pub amount: i64,
    pub account: BankAccount,
    pub status: PayoutStatus,
    pub bank_silent_since_close: bool,
    pub refusal_code: Option<String>,
    pub requested_at: OffsetDateTime,
    pub answered_at: Option<OffsetDateTime>,
    pub payments: Vec<CoveredPayment>,
}

impl MerchantPayout {
    pub fn not_paid_reason(&self) -> Option<UnpaidReason> {
        if self.bank_silent_since_close {
            Some(UnpaidReason::PayoutClosedWithoutTheBank)
        } else {
            self.status.unpaid_reason()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoveredPayment {
    pub id: i64,
    pub public_id: Option<PaymentPublicId>,
    pub attempt: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPayment {
    pub request_id: RequestId,
    pub payer: MembershipId,
    pub merchant: MembershipId,
    pub price: Price,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaidTwice {
    pub payout_id: i64,
    pub request_id: String,
    pub payment_id: i64,
    pub merchant_id: i64,
    pub amount: i64,
}

pub const DEBIT_NOT_CONFIRMED: &str = "The debit of the payer is not confirmed";

pub const CLOSE_NOT_FINISHED: &str =
    "A staff member started to close the payment and the close did not finish";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: i64,
    pub public_id: Option<PaymentPublicId>,
    pub request: NewPayment,
    pub fee_rate: FeeRate,
    pub charge: Charge,
    pub status: PaymentStatus,
    pub requested_at: OffsetDateTime,
    pub approved_at: Option<OffsetDateTime>,
    pub refunded: Refunded,
    pub payout: Option<StartedPayout>,
    pub order_id: Option<OrderId>,
    pub sweep_attempts: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Confirming,
    Retrying,
    InReview,
}

impl Confirmation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirming => "CONFIRMING",
            Self::Retrying => "RETRYING",
            Self::InReview => "IN_REVIEW",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartedPayout {
    pub owed: i64,
    pub offset: i64,
    pub quote: i64,
    pub fee: Option<i64>,
}

impl StartedPayout {
    pub fn of(owed: i64, receivable: i64) -> Self {
        Self {
            owed,
            offset: receivable.clamp(0, owed),
            quote: 0,
            fee: None,
        }
    }

    pub fn quoted(self, quote: i64, fee: i64) -> Self {
        Self {
            quote,
            fee: Some(fee),
            ..self
        }
    }

    pub fn sent(self) -> i64 {
        self.owed - self.offset
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refunded {
    pub amount: i64,
    pub fee: i64,
    pub count: i32,
}

pub fn debit_request_id(payment_id: i64) -> String {
    format!("payment-{payment_id}-decrease")
}

impl Payment {
    pub fn confirmation(&self, review_after_attempts: i32) -> Option<Confirmation> {
        (self.status == PaymentStatus::Requested).then_some(match self.sweep_attempts {
            0 => Confirmation::Confirming,
            attempts if attempts < review_after_attempts => Confirmation::Retrying,
            _ => Confirmation::InReview,
        })
    }

    pub fn refundable(&self) -> i64 {
        self.request.price.amount() - self.refunded.amount
    }

    pub fn payout_due(&self) -> i64 {
        self.charge.payout - (self.refunded.amount - self.refunded.fee)
    }

    pub fn owes_a_payout(&self) -> bool {
        self.payout_due() > 0
    }

    pub fn payout_sent(&self) -> i64 {
        self.payout
            .map_or_else(|| self.payout_due(), StartedPayout::sent)
    }

    pub fn payout_owed(&self) -> i64 {
        self.payout
            .map_or_else(|| self.payout_due(), |payout| payout.owed)
    }

    pub fn payout_offset(&self) -> i64 {
        self.payout.map_or(0, |payout| payout.offset)
    }

    pub fn fee_kept(&self) -> i64 {
        self.charge.fee - self.refunded.fee
    }

    pub fn payout_fee(&self) -> i64 {
        self.payout
            .and_then(|payout| payout.fee)
            .unwrap_or_else(|| self.fee_kept())
    }

    pub fn payout_quote(&self) -> i64 {
        self.payout.map_or(0, |payout| payout.quote)
    }

    pub fn split_refund(&self, amount: i64) -> RefundSplit {
        let price = i128::from(self.request.price.amount());
        let refunded = i128::from(self.refunded.amount + amount);
        let proportional =
            i64::try_from(refunded * i128::from(self.charge.fee) / price).unwrap_or(i64::MAX);
        let least = (amount - self.payout_due()).max(0);
        let most = amount.min(self.fee_kept());
        let fee_back = (proportional - self.refunded.fee).clamp(least, most.max(least));
        RefundSplit {
            amount,
            fee_back,
            merchant_share: amount - fee_back,
        }
    }

    pub fn same_request_as(&self, request: &NewPayment) -> bool {
        self.request == *request
    }

    pub fn debit_request_id(&self) -> String {
        debit_request_id(self.id)
    }

    pub fn payout_entry_request_id(&self) -> String {
        format!("payout-{}", self.id)
    }

    pub fn settlement_id(&self) -> String {
        format!("settlement-{}", self.id)
    }

    pub fn paid_at(&self) -> OffsetDateTime {
        self.approved_at.unwrap_or(self.requested_at)
    }

    pub fn waiting_seconds(&self, now: OffsetDateTime) -> i64 {
        (now - self.paid_at()).whole_seconds().max(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefundSplit {
    pub amount: i64,
    pub fee_back: i64,
    pub merchant_share: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundStatus {
    Requested,
    AwaitingApproval,
    Succeeded,
    Refused,
    NoWalletToReceive,
}

impl RefundStatus {
    pub const ALL: [RefundStatus; 5] = [
        RefundStatus::Requested,
        RefundStatus::AwaitingApproval,
        RefundStatus::Succeeded,
        RefundStatus::Refused,
        RefundStatus::NoWalletToReceive,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "REQUESTED",
            Self::AwaitingApproval => "AWAITING_APPROVAL",
            Self::Succeeded => "SUCCEEDED",
            Self::Refused => "REFUSED",
            Self::NoWalletToReceive => "NO_WALLET_TO_RECEIVE",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    pub fn holds_money(self) -> bool {
        !matches!(self, Self::Refused)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundReason {
    RequestedByCustomer,
    Duplicate,
    Fraudulent,
    MerchantRequest,
}

impl RefundReason {
    pub const ALL: [RefundReason; 4] = [
        RefundReason::RequestedByCustomer,
        RefundReason::Duplicate,
        RefundReason::Fraudulent,
        RefundReason::MerchantRequest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RequestedByCustomer => "REQUESTED_BY_CUSTOMER",
            Self::Duplicate => "DUPLICATE",
            Self::Fraudulent => "FRAUDULENT",
            Self::MerchantRequest => "MERCHANT_REQUEST",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundRefusal {
    PaymentNotPaid,
    PayoutStarted,
    RefundWindowExpired,
    RefundLimitReached,
    OverThePayment,
    RefundableAmountChanged,
    DebitNotInLedger,
    DebitForAnotherMerchant,
    DebitOfAnotherPayer,
    RefundedOtherwise,
    LedgerRefused,
    ClosedByStaff,
    RefundsDisabled,
    EvidenceRequired,
    RefusedByApprover,
}

impl RefundRefusal {
    pub const ALL: [RefundRefusal; 15] = [
        RefundRefusal::PaymentNotPaid,
        RefundRefusal::PayoutStarted,
        RefundRefusal::RefundWindowExpired,
        RefundRefusal::RefundLimitReached,
        RefundRefusal::OverThePayment,
        RefundRefusal::RefundableAmountChanged,
        RefundRefusal::DebitNotInLedger,
        RefundRefusal::DebitForAnotherMerchant,
        RefundRefusal::DebitOfAnotherPayer,
        RefundRefusal::RefundedOtherwise,
        RefundRefusal::LedgerRefused,
        RefundRefusal::ClosedByStaff,
        RefundRefusal::RefundsDisabled,
        RefundRefusal::EvidenceRequired,
        RefundRefusal::RefusedByApprover,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PaymentNotPaid => "PAYMENT_NOT_PAID",
            Self::PayoutStarted => "PAYOUT_STARTED",
            Self::RefundWindowExpired => "REFUND_WINDOW_EXPIRED",
            Self::RefundLimitReached => "REFUND_LIMIT_REACHED",
            Self::OverThePayment => "REFUND_OVER_THE_PAYMENT",
            Self::RefundableAmountChanged => "REFUNDABLE_AMOUNT_CHANGED",
            Self::DebitNotInLedger => "PAYMENT_DEBIT_NOT_IN_LEDGER",
            Self::DebitForAnotherMerchant => "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
            Self::DebitOfAnotherPayer => "PAYMENT_DEBIT_OF_ANOTHER_PAYER",
            Self::RefundedOtherwise => "PAYMENT_REFUNDED_OTHERWISE",
            Self::LedgerRefused => "LEDGER_REFUSED",
            Self::ClosedByStaff => "CLOSED_BY_STAFF",
            Self::RefundsDisabled => "REFUNDS_DISABLED",
            Self::EvidenceRequired => "REFUND_EVIDENCE_REQUIRED",
            Self::RefusedByApprover => "REFUSED_BY_APPROVER",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|refusal| refusal.as_str() == value)
    }

    pub fn of_nothing_recorded(error: Option<&str>) -> Option<Self> {
        match error {
            Some("PAYMENT_DEBIT_NOT_IN_LEDGER") => Some(Self::DebitNotInLedger),
            Some("PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT") => Some(Self::DebitForAnotherMerchant),
            Some("PAYMENT_DEBIT_OF_ANOTHER_PAYER") => Some(Self::DebitOfAnotherPayer),
            Some("REFUND_OVER_THE_PAYMENT" | "REFUND_OVER_THE_FEE") => Some(Self::OverThePayment),
            Some("PAYMENT_REFUNDED_OTHERWISE") => Some(Self::RefundedOtherwise),
            Some("REFUND_VOIDED") => Some(Self::ClosedByStaff),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requester {
    MerchantKey(String),
    Member(String),
    Staff(String),
}

impl Requester {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::MerchantKey(_) => "MERCHANT_KEY",
            Self::Member(_) => "MEMBER",
            Self::Staff(_) => "STAFF",
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::MerchantKey(name) | Self::Member(name) | Self::Staff(name) => name,
        }
    }

    pub fn of(kind: &str, name: String) -> Option<Self> {
        match kind {
            "MERCHANT_KEY" => Some(Self::MerchantKey(name)),
            "MEMBER" => Some(Self::Member(name)),
            "STAFF" => Some(Self::Staff(name)),
            _ => None,
        }
    }

    pub fn is_the_merchant(&self) -> bool {
        matches!(self, Self::MerchantKey(_) | Self::Member(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefundPolicy {
    pub window: Duration,
    pub limit: i32,
}

pub const REFUND_WINDOW_DAYS: u64 = 180;
pub const REFUND_LIMIT: i32 = 20;
const SECONDS_A_DAY: u64 = 86_400;

impl RefundPolicy {
    pub fn of(window_days: u64, limit: i32) -> Option<Self> {
        ((1..=3650).contains(&window_days) && (1..=1000).contains(&limit)).then_some(Self {
            window: Duration::from_secs(window_days * SECONDS_A_DAY),
            limit,
        })
    }
}

impl Default for RefundPolicy {
    fn default() -> Self {
        Self::of(REFUND_WINDOW_DAYS, REFUND_LIMIT).expect("180 days and 20 refunds are a policy")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefundControls {
    pub refunds_enabled: bool,
    pub daily_amount_limit: Option<i64>,
    pub daily_count_limit: Option<i32>,
}

impl Default for RefundControls {
    fn default() -> Self {
        Self {
            refunds_enabled: true,
            daily_amount_limit: None,
            daily_count_limit: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefundUsage {
    pub amount: i64,
    pub count: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalReason {
    DailyAmountLimit,
    DailyCountLimit,
}

impl ApprovalReason {
    pub const ALL: [ApprovalReason; 2] = [
        ApprovalReason::DailyAmountLimit,
        ApprovalReason::DailyCountLimit,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DailyAmountLimit => "DAILY_AMOUNT_LIMIT",
            Self::DailyCountLimit => "DAILY_COUNT_LIMIT",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }
}

impl RefundControls {
    pub fn approval_needed(&self, used: RefundUsage, amount: i64) -> Option<ApprovalReason> {
        if self
            .daily_count_limit
            .is_some_and(|limit| used.count + 1 > i64::from(limit))
        {
            return Some(ApprovalReason::DailyCountLimit);
        }
        if self
            .daily_amount_limit
            .is_some_and(|limit| used.amount + amount > limit)
        {
            return Some(ApprovalReason::DailyAmountLimit);
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundControlChange {
    pub id: i64,
    pub merchant: MembershipId,
    pub before: RefundControls,
    pub controls: RefundControls,
    pub reason: Reason,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Refuse,
}

impl ApprovalDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "APPROVED",
            Self::Refuse => "REFUSED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyScope {
    Checkout,
    Read,
    Refund,
    Webhook,
}

impl KeyScope {
    pub const ALL: [KeyScope; 4] = [
        KeyScope::Checkout,
        KeyScope::Read,
        KeyScope::Refund,
        KeyScope::Webhook,
    ];
    pub const UNASKED: [KeyScope; 3] = [KeyScope::Checkout, KeyScope::Read, KeyScope::Refund];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checkout => "CHECKOUT",
            Self::Read => "READ",
            Self::Refund => "REFUND",
            Self::Webhook => "WEBHOOK",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyHolder {
    pub merchant: MembershipId,
    pub scopes: Vec<KeyScope>,
}

impl KeyHolder {
    pub fn may(&self, scope: KeyScope) -> bool {
        self.scopes.contains(&scope)
    }
}

pub const LONGEST_REFUND_REFERENCE: usize = 200;

pub const NEGATIVE_BALANCE_OVERDUE_AFTER: Duration = Duration::from_secs(7 * SECONDS_A_DAY);

pub const LONGEST_REFUND_MEMO: usize = 500;
pub const LONGEST_IDEMPOTENCY_KEY: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskedRefund {
    pub payment_id: i64,
    pub idempotency_key: String,
    pub amount: Option<i64>,
    pub reason: RefundReason,
    pub memo: Option<String>,
    pub expected_refundable: Option<i64>,
    pub requester: Requester,
    pub reference: Option<String>,
}

impl AskedRefund {
    pub fn same_request_as(&self, refund: &Refund) -> bool {
        self.payment_id == refund.payment_id
            && self.amount == refund.asked_amount
            && self.reason == refund.reason
            && self.memo == refund.memo
            && self.expected_refundable == refund.expected_refundable
            && self.reference == refund.reference
    }

    pub fn decide(
        &self,
        payment: &Payment,
        policy: RefundPolicy,
        controls: RefundControls,
        now: OffsetDateTime,
    ) -> Result<RefundSplit, RefundRefusal> {
        match payment.status {
            PaymentStatus::Paid | PaymentStatus::Settled => {}
            PaymentStatus::Requested | PaymentStatus::Failed => {
                return Err(RefundRefusal::PaymentNotPaid);
            }
        }
        let by_a_merchant = self.requester.is_the_merchant();
        if by_a_merchant && !controls.refunds_enabled {
            return Err(RefundRefusal::RefundsDisabled);
        }
        let past_the_window = now - payment.paid_at() > policy.window;
        let past_the_limit = payment.refunded.count >= policy.limit;
        if by_a_merchant && past_the_window {
            return Err(RefundRefusal::RefundWindowExpired);
        }
        if by_a_merchant && past_the_limit {
            return Err(RefundRefusal::RefundLimitReached);
        }
        if (past_the_window || past_the_limit) && self.reference.is_none() {
            return Err(RefundRefusal::EvidenceRequired);
        }
        if self
            .expected_refundable
            .is_some_and(|expected| expected != payment.refundable())
        {
            return Err(RefundRefusal::RefundableAmountChanged);
        }
        let amount = self.amount.unwrap_or(payment.refundable());
        if amount < 1 || amount > payment.refundable() {
            return Err(RefundRefusal::OverThePayment);
        }
        Ok(payment.split_refund(amount))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refund {
    pub id: i64,
    pub public_id: Option<RefundPublicId>,
    pub payment_id: i64,
    pub payment_public_id: Option<PaymentPublicId>,
    pub merchant: MembershipId,
    pub payer: MembershipId,
    pub idempotency_key: String,
    pub asked_amount: Option<i64>,
    pub expected_refundable: Option<i64>,
    pub split: RefundSplit,
    pub reason: RefundReason,
    pub memo: Option<String>,
    pub requester: Requester,
    pub reference: Option<String>,
    pub status: RefundStatus,
    pub refusal: Option<RefundRefusal>,
    pub approval_reason: Option<ApprovalReason>,
    pub after_payout: bool,
    pub ledger_entry_key: Option<String>,
    pub requested_at: OffsetDateTime,
    pub concluded_at: Option<OffsetDateTime>,
    pub sweep_attempts: i32,
    pub ledger_defect_at: Option<OffsetDateTime>,
    pub order_id: Option<OrderId>,
}

impl Refund {
    pub fn debit_request_id(&self) -> String {
        debit_request_id(self.payment_id)
    }

    pub fn flow_id(&self) -> String {
        format!("refund-{}", self.id)
    }

    pub fn waiting_seconds(&self, now: OffsetDateTime) -> i64 {
        (now - self.requested_at).whole_seconds().max(0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundAsked {
    Taken(Refund),
    Refused(Refund),
    Repeated(Refund),
    KeyReused,
    PaymentNotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefundDispatch {
    pub attempt: i32,
    pub asked_after_payout: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundAttempt {
    Begun(RefundDispatch),
    NotRequested(Box<Refund>),
    SentBeforeTheTurn(Box<Refund>),
}

pub const REFUNDS_SENT_BEFORE_LISTED: i64 = 20;

pub const REFUND_SENT_BEFORE_THE_TURN: &str = "REFUND_SENT_BEFORE_THE_TURN";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundLedgerAnswer {
    Recorded {
        entry_key: String,
        after_payout: bool,
    },
    Refused(RefundRefusal),
    NoWalletToReceive,
    NotPostable,
    NotAnswered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NegativeBalance {
    pub merchant: i64,
    pub owed: i64,
    pub receivable: i64,
    pub since: OffsetDateTime,
    pub overdue: bool,
}

impl NegativeBalance {
    pub fn balance(&self) -> i64 {
        self.owed - self.receivable
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenRefunds {
    pub requested: i64,
    pub oldest_requested_age_seconds: i64,
    pub no_wallet_to_receive: i64,
    pub oldest_no_wallet_age_seconds: i64,
    pub awaiting_approval: i64,
    pub oldest_awaiting_approval_age_seconds: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Debit {
    Succeeded,
    Failed,
    Unconfirmed,
    NotPostable,
}

impl Debit {
    pub fn concludes(self) -> Option<PaymentStatus> {
        match self {
            Debit::Succeeded => Some(PaymentStatus::Paid),
            Debit::Failed => Some(PaymentStatus::Failed),
            Debit::Unconfirmed | Debit::NotPostable => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundVoiding {
    Voided,
    Recorded,
    Unconfirmed,
}

impl RefundVoiding {
    pub fn named(outcome: &str) -> Self {
        match outcome {
            "VOIDED" => Self::Voided,
            "RECORDED" => Self::Recorded,
            _ => Self::Unconfirmed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebitVoiding {
    Voided,
    Failed,
    Applied,
    Unconfirmed,
}

impl DebitVoiding {
    pub fn named(outcome: &str) -> Self {
        match outcome {
            "VOIDED" => Self::Voided,
            "FAILED" => Self::Failed,
            "APPLIED" => Self::Applied,
            _ => Self::Unconfirmed,
        }
    }

    pub fn concludes(self) -> Option<PaymentStatus> {
        match self {
            Self::Voided | Self::Failed => Some(PaymentStatus::Failed),
            Self::Applied => Some(PaymentStatus::Paid),
            Self::Unconfirmed => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Voided => "VOIDED",
            Self::Failed => "FAILED",
            Self::Applied => "APPLIED",
            Self::Unconfirmed => "NOT_CONFIRMED",
        }
    }

    pub fn recorded_as(self) -> &'static str {
        match self {
            Self::Voided => "DEBIT_VOIDED",
            Self::Failed => "DEBIT_FAILED",
            Self::Applied => "DEBIT_APPLIED",
            Self::Unconfirmed => "VOID_NOT_CONFIRMED",
        }
    }

    pub fn voided(self, payment: &Payment) -> Option<String> {
        (self == Self::Voided).then(|| payment.debit_request_id())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedReview {
    pub payment: Payment,
    pub debit: DebitVoiding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Membership {
    pub valid: bool,
    pub corp: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merchant {
    pub id: MembershipId,
    pub fee_rate: FeeRate,
    pub status: MerchantStatus,
}

impl Merchant {
    pub fn switched_on(&self) -> bool {
        self.status == MerchantStatus::Active
    }

    fn terms(&self) -> [(Term, String); 2] {
        [
            (Term::FeeRate, self.fee_rate.basis_points().to_string()),
            (Term::Status, self.status.as_str().to_owned()),
        ]
    }

    pub fn changes_from(&self, before: Option<&Merchant>) -> Vec<TermChange> {
        let before = before.map(Merchant::terms);
        self.terms()
            .into_iter()
            .enumerate()
            .filter_map(|(index, (term, after))| {
                let before = before.as_ref().map(|terms| terms[index].1.clone());
                (before.as_ref() != Some(&after)).then_some(TermChange {
                    term,
                    before,
                    after,
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Term {
    FeeRate,
    Status,
}

impl Term {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FeeRate => "FEE_RATE",
            Self::Status => "STATUS",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::FeeRate, Self::Status]
            .into_iter()
            .find(|term| term.as_str() == value)
    }
}

pub const ENROLLED: &str = "ENROLLED";
pub const ENROLLED_REASON: &str =
    "Admitted as a merchant at the default fee rate of payment-service";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusinessNumber(String);

impl BusinessNumber {
    const DIGITS: usize = 10;
    const GROUPS: (usize, usize, usize) = (3, 2, 5);
    const WEIGHTS: [u32; 9] = [1, 3, 7, 1, 3, 7, 1, 3, 5];

    pub fn parse(value: &str) -> Option<Self> {
        let digits = match value.split('-').collect::<Vec<_>>().as_slice() {
            [whole] => (*whole).to_owned(),
            [office, kind, serial] if (office.len(), kind.len(), serial.len()) == Self::GROUPS => {
                [*office, *kind, *serial].concat()
            }
            _ => return None,
        };
        let numbers = digits
            .chars()
            .map(|digit| digit.is_ascii_digit().then(|| digit.to_digit(10)).flatten())
            .collect::<Option<Vec<_>>>()?;
        let [first_nine @ .., check] = numbers.as_slice() else {
            return None;
        };
        (numbers.len() == Self::DIGITS && Self::check_digit(first_nine) == *check)
            .then_some(Self(digits))
    }

    fn check_digit(first_nine: &[u32]) -> u32 {
        let weighted: u32 = first_nine
            .iter()
            .zip(Self::WEIGHTS)
            .map(|(digit, weight)| digit * weight)
            .sum();
        let carried = first_nine.last().map_or(0, |ninth| ninth * 5 / 10);
        (10 - (weighted + carried) % 10) % 10
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RepresentativeName(String);

impl RepresentativeName {
    pub const LONGEST: usize = 100;

    pub fn parse(value: &str) -> Option<Self> {
        let name = value.trim();
        (!name.is_empty()
            && name.chars().count() <= Self::LONGEST
            && !name.chars().any(char::is_control))
        .then(|| Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RepresentativeName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RepresentativeName(not shown)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmittedBy {
    Member,
    Staff(String),
}

impl AdmittedBy {
    pub fn name(&self) -> &str {
        match self {
            Self::Member => "MEMBER",
            Self::Staff(staff) => staff,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmissionRequest {
    pub merchant: MembershipId,
    pub business_number: BusinessNumber,
    pub representative_name: RepresentativeName,
    pub by: AdmittedBy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub business_number: BusinessNumber,
    pub representative_name: RepresentativeName,
    pub account_registration: i64,
    pub terms_accepted_at: OffsetDateTime,
    pub admitted_by: String,
    pub admitted_at: OffsetDateTime,
}

impl Admission {
    pub fn is_the_one_asked(&self, request: &AdmissionRequest) -> bool {
        self.business_number == request.business_number
            && self.representative_name == request.representative_name
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRefusal {
    UnknownToTheBank,
    Suspended,
    HolderMismatch,
    CompanyAccount,
}

impl AccountRefusal {
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "NO_SUCH_ACCOUNT" => Some(Self::UnknownToTheBank),
            "ACCOUNT_SUSPENDED" => Some(Self::Suspended),
            "HOLDER_MISMATCH" => Some(Self::HolderMismatch),
            "COMPANY_ACCOUNT" => Some(Self::CompanyAccount),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheck {
    Confirmed,
    Refused(AccountRefusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermChange {
    pub term: Term,
    pub before: Option<String>,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedChange {
    pub id: i64,
    pub change: TermChange,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub staff: Option<String>,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantStanding {
    pub merchant: Merchant,
    pub suspension: Option<RecordedChange>,
    pub admission: Admission,
    pub first_payout_account: Option<FirstPayoutAccount>,
    pub new_payout_account_needed: Option<NewPayoutAccountNeeded>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPayoutAccountNeeded {
    pub account: PayoutAccountId,
    pub since: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FirstPayoutAccount {
    Waiting,
    Refused(String),
    Designated,
}

impl FirstPayoutAccount {
    pub fn noted(outcome: Option<&str>, last_answer: Option<String>) -> Option<Self> {
        match (outcome, last_answer) {
            (None, _) => Some(Self::Waiting),
            (Some("DESIGNATED"), _) => Some(Self::Designated),
            (Some("REFUSED"), Some(reason)) => Some(Self::Refused(reason)),
            _ => None,
        }
    }

    pub fn state(&self) -> &'static str {
        match self {
            Self::Waiting => "WAITING",
            Self::Refused(_) => "REFUSED",
            Self::Designated => "DESIGNATED",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Refused(reason) => Some(reason),
            Self::Waiting | Self::Designated => None,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn is_lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

const API_KEY_MARK: &str = "jp_";
const API_KEY_SHOWN: usize = 8;
pub const API_KEY_RANDOM_BYTES: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn from_random(random: [u8; API_KEY_RANDOM_BYTES]) -> Self {
        Self(format!("{API_KEY_MARK}{}", hex(&random)))
    }

    pub fn parse(value: &str) -> Option<Self> {
        value
            .strip_prefix(API_KEY_MARK)
            .is_some_and(|random| is_lower_hex(random, API_KEY_RANDOM_BYTES * 2))
            .then(|| Self(value.to_owned()))
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }

    pub fn prefix(&self) -> &str {
        &self.0[..API_KEY_MARK.len() + API_KEY_SHOWN]
    }

    pub fn digest(&self) -> KeyDigest {
        KeyDigest(Sha256::digest(self.0.as_bytes()).into())
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ApiKey({}…)", self.prefix())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct KeyDigest([u8; 32]);

impl KeyDigest {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for KeyDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeyDigest")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Issued,
    Revoked,
}

impl KeyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Issued => "ISSUED",
            Self::Revoked => "REVOKED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Issued, Self::Revoked]
            .into_iter()
            .find(|action| action.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangedBy {
    Staff(Reason),
    Member,
}

impl ChangedBy {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Staff(_) => "STAFF",
            Self::Member => "MEMBER",
        }
    }

    pub fn reason(&self) -> Option<&Reason> {
        match self {
            Self::Staff(reason) => Some(reason),
            Self::Member => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChange {
    pub id: i64,
    pub key_id: i64,
    pub prefix: String,
    pub action: KeyAction,
    pub changed_by: String,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
    pub service: Option<String>,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedKey {
    pub id: i64,
    pub merchant: MembershipId,
    pub prefix: String,
    pub scopes: Vec<KeyScope>,
    pub created_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

const SESSION_MARK: &str = "cs_";
pub const SESSION_RANDOM_BYTES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionId(String);

impl SessionId {
    pub fn from_random(random: [u8; SESSION_RANDOM_BYTES]) -> Self {
        Self(format!("{SESSION_MARK}{}", hex(&random)))
    }

    pub fn parse(value: &str) -> Option<Self> {
        value
            .strip_prefix(SESSION_MARK)
            .is_some_and(|random| is_lower_hex(random, SESSION_RANDOM_BYTES * 2))
            .then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn request_id(&self) -> RequestId {
        RequestId(self.0.clone())
    }
}

const LONGEST_RETURN_URL: usize = 2048;
const LOCAL_HOSTS: [&str; 2] = ["localhost", "127.0.0.1"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnUrl(String);

impl ReturnUrl {
    pub fn parse(value: &str) -> Option<Self> {
        let readable = value.len() <= LONGEST_RETURN_URL
            && value
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && byte != b'\\');
        let (scheme, rest) = value.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        let addressed = !host.is_empty()
            && !authority.contains('@')
            && port.is_none_or(|port| {
                !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
            });
        let allowed = scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("http") && LOCAL_HOSTS.contains(&host);
        (readable && addressed && allowed).then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderId(String);

impl OrderId {
    pub fn parse(value: &str) -> Option<Self> {
        is_an_id(value).then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub merchant: MembershipId,
    pub order_id: OrderId,
    pub order_name: String,
    pub price: Price,
    pub return_url: ReturnUrl,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutSession {
    pub id: SessionId,
    pub order: NewSession,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub lapsed: bool,
}

impl CheckoutSession {
    pub const LIFETIME: Duration = Duration::from_secs(15 * 60);

    pub fn payment_by(&self, payer: MembershipId) -> NewPayment {
        NewPayment {
            request_id: self.id.request_id(),
            payer,
            merchant: self.order.merchant.clone(),
            price: self.order.price,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Open,
    Paid,
    Failed,
    Expired,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Open => "OPEN",
            SessionStatus::Paid => "PAID",
            SessionStatus::Failed => "FAILED",
            SessionStatus::Expired => "EXPIRED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    pub session: CheckoutSession,
    pub taken_by: Option<Payment>,
}

impl Checkout {
    pub fn payment(&self) -> Option<&Payment> {
        self.taken_by.as_ref().filter(|payment| {
            payment.request.merchant == self.session.order.merchant
                && payment.request.price == self.session.order.price
        })
    }

    pub fn payment_status(&self) -> Option<PaymentStatus> {
        self.payment().map(|payment| payment.status)
    }

    pub fn status(&self) -> SessionStatus {
        match (&self.taken_by, self.payment_status()) {
            (_, Some(PaymentStatus::Paid | PaymentStatus::Settled)) => SessionStatus::Paid,
            (_, Some(PaymentStatus::Requested)) => SessionStatus::Open,
            (_, Some(PaymentStatus::Failed)) | (Some(_), None) => SessionStatus::Failed,
            (None, None) if self.session.lapsed => SessionStatus::Expired,
            (None, None) => SessionStatus::Open,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    InvalidPayer,
    InvalidMerchant,
    MerchantSuspended,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankAccount {
    pub bank_name: String,
    pub account_number: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnWalkPlace {
    pub revision: i64,
    pub after: Option<String>,
    pub until: Option<String>,
    pub incarnation: Option<String>,
}

impl ReturnWalkPlace {
    pub fn is_of_another_ledger(&self, incarnation: Option<&String>) -> bool {
        (self.after.is_some() || self.until.is_some()) && self.incarnation.as_ref() != incarnation
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnsTold {
    pub of_payments: Vec<i64>,
    pub until: String,
    pub next: Option<String>,
    pub incarnation: Option<String>,
}

impl ReturnsTold {
    pub fn place_to_go_on_from(&self) -> (&str, Option<&str>) {
        match &self.next {
            Some(next) => (next, Some(&self.until)),
            None => (&self.until, None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalRead {
    Told(ReturnsTold),
    WentBack(String),
    NotRead(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutAttempt {
    pub payment_id: i64,
    pub attempt: i32,
    pub account: BankAccount,
}

impl PayoutAttempt {
    pub fn request_id(&self) -> String {
        if self.attempt == 1 {
            Self::first_request_id(self.payment_id)
        } else {
            format!("settlement-{}-{}", self.payment_id, self.attempt)
        }
    }

    pub fn first_request_id(payment_id: i64) -> String {
        format!("settlement-{payment_id}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopCause {
    LedgerDoesNotReconcile,
    Staff,
}

impl StopCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LedgerDoesNotReconcile => "LEDGER_DOES_NOT_RECONCILE",
            Self::Staff => "STAFF",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::LedgerDoesNotReconcile, Self::Staff]
            .into_iter()
            .find(|cause| cause.as_str() == value)
    }
}

pub const RECONCILIATION_UNREAD: &str =
    "money-service did not answer the reconciliation of the ledger";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reconciliation {
    pub difference: i64,
    pub unbalanced_entries: i64,
    pub mismatched_wallet_count: i64,
    pub gating_found: bool,
}

impl Reconciliation {
    pub fn balanced(&self) -> bool {
        self.difference == 0
            && self.unbalanced_entries == 0
            && self.mismatched_wallet_count == 0
            && !self.gating_found
    }

    pub fn problem(&self) -> String {
        format!(
            "the ledger does not reconcile: difference {}, unbalancedEntries {}, mismatchedWalletCount {}{}",
            self.difference,
            self.unbalanced_entries,
            self.mismatched_wallet_count,
            if self.gating_found {
                ", result MISMATCH"
            } else {
                ""
            }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Equation {
    Sales,
    Payables,
    OpenPayouts,
    ConfirmedPayouts,
    SettledPayouts,
    Fees,
    Refunds,
    Receivable,
}

impl Equation {
    pub const ALL: [Equation; 8] = [
        Equation::Sales,
        Equation::Payables,
        Equation::OpenPayouts,
        Equation::ConfirmedPayouts,
        Equation::SettledPayouts,
        Equation::Fees,
        Equation::Refunds,
        Equation::Receivable,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sales => "SALES",
            Self::Payables => "PAYABLES",
            Self::OpenPayouts => "OPEN_PAYOUTS",
            Self::ConfirmedPayouts => "CONFIRMED_PAYOUTS",
            Self::SettledPayouts => "SETTLED_PAYOUTS",
            Self::Fees => "FEES",
            Self::Refunds => "REFUNDS",
            Self::Receivable => "RECEIVABLE",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|equation| equation.as_str() == value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MerchantPayments {
    pub sales: i64,
    pub fees: i64,
    pub paid_out: i64,
    pub not_paid_out: i64,
    pub tried_payouts: i64,
    pub requested_payouts: i64,
    pub given_up_payouts: i64,
    pub payouts_out_of_step: i64,
    pub returned_payouts: i64,
    pub returned_payouts_leaving_again: i64,
    pub refunds: i64,
    pub refunded_shares_in_flight: i64,
    pub refunded_shares_unrecorded: i64,
    pub refund_entries: i64,
    pub refund_entries_in_flight: i64,
    pub receivable: i64,
    pub receivable_recorded: i64,
    pub refunded_shares_after_payout_in_flight: i64,
    pub refunded_shares_after_payout_undecided: i64,
    pub offsets_in_flight: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaymentBooks {
    pub up_to: i64,
    pub read_at: Option<OffsetDateTime>,
    pub writes_seen: i64,
    pub merchants: BTreeMap<i64, MerchantPayments>,
    pub fees: i64,
    pub requested_fees: i64,
    pub given_up_fees: i64,
    pub fees_back_in_flight: i64,
    pub fees_back_unrecorded: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MerchantLedger {
    pub payables: i64,
    pub open_payouts: i64,
    pub confirmed_payouts: i64,
    pub refunds: i64,
    pub receivable: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LedgerBooks {
    pub fee_revenue: i64,
    pub merchants: BTreeMap<i64, MerchantLedger>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub merchant: Option<i64>,
    pub equation: Equation,
    pub expected: i64,
    pub in_flight: i64,
    pub found: i64,
    pub given_up: i64,
}

impl Mismatch {
    fn of(
        merchant: Option<i64>,
        equation: Equation,
        expected: i64,
        in_flight: i64,
        found: i64,
    ) -> Option<Self> {
        (found < expected || found > expected + in_flight).then_some(Self {
            merchant,
            equation,
            expected,
            in_flight,
            found,
            given_up: 0,
        })
    }

    fn given_up(self, amount: i64) -> Self {
        Self {
            given_up: amount,
            ..self
        }
    }
}

pub fn mismatches(payments: &PaymentBooks, ledger: &LedgerBooks) -> Vec<Mismatch> {
    let none = MerchantPayments::default();
    let merchants: BTreeSet<i64> = payments
        .merchants
        .keys()
        .chain(ledger.merchants.keys())
        .copied()
        .collect();
    let mut found = Vec::new();
    for merchant in merchants {
        let paid = payments.merchants.get(&merchant).unwrap_or(&none);
        let held = ledger.merchants.get(&merchant).copied().unwrap_or_default();
        let untried = paid.not_paid_out - paid.tried_payouts;
        found.extend(
            [
                Mismatch::of(
                    Some(merchant),
                    Equation::Sales,
                    paid.sales - paid.refunds,
                    0,
                    paid.paid_out + paid.fees + paid.not_paid_out - paid.receivable,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::Payables,
                    paid.paid_out + paid.not_paid_out + paid.refunded_shares_unrecorded
                        - paid.refunded_shares_after_payout_undecided,
                    paid.requested_payouts
                        + paid.refunded_shares_in_flight
                        + paid.refunded_shares_after_payout_undecided
                        + paid.offsets_in_flight,
                    held.payables + held.open_payouts + held.confirmed_payouts,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::Receivable,
                    paid.receivable_recorded,
                    paid.refunded_shares_after_payout_in_flight + paid.offsets_in_flight,
                    held.receivable,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::OpenPayouts,
                    paid.paid_out + paid.tried_payouts,
                    untried + paid.requested_payouts,
                    held.open_payouts + held.confirmed_payouts,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::ConfirmedPayouts,
                    paid.paid_out - paid.returned_payouts,
                    paid.not_paid_out
                        + paid.requested_payouts
                        + paid.returned_payouts_leaving_again,
                    held.confirmed_payouts,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::SettledPayouts,
                    0,
                    0,
                    paid.payouts_out_of_step,
                ),
                Mismatch::of(
                    Some(merchant),
                    Equation::Refunds,
                    paid.refund_entries,
                    paid.refund_entries_in_flight,
                    held.refunds,
                ),
            ]
            .into_iter()
            .flatten()
            .map(|mismatch| match mismatch.equation {
                Equation::Payables | Equation::OpenPayouts | Equation::ConfirmedPayouts => {
                    mismatch.given_up(paid.given_up_payouts)
                }
                _ => mismatch,
            }),
        );
    }
    found.extend(
        Mismatch::of(
            None,
            Equation::Fees,
            payments.fees + payments.fees_back_unrecorded,
            payments.requested_fees + payments.fees_back_in_flight,
            ledger.fee_revenue,
        )
        .map(|mismatch| mismatch.given_up(payments.given_up_fees)),
    );
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMismatch {
    pub id: i64,
    pub mismatch: Mismatch,
    pub first_seen_at: OffsetDateTime,
    pub last_checked_at: OffsetDateTime,
    pub resolved_at: Option<OffsetDateTime>,
}

impl StoredMismatch {
    pub fn holds_payouts(&self) -> bool {
        self.open() && self.mismatch.merchant.is_some()
    }

    pub fn open(&self) -> bool {
        self.resolved_at.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantReconciliation {
    pub checked_at: Option<OffsetDateTime>,
    pub mismatches: Vec<StoredMismatch>,
}

impl MerchantReconciliation {
    pub fn state(&self) -> ReconciliationState {
        if self.checked_at.is_none() {
            ReconciliationState::NotChecked
        } else if self.mismatches.iter().any(StoredMismatch::open) {
            ReconciliationState::NotReconciled
        } else {
            ReconciliationState::Reconciled
        }
    }

    pub fn since(&self) -> Option<OffsetDateTime> {
        self.mismatches
            .iter()
            .filter(|mismatch| mismatch.open())
            .map(|mismatch| mismatch.first_seen_at)
            .min()
    }

    pub fn gauges(&self, now: OffsetDateTime) -> ReconciliationGauges {
        let open = self.mismatches.iter().filter(|mismatch| mismatch.open());
        ReconciliationGauges {
            mismatched_merchants: open
                .clone()
                .filter_map(|mismatch| mismatch.mismatch.merchant)
                .collect::<BTreeSet<_>>()
                .len() as i64,
            oldest_mismatch_age_seconds: open
                .map(|mismatch| (now - mismatch.first_seen_at).whole_seconds().max(0))
                .max()
                .unwrap_or_default(),
            reconciled_at: self.checked_at,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconciliationGauges {
    pub mismatched_merchants: i64,
    pub oldest_mismatch_age_seconds: i64,
    pub reconciled_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconciliationState {
    NotChecked,
    Reconciled,
    NotReconciled,
}

impl ReconciliationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotChecked => "NOT_CHECKED",
            Self::Reconciled => "RECONCILED",
            Self::NotReconciled => "NOT_RECONCILED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconcileEvery(i64);

impl ReconcileEvery {
    pub const SHORTEST_SECONDS: i64 = 60;
    pub const LONGEST_SECONDS: i64 = 86_400;

    pub fn of_seconds(seconds: i64) -> Option<Self> {
        (Self::SHORTEST_SECONDS..=Self::LONGEST_SECONDS)
            .contains(&seconds)
            .then_some(Self(seconds))
    }

    pub fn seconds(self) -> i64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileSchedule {
    pub every: ReconcileEvery,
    pub changed_at: Option<OffsetDateTime>,
    pub checked_at: Option<OffsetDateTime>,
    pub due: bool,
}

impl ReconcileSchedule {
    pub fn due_at(&self) -> Option<OffsetDateTime> {
        self.checked_at
            .map(|checked_at| checked_at + time::Duration::seconds(self.every.seconds()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleChange {
    pub change_id: i64,
    pub every_before: i64,
    pub every_after: i64,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub staff: String,
    pub changed_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    fn batch_payout(batch: u128, outcome: Option<super::BatchOutcome>) -> super::BatchPayout {
        super::BatchPayout {
            batch: super::PayoutBatch {
                batch_id: uuid::Uuid::from_u128(batch),
                merchant: super::MembershipId::parse("9001").unwrap(),
                payout_day: time::Date::MIN,
                amount: 9700,
                payments: 1,
                made_at: time::OffsetDateTime::UNIX_EPOCH,
            },
            outcome,
            concluded_at: None,
            first_payments: Vec::new(),
        }
    }

    #[test]
    fn a_mark_of_a_payout_names_its_sender_and_reads_back_only_as_it_is_written() {
        use super::PayoutMark::{Batch, OfTheOldSender};
        for mark in [
            Batch(uuid::Uuid::from_u128(1)),
            Batch(uuid::Uuid::max()),
            OfTheOldSender(7),
        ] {
            assert_eq!(super::PayoutMark::parse(&mark.to_string()), Some(mark));
        }
        assert_eq!(
            Batch(uuid::Uuid::from_u128(12)).to_string(),
            "batch-00000000-0000-0000-0000-00000000000c"
        );
        assert_eq!(OfTheOldSender(12).to_string(), "12");
        for text in [
            "",
            "0",
            "-1",
            "+1",
            "01",
            " 1",
            "1.0",
            "9223372036854775808",
            "batch-",
            "batch-1",
            "batch-0000000000000000000000000000000c",
            "batch-00000000-0000-0000-0000-00000000000C",
            "Batch-00000000-0000-0000-0000-00000000000c",
            "00000000-0000-0000-0000-00000000000c",
        ] {
            assert_eq!(super::PayoutMark::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_page_of_payouts_reads_the_batches_first_and_marks_where_the_next_begins() {
        use super::PayoutMark::{Batch, OfTheOldSender};
        let id = uuid::Uuid::from_u128;
        let page = |before, size| super::PayoutPage::new(before, Some(size)).unwrap();
        assert!(super::PayoutPage::new(None, Some(0)).is_none());
        assert!(super::PayoutPage::new(None, Some(201)).is_none());
        assert_eq!(super::PayoutPage::new(None, None).unwrap().size, 50);
        assert_eq!(page(None, 2).batches_before(), Some(None));
        assert_eq!(
            page(Some(Batch(id(5))), 2).batches_before(),
            Some(Some(id(5)))
        );
        assert_eq!(page(Some(OfTheOldSender(5)), 2).batches_before(), None);
        assert_eq!(page(Some(Batch(id(5))), 2).of_the_old_sender_before(), None);
        assert_eq!(
            page(Some(OfTheOldSender(5)), 2).of_the_old_sender_before(),
            Some(5)
        );
        let batches = vec![batch_payout(9, None), batch_payout(8, None)];
        assert_eq!(page(None, 2).room_after(&batches), 1);
        assert_eq!(page(None, 2).room_after(&[]), 3);

        let within = page(None, 2).cut(batches.clone(), vec![4_i64], |id| *id);
        assert_eq!(within.items.len(), 2);
        assert_eq!(within.next_before, Some(Batch(id(8))));
        let across = page(None, 3).cut(batches.clone(), vec![4_i64, 3], |id| *id);
        assert_eq!(across.items.len(), 3);
        assert_eq!(across.next_before, Some(OfTheOldSender(4)));
        let whole = page(None, 3).cut(batches, vec![4_i64], |id| *id);
        assert_eq!(whole.items.len(), 3);
        assert_eq!(whole.next_before, None);
    }

    #[test]
    fn a_batch_is_listed_under_the_one_status_it_shows() {
        use super::BatchOutcome::{Cancelled, Moved, NotSent, Refused};
        let moved = |return_number| {
            Some(Moved {
                transaction_number: 101,
                return_number,
            })
        };
        for (outcome, status) in [
            (None, super::PayoutStatus::Unconfirmed),
            (moved(None), super::PayoutStatus::Paid),
            (moved(Some(102)), super::PayoutStatus::Paid),
            (
                Some(Refused {
                    transaction_number: Some(101),
                }),
                super::PayoutStatus::Refused,
            ),
            (
                Some(Cancelled {
                    transaction_number: None,
                }),
                super::PayoutStatus::ClosedAsNotPaid,
            ),
            (Some(NotSent), super::PayoutStatus::NotSent),
        ] {
            let payout = batch_payout(3, outcome);
            assert_eq!(payout.status(), status);
            let name = outcome.map_or(super::BatchOutcome::OPEN, super::BatchOutcome::name);
            for asked in super::PayoutStatus::ALL {
                assert_eq!(
                    super::BatchPayout::outcome_under(asked) == Some(name),
                    asked == status,
                    "{outcome:?} under {asked:?}"
                );
            }
        }
        assert_eq!(batch_payout(3, moved(Some(102))).return_number(), Some(102));
        assert_eq!(
            batch_payout(3, None).request_id(),
            "payout-batch-00000000-0000-0000-0000-000000000003"
        );
    }

    #[test]
    fn a_business_number_is_ten_digits_whose_last_is_the_check_digit_of_the_nine_before() {
        for (first_nine, check) in [("000000001", 5), ("000009001", 2), ("123456789", 1)] {
            for last in 0..10 {
                let number = format!("{first_nine}{last}");
                assert_eq!(
                    super::BusinessNumber::parse(&number).is_some(),
                    last == check,
                    "{number}"
                );
            }
        }
        let grouped = super::BusinessNumber::parse("000-00-90012").unwrap();
        assert_eq!(grouped.as_str(), "0000090012");
        for refused in [
            "",
            "000009001",
            "00000900122",
            "0000-0-90012",
            "000-00-9001-2",
            "000 00 90012",
            " 0000090012",
            "000009001\u{ff12}",
            "\u{0660}000090012",
        ] {
            assert_eq!(super::BusinessNumber::parse(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_representative_name_is_trimmed_and_never_shown_by_debug() {
        let name = super::RepresentativeName::parse("  Kim Representative ").unwrap();
        assert_eq!(name.as_str(), "Kim Representative");
        assert!(!format!("{name:?}").contains("Kim"));
        assert!(super::RepresentativeName::parse(&"k".repeat(100)).is_some());
        for refused in ["", "   ", &"k".repeat(101), "Kim\nRepresentative"] {
            assert_eq!(
                super::RepresentativeName::parse(refused),
                None,
                "{refused:?}"
            );
        }
    }

    use super::*;

    fn charge(basis_points: i64, amount: i64) -> Charge {
        FeeRate::new(basis_points)
            .unwrap()
            .charge(Price::new(amount).unwrap())
    }

    #[test]
    fn every_hold_is_one_the_ledger_gave_and_a_hold_for_the_bank_account_of_before_is_read_as_none()
    {
        for of_before in ["NO_BANK_ACCOUNT", "BANK_ACCOUNT_NOT_VALID"] {
            assert_eq!(SettlementHold::parse(of_before), None);
            assert_eq!(UnpaidReason::parse(of_before), None);
        }
        let from_the_ledger: Vec<&str> = SettlementHold::ALL
            .into_iter()
            .map(SettlementHold::as_str)
            .collect();

        assert_eq!(
            from_the_ledger,
            [
                "LEDGER_REFUSED",
                "PAYMENT_DEBIT_NOT_IN_LEDGER",
                "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
                "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
                "PAYMENT_DEBIT_OF_ANOTHER_FEE",
                "ENTRY_NOT_POSTABLE"
            ]
        );
    }

    #[test]
    fn a_refusal_of_the_ledger_that_names_the_debit_holds_the_payment_for_what_differs() {
        for (error, reason) in [
            (
                Some("PAYMENT_DEBIT_NOT_IN_LEDGER"),
                "PAYMENT_DEBIT_NOT_IN_LEDGER",
            ),
            (
                Some("PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT"),
                "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
            ),
            (
                Some("PAYMENT_DEBIT_OF_ANOTHER_AMOUNT"),
                "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
            ),
            (
                Some("PAYMENT_DEBIT_OF_ANOTHER_FEE"),
                "PAYMENT_DEBIT_OF_ANOTHER_FEE",
            ),
            (Some("PAYOUT_RECORDED_OTHERWISE"), "LEDGER_REFUSED"),
            (Some("NO_BANK_ACCOUNT"), "LEDGER_REFUSED"),
            (Some("BANK_ACCOUNT_NOT_VALID"), "LEDGER_REFUSED"),
            (None, "LEDGER_REFUSED"),
        ] {
            let hold = SettlementHold::of_the_ledger_refusal(error);
            assert_eq!(hold.as_str(), reason, "{error:?}");
            assert_eq!(SettlementHold::parse(reason), Some(hold));
            assert_eq!(
                UnpaidReason::of(true, None, Some(hold)).as_str(),
                reason,
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_paid_payment_waits_for_one_reason_a_payout_that_was_sent_before_a_merchant_that_is_not_paid_then_its_last_payout_then_its_hold()
     {
        use PayoutStatus::{
            ClosedAsNotPaid, ClosedAsPaid, ClosedButPaid, NeedsReview, NotSent, Paid,
            PaidDespiteRefusal, Processing, Refused, Unconfirmed,
        };
        use SettlementHold::{EntryNotPostable, LedgerRefused};
        for (merchant_is_paid, last_payout, hold, reason) in [
            (
                false,
                Some(Unconfirmed),
                Some(LedgerRefused),
                "PAYOUT_UNCONFIRMED",
            ),
            (false, Some(Refused), None, "MERCHANT_SWITCHED_OFF"),
            (false, None, None, "MERCHANT_SWITCHED_OFF"),
            (
                true,
                Some(Unconfirmed),
                Some(LedgerRefused),
                "PAYOUT_UNCONFIRMED",
            ),
            (true, Some(Paid), None, "PAYOUT_NOT_SETTLED"),
            (
                true,
                Some(PaidDespiteRefusal),
                Some(LedgerRefused),
                "PAYOUT_NOT_SETTLED",
            ),
            (true, Some(ClosedAsPaid), None, "PAYOUT_NOT_SETTLED"),
            (
                true,
                Some(Processing),
                Some(LedgerRefused),
                "PAYOUT_PROCESSING",
            ),
            (true, Some(NeedsReview), None, "PAYOUT_NEEDS_REVIEW"),
            (false, Some(NeedsReview), None, "PAYOUT_NEEDS_REVIEW"),
            (true, Some(NotSent), None, "PAYOUT_NOT_SENT"),
            (true, Some(ClosedAsNotPaid), None, "PAYOUT_NOT_SENT"),
            (true, Some(ClosedButPaid), None, "PAYOUT_CLOSED_BUT_PAID"),
            (
                true,
                Some(ClosedButPaid),
                Some(LedgerRefused),
                "PAYOUT_CLOSED_BUT_PAID",
            ),
            (true, Some(NotSent), Some(LedgerRefused), "LEDGER_REFUSED"),
            (
                true,
                Some(Refused),
                Some(EntryNotPostable),
                "ENTRY_NOT_POSTABLE",
            ),
            (true, Some(Refused), Some(LedgerRefused), "LEDGER_REFUSED"),
            (true, None, Some(EntryNotPostable), "ENTRY_NOT_POSTABLE"),
            (true, None, Some(LedgerRefused), "LEDGER_REFUSED"),
            (true, Some(Refused), None, "PAYOUT_REFUSED"),
            (true, None, None, "NOT_TRIED"),
        ] {
            assert_eq!(
                UnpaidReason::of(merchant_is_paid, last_payout.map(LastPayout::from), hold)
                    .as_str(),
                reason
            );
        }
    }

    #[test]
    fn a_payout_closed_as_not_paid_makes_way_for_a_new_attempt_only_once_the_bank_answered_for_it()
    {
        let silent = LastPayout {
            status: PayoutStatus::ClosedAsNotPaid,
            bank_silent_since_close: true,
        };
        assert!(!silent.allows_a_new_attempt());
        assert!(LastPayout::from(PayoutStatus::ClosedAsNotPaid).allows_a_new_attempt());
        assert!(LastPayout::from(PayoutStatus::NotSent).allows_a_new_attempt());
        assert!(!LastPayout::from(PayoutStatus::NeedsReview).allows_a_new_attempt());
        for hold in [None, Some(SettlementHold::LedgerRefused)] {
            assert_eq!(
                UnpaidReason::of(true, Some(silent), hold).as_str(),
                "PAYOUT_CLOSED_WITHOUT_THE_BANK"
            );
        }
        assert_eq!(
            UnpaidReason::of(false, Some(silent), None).as_str(),
            "PAYOUT_CLOSED_WITHOUT_THE_BANK"
        );
    }

    #[test]
    fn only_a_payout_the_bank_never_received_or_refused_without_moving_money_makes_way_for_a_new_attempt()
     {
        let allowing: Vec<&str> = PayoutStatus::ALL
            .into_iter()
            .filter(|status| status.allows_a_new_attempt())
            .map(PayoutStatus::as_str)
            .collect();
        let open: Vec<&str> = PayoutStatus::ALL
            .into_iter()
            .filter(|status| status.open())
            .map(PayoutStatus::as_str)
            .collect();

        assert_eq!(allowing, ["NOT_SENT", "REFUSED", "CLOSED_AS_NOT_PAID"]);
        assert_eq!(open, ["UNCONFIRMED", "PROCESSING", "NEEDS_REVIEW"]);
        assert!(
            PayoutStatus::ALL
                .into_iter()
                .all(|status| !(status.moved_money() && status.allows_a_new_attempt()))
        );
    }

    #[test]
    fn a_page_holds_1_to_200_rows_before_a_positive_id_and_names_the_next_only_when_more_were_found()
     {
        assert_eq!(
            Page::new(None, None),
            Some(Page {
                before: None,
                size: 50
            })
        );
        for (before, size) in [(None, Some(0)), (None, Some(201)), (Some(0), None)] {
            assert_eq!(Page::new(before, size), None, "{before:?} {size:?}");
        }
        let page = Page::new(Some(9), Some(2)).unwrap();
        assert_eq!(page.one_more(), 3);
        assert_eq!(
            page.cut(vec![8, 7, 6], |id| *id),
            Listed {
                items: vec![8, 7],
                next_before: Some(7)
            }
        );
        assert_eq!(
            page.cut(vec![8, 7], |id| *id),
            Listed {
                items: vec![8, 7],
                next_before: None
            }
        );
        assert_eq!(
            page.cut(Vec::<i64>::new(), |id| *id),
            Listed {
                items: vec![],
                next_before: None
            }
        );
    }

    #[test]
    fn each_answer_of_the_bank_names_the_state_of_the_payout_or_leaves_it() {
        let refusal = BankRefusal {
            code: "HOLDER_MISMATCH".to_owned(),
            message: "The holder differs".to_owned(),
        };
        for (answer, status) in [
            (BankAnswer::Landed, Some("PAID")),
            (
                BankAnswer::LandedDespiteRefusal(refusal.clone()),
                Some("PAID_DESPITE_REFUSAL"),
            ),
            (BankAnswer::Refused(refusal.clone()), Some("REFUSED")),
            (BankAnswer::StillProcessing, Some("PROCESSING")),
            (BankAnswer::NeverReceived, Some("NOT_SENT")),
            (BankAnswer::NoTransfer, None),
            (BankAnswer::NotAnswered, None),
        ] {
            assert_eq!(
                answer.status().map(PayoutStatus::as_str),
                status,
                "{answer:?}"
            );
        }
    }

    #[test]
    fn a_period_starts_before_it_ends_and_may_be_open_at_either_end() {
        let at = OffsetDateTime::UNIX_EPOCH;
        let later = at + Duration::from_secs(1);
        assert!(Period::new(Some(at), Some(later)).is_some());
        assert!(Period::new(None, Some(at)).is_some());
        assert!(Period::new(Some(at), None).is_some());
        assert!(Period::new(Some(at), Some(at)).is_none());
        assert!(Period::new(Some(later), Some(at)).is_none());
    }

    #[test]
    fn a_payout_that_did_not_pay_names_the_reason_of_its_payment() {
        for (status, reason) in [
            (PayoutStatus::Paid, None),
            (PayoutStatus::PaidDespiteRefusal, None),
            (PayoutStatus::ClosedAsPaid, None),
            (PayoutStatus::ClosedButPaid, None),
            (PayoutStatus::Unconfirmed, Some("PAYOUT_UNCONFIRMED")),
            (PayoutStatus::Processing, Some("PAYOUT_PROCESSING")),
            (PayoutStatus::NeedsReview, Some("PAYOUT_NEEDS_REVIEW")),
            (PayoutStatus::Refused, Some("PAYOUT_REFUSED")),
            (PayoutStatus::NotSent, Some("PAYOUT_NOT_SENT")),
            (PayoutStatus::ClosedAsNotPaid, Some("PAYOUT_NOT_SENT")),
        ] {
            assert_eq!(
                status.unpaid_reason().map(UnpaidReason::as_str),
                reason,
                "{status:?}"
            );
        }
    }

    #[test]
    fn rounds_the_fee_down_to_a_whole_won_and_pays_the_merchant_the_rest() {
        for (basis_points, amount, fee, payout) in [
            (300, 1, 0, 1),
            (300, 33, 0, 33),
            (300, 34, 1, 33),
            (300, 999, 29, 970),
            (300, 1000, 30, 970),
            (250, 3000, 75, 2925),
            (1, 9999, 0, 9999),
            (1, 10000, 1, 9999),
            (300, 10_000_000, 300_000, 9_700_000),
            (0, 10_000_000, 0, 10_000_000),
            (10000, 10_000_000, 10_000_000, 0),
            (9999, 1, 0, 1),
        ] {
            assert_eq!(
                charge(basis_points, amount),
                Charge { fee, payout },
                "{basis_points} {amount}"
            );
        }
    }

    #[test]
    fn fee_and_payout_always_add_up_to_the_amount() {
        for basis_points in [0, 1, 7, 250, 300, 333, 9999, 10000] {
            for amount in 1..=20_000 {
                let charge = charge(basis_points, amount);
                assert_eq!(charge.fee + charge.payout, amount);
                assert!((0..=amount).contains(&charge.fee));
            }
        }
    }

    #[test]
    fn does_not_overflow_at_the_largest_amount() {
        assert_eq!(
            charge(10000, i64::MAX),
            Charge {
                fee: i64::MAX,
                payout: 0
            }
        );
    }

    #[test]
    fn refuses_a_rate_below_zero_or_above_one_hundred_percent() {
        for refused in [
            -1,
            10001,
            i64::from(i32::MIN),
            i64::from(i32::MAX),
            i64::MIN,
        ] {
            assert_eq!(FeeRate::new(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_price_is_a_positive_amount() {
        assert_eq!(Price::new(1).map(Price::amount), Some(1));
        for refused in [0, -1, i64::MIN] {
            assert_eq!(Price::new(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_request_id_is_1_to_64_letters_digits_dashes_or_underscores() {
        assert!(RequestId::parse("a-Z_9").is_some());
        assert!(RequestId::parse(&"x".repeat(64)).is_some());
        for unusable in ["", "has spaces", "é", &"x".repeat(65)] {
            assert_eq!(RequestId::parse(unusable), None, "{unusable}");
        }
    }

    fn session(lapsed: bool) -> CheckoutSession {
        CheckoutSession {
            id: SessionId::from_random([7; SESSION_RANDOM_BYTES]),
            order: NewSession {
                merchant: MembershipId::parse("9").unwrap(),
                order_id: OrderId::parse("order-1").unwrap(),
                order_name: "Coffee".into(),
                price: Price::new(3000).unwrap(),
                return_url: ReturnUrl::parse("https://shop.example/done").unwrap(),
            },
            created_at: OffsetDateTime::UNIX_EPOCH,
            expires_at: OffsetDateTime::UNIX_EPOCH + CheckoutSession::LIFETIME,
            lapsed,
        }
    }

    fn taken(session: &CheckoutSession, status: PaymentStatus) -> Payment {
        Payment {
            id: 1,
            public_id: None,
            request: session.payment_by(MembershipId::parse("7").unwrap()),
            fee_rate: FeeRate::new(300).unwrap(),
            charge: Charge {
                fee: 90,
                payout: 2910,
            },
            status,
            requested_at: OffsetDateTime::UNIX_EPOCH,
            approved_at: None,
            refunded: Refunded::default(),
            payout: None,
            order_id: Some(session.order.order_id.clone()),
            sweep_attempts: 0,
        }
    }

    #[test]
    fn a_key_is_a_mark_and_32_random_bytes_and_prints_only_its_prefix() {
        let key = ApiKey::from_random([0xab; API_KEY_RANDOM_BYTES]);

        assert_eq!(key.reveal().len(), 3 + 64);
        assert_eq!(key.prefix(), "jp_abababab");
        assert_eq!(ApiKey::parse(key.reveal()), Some(key.clone()));
        assert_eq!(format!("{key:?}"), "ApiKey(jp_abababab…)");
        assert_eq!(format!("{:?}", key.digest()), "KeyDigest");
        assert_eq!(key.digest(), key.digest());
        assert_ne!(
            key.digest(),
            ApiKey::from_random([0xac; API_KEY_RANDOM_BYTES]).digest()
        );
        for malformed in [
            "",
            "jp_",
            &key.reveal()[..66],
            &key.reveal().to_uppercase(),
            &key.reveal().replace("jp_", "cs_"),
        ] {
            assert_eq!(ApiKey::parse(malformed), None, "{malformed}");
        }
    }

    #[test]
    fn a_session_pays_its_merchant_its_price_under_its_own_id() {
        let session = session(false);

        let payment = session.payment_by(MembershipId::parse("7").unwrap());

        assert_eq!(payment.request_id.as_str(), session.id.as_str());
        assert_eq!(session.id.as_str().len(), 3 + 32);
        assert_eq!(
            SessionId::parse(session.id.as_str()),
            Some(session.id.clone())
        );
        assert_eq!(SessionId::parse("cs_07"), None);
        assert_eq!(payment.merchant, session.order.merchant);
        assert_eq!(payment.price, session.order.price);
    }

    #[test]
    fn a_session_reads_its_status_from_the_payment_that_took_its_id() {
        let status = |lapsed, payment: Option<PaymentStatus>| {
            let session = session(lapsed);
            let taken_by = payment.map(|status| taken(&session, status));
            Checkout { session, taken_by }.status()
        };
        for lapsed in [false, true] {
            assert_eq!(
                status(lapsed, Some(PaymentStatus::Paid)),
                SessionStatus::Paid
            );
            assert_eq!(
                status(lapsed, Some(PaymentStatus::Settled)),
                SessionStatus::Paid
            );
            assert_eq!(
                status(lapsed, Some(PaymentStatus::Failed)),
                SessionStatus::Failed
            );
            assert_eq!(
                status(lapsed, Some(PaymentStatus::Requested)),
                SessionStatus::Open
            );
        }
        assert_eq!(status(false, None), SessionStatus::Open);
        assert_eq!(status(true, None), SessionStatus::Expired);
    }

    #[test]
    fn a_payment_to_another_merchant_or_of_another_price_does_not_pay_a_session() {
        let session = session(false);
        let mut elsewhere = taken(&session, PaymentStatus::Paid);
        elsewhere.request.merchant = MembershipId::parse("10").unwrap();
        let mut cheaper = taken(&session, PaymentStatus::Paid);
        cheaper.request.price = Price::new(1).unwrap();

        for other in [elsewhere, cheaper] {
            let checkout = Checkout {
                session: session.clone(),
                taken_by: Some(other),
            };
            assert_eq!(checkout.status(), SessionStatus::Failed);
            assert_eq!(checkout.payment(), None);
        }
    }

    #[test]
    fn a_return_url_is_https_or_plain_http_on_this_machine() {
        for taken in [
            "https://shop.example",
            "https://shop.example:8443/orders/7?paid=1#top",
            "HTTPS://SHOP.EXAMPLE/done?next=http://other.example",
            "http://localhost",
            "http://localhost:5173/done",
            "http://127.0.0.1:3000/done",
        ] {
            assert_eq!(ReturnUrl::parse(taken).unwrap().as_str(), taken);
        }
        for refused in [
            "",
            "shop.example/done",
            "/done",
            "//shop.example/done",
            "http://shop.example/done",
            "http://localhost.shop.example",
            "http://localhost@shop.example",
            "http://127.0.0.1.shop.example",
            "http://localhost:5173@shop.example",
            "http://localhost:/done",
            "http://[::1]/done",
            "https://",
            "https:///done",
            "https://:443/done",
            "https://user@shop.example",
            "https://shop.example\\@other.example",
            "https://shop.example/a b",
            "https://shop.example/\n",
            "https://shop.example/caf\u{e9}",
            "javascript:alert(1)",
            "data://text/html,x",
        ] {
            assert_eq!(ReturnUrl::parse(refused), None, "{refused}");
        }
        assert!(ReturnUrl::parse(&format!("https://a/{}", "a".repeat(2038))).is_some());
        assert_eq!(
            ReturnUrl::parse(&format!("https://a/{}", "a".repeat(2039))),
            None
        );
    }

    #[test]
    fn a_change_of_a_merchant_names_each_term_whose_value_differs_and_every_term_of_a_new_one() {
        let merchant = |basis_points, status| Merchant {
            id: MembershipId::parse("9").unwrap(),
            fee_rate: FeeRate::new(basis_points).unwrap(),
            status,
        };
        let change = |term, before: Option<&str>, after: &str| TermChange {
            term,
            before: before.map(str::to_owned),
            after: after.to_owned(),
        };
        let active = merchant(300, MerchantStatus::Active);

        assert_eq!(
            active.changes_from(None),
            [
                change(Term::FeeRate, None, "300"),
                change(Term::Status, None, "ACTIVE")
            ]
        );
        assert_eq!(active.changes_from(Some(&active)), []);
        assert_eq!(
            merchant(250, MerchantStatus::Active).changes_from(Some(&active)),
            [change(Term::FeeRate, Some("300"), "250")]
        );
        assert_eq!(
            merchant(250, MerchantStatus::Suspended).changes_from(Some(&active)),
            [
                change(Term::FeeRate, Some("300"), "250"),
                change(Term::Status, Some("ACTIVE"), "SUSPENDED")
            ]
        );
        for term in [Term::FeeRate, Term::Status] {
            assert_eq!(Term::parse(term.as_str()), Some(term));
        }
    }

    #[test]
    fn a_membership_id_is_1_to_18_digits() {
        assert_eq!(MembershipId::parse("007").unwrap().number(), 7);
        for not_a_number in ["", "-1", "1.0", "not-a-number", "1234567890123456789", "١"] {
            assert_eq!(MembershipId::parse(not_a_number), None, "{not_a_number}");
        }
    }

    #[test]
    fn writes_and_reads_every_status_by_its_stored_name() {
        for status in PaymentStatus::ALL {
            assert_eq!(PaymentStatus::parse(status.as_str()), Some(status));
        }
        for status in [MerchantStatus::Active, MerchantStatus::Suspended] {
            assert_eq!(MerchantStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(PaymentStatus::parse("ADDED_IN_A_LATER_VERSION"), None);
        assert_eq!(MerchantStatus::parse("active"), None);
    }

    #[test]
    fn a_debit_concludes_a_payment_only_when_money_service_answered_it() {
        assert_eq!(Debit::Succeeded.concludes(), Some(PaymentStatus::Paid));
        assert_eq!(Debit::Failed.concludes(), Some(PaymentStatus::Failed));
        assert_eq!(Debit::Unconfirmed.concludes(), None);
    }

    #[test]
    fn names_the_debit_and_each_payout_attempt_after_the_payment() {
        let account = BankAccount {
            bank_name: "jaybank".into(),
            account_number: "100-1".into(),
        };
        let attempt = |attempt| PayoutAttempt {
            payment_id: 7,
            attempt,
            account: account.clone(),
        };
        assert_eq!(attempt(1).request_id(), "settlement-7");
        assert_eq!(attempt(2).request_id(), "settlement-7-2");
    }

    #[test]
    fn a_ledger_reconciles_only_when_every_count_is_zero() {
        let reconciliation =
            |difference, unbalanced_entries, mismatched_wallet_count| Reconciliation {
                difference,
                unbalanced_entries,
                mismatched_wallet_count,
                gating_found: false,
            };
        assert!(reconciliation(0, 0, 0).balanced());
        let found = Reconciliation {
            gating_found: true,
            ..reconciliation(0, 0, 0)
        };
        assert!(!found.balanced());
        assert_eq!(
            found.problem(),
            "the ledger does not reconcile: difference 0, unbalancedEntries 0, mismatchedWalletCount 0, result MISMATCH"
        );
        for off in [
            reconciliation(-500, 0, 0),
            reconciliation(0, 1, 0),
            reconciliation(0, 0, 2),
        ] {
            assert!(!off.balanced(), "{off:?}");
        }
        assert_eq!(
            reconciliation(-500, 0, 0).problem(),
            "the ledger does not reconcile: difference -500, unbalancedEntries 0, mismatchedWalletCount 0"
        );
    }

    fn settled_books() -> (PaymentBooks, LedgerBooks) {
        let payments = PaymentBooks {
            up_to: 9,
            read_at: None,
            writes_seen: 0,
            merchants: BTreeMap::from([(
                7,
                MerchantPayments {
                    sales: 6000,
                    fees: 180,
                    paid_out: 970,
                    not_paid_out: 4850,
                    tried_payouts: 1940,
                    requested_payouts: 0,
                    payouts_out_of_step: 0,
                    returned_payouts: 0,
                    ..MerchantPayments::default()
                },
            )]),
            fees: 180,
            requested_fees: 0,
            given_up_fees: 0,
            fees_back_in_flight: 0,
            fees_back_unrecorded: 0,
        };
        let ledger = LedgerBooks {
            fee_revenue: 180,
            merchants: BTreeMap::from([(
                7,
                MerchantLedger {
                    payables: 2910,
                    open_payouts: 1940,
                    confirmed_payouts: 970,
                    refunds: 0,
                    receivable: 0,
                },
            )]),
        };
        (payments, ledger)
    }

    fn broken(
        change: impl FnOnce(&mut PaymentBooks, &mut LedgerBooks),
    ) -> Vec<(Option<i64>, &'static str, i64, i64, i64)> {
        let (mut payments, mut ledger) = settled_books();
        change(&mut payments, &mut ledger);
        mismatches(&payments, &ledger)
            .into_iter()
            .map(|found| {
                (
                    found.merchant,
                    found.equation.as_str(),
                    found.expected,
                    found.in_flight,
                    found.found,
                )
            })
            .collect()
    }

    #[test]
    fn books_that_agree_have_no_mismatch() {
        assert_eq!(broken(|_, _| {}), []);
    }

    #[test]
    fn sales_that_are_not_the_payouts_and_the_fees_are_a_mismatch_of_sales() {
        assert_eq!(
            broken(|payments, _| payments.merchants.get_mut(&7).unwrap().sales += 1),
            [(Some(7), "SALES", 6001, 0, 6000)]
        );
    }

    #[test]
    fn payables_the_paid_payments_do_not_explain_are_a_mismatch_of_payables() {
        assert_eq!(
            broken(|_, ledger| ledger.merchants.get_mut(&7).unwrap().payables -= 5),
            [(Some(7), "PAYABLES", 5820, 0, 5815)]
        );
        assert_eq!(
            broken(|_, ledger| {
                ledger.merchants.insert(
                    8,
                    MerchantLedger {
                        payables: 10,
                        ..MerchantLedger::default()
                    },
                );
            }),
            [(Some(8), "PAYABLES", 0, 0, 10)]
        );
    }

    #[test]
    fn a_payout_in_the_clearing_that_no_attempt_explains_is_a_mismatch_of_open_payouts() {
        assert_eq!(
            broken(|_, ledger| {
                let merchant = ledger.merchants.get_mut(&7).unwrap();
                merchant.payables -= 2910;
                merchant.open_payouts += 2910;
                merchant.open_payouts += 1;
                merchant.payables -= 1;
            }),
            [(Some(7), "OPEN_PAYOUTS", 2910, 2910, 5821)]
        );
        assert_eq!(
            broken(|_, ledger| {
                let merchant = ledger.merchants.get_mut(&7).unwrap();
                merchant.open_payouts -= 1940;
                merchant.payables += 1940;
            }),
            [(Some(7), "OPEN_PAYOUTS", 2910, 2910, 970)]
        );
    }

    #[test]
    fn a_confirmed_payout_of_no_settled_payment_is_a_mismatch_of_confirmed_payouts() {
        assert_eq!(
            broken(|_, ledger| {
                let merchant = ledger.merchants.get_mut(&7).unwrap();
                merchant.confirmed_payouts -= 970;
                merchant.open_payouts += 970;
            }),
            [(Some(7), "CONFIRMED_PAYOUTS", 970, 4850, 0)]
        );
    }

    #[test]
    fn a_returned_payout_the_ledger_confirmed_again_is_a_mismatch_unless_a_batch_sends_it_again() {
        let sent_again = |leaving_again: i64| {
            let payments = PaymentBooks {
                merchants: BTreeMap::from([(
                    7,
                    MerchantPayments {
                        sales: 1000,
                        fees: 30,
                        paid_out: 970,
                        returned_payouts: 970,
                        returned_payouts_leaving_again: leaving_again,
                        ..MerchantPayments::default()
                    },
                )]),
                fees: 30,
                ..PaymentBooks::default()
            };
            let ledger = LedgerBooks {
                fee_revenue: 30,
                merchants: BTreeMap::from([(
                    7,
                    MerchantLedger {
                        confirmed_payouts: 970,
                        ..MerchantLedger::default()
                    },
                )]),
            };
            mismatches(&payments, &ledger)
                .into_iter()
                .map(|found| (found.equation.as_str(), found.expected, found.found))
                .collect::<Vec<_>>()
        };

        assert_eq!(sent_again(0), [("CONFIRMED_PAYOUTS", 0, 970)]);
        assert_eq!(sent_again(970), []);
    }

    #[test]
    fn a_settled_payment_without_one_paid_payout_is_a_mismatch_of_settled_payouts() {
        assert_eq!(
            broken(|payments, _| {
                payments.merchants.get_mut(&7).unwrap().payouts_out_of_step = 2;
            }),
            [(Some(7), "SETTLED_PAYOUTS", 0, 0, 2)]
        );
    }

    #[test]
    fn a_fee_revenue_that_is_not_the_fees_of_the_paid_payments_is_a_mismatch_of_fees() {
        assert_eq!(
            broken(|_, ledger| ledger.fee_revenue += 3),
            [(None, "FEES", 180, 0, 183)]
        );
    }

    #[test]
    fn a_refund_lowers_the_sales_the_payables_and_the_fees_and_is_one_entry_of_the_ledger() {
        let refunded = |ledger_refunds: i64| {
            broken(|payments, ledger| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.not_paid_out -= 970;
                merchant.fees -= 30;
                merchant.refund_entries = 1;
                payments.fees -= 30;
                let held = ledger.merchants.get_mut(&7).unwrap();
                held.payables -= 970;
                held.refunds = ledger_refunds;
                ledger.fee_revenue -= 30;
            })
        };
        assert_eq!(refunded(1), []);
        assert_eq!(refunded(2), [(Some(7), "REFUNDS", 1, 0, 2)]);
        assert_eq!(
            broken(|payments, _| payments.merchants.get_mut(&7).unwrap().refunds = 1),
            [(Some(7), "SALES", 5999, 0, 6000)]
        );
    }

    #[test]
    fn a_refund_that_waits_for_a_wallet_is_not_in_the_ledger() {
        assert_eq!(
            broken(|payments, _| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.not_paid_out -= 970;
                merchant.fees -= 30;
                merchant.refunded_shares_unrecorded = 970;
                payments.fees -= 30;
                payments.fees_back_unrecorded = 30;
            }),
            []
        );
    }

    #[test]
    fn a_refund_in_flight_may_already_be_in_the_ledger_or_not_yet() {
        let in_flight = |ledger_moved_on: bool| {
            broken(|payments, ledger| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.not_paid_out -= 970;
                merchant.fees -= 30;
                merchant.refunded_shares_in_flight = 970;
                merchant.refund_entries_in_flight = 1;
                payments.fees -= 30;
                payments.fees_back_in_flight = 30;
                if ledger_moved_on {
                    ledger.merchants.get_mut(&7).unwrap().payables -= 970;
                    ledger.merchants.get_mut(&7).unwrap().refunds = 1;
                    ledger.fee_revenue -= 30;
                }
            })
        };
        assert_eq!(in_flight(false), []);
        assert_eq!(in_flight(true), []);
    }

    #[test]
    fn a_refund_the_ledger_decides_that_was_asked_as_after_a_payout_the_ledger_did_not_answer_may_be_on_either_side()
     {
        let in_flight = |ledger: Option<bool>| {
            broken(|payments, held| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.fees -= 30;
                merchant.receivable = 970;
                merchant.refunded_shares_after_payout_in_flight = 970;
                merchant.refunded_shares_after_payout_undecided = 970;
                merchant.refund_entries_in_flight = 1;
                payments.fees -= 30;
                payments.fees_back_in_flight = 30;
                if let Some(after_payout) = ledger {
                    let ledger = held.merchants.get_mut(&7).unwrap();
                    if after_payout {
                        ledger.receivable += 970;
                    } else {
                        ledger.payables -= 970;
                    }
                    ledger.refunds = 1;
                    held.fee_revenue -= 30;
                }
            })
        };
        assert_eq!(in_flight(None), []);
        assert_eq!(in_flight(Some(true)), []);
        assert_eq!(in_flight(Some(false)), []);
    }

    #[test]
    fn a_refund_after_the_payout_is_owed_by_the_merchant_until_a_payout_keeps_it_back() {
        let owed = |recorded_in_the_ledger: i64| {
            broken(|payments, ledger| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.fees -= 30;
                merchant.refund_entries = 1;
                merchant.receivable = 970;
                merchant.receivable_recorded = 970;
                payments.fees -= 30;
                let held = ledger.merchants.get_mut(&7).unwrap();
                held.receivable = recorded_in_the_ledger;
                held.refunds = 1;
                ledger.fee_revenue -= 30;
            })
        };
        assert_eq!(owed(970), []);
        assert_eq!(owed(0), [(Some(7), "RECEIVABLE", 970, 0, 0)]);
        let kept_back = |ledger_moved_on: bool| {
            broken(|payments, ledger| {
                let merchant = payments.merchants.get_mut(&7).unwrap();
                merchant.refunds = 1000;
                merchant.fees -= 30;
                merchant.refund_entries = 1;
                merchant.not_paid_out -= 970;
                merchant.offsets_in_flight = 970;
                payments.fees -= 30;
                let held = ledger.merchants.get_mut(&7).unwrap();
                held.refunds = 1;
                held.receivable = 970;
                ledger.fee_revenue -= 30;
                if ledger_moved_on {
                    held.payables -= 970;
                    held.receivable = 0;
                }
            })
        };
        assert_eq!(kept_back(false), []);
        assert_eq!(kept_back(true), []);
    }

    #[test]
    fn a_started_payout_keeps_back_what_the_merchant_owes_up_to_what_it_owes_the_merchant() {
        assert_eq!(StartedPayout::of(9750, 0).sent(), 9750);
        assert_eq!(StartedPayout::of(9750, 5850).sent(), 3900);
        assert_eq!(
            StartedPayout::of(4875, 9750),
            StartedPayout {
                owed: 4875,
                offset: 4875,
                quote: 0,
                fee: None,
            }
        );
        let mut payment = paid_for(10000, 300, Refunded::default());
        payment.payout = Some(StartedPayout::of(payment.payout_due(), 700));
        payment.refunded = Refunded {
            amount: 10000,
            fee: 300,
            count: 1,
        };
        assert_eq!(
            (
                payment.payout_owed(),
                payment.payout_sent(),
                payment.payout_offset()
            ),
            (9700, 9000, 700)
        );
    }

    #[test]
    fn a_requested_payment_is_confirming_then_retrying_then_in_review_and_a_concluded_one_has_no_confirmation()
     {
        let requested = |sweep_attempts| Payment {
            status: PaymentStatus::Requested,
            sweep_attempts,
            ..paid_for(3000, 90, Refunded::default())
        };
        assert_eq!(
            [0, 1, 4, 5, 6].map(|attempts| requested(attempts).confirmation(5)),
            [
                Some(Confirmation::Confirming),
                Some(Confirmation::Retrying),
                Some(Confirmation::Retrying),
                Some(Confirmation::InReview),
                Some(Confirmation::InReview),
            ]
        );
        for status in [
            PaymentStatus::Paid,
            PaymentStatus::Failed,
            PaymentStatus::Settled,
        ] {
            let concluded = Payment {
                status,
                sweep_attempts: 5,
                ..paid_for(3000, 90, Refunded::default())
            };
            assert_eq!(concluded.confirmation(5), None);
        }
    }

    fn paid_for(price: i64, fee: i64, refunded: Refunded) -> Payment {
        Payment {
            id: 1,
            public_id: None,
            request: NewPayment {
                request_id: RequestId::parse("r").unwrap(),
                payer: MembershipId::parse("7").unwrap(),
                merchant: MembershipId::parse("8").unwrap(),
                price: Price::new(price).unwrap(),
            },
            fee_rate: FeeRate::new(300).unwrap(),
            charge: Charge {
                fee,
                payout: price - fee,
            },
            status: PaymentStatus::Paid,
            requested_at: OffsetDateTime::UNIX_EPOCH,
            approved_at: None,
            refunded,
            payout: None,
            order_id: None,
            sweep_attempts: 0,
        }
    }

    #[test]
    fn a_refund_gives_back_the_fee_in_proportion_and_the_last_gives_back_what_is_left() {
        let mut payment = paid_for(100, 50, Refunded::default());
        let mut fees_back = Vec::new();
        for _ in 0..100 {
            let split = payment.split_refund(1);
            assert_eq!(split.fee_back + split.merchant_share, 1);
            assert!(split.merchant_share <= payment.payout_due());
            assert!(split.fee_back <= payment.fee_kept());
            fees_back.push(split.fee_back);
            payment.refunded.amount += 1;
            payment.refunded.fee += split.fee_back;
        }
        assert_eq!(fees_back.iter().sum::<i64>(), 50);
        assert_eq!(payment.fee_kept(), 0);
        assert_eq!(payment.payout_due(), 0);
        assert_eq!(
            paid_for(10000, 300, Refunded::default()).split_refund(4000),
            RefundSplit {
                amount: 4000,
                fee_back: 120,
                merchant_share: 3880,
            }
        );
        let partly = paid_for(
            10000,
            333,
            Refunded {
                amount: 3000,
                fee: 99,
                count: 1,
            },
        );
        assert_eq!(partly.split_refund(7000).fee_back, 234);
        assert_eq!(partly.payout_due(), 6766);
    }

    #[test]
    fn a_refund_is_refused_for_a_named_reason() {
        let asked = |amount: Option<i64>, requester: Requester| AskedRefund {
            payment_id: 1,
            idempotency_key: "k".to_owned(),
            amount,
            reason: RefundReason::RequestedByCustomer,
            memo: None,
            expected_refundable: None,
            requester,
            reference: None,
        };
        let merchant = Requester::MerchantKey("1".to_owned());
        let staff = Requester::Staff("ops".to_owned());
        let policy = RefundPolicy::default();
        let open = RefundControls::default();
        let payment = paid_for(10000, 300, Refunded::default());
        let paid_at = payment.paid_at();
        let late = paid_at + time::Duration::days(181);
        assert_eq!(
            asked(None, merchant.clone()).decide(&payment, policy, open, paid_at),
            Ok(payment.split_refund(10000))
        );
        assert_eq!(
            asked(Some(10001), merchant.clone()).decide(&payment, policy, open, paid_at),
            Err(RefundRefusal::OverThePayment)
        );
        assert_eq!(
            asked(Some(1), merchant.clone()).decide(&payment, policy, open, late),
            Err(RefundRefusal::RefundWindowExpired)
        );
        assert_eq!(
            asked(Some(1), staff.clone()).decide(&payment, policy, open, late),
            Err(RefundRefusal::EvidenceRequired)
        );
        let mut with_evidence = asked(Some(1), staff.clone());
        with_evidence.reference = Some("ticket-7".to_owned());
        assert!(with_evidence.decide(&payment, policy, open, late).is_ok());
        let limited = paid_for(
            10000,
            300,
            Refunded {
                amount: 20,
                fee: 0,
                count: 20,
            },
        );
        assert_eq!(
            asked(Some(1), merchant.clone()).decide(&limited, policy, open, paid_at),
            Err(RefundRefusal::RefundLimitReached)
        );
        assert_eq!(
            asked(Some(1), staff.clone()).decide(&limited, policy, open, paid_at),
            Err(RefundRefusal::EvidenceRequired)
        );
        assert!(
            with_evidence
                .decide(&limited, policy, open, paid_at)
                .is_ok()
        );
        let switched_off = RefundControls {
            refunds_enabled: false,
            ..open
        };
        assert_eq!(
            asked(Some(1), merchant.clone()).decide(&payment, policy, switched_off, paid_at),
            Err(RefundRefusal::RefundsDisabled)
        );
        assert!(
            asked(Some(1), staff)
                .decide(&payment, policy, switched_off, paid_at)
                .is_ok()
        );
        let mut expected = asked(Some(1), merchant.clone());
        expected.expected_refundable = Some(9999);
        assert_eq!(
            expected.decide(&payment, policy, open, paid_at),
            Err(RefundRefusal::RefundableAmountChanged)
        );
        let mut settled = payment.clone();
        settled.status = PaymentStatus::Settled;
        assert_eq!(
            asked(Some(1), merchant.clone()).decide(&settled, policy, open, paid_at),
            Ok(settled.split_refund(1))
        );
        settled.status = PaymentStatus::Failed;
        assert_eq!(
            asked(Some(1), merchant).decide(&settled, policy, open, paid_at),
            Err(RefundRefusal::PaymentNotPaid)
        );
    }

    #[test]
    fn a_refund_over_the_limit_of_a_day_waits_for_approval_and_one_within_it_does_not() {
        let limited = RefundControls {
            refunds_enabled: true,
            daily_amount_limit: Some(10_000),
            daily_count_limit: Some(3),
        };
        let used = |amount: i64, count: i64| RefundUsage { amount, count };
        assert_eq!(limited.approval_needed(used(6_000, 2), 4_000), None);
        assert_eq!(
            limited.approval_needed(used(6_000, 2), 4_001),
            Some(ApprovalReason::DailyAmountLimit)
        );
        assert_eq!(
            limited.approval_needed(used(0, 3), 1),
            Some(ApprovalReason::DailyCountLimit)
        );
        assert_eq!(
            RefundControls::default().approval_needed(used(i64::MAX / 2, 1_000_000), 1),
            None
        );
        let nothing = RefundControls {
            daily_amount_limit: Some(0),
            ..RefundControls::default()
        };
        assert_eq!(
            nothing.approval_needed(used(0, 0), 1),
            Some(ApprovalReason::DailyAmountLimit)
        );
    }

    #[test]
    fn a_key_does_only_what_its_scopes_name() {
        let holder = KeyHolder {
            merchant: MembershipId::parse("900").unwrap(),
            scopes: vec![KeyScope::Checkout, KeyScope::Read],
        };
        assert!(holder.may(KeyScope::Checkout));
        assert!(!holder.may(KeyScope::Refund));
        for scope in KeyScope::ALL {
            assert_eq!(KeyScope::parse(scope.as_str()), Some(scope));
        }
        assert_eq!(KeyScope::parse("WRITE"), None);
    }

    #[test]
    fn a_payment_in_flight_may_already_be_in_the_ledger_or_not_yet() {
        let in_flight = |ledger_moved_on: bool| {
            broken(|payments, ledger| {
                payments.merchants.get_mut(&7).unwrap().requested_payouts = 485;
                payments.requested_fees = 15;
                if ledger_moved_on {
                    let merchant = ledger.merchants.get_mut(&7).unwrap();
                    merchant.payables -= 2910;
                    merchant.confirmed_payouts += 2910 + 485;
                    merchant.open_payouts -= 1940;
                    merchant.confirmed_payouts += 1940;
                    ledger.fee_revenue += 15;
                }
            })
        };
        assert_eq!(in_flight(false), []);
        assert_eq!(in_flight(true), []);
    }

    #[test]
    fn a_mismatch_holds_the_payouts_of_its_merchant_from_the_run_that_first_saw_it_until_it_is_resolved()
     {
        let seen = OffsetDateTime::UNIX_EPOCH;
        let stored = |merchant, checked: u64, resolved| StoredMismatch {
            id: 1,
            mismatch: Mismatch {
                merchant,
                equation: Equation::Payables,
                expected: 1,
                in_flight: 0,
                found: 0,
                given_up: 0,
            },
            first_seen_at: seen,
            last_checked_at: seen + Duration::from_secs(checked),
            resolved_at: resolved,
        };
        assert!(stored(Some(7), 0, None).holds_payouts());
        assert!(stored(Some(7), 30, None).holds_payouts());
        assert!(!stored(Some(7), 0, Some(seen)).holds_payouts());
        assert!(!stored(None, 0, None).holds_payouts());
        let first_run = MerchantReconciliation {
            checked_at: Some(seen),
            mismatches: vec![stored(Some(7), 0, None), stored(None, 0, None)],
        };
        assert_eq!(first_run.state(), ReconciliationState::NotReconciled);
        assert_eq!(first_run.since(), Some(seen));
        assert_eq!(
            first_run.gauges(seen + Duration::from_secs(90)),
            ReconciliationGauges {
                mismatched_merchants: 1,
                oldest_mismatch_age_seconds: 90,
                reconciled_at: Some(seen),
            }
        );
    }

    #[test]
    fn a_merchant_stopped_by_a_person_waits_for_that_after_being_switched_off_and_before_its_reconciliation()
     {
        assert_eq!(
            UnpaidReason::of_merchant(false, MerchantPayouts::Stopped, None, None).as_str(),
            "MERCHANT_SWITCHED_OFF"
        );
        assert_eq!(
            UnpaidReason::of_merchant(
                true,
                MerchantPayouts::Stopped,
                Some(PayoutStatus::Refused.into()),
                None
            )
            .as_str(),
            "MERCHANT_PAYOUTS_STOPPED"
        );
        assert_eq!(
            UnpaidReason::of_merchant(
                true,
                MerchantPayouts::NotReconciled,
                Some(PayoutStatus::Paid.into()),
                None
            )
            .as_str(),
            "MERCHANT_NOT_RECONCILED"
        );
        assert_eq!(
            UnpaidReason::of_merchant(true, MerchantPayouts::Flow, None, None).as_str(),
            "NOT_TRIED"
        );
    }

    #[test]
    fn a_payout_that_was_sent_names_its_own_reason_before_the_merchant_that_is_not_paid() {
        let of_a_merchant_that_is_not_paid = |merchant, status: PayoutStatus| {
            UnpaidReason::of_merchant(false, merchant, Some(status.into()), None).as_str()
        };
        for (status, reason) in [
            (PayoutStatus::Unconfirmed, "PAYOUT_UNCONFIRMED"),
            (PayoutStatus::Processing, "PAYOUT_PROCESSING"),
            (PayoutStatus::NeedsReview, "PAYOUT_NEEDS_REVIEW"),
            (PayoutStatus::Paid, "PAYOUT_NOT_SETTLED"),
            (PayoutStatus::PaidDespiteRefusal, "PAYOUT_NOT_SETTLED"),
            (PayoutStatus::ClosedAsPaid, "PAYOUT_NOT_SETTLED"),
            (PayoutStatus::ClosedButPaid, "PAYOUT_CLOSED_BUT_PAID"),
            (PayoutStatus::Refused, "MERCHANT_SWITCHED_OFF"),
            (PayoutStatus::NotSent, "MERCHANT_SWITCHED_OFF"),
            (PayoutStatus::ClosedAsNotPaid, "MERCHANT_SWITCHED_OFF"),
        ] {
            assert_eq!(
                of_a_merchant_that_is_not_paid(MerchantPayouts::Flow, status),
                reason,
                "{status:?}"
            );
        }
        assert_eq!(
            UnpaidReason::of_merchant(
                false,
                MerchantPayouts::Flow,
                Some(LastPayout {
                    status: PayoutStatus::ClosedAsNotPaid,
                    bank_silent_since_close: true,
                }),
                None
            )
            .as_str(),
            "PAYOUT_CLOSED_WITHOUT_THE_BANK"
        );
        assert_eq!(
            UnpaidReason::of_merchant(
                false,
                MerchantPayouts::Flow,
                Some(PayoutStatus::Refused.into()),
                Some(SettlementHold::LedgerRefused)
            )
            .as_str(),
            "MERCHANT_SWITCHED_OFF"
        );
        assert_eq!(
            of_a_merchant_that_is_not_paid(MerchantPayouts::Stopped, PayoutStatus::Unconfirmed),
            "MERCHANT_PAYOUTS_STOPPED"
        );
        assert_eq!(
            of_a_merchant_that_is_not_paid(MerchantPayouts::NotReconciled, PayoutStatus::Paid),
            "MERCHANT_NOT_RECONCILED"
        );
    }

    #[test]
    fn a_stop_by_a_person_names_its_cause_apart_from_the_stop_of_the_reconciliation() {
        assert_eq!(StopCause::Staff.as_str(), "STAFF");
        assert_eq!(
            StopCause::LedgerDoesNotReconcile.as_str(),
            "LEDGER_DOES_NOT_RECONCILE"
        );
        assert_eq!(StopCause::parse("STAFF"), Some(StopCause::Staff));
        assert_eq!(StopCause::parse("staff"), None);
    }

    #[test]
    fn a_reconciliation_schedule_is_a_minute_to_a_day_and_is_due_its_length_after_the_last_check() {
        assert_eq!(ReconcileEvery::of_seconds(59), None);
        assert_eq!(
            ReconcileEvery::of_seconds(60).map(ReconcileEvery::seconds),
            Some(60)
        );
        assert_eq!(
            ReconcileEvery::of_seconds(86_400).map(ReconcileEvery::seconds),
            Some(86_400)
        );
        assert_eq!(ReconcileEvery::of_seconds(86_401), None);
        let checked_at = OffsetDateTime::UNIX_EPOCH;
        let schedule = ReconcileSchedule {
            every: ReconcileEvery::of_seconds(3600).unwrap(),
            changed_at: None,
            checked_at: Some(checked_at),
            due: false,
        };
        assert_eq!(
            schedule.due_at(),
            Some(checked_at + time::Duration::hours(1))
        );
        assert_eq!(
            ReconcileSchedule {
                checked_at: None,
                ..schedule
            }
            .due_at(),
            None
        );
    }

    #[test]
    fn only_a_cancel_that_stops_the_transfer_lets_a_payout_close_as_not_paid() {
        use super::TransferCancel;

        let named: Vec<_> = [
            "VOIDED",
            "FAILED",
            "CLOSED_AS_NOT_PAID",
            "APPLIED",
            "BANK_ANSWER_UNKNOWN",
            "CANCELLED",
        ]
        .map(TransferCancel::named)
        .into_iter()
        .map(|cancel| cancel.map(TransferCancel::never_sends_it))
        .collect();

        assert_eq!(
            named,
            [
                Some(true),
                Some(true),
                Some(true),
                Some(false),
                Some(false),
                None
            ]
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutAuthorityState {
    Legacy,
    Cutover,
    Money,
}

impl PayoutAuthorityState {
    pub const ALL: [Self; 3] = [Self::Legacy, Self::Cutover, Self::Money];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "LEGACY",
            Self::Cutover => "CUTOVER",
            Self::Money => "MONEY",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutEffect {
    LedgerEntry,
    BankSend,
}

impl PayoutEffect {
    pub const ALL: [Self; 2] = [Self::LedgerEntry, Self::BankSend];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LedgerEntry => "LEDGER_ENTRY",
            Self::BankSend => "BANK_SEND",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|effect| effect.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrozenStop {
    pub stop_id: i64,
    pub cause: StopCause,
    pub merchant_id: Option<i64>,
    pub stopped_at: String,
    pub stopped_by: Option<String>,
    pub reason_code: Option<String>,
    pub reason: String,
    pub reference: Option<String>,
}

impl FrozenStop {
    pub fn command_key(&self) -> String {
        format!("payment-stop-{}", self.stop_id)
    }
}

pub fn digest_of_no_stops() -> String {
    Sha256::digest([])
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cutover {
    pub id: uuid::Uuid,
    pub source: Vec<FrozenStop>,
    pub source_digest: String,
    pub environment: String,
    pub paused_at: OffsetDateTime,
    pub paused_by: String,
    pub held_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutAuthorityNow {
    pub state: PayoutAuthorityState,
    pub cutover: Option<Cutover>,
    pub activation: Option<Activation>,
    pub decided_a_payout: bool,
}

impl PayoutAuthorityNow {
    pub fn awaits_its_first_control(&self) -> bool {
        self.state == PayoutAuthorityState::Legacy && !self.decided_a_payout
    }

    pub fn adopted(&self) -> Option<&Activation> {
        (self.state == PayoutAuthorityState::Money)
            .then_some(self.activation.as_ref())
            .flatten()
    }

    pub fn left_before_the_handover(&self) -> Option<LeftBeforeTheHandover> {
        match self.state {
            PayoutAuthorityState::Legacy if self.decided_a_payout => {
                Some(LeftBeforeTheHandover::NotHandedOver)
            }
            PayoutAuthorityState::Cutover => Some(LeftBeforeTheHandover::HandoverNotEnded),
            PayoutAuthorityState::Legacy | PayoutAuthorityState::Money => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftBeforeTheHandover {
    NotHandedOver,
    HandoverNotEnded,
    RefundLineNotTurned,
}

impl LeftBeforeTheHandover {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotHandedOver => "NOT_HANDED_OVER",
            Self::HandoverNotEnded => "HANDOVER_NOT_ENDED",
            Self::RefundLineNotTurned => "REFUND_LINE_NOT_TURNED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPermit {
    pub id: i64,
    pub effect: PayoutEffect,
    pub payment_id: i64,
    pub request_id: String,
    pub executor: String,
    pub opened_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlReceipt {
    pub command_key: String,
    pub block_id: i64,
    pub outcome: String,
    pub scope: String,
    pub merchant_id: Option<String>,
    pub cause: String,
    pub incarnation: String,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activation {
    pub activation_key: String,
    pub cutover_id: uuid::Uuid,
    pub source_digest: String,
    pub environment: String,
    pub incarnation: String,
    pub activation_revision: i64,
    pub run_id: i64,
    pub evidence_max_age_seconds: i32,
    pub activated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlBlock {
    pub block_id: i64,
    pub scope: String,
    pub merchant_id: Option<String>,
    pub cause: String,
    pub opened_at: String,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
}

impl ControlBlock {
    pub fn of_every_merchant(&self) -> bool {
        self.merchant_id.is_none()
    }

    pub fn by_staff(&self) -> bool {
        self.cause == "STAFF"
    }

    pub fn of_merchant(&self, merchant: &MembershipId) -> bool {
        self.merchant_id
            .as_deref()
            .and_then(|named| named.parse::<i64>().ok())
            == Some(merchant.number())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlSeen {
    pub incarnation: String,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoneyControl {
    pub incarnation: String,
    pub revision: i64,
    pub enforced: bool,
    pub activation: Option<Activation>,
    pub evidence_max_age_seconds: Option<i32>,
    pub evidence_read_at: Option<String>,
    pub runs_past_their_deadline: i64,
    pub blocks: Vec<ControlBlock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewPayoutsHeldBy {
    ControlNotRead,
    Block,
    RunPastItsDeadline,
    EvidenceTooOld,
}

impl NewPayoutsHeldBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ControlNotRead => "CONTROL_NOT_READ",
            Self::Block => "BLOCK",
            Self::RunPastItsDeadline => "RUN_PAST_ITS_DEADLINE",
            Self::EvidenceTooOld => "EVIDENCE_TOO_OLD",
        }
    }

    pub fn of(control: Option<&MoneyControl>, now: OffsetDateTime) -> Option<Self> {
        let Some(control) = control else {
            return Some(Self::ControlNotRead);
        };
        if control.stops_every_merchant() {
            return Some(Self::Block);
        }
        if control.runs_past_their_deadline > 0 {
            return Some(Self::RunPastItsDeadline);
        }
        let young = control
            .evidence_read_at
            .as_deref()
            .and_then(|read_at| OffsetDateTime::parse(read_at, &Rfc3339).ok())
            .zip(control.evidence_max_age_seconds)
            .is_some_and(|(read_at, max_age)| {
                now - read_at <= time::Duration::seconds(i64::from(max_age))
            });
        (!young).then_some(Self::EvidenceTooOld)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAdoptedFor {
    NotEnforced,
    EnforcedByAHandover,
    NoAgeOfItsEvidence,
}

impl NotAdoptedFor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotEnforced => "NOT_ENFORCED",
            Self::EnforcedByAHandover => "ENFORCED_BY_A_HANDOVER",
            Self::NoAgeOfItsEvidence => "NO_AGE_OF_ITS_EVIDENCE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstControl {
    pub incarnation: String,
    pub revision: i64,
    pub evidence_max_age_seconds: i32,
}

impl MoneyControl {
    pub fn in_force(&self, activation: &Activation) -> bool {
        self.enforced && self.incarnation == activation.incarnation
    }

    pub fn of_a_new_database(&self) -> Result<FirstControl, NotAdoptedFor> {
        if !self.enforced {
            return Err(NotAdoptedFor::NotEnforced);
        }
        if self.activation.is_some() {
            return Err(NotAdoptedFor::EnforcedByAHandover);
        }
        Ok(FirstControl {
            incarnation: self.incarnation.clone(),
            revision: self.revision,
            evidence_max_age_seconds: self
                .evidence_max_age_seconds
                .ok_or(NotAdoptedFor::NoAgeOfItsEvidence)?,
        })
    }

    pub fn stops_every_merchant(&self) -> bool {
        self.blocks.iter().any(ControlBlock::of_every_merchant)
    }

    pub fn stops(&self, merchant: &MembershipId) -> bool {
        self.blocks
            .iter()
            .any(|block| block.of_every_merchant() || block.of_merchant(merchant))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked<T> {
    Answered(T),
    Refused {
        status: u16,
        error: String,
        message: String,
    },
    NotAnswered,
}
