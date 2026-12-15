pub mod adapter;

use std::{error::Error, future::pending, sync::Arc, time::Duration};

use jaypay_common::{
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    outlast_gauges::OutlastGauges,
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use outlast::deadline::{Backoff, DeadlineWorker, WorkerConfig};
use outlast::outbox::{Dispatcher, DispatcherConfig, Wake};
use outlast::saga::Timeouts;
use sqlx::{PgPool, migrate::Migrator};

use crate::adapter::{
    banking::BankingService,
    flow::Flow,
    ledger::Ledger,
    membership::MembershipService,
    top_up::{Calls, TopUp, TopUpTiming},
    web::{self, TopUps},
};

pub const NAME: &str = "wallet-service";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const DEADLINE_ATTEMPTS: u32 = 10;
pub const STEPS_AT_ONCE: usize = 16;
pub const WATCH_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
    pub request_timeout: Duration,
    pub timing: TopUpTiming,
    pub deadline_attempts: u32,
    pub top_ups_open: bool,
}

impl Settings {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            money: config::url("SERVICE_MONEY_URL")?,
            request_timeout: REQUEST_TIMEOUT,
            timing: TopUpTiming::default(),
            deadline_attempts: DEADLINE_ATTEMPTS,
            top_ups_open: config::switch("WALLET_TOP_UPS_OPEN")?,
        })
    }
}

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let settings = Settings::from_env()?;
    let kafka = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let flow = FlowEvents::start(&kafka, &metrics);
    Ok(running(metrics, database, &settings, flow)?)
}

pub fn running(
    metrics: Metrics,
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
) -> Result<App, reqwest::Error> {
    let pool = database.pool().clone();
    let workers = Workers::new(&metrics);
    let steps = Arc::new(top_up_steps(
        pool.clone(),
        settings,
        flow.clone(),
        metrics.clone(),
        DispatcherConfig {
            concurrency: STEPS_AT_ONCE,
            ..DispatcherConfig::default()
        },
    )?);
    let wake = steps.wake();
    workers.start_counted("top-up-steps", steps.panics(), RESTART_AFTER, move || {
        let steps = steps.clone();
        async move { steps.run(pending()).await }
    });
    let gauges = OutlastGauges::new(&metrics);
    let watched = pool.clone();
    workers.start("watch-what-gave-up", RESTART_AFTER, move || {
        watch_what_gave_up_every(watched.clone(), gauges.clone(), WATCH_EVERY)
    });
    let deadlines = Arc::new(top_up_deadlines(pool, settings));
    workers.start_counted(
        "top-up-deadlines",
        deadlines.panics(),
        RESTART_AFTER,
        move || {
            let deadlines = deadlines.clone();
            async move { deadlines.run(pending()).await }
        },
    );
    Ok(serving(metrics, database, settings, flow, Some(wake)))
}

pub fn serving(
    metrics: Metrics,
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    steps: Option<Wake>,
) -> App {
    let top_ups = TopUps {
        open: settings.top_ups_open,
        pool: database.pool().clone(),
        saga: TopUp::new(settings.timing),
        flow: Flow::new(flow),
        steps,
    };
    App::with_database(web::routes(Arc::new(top_ups)), metrics, database)
}

pub fn top_up_steps(
    pool: PgPool,
    settings: &Settings,
    flow: FlowEvents,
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
        Flow::new(flow),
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

pub async fn watch_what_gave_up_every(pool: PgPool, gauges: OutlastGauges, every: Duration) {
    loop {
        if let Err(failure) = gauges.read(&pool).await {
            tracing::warn!(error = %failure, "Could not read the steps and deadlines of the top-ups that wait or gave up");
        }
        tokio::time::sleep(every).await;
    }
}
