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
    CorrectAlone { back: i64, by: i64 },
    IssueTheRest,
    Disagree { back: i64 },
    Agree,
    LeaveOut { back: i64 },
    ListAgain,
    StartAgain,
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
        1 => (0i64..=3, 1i64..1000).prop_map(|(back, by)| Event::CorrectAlone { back, by }),
        2 => Just(Event::IssueTheRest),
        2 => (0i64..=5).prop_map(|back| Event::Disagree { back }),
        3 => Just(Event::Agree),
        2 => (0i64..=5).prop_map(|back| Event::LeaveOut { back }),
        3 => Just(Event::ListAgain),
        3 => Just(Event::StartAgain),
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

    fn correct_alone(&mut self, day: Date, by: i64) {
        let corrected = self.number(day).unwrap();
        self.documents[corrected].amount += by;
        self.issue_again(corrected);
    }

    fn issue_again(&mut self, number: usize) {
        self.documents[number].revision += 1;
        self.documents[number].listed_at = self.now;
        self.sealed(number);
    }

    fn issue_the_rest(&mut self) {
        for number in 1..self.documents.len() {
            if !self.follows(self.day(number)) {
                let before = &self.documents[number - 1];
                self.documents[number].opening = before.opening + before.amount;
                self.issue_again(number);
            }
        }
    }

    fn follows(&self, day: Date) -> bool {
        self.number(day)
            .and_then(|number| number.checked_sub(1).map(|before| (number, before)))
            .is_none_or(|(number, before)| {
                let before = &self.documents[before];
                self.documents[number].opening == before.opening + before.amount
            })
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

    fn pinned(&self, day: Date) -> Pinned {
        Pinned {
            issue: self.issue(day),
            opening: self.documents[self.number(day).unwrap()].opening,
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
    first: Issue,
    start: Issue,
    pins: BTreeMap<Date, Pinned>,
    pinned_through: Option<Date>,
    starts: usize,
    stopped: Option<Looked>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looked {
    Whole,
    Stopped(Incomplete, Date),
}

impl Money {
    fn kept(&self, day: Date) -> Option<&Issue> {
        self.pins
            .get(&day)
            .map(|pin| &pin.issue)
            .or_else(|| (day == self.first.day).then_some(&self.first))
    }

    fn guards(&self, day: Date) -> bool {
        self.pinned_through
            .is_some_and(|newest| (newest - day).whole_days() > i64::from(WATCH.days))
    }

    fn looked(&mut self, bank: &Bank) -> Result<Looked, String> {
        let looked = self.steps(bank)?;
        self.stopped = Some(looked);
        Ok(looked)
    }

    fn steps(&mut self, bank: &Bank) -> Result<Looked, String> {
        for _ in 0..MOST_STEPS_OF_A_LOOK {
            let settled = self.pins.keys().next_back().copied();
            let from = WATCH.kept_from(self.start.day, settled.unwrap_or(self.start.day));
            let pins: Vec<Pinned> = self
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
            let kept = Kept {
                from,
                pins: &pins,
                pinned_through: self.pinned_through,
            };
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
                let pinned = bank.pinned(day);
                if let Some(before) = self.pins.get(&day)
                    && before.issue.revision > pinned.issue.revision
                {
                    return Err(format!(
                        "{day} was pinned as revision {} over revision {}",
                        pinned.issue.revision, before.issue.revision
                    ));
                }
                self.pins.insert(day, pinned);
                self.pinned_through = self.pinned_through.max(Some(day));
            }
        }
        Err(format!(
            "a look did not end within {MOST_STEPS_OF_A_LOOK} steps"
        ))
    }

    fn a_person_starts_again(&mut self, bank: &Bank) -> Result<bool, String> {
        let Some(Looked::Stopped(Incomplete::FinalDayCorrected, day)) = self.stopped else {
            return Ok(false);
        };
        let (Some(kept), true) = (self.kept(day), bank.names(day)) else {
            return Ok(false);
        };
        let listed = bank.issue(day);
        if listed.revision <= kept.revision || !(day == self.start.day || self.guards(day)) {
            return Ok(false);
        }
        self.start = if day == self.first.day {
            self.first = listed.clone();
            listed
        } else {
            day.previous_day()
                .and_then(|before| self.kept(before))
                .cloned()
                .ok_or_else(|| format!("{day} is final and the day before it is not kept"))?
        };
        self.pinned_through = None;
        self.starts += 1;
        self.stopped = None;
        Ok(true)
    }
}

fn as_it_is(bank: &Bank, money: &Money, looked: Looked) -> Result<(), String> {
    let days = || (0..bank.documents.len()).map(|number| bank.day(number));
    let said = match looked {
        Looked::Whole => {
            let kept_as_listed = |day: Date| money.kept(day) == Some(&bank.issue(day));
            let opens_with_the_kept_close = |day: Date| {
                let before = day.previous_day().and_then(|before| money.kept(before));
                money
                    .pins
                    .get(&day)
                    .zip(before)
                    .is_some_and(|(pin, before)| pin.opening == before.closing)
            };
            return match days().filter(|day| *day >= money.start.day).find(|day| {
                !bank.names(*day)
                    || !kept_as_listed(*day)
                    || (*day > money.start.day
                        && !(bank.follows(*day) && opens_with_the_kept_close(*day)))
            }) {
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
            (day == money.start.day
                || (day < bank.back(i64::from(WATCH.days)) && money.guards(day)))
                && bank.names(day)
                && money
                    .kept(day)
                    .is_some_and(|kept| kept.revision < bank.issue(day).revision)
        }
        Incomplete::ChainNotVerified => {
            bank.left_out.contains(&day) || bank.left_out.contains(&before) || !bank.follows(day)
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
        first: bank.issue(bank.first),
        start: bank.issue(bank.first),
        pins: BTreeMap::new(),
        pinned_through: None,
        starts: 0,
        stopped: None,
    };
    for drawn in days {
        bank.now += Duration::days(1);
        bank.close_a_day(drawn.amount, drawn.reads_the_list_again);
        for event in &drawn.events {
            match *event {
                Event::Look => {
                    let looked = money.looked(&bank)?;
                    as_it_is(&bank, &money, looked)?;
                }
                Event::StartAgain => {
                    money.a_person_starts_again(&bank)?;
                }
                Event::Hours(hours) => bank.now += Duration::hours(hours),
                Event::Correct { back, by } => bank.correct(bank.back(back), by),
                Event::CorrectAlone { back, by } => bank.correct_alone(bank.back(back), by),
                Event::IssueTheRest => bank.issue_the_rest(),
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
    bank.issue_the_rest();
    for _ in 0..=bank.documents.len() {
        let looked = money.looked(&bank)?;
        as_it_is(&bank, &money, looked)?;
        match looked {
            Looked::Whole => return Ok(()),
            Looked::Stopped(Incomplete::FinalDayCorrected, day) => {
                if !money.a_person_starts_again(&bank)? {
                    return Err(format!(
                        "{day} is final and corrected, and a person cannot start again there"
                    ));
                }
            }
            Looked::Stopped(reason, day) => {
                return Err(format!(
                    "a quiet bank that agrees is not pinned up to its newest day: {} of {day}",
                    reason.name()
                ));
            }
        }
    }
    Err(format!(
        "the pass is not whole after {} new starts",
        money.starts
    ))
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
