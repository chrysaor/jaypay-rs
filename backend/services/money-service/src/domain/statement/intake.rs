use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use time::{Date, Duration, OffsetDateTime};

use super::{super::CURRENCY, Anchor, Chain, ExpectedIssue, Issued, PriorClose, StatementId};

pub const FINAL_DAYS_ASKED_AGAIN: u32 = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incomplete {
    BankingDidNotAnswer,
    ListIsStale,
    StatementNotKept,
    ChainNotVerified,
    FinalDayCorrected,
    NoAnchor,
    StoreFailed,
    BankDisagrees,
    DayNotListed,
    StatementTooLarge,
    StartNotTheLedger,
    LedgerWentBack,
    StartStillWatched,
}

impl Incomplete {
    pub const ALL: [Self; 13] = [
        Self::BankingDidNotAnswer,
        Self::ListIsStale,
        Self::StatementNotKept,
        Self::ChainNotVerified,
        Self::FinalDayCorrected,
        Self::NoAnchor,
        Self::StoreFailed,
        Self::BankDisagrees,
        Self::DayNotListed,
        Self::StatementTooLarge,
        Self::StartNotTheLedger,
        Self::LedgerWentBack,
        Self::StartStillWatched,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::BankingDidNotAnswer => "BANKING_DID_NOT_ANSWER",
            Self::ListIsStale => "LIST_IS_STALE",
            Self::StatementNotKept => "STATEMENT_NOT_KEPT",
            Self::ChainNotVerified => "CHAIN_NOT_VERIFIED",
            Self::FinalDayCorrected => "FINAL_DAY_CORRECTED",
            Self::NoAnchor => "NO_ANCHOR",
            Self::StoreFailed => "STORE_FAILED",
            Self::BankDisagrees => "BANK_DISAGREES",
            Self::DayNotListed => "DAY_NOT_LISTED",
            Self::StatementTooLarge => "STATEMENT_TOO_LARGE",
            Self::StartNotTheLedger => "START_NOT_THE_LEDGER",
            Self::LedgerWentBack => "LEDGER_WENT_BACK",
            Self::StartStillWatched => "START_STILL_WATCHED",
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
    pub pinned_through: Option<Date>,
}

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub listed: &'a [Listed],
    pub disputed: &'a [Date],
    pub owed_through: Option<Date>,
}

impl Said<'_> {
    pub fn told(&self, anchor: &Issue) -> [u8; 32] {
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
        issue(&mut hash, anchor);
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

    pub fn kept_from(&self, start: Date, settled: Date) -> Date {
        let back = i64::from(self.days) + 1 + i64::from(FINAL_DAYS_ASKED_AGAIN);
        settled
            .checked_sub(Duration::days(back))
            .unwrap_or(Date::MIN)
            .max(start)
    }
}

pub fn a_person_takes_the_correction_of(
    day: Date,
    start: Date,
    pinned_through: Option<Date>,
    watch: &Watch,
) -> bool {
    day == start
        || pinned_through.is_some_and(|newest| (newest - day).whole_days() > i64::from(watch.days))
}

pub fn start_among(
    compared: &[Date],
    said: Said<'_>,
    watch: &Watch,
    now: OffsetDateTime,
) -> Result<Listed, (Incomplete, Option<Date>)> {
    let mut listed = BTreeMap::new();
    for found in said.listed {
        let day = found.issue.day;
        if listed.insert(day, found).is_some() {
            return Err((Incomplete::ChainNotVerified, Some(day)));
        }
    }
    let both = compared.iter().filter_map(|day| listed.get(day));
    let Some(oldest) = both.clone().min_by_key(|found| found.issue.day) else {
        return Err((Incomplete::NoAnchor, None));
    };
    let Some(newest_said) = listed
        .keys()
        .chain(said.disputed)
        .chain(&said.owed_through)
        .chain(compared)
        .max()
    else {
        return Err((Incomplete::NoAnchor, None));
    };
    let watched_from = watch.from(*newest_said);
    let stale = listed
        .range(watched_from..)
        .find(|(_, found)| now - found.listed_at > watch.fresh_for);
    if let Some((day, _)) = stale {
        return Err((Incomplete::ListIsStale, Some(*day)));
    }
    both.filter(|found| found.issue.day < watched_from)
        .max_by_key(|found| found.issue.day)
        .map(|found| (*found).clone())
        .ok_or((Incomplete::StartStillWatched, Some(oldest.issue.day)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    NothingNew,
    Verify { anchor: Issue, days: Vec<Listed> },
    Incomplete(Incomplete, Date),
}

pub fn plan(
    start: &Issue,
    kept: Kept<'_>,
    said: Said<'_>,
    watch: &Watch,
    now: OffsetDateTime,
) -> Plan {
    let after = |day: Date| day.next_day().unwrap_or(day);
    let read_from = kept.from.max(start.day);
    let disputed = || {
        said.disputed
            .iter()
            .copied()
            .filter(|day| *day >= read_from)
    };
    let mut listed = BTreeMap::new();
    for found in said.listed {
        let day = found.issue.day;
        if day >= read_from && listed.insert(day, found).is_some() {
            return Plan::Incomplete(Incomplete::ChainNotVerified, day);
        }
    }
    let newest_listed = listed.keys().next_back().copied();
    let owed_through = said.owed_through.filter(|owed| *owed >= read_from);
    let not_listed_from = newest_listed.map_or(after(read_from), after);
    let stop = disputed()
        .min()
        .map(|day| (Incomplete::BankDisagrees, day))
        .or_else(|| {
            owed_through
                .filter(|owed| *owed >= not_listed_from)
                .map(|_| (Incomplete::DayNotListed, not_listed_from))
        });
    let until = stop.map_or(Date::MAX, |(_, day)| day);
    let newest_said = newest_listed
        .into_iter()
        .chain(disputed())
        .chain(owed_through)
        .max()
        .unwrap_or(read_from);
    let watched_from = watch.from(newest_said);
    let pinned: BTreeMap<Date, &Pinned> = kept
        .pins
        .iter()
        .filter(|pin| pin.issue.day >= read_from && pin.issue.day != start.day)
        .map(|pin| (pin.issue.day, pin))
        .collect();
    let kept_of = |day: Date| {
        if day == start.day {
            Some(start)
        } else {
            pinned.get(&day).map(|pin| &pin.issue)
        }
    };
    let joins = |day: Date| {
        let before = day.previous_day().and_then(kept_of);
        pinned
            .get(&day)
            .zip(before)
            .is_none_or(|(pin, before)| pin.opening == before.closing)
    };
    let settled = pinned.keys().next_back().copied().unwrap_or(start.day);
    let mut verify_from = watched_from
        .min(after(settled))
        .max(after(start.day))
        .max(after(read_from));
    let days: BTreeSet<Date> = listed
        .keys()
        .chain(pinned.keys())
        .copied()
        .chain((start.day >= read_from).then_some(start.day))
        .collect();
    let mut changed = false;
    let mut chain = Vec::new();
    for day in days.range(..until).copied() {
        let (found, pin) = (listed.get(&day), kept_of(day));
        if day < verify_from {
            match (found, pin) {
                (Some(found), Some(pin)) if *pin == found.issue && joins(day) => continue,
                (Some(found), Some(pin)) if found.issue.revision > pin.revision => {
                    if a_person_takes_the_correction_of(day, start.day, kept.pinned_through, watch)
                    {
                        return Plan::Incomplete(Incomplete::FinalDayCorrected, day);
                    }
                    verify_from = day;
                }
                _ => return Plan::Incomplete(Incomplete::ChainNotVerified, day),
            }
        }
        let Some(found) = found else {
            return Plan::Incomplete(Incomplete::ChainNotVerified, day);
        };
        if day >= watched_from && now - found.listed_at > watch.fresh_for {
            return Plan::Incomplete(Incomplete::ListIsStale, day);
        }
        match pin {
            Some(pin) if *pin == found.issue => changed |= !joins(day),
            Some(pin) if pin.revision >= found.issue.revision => {
                return Plan::Incomplete(Incomplete::ChainNotVerified, day);
            }
            _ => changed = true,
        }
        chain.push((*found).clone());
    }
    if !changed {
        return stop.map_or(Plan::NothingNew, |(why, day)| Plan::Incomplete(why, day));
    }
    let Some(anchor) = verify_from.previous_day().and_then(kept_of) else {
        return Plan::Incomplete(Incomplete::ChainNotVerified, verify_from);
    };
    chain.truncate(watch.days_at_once());
    Plan::Verify {
        anchor: anchor.clone(),
        days: chain,
    }
}

pub struct Following {
    chain: Chain,
    account: String,
}

impl Following {
    pub fn from(source: &str, account: &str, anchor: &Issue) -> Option<Self> {
        let anchor = Anchor {
            source: source.to_owned(),
            reference: anchor.document.clone(),
            close: PriorClose {
                account: account.to_owned(),
                currency: CURRENCY.to_owned(),
                day: anchor.day,
                balance: anchor.closing,
            },
        };
        Some(Self {
            chain: Chain::from(source, Some(&anchor))?,
            account: account.to_owned(),
        })
    }

    pub fn followed_by(self, listed: &Issue, issued: &Issued) -> Option<Self> {
        if listed.closing != issued.statement.closing {
            return None;
        }
        let expected = ExpectedIssue {
            id: StatementId {
                account: self.account.clone(),
                currency: CURRENCY.to_owned(),
                day: listed.day,
                revision: listed.revision,
            },
            document: listed.document.clone(),
            digest: listed.digest,
        };
        Some(Self {
            chain: self.chain.followed_by(&expected, issued)?,
            account: self.account,
        })
    }
}

#[cfg(test)]
mod sequences;
#[cfg(test)]
mod tests;
