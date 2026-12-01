use std::collections::HashMap;

use axum::{
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::Response,
};
use serde_json::value::RawValue;

use crate::error::default_error;

pub struct Unreadable;

pub enum BodyRefused {
    NotJson,
    Unreadable,
}

impl BodyRefused {
    pub fn answer(self, path: &str) -> Response {
        match self {
            Self::NotJson => default_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, path),
            Self::Unreadable => default_error(StatusCode::BAD_REQUEST, path),
        }
    }
}

pub struct Fields(HashMap<String, Box<RawValue>>);

impl Fields {
    pub fn json(headers: &HeaderMap, body: &[u8]) -> Result<Self, BodyRefused> {
        if !is_json(headers) {
            return Err(BodyRefused::NotJson);
        }
        serde_json::from_slice(body)
            .map(Self)
            .map_err(|_| BodyRefused::Unreadable)
    }

    fn raw(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|raw| raw.get())
    }

    pub fn text(&self, name: &str) -> Result<Option<String>, Unreadable> {
        let Some(raw) = self.raw(name) else {
            return Ok(None);
        };
        match raw.as_bytes().first() {
            Some(b'"') => serde_json::from_str(raw).map(Some).map_err(|_| Unreadable),
            Some(b'n') => Ok(None),
            Some(b'{' | b'[') | None => Err(Unreadable),
            Some(_) => Ok(Some(raw.to_owned())),
        }
    }

    pub fn flag(&self, name: &str) -> Result<bool, Unreadable> {
        let Some(raw) = self.raw(name) else {
            return Ok(false);
        };
        match raw.as_bytes().first() {
            Some(b't') => Ok(true),
            Some(b'f' | b'n') => Ok(false),
            Some(b'"') => {
                let text: String = serde_json::from_str(raw).map_err(|_| Unreadable)?;
                match text.as_str() {
                    "true" | "True" | "TRUE" => Ok(true),
                    "false" | "False" | "FALSE" | "" | "null" => Ok(false),
                    _ => Err(Unreadable),
                }
            }
            Some(b'-' | b'0'..=b'9') if !raw.contains(['.', 'e', 'E']) => Ok(raw
                .trim_start_matches('-')
                .bytes()
                .any(|digit| digit != b'0')),
            _ => Err(Unreadable),
        }
    }

    pub fn decimal(&self, name: &str) -> Result<Option<Decimal>, Unreadable> {
        let Some(raw) = self.raw(name) else {
            return Ok(None);
        };
        match raw.as_bytes().first() {
            Some(b'"') => {
                let text: String = serde_json::from_str(raw).map_err(|_| Unreadable)?;
                let trimmed = text.trim_matches(|character| character <= ' ');
                if trimmed.is_empty() || trimmed == "null" {
                    return Ok(None);
                }
                Decimal::parse(trimmed).map(Some)
            }
            Some(b'n') => Ok(None),
            Some(b'-' | b'0'..=b'9') => Decimal::parse(raw).map(Some),
            _ => Err(Unreadable),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decimal {
    negative: bool,
    digits: String,
    exponent: i64,
}

impl Decimal {
    pub fn parse(text: &str) -> Result<Self, Unreadable> {
        let (negative, unsigned) = match text.as_bytes().first() {
            Some(b'-') => (true, &text[1..]),
            Some(b'+') => (false, &text[1..]),
            _ => (false, text),
        };
        let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
            Some(at) => (&unsigned[..at], exponent(&unsigned[at + 1..])?),
            None => (unsigned, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if whole.is_empty() && fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|byte| byte.is_ascii_digit())
        {
            return Err(Unreadable);
        }
        let digits: String = whole.chars().chain(fraction.chars()).collect();
        let digits = digits.trim_start_matches('0');
        let significant = digits.trim_end_matches('0');
        let fraction_length = i64::try_from(fraction.len()).map_err(|_| Unreadable)?;
        let trailing_zeros =
            i64::try_from(digits.len() - significant.len()).map_err(|_| Unreadable)?;
        Ok(Self {
            negative,
            digits: significant.to_owned(),
            exponent: exponent - fraction_length + trailing_zeros,
        })
    }

    pub fn whole_number_up_to(&self, largest: u64) -> Option<u64> {
        if self.digits.is_empty() || self.negative || self.exponent < 0 {
            return None;
        }
        let width = i64::try_from(self.digits.len()).ok()? + self.exponent;
        if width > 20 {
            return None;
        }
        let zeros = usize::try_from(self.exponent).ok()?;
        let value: u128 = format!("{}{}", self.digits, "0".repeat(zeros))
            .parse()
            .ok()?;
        u64::try_from(value).ok().filter(|value| *value <= largest)
    }
}

fn exponent(text: &str) -> Result<i64, Unreadable> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Unreadable);
    }
    let value: i32 = text
        .strip_prefix('+')
        .unwrap_or(text)
        .parse()
        .map_err(|_| Unreadable)?;
    Ok(i64::from(value))
}

pub fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|essence| essence.trim().to_ascii_lowercase())
        .is_some_and(|essence| {
            essence == "application/json"
                || essence.starts_with("application/") && essence.ends_with("+json")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(text: &str) -> Option<Option<u64>> {
        Decimal::parse(text)
            .ok()
            .map(|decimal| decimal.whole_number_up_to(10_000_000))
    }

    #[test]
    fn reads_a_decimal_the_way_java_big_decimal_reads_it() {
        assert_eq!(whole("100"), Some(Some(100)));
        assert_eq!(whole("+5"), Some(Some(5)));
        assert_eq!(whole("1.0"), Some(Some(1)));
        assert_eq!(whole("1e2"), Some(Some(100)));
        assert_eq!(whole(".5e1"), Some(Some(5)));
        assert_eq!(whole("5."), Some(Some(5)));
        assert_eq!(whole("007"), Some(Some(7)));
        assert_eq!(whole("1500e-2"), Some(Some(15)));
        assert_eq!(whole("10000000"), Some(Some(10_000_000)));
        assert_eq!(whole("1.5"), Some(None));
        assert_eq!(whole("0"), Some(None));
        assert_eq!(whole("0.000"), Some(None));
        assert_eq!(whole("-1"), Some(None));
        assert_eq!(whole("10000001"), Some(None));
        assert_eq!(whole("1e30"), Some(None));
        assert_eq!(whole("1e-30"), Some(None));
        for unreadable in [
            "",
            ".",
            "e5",
            "1e",
            "0x10",
            "NaN",
            "Infinity",
            "1_000",
            "1e99999999999",
            "--1",
            " 1",
        ] {
            assert_eq!(whole(unreadable), None, "{unreadable}");
        }
    }
}
