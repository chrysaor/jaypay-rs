pub mod adapter;
pub mod application;
pub mod domain;

use std::{env, error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::{Database, START_WAIT},
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::{Gauge, Metrics},
    server::App,
};
use tokio::time::sleep;

pub use crate::adapter::{keycloak::AccountSettings, vault::VaultSettings};
use crate::{
    adapter::{
        banking::BankingService,
        keycloak::Keycloak,
        members_of_before::{self, PgValidMembers},
        persistence::{PgMembers, migrations},
        vault::{Aes, read_key_within},
        web,
    },
    application::{MembershipService, members_of_before::MembersOfBefore},
    domain::ACCOUNT_CHECK_ATTEMPTS,
};

pub const NAME: &str = "membership-service";
pub const REALM: &str = "customer";
pub const CLIENT_ID: &str = "jaypay-membership-service";
pub const ACCOUNTS_GIVEN_UP: &str = "jaypay_member_accounts_given_up";
pub const ACCOUNTS_GIVEN_UP_HELP: &str = "Members whose sign-up stopped before the sign-in service confirmed the account, and whose check used all its attempts";
pub const ACCOUNT_CHECK_AFTER: Duration = Duration::from_secs(300);
pub const ACCOUNT_CHECK_EVERY: Duration = Duration::from_secs(30);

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

async fn membership_cipher(metrics: &Metrics) -> Result<Aes, Box<dyn Error>> {
    const KEY: &str = "MEMBERSHIP_ENCRYPTION_KEY";
    const ENVIRONMENT: &str = "MEMBERSHIP_KEY_ENVIRONMENT";
    const FIXTURE: &str = "MEMBERSHIP_KEY_FIXTURE";
    const SECRET_NAME: &str = "MEMBERSHIP_KEY_NAME";
    const SECRET_UID: &str = "MEMBERSHIP_KEY_UID";
    let present = |name| env::var_os(name).is_some();
    let vault = present("VAULT_ADDR") || present("VAULT_TOKEN");
    let named = present(SECRET_NAME) || present(SECRET_UID);
    match env::var("MEMBERSHIP_KEY_SOURCE").as_deref() {
        Ok("kubernetes") if !vault && !present(KEY) => Ok(adapter::secret::verified(
            &config::required(ENVIRONMENT)?,
            &config::required(SECRET_NAME)?,
            &config::required(SECRET_UID)?,
            &config::required(FIXTURE)?,
        )
        .await?),
        Ok("aws") if !vault && !named => Ok(Aes::verified(
            &config::required(KEY)?,
            &config::required(ENVIRONMENT)?,
            &config::required(FIXTURE)?,
        )?),
        Ok("vault") | Err(env::VarError::NotPresent)
            if !named && ![KEY, ENVIRONMENT, FIXTURE].into_iter().any(present) =>
        {
            let vault = VaultSettings::from_env()?;
            vault_cipher(&vault, metrics.clone(), REQUEST_TIMEOUT).await
        }
        _ => Err("invalid or conflicting membership key sources".into()),
    }
}

async fn vault_cipher(
    vault: &VaultSettings,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<Aes, Box<dyn Error>> {
    if vault.token.trim().is_empty() {
        return Err("VAULT_TOKEN must not be empty".into());
    }
    let client = HttpClient::new(NAME, metrics, request_timeout)?;
    let key = read_key_within(&client, vault, START_WAIT).await?;
    Ok(Aes::new(&key)?)
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let accounts = AccountSettings::from_env()?;
    let cipher = membership_cipher(&metrics).await?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let memberships = memberships_with_cipher(
        database.clone(),
        accounts,
        cipher,
        metrics.clone(),
        REQUEST_TIMEOUT,
    )?;
    let memberships = Arc::new(memberships);
    let members_of_before = members_of_before(
        database.clone(),
        HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        config::url("SERVICE_BANKING_URL")?,
    );
    tokio::spawn(check_pending_accounts_every(
        memberships.clone(),
        metrics.gauge(ACCOUNTS_GIVEN_UP, ACCOUNTS_GIVEN_UP_HELP),
        ACCOUNT_CHECK_EVERY,
    ));
    Ok(App::with_database(
        router(memberships).merge(members_of_before),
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
    let cipher = vault_cipher(&vault, metrics.clone(), request_timeout).await?;
    memberships_with_cipher(database, accounts, cipher, metrics, request_timeout)
}

pub fn memberships_with_cipher(
    database: Database,
    accounts: AccountSettings,
    cipher: Aes,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<Memberships, Box<dyn Error>> {
    let client = HttpClient::new(NAME, metrics, request_timeout)?;
    Ok(MembershipService::new(
        PgMembers::new(database),
        cipher,
        Keycloak::new(client, accounts),
    ))
}

async fn check_pending_accounts_every(
    memberships: Arc<Memberships>,
    given_up: Gauge,
    every: Duration,
) {
    loop {
        if let Ok(count) = memberships
            .check_pending_accounts(ACCOUNT_CHECK_AFTER, ACCOUNT_CHECK_ATTEMPTS)
            .await
        {
            given_up.set(i64::try_from(count).unwrap_or(i64::MAX));
        }
        sleep(every).await;
    }
}

pub fn members_of_before(database: Database, client: HttpClient, banking: Url) -> Router {
    members_of_before::routes(Arc::new(MembersOfBefore::new(
        PgValidMembers::new(database),
        BankingService::new(client, banking),
    )))
}

pub fn router(memberships: Arc<Memberships>) -> Router {
    web::routes(memberships)
}
