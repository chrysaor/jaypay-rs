use jaypay_business_zone::BusinessZone;
use time::{Date, Month, OffsetDateTime, Weekday};

mod holidays_2026;
mod holidays_2027;

const PAYOUTS_START_AT_HOUR: u8 = 9;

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

pub fn payout_day_at(
    zone: &BusinessZone,
    now: OffsetDateTime,
) -> Result<Option<Date>, HolidaysNotListed> {
    let clock = clock_at(zone, now)?;
    let today = clock.date();
    Ok((is_banking_day(today)? && clock.hour() >= PAYOUTS_START_AT_HOUR).then_some(today))
}

pub fn payout_day_of(
    zone: &BusinessZone,
    approved_at: OffsetDateTime,
) -> Result<Date, HolidaysNotListed> {
    let mut day = clock_at(zone, approved_at)?.date();
    loop {
        day = day
            .next_day()
            .ok_or(HolidaysNotListed { year: day.year() })?;
        if is_banking_day(day)? {
            return Ok(day);
        }
    }
}

fn clock_at(zone: &BusinessZone, at: OffsetDateTime) -> Result<OffsetDateTime, HolidaysNotListed> {
    zone.clock_at(at)
        .ok_or(HolidaysNotListed { year: at.year() })
}

#[cfg(test)]
mod tests {
    use time::Month::*;

    use super::*;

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

    fn tokyo() -> BusinessZone {
        BusinessZone::named("Asia/Tokyo").unwrap()
    }

    fn day(year: i32, month: Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).unwrap()
    }

    fn in_tokyo(day: Date, hour: u8, minute: u8, second: u8) -> OffsetDateTime {
        day.with_hms(hour, minute, second)
            .unwrap()
            .assume_offset(time::UtcOffset::from_hms(9, 0, 0).unwrap())
    }

    fn paid_on(approved: Date) -> Date {
        payout_day_of(&tokyo(), in_tokyo(approved, 12, 0, 0)).unwrap()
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
    fn the_payments_of_friday_to_sunday_are_paid_on_monday() {
        for approved in 15..=17 {
            assert_eq!(
                paid_on(day(2027, January, approved)),
                day(2027, January, 18)
            );
        }
        assert_eq!(paid_on(day(2027, January, 18)), day(2027, January, 19));
    }

    #[test]
    fn they_are_paid_on_tuesday_when_monday_is_a_holiday() {
        for approved in 13..=16 {
            assert_eq!(paid_on(day(2027, August, approved)), day(2027, August, 17));
        }
    }

    #[test]
    fn the_days_of_a_long_holiday_are_paid_together_on_the_day_after_it() {
        assert_eq!(paid_on(day(2027, February, 4)), day(2027, February, 5));
        for approved in 5..=9 {
            assert_eq!(
                paid_on(day(2027, February, approved)),
                day(2027, February, 10)
            );
        }
        for approved in 13..=16 {
            assert_eq!(
                paid_on(day(2027, September, approved)),
                day(2027, September, 17)
            );
        }
    }

    #[test]
    fn the_last_day_of_2026_is_a_banking_day_and_its_payments_are_paid_in_2027() {
        assert_eq!(paid_on(day(2026, December, 30)), day(2026, December, 31));
        for approved in [
            day(2026, December, 31),
            day(2027, January, 1),
            day(2027, January, 2),
            day(2027, January, 3),
        ] {
            assert_eq!(paid_on(approved), day(2027, January, 4));
        }
    }

    #[test]
    fn a_payment_belongs_to_the_day_that_ends_at_midnight_of_the_zone() {
        let monday = day(2027, January, 18);
        assert_eq!(
            payout_day_of(&tokyo(), in_tokyo(monday, 23, 59, 59)),
            Ok(day(2027, January, 19))
        );
        assert_eq!(
            payout_day_of(&tokyo(), in_tokyo(day(2027, January, 19), 0, 0, 0)),
            Ok(day(2027, January, 20))
        );
    }

    #[test]
    fn the_zone_and_not_the_offset_of_the_instant_decides_the_day() {
        let approved = in_tokyo(day(2027, January, 19), 0, 0, 0);
        let in_utc = approved.to_offset(time::UtcOffset::UTC);
        assert_eq!(in_utc.date(), day(2027, January, 18));

        assert_eq!(payout_day_of(&tokyo(), in_utc), Ok(day(2027, January, 20)));
        assert_eq!(
            payout_day_of(&BusinessZone::named("UTC").unwrap(), approved),
            Ok(day(2027, January, 19))
        );
    }

    #[test]
    fn a_banking_day_is_a_payout_day_from_nine_until_it_ends() {
        let monday = day(2027, January, 18);
        for (hour, minute, second, payout_day) in [
            (0, 0, 0, None),
            (8, 59, 59, None),
            (9, 0, 0, Some(monday)),
            (23, 59, 59, Some(monday)),
        ] {
            let now = in_tokyo(monday, hour, minute, second);
            assert_eq!(payout_day_at(&tokyo(), now), Ok(payout_day), "{now}");
            let in_utc = now.to_offset(time::UtcOffset::UTC);
            assert_eq!(payout_day_at(&tokyo(), in_utc), Ok(payout_day), "{in_utc}");
        }
    }

    #[test]
    fn a_weekend_and_a_holiday_are_never_a_payout_day() {
        for closed in [
            day(2027, January, 16),
            day(2027, January, 17),
            day(2027, May, 3),
            day(2027, August, 16),
        ] {
            assert_eq!(
                payout_day_at(&tokyo(), in_tokyo(closed, 9, 0, 0)),
                Ok(None),
                "{closed}"
            );
        }
    }

    #[test]
    fn a_day_of_a_year_without_a_list_is_neither_open_nor_closed() {
        let unlisted = Err(HolidaysNotListed { year: 2099 });
        assert_eq!(is_banking_day(day(2099, June, 1)), unlisted);
        assert_eq!(is_banking_day(day(2099, June, 6)), unlisted);
        assert_eq!(
            payout_day_at(&tokyo(), in_tokyo(day(2099, June, 1), 9, 0, 0)),
            Err(HolidaysNotListed { year: 2099 })
        );
    }

    #[test]
    fn a_payment_whose_payout_day_may_be_in_a_year_without_a_list_has_no_known_one() {
        let last = *listed_years().last().unwrap();
        assert_eq!(
            payout_day_of(&tokyo(), in_tokyo(day(last, December, 31), 12, 0, 0)),
            Err(HolidaysNotListed { year: last + 1 })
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
        let today = tokyo().day_of(OffsetDateTime::now_utc()).unwrap();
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
