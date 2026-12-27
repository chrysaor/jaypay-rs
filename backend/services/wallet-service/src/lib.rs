pub mod adapter;
pub mod domain;

use std::{error::Error, future::pending, sync::Arc, time::Duration};

use jaypay_common::{
    approval::Tiers,
    approval_book::{ApprovalBook, ApprovalGauges, Approvals, HttpAloneBook},
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    jobs,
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
    ledger_findings::LedgerFindings,
    ledger_pass::{self, LOOK_FOR_THE_PASS_EVERY, LedgerPass, PassGauges, PassTiming},
    membership::MembershipService,
    money::MoneyService,
    reviews::{ReviewCarry, ReviewGauges, Reviews},
    staff_routes::{ReviewApprovals, Staff},
    top_up::{Calls, Facts, INBOX_CONSUMER, STEPS_CONSUMER, TopUp, TopUpTiming},
    web::{self, TopUps},
};

pub const NAME: &str = "wallet-service";
pub const GROUP: &str = "wallet-service";
pub const KEEP_HANDLED_MESSAGES: Duration = Duration::from_secs(14 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
const FORGET_AT_ONCE: u32 = 1000;
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const DEADLINE_ATTEMPTS: u32 = 10;
pub const STEPS_AT_ONCE: usize = 16;
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
pub const LOOK_FOR_UNOWNED_TOP_UPS_EVERY: Duration = Duration::from_secs(5 * 60);
pub const APPROVAL_WAITS_AT_MOST_SECONDS: u32 = 7 * 24 * 60 * 60;

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
    pub request_timeout: Duration,
    pub timing: TopUpTiming,
    pub deadline_attempts: u32,
    pub approval: Tiers,
    pub approval_waits_at_most: Duration,
    pub ledger_pass: PassTiming,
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
            ledger_pass: PassTiming::default(),
            approval: config::approval_tiers()?,
            approval_waits_at_most: Duration::from_secs(u64::from(config::count_or(
                "APPROVAL_WAITS_AT_MOST_SECONDS",
                APPROVAL_WAITS_AT_MOST_SECONDS,
            )?)),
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
        several_steps_at_once(),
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
    workers.start("forget-handled-messages", RESTART_AFTER, move || {
        forget_handled_messages_every(forgotten.clone(), KEEP_HANDLED_MESSAGES, FORGET_EVERY)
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
    let staff = staff(database.pool().clone(), settings, &metrics)?;
    let (gauges, watched) = (ReviewGauges::new(&metrics), database.pool().clone());
    workers.start("watch-top-up-reviews", RESTART_AFTER, move || {
        watch_top_up_reviews_every(watched.clone(), gauges.clone(), WATCH_EVERY)
    });
    let reviews = staff.reviews.clone();
    workers.start("look-for-unowned-top-ups", RESTART_AFTER, move || {
        look_for_unowned_top_ups_every(reviews.clone(), LOOK_FOR_UNOWNED_TOP_UPS_EVERY)
    });
    let approvals = staff.approvals.clone();
    workers.start("approvals", RESTART_AFTER, move || {
        approvals_every(approvals.clone(), SWEEP_EVERY)
    });
    let checked = PassGauges::new(&metrics, settings.timing, settings.ledger_pass);
    let watched = database.pool().clone();
    workers.start(
        "watch-the-check-against-the-ledger",
        RESTART_AFTER,
        move || {
            checked
                .clone()
                .read_every(watched.clone(), LOOK_FOR_THE_PASS_EVERY)
        },
    );
    served(metrics, database, settings, flow, Some(wake), staff)
}

pub fn staff(
    pool: PgPool,
    settings: &Settings,
    metrics: &Metrics,
) -> Result<Staff, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), settings.request_timeout)?;
    let reviews = Arc::new(Reviews::new(
        pool.clone(),
        Ledger::new(client.clone(), settings.money.clone()),
        BankingService::new(client.clone(), settings.banking.clone()),
        MoneyService::new(client.clone(), settings.money.clone()),
    ));
    let findings = LedgerFindings::new(pool.clone());
    let approvals: Arc<ReviewApprovals> = Arc::new(Approvals {
        book: ApprovalBook::new(pool),
        carry: Arc::new(ReviewCarry {
            reviews: reviews.clone(),
        }),
        gauges: ApprovalGauges::new(metrics),
        waits_at_most: settings.approval_waits_at_most,
    });
    Ok(Staff {
        reviews,
        findings,
        approvals,
        tiers: settings.approval,
        alone: HttpAloneBook::new(client, settings.money.clone()),
    })
}

fn instance() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub async fn jobs(metrics: Metrics) -> Result<Database, Box<dyn Error>> {
    let money = config::url("SERVICE_MONEY_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    check_the_top_ups(
        &metrics,
        database.pool().clone(),
        money,
        PassTiming::default(),
    )?;
    Ok(database)
}

pub fn check_the_top_ups(
    metrics: &Metrics,
    pool: PgPool,
    money: Url,
    timing: PassTiming,
) -> Result<(), reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    let pass = LedgerPass::new(pool.clone(), Ledger::new(client, money), instance(), timing);
    Workers::new(metrics).start(ledger_pass::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), pass.clone(), LOOK_FOR_THE_PASS_EVERY)
    });
    Ok(())
}

pub fn ledger_pass(
    pool: PgPool,
    settings: &Settings,
    metrics: &Metrics,
    instance: String,
) -> Result<LedgerPass, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), settings.request_timeout)?;
    Ok(LedgerPass::new(
        pool,
        Ledger::new(client, settings.money.clone()),
        instance,
        settings.ledger_pass,
    ))
}

pub fn serving(
    metrics: Metrics,
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    steps: Option<Wake>,
) -> Result<App, reqwest::Error> {
    let staff = staff(database.pool().clone(), settings, &metrics)?;
    served(metrics, database, settings, flow, steps, staff)
}

fn served(
    metrics: Metrics,
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    steps: Option<Wake>,
    staff: Staff,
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
    let checked = LedgerPass::new(
        database.pool().clone(),
        Ledger::new(client.clone(), settings.money.clone()),
        instance(),
        settings.ledger_pass,
    );
    let top_ups = TopUps {
        pool: database.pool().clone(),
        saga: TopUp::new(settings.timing),
        flow: Flow::new(flow),
        steps,
        banking: BankingService::new(client.clone(), settings.banking.clone()),
        money: MoneyService::new(client, settings.money.clone()),
    };
    Ok(App::with_database(
        web::routes(Arc::new(top_ups))
            .merge(parked)
            .merge(jaypay_common::approval_book::routes(
                "/wallet",
                staff.approvals.clone(),
            ))
            .merge(jaypay_common::jobs::routes(
                "/wallet",
                database.pool().clone(),
                checked,
            ))
            .merge(web::staff(Arc::new(staff))),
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

fn several_steps_at_once() -> DispatcherConfig {
    let mut config = DispatcherConfig::default();
    config.concurrency = STEPS_AT_ONCE;
    config
}

fn deadlines_of(settings: &Settings) -> WorkerConfig {
    let mut config = WorkerConfig::default();
    config.max_attempts = settings.deadline_attempts;
    config.backoff = Backoff::new(Duration::from_secs(1), SWEEP_EVERY);
    config
}

pub fn top_up_deadlines(pool: PgPool, settings: &Settings) -> DeadlineWorker<Timeouts<TopUp>> {
    DeadlineWorker::new(
        pool,
        Timeouts::new(TopUp::new(settings.timing)),
        deadlines_of(settings),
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

pub async fn watch_top_up_reviews_every(pool: PgPool, gauges: ReviewGauges, every: Duration) {
    loop {
        if let Err(failure) = gauges.read(&pool).await {
            tracing::warn!(error = %failure, "Could not count the top-ups that wait for a person");
        }
        sleep(every).await;
    }
}

pub async fn look_for_unowned_top_ups_every(reviews: Arc<Reviews>, every: Duration) {
    loop {
        if let Err(refused) = reviews.look_for_owners().await {
            tracing::warn!(
                ?refused,
                "Could not look for top-ups the ledger refused whose charge moved money"
            );
        }
        sleep(every).await;
    }
}

async fn approvals_every(approvals: Arc<ReviewApprovals>, every: Duration) {
    loop {
        if let Err(error) = approvals.sweep().await {
            tracing::warn!(%error, "Could not sweep the actions of staff that wait for approval");
        }
        sleep(every).await;
    }
}

pub async fn forget_handled_messages(
    pool: &PgPool,
    older_than: Duration,
) -> Result<u64, sqlx::Error> {
    let mut forgotten = 0;
    for consumer in [INBOX_CONSUMER, STEPS_CONSUMER] {
        loop {
            let deleted =
                outlast::inbox::forget(pool, consumer, older_than, FORGET_AT_ONCE).await?;
            if deleted == 0 {
                break;
            }
            forgotten += deleted;
        }
    }
    Ok(forgotten)
}

pub async fn forget_handled_messages_every(pool: PgPool, older_than: Duration, every: Duration) {
    loop {
        match forget_handled_messages(&pool, older_than).await {
            Ok(0) => {}
            Ok(forgotten) => {
                tracing::info!(
                    forgotten,
                    "Deleted the records of messages handled long ago"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "Could not delete the records of messages handled long ago");
            }
        }
        sleep(every).await;
    }
}
