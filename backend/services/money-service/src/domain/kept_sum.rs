use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use super::{
    AccountType, Invariant, LedgerRead, RECONCILIATION_ALGORITHM, RunReason,
    checkpoint::{Generation, GenerationSeen},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSum {
    pub kept_sum_id: i64,
    pub root_kept_sum_id: i64,
    pub run_id: i64,
    pub boundary: i64,
    pub entries: i64,
    pub built_in: Generation,
    pub algorithm_version: i32,
    pub agreed: bool,
    pub confirmed_lately: bool,
}

impl KeptSum {
    pub fn serves(&self, here: &Generation, boundary: i64) -> bool {
        self.agreed
            && self.confirmed_lately
            && self.algorithm_version == RECONCILIATION_ALGORITHM
            && here.seen_against(Some(&self.built_in)) == GenerationSeen::Same
            && self.boundary <= boundary
    }
}

pub type Totals = BTreeMap<(String, String), Part>;

pub const A_SUM_SERVES_AFTER_IT_WAS_CONFIRMED_FOR: Duration = Duration::from_secs(48 * 60 * 60);

pub fn came_between(before: &Totals, after: &Totals) -> Option<Totals> {
    let mut came = after.clone();
    for (account, part) in before {
        let left = came.entry(account.clone()).or_default();
        *left = left.without(*part)?;
    }
    came.retain(|_, part| *part != Part::default());
    Some(came)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub total: i64,
    pub lines: i64,
}

impl Part {
    pub fn and(self, other: Self) -> Option<Self> {
        Some(Self {
            total: self.total.checked_add(other.total)?,
            lines: self.lines.checked_add(other.lines)?,
        })
    }

    pub fn without(self, other: Self) -> Option<Self> {
        Some(Self {
            total: self.total.checked_sub(other.total)?,
            lines: self.lines.checked_sub(other.lines)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuiltFrom {
    TheWholeLedger(Generation),
    TheSumBefore {
        kept_sum_id: i64,
        root_kept_sum_id: i64,
        boundary: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NextSum {
    pub from: BuiltFrom,
    pub newest_seen: Option<i64>,
    pub entries: i64,
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SumUsed {
    pub kept_sum_id: i64,
    pub root_kept_sum_id: i64,
    pub increment_lines: i64,
    pub tail_lines: i64,
    pub differs_from_the_ledger_in: Option<Vec<&'static str>>,
}

impl SumUsed {
    pub fn agrees(&self) -> Option<bool> {
        self.differs_from_the_ledger_in.as_ref().map(Vec::is_empty)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SumRead {
    pub used: Option<SumUsed>,
    pub next: Option<NextSum>,
}

impl LedgerRead {
    pub fn journal_is_clean(&self) -> bool {
        self.findings().iter().all(|finding| {
            !matches!(
                finding.invariant,
                Invariant::JournalNotZero
                    | Invariant::UnknownAccountType
                    | Invariant::UnbalancedEntry
                    | Invariant::EmptyEntry
            )
        })
    }

    pub fn parts(&self) -> Totals {
        let known = self.totals.iter().map(|total| {
            (
                (total.account_type.name().to_owned(), total.currency.clone()),
                Part {
                    total: total.total,
                    lines: total.lines,
                },
            )
        });
        let unknown = self.unknown_totals.iter().map(|total| {
            (
                (total.account_type.clone(), total.currency.clone()),
                Part {
                    total: total.total,
                    lines: total.lines,
                },
            )
        });
        known.chain(unknown).collect()
    }

    pub fn accounts_that_differ(&self) -> BTreeSet<(String, String, String)> {
        let wallets = self.mismatched_wallets.shown.iter().map(|wallet| {
            (
                AccountType::Wallet.name().to_owned(),
                wallet.membership_id.clone(),
                wallet.currency.clone(),
            )
        });
        let balances = self
            .mismatched_account_balances
            .shown
            .iter()
            .map(|balance| {
                (
                    balance.account_type.clone(),
                    balance.account_owner.clone(),
                    balance.currency.clone(),
                )
            });
        let of_merchants = self.balance_differences.first.iter().flat_map(|merchant| {
            AccountType::ALL
                .into_iter()
                .filter(|kind| kind.differs_for_one_merchant())
                .map(|kind| {
                    (
                        kind.name().to_owned(),
                        merchant.merchant_id.to_string(),
                        merchant.currency.clone(),
                    )
                })
        });
        wallets.chain(balances).chain(of_merchants).collect()
    }

    pub fn wallets_differ_in_total_and_none_by_itself(&self) -> bool {
        let in_the_ledger: i128 = self
            .totals
            .iter()
            .filter(|total| total.account_type == AccountType::Wallet)
            .map(|total| i128::from(total.total))
            .sum();
        in_the_ledger != -i128::from(self.wallet_balances) && self.mismatched_wallets.count() == 0
    }

    fn open_items(&self) -> BTreeMap<(&'static str, &str), (i64, Option<i64>)> {
        self.totals
            .iter()
            .filter(|total| total.open_items > 0)
            .map(|total| {
                (
                    (total.account_type.name(), total.currency.as_str()),
                    (total.open_items, total.oldest_item_age_seconds),
                )
            })
            .collect()
    }

    fn open_items_agree(&self, from_a_sum: &Self) -> bool {
        let whole = self.open_items();
        let summed = from_a_sum.open_items();
        whole.len() == summed.len()
            && whole.iter().zip(&summed).all(|(whole, summed)| {
                whole.0 == summed.0 && whole.1.0 == summed.1.0 && summed.1.1 <= whole.1.1
            })
    }

    pub fn differs_in(&self, from_a_sum: &Self) -> Vec<&'static str> {
        [
            ("totals", self.parts() == from_a_sum.parts()),
            ("open items", self.open_items_agree(from_a_sum)),
            ("entries", self.entries == from_a_sum.entries),
            (
                "wallet balances",
                self.wallet_balances == from_a_sum.wallet_balances,
            ),
            ("bank claims", self.bank_claims == from_a_sum.bank_claims),
            (
                "entries without lines",
                (self.empty_entries, &self.empty_entries_shown)
                    == (from_a_sum.empty_entries, &from_a_sum.empty_entries_shown),
            ),
            (
                "unbalanced entries",
                self.unbalanced_entries == from_a_sum.unbalanced_entries,
            ),
            (
                "wallets",
                self.mismatched_wallets == from_a_sum.mismatched_wallets,
            ),
            (
                "account balances",
                self.mismatched_account_balances == from_a_sum.mismatched_account_balances,
            ),
            (
                "reserved amounts",
                self.mismatched_reserved == from_a_sum.mismatched_reserved,
            ),
            (
                "balances of merchants",
                self.balance_differences == from_a_sum.balance_differences,
            ),
            (
                "findings",
                self.findings() == from_a_sum.findings()
                    && self.scoped(&self.findings()) == from_a_sum.scoped(&from_a_sum.findings()),
            ),
        ]
        .into_iter()
        .filter_map(|(part, agrees)| (!agrees).then_some(part))
        .collect()
    }
}

const LEFT_TO_KEEP_THE_READING: Duration = Duration::from_secs(2);

pub fn time_beside(reason: RunReason, left: Duration) -> Option<Duration> {
    let spare = left
        .checked_sub(LEFT_TO_KEEP_THE_READING)
        .filter(|spare| !spare.is_zero())?;
    Some(match reason {
        RunReason::Scheduled => spare / 2,
        RunReason::OnDemand => spare / 4,
    })
}
