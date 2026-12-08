pub mod adapter;
pub mod application;
pub mod domain;

use std::error::Error;

use axum::Router;
use jaypay_common::{
    config,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use tracing::warn;

use crate::{
    adapter::{
        jaypay::{ApiKey, JayPayApi},
        web,
    },
    application::{Addresses, Shop},
};

pub const NAME: &str = "shop-server";

#[derive(Debug)]
pub struct Settings {
    pub jaypay_api: Url,
    pub jaypay_site: Url,
    pub shop: Url,
    pub key: Option<ApiKey>,
}

impl Settings {
    pub fn from_env() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            jaypay_api: config::url("JAYPAY_API_URL")?,
            jaypay_site: config::url("JAYPAY_SITE_URL")?,
            shop: config::url("SHOP_URL")?,
            key: key_from(std::env::var("JAYPAY_API_KEY").ok())?,
        })
    }
}

fn key_from(value: Option<String>) -> Result<Option<ApiKey>, &'static str> {
    match value.as_deref() {
        None | Some("") => Ok(None),
        Some(value) => ApiKey::parse(value)
            .map(Some)
            .ok_or("JAYPAY_API_KEY holds a character that a header cannot carry"),
    }
}

pub fn routes(metrics: Metrics) -> Result<Router, Box<dyn Error>> {
    let settings = Settings::from_env()?;
    if settings.key.is_none() {
        warn!("JAYPAY_API_KEY is not set, the shop opens no checkout until it holds a key");
    }
    Ok(router(settings, metrics)?)
}

pub fn router(settings: Settings, metrics: Metrics) -> Result<Router, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, REQUEST_TIMEOUT)?;
    let addresses = Addresses {
        shop: without_last_slash(&settings.shop),
        jaypay_site: without_last_slash(&settings.jaypay_site),
    };
    let jaypay = JayPayApi::new(client, settings.jaypay_api, settings.key);
    Ok(web::routes(Shop::new(jaypay, addresses)))
}

fn without_last_slash(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_empty_key_leaves_the_shop_without_one() {
        assert!(key_from(None).unwrap().is_none());
        assert!(key_from(Some(String::new())).unwrap().is_none());
    }

    #[test]
    fn a_key_that_cannot_be_sent_is_refused() {
        assert!(key_from(Some(" ".to_owned())).is_err());
        assert!(key_from(Some("two words".to_owned())).is_err());
        assert!(key_from(Some("printable-1".to_owned())).unwrap().is_some());
    }
}
