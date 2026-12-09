use std::{
    cell::Cell,
    error::Error,
    io::{self, ErrorKind},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use prometheus_client::metrics::{
    counter::Counter,
    histogram::{Histogram, exponential_buckets},
};
use sqlx::{
    Connection, PgConnection, PgPool, Postgres, Transaction,
    migrate::{MigrateError, Migrator},
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use tracing::{info, warn};

use crate::{
    config::{self, ConfigError},
    metrics::Metrics,
};

pub const POOL_SIZE: u32 = 10;
pub const POOL_WAIT: Duration = Duration::from_secs(3);
const POOL_WAIT_MS: u32 = 3000;
pub const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_WAIT_MS: u32 = 1000;
pub const IDLE_TRANSACTION: Duration = Duration::from_secs(10);
const IDLE_TRANSACTION_MS: u32 = 10_000;
const LOCK_NOT_GIVEN: &str = "55P03";
const DEADLOCK: &str = "40P01";
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
pub const START_WAIT: Duration = Duration::from_secs(120);
const START_RETRY: Duration = Duration::from_secs(1);
const START_ATTEMPT: Duration = Duration::from_secs(2);
const SILENT: &str = "no answer to the connection within 2 seconds";
pub const ID_BLOCK: i64 = 50;
const FIRST_ID: i64 = 1;

static TIMEOUTS: LazyLock<Counter> = LazyLock::new(Counter::default);
static LOCK_TIMEOUTS: LazyLock<Counter> = LazyLock::new(Counter::default);
static DEADLOCKS: LazyLock<Counter> = LazyLock::new(Counter::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    Pool,
    Record,
}

struct Asked {
    database: Option<Database>,
    busy: Cell<Option<Busy>>,
}

tokio::task_local! {
    static ASKED: Asked;
}

pub fn noted(failure: &sqlx::Error) {
    match failure {
        sqlx::Error::PoolTimedOut => {
            TIMEOUTS.inc();
            let _ = ASKED.try_with(|asked| {
                if asked.database.as_ref().is_some_and(Database::full) {
                    asked.busy.set(Some(Busy::Pool));
                }
            });
        }
        sqlx::Error::Database(refused) => {
            let counter = match refused.code().as_deref() {
                Some(LOCK_NOT_GIVEN) => &LOCK_TIMEOUTS,
                Some(DEADLOCK) => &DEADLOCKS,
                _ => return,
            };
            counter.inc();
            let _ = ASKED.try_with(|asked| asked.busy.set(Some(Busy::Record)));
        }
        _ => {}
    }
}

pub(crate) fn timeouts() -> Counter {
    TIMEOUTS.clone()
}

pub(crate) fn lock_timeouts() -> Counter {
    LOCK_TIMEOUTS.clone()
}

pub(crate) fn deadlocks() -> Counter {
    DEADLOCKS.clone()
}

pub(crate) async fn telling_busy<F: Future>(
    database: Option<Database>,
    work: F,
) -> (F::Output, Option<Busy>) {
    let asked = Asked {
        database,
        busy: Cell::new(None),
    };
    ASKED
        .scope(asked, async {
            let done = work.await;
            (done, ASKED.with(|asked| asked.busy.get()))
        })
        .await
}

pub async fn on_a_task_of_its_own<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let database = ASKED
        .try_with(|asked| asked.database.clone())
        .ok()
        .flatten();
    let (done, busy) = tokio::spawn(telling_busy(database, work)).await?;
    if let Some(busy) = busy {
        let _ = ASKED.try_with(|asked| asked.busy.set(Some(busy)));
    }
    Ok(done)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pool {
    pub size: u32,
    pub wait: Duration,
    pub lock_wait: Duration,
    pub idle_transaction: Duration,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            size: POOL_SIZE,
            wait: POOL_WAIT,
            lock_wait: LOCK_WAIT,
            idle_transaction: IDLE_TRANSACTION,
        }
    }
}

impl Pool {
    pub fn from_env() -> Result<Self, ConfigError> {
        Ok(Self {
            size: config::count_or("DATABASE_POOL_SIZE", POOL_SIZE)?,
            wait: Duration::from_millis(u64::from(config::count_or(
                "DATABASE_POOL_WAIT_MS",
                POOL_WAIT_MS,
            )?)),
            lock_wait: Duration::from_millis(u64::from(config::count_or(
                "DATABASE_LOCK_WAIT_MS",
                LOCK_WAIT_MS,
            )?)),
            idle_transaction: Duration::from_millis(u64::from(config::count_or(
                "DATABASE_IDLE_TRANSACTION_MS",
                IDLE_TRANSACTION_MS,
            )?)),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Database {
    pool: PgPool,
    pending: Arc<AtomicI64>,
    size: u32,
    waits: Histogram,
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
        let pool = Pool::from_env()?;
        Ok(Self::connect_sized(&url, Some(&password), metrics, START_WAIT, pool).await?)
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
        Self::connect_sized(url, password, metrics, wait, Pool::default()).await
    }

    pub async fn connect_sized(
        url: &str,
        password: Option<&str>,
        metrics: &Metrics,
        wait: Duration,
        sized: Pool,
    ) -> Result<Self, sqlx::Error> {
        let mut options: PgConnectOptions = url.parse()?;
        if let Some(password) = password {
            options = options.password(password);
        }
        answering(&options, wait).await?;
        let options = options.options([
            ("lock_timeout", sized.lock_wait.as_millis()),
            (
                "idle_in_transaction_session_timeout",
                sized.idle_transaction.as_millis(),
            ),
        ]);
        let pool = PgPoolOptions::new()
            .max_connections(sized.size)
            .acquire_timeout(sized.wait)
            .connect_with(options)
            .await?;
        let database = Self {
            pool,
            pending: Arc::default(),
            size: sized.size,
            waits: Histogram::new(exponential_buckets(0.001, 2.0, 14)),
        };
        metrics.watch(&database);
        Ok(database)
    }

    pub async fn migrate(&self, mut migrator: Migrator) -> Result<(), MigrateError> {
        migrator.set_ignore_missing(true);
        let mut connection = self.pool.acquire().await?;
        sqlx::query("SET lock_timeout = 0")
            .execute(&mut *connection)
            .await?;
        let migrated = migrator.run(&mut *connection).await;
        connection.close().await?;
        migrated
    }

    pub async fn acquire(&self) -> Result<PoolConnection<Postgres>, sqlx::Error> {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let connection = self.pool.acquire().await;
        self.waits.observe(started.elapsed().as_secs_f64());
        self.pending.fetch_sub(1, Ordering::Relaxed);
        connection
    }

    pub async fn begin(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let transaction = self.pool.begin().await;
        self.waits.observe(started.elapsed().as_secs_f64());
        self.pending.fetch_sub(1, Ordering::Relaxed);
        transaction
    }

    pub(crate) fn waits(&self) -> Histogram {
        self.waits.clone()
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
            max: i64::from(self.size),
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    fn full(&self) -> bool {
        self.pool.size() >= self.size && self.pool.num_idle() == 0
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
