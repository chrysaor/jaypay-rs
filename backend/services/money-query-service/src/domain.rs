use time::Date;
use time::OffsetDateTime;
use time::UtcOffset;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recharge {
    pub message_id: Uuid,
    pub recharging_request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub recharged_at: OffsetDateTime,
}

impl Recharge {
    pub fn day(&self) -> Date {
        self.recharged_at.to_offset(UtcOffset::UTC).date()
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use time::Month;
    use time::format_description::well_known::Rfc3339;

    #[test]
    fn a_recharge_counts_on_the_utc_day_it_was_credited() {
        let recharge = Recharge {
            message_id: Uuid::new_v4(),
            recharging_request_id: "r-1".into(),
            membership_id: "7".into(),
            amount: 700,
            recharged_at: OffsetDateTime::parse("2026-11-30T23:59:59Z", &Rfc3339).unwrap(),
        };

        assert_eq!(
            recharge.day(),
            Date::from_calendar_date(2026, Month::November, 30).unwrap()
        );
    }
}
