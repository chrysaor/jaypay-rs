use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use time::{Date, OffsetDateTime, Time};

use super::business_zone;

const NOON: Time = match Time::from_hms(12, 0, 0) {
    Ok(noon) => noon,
    Err(_) => panic!("noon is a time of day"),
};

pub struct Clock {
    administrator: Database,
    zone: BusinessZone,
}

impl Clock {
    pub async fn at_noon(administrator: &Database) -> Self {
        let zone = business_zone();
        let today = zone.day_of(OffsetDateTime::now_utc()).unwrap();
        Self::showing(administrator, zone, today, NOON).await
    }

    pub async fn showing(
        administrator: &Database,
        zone: BusinessZone,
        day: Date,
        at: Time,
    ) -> Self {
        sqlx::raw_sql(include_str!("moved_clock.sql"))
            .execute(administrator.pool())
            .await
            .unwrap();
        let clock = Self {
            administrator: administrator.clone(),
            zone,
        };
        clock.shows(day, at).await;
        clock
    }

    pub async fn shows(&self, day: Date, at: Time) {
        sqlx::query(
            "UPDATE public.moved_clock \
             SET by = (($1::date + $2::time) AT TIME ZONE $3) - pg_catalog.clock_timestamp()",
        )
        .bind(day)
        .bind(at)
        .bind(self.zone.name())
        .execute(self.administrator.pool())
        .await
        .unwrap();
    }
}
