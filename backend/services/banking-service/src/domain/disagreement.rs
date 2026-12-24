use time::{Date, OffsetDateTime};

use super::{ListedIssue, StatementIssue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisagreementKind {
    ListWithoutOurStatement,
    ListTakesBack,
    StatementIsOlder,
    OneIssueTwoContents,
}

impl DisagreementKind {
    pub const ALL: [Self; 4] = [
        Self::ListWithoutOurStatement,
        Self::ListTakesBack,
        Self::StatementIsOlder,
        Self::OneIssueTwoContents,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ListWithoutOurStatement => "LIST_WITHOUT_OUR_STATEMENT",
            Self::ListTakesBack => "LIST_TAKES_BACK",
            Self::StatementIsOlder => "STATEMENT_IS_OLDER",
            Self::OneIssueTwoContents => "ONE_ISSUE_TWO_CONTENTS",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaidBy {
    List,
    Statement,
}

impl SaidBy {
    pub fn name(self) -> &'static str {
        match self {
            Self::List => "LIST",
            Self::Statement => "STATEMENT",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::List, Self::Statement]
            .into_iter()
            .find(|by| by.name() == name)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Said<'a> {
    List(Option<&'a StatementIssue>),
    Statement(&'a StatementIssue),
}

impl<'a> Said<'a> {
    pub fn by(self) -> SaidBy {
        match self {
            Self::List(_) => SaidBy::List,
            Self::Statement(_) => SaidBy::Statement,
        }
    }

    pub fn issue(self) -> Option<&'a StatementIssue> {
        match self {
            Self::List(issue) => issue,
            Self::Statement(issue) => Some(issue),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Held {
    pub listed: Option<StatementIssue>,
    pub kept: Option<StatementIssue>,
    pub under_the_same_document: Vec<StatementIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disagreement {
    pub kind: DisagreementKind,
    pub held: StatementIssue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuesInForce {
    pub issues: Vec<ListedIssue>,
    pub disagreements: Vec<OpenDisagreement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenDisagreement {
    pub day: Date,
    pub said_by: SaidBy,
    pub kind: DisagreementKind,
    pub first_seen_at: OffsetDateTime,
}

fn one_issue_two_contents(said: &StatementIssue, held: &StatementIssue) -> bool {
    said != held
        && (said.document == held.document
            || (said.day == held.day && said.sequence == held.sequence))
}

pub fn disagreement(said: Said<'_>, held: &Held) -> Option<Disagreement> {
    let with = |kind, held: &StatementIssue| {
        Some(Disagreement {
            kind,
            held: held.clone(),
        })
    };
    let older = |than: &&StatementIssue| {
        said.issue()
            .is_none_or(|said| said.sequence < than.sequence)
    };
    let contradicts = |than: &&StatementIssue| {
        said.issue()
            .is_some_and(|said| one_issue_two_contents(said, than))
    };
    let known = || held.kept.iter().chain(&held.listed);
    let listed_as_said = held.listed.is_some() && said.issue() == held.listed.as_ref();
    let two_contents = || {
        if listed_as_said {
            return None;
        }
        known()
            .chain(&held.under_the_same_document)
            .find(contradicts)
    };
    match said {
        Said::List(_) => {
            let taken_back = |listed: &&StatementIssue| older(listed) || contradicts(listed);
            if let Some(listed) = held.listed.iter().find(taken_back) {
                return with(DisagreementKind::ListTakesBack, listed);
            }
            if let Some(kept) = held.kept.iter().find(older) {
                return with(DisagreementKind::ListWithoutOurStatement, kept);
            }
            with(DisagreementKind::OneIssueTwoContents, two_contents()?)
        }
        Said::Statement(_) => {
            if let Some(held) = two_contents() {
                return with(DisagreementKind::OneIssueTwoContents, held);
            }
            let newest = known().max_by_key(|issue| issue.sequence).filter(older)?;
            with(DisagreementKind::StatementIsOlder, newest)
        }
    }
}

#[cfg(test)]
mod tests {
    use time::Month;

    use super::*;

    fn issue(sequence: i32) -> StatementIssue {
        StatementIssue {
            day: Date::from_calendar_date(2026, Month::December, 22).unwrap(),
            sequence,
            document: format!("document-{sequence}"),
            digest: [u8::try_from(sequence).unwrap(); 32],
            closing_balance: i64::from(sequence) * 100,
        }
    }

    fn held(listed: Option<i32>, kept: Option<i32>) -> Held {
        Held {
            listed: listed.map(issue),
            kept: kept.map(issue),
            under_the_same_document: vec![],
        }
    }

    fn of(said: Said<'_>, held: &Held) -> Option<(DisagreementKind, i32)> {
        disagreement(said, held).map(|found| (found.kind, found.held.sequence))
    }

    #[test]
    fn a_list_agrees_when_it_names_what_is_known_or_something_newer() {
        for (said, listed, kept) in [
            (None, None, None),
            (Some(1), None, None),
            (Some(2), Some(2), Some(2)),
            (Some(3), Some(2), Some(2)),
            (Some(2), Some(2), Some(1)),
            (Some(2), Some(1), Some(2)),
        ] {
            let said = said.map(issue);
            assert_eq!(
                of(Said::List(said.as_ref()), &held(listed, kept)),
                None,
                "{said:?} {listed:?} {kept:?}"
            );
        }
    }

    #[test]
    fn a_list_disagrees_first_with_what_it_said_before_and_then_with_our_statement() {
        use DisagreementKind::{ListTakesBack, ListWithoutOurStatement};
        for (said, listed, kept, found) in [
            (None, Some(2), Some(2), (ListTakesBack, 2)),
            (Some(1), Some(2), Some(3), (ListTakesBack, 2)),
            (None, None, Some(1), (ListWithoutOurStatement, 1)),
            (Some(1), None, Some(2), (ListWithoutOurStatement, 2)),
            (Some(2), Some(1), Some(3), (ListWithoutOurStatement, 3)),
        ] {
            let said = said.map(issue);
            assert_eq!(
                of(Said::List(said.as_ref()), &held(listed, kept)),
                Some(found)
            );
        }
    }

    #[test]
    fn a_statement_agrees_unless_something_newer_is_known() {
        use DisagreementKind::StatementIsOlder;
        for (said, listed, kept, found) in [
            (1, None, None, None),
            (2, Some(1), Some(1), None),
            (2, Some(2), Some(1), None),
            (1, Some(2), Some(1), Some((StatementIsOlder, 2))),
            (1, None, Some(2), Some((StatementIsOlder, 2))),
            (1, Some(3), Some(2), Some((StatementIsOlder, 3))),
            (1, Some(2), None, Some((StatementIsOlder, 2))),
        ] {
            assert_eq!(
                of(Said::Statement(&issue(said)), &held(listed, kept)),
                found,
                "{said} {listed:?} {kept:?}"
            );
        }
    }

    #[test]
    fn one_number_or_one_document_with_two_contents_is_never_taken() {
        use DisagreementKind::{ListTakesBack, OneIssueTwoContents};
        for change in [
            |issue: &mut StatementIssue| issue.digest[0] ^= 1,
            |issue: &mut StatementIssue| issue.closing_balance += 1,
            |issue: &mut StatementIssue| issue.document.push('x'),
            |issue: &mut StatementIssue| issue.sequence += 1,
        ] {
            let mut said = issue(2);
            change(&mut said);
            for (by, listed, kept, kind) in [
                (Said::List(Some(&said)), Some(2), None, ListTakesBack),
                (Said::List(Some(&said)), None, Some(2), OneIssueTwoContents),
                (Said::Statement(&said), Some(2), None, OneIssueTwoContents),
                (Said::Statement(&said), None, Some(2), OneIssueTwoContents),
            ] {
                assert_eq!(of(by, &held(listed, kept)), Some((kind, 2)), "{said:?}");
            }
        }
    }

    #[test]
    fn an_answer_that_is_what_the_bank_listed_agrees_although_another_content_was_kept() {
        let right = issue(2);
        let mut wrong = issue(2);
        wrong.digest[0] ^= 1;
        let mut held = Held {
            listed: Some(right.clone()),
            kept: Some(wrong),
            under_the_same_document: vec![],
        };
        for said in [Said::List(Some(&right)), Said::Statement(&right)] {
            assert_eq!(of(said, &held), None);
        }
        held.kept = Some(issue(3));
        assert_eq!(
            of(Said::List(Some(&right)), &held),
            Some((DisagreementKind::ListWithoutOurStatement, 3))
        );
        assert_eq!(
            of(Said::Statement(&right), &held),
            Some((DisagreementKind::StatementIsOlder, 3))
        );
    }

    #[test]
    fn a_document_of_another_day_is_not_the_document_of_this_one() {
        let mut other = issue(1);
        other.day = other.day.previous_day().unwrap();
        let held = Held {
            under_the_same_document: vec![other],
            ..Held::default()
        };
        let said = issue(1);
        for by in [Said::List(Some(&said)), Said::Statement(&said)] {
            assert_eq!(
                of(by, &held),
                Some((DisagreementKind::OneIssueTwoContents, 1))
            );
        }
    }
}
