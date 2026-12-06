#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {
        fail_parallel::fail_point!($banking.failpoints.clone(), $crate::failpoints::$name)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    pub const TRANSFER_BEFORE_BANK: &str = "transfer-before-bank";
    pub const TRANSFER_AFTER_BANK: &str = "transfer-after-bank";
    pub const TRANSFER_AFTER_SETTLE: &str = "transfer-after-settle";

    pub const OF_A_TRANSFER: &[&str] = &[
        TRANSFER_BEFORE_BANK,
        TRANSFER_AFTER_BANK,
        TRANSFER_AFTER_SETTLE,
    ];
}

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
};

use crate::{
    adapter::{
        bank::PretendBank,
        membership::MembershipService,
        persistence::{PgBanking, migrations},
        web,
    },
    application::{Bank, BankingService},
    domain::CompanyAccount,
};

pub const NAME: &str = "banking-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const COMPANY_BANK_NAME: &str = "jaypay-company";
pub const COMPANY_BANK_ACCOUNT_NUMBER: &str = "123-333-9999";

pub type Banking = web::Banking<PretendBank>;

pub fn company_account() -> CompanyAccount {
    CompanyAccount {
        bank_name: COMPANY_BANK_NAME.to_owned(),
        bank_account_number: COMPANY_BANK_ACCOUNT_NUMBER.to_owned(),
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let banking = banking(
        database.clone(),
        membership,
        PretendBank::default(),
        metrics.clone(),
        REQUEST_TIMEOUT,
    )?;
    Ok(App::with_database(
        router(Arc::new(banking)),
        metrics,
        database,
    ))
}

pub fn banking<B: Bank>(
    database: Database,
    membership: Url,
    bank: B,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<web::Banking<B>, Box<dyn Error>> {
    Ok(BankingService::new(
        PgBanking::new(database),
        bank,
        MembershipService::new(HttpClient::new(NAME, metrics, request_timeout)?, membership),
        company_account(),
    ))
}

pub fn router<B: Bank + 'static>(banking: Arc<web::Banking<B>>) -> Router {
    web::routes(banking)
}
