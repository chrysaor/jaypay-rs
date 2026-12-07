pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use sqlx::PgPool;
use tokio::time::sleep;

use jaypay_common::{
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
    workers::{RESTART_AFTER, Workers},
};

use crate::{
    adapter::{
        kafka::{TOPIC, WalletRechargedRecords},
        membership::MembershipService,
        persistence::{INBOX_CONSUMER, PgRegionTotals, migrations},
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

pub type Totals = RegionTotalService<MembershipService, PgRegionTotals>;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let bootstrap_servers = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let client = HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    let totals = Arc::new(totals(database.clone(), client, membership, PATIENCE));
    consume_wallet_recharges(
        &bootstrap_servers,
        database.clone(),
        &metrics,
        totals.clone(),
    );
    let pool = database.pool().clone();
    Workers::new(&metrics).start("forget-handled-recharges", RESTART_AFTER, move || {
        forget_handled_recharges_every(pool.clone(), KEEP_HANDLED_RECHARGES, FORGET_EVERY)
    });
    Ok(serving(totals, metrics, database))
}

pub fn totals(
    database: Database,
    client: HttpClient,
    membership: Url,
    patience: Patience,
) -> Totals {
    RegionTotalService::new(
        MembershipService::new(client, membership),
        PgRegionTotals::new(database),
        patience,
    )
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
    App::with_database(web::routes(totals), metrics, database)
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
