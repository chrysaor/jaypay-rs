use std::{error::Error, fmt, sync::Arc};

use jiff::{Timestamp, tz::TimeZone};
use time::{Date, OffsetDateTime, UtcOffset};

#[derive(Debug, PartialEq, Eq)]
pub struct NotATimeZone(String);

impl fmt::Display for NotATimeZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not an IANA time zone name", self.0)
    }
}

impl Error for NotATimeZone {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusinessZone {
    name: Arc<str>,
    rules: TimeZone,
}

impl BusinessZone {
    pub fn named(name: &str) -> Result<Self, NotATimeZone> {
        match TimeZone::get(name) {
            Ok(rules) => Ok(Self {
                name: name.into(),
                rules,
            }),
            Err(_) => Err(NotATimeZone(name.to_owned())),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn day_of(&self, at: OffsetDateTime) -> Option<Date> {
        let instant = Timestamp::from_nanosecond(at.unix_timestamp_nanos()).ok()?;
        let offset = UtcOffset::from_whole_seconds(self.rules.to_offset(instant).seconds()).ok()?;
        Some(at.checked_to_offset(offset)?.date())
    }
}

#[cfg(test)]
mod tests {
    use time::{Duration, Month};

    use super::*;

    fn day(year: i32, month: Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).unwrap()
    }

    fn zone(name: &str) -> BusinessZone {
        BusinessZone::named(name).unwrap()
    }

    #[test]
    fn a_day_begins_at_the_midnight_of_the_zone() {
        let midnight = day(2026, Month::December, 25)
            .with_hms(15, 0, 0)
            .unwrap()
            .assume_utc();

        for (name, before, after) in [
            ("Asia/Tokyo", 25, 26),
            ("UTC", 25, 25),
            ("America/New_York", 25, 25),
        ] {
            let zone = zone(name);
            assert_eq!(
                zone.day_of(midnight - Duration::NANOSECOND),
                Some(day(2026, Month::December, before)),
                "{name}"
            );
            assert_eq!(
                zone.day_of(midnight),
                Some(day(2026, Month::December, after)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_zone_with_daylight_saving_time_moves_the_midnight_with_it() {
        let new_york = zone("America/New_York");
        let at = |month, day_of_month, hour| {
            day(2026, month, day_of_month)
                .with_hms(hour, 0, 0)
                .unwrap()
                .assume_utc()
        };

        assert_eq!(
            new_york.day_of(at(Month::January, 10, 4)),
            Some(day(2026, Month::January, 9))
        );
        assert_eq!(
            new_york.day_of(at(Month::July, 10, 4)),
            Some(day(2026, Month::July, 10))
        );
    }

    #[test]
    fn a_name_that_is_not_a_time_zone_is_refused() {
        for refused in ["", " ", "Tokyo", "Asia/Tokio", "+09:00"] {
            assert_eq!(
                BusinessZone::named(refused).unwrap_err().to_string(),
                format!("{refused:?} is not an IANA time zone name")
            );
        }
    }
}
