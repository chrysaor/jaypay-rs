use std::collections::{BTreeMap, HashSet};

use super::{Batch, Expected, Line, Problem, StatementId, match_group, validate_postings};
use crate::domain::{
    cash_bridge::Scope,
    statement::{Anchor, ExpectedIssue, Issued, cut_off, verify_chain},
};

pub struct Inventory<'a> {
    pub source: &'a str,
    pub target: &'a StatementId,
    pub anchor: Option<&'a Anchor>,
    pub expected: &'a [ExpectedIssue],
}

pub struct LedgerControls<'a> {
    scope: Scope<'a>,
    postings: Vec<Expected>,
}

impl<'a> LedgerControls<'a> {
    pub fn capture(scope: Scope<'a>, postings: &[Expected]) -> Self {
        let mut postings = postings.to_vec();
        postings.sort_unstable_by_key(|item| item.line_id);
        Self { scope, postings }
    }

    fn covers(&self, scope: Scope<'_>, postings: &[Expected]) -> bool {
        if self.scope != scope || self.postings.len() != postings.len() {
            return false;
        }
        let mut received: Vec<_> = postings.iter().collect();
        received.sort_unstable_by_key(|item| item.line_id);
        self.postings.iter().eq(received)
    }
}

pub struct LedgerDay<'a> {
    pub scope: Scope<'a>,
    pub controls: LedgerControls<'a>,
    pub opening: i64,
    pub closing: i64,
    pub count: usize,
    pub credits: i128,
    pub debits: i128,
    pub postings: &'a [Expected],
    pub batches: &'a [(&'a str, &'a Batch)],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report<'a> {
    pub matched: usize,
    pub exceptions: BTreeMap<&'a str, Problem>,
    pub opening_gap: i128,
    pub closing_gap: i128,
}

#[derive(Default)]
struct Group<'a> {
    bank: Vec<&'a Line>,
    expected: Vec<&'a Expected>,
    batch: Option<&'a Batch>,
}

impl LedgerDay<'_> {
    fn validate(&self, id: &StatementId) -> Result<(), Problem> {
        let scope = self.scope;
        if scope.account != id.account
            || scope.currency != id.currency
            || scope.day != id.day
            || scope.revision != id.revision
            || Some(scope.cut_off) != cut_off(id.day)
            || self.count != self.postings.len()
            || !self.controls.covers(scope, self.postings)
        {
            return Err(Problem::SourceIncomplete);
        }

        validate_postings(self.postings)?;
        let (mut credits, mut debits) = (0_i128, 0_i128);
        for item in self.postings {
            if item.request_id.trim().is_empty()
                || item.account != id.account
                || item.currency != id.currency
            {
                return Err(Problem::SourceIncomplete);
            }
            let amount = i128::from(item.amount);
            if amount > 0 {
                credits = credits
                    .checked_add(amount)
                    .ok_or(Problem::SourceIncomplete)?;
            } else {
                debits = debits
                    .checked_sub(amount)
                    .ok_or(Problem::SourceIncomplete)?;
            }
        }
        if credits != self.credits
            || debits != self.debits
            || i128::from(self.opening)
                .checked_add(credits)
                .and_then(|sum| sum.checked_sub(debits))
                != Some(i128::from(self.closing))
        {
            return Err(Problem::SourceIncomplete);
        }
        Ok(())
    }
}

pub fn shadow<'a>(
    inventory: Inventory<'_>,
    received: &'a [Issued],
    ledger: Option<LedgerDay<'a>>,
) -> Result<Report<'a>, Problem> {
    let ledger = ledger.ok_or(Problem::SourceIncomplete)?;
    let statement = verify_chain(
        inventory.source,
        inventory.target,
        inventory.anchor,
        inventory.expected,
        received,
    )
    .ok_or(Problem::SourceIncomplete)?
    .statement();
    ledger.validate(&statement.id)?;

    let mut groups = BTreeMap::<&str, Group<'_>>::new();
    for line in &statement.lines {
        groups.entry(&line.request_id).or_default().bank.push(line);
    }
    for item in ledger.postings {
        groups
            .entry(&item.request_id)
            .or_default()
            .expected
            .push(item);
    }
    let mut batches = HashSet::new();
    for &(request, batch) in ledger.batches {
        let group = groups.get_mut(request).ok_or(Problem::SourceIncomplete)?;
        if group.batch.is_some() || batch.id.trim().is_empty() || !batches.insert(&batch.id) {
            return Err(Problem::SourceIncomplete);
        }
        group.batch = Some(batch);
    }

    let mut report = Report {
        matched: 0,
        exceptions: BTreeMap::new(),
        opening_gap: i128::from(ledger.opening) - i128::from(statement.opening),
        closing_gap: i128::from(ledger.closing) - i128::from(statement.closing),
    };
    for (request, group) in groups {
        match match_group(
            &statement.id,
            request,
            group.bank,
            group.expected,
            group.batch,
        ) {
            Ok(_) => report.matched += 1,
            Err(problem) => {
                report.exceptions.insert(request, problem);
            }
        }
    }
    Ok(report)
}
