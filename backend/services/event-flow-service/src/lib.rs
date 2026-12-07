pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    consumer::Consumer,
    database::Database,
    flow,
    metrics::Metrics,
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use tokio::time::sleep;

use crate::{
    adapter::{
        kafka::FlowStepRecords,
        persistence::{PgFlows, migrations},
        web,
    },
    application::{FlowService, FlowUseCases},
};

pub const NAME: &str = "event-flow-service";
pub const GROUP: &str = "event-flow-service";
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);

pub type Flows = FlowService<PgFlows>;

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let bootstrap_servers = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let flows = Arc::new(flows(database.clone(), RETENTION));
    consume(
        &bootstrap_servers,
        database.clone(),
        &metrics,
        flows.clone(),
    );
    let forgetting = flows.clone();
    Workers::new(&metrics).start("forget-ended-flows", RESTART_AFTER, move || {
        forget_every(forgetting.clone(), FORGET_EVERY)
    });
    Ok(App::with_database(router(flows), metrics, database))
}

pub fn flows(database: Database, retention: Duration) -> Flows {
    FlowService::new(PgFlows::new(database), retention)
}

pub fn consume<S: FlowUseCases>(
    bootstrap_servers: &str,
    database: Database,
    metrics: &Metrics,
    flows: Arc<S>,
) -> Consumer {
    flow::consume_steps(
        GROUP,
        bootstrap_servers,
        database,
        metrics,
        FlowStepRecords::new(flows),
    )
}

pub fn router<S: FlowUseCases>(flows: Arc<S>) -> Router {
    web::routes(flows)
}

async fn forget_every<S: FlowUseCases>(flows: Arc<S>, every: Duration) {
    loop {
        let _ = flows.forget_old_flows().await;
        sleep(every).await;
    }
}
