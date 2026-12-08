pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use sqlx::PgPool;
use tokio::time::sleep;

use jaypay_common::parked::{
    self, COUNT_EVERY, PARKED_RECORDS, PARKED_RECORDS_HELP, ParkedRecords,
};

use jaypay_common::{
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::{Gauge, Metrics},
    server::App,
    workers::{RESTART_AFTER, Workers},
};

use crate::{
    adapter::{
        kafka::{TOPIC, WalletRechargedRecords},
        membership::MembershipService,
        persistence::{INBOX_CONSUMER, PgRegionTotals, TRY_AGAIN_AFTER, migrations},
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
const FORGET_AT_ONCE: u32 = 1000;
pub const ADD_WAITING_EVERY: Duration = Duration::from_secs(30);
pub const PARKED_PATH: &str = "/money/query/parked-records";
pub const RECHARGES_WAITING: &str = "jaypay_recharges_waiting_for_address";
pub const RECHARGES_WAITING_HELP: &str = "Recharges that are not in the region total because the address of their member could not be read, and that are tried again";

pub type Totals = RegionTotalService<MembershipService, PgRegionTotals>;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let bootstrap_servers = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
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
    let pool = database.pool().clone();
    let workers = Workers::new(&metrics);
    workers.start("forget-handled-recharges", RESTART_AFTER, move || {
        forget_handled_recharges_every(pool.clone(), KEEP_HANDLED_RECHARGES, FORGET_EVERY)
    });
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
    let parked = parked::routes(
        PARKED_PATH,
        ParkedRecords::new(database.clone(), GROUP),
        Arc::new(WalletRechargedRecords::new(totals.clone())),
    );
    App::with_database(web::routes(totals).merge(parked), metrics, database)
}

pub async fn forget_handled_recharges(
    pool: &PgPool,
    older_than: Duration,
) -> Result<u64, sqlx::Error> {
    let mut forgotten = 0;
    loop {
        let deleted =
            durably::inbox::forget(pool, INBOX_CONSUMER, older_than, FORGET_AT_ONCE).await?;
        if deleted == 0 {
            return Ok(forgotten);
        }
        forgotten += deleted;
    }
}

pub async fn forget_handled_recharges_every(pool: PgPool, older_than: Duration, every: Duration) {
    loop {
        match forget_handled_recharges(&pool, older_than).await {
            Ok(0) => {}
            Ok(forgotten) => {
                tracing::info!(
                    forgotten,
                    "Deleted the records of recharges handled long ago"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "Could not delete the records of recharges handled long ago");
            }
        }
        sleep(every).await;
    }
}
