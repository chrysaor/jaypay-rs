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
    pub key: ApiKey,
}

impl Settings {
    pub fn from_env() -> Result<Self, Box<dyn Error>> {
        let key = ApiKey::parse(&config::required("JAYPAY_API_KEY")?)
            .ok_or("JAYPAY_API_KEY is empty or holds a character that a header cannot carry")?;
        Ok(Self {
            jaypay_api: config::url("JAYPAY_API_URL")?,
            jaypay_site: config::url("JAYPAY_SITE_URL")?,
            shop: config::url("SHOP_URL")?,
            key,
        })
    }
}

pub fn routes(metrics: Metrics) -> Result<Router, Box<dyn Error>> {
    Ok(router(Settings::from_env()?, metrics)?)
}

pub fn router(settings: Settings, metrics: Metrics) -> Result<Router, reqwest::Error> {
    let client = HttpClient::new(metrics, REQUEST_TIMEOUT)?;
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
