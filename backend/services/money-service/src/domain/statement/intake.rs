use std::collections::BTreeMap;

use time::{Date, Duration, OffsetDateTime};

use super::{
    super::CURRENCY, Anchor, ExpectedIssue, Issued, PriorClose, StatementId, verify_chain,
};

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
}

impl Incomplete {
    pub const ALL: [Self; 9] = [
        Self::BankingDidNotAnswer,
        Self::ListIsStale,
        Self::StatementNotKept,
        Self::ChainNotVerified,
        Self::FinalDayCorrected,
        Self::NoAnchor,
        Self::StoreFailed,
        Self::BankDisagrees,
        Self::DayNotListed,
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
        }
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

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub listed: &'a [Listed],
    pub disputed: &'a [Date],
    pub owed_through: Option<Date>,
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    NothingNew,
    Verify { anchor: Issue, days: Vec<Listed> },
    Incomplete(Incomplete, Date),
}

pub fn plan(
    start: &Issue,
    pins: &[Issue],
    said: Said<'_>,
    watch: &Watch,
    now: OffsetDateTime,
) -> Plan {
    let after = |day: Date| day.next_day().unwrap_or(day);
    let disputed = said
        .disputed
        .iter()
        .copied()
        .filter(|day| *day >= start.day);
    let mut days = BTreeMap::new();
    for found in said.listed {
        let day = found.issue.day;
        if day >= start.day && days.insert(day, found).is_some() {
            return Plan::Incomplete(Incomplete::ChainNotVerified, day);
        }
    }
    let newest = days.keys().next_back().copied();
    let said_through = newest.unwrap_or(start.day);
    let stop = disputed
        .min()
        .map(|day| (Incomplete::BankDisagrees, day))
        .or_else(|| {
            said.owed_through
                .filter(|owed| *owed > said_through)
                .map(|_| (Incomplete::DayNotListed, after(said_through)))
        });
    let until = stop.map_or(Date::MAX, |(_, day)| day);
    let incomplete_or_nothing =
        || stop.map_or(Plan::NothingNew, |(why, day)| Plan::Incomplete(why, day));
    let Some(newest) = newest else {
        return incomplete_or_nothing();
    };
    let pinned: BTreeMap<Date, &Issue> = pins.iter().map(|pin| (pin.day, pin)).collect();
    let kept = |day: Date| {
        if day == start.day {
            Some(start)
        } else {
            pinned.get(&day).copied()
        }
    };
    let watched_from = watch.from(newest);
    let looked_at = |day: &Date| *day < until;
    for (day, found) in days.range(watched_from..) {
        if looked_at(day) && now - found.listed_at > watch.fresh_for {
            return Plan::Incomplete(Incomplete::ListIsStale, *day);
        }
    }
    let settled = pinned.keys().next_back().copied().unwrap_or(start.day);
    let from = watched_from.min(after(settled)).max(after(start.day));
    for (day, found) in days.range(..from) {
        if !looked_at(day) {
            break;
        }
        match kept(*day) {
            Some(pin) if *pin == found.issue => {}
            Some(_) => return Plan::Incomplete(Incomplete::FinalDayCorrected, *day),
            None => return Plan::Incomplete(Incomplete::ChainNotVerified, *day),
        }
    }
    if let Some(unlisted) = pinned
        .range(from..)
        .map(|(day, _)| day)
        .find(|day| looked_at(day) && !days.contains_key(*day))
    {
        return Plan::Incomplete(Incomplete::ChainNotVerified, *unlisted);
    }
    let mut changed = false;
    let mut chain = Vec::new();
    for (day, found) in days.range(from..) {
        if !looked_at(day) {
            break;
        }
        match kept(*day) {
            Some(pin) if *pin == found.issue => {}
            Some(pin) if pin.revision >= found.issue.revision => {
                return Plan::Incomplete(Incomplete::ChainNotVerified, *day);
            }
            _ => changed = true,
        }
        chain.push((*found).clone());
    }
    if !changed {
        return incomplete_or_nothing();
    }
    let Some(anchor) = from.previous_day().and_then(kept) else {
        return Plan::Incomplete(Incomplete::ChainNotVerified, from);
    };
    chain.truncate(watch.days_at_once());
    Plan::Verify {
        anchor: anchor.clone(),
        days: chain,
    }
}

pub fn verified_through(
    source: &str,
    account: &str,
    anchor: &Issue,
    days: &[Listed],
    received: &[Issued],
) -> usize {
    let expected: Vec<ExpectedIssue> = days
        .iter()
        .map(|listed| ExpectedIssue {
            id: StatementId {
                account: account.to_owned(),
                currency: CURRENCY.to_owned(),
                day: listed.issue.day,
                revision: listed.issue.revision,
            },
            document: listed.issue.document.clone(),
            digest: listed.issue.digest,
        })
        .collect();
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
    let verified = |through: usize| {
        let (Some(expected), Some(received)) = (expected.get(..through), received.get(..through))
        else {
            return false;
        };
        let Some(target) = expected.last() else {
            return true;
        };
        verify_chain(source, &target.id, Some(&anchor), expected, received).is_some()
            && days
                .iter()
                .zip(received)
                .all(|(listed, issued)| listed.issue.closing == issued.statement.closing)
    };
    let all = received.len().min(days.len());
    if verified(all) {
        return all;
    }
    (1..all).take_while(|through| verified(*through)).count()
}

#[cfg(test)]
mod tests;
