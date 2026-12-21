use std::collections::HashSet;

use super::statement::{Line, StatementId, Verified};

mod shadow;
pub use shadow::{Inventory, LedgerControls, LedgerDay, Report, shadow};

#[derive(Clone, PartialEq, Eq)]
pub struct Expected {
    pub movement: String,
    pub account: String,
    pub currency: String,
    pub request_id: String,
    pub line_id: i64,
    pub entry_key: String,
    pub amount: i64,
}

pub struct Batch {
    pub id: String,
    pub transactions: Vec<i64>,
    pub movements: Vec<String>,
}

pub struct Allocation<'a> {
    pub(crate) id: &'a StatementId,
    pub(crate) request: &'a str,
    pub(crate) batch: Option<&'a str>,
    pub(crate) bank: Vec<&'a Line>,
    pub(crate) expected: Vec<&'a Expected>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    SourceIncomplete,
    Unmatched,
    Ambiguous,
    AmountMismatch,
}

pub fn match_request<'a>(
    verified: Option<Verified<'a>>,
    request: &'a str,
    expected: &'a [Expected],
    batch: Option<&'a Batch>,
) -> Result<Allocation<'a>, Problem> {
    if request.trim().is_empty() {
        return Err(Problem::SourceIncomplete);
    }
    let statement = verified.ok_or(Problem::SourceIncomplete)?.statement();
    let bank: Vec<_> = statement
        .lines
        .iter()
        .filter(|line| line.request_id == request)
        .collect();
    if bank.is_empty() {
        return Err(Problem::Unmatched);
    }
    validate_postings(expected)?;
    match_group(
        &statement.id,
        request,
        bank,
        expected.iter().collect(),
        batch,
    )
}

fn validate_postings(expected: &[Expected]) -> Result<(), Problem> {
    let mut movements = HashSet::new();
    let mut postings = HashSet::new();
    for item in expected {
        if item.movement.trim().is_empty()
            || item.entry_key.trim().is_empty()
            || item.line_id <= 0
            || item.amount == 0
            || !movements.insert(&item.movement)
            || !postings.insert(item.line_id)
        {
            return Err(Problem::SourceIncomplete);
        }
    }
    Ok(())
}

fn match_group<'a>(
    id: &'a StatementId,
    request: &'a str,
    mut bank: Vec<&'a Line>,
    mut expected: Vec<&'a Expected>,
    batch: Option<&'a Batch>,
) -> Result<Allocation<'a>, Problem> {
    let direction = bank.first().ok_or(Problem::Unmatched)?.amount.signum();
    if expected.is_empty()
        || expected.iter().any(|item| {
            item.request_id != request || item.account != id.account || item.currency != id.currency
        })
    {
        return Err(Problem::Unmatched);
    }
    bank.sort_unstable_by_key(|line| line.transaction_number);
    expected.sort_unstable_by_key(|item| &item.movement);
    if bank.len() > 1 && expected.len() > 1 {
        return Err(Problem::Ambiguous);
    }
    if let Some(batch) = batch {
        if !batch.covers(&bank, &expected) {
            return Err(Problem::Ambiguous);
        }
    } else if bank.len() > 1 || expected.len() > 1 {
        return Err(Problem::Ambiguous);
    }

    let bank_total = total(bank.iter().map(|line| line.amount), direction)?;
    let posted_total = total(expected.iter().map(|item| item.amount), direction)?;
    if bank_total != posted_total {
        return Err(Problem::AmountMismatch);
    }
    Ok(Allocation {
        id,
        request,
        batch: batch.map(|batch| batch.id.as_str()),
        bank,
        expected,
    })
}

impl Batch {
    fn covers(&self, bank: &[&Line], expected: &[&Expected]) -> bool {
        if self.id.trim().is_empty()
            || self.transactions.len() != bank.len()
            || self.movements.len() != expected.len()
        {
            return false;
        }
        let mut transactions = self.transactions.clone();
        let mut movements: Vec<_> = self.movements.iter().collect();
        transactions.sort_unstable();
        movements.sort_unstable();
        transactions
            .into_iter()
            .eq(bank.iter().map(|line| line.transaction_number))
            && movements
                .into_iter()
                .eq(expected.iter().map(|item| &item.movement))
    }
}

fn total(mut amounts: impl Iterator<Item = i64>, direction: i64) -> Result<i128, Problem> {
    amounts.try_fold(0_i128, |sum, amount| {
        if amount.signum() != direction {
            return Err(Problem::AmountMismatch);
        }
        sum.checked_add(i128::from(amount))
            .ok_or(Problem::AmountMismatch)
    })
}

#[cfg(test)]
mod tests;
