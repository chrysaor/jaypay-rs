use std::{
    error::Error,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use sqlx::{
    PgPool, Postgres,
    migrate::{MigrateError, Migrator},
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::time::timeout;

use crate::{config, metrics::Metrics};

pub const POOL_SIZE: u32 = 3;
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct Database {
    pool: PgPool,
    pending: Arc<AtomicI64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolUsage {
    pub active: i64,
    pub idle: i64,
    pub pending: i64,
    pub max: i64,
}

impl Database {
    pub async fn from_env(metrics: &Metrics) -> Result<Self, Box<dyn Error>> {
        let url = config::required("DATABASE_URL")?;
        let password = config::required("DATABASE_PASSWORD")?;
        Ok(Self::connect(&url, Some(&password), metrics).await?)
    }

    pub async fn connect(
        url: &str,
        password: Option<&str>,
        metrics: &Metrics,
    ) -> Result<Self, sqlx::Error> {
        let mut options: PgConnectOptions = url.parse()?;
        if let Some(password) = password {
            options = options.password(password);
        }
        let pool = PgPoolOptions::new()
            .max_connections(POOL_SIZE)
            .connect_with(options)
            .await?;
        let database = Self {
            pool,
            pending: Arc::default(),
        };
        metrics.watch(&database);
        Ok(database)
    }

    pub async fn migrate(&self, mut migrator: Migrator) -> Result<(), MigrateError> {
        migrator.set_ignore_missing(true);
        migrator.run(&self.pool).await
    }

    pub async fn acquire(&self) -> Result<PoolConnection<Postgres>, sqlx::Error> {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let connection = self.pool.acquire().await;
        self.pending.fetch_sub(1, Ordering::Relaxed);
        connection
    }

    pub async fn is_up(&self) -> bool {
        matches!(
            timeout(HEALTH_TIMEOUT, sqlx::query("SELECT 1").execute(&self.pool)).await,
            Ok(Ok(_))
        )
    }

    pub fn usage(&self) -> PoolUsage {
        let open = i64::from(self.pool.size());
        let idle = i64::try_from(self.pool.num_idle()).unwrap_or(i64::MAX);
        PoolUsage {
            active: open - idle,
            idle,
            pending: self.pending.load(Ordering::Relaxed),
            max: i64::from(POOL_SIZE),
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}
