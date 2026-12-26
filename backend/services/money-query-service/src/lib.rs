pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use tokio::time::sleep;

use jaypay_common::parked::{
    self, COUNT_EVERY, PARKED_RECORDS, PARKED_RECORDS_HELP, ParkedRecords,
};

use jaypay_common::{
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    jobs::{self, Admitted, Every},
    metrics::{Gauge, Metrics},
    server::{self, App},
    workers::{RESTART_AFTER, Workers},
};

use crate::{
    adapter::{
        forgetting::{Forgetting, JOB, Pace, ToldToEnd},
        kafka::{TOPIC, WalletRechargedRecords},
        membership::MembershipService,
        persistence::{PgRegionTotals, TRY_AGAIN_AFTER, migrations},
        web,
    },
    application::{Patience, RegionTotalService, RegionTotalUseCases},
};

pub const NAME: &str = "money-query-service";
pub const GROUP: &str = "money-query-service";
pub const PATIENCE: Patience = Patience {
    give_up_after: Duration::from_secs(15),
    ask_again_after: Duration::from_secs(2),
};

pub const KEEP_HANDLED_RECHARGES: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
pub const FORGET_AFTER_THE_HOUR: Duration = Duration::from_secs(5 * 60);
pub const FORGET_AT_ONCE: u32 = 1000;
pub const FORGET_LEASE: Duration = Duration::from_secs(120);
pub const SCHEDULED_JOBS_HERE: &str = "SCHEDULED_JOBS_HERE";
pub const LOOK_TO_FORGET_EVERY: Duration = Duration::from_secs(60);
pub const FORGETTING: Pace = Pace {
    keep: KEEP_HANDLED_RECHARGES,
    every: Every {
        period: FORGET_EVERY,
        offset: FORGET_AFTER_THE_HOUR,
    },
    at_once: FORGET_AT_ONCE,
    lease: FORGET_LEASE,
};
pub const ADD_WAITING_EVERY: Duration = Duration::from_secs(30);
pub const RECHARGES_WAITING: &str = "jaypay_recharges_waiting_for_address";
pub const RECHARGES_WAITING_HELP: &str = "Recharges that are not in the region total because the address of their member could not be read, and that are tried again";

pub type Totals = RegionTotalService<MembershipService, PgRegionTotals>;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let bootstrap_servers = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let forgets_here = config::switch_on_unless_false(SCHEDULED_JOBS_HERE)?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let client = HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    let totals = Arc::new(totals(
        database.clone(),
        client,
        membership,
        PATIENCE,
        TRY_AGAIN_AFTER,
    ));
    consume_wallet_recharges(
        &bootstrap_servers,
        database.clone(),
        &metrics,
        totals.clone(),
    );
    let workers = Workers::new(&metrics);
    if forgets_here {
        forget_in_the_service(&workers, &database);
    }
    let (waiting, gauge) = (
        totals.clone(),
        metrics.gauge(RECHARGES_WAITING, RECHARGES_WAITING_HELP),
    );
    workers.start("add-waiting-recharges", RESTART_AFTER, move || {
        add_waiting_recharges_every(waiting.clone(), gauge.clone(), ADD_WAITING_EVERY)
    });
    let (parked, gauge) = (
        ParkedRecords::new(database.clone(), GROUP),
        metrics.gauge(PARKED_RECORDS, PARKED_RECORDS_HELP),
    );
    workers.start("count-parked-records", RESTART_AFTER, move || {
        parked::count_every(parked.clone(), gauge.clone(), COUNT_EVERY)
    });
    Ok(serving(totals, metrics, database))
}

pub fn totals(
    database: Database,
    client: HttpClient,
    membership: Url,
    patience: Patience,
    try_again_after: Duration,
) -> Totals {
    RegionTotalService::new(
        MembershipService::new(client, membership),
        PgRegionTotals::new(database, try_again_after),
        patience,
    )
}

pub async fn add_waiting_recharges_every<S: RegionTotalUseCases>(
    totals: Arc<S>,
    waiting: Gauge,
    every: Duration,
) {
    loop {
        match totals.add_waiting().await {
            Ok(round) => {
                waiting.set(round.still_waiting);
            }
            Err(failure) => {
                tracing::warn!(
                    ?failure,
                    "Could not try the recharges that wait for an address"
                );
            }
        }
        sleep(every).await;
    }
}

pub fn consume_wallet_recharges<S: RegionTotalUseCases>(
    bootstrap_servers: &str,
    database: Database,
    metrics: &Metrics,
    totals: Arc<S>,
) -> Consumer {
    Consumer::start(
        Subscription::new(GROUP, TOPIC, bootstrap_servers),
        database,
        metrics,
        WalletRechargedRecords::new(totals),
    )
}

pub fn serving<S: RegionTotalUseCases>(
    totals: Arc<S>,
    metrics: Metrics,
    database: Database,
) -> App {
    let parked = web::parked(
        ParkedRecords::new(database.clone(), GROUP),
        Arc::new(WalletRechargedRecords::new(totals.clone())),
    );
    let scheduled = jobs::routes(
        "/money/query",
        database.pool().clone(),
        forgetting(&database, ToldToEnd::default()),
    );
    App::with_database(
        web::routes(totals).merge(parked).merge(scheduled),
        metrics,
        database,
    )
}

fn instance() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub fn forgetting(database: &Database, told_to_end: ToldToEnd) -> Forgetting {
    Forgetting::new(database.pool().clone(), instance(), FORGETTING, told_to_end)
}

pub fn forget_in_the_service(workers: &Workers, database: &Database) {
    let (pool, forgetting) = (
        database.pool().clone(),
        forgetting(database, ToldToEnd::default()),
    );
    workers.start(JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), forgetting.clone(), LOOK_TO_FORGET_EVERY)
    });
}

pub async fn forget_handled_recharges(metrics: Metrics) -> Result<(), Box<dyn Error>> {
    let database = Database::one_from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let told_to_end = ToldToEnd::default();
    let hears = told_to_end.clone();
    tokio::spawn(async move {
        server::terminated().await;
        hears.tell();
    });
    let admitted = jobs::look(database.pool(), &forgetting(&database, told_to_end)).await?;
    match admitted {
        Admitted::Began(_) | Admitted::GoesOn => {}
        Admitted::Paused => tracing::info!("{JOB} is paused, so nothing was deleted"),
        Admitted::Rests => tracing::info!("{JOB} ran in this slot before, so nothing was deleted"),
    }
    Ok(())
}
