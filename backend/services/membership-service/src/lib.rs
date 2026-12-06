pub mod adapter;
pub mod application;
pub mod domain;

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::{Database, START_WAIT},
    http_client::{HttpClient, REQUEST_TIMEOUT},
    metrics::Metrics,
    server::App,
};

pub use crate::adapter::{keycloak::AccountSettings, vault::VaultSettings};
use crate::{
    adapter::{
        keycloak::Keycloak,
        persistence::{PgMembers, migrations},
        vault::{Aes, read_key_within},
        web,
    },
    application::MembershipService,
};

pub const NAME: &str = "membership-service";
pub const REALM: &str = "customer";
pub const CLIENT_ID: &str = "jaypay-membership-service";

pub type Memberships = MembershipService<PgMembers, Aes, Keycloak>;

impl AccountSettings {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            url: config::url("CUSTOMER_ACCOUNTS_URL")?,
            realm: config::required("CUSTOMER_ACCOUNTS_REALM").unwrap_or_else(|_| REALM.to_owned()),
            client_id: config::required("CUSTOMER_ACCOUNTS_CLIENT_ID")
                .unwrap_or_else(|_| CLIENT_ID.to_owned()),
            client_secret: config::required("CUSTOMER_ACCOUNTS_CLIENT_SECRET")?,
        })
    }
}

impl VaultSettings {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            addr: config::url("VAULT_ADDR")?,
            token: config::required("VAULT_TOKEN")?,
        })
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let accounts = AccountSettings::from_env()?;
    let vault = VaultSettings::from_env()?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let memberships = memberships(
        database.clone(),
        accounts,
        vault,
        metrics.clone(),
        REQUEST_TIMEOUT,
    )
    .await?;
    Ok(App::with_database(
        router(Arc::new(memberships)),
        metrics,
        database,
    ))
}

pub async fn memberships(
    database: Database,
    accounts: AccountSettings,
    vault: VaultSettings,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<Memberships, Box<dyn Error>> {
    let client = HttpClient::new(NAME, metrics, request_timeout)?;
    let key = read_key_within(&client, &vault, START_WAIT).await?;
    Ok(MembershipService::new(
        PgMembers::new(database),
        Aes::new(&key)?,
        Keycloak::new(client, accounts),
    ))
}

pub fn router(memberships: Arc<Memberships>) -> Router {
    web::routes(memberships)
}
