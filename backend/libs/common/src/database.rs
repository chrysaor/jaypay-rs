use std::{
    cell::Cell,
    error::Error,
    io::{self, ErrorKind},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use prometheus_client::{
    encoding::EncodeLabelSet,
    metrics::{
        counter::Counter,
        family::Family,
        gauge::Gauge,
        histogram::{Histogram, exponential_buckets},
    },
};
use sqlx::{
    Connection, PgConnection, PgPool, Postgres, Transaction,
    migrate::{Migrate, MigrateError, Migrator},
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
    work,
};

#[derive(Debug)]
pub enum NotMigrated {
    OlderThan { since: i64, newest: i64 },
    Failed(MigrateError),
}

impl std::fmt::Display for NotMigrated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OlderThan { since, newest } => write!(
                f,
                "the database holds migrations up to {newest} and not migration {since}"
            ),
            Self::Failed(failed) => failed.fmt(f),
        }
    }
}

impl Error for NotMigrated {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OlderThan { .. } => None,
            Self::Failed(failed) => Some(failed),
        }
    }
}

impl From<MigrateError> for NotMigrated {
    fn from(failed: MigrateError) -> Self {
        Self::Failed(failed)
    }
}

async fn older_than(
    connection: &mut PgConnection,
    migrator: &Migrator,
    since: i64,
) -> Result<Option<i64>, MigrateError> {
    waits_without_a_limit(connection).await?;
    connection.lock().await?;
    connection
        .ensure_migrations_table(&migrator.table_name)
        .await?;
    let applied = connection
        .list_applied_migrations(&migrator.table_name)
        .await?;
    if applied.iter().any(|migration| migration.version == since) {
        return Ok(None);
    }
    Ok(applied.iter().map(|migration| migration.version).max())
}

async fn waits_without_a_limit(connection: &mut PgConnection) -> Result<(), MigrateError> {
    for limit in ["lock_timeout", "statement_timeout", "transaction_timeout"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("SET {limit} = 0")))
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

async fn migrated_on(
    connection: &mut PgConnection,
    mut migrator: Migrator,
) -> Result<(), MigrateError> {
    migrator.set_ignore_missing(true);
    waits_without_a_limit(connection).await?;
    migrator.run(connection).await
}

pub const POOL_SIZE: u32 = 10;
pub const POOL_SIZE_AT_LEAST: u32 = 2;
pub const POOL_WAIT: Duration = Duration::from_secs(3);
const POOL_WAIT_MS: u32 = 3000;
pub const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_WAIT_MS: u32 = 1000;
pub const IDLE_TRANSACTION: Duration = Duration::from_secs(10);
const IDLE_TRANSACTION_MS: u32 = 10_000;
pub const STATEMENT: Duration = Duration::from_secs(10);
const STATEMENT_MS: u32 = 10_000;
pub const TRANSACTION: Duration = Duration::from_secs(5 * 60);
const TRANSACTION_MS: u32 = 300_000;
pub const MEASURED_EVERY: Duration = Duration::from_secs(15);
pub const QUEUE_TABLES: [&str; 3] = ["outlast_outbox", "outlast_deadline", "outlast_inbox"];
const STATEMENT_ENDED: &str = "57014";
const TRANSACTION_ENDED: &str = "25P04";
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
static STATEMENT_TIMEOUTS: LazyLock<Counter> = LazyLock::new(Counter::default);
static TRANSACTION_TIMEOUTS: LazyLock<Counter> = LazyLock::new(Counter::default);

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
pub(crate) struct Table {
    table: String,
}

pub(crate) type OldestTransaction = Gauge<f64, AtomicU64>;
pub(crate) type DeadRows = Family<Table, Gauge>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    Pool,
    Unanswered,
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
                if let Some(database) = asked.database.as_ref() {
                    asked.busy.set(Some(if database.full() {
                        Busy::Pool
                    } else {
                        Busy::Unanswered
                    }));
                }
            });
        }
        sqlx::Error::Database(refused) => {
            let counter = match refused.code().as_deref() {
                Some(STATEMENT_ENDED) => {
                    STATEMENT_TIMEOUTS.inc();
                    return;
                }
                Some(TRANSACTION_ENDED) => {
                    TRANSACTION_TIMEOUTS.inc();
                    return;
                }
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

pub(crate) fn statement_timeouts() -> Counter {
    STATEMENT_TIMEOUTS.clone()
}

pub(crate) fn transaction_timeouts() -> Counter {
    TRANSACTION_TIMEOUTS.clone()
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
    let (done, busy) =
        tokio::spawn(work::keeping(work::kept(), telling_busy(database, work))).await?;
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
    pub statement: Duration,
    pub transaction: Duration,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            size: POOL_SIZE,
            wait: POOL_WAIT,
            lock_wait: LOCK_WAIT,
            idle_transaction: IDLE_TRANSACTION,
            statement: STATEMENT,
            transaction: TRANSACTION,
        }
    }
}

impl Pool {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self {
            size: config::count_at_least_or("DATABASE_POOL_SIZE", POOL_SIZE_AT_LEAST, POOL_SIZE)?,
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
            statement: Duration::from_millis(u64::from(config::count_or(
                "DATABASE_STATEMENT_MS",
                STATEMENT_MS,
            )?)),
            transaction: Duration::from_millis(u64::from(config::count_or(
                "DATABASE_TRANSACTION_MS",
                TRANSACTION_MS,
            )?)),
        }
        .checked()
    }

    pub fn checked(self) -> Result<Self, ConfigError> {
        let longest = self.statement.max(self.idle_transaction);
        if self.transaction > longest {
            Ok(self)
        } else {
            Err(ConfigError::because(format!(
                "DATABASE_TRANSACTION_MS must be longer than DATABASE_STATEMENT_MS and DATABASE_IDLE_TRANSACTION_MS, {} ms, or PostgreSQL ends the whole session in their place",
                longest.as_millis()
            )))
        }
    }
}

#[derive(Clone, Debug)]
pub struct Database {
    pool: PgPool,
    pending: Arc<AtomicI64>,
    size: u32,
    waits: Histogram,
    oldest_transaction: OldestTransaction,
    dead_rows: DeadRows,
}

struct Waiting(Arc<AtomicI64>);

impl Waiting {
    fn among(pending: &Arc<AtomicI64>) -> Self {
        pending.fetch_add(1, Ordering::Relaxed);
        Self(pending.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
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
        let database =
            Self::connect_sized(&url, Some(&password), metrics, START_WAIT, pool).await?;
        tokio::spawn(database.clone().measured_every(MEASURED_EVERY));
        Ok(database)
    }

    pub async fn one_from_env(metrics: &Metrics) -> Result<Self, Box<dyn Error>> {
        let url = config::required("DATABASE_URL")?;
        let password = config::required("DATABASE_PASSWORD")?;
        let one = Pool {
            size: 1,
            ..Pool::default()
        };
        Ok(Self::connect_sized(&url, Some(&password), metrics, START_WAIT, one).await?)
    }

    async fn measured_every(self, pause: Duration) {
        loop {
            sleep(pause).await;
            if let Err(failure) = self.measure().await {
                warn!(%failure, "Could not measure the oldest transaction and the dead rows of the queue tables");
            }
        }
    }

    pub async fn measure(&self) -> Result<(), sqlx::Error> {
        let mut connection = self.pool.acquire().await?;
        let oldest: f64 = sqlx::query_scalar(
            "SELECT COALESCE(EXTRACT(EPOCH FROM now() - min(xact_start)), 0)::float8 \
             FROM pg_stat_activity \
             WHERE datname = current_database() AND pid <> pg_backend_pid()",
        )
        .fetch_one(&mut *connection)
        .await?;
        let dead: Vec<(String, i64)> = sqlx::query_as(
            "SELECT relname::text, n_dead_tup FROM pg_stat_user_tables WHERE relname = ANY($1)",
        )
        .bind(QUEUE_TABLES.map(str::to_owned).to_vec())
        .fetch_all(&mut *connection)
        .await?;
        self.oldest_transaction.set(oldest);
        for (table, rows) in dead {
            self.dead_rows.get_or_create(&Table { table }).set(rows);
        }
        Ok(())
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
            ("statement_timeout", sized.statement.as_millis()),
            ("transaction_timeout", sized.transaction.as_millis()),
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
            oldest_transaction: OldestTransaction::default(),
            dead_rows: DeadRows::default(),
        };
        metrics.watch(&database);
        Ok(database)
    }

    pub async fn migrate(&self, migrator: Migrator) -> Result<(), MigrateError> {
        let mut connection = self.pool.acquire().await?;
        let migrated = migrated_on(&mut connection, migrator).await;
        connection.close().await?;
        migrated
    }

    pub async fn migrate_since(&self, migrator: Migrator, since: i64) -> Result<(), NotMigrated> {
        let mut connection = self.pool.acquire().await.map_err(MigrateError::from)?;
        let migrated = match older_than(&mut connection, &migrator, since).await {
            Ok(None) => migrated_on(&mut connection, migrator)
                .await
                .map_err(NotMigrated::Failed),
            Ok(Some(newest)) => Err(NotMigrated::OlderThan { since, newest }),
            Err(failed) => Err(NotMigrated::Failed(failed)),
        };
        connection.close().await.map_err(MigrateError::from)?;
        migrated
    }

    pub async fn acquire(&self) -> Result<PoolConnection<Postgres>, sqlx::Error> {
        let _waiting = Waiting::among(&self.pending);
        let started = Instant::now();
        let connection = self.pool.acquire().await;
        self.waits.observe(started.elapsed().as_secs_f64());
        connection
    }

    pub async fn begin(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let _waiting = Waiting::among(&self.pending);
        let started = Instant::now();
        let transaction = self.pool.begin().await;
        self.waits.observe(started.elapsed().as_secs_f64());
        transaction
    }

    pub(crate) fn waits(&self) -> Histogram {
        self.waits.clone()
    }

    pub(crate) fn oldest_transaction(&self) -> OldestTransaction {
        self.oldest_transaction.clone()
    }

    pub(crate) fn dead_rows(&self) -> DeadRows {
        self.dead_rows.clone()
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
                    last: FIRST_ID,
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
