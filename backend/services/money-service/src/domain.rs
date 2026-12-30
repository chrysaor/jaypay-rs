use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

pub mod cash_day;
pub mod cash_match;
pub mod checkpoint;
pub mod dispatch;
pub mod payout_batch;
pub mod payout_budget;
pub mod payout_progress;
pub mod repair;
pub mod statement;
pub mod steps;

use time::{Date, OffsetDateTime};
use uuid::Uuid;

pub const LONGEST_REQUEST_ID: usize = 64;
pub const LONGEST_NUMBER: usize = 18;
pub const CURRENCY: &str = "KRW";

pub(crate) const CREDIT_PREFIX: &str = "remittance-";
pub(crate) const CREDIT_SUFFIX: &str = "-increase";
pub(crate) const DEBIT_SUFFIX: &str = "-decrease";
const PAYOUT_PREFIX: &str = "payout:";
const PAYOUT_BATCH_PREFIX: &str = "payout-batch:";
const DEBIT_OF_A_PAYMENT_PREFIX: &str = "payment-";
const DEBIT_OF_A_PAYMENT_SUFFIX: &str = "-decrease";
pub(crate) const CONFIRMED_PREFIX: &str = "confirmed:";
pub(crate) const NOT_PAID_PREFIX: &str = "not-paid:";
const PAID_AGAIN_BY: &str = ":again:";
const SENT_AGAIN_IN: &str = ":batch:";
pub(crate) const RECOVERED_PREFIX: &str = "recovered:";
const RETURNED_PREFIX: &str = "returned:";
const REFUND_PREFIX: &str = "refund:";

const HELD_PREFIX: &str = "held:";
const RELEASED_PREFIX: &str = "released:";
const RELEASED_BEFORE_SUFFIX: &str = "-released";
const HELD_BEFORE_SUFFIX: &str = "-held";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchStep {
    Movement,
    Return,
}

impl BatchStep {
    pub fn evidence(self) -> &'static str {
        match self {
            Self::Movement => "MOVEMENT",
            Self::Return => "RETURN",
        }
    }
}

pub fn well_formed_request_id(value: &str) -> bool {
    (1..=LONGEST_REQUEST_ID).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn holds_the_recharge_of(entry_key: &str, request_id: &str) -> bool {
    [
        entry_key.strip_prefix(HELD_PREFIX),
        entry_key.strip_prefix(RELEASED_PREFIX),
        entry_key.strip_suffix(HELD_BEFORE_SUFFIX),
        entry_key.strip_suffix(RELEASED_BEFORE_SUFFIX),
    ]
    .contains(&Some(request_id))
}

pub fn well_formed_number(value: &str) -> bool {
    (1..=LONGEST_NUMBER).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn canonical_number(value: &str) -> bool {
    value
        .parse::<i64>()
        .is_ok_and(|number| number.to_string() == value)
}

pub fn debit_of_the_remittance(request_id: &str) -> Option<String> {
    request_id
        .strip_prefix(CREDIT_PREFIX)?
        .strip_suffix(CREDIT_SUFFIX)
        .filter(|remittance| !remittance.is_empty())
        .map(|remittance| format!("{CREDIT_PREFIX}{remittance}{DEBIT_SUFFIX}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeType {
    Increase,
    Decrease,
}

impl ChangeType {
    pub fn code(self) -> u8 {
        match self {
            Self::Increase => 1,
            Self::Decrease => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Increase => "INCREASE",
            Self::Decrease => "DECREASE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Increase, Self::Decrease]
            .into_iter()
            .find(|kind| kind.name() == name)
    }
}

pub const CHARGE_REFUSED_BUT_MOVED: &str = "CHARGE_REFUSED_BUT_MOVED";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeStatus {
    Pending,
    Succeeded,
    Failed,
    RollbackUnconfirmed,
    Voided,
    ChargeRefusedButMoved,
}

impl ChangeStatus {
    pub fn code(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Succeeded => 1,
            Self::Failed => 2,
            Self::RollbackUnconfirmed => 3,
            Self::Voided => 4,
            Self::ChargeRefusedButMoved => 5,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
            Self::Voided => "VOIDED",
            Self::ChargeRefusedButMoved => CHARGE_REFUSED_BUT_MOVED,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::Succeeded,
            Self::Failed,
            Self::RollbackUnconfirmed,
            Self::Voided,
            Self::ChargeRefusedButMoved,
        ]
        .into_iter()
        .find(|status| status.name() == name)
    }

    pub fn of_applied(applied: bool) -> Self {
        if applied {
            Self::Succeeded
        } else {
            Self::Failed
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotRefundable {
    NoDecrease,
    DecreaseNotApplied,
    AlreadyRefunded { refunded_by: String },
    RefundedInPart,
    NotWaitingForTheBank,
}

impl NotRefundable {
    pub fn name(&self) -> &'static str {
        match self {
            Self::NoDecrease => "NO_DECREASE",
            Self::DecreaseNotApplied => "DECREASE_NOT_APPLIED",
            Self::AlreadyRefunded { .. } => "ALREADY_REFUNDED",
            Self::RefundedInPart => "REFUNDED_IN_PART",
            Self::NotWaitingForTheBank => "NOT_WAITING_FOR_THE_BANK",
        }
    }

    pub fn refunded_by(&self) -> Option<&str> {
        match self {
            Self::AlreadyRefunded { refunded_by } => Some(refunded_by),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voiding {
    Voided,
    Failed,
    Applied,
    NotSettled,
}

impl Voiding {
    pub fn of(stored: ChangeStatus) -> Self {
        match stored {
            ChangeStatus::Voided => Self::Voided,
            ChangeStatus::Failed => Self::Failed,
            ChangeStatus::Succeeded => Self::Applied,
            ChangeStatus::Pending
            | ChangeStatus::RollbackUnconfirmed
            | ChangeStatus::ChargeRefusedButMoved => Self::NotSettled,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Voided => "VOIDED",
            Self::Failed => "FAILED",
            Self::Applied => "APPLIED",
            Self::NotSettled => "NOT_SETTLED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletChange {
    pub request_id: String,
    pub membership_id: String,
    pub change_type: ChangeType,
    pub amount: i64,
    pub status: ChangeStatus,
}

impl WalletChange {
    pub fn pending(
        request_id: &str,
        membership_id: &str,
        change_type: ChangeType,
        amount: i64,
    ) -> Self {
        Self {
            request_id: request_id.to_owned(),
            membership_id: membership_id.to_owned(),
            change_type,
            amount,
            status: ChangeStatus::Pending,
        }
    }

    pub fn voided(
        request_id: &str,
        membership_id: &str,
        change_type: ChangeType,
        amount: i64,
    ) -> Self {
        Self {
            status: ChangeStatus::Voided,
            ..Self::pending(request_id, membership_id, change_type, amount)
        }
    }

    pub fn same_change_as(&self, other: &Self) -> bool {
        self.membership_id == other.membership_id
            && self.change_type == other.change_type
            && self.amount == other.amount
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountType {
    Wallet,
    MerchantPayables,
    MerchantReceivables,
    MerchantWriteOffExpense,
    FeeRevenue,
    Bank,
    DirectTopUpClearing,
    BankTransferClearing,
    RechargeSuspense,
    PaidAheadOfBank,
    Adjustments,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Debit,
    Credit,
}

impl Polarity {
    pub fn balance(self, debits: i64) -> i64 {
        match self {
            Self::Debit => debits,
            Self::Credit => -debits,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Nobody,
    Member,
    Merchant,
    Entry,
    Request,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceKept {
    InTheJournal,
    InTheWallet,
    InABalanceRow(DifferenceScope),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DifferenceScope {
    Merchant,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldsReserved {
    Never,
    InTheWallet,
    InTheBalanceRow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub polarity: Polarity,
    pub owner: Owner,
    pub balance: BalanceKept,
    pub holds: HoldsReserved,
    pub open_items: bool,
    pub reconciled_by: &'static [Invariant],
}

impl Control {
    const fn of_the_journal(polarity: Polarity, owner: Owner) -> Self {
        Self {
            polarity,
            owner,
            balance: BalanceKept::InTheJournal,
            holds: HoldsReserved::Never,
            open_items: false,
            reconciled_by: &Invariant::OF_EVERY_ACCOUNT,
        }
    }

    const fn of_open_items(polarity: Polarity, owner: Owner) -> Self {
        Self {
            open_items: true,
            ..Self::of_the_journal(polarity, owner)
        }
    }
}

impl AccountType {
    pub const ALL: [Self; 11] = [
        Self::Wallet,
        Self::MerchantPayables,
        Self::MerchantReceivables,
        Self::MerchantWriteOffExpense,
        Self::FeeRevenue,
        Self::Bank,
        Self::DirectTopUpClearing,
        Self::BankTransferClearing,
        Self::RechargeSuspense,
        Self::PaidAheadOfBank,
        Self::Adjustments,
    ];

    pub fn control(self) -> Control {
        match self {
            Self::Wallet => Control {
                polarity: Polarity::Credit,
                owner: Owner::Member,
                balance: BalanceKept::InTheWallet,
                holds: HoldsReserved::InTheWallet,
                open_items: false,
                reconciled_by: &[
                    Invariant::JournalNotZero,
                    Invariant::UnbalancedEntry,
                    Invariant::DifferenceNotZero,
                    Invariant::WalletDiffers,
                    Invariant::ReservedDiffers,
                ],
            },
            Self::MerchantPayables => Control {
                polarity: Polarity::Credit,
                owner: Owner::Merchant,
                balance: BalanceKept::InABalanceRow(DifferenceScope::Merchant),
                holds: HoldsReserved::InTheBalanceRow,
                open_items: false,
                reconciled_by: &[
                    Invariant::JournalNotZero,
                    Invariant::UnbalancedEntry,
                    Invariant::DifferenceNotZero,
                    Invariant::AccountBalanceDiffers,
                ],
            },
            Self::MerchantReceivables | Self::MerchantWriteOffExpense => {
                Control::of_the_journal(Polarity::Debit, Owner::Merchant)
            }
            Self::FeeRevenue => Control::of_the_journal(Polarity::Credit, Owner::Nobody),
            Self::Bank | Self::Adjustments => {
                Control::of_the_journal(Polarity::Debit, Owner::Nobody)
            }
            Self::DirectTopUpClearing => Control::of_open_items(Polarity::Debit, Owner::Entry),
            Self::BankTransferClearing => Control::of_open_items(Polarity::Credit, Owner::Entry),
            Self::RechargeSuspense => Control::of_open_items(Polarity::Credit, Owner::Request),
            Self::PaidAheadOfBank => Control {
                reconciled_by: &[
                    Invariant::JournalNotZero,
                    Invariant::UnbalancedEntry,
                    Invariant::DifferenceNotZero,
                    Invariant::BankClaimsDiffer,
                ],
                ..Control::of_the_journal(Polarity::Debit, Owner::Request)
            },
        }
    }

    pub fn keeps_a_balance_row(self) -> bool {
        matches!(self.control().balance, BalanceKept::InABalanceRow(_))
    }

    pub fn differs_for_one_merchant(self) -> bool {
        self.control().balance == BalanceKept::InABalanceRow(DifferenceScope::Merchant)
    }

    pub fn reserves_holds(self) -> bool {
        self.control().holds != HoldsReserved::Never
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wallet => "WALLET",
            Self::MerchantPayables => "MERCHANT_PAYABLES",
            Self::MerchantReceivables => "MERCHANT_RECEIVABLES",
            Self::MerchantWriteOffExpense => "MERCHANT_WRITE_OFF_EXPENSE",
            Self::FeeRevenue => "FEE_REVENUE",
            Self::Bank => "BANK",
            Self::DirectTopUpClearing => "DIRECT_TOP_UP_CLEARING",
            Self::BankTransferClearing => "BANK_TRANSFER_CLEARING",
            Self::RechargeSuspense => "RECHARGE_SUSPENSE",
            Self::PaidAheadOfBank => "PAID_AHEAD_OF_BANK",
            Self::Adjustments => "ADJUSTMENTS",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn owned(self) -> bool {
        self.control().owner != Owner::Nobody
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub kind: AccountType,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceRow {
    pub account: Account,
    pub booked: i64,
    pub reserved: i64,
}

impl Account {
    pub fn new(kind: AccountType, owner: &str) -> Option<Self> {
        (owner.trim().is_empty() != kind.owned()).then(|| Self {
            kind,
            owner: owner.to_owned(),
        })
    }

    fn of(kind: AccountType, owner: &str) -> Self {
        Self {
            kind,
            owner: owner.to_owned(),
        }
    }

    pub fn bank() -> Self {
        Self::of(AccountType::Bank, "")
    }

    pub fn fee_revenue() -> Self {
        Self::of(AccountType::FeeRevenue, "")
    }

    pub fn wallet(membership_id: &str) -> Self {
        Self::of(AccountType::Wallet, membership_id)
    }

    pub fn merchant_payables(merchant_id: &str) -> Self {
        Self::of(AccountType::MerchantPayables, merchant_id)
    }

    pub fn merchant_receivables(merchant_id: &str) -> Self {
        Self::of(AccountType::MerchantReceivables, merchant_id)
    }

    pub fn merchant_write_off_expense(merchant_id: &str) -> Self {
        Self::of(AccountType::MerchantWriteOffExpense, merchant_id)
    }

    pub fn direct_top_up_clearing(entry_key: &str) -> Self {
        Self::of(AccountType::DirectTopUpClearing, entry_key)
    }

    pub fn bank_transfer_clearing(entry_key: &str) -> Self {
        Self::of(AccountType::BankTransferClearing, entry_key)
    }

    pub fn recharge_suspense(request_id: &str) -> Self {
        Self::of(AccountType::RechargeSuspense, request_id)
    }

    pub fn paid_ahead_of_bank(debit_request_id: &str) -> Self {
        Self::of(AccountType::PaidAheadOfBank, debit_request_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub account: Account,
    pub amount: i64,
}

pub const LONGEST_HOLD_SECONDS: u32 = 2_592_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldStatus {
    Open,
    Captured,
    Released,
    Expired,
}

impl HoldStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Captured => "CAPTURED",
            Self::Released => "RELEASED",
            Self::Expired => "EXPIRED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewHold {
    pub(crate) key: String,
    pub(crate) account: Account,
    pub(crate) amount: i64,
    pub(crate) expires_in_seconds: u32,
    pub(crate) counter_lines: Vec<Line>,
}

impl NewHold {
    pub const CAPTURED: [AccountType; 1] = [AccountType::Wallet];
    pub const COUNTER_OF_A_WALLET: [AccountType; 2] =
        [AccountType::MerchantPayables, AccountType::FeeRevenue];

    pub fn new(
        key: &str,
        account: Account,
        amount: i64,
        expires_in_seconds: u32,
        credited: Vec<(Account, i64)>,
    ) -> Option<Self> {
        let mut counter_lines: Vec<Line> = credited
            .into_iter()
            .map(|(account, amount)| Line { account, amount })
            .collect();
        counter_lines.sort_by(|one, other| {
            (one.account.kind.name(), &one.account.owner)
                .cmp(&(other.account.kind.name(), &other.account.owner))
        });
        let each_account_once = counter_lines
            .windows(2)
            .all(|pair| pair[0].account != pair[1].account);
        let hold = Self {
            key: key.to_owned(),
            account,
            amount,
            expires_in_seconds,
            counter_lines,
        };
        (well_formed_request_id(key)
            && hold.account.kind.reserves_holds()
            && well_formed_number(&hold.account.owner)
            && !(hold.account.owner.len() > 1 && hold.account.owner.starts_with('0'))
            && amount > 0
            && (1..=LONGEST_HOLD_SECONDS).contains(&expires_in_seconds)
            && each_account_once
            && hold.credits_what_its_account_allows())
        .then_some(hold)
    }

    fn credits_what_its_account_allows(&self) -> bool {
        if !Self::CAPTURED.contains(&self.account.kind) {
            return self.counter_lines.is_empty();
        }
        self.counter_lines.iter().all(|line| {
            line.amount > 0
                && Self::COUNTER_OF_A_WALLET.contains(&line.account.kind)
                && if line.account.kind.owned() {
                    well_formed_number(&line.account.owner)
                } else {
                    line.account.owner.is_empty()
                }
        }) && self.capture().is_some()
    }

    pub fn capture(&self) -> Option<Entry> {
        Entry::capture_of_a_hold(&self.key, &self.account, self.amount, &self.counter_lines)
    }
}

fn debit(account: Account, amount: i64) -> Option<Line> {
    (amount != 0).then_some(Line { account, amount })
}

fn credit(account: Account, amount: i64) -> Option<Line> {
    (amount != 0).then(|| Line {
        account,
        amount: -amount,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payee {
    pub merchant_id: String,
    pub fee: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebitMismatch {
    NotInLedger,
    ForAnotherMerchant,
    OfAnotherAmount,
    OfAnotherFee,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundMismatch {
    DebitNotInLedger,
    ForAnotherMerchant,
    OfAnotherPayer,
    OverThePayment,
    OverTheFee,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentRefund {
    pub payment_id: String,
    pub refund_id: String,
    pub debit_request_id: String,
    pub payer_id: String,
    pub merchant_id: String,
    pub amount: i64,
    pub fee: i64,
    pub after_payout: bool,
}

impl PaymentRefund {
    pub fn key(&self) -> String {
        Entry::refund_key(&self.payment_id, &self.refund_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutEntryOf<'a> {
    Payment(&'a str),
    SecondTransfer(&'a str),
    NoPayment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    key: String,
    lines: Vec<Line>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posting<'a>(&'a Entry);

impl Posting<'_> {
    pub fn entry(&self) -> &Entry {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotPostable {
    WithoutAKey,
    FewerThanTwoLines,
    ALineOfZero,
    ALineOutOfRange,
    AnAccountThatIsNotOne,
    NotBalanced,
    KeyOfAnotherEntry,
}

impl NotPostable {
    pub fn name(self) -> &'static str {
        match self {
            Self::WithoutAKey => "WITHOUT_A_KEY",
            Self::FewerThanTwoLines => "FEWER_THAN_TWO_LINES",
            Self::ALineOfZero => "A_LINE_OF_ZERO",
            Self::ALineOutOfRange => "A_LINE_OUT_OF_RANGE",
            Self::AnAccountThatIsNotOne => "AN_ACCOUNT_THAT_IS_NOT_ONE",
            Self::NotBalanced => "NOT_BALANCED",
            Self::KeyOfAnotherEntry => "KEY_OF_ANOTHER_ENTRY",
        }
    }
}

pub const ENTRY_NOT_POSTABLE: &str = "ENTRY_NOT_POSTABLE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotPosted {
    pub entry_key: String,
    pub reason: NotPostable,
}

impl Entry {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn same_as(&self, other: &Entry) -> bool {
        self.key == other.key && self.sorted_lines() == other.sorted_lines()
    }

    fn sorted_lines(&self) -> Vec<(&'static str, &str, i64)> {
        let mut lines: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                (
                    line.account.kind.name(),
                    line.account.owner.as_str(),
                    line.amount,
                )
            })
            .collect();
        lines.sort_unstable();
        lines
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn posting(&self) -> Result<Posting<'_>, NotPostable> {
        self.postable()?;
        if self.debits().is_none() {
            return Err(NotPostable::ALineOutOfRange);
        }
        Ok(Posting(self))
    }

    pub fn postable(&self) -> Result<(), NotPostable> {
        if self.key.trim().is_empty() {
            return Err(NotPostable::WithoutAKey);
        }
        if self.lines.len() < 2 {
            return Err(NotPostable::FewerThanTwoLines);
        }
        if self.lines.iter().any(|line| line.amount == 0) {
            return Err(NotPostable::ALineOfZero);
        }
        if self.lines.iter().any(|line| line.amount == i64::MIN) {
            return Err(NotPostable::ALineOutOfRange);
        }
        if self
            .lines
            .iter()
            .any(|line| Account::new(line.account.kind, &line.account.owner).is_none())
        {
            return Err(NotPostable::AnAccountThatIsNotOne);
        }
        let sum = self
            .lines
            .iter()
            .try_fold(0_i64, |sum, line| sum.checked_add(line.amount));
        if sum != Some(0) {
            return Err(NotPostable::NotBalanced);
        }
        Ok(())
    }

    pub fn debits(&self) -> Option<i64> {
        self.lines
            .iter()
            .map(|line| line.amount)
            .filter(|amount| *amount > 0)
            .try_fold(0_i64, i64::checked_add)
    }

    pub fn held_back_in(&self, rows: &[BalanceRow]) -> Option<bool> {
        let changes = self.changes_of_the_balance_rows();
        let the_rows_of_the_entry = changes.len() == rows.len()
            && changes
                .iter()
                .zip(rows)
                .all(|((account, _), row)| *account == row.account);
        the_rows_of_the_entry.then(|| {
            changes.iter().zip(rows).any(|((_, change), row)| {
                *change < 0
                    && row.reserved > 0
                    && i128::from(row.booked) + i128::from(*change) < i128::from(row.reserved)
            })
        })
    }

    pub fn changes_of_the_balance_rows(&self) -> Vec<(Account, i64)> {
        let mut changes: Vec<(Account, i64)> = Vec::new();
        for line in &self.lines {
            if !line.account.kind.keeps_a_balance_row() {
                continue;
            }
            match changes
                .iter_mut()
                .find(|(account, _)| *account == line.account)
            {
                Some((_, booked)) => *booked -= line.amount,
                None => changes.push((line.account.clone(), -line.amount)),
            }
        }
        changes.sort_by(|(one, _), (other, _)| {
            (one.kind.name(), &one.owner).cmp(&(other.kind.name(), &other.owner))
        });
        changes
    }

    pub fn key_of_a_capture(hold_key: &str) -> String {
        format!("hold:{hold_key}")
    }

    pub fn capture_of_a_hold(
        hold_key: &str,
        held: &Account,
        amount: i64,
        credited: &[Line],
    ) -> Option<Self> {
        Self::found(
            &Self::key_of_a_capture(hold_key),
            debit(held.clone(), amount)
                .into_iter()
                .chain(
                    credited
                        .iter()
                        .filter_map(|line| credit(line.account.clone(), line.amount)),
                )
                .collect(),
        )
    }

    pub fn found(key: &str, lines: Vec<Line>) -> Option<Self> {
        let entry = Self {
            key: key.to_owned(),
            lines,
        };
        entry.postable().is_ok().then_some(entry)
    }

    fn of(key: &str, lines: impl IntoIterator<Item = Option<Line>>) -> Self {
        Self {
            key: key.to_owned(),
            lines: lines.into_iter().flatten().collect(),
        }
    }

    pub fn bank_to_wallet(request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::bank(), amount),
                credit(Account::wallet(membership_id), amount),
            ],
        )
    }

    pub fn recharge_held(request_id: &str, amount: i64) -> Self {
        Self::held_under(&format!("{HELD_PREFIX}{request_id}"), request_id, amount)
    }

    pub fn recharge_held_by_the_release_before(request_id: &str, amount: i64) -> Self {
        Self::held_under(
            &format!("{request_id}{HELD_BEFORE_SUFFIX}"),
            request_id,
            amount,
        )
    }

    fn held_under(key: &str, request_id: &str, amount: i64) -> Self {
        Self::of(
            key,
            [
                debit(Account::bank(), amount),
                credit(Account::recharge_suspense(request_id), amount),
            ],
        )
    }

    pub fn recharge_released(request_id: &str, amount: i64) -> Self {
        Self::released_under(
            &format!("{RELEASED_PREFIX}{request_id}"),
            request_id,
            amount,
        )
    }

    pub fn recharge_released_by_the_release_before(request_id: &str, amount: i64) -> Self {
        Self::released_under(
            &format!("{request_id}{RELEASED_BEFORE_SUFFIX}"),
            request_id,
            amount,
        )
    }

    fn released_under(key: &str, request_id: &str, amount: i64) -> Self {
        Self::of(
            key,
            [
                debit(Account::recharge_suspense(request_id), amount),
                credit(Account::bank(), amount),
            ],
        )
    }

    pub fn direct_top_up(request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::direct_top_up_clearing(request_id), amount),
                credit(Account::wallet(membership_id), amount),
            ],
        )
    }

    pub fn wallet_to_bank(request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::wallet(membership_id), amount),
                credit(Account::bank(), amount),
            ],
        )
    }

    pub fn wallet_to_bank_transfer(request_id: &str, membership_id: &str, amount: i64) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::wallet(membership_id), amount),
                credit(Account::bank_transfer_clearing(request_id), amount),
            ],
        )
    }

    pub fn payment(request_id: &str, payer_id: &str, price: i64, payee: &Payee) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::wallet(payer_id), price),
                credit(
                    Account::merchant_payables(&payee.merchant_id),
                    price - payee.fee,
                ),
                credit(Account::fee_revenue(), payee.fee),
            ],
        )
    }

    pub fn payout_key(payment_id: &str) -> String {
        format!("{PAYOUT_PREFIX}{payment_id}")
    }

    pub fn confirmed_payout_key(payment_id: &str) -> String {
        format!("{CONFIRMED_PREFIX}{PAYOUT_PREFIX}{payment_id}")
    }

    pub fn returned_payout_key(payment_id: &str) -> String {
        format!("{RETURNED_PREFIX}{PAYOUT_PREFIX}{payment_id}")
    }

    pub fn confirmed_again_payout_key(payment_id: &str, batch_id: &str) -> String {
        format!("{CONFIRMED_PREFIX}{PAYOUT_PREFIX}{payment_id}{SENT_AGAIN_IN}{batch_id}")
    }

    pub fn returned_again_payout_key(payment_id: &str, batch_id: &str) -> String {
        format!("{RETURNED_PREFIX}{PAYOUT_PREFIX}{payment_id}{SENT_AGAIN_IN}{batch_id}")
    }

    pub fn debit_of_the_payment(payment_id: &str) -> String {
        format!("{DEBIT_OF_A_PAYMENT_PREFIX}{payment_id}{DEBIT_OF_A_PAYMENT_SUFFIX}")
    }

    pub fn payment_of_the_debit(debit_request_id: &str) -> Option<&str> {
        debit_request_id
            .strip_prefix(DEBIT_OF_A_PAYMENT_PREFIX)?
            .strip_suffix(DEBIT_OF_A_PAYMENT_SUFFIX)
            .filter(|payment_id| canonical_number(payment_id))
    }

    pub fn named_as_of_a_payout(entry_key: &str) -> Option<PayoutEntryOf<'_>> {
        if let Some(transfer) = entry_key.strip_prefix(RECOVERED_PREFIX) {
            return Some(PayoutEntryOf::SecondTransfer(transfer));
        }
        let (step, of_the_payout) = [CONFIRMED_PREFIX, RETURNED_PREFIX, ""]
            .into_iter()
            .find_map(|step| {
                let of_the_payout = entry_key.strip_prefix(step)?.strip_prefix(PAYOUT_PREFIX)?;
                Some((step, of_the_payout))
            })?;
        let payment_id = match of_the_payout.split_once(PAID_AGAIN_BY) {
            Some((payment_id, transfer))
                if step == CONFIRMED_PREFIX && well_formed_request_id(transfer) =>
            {
                payment_id
            }
            Some(_) => return Some(PayoutEntryOf::NoPayment),
            None => match of_the_payout.split_once(SENT_AGAIN_IN) {
                Some((payment_id, batch_id))
                    if !step.is_empty()
                        && batch_id
                            .parse::<Uuid>()
                            .is_ok_and(|batch| batch.to_string() == batch_id) =>
                {
                    payment_id
                }
                Some(_) => return Some(PayoutEntryOf::NoPayment),
                None => of_the_payout,
            },
        };
        Some(if canonical_number(payment_id) {
            PayoutEntryOf::Payment(payment_id)
        } else {
            PayoutEntryOf::NoPayment
        })
    }

    pub fn payment_of_the_payout(entry_key: &str) -> Option<&str> {
        entry_key
            .strip_prefix(PAYOUT_PREFIX)
            .filter(|payment_id| canonical_number(payment_id))
    }

    pub fn payout(payment_id: &str, merchant_id: &str, amount: i64, offset: i64) -> Self {
        let key = Self::payout_key(payment_id);
        Self::of(
            &key,
            [
                debit(Account::merchant_payables(merchant_id), amount),
                credit(Account::bank_transfer_clearing(&key), amount - offset),
                credit(Account::merchant_receivables(merchant_id), offset),
            ],
        )
    }

    pub fn merchant_receivable_action(
        key: &str,
        merchant_id: &str,
        amount: i64,
        write_off: bool,
    ) -> Self {
        if amount <= 0 {
            return Self::of(key, []);
        }
        let against = if write_off {
            Account::merchant_write_off_expense(merchant_id)
        } else {
            Account::bank()
        };
        Self::of(
            key,
            [
                debit(against, amount),
                credit(Account::merchant_receivables(merchant_id), amount),
            ],
        )
    }

    pub fn refunds_prefix(payment_id: &str) -> String {
        format!("{REFUND_PREFIX}{payment_id}:")
    }

    pub fn refund_key(payment_id: &str, refund_id: &str) -> String {
        format!("{}{refund_id}", Self::refunds_prefix(payment_id))
    }

    pub fn refund(refund: &PaymentRefund) -> Self {
        Self::of(
            &refund.key(),
            [
                debit(
                    if refund.after_payout {
                        Account::merchant_receivables(&refund.merchant_id)
                    } else {
                        Account::merchant_payables(&refund.merchant_id)
                    },
                    refund.amount - refund.fee,
                ),
                debit(Account::fee_revenue(), refund.fee),
                credit(Account::wallet(&refund.payer_id), refund.amount),
            ],
        )
    }

    pub fn less(&self, refunds: &[Entry]) -> Self {
        let mut lines: Vec<Line> = Vec::new();
        for line in self
            .lines
            .iter()
            .chain(refunds.iter().flat_map(|refund| refund.lines.iter()))
        {
            match lines.iter_mut().find(|net| net.account == line.account) {
                Some(net) => net.amount += line.amount,
                None => lines.push(line.clone()),
            }
        }
        lines.retain(|line| line.amount != 0);
        Self {
            key: self.key.clone(),
            lines,
        }
    }

    fn sum_of(&self, kind: AccountType) -> i64 {
        self.lines
            .iter()
            .filter(|line| line.account.kind == kind)
            .map(|line| line.amount)
            .sum()
    }

    pub fn backs_the_refund(
        &self,
        earlier: &[Entry],
        refund: &PaymentRefund,
    ) -> Result<(), RefundMismatch> {
        let wallets: Vec<&Line> = self
            .lines
            .iter()
            .filter(|line| line.account.kind == AccountType::Wallet && line.amount > 0)
            .collect();
        let owed: Vec<&Line> = self.credited(AccountType::MerchantPayables).collect();
        let fee_taken = -self.sum_of(AccountType::FeeRevenue);
        if wallets.is_empty() || (owed.is_empty() && fee_taken == 0) {
            return Err(RefundMismatch::DebitNotInLedger);
        }
        if wallets
            .iter()
            .any(|line| line.account != Account::wallet(&refund.payer_id))
        {
            return Err(RefundMismatch::OfAnotherPayer);
        }
        let payables = Account::merchant_payables(&refund.merchant_id);
        if owed.iter().any(|line| line.account != payables) {
            return Err(RefundMismatch::ForAnotherMerchant);
        }
        let left = self.less(earlier);
        let price_left = left.sum_of(AccountType::Wallet);
        let fee_left = -left.sum_of(AccountType::FeeRevenue);
        let owed_left = -left.sum_of(AccountType::MerchantPayables)
            - left.sum_of(AccountType::MerchantReceivables);
        if refund.fee > fee_left {
            return Err(RefundMismatch::OverTheFee);
        }
        if refund.amount > price_left || refund.amount - refund.fee > owed_left {
            return Err(RefundMismatch::OverThePayment);
        }
        Ok(())
    }

    fn credited(&self, kind: AccountType) -> impl Iterator<Item = &Line> {
        self.lines
            .iter()
            .filter(move |line| line.account.kind == kind && line.amount < 0)
    }

    pub fn owes(&self, merchant_id: &str) -> i64 {
        let payables = Account::merchant_payables(merchant_id);
        -self
            .credited(AccountType::MerchantPayables)
            .filter(|line| line.account == payables)
            .map(|line| line.amount)
            .sum::<i64>()
    }

    pub fn payout_asked(&self, payment_id: &str) -> Option<(String, i64, i64)> {
        if self.key != Self::payout_key(payment_id) {
            return None;
        }
        let mut merchant = None;
        let (mut owed, mut offset) = (0, 0);
        for line in &self.lines {
            match line.account.kind {
                AccountType::MerchantPayables if line.amount > 0 && merchant.is_none() => {
                    merchant = Some(line.account.owner.clone());
                    owed = line.amount;
                }
                AccountType::MerchantReceivables if line.amount < 0 => offset = -line.amount,
                AccountType::BankTransferClearing if line.amount < 0 => {}
                _ => return None,
            }
        }
        let merchant = merchant?;
        (*self == Self::payout(payment_id, &merchant, owed, offset))
            .then_some((merchant, owed, offset))
    }

    pub fn backs_the_payout(
        &self,
        merchant_id: &str,
        amount: i64,
        fee: Option<i64>,
    ) -> Result<(), DebitMismatch> {
        let wallet_debited = self
            .lines
            .iter()
            .any(|line| line.account.kind == AccountType::Wallet && line.amount > 0);
        let payables = Account::merchant_payables(merchant_id);
        let mut owed = self.credited(AccountType::MerchantPayables).peekable();
        let mut fees = self.credited(AccountType::FeeRevenue).peekable();
        if !wallet_debited || (owed.peek().is_none() && fees.peek().is_none()) {
            return Err(DebitMismatch::NotInLedger);
        }
        let (to_the_merchant, to_others): (Vec<&Line>, Vec<&Line>) =
            owed.partition(|line| line.account == payables);
        if to_the_merchant.is_empty() && !to_others.is_empty() {
            return Err(DebitMismatch::ForAnotherMerchant);
        }
        if -to_the_merchant.iter().map(|line| line.amount).sum::<i64>() != amount {
            return Err(DebitMismatch::OfAnotherAmount);
        }
        let fee_taken = -fees.map(|line| line.amount).sum::<i64>();
        if fee.is_some_and(|fee| fee != fee_taken) {
            return Err(DebitMismatch::OfAnotherFee);
        }
        Ok(())
    }

    pub fn credits_the_bank(&self, amount: i64) -> bool {
        self.lines
            .iter()
            .any(|line| line.account == Account::bank() && line.amount == -amount)
    }

    pub fn confirmed_by_the_bank(&self) -> Option<Self> {
        let item = Account::bank_transfer_clearing(&self.key);
        let sent = -self
            .lines
            .iter()
            .filter(|line| line.account == item)
            .map(|line| line.amount)
            .sum::<i64>();
        (sent > 0).then(|| {
            Self::of(
                &format!("{CONFIRMED_PREFIX}{}", self.key),
                [debit(item.clone(), sent), credit(Account::bank(), sent)],
            )
        })
    }

    pub fn confirmed_by_its_batch(&self, batch_id: &str) -> Option<Self> {
        let sent = self.sent_to_the_bank();
        (sent > 0).then(|| {
            Self::of(
                &format!("{CONFIRMED_PREFIX}{}", self.key),
                [
                    debit(Account::bank_transfer_clearing(&self.key), sent),
                    credit(Self::clearing_of_a_batch(batch_id), sent),
                ],
            )
        })
    }

    pub fn confirmed_again_by_its_batch(&self, batch_id: &str) -> Option<Self> {
        let sent = self.sent_to_the_bank();
        (sent > 0).then(|| {
            Self::of(
                &format!("{CONFIRMED_PREFIX}{}{SENT_AGAIN_IN}{batch_id}", self.key),
                [
                    debit(Account::bank_transfer_clearing(&self.key), sent),
                    credit(Self::clearing_of_a_batch(batch_id), sent),
                ],
            )
        })
    }

    fn clearing_of_a_batch(batch_id: &str) -> Account {
        Account::bank_transfer_clearing(&format!("{PAYOUT_BATCH_PREFIX}{batch_id}"))
    }

    pub fn batch_moved(batch_id: &str, amount: i64) -> Self {
        Self::of(
            &format!("{CONFIRMED_PREFIX}{PAYOUT_BATCH_PREFIX}{batch_id}"),
            [
                debit(Self::clearing_of_a_batch(batch_id), amount),
                credit(Account::bank(), amount),
            ],
        )
    }

    pub fn batch_returned(batch_id: &str, amount: i64) -> Self {
        Self::batch_moved(batch_id, amount)
            .reversed_as(&format!("{RETURNED_PREFIX}{PAYOUT_BATCH_PREFIX}{batch_id}"))
    }

    pub fn bank_step_of_a_batch(entry_key: &str) -> Option<(BatchStep, Uuid)> {
        [
            (BatchStep::Movement, CONFIRMED_PREFIX),
            (BatchStep::Return, RETURNED_PREFIX),
        ]
        .into_iter()
        .find_map(|(step, prefix)| {
            let named = entry_key
                .strip_prefix(prefix)?
                .strip_prefix(PAYOUT_BATCH_PREFIX)?;
            let batch_id = named.parse::<Uuid>().ok()?;
            (batch_id.to_string() == named).then_some((step, batch_id))
        })
    }

    pub fn sent_to_the_bank(&self) -> i64 {
        let item = Account::bank_transfer_clearing(&self.key);
        -self
            .lines
            .iter()
            .filter(|line| line.account == item)
            .map(|line| line.amount)
            .sum::<i64>()
    }

    pub fn paid_ahead_of_bank(
        request_id: &str,
        debit_request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Self {
        Self::of(
            request_id,
            [
                debit(Account::paid_ahead_of_bank(debit_request_id), amount),
                credit(Account::wallet(membership_id), amount),
            ],
        )
    }

    pub fn paid_twice(payment_id: &str, debit_request_id: &str, amount: i64) -> Self {
        Self::of(
            &format!(
                "{CONFIRMED_PREFIX}{PAYOUT_PREFIX}{payment_id}{PAID_AGAIN_BY}{debit_request_id}"
            ),
            [
                debit(Account::paid_ahead_of_bank(debit_request_id), amount),
                credit(Account::bank(), amount),
            ],
        )
    }

    pub fn recovered(debit_request_id: &str, amount: i64) -> Self {
        Self::of(
            &format!("{RECOVERED_PREFIX}{debit_request_id}"),
            [
                debit(Account::bank(), amount),
                credit(Account::paid_ahead_of_bank(debit_request_id), amount),
            ],
        )
    }

    pub fn pays(&self, merchant_id: &str) -> bool {
        let payables = Account::merchant_payables(merchant_id);
        self.lines.iter().any(|line| line.account == payables)
    }

    pub fn not_paid_by_the_bank(debit_request_id: &str, amount: i64) -> Self {
        Self::of(
            &format!("{NOT_PAID_PREFIX}{debit_request_id}"),
            [
                debit(Account::bank_transfer_clearing(debit_request_id), amount),
                credit(Account::paid_ahead_of_bank(debit_request_id), amount),
            ],
        )
    }

    pub fn adjustment(key: &str, lines: Vec<Line>) -> Option<Self> {
        Self::found(key, lines).filter(|entry| entry.debits().is_some())
    }

    pub fn reversed_as(&self, request_id: &str) -> Self {
        Self {
            key: request_id.to_owned(),
            lines: self
                .lines
                .iter()
                .map(|line| Line {
                    account: line.account.clone(),
                    amount: -line.amount,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clearing {
    pub balance: i64,
    pub items: i64,
    pub oldest_item_age_seconds: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct OpenItems {
    pub count: i64,
    pub oldest_age_seconds: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletMismatch {
    pub membership_id: String,
    pub currency: String,
    pub wallet_balance: i64,
    pub ledger_balance: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedMismatch {
    pub membership_id: String,
    pub currency: String,
    pub reserved: i64,
    pub open_holds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBalanceMismatch {
    pub account_type: String,
    pub account_owner: String,
    pub currency: String,
    pub booked: i64,
    pub ledger_balance: i64,
    pub reserved: i64,
    pub open_holds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventsAndJournal {
    pub membership_id: String,
    pub event_balance: i64,
    pub journal_balance: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletEventMismatches {
    pub not_matching_the_wallet: i64,
    pub not_matching_the_journal_count: i64,
    pub not_matching_the_journal: Vec<EventsAndJournal>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reconciliation {
    pub bank: i64,
    pub wallets: i64,
    pub merchant_payables: i64,
    pub merchant_receivables: i64,
    pub merchant_write_off_expense: i64,
    pub fee_revenue: i64,
    pub direct_top_up_clearing: Clearing,
    pub bank_transfer_clearing: Clearing,
    pub recharge_suspense: Clearing,
    pub paid_ahead_of_bank: i64,
    pub adjustments: i64,
    pub bank_claims: i64,
    pub bank_claims_difference: i64,
    pub wallet_balances: i64,
    pub difference: i64,
    pub unbalanced_entries: i64,
    pub mismatched_wallet_count: i64,
    pub mismatched_wallets: Vec<WalletMismatch>,
    pub mismatched_account_balance_count: i64,
    pub mismatched_account_balances: Vec<AccountBalanceMismatch>,
    pub mismatched_reserved_count: i64,
    pub mismatched_reserved: Vec<ReservedMismatch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantLedger {
    pub merchant_id: String,
    pub payables: i64,
    pub open_payouts: i64,
    pub confirmed_payouts: i64,
    pub refunds: i64,
    pub receivable: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantLedgers {
    pub fee_revenue: i64,
    pub merchants: Vec<MerchantLedger>,
    pub next_after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantLedgerPage {
    pub up_to: Option<i64>,
    pub after: Option<String>,
    pub size: i64,
}

impl Reconciliation {
    pub fn of(
        debits: &HashMap<AccountType, i64>,
        open_items: &HashMap<AccountType, OpenItems>,
        wallet_balances: i64,
        bank_claims: i64,
        unbalanced_entries: i64,
        mismatched_wallet_count: i64,
        mismatched_wallets: Vec<WalletMismatch>,
    ) -> Self {
        let balance_of = |kind: AccountType| {
            kind.control()
                .polarity
                .balance(debits.get(&kind).copied().unwrap_or_default())
        };
        let clearing = |kind, balance| {
            let open = open_items.get(&kind).copied().unwrap_or_default();
            Clearing {
                balance,
                items: open.count,
                oldest_item_age_seconds: open.oldest_age_seconds,
            }
        };
        let bank = balance_of(AccountType::Bank);
        let wallets = balance_of(AccountType::Wallet);
        let merchant_payables = balance_of(AccountType::MerchantPayables);
        let merchant_receivables = balance_of(AccountType::MerchantReceivables);
        let merchant_write_off_expense = balance_of(AccountType::MerchantWriteOffExpense);
        let fee_revenue = balance_of(AccountType::FeeRevenue);
        let direct_top_ups = clearing(
            AccountType::DirectTopUpClearing,
            balance_of(AccountType::DirectTopUpClearing),
        );
        let bank_transfers = clearing(
            AccountType::BankTransferClearing,
            balance_of(AccountType::BankTransferClearing),
        );
        let held_recharges = clearing(
            AccountType::RechargeSuspense,
            balance_of(AccountType::RechargeSuspense),
        );
        let paid_ahead_of_bank = balance_of(AccountType::PaidAheadOfBank);
        let adjustments = balance_of(AccountType::Adjustments);
        Self {
            bank,
            wallets,
            merchant_payables,
            merchant_receivables,
            merchant_write_off_expense,
            fee_revenue,
            direct_top_up_clearing: direct_top_ups,
            bank_transfer_clearing: bank_transfers,
            recharge_suspense: held_recharges,
            paid_ahead_of_bank,
            adjustments,
            bank_claims,
            bank_claims_difference: paid_ahead_of_bank - bank_claims,
            wallet_balances,
            difference: at_most_its_edge(
                i128::from(bank) + i128::from(direct_top_ups.balance)
                    - i128::from(bank_transfers.balance)
                    - i128::from(held_recharges.balance)
                    - i128::from(wallet_balances)
                    - i128::from(merchant_payables)
                    + i128::from(merchant_receivables)
                    + i128::from(merchant_write_off_expense)
                    - i128::from(fee_revenue)
                    + i128::from(paid_ahead_of_bank)
                    + i128::from(adjustments),
            ),
            unbalanced_entries,
            mismatched_wallet_count,
            mismatched_wallets,
            mismatched_account_balance_count: 0,
            mismatched_account_balances: Vec::new(),
            mismatched_reserved_count: 0,
            mismatched_reserved: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_reserved(mut self, mismatched: i64, shown: Vec<ReservedMismatch>) -> Self {
        self.mismatched_reserved_count = mismatched;
        self.mismatched_reserved = shown;
        self
    }

    #[must_use]
    pub fn with_account_balances(
        mut self,
        mismatched: i64,
        shown: Vec<AccountBalanceMismatch>,
    ) -> Self {
        self.mismatched_account_balance_count = mismatched;
        self.mismatched_account_balances = shown;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletEvent {
    Opened,
    BalanceImported {
        balance: i64,
    },
    ChargedFromBank {
        request_id: String,
        amount: i64,
    },
    ToppedUp {
        request_id: String,
        amount: i64,
    },
    RemittanceReceived {
        request_id: String,
        amount: i64,
    },
    Refunded {
        request_id: String,
        refunded_request_id: String,
        amount: i64,
    },
    Withdrawn {
        request_id: String,
        amount: i64,
    },
    TransferredToBank {
        request_id: String,
        amount: i64,
    },
    Paid {
        request_id: String,
        merchant_id: String,
        amount: i64,
    },
    HoldCaptured {
        hold_key: String,
        amount: i64,
    },
}

impl WalletEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Opened => "wallet-opened",
            Self::BalanceImported { .. } => "wallet-balance-imported",
            Self::ChargedFromBank { .. } => "wallet-charged-from-bank",
            Self::ToppedUp { .. } => "wallet-topped-up",
            Self::RemittanceReceived { .. } => "wallet-remittance-received",
            Self::Refunded { .. } => "wallet-refunded",
            Self::Withdrawn { .. } => "wallet-withdrawn",
            Self::TransferredToBank { .. } => "wallet-transferred-to-bank",
            Self::Paid { .. } => "wallet-paid",
            Self::HoldCaptured { .. } => "wallet-hold-captured",
        }
    }

    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Opened | Self::BalanceImported { .. } => None,
            Self::ChargedFromBank { request_id, .. }
            | Self::ToppedUp { request_id, .. }
            | Self::RemittanceReceived { request_id, .. }
            | Self::Refunded { request_id, .. }
            | Self::Withdrawn { request_id, .. }
            | Self::TransferredToBank { request_id, .. }
            | Self::Paid { request_id, .. } => Some(request_id),
            Self::HoldCaptured { hold_key, .. } => Some(hold_key),
        }
    }

    pub fn change(&self) -> i64 {
        match self {
            Self::Opened | Self::BalanceImported { .. } => 0,
            Self::ChargedFromBank { amount, .. }
            | Self::ToppedUp { amount, .. }
            | Self::RemittanceReceived { amount, .. }
            | Self::Refunded { amount, .. } => *amount,
            Self::Withdrawn { amount, .. }
            | Self::TransferredToBank { amount, .. }
            | Self::Paid { amount, .. }
            | Self::HoldCaptured { amount, .. } => -*amount,
        }
    }

    pub fn applied_to(&self, balance: i64) -> i64 {
        match self {
            Self::BalanceImported { balance } => *balance,
            other => balance + other.change(),
        }
    }
}

pub fn balance_of(events: &[WalletEvent]) -> i64 {
    events
        .iter()
        .fold(0, |balance, event| event.applied_to(balance))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wallet {
    pub member_money_id: i64,
    pub membership_id: i64,
    pub balance: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedTopUp {
    pub change: WalletChange,
    pub credited: i64,
    pub held: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    Open,
    Settled,
    Recoverable,
    Recovered,
}

impl ClaimStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Settled => "SETTLED",
            Self::Recoverable => "RECOVERABLE",
            Self::Recovered => "RECOVERED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::Open,
            Self::Settled,
            Self::Recoverable,
            Self::Recovered,
        ]
        .into_iter()
        .find(|status| status.name() == name)
    }

    pub fn answered(bank_paid: bool) -> Self {
        if bank_paid {
            Self::Recoverable
        } else {
            Self::Settled
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimOf {
    RefundAheadOfBank {
        refund_request_id: String,
        membership_id: String,
    },
    PayoutPaidTwice {
        payment_id: String,
        merchant_id: String,
    },
}

impl ClaimOf {
    pub fn name(&self) -> &'static str {
        match self {
            Self::RefundAheadOfBank { .. } => "REFUND_AHEAD_OF_BANK",
            Self::PayoutPaidTwice { .. } => "PAYOUT_PAID_TWICE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankClaim {
    pub debit_request_id: String,
    pub of: ClaimOf,
    pub amount: i64,
    pub status: ClaimStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaidTwice {
    pub payment_id: String,
    pub debit_request_id: String,
    pub merchant_id: String,
    pub amount: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewActionKind {
    AskAgain,
    Resolve,
    RunDeadlineAgain,
    CancelMessage,
    SetMessageAside,
    SendMessageAgain,
    RecoverBankClaim,
    RetireTopUps,
}

impl ReviewActionKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::AskAgain => "ASK_AGAIN",
            Self::Resolve => "RESOLVE",
            Self::RunDeadlineAgain => "RUN_DEADLINE_AGAIN",
            Self::CancelMessage => "CANCEL_MESSAGE",
            Self::SetMessageAside => "SET_MESSAGE_ASIDE",
            Self::SendMessageAgain => "SEND_MESSAGE_AGAIN",
            Self::RecoverBankClaim => "RECOVER_BANK_CLAIM",
            Self::RetireTopUps => "RETIRE_TOP_UPS",
        }
    }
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

    pub fn name(self) -> &'static str {
        match self {
            Self::SystemFault => "SYSTEM_FAULT",
            Self::ConfirmedWithTheOtherSide => "CONFIRMED_WITH_THE_OTHER_SIDE",
            Self::CustomerRequest => "CUSTOMER_REQUEST",
            Self::Other => "OTHER",
        }
    }

    pub fn named(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.name() == value)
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
pub struct ReviewAction {
    pub request_id: String,
    pub action: ReviewActionKind,
    pub outcome: &'static str,
    pub reason: Reason,
    pub subject: Option<String>,
}

pub const BANK_BALANCE_REASON_CODE: &str = "BANK_BALANCE";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BankSide {
    pub statement_revision: i32,
    pub closing_balance: i64,
    pub statement_differences: i64,
    pub booked_after_the_cut_off: i64,
    pub before_the_first_statement: i64,
    pub moved_remittances: i64,
    pub moved_payouts: i64,
    pub moved_other: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerSide {
    pub openings: i64,
    pub remittances: i64,
    pub payouts: i64,
    pub other: i64,
    pub payouts_not_confirmed: i64,
    pub remittances_not_sent: i64,
    pub remittances_not_confirmed: i64,
    pub top_ups_not_credited: i64,
    pub recharges_held: i64,
}

impl LedgerSide {
    pub fn balance(&self) -> i64 {
        self.openings + self.remittances + self.payouts + self.other
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparisonOutcome {
    StatementNotReconciled,
    BankingDidNotAnswer,
    LedgerNotRead,
    Agrees,
    Explained,
    DifferenceFound,
}

impl ComparisonOutcome {
    const ALL: [Self; 6] = [
        Self::StatementNotReconciled,
        Self::BankingDidNotAnswer,
        Self::LedgerNotRead,
        Self::Agrees,
        Self::Explained,
        Self::DifferenceFound,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::StatementNotReconciled => "STATEMENT_NOT_RECONCILED",
            Self::BankingDidNotAnswer => "BANKING_DID_NOT_ANSWER",
            Self::LedgerNotRead => "LEDGER_NOT_READ",
            Self::Agrees => "AGREES",
            Self::Explained => "EXPLAINED",
            Self::DifferenceFound => "DIFFERENCE_FOUND",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.name() == name)
    }

    pub fn compared(self) -> bool {
        matches!(self, Self::Agrees | Self::Explained | Self::DifferenceFound)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BalanceComparison {
    pub ledger_balance: i64,
    pub bank_balance: i64,
    pub opening_balances: i64,
    pub statement_differences: i64,
    pub booked_after_the_cut_off: i64,
    pub payouts_in_flight: i64,
    pub remittances_in_flight: i64,
    pub top_ups_in_flight: i64,
    pub unexplained: i64,
    pub outcome: ComparisonOutcome,
}

pub fn compare_balances(bank: &BankSide, ledger: &LedgerSide) -> BalanceComparison {
    let payouts = ledger.payouts - bank.moved_payouts;
    let remittances = ledger.remittances - bank.moved_remittances;
    let other = ledger.other - bank.moved_other;
    let payouts_in_flight = payouts.clamp(0, ledger.payouts_not_confirmed.max(0));
    let remittances_in_flight = remittances.clamp(
        -ledger.remittances_not_sent.max(0),
        ledger.remittances_not_confirmed.max(0),
    );
    let top_ups_in_flight = other.clamp(
        -ledger.top_ups_not_credited.max(0),
        ledger.recharges_held.max(0),
    );
    let unexplained = bank.before_the_first_statement
        + (payouts - payouts_in_flight)
        + (remittances - remittances_in_flight)
        + (other - top_ups_in_flight);
    let ledger_balance = ledger.balance();
    let outcome = if unexplained != 0 {
        ComparisonOutcome::DifferenceFound
    } else if ledger_balance == bank.closing_balance {
        ComparisonOutcome::Agrees
    } else {
        ComparisonOutcome::Explained
    };
    BalanceComparison {
        ledger_balance,
        bank_balance: bank.closing_balance,
        opening_balances: ledger.openings,
        statement_differences: bank.statement_differences,
        booked_after_the_cut_off: bank.booked_after_the_cut_off,
        payouts_in_flight,
        remittances_in_flight,
        top_ups_in_flight,
        unexplained,
        outcome,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceDifferenceState {
    Open,
    Investigating,
    Resolved,
}

impl BalanceDifferenceState {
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
pub enum BalanceDifferenceAction {
    Investigate,
    Resolve,
}

impl BalanceDifferenceAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Investigate => "INVESTIGATE",
            Self::Resolve => "RESOLVE",
        }
    }

    pub fn state_after(self) -> BalanceDifferenceState {
        match self {
            Self::Investigate => BalanceDifferenceState::Investigating,
            Self::Resolve => BalanceDifferenceState::Resolved,
        }
    }

    pub fn allowed_from(self, state: BalanceDifferenceState) -> bool {
        match self {
            Self::Investigate => state == BalanceDifferenceState::Open,
            Self::Resolve => state != BalanceDifferenceState::Resolved,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BankDay {
    NothingYet,
    NotDueYet,
    NotReconciled(Date),
    Reconciled {
        day: Date,
        cut_off: OffsetDateTime,
        bank: BankSide,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComparedDay {
    pub comparison_id: i64,
    pub day: Date,
    pub outcome: ComparisonOutcome,
    pub attempts: i32,
    pub cut_off: Option<OffsetDateTime>,
    pub statement_revision: Option<i32>,
    pub figures: Option<BalanceComparison>,
    pub built_on: Option<BuiltOn>,
    pub completion_mode: Option<checkpoint::CompletionMode>,
    pub original: Option<checkpoint::BoundOriginal>,
    pub first_tried_at: OffsetDateTime,
    pub last_tried_at: OffsetDateTime,
    pub compared_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceDifference {
    pub difference_id: i64,
    pub day: Date,
    pub amount: i64,
    pub state: BalanceDifferenceState,
    pub resolution: Option<String>,
    pub closed_by_day: Option<Date>,
    pub found_at: OffsetDateTime,
    pub resolved_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceDifferenceChange {
    pub change_id: i64,
    pub action: String,
    pub state_before: Option<String>,
    pub state_after: String,
    pub changed_by: String,
    pub staff: Option<String>,
    pub service: Option<String>,
    pub reason_code: String,
    pub reason: String,
    pub reference: Option<String>,
    pub changed_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BankSums {
    pub openings: i64,
    pub remittances: i64,
    pub payouts: i64,
    pub other: i64,
    pub recharges_held: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SumsState {
    Verified,
    Unverified,
    VerificationFailed,
    SumMismatch,
}

impl SumsState {
    pub const ALL: [Self; 4] = [
        Self::Verified,
        Self::Unverified,
        Self::VerificationFailed,
        Self::SumMismatch,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Verified => "VERIFIED",
            Self::Unverified => "UNVERIFIED",
            Self::VerificationFailed => "VERIFICATION_FAILED",
            Self::SumMismatch => "SUM_MISMATCH",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }

    pub fn counted_again(kept: &BankSums, counted_again: &BankSums) -> Self {
        if kept == counted_again {
            Self::Verified
        } else {
            Self::SumMismatch
        }
    }

    pub fn of_kept_sums(
        last_run_of_them: Option<Self>,
        last_run_that_summed_the_ledger: Option<Self>,
    ) -> Self {
        if last_run_that_summed_the_ledger == Some(Self::SumMismatch) {
            Self::SumMismatch
        } else {
            last_run_of_them.unwrap_or(Self::Unverified)
        }
    }

    pub fn quarantines(self) -> bool {
        self == Self::SumMismatch
    }

    pub fn lets_a_day_close_differences(built_on: Option<Self>) -> bool {
        matches!(built_on, None | Some(Self::Verified))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltOn {
    pub comparison_id: i64,
    pub sums: SumsState,
    pub verification_id: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastVerification {
    pub state: SumsState,
    pub of_the_same_sums: bool,
    pub ago: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerificationTiming {
    pub every: Duration,
    pub again_after_a_failure: Duration,
}

impl VerificationTiming {
    pub fn due(&self, last: Option<LastVerification>) -> bool {
        let Some(last) = last else {
            return true;
        };
        match last.state {
            SumsState::VerificationFailed => last.ago >= self.again_after_a_failure,
            SumsState::SumMismatch if !last.of_the_same_sums => true,
            _ => last.ago >= self.every,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyWhen {
    Now,
    WhenDue,
}

impl VerifyWhen {
    pub fn after<E>(self, run: &Result<SumsRun, E>) -> Self {
        match run {
            Ok(SumsRun::ComparisonRuns) | Err(_) => self,
            Ok(_) => Self::WhenDue,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SumsRun {
    NothingKept,
    NotDue,
    AnotherRuns,
    ComparisonRuns,
    Superseded,
    Ended(SumsState),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DayCompared {
    Compared(BalanceComparison),
    AlreadyCompared,
    Superseded,
}

pub const RECONCILIATION_ALGORITHM: i32 = 3;
pub const FINDING_SAMPLE: usize = 50;
pub const MERCHANT_STOP_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunScope {
    Clean,
    MerchantOnly,
    Global,
}

impl RunScope {
    pub const ALL: [Self; 3] = [Self::Clean, Self::MerchantOnly, Self::Global];

    pub fn name(self) -> &'static str {
        match self {
            Self::Clean => "CLEAN",
            Self::MerchantOnly => "MERCHANT_ONLY",
            Self::Global => "GLOBAL",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerchantDifference {
    pub merchant_id: i64,
    pub currency: String,
    pub booked: i64,
    pub ledger_balance: i64,
    pub reserved: i64,
    pub open_holds: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BalanceDifferences {
    pub of_merchants: i64,
    pub elsewhere: i64,
    pub first: Vec<MerchantDifference>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scoped {
    pub scope: RunScope,
    pub overflow: bool,
    pub differences: i64,
    pub merchants: Vec<MerchantDifference>,
}

impl Scoped {
    fn global(overflow: bool, differences: i64) -> Self {
        Self {
            scope: RunScope::Global,
            overflow,
            differences,
            merchants: Vec::new(),
        }
    }

    pub fn of(findings: &[Finding], balances: &BalanceDifferences, counted: i64) -> Self {
        let differences = balances.of_merchants;
        let overflow = usize::try_from(differences).map_or(true, |rows| rows > MERCHANT_STOP_LIMIT);
        let gating = findings.iter().filter(|finding| finding.invariant.gating());
        if gating.clone().next().is_none() {
            return Self {
                scope: RunScope::Clean,
                overflow: false,
                differences: 0,
                merchants: Vec::new(),
            };
        }
        if gating
            .clone()
            .any(|finding| finding.invariant != Invariant::AccountBalanceDiffers)
            || balances.elsewhere != 0
            || balances.of_merchants.checked_add(balances.elsewhere) != Some(counted)
        {
            return Self::global(overflow, differences);
        }
        if overflow {
            return Self::global(true, differences);
        }
        let complete = usize::try_from(differences).is_ok_and(|rows| rows == balances.first.len())
            && balances.first.iter().all(|row| row.merchant_id > 0);
        if !complete {
            return Self::global(false, differences);
        }
        match differences {
            0 => Self::global(false, differences),
            _ => Self {
                scope: RunScope::MerchantOnly,
                overflow: false,
                differences,
                merchants: balances.first.clone(),
            },
        }
    }

    pub fn merchants_differing(&self) -> Vec<i64> {
        self.merchants
            .iter()
            .map(|row| row.merchant_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunReason {
    Scheduled,
    OnDemand,
}

impl RunReason {
    pub const ALL: [Self; 2] = [Self::Scheduled, Self::OnDemand];

    pub fn name(self) -> &'static str {
        match self {
            Self::Scheduled => "SCHEDULED",
            Self::OnDemand => "ON_DEMAND",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunOutcome {
    Running,
    Completed,
    Failed,
    TimedOut,
    Abandoned,
}

impl RunOutcome {
    pub const ALL: [Self; 5] = [
        Self::Running,
        Self::Completed,
        Self::Failed,
        Self::TimedOut,
        Self::Abandoned,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::TimedOut => "TIMED_OUT",
            Self::Abandoned => "ABANDONED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlResult {
    Pass,
    Mismatch,
    Incomplete,
    NotApplicable,
}

impl ControlResult {
    pub const ALL: [Self; 4] = [
        Self::Pass,
        Self::Mismatch,
        Self::Incomplete,
        Self::NotApplicable,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Mismatch => "MISMATCH",
            Self::Incomplete => "INCOMPLETE",
            Self::NotApplicable => "NOT_APPLICABLE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|result| result.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Invariant {
    DifferenceNotZero,
    UnbalancedEntry,
    WalletDiffers,
    AccountBalanceDiffers,
    ReservedDiffers,
    BankClaimsDiffer,
    JournalNotZero,
    EmptyEntry,
    UnknownAccountType,
}

impl Invariant {
    pub const ALL: [Self; 9] = [
        Self::DifferenceNotZero,
        Self::UnbalancedEntry,
        Self::WalletDiffers,
        Self::AccountBalanceDiffers,
        Self::ReservedDiffers,
        Self::BankClaimsDiffer,
        Self::JournalNotZero,
        Self::EmptyEntry,
        Self::UnknownAccountType,
    ];

    pub const OF_EVERY_ACCOUNT: [Self; 3] = [
        Self::JournalNotZero,
        Self::UnbalancedEntry,
        Self::DifferenceNotZero,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::DifferenceNotZero => "DIFFERENCE_NOT_ZERO",
            Self::UnbalancedEntry => "UNBALANCED_ENTRY",
            Self::WalletDiffers => "WALLET_DIFFERS",
            Self::AccountBalanceDiffers => "ACCOUNT_BALANCE_DIFFERS",
            Self::ReservedDiffers => "RESERVED_DIFFERS",
            Self::BankClaimsDiffer => "BANK_CLAIMS_DIFFER",
            Self::JournalNotZero => "JOURNAL_NOT_ZERO",
            Self::EmptyEntry => "EMPTY_ENTRY",
            Self::UnknownAccountType => "UNKNOWN_ACCOUNT_TYPE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|invariant| invariant.name() == name)
    }

    pub fn gating(self) -> bool {
        match self {
            Self::DifferenceNotZero
            | Self::UnbalancedEntry
            | Self::WalletDiffers
            | Self::AccountBalanceDiffers
            | Self::JournalNotZero
            | Self::EmptyEntry
            | Self::UnknownAccountType => true,
            Self::ReservedDiffers | Self::BankClaimsDiffer => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub invariant: Invariant,
    pub currency: String,
    pub counted: i64,
    pub amount: Option<i64>,
    pub sample: Vec<String>,
}

impl Finding {
    fn counted(
        invariant: Invariant,
        currency: &str,
        counted: i64,
        sample: Vec<String>,
    ) -> Option<Self> {
        (counted > 0).then(|| Self {
            invariant,
            currency: currency.to_owned(),
            counted,
            amount: None,
            sample: sample.into_iter().take(FINDING_SAMPLE).collect(),
        })
    }

    fn amount(invariant: Invariant, currency: &str, amount: i64) -> Option<Self> {
        (amount != 0).then(|| Self {
            invariant,
            currency: currency.to_owned(),
            counted: 1,
            amount: Some(amount),
            sample: Vec::new(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountTotal {
    pub account_type: AccountType,
    pub currency: String,
    pub total: i64,
    pub lines: i64,
    pub open_items: i64,
    pub oldest_item_age_seconds: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownTotal {
    pub account_type: String,
    pub currency: String,
    pub total: i64,
    pub lines: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnbalancedEntry {
    pub entry_key: String,
    pub currency: String,
}

pub trait Mismatch {
    fn currency(&self) -> &str;

    fn named(&self) -> String;
}

impl Mismatch for UnbalancedEntry {
    fn currency(&self) -> &str {
        &self.currency
    }

    fn named(&self) -> String {
        self.entry_key.clone()
    }
}

impl Mismatch for WalletMismatch {
    fn currency(&self) -> &str {
        &self.currency
    }

    fn named(&self) -> String {
        self.membership_id.clone()
    }
}

impl Mismatch for ReservedMismatch {
    fn currency(&self) -> &str {
        &self.currency
    }

    fn named(&self) -> String {
        self.membership_id.clone()
    }
}

impl Mismatch for AccountBalanceMismatch {
    fn currency(&self) -> &str {
        &self.currency
    }

    fn named(&self) -> String {
        format!(
            "{}:{}:{}",
            self.account_type, self.account_owner, self.currency
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatches<T> {
    pub counted: BTreeMap<String, i64>,
    pub shown: Vec<T>,
}

impl<T> Default for Mismatches<T> {
    fn default() -> Self {
        Self {
            counted: BTreeMap::new(),
            shown: Vec::new(),
        }
    }
}

impl<T: Mismatch> Mismatches<T> {
    pub fn count(&self) -> i64 {
        self.counted.values().sum()
    }

    fn findings(&self, invariant: Invariant) -> impl Iterator<Item = Finding> + '_ {
        self.counted.iter().filter_map(move |(currency, counted)| {
            Finding::counted(
                invariant,
                currency,
                *counted,
                self.shown
                    .iter()
                    .filter(|shown| shown.currency() == currency)
                    .map(Mismatch::named)
                    .collect(),
            )
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LedgerRead {
    pub totals: Vec<AccountTotal>,
    pub unknown_totals: Vec<UnknownTotal>,
    pub entries: i64,
    pub wallet_balances: i64,
    pub bank_claims: i64,
    pub empty_entries: i64,
    pub empty_entries_shown: Vec<String>,
    pub unbalanced_entries: Mismatches<UnbalancedEntry>,
    pub mismatched_wallets: Mismatches<WalletMismatch>,
    pub mismatched_account_balances: Mismatches<AccountBalanceMismatch>,
    pub mismatched_reserved: Mismatches<ReservedMismatch>,
    pub balance_differences: BalanceDifferences,
}

impl LedgerRead {
    pub fn scoped(&self, findings: &[Finding]) -> Scoped {
        Scoped::of(
            findings,
            &self.balance_differences,
            self.mismatched_account_balances.count(),
        )
    }

    pub fn lines(&self) -> i64 {
        self.totals.iter().map(|total| total.lines).sum::<i64>()
            + self
                .unknown_totals
                .iter()
                .map(|total| total.lines)
                .sum::<i64>()
    }

    pub fn reconciliation(&self) -> Reconciliation {
        let mut debits: HashMap<AccountType, i128> = HashMap::new();
        let mut open_items: HashMap<AccountType, OpenItems> = HashMap::new();
        for total in &self.totals {
            *debits.entry(total.account_type).or_default() += i128::from(total.total);
            if total.open_items > 0 {
                let open = open_items.entry(total.account_type).or_default();
                open.count += total.open_items;
                open.oldest_age_seconds =
                    open.oldest_age_seconds.max(total.oldest_item_age_seconds);
            }
        }
        Reconciliation::of(
            &debits
                .into_iter()
                .map(|(kind, sum)| (kind, at_most_its_edge(sum)))
                .collect(),
            &open_items,
            self.wallet_balances,
            self.bank_claims,
            self.unbalanced_entries.count(),
            self.mismatched_wallets.count(),
            self.mismatched_wallets.shown.clone(),
        )
        .with_account_balances(
            self.mismatched_account_balances.count(),
            self.mismatched_account_balances.shown.clone(),
        )
        .with_reserved(
            self.mismatched_reserved.count(),
            self.mismatched_reserved.shown.clone(),
        )
    }

    fn journal(&self) -> BTreeMap<&str, i64> {
        let mut sums: BTreeMap<&str, i128> = BTreeMap::new();
        let known = self
            .totals
            .iter()
            .map(|total| (total.currency.as_str(), total.total));
        let unknown = self
            .unknown_totals
            .iter()
            .map(|total| (total.currency.as_str(), total.total));
        for (currency, total) in known.chain(unknown) {
            *sums.entry(currency).or_default() += i128::from(total);
        }
        sums.into_iter()
            .map(|(currency, sum)| (currency, at_most_its_edge(sum)))
            .collect()
    }

    fn unknown_account_types(&self) -> impl Iterator<Item = Finding> + '_ {
        let mut found: BTreeMap<&str, (i64, BTreeSet<&str>)> = BTreeMap::new();
        for total in &self.unknown_totals {
            let (lines, kinds) = found.entry(total.currency.as_str()).or_default();
            *lines += total.lines;
            kinds.insert(total.account_type.as_str());
        }
        found.into_iter().filter_map(|(currency, (lines, kinds))| {
            Finding::counted(
                Invariant::UnknownAccountType,
                currency,
                lines,
                kinds.into_iter().map(str::to_owned).collect(),
            )
        })
    }

    pub fn findings(&self) -> Vec<Finding> {
        let reconciliation = self.reconciliation();
        let mut findings: Vec<Finding> = [
            Finding::amount(Invariant::DifferenceNotZero, "", reconciliation.difference),
            Finding::amount(
                Invariant::BankClaimsDiffer,
                "",
                reconciliation.bank_claims_difference,
            ),
            Finding::counted(
                Invariant::EmptyEntry,
                "",
                self.empty_entries,
                self.empty_entries_shown.clone(),
            ),
        ]
        .into_iter()
        .flatten()
        .chain(self.journal().into_iter().filter_map(|(currency, sum)| {
            Finding::amount(Invariant::JournalNotZero, currency, sum)
        }))
        .chain(self.unknown_account_types())
        .chain(self.unbalanced_entries.findings(Invariant::UnbalancedEntry))
        .chain(self.mismatched_wallets.findings(Invariant::WalletDiffers))
        .chain(
            self.mismatched_account_balances
                .findings(Invariant::AccountBalanceDiffers),
        )
        .chain(
            self.mismatched_reserved
                .findings(Invariant::ReservedDiffers),
        )
        .collect();
        findings.sort_by(|one, other| {
            (one.invariant.name(), &one.currency).cmp(&(other.invariant.name(), &other.currency))
        });
        findings
    }
}

fn at_most_its_edge(sum: i128) -> i64 {
    i64::try_from(sum).unwrap_or(if sum > 0 { i64::MAX } else { i64::MIN })
}

impl ControlResult {
    pub fn of(findings: &[Finding], lines: i64) -> Self {
        if findings.iter().any(|finding| finding.invariant.gating()) {
            Self::Mismatch
        } else if lines == 0 {
            Self::NotApplicable
        } else {
            Self::Pass
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptRun {
    pub run_id: i64,
    pub reason: RunReason,
    pub slot: Option<OffsetDateTime>,
    pub algorithm_version: i32,
    pub instance: String,
    pub outcome: RunOutcome,
    pub result: Option<ControlResult>,
    pub started_at: OffsetDateTime,
    pub deadline_at: OffsetDateTime,
    pub read_at: Option<OffsetDateTime>,
    pub snapshot_xmin: Option<i64>,
    pub ended_at: Option<OffsetDateTime>,
    pub entries_counted: Option<i64>,
    pub lines_counted: Option<i64>,
    pub failure: Option<String>,
    pub findings: Vec<Finding>,
    pub scoped: Option<Scoped>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payouts_take_the_room_of_their_merchant_in_order_and_a_refused_one_takes_none() {
        let mut room = MerchantRoom {
            receivable: 10,
            booked: 100,
            reserved: 20,
        };
        assert_eq!(room.take(30, 6), Ok(()));
        assert_eq!(room.take(30, 5), Err(NoRoom::OffsetOverTheReceivable));
        assert_eq!(room.take(51, 0), Err(NoRoom::Held));
        assert_eq!(room.take(71, 0), Err(NoRoom::Short));
        assert_eq!(room.take(50, 4), Ok(()));
        assert_eq!(
            room,
            MerchantRoom {
                receivable: 0,
                booked: 20,
                reserved: 20,
            }
        );
    }

    #[test]
    fn a_batch_returned_at_any_point_keeps_its_three_balances_and_ends_with_each_payout_open() {
        let batch = "0199";
        let clearing = Account::bank_transfer_clearing("payout-batch:0199");
        let payouts: Vec<_> = [("1", 50), ("2", 30), ("3", 20)]
            .map(|(id, sent)| Entry::payout(id, "7", sent + 5, 5))
            .into();
        let confirmations: Vec<_> = payouts
            .iter()
            .map(|payout| payout.confirmed_by_its_batch(batch).unwrap())
            .collect();
        let reversals = confirmations.iter().map(|confirmed| {
            let payout = confirmed.key().strip_prefix("confirmed:").unwrap();
            confirmed.reversed_as(&format!("returned:{payout}"))
        });
        for returned_after in 0..=confirmations.len() {
            let mut steps = confirmations.clone();
            steps.insert(returned_after, Entry::batch_returned(batch, 100));
            steps.extend(reversals.clone());
            steps.insert(0, Entry::batch_moved(batch, 100));
            let (mut bank, mut of_payouts, mut of_batch) = (0, -100, 0);
            let (mut confirmed, mut returned, mut reversed) = (0, 0, 0);
            for step in &steps {
                step.posting().unwrap();
                let moved = |of: &dyn Fn(&Account) -> bool| -> i64 {
                    let lines = step.lines().iter().filter(|line| of(&line.account));
                    lines.map(|line| line.amount).sum()
                };
                bank += moved(&|account| *account == Account::bank());
                of_batch += moved(&|account| *account == clearing);
                let of_the_payouts = moved(&|account| account.owner.starts_with("payout:"));
                of_payouts += of_the_payouts;
                match (
                    step.key().split_once(':').unwrap().0,
                    step.key().contains("batch"),
                ) {
                    ("confirmed", false) => confirmed += of_the_payouts,
                    ("returned", false) => reversed -= of_the_payouts,
                    ("returned", true) => returned = 100,
                    _ => {}
                }
                assert_eq!(bank, returned - 100);
                assert_eq!(of_payouts, confirmed - reversed - 100);
                assert_eq!(of_batch, 100 - confirmed - returned + reversed);
            }
            assert_eq!((bank, of_payouts, of_batch), (0, -100, 0));
        }
    }

    #[test]
    fn every_key_the_ledger_gives_an_entry_of_a_payout_names_its_payment() {
        let payout = Entry::payout("71", "9", 300, 10);
        let confirmed = payout.confirmed_by_the_bank().unwrap();
        let returned = confirmed.reversed_as(&Entry::returned_payout_key("71"));
        let again = Entry::paid_twice("71", "settlement-71_2", 290);
        let batch = "0198a000-0000-7000-8000-000000000002";
        let sent_again = payout.confirmed_again_by_its_batch(batch).unwrap();
        let returned_again = sent_again.reversed_as(&Entry::returned_again_payout_key("71", batch));
        assert_eq!(
            sent_again.key(),
            Entry::confirmed_again_payout_key("71", batch)
        );
        assert_ne!(
            sent_again.key(),
            payout.confirmed_by_its_batch(batch).unwrap().key()
        );
        assert_eq!(
            sent_again.lines(),
            payout.confirmed_by_its_batch(batch).unwrap().lines()
        );
        for entry in [
            &payout,
            &confirmed,
            &returned,
            &again,
            &sent_again,
            &returned_again,
        ] {
            assert_eq!(
                Entry::named_as_of_a_payout(entry.key()),
                Some(PayoutEntryOf::Payment("71")),
                "{}",
                entry.key()
            );
        }
        assert_eq!(
            Entry::named_as_of_a_payout(Entry::recovered("settlement-71_2", 290).key()),
            Some(PayoutEntryOf::SecondTransfer("settlement-71_2"))
        );
        assert_eq!(
            Entry::named_as_of_a_payout("payout:-5"),
            Some(PayoutEntryOf::Payment("-5"))
        );
    }

    #[test]
    fn a_key_that_begins_as_one_of_a_payout_and_names_no_payment_is_not_left_out() {
        for key in [
            "payout:",
            "payout:007",
            "payout:seven",
            "payout:71:again:settlement-71",
            "confirmed:payout:",
            "confirmed:payout:71:again:",
            "confirmed:payout:71:again:two words",
            "confirmed:payout:x:again:settlement-71",
            "returned:payout:71:again:settlement-71",
            "returned:payout:71 ",
            "payout:71:batch:0198a000-0000-7000-8000-000000000002",
            "confirmed:payout:71:batch:",
            "confirmed:payout:71:batch:0198A000-0000-7000-8000-000000000002",
            "confirmed:payout:71:batch:0198a000-0000-7000-8000-000000000002:batch:0198a000-0000-7000-8000-000000000003",
            "returned:payout:x:batch:0198a000-0000-7000-8000-000000000002",
        ] {
            assert_eq!(
                Entry::named_as_of_a_payout(key),
                Some(PayoutEntryOf::NoPayment),
                "{key}"
            );
        }
        for key in [
            "payment-71-decrease",
            "refund:71:1",
            "xpayout:71",
            "confirmed:remittance-71-decrease",
            "not-paid:settlement-71",
            "returned:71",
            "opening:payment:71",
        ] {
            assert_eq!(Entry::named_as_of_a_payout(key), None, "{key}");
        }
    }

    fn payable_of(owner: &str, booked: i64, reserved: i64) -> BalanceRow {
        BalanceRow {
            account: Account::new(AccountType::MerchantPayables, owner).unwrap(),
            booked,
            reserved,
        }
    }

    fn moved(from: &str, to: &str, amount: i64) -> Entry {
        Entry::adjustment(
            "adjustment:680",
            vec![
                Line {
                    account: Account::new(AccountType::MerchantPayables, from).unwrap(),
                    amount,
                },
                Line {
                    account: Account::new(AccountType::MerchantPayables, to).unwrap(),
                    amount: -amount,
                },
            ],
        )
        .unwrap()
    }

    #[test]
    fn an_entry_is_held_back_only_where_it_takes_from_a_row_what_a_hold_set_aside() {
        let entry = moved("20", "10", 4701);

        let held = entry.held_back_in(&[payable_of("10", 0, 9000), payable_of("20", 9700, 5000)]);
        let at_the_edge =
            entry.held_back_in(&[payable_of("10", 0, 0), payable_of("20", 9701, 5000)]);
        let nothing_reserved =
            entry.held_back_in(&[payable_of("10", 0, 0), payable_of("20", 100, 0)]);

        assert_eq!(held, Some(true));
        assert_eq!(at_the_edge, Some(false));
        assert_eq!(nothing_reserved, Some(false));
    }

    #[test]
    fn an_entry_is_not_judged_on_rows_other_than_the_ones_it_writes_in_their_order() {
        let entry = moved("20", "10", 100);

        assert_eq!(entry.held_back_in(&[payable_of("20", 9700, 0)]), None);
        assert_eq!(
            entry.held_back_in(&[payable_of("20", 9700, 0), payable_of("10", 0, 0)]),
            None
        );
        assert_eq!(
            entry.held_back_in(&[payable_of("10", 0, 0), payable_of("30", 9700, 0)]),
            None
        );
    }

    #[test]
    fn an_entry_is_held_back_without_overflow_at_the_ends_of_the_amounts() {
        let entry = moved("20", "10", i64::MAX);

        assert_eq!(
            entry.held_back_in(&[payable_of("10", 0, 0), payable_of("20", i64::MIN, 1)]),
            Some(true)
        );
    }

    fn bank(closing_balance: i64) -> BankSide {
        BankSide {
            closing_balance,
            ..BankSide::default()
        }
    }

    fn adds_up(comparison: &BalanceComparison) -> bool {
        comparison.ledger_balance - comparison.bank_balance
            == comparison.opening_balances
                + comparison.statement_differences
                + comparison.booked_after_the_cut_off
                + comparison.payouts_in_flight
                + comparison.remittances_in_flight
                + comparison.top_ups_in_flight
                + comparison.unexplained
    }

    #[test]
    fn the_ledger_agrees_with_the_bank_when_every_family_matches_what_moved() {
        let compared = compare_balances(
            &BankSide {
                moved_payouts: -300,
                moved_other: 1000,
                ..bank(700)
            },
            &LedgerSide {
                payouts: -300,
                other: 1000,
                ..LedgerSide::default()
            },
        );
        assert_eq!(compared.outcome, ComparisonOutcome::Agrees);
        assert_eq!(compared.unexplained, 0);
        assert!(adds_up(&compared));
    }

    #[test]
    fn statement_differences_bookings_after_the_cut_off_and_openings_explain_the_gap() {
        let compared = compare_balances(
            &BankSide {
                statement_differences: -40,
                booked_after_the_cut_off: 25,
                moved_other: 985,
                ..bank(1000)
            },
            &LedgerSide {
                openings: 500,
                other: 985,
                ..LedgerSide::default()
            },
        );
        assert_eq!(compared.outcome, ComparisonOutcome::Explained);
        assert_eq!(compared.opening_balances, 500);
        assert_eq!(compared.statement_differences, -40);
        assert_eq!(compared.booked_after_the_cut_off, 25);
        assert_eq!(compared.unexplained, 0);
        assert!(adds_up(&compared));
    }

    #[test]
    fn a_payout_the_bank_paid_and_the_ledger_has_not_confirmed_is_in_flight_up_to_the_open_payouts()
    {
        let paid_not_confirmed = LedgerSide {
            payouts: -100,
            payouts_not_confirmed: 200,
            ..LedgerSide::default()
        };
        let within = compare_balances(
            &BankSide {
                moved_payouts: -300,
                ..bank(-300)
            },
            &paid_not_confirmed,
        );
        assert_eq!(within.payouts_in_flight, 200);
        assert_eq!(within.unexplained, 0);
        assert_eq!(within.outcome, ComparisonOutcome::Explained);
        let beyond = compare_balances(
            &BankSide {
                moved_payouts: -400,
                ..bank(-400)
            },
            &paid_not_confirmed,
        );
        assert_eq!(beyond.payouts_in_flight, 200);
        assert_eq!(beyond.unexplained, 100);
        assert_eq!(beyond.outcome, ComparisonOutcome::DifferenceFound);
        let confirmed_not_paid = compare_balances(
            &BankSide {
                moved_payouts: 0,
                ..bank(0)
            },
            &paid_not_confirmed,
        );
        assert_eq!(confirmed_not_paid.payouts_in_flight, 0);
        assert_eq!(confirmed_not_paid.unexplained, -100);
        for compared in [within, beyond, confirmed_not_paid] {
            assert!(adds_up(&compared), "{compared:?}");
        }
    }

    #[test]
    fn a_remittance_debited_and_not_yet_sent_is_in_flight_up_to_the_open_remittances() {
        let debited = LedgerSide {
            remittances: -500,
            remittances_not_sent: 300,
            ..LedgerSide::default()
        };
        let within = compare_balances(
            &BankSide {
                moved_remittances: -200,
                ..bank(-200)
            },
            &debited,
        );
        assert_eq!(within.remittances_in_flight, -300);
        assert_eq!(within.outcome, ComparisonOutcome::Explained);
        let sent_twice = compare_balances(
            &BankSide {
                moved_remittances: -700,
                ..bank(-700)
            },
            &debited,
        );
        assert_eq!(sent_twice.remittances_in_flight, 0);
        assert_eq!(sent_twice.unexplained, 200);
        let older_than_the_window = compare_balances(
            &BankSide {
                moved_remittances: 0,
                ..bank(0)
            },
            &debited,
        );
        assert_eq!(older_than_the_window.remittances_in_flight, -300);
        assert_eq!(older_than_the_window.unexplained, -200);
        for compared in [within, sent_twice, older_than_the_window] {
            assert!(adds_up(&compared), "{compared:?}");
        }
    }

    #[test]
    fn a_remittance_the_bank_sent_and_the_ledger_has_not_confirmed_is_in_flight() {
        let compared = compare_balances(
            &BankSide {
                moved_remittances: -400,
                ..bank(-400)
            },
            &LedgerSide {
                remittances_not_confirmed: 400,
                ..LedgerSide::default()
            },
        );
        assert_eq!(compared.remittances_in_flight, 400);
        assert_eq!(compared.outcome, ComparisonOutcome::Explained);
        assert!(adds_up(&compared));
    }

    #[test]
    fn a_charge_not_yet_credited_and_a_recharge_held_in_suspense_are_in_flight() {
        let charged = compare_balances(
            &BankSide {
                moved_other: 900,
                ..bank(900)
            },
            &LedgerSide {
                other: 600,
                top_ups_not_credited: 300,
                ..LedgerSide::default()
            },
        );
        assert_eq!(charged.top_ups_in_flight, -300);
        assert_eq!(charged.outcome, ComparisonOutcome::Explained);
        let held = compare_balances(
            &BankSide {
                moved_other: 0,
                ..bank(0)
            },
            &LedgerSide {
                other: 250,
                recharges_held: 250,
                ..LedgerSide::default()
            },
        );
        assert_eq!(held.top_ups_in_flight, 250);
        assert_eq!(held.outcome, ComparisonOutcome::Explained);
        for compared in [charged, held] {
            assert!(adds_up(&compared), "{compared:?}");
        }
    }

    #[test]
    fn a_bank_balance_from_before_the_first_statement_that_our_transfers_do_not_hold_is_unexplained()
     {
        let compared = compare_balances(
            &BankSide {
                before_the_first_statement: -80,
                moved_other: 1000,
                ..bank(1080)
            },
            &LedgerSide {
                other: 1000,
                ..LedgerSide::default()
            },
        );
        assert_eq!(compared.unexplained, -80);
        assert_eq!(compared.outcome, ComparisonOutcome::DifferenceFound);
        assert!(adds_up(&compared));
    }

    #[test]
    fn a_balance_difference_is_investigated_while_open_and_resolved_until_it_is_resolved() {
        use BalanceDifferenceAction::{Investigate, Resolve};
        use BalanceDifferenceState::{Investigating, Open, Resolved};
        assert!(Investigate.allowed_from(Open));
        assert!(!Investigate.allowed_from(Investigating));
        assert!(Resolve.allowed_from(Open));
        assert!(Resolve.allowed_from(Investigating));
        assert!(!Resolve.allowed_from(Resolved));
        for outcome in ComparisonOutcome::ALL {
            assert_eq!(ComparisonOutcome::named(outcome.name()), Some(outcome));
        }
    }

    #[test]
    fn names_the_debit_of_a_remittance_only_for_its_credit() {
        assert_eq!(
            debit_of_the_remittance("remittance-r1-increase").as_deref(),
            Some("remittance-r1-decrease")
        );
        assert_eq!(
            debit_of_the_remittance("remittance-a-increase-increase").as_deref(),
            Some("remittance-a-increase-decrease")
        );
        for other in [
            "remittance--increase",
            "remittance-r1-decrease",
            "top-up-remittance-r1-increase",
            "remittance-r1-increase-",
        ] {
            assert_eq!(debit_of_the_remittance(other), None, "{other}");
        }
    }

    #[test]
    fn a_balance_is_the_last_imported_balance_plus_the_changes_after_it() {
        let change = |amount| ("r".to_owned(), amount);
        let (request_id, amount) = change(100);
        let events = [
            WalletEvent::Opened,
            WalletEvent::ToppedUp {
                request_id: request_id.clone(),
                amount,
            },
            WalletEvent::BalanceImported { balance: 5000 },
            WalletEvent::ChargedFromBank {
                request_id: request_id.clone(),
                amount: 700,
            },
            WalletEvent::RemittanceReceived {
                request_id: request_id.clone(),
                amount: 30,
            },
            WalletEvent::Withdrawn {
                request_id: request_id.clone(),
                amount: 1,
            },
            WalletEvent::TransferredToBank {
                request_id: request_id.clone(),
                amount: 20,
            },
            WalletEvent::Paid {
                request_id: request_id.clone(),
                merchant_id: "5".to_owned(),
                amount: 300,
            },
            WalletEvent::Refunded {
                request_id,
                refunded_request_id: "p".to_owned(),
                amount: 300,
            },
        ];

        assert_eq!(balance_of(&events[..2]), 100);
        assert_eq!(balance_of(&events), 5709);
        assert_eq!(balance_of(&[]), 0);
    }

    #[test]
    fn a_line_of_zero_is_left_out_of_an_entry() {
        let payee = Payee {
            merchant_id: "5".to_owned(),
            fee: 0,
        };

        assert_eq!(
            Entry::payment("p", "7", 1000, &payee).lines,
            [
                Line {
                    account: Account::wallet("7"),
                    amount: 1000
                },
                Line {
                    account: Account::merchant_payables("5"),
                    amount: -1000
                },
            ]
        );
    }

    #[test]
    fn an_entry_read_back_holds_two_lines_that_add_up_to_zero_on_accounts_named_as_their_kind_wants()
     {
        let line = |kind, owner: &str, amount| Line {
            account: Account {
                kind,
                owner: owner.to_owned(),
            },
            amount,
        };

        assert!(
            Entry::found(
                "k",
                vec![
                    line(AccountType::Bank, "", 5),
                    line(AccountType::Wallet, "7", -5)
                ]
            )
            .is_some()
        );
        for lines in [
            vec![line(AccountType::Bank, "", 5)],
            vec![
                line(AccountType::Bank, "", 5),
                line(AccountType::Wallet, "7", -4),
            ],
            vec![
                line(AccountType::Bank, "x", 5),
                line(AccountType::Wallet, "7", -5),
            ],
            vec![
                line(AccountType::Bank, "", 5),
                line(AccountType::Wallet, " ", -5),
            ],
            vec![
                line(AccountType::Bank, "", i64::MAX),
                line(AccountType::Wallet, "7", i64::MAX),
                line(AccountType::Wallet, "8", 2),
            ],
        ] {
            assert_eq!(Entry::found("k", lines.clone()), None, "{lines:?}");
        }
    }

    #[test]
    fn a_payout_is_backed_only_by_the_debit_of_a_payment_to_its_merchant_by_its_amount_and_fee() {
        let payee = |merchant_id: &str, fee| Payee {
            merchant_id: merchant_id.to_owned(),
            fee,
        };
        let paid = Entry::payment("p", "7", 3000, &payee("5", 90));

        assert_eq!(paid.backs_the_payout("5", 2910, Some(90)), Ok(()));
        assert_eq!(paid.backs_the_payout("5", 2910, None), Ok(()));
        for (entry, merchant, amount, fee, mismatch) in [
            (
                Entry::wallet_to_bank("p", "7", 3000),
                "5",
                3000,
                None,
                DebitMismatch::NotInLedger,
            ),
            (
                Entry::payment("p", "7", 3000, &payee("5", 90)).reversed_as("r"),
                "5",
                2910,
                None,
                DebitMismatch::NotInLedger,
            ),
            (
                paid.clone(),
                "6",
                2910,
                None,
                DebitMismatch::ForAnotherMerchant,
            ),
            (
                paid.clone(),
                "5",
                2911,
                None,
                DebitMismatch::OfAnotherAmount,
            ),
            (
                paid.clone(),
                "5",
                2910,
                Some(89),
                DebitMismatch::OfAnotherFee,
            ),
            (
                Entry::payment("p", "7", 1000, &payee("5", 1000)),
                "5",
                1,
                None,
                DebitMismatch::OfAnotherAmount,
            ),
        ] {
            assert_eq!(
                entry.backs_the_payout(merchant, amount, fee),
                Err(mismatch),
                "{entry:?}"
            );
        }
        assert_eq!(
            Entry::payment("p", "7", 1000, &payee("5", 0)).backs_the_payout("5", 1000, Some(0)),
            Ok(())
        );
    }

    #[test]
    fn a_new_hold_is_on_a_wallet_for_a_time_and_names_where_its_capture_goes() {
        let to = |merchant: i64, fee: i64| {
            vec![
                (Account::merchant_payables("9"), merchant),
                (Account::fee_revenue(), fee),
            ]
        };
        let hold = NewHold::new("h-1", Account::wallet("7"), 3000, 600, to(2970, 30)).unwrap();
        let in_another_order = vec![
            (Account::fee_revenue(), 30),
            (Account::merchant_payables("9"), 2970),
        ];
        assert_eq!(
            NewHold::new("h-1", Account::wallet("7"), 3000, 600, in_another_order),
            Some(hold.clone())
        );
        let capture = hold.capture().unwrap();
        assert_eq!(capture.key(), "hold:h-1");
        assert_eq!(
            capture
                .lines()
                .iter()
                .map(|line| (line.account.kind, line.amount))
                .collect::<Vec<_>>(),
            [
                (AccountType::Wallet, 3000),
                (AccountType::FeeRevenue, -30),
                (AccountType::MerchantPayables, -2970)
            ]
        );
        for refused in [
            NewHold::new("h 1", Account::wallet("7"), 3000, 600, to(2970, 30)),
            NewHold::new(
                "h-1",
                Account::merchant_payables("7"),
                3000,
                600,
                to(2970, 30),
            ),
            NewHold::new("h-1", Account::wallet("x"), 3000, 600, to(2970, 30)),
            NewHold::new("h-1", Account::wallet("7"), 0, 600, vec![]),
            NewHold::new("h-1", Account::wallet("7"), 3000, 0, to(2970, 30)),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                LONGEST_HOLD_SECONDS + 1,
                to(2970, 30),
            ),
            NewHold::new("h-1", Account::wallet("7"), 3000, 600, to(2970, 29)),
            NewHold::new("h-1", Account::wallet("7"), 3000, 600, to(3000, 0)),
            NewHold::new("h-1", Account::wallet("7"), 3000, 600, to(3030, -30)),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                600,
                vec![(Account::wallet("9"), 3000)],
            ),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                600,
                vec![(Account::bank(), 3000)],
            ),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                600,
                vec![(Account::merchant_payables(" 9 "), 3000)],
            ),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                600,
                vec![
                    (Account::merchant_payables("9"), 2970),
                    (Account::of(AccountType::FeeRevenue, " "), 30),
                ],
            ),
            NewHold::new(
                "h-1",
                Account::wallet("7"),
                3000,
                600,
                vec![
                    (Account::merchant_payables("9"), 1500),
                    (Account::merchant_payables("9"), 1500),
                ],
            ),
        ] {
            assert_eq!(refused, None);
        }
    }

    #[test]
    fn an_entry_is_postable_only_with_a_key_two_lines_none_of_zero_real_accounts_and_a_sum_of_zero()
    {
        let line = |account: Account, amount: i64| Line { account, amount };
        let entry = |key: &str, lines: Vec<Line>| Entry {
            key: key.to_owned(),
            lines,
        };
        let balanced = vec![line(Account::bank(), 500), line(Account::wallet("7"), -500)];

        assert_eq!(entry("k", balanced.clone()).postable(), Ok(()));
        assert_eq!(
            entry(" ", balanced).postable(),
            Err(NotPostable::WithoutAKey)
        );
        assert_eq!(
            Entry::bank_to_wallet("k", "7", 0).posting(),
            Err(NotPostable::FewerThanTwoLines)
        );
        assert_eq!(
            entry(
                "k",
                vec![
                    line(Account::merchant_payables("5"), i64::MIN),
                    line(Account::bank(), i64::MAX),
                    line(Account::bank(), 1)
                ]
            )
            .postable(),
            Err(NotPostable::ALineOutOfRange)
        );
        assert_eq!(
            entry(
                "k",
                vec![line(Account::bank(), 0), line(Account::wallet("7"), 0)]
            )
            .postable(),
            Err(NotPostable::ALineOfZero)
        );
        assert_eq!(
            entry(
                "k",
                vec![
                    line(Account::bank(), 500),
                    line(Account::of(AccountType::Wallet, ""), -500)
                ]
            )
            .postable(),
            Err(NotPostable::AnAccountThatIsNotOne)
        );
        assert_eq!(
            entry(
                "k",
                vec![line(Account::bank(), 500), line(Account::wallet("7"), -499)]
            )
            .postable(),
            Err(NotPostable::NotBalanced)
        );
        assert_eq!(
            entry(
                "k",
                vec![
                    line(Account::bank(), i64::MAX),
                    line(Account::wallet("7"), i64::MAX)
                ]
            )
            .postable(),
            Err(NotPostable::NotBalanced)
        );
    }

    #[test]
    fn an_entry_whose_debits_do_not_fit_is_not_posted_or_adjusted_but_one_stored_still_loads() {
        let line = |account: Account, amount: i64| Line { account, amount };
        let entry = |key: &str, lines: Vec<Line>| Entry {
            key: key.to_owned(),
            lines,
        };
        let lines = vec![
            line(Account::bank(), i64::MAX),
            line(Account::of(AccountType::Adjustments, ""), -i64::MAX),
            line(Account::bank(), i64::MAX),
            line(Account::of(AccountType::Adjustments, ""), -i64::MAX),
        ];

        assert_eq!(
            entry("k", lines.clone()).posting().err(),
            Some(NotPostable::ALineOutOfRange)
        );
        assert!(Entry::adjustment("k", lines.clone()).is_none());
        assert_eq!(
            Entry::found("k", lines).map(|stored| stored.debits()),
            Some(None)
        );
    }

    #[test]
    fn confirming_an_entry_moves_only_what_it_sent_to_the_bank_transfer_clearing() {
        let payout = Entry::payout("9", "5", 2910, 0);

        assert_eq!(
            payout.confirmed_by_the_bank(),
            Some(Entry {
                key: "confirmed:payout:9".to_owned(),
                lines: vec![
                    Line {
                        account: Account::bank_transfer_clearing("payout:9"),
                        amount: 2910
                    },
                    Line {
                        account: Account::bank(),
                        amount: -2910
                    },
                ],
            })
        );
        assert_eq!(
            Entry::wallet_to_bank("d", "7", 10).confirmed_by_the_bank(),
            None
        );
    }

    fn last(
        state: SumsState,
        of_the_same_sums: bool,
        seconds_ago: u64,
    ) -> Option<LastVerification> {
        Some(LastVerification {
            state,
            of_the_same_sums,
            ago: Duration::from_secs(seconds_ago),
        })
    }

    #[test]
    fn kept_sums_are_due_for_a_verification_once_a_period_and_sooner_after_a_failure_or_a_mismatch()
    {
        let timing = VerificationTiming {
            every: Duration::from_secs(100),
            again_after_a_failure: Duration::from_secs(10),
        };

        assert!(timing.due(None));
        assert!(!timing.due(last(SumsState::Verified, true, 99)));
        assert!(!timing.due(last(SumsState::Verified, false, 99)));
        assert!(timing.due(last(SumsState::Verified, false, 100)));
        assert!(!timing.due(last(SumsState::VerificationFailed, true, 9)));
        assert!(timing.due(last(SumsState::VerificationFailed, true, 10)));
        assert!(!timing.due(last(SumsState::SumMismatch, true, 99)));
        assert!(timing.due(last(SumsState::SumMismatch, true, 100)));
        assert!(timing.due(last(SumsState::SumMismatch, false, 0)));
    }

    #[test]
    fn kept_sums_take_the_state_of_their_last_verification_and_a_failure_does_not_hide_a_mismatch()
    {
        let state = SumsState::of_kept_sums;

        assert_eq!(state(None, None), SumsState::Unverified);
        assert_eq!(
            state(Some(SumsState::Verified), Some(SumsState::Verified)),
            SumsState::Verified
        );
        assert_eq!(
            state(Some(SumsState::VerificationFailed), None),
            SumsState::VerificationFailed
        );
        assert_eq!(
            state(
                Some(SumsState::VerificationFailed),
                Some(SumsState::Verified)
            ),
            SumsState::VerificationFailed
        );
        assert_eq!(
            state(
                Some(SumsState::VerificationFailed),
                Some(SumsState::SumMismatch)
            ),
            SumsState::SumMismatch
        );
        assert_eq!(
            state(Some(SumsState::Verified), Some(SumsState::Verified)),
            SumsState::Verified
        );
    }

    #[test]
    fn only_mismatched_sums_quarantine_and_only_verified_or_no_sums_let_a_day_close_differences() {
        for state in SumsState::ALL {
            assert_eq!(state.quarantines(), state == SumsState::SumMismatch);
            assert_eq!(
                SumsState::lets_a_day_close_differences(Some(state)),
                state == SumsState::Verified
            );
        }
        assert!(SumsState::lets_a_day_close_differences(None));
    }

    #[test]
    fn sums_added_to_mismatched_ones_are_a_mismatch_until_sums_are_verified() {
        let state = SumsState::of_kept_sums;

        assert_eq!(
            state(None, Some(SumsState::SumMismatch)),
            SumsState::SumMismatch
        );
        assert_eq!(
            state(
                Some(SumsState::VerificationFailed),
                Some(SumsState::SumMismatch)
            ),
            SumsState::SumMismatch
        );
        assert_eq!(
            state(None, Some(SumsState::Verified)),
            SumsState::Unverified
        );
        assert_eq!(
            state(Some(SumsState::Verified), Some(SumsState::Verified)),
            SumsState::Verified
        );
    }

    #[test]
    fn the_worker_verifies_at_once_until_a_verification_ran_whatever_it_found() {
        let failed: Result<SumsRun, ()> = Err(());

        assert_eq!(VerifyWhen::Now.after(&failed), VerifyWhen::Now);
        assert_eq!(VerifyWhen::WhenDue.after(&failed), VerifyWhen::WhenDue);
        for run in [
            SumsRun::NothingKept,
            SumsRun::NotDue,
            SumsRun::AnotherRuns,
            SumsRun::Ended(SumsState::Verified),
            SumsRun::Ended(SumsState::SumMismatch),
            SumsRun::Ended(SumsState::VerificationFailed),
        ] {
            let ran: Result<SumsRun, ()> = Ok(run);
            assert_eq!(VerifyWhen::Now.after(&ran), VerifyWhen::WhenDue);
            assert_eq!(VerifyWhen::WhenDue.after(&ran), VerifyWhen::WhenDue);
        }
        let not_written: Result<SumsRun, ()> = Ok(SumsRun::ComparisonRuns);
        assert_eq!(VerifyWhen::Now.after(&not_written), VerifyWhen::Now);
        assert_eq!(VerifyWhen::WhenDue.after(&not_written), VerifyWhen::WhenDue);
    }

    #[test]
    fn kept_sums_are_verified_only_when_every_one_of_the_five_is_what_was_summed_again() {
        let kept = BankSums {
            openings: 5,
            remittances: -3,
            payouts: -2,
            other: 9,
            recharges_held: 4,
        };

        assert_eq!(SumsState::counted_again(&kept, &kept), SumsState::Verified);
        for wrong in [
            BankSums {
                openings: 6,
                ..kept
            },
            BankSums {
                remittances: -4,
                other: 10,
                ..kept
            },
            BankSums {
                payouts: -1,
                ..kept
            },
            BankSums {
                recharges_held: 3,
                ..kept
            },
        ] {
            assert_eq!(
                SumsState::counted_again(&kept, &wrong),
                SumsState::SumMismatch
            );
        }
    }

    fn after(kind: Option<AccountType>) -> Option<AccountType> {
        match kind {
            None => Some(AccountType::Wallet),
            Some(AccountType::Wallet) => Some(AccountType::MerchantPayables),
            Some(AccountType::MerchantPayables) => Some(AccountType::MerchantReceivables),
            Some(AccountType::MerchantReceivables) => Some(AccountType::MerchantWriteOffExpense),
            Some(AccountType::MerchantWriteOffExpense) => Some(AccountType::FeeRevenue),
            Some(AccountType::FeeRevenue) => Some(AccountType::Bank),
            Some(AccountType::Bank) => Some(AccountType::DirectTopUpClearing),
            Some(AccountType::DirectTopUpClearing) => Some(AccountType::BankTransferClearing),
            Some(AccountType::BankTransferClearing) => Some(AccountType::RechargeSuspense),
            Some(AccountType::RechargeSuspense) => Some(AccountType::PaidAheadOfBank),
            Some(AccountType::PaidAheadOfBank) => Some(AccountType::Adjustments),
            Some(AccountType::Adjustments) => None,
        }
    }

    #[test]
    fn only_the_payables_of_a_merchant_differ_for_one_merchant() {
        for kind in AccountType::ALL {
            assert_eq!(
                kind.differs_for_one_merchant(),
                kind == AccountType::MerchantPayables,
                "{kind:?}"
            );
            assert!(
                !kind.differs_for_one_merchant() || kind.control().owner == Owner::Merchant,
                "{kind:?}"
            );
        }
    }

    fn differing(merchant_id: i64, currency: &str) -> MerchantDifference {
        MerchantDifference {
            merchant_id,
            currency: currency.to_owned(),
            booked: 300,
            ledger_balance: 0,
            reserved: 0,
            open_holds: 0,
        }
    }

    fn balances_found(rows: i64) -> Finding {
        Finding {
            invariant: Invariant::AccountBalanceDiffers,
            currency: "KRW".to_owned(),
            counted: rows,
            amount: None,
            sample: Vec::new(),
        }
    }

    fn of_merchants(first: Vec<MerchantDifference>) -> BalanceDifferences {
        BalanceDifferences {
            of_merchants: i64::try_from(first.len()).unwrap(),
            elsewhere: 0,
            first,
        }
    }

    #[test]
    fn a_ledger_without_a_gating_finding_is_clean() {
        let scoped = Scoped::of(&[], &BalanceDifferences::default(), 0);

        assert_eq!(scoped.scope, RunScope::Clean);
        assert!(!scoped.overflow);
        assert!(scoped.merchants.is_empty());
    }

    #[test]
    fn differences_only_in_the_payables_of_merchants_stop_only_those_merchants() {
        let rows = vec![
            differing(9, "KRW"),
            differing(3, "USD"),
            differing(9, "USD"),
        ];

        let scoped = Scoped::of(&[balances_found(3)], &of_merchants(rows.clone()), 3);

        assert_eq!(scoped.scope, RunScope::MerchantOnly);
        assert_eq!(scoped.differences, 3);
        assert_eq!(scoped.merchants, rows);
        assert_eq!(scoped.merchants_differing(), vec![3, 9]);
    }

    #[test]
    fn a_hundred_rows_are_listed_and_one_more_is_global() {
        let rows = |count: i64| {
            (1..=count)
                .map(|merchant| differing(merchant, "KRW"))
                .collect()
        };

        let hundred = Scoped::of(&[balances_found(100)], &of_merchants(rows(100)), 100);
        let more = Scoped::of(&[balances_found(101)], &of_merchants(rows(101)), 101);

        assert_eq!(hundred.scope, RunScope::MerchantOnly);
        assert_eq!(hundred.merchants.len(), 100);
        assert_eq!(more.scope, RunScope::Global);
        assert!(more.overflow);
        assert_eq!(more.differences, 101);
        assert!(more.merchants.is_empty());
    }

    #[test]
    fn any_other_gating_finding_makes_the_run_global() {
        for invariant in Invariant::ALL.into_iter().filter(|invariant| {
            invariant.gating() && *invariant != Invariant::AccountBalanceDiffers
        }) {
            let findings = [
                balances_found(1),
                Finding {
                    invariant,
                    ..balances_found(1)
                },
            ];

            let scoped = Scoped::of(&findings, &of_merchants(vec![differing(9, "KRW")]), 1);

            assert_eq!(scoped.scope, RunScope::Global, "{invariant:?}");
            assert!(scoped.merchants.is_empty(), "{invariant:?}");
        }
    }

    #[test]
    fn a_finding_that_does_not_gate_leaves_the_scope_alone() {
        let watched = Finding {
            invariant: Invariant::ReservedDiffers,
            ..balances_found(1)
        };

        let scoped = Scoped::of(
            &[watched, balances_found(1)],
            &of_merchants(vec![differing(9, "KRW")]),
            1,
        );

        assert_eq!(scoped.scope, RunScope::MerchantOnly);
    }

    #[test]
    fn evidence_that_does_not_add_up_is_global() {
        let one = || vec![differing(9, "KRW")];
        let elsewhere = BalanceDifferences {
            elsewhere: 1,
            ..of_merchants(one())
        };
        let fewer_listed = BalanceDifferences {
            of_merchants: 2,
            ..of_merchants(one())
        };
        let not_a_merchant = of_merchants(vec![differing(0, "KRW")]);
        let nothing_found = of_merchants(Vec::new());

        for (findings, balances, counted) in [
            (vec![balances_found(2)], elsewhere, 2),
            (vec![balances_found(1)], of_merchants(one()), 2),
            (vec![balances_found(2)], fewer_listed, 2),
            (vec![balances_found(1)], not_a_merchant, 1),
            (vec![balances_found(1)], nothing_found, 0),
        ] {
            let scoped = Scoped::of(&findings, &balances, counted);

            assert_eq!(scoped.scope, RunScope::Global, "{balances:?} {counted}");
            assert!(scoped.merchants.is_empty());
        }
    }

    #[test]
    fn a_run_without_a_finding_that_gates_is_clean_whatever_its_rows_say() {
        let rows = BalanceDifferences {
            elsewhere: 1,
            ..of_merchants(vec![differing(9, "KRW")])
        };

        let scoped = Scoped::of(&[], &rows, 7);

        assert_eq!(scoped.scope, RunScope::Clean);
        assert!(!scoped.overflow);
        assert_eq!(scoped.differences, 0);
        assert!(scoped.merchants.is_empty());
    }

    #[test]
    fn every_scope_is_found_by_its_name_and_no_other_name_finds_one() {
        for scope in RunScope::ALL {
            assert_eq!(RunScope::named(scope.name()), Some(scope));
        }
        assert_eq!(RunScope::named("merchant_only"), None);
    }

    #[test]
    fn every_account_type_is_listed_and_states_a_control_that_holds_together() {
        let every: Vec<AccountType> =
            std::iter::successors(after(None), |kind| after(Some(*kind))).collect();
        assert_eq!(every, AccountType::ALL);

        for kind in AccountType::ALL {
            let control = kind.control();
            let reconciled = |invariant| control.reconciled_by.contains(&invariant);
            assert_eq!(AccountType::named(kind.name()), Some(kind));
            assert!(
                Invariant::OF_EVERY_ACCOUNT.into_iter().all(reconciled),
                "{kind:?}"
            );
            assert_eq!(
                reconciled(Invariant::WalletDiffers),
                control.balance == BalanceKept::InTheWallet,
                "{kind:?}"
            );
            assert_eq!(
                reconciled(Invariant::ReservedDiffers),
                control.holds == HoldsReserved::InTheWallet,
                "{kind:?}"
            );
            assert_eq!(
                reconciled(Invariant::AccountBalanceDiffers),
                matches!(control.balance, BalanceKept::InABalanceRow(_)),
                "{kind:?}"
            );
            assert_eq!(
                control.holds == HoldsReserved::InTheBalanceRow,
                matches!(control.balance, BalanceKept::InABalanceRow(_)),
                "{kind:?}"
            );
            assert_eq!(
                control.holds == HoldsReserved::InTheWallet,
                control.balance == BalanceKept::InTheWallet,
                "{kind:?}"
            );
            assert!(
                !control.open_items || control.owner != Owner::Nobody,
                "{kind:?}"
            );
            assert!(
                !reconciled(Invariant::EmptyEntry) && !reconciled(Invariant::UnknownAccountType),
                "{kind:?}"
            );
        }
        let owned_by_nobody: Vec<AccountType> = AccountType::ALL
            .into_iter()
            .filter(|kind| kind.control().owner == Owner::Nobody)
            .collect();
        assert_eq!(
            owned_by_nobody,
            [
                AccountType::FeeRevenue,
                AccountType::Bank,
                AccountType::Adjustments
            ]
        );
        let kinds = |stated: fn(AccountType) -> bool| -> Vec<AccountType> {
            AccountType::ALL
                .into_iter()
                .filter(|kind| stated(*kind))
                .collect()
        };
        assert_eq!(
            kinds(AccountType::reserves_holds),
            [AccountType::Wallet, AccountType::MerchantPayables]
        );
        assert_eq!(
            kinds(AccountType::keeps_a_balance_row),
            [AccountType::MerchantPayables]
        );
        assert_eq!(
            kinds(|kind| kind.control().open_items),
            [
                AccountType::DirectTopUpClearing,
                AccountType::BankTransferClearing,
                AccountType::RechargeSuspense
            ]
        );
    }

    #[test]
    fn collected_and_written_off_receivables_reduce_the_same_debt_with_different_debits() {
        for (write_off, debit) in [
            (false, Account::bank()),
            (true, Account::merchant_write_off_expense("17")),
        ] {
            let entry = Entry::merchant_receivable_action("case", "17", 600, write_off);
            assert!(entry.posting().is_ok());
            assert_eq!(
                entry.lines(),
                [
                    Line {
                        account: debit,
                        amount: 600
                    },
                    Line {
                        account: Account::merchant_receivables("17"),
                        amount: -600
                    },
                ]
            );
            for amount in [i64::MIN, -1, 0] {
                assert!(
                    Entry::merchant_receivable_action("case", "17", amount, write_off)
                        .posting()
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn a_merchant_loss_replaces_the_receivable_without_increasing_the_bank() {
        let read = LedgerRead {
            totals: vec![
                total(AccountType::MerchantReceivables, "KRW", 400),
                total(AccountType::MerchantWriteOffExpense, "KRW", 600),
                total(AccountType::Wallet, "KRW", -1000),
            ],
            wallet_balances: 1000,
            ..LedgerRead::default()
        };
        let result = read.reconciliation();
        assert_eq!(result.merchant_receivables, 400);
        assert_eq!(result.merchant_write_off_expense, 600);
        assert_eq!(result.bank, 0);
        assert_eq!(result.difference, 0);
        assert!(read.findings().is_empty());
    }

    #[test]
    fn an_amount_on_the_side_of_each_account_leaves_the_cross_check_at_its_debits() {
        for kind in AccountType::ALL {
            let debits = HashMap::from([(kind, 7)]);
            let reconciliation =
                Reconciliation::of(&debits, &HashMap::new(), 0, 0, 0, 0, Vec::new());
            let expected = if kind == AccountType::Wallet { 0 } else { 7 };
            assert_eq!(reconciliation.difference, expected, "{kind:?}");
        }
    }

    #[test]
    fn the_invariants_that_could_pay_out_wrong_money_gate_and_the_watched_ones_do_not() {
        let gating: Vec<Invariant> = Invariant::ALL
            .into_iter()
            .filter(|invariant| invariant.gating())
            .collect();

        assert_eq!(
            gating,
            [
                Invariant::DifferenceNotZero,
                Invariant::UnbalancedEntry,
                Invariant::WalletDiffers,
                Invariant::AccountBalanceDiffers,
                Invariant::JournalNotZero,
                Invariant::EmptyEntry,
                Invariant::UnknownAccountType,
            ]
        );
        for invariant in Invariant::ALL {
            assert_eq!(Invariant::named(invariant.name()), Some(invariant));
        }
    }

    fn total(account_type: AccountType, currency: &str, total: i64) -> AccountTotal {
        AccountTotal {
            account_type,
            currency: currency.to_owned(),
            total,
            lines: 1,
            open_items: 0,
            oldest_item_age_seconds: None,
        }
    }

    #[test]
    fn the_journal_is_summed_for_each_currency_with_the_lines_of_unknown_accounts() {
        let read = LedgerRead {
            totals: vec![
                total(AccountType::Bank, "KRW", 100),
                total(AccountType::Bank, "USD", -100),
                total(AccountType::Bank, "JPY", 40),
            ],
            unknown_totals: vec![
                UnknownTotal {
                    account_type: "MYSTERY".to_owned(),
                    currency: "JPY".to_owned(),
                    total: -40,
                    lines: 2,
                },
                UnknownTotal {
                    account_type: "RIDDLE".to_owned(),
                    currency: "JPY".to_owned(),
                    total: 0,
                    lines: 3,
                },
            ],
            ..LedgerRead::default()
        };

        let findings = read.findings();

        assert_eq!(read.lines(), 8);
        assert_eq!(
            ControlResult::of(&findings, read.lines()),
            ControlResult::Mismatch
        );
        let found: Vec<(Invariant, &str, i64, Option<i64>)> = findings
            .iter()
            .map(|finding| {
                (
                    finding.invariant,
                    finding.currency.as_str(),
                    finding.counted,
                    finding.amount,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (Invariant::DifferenceNotZero, "", 1, Some(40)),
                (Invariant::JournalNotZero, "KRW", 1, Some(100)),
                (Invariant::JournalNotZero, "USD", 1, Some(-100)),
                (Invariant::UnknownAccountType, "JPY", 5, None),
            ]
        );
        assert_eq!(findings[3].sample, ["MYSTERY", "RIDDLE"]);
    }

    #[test]
    fn the_journal_of_large_totals_that_cancel_is_zero_and_one_past_the_range_is_found_at_its_edge()
    {
        const LARGE: i64 = 6_000_000_000_000_000_000;
        let cancelling = LedgerRead {
            totals: vec![
                total(AccountType::Bank, "KRW", LARGE),
                total(AccountType::MerchantReceivables, "KRW", LARGE),
                total(AccountType::MerchantPayables, "KRW", -LARGE),
                total(AccountType::FeeRevenue, "KRW", -LARGE),
            ],
            ..LedgerRead::default()
        };
        let past_the_range = LedgerRead {
            totals: vec![
                total(AccountType::Bank, "KRW", LARGE),
                total(AccountType::Bank, "USD", -LARGE),
            ],
            unknown_totals: vec![UnknownTotal {
                account_type: "MYSTERY".to_owned(),
                currency: "KRW".to_owned(),
                total: LARGE,
                lines: 1,
            }],
            ..LedgerRead::default()
        };

        let journal = |read: &LedgerRead| -> Vec<(String, Option<i64>)> {
            read.findings()
                .into_iter()
                .filter(|finding| finding.invariant == Invariant::JournalNotZero)
                .map(|finding| (finding.currency, finding.amount))
                .collect()
        };

        assert_eq!(journal(&cancelling), []);
        let in_two_currencies = LedgerRead {
            totals: vec![
                total(AccountType::Bank, "KRW", LARGE),
                total(AccountType::Bank, "USD", LARGE),
                total(AccountType::Bank, "JPY", -LARGE),
            ],
            ..LedgerRead::default()
        };
        assert_eq!(in_two_currencies.reconciliation().bank, LARGE);
        assert_eq!(
            journal(&past_the_range),
            [
                ("KRW".to_owned(), Some(i64::MAX)),
                ("USD".to_owned(), Some(-LARGE))
            ]
        );
    }

    #[test]
    fn a_mismatch_is_counted_for_its_currency_and_sampled_from_what_is_shown() {
        let entry = |entry_key: &str, currency: &str| UnbalancedEntry {
            entry_key: entry_key.to_owned(),
            currency: currency.to_owned(),
        };
        let read = LedgerRead {
            empty_entries: 4,
            empty_entries_shown: vec!["hollow".to_owned()],
            unbalanced_entries: Mismatches {
                counted: BTreeMap::from([("KRW".to_owned(), 9), ("USD".to_owned(), 1)]),
                shown: vec![entry("a", "KRW"), entry("b", "USD"), entry("c", "KRW")],
            },
            ..LedgerRead::default()
        };

        let findings = read.findings();

        assert_eq!(read.reconciliation().unbalanced_entries, 10);
        let found: Vec<(Invariant, &str, i64, Vec<String>)> = findings
            .iter()
            .map(|finding| {
                (
                    finding.invariant,
                    finding.currency.as_str(),
                    finding.counted,
                    finding.sample.clone(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (Invariant::EmptyEntry, "", 4, vec!["hollow".to_owned()]),
                (
                    Invariant::UnbalancedEntry,
                    "KRW",
                    9,
                    vec!["a".to_owned(), "c".to_owned()]
                ),
                (Invariant::UnbalancedEntry, "USD", 1, vec!["b".to_owned()]),
            ]
        );
        assert_eq!(ControlResult::of(&[], 0), ControlResult::NotApplicable);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSeen {
    pub incarnation: uuid::Uuid,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiftOf {
    pub key: String,
    pub block_id: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutGate {
    Open,
    Blocked(PayoutBlockedBy),
    NotRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutBlockedBy {
    NotEnforced,
    Block,
    RunPastItsDeadline,
    EvidenceTooOld,
}

impl PayoutBlockedBy {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotEnforced => "NOT_ENFORCED",
            Self::Block => "BLOCK",
            Self::RunPastItsDeadline => "RUN_PAST_ITS_DEADLINE",
            Self::EvidenceTooOld => "EVIDENCE_TOO_OLD",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObligationProvenance {
    Live,
    VerifiedLegacy,
}

impl ObligationProvenance {
    pub fn name(self) -> &'static str {
        match self {
            Self::Live => "LIVE",
            Self::VerifiedLegacy => "VERIFIED_LEGACY",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutClosing {
    Cancelled,
    Refused,
}

impl PayoutClosing {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "CANCELLED" => Some(Self::Cancelled),
            "REFUSED" => Some(Self::Refused),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cancelled => "CANCELLED",
            Self::Refused => "REFUSED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutObligation {
    pub payment_id: String,
    pub debit_request_id: String,
    pub merchant_id: String,
    pub owed: i64,
    pub offset: i64,
    pub entry_key: String,
    pub control_incarnation: Option<uuid::Uuid>,
    pub control_revision: Option<i64>,
    pub for_batch: bool,
}

impl PayoutObligation {
    pub fn asked(
        payment_id: &str,
        debit_request_id: &str,
        merchant_id: &str,
        owed: i64,
        offset: i64,
    ) -> Self {
        Self {
            payment_id: payment_id.to_owned(),
            debit_request_id: debit_request_id.to_owned(),
            merchant_id: merchant_id.to_owned(),
            owed,
            offset,
            entry_key: Entry::payout_key(payment_id),
            control_incarnation: None,
            control_revision: None,
            for_batch: false,
        }
    }

    pub fn sent(&self) -> i64 {
        self.owed - self.offset
    }

    pub fn same_obligation_as(&self, other: &Self) -> bool {
        self.payment_id == other.payment_id
            && self.debit_request_id == other.debit_request_id
            && self.merchant_id == other.merchant_id
            && self.owed == other.owed
            && self.offset == other.offset
            && self.entry_key == other.entry_key
            && self.for_batch == other.for_batch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutRecordedWhen {
    Now,
    Before,
}

impl PayoutRecordedWhen {
    pub fn name(self) -> &'static str {
        match self {
            Self::Now => "NOW",
            Self::Before => "BEFORE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutFact {
    pub recorded: PayoutRecordedWhen,
    pub obligation: PayoutObligation,
    pub debit_proved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoom {
    OffsetOverTheReceivable,
    Held,
    Short,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MerchantRoom {
    pub receivable: i64,
    pub booked: i64,
    pub reserved: i64,
}

impl MerchantRoom {
    pub fn take(&mut self, owed: i64, offset: i64) -> Result<(), NoRoom> {
        if offset > 0 && self.receivable < offset {
            return Err(NoRoom::OffsetOverTheReceivable);
        }
        if self.booked < owed {
            return Err(NoRoom::Short);
        }
        if self.booked - self.reserved < owed {
            return Err(NoRoom::Held);
        }
        self.receivable -= offset;
        self.booked -= owed;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObligationUnproven {
    KeyNotOfAPayment,
    NoDebitUnderThePayment,
    DebitDoesNotBackThePayout,
    CommandRecordedOtherwise,
    DebitOfAnotherObligation,
    EntryNotAPayout,
}

impl ObligationUnproven {
    pub fn name(self) -> &'static str {
        match self {
            Self::KeyNotOfAPayment => "KEY_NOT_OF_A_PAYMENT",
            Self::NoDebitUnderThePayment => "NO_DEBIT_UNDER_THE_PAYMENT",
            Self::DebitDoesNotBackThePayout => "DEBIT_DOES_NOT_BACK_THE_PAYOUT",
            Self::CommandRecordedOtherwise => "COMMAND_RECORDED_OTHERWISE",
            Self::DebitOfAnotherObligation => "DEBIT_OF_ANOTHER_OBLIGATION",
            Self::EntryNotAPayout => "ENTRY_NOT_A_PAYOUT",
        }
    }
}
