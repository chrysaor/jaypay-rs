use std::collections::{BTreeMap, BTreeSet};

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

fn is_the_listed(source: &str, account: &str, listed: &Issue, issued: &Issued) -> bool {
    let tokyo = BusinessZone::named("Asia/Tokyo").unwrap();
    super::is_the_listed(source, account, listed, issued, &tokyo)
}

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

fn plan(start: &Issue, pins: &[Issue], said: Said<'_>) -> Plan {
    let from = Date::MIN;
    let pins = &joined(start, pins);
    super::plan(start, Kept { from, pins }, said, &WATCH, now())
}

fn joined(start: &Issue, issues: &[Issue]) -> Vec<Pinned> {
    let before = std::iter::once(start).chain(issues);
    issues
        .iter()
        .zip(before)
        .map(|(issue, before)| Pinned {
            issue: issue.clone(),
            opening: before.closing,
        })
        .collect()
}

fn listing(listed: &[Listed]) -> Said<'_> {
    Said {
        listed,
        disputed: &[],
        owed_through: None,
    }
}

fn read(plan: &Plan) -> Vec<Date> {
    plan.read.iter().map(|listed| listed.issue.day).collect()
}

fn held(days: &[(u8, Incomplete)]) -> BTreeMap<Date, Incomplete> {
    days.iter().map(|(of, why)| (day(*of), *why)).collect()
}

fn long_ago(mut listed: Listed) -> Listed {
    listed.listed_at = now() - Duration::days(9);
    listed
}

#[test]
fn every_reason_has_its_own_name_and_is_found_by_it() {
    let names: BTreeSet<_> = Incomplete::ALL.iter().map(|reason| reason.name()).collect();
    assert_eq!(names.len(), Incomplete::ALL.len());
    for reason in Incomplete::ALL {
        assert_eq!(Incomplete::named(reason.name()), Some(reason));
    }
}

#[test]
fn a_list_that_names_the_start_and_nothing_after_it_leaves_nothing_to_read() {
    let start = issue(1, 1, 100);
    let found = plan(&start, &[], listing(&list(std::slice::from_ref(&start))));
    assert_eq!(found, Plan::default());
    assert_eq!(found.stop(), None);
}

#[test]
fn every_listed_day_that_is_not_pinned_as_listed_is_read_and_no_other() {
    let issues = first_issues(1..=6);
    let found = plan(&issues[0], &issues[1..3], listing(&list(&issues)));
    assert_eq!(read(&found), [day(4), day(5), day(6)]);
    assert_eq!(found.stop(), None);

    let found = plan(&issues[0], &issues[1..], listing(&list(&issues)));
    assert_eq!(found, Plan::default());
}

#[test]
fn a_corrected_day_is_read_alone_however_long_ago_it_was() {
    let issues = first_issues(1..=19);
    for corrected in 1..=19u8 {
        let mut said = issues.clone();
        said[usize::from(corrected) - 1] = issue(corrected, 2, 100);
        let found = plan(&issues[0], &issues[1..], listing(&list(&said)));
        assert_eq!(read(&found), [day(corrected)], "{corrected}");
        assert!(found.held.is_empty(), "{corrected}");
        assert_eq!(found.unjoined, None, "{corrected}");
    }
}

#[test]
fn the_days_read_at_once_are_the_earliest_that_did_not_fail_in_this_look() {
    let issues = first_issues(1..=9);
    let found = plan(&issues[0], &[], listing(&list(&issues)));
    assert_eq!(read(&found).len(), 8);
    let next = |failed: &[u8]| -> Vec<Date> {
        let failed: BTreeSet<Date> = failed.iter().map(|of| day(*of)).collect();
        found
            .next(&failed, WATCH.days_at_once())
            .iter()
            .map(|listed| listed.issue.day)
            .collect()
    };
    assert_eq!(next(&[]), [day(2), day(3), day(4)]);
    assert_eq!(next(&[2, 4]), [day(3), day(5), day(6)]);
    assert!(next(&[2, 3, 4, 5, 6, 7, 8, 9]).is_empty());
}

#[test]
fn a_watched_day_listed_too_long_ago_is_held_alone() {
    let issues = first_issues(1..=6);
    let mut said = list(&issues);
    said[4] = long_ago(said[4].clone());
    let found = plan(&issues[0], &issues[1..3], listing(&said));
    assert_eq!(found.held, held(&[(5, Incomplete::ListIsStale)]));
    assert_eq!(read(&found), [day(4), day(6)]);
    assert_eq!(found.stop(), Some((Incomplete::ListIsStale, day(5))));

    let mut said = list(&issues);
    said[2] = long_ago(said[2].clone());
    let found = plan(&issues[0], &issues[1..], listing(&said));
    assert_eq!(found, Plan::default());
}

#[test]
fn a_day_the_list_does_not_name_as_a_newer_issue_than_the_pinned_one_is_held_alone() {
    let issues = first_issues(1..=6);
    let mut pins = issues[1..5].to_vec();
    pins[1] = issue(3, 3, 100);

    let mut older = issues.clone();
    older[2] = issue(3, 2, 100);
    let mut same_revision = issues.clone();
    same_revision[2] = Issue {
        digest: [9; 32],
        ..issue(3, 3, 100)
    };
    let mut twice = issues.clone();
    twice[2] = issue(3, 3, 100);
    twice.push(issue(3, 4, 100));
    for said in [older, same_revision, twice] {
        let found = plan(&issues[0], &pins, listing(&list(&said)));
        assert_eq!(found.held, held(&[(3, Incomplete::ChainNotVerified)]));
        assert_eq!(read(&found), [day(6)]);
    }
}

#[test]
fn a_day_the_list_leaves_out_is_held_alone_whether_it_was_pinned_or_is_owed() {
    let issues = first_issues(1..=6);
    let mut said = issues.clone();
    said.remove(2);
    let found = plan(&issues[0], &issues[1..4], listing(&list(&said)));
    assert_eq!(found.held, held(&[(3, Incomplete::DayNotListed)]));
    assert_eq!(read(&found), [day(5), day(6)]);

    let all = list(&issues);
    let owed = Said {
        owed_through: Some(day(8)),
        ..listing(&all)
    };
    let found = plan(&issues[0], &issues[1..], owed);
    assert_eq!(
        found.held,
        held(&[(7, Incomplete::DayNotListed), (8, Incomplete::DayNotListed)])
    );

    let found = plan(&issues[0], &issues[1..], listing(&list(&issues[..4])));
    assert_eq!(
        found.held,
        held(&[(5, Incomplete::DayNotListed), (6, Incomplete::DayNotListed)])
    );
}

#[test]
fn a_day_the_bank_disagrees_about_is_held_alone_and_the_days_after_it_are_read() {
    let issues = first_issues(1..=6);
    let disputed = [day(4), day(4), day(7)];
    let all = list(&issues);
    let said = Said {
        disputed: &disputed,
        ..listing(&all)
    };
    let found = plan(&issues[0], &issues[1..3], said);
    assert_eq!(
        found.held,
        held(&[
            (4, Incomplete::BankDisagrees),
            (7, Incomplete::BankDisagrees)
        ])
    );
    assert_eq!(read(&found), [day(5), day(6)]);
    assert_eq!(found.stop(), Some((Incomplete::BankDisagrees, day(4))));
}

#[test]
fn what_the_bank_says_of_days_before_the_days_read_is_not_looked_at() {
    let issues = first_issues(1..=9);
    let pins = joined(&issues[0], &issues[1..]);
    let disputed = [day(2)];
    let later = list(&issues[5..]);
    let said = Said {
        disputed: &disputed,
        ..listing(&later)
    };
    let kept = Kept {
        from: day(6),
        pins: &pins,
    };
    assert_eq!(
        super::plan(&issues[0], kept, said, &WATCH, now()),
        Plan::default()
    );
}

#[test]
fn a_correction_of_the_day_of_the_start_is_read_and_then_stands_for_its_close() {
    let issues = first_issues(1..=3);
    let mut said = issues.clone();
    said[0] = issue(1, 2, 150);
    let found = plan(&issues[0], &issues[1..], listing(&list(&said)));
    assert_eq!(read(&found), [day(1)]);

    let mut pins = joined(&issues[0], &issues[1..]);
    pins.insert(
        0,
        Pinned {
            issue: said[0].clone(),
            opening: 0,
        },
    );
    let kept = Kept {
        from: Date::MIN,
        pins: &pins,
    };
    let found = super::plan(&issues[0], kept, listing(&list(&said)), &WATCH, now());
    assert!(found.read.is_empty());
    assert_eq!(found.unjoined, Some(day(2)));
    assert_eq!(found.stop(), Some((Incomplete::ChainNotVerified, day(2))));
}

#[test]
fn the_first_pin_that_does_not_open_with_the_close_before_it_is_named_and_nothing_is_held() {
    let issues = first_issues(1..=8);
    for broken in 2..=8u8 {
        let mut pins = joined(&issues[0], &issues[1..]);
        pins[usize::from(broken) - 2].opening += 50;
        pins[6].opening += 1;
        let kept = Kept {
            from: Date::MIN,
            pins: &pins,
        };
        let found = super::plan(&issues[0], kept, listing(&list(&issues)), &WATCH, now());
        assert_eq!(found.unjoined, Some(day(broken)));
        assert!(found.held.is_empty());
        assert!(found.read.is_empty());
    }
}

#[test]
fn the_first_day_read_is_joined_to_the_pin_of_the_day_before_it_when_that_pin_is_given() {
    let issues = first_issues(1..=8);
    let mut pins = joined(&issues[0], &issues[1..]);
    pins[3].opening += 50;
    let from = |of| Kept {
        from: day(of),
        pins: &pins,
    };
    let said = list(&issues);
    let found = |of| super::plan(&issues[0], from(of), listing(&said), &WATCH, now());
    assert_eq!(found(4).unjoined, Some(day(5)));
    assert_eq!(found(5).unjoined, Some(day(5)));
    assert_eq!(found(6).unjoined, None);
    let without_the_day_before = Kept {
        from: day(5),
        pins: &pins[3..],
    };
    let found = super::plan(
        &issues[0],
        without_the_day_before,
        listing(&said),
        &WATCH,
        now(),
    );
    assert_eq!(found.unjoined, None);
    assert!(found.held.is_empty());
    assert!(found.read.is_empty());
}

#[test]
fn the_earliest_of_the_held_days_and_the_unjoined_one_is_what_stops() {
    let issues = first_issues(1..=8);
    let mut pins = joined(&issues[0], &issues[1..]);
    pins[3].opening += 50;
    let kept = Kept {
        from: Date::MIN,
        pins: &pins,
    };
    let stop = |disputed: &[Date]| {
        let said = list(&issues);
        let said = Said {
            disputed,
            ..listing(&said)
        };
        super::plan(&issues[0], kept, said, &WATCH, now()).stop()
    };
    assert_eq!(stop(&[]), Some((Incomplete::ChainNotVerified, day(5))));
    assert_eq!(
        stop(&[day(7)]),
        Some((Incomplete::ChainNotVerified, day(5)))
    );
    assert_eq!(
        stop(&[day(3), day(7)]),
        Some((Incomplete::BankDisagrees, day(3)))
    );
    assert_eq!(stop(&[day(5)]), Some((Incomplete::BankDisagrees, day(5))));
}

#[test]
fn the_days_read_go_back_a_month_and_the_watched_days_and_to_the_day_before_a_day_that_stopped() {
    let watch = Watch { days: 5, ..WATCH };
    let start = day(1);
    let settled = start + Duration::days(100);
    assert_eq!(
        watch.kept_from(start, settled, None),
        settled - Duration::days(37)
    );
    assert_eq!(
        watch.kept_from(start, start + Duration::days(9), None),
        start
    );
    let stopped = start + Duration::days(20);
    assert_eq!(
        watch.kept_from(start, settled, Some(stopped)),
        stopped - Duration::days(1)
    );
    assert_eq!(
        watch.kept_from(start, settled, Some(settled)),
        settled - Duration::days(37)
    );
    assert_eq!(watch.kept_from(start, settled, Some(start)), start);
}

#[test]
fn what_the_bank_told_changes_with_the_list_the_disagreements_and_the_start() {
    let issues = first_issues(1..=3);
    let said = list(&issues);
    let told = listing(&said).told(&issues[0]);
    assert_eq!(listing(&said).told(&issues[0]), told);
    let mut again = said.clone();
    again.reverse();
    again[0] = long_ago(again[0].clone());
    assert_eq!(listing(&again).told(&issues[0]), told);

    let mut corrected = issues.clone();
    corrected[2] = issue(3, 2, 100);
    assert_ne!(listing(&list(&corrected)).told(&issues[0]), told);
    assert_ne!(listing(&said[..2]).told(&issues[0]), told);
    assert_ne!(listing(&said).told(&issue(1, 2, 100)), told);
    let disputed = [day(3)];
    let disagrees = Said {
        disputed: &disputed,
        ..listing(&said)
    };
    assert_ne!(disagrees.told(&issues[0]), told);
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
fn a_statement_is_the_listed_one_by_itself_whatever_the_day_before_closed_with() {
    for opening in [100, 111, 0] {
        let received = issued(2, opening, 10);
        let listed = as_listed(&received).issue;
        assert!(is_the_listed(SOURCE, ACCOUNT, &listed, &received));
    }
}

#[test]
fn a_statement_that_is_not_the_listed_one_or_does_not_add_up_is_not_the_listed_one() {
    let received = issued(2, 100, 10);
    let listed = as_listed(&received).issue;
    assert!(!is_the_listed("another-bank", ACCOUNT, &listed, &received));
    assert!(!is_the_listed(
        SOURCE,
        "another-account",
        &listed,
        &received
    ));

    let otherwise = |change: fn(&mut Issue)| {
        let mut listed = listed.clone();
        change(&mut listed);
        listed
    };
    for listed in [
        otherwise(|listed| listed.closing = 111),
        otherwise(|listed| listed.digest = [7; 32]),
        otherwise(|listed| listed.revision = 2),
        otherwise(|listed| listed.day = day(3)),
        otherwise(|listed| listed.document.push('x')),
        otherwise(|listed| listed.document = " ".into()),
    ] {
        assert!(!is_the_listed(SOURCE, ACCOUNT, &listed, &received));
    }

    let mut short = issued(2, 100, 10);
    short.statement.closing = 111;
    assert!(!is_the_listed(
        SOURCE,
        ACCOUNT,
        &as_listed(&short).issue,
        &short
    ));
    let mut uncounted = issued(2, 100, 10);
    uncounted.controls.count = 2;
    assert!(!is_the_listed(
        SOURCE,
        ACCOUNT,
        &as_listed(&uncounted).issue,
        &uncounted
    ));
}
