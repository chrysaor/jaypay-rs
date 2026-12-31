use std::collections::HashSet;

use sha2::{Digest, Sha256};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use jaypay_business_zone::BusinessZone;
pub use jaypay_common::bank_ids::{LONGEST_REQUEST_ID, RECHARGE_PREFIX, REFUND_SUFFIX};

mod disagreement;
pub use disagreement::{
    Disagreement, DisagreementKind, Held, IssuesInForce, OpenDisagreement, Said, SaidBy,
    disagreement,
};

mod old_transfer;
pub mod payout_account;
mod payout_evidence;
pub use old_transfer::OldTransferProof;
pub use payout_evidence::{
    EvidenceStep, HoldCause, PayoutEvidence, SentBack, after_an_answer, refusals_of_the_account,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferStatus {
    Pending,
    Succeeded,
    Failed,
    Cancelled,
    RefusedButMoved,
}

impl TransferStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
            Self::RefusedButMoved => "REFUSED_BUT_MOVED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::Succeeded,
            Self::Failed,
            Self::Cancelled,
            Self::RefusedButMoved,
        ]
        .into_iter()
        .find(|status| status.name() == name)
    }

    pub fn moved_money(self) -> Option<bool> {
        match self {
            Self::Succeeded | Self::RefusedButMoved => Some(true),
            Self::Failed | Self::Cancelled => Some(false),
            Self::Pending => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalCode {
    NoSuchAccount,
    AccountSuspended,
    LimitExceeded,
    HolderMismatch,
    BankError,
    Other,
}

impl RefusalCode {
    pub const ALL: [Self; 6] = [
        Self::NoSuchAccount,
        Self::AccountSuspended,
        Self::LimitExceeded,
        Self::HolderMismatch,
        Self::BankError,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::NoSuchAccount => "NO_SUCH_ACCOUNT",
            Self::AccountSuspended => "ACCOUNT_SUSPENDED",
            Self::LimitExceeded => "LIMIT_EXCEEDED",
            Self::HolderMismatch => "HOLDER_MISMATCH",
            Self::BankError => "BANK_ERROR",
            Self::Other => "OTHER",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: RefusalCode,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankDecision {
    Accepted,
    Refused(Refusal),
}

impl BankDecision {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Accepted => "ACCEPTED",
            Self::Refused(_) => "REFUSED",
        }
    }

    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Accepted => None,
            Self::Refused(refusal) => Some(refusal),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankLookup {
    NeverReceived,
    Cancelled,
    Received {
        decision: BankDecision,
        money_moved: bool,
    },
}

impl BankLookup {
    pub fn name(&self) -> &'static str {
        match self {
            Self::NeverReceived => "NEVER_RECEIVED",
            Self::Cancelled => "CANCELLED",
            Self::Received {
                decision: BankDecision::Accepted,
                money_moved: true,
            } => "LANDED",
            Self::Received {
                decision: BankDecision::Accepted,
                money_moved: false,
            } => "STILL_PROCESSING",
            Self::Received {
                decision: BankDecision::Refused(_),
                money_moved: false,
            } => "REFUSED",
            Self::Received {
                decision: BankDecision::Refused(_),
                money_moved: true,
            } => "REFUSED_BUT_MOVED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    BankRefused,
    NeverReceived,
}

impl FailureReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::BankRefused => "BANK_REFUSED",
            Self::NeverReceived => "NEVER_RECEIVED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::BankRefused, Self::NeverReceived]
            .into_iter()
            .find(|reason| reason.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settlement {
    pub status: TransferStatus,
    pub decision: Option<BankDecision>,
    pub money_moved: Option<bool>,
    pub failure: Option<FailureReason>,
}

impl Settlement {
    pub fn of(status: TransferStatus) -> Self {
        Self {
            status,
            decision: None,
            money_moved: None,
            failure: None,
        }
    }

    pub fn accepted() -> Self {
        Self {
            status: TransferStatus::Succeeded,
            decision: Some(BankDecision::Accepted),
            money_moved: Some(true),
            failure: None,
        }
    }

    pub fn refused(refusal: Refusal) -> Self {
        Self {
            status: TransferStatus::Failed,
            decision: Some(BankDecision::Refused(refusal)),
            money_moved: Some(false),
            failure: Some(FailureReason::BankRefused),
        }
    }

    pub fn after(lookup: &BankLookup) -> Self {
        match lookup {
            BankLookup::NeverReceived => Self {
                status: TransferStatus::Failed,
                decision: None,
                money_moved: Some(false),
                failure: Some(FailureReason::NeverReceived),
            },
            BankLookup::Cancelled => Self {
                status: TransferStatus::Cancelled,
                decision: None,
                money_moved: Some(false),
                failure: None,
            },
            BankLookup::Received {
                decision,
                money_moved,
            } => {
                let (status, failure) = match (decision, money_moved) {
                    (BankDecision::Accepted, true) => (TransferStatus::Succeeded, None),
                    (BankDecision::Accepted, false) => (TransferStatus::Pending, None),
                    (BankDecision::Refused(_), false) => {
                        (TransferStatus::Failed, Some(FailureReason::BankRefused))
                    }
                    (BankDecision::Refused(_), true) => (TransferStatus::RefusedButMoved, None),
                };
                Self {
                    status,
                    decision: Some(decision.clone()),
                    money_moved: Some(*money_moved),
                    failure,
                }
            }
        }
    }

    pub fn is_final(&self) -> bool {
        self.status != TransferStatus::Pending
    }

    pub fn moved_money(&self) -> Option<bool> {
        self.status.moved_money().or(self.money_moved)
    }

    pub fn refusal(&self) -> Option<&Refusal> {
        self.decision.as_ref().and_then(BankDecision::refusal)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inquiry {
    Applied,
    Refused,
    RefusedButMoved,
    NeverReceived,
    StillProcessing,
    Voided,
    BeingSent,
    BankDidNotAnswer,
    NoTransfer,
}

impl Inquiry {
    pub fn of(settlement: &Settlement) -> Self {
        match settlement.status {
            TransferStatus::Succeeded => Self::Applied,
            TransferStatus::RefusedButMoved => Self::RefusedButMoved,
            TransferStatus::Failed if settlement.failure == Some(FailureReason::NeverReceived) => {
                Self::NeverReceived
            }
            TransferStatus::Failed => Self::Refused,
            TransferStatus::Cancelled => Self::Voided,
            TransferStatus::Pending => Self::StillProcessing,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Applied => "APPLIED",
            Self::Refused => "REFUSED",
            Self::RefusedButMoved => "REFUSED_BUT_MOVED",
            Self::NeverReceived => "NEVER_RECEIVED",
            Self::StillProcessing => "STILL_PROCESSING",
            Self::Voided => "VOIDED",
            Self::BeingSent => "BEING_SENT",
            Self::BankDidNotAnswer => "BANK_DID_NOT_ANSWER",
            Self::NoTransfer => "NO_TRANSFER",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voiding {
    Voided,
    Failed,
    Applied,
    BankAnswerUnknown,
    ClosedAsNotPaid,
}

impl Voiding {
    pub fn of(stored: TransferStatus) -> Self {
        match stored {
            TransferStatus::Cancelled => Self::Voided,
            TransferStatus::Failed => Self::Failed,
            TransferStatus::Succeeded | TransferStatus::RefusedButMoved => Self::Applied,
            TransferStatus::Pending => Self::BankAnswerUnknown,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Voided => "VOIDED",
            Self::Failed => "FAILED",
            Self::Applied => "APPLIED",
            Self::BankAnswerUnknown => "BANK_ANSWER_UNKNOWN",
            Self::ClosedAsNotPaid => "CLOSED_AS_NOT_PAID",
        }
    }
}

pub const OLD_PAYOUT_REQUEST_PREFIX: &str = "settlement-";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankTransfer {
    pub request_id: String,
    pub from_bank_name: Option<String>,
    pub from_bank_account_number: Option<String>,
    pub to_bank_name: Option<String>,
    pub to_bank_account_number: Option<String>,
    pub amount: i64,
}

impl BankTransfer {
    pub fn is_a_payout_of_the_old_sender(&self) -> bool {
        self.request_id.starts_with(OLD_PAYOUT_REQUEST_PREFIX)
    }

    pub fn cancelled(request_id: &str) -> Self {
        Self {
            request_id: request_id.to_owned(),
            from_bank_name: None,
            from_bank_account_number: None,
            to_bank_name: None,
            to_bank_account_number: None,
            amount: 0,
        }
    }

    pub fn reversed(&self, reversal_request_id: &str) -> Self {
        Self {
            request_id: reversal_request_id.to_owned(),
            from_bank_name: self.to_bank_name.clone(),
            from_bank_account_number: self.to_bank_account_number.clone(),
            to_bank_name: self.from_bank_name.clone(),
            to_bank_account_number: self.from_bank_account_number.clone(),
            amount: self.amount,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedTransfer {
    pub transfer: BankTransfer,
    pub settlement: Settlement,
}

impl RecordedTransfer {
    pub fn status(&self) -> TransferStatus {
        self.settlement.status
    }

    pub fn is_final(&self) -> bool {
        self.settlement.is_final()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanyAccount {
    pub bank_name: String,
    pub bank_account_number: String,
}

impl CompanyAccount {
    pub fn receive(
        &self,
        request_id: &str,
        from_bank_name: Option<String>,
        from_bank_account_number: Option<String>,
        amount: i64,
    ) -> BankTransfer {
        BankTransfer {
            request_id: request_id.to_owned(),
            from_bank_name,
            from_bank_account_number,
            to_bank_name: Some(self.bank_name.clone()),
            to_bank_account_number: Some(self.bank_account_number.clone()),
            amount,
        }
    }

    pub fn send(
        &self,
        request_id: &str,
        to_bank_name: Option<String>,
        to_bank_account_number: Option<String>,
        amount: i64,
    ) -> BankTransfer {
        BankTransfer {
            request_id: request_id.to_owned(),
            from_bank_name: Some(self.bank_name.clone()),
            from_bank_account_number: Some(self.bank_account_number.clone()),
            to_bank_name,
            to_bank_account_number,
            amount,
        }
    }

    pub fn holds(&self, bank_account_number: &str) -> bool {
        self.bank_account_number == bank_account_number
    }

    pub fn is_written_as(&self, bank_account_number: &str) -> bool {
        same_account_number(&self.bank_account_number, bank_account_number)
    }

    pub fn is_the_other_side_of(&self, transfer: &BankTransfer) -> bool {
        [
            &transfer.from_bank_account_number,
            &transfer.to_bank_account_number,
        ]
        .into_iter()
        .all(|number| number.as_deref().is_some_and(|number| self.holds(number)))
    }

    pub fn sends_again(&self, stored: &BankTransfer, asked: &BankTransfer) -> bool {
        *asked
            == self.send(
                &stored.request_id,
                stored.to_bank_name.clone(),
                stored.to_bank_account_number.clone(),
                stored.amount,
            )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeStatus {
    Succeeded,
    Refused,
    Unconfirmed,
}

impl ChargeStatus {
    pub fn of(status: TransferStatus) -> Self {
        match status {
            TransferStatus::Succeeded | TransferStatus::RefusedButMoved => Self::Succeeded,
            TransferStatus::Pending => Self::Unconfirmed,
            TransferStatus::Failed | TransferStatus::Cancelled => Self::Refused,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Succeeded => 0,
            Self::Refused => 1,
            Self::Unconfirmed => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackOutcome {
    Finished,
    Unconfirmed,
    Refused,
}

impl RollbackOutcome {
    pub fn of(refund: TransferStatus) -> Self {
        match refund {
            TransferStatus::Succeeded
            | TransferStatus::RefusedButMoved
            | TransferStatus::Cancelled => Self::Finished,
            TransferStatus::Pending => Self::Unconfirmed,
            TransferStatus::Failed => Self::Refused,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Finished => "FINISHED",
            Self::Unconfirmed => "UNCONFIRMED",
            Self::Refused => "REFUSED",
        }
    }
}

pub fn charge_request_id(recharge_request_id: &str) -> String {
    format!("{RECHARGE_PREFIX}{recharge_request_id}")
}

pub fn refund_request_id(recharge_request_id: &str) -> String {
    format!("{}{REFUND_SUFFIX}", charge_request_id(recharge_request_id))
}

pub fn well_formed_request_id(request_id: &str) -> bool {
    (1..=LONGEST_REQUEST_ID).contains(&request_id.len())
        && request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[derive(Clone, PartialEq, Eq)]
pub struct BusinessNumber(String);

impl std::fmt::Debug for BusinessNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BusinessNumber(not shown)")
    }
}

impl BusinessNumber {
    const DIGITS: usize = 10;

    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == Self::DIGITS && value.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRefusal {
    CompanyAccount,
    NoSuchAccount,
    AccountSuspended,
    HolderMismatch,
}

impl AccountRefusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::CompanyAccount => "COMPANY_ACCOUNT",
            Self::NoSuchAccount => RefusalCode::NoSuchAccount.name(),
            Self::AccountSuspended => RefusalCode::AccountSuspended.name(),
            Self::HolderMismatch => RefusalCode::HolderMismatch.name(),
        }
    }

    pub fn of_a_transfer(code: RefusalCode) -> Option<Self> {
        match code {
            RefusalCode::NoSuchAccount => Some(Self::NoSuchAccount),
            RefusalCode::AccountSuspended => Some(Self::AccountSuspended),
            RefusalCode::HolderMismatch => Some(Self::HolderMismatch),
            RefusalCode::LimitExceeded | RefusalCode::BankError | RefusalCode::Other => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheck {
    Confirmed,
    Refused(AccountRefusal),
    NoAnswer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub membership_id: Option<String>,
    pub bank_name: Option<String>,
    pub bank_account_number: Option<String>,
    pub seen_change: Option<i64>,
}

impl Registration {
    pub fn names(&self, account: &RegisteredBankAccount) -> bool {
        self.bank_name == account.bank_name
            && match (&self.bank_account_number, &account.bank_account_number) {
                (Some(asked), Some(stored)) => same_account_number(asked, stored),
                (None, None) => true,
                _ => false,
            }
    }
}

pub fn same_account_number(one: &str, other: &str) -> bool {
    compared(one) == compared(other)
}

fn compared(bank_account_number: &str) -> String {
    let written = bank_account_number.trim();
    let only_digits_and_separators = written
        .chars()
        .all(|letter| letter.is_ascii_digit() || letter == '-' || letter.is_whitespace());
    if only_digits_and_separators && written.chars().any(|letter| letter.is_ascii_digit()) {
        written.chars().filter(char::is_ascii_digit).collect()
    } else {
        written.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredBankAccount {
    pub registered_bank_account_id: i64,
    pub membership_id: Option<String>,
    pub bank_name: Option<String>,
    pub bank_account_number: Option<String>,
    pub linked_status_is_valid: bool,
    pub aggregate_identifier: Option<String>,
    pub change_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountOfNow {
    pub change_id: Option<i64>,
    pub account: Option<RegisteredBankAccount>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registered {
    Current(RegisteredBankAccount),
    ChangedMeanwhile(AccountOfNow),
}

pub const INSIDE_THE_NETWORK: &str = "INSIDE_THE_NETWORK";
pub const VOIDED_INSIDE: &str = "Voided by a service inside the network that named no staff member";
pub const REGISTERED_INSIDE: &str =
    "Registered by a request from inside the network, which names no person";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaffReason {
    pub code: String,
    pub note: String,
    pub reference: Option<String>,
    pub staff: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldSenderClosure {
    pub closed_at: OffsetDateTime,
    pub staff: String,
    pub reason_code: String,
    pub reference: Option<String>,
    pub service: String,
    pub refused: i64,
    pub last_refused_at: Option<OffsetDateTime>,
    pub last_refused_request_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangedBy {
    Staff(StaffReason),
    Member,
    System {
        code: &'static str,
        reason: &'static str,
        service: String,
        proof: &'static str,
    },
}

impl ChangedBy {
    pub fn inside(service: &str, proof: &'static str) -> Self {
        Self::System {
            code: INSIDE_THE_NETWORK,
            reason: REGISTERED_INSIDE,
            service: service.to_owned(),
            proof,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Staff(_) => "STAFF",
            Self::Member => "MEMBER",
            Self::System { .. } => "SYSTEM",
        }
    }

    pub fn staff(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.staff),
            _ => None,
        }
    }

    pub fn reason_code(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.code),
            Self::Member => None,
            Self::System { code, .. } => Some(code),
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.note),
            Self::Member => None,
            Self::System { reason, .. } => Some(reason),
        }
    }

    pub fn reference(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => reason.reference.as_deref(),
            _ => None,
        }
    }

    pub fn service(&self) -> Option<&str> {
        match self {
            Self::System { service, .. } => Some(service),
            _ => None,
        }
    }

    pub fn service_proof(&self) -> Option<&'static str> {
        match self {
            Self::System { proof, .. } => Some(proof),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    Void,
    CloseAsNotPaid,
}

impl Closing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Void => "VOID",
            Self::CloseAsNotPaid => "CLOSE_AS_NOT_PAID",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedBy {
    pub service: String,
    pub proof: &'static str,
    pub staff: Option<StaffReason>,
}

impl ClosedBy {
    pub fn kind(&self) -> &'static str {
        if self.staff.is_some() {
            "STAFF"
        } else {
            "SYSTEM"
        }
    }

    pub fn reason_code(&self) -> &str {
        self.staff
            .as_ref()
            .map_or(INSIDE_THE_NETWORK, |staff| staff.code.as_str())
    }

    pub fn reason(&self) -> &str {
        self.staff
            .as_ref()
            .map_or(VOIDED_INSIDE, |staff| staff.note.as_str())
    }
}

const SHOWN_DIGITS: usize = 4;

pub fn masked(account_number: &str) -> String {
    let characters: Vec<char> = account_number.chars().collect();
    let shown = if characters.len() > SHOWN_DIGITS {
        &characters[characters.len() - SHOWN_DIGITS..]
    } else {
        &[]
    };
    format!("****{}", shown.iter().collect::<String>())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountChange {
    pub id: i64,
    pub before: Option<RegisteredBankAccount>,
    pub after: RegisteredBankAccount,
    pub changed_by: String,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
    pub service: Option<String>,
    pub service_proof: Option<String>,
    pub changed_at: OffsetDateTime,
}

pub const BANK: &str = "pretend-bank";
pub const CURRENCY: &str = "KRW";
pub const STATEMENT_SERVICE_REASON_CODE: &str = "BANK_STATEMENT";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementLine {
    pub transaction_number: i64,
    pub request_id: String,
    pub amount: i64,
    pub booked_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub opening_balance: i64,
    pub closing_balance: i64,
    pub lines: Vec<StatementLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementControls {
    pub account: String,
    pub day: Date,
    pub document: String,
    pub sequence: i32,
    pub line_count: i64,
    pub credits: i128,
    pub debits: i128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementIssue {
    pub day: Date,
    pub sequence: i32,
    pub document: String,
    pub digest: [u8; 32],
    pub closing_balance: i64,
}

fn digest_text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

pub fn statement_digest(
    source: &str,
    currency: &str,
    controls: &StatementControls,
    statement: &Statement,
) -> [u8; 32] {
    let identity = |hash: &mut Sha256| {
        digest_text(hash, &controls.account);
        digest_text(hash, currency);
        hash.update(controls.day.to_julian_day().to_be_bytes());
        hash.update(controls.sequence.to_be_bytes());
    };
    let mut hash = Sha256::new();
    hash.update(b"jaypay.statement.v1\0");
    digest_text(&mut hash, source);
    digest_text(&mut hash, &controls.document);
    identity(&mut hash);
    hash.update(controls.line_count.to_be_bytes());
    hash.update(controls.credits.to_be_bytes());
    hash.update(controls.debits.to_be_bytes());
    identity(&mut hash);
    hash.update(statement.opening_balance.to_be_bytes());
    hash.update(statement.closing_balance.to_be_bytes());
    let mut lines: Vec<_> = statement.lines.iter().collect();
    lines.sort_unstable_by_key(|line| line.transaction_number);
    for line in lines {
        identity(&mut hash);
        hash.update(line.transaction_number.to_be_bytes());
        digest_text(&mut hash, &line.request_id);
        hash.update(line.amount.to_be_bytes());
        hash.update(line.booked_at.unix_timestamp_nanos().to_be_bytes());
    }
    hash.finalize().into()
}

impl StatementIssue {
    pub fn of(controls: &StatementControls, statement: &Statement) -> Self {
        Self {
            day: controls.day,
            sequence: controls.sequence,
            document: controls.document.clone(),
            digest: statement_digest(BANK, CURRENCY, controls, statement),
            closing_balance: statement.closing_balance,
        }
    }
}

pub fn lists_each_day_once(issues: &[StatementIssue], from: Date, to: Date) -> bool {
    let mut days = HashSet::new();
    issues.iter().all(|issue| {
        (from..=to).contains(&issue.day)
            && days.insert(issue.day)
            && issue.sequence > 0
            && !issue.document.trim().is_empty()
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedIssue {
    pub issue: StatementIssue,
    pub listed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementInForce {
    pub revision: i32,
    pub controls: StatementControls,
    pub opening_balance: i64,
    pub closing_balance: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinesInForce {
    NoStatement,
    Replaced,
    Lines(Vec<StatementLine>),
}

impl Statement {
    fn balanced_totals(&self) -> Option<(i128, i128)> {
        let mut numbers = HashSet::new();
        let (mut credits, mut debits) = (0_i128, 0_i128);
        for line in &self.lines {
            if line.transaction_number <= 0 || !numbers.insert(line.transaction_number) {
                return None;
            }
            let amount = i128::from(line.amount);
            if amount > 0 {
                credits = credits.checked_add(amount)?;
            } else {
                debits = debits.checked_sub(amount)?;
            }
        }
        let closing = i128::from(self.opening_balance)
            .checked_add(credits)?
            .checked_sub(debits)?;
        (closing == i128::from(self.closing_balance)).then_some((credits, debits))
    }

    pub fn adds_up(&self) -> bool {
        self.balanced_totals().is_some()
    }

    pub fn verified_by(
        &self,
        controls: &StatementControls,
        account: &str,
        day: Date,
        zone: &BusinessZone,
    ) -> bool {
        controls.account == account
            && controls.day == day
            && !controls.document.trim().is_empty()
            && controls.sequence > 0
            && usize::try_from(controls.line_count) == Ok(self.lines.len())
            && self
                .lines
                .iter()
                .all(|line| zone.day_of(line.booked_at) == Some(day))
            && self.balanced_totals() == Some((controls.credits, controls.debits))
    }

    pub fn same_as(&self, other: &Statement) -> bool {
        self.opening_balance == other.opening_balance
            && self.closing_balance == other.closing_balance
            && by_transaction(&self.lines) == by_transaction(&other.lines)
    }
}

fn by_transaction(lines: &[StatementLine]) -> Vec<&StatementLine> {
    let mut sorted: Vec<&StatementLine> = lines.iter().collect();
    sorted.sort_by_key(|line| line.transaction_number);
    sorted
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementRevision {
    pub day: Date,
    pub revision: i32,
    pub received_at: OffsetDateTime,
    pub in_force: bool,
    pub statement: Statement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineChange {
    pub transaction_number: i64,
    pub request_id: String,
    pub before: i64,
    pub after: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevisionChanges {
    pub opening_balance: Option<(i64, i64)>,
    pub closing_balance: Option<(i64, i64)>,
    pub lines_added: Vec<StatementLine>,
    pub lines_removed: Vec<StatementLine>,
    pub amounts_changed: Vec<LineChange>,
}

pub fn revision_changes(previous: &Statement, current: &Statement) -> RevisionChanges {
    let moved = |before: i64, after: i64| (before != after).then_some((before, after));
    let before = by_transaction(&previous.lines);
    let after = by_transaction(&current.lines);
    let find = |lines: &[&StatementLine], number: i64| {
        lines
            .iter()
            .find(|line| line.transaction_number == number)
            .map(|line| (*line).clone())
    };
    RevisionChanges {
        opening_balance: moved(previous.opening_balance, current.opening_balance),
        closing_balance: moved(previous.closing_balance, current.closing_balance),
        lines_added: after
            .iter()
            .filter(|line| find(&before, line.transaction_number).is_none())
            .map(|line| (*line).clone())
            .collect(),
        lines_removed: before
            .iter()
            .filter(|line| find(&after, line.transaction_number).is_none())
            .map(|line| (*line).clone())
            .collect(),
        amounts_changed: after
            .iter()
            .filter_map(|line| {
                let was = find(&before, line.transaction_number)?;
                (was.amount != line.amount).then(|| LineChange {
                    transaction_number: line.transaction_number,
                    request_id: line.request_id.clone(),
                    before: was.amount,
                    after: line.amount,
                })
            })
            .collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    StatementNotIssued,
    BankDidNotAnswer,
    StatementDoesNotAddUp,
    Matched,
    DifferencesFound,
}

impl RunOutcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::StatementNotIssued => "STATEMENT_NOT_ISSUED",
            Self::BankDidNotAnswer => "BANK_DID_NOT_ANSWER",
            Self::StatementDoesNotAddUp => "STATEMENT_DOES_NOT_ADD_UP",
            Self::Matched => "MATCHED",
            Self::DifferencesFound => "DIFFERENCES_FOUND",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::StatementNotIssued,
            Self::BankDidNotAnswer,
            Self::StatementDoesNotAddUp,
            Self::Matched,
            Self::DifferencesFound,
        ]
        .into_iter()
        .find(|outcome| outcome.name() == name)
    }

    pub fn reconciled(self) -> bool {
        matches!(self, Self::Matched | Self::DifferencesFound)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifferenceKind {
    OnlyAtTheBank,
    OnlyInOurRecords,
    AmountDiffers,
    BookedTwiceAtTheBank,
}

impl DifferenceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::OnlyAtTheBank => "ONLY_AT_THE_BANK",
            Self::OnlyInOurRecords => "ONLY_IN_OUR_RECORDS",
            Self::AmountDiffers => "AMOUNT_DIFFERS",
            Self::BookedTwiceAtTheBank => "BOOKED_TWICE_AT_THE_BANK",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::OnlyAtTheBank,
            Self::OnlyInOurRecords,
            Self::AmountDiffers,
            Self::BookedTwiceAtTheBank,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifferenceState {
    Open,
    Investigating,
    Resolved,
}

impl DifferenceState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Investigating => "INVESTIGATING",
            Self::Resolved => "RESOLVED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Open, Self::Investigating, Self::Resolved]
            .into_iter()
            .find(|state| state.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifferenceAction {
    Investigate,
    Resolve,
}

impl DifferenceAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Investigate => "INVESTIGATE",
            Self::Resolve => "RESOLVE",
        }
    }

    pub fn state_after(self) -> DifferenceState {
        match self {
            Self::Investigate => DifferenceState::Investigating,
            Self::Resolve => DifferenceState::Resolved,
        }
    }

    pub fn allowed_from(self, state: DifferenceState) -> bool {
        match self {
            Self::Investigate => state == DifferenceState::Open,
            Self::Resolve => state != DifferenceState::Resolved,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ours {
    pub status: TransferStatus,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub request_id: String,
    pub ours: Option<Ours>,
    pub bank_amounts: Vec<i64>,
    pub window_closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Matched,
    NotYetDecided,
    Differs(DifferenceKind),
}

pub fn judge(evidence: &Evidence) -> Finding {
    let moved = evidence
        .ours
        .filter(|ours| ours.status.moved_money() == Some(true));
    match (evidence.bank_amounts.as_slice(), moved) {
        ([_, _, ..], _) => Finding::Differs(DifferenceKind::BookedTwiceAtTheBank),
        ([_], None) => Finding::Differs(DifferenceKind::OnlyAtTheBank),
        ([bank], Some(ours)) if *bank == ours.amount => Finding::Matched,
        ([_], Some(_)) => Finding::Differs(DifferenceKind::AmountDiffers),
        ([], Some(_)) if evidence.window_closed => {
            Finding::Differs(DifferenceKind::OnlyInOurRecords)
        }
        ([], Some(_)) => Finding::NotYetDecided,
        ([], None) => Finding::Matched,
    }
}

pub fn last_due_day(local_now: PrimitiveDateTime, reconcile_at: Time) -> Date {
    let today = local_now.date();
    let closed = if local_now.time() >= reconcile_at {
        today
    } else {
        today.previous_day().unwrap_or(today)
    };
    closed.previous_day().unwrap_or(closed)
}

pub fn day_named(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

pub fn day_text(day: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        day.year(),
        u8::from(day.month()),
        day.day()
    )
}

pub fn time_of_day_named(text: &str) -> Option<Time> {
    let (hour, minute) = text.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementRun {
    pub id: i64,
    pub day: Date,
    pub outcome: RunOutcome,
    pub attempts: i32,
    pub matched: i32,
    pub differences: i32,
    pub first_tried_at: OffsetDateTime,
    pub last_tried_at: OffsetDateTime,
    pub reconciled_at: Option<OffsetDateTime>,
    pub revision: Option<i32>,
    pub rechecks: i32,
    pub last_rechecked_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub id: i64,
    pub request_id: String,
    pub kind: DifferenceKind,
    pub state: DifferenceState,
    pub day: Date,
    pub our_status: Option<String>,
    pub our_amount: Option<i64>,
    pub bank_amount: Option<i64>,
    pub bank_lines: i32,
    pub revision: i32,
    pub follows: Option<i64>,
    pub found_at: OffsetDateTime,
    pub resolution: Option<String>,
    pub resolved_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DifferenceChange {
    pub id: i64,
    pub difference_id: i64,
    pub action: String,
    pub state_before: Option<String>,
    pub state_after: String,
    pub changed_by: String,
    pub staff: Option<String>,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub service: Option<String>,
    pub revision: Option<i32>,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankBalance {
    pub revision: i32,
    pub cut_off: OffsetDateTime,
    pub closing_balance: i64,
    pub statement_differences: i64,
    pub booked_after_the_cut_off: i64,
    pub before_the_first_statement: i64,
    pub moved_remittances: i64,
    pub moved_payouts: i64,
    pub moved_other: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceOfADay {
    NothingYet,
    NotDueYet(Date),
    NotReconciled(Date, Option<RunOutcome>),
    Reconciled(Date, BankBalance),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn booked(transaction_number: i64, request_id: &str, amount: i64) -> StatementLine {
        StatementLine {
            transaction_number,
            request_id: request_id.to_owned(),
            amount,
            booked_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    fn issued(opening_balance: i64, lines: Vec<StatementLine>) -> Statement {
        let closing_balance = opening_balance + lines.iter().map(|line| line.amount).sum::<i64>();
        Statement {
            opening_balance,
            closing_balance,
            lines,
        }
    }

    #[test]
    fn a_revision_tells_the_lines_it_added_removed_and_changed_and_the_balances_it_moved() {
        let previous = issued(
            1000,
            vec![
                booked(1, "kept", 100),
                booked(2, "dropped", -50),
                booked(3, "fixed", 30),
            ],
        );
        let current = issued(
            1000,
            vec![
                booked(3, "fixed", 40),
                booked(1, "kept", 100),
                booked(4, "new", 7),
            ],
        );

        let changes = revision_changes(&previous, &current);

        assert_eq!(changes.opening_balance, None);
        assert_eq!(changes.closing_balance, Some((1080, 1147)));
        assert_eq!(changes.lines_added, vec![booked(4, "new", 7)]);
        assert_eq!(changes.lines_removed, vec![booked(2, "dropped", -50)]);
        assert_eq!(
            changes.amounts_changed,
            vec![LineChange {
                transaction_number: 3,
                request_id: "fixed".to_owned(),
                before: 30,
                after: 40,
            }]
        );
        assert!(!previous.same_as(&current));
    }

    #[test]
    fn a_statement_sent_again_in_another_order_is_the_same_revision() {
        let first = issued(500, vec![booked(1, "a", 10), booked(2, "b", -5)]);
        let again = issued(500, vec![booked(2, "b", -5), booked(1, "a", 10)]);
        let other_opening = issued(400, vec![booked(1, "a", 10), booked(2, "b", -5)]);

        assert!(first.same_as(&again));
        assert_eq!(revision_changes(&first, &again), RevisionChanges::default());
        assert!(!first.same_as(&other_opening));
        assert_eq!(
            revision_changes(&first, &other_opening).opening_balance,
            Some((500, 400))
        );
    }

    fn evidence(
        ours: Option<(TransferStatus, i64)>,
        bank: &[i64],
        window_closed: bool,
    ) -> Evidence {
        Evidence {
            request_id: "r-1".to_owned(),
            ours: ours.map(|(status, amount)| Ours { status, amount }),
            bank_amounts: bank.to_vec(),
            window_closed,
        }
    }

    #[test]
    fn a_transfer_that_moved_money_matches_the_one_line_of_the_bank_of_the_same_signed_amount() {
        for status in [TransferStatus::Succeeded, TransferStatus::RefusedButMoved] {
            assert_eq!(
                judge(&evidence(Some((status, -500)), &[-500], false)),
                Finding::Matched
            );
        }
        assert_eq!(
            judge(&evidence(
                Some((TransferStatus::Succeeded, -500)),
                &[500],
                true
            )),
            Finding::Differs(DifferenceKind::AmountDiffers)
        );
        assert_eq!(
            judge(&evidence(
                Some((TransferStatus::Succeeded, -500)),
                &[-400],
                true
            )),
            Finding::Differs(DifferenceKind::AmountDiffers)
        );
    }

    #[test]
    fn a_line_of_the_bank_for_a_transfer_that_moved_no_money_with_us_is_only_at_the_bank() {
        for ours in [
            None,
            Some((TransferStatus::Failed, 500)),
            Some((TransferStatus::Cancelled, 500)),
            Some((TransferStatus::Pending, 500)),
        ] {
            assert_eq!(
                judge(&evidence(ours, &[500], false)),
                Finding::Differs(DifferenceKind::OnlyAtTheBank),
                "{ours:?}"
            );
        }
    }

    #[test]
    fn a_transfer_without_a_line_is_only_in_our_records_once_the_statement_of_the_next_day_is_in() {
        let paid = Some((TransferStatus::Succeeded, 500));

        assert_eq!(judge(&evidence(paid, &[], false)), Finding::NotYetDecided);
        assert_eq!(
            judge(&evidence(paid, &[], true)),
            Finding::Differs(DifferenceKind::OnlyInOurRecords)
        );
        assert_eq!(
            judge(&evidence(Some((TransferStatus::Failed, 500)), &[], true)),
            Finding::Matched
        );
        assert_eq!(judge(&evidence(None, &[], true)), Finding::Matched);
    }

    #[test]
    fn two_lines_of_the_bank_for_one_request_are_booked_twice_whatever_we_recorded() {
        assert_eq!(
            judge(&evidence(
                Some((TransferStatus::Succeeded, 500)),
                &[500, 500],
                true
            )),
            Finding::Differs(DifferenceKind::BookedTwiceAtTheBank)
        );
        assert_eq!(
            judge(&evidence(None, &[500, -500], false)),
            Finding::Differs(DifferenceKind::BookedTwiceAtTheBank)
        );
    }

    fn line(transaction_number: i64, amount: i64) -> StatementLine {
        StatementLine {
            transaction_number,
            request_id: "r-1".to_owned(),
            amount,
            booked_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_statement_adds_up_when_its_opening_balance_and_lines_make_its_closing_balance() {
        let statement = |closing, lines: Vec<StatementLine>| Statement {
            opening_balance: 1000,
            closing_balance: closing,
            lines,
        };

        assert!(statement(1000, vec![]).adds_up());
        assert!(statement(700, vec![line(1, 200), line(2, -500)]).adds_up());
        assert!(!statement(800, vec![line(1, 200), line(2, -500)]).adds_up());
        assert!(!statement(0, vec![line(1, i64::MAX)]).adds_up());
    }

    fn at(day: &str, hour: u8, minute: u8) -> PrimitiveDateTime {
        PrimitiveDateTime::new(
            day_named(day).unwrap(),
            Time::from_hms(hour, minute, 0).unwrap(),
        )
    }

    #[test]
    fn the_last_day_due_is_yesterday_from_the_time_of_the_run_and_the_day_before_until_then() {
        let six = time_of_day_named("06:00").unwrap();

        assert_eq!(
            last_due_day(at("2026-12-07", 6, 0), six),
            day_named("2026-12-06").unwrap()
        );
        assert_eq!(
            last_due_day(at("2026-12-07", 23, 59), six),
            day_named("2026-12-06").unwrap()
        );
        assert_eq!(
            last_due_day(at("2026-12-07", 5, 59), six),
            day_named("2026-12-05").unwrap()
        );
        assert_eq!(
            last_due_day(at("2027-01-01", 0, 0), time_of_day_named("00:00").unwrap()),
            day_named("2026-12-31").unwrap()
        );
    }

    #[test]
    fn a_day_and_a_time_of_day_are_read_only_in_their_one_form() {
        assert_eq!(day_text(day_named("2026-02-28").unwrap()), "2026-02-28");
        for refused in [
            "2026-02-30",
            "2026-2-28",
            "26-02-28",
            "2026-02-28-1",
            "",
            "today",
        ] {
            assert_eq!(day_named(refused), None, "{refused}");
        }
        assert_eq!(time_of_day_named("23:59"), Time::from_hms(23, 59, 0).ok());
        for refused in ["24:00", "6:00", "06:60", "06", "06:00:00", ""] {
            assert_eq!(time_of_day_named(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_person_investigates_only_an_open_difference_and_resolves_any_that_is_not_resolved() {
        use DifferenceState::{Investigating, Open, Resolved};

        assert!(DifferenceAction::Investigate.allowed_from(Open));
        assert!(!DifferenceAction::Investigate.allowed_from(Investigating));
        assert!(!DifferenceAction::Investigate.allowed_from(Resolved));
        assert!(DifferenceAction::Resolve.allowed_from(Open));
        assert!(DifferenceAction::Resolve.allowed_from(Investigating));
        assert!(!DifferenceAction::Resolve.allowed_from(Resolved));
    }

    #[test]
    fn a_masked_account_number_shows_only_its_last_four_characters() {
        assert_eq!(masked("1002-12345678"), "****5678");
        assert_eq!(masked("12345"), "****2345");
        assert_eq!(masked("1234"), "****");
        assert_eq!(masked("123"), "****");
        assert_eq!(masked(""), "****");
    }

    fn company() -> CompanyAccount {
        CompanyAccount {
            bank_name: "jaypay-company".to_owned(),
            bank_account_number: "123-333-9999".to_owned(),
        }
    }

    #[test]
    fn a_charge_answers_the_status_codes_of_the_finished_event() {
        assert_eq!(ChargeStatus::of(TransferStatus::Succeeded).code(), 0);
        assert_eq!(ChargeStatus::of(TransferStatus::Failed).code(), 1);
        assert_eq!(ChargeStatus::of(TransferStatus::Cancelled).code(), 1);
        assert_eq!(ChargeStatus::of(TransferStatus::Pending).code(), 2);
    }

    #[test]
    fn a_rollback_finishes_when_the_refund_landed_or_no_charge_did() {
        assert_eq!(
            RollbackOutcome::of(TransferStatus::Succeeded),
            RollbackOutcome::Finished
        );
        assert_eq!(
            RollbackOutcome::of(TransferStatus::Cancelled),
            RollbackOutcome::Finished
        );
        assert_eq!(
            RollbackOutcome::of(TransferStatus::Pending),
            RollbackOutcome::Unconfirmed
        );
        assert_eq!(
            RollbackOutcome::of(TransferStatus::Failed),
            RollbackOutcome::Refused
        );
    }

    #[test]
    fn a_refund_goes_back_the_way_the_charge_came() {
        let charge = company().receive(
            "recharge-7",
            Some("KB".to_owned()),
            Some("1-2".to_owned()),
            300,
        );

        assert_eq!(
            charge.reversed("recharge-7-refund"),
            company().send(
                "recharge-7-refund",
                Some("KB".to_owned()),
                Some("1-2".to_owned()),
                300
            )
        );
    }

    #[test]
    fn a_transfer_stored_from_another_company_account_is_sent_again_with_the_same_receiver_and_amount()
     {
        let stored = BankTransfer {
            from_bank_name: Some("jaypay".to_owned()),
            from_bank_account_number: Some("an-older-company-account".to_owned()),
            ..company().send("t-1", Some("KB".to_owned()), Some("779".to_owned()), 2000)
        };

        assert!(company().sends_again(
            &stored,
            &company().send("t-1", Some("KB".to_owned()), Some("779".to_owned()), 2000)
        ));
        assert!(!company().sends_again(
            &stored,
            &company().send("t-1", Some("KB".to_owned()), Some("779".to_owned()), 2001)
        ));
    }

    #[test]
    fn an_account_number_of_digits_is_the_same_however_it_is_separated_and_any_other_as_it_is_written()
     {
        for (one, other, same) in [
            ("110-123", " 110 123 ", true),
            ("110-123", "110123", true),
            ("110-123", "0110-123", false),
            ("0110-123", "0110123", true),
            ("110-123", "110-124", false),
            ("100-1-refused", "1001-refused", false),
            ("100-1-refused", " 100-1-refused ", true),
            ("100-1-refused", "100-1-Refused", false),
            ("-", "--", false),
            ("-", " - ", true),
        ] {
            assert_eq!(same_account_number(one, other), same, "{one} {other}");
            assert_eq!(same_account_number(other, one), same, "{other} {one}");
        }
        assert!(company().is_written_as("1233339999"));
        assert!(company().is_written_as(" 123 333 9999 "));
        assert!(!company().is_written_as("123-333-99990"));
        assert!(!company().holds("1233339999"));
    }

    #[test]
    fn a_request_id_is_1_to_64_letters_digits_dashes_or_underscores() {
        assert!(well_formed_request_id("transfer-1_a"));
        assert!(well_formed_request_id(&"x".repeat(64)));
        assert!(!well_formed_request_id(""));
        assert!(!well_formed_request_id(&"x".repeat(65)));
        assert!(!well_formed_request_id("has space"));
        assert!(!well_formed_request_id("ü"));
    }

    #[test]
    fn names_every_status_as_it_is_stored() {
        for status in [
            TransferStatus::Pending,
            TransferStatus::Succeeded,
            TransferStatus::Failed,
            TransferStatus::Cancelled,
            TransferStatus::RefusedButMoved,
        ] {
            assert_eq!(TransferStatus::named(status.name()), Some(status));
        }
        assert_eq!(TransferStatus::named("pending"), None);
        for code in RefusalCode::ALL {
            assert_eq!(RefusalCode::named(code.name()), Some(code));
        }
        for reason in [FailureReason::BankRefused, FailureReason::NeverReceived] {
            assert_eq!(FailureReason::named(reason.name()), Some(reason));
        }
    }

    fn refusal() -> Refusal {
        Refusal {
            code: RefusalCode::LimitExceeded,
            message: "Daily limit exceeded".to_owned(),
        }
    }

    fn received(decision: BankDecision, money_moved: bool) -> BankLookup {
        BankLookup::Received {
            decision,
            money_moved,
        }
    }

    #[test]
    fn each_answer_of_an_inquiry_settles_the_row_by_the_decision_and_whether_money_moved() {
        let cases = [
            (
                received(BankDecision::Accepted, true),
                TransferStatus::Succeeded,
                None,
                Inquiry::Applied,
            ),
            (
                received(BankDecision::Accepted, false),
                TransferStatus::Pending,
                None,
                Inquiry::StillProcessing,
            ),
            (
                received(BankDecision::Refused(refusal()), false),
                TransferStatus::Failed,
                Some(FailureReason::BankRefused),
                Inquiry::Refused,
            ),
            (
                received(BankDecision::Refused(refusal()), true),
                TransferStatus::RefusedButMoved,
                None,
                Inquiry::RefusedButMoved,
            ),
            (
                BankLookup::NeverReceived,
                TransferStatus::Failed,
                Some(FailureReason::NeverReceived),
                Inquiry::NeverReceived,
            ),
            (
                BankLookup::Cancelled,
                TransferStatus::Cancelled,
                None,
                Inquiry::Voided,
            ),
        ];
        for (lookup, status, failure, inquiry) in cases {
            let settlement = Settlement::after(&lookup);
            assert_eq!(settlement.status, status, "{}", lookup.name());
            assert_eq!(settlement.failure, failure, "{}", lookup.name());
            assert_eq!(Inquiry::of(&settlement), inquiry, "{}", lookup.name());
        }
    }

    #[test]
    fn a_transfer_the_bank_refused_but_moved_counts_as_moved_money_everywhere() {
        assert_eq!(TransferStatus::RefusedButMoved.moved_money(), Some(true));
        assert_eq!(
            Voiding::of(TransferStatus::RefusedButMoved),
            Voiding::Applied
        );
        assert_eq!(
            ChargeStatus::of(TransferStatus::RefusedButMoved),
            ChargeStatus::Succeeded
        );
        assert_eq!(
            RollbackOutcome::of(TransferStatus::RefusedButMoved),
            RollbackOutcome::Finished
        );
    }
}
