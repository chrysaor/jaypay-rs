use jaypay_business_zone::BusinessZone;
use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use time::{Date, Duration, OffsetDateTime};

use super::{super::CURRENCY, ExpectedIssue, Issued, StatementId, verify_alone};

pub const FINAL_DAYS_ASKED_AGAIN: u32 = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incomplete {
    BankingDidNotAnswer,
    ListIsStale,
    StatementNotKept,
    ChainNotVerified,
    NoAnchor,
    StoreFailed,
    BankDisagrees,
    DayNotListed,
    StatementTooLarge,
    StartNotTheLedger,
    LedgerWentBack,
}

impl Incomplete {
    pub const ALL: [Self; 11] = [
        Self::BankingDidNotAnswer,
        Self::ListIsStale,
        Self::StatementNotKept,
        Self::ChainNotVerified,
        Self::NoAnchor,
        Self::StoreFailed,
        Self::BankDisagrees,
        Self::DayNotListed,
        Self::StatementTooLarge,
        Self::StartNotTheLedger,
        Self::LedgerWentBack,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::BankingDidNotAnswer => "BANKING_DID_NOT_ANSWER",
            Self::ListIsStale => "LIST_IS_STALE",
            Self::StatementNotKept => "STATEMENT_NOT_KEPT",
            Self::ChainNotVerified => "CHAIN_NOT_VERIFIED",
            Self::NoAnchor => "NO_ANCHOR",
            Self::StoreFailed => "STORE_FAILED",
            Self::BankDisagrees => "BANK_DISAGREES",
            Self::DayNotListed => "DAY_NOT_LISTED",
            Self::StatementTooLarge => "STATEMENT_TOO_LARGE",
            Self::StartNotTheLedger => "START_NOT_THE_LEDGER",
            Self::LedgerWentBack => "LEDGER_WENT_BACK",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub day: Date,
    pub revision: i32,
    pub document: String,
    pub digest: [u8; 32],
    pub closing: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub issue: Issue,
    pub listed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub issue: Issue,
    pub opening: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Kept<'a> {
    pub from: Date,
    pub pins: &'a [Pinned],
}

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub listed: &'a [Listed],
    pub disputed: &'a [Date],
    pub owed_through: Option<Date>,
}

impl Said<'_> {
    pub fn told(&self, start: &Issue) -> [u8; 32] {
        let mut hash = Sha256::new();
        let issue = |hash: &mut Sha256, issue: &Issue| {
            hash.update(issue.day.to_julian_day().to_be_bytes());
            hash.update(issue.revision.to_be_bytes());
            hash.update((issue.document.len() as u64).to_be_bytes());
            hash.update(issue.document.as_bytes());
            hash.update(issue.digest);
            hash.update(issue.closing.to_be_bytes());
        };
        hash.update(b"jaypay.statements-said.v1\0");
        issue(&mut hash, start);
        let mut listed: Vec<&Issue> = self.listed.iter().map(|listed| &listed.issue).collect();
        listed.sort_unstable_by_key(|issue| (issue.day, issue.revision));
        hash.update((listed.len() as u64).to_be_bytes());
        for listed in listed {
            issue(&mut hash, listed);
        }
        for day in self.disputed.iter().collect::<BTreeSet<_>>() {
            hash.update(day.to_julian_day().to_be_bytes());
        }
        hash.finalize().into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watch {
    pub days: u32,
    pub fresh_for: Duration,
}

impl Watch {
    pub fn days_at_once(&self) -> usize {
        usize::try_from(self.days)
            .unwrap_or(usize::MAX)
            .saturating_add(1)
    }

    fn from(&self, newest: Date) -> Date {
        newest
            .checked_sub(Duration::days(i64::from(self.days)))
            .unwrap_or(Date::MIN)
    }

    pub fn kept_from(&self, start: Date, settled: Date, stopped: Option<Date>) -> Date {
        let back = i64::from(self.days) + 1 + i64::from(FINAL_DAYS_ASKED_AGAIN);
        let watched = settled
            .checked_sub(Duration::days(back))
            .unwrap_or(Date::MIN);
        stopped
            .and_then(Date::previous_day)
            .map_or(watched, |before| before.min(watched))
            .max(start)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub read: Vec<Listed>,
    pub held: BTreeMap<Date, Incomplete>,
    pub unjoined: Option<Date>,
}

impl Plan {
    pub fn stop(&self) -> Option<(Incomplete, Date)> {
        let held = self.held.iter().next().map(|(day, why)| (*why, *day));
        let unjoined = self.unjoined.map(|day| (Incomplete::ChainNotVerified, day));
        match (held, unjoined) {
            (Some(held), Some(unjoined)) if unjoined.1 < held.1 => Some(unjoined),
            (held, unjoined) => held.or(unjoined),
        }
    }

    pub fn next(&self, failed: &BTreeSet<Date>, most: usize) -> Vec<Listed> {
        self.read
            .iter()
            .filter(|listed| !failed.contains(&listed.issue.day))
            .take(most)
            .cloned()
            .collect()
    }
}

pub fn plan(
    start: &Issue,
    kept: Kept<'_>,
    said: Said<'_>,
    watch: &Watch,
    now: OffsetDateTime,
) -> Plan {
    let read_from = kept.from.max(start.day);
    let disputed: BTreeSet<Date> = said
        .disputed
        .iter()
        .copied()
        .filter(|day| *day >= read_from)
        .collect();
    let mut listed = BTreeMap::new();
    let mut listed_twice = BTreeSet::new();
    for found in said.listed {
        let day = found.issue.day;
        if day >= read_from && listed.insert(day, found).is_some() {
            listed_twice.insert(day);
        }
    }
    let given: BTreeMap<Date, &Pinned> = kept.pins.iter().map(|pin| (pin.issue.day, pin)).collect();
    let pinned: BTreeMap<Date, &Pinned> = given
        .range(read_from..)
        .map(|(day, pin)| (*day, *pin))
        .collect();
    let kept_of = |day: Date| {
        let pin = given.get(&day).map(|pin| &pin.issue);
        pin.or_else(|| (day == start.day).then_some(start))
    };
    let newest_said = listed
        .keys()
        .next_back()
        .into_iter()
        .chain(disputed.iter().next_back())
        .chain(pinned.keys().next_back())
        .copied()
        .chain(said.owed_through.filter(|owed| *owed >= read_from))
        .max()
        .unwrap_or(read_from);
    let watched_from = watch.from(newest_said);
    let mut plan = Plan::default();
    let mut day = read_from;
    while day <= newest_said {
        let found = listed.get(&day);
        let held = match (found, kept_of(day)) {
            _ if disputed.contains(&day) => Some(Incomplete::BankDisagrees),
            _ if listed_twice.contains(&day) => Some(Incomplete::ChainNotVerified),
            (None, _) => Some(Incomplete::DayNotListed),
            (Some(found), _) if day >= watched_from && now - found.listed_at > watch.fresh_for => {
                Some(Incomplete::ListIsStale)
            }
            (Some(found), Some(pin)) if *pin == found.issue => None,
            (Some(found), Some(pin)) if pin.revision >= found.issue.revision => {
                Some(Incomplete::ChainNotVerified)
            }
            (Some(found), _) => {
                plan.read.push((*found).clone());
                None
            }
        };
        if let Some(why) = held {
            plan.held.insert(day, why);
        }
        let Some(next) = day.next_day() else {
            break;
        };
        day = next;
    }
    plan.unjoined = pinned
        .iter()
        .find(|(day, pin)| {
            day.previous_day()
                .and_then(kept_of)
                .is_some_and(|before| before.closing != pin.opening)
        })
        .map(|(day, _)| *day);
    plan
}

pub fn is_the_listed(
    source: &str,
    account: &str,
    listed: &Issue,
    issued: &Issued,
    zone: &BusinessZone,
) -> bool {
    let expected = ExpectedIssue {
        id: StatementId {
            account: account.to_owned(),
            currency: CURRENCY.to_owned(),
            day: listed.day,
            revision: listed.revision,
        },
        document: listed.document.clone(),
        digest: listed.digest,
    };
    listed.closing == issued.statement.closing
        && verify_alone(source, &expected, issued, zone).is_some()
}

#[cfg(test)]
mod sequences;
#[cfg(test)]
mod tests;
