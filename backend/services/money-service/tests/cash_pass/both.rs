use money_service::domain::Entry;

use super::{
    days::{Judged, KEPT_AS_THE_FIRST, balanced, judged, shown_as, waiting},
    pairing::turned,
    *,
};

enum Posted {
    ToppedUp(&'static str, i64),
    PayoutOwed(&'static str, i64),
    PayoutConfirmed(&'static str, i64),
}

use Posted::{PayoutConfirmed, PayoutOwed, ToppedUp};

struct Day {
    day: &'static str,
    opens_apart_by: i64,
    lines: &'static [(i64, &'static str, i64)],
    posted: &'static [Posted],
    bank_closed_at: i64,
    bank_moved: [i64; 3],
}

struct Scene {
    named: &'static str,
    days: &'static [Day],
    looked: Looked,
    sums: &'static [&'static str],
    lines: Vec<Judged>,
    shown: Vec<(String, Value, Value)>,
}

const NOTHING_MOVED: Day = Day {
    day: D1,
    opens_apart_by: 0,
    lines: &[],
    posted: &[],
    bank_closed_at: 0,
    bank_moved: [0, 0, 0],
};

const ONE_TOP_UP_AND_ITS_LINE: Day = Day {
    lines: &[(1, "recharge-a", 300)],
    posted: &[ToppedUp("a", 300)],
    bank_closed_at: 300,
    bank_moved: [0, 0, 300],
    ..NOTHING_MOVED
};

fn still_open_after_the_payout(day: &str) -> Judged {
    judged(
        day,
        1,
        "DIFFERENCE",
        0,
        [-3000, -3000],
        [0, 2, 0, 1],
        "STRICTER",
    )
}

fn scenes() -> Vec<Scene> {
    vec![
        Scene {
            named: "each line has its entry",
            days: &[ONE_TOP_UP_AND_ITS_LINE],
            looked: Looked::Whole { pinned: 1 },
            sums: &["AGREES"],
            lines: vec![balanced(D1, 1, "SAME")],
            shown: vec![shown_as(D1, "BALANCED")],
        },
        Scene {
            named: "a line of 150 while payouts of 100, 200 and 300 wait for the bank",
            days: &[Day {
                lines: &[(9, "settlement-90-2", -150)],
                posted: &[
                    PayoutOwed("71", 100),
                    PayoutOwed("72", 200),
                    PayoutOwed("73", 300),
                ],
                bank_closed_at: -150,
                bank_moved: [0, -150, 0],
                ..NOTHING_MOVED
            }],
            looked: Looked::Whole { pinned: 1 },
            sums: &["EXPLAINED"],
            lines: vec![judged(
                D1,
                1,
                "DIFFERENCE",
                0,
                [0, -150],
                [0, 1, 0, 0],
                "STRICTER",
            )],
            shown: vec![shown_as(D1, "DIFFERENCE")],
        },
        Scene {
            named: "an entry and a line of the same amount that are not each other's",
            days: &[Day {
                lines: &[(2, "recharge-z", 70)],
                posted: &[ToppedUp("b", 70)],
                bank_closed_at: 70,
                bank_moved: [0, 0, 70],
                ..NOTHING_MOVED
            }],
            looked: Looked::Whole { pinned: 1 },
            sums: &["AGREES"],
            lines: vec![judged(
                D1,
                1,
                "DIFFERENCE",
                0,
                [70, 70],
                [0, 2, 0, 0],
                "STRICTER",
            )],
            shown: vec![shown_as(D1, "DIFFERENCE")],
        },
        Scene {
            named: "an entry the bank has no line of",
            days: &[Day {
                posted: &[ToppedUp("b", 70)],
                ..NOTHING_MOVED
            }],
            looked: Looked::Whole { pinned: 1 },
            sums: &["DIFFERENCE_FOUND"],
            lines: vec![judged(
                D1,
                1,
                "DIFFERENCE",
                0,
                [70, 0],
                [0, 1, 0, 0],
                "SAME",
            )],
            shown: vec![shown_as(D1, "DIFFERENCE")],
        },
        Scene {
            named: "a payout that was not reserved and the days after it",
            days: &[
                Day {
                    lines: &[(9, "payout-71", -3000)],
                    posted: &[PayoutOwed("71", 3000), PayoutConfirmed("71", 3000)],
                    bank_closed_at: -3000,
                    bank_moved: [0, -3000, 0],
                    ..NOTHING_MOVED
                },
                Day {
                    day: D2,
                    lines: &[(1, "recharge-a", 300)],
                    posted: &[ToppedUp("a", 300)],
                    bank_closed_at: -2700,
                    bank_moved: [0, -3000, 300],
                    ..NOTHING_MOVED
                },
                Day {
                    day: D3,
                    bank_closed_at: -2700,
                    bank_moved: [0, -3000, 300],
                    ..NOTHING_MOVED
                },
            ],
            looked: Looked::Whole { pinned: 3 },
            sums: &["AGREES", "AGREES", "AGREES"],
            lines: vec![
                still_open_after_the_payout(D1),
                still_open_after_the_payout(D2),
                still_open_after_the_payout(D3),
            ],
            shown: vec![
                shown_as(D1, "DIFFERENCE"),
                shown_as(D2, "DIFFERENCE"),
                shown_as(D3, "DIFFERENCE"),
            ],
        },
        Scene {
            named: "a statement that does not open with the close of the day before",
            days: &[
                ONE_TOP_UP_AND_ITS_LINE,
                Day {
                    day: D2,
                    opens_apart_by: 5,
                    bank_closed_at: 300,
                    bank_moved: [0, 0, 300],
                    ..NOTHING_MOVED
                },
            ],
            looked: incomplete(2, Incomplete::ChainNotVerified, Some(D2)),
            sums: &["AGREES", "AGREES"],
            lines: vec![balanced(D1, 1, "SAME")],
            shown: vec![
                shown_as(D1, "BALANCED"),
                waiting(D2, "CHAIN_NOT_VERIFIED", Some(D2)),
            ],
        },
    ]
}

impl Books {
    async fn has(&self, day: &Day) {
        let at = format!("{}T03:00:00Z", day.day);
        for posted in day.posted {
            match posted {
                ToppedUp(id, amount) => self.top_up(id, *amount, &at).await,
                PayoutOwed(payment, amount) => {
                    self.posted(&Entry::payout(payment, "5", *amount, 0), &at)
                        .await;
                }
                PayoutConfirmed(payment, amount) => {
                    let confirmed = Entry::payout(payment, "5", *amount, 0)
                        .confirmed_by_the_bank()
                        .unwrap();
                    self.posted(&confirmed, &at).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn the_sums_and_the_lines_judge_the_same_days_and_each_says_what_it_found() {
    for scene in scenes() {
        let (books, pass) = Books::pinned_on(&[]).await;
        let mut closing = OPENING;
        let mut sums = Vec::new();
        for day in scene.days {
            closing = books
                .bank
                .issue_lines(day.day, 1, closing + day.opens_apart_by, day.lines);
            books.has(day).await;
            sums.push(
                books
                    .compared_with(
                        day.day,
                        day.bank_closed_at,
                        day.bank_moved,
                        KEPT_AS_THE_FIRST,
                    )
                    .await,
            );
        }

        assert_eq!(turned(&pass).await, Some(scene.looked), "{}", scene.named);

        let last = scene.days.last().unwrap().day;
        assert_eq!(
            (
                sums,
                books.results().await,
                books.shows().await.waits(D1, last).await
            ),
            (
                scene.sums.iter().map(|sum| (*sum).to_owned()).collect(),
                scene.lines,
                scene.shown
            ),
            "{}",
            scene.named
        );
    }
}

#[tokio::test]
async fn an_item_open_for_more_than_two_days_counts_on_each_day_and_is_shown_and_asks_the_bank_for_nothing()
 {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(2, "recharge-z", 40)]);
    books.top_up("b", 70, "2026-01-11T03:00:00Z").await;
    for day in [D2, D3, D4] {
        closing = books.bank.issue_lines(day, 1, closing, &[]);
    }
    for day in [D1, D2, D3, D4] {
        books
            .compared_with(day, 40, [0, 0, 40], KEPT_AS_THE_FIRST)
            .await;
    }
    let before = books.kept_outside_the_pass().await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 4 }));
    for _ in 0..2 {
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 0 }));
    }

    let open_on = |day| judged(day, 1, "DIFFERENCE", 0, [70, 40], [0, 2, 0, 0], "SAME");
    assert_eq!(
        books.results().await,
        [open_on(D1), open_on(D2), open_on(D3), open_on(D4)]
    );
    assert_eq!(books.open_items().await.len(), 2);
    let shown = books.shows().await;
    for asked in ["items?open=true".to_owned(), format!("items?day={D4}")] {
        let (status, items) = shown.get(&asked).await;
        assert_eq!(status, StatusCode::OK, "{asked}");
        let mut open: Vec<(&str, &str, &str, &str)> = items["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["side"].as_str().unwrap(),
                    item["amount"].as_str().unwrap(),
                    item["state"].as_str().unwrap(),
                    item["firstDay"].as_str().unwrap(),
                )
            })
            .collect();
        open.sort_unstable();
        assert_eq!(
            open,
            [
                ("BANK", "40", "UNMATCHED", D1),
                ("LEDGER", "70", "UNMATCHED", D1)
            ],
            "{asked}"
        );
    }
    assert_eq!(books.kept_outside_the_pass().await, before);
    let asked = books.bank.state().asked.clone();
    assert!(asked.iter().any(|asked| asked == "issues"));
    assert!(
        asked.iter().all(|asked| asked == "issues"
            || asked.starts_with("head ")
            || asked.starts_with("lines ")),
        "{asked:?}"
    );
}
