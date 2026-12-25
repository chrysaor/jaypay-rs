use std::env::{self, VarError};

use jaypay_business_zone::BusinessZone;
use sqlx::PgPool;
use time::{Date, Duration, OffsetDateTime};

use crate::config::ConfigError;

pub const BUSINESS_TIME_ZONE: &str = "BUSINESS_TIME_ZONE";
pub const BUSINESS_TIME_ZONE_UNSET: &str = "Asia/Tokyo";

pub fn from_env() -> Result<BusinessZone, ConfigError> {
    read(env::var(BUSINESS_TIME_ZONE))
}

fn read(set: Result<String, VarError>) -> Result<BusinessZone, ConfigError> {
    let name = match set {
        Ok(name) => name,
        Err(VarError::NotPresent) => BUSINESS_TIME_ZONE_UNSET.to_owned(),
        Err(unreadable) => {
            return Err(ConfigError::because(format!(
                "{BUSINESS_TIME_ZONE} cannot be read: {unreadable}"
            )));
        }
    };
    BusinessZone::named(&name)
        .map_err(|refused| ConfigError::because(format!("{BUSINESS_TIME_ZONE}: {refused}")))
}

pub async fn known_to(database: &PgPool, zone: &BusinessZone) -> Result<(), ConfigError> {
    let midnights: Vec<(Date, OffsetDateTime)> = sqlx::query_as(
        "SELECT day::date, day AT TIME ZONE $1 \
         FROM generate_series(now()::timestamp - interval '1 year', \
                              now()::timestamp + interval '1 year', interval '1 day') AS at, \
              date_trunc('day', at) AS day",
    )
    .bind(zone.name())
    .fetch_all(database)
    .await
    .map_err(|refused| {
        ConfigError::because(format!(
            "PostgreSQL did not take {BUSINESS_TIME_ZONE} {}: {refused}",
            zone.name()
        ))
    })?;
    match midnights
        .into_iter()
        .find(|&(day, midnight)| !begins(zone, day, midnight))
    {
        None => Ok(()),
        Some((day, _)) => Err(ConfigError::because(format!(
            "PostgreSQL and the service disagree about the midnight of {} on {day}, \
             so {BUSINESS_TIME_ZONE} needs another name",
            zone.name()
        ))),
    }
}

fn begins(zone: &BusinessZone, day: Date, midnight: OffsetDateTime) -> bool {
    zone.day_of(midnight) == Some(day)
        && zone.day_of(midnight - Duration::MICROSECOND) == day.previous_day()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_is_the_one_that_is_set_and_tokyo_when_none_is() {
        assert_eq!(
            read(Err(VarError::NotPresent)).unwrap().name(),
            "Asia/Tokyo"
        );
        assert_eq!(read(Ok("UTC".to_owned())).unwrap().name(), "UTC");
    }

    #[test]
    fn a_zone_that_does_not_exist_is_refused_with_the_name_of_the_setting() {
        assert_eq!(
            read(Ok("Asia/Tokio".to_owned())).unwrap_err().to_string(),
            "BUSINESS_TIME_ZONE: \"Asia/Tokio\" is not an IANA time zone name"
        );
    }
}
