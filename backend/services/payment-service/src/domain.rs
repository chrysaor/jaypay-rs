use time::OffsetDateTime;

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
    pub fn as_str(self) -> &'static str {
        match self {
            PayoutStatus::Unconfirmed => "UNCONFIRMED",
            PayoutStatus::Paid => "PAID",
            PayoutStatus::Refused => "REFUSED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPayment {
    pub request_id: RequestId,
    pub payer: MembershipId,
    pub merchant: MembershipId,
    pub price: Price,
}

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
