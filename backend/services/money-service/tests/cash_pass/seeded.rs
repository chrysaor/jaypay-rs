use std::{collections::BTreeMap, fmt::Write, time::Instant};

use super::{
    batches::{batch_of, request_of_the_batch},
    both::{Day, NOON, Posted},
    pairing::turned,
    *,
};

const BEFORE_THE_CUT_OFF: &str = "14:59:59";
const AT_THE_CUT_OFF: &str = "15:00:00";
const QUIET_DAYS: usize = 2;
const FIRST_PAYMENT: i64 = 1000;

struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn one_in(&mut self, of: u64) -> bool {
        self.below(of) == 0
    }

    fn amount(&mut self) -> i64 {
        i64::try_from(100 + self.below(9000)).unwrap()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    AnEntryWithoutItsLine,
    ALineWithoutItsEntry,
    ALineOfAnotherAmount,
    ATopUpListedTwice,
    APayoutPaidTwice,
    TwoPayoutsWithEachOthersAmounts,
    ALineThatNamesAnotherRequest,
    TwoLinesApartByAsMuchAsEachOther,
    APayoutUnderAnotherNumberThanItsReceipt,
    AStatementThatDoesNotFollow,
}

impl Fault {
    const ALL: [Self; 10] = [
        Self::AnEntryWithoutItsLine,
        Self::ALineWithoutItsEntry,
        Self::ALineOfAnotherAmount,
        Self::ATopUpListedTwice,
        Self::APayoutPaidTwice,
        Self::TwoPayoutsWithEachOthersAmounts,
        Self::ALineThatNamesAnotherRequest,
        Self::TwoLinesApartByAsMuchAsEachOther,
        Self::APayoutUnderAnotherNumberThanItsReceipt,
        Self::AStatementThatDoesNotFollow,
    ];

    fn leaves_the_sums_as_they_were(self) -> bool {
        matches!(
            self,
            Self::TwoPayoutsWithEachOthersAmounts
                | Self::ALineThatNamesAnotherRequest
                | Self::TwoLinesApartByAsMuchAsEachOther
                | Self::APayoutUnderAnotherNumberThanItsReceipt
                | Self::AStatementThatDoesNotFollow
        )
    }
}

pub(super) struct Played {
    seed: u64,
    days: Vec<Day>,
    late: Vec<bool>,
    fault: Option<(Fault, usize)>,
    listed_later: Vec<bool>,
}

struct Making {
    random: Seeded,
    days: Vec<Day>,
    numbers: i64,
    payments: i64,
    listed_later: Vec<bool>,
}

impl Making {
    fn number(&mut self) -> i64 {
        self.numbers += 1;
        self.numbers
    }

    fn payment(&mut self) -> i64 {
        self.payments += 1;
        self.payments
    }

    fn lists(&mut self, day: usize, number: i64, request: String, amount: i64) {
        self.days[day].lines.push((number, request, amount));
    }

    fn posts(&mut self, day: usize, clock: &'static str, posted: Posted, listed_on: usize) {
        self.days[day].posted.push((clock, posted));
        self.listed_later[day] |= listed_on != day;
    }

    fn topped_up(&mut self, day: usize, clock: &'static str, listed_on: usize) {
        let (id, amount) = (format!("t{}", self.number()), self.random.amount());
        let number = self.number();
        self.lists(listed_on, number, format!("recharge-{id}"), amount);
        self.posts(day, clock, Posted::ToppedUp(id, amount), listed_on);
    }

    fn paid_out(&mut self, day: usize, listed_on: usize) -> (i64, i64, i64) {
        let sent = self.random.amount();
        self.paid_out_of(day, listed_on, sent)
    }

    fn paid_out_of(&mut self, day: usize, listed_on: usize, sent: i64) -> (i64, i64, i64) {
        let (payment, receipt) = (self.payment(), self.number());
        self.lists(
            listed_on,
            receipt,
            request_of_the_batch(&batch_of(payment)),
            -sent,
        );
        let paid_out = Posted::PaidOut {
            payment,
            sent,
            receipt,
        };
        self.posts(day, NOON, paid_out, listed_on);
        (payment, sent, receipt)
    }

    fn flows_of(&mut self, day: usize, next: usize) {
        for _ in 0..self.random.below(3) {
            match self.random.below(6) {
                0 => self.topped_up(day, NOON, next),
                1 => self.topped_up(day, BEFORE_THE_CUT_OFF, day),
                2 if next != day => self.topped_up(day, AT_THE_CUT_OFF, next),
                _ => self.topped_up(day, NOON, day),
            }
        }
        if self.random.one_in(2) {
            let (remittance, amount) = (format!("r{}", self.number()), self.random.amount());
            self.days[day]
                .posted
                .push((NOON, Posted::Transferred(remittance, amount)));
        }
        if self.random.one_in(2) {
            let listed_on = if self.random.one_in(4) { next } else { day };
            self.paid_out(day, listed_on);
        }
    }

    fn fault(&mut self, fault: Fault, day: usize) {
        match fault {
            Fault::AnEntryWithoutItsLine => {
                let id = format!("t{}", self.number());
                self.days[day]
                    .posted
                    .push((NOON, Posted::ToppedUp(id, 700)));
            }
            Fault::ALineWithoutItsEntry => {
                let number = self.number();
                self.lists(day, number, format!("recharge-t{number}"), 700);
            }
            Fault::ALineOfAnotherAmount => {
                self.topped_up(day, NOON, day);
                self.days[day].lines.last_mut().unwrap().2 += 10;
            }
            Fault::ATopUpListedTwice => {
                self.topped_up(day, NOON, day);
                let (_, request, amount) = self.days[day].lines.last().unwrap().clone();
                let number = self.number();
                self.lists(day, number, request, amount);
            }
            Fault::APayoutPaidTwice => {
                let (payment, sent, _) = self.paid_out(day, day);
                let number = self.number();
                self.lists(day, number, request_of_the_batch(&batch_of(payment)), -sent);
            }
            Fault::TwoPayoutsWithEachOthersAmounts => {
                let (_, one, _) = self.paid_out(day, day);
                self.paid_out_of(day, day, one + 1000);
                let lines = &mut self.days[day].lines;
                let last = lines.len() - 1;
                lines[last - 1].2 = -one - 1000;
                lines[last].2 = -one;
            }
            Fault::ALineThatNamesAnotherRequest => {
                self.topped_up(day, NOON, day);
                let number = self.number();
                self.days[day].lines.last_mut().unwrap().1 = format!("recharge-t{number}");
            }
            Fault::TwoLinesApartByAsMuchAsEachOther => {
                self.topped_up(day, NOON, day);
                self.topped_up(day, NOON, day);
                let lines = &mut self.days[day].lines;
                let last = lines.len() - 1;
                lines[last - 1].2 += 10;
                lines[last].2 -= 10;
            }
            Fault::APayoutUnderAnotherNumberThanItsReceipt => {
                self.paid_out(day, day);
                let number = self.number();
                self.days[day].lines.last_mut().unwrap().0 = number;
            }
            Fault::AStatementThatDoesNotFollow => self.days[day].opens_apart_by = 5,
        }
    }
}

fn moved_as(request: &str) -> usize {
    if request.starts_with("payout-batch-") {
        1
    } else {
        2
    }
}

pub(super) fn made(seed: u64, days: usize, fault: Option<Fault>) -> Played {
    let named = days_after_the_start(i64::try_from(days + QUIET_DAYS).unwrap());
    let mut making = Making {
        random: Seeded(seed),
        days: named
            .iter()
            .map(|day| Day {
                day: day.clone(),
                ..Day::default()
            })
            .collect(),
        numbers: 0,
        payments: FIRST_PAYMENT,
        listed_later: vec![false; days + QUIET_DAYS],
    };
    let fault = fault.map(|fault| (fault, days / 2));
    let mut late = vec![false; days + QUIET_DAYS];
    for (day, late) in late.iter_mut().enumerate().take(days) {
        let of_the_fault = fault.is_some_and(|(_, faulty)| faulty == day);
        making.flows_of(day, if of_the_fault { day } else { day + 1 });
        *late = making.random.one_in(6);
    }
    if let Some((fault, day)) = fault {
        making.fault(fault, day);
    }
    let (mut closed_at, mut moved) = (0, [0; 3]);
    for day in &mut making.days {
        for (_, request, amount) in &day.lines {
            closed_at += amount;
            moved[moved_as(request)] += amount;
        }
        day.bank_closed_at = closed_at;
        day.bank_moved = moved;
    }
    Played {
        seed,
        days: making.days,
        late,
        fault,
        listed_later: making.listed_later,
    }
}

#[derive(Debug, sqlx::FromRow)]
struct Said {
    day: String,
    outcome: String,
    agreement: String,
}

struct Ended {
    said: Vec<Said>,
    sums: BTreeMap<String, String>,
    shown: Vec<(String, Value, Value)>,
    open: Vec<String>,
}

impl Ended {
    fn counted(&self, agreement: &str) -> usize {
        self.said
            .iter()
            .filter(|said| said.agreement == agreement)
            .count()
    }

    fn of(&self, day: &str) -> Vec<&Said> {
        self.said.iter().filter(|said| said.day == day).collect()
    }
}

impl Played {
    fn told(&self, until: usize) -> String {
        let mut told = format!(
            "seed {seed} over {days} days, fault {:?}, played again by \
             CASH_DAYS_SEED={seed} CASH_DAYS_SEEDS=1 CASH_DAYS={days}\n",
            self.fault,
            seed = self.seed,
            days = self.days.len() - QUIET_DAYS,
        );
        for (day, late) in self.days.iter().zip(&self.late).take(until + 1) {
            writeln!(
                told,
                "{}{} apart {} lines {:?} posted {:?}",
                day.day,
                if *late { " listed a day late" } else { "" },
                day.opens_apart_by,
                day.lines,
                day.posted
            )
            .unwrap();
        }
        told
    }

    fn missed_only_where_a_line_came_later(&self, ended: &Ended) -> Result<(), String> {
        let missed: Vec<&Said> = ended
            .said
            .iter()
            .filter(|said| said.agreement == "MISSED")
            .filter(|said| {
                let day = self.days.iter().position(|day| day.day == said.day);
                !day.is_some_and(|day| self.listed_later[day])
            })
            .collect();
        if missed.is_empty() {
            Ok(())
        } else {
            Err(format!("{missed:?}"))
        }
    }

    pub(super) async fn played_out(&self, timing: CashTiming) -> (Books, CashPass) {
        let books = Books::started_on(&[]).await;
        let pass = books.pass(timing);
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 0 }));
        books.bank.forget_what_was_asked();
        let (mut closing, mut not_listed) = (OPENING, Vec::new());
        for (day, late) in self.days.iter().zip(&self.late) {
            books.has(day).await;
            not_listed.push(day);
            if !late {
                for listed in not_listed.drain(..) {
                    closing = books.lists(listed, closing) - listed.opens_apart_by;
                    books.summed(listed).await;
                }
            }
            turned(&pass).await;
        }
        for _ in 0..2 {
            turned(&pass).await;
        }
        (books, pass)
    }

    async fn ended(&self) -> Ended {
        let (books, _pass) = self.played_out(QUICK).await;
        let said = sqlx::query_as(
            "SELECT statement_day::text AS day, outcome, agreement FROM cash_bridge_result \
             ORDER BY statement_day, number",
        )
        .fetch_all(books.database.pool())
        .await
        .unwrap();
        let sums = sqlx::query_as("SELECT day::text, outcome FROM bank_balance_comparison")
            .fetch_all(books.database.pool())
            .await
            .unwrap()
            .into_iter()
            .collect();
        let (first, last) = (&self.days[0].day, &self.days.last().unwrap().day);
        let mut shown = Vec::new();
        for week in self.days.chunks(7) {
            let (from, to) = (&week[0].day, &week.last().unwrap().day);
            shown.extend(books.shows().await.waits(from, to).await);
        }
        assert_eq!(
            (&shown[0].0, &shown.last().unwrap().0, shown.len()),
            (first, last, self.days.len())
        );
        let open = books
            .open_items()
            .await
            .into_iter()
            .map(|item| item.named)
            .collect();
        Ended {
            said,
            sums,
            shown,
            open,
        }
    }
}

fn asked(name: &str, otherwise: u64) -> u64 {
    std::env::var(name).map_or(otherwise, |asked| {
        asked
            .parse()
            .unwrap_or_else(|_| panic!("{name} is not a number: {asked}"))
    })
}

pub(super) fn seeds(otherwise: u64) -> impl Iterator<Item = u64> {
    let first = asked("CASH_DAYS_SEED", 1);
    first..first + asked("CASH_DAYS_SEEDS", otherwise)
}

pub(super) fn days(otherwise: u64) -> usize {
    usize::try_from(asked("CASH_DAYS", otherwise)).unwrap()
}

fn not_balanced(shown: &(String, Value, Value)) -> bool {
    shown.1 != json!("BALANCED")
}

#[tokio::test]
async fn seeded_days_of_flows_that_settle_end_balanced_with_nothing_open_and_nothing_missed() {
    println!("seed days results same stricter missed not-comparable open seconds");
    for seed in seeds(2) {
        let began = Instant::now();
        let played = made(seed, days(7), None);
        let ended = played.ended().await;
        let told = played.told(played.days.len());

        println!(
            "{seed} {} {} {} {} {} {} {} {}",
            played.days.len() - QUIET_DAYS,
            ended.said.len(),
            ended.counted("SAME"),
            ended.counted("STRICTER"),
            ended.counted("MISSED"),
            ended.counted("NOT_COMPARABLE"),
            ended.open.len(),
            began.elapsed().as_secs()
        );
        assert_eq!(ended.sums.len(), played.days.len() + 1, "{told}");
        let waiting: Vec<_> = ended.shown.iter().filter(|day| not_balanced(day)).collect();
        assert!(waiting.is_empty(), "{waiting:?}\n{told}");
        assert!(ended.open.is_empty(), "{:?}\n{told}", ended.open);
        let missed = played.missed_only_where_a_line_came_later(&ended);
        assert_eq!(missed, Ok(()), "{told}");
    }
}

async fn each_fault_is_found(faults: &[Fault]) {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for &fault in faults {
        for seed in seeds(1) {
            let played = made(seed, days(5), Some(fault));
            let day = played.fault.unwrap().1;
            let ended = played.ended().await;
            let told = played.told(day);
            let named = &played.days[day].day;

            let of_the_day = ended.of(named);
            let balanced: Vec<_> = of_the_day
                .iter()
                .filter(|said| said.outcome == "BALANCED")
                .collect();
            assert!(balanced.is_empty(), "{balanced:?}\n{told}");
            let missed = played.missed_only_where_a_line_came_later(&ended);
            assert_eq!(missed, Ok(()), "{told}");
            let sums = ended.sums[named].as_str();
            if fault == Fault::AStatementThatDoesNotFollow {
                assert!(of_the_day.is_empty(), "{of_the_day:?}\n{told}");
                for shown in &ended.shown[day..] {
                    assert_eq!(shown.1, Value::Null, "{shown:?}\n{told}");
                }
            } else {
                assert!(!of_the_day.is_empty(), "{told}");
                assert_eq!(ended.shown[day].1, json!("DIFFERENCE"), "{told}");
            }
            assert_eq!(
                sums == "DIFFERENCE_FOUND",
                !fault.leaves_the_sums_as_they_were(),
                "{sums}\n{told}"
            );
            found.entry(format!("{fault:?}")).or_default().push(format!(
                "seed {seed}: the lines {}, the sums {sums}",
                ended.shown[day].1
            ));
        }
    }
    println!("{found:#?}");
}

#[tokio::test]
async fn each_fault_in_the_lines_or_the_entries_of_seeded_days_leaves_its_day_not_balanced() {
    each_fault_is_found(&Fault::ALL[..5]).await;
}

#[tokio::test]
async fn each_fault_the_sums_cannot_see_in_seeded_days_leaves_its_day_not_balanced() {
    each_fault_is_found(&Fault::ALL[5..]).await;
}

#[test]
fn a_seed_makes_the_same_days_each_time_and_another_seed_other_days() {
    let told = |seed| made(seed, 9, None).told(11);
    assert_eq!(told(3), told(3));
    assert_ne!(told(3), told(4));
}
