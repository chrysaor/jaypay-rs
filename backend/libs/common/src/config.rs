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

pub fn required(name: &str) -> Result<String, ConfigError> {
    env::var(name).map_err(|_| ConfigError(format!("{name} is not set")))
}

pub fn url(name: &str) -> Result<Url, ConfigError> {
    parse_url(name, env::var(name).ok())
}

pub fn count_or(name: &str, default: u32) -> Result<u32, ConfigError> {
    parse_count(name, env::var(name).ok(), default)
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
            parse_count("RECHARGE_DEADLINE_ATTEMPTS", Some("3".into()), 10),
            Ok(3)
        );
        assert_eq!(parse_count("RECHARGE_DEADLINE_ATTEMPTS", None, 10), Ok(10));
    }

    #[test]
    fn refuses_a_count_that_is_no_whole_number_above_zero() {
        for value in ["0", "-1", "ten", "", "1.5"] {
            assert_eq!(
                parse_count("RECHARGE_DEADLINE_ATTEMPTS", Some(value.into()), 10)
                    .unwrap_err()
                    .to_string(),
                "RECHARGE_DEADLINE_ATTEMPTS must be a whole number above 0",
                "{value}"
            );
        }
    }
}
