use time::Month;

use super::{
    super::{Controls, Line, Statement},
    *,
};

const SOURCE: &str = "pretend-bank";
const ACCOUNT: &str = "settlement";
const WATCH: Watch = Watch {
    days: 2,
    fresh_for: Duration::hours(26),
};

fn day(of_january: u8) -> Date {
    Date::from_calendar_date(2026, Month::January, of_january).unwrap()
}

fn now() -> OffsetDateTime {
    day(20).midnight().assume_utc()
}

fn issue(of_january: u8, revision: i32, closing: i64) -> Issue {
    Issue {
        day: day(of_january),
        revision,
        document: format!("{SOURCE}/{ACCOUNT}/{}/{revision}", day(of_january)),
        digest: [u8::try_from(revision).unwrap(); 32],
        closing,
    }
}

fn listed(issue: Issue) -> Listed {
    Listed {
        issue,
        listed_at: now() - Duration::hours(1),
    }
}

fn first_issues(days: std::ops::RangeInclusive<u8>) -> Vec<Issue> {
    days.map(|day| issue(day, 1, 100)).collect()
}

fn list(issues: &[Issue]) -> Vec<Listed> {
    issues.iter().cloned().map(listed).collect()
}

fn listing(listed: &[Listed]) -> Said<'_> {
    Said {
        listed,
        disputed: &[],
        owed_through: None,
    }
}

fn days_of(plan: &Plan) -> Vec<Date> {
    match plan {
        Plan::Verify { days, .. } => days.iter().map(|listed| listed.issue.day).collect(),
        other => panic!("{other:?}"),
    }
}

fn anchor_of(plan: &Plan) -> Issue {
    match plan {
        Plan::Verify { anchor, .. } => anchor.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_reason_has_its_own_name() {
    let names: std::collections::BTreeSet<_> =
        Incomplete::ALL.iter().map(|reason| reason.name()).collect();
    assert_eq!(names.len(), Incomplete::ALL.len());
}

#[test]
fn a_list_that_names_nothing_after_the_start_leaves_nothing_to_verify() {
    let start = issue(1, 1, 100);
    assert_eq!(
        plan(&start, &[], listing(&[]), &WATCH, now()),
        Plan::NothingNew
    );
    assert_eq!(
        plan(
            &start,
            &[],
            listing(&list(std::slice::from_ref(&start))),
            &WATCH,
            now()
        ),
        Plan::NothingNew
    );
}

#[test]
fn the_first_days_after_the_start_are_verified_from_the_start() {
    let start = issue(1, 1, 100);
    let found = plan(
        &start,
        &[],
        listing(&list(&first_issues(1..=3))),
        &WATCH,
        now(),
    );
    assert_eq!(anchor_of(&found), start);
    assert_eq!(days_of(&found), [day(2), day(3)]);
}

#[test]
fn days_that_are_pinned_as_listed_leave_nothing_to_verify() {
    let issues = first_issues(1..=6);
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&issues)),
            &WATCH,
            now()
        ),
        Plan::NothingNew
    );
}

#[test]
fn a_corrected_day_within_the_watched_days_verifies_all_of_them_from_the_pin_before() {
    let issues = first_issues(1..=6);
    let mut corrected = issues.clone();
    corrected[4] = issue(5, 2, 150);
    let found = plan(
        &issues[0],
        &issues[1..],
        listing(&list(&corrected)),
        &WATCH,
        now(),
    );
    assert_eq!(anchor_of(&found), issues[2]);
    assert_eq!(days_of(&found), [day(4), day(5), day(6)]);
}

#[test]
fn a_new_day_moves_the_watched_days_and_the_older_pins_stay() {
    let issues = first_issues(1..=7);
    let found = plan(
        &issues[0],
        &issues[1..6],
        listing(&list(&issues)),
        &WATCH,
        now(),
    );
    assert_eq!(anchor_of(&found), issues[3]);
    assert_eq!(days_of(&found), [day(5), day(6), day(7)]);
}

#[test]
fn a_correction_of_a_day_before_the_watched_days_is_not_taken() {
    let issues = first_issues(1..=6);
    let mut corrected = issues.clone();
    corrected[1] = issue(2, 2, 150);
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&corrected)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::FinalDayCorrected, day(2))
    );
}

#[test]
fn a_correction_of_the_start_is_not_taken_even_within_the_watched_days() {
    let issues = first_issues(1..=2);
    let mut corrected = issues.clone();
    corrected[0] = issue(1, 2, 150);
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&corrected)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::FinalDayCorrected, day(1))
    );
}

#[test]
fn a_watched_day_listed_longer_ago_than_the_list_stays_fresh_is_stale() {
    let issues = first_issues(1..=6);
    let mut stale = list(&issues);
    stale[3].listed_at = now() - Duration::hours(26) - Duration::seconds(1);
    assert_eq!(
        plan(&issues[0], &issues[1..], listing(&stale), &WATCH, now()),
        Plan::Incomplete(Incomplete::ListIsStale, day(4))
    );
    stale[3].listed_at = now() - Duration::hours(26);
    assert_eq!(
        plan(&issues[0], &issues[1..], listing(&stale), &WATCH, now()),
        Plan::NothingNew
    );
}

#[test]
fn a_day_before_the_watched_days_may_have_been_listed_long_ago() {
    let issues = first_issues(1..=6);
    let mut old = list(&issues);
    old[2].listed_at = now() - Duration::days(30);
    assert_eq!(
        plan(&issues[0], &issues[1..], listing(&old), &WATCH, now()),
        Plan::NothingNew
    );
}

#[test]
fn a_list_that_names_an_older_issue_than_the_pinned_one_is_not_verified() {
    let mut issues = first_issues(1..=6);
    issues[5] = issue(6, 2, 100);
    let mut older = issues.clone();
    older[5] = issue(6, 1, 100);
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&older)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(6))
    );
    let mut other = issues.clone();
    other[5].digest = [9; 32];
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&other)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(6))
    );
}

#[test]
fn a_pinned_day_the_list_names_no_longer_is_not_verified() {
    let issues = first_issues(1..=6);
    let mut without = issues.clone();
    without.remove(4);
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&without)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(5))
    );
    assert_eq!(
        plan(
            &issues[0],
            &issues[1..],
            listing(&list(&issues[..5])),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(6))
    );
}

#[test]
fn a_day_listed_twice_is_not_verified() {
    let issues = first_issues(1..=2);
    let mut twice = list(&issues);
    twice.push(listed(issue(2, 2, 100)));
    assert_eq!(
        plan(&issues[0], &[], listing(&twice), &WATCH, now()),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(2))
    );
}

#[test]
fn days_that_were_never_pinned_are_caught_up_a_few_at_a_time_from_the_last_pin() {
    let issues = first_issues(1..=12);
    let found = plan(
        &issues[0],
        &issues[1..2],
        listing(&list(&issues)),
        &WATCH,
        now(),
    );
    assert_eq!(anchor_of(&found), issues[1]);
    assert_eq!(days_of(&found), [day(3), day(4), day(5)]);
}

#[test]
fn a_newest_day_the_bank_disagrees_about_is_not_nothing_new() {
    let issues = first_issues(1..=6);
    let said = Said {
        listed: &list(&issues[..5]),
        disputed: &[day(6)],
        owed_through: None,
    };
    assert_eq!(
        plan(&issues[0], &issues[1..5], said, &WATCH, now()),
        Plan::Incomplete(Incomplete::BankDisagrees, day(6))
    );
    assert_eq!(
        plan(&issues[0], &issues[1..], said, &WATCH, now()),
        Plan::Incomplete(Incomplete::BankDisagrees, day(6))
    );
}

#[test]
fn the_days_before_a_day_the_bank_disagrees_about_are_verified_and_none_after_it() {
    let issues = first_issues(1..=6);
    let mut listed = list(&issues);
    listed.remove(4);
    let said = Said {
        listed: &listed,
        disputed: &[day(5)],
        owed_through: None,
    };
    let found = plan(&issues[0], &issues[1..3], said, &WATCH, now());
    assert_eq!(anchor_of(&found), issues[2]);
    assert_eq!(days_of(&found), [day(4)]);

    let still_listed = Said {
        listed: &list(&issues),
        ..said
    };
    let found = plan(&issues[0], &issues[1..3], still_listed, &WATCH, now());
    assert_eq!(days_of(&found), [day(4)]);
}

#[test]
fn a_pinned_day_the_bank_disagrees_about_stops_everything_from_it_on() {
    let issues = first_issues(1..=7);
    for disputed in [1, 2, 5] {
        let listed: Vec<Listed> = list(&issues)
            .into_iter()
            .filter(|listed| listed.issue.day != day(disputed))
            .collect();
        let said = Said {
            listed: &listed,
            disputed: &[day(7), day(disputed)],
            owed_through: None,
        };
        assert_eq!(
            plan(&issues[0], &issues[1..6], said, &WATCH, now()),
            Plan::Incomplete(Incomplete::BankDisagrees, day(disputed)),
            "{disputed}"
        );
    }
}

#[test]
fn a_day_before_the_start_the_bank_disagrees_about_is_not_looked_at() {
    let issues = first_issues(2..=4);
    let said = Said {
        listed: &list(&issues),
        disputed: &[day(1)],
        owed_through: None,
    };
    assert_eq!(
        plan(&issues[0], &issues[1..], said, &WATCH, now()),
        Plan::NothingNew
    );
}

#[test]
fn a_day_that_is_owed_and_that_the_bank_says_nothing_about_is_not_nothing_new() {
    let issues = first_issues(1..=6);
    let listed = list(&issues);
    let owed = |through: u8| Said {
        listed: &listed,
        disputed: &[],
        owed_through: Some(day(through)),
    };
    assert_eq!(
        plan(&issues[0], &issues[1..], owed(6), &WATCH, now()),
        Plan::NothingNew
    );
    assert_eq!(
        plan(&issues[0], &issues[1..], owed(8), &WATCH, now()),
        Plan::Incomplete(Incomplete::DayNotListed, day(7))
    );
    let found = plan(&issues[0], &issues[1..5], owed(8), &WATCH, now());
    assert_eq!(days_of(&found), [day(4), day(5), day(6)]);

    let nothing = Said {
        listed: &[],
        disputed: &[],
        owed_through: Some(day(2)),
    };
    assert_eq!(
        plan(&issues[0], &[], nothing, &WATCH, now()),
        Plan::Incomplete(Incomplete::DayNotListed, day(2))
    );
    let disputed = Said {
        listed: &listed,
        disputed: &[day(7)],
        owed_through: Some(day(7)),
    };
    assert_eq!(
        plan(&issues[0], &issues[1..], disputed, &WATCH, now()),
        Plan::Incomplete(Incomplete::BankDisagrees, day(7))
    );
}

fn statement_id(of_january: u8) -> StatementId {
    StatementId {
        account: ACCOUNT.into(),
        currency: "KRW".into(),
        day: day(of_january),
        revision: 1,
    }
}

fn issued(of_january: u8, opening: i64, amount: i64) -> Issued {
    let id = statement_id(of_january);
    Issued {
        source: SOURCE.into(),
        document: format!("{SOURCE}/{ACCOUNT}/{}/1", day(of_january)),
        controls: Controls {
            id: id.clone(),
            count: 1,
            credits: i128::from(amount),
            debits: 0,
        },
        statement: Statement {
            id: id.clone(),
            opening,
            closing: opening + amount,
            lines: vec![Line {
                source: id,
                transaction_number: i64::from(of_january),
                request_id: format!("recharge-{of_january}"),
                amount,
                booked_at: day(of_january).midnight().assume_utc(),
            }],
        },
    }
}

fn as_listed(issued: &Issued) -> Listed {
    listed(Issue {
        day: issued.statement.id.day,
        revision: issued.statement.id.revision,
        document: issued.document.clone(),
        digest: issued.digest(),
        closing: issued.statement.closing,
    })
}

#[test]
fn a_chain_is_verified_up_to_the_day_before_the_first_that_does_not_follow() {
    let start = issue(1, 1, 100);
    let whole = [issued(2, 100, 10), issued(3, 110, 10), issued(4, 120, 10)];
    let days: Vec<Listed> = whole.iter().map(as_listed).collect();
    assert_eq!(verified_through(SOURCE, ACCOUNT, &start, &days, &whole), 3);

    let broken = [issued(2, 100, 10), issued(3, 111, 10), issued(4, 121, 10)];
    let days: Vec<Listed> = broken.iter().map(as_listed).collect();
    assert_eq!(verified_through(SOURCE, ACCOUNT, &start, &days, &broken), 1);

    let days: Vec<Listed> = whole.iter().map(as_listed).collect();
    assert_eq!(
        verified_through(SOURCE, ACCOUNT, &start, &days, &whole[..2]),
        2
    );
    assert_eq!(
        verified_through(SOURCE, ACCOUNT, &issue(1, 1, 99), &days, &whole),
        0
    );
    assert_eq!(
        verified_through("another-bank", ACCOUNT, &start, &days, &whole),
        0
    );
}

#[test]
fn a_missing_day_is_not_an_empty_day_even_when_the_balances_join() {
    let start = issue(1, 1, 100);
    let received = [issued(2, 100, 10), issued(4, 110, 10)];
    let days: Vec<Listed> = received.iter().map(as_listed).collect();
    assert_eq!(
        verified_through(SOURCE, ACCOUNT, &start, &days, &received),
        1
    );
}

#[test]
fn a_statement_that_closes_otherwise_than_the_list_says_is_not_verified() {
    let start = issue(1, 1, 100);
    let received = [issued(2, 100, 10)];
    let mut days: Vec<Listed> = received.iter().map(as_listed).collect();
    days[0].issue.closing = 111;
    assert_eq!(
        verified_through(SOURCE, ACCOUNT, &start, &days, &received),
        0
    );
}

#[test]
fn a_statement_another_than_the_listed_one_is_not_verified() {
    let start = issue(1, 1, 100);
    let received = [issued(2, 100, 10)];
    let mut days: Vec<Listed> = received.iter().map(as_listed).collect();
    days[0].issue.digest = [7; 32];
    assert_eq!(
        verified_through(SOURCE, ACCOUNT, &start, &days, &received),
        0
    );
}
