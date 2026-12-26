use std::{env, error::Error, fmt};

use reqwest::Url;

#[derive(Debug, PartialEq)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for ConfigError {}

impl ConfigError {
    pub(crate) fn because(reason: String) -> Self {
        Self(reason)
    }
}

pub fn required(name: &str) -> Result<String, ConfigError> {
    env::var(name).map_err(|_| ConfigError(format!("{name} is not set")))
}

pub fn url(name: &str) -> Result<Url, ConfigError> {
    parse_url(name, env::var(name).ok())
}

pub fn count_or(name: &str, default: u32) -> Result<u32, ConfigError> {
    parse_count(name, env::var(name).ok(), default)
}

pub fn count_at_least_or(name: &str, least: u32, default: u32) -> Result<u32, ConfigError> {
    parse_count_at_least(name, env::var(name).ok(), least, default)
}

fn parse_count_at_least(
    name: &str,
    value: Option<String>,
    least: u32,
    default: u32,
) -> Result<u32, ConfigError> {
    parse_count(name, value, default)
        .ok()
        .filter(|count| *count >= least)
        .ok_or_else(|| ConfigError(format!("{name} must be a whole number of at least {least}")))
}

pub(crate) fn optional(name: &str) -> Result<Option<String>, ConfigError> {
    set(name, env::var(name))
}

pub fn switch(name: &str) -> Result<bool, ConfigError> {
    parse_switch(name, optional(name)?)
}

pub fn switch_on_unless_false(name: &str) -> Result<bool, ConfigError> {
    parse_switch_or(name, optional(name)?, true)
}

fn set(name: &str, read: Result<String, env::VarError>) -> Result<Option<String>, ConfigError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(ConfigError(format!("{name} is not unicode"))),
    }
}

fn parse_switch(name: &str, value: Option<String>) -> Result<bool, ConfigError> {
    parse_switch_or(name, value, false)
}

fn parse_switch_or(name: &str, value: Option<String>, absent: bool) -> Result<bool, ConfigError> {
    match value.as_deref().map(str::trim) {
        None => Ok(absent),
        Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(ConfigError(format!("{name} must be true or false"))),
    }
}

pub fn amount(name: &str) -> Result<i64, ConfigError> {
    parse_amount(name, env::var(name).ok())
}

fn parse_amount(name: &str, value: Option<String>) -> Result<i64, ConfigError> {
    value
        .ok_or_else(|| ConfigError(format!("{name} is not set")))?
        .trim()
        .parse()
        .ok()
        .filter(|amount: &i64| *amount >= 0)
        .ok_or_else(|| ConfigError(format!("{name} must be a whole number from 0")))
}

pub fn approval_tiers() -> Result<crate::approval::Tiers, ConfigError> {
    let second = amount("APPROVAL_SECOND_PERSON_ABOVE")?;
    let admin = amount("APPROVAL_ADMIN_ABOVE")?;
    let daily = amount("APPROVAL_ALONE_DAILY_LIMIT")?;
    crate::approval::Tiers::new(second, admin, daily).ok_or_else(|| {
        ConfigError(
            "APPROVAL_SECOND_PERSON_ABOVE must not be above APPROVAL_ADMIN_ABOVE".to_owned(),
        )
    })
}

fn parse_count(name: &str, value: Option<String>, default: u32) -> Result<u32, ConfigError> {
    match value {
        None => Ok(default),
        Some(value) => value
            .trim()
            .parse()
            .ok()
            .filter(|count| *count > 0)
            .ok_or_else(|| ConfigError(format!("{name} must be a whole number above 0"))),
    }
}

fn parse_url(name: &str, value: Option<String>) -> Result<Url, ConfigError> {
    let value = value.ok_or_else(|| ConfigError(format!("{name} is not set")))?;
    let url =
        Url::parse(&value).map_err(|error| ConfigError(format!("{name} is not a URL: {error}")))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        scheme => Err(ConfigError(format!(
            "{name} must be an http or https URL, not {scheme}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_is_true_or_false_and_off_when_it_is_not_set() {
        assert_eq!(parse_switch("A", None), Ok(false));
        assert_eq!(parse_switch("A", Some(" false ".into())), Ok(false));
        assert_eq!(parse_switch("A", Some("true".into())), Ok(true));
        assert!(parse_switch("A", Some("yes".into())).is_err());
        assert!(parse_switch("A", Some(String::new())).is_err());
    }

    #[test]
    fn a_value_that_is_not_unicode_is_refused_and_not_taken_as_not_set() {
        assert_eq!(set("A", Err(env::VarError::NotPresent)), Ok(None));
        assert_eq!(set("A", Ok("false".into())), Ok(Some("false".into())));
        assert!(set("A", Err(env::VarError::NotUnicode("\u{fffd}".into()))).is_err());
    }

    #[test]
    fn a_switch_on_unless_false_is_on_when_it_is_not_set() {
        assert_eq!(parse_switch_or("A", None, true), Ok(true));
        assert_eq!(parse_switch_or("A", Some("true".into()), true), Ok(true));
        assert_eq!(parse_switch_or("A", Some(" false".into()), true), Ok(false));
        assert!(parse_switch_or("A", Some("off".into()), true).is_err());
    }

    #[test]
    fn an_amount_is_a_whole_number_from_zero_and_has_no_default() {
        assert_eq!(parse_amount("A", Some(" 100000 ".into())), Ok(100_000));
        assert_eq!(parse_amount("A", Some("0".into())), Ok(0));
        assert!(parse_amount("A", Some("-1".into())).is_err());
        assert!(parse_amount("A", Some("1.5".into())).is_err());
        assert!(parse_amount("A", None).is_err());
    }

    #[test]
    fn reads_an_http_url() {
        let url = parse_url(
            "SERVICE_MONEY_URL",
            Some("http://money-service:8080".into()),
        )
        .unwrap();

        assert_eq!(url.as_str(), "http://money-service:8080/");
    }

    #[test]
    fn names_the_variable_that_is_missing() {
        assert_eq!(
            parse_url("SERVICE_MONEY_URL", None)
                .unwrap_err()
                .to_string(),
            "SERVICE_MONEY_URL is not set"
        );
    }

    #[test]
    fn refuses_what_is_not_an_http_url() {
        assert!(parse_url("SERVICE_MONEY_URL", Some("money-service:8080".into())).is_err());
        assert!(parse_url("SERVICE_MONEY_URL", Some("not a url".into())).is_err());
    }

    #[test]
    fn reads_a_count_and_takes_the_default_when_it_is_not_set() {
        assert_eq!(
            parse_count("APPROVAL_WAITS_AT_MOST_SECONDS", Some("3".into()), 10),
            Ok(3)
        );
        assert_eq!(
            parse_count("APPROVAL_WAITS_AT_MOST_SECONDS", None, 10),
            Ok(10)
        );
    }

    #[test]
    fn refuses_a_count_that_is_no_whole_number_above_zero() {
        for value in ["0", "-1", "ten", "", "1.5"] {
            assert_eq!(
                parse_count("APPROVAL_WAITS_AT_MOST_SECONDS", Some(value.into()), 10)
                    .unwrap_err()
                    .to_string(),
                "APPROVAL_WAITS_AT_MOST_SECONDS must be a whole number above 0",
                "{value}"
            );
        }
    }

    #[test]
    fn refuses_a_count_below_its_least() {
        assert_eq!(
            parse_count_at_least("DATABASE_POOL_SIZE", Some("2".into()), 2, 10),
            Ok(2)
        );
        assert_eq!(
            parse_count_at_least("DATABASE_POOL_SIZE", None, 2, 10),
            Ok(10)
        );
        for value in ["1", "0", "two"] {
            assert_eq!(
                parse_count_at_least("DATABASE_POOL_SIZE", Some(value.into()), 2, 10)
                    .unwrap_err()
                    .to_string(),
                "DATABASE_POOL_SIZE must be a whole number of at least 2",
                "{value}"
            );
        }
    }
}
