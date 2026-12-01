pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use jaypay_common::{
    config,
    consumer::{Consumer, Subscription},
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
};

use crate::{
    adapter::{
        kafka::{TOPIC, WalletRechargedRecords},
        membership::MembershipService,
        persistence::{PgRegionTotals, migrations},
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

pub type Totals = RegionTotalService<MembershipService, PgRegionTotals>;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let bootstrap_servers = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let client = HttpClient::new(metrics.clone(), REQUEST_TIMEOUT)?;
    let totals = Arc::new(totals(database.clone(), client, membership, PATIENCE));
    consume_wallet_recharges(&bootstrap_servers, database.clone(), totals.clone());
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
    totals: Arc<S>,
) -> Consumer {
    Consumer::start(
        Subscription::new(GROUP, TOPIC, bootstrap_servers),
        database,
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
