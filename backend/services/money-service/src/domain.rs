use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

pub const LONGEST_REQUEST_ID: usize = 64;
pub const LONGEST_NUMBER: usize = 18;

const CREDIT_PREFIX: &str = "remittance-";
const CREDIT_SUFFIX: &str = "-increase";
const DEBIT_SUFFIX: &str = "-decrease";
const PAYOUT_PREFIX: &str = "payout:";
const CONFIRMED_PREFIX: &str = "confirmed:";
const NOT_PAID_PREFIX: &str = "not-paid:";
const REFUND_PREFIX: &str = "refund:";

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeStatus {
    Pending,
    Succeeded,
    Failed,
    RollbackUnconfirmed,
    Voided,
}

impl ChangeStatus {
    pub fn code(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Succeeded => 1,
            Self::Failed => 2,
            Self::RollbackUnconfirmed => 3,
            Self::Voided => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
            Self::Voided => "VOIDED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::Succeeded,
            Self::Failed,
            Self::RollbackUnconfirmed,
            Self::Voided,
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
            ChangeStatus::Pending | ChangeStatus::RollbackUnconfirmed => Self::NotSettled,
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
    pub key: String,
    pub lines: Vec<Line>,
}

impl Entry {
    pub fn found(key: &str, lines: Vec<Line>) -> Option<Self> {
        let balanced = lines
            .iter()
            .try_fold(0_i64, |sum, line| sum.checked_add(line.amount))
            == Some(0);
        let well_formed = lines.iter().all(|line| {
            line.amount != 0 && Account::new(line.account.kind, &line.account.owner).is_some()
        });
        (!key.trim().is_empty() && lines.len() >= 2 && balanced && well_formed).then(|| Self {
            key: key.to_owned(),
            lines,
        })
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
        Self::of(
            &format!("{request_id}-held"),
            [
                debit(Account::bank(), amount),
                credit(Account::recharge_suspense(request_id), amount),
            ],
        )
    }

    pub fn recharge_released(request_id: &str, amount: i64) -> Self {
        Self::of(
            &format!("{request_id}-released"),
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
        }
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
            | Self::Paid { amount, .. } => -*amount,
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
    DeadlineFailed,
}

impl ReviewState {
    pub const ALL: [ReviewState; 2] = [
        ReviewState::RollbackUnconfirmed,
        ReviewState::DeadlineFailed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LateMessage {
    pub message_id: String,
    pub request_id: Option<String>,
    pub kind: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub waited: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LateWork {
    pub deadlines: Vec<LateDeadline>,
    pub messages: Vec<LateMessage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    Open,
    Settled,
    Recoverable,
}

impl ClaimStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Settled => "SETTLED",
            Self::Recoverable => "RECOVERABLE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Open, Self::Settled, Self::Recoverable]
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
pub struct BankClaim {
    pub debit_request_id: String,
    pub refund_request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub status: ClaimStatus,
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
}

impl ReviewActionKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::AskAgain => "ASK_AGAIN",
            Self::Resolve => "RESOLVE",
            Self::RunDeadlineAgain => "RUN_DEADLINE_AGAIN",
            Self::CancelMessage => "CANCEL_MESSAGE",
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
