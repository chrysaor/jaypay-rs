pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
};
use tokio::time::sleep;

use crate::{
    adapter::{
        membership::MembershipService,
        metrics::LedgerGauges,
        persistence::{PgMoney, migrations},
        web,
    },
    application::MoneyService,
};

pub const NAME: &str = "money-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const RECONCILE_EVERY: Duration = Duration::from_secs(60);

pub type Money = web::Money;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let money = Arc::new(money(
        database.clone(),
        membership,
        metrics.clone(),
        REQUEST_TIMEOUT,
    )?);
    tokio::spawn(reconcile_every(
        money.clone(),
        LedgerGauges::new(&metrics),
        RECONCILE_EVERY,
    ));
    Ok(App::with_database(router(money), metrics, database))
}

pub fn money(
    database: Database,
    membership: Url,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<Money, reqwest::Error> {
    Ok(MoneyService::new(
        PgMoney::new(database),
        MembershipService::new(HttpClient::new(metrics, request_timeout)?, membership),
    ))
}

pub fn router(money: Arc<Money>) -> Router {
    web::routes(money)
}

pub async fn reconcile_every(money: Arc<Money>, gauges: LedgerGauges, every: Duration) {
    loop {
        if let Ok(reconciliation) = money.reconcile().await {
            gauges.reconciled(reconciliation);
        }
        sleep(every).await;
    }
}
