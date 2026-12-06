pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::{Gauge, Metrics},
    server::App,
};
use tokio::time::sleep;

use crate::{
    adapter::{
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        money::MoneyService,
        persistence::{PgRemittances, migrations},
        web,
    },
    application::{RemittanceService, SweepPolicy},
};

pub const NAME: &str = "remittance-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_remittance_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished remittances that the sweep tried as often as it may and no longer tries";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
};

pub type Remittances =
    RemittanceService<PgRemittances, MembershipService, MoneyService, BankingService, Flow>;

#[derive(Clone, Debug)]
pub struct Neighbours {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
}

impl Neighbours {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            money: config::url("SERVICE_MONEY_URL")?,
        })
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let neighbours = Neighbours::from_env()?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let remittances = Arc::new(remittances(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        SWEEP,
    )?);
    tokio::spawn(sweep_every(
        remittances.clone(),
        metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP),
        SWEEP_EVERY,
    ));
    Ok(App::with_database(
        router(remittances, AMOUNT_MAX),
        metrics,
        database,
    ))
}

pub fn remittances(
    database: Database,
    neighbours: Neighbours,
    flow: FlowEvents,
    metrics: Metrics,
    sweep: SweepPolicy,
) -> Result<Remittances, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, REQUEST_TIMEOUT)?;
    Ok(RemittanceService::new(
        PgRemittances::new(database),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client.clone(), neighbours.money),
        BankingService::new(client, neighbours.banking),
        Flow::new(flow, NAME),
        sweep,
    ))
}

pub fn router(remittances: Arc<Remittances>, amount_max: i64) -> Router {
    web::routes(remittances, amount_max)
}

pub async fn sweep_once(remittances: &Remittances, given_up: &Gauge) {
    let _ = remittances.sweep().await;
    if let Ok(count) = remittances.given_up().await {
        given_up.set(count);
    }
}

async fn sweep_every(remittances: Arc<Remittances>, given_up: Gauge, every: Duration) {
    loop {
        sweep_once(&remittances, &given_up).await;
        sleep(every).await;
    }
}
