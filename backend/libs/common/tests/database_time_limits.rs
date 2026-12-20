mod support;

use std::time::{Duration, Instant};

use jaypay_common::{
    database::{Database, Pool, START_WAIT},
    metrics::Metrics,
};
use sqlx::{Connection, PgConnection};

const LIMIT: Duration = Duration::from_millis(300);

struct Service {
    _container: Box<dyn Send>,
    database: Database,
    url: String,
    metrics: Metrics,
}

async fn connected(pool: Pool) -> Service {
    let metrics = Metrics::default();
    let (container, _database) = support::postgres().await;
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let url = format!("postgres://jaypay@127.0.0.1:{port}/consumer");
    let database = Database::connect_sized(&url, None, &metrics, START_WAIT, pool)
        .await
        .unwrap();
    Service {
        _container: Box::new(container),
        database,
        url,
        metrics,
    }
}

fn measured(text: &str, series: &str) -> f64 {
    text.lines()
        .find_map(|line| line.strip_prefix(series))
        .unwrap_or_else(|| panic!("no {series} in {text}"))
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_statement_runs_for_ten_seconds_at_most_unless_set() {
    let service = connected(Pool::default()).await;

    let shown: String = sqlx::query_scalar("SELECT current_setting('statement_timeout')")
        .fetch_one(service.database.pool())
        .await
        .unwrap();

    assert_eq!(shown, "10s");
}

#[tokio::test]
async fn a_statement_longer_than_the_limit_is_ended_and_counted_and_its_connection_is_used_again() {
    let service = connected(Pool {
        size: 1,
        statement: LIMIT,
        ..Pool::default()
    })
    .await;
    let started = Instant::now();

    let ended = sqlx::query("SELECT pg_sleep(5)")
        .execute(service.database.pool())
        .await
        .unwrap_err();
    let took = started.elapsed();
    jaypay_common::database::noted(&ended);
    let after: i32 = sqlx::query_scalar("SELECT 1")
        .fetch_one(service.database.pool())
        .await
        .unwrap();

    let code = ended
        .as_database_error()
        .and_then(|refused| refused.code().map(|code| code.into_owned()));
    assert_eq!(code.as_deref(), Some("57014"), "{ended:?}");
    assert!(took < Duration::from_secs(3), "ended after {took:?}");
    assert_eq!(after, 1);
    let text = service.metrics.encode();
    assert!(!text.contains("db_statement_timeouts_total 0"), "{text}");
}

#[tokio::test]
async fn a_migration_runs_longer_than_a_request_may() {
    let service = connected(Pool {
        statement: LIMIT,
        ..Pool::default()
    })
    .await;
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("a_migration_runs_longer_than_a_request_may");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("0001_takes_a_second.sql"),
        "SELECT pg_sleep(1);",
    )
    .unwrap();
    let migrator = sqlx::migrate::Migrator::new(folder.as_path())
        .await
        .unwrap();

    let migrated = service.database.migrate(migrator).await;

    assert!(migrated.is_ok(), "{migrated:?}");
}

#[tokio::test]
async fn a_transaction_runs_for_five_minutes_at_most_unless_set() {
    let service = connected(Pool::default()).await;

    let shown: String = sqlx::query_scalar("SELECT current_setting('transaction_timeout')")
        .fetch_one(service.database.pool())
        .await
        .unwrap();

    assert_eq!(shown, "5min");
}

#[test]
fn a_transaction_limit_no_longer_than_the_limit_of_a_statement_or_of_an_idle_transaction_is_refused()
 {
    let refused = [
        Pool {
            transaction: Pool::default().statement,
            ..Pool::default()
        },
        Pool {
            transaction: Pool::default().idle_transaction,
            ..Pool::default()
        },
        Pool {
            statement: Duration::from_secs(400),
            ..Pool::default()
        },
        Pool {
            transaction: Duration::ZERO,
            ..Pool::default()
        },
    ];

    for pool in refused {
        let refusal = pool.checked().unwrap_err().to_string();
        assert!(refusal.contains("DATABASE_TRANSACTION_MS"), "{refusal}");
    }
    assert!(Pool::default().checked().is_ok());
}

#[tokio::test]
async fn a_transaction_of_short_statements_longer_than_the_limit_is_ended_and_counted_and_the_pool_goes_on()
 {
    let service = connected(Pool {
        size: 1,
        transaction: LIMIT,
        ..Pool::default()
    })
    .await;
    let started = Instant::now();
    let mut transaction = service.database.begin().await.unwrap();
    let ended = loop {
        match sqlx::query("SELECT pg_sleep(0.05)")
            .execute(&mut *transaction)
            .await
        {
            Ok(_) if started.elapsed() < Duration::from_secs(5) => {}
            Ok(_) => panic!(
                "the transaction was not ended within {:?}",
                started.elapsed()
            ),
            Err(ended) => break ended,
        }
    };
    let took = started.elapsed();
    jaypay_common::database::noted(&ended);
    drop(transaction);
    let after: i32 = sqlx::query_scalar("SELECT 1")
        .fetch_one(service.database.pool())
        .await
        .unwrap();

    assert!(took < Duration::from_secs(3), "ended after {took:?}");
    assert_eq!(after, 1);
    let text = service.metrics.encode();
    assert!(text.contains("db_transaction_timeouts_total"), "{text}");
    assert!(
        !text.contains("db_transaction_timeouts_total 0"),
        "{ended:?} {text}"
    );
}

#[tokio::test]
async fn a_migration_runs_longer_than_a_transaction_may() {
    let service = connected(Pool {
        transaction: LIMIT,
        ..Pool::default()
    })
    .await;
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("a_migration_runs_longer_than_a_transaction_may");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("0001_takes_a_second.sql"),
        "SELECT pg_sleep(0.1); SELECT pg_sleep(0.1); SELECT pg_sleep(0.1); SELECT pg_sleep(0.1); SELECT pg_sleep(0.1);",
    )
    .unwrap();
    let migrator = sqlx::migrate::Migrator::new(folder.as_path())
        .await
        .unwrap();

    let migrated = service.database.migrate(migrator).await;

    assert!(migrated.is_ok(), "{migrated:?}");
}

#[tokio::test]
async fn the_oldest_open_transaction_and_the_dead_rows_of_a_queue_table_are_measured() {
    let service = connected(Pool::default()).await;
    sqlx::query("CREATE TABLE outlast_outbox (id int PRIMARY KEY)")
        .execute(service.database.pool())
        .await
        .unwrap();
    service.database.measure().await.unwrap();
    let before = service.metrics.encode();
    let mut holder = PgConnection::connect(&service.url).await.unwrap();
    sqlx::query("BEGIN ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut holder)
        .await
        .unwrap();
    sqlx::query("SELECT count(*) FROM outlast_outbox")
        .execute(&mut holder)
        .await
        .unwrap();
    sqlx::query("INSERT INTO outlast_outbox SELECT generate_series(1, 200)")
        .execute(service.database.pool())
        .await
        .unwrap();
    sqlx::query("DELETE FROM outlast_outbox")
        .execute(service.database.pool())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;

    let started = Instant::now();
    let text = loop {
        service.database.measure().await.unwrap();
        let text = service.metrics.encode();
        let dead = measured(&text, "db_queue_dead_rows{table=\"outlast_outbox\"}");
        if dead >= 200.0 || started.elapsed() > Duration::from_secs(20) {
            break text;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };

    assert!(
        measured(&before, "db_oldest_transaction_seconds") < 1.0,
        "{before}"
    );
    assert!(
        measured(&text, "db_oldest_transaction_seconds") >= 1.0,
        "{text}"
    );
    assert_eq!(
        measured(&text, "db_queue_dead_rows{table=\"outlast_outbox\"}"),
        200.0,
        "{text}"
    );
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
}
