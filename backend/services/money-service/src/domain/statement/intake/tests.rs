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

fn plan(start: &Issue, pins: &[Issue], said: Said<'_>, watch: &Watch, now: OffsetDateTime) -> Plan {
    let kept = Kept {
        from: Date::MIN,
        pins: &joined(start, pins),
        pinned_through: pins.last().map(|pin| pin.day),
    };
    super::plan(start, kept, said, watch, now)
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

fn verified_through(
    source: &str,
    account: &str,
    anchor: &Issue,
    days: &[Listed],
    received: &[Issued],
) -> usize {
    let mut following = Following::from(source, account, anchor);
    let mut verified = 0;
    for (listed, issued) in days.iter().zip(received) {
        following = following.and_then(|following| following.followed_by(&listed.issue, issued));
        if following.is_none() {
            break;
        }
        verified += 1;
    }
    verified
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
fn a_list_that_names_the_start_and_nothing_after_it_leaves_nothing_to_verify() {
    let start = issue(1, 1, 100);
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
    assert_eq!(days_of(&found), [day(6)]);

    let nothing = Said {
        listed: &[],
        disputed: &[],
        owed_through: Some(day(2)),
    };
    assert_eq!(
        plan(&issues[0], &[], nothing, &WATCH, now()),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(1))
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

fn long_ago(mut listed: Listed) -> Listed {
    listed.listed_at = now() - Duration::days(9);
    listed
}

#[test]
fn every_reason_is_found_by_its_name() {
    for reason in Incomplete::ALL {
        assert_eq!(Incomplete::named(reason.name()), Some(reason));
    }
    assert_eq!(Incomplete::named("WHOLE"), None);
}

#[test]
fn a_history_of_any_length_is_read_and_listed_from_one_day_and_goes_on() {
    let first = Date::from_calendar_date(2025, Month::March, 1).unwrap();
    let at = |after: i64| first + Duration::days(after);
    let of = |after: i64| Issue {
        day: at(after),
        revision: 1,
        document: format!("{SOURCE}/{ACCOUNT}/{}/1", at(after)),
        digest: [1; 32],
        closing: 100,
    };
    let fresh = |issue: Issue| Listed {
        issue,
        listed_at: now() - Duration::hours(1),
    };
    let start = of(0);
    for pinned in 0..=100 {
        let from = WATCH.kept_from(start.day, at(pinned));
        let pins: Vec<Issue> = (1..=pinned).map(of).filter(|pin| pin.day >= from).collect();
        let listed: Vec<Listed> = (0..=pinned + 1)
            .map(of)
            .filter(|issue| issue.day >= from)
            .map(fresh)
            .collect();
        let kept = Kept {
            from,
            pins: &joined(&start, &pins),
            pinned_through: pins.last().map(|pin| pin.day),
        };
        assert_eq!(
            super::plan(
                &start,
                kept,
                listing(&listed[..listed.len() - 1]),
                &WATCH,
                now()
            ),
            Plan::NothingNew,
            "{pinned} days pinned"
        );
        let found = super::plan(&start, kept, listing(&listed), &WATCH, now());
        assert_eq!(
            days_of(&found).last(),
            Some(&at(pinned + 1)),
            "{pinned} days pinned"
        );
        assert!(days_of(&found).len() <= WATCH.days_at_once());
        let all: Vec<Listed> = (0..=pinned + 1).map(of).map(fresh).collect();
        let every: Vec<Issue> = (1..=pinned).map(of).collect();
        let more = Kept {
            from,
            pins: &joined(&start, &every),
            pinned_through: every.last().map(|pin| pin.day),
        };
        assert_eq!(
            super::plan(&start, more, listing(&all), &WATCH, now()),
            found
        );
    }
}

#[test]
fn the_days_read_go_back_from_the_last_pinned_day_and_not_before_the_start() {
    assert_eq!(WATCH.kept_from(day(1), day(1)), day(1));
    assert_eq!(WATCH.kept_from(day(1), day(31)), day(1));
    let start = day(1) - Duration::days(60);
    assert_eq!(
        WATCH.kept_from(start, day(31)),
        day(31) - Duration::days(34)
    );
}

#[test]
fn a_newest_day_the_bank_only_disagrees_about_still_counts_for_the_watched_days() {
    let issues = first_issues(1..=10);
    let mut listed = list(&issues[..9]);
    listed[6] = long_ago(listed[6].clone());
    let said = Said {
        listed: &listed,
        disputed: &[day(10)],
        owed_through: Some(day(10)),
    };
    assert_eq!(
        plan(&issues[0], &issues[1..9], said, &WATCH, now()),
        Plan::Incomplete(Incomplete::BankDisagrees, day(10))
    );
    let owed = Said {
        disputed: &[],
        ..said
    };
    assert_eq!(
        plan(&issues[0], &issues[1..9], owed, &WATCH, now()),
        Plan::Incomplete(Incomplete::DayNotListed, day(10))
    );
    let mut older = listed.clone();
    older[7] = long_ago(older[7].clone());
    let said = Said {
        listed: &older,
        ..said
    };
    assert_eq!(
        plan(&issues[0], &issues[1..9], said, &WATCH, now()),
        Plan::Incomplete(Incomplete::ListIsStale, day(8))
    );
}

#[test]
fn a_kept_day_before_the_watched_days_that_the_list_no_longer_names_is_not_nothing_new() {
    let issues = first_issues(1..=8);
    for gone in [1, 2, 4] {
        let listed: Vec<Listed> = list(&issues)
            .into_iter()
            .filter(|listed| listed.issue.day != day(gone))
            .collect();
        assert_eq!(
            plan(&issues[0], &issues[1..], listing(&listed), &WATCH, now()),
            Plan::Incomplete(Incomplete::ChainNotVerified, day(gone)),
            "{gone}"
        );
    }
    let from = day(3);
    let kept = Kept {
        from,
        pins: &joined(&issues[0], &issues[2..]),
        pinned_through: Some(day(8)),
    };
    assert_eq!(
        super::plan(
            &issues[0],
            kept,
            listing(&list(&issues[2..])),
            &WATCH,
            now()
        ),
        Plan::NothingNew
    );
    assert_eq!(
        super::plan(
            &issues[0],
            kept,
            listing(&list(&issues[3..])),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(3))
    );
}

#[test]
fn a_correction_of_the_day_of_the_start_is_final_even_while_the_bank_still_watches_it() {
    let issues = first_issues(1..=3);
    let mut corrected = issues.clone();
    corrected[0] = issue(1, 2, 100);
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
    assert_eq!(
        plan(
            &issues[0],
            &[],
            listing(&list(&corrected[..1])),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::FinalDayCorrected, day(1))
    );
}

#[test]
fn a_correction_seen_only_after_its_day_left_the_watched_days_is_verified_again_from_the_pin_before()
 {
    let issues = first_issues(1..=5);
    let mut corrected = issues.clone();
    corrected[4] = issue(5, 2, 150);
    let seen_at_once = plan(
        &issues[0],
        &issues[1..],
        listing(&list(&corrected)),
        &WATCH,
        now(),
    );
    assert_eq!(days_of(&seen_at_once), [day(3), day(4), day(5)]);

    let mut later = corrected.clone();
    later.extend([issue(6, 1, 150), issue(7, 1, 150), issue(8, 1, 150)]);
    let seen_later = plan(
        &issues[0],
        &issues[1..],
        listing(&list(&later)),
        &WATCH,
        now(),
    );
    assert_eq!(anchor_of(&seen_later), issues[3]);
    assert_eq!(days_of(&seen_later), [day(5), day(6), day(7)]);
}

fn corrected_under(pinned_through: Option<Date>, corrected: u8, listed_through: u8) -> Plan {
    let issues = first_issues(1..=6);
    let mut said: Vec<Issue> = first_issues(1..=listed_through);
    said[usize::from(corrected) - 1] = issue(corrected, 2, 150);
    let kept = Kept {
        from: Date::MIN,
        pins: &joined(&issues[0], &issues[1..]),
        pinned_through,
    };
    super::plan(&issues[0], kept, listing(&list(&said)), &WATCH, now())
}

#[test]
fn a_corrected_day_is_final_once_a_day_past_its_watched_days_was_pinned_after_it() {
    let still_followed = corrected_under(Some(day(5)), 3, 9);
    assert_eq!(anchor_of(&still_followed), issue(2, 1, 100));
    assert_eq!(days_of(&still_followed), [day(3), day(4), day(5)]);
    assert_eq!(
        corrected_under(Some(day(6)), 3, 9),
        Plan::Incomplete(Incomplete::FinalDayCorrected, day(3))
    );
}

#[test]
fn a_new_start_of_the_bank_side_lets_the_days_after_it_be_verified_again() {
    let after_a_new_start = corrected_under(None, 3, 9);
    assert_eq!(anchor_of(&after_a_new_start), issue(2, 1, 100));
    assert_eq!(days_of(&after_a_new_start), [day(3), day(4), day(5)]);
}

#[test]
fn a_final_day_the_list_names_with_an_older_or_the_same_revision_is_not_taken_as_corrected() {
    let mut issues = first_issues(1..=8);
    issues[2] = issue(3, 2, 100);
    let mut older = issues.clone();
    older[2] = issue(3, 1, 100);
    let mut other = issues.clone();
    other[2].closing = 170;
    for said in [older, other] {
        for pinned_through in [None, Some(day(8))] {
            let kept = Kept {
                from: Date::MIN,
                pins: &joined(&issues[0], &issues[1..]),
                pinned_through,
            };
            assert_eq!(
                super::plan(&issues[0], kept, listing(&list(&said)), &WATCH, now()),
                Plan::Incomplete(Incomplete::ChainNotVerified, day(3))
            );
        }
    }
    let mut start = issues.clone();
    start[0] = issue(1, 2, 100);
    let mut older_start = start.clone();
    older_start[0] = issue(1, 1, 100);
    assert_eq!(
        plan(
            &start[0],
            &start[1..],
            listing(&list(&older_start)),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(1))
    );
}

#[test]
fn a_corrected_day_at_the_beginning_of_the_days_read_has_no_pin_before_it_to_follow() {
    let issues = first_issues(1..=8);
    let mut corrected = issues.clone();
    corrected[2] = issue(3, 2, 150);
    let kept = Kept {
        from: day(3),
        pins: &joined(&issues[1], &issues[2..]),
        pinned_through: None,
    };
    assert_eq!(
        super::plan(
            &issues[0],
            kept,
            listing(&list(&corrected[2..])),
            &WATCH,
            now()
        ),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(3))
    );
}

#[test]
fn a_day_verified_again_that_the_later_pins_do_not_follow_is_named_at_the_next_one() {
    let issues = first_issues(1..=8);
    let mut pins = joined(&issues[0], &issues[1..]);
    pins[1] = Pinned {
        issue: issue(3, 2, 150),
        opening: 100,
    };
    let mut said = issues.clone();
    said[2] = issue(3, 2, 150);
    let kept = Kept {
        from: Date::MIN,
        pins: &pins,
        pinned_through: Some(day(3)),
    };
    assert_eq!(
        super::plan(&issues[0], kept, listing(&list(&said)), &WATCH, now()),
        Plan::Incomplete(Incomplete::ChainNotVerified, day(4))
    );
}

fn compared(days: std::ops::RangeInclusive<u8>) -> Vec<Date> {
    days.map(day).collect()
}

#[test]
fn the_start_is_the_newest_compared_day_the_bank_corrects_no_longer() {
    let issues = list(&first_issues(1..=9));
    let found = |named_through: usize, compared: &[Date]| {
        start_among(compared, listing(&issues[..named_through]), &WATCH, now())
    };
    assert_eq!(found(9, &compared(1..=9)), Ok(issues[5].clone()));
    assert_eq!(found(9, &compared(1..=4)), Ok(issues[3].clone()));
    assert_eq!(found(9, &[day(2), day(7)]), Ok(issues[1].clone()));
    assert_eq!(found(4, &compared(1..=4)), Ok(issues[0].clone()));
    assert_eq!(
        found(3, &compared(1..=3)),
        Err((Incomplete::StartStillWatched, Some(day(1))))
    );
    assert_eq!(
        found(9, &compared(7..=9)),
        Err((Incomplete::StartStillWatched, Some(day(7))))
    );
}

#[test]
fn a_day_the_bank_only_owes_or_disagrees_about_or_money_compared_counts_as_the_newest_day_named() {
    let issues = list(&first_issues(1..=3));
    let said = |disputed: &'static [Date], owed_through| Said {
        listed: &issues[..1],
        disputed,
        owed_through,
    };
    let waits = Err((Incomplete::StartStillWatched, Some(day(1))));
    let at = |said, compared: &[Date]| start_among(compared, said, &WATCH, now());
    assert_eq!(at(said(&[], None), &[day(1)]), waits);
    assert_eq!(at(said(&[], Some(day(3))), &[day(1)]), waits);
    assert_eq!(
        at(said(&[], Some(day(4))), &[day(1)]),
        Ok(issues[0].clone())
    );
    let disputed: &'static [Date] = Box::leak(Box::new([day(4)]));
    assert_eq!(at(said(disputed, None), &[day(1)]), Ok(issues[0].clone()));
    assert_eq!(
        at(said(&[], None), &[day(1), day(4)]),
        Ok(issues[0].clone())
    );
}

#[test]
fn nothing_starts_without_a_compared_day_that_the_list_names() {
    let issues = list(&first_issues(1..=9));
    let at = |compared: &[Date]| start_among(compared, listing(&issues[1..]), &WATCH, now());
    assert_eq!(at(&[]), Err((Incomplete::NoAnchor, None)));
    assert_eq!(at(&[day(1)]), Err((Incomplete::NoAnchor, None)));
    assert_eq!(at(&[day(1), day(20)]), Err((Incomplete::NoAnchor, None)));
}

#[test]
fn a_bank_that_watches_no_day_starts_at_the_day_before_the_newest_one() {
    let nothing_watched = Watch {
        days: 0,
        fresh_for: Duration::hours(26),
    };
    let issues = list(&first_issues(1..=3));
    let at = |named: &[Listed], compared: &[Date]| {
        start_among(compared, listing(named), &nothing_watched, now())
    };
    assert_eq!(at(&issues, &compared(1..=3)), Ok(issues[1].clone()));
    assert_eq!(
        at(&issues[..1], &[day(1)]),
        Err((Incomplete::StartStillWatched, Some(day(1))))
    );
}

#[test]
fn the_start_may_have_been_listed_long_ago_and_a_watched_day_may_not() {
    let mut issues = list(&first_issues(1..=5));
    issues[0] = long_ago(issues[0].clone());
    issues[1] = long_ago(issues[1].clone());
    let at = |named: &[Listed]| start_among(&compared(1..=5), listing(named), &WATCH, now());
    assert_eq!(at(&issues), Ok(issues[1].clone()));
    issues[3] = long_ago(issues[3].clone());
    issues[4] = long_ago(issues[4].clone());
    assert_eq!(at(&issues), Err((Incomplete::ListIsStale, Some(day(4)))));
}

#[test]
fn a_day_listed_twice_starts_nothing() {
    let mut issues = list(&first_issues(1..=9));
    issues.push(listed(issue(2, 2, 100)));
    assert_eq!(
        start_among(&compared(1..=9), listing(&issues), &WATCH, now()),
        Err((Incomplete::ChainNotVerified, Some(day(2))))
    );
}

#[test]
fn what_the_bank_told_changes_with_the_list_the_disagreements_and_the_pin_before() {
    let issues = first_issues(1..=4);
    let listed = list(&issues[1..]);
    let said = listing(&listed);
    let told = said.told(&issues[0]);

    let mut again = listed.clone();
    again.reverse();
    again[0] = long_ago(again[0].clone());
    assert_eq!(listing(&again).told(&issues[0]), told);

    let mut corrected = listed.clone();
    corrected[2].issue = issue(4, 2, 100);
    assert_ne!(listing(&corrected).told(&issues[0]), told);
    assert_ne!(listing(&listed[..2]).told(&issues[0]), told);
    assert_ne!(said.told(&issue(1, 2, 100)), told);

    let disputed = Said {
        disputed: &[day(4), day(3)],
        ..said
    };
    assert_ne!(disputed.told(&issues[0]), told);
    let repeated = Said {
        disputed: &[day(3), day(4), day(3), day(4)],
        ..said
    };
    assert_eq!(repeated.told(&issues[0]), disputed.told(&issues[0]));
}

#[test]
fn a_day_the_bank_disagrees_about_more_than_once_is_one_day() {
    let issues = first_issues(1..=4);
    let said = Said {
        listed: &list(&issues[..2]),
        disputed: &[day(4), day(3), day(3), day(4)],
        owed_through: None,
    };
    assert_eq!(
        plan(&issues[0], &issues[1..2], said, &WATCH, now()),
        Plan::Incomplete(Incomplete::BankDisagrees, day(3))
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

#[test]
fn a_pin_that_does_not_open_with_the_close_before_it_is_never_nothing_new() {
    let issues = first_issues(1..=8);
    for broken in 2..=8 {
        let mut pins = joined(&issues[0], &issues[1..]);
        pins[usize::from(broken) - 2].opening += 50;
        let kept = Kept {
            from: Date::MIN,
            pins: &pins,
            pinned_through: Some(day(8)),
        };
        let found = super::plan(&issues[0], kept, listing(&list(&issues)), &WATCH, now());
        if day(broken) < day(6) {
            assert_eq!(
                found,
                Plan::Incomplete(Incomplete::ChainNotVerified, day(broken))
            );
        } else {
            assert_eq!(days_of(&found), [day(6), day(7), day(8)]);
        }
    }
}
