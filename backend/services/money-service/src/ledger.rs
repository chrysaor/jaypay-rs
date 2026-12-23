use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::domain::{ChangeType, NewHold, PaidTwice, Payee, PaymentRefund};

pub const FINGERPRINT_VERSION: i16 = 1;

pub const TOP_UP_FLOW: &str = "money-service";

pub fn staff_named(staff: &str) -> String {
    format!("staff:{staff}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    TopUp,
    Credit,
    DebitToBank,
    TransferToBank,
    Payment,
    Reversal,
    Refund,
    Payout,
    PayoutConfirmation,
    TransferConfirmation,
    PaymentRefund,
    PaymentRefundVoid,
    BankClaimAnswer,
    BankClaimPaidTwice,
    BankClaimRecovery,
    Adjustment,
    DirectTopUpSettlement,
    HoldOpen,
    HoldRelease,
    HoldCapture,
    HoldExpire,
}

macro_rules! scopes {
    ($($scope:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Scope {
            $($scope),+
        }

        impl Scope {
            pub const ALL: &'static [Self] = &[$(Self::$scope),+];

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$scope => $name),+
                }
            }
        }
    };
}

scopes! {
    Change => "CHANGE",
    Reversal => "REVERSAL",
    Payout => "PAYOUT",
    PayoutConfirmation => "PAYOUT_CONFIRMATION",
    TransferConfirmation => "TRANSFER_CONFIRMATION",
    PaymentRefund => "PAYMENT_REFUND",
    PaymentRefundVoid => "PAYMENT_REFUND_VOID",
    BankClaimAnswer => "BANK_CLAIM_ANSWER",
    BankClaimPaidTwice => "BANK_CLAIM_PAID_TWICE",
    BankClaimRecovery => "BANK_CLAIM_RECOVERY",
    Adjustment => "ADJUSTMENT",
    DirectTopUpSettlement => "DIRECT_TOP_UP_SETTLEMENT",
    Hold => "HOLD",
    HoldEnd => "HOLD_END",
}

impl Scope {
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|scope| scope.name() == name)
    }
}

impl Operation {
    pub const ALL: &'static [Self] = &[
        Self::TopUp,
        Self::Credit,
        Self::DebitToBank,
        Self::TransferToBank,
        Self::Payment,
        Self::Reversal,
        Self::Refund,
        Self::Payout,
        Self::PayoutConfirmation,
        Self::TransferConfirmation,
        Self::PaymentRefund,
        Self::PaymentRefundVoid,
        Self::BankClaimAnswer,
        Self::BankClaimPaidTwice,
        Self::BankClaimRecovery,
        Self::Adjustment,
        Self::DirectTopUpSettlement,
        Self::HoldOpen,
        Self::HoldRelease,
        Self::HoldCapture,
        Self::HoldExpire,
    ];

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|operation| operation.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TopUp => "TOP_UP",
            Self::Credit => "CREDIT",
            Self::DebitToBank => "DEBIT_TO_BANK",
            Self::TransferToBank => "TRANSFER_TO_BANK",
            Self::Payment => "PAYMENT",
            Self::Reversal => "REVERSAL",
            Self::Refund => "REFUND",
            Self::Payout => "PAYOUT",
            Self::PayoutConfirmation => "PAYOUT_CONFIRMATION",
            Self::TransferConfirmation => "TRANSFER_CONFIRMATION",
            Self::PaymentRefund => "PAYMENT_REFUND",
            Self::PaymentRefundVoid => "PAYMENT_REFUND_VOID",
            Self::BankClaimAnswer => "BANK_CLAIM_ANSWER",
            Self::BankClaimPaidTwice => "BANK_CLAIM_PAID_TWICE",
            Self::BankClaimRecovery => "BANK_CLAIM_RECOVERY",
            Self::Adjustment => "ADJUSTMENT",
            Self::DirectTopUpSettlement => "DIRECT_TOP_UP_SETTLEMENT",
            Self::HoldOpen => "HOLD_OPEN",
            Self::HoldRelease => "HOLD_RELEASE",
            Self::HoldCapture => "HOLD_CAPTURE",
            Self::HoldExpire => "HOLD_EXPIRE",
        }
    }

    pub fn scope(self) -> Scope {
        match self {
            Self::TopUp
            | Self::Credit
            | Self::DebitToBank
            | Self::TransferToBank
            | Self::Payment
            | Self::Refund => Scope::Change,
            Self::Reversal => Scope::Reversal,
            Self::Payout => Scope::Payout,
            Self::PayoutConfirmation => Scope::PayoutConfirmation,
            Self::TransferConfirmation => Scope::TransferConfirmation,
            Self::PaymentRefund => Scope::PaymentRefund,
            Self::PaymentRefundVoid => Scope::PaymentRefundVoid,
            Self::BankClaimAnswer => Scope::BankClaimAnswer,
            Self::BankClaimPaidTwice => Scope::BankClaimPaidTwice,
            Self::BankClaimRecovery => Scope::BankClaimRecovery,
            Self::Adjustment => Scope::Adjustment,
            Self::DirectTopUpSettlement => Scope::DirectTopUpSettlement,
            Self::HoldOpen => Scope::Hold,
            Self::HoldRelease | Self::HoldCapture | Self::HoldExpire => Scope::HoldEnd,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    caller: Option<String>,
    operation: Operation,
    business_id: String,
    payload: Vec<(&'static str, String)>,
    checked: Map<String, Value>,
}

impl Command {
    fn new(caller: Option<&str>, operation: Operation, business_id: &str) -> Self {
        Self {
            caller: caller.map(str::to_owned),
            operation,
            business_id: business_id.to_owned(),
            payload: Vec::new(),
            checked: Map::new(),
        }
    }

    fn with(mut self, name: &'static str, value: impl ToString) -> Self {
        self.payload.push((name, value.to_string()));
        self
    }

    fn checked_against(mut self, name: &str, value: Option<impl Into<Value>>) -> Self {
        if let Some(value) = value {
            self.checked.insert(name.to_owned(), value.into());
        }
        self
    }

    fn of_a_wallet(self, membership_id: &str, amount: i64) -> Self {
        self.with("membershipId", membership_id)
            .with("amount", amount)
    }

    pub fn top_up(request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self::new(Some(TOP_UP_FLOW), Operation::TopUp, request_id)
            .of_a_wallet(membership_id, amount)
    }

    pub fn credit(
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Self {
        Self::new(caller, Operation::Credit, request_id).of_a_wallet(membership_id, amount)
    }

    pub fn debit_to_bank(
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Self {
        Self::new(caller, Operation::DebitToBank, request_id).of_a_wallet(membership_id, amount)
    }

    pub fn transfer_to_bank(
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Self {
        Self::new(caller, Operation::TransferToBank, request_id).of_a_wallet(membership_id, amount)
    }

    pub fn payment(
        caller: Option<&str>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
        payee: &Payee,
    ) -> Self {
        Self::new(caller, Operation::Payment, request_id)
            .of_a_wallet(membership_id, amount)
            .with("merchantId", &payee.merchant_id)
            .with("fee", payee.fee)
    }

    pub fn reversal(
        caller: Option<&str>,
        change_type: ChangeType,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Self {
        Self::new(caller, Operation::Reversal, request_id)
            .with("changeType", change_type.name())
            .of_a_wallet(membership_id, amount)
    }

    pub fn refund(
        caller: Option<&str>,
        request_id: &str,
        refunded_request_id: &str,
        ahead_of_bank: bool,
    ) -> Self {
        Self::new(caller, Operation::Refund, request_id)
            .with("refundedRequestId", refunded_request_id)
            .with("aheadOfBank", ahead_of_bank)
    }

    pub fn payout(
        caller: Option<&str>,
        payment_id: &str,
        debit_request_id: &str,
        merchant_id: &str,
        amount: i64,
        offset: i64,
        fee: Option<i64>,
    ) -> Self {
        Self::new(caller, Operation::Payout, payment_id)
            .with("debitRequestId", debit_request_id)
            .with("merchantId", merchant_id)
            .with("amount", amount)
            .with("offset", offset)
            .checked_against("fee", fee)
    }

    pub fn payout_confirmation(caller: Option<&str>, payment_id: &str) -> Self {
        Self::new(caller, Operation::PayoutConfirmation, payment_id)
    }

    pub fn transfer_confirmation(caller: Option<&str>, debit_request_id: &str) -> Self {
        Self::new(caller, Operation::TransferConfirmation, debit_request_id)
    }

    pub fn payment_refund(caller: Option<&str>, refund: &PaymentRefund) -> Self {
        Self::new(caller, Operation::PaymentRefund, &refund.key())
            .with("debitRequestId", &refund.debit_request_id)
            .with("payerId", &refund.payer_id)
            .with("merchantId", &refund.merchant_id)
            .with("amount", refund.amount)
            .with("fee", refund.fee)
            .with("afterPayout", refund.after_payout)
    }

    pub fn payment_refund_void(caller: Option<&str>, refund_key: &str) -> Self {
        Self::new(caller, Operation::PaymentRefundVoid, refund_key)
    }

    pub fn bank_claim_answer(
        caller: Option<&str>,
        debit_request_id: &str,
        bank_paid: bool,
    ) -> Self {
        Self::new(caller, Operation::BankClaimAnswer, debit_request_id).with("bankPaid", bank_paid)
    }

    pub fn bank_claim_paid_twice(caller: Option<&str>, paid: &PaidTwice) -> Self {
        Self::new(
            caller,
            Operation::BankClaimPaidTwice,
            &paid.debit_request_id,
        )
        .with("paymentId", &paid.payment_id)
        .with("merchantId", &paid.merchant_id)
        .with("amount", paid.amount)
    }

    pub fn bank_claim_recovery(caller: Option<&str>, debit_request_id: &str) -> Self {
        Self::new(caller, Operation::BankClaimRecovery, debit_request_id)
    }

    pub fn adjustment(
        caller: Option<&str>,
        entry_key: &str,
        amount: i64,
        incident: &str,
        lines: &str,
    ) -> Self {
        Self::new(caller, Operation::Adjustment, entry_key)
            .of_an_adjustment(amount, incident, lines)
    }

    pub fn direct_top_up_settlement(
        caller: Option<&str>,
        entry_key: &str,
        amount: i64,
        incident: &str,
        lines: &str,
    ) -> Self {
        Self::new(caller, Operation::DirectTopUpSettlement, entry_key)
            .of_an_adjustment(amount, incident, lines)
    }

    fn of_an_adjustment(self, amount: i64, incident: &str, lines: &str) -> Self {
        self.with("amount", amount)
            .with("incident", incident)
            .with("lines", lines)
    }

    pub fn hold_open(caller: &str, hold: &NewHold) -> Self {
        let mut command = Self::new(Some(caller), Operation::HoldOpen, &hold.key)
            .with("accountType", hold.account.kind.name())
            .with("accountOwner", &hold.account.owner)
            .with("amount", hold.amount)
            .with("expiresInSeconds", hold.expires_in_seconds);
        for line in &hold.counter_lines {
            command = command
                .with("counterAccountType", line.account.kind.name())
                .with("counterAccountOwner", &line.account.owner)
                .with("counterAmount", line.amount);
        }
        command
    }

    pub fn hold_release(caller: &str, hold_key: &str) -> Self {
        Self::new(Some(caller), Operation::HoldRelease, hold_key)
    }

    pub fn hold_capture(caller: &str, hold_key: &str) -> Self {
        Self::new(Some(caller), Operation::HoldCapture, hold_key)
    }

    pub fn hold_expire(caller: &str, hold_key: &str) -> Self {
        Self::new(Some(caller), Operation::HoldExpire, hold_key)
    }

    pub fn caller(&self) -> Option<&str> {
        self.caller.as_deref()
    }

    pub fn operation(&self) -> Operation {
        self.operation
    }

    pub fn business_id(&self) -> &str {
        &self.business_id
    }

    pub fn checked(&self) -> Option<Value> {
        (!self.checked.is_empty()).then(|| Value::Object(self.checked.clone()))
    }

    pub fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        let mut part = |text: &str| {
            hash.update(u64::try_from(text.len()).unwrap_or(u64::MAX).to_be_bytes());
            hash.update(text.as_bytes());
        };
        part(self.operation.name());
        part(&self.business_id);
        for (name, value) in &self.payload {
            part(name);
            part(value);
        }
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub fn is(&self, recorded: &Recorded) -> Option<bool> {
        (recorded.fingerprint_version == FINGERPRINT_VERSION)
            .then(|| recorded.fingerprint == self.fingerprint())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub fingerprint: String,
    pub fingerprint_version: i16,
    pub result: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_is_found_by_its_name_and_no_other_name_finds_one() {
        for operation in Operation::ALL {
            assert_eq!(Operation::named(operation.name()), Some(*operation));
        }
        assert_eq!(Operation::named("CHANGE"), None);
        assert_eq!(Operation::named("top_up"), None);
    }

    #[test]
    fn every_scope_is_found_by_its_name_and_no_other_name_finds_one() {
        for scope in Scope::ALL {
            assert_eq!(Scope::named(scope.name()), Some(*scope));
        }
        assert_eq!(Scope::named("WALLET"), None);
        assert_eq!(Scope::named("change"), None);
    }

    fn payee(merchant_id: &str, fee: i64) -> Payee {
        Payee {
            merchant_id: merchant_id.to_owned(),
            fee,
        }
    }

    #[test]
    fn the_fingerprint_of_a_command_does_not_depend_on_its_caller() {
        assert_eq!(
            Command::credit(Some("payment-service"), "r-1", "7", 300).fingerprint(),
            Command::credit(None, "r-1", "7", 300).fingerprint()
        );
    }

    #[test]
    fn every_field_of_a_command_changes_its_fingerprint() {
        let command = Command::payment(None, "r-1", "7", 300, &payee("9", 3));
        for other in [
            Command::payment(None, "r-2", "7", 300, &payee("9", 3)),
            Command::payment(None, "r-1", "8", 300, &payee("9", 3)),
            Command::payment(None, "r-1", "7", 301, &payee("9", 3)),
            Command::payment(None, "r-1", "7", 300, &payee("10", 3)),
            Command::payment(None, "r-1", "7", 300, &payee("9", 4)),
            Command::debit_to_bank(None, "r-1", "7", 300),
            Command::transfer_to_bank(None, "r-1", "7", 300),
        ] {
            assert_ne!(command.fingerprint(), other.fingerprint(), "{other:?}");
        }
    }

    #[test]
    fn the_fee_a_payout_is_checked_against_is_kept_apart_from_its_fingerprint() {
        let first = Command::payout(None, "7", "payment-7-decrease", "3", 2910, 0, Some(90));
        let after_a_refund =
            Command::payout(None, "7", "payment-7-decrease", "3", 2910, 0, Some(60));

        assert_eq!(first.fingerprint(), after_a_refund.fingerprint());
        assert_eq!(first.checked(), Some(serde_json::json!({"fee": 90})));
        assert_eq!(
            after_a_refund.checked(),
            Some(serde_json::json!({"fee": 60}))
        );
        assert_eq!(
            Command::payout(None, "7", "payment-7-decrease", "3", 2910, 0, None).checked(),
            None
        );
        assert_eq!(Command::payout_confirmation(None, "7").checked(), None);
    }

    #[test]
    fn two_fields_that_join_to_the_same_text_have_other_fingerprints() {
        assert_ne!(
            Command::credit(None, "r-1", "71", 2).fingerprint(),
            Command::credit(None, "r-1", "7", 12).fingerprint()
        );
    }

    #[test]
    fn a_record_of_another_fingerprint_version_is_not_compared() {
        let command = Command::credit(None, "r-1", "7", 300);
        let recorded = Recorded {
            fingerprint: command.fingerprint(),
            fingerprint_version: FINGERPRINT_VERSION + 1,
            result: "SUCCEEDED".to_owned(),
        };
        assert_eq!(command.is(&recorded), None);
    }

    #[test]
    fn the_fingerprint_of_version_1_stays_what_it_was() {
        assert_eq!(
            Command::credit(None, "r-1", "7", 300).fingerprint(),
            "c8d9f687d34de3ac9d74fc4a13b16a40c88d3395bf2479231f0632ca3ff7502d"
        );
    }
}
