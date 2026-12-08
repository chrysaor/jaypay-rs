use axum::{
    Json,
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::Response,
};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Number, Value};

use crate::error::default_error;

#[derive(Debug, PartialEq, Eq)]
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

pub fn read<T: DeserializeOwned>(headers: &HeaderMap, body: &[u8]) -> Result<T, BodyRefused> {
    if !is_json(headers) {
        return Err(BodyRefused::NotJson);
    }
    if body.trim_ascii_start().first() != Some(&b'{') {
        return Err(BodyRefused::Unreadable);
    }
    Json::<T>::from_bytes(body)
        .map(|Json(read)| read)
        .map_err(|_| BodyRefused::Unreadable)
}

pub fn text(headers: &HeaderMap, body: &[u8]) -> Option<String> {
    if !is_json(headers) {
        return None;
    }
    Json::<String>::from_bytes(body).ok().map(|Json(text)| text)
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Sent<T> {
    #[default]
    Not,
    Null,
    Wrong,
    As(T),
}

impl<T> Sent<T> {
    pub fn was_sent(&self) -> bool {
        !matches!(self, Self::Not)
    }

    pub fn read(self) -> Result<Option<T>, Unreadable> {
        match self {
            Self::Not | Self::Null => Ok(None),
            Self::Wrong => Err(Unreadable),
            Self::As(value) => Ok(Some(value)),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Sent<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Null => Self::Null,
            value => T::deserialize(value).map_or(Self::Wrong, Self::As),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Whole(Option<u64>);

impl Whole {
    pub fn up_to(self, largest: u64) -> Option<u64> {
        self.0.filter(|value| (1..=largest).contains(value))
    }

    pub fn from_zero_up_to(self, largest: u64) -> Option<u64> {
        self.0.filter(|value| *value <= largest)
    }

    pub fn within(self, least: i64, largest: i64) -> Option<i64> {
        self.0
            .and_then(|value| i64::try_from(value).ok())
            .filter(|value| (least..=largest).contains(value))
    }
}

impl<'de> Deserialize<'de> for Whole {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Number::deserialize(deserializer).map(|number| Self(number.as_u64()))
    }
}
