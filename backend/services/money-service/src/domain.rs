use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

use time::{Date, OffsetDateTime};

pub const LONGEST_REQUEST_ID: usize = 64;
pub const LONGEST_NUMBER: usize = 18;
pub const CURRENCY: &str = "KRW";

const CREDIT_PREFIX: &str = "remittance-";
const CREDIT_SUFFIX: &str = "-increase";
const DEBIT_SUFFIX: &str = "-decrease";
const PAYOUT_PREFIX: &str = "payout:";
const CONFIRMED_PREFIX: &str = "confirmed:";
const NOT_PAID_PREFIX: &str = "not-paid:";
const PAID_AGAIN_BY: &str = ":again:";
const RECOVERED_PREFIX: &str = "recovered:";
const REFUND_PREFIX: &str = "refund:";

const HELD_PREFIX: &str = "held:";
const RELEASED_PREFIX: &str = "released:";
const RELEASED_BEFORE_SUFFIX: &str = "-released";
const HELD_BEFORE_SUFFIX: &str = "-held";

pub fn well_formed_request_id(value: &str) -> bool {
    (1..=LONGEST_REQUEST_ID).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn well_formed_number(value: &str) -> bool {
    (1..=LONGEST_NUMBER).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredAccount {
    pub bank_name: String,
    pub bank_account_number: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RechargeFailure {
    NoBankAccount,
    MemberNotConfirmed,
    BankAccountNotConfirmed,
    ChargeRefused,
    DeadlinePassed,
}

impl RechargeFailure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoBankAccount => "The member has no registered bank account",
            Self::MemberNotConfirmed => "membership-service did not confirm the member",
            Self::BankAccountNotConfirmed => "The bank did not confirm the account",
            Self::ChargeRefused => "The bank refused the charge",
            Self::DeadlinePassed => "The recharge did not finish before its deadline",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountType {
    Wallet,
    MerchantPayables,
    MerchantReceivables,
    FeeRevenue,
    Bank,
    DirectTopUpClearing,
    BankTransferClearing,
    RechargeSuspense,
    PaidAheadOfBank,
    Adjustments,
}

impl AccountType {
    pub const WITH_A_BALANCE_ROW: [Self; 1] = [Self::MerchantPayables];

    pub fn name(self) -> &'static str {
        match self {
            Self::Wallet => "WALLET",
            Self::MerchantPayables => "MERCHANT_PAYABLES",
            Self::MerchantReceivables => "MERCHANT_RECEIVABLES",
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
        [
            Self::Wallet,
            Self::MerchantPayables,
            Self::MerchantReceivables,
            Self::FeeRevenue,
            Self::Bank,
            Self::DirectTopUpClearing,
            Self::BankTransferClearing,
            Self::RechargeSuspense,
            Self::PaidAheadOfBank,
            Self::Adjustments,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }

    fn owned(self) -> bool {
        !matches!(self, Self::FeeRevenue | Self::Bank | Self::Adjustments)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub kind: AccountType,
    pub owner: String,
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
    pub const HELD: [AccountType; 2] = [AccountType::Wallet, AccountType::MerchantPayables];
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
            && Self::HELD.contains(&hold.account.kind)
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
        format!(
            "{}{}",
            Entry::refunds_prefix(&self.payment_id),
            self.refund_id
        )
    }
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
        self.postable().map(|()| Posting(self))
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

    pub fn taken_from_the_balance_rows(&self) -> Vec<(Account, i64)> {
        self.changes_of_the_balance_rows()
            .into_iter()
            .filter(|(_, change)| *change < 0)
            .map(|(account, change)| (account, -change))
            .collect()
    }

    pub fn changes_of_the_balance_rows(&self) -> Vec<(Account, i64)> {
        let mut changes: Vec<(Account, i64)> = Vec::new();
        for line in &self.lines {
            if !AccountType::WITH_A_BALANCE_ROW.contains(&line.account.kind) {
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

    pub fn refunds_prefix(payment_id: &str) -> String {
        format!("{REFUND_PREFIX}{payment_id}:")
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
        Self::found(key, lines)
    }

    pub fn debits(&self) -> i64 {
        self.lines
            .iter()
            .map(|line| line.amount)
            .filter(|amount| *amount > 0)
            .sum()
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
    pub wallet_balance: i64,
    pub ledger_balance: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedMismatch {
    pub membership_id: String,
    pub reserved: i64,
    pub open_holds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBalanceMismatch {
    pub account_type: AccountType,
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
        let debit_of = |kind| debits.get(&kind).copied().unwrap_or_default();
        let clearing = |kind, balance| {
            let open = open_items.get(&kind).copied().unwrap_or_default();
            Clearing {
                balance,
                items: open.count,
                oldest_item_age_seconds: open.oldest_age_seconds,
            }
        };
        let bank = debit_of(AccountType::Bank);
        let wallets = -debit_of(AccountType::Wallet);
        let merchant_payables = -debit_of(AccountType::MerchantPayables);
        let merchant_receivables = debit_of(AccountType::MerchantReceivables);
        let fee_revenue = -debit_of(AccountType::FeeRevenue);
        let direct_top_ups = clearing(
            AccountType::DirectTopUpClearing,
            debit_of(AccountType::DirectTopUpClearing),
        );
        let bank_transfers = clearing(
            AccountType::BankTransferClearing,
            -debit_of(AccountType::BankTransferClearing),
        );
        let held_recharges = clearing(
            AccountType::RechargeSuspense,
            -debit_of(AccountType::RechargeSuspense),
        );
        let paid_ahead_of_bank = debit_of(AccountType::PaidAheadOfBank);
        let adjustments = debit_of(AccountType::Adjustments);
        Self {
            bank,
            wallets,
            merchant_payables,
            merchant_receivables,
            fee_revenue,
            direct_top_up_clearing: direct_top_ups,
            bank_transfer_clearing: bank_transfers,
            recharge_suspense: held_recharges,
            paid_ahead_of_bank,
            adjustments,
            bank_claims,
            bank_claims_difference: paid_ahead_of_bank - bank_claims,
            wallet_balances,
            difference: bank + direct_top_ups.balance
                - bank_transfers.balance
                - held_recharges.balance
                - wallet_balances
                - merchant_payables
                + merchant_receivables
                - fee_revenue
                + paid_ahead_of_bank
                + adjustments,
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
pub struct Review {
    pub request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub state: ReviewState,
    pub review_needed_at: SystemTime,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub deadline_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    RollbackUnconfirmed,
    ChargeRefusedButMoved,
    DeadlineFailed,
}

impl ReviewState {
    pub const ALL: [ReviewState; 3] = [
        ReviewState::RollbackUnconfirmed,
        ReviewState::ChargeRefusedButMoved,
        ReviewState::DeadlineFailed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
            Self::ChargeRefusedButMoved => CHARGE_REFUSED_BUT_MOVED,
            Self::DeadlineFailed => "DEADLINE_FAILED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeadlineRunAgain {
    Scheduled { request_id: String },
    NotFailed,
    NamesNoTopUp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageCancelled {
    Cancelled { request_id: String, kind: String },
    NotWaiting,
    BeingSent,
    NoCall,
    TopUpHasNoDeadline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LateDeadline {
    pub deadline_id: String,
    pub request_id: Option<String>,
    pub kind: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub late: Duration,
    pub failed: bool,
    pub since: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LateMessage {
    pub message_id: String,
    pub request_id: Option<String>,
    pub kind: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub waited: Duration,
    pub since: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetAsideMessage {
    pub message_id: String,
    pub request_id: String,
    pub membership_id: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub set_aside: Duration,
    pub since: OffsetDateTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LateWork {
    pub deadlines: Vec<LateDeadline>,
    pub messages: Vec<LateMessage>,
    pub set_aside: Vec<SetAsideMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageNamed {
    pub message_id: String,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageSetAside {
    SetAside(MessageNamed),
    NotWaiting,
    BeingSent,
    NoNotice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageSentAgain {
    Waiting(MessageNamed),
    NotSetAside,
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
pub enum Resolution {
    Refunded,
    Charged,
}

impl Resolution {
    pub fn name(self) -> &'static str {
        match self {
            Self::Refunded => "REFUNDED",
            Self::Charged => "CHARGED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Refunded, Self::Charged]
            .into_iter()
            .find(|resolution| resolution.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundAsked {
    Finished,
    Unconfirmed,
    Refused,
    NotAnswered,
}

impl RefundAsked {
    pub fn name(self) -> &'static str {
        match self {
            Self::Finished => "REFUNDED",
            Self::Unconfirmed => "UNCONFIRMED",
            Self::Refused => "REFUSED",
            Self::NotAnswered => "NOT_ANSWERED",
        }
    }

    pub fn error(self) -> &'static str {
        match self {
            Self::Finished => "The bank confirmed the refund",
            Self::Unconfirmed => "The bank has not confirmed the refund",
            Self::Refused => "The bank refused the refund",
            Self::NotAnswered => "banking-service did not answer",
        }
    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUp {
    pub request_id: String,
    pub amount: i64,
    pub status: ChangeStatus,
    pub requested_at: SystemTime,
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
    Ended(SumsState),
}

pub const RECONCILIATION_ALGORITHM: i32 = 1;
pub const FINDING_SAMPLE: usize = 50;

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
}

impl Invariant {
    pub const ALL: [Self; 6] = [
        Self::DifferenceNotZero,
        Self::UnbalancedEntry,
        Self::WalletDiffers,
        Self::AccountBalanceDiffers,
        Self::ReservedDiffers,
        Self::BankClaimsDiffer,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::DifferenceNotZero => "DIFFERENCE_NOT_ZERO",
            Self::UnbalancedEntry => "UNBALANCED_ENTRY",
            Self::WalletDiffers => "WALLET_DIFFERS",
            Self::AccountBalanceDiffers => "ACCOUNT_BALANCE_DIFFERS",
            Self::ReservedDiffers => "RESERVED_DIFFERS",
            Self::BankClaimsDiffer => "BANK_CLAIMS_DIFFER",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|invariant| invariant.name() == name)
    }

    pub fn gating(self) -> bool {
        matches!(
            self,
            Self::DifferenceNotZero | Self::UnbalancedEntry | Self::WalletDiffers
        )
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
    fn counted(invariant: Invariant, counted: i64, sample: Vec<String>) -> Option<Self> {
        (counted > 0).then(|| Self {
            invariant,
            currency: String::new(),
            counted,
            amount: None,
            sample: sample.into_iter().take(FINDING_SAMPLE).collect(),
        })
    }

    fn amount(invariant: Invariant, amount: i64) -> Option<Self> {
        (amount != 0).then(|| Self {
            invariant,
            currency: String::new(),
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
pub struct LedgerRead {
    pub totals: Vec<AccountTotal>,
    pub entries: i64,
    pub wallet_balances: i64,
    pub bank_claims: i64,
    pub unbalanced_entries: i64,
    pub mismatched_wallet_count: i64,
    pub mismatched_wallets: Vec<WalletMismatch>,
    pub mismatched_account_balance_count: i64,
    pub mismatched_account_balances: Vec<AccountBalanceMismatch>,
    pub mismatched_reserved_count: i64,
    pub mismatched_reserved: Vec<ReservedMismatch>,
}

impl LedgerRead {
    pub fn lines(&self) -> i64 {
        self.totals.iter().map(|total| total.lines).sum()
    }

    pub fn reconciliation(&self) -> Reconciliation {
        let mut debits: HashMap<AccountType, i64> = HashMap::new();
        let mut open_items: HashMap<AccountType, OpenItems> = HashMap::new();
        for total in &self.totals {
            *debits.entry(total.account_type).or_default() += total.total;
            if total.open_items > 0 {
                let open = open_items.entry(total.account_type).or_default();
                open.count += total.open_items;
                open.oldest_age_seconds =
                    open.oldest_age_seconds.max(total.oldest_item_age_seconds);
            }
        }
        Reconciliation::of(
            &debits,
            &open_items,
            self.wallet_balances,
            self.bank_claims,
            self.unbalanced_entries,
            self.mismatched_wallet_count,
            self.mismatched_wallets.clone(),
        )
        .with_account_balances(
            self.mismatched_account_balance_count,
            self.mismatched_account_balances.clone(),
        )
        .with_reserved(
            self.mismatched_reserved_count,
            self.mismatched_reserved.clone(),
        )
    }

    pub fn findings(&self) -> Vec<Finding> {
        let reconciliation = self.reconciliation();
        [
            Finding::amount(Invariant::DifferenceNotZero, reconciliation.difference),
            Finding::counted(
                Invariant::UnbalancedEntry,
                reconciliation.unbalanced_entries,
                Vec::new(),
            ),
            Finding::counted(
                Invariant::WalletDiffers,
                reconciliation.mismatched_wallet_count,
                reconciliation
                    .mismatched_wallets
                    .iter()
                    .map(|wallet| wallet.membership_id.clone())
                    .collect(),
            ),
            Finding::counted(
                Invariant::AccountBalanceDiffers,
                reconciliation.mismatched_account_balance_count,
                reconciliation
                    .mismatched_account_balances
                    .iter()
                    .map(|account| {
                        format!(
                            "{}:{}:{}",
                            account.account_type.name(),
                            account.account_owner,
                            account.currency
                        )
                    })
                    .collect(),
            ),
            Finding::counted(
                Invariant::ReservedDiffers,
                reconciliation.mismatched_reserved_count,
                reconciliation
                    .mismatched_reserved
                    .iter()
                    .map(|wallet| wallet.membership_id.clone())
                    .collect(),
            ),
            Finding::amount(
                Invariant::BankClaimsDiffer,
                reconciliation.bank_claims_difference,
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn result(&self) -> ControlResult {
        ControlResult::of(&self.findings(), self.lines())
    }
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
