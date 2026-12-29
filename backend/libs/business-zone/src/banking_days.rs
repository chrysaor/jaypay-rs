use time::{Date, Month, Weekday};

mod holidays_2026;
mod holidays_2027;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HolidaysNotListed {
    pub year: i32,
}

fn holidays_of(year: i32) -> Option<&'static [(Month, u8)]> {
    match year {
        2026 => Some(holidays_2026::DAYS),
        2027 => Some(holidays_2027::DAYS),
        _ => None,
    }
}

pub fn is_banking_day(day: Date) -> Result<bool, HolidaysNotListed> {
    let year = day.year();
    let holidays = holidays_of(year).ok_or(HolidaysNotListed { year })?;
    Ok(
        !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday)
            && !holidays.contains(&(day.month(), day.day())),
    )
}

pub fn banking_day_after(day: Date, banking_days: u8) -> Result<Date, HolidaysNotListed> {
    let mut day = day;
    for _ in 0..banking_days {
        loop {
            day = day
                .next_day()
                .ok_or(HolidaysNotListed { year: day.year() })?;
            if is_banking_day(day)? {
                break;
            }
        }
    }
    Ok(day)
}

#[cfg(test)]
mod tests {
    use time::{Month::*, OffsetDateTime};

    use super::*;
    use crate::BusinessZone;

    const YEAR_AFTER_IS_REQUIRED_FROM: Month = October;
    const SAME_DATE_EACH_YEAR: [(Month, u8); 10] = [
        (January, 1),
        (March, 1),
        (May, 1),
        (May, 5),
        (June, 6),
        (July, 17),
        (August, 15),
        (October, 3),
        (October, 9),
        (December, 25),
    ];
    const WITHOUT_A_SUBSTITUTE: [(Month, u8); 2] = [(January, 1), (June, 6)];

    fn day(year: i32, month: Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).unwrap()
    }

    fn last_year_required(today: Date) -> i32 {
        today.year() + i32::from(today.month() as u8 >= YEAR_AFTER_IS_REQUIRED_FROM as u8)
    }

    fn listed_years() -> Vec<i32> {
        (2000..2100)
            .filter(|year| holidays_of(*year).is_some())
            .collect()
    }

    #[test]
    fn the_second_banking_day_after_a_day_passes_weekends_and_holidays() {
        assert_eq!(
            banking_day_after(day(2027, January, 18), 0),
            Ok(day(2027, January, 18))
        );
        assert_eq!(
            banking_day_after(day(2027, January, 18), 2),
            Ok(day(2027, January, 20))
        );
        assert_eq!(
            banking_day_after(day(2027, January, 15), 2),
            Ok(day(2027, January, 19))
        );
        assert_eq!(
            banking_day_after(day(2027, January, 16), 2),
            Ok(day(2027, January, 19))
        );
        assert_eq!(
            banking_day_after(day(2027, February, 4), 2),
            Ok(day(2027, February, 10))
        );
        assert_eq!(
            banking_day_after(day(2026, December, 31), 2),
            Ok(day(2027, January, 5))
        );
    }

    #[test]
    fn a_day_whose_banking_days_reach_a_year_without_a_list_has_none() {
        let last = *listed_years().last().unwrap();
        assert_eq!(
            banking_day_after(day(last, December, 31), 1),
            Err(HolidaysNotListed { year: last + 1 })
        );
        assert_eq!(
            is_banking_day(day(2099, June, 1)),
            Err(HolidaysNotListed { year: 2099 })
        );
    }

    #[test]
    fn the_year_after_is_required_from_october() {
        assert_eq!(last_year_required(day(2027, September, 30)), 2027);
        assert_eq!(last_year_required(day(2027, October, 1)), 2028);
        assert_eq!(last_year_required(day(2027, December, 31)), 2028);
    }

    #[test]
    fn every_year_that_is_required_today_has_its_holidays_listed() {
        let today = BusinessZone::named("Asia/Tokyo")
            .unwrap()
            .day_of(OffsetDateTime::now_utc())
            .unwrap();
        for year in today.year()..=last_year_required(today) {
            assert!(
                holidays_of(year).is_some(),
                "the holidays of the banks in {year} are not listed, \
                 see docs/runbooks/bank-holidays.md"
            );
        }
    }

    #[test]
    fn a_list_holds_the_holidays_of_every_year_and_the_substitutes_of_those_on_a_weekend() {
        for year in listed_years() {
            let holidays = holidays_of(year).unwrap();
            assert!(
                holidays.is_sorted_by(|one, next| {
                    day(year, one.0, one.1) < day(year, next.0, next.1)
                })
            );
            for (month, of_month) in SAME_DATE_EACH_YEAR {
                assert!(
                    holidays.contains(&(month, of_month)),
                    "{year} {month} {of_month}"
                );
                let mut next = day(year, month, of_month);
                if WITHOUT_A_SUBSTITUTE.contains(&(month, of_month)) {
                    continue;
                }
                while matches!(next.weekday(), Weekday::Saturday | Weekday::Sunday) {
                    next = next.next_day().unwrap();
                }
                assert!(
                    holidays.contains(&(next.month(), next.day())),
                    "{year} has no substitute for {month} {of_month}"
                );
            }
        }
    }
}
