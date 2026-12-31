use jaypay_business_zone::{BusinessZone, HolidaysNotListed, banking_day_after, is_banking_day};
use time::{Date, OffsetDateTime};

const PAYOUTS_START_AT_HOUR: u8 = 9;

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
    banking_day_after(clock_at(zone, approved_at)?.date(), 1)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PayoutsDue {
    #[default]
    AtOnce,
    OnPayoutDays(BusinessZone),
}

impl PayoutsDue {
    pub fn due_at(&self, paid_at: OffsetDateTime) -> OffsetDateTime {
        match self {
            Self::AtOnce => paid_at,
            Self::OnPayoutDays(zone) => payout_day_of(zone, paid_at)
                .ok()
                .and_then(|day| zone.at_hour(day, PAYOUTS_START_AT_HOUR))
                .unwrap_or(paid_at),
        }
    }

    pub fn overdue_seconds(&self, paid_at: OffsetDateTime, now: OffsetDateTime) -> i64 {
        (now - self.due_at(paid_at)).whole_seconds().max(0)
    }
}

fn clock_at(zone: &BusinessZone, at: OffsetDateTime) -> Result<OffsetDateTime, HolidaysNotListed> {
    zone.clock_at(at)
        .ok_or(HolidaysNotListed { year: at.year() })
}

#[cfg(test)]
mod tests {
    use time::{Month, Month::*};

    use super::*;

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
    fn a_payout_is_overdue_from_nine_of_its_payout_day_and_from_the_payment_while_the_batches_are_off()
     {
        let paid = in_tokyo(day(2027, January, 15), 12, 0, 0);
        let nine = in_tokyo(day(2027, January, 18), 9, 0, 0);
        let on_payout_days = PayoutsDue::OnPayoutDays(tokyo());
        let hours = time::Duration::hours;
        assert_eq!(on_payout_days.due_at(paid), nine);
        for (now, overdue) in [
            (paid, 0),
            (paid + hours(48), 0),
            (nine, 0),
            (nine + hours(1), 3600),
            (nine + hours(24), 86_400),
        ] {
            assert_eq!(on_payout_days.overdue_seconds(paid, now), overdue, "{now}");
        }
        assert_eq!(PayoutsDue::default(), PayoutsDue::AtOnce);
        assert_eq!(PayoutsDue::AtOnce.due_at(paid), paid);
        assert_eq!(
            PayoutsDue::AtOnce.overdue_seconds(paid, paid + hours(2)),
            7200
        );
        assert_eq!(PayoutsDue::AtOnce.overdue_seconds(paid, paid - hours(1)), 0);
    }

    #[test]
    fn a_payout_of_a_year_without_listed_holidays_is_due_at_once() {
        let paid = in_tokyo(day(2090, January, 16), 12, 0, 0);
        assert!(payout_day_of(&tokyo(), paid).is_err());
        assert_eq!(PayoutsDue::OnPayoutDays(tokyo()).due_at(paid), paid);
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
        assert_eq!(
            payout_day_of(&tokyo(), in_tokyo(day(2098, December, 31), 12, 0, 0)),
            Err(HolidaysNotListed { year: 2099 })
        );
    }
}
