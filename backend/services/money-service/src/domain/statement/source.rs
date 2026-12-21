use std::collections::{BTreeMap, HashSet};

use sha2::{Digest, Sha256};

use super::{Controls, PriorClose, Statement, StatementId, complete};

#[derive(Clone)]
pub struct Anchor {
    pub source: String,
    pub reference: String,
    pub close: PriorClose,
}

#[derive(Clone)]
pub struct ExpectedIssue {
    pub id: StatementId,
    pub document: String,
    pub digest: [u8; 32],
}

#[derive(Clone)]
pub struct Issued {
    pub source: String,
    pub document: String,
    pub controls: Controls,
    pub statement: Statement,
}

fn text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

fn identity(hash: &mut Sha256, id: &StatementId) {
    text(hash, &id.account);
    text(hash, &id.currency);
    hash.update(id.day.to_julian_day().to_be_bytes());
    hash.update(id.revision.to_be_bytes());
}

impl Issued {
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"jaypay.statement.v1\0");
        text(&mut hash, &self.source);
        text(&mut hash, &self.document);
        identity(&mut hash, &self.controls.id);
        hash.update((self.controls.count as u64).to_be_bytes());
        hash.update(self.controls.credits.to_be_bytes());
        hash.update(self.controls.debits.to_be_bytes());
        identity(&mut hash, &self.statement.id);
        hash.update(self.statement.opening.to_be_bytes());
        hash.update(self.statement.closing.to_be_bytes());
        let mut lines: Vec<_> = self.statement.lines.iter().collect();
        lines.sort_unstable_by_key(|line| line.transaction_number);
        for line in lines {
            identity(&mut hash, &line.source);
            hash.update(line.transaction_number.to_be_bytes());
            text(&mut hash, &line.request_id);
            hash.update(line.amount.to_be_bytes());
            hash.update(line.booked_at.unix_timestamp_nanos().to_be_bytes());
        }
        hash.finalize().into()
    }
}

#[derive(Clone, Copy)]
pub struct Verified<'a>(&'a Statement);

impl<'a> Verified<'a> {
    pub fn statement(self) -> &'a Statement {
        self.0
    }
}

pub fn verify_chain<'a>(
    source: &str,
    target: &StatementId,
    anchor: Option<&Anchor>,
    expected: &[ExpectedIssue],
    received: &'a [Issued],
) -> Option<Verified<'a>> {
    let anchor = anchor?;
    if source.trim().is_empty() || source != anchor.source || anchor.reference.trim().is_empty() {
        return None;
    }
    let mut documents = HashSet::new();
    let mut inventory = BTreeMap::new();
    for issue in expected {
        if issue.document.trim().is_empty()
            || !documents.insert(&issue.document)
            || inventory.insert(issue.id.day, issue).is_some()
        {
            return None;
        }
    }
    let mut statements = BTreeMap::new();
    for issued in received {
        let statement = &issued.statement;
        let issue = inventory.get(&statement.id.day)?;
        if issued.source != source
            || issued.document != issue.document
            || statement.id != issue.id
            || issued.digest() != issue.digest
        {
            return None;
        }
        statements.insert(statement.id.day, issued);
    }
    if statements.len() != inventory.len() {
        return None;
    }
    let mut prior = anchor.close.clone();
    let mut numbers = HashSet::new();
    let mut last = None;
    for issued in statements.into_values() {
        let statement = &issued.statement;
        if !complete(&issued.controls, Some(&prior), Some(statement))
            || statement
                .lines
                .iter()
                .any(|line| !numbers.insert(line.transaction_number))
        {
            return None;
        }
        prior.day = statement.id.day;
        prior.balance = statement.closing;
        last = Some(statement);
    }
    let last = last?;
    (&last.id == target).then_some(Verified(last))
}
