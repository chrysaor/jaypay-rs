use sha2::{Digest, Sha256};

use crate::domain::{ChangeType, Payee};

pub const FINGERPRINT_VERSION: i16 = 1;

pub const TOP_UP_FLOW: &str = "money-service";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    TopUp,
    Credit,
    DebitToBank,
    TransferToBank,
    Payment,
    Reversal,
    Refund,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Change,
    Reversal,
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Self::Change => "CHANGE",
            Self::Reversal => "REVERSAL",
        }
    }
}

impl Operation {
    pub fn name(self) -> &'static str {
        match self {
            Self::TopUp => "TOP_UP",
            Self::Credit => "CREDIT",
            Self::DebitToBank => "DEBIT_TO_BANK",
            Self::TransferToBank => "TRANSFER_TO_BANK",
            Self::Payment => "PAYMENT",
            Self::Reversal => "REVERSAL",
            Self::Refund => "REFUND",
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
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    caller: Option<String>,
    operation: Operation,
    business_id: String,
    payload: Vec<(&'static str, String)>,
}

impl Command {
    fn new(caller: Option<&str>, operation: Operation, business_id: &str) -> Self {
        Self {
            caller: caller.map(str::to_owned),
            operation,
            business_id: business_id.to_owned(),
            payload: Vec::new(),
        }
    }

    fn with(mut self, name: &'static str, value: impl ToString) -> Self {
        self.payload.push((name, value.to_string()));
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

    pub fn caller(&self) -> Option<&str> {
        self.caller.as_deref()
    }

    pub fn operation(&self) -> Operation {
        self.operation
    }

    pub fn business_id(&self) -> &str {
        &self.business_id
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
