use time::{Date, OffsetDateTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Booked {
    pub transaction_number: i64,
    pub request_id: String,
    pub amount: i64,
    pub booked_at: OffsetDateTime,
}

impl Booked {
    pub fn same_to_the_microsecond(&self, other: &Self) -> bool {
        let microseconds = |booked: &Self| booked.booked_at.unix_timestamp_nanos().div_euclid(1000);
        self.transaction_number == other.transaction_number
            && self.request_id == other.request_id
            && self.amount == other.amount
            && microseconds(self) == microseconds(other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub item_id: i64,
    pub booked: Booked,
    pub day: Date,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    Carry,
    Put,
    ReviewChanged,
    Withdraw,
    ReviewWithdrawn(Booked),
}

pub fn listed(day: Date, line: &Booked, item: Option<&Kept>, allocated: Option<&Booked>) -> Change {
    let open = item.filter(|item| item.open);
    match (allocated, open) {
        (Some(allocated), _) if allocated != line => Change::ReviewChanged,
        (Some(_), None) => Change::Nothing,
        (Some(_), Some(review)) if review.day != day => Change::ReviewChanged,
        (Some(_), Some(_)) => Change::Carry,
        (None, Some(open)) if open.day == day && open.booked.same_to_the_microsecond(line) => {
            Change::Carry
        }
        (None, _) => Change::Put,
    }
}

pub fn no_longer_listed(day: Date, item: Option<&Kept>, allocated: Option<&Booked>) -> Change {
    let open = item.filter(|item| item.open);
    match (allocated, open) {
        (_, Some(open)) if open.day != day => Change::Nothing,
        (Some(allocated), _) => Change::ReviewWithdrawn(allocated.clone()),
        (None, Some(_)) => Change::Withdraw,
        (None, None) => Change::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use time::{Duration, Month};

    use super::*;

    fn day(of_january: u8) -> Date {
        Date::from_calendar_date(2026, Month::January, of_january).unwrap()
    }

    fn booked(amount: i64) -> Booked {
        Booked {
            transaction_number: 1,
            request_id: "pay".into(),
            amount,
            booked_at: day(12).midnight().assume_utc(),
        }
    }

    fn kept(open: bool, on: u8, amount: i64) -> Kept {
        Kept {
            item_id: 1,
            booked: booked(amount),
            day: day(on),
            open,
        }
    }

    #[test]
    fn a_line_no_one_matched_follows_what_the_bank_says_now() {
        let line = booked(100);
        assert_eq!(listed(day(12), &line, None, None), Change::Put);
        assert_eq!(
            listed(day(12), &line, Some(&kept(true, 12, 100)), None),
            Change::Carry
        );
        for changed in [
            kept(true, 12, 90),
            kept(true, 11, 100),
            kept(false, 12, 100),
        ] {
            assert_eq!(listed(day(12), &line, Some(&changed), None), Change::Put);
        }
        let other_request = Booked {
            request_id: "other".into(),
            ..booked(100)
        };
        assert_eq!(
            listed(day(12), &other_request, Some(&kept(true, 12, 100)), None),
            Change::Put
        );
        assert_eq!(
            no_longer_listed(day(12), Some(&kept(true, 12, 100)), None),
            Change::Withdraw
        );
        assert_eq!(
            no_longer_listed(day(12), Some(&kept(false, 12, 100)), None),
            Change::Nothing
        );
    }

    #[test]
    fn a_matched_line_that_changes_or_goes_is_reviewed_and_the_match_is_the_evidence() {
        let matched = booked(100);
        let closed = kept(false, 12, 100);
        assert_eq!(
            listed(day(12), &matched, Some(&closed), Some(&matched)),
            Change::Nothing
        );
        for changed in [
            booked(90),
            Booked {
                request_id: "other".into(),
                ..booked(100)
            },
            Booked {
                booked_at: matched.booked_at + Duration::seconds(1),
                ..booked(100)
            },
        ] {
            assert_eq!(
                listed(day(12), &changed, Some(&closed), Some(&matched)),
                Change::ReviewChanged
            );
        }
        assert_eq!(
            no_longer_listed(day(12), Some(&closed), Some(&matched)),
            Change::ReviewWithdrawn(matched.clone())
        );
    }

    #[test]
    fn a_review_stays_open_when_the_bank_says_the_matched_line_again() {
        let matched = booked(100);
        assert_eq!(
            listed(day(12), &matched, Some(&kept(true, 12, 90)), Some(&matched)),
            Change::Carry
        );
        assert_eq!(
            listed(day(12), &matched, Some(&kept(true, 13, 90)), Some(&matched)),
            Change::ReviewChanged
        );
    }

    #[test]
    fn a_line_that_moved_to_another_day_is_not_withdrawn_by_the_day_it_left() {
        let moved = kept(true, 13, 100);
        assert_eq!(
            no_longer_listed(day(12), Some(&moved), None),
            Change::Nothing
        );
        assert_eq!(
            no_longer_listed(day(12), Some(&moved), Some(&booked(100))),
            Change::Nothing
        );
    }

    #[test]
    fn a_time_finer_than_the_database_keeps_is_not_a_change_of_an_open_line() {
        let line = Booked {
            booked_at: booked(100).booked_at + Duration::nanoseconds(7),
            ..booked(100)
        };
        assert_eq!(
            listed(day(12), &line, Some(&kept(true, 12, 100)), None),
            Change::Carry
        );
    }
}
