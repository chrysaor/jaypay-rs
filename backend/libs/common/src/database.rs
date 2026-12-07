use std::{
    error::Error,
    io::{self, ErrorKind},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use sqlx::{
    Connection, PgConnection, PgPool, Postgres,
    migrate::{MigrateError, Migrator},
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use tracing::{info, warn};

use crate::{config, metrics::Metrics};

pub const POOL_SIZE: u32 = 3;
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
pub const START_WAIT: Duration = Duration::from_secs(120);
const START_RETRY: Duration = Duration::from_secs(1);
const START_ATTEMPT: Duration = Duration::from_secs(2);
const SILENT: &str = "no answer to the connection within 2 seconds";
pub const ID_BLOCK: i64 = 50;
const FIRST_ID: i64 = 1;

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
        Self::connect_within(url, password, metrics, START_WAIT).await
    }

    pub async fn connect_within(
        url: &str,
        password: Option<&str>,
        metrics: &Metrics,
        wait: Duration,
    ) -> Result<Self, sqlx::Error> {
        let mut options: PgConnectOptions = url.parse()?;
        if let Some(password) = password {
            options = options.password(password);
        }
        answering(&options, wait).await?;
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

async fn answering(options: &PgConnectOptions, wait: Duration) -> Result<(), sqlx::Error> {
    let started = Instant::now();
    loop {
        match timeout(START_ATTEMPT, PgConnection::connect_with(options)).await {
            Ok(Ok(connection)) => {
                if started.elapsed() >= START_RETRY {
                    info!(
                        waited_ms =
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                        "The database answers"
                    );
                }
                return connection.close().await;
            }
            Ok(Err(sqlx::Error::Io(failure)))
                if failure.kind() != ErrorKind::InvalidData && started.elapsed() < wait =>
            {
                warn!(%failure, "The database does not answer yet, trying again");
                sleep(START_RETRY).await;
            }
            Ok(Err(failure)) => return Err(failure),
            Err(_) if started.elapsed() < wait => {
                warn!(
                    failure = SILENT,
                    "The database does not answer yet, trying again"
                );
            }
            Err(_) => return Err(sqlx::Error::Io(io::Error::new(ErrorKind::TimedOut, SILENT))),
        }
    }
}

#[derive(Clone, Copy)]
struct IdBlock {
    next: i64,
    last: i64,
}

impl IdBlock {
    fn ending_at(last: i64) -> Self {
        Self {
            next: last - (ID_BLOCK - 1),
            last,
        }
    }
}

pub struct HibernateIds {
    sequence: &'static str,
    block: Mutex<Option<IdBlock>>,
}

impl HibernateIds {
    pub fn of(sequence: &'static str) -> Self {
        Self {
            sequence,
            block: Mutex::new(None),
        }
    }

    pub async fn next(&self, database: &Database) -> Result<i64, sqlx::Error> {
        let mut held = self.block.lock().await;
        let block = match *held {
            Some(block) if block.next <= block.last => block,
            Some(_) => IdBlock::ending_at(self.next_value(database).await?),
            None => match self.next_value(database).await? {
                FIRST_ID => IdBlock {
                    next: FIRST_ID,
                    last: self.next_value(database).await?,
                },
                last => IdBlock::ending_at(last),
            },
        };
        *held = Some(IdBlock {
            next: block.next + 1,
            ..block
        });
        Ok(block.next)
    }

    async fn next_value(&self, database: &Database) -> Result<i64, sqlx::Error> {
        let mut connection = database.acquire().await?;
        sqlx::query_scalar("SELECT nextval($1::regclass)")
            .bind(self.sequence)
            .fetch_one(&mut *connection)
            .await
    }
}
