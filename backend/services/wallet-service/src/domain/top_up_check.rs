use std::collections::{BTreeMap, BTreeSet};

use jaypay_top_up_review::Resolution;
use time::OffsetDateTime;

mod controls;
mod verdict;

pub use controls::{Controls, Item};
pub use verdict::{
    Answer, Found, LONGEST_LEDGER_EVIDENCE, LONGEST_WALLET_EVIDENCE, Look, Mark, Records, Seen,
    TopUpResult, Verdict, judge,
};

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
pub enum Hold {
    RefusedCharge,
    RefundUnconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Voided,
    Credited,
    Held(Hold),
    Released,
    CreditedFromHold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Credit,
    Void,
    Hold(Hold),
    Release(Hold),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    NothingAsked,
    Voiding,
    RollingBack,
    Crediting,
    HoldingARefusedCharge,
    HoldingARefund,
    HeldForARefund,
    Releasing,
    InReview(Hold),
    Settling(Hold, Resolution),
    Credited,
    CreditedAfterReview,
    Failed,
    RolledBack,
    RefundedAfterReview,
    Refused(Asked),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    Missing,
    Unexpected,
    Mismatch,
    LedgerRecordsDisagree,
    WalletRecordsDisagree,
    NotCompared,
    EntryWithoutATopUp,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub matched: usize,
    pub open: BTreeSet<String>,
    pub refused: BTreeSet<String>,
    pub findings: BTreeMap<String, Finding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Open,
    Settled,
    Refused,
}

impl Finding {
    pub const ALL: [Self; 7] = [
        Self::Missing,
        Self::Unexpected,
        Self::Mismatch,
        Self::LedgerRecordsDisagree,
        Self::WalletRecordsDisagree,
        Self::NotCompared,
        Self::EntryWithoutATopUp,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "MISSING",
            Self::Unexpected => "UNEXPECTED",
            Self::Mismatch => "MISMATCH",
            Self::LedgerRecordsDisagree => "LEDGER_RECORDS_DISAGREE",
            Self::WalletRecordsDisagree => "WALLET_RECORDS_DISAGREE",
            Self::NotCompared => "NOT_COMPARED",
            Self::EntryWithoutATopUp => "ENTRY_WITHOUT_A_TOP_UP",
        }
    }
}

impl Kept {
    fn postings(self) -> &'static [Posting] {
        use Posting::{Credit, Hold, Release};
        match self {
            Self::Nothing | Self::Voided => &[],
            Self::Credited => &[Credit],
            Self::Held(_) => &[Hold],
            Self::Released => &[Hold, Release],
            Self::CreditedFromHold => &[Hold, Release, Credit],
        }
    }

    fn is_less_than(self, other: Self) -> bool {
        let (mine, theirs) = (self.postings(), other.postings());
        match (self, other) {
            (Self::Nothing, _) => other != Self::Nothing,
            (_, Self::Nothing) => false,
            _ => mine.len() < theirs.len() && mine.iter().all(|posting| theirs.contains(posting)),
        }
    }
}

impl Asked {
    fn leaves(self) -> Kept {
        match self {
            Self::Credit => Kept::Credited,
            Self::Void => Kept::Voided,
            Self::Hold(hold) => Kept::Held(hold),
            Self::Release(_) => Kept::Released,
        }
    }
}

impl Standing {
    fn allowed(self) -> Vec<Kept> {
        use Hold::{RefundUnconfirmed, RefusedCharge};
        use Kept::{Credited, CreditedFromHold, Held, Nothing, Released, Voided};
        match self {
            Self::NothingAsked => vec![Nothing],
            Self::Voiding => vec![Nothing, Voided],
            Self::RollingBack | Self::Failed => vec![Voided],
            Self::Crediting => vec![Nothing, Credited],
            Self::HoldingARefusedCharge => vec![Nothing, Held(RefusedCharge)],
            Self::HoldingARefund => vec![Voided, Held(RefundUnconfirmed)],
            Self::HeldForARefund => vec![Held(RefundUnconfirmed)],
            Self::Releasing => vec![Held(RefundUnconfirmed), Released],
            Self::InReview(hold) => vec![Held(hold)],
            Self::Settling(hold, Resolution::Refunded) => vec![Held(hold), Released],
            Self::Settling(hold, Resolution::Charged) => vec![Held(hold), CreditedFromHold],
            Self::Credited => vec![Credited],
            Self::CreditedAfterReview => vec![CreditedFromHold],
            Self::RolledBack => vec![Voided, Released],
            Self::RefundedAfterReview => vec![Released],
            Self::Refused(Asked::Credit | Asked::Void | Asked::Hold(RefusedCharge)) => {
                vec![Nothing]
            }
            Self::Refused(Asked::Hold(RefundUnconfirmed)) => {
                vec![Voided, Held(RefundUnconfirmed)]
            }
            Self::Refused(Asked::Release(hold)) => vec![Held(hold)],
        }
    }

    fn progress(self) -> Progress {
        match self {
            Self::NothingAsked
            | Self::Voiding
            | Self::RollingBack
            | Self::Crediting
            | Self::HoldingARefusedCharge
            | Self::HoldingARefund
            | Self::HeldForARefund
            | Self::Releasing
            | Self::Settling(..) => Progress::Open,
            Self::Refused(_) => Progress::Refused,
            Self::InReview(_)
            | Self::Credited
            | Self::CreditedAfterReview
            | Self::Failed
            | Self::RolledBack
            | Self::RefundedAfterReview => Progress::Settled,
        }
    }

    fn against(self, kept: Kept) -> Result<Progress, Finding> {
        let allowed = self.allowed();
        let held_for_another_reason =
            |allowed: &Kept| matches!((allowed, kept), (Kept::Held(_), Kept::Held(_)));
        if allowed.contains(&kept) {
            Ok(self.progress())
        } else if allowed.iter().any(held_for_another_reason) {
            Err(Finding::Mismatch)
        } else if allowed.iter().any(|allowed| kept.is_less_than(*allowed)) {
            Err(Finding::Missing)
        } else if allowed.iter().any(|allowed| allowed.is_less_than(kept)) {
            Err(Finding::Unexpected)
        } else {
            Err(Finding::Mismatch)
        }
    }
}

impl TopUp {
    fn is_moved_by(&self, posting: Posting, entry: &Entry) -> bool {
        let (bank, wallet, suspense) = (
            (BANK, ""),
            (WALLET, self.member.as_str()),
            (RECHARGE_SUSPENSE, self.request_id.as_str()),
        );
        let (debited, credited) = match posting {
            Posting::Credit => (bank, wallet),
            Posting::Hold => (bank, suspense),
            Posting::Release => (suspense, bank),
        };
        entry.moves(self.amount, debited, credited)
    }

    fn posting(&self, entry: &Entry) -> Option<Posting> {
        entry
            .posting()
            .filter(|posting| self.is_moved_by(*posting, entry))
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
            .into_iter()
            .map(|kept| kept.postings().iter().copied().collect::<BTreeSet<_>>());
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
    fn posting(&self) -> Option<Posting> {
        let (id, key) = (self.request_id.as_str(), self.key.as_str());
        if key == id {
            Some(Posting::Credit)
        } else if key.strip_prefix("held:") == Some(id) || key.strip_suffix("-held") == Some(id) {
            Some(Posting::Hold)
        } else if key.strip_prefix("released:") == Some(id)
            || key.strip_suffix("-released") == Some(id)
        {
            Some(Posting::Release)
        } else {
            None
        }
    }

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
