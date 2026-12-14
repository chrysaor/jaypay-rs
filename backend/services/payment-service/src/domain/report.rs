use std::time::Duration;

use time::{Date, Month, OffsetDateTime};

pub const COPIED_EVERY: Duration = Duration::from_secs(60);
pub const BEHIND_AFTER: Duration = Duration::from_secs(180);
pub const DAYS_WHEN_NOT_ASKED: i64 = 30;
pub const LONGEST_RANGE_DAYS: i64 = 366;
pub const MOST_ROWS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CopyState {
    Current,
    Behind,
    NeverCopied,
}

impl CopyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Behind => "BEHIND",
            Self::NeverCopied => "NEVER_COPIED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub name: String,
    pub copied_at: Option<OffsetDateTime>,
    pub last_tried_at: Option<OffsetDateTime>,
    pub next_try_at: Option<OffsetDateTime>,
    pub failure: Option<String>,
    pub took_milliseconds: Option<u64>,
    pub read_at: OffsetDateTime,
    pub waiting_since: OffsetDateTime,
}

impl Copy {
    pub fn age_seconds(&self) -> i64 {
        let since = self.copied_at.unwrap_or(self.waiting_since);
        (self.read_at - since).whole_seconds().max(0)
    }

    pub fn state(&self) -> CopyState {
        match self.copied_at {
            None => CopyState::NeverCopied,
            Some(_) if self.age_seconds() > BEHIND_AFTER.as_secs() as i64 => CopyState::Behind,
            Some(_) => CopyState::Current,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsOf {
    pub copied_at: OffsetDateTime,
    pub age_seconds: i64,
    pub state: CopyState,
}

pub fn as_of(copies: &[Copy]) -> Option<AsOf> {
    let oldest = copies.iter().min_by_key(|copy| copy.copied_at)?;
    Some(AsOf {
        copied_at: oldest.copied_at?,
        age_seconds: oldest.age_seconds(),
        state: copies.iter().map(Copy::state).max()?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Days {
    pub from: Date,
    pub to: Date,
}

impl Days {
    pub fn asked(from: Option<&str>, to: Option<&str>, today: Date) -> Option<Self> {
        let to = match to {
            Some(text) => day(text)?,
            None => today,
        };
        let from = match from {
            Some(text) => day(text)?,
            None => to.checked_sub(time::Duration::days(DAYS_WHEN_NOT_ASKED - 1))?,
        };
        let days = (to - from).whole_days();
        (0..LONGEST_RANGE_DAYS)
            .contains(&days)
            .then_some(Self { from, to })
    }
}

pub fn day(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if !(all_digits(year) && all_digits(month) && all_digits(day)) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

pub fn day_text(day: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        day.year(),
        u8::from(day.month()),
        day.day()
    )
}

pub fn merchant_asked(text: Option<&str>) -> Option<String> {
    match text.map(str::trim) {
        None | Some("") => Some(String::new()),
        Some(id) if id.bytes().all(|byte| byte.is_ascii_digit()) && id.parse::<i64>().is_ok() => {
            Some(id.to_owned())
        }
        Some(_) => None,
    }
}

pub const LEDGER_DOMAINS: [&str; 9] = [
    "TOP_UP",
    "PAYMENT",
    "REFUND",
    "PAYOUT",
    "REMITTANCE",
    "WITHDRAWAL",
    "ADJUSTMENT",
    "BANK",
    "OTHER",
];

pub fn domain_asked(text: Option<&str>) -> Option<String> {
    match text.map(str::trim) {
        None | Some("") => Some(String::new()),
        Some(domain) if LEDGER_DOMAINS.contains(&domain) => Some(domain.to_owned()),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_is_one_of_the_ledger_domains_or_none() {
        assert_eq!(domain_asked(None), Some(String::new()));
        assert_eq!(domain_asked(Some(" ")), Some(String::new()));
        assert_eq!(domain_asked(Some("TOP_UP")), Some("TOP_UP".to_owned()));
        assert_eq!(
            domain_asked(Some("WITHDRAWAL")),
            Some("WITHDRAWAL".to_owned())
        );
        assert_eq!(domain_asked(Some("top_up")), None);
        assert_eq!(domain_asked(Some("PAYMENT' OR 1=1")), None);
    }

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000 + seconds).unwrap()
    }

    fn copy(name: &str, copied_at: Option<i64>, read_at: i64) -> Copy {
        Copy {
            name: name.to_owned(),
            copied_at: copied_at.map(at),
            last_tried_at: copied_at.map(at),
            next_try_at: None,
            failure: None,
            took_milliseconds: None,
            read_at: at(read_at),
            waiting_since: at(-500),
        }
    }

    #[test]
    fn a_copy_is_current_until_it_is_three_minutes_old_and_behind_after() {
        assert_eq!(copy("payment", Some(0), 180).state(), CopyState::Current);
        assert_eq!(copy("payment", Some(0), 180).age_seconds(), 180);
        assert_eq!(copy("payment", Some(0), 181).state(), CopyState::Behind);
    }

    #[test]
    fn a_copy_that_never_succeeded_counts_its_age_from_the_start_of_the_server() {
        let never = copy("payment", None, 40);
        assert_eq!(never.state(), CopyState::NeverCopied);
        assert_eq!(never.age_seconds(), 540);
    }

    #[test]
    fn a_report_is_as_old_as_its_oldest_copy_and_in_the_worst_state() {
        let copies = [
            copy("ledger_line", Some(100), 400),
            copy("ledger_entry", Some(390), 400),
        ];
        assert_eq!(
            as_of(&copies),
            Some(AsOf {
                copied_at: at(100),
                age_seconds: 300,
                state: CopyState::Behind,
            })
        );
        assert_eq!(
            as_of(&[copy("payment", None, 5), copy("payout", Some(0), 5)]),
            None
        );
        assert_eq!(as_of(&[]), None);
    }

    #[test]
    fn the_days_default_to_the_last_thirty_and_span_at_most_a_year() {
        let today = day("2026-12-07").unwrap();
        assert_eq!(
            Days::asked(None, None, today),
            Some(Days {
                from: day("2026-11-08").unwrap(),
                to: today
            })
        );
        assert_eq!(
            Days::asked(Some("2026-01-01"), Some("2026-01-01"), today),
            Some(Days {
                from: day("2026-01-01").unwrap(),
                to: day("2026-01-01").unwrap()
            })
        );
        assert!(Days::asked(Some("2025-12-07"), Some("2026-12-07"), today).is_some());
        assert_eq!(
            Days::asked(Some("2025-12-06"), Some("2026-12-07"), today),
            None
        );
        assert_eq!(
            Days::asked(Some("2026-12-08"), Some("2026-12-07"), today),
            None
        );
    }

    #[test]
    fn a_day_is_four_two_and_two_digits_of_a_real_date() {
        assert_eq!(day_text(day("2026-02-28").unwrap()), "2026-02-28");
        for wrong in [
            "2026-02-30",
            "2026-2-03",
            "26-02-03",
            "2026-02-03T00:00:00Z",
            "2026-02-03-04",
            "2026-02-03'",
            "+026-02-03",
            "",
        ] {
            assert_eq!(day(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_merchant_is_asked_for_by_its_number_or_not_at_all() {
        assert_eq!(merchant_asked(None), Some(String::new()));
        assert_eq!(merchant_asked(Some(" ")), Some(String::new()));
        assert_eq!(merchant_asked(Some("1000042")), Some("1000042".to_owned()));
        assert_eq!(merchant_asked(Some("10••••42")), None);
        assert_eq!(merchant_asked(Some("1 OR 1")), None);
        assert_eq!(
            merchant_asked(Some("9223372036854775807")),
            Some("9223372036854775807".to_owned())
        );
        assert_eq!(merchant_asked(Some("9223372036854775808")), None);
        assert_eq!(merchant_asked(Some("+1000042")), None);
    }
}
