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
use tracing::error;

use crate::{
    adapter::{
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        money::MoneyService,
        persistence::{PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP, PgStore, migrations},
        web,
    },
    application::{PaymentService, RunStopped, SweepPolicy},
    domain::FeeRate,
};

pub const NAME: &str = "payment-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const FEE_RATE_BASIS_POINTS: i64 = 300;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_payment_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished payments that the sweep tried as often as it may and no longer tries";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const SETTLE_EVERY: Duration = Duration::from_secs(30);
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
};

pub type Payments = PaymentService<PgStore, MembershipService, MoneyService, BankingService, Flow>;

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

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub request_timeout: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            fee_rate: FeeRate::new(FEE_RATE_BASIS_POINTS).expect("300 basis points is a fee rate"),
            sweep: SWEEP,
            request_timeout: REQUEST_TIMEOUT,
        }
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let neighbours = Neighbours::from_env()?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let payments = Arc::new(payments(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        Policy::default(),
    )?);
    tokio::spawn(sweep_every(
        payments.clone(),
        metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP),
        SWEEP_EVERY,
    ));
    tokio::spawn(settle_every(payments.clone(), SETTLE_EVERY));
    Ok(App::with_database(
        router(payments, AMOUNT_MAX),
        metrics,
        database,
    ))
}

pub fn payments(
    database: Database,
    neighbours: Neighbours,
    flow: FlowEvents,
    metrics: Metrics,
    policy: Policy,
) -> Result<Payments, reqwest::Error> {
    let payouts_stopped = metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP);
    let client = HttpClient::new(metrics, policy.request_timeout)?;
    Ok(PaymentService::new(
        PgStore::new(database, payouts_stopped),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client.clone(), neighbours.money),
        BankingService::new(client, neighbours.banking),
        Flow::new(flow, NAME),
        policy.fee_rate,
        policy.sweep,
    ))
}

pub fn router(payments: Arc<Payments>, amount_max: i64) -> Router {
    web::routes(payments, amount_max)
}

pub async fn sweep_once(payments: &Payments, given_up: &Gauge) {
    let _ = payments.sweep().await;
    if let Ok(count) = payments.given_up().await {
        given_up.set(count);
    }
}

async fn sweep_every(payments: Arc<Payments>, given_up: Gauge, every: Duration) {
    loop {
        sweep_once(&payments, &given_up).await;
        sleep(every).await;
    }
}

async fn settle_every(payments: Arc<Payments>, every: Duration) {
    loop {
        if let Err(RunStopped::BankNotAnswered) = payments.settle_paid_payments().await {
            error!(
                "Settlement stopped this run, because banking-service did not answer about the account of a merchant"
            );
        }
        sleep(every).await;
    }
}
