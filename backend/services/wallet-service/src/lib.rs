use std::error::Error;

use axum::Router;
use jaypay_common::{database::Database, metrics::Metrics, server::App};
use sqlx::migrate::Migrator;

pub const NAME: &str = "wallet-service";

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    Ok(serving(metrics, database))
}

pub fn serving(metrics: Metrics, database: Database) -> App {
    App::with_database(Router::new(), metrics, database)
}
