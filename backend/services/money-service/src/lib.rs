#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($recharge:expr, $name:ident) => {
        fail_parallel::fail_point!(
            durably_saga::Saga::failpoints(&$recharge),
            $crate::failpoints::$name
        )
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($recharge:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    pub const RECHARGE_BEFORE_CALL: &str = "recharge-before-call";
    pub const RECHARGE_AFTER_CALL: &str = "recharge-after-call";
    pub const RECHARGE_BEFORE_COMMIT: &str = "recharge-before-commit";
    pub const RECHARGE_AFTER_COMMIT: &str = "recharge-after-commit";
    pub const MONEY_BEFORE_COMMIT: &str = "money-before-commit";
    pub const MONEY_AFTER_COMMIT: &str = "money-after-commit";

    pub const OF_A_RECHARGE_STEP: &[&str] = &[
        RECHARGE_BEFORE_CALL,
        RECHARGE_AFTER_CALL,
        RECHARGE_BEFORE_COMMIT,
        RECHARGE_AFTER_COMMIT,
    ];
    pub const OF_A_REQUEST: &[&str] = &[MONEY_BEFORE_COMMIT, MONEY_AFTER_COMMIT];
}

use std::{error::Error, future::pending, sync::Arc, time::Duration};

use axum::Router;
use durably_deadline::{Backoff, DeadlineWorker, WorkerConfig};
use durably_outbox::{Dispatcher, DispatcherConfig};
use durably_saga::{Timeouts, forget_ended};
use jaypay_common::{
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
};
use sqlx::PgPool;
use tokio::time::sleep;

use crate::{
    adapter::{
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        metrics::{GaveUpGauges, LedgerGauges},
        persistence::{PgMoney, migrations},
        recharge::{Calls, Recharge, RechargeTiming, WalletRecharges},
        web,
    },
    application::MoneyService,
};

pub const NAME: &str = "money-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const RECONCILE_EVERY: Duration = Duration::from_secs(60);
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
pub const KEEP_ENDED_RECHARGES: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
const FORGET_AT_ONCE: u32 = 1000;
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const STEP_SENDERS: usize = 4;

pub type Money = web::Money;

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub request_timeout: Duration,
    pub recharge: RechargeTiming,
    #[cfg(feature = "failpoints")]
    pub failpoints: Arc<failpoints::FailPointRegistry>,
}

impl Settings {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            request_timeout: REQUEST_TIMEOUT,
            recharge: RechargeTiming::default(),
            #[cfg(feature = "failpoints")]
            failpoints: Arc::default(),
        })
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let settings = Settings::from_env()?;
    let kafka = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let flow = FlowEvents::start(&kafka, &metrics);
    let money = Arc::new(money(
        database.clone(),
        &settings,
        flow.clone(),
        metrics.clone(),
    )?);
    let pool = database.pool().clone();
    for _ in 0..STEP_SENDERS {
        let steps = recharge_steps(
            pool.clone(),
            &settings,
            flow.clone(),
            metrics.clone(),
            DispatcherConfig::default(),
        )?;
        tokio::spawn(async move { steps.run(pending()).await });
    }
    let relay = wallet_recharges(pool.clone(), &kafka, &metrics);
    tokio::spawn(async move { relay.run(pending()).await });
    let deadlines = recharge_deadlines(pool, &settings, flow);
    tokio::spawn(async move { deadlines.run(pending()).await });
    tokio::spawn(reconcile_every(
        money.clone(),
        LedgerGauges::new(&metrics),
        RECONCILE_EVERY,
    ));
    tokio::spawn(watch_what_gave_up_every(
        database.pool().clone(),
        GaveUpGauges::new(&metrics),
        WATCH_EVERY,
    ));
    tokio::spawn(forget_ended_recharges_every(
        database.pool().clone(),
        KEEP_ENDED_RECHARGES,
        FORGET_EVERY,
    ));
    Ok(App::with_database(router(money), metrics, database))
}

pub fn money(
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    metrics: Metrics,
) -> Result<Money, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    let flow = Flow::new(flow);
    Ok(MoneyService::new(
        PgMoney::new(database, recharge(settings, flow.clone())),
        MembershipService::new(client.clone(), settings.membership.clone()),
        BankingService::new(client, settings.banking.clone()),
        flow,
    ))
}

pub fn recharge_steps(
    pool: PgPool,
    settings: &Settings,
    flow: FlowEvents,
    metrics: Metrics,
    retries: DispatcherConfig,
) -> Result<Dispatcher<Calls>, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    let calls = Calls::new(
        pool.clone(),
        recharge(settings, Flow::new(flow)),
        MembershipService::new(client.clone(), settings.membership.clone()),
        BankingService::new(client, settings.banking.clone()),
    );
    let steps = Dispatcher::new(pool, calls, retries);
    #[cfg(feature = "failpoints")]
    let steps = steps.with_failpoints(settings.failpoints.clone());
    Ok(steps)
}

fn recharge(settings: &Settings, flow: Flow) -> Recharge {
    let recharge = Recharge::new(settings.recharge, flow);
    #[cfg(feature = "failpoints")]
    let recharge = recharge.with_failpoints(settings.failpoints.clone());
    recharge
}

pub fn recharge_deadlines(
    pool: PgPool,
    settings: &Settings,
    flow: FlowEvents,
) -> DeadlineWorker<Timeouts<Recharge>> {
    DeadlineWorker::new(
        pool,
        Timeouts::new(recharge(settings, Flow::new(flow))),
        WorkerConfig {
            max_attempts: u32::MAX,
            backoff: Backoff {
                first: Duration::from_secs(1),
                max: SWEEP_EVERY,
            },
            ..WorkerConfig::default()
        },
    )
}

pub fn wallet_recharges(
    pool: PgPool,
    bootstrap_servers: &str,
    metrics: &Metrics,
) -> Dispatcher<WalletRecharges> {
    Dispatcher::new(
        pool,
        WalletRecharges::new(bootstrap_servers, metrics),
        DispatcherConfig::default(),
    )
}

pub fn router(money: Arc<Money>) -> Router {
    web::routes(money)
}

pub async fn watch_what_gave_up_every(pool: PgPool, gauges: GaveUpGauges, every: Duration) {
    loop {
        if let Err(failure) = gauges.read(&pool).await {
            tracing::warn!(error = %failure, "Could not read what the automatic recovery gave up");
        }
        sleep(every).await;
    }
}

pub async fn reconcile_every(money: Arc<Money>, gauges: LedgerGauges, every: Duration) {
    loop {
        if let Ok(reconciliation) = money.reconcile().await {
            gauges.reconciled(reconciliation);
        }
        sleep(every).await;
    }
}

pub async fn forget_ended_recharges(
    pool: &PgPool,
    older_than: Duration,
) -> Result<u64, durably_saga::Error> {
    let mut conn = pool.acquire().await?;
    let mut forgotten = 0;
    loop {
        let deleted = forget_ended::<Recharge>(&mut conn, older_than, FORGET_AT_ONCE).await?;
        if deleted == 0 {
            return Ok(forgotten);
        }
        forgotten += deleted;
    }
}

pub async fn forget_ended_recharges_every(pool: PgPool, older_than: Duration, every: Duration) {
    loop {
        match forget_ended_recharges(&pool, older_than).await {
            Ok(0) => {}
            Ok(forgotten) => {
                tracing::info!(
                    forgotten,
                    "Deleted the rows of recharges that ended long ago"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "Could not delete the rows of recharges that ended long ago");
            }
        }
        sleep(every).await;
    }
}
