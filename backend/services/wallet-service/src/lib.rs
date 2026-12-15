pub mod adapter;

use std::{error::Error, time::Duration};

use axum::Router;
use jaypay_common::{
    database::Database,
    http_client::{HttpClient, Url},
    metrics::Metrics,
    server::App,
};
use outlast::deadline::{Backoff, DeadlineWorker, WorkerConfig};
use outlast::outbox::{Dispatcher, DispatcherConfig};
use outlast::saga::Timeouts;
use sqlx::{PgPool, migrate::Migrator};

use crate::adapter::{
    banking::BankingService,
    ledger::Ledger,
    membership::MembershipService,
    top_up::{Calls, TopUp, TopUpTiming},
};

pub const NAME: &str = "wallet-service";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
    pub request_timeout: Duration,
    pub timing: TopUpTiming,
    pub deadline_attempts: u32,
}

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    Ok(serving(metrics, database))
}

pub fn serving(metrics: Metrics, database: Database) -> App {
    App::with_database(Router::new(), metrics, database)
}

pub fn top_up_steps(
    pool: PgPool,
    settings: &Settings,
    metrics: Metrics,
    retries: DispatcherConfig,
) -> Result<Dispatcher<Calls>, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    let calls = Calls::new(
        pool.clone(),
        TopUp::new(settings.timing),
        MembershipService::new(client.clone(), settings.membership.clone()),
        BankingService::new(client.clone(), settings.banking.clone()),
        Ledger::new(client, settings.money.clone()),
    );
    Ok(Dispatcher::new(pool, calls, retries))
}

pub fn top_up_deadlines(pool: PgPool, settings: &Settings) -> DeadlineWorker<Timeouts<TopUp>> {
    DeadlineWorker::new(
        pool,
        Timeouts::new(TopUp::new(settings.timing)),
        WorkerConfig {
            max_attempts: settings.deadline_attempts,
            backoff: Backoff {
                first: Duration::from_secs(1),
                max: SWEEP_EVERY,
            },
            ..WorkerConfig::default()
        },
    )
}
