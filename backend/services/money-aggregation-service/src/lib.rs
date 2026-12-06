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
    adapter::{membership::MembershipService, money::MoneyService, web},
    application::GetMoneySum,
};

pub const NAME: &str = "money-aggregation-service";

pub fn routes(metrics: Metrics) -> Result<Router, Box<dyn Error>> {
    Ok(router(
        config::url("SERVICE_MEMBERSHIP_URL")?,
        config::url("SERVICE_MONEY_URL")?,
        metrics,
    )?)
}

pub fn router(membership: Url, money: Url, metrics: Metrics) -> Result<Router, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, REQUEST_TIMEOUT)?;
    let sum = GetMoneySum::new(
        MembershipService::new(client.clone(), membership),
        MoneyService::new(client, money),
    );
    Ok(web::routes(sum))
}
