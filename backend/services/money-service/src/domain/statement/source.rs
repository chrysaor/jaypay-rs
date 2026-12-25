use jaypay_business_zone::BusinessZone;
use sha2::{Digest, Sha256};

use super::{Controls, Statement, StatementId, adds_up};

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

fn is_the_issue(source: &str, issue: &ExpectedIssue, issued: &Issued) -> bool {
    issued.source == source
        && issued.document == issue.document
        && issued.statement.id == issue.id
        && issued.digest() == issue.digest
}

pub fn verify_alone<'a>(
    source: &str,
    issue: &ExpectedIssue,
    issued: &'a Issued,
    zone: &BusinessZone,
) -> Option<Verified<'a>> {
    (!source.trim().is_empty()
        && !issue.document.trim().is_empty()
        && is_the_issue(source, issue, issued)
        && adds_up(&issued.controls, &issued.statement, zone))
    .then_some(Verified(&issued.statement))
}
