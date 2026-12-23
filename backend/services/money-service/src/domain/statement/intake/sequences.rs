use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    collection::vec,
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use time::{Month, UtcOffset};
use uuid::Uuid;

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
const CASES: u32 = 1000;
const MOST_STEPS_OF_A_LOOK: usize = 200;

#[derive(Clone, Debug)]
enum Event {
    Look,
    Hours(i64),
    Correct { back: i64, by: i64 },
    Disagree { back: i64 },
    Agree,
    LeaveOut { back: i64 },
    ListAgain,
}

#[derive(Clone, Debug)]
struct Drawn {
    amount: i64,
    reads_the_list_again: bool,
    events: Vec<Event>,
}

fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        12 => Just(Event::Look),
        2 => (1i64..=9).prop_map(|threes| Event::Hours(3 * threes)),
        1 => (0i64..=3, 1i64..1000).prop_map(|(back, by)| Event::Correct { back, by }),
        2 => (0i64..=5).prop_map(|back| Event::Disagree { back }),
        3 => Just(Event::Agree),
        2 => (0i64..=5).prop_map(|back| Event::LeaveOut { back }),
        3 => Just(Event::ListAgain),
    ]
}

fn drawn() -> impl Strategy<Value = Vec<Drawn>> {
    vec(
        (1i64..1000, prop::bool::weighted(0.9), vec(event(), 0..=2)).prop_map(
            |(amount, reads_the_list_again, events)| Drawn {
                amount,
                reads_the_list_again,
                events,
            },
        ),
        0..=100,
    )
}

#[derive(Clone)]
struct Document {
    revision: i32,
    opening: i64,
    amount: i64,
    digest: [u8; 32],
    listed_at: OffsetDateTime,
}

struct Bank {
    first: Date,
    documents: Vec<Document>,
    disputed: BTreeSet<Date>,
    left_out: BTreeSet<Date>,
    now: OffsetDateTime,
}

impl Bank {
    fn opened() -> Self {
        let first = Date::from_calendar_date(2026, Month::January, 10).unwrap();
        let mut bank = Self {
            first,
            documents: Vec::new(),
            disputed: BTreeSet::new(),
            left_out: BTreeSet::new(),
            now: first.midnight().assume_utc() + Duration::days(1),
        };
        bank.close_a_day(500, true);
        bank
    }

    fn day(&self, number: usize) -> Date {
        self.first + Duration::days(i64::try_from(number).unwrap())
    }

    fn number(&self, day: Date) -> Option<usize> {
        usize::try_from((day - self.first).whole_days())
            .ok()
            .filter(|number| *number < self.documents.len())
    }

    fn newest(&self) -> Date {
        self.day(self.documents.len() - 1)
    }

    fn back(&self, days: i64) -> Date {
        (self.newest() - Duration::days(days)).max(self.first)
    }

    fn sealed(&mut self, number: usize) {
        self.documents[number].digest = self.issued(self.day(number)).digest();
    }

    fn close_a_day(&mut self, amount: i64, reads_the_list_again: bool) {
        let opening = self
            .documents
            .last()
            .map_or(0, |last| last.opening + last.amount);
        self.documents.push(Document {
            revision: 1,
            opening,
            amount,
            digest: [0; 32],
            listed_at: self.now,
        });
        let newest = self.documents.len() - 1;
        self.sealed(newest);
        if reads_the_list_again {
            let watched = usize::try_from(WATCH.days).unwrap();
            for document in &mut self.documents[newest.saturating_sub(watched)..] {
                document.listed_at = self.now;
            }
        }
    }

    fn correct(&mut self, day: Date, by: i64) {
        let corrected = self.number(day).unwrap();
        self.documents[corrected].amount += by;
        for number in corrected..self.documents.len() {
            if number > corrected {
                self.documents[number].opening += by;
            }
            self.documents[number].revision += 1;
            self.documents[number].listed_at = self.now;
            self.sealed(number);
        }
    }

    fn id(&self, day: Date) -> StatementId {
        StatementId {
            account: ACCOUNT.into(),
            currency: "KRW".into(),
            day,
            revision: self.documents[self.number(day).unwrap()].revision,
        }
    }

    fn issued(&self, day: Date) -> Issued {
        let document = &self.documents[self.number(day).unwrap()];
        let id = self.id(day);
        let seoul = UtcOffset::from_hms(9, 0, 0).unwrap();
        Issued {
            source: SOURCE.into(),
            document: format!("{SOURCE}/{ACCOUNT}/{day}/{}", document.revision),
            controls: Controls {
                id: id.clone(),
                count: 1,
                credits: i128::from(document.amount),
                debits: 0,
            },
            statement: Statement {
                id: id.clone(),
                opening: document.opening,
                closing: document.opening + document.amount,
                lines: vec![Line {
                    source: id,
                    transaction_number: i64::from(day.to_julian_day()) * 1000
                        + i64::from(document.revision),
                    request_id: format!("recharge-{day}"),
                    amount: document.amount,
                    booked_at: day.midnight().assume_offset(seoul) + Duration::hours(1),
                }],
            },
        }
    }

    fn issue(&self, day: Date) -> Issue {
        let document = &self.documents[self.number(day).unwrap()];
        Issue {
            day,
            revision: document.revision,
            document: format!("{SOURCE}/{ACCOUNT}/{day}/{}", document.revision),
            digest: document.digest,
            closing: document.opening + document.amount,
        }
    }

    fn names(&self, day: Date) -> bool {
        !self.disputed.contains(&day) && !self.left_out.contains(&day)
    }

    fn list(&self, from: Date) -> Vec<Listed> {
        (0..self.documents.len())
            .map(|number| self.day(number))
            .filter(|day| *day >= from && self.names(*day))
            .map(|day| Listed {
                issue: self.issue(day),
                listed_at: self.documents[self.number(day).unwrap()].listed_at,
            })
            .collect()
    }
}

struct Money {
    start: Issue,
    pins: BTreeMap<Date, Issue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looked {
    Whole,
    Stopped(Incomplete, Date),
}

impl Money {
    fn kept(&self, day: Date) -> Option<&Issue> {
        if day == self.start.day {
            Some(&self.start)
        } else {
            self.pins.get(&day)
        }
    }

    fn looked(&mut self, bank: &Bank) -> Result<Looked, String> {
        for _ in 0..MOST_STEPS_OF_A_LOOK {
            let settled = self.pins.keys().next_back().copied();
            let from = WATCH.kept_from(self.start.day, settled.unwrap_or(self.start.day));
            let pins: Vec<Issue> = self
                .pins
                .range(from..)
                .map(|(_, pin)| pin.clone())
                .collect();
            let listed = bank.list(from);
            let disputed: Vec<Date> = bank.disputed.iter().copied().collect();
            let said = Said {
                listed: &listed,
                disputed: &disputed,
                owed_through: Some(bank.newest()),
            };
            let kept = Kept { from, pins: &pins };
            let (anchor, days) = match plan(&self.start, kept, said, &WATCH, bank.now) {
                Plan::NothingNew => return Ok(Looked::Whole),
                Plan::Incomplete(reason, day) => return Ok(Looked::Stopped(reason, day)),
                Plan::Verify { anchor, days } => (anchor, days),
            };
            let mut following = Following::from(SOURCE, ACCOUNT, &anchor);
            for listed in days {
                let day = listed.issue.day;
                following = following
                    .and_then(|following| following.followed_by(&listed.issue, &bank.issued(day)));
                if following.is_none() {
                    return Ok(Looked::Stopped(Incomplete::ChainNotVerified, day));
                }
                if bank
                    .disputed
                    .first()
                    .is_some_and(|disputed| day >= *disputed)
                {
                    return Err(format!(
                        "{day} was pinned while the bank disagrees about {:?}",
                        bank.disputed
                    ));
                }
                self.pins.insert(day, listed.issue);
            }
        }
        Err(format!(
            "a look did not end within {MOST_STEPS_OF_A_LOOK} steps"
        ))
    }

    fn takes_the_correction_as_the_owner_would(&mut self, bank: &Bank, from: Date) {
        if from == self.start.day {
            self.start = bank.issue(from);
        }
        for (day, pin) in self.pins.range_mut(from..) {
            *pin = bank.issue(*day);
        }
    }
}

fn as_it_is(bank: &Bank, money: &Money, looked: Looked) -> Result<(), String> {
    let days = || (0..bank.documents.len()).map(|number| bank.day(number));
    let said = match looked {
        Looked::Whole => {
            return match days()
                .find(|day| !bank.names(*day) || money.kept(*day) != Some(&bank.issue(*day)))
            {
                Some(day) => Err(format!("{day} is not verified and no reason says so")),
                None => Ok(()),
            };
        }
        Looked::Stopped(reason, day) => (reason, day),
    };
    let (reason, day) = said;
    let before = day.previous_day().unwrap();
    let holds = match reason {
        Incomplete::BankDisagrees => bank.disputed.first() == Some(&day),
        Incomplete::DayNotListed => {
            bank.disputed.is_empty() && bank.left_out.contains(&day) && day <= bank.newest()
        }
        Incomplete::ListIsStale => {
            bank.names(day)
                && day >= bank.back(i64::from(WATCH.days))
                && bank.number(day).is_some_and(|number| {
                    bank.now - bank.documents[number].listed_at > WATCH.fresh_for
                })
        }
        Incomplete::FinalDayCorrected => {
            (day == money.start.day || day < bank.back(i64::from(WATCH.days)))
                && bank.names(day)
                && money.kept(day).is_some_and(|kept| *kept != bank.issue(day))
        }
        Incomplete::ChainNotVerified => {
            bank.left_out.contains(&day) || bank.left_out.contains(&before)
        }
        _ => false,
    };
    if holds {
        Ok(())
    } else {
        Err(format!(
            "{} of {day} is not what happened: the bank disagrees about {:?} and leaves out {:?}",
            reason.name(),
            bank.disputed,
            bank.left_out
        ))
    }
}

fn played(days: &[Drawn]) -> Result<(), String> {
    let mut bank = Bank::opened();
    let mut money = Money {
        start: bank.issue(bank.first),
        pins: BTreeMap::new(),
    };
    for drawn in days {
        bank.now += Duration::days(1);
        bank.close_a_day(drawn.amount, drawn.reads_the_list_again);
        for event in &drawn.events {
            match *event {
                Event::Look => {
                    let looked = money.looked(&bank)?;
                    as_it_is(&bank, &money, looked)?;
                    if let Looked::Stopped(Incomplete::FinalDayCorrected, day) = looked {
                        money.takes_the_correction_as_the_owner_would(&bank, day);
                    }
                }
                Event::Hours(hours) => bank.now += Duration::hours(hours),
                Event::Correct { back, by } => bank.correct(bank.back(back), by),
                Event::Disagree { back } => {
                    bank.disputed.insert(bank.back(back));
                }
                Event::Agree => bank.disputed.clear(),
                Event::LeaveOut { back } => {
                    bank.left_out.insert(bank.back(back));
                }
                Event::ListAgain => bank.left_out.clear(),
            }
        }
    }
    bank.disputed.clear();
    bank.left_out.clear();
    bank.now += Duration::days(1);
    bank.close_a_day(1, true);
    for _ in 0..=bank.documents.len() {
        let looked = money.looked(&bank)?;
        as_it_is(&bank, &money, looked)?;
        match looked {
            Looked::Whole => return Ok(()),
            Looked::Stopped(Incomplete::FinalDayCorrected, day) => {
                money.takes_the_correction_as_the_owner_would(&bank, day);
            }
            Looked::Stopped(reason, day) => {
                return Err(format!(
                    "a quiet bank that agrees is not pinned up to its newest day: {} of {day}",
                    reason.name()
                ));
            }
        }
    }
    Err("the corrections the owner took do not end".to_owned())
}

#[test]
fn any_order_of_days_corrections_disagreements_and_pauses_ends_pinned_or_with_a_true_reason() {
    let mut config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = CASES;
    }
    if config.rng_seed == RngSeed::Random {
        config.rng_seed = RngSeed::Fixed(Uuid::new_v4().as_u64_pair().0);
    }
    let again = format!(
        "PROPTEST_RNG_SEED={} PROPTEST_CASES={} cargo test -p money-service --lib any_order_of_days",
        config.rng_seed, config.cases
    );
    let outcome =
        TestRunner::new(config).run(&drawn(), |days| played(&days).map_err(TestCaseError::fail));
    if let Err(failure) = outcome {
        panic!("{failure}\nRun it again with: {again}");
    }
}

#[test]
fn a_bank_that_only_closes_days_is_pinned_day_after_day_for_a_hundred_days() {
    let days: Vec<Drawn> = (0..100)
        .map(|_| Drawn {
            amount: 10,
            reads_the_list_again: true,
            events: vec![Event::Look],
        })
        .collect();
    played(&days).unwrap();
}
