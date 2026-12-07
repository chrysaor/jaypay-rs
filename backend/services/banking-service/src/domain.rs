use time::OffsetDateTime;

pub const RECHARGE_PREFIX: &str = "recharge-";
pub const REFUND_SUFFIX: &str = "-refund";
pub const LONGEST_REQUEST_ID: usize = 64;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalBankingInfo {
    pub bank_name: Option<String>,
    pub bank_account_number: Option<String>,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub membership_id: Option<String>,
    pub bank_name: Option<String>,
    pub bank_account_number: Option<String>,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredBankAccount {
    pub registered_bank_account_id: i64,
    pub membership_id: Option<String>,
    pub bank_name: Option<String>,
    pub bank_account_number: Option<String>,
    pub linked_status_is_valid: bool,
    pub aggregate_identifier: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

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
