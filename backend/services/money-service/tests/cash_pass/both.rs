use money_service::domain::Entry;

use super::{
    days::{Judged, KEPT_AS_THE_FIRST, balanced, judged, shown_as, waiting},
    inside::transfer,
    pairing::{posting, turned},
    payouts::{Sent, attempt_of},
    *,
};

pub(super) const NOON: &str = "03:00:00";

#[derive(Clone, Debug)]
pub(super) enum Posted {
    ToppedUp(String, i64),
    PayoutOwed(String, i64),
    PayoutConfirmed(String, i64),
    Transferred(String, i64),
    PaidOut {
        payment: i64,
        sent: i64,
        receipt: i64,
    },
    SentBack {
        payment: i64,
        sent: i64,
        return_number: i64,
    },
    Held(i64),
}

use Posted::{PayoutConfirmed, PayoutOwed, ToppedUp};

#[derive(Clone, Debug, Default)]
pub(super) struct Day {
    pub(super) day: String,
    pub(super) opens_apart_by: i64,
    pub(super) lines: Vec<(i64, String, i64)>,
    pub(super) posted: Vec<(&'static str, Posted)>,
    pub(super) bank_closed_at: i64,
    pub(super) bank_moved: [i64; 3],
}

impl Day {
    pub(super) fn on(day: &str) -> Self {
        Self {
            day: day.to_owned(),
            ..Self::default()
        }
    }

    pub(super) fn lists(mut self, lines: &[(i64, &str, i64)]) -> Self {
        self.lines = lines
            .iter()
            .map(|(number, request, amount)| (*number, (*request).to_owned(), *amount))
            .collect();
        self
    }

    pub(super) fn has(mut self, posted: &[Posted]) -> Self {
        self.posted = posted
            .iter()
            .cloned()
            .map(|posted| (NOON, posted))
            .collect();
        self
    }

    fn closes_at(mut self, closed_at: i64, moved: [i64; 3]) -> Self {
        self.bank_closed_at = closed_at;
        self.bank_moved = moved;
        self
    }

    fn opens_apart_by(mut self, apart: i64) -> Self {
        self.opens_apart_by = apart;
        self
    }
}

struct Scene {
    named: &'static str,
    days: Vec<Day>,
    looked: Looked,
    sums: &'static [&'static str],
    lines: Vec<Judged>,
    shown: Vec<(String, Value, Value)>,
}

pub(super) fn topped_up(id: &str, amount: i64) -> Posted {
    ToppedUp(id.to_owned(), amount)
}

fn owed(payment: &str, amount: i64) -> Posted {
    PayoutOwed(payment.to_owned(), amount)
}

fn one_top_up_and_its_line() -> Day {
    Day::on(D1)
        .lists(&[(1, "recharge-a", 300)])
        .has(&[topped_up("a", 300)])
        .closes_at(300, [0, 0, 300])
}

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
            days: vec![one_top_up_and_its_line()],
            looked: Looked::Whole { pinned: 1 },
            sums: &["AGREES"],
            lines: vec![balanced(D1, 1, "SAME")],
            shown: vec![shown_as(D1, "BALANCED")],
        },
        Scene {
            named: "a line of 150 while payouts of 100, 200 and 300 wait for the bank",
            days: vec![
                Day::on(D1)
                    .lists(&[(9, "settlement-90-2", -150)])
                    .has(&[owed("71", 100), owed("72", 200), owed("73", 300)])
                    .closes_at(-150, [0, -150, 0]),
            ],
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
            days: vec![
                Day::on(D1)
                    .lists(&[(2, "recharge-z", 70)])
                    .has(&[topped_up("b", 70)])
                    .closes_at(70, [0, 0, 70]),
            ],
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
            days: vec![Day::on(D1).has(&[topped_up("b", 70)])],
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
            days: vec![
                Day::on(D1)
                    .lists(&[(9, "payout-71", -3000)])
                    .has(&[owed("71", 3000), PayoutConfirmed("71".to_owned(), 3000)])
                    .closes_at(-3000, [0, -3000, 0]),
                Day::on(D2)
                    .lists(&[(1, "recharge-a", 300)])
                    .has(&[topped_up("a", 300)])
                    .closes_at(-2700, [0, -3000, 300]),
                Day::on(D3).closes_at(-2700, [0, -3000, 300]),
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
            days: vec![
                one_top_up_and_its_line(),
                Day::on(D2).opens_apart_by(5).closes_at(300, [0, 0, 300]),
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
    pub(super) async fn has(&self, day: &Day) {
        for (clock, posted) in &day.posted {
            let at = format!("{}T{clock}Z", day.day);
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
                Posted::Transferred(remittance, amount) => {
                    let [debit, credit] = transfer(remittance, *amount);
                    self.remitted_at(remittance, &debit, &credit, "KRW", &at)
                        .await;
                }
                Posted::PaidOut {
                    payment,
                    sent,
                    receipt,
                } => {
                    let sent = Sent {
                        payment: *payment,
                        attempt: &attempt_of(*payment),
                        amount: *sent,
                        at: &at,
                    };
                    self.paid_out_as(&sent, *receipt).await;
                }
                Posted::SentBack {
                    payment,
                    sent,
                    return_number,
                } => {
                    let sent_back = Entry::payout(&payment.to_string(), "5", *sent, 0)
                        .confirmed_by_the_bank()
                        .unwrap()
                        .reversed_as(&Entry::returned_payout_key(&payment.to_string()));
                    self.sql(&format!(
                        "INSERT INTO payout_return (payment_id, return_number) \
                         VALUES ({payment}, {return_number}); {}",
                        posting(&sent_back, &at, "KRW")
                    ))
                    .await;
                }
                Posted::Held(payment) => self.held(*payment, &attempt_of(*payment)).await,
            }
        }
    }

    pub(super) fn lists(&self, day: &Day, opening: i64) -> i64 {
        let lines: Vec<(i64, &str, i64)> = day
            .lines
            .iter()
            .map(|(number, request, amount)| (*number, request.as_str(), *amount))
            .collect();
        self.bank
            .issue_lines(&day.day, 1, opening + day.opens_apart_by, &lines)
    }

    pub(super) async fn summed(&self, day: &Day) -> String {
        self.compared_with(
            &day.day,
            day.bank_closed_at,
            day.bank_moved,
            KEPT_AS_THE_FIRST,
        )
        .await
    }
}

#[tokio::test]
async fn the_sums_and_the_lines_judge_the_same_days_and_each_says_what_it_found() {
    for scene in scenes() {
        let (books, pass) = Books::pinned_on(&[]).await;
        let mut closing = OPENING;
        let mut sums = Vec::new();
        for day in &scene.days {
            closing = books.lists(day, closing);
            books.has(day).await;
            sums.push(books.summed(day).await);
        }

        assert_eq!(turned(&pass).await, Some(scene.looked), "{}", scene.named);

        let last = &scene.days.last().unwrap().day;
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
