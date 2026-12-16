pub mod adapter;

use std::{error::Error, future::pending, sync::Arc, time::Duration};

use jaypay_common::{
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    outlast_gauges::OutlastGauges,
    parked::{self, COUNT_EVERY, PARKED_RECORDS, PARKED_RECORDS_HELP, ParkedRecords},
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use outlast::deadline::{Backoff, DeadlineWorker, WorkerConfig};
use outlast::outbox::{Dispatcher, DispatcherConfig, Wake};
use outlast::saga::Timeouts;
use sqlx::{PgPool, migrate::Migrator};
use tokio::time::sleep;

use crate::adapter::{
    banking::BankingService,
    entries::{LedgerEntryRecords, TOPIC},
    flow::Flow,
    ledger::Ledger,
    membership::MembershipService,
    money::MoneyService,
    old_top_ups::OldTopUps,
    top_up::{Calls, Facts, INBOX_CONSUMER, TopUp, TopUpTiming},
    web::{self, TopUps},
};

pub const NAME: &str = "wallet-service";
pub const GROUP: &str = "wallet-service";
pub const KEEP_TAKEN_ENTRIES: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
const FORGET_AT_ONCE: u32 = 1000;
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const DEADLINE_ATTEMPTS: u32 = 10;
pub const STEPS_AT_ONCE: usize = 16;
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
pub const COPY_OLD_TOP_UPS_EVERY: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
    pub request_timeout: Duration,
    pub timing: TopUpTiming,
    pub deadline_attempts: u32,
    pub top_ups_open: bool,
    pub copy_old_top_ups_every: Duration,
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
            copy_old_top_ups_every: COPY_OLD_TOP_UPS_EVERY,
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
    consume_ledger_entries(
        &kafka,
        database.clone(),
        &metrics,
        ledger_entries(database.pool().clone(), &settings, flow.clone()),
    );
    Ok(running(metrics, database, &settings, flow)?)
}

pub fn ledger_entries(pool: PgPool, settings: &Settings, flow: FlowEvents) -> LedgerEntryRecords {
    LedgerEntryRecords::new(Facts::new(
        pool,
        TopUp::new(settings.timing),
        Flow::new(flow),
    ))
}

pub fn consume_ledger_entries(
    bootstrap_servers: &str,
    database: Database,
    metrics: &Metrics,
    records: LedgerEntryRecords,
) -> Consumer {
    Consumer::start(
        Subscription::new(GROUP, TOPIC, bootstrap_servers),
        database,
        metrics,
        records,
    )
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
    let forgotten = pool.clone();
    workers.start("forget-taken-entries", RESTART_AFTER, move || {
        forget_taken_entries_every(forgotten.clone(), KEEP_TAKEN_ENTRIES, FORGET_EVERY)
    });
    let (parked, gauge) = (
        ParkedRecords::new(database.clone(), GROUP),
        metrics.gauge(PARKED_RECORDS, PARKED_RECORDS_HELP),
    );
    workers.start("count-parked-records", RESTART_AFTER, move || {
        parked::count_every(parked.clone(), gauge.clone(), COUNT_EVERY)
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
    let old = old_top_ups(database.pool().clone(), settings, metrics.clone())?;
    let every = settings.copy_old_top_ups_every;
    workers.start("copy-old-top-ups", RESTART_AFTER, move || {
        old.clone().copy_every(every)
    });
    serving(metrics, database, settings, flow, Some(wake))
}

pub fn old_top_ups(
    pool: PgPool,
    settings: &Settings,
    metrics: Metrics,
) -> Result<OldTopUps, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    Ok(OldTopUps::new(
        pool,
        MoneyService::new(client, settings.money.clone()),
    ))
}

pub fn serving(
    metrics: Metrics,
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    steps: Option<Wake>,
) -> Result<App, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), settings.request_timeout)?;
    let parked = web::parked(
        ParkedRecords::new(database.clone(), GROUP),
        Arc::new(ledger_entries(
            database.pool().clone(),
            settings,
            flow.clone(),
        )),
    );
    let top_ups = TopUps {
        open: settings.top_ups_open,
        pool: database.pool().clone(),
        saga: TopUp::new(settings.timing),
        flow: Flow::new(flow),
        steps,
        banking: BankingService::new(client.clone(), settings.banking.clone()),
        old: OldTopUps::new(
            database.pool().clone(),
            MoneyService::new(client, settings.money.clone()),
        ),
    };
    Ok(App::with_database(
        web::routes(Arc::new(top_ups)).merge(parked),
        metrics,
        database,
    ))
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

pub async fn forget_taken_entries(pool: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    let mut forgotten = 0;
    loop {
        let deleted =
            outlast::inbox::forget(pool, INBOX_CONSUMER, older_than, FORGET_AT_ONCE).await?;
        if deleted == 0 {
            return Ok(forgotten);
        }
        forgotten += deleted;
    }
}

pub async fn forget_taken_entries_every(pool: PgPool, older_than: Duration, every: Duration) {
    loop {
        match forget_taken_entries(&pool, older_than).await {
            Ok(0) => {}
            Ok(forgotten) => {
                tracing::info!(
                    forgotten,
                    "Deleted the records of entries of the ledger taken long ago"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "Could not delete the records of entries of the ledger taken long ago");
            }
        }
        sleep(every).await;
    }
}
