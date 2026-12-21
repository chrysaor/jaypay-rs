use std::collections::HashSet;
use time::{Date, OffsetDateTime};

use super::{CURRENCY, statement};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope<'a> {
    pub account: &'a str,
    pub currency: &'a str,
    pub day: Date,
    pub cut_off: OffsetDateTime,
    pub revision: i32,
}

#[derive(Clone, Copy)]
pub struct Closing<'a> {
    pub scope: Scope<'a>,
    pub balance: i64,
}

#[derive(Clone, Copy)]
pub enum Side {
    Ledger,
    Bank,
}

#[derive(Clone, Copy)]
pub enum Evidence<'a> {
    Timing(&'a str),
    Unmatched,
    Ambiguous,
    AmountMismatch,
}

#[derive(Clone, Copy)]
pub struct Item<'a> {
    pub scope: Scope<'a>,
    pub movement: &'a str,
    pub amount: i64,
    pub side: Side,
    pub first_seen: Date,
    pub evidence: Evidence<'a>,
}

impl Item<'_> {
    pub fn age_in_days(&self) -> i64 {
        (self.scope.day - self.first_seen).whole_days()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Incomplete,
    Difference,
    Balanced {
        ledger_only: i128,
        bank_only: i128,
        overdue: usize,
    },
}

pub fn bridge(
    ledger: Option<Closing<'_>>,
    bank: Option<Closing<'_>>,
    open: Option<&[Item<'_>]>,
) -> Outcome {
    let (Some(ledger), Some(bank), Some(open)) = (ledger, bank, open) else {
        return Outcome::Incomplete;
    };
    let scope = ledger.scope;
    if scope != bank.scope
        || scope.account.trim().is_empty()
        || scope.currency != CURRENCY
        || scope.revision <= 0
        || statement::cut_off(scope.day) != Some(scope.cut_off)
    {
        return Outcome::Incomplete;
    }

    let mut movements = HashSet::new();
    let mut references = HashSet::new();
    let (mut ledger_only, mut bank_only) = (0_i128, 0_i128);
    let mut has_exception = false;
    for item in open {
        if item.scope != scope
            || item.first_seen > scope.day
            || item.amount == 0
            || item.movement.trim().is_empty()
            || !movements.insert(item.movement)
        {
            return Outcome::Incomplete;
        }
        let Evidence::Timing(reference) = item.evidence else {
            has_exception = true;
            continue;
        };
        if reference.trim().is_empty() || !references.insert(reference) {
            return Outcome::Incomplete;
        }
        let total = match item.side {
            Side::Ledger => &mut ledger_only,
            Side::Bank => &mut bank_only,
        };
        let Some(sum) = total.checked_add(i128::from(item.amount)) else {
            return Outcome::Incomplete;
        };
        *total = sum;
    }

    let Some(adjusted) = i128::from(ledger.balance)
        .checked_sub(ledger_only)
        .and_then(|amount| amount.checked_add(bank_only))
    else {
        return Outcome::Incomplete;
    };
    if has_exception || adjusted != i128::from(bank.balance) {
        return Outcome::Difference;
    }
    Outcome::Balanced {
        ledger_only,
        bank_only,
        overdue: open.iter().filter(|item| item.age_in_days() >= 2).count(),
    }
}

#[cfg(test)]
mod tests;
