use std::collections::HashSet;
use time::{Date, OffsetDateTime, UtcOffset};

use super::CURRENCY;

pub mod intake;
mod source;
pub use source::{Anchor, ExpectedIssue, Issued, Verified, verify_alone, verify_chain};

#[derive(Clone, PartialEq, Eq)]
pub struct StatementId {
    pub account: String,
    pub currency: String,
    pub day: Date,
    pub revision: i32,
}

#[derive(Clone)]
pub struct Controls {
    pub id: StatementId,
    pub count: usize,
    pub credits: i128,
    pub debits: i128,
}

#[derive(Clone)]
pub struct PriorClose {
    pub account: String,
    pub currency: String,
    pub day: Date,
    pub balance: i64,
}

#[derive(Clone)]
pub struct Statement {
    pub id: StatementId,
    pub opening: i64,
    pub closing: i64,
    pub lines: Vec<Line>,
}

#[derive(Clone)]
pub struct Line {
    pub source: StatementId,
    pub transaction_number: i64,
    pub request_id: String,
    pub amount: i64,
    pub booked_at: OffsetDateTime,
}

pub fn complete(
    controls: &Controls,
    prior: Option<&PriorClose>,
    statement: Option<&Statement>,
) -> bool {
    let (Some(prior), Some(statement)) = (prior, statement) else {
        return false;
    };
    let id = &statement.id;
    prior.account == id.account
        && prior.currency == id.currency
        && id.day.previous_day() == Some(prior.day)
        && prior.balance == statement.opening
        && adds_up(controls, statement)
}

pub fn adds_up(controls: &Controls, statement: &Statement) -> bool {
    let id = &statement.id;
    *id == controls.id
        && !id.account.trim().is_empty()
        && id.currency == CURRENCY
        && id.revision > 0
        && statement.lines.len() == controls.count
        && totals(&statement.lines, id) == Some((controls.credits, controls.debits))
        && i128::from(statement.opening)
            .checked_add(controls.credits)
            .and_then(|balance| balance.checked_sub(controls.debits))
            == Some(i128::from(statement.closing))
}

fn business_offset() -> Option<UtcOffset> {
    UtcOffset::from_hms(9, 0, 0).ok()
}

pub(super) fn cut_off(day: Date) -> Option<OffsetDateTime> {
    Some(day.next_day()?.midnight().assume_offset(business_offset()?))
}

pub fn day_of(at: OffsetDateTime) -> Option<Date> {
    Some(at.checked_to_offset(business_offset()?)?.date())
}

fn totals(lines: &[Line], id: &StatementId) -> Option<(i128, i128)> {
    let mut numbers = HashSet::new();
    let (mut credits, mut debits) = (0_i128, 0_i128);
    for line in lines {
        if line.source != *id
            || line.transaction_number <= 0
            || !numbers.insert(line.transaction_number)
            || line.request_id.trim().is_empty()
            || line.amount == 0
            || day_of(line.booked_at)? != id.day
        {
            return None;
        }
        let amount = i128::from(line.amount);
        if amount > 0 {
            credits = credits.checked_add(amount)?;
        } else {
            debits = debits.checked_sub(amount)?;
        }
    }
    Some((credits, debits))
}

#[cfg(test)]
mod tests;
