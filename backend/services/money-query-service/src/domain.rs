use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recharge {
    pub message_id: Uuid,
    pub recharging_request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub recharged_at: DateTime<Utc>,
}

impl Recharge {
    pub fn day(&self) -> NaiveDate {
        self.recharged_at.date_naive()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn a_recharge_counts_on_the_utc_day_it_was_credited() {
        let recharge = Recharge {
            message_id: Uuid::new_v4(),
            recharging_request_id: "r-1".into(),
            membership_id: "7".into(),
            amount: 700,
            recharged_at: Utc.with_ymd_and_hms(2026, 11, 30, 23, 59, 59).unwrap(),
        };

        assert_eq!(
            recharge.day(),
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
    }
}
