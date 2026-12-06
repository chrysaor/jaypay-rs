use std::{fmt, time::Duration};

use sha2::{Digest, Sha256};
use time::OffsetDateTime;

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
    Paid,
    Refused,
}

impl PayoutStatus {
    pub const ALL: [PayoutStatus; 3] = [
        PayoutStatus::Unconfirmed,
        PayoutStatus::Paid,
        PayoutStatus::Refused,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PayoutStatus::Unconfirmed => "UNCONFIRMED",
            PayoutStatus::Paid => "PAID",
            PayoutStatus::Refused => "REFUSED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerAnswer {
    Recorded,
    Refused,
    NotAnswered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountOnFile {
    Missing,
    NotValid(BankAccount),
    Valid(BankAccount),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnpaidReason {
    MerchantSwitchedOff,
    NoBankAccount,
    BankAccountNotValid,
    LedgerRefused,
    PayoutUnconfirmed,
    PayoutRefused,
    PayoutNotSettled,
    NotTried,
}

impl UnpaidReason {
    pub const ALL: [UnpaidReason; 8] = [
        UnpaidReason::MerchantSwitchedOff,
        UnpaidReason::NoBankAccount,
        UnpaidReason::BankAccountNotValid,
        UnpaidReason::LedgerRefused,
        UnpaidReason::PayoutUnconfirmed,
        UnpaidReason::PayoutRefused,
        UnpaidReason::PayoutNotSettled,
        UnpaidReason::NotTried,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MerchantSwitchedOff => "MERCHANT_SWITCHED_OFF",
            Self::NoBankAccount => "NO_BANK_ACCOUNT",
            Self::BankAccountNotValid => "BANK_ACCOUNT_NOT_VALID",
            Self::LedgerRefused => "LEDGER_REFUSED",
            Self::PayoutUnconfirmed => "PAYOUT_UNCONFIRMED",
            Self::PayoutRefused => "PAYOUT_REFUSED",
            Self::PayoutNotSettled => "PAYOUT_NOT_SETTLED",
            Self::NotTried => "NOT_TRIED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }

    pub fn of(
        merchant_switched_on: bool,
        last_payout: Option<PayoutStatus>,
        hold: Option<SettlementHold>,
    ) -> Self {
        if !merchant_switched_on {
            return Self::MerchantSwitchedOff;
        }
        match (last_payout, hold) {
            (Some(PayoutStatus::Unconfirmed), _) => Self::PayoutUnconfirmed,
            (Some(PayoutStatus::Paid), _) => Self::PayoutNotSettled,
            (_, Some(SettlementHold::NoBankAccount)) => Self::NoBankAccount,
            (_, Some(SettlementHold::BankAccountNotValid)) => Self::BankAccountNotValid,
            (_, Some(SettlementHold::LedgerRefused)) => Self::LedgerRefused,
            (Some(PayoutStatus::Refused), None) => Self::PayoutRefused,
            (None, None) => Self::NotTried,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettlementHold {
    NoBankAccount,
    BankAccountNotValid,
    LedgerRefused,
}

impl SettlementHold {
    pub const OF_THE_ACCOUNT: [SettlementHold; 2] = [
        SettlementHold::NoBankAccount,
        SettlementHold::BankAccountNotValid,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoBankAccount => "NO_BANK_ACCOUNT",
            Self::BankAccountNotValid => "BANK_ACCOUNT_NOT_VALID",
            Self::LedgerRefused => "LEDGER_REFUSED",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::NoBankAccount,
            Self::BankAccountNotValid,
            Self::LedgerRefused,
        ]
        .into_iter()
        .find(|hold| hold.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpaidPayment {
    pub payment: Payment,
    pub reason: UnpaidReason,
    pub last_payout: Option<(i64, PayoutStatus)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnpaidOfReason {
    pub reason: UnpaidReason,
    pub payments: i64,
    pub oldest_age_seconds: i64,
}

pub fn unpaid_by_reason(unpaid: &[UnpaidPayment], now: OffsetDateTime) -> Vec<UnpaidOfReason> {
    UnpaidReason::ALL
        .into_iter()
        .map(|reason| {
            let ages = unpaid
                .iter()
                .filter(|waiting| waiting.reason == reason)
                .map(|waiting| waiting.payment.waiting_seconds(now));
            UnpaidOfReason {
                reason,
                payments: ages.clone().count() as i64,
                oldest_age_seconds: ages.max().unwrap_or_default(),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payout {
    pub id: i64,
    pub attempt: PayoutAttempt,
    pub merchant: MembershipId,
    pub amount: i64,
    pub status: PayoutStatus,
    pub requested_at: OffsetDateTime,
    pub answered_at: Option<OffsetDateTime>,
    pub payment_status: PaymentStatus,
    pub last_attempt: bool,
}

impl PayoutStatus {
    pub fn unpaid_reason(self) -> Option<UnpaidReason> {
        match self {
            PayoutStatus::Paid => None,
            PayoutStatus::Unconfirmed => Some(UnpaidReason::PayoutUnconfirmed),
            PayoutStatus::Refused => Some(UnpaidReason::PayoutRefused),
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub next_before: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedFilter {
    pub merchant: MembershipId,
    pub period: Period,
    pub status: Option<PaymentStatus>,
    pub order_id: Option<OrderId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedPayment {
    pub payment: Payment,
    pub order_id: Option<OrderId>,
    pub unpaid: Option<UnpaidReason>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sales {
    pub count: i64,
    pub sales: i64,
    pub fees: i64,
    pub paid_out: i64,
    pub not_paid_out: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantPayout {
    pub id: i64,
    pub request_id: String,
    pub amount: i64,
    pub account: BankAccount,
    pub status: PayoutStatus,
    pub requested_at: OffsetDateTime,
    pub answered_at: Option<OffsetDateTime>,
    pub payments: Vec<(i64, i32)>,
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

pub const DEBIT_NOT_CONFIRMED: &str = "The debit of the payer is not confirmed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: i64,
    pub request: NewPayment,
    pub fee_rate: FeeRate,
    pub charge: Charge,
    pub status: PaymentStatus,
    pub requested_at: OffsetDateTime,
    pub approved_at: Option<OffsetDateTime>,
}

impl Payment {
    pub fn same_request_as(&self, request: &NewPayment) -> bool {
        self.request == *request
    }

    pub fn debit_request_id(&self) -> String {
        format!("payment-{}-decrease", self.id)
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
pub enum Debit {
    Succeeded,
    Failed,
    Unconfirmed,
}

impl Debit {
    pub fn concludes(self) -> Option<PaymentStatus> {
        match self {
            Debit::Succeeded => Some(PaymentStatus::Paid),
            Debit::Failed => Some(PaymentStatus::Failed),
            Debit::Unconfirmed => None,
        }
    }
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
    "Enrolled by its first payment or checkout session at the default fee rate of payment-service";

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

    pub fn status(&self) -> SessionStatus {
        match (&self.taken_by, self.payment().map(|payment| payment.status)) {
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
pub struct PayoutAttempt {
    pub payment_id: i64,
    pub attempt: i32,
    pub account: BankAccount,
}

impl PayoutAttempt {
    pub fn request_id(&self) -> String {
        if self.attempt == 1 {
            format!("settlement-{}", self.payment_id)
        } else {
            format!("settlement-{}-{}", self.payment_id, self.attempt)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lift {
    pub lifted_by: String,
    pub reason: String,
    pub lifted_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutStop {
    pub reason: String,
    pub stopped_at: OffsetDateTime,
    pub lift: Option<Lift>,
}

impl PayoutStop {
    pub fn active(&self) -> bool {
        self.lift.is_none()
    }
}

pub const RECONCILIATION_UNREAD: &str =
    "money-service did not answer the reconciliation of the ledger";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reconciliation {
    pub difference: i64,
    pub unbalanced_entries: i64,
    pub mismatched_wallet_count: i64,
}

impl Reconciliation {
    pub fn balanced(&self) -> bool {
        self.difference == 0 && self.unbalanced_entries == 0 && self.mismatched_wallet_count == 0
    }

    pub fn problem(&self) -> String {
        format!(
            "the ledger does not reconcile: difference {}, unbalancedEntries {}, mismatchedWalletCount {}",
            self.difference, self.unbalanced_entries, self.mismatched_wallet_count
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charge(basis_points: i64, amount: i64) -> Charge {
        FeeRate::new(basis_points)
            .unwrap()
            .charge(Price::new(amount).unwrap())
    }

    #[test]
    fn a_paid_payment_waits_for_one_reason_the_merchant_first_then_its_last_payout_then_its_hold() {
        use PayoutStatus::{Paid, Refused, Unconfirmed};
        use SettlementHold::{BankAccountNotValid, LedgerRefused, NoBankAccount};
        for (switched_on, last_payout, hold, reason) in [
            (
                false,
                Some(Unconfirmed),
                Some(NoBankAccount),
                "MERCHANT_SWITCHED_OFF",
            ),
            (
                true,
                Some(Unconfirmed),
                Some(LedgerRefused),
                "PAYOUT_UNCONFIRMED",
            ),
            (true, Some(Paid), None, "PAYOUT_NOT_SETTLED"),
            (true, Some(Refused), Some(NoBankAccount), "NO_BANK_ACCOUNT"),
            (true, Some(Refused), Some(LedgerRefused), "LEDGER_REFUSED"),
            (true, None, Some(NoBankAccount), "NO_BANK_ACCOUNT"),
            (
                true,
                None,
                Some(BankAccountNotValid),
                "BANK_ACCOUNT_NOT_VALID",
            ),
            (
                true,
                Some(Refused),
                Some(BankAccountNotValid),
                "BANK_ACCOUNT_NOT_VALID",
            ),
            (true, None, Some(LedgerRefused), "LEDGER_REFUSED"),
            (true, Some(Refused), None, "PAYOUT_REFUSED"),
            (true, None, None, "NOT_TRIED"),
        ] {
            assert_eq!(
                UnpaidReason::of(switched_on, last_payout, hold).as_str(),
                reason
            );
        }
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
        assert_eq!(PayoutStatus::Paid.unpaid_reason(), None);
        assert_eq!(
            PayoutStatus::Unconfirmed.unpaid_reason(),
            Some(UnpaidReason::PayoutUnconfirmed)
        );
        assert_eq!(
            PayoutStatus::Refused.unpaid_reason(),
            Some(UnpaidReason::PayoutRefused)
        );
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
            request: session.payment_by(MembershipId::parse("7").unwrap()),
            fee_rate: FeeRate::new(300).unwrap(),
            charge: Charge {
                fee: 90,
                payout: 2910,
            },
            status,
            requested_at: OffsetDateTime::UNIX_EPOCH,
            approved_at: None,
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
            };
        assert!(reconciliation(0, 0, 0).balanced());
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
}
