pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, time::Duration};

use jaypay_common::config;

use crate::{
    adapter::{
        gateway::{Gateway, Staff},
        sign_in::Realm,
    },
    application::Traffic,
    domain::Pace,
};

pub const NAME: &str = "traffic-generator";
const LONGEST_WAIT: Duration = Duration::from_secs(300);
const INTERVAL: &str = "TRAFFIC_INTERVAL_SECONDS";

pub fn traffic() -> Result<Traffic<Gateway>, Box<dyn Error>> {
    let customers = Realm {
        inside: config::url("TRAFFIC_CUSTOMER_SITE_ADDRESS")?,
        outside: config::url("CUSTOMER_SITE_URL")?,
        name: "customer",
        client_id: "jaypay-customer-site",
    };
    let staff = Staff {
        realm: Realm {
            inside: config::url("TRAFFIC_ADMIN_CONSOLE_ADDRESS")?,
            outside: config::url("ADMIN_CONSOLE_URL")?,
            name: "staff",
            client_id: "jaypay-admin-console",
        },
        username: config::required("STAFF_OPERATOR_USERNAME")?,
        credential: config::required("STAFF_OPERATOR_PASSWORD")?,
    };
    let gateway = Gateway::new(
        customers,
        config::required("TRAFFIC_CUSTOMER_PASSWORD")?,
        staff,
    )?;
    Ok(Traffic::new(
        gateway,
        Pace {
            interval: interval(&config::required(INTERVAL)?)?,
            longest: LONGEST_WAIT,
        },
    ))
}

pub fn interval(seconds: &str) -> Result<Duration, String> {
    match seconds.parse::<f64>() {
        Ok(seconds) if seconds.is_finite() && (0.1..=86_400.0).contains(&seconds) => {
            Ok(Duration::from_secs_f64(seconds))
        }
        _ => Err(format!(
            "{INTERVAL} is {seconds}, not a number of seconds from 0.1 to 86400"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interval_is_a_number_of_seconds_from_a_tenth_to_a_day() {
        assert_eq!(interval("10"), Ok(Duration::from_secs(10)));
        assert_eq!(interval("0.5"), Ok(Duration::from_millis(500)));
        for refused in ["0", "-1", "soon", "", "NaN", "inf", "86401"] {
            assert!(interval(refused).is_err(), "{refused}");
        }
    }
}
