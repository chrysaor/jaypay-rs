use std::collections::{BTreeMap, BTreeSet};

use jaypay_top_up_review::Resolution;
use time::OffsetDateTime;

mod controls;

pub use controls::{Controls, Item};

const CURRENCY: &str = "KRW";
const BANK: &str = "BANK";
const WALLET: &str = "WALLET";
const RECHARGE_SUSPENSE: &str = "RECHARGE_SUSPENSE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub cutoff: OffsetDateTime,
    pub generation: u64,
    pub watermark: u64,
}

pub struct Page<'a, T> {
    pub boundary: Boundary,
    pub number: usize,
    pub items: &'a [T],
}

pub struct Manifest<'a, T> {
    pub controls: &'a Controls,
    pub page_count: usize,
    pub pages: &'a [Page<'a, T>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Posting {
    Hold,
    Release,
    Credit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    NothingAsked,
    Crediting,
    Holding,
    Held,
    Releasing,
    InReview,
    Settling(Resolution),
    Credited,
    CreditedAfterReview,
    Failed,
    RolledBack,
    RefundedAfterReview,
    Refused { held: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUp {
    pub request_id: String,
    pub member: String,
    pub amount: i64,
    pub standing: Standing,
    pub requested_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub request_id: String,
    pub lines: Vec<Line>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub account: String,
    pub owner: String,
    pub currency: String,
    pub amount: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Incomplete;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Missing,
    Unexpected,
    Mismatch,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub matched: usize,
    pub open: BTreeSet<String>,
    pub refused: BTreeSet<String>,
    pub findings: BTreeMap<String, Finding>,
}

enum Progress {
    Open,
    Settled,
    Refused,
}

impl Standing {
    fn allowed(self) -> &'static [&'static [Posting]] {
        use Posting::{Credit, Hold, Release};
        match self {
            Self::NothingAsked | Self::Failed | Self::Refused { held: false } => &[&[]],
            Self::Crediting => &[&[], &[Credit]],
            Self::Holding => &[&[], &[Hold]],
            Self::Held | Self::InReview | Self::Refused { held: true } => &[&[Hold]],
            Self::Releasing | Self::Settling(Resolution::Refunded) => &[&[Hold], &[Hold, Release]],
            Self::Settling(Resolution::Charged) => &[&[Hold], &[Hold, Release, Credit]],
            Self::Credited => &[&[Credit]],
            Self::CreditedAfterReview => &[&[Hold, Release, Credit]],
            Self::RolledBack => &[&[], &[Hold, Release]],
            Self::RefundedAfterReview => &[&[Hold, Release]],
        }
    }

    fn progress(self) -> Progress {
        match self {
            Self::NothingAsked
            | Self::Crediting
            | Self::Holding
            | Self::Held
            | Self::Releasing
            | Self::Settling(_) => Progress::Open,
            Self::Refused { .. } => Progress::Refused,
            Self::InReview
            | Self::Credited
            | Self::CreditedAfterReview
            | Self::Failed
            | Self::RolledBack
            | Self::RefundedAfterReview => Progress::Settled,
        }
    }
}

impl TopUp {
    fn posting(&self, entry: &Entry) -> Option<Posting> {
        let id = self.request_id.as_str();
        let (bank, wallet, suspense) = (
            (BANK, ""),
            (WALLET, self.member.as_str()),
            (RECHARGE_SUSPENSE, id),
        );
        let key = entry.key.as_str();
        if key == id && entry.moves(self.amount, bank, wallet) {
            Some(Posting::Credit)
        } else if (key.strip_prefix("held:") == Some(id) || key.strip_suffix("-held") == Some(id))
            && entry.moves(self.amount, bank, suspense)
        {
            Some(Posting::Hold)
        } else if (key.strip_prefix("released:") == Some(id)
            || key.strip_suffix("-released") == Some(id))
            && entry.moves(self.amount, suspense, bank)
        {
            Some(Posting::Release)
        } else {
            None
        }
    }

    fn finding(&self, entries: &[&Entry]) -> Option<Finding> {
        let mut posted = BTreeSet::new();
        for entry in entries {
            match self.posting(entry) {
                Some(posting) if posted.insert(posting) => {}
                _ => return Some(Finding::Mismatch),
            }
        }
        let allowed = self
            .standing
            .allowed()
            .iter()
            .map(|postings| postings.iter().copied().collect::<BTreeSet<_>>());
        if allowed.clone().any(|postings| postings == posted) {
            None
        } else if allowed
            .clone()
            .any(|postings| postings.is_superset(&posted))
        {
            Some(Finding::Missing)
        } else if allowed.clone().any(|postings| postings.is_subset(&posted)) {
            Some(Finding::Unexpected)
        } else {
            Some(Finding::Mismatch)
        }
    }
}

impl Entry {
    fn moves(&self, amount: i64, debited: (&str, &str), credited: (&str, &str)) -> bool {
        let is = |line: &Line, (account, owner): (&str, &str), amount: i64| {
            line.account == account
                && line.owner == owner
                && line.currency == CURRENCY
                && line.amount == amount
        };
        let [one, other] = self.lines.as_slice() else {
            return false;
        };
        (is(one, debited, amount) && is(other, credited, -amount))
            || (is(other, debited, amount) && is(one, credited, -amount))
    }
}

impl<T: Item> Manifest<'_, T> {
    fn items(&self) -> Result<Vec<&T>, Incomplete> {
        let boundary = self.controls.boundary;
        if boundary.generation == 0
            || boundary.watermark == 0
            || self.page_count == 0
            || self.pages.len() != self.page_count
        {
            return Err(Incomplete);
        }
        let mut numbers = BTreeSet::new();
        for page in self.pages {
            if page.boundary != boundary
                || !(1..=self.page_count).contains(&page.number)
                || !numbers.insert(page.number)
                || (self.page_count > 1 && page.items.is_empty())
            {
                return Err(Incomplete);
            }
        }
        let items: Vec<&T> = self.pages.iter().flat_map(|page| page.items).collect();
        if Controls::of(boundary, items.iter().copied())? != *self.controls {
            return Err(Incomplete);
        }
        Ok(items)
    }
}

pub fn compare(
    top_ups: Manifest<'_, TopUp>,
    ledger: Manifest<'_, Entry>,
) -> Result<Report, Incomplete> {
    if top_ups.controls.boundary.cutoff != ledger.controls.boundary.cutoff {
        return Err(Incomplete);
    }
    let top_ups = top_ups.items()?;
    let mut posted: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in ledger.items()? {
        posted
            .entry(entry.request_id.as_str())
            .or_default()
            .push(entry);
    }
    let mut report = Report::default();
    for top_up in top_ups {
        let id = top_up.request_id.as_str();
        let entries = posted.remove(id).unwrap_or_default();
        let finding = top_up.finding(&entries);
        match top_up.standing.progress() {
            Progress::Open => {
                report.open.insert(id.to_owned());
            }
            Progress::Refused => {
                report.refused.insert(id.to_owned());
            }
            Progress::Settled if finding.is_none() => report.matched += 1,
            Progress::Settled => {}
        }
        if let Some(finding) = finding {
            report.findings.insert(id.to_owned(), finding);
        }
    }
    for id in posted.into_keys() {
        report.findings.insert(id.to_owned(), Finding::Unexpected);
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
