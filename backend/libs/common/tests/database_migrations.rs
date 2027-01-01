mod support;

use std::{fs, path::Path};

use jaypay_common::database::{Database, NotMigrated};
use sqlx::migrate::Migrator;

const FIRST: &str = "CREATE TABLE first_record (id int PRIMARY KEY);";
const SECOND: &str = "CREATE TABLE second_record (id int PRIMARY KEY);";
const THIRD: &str = "SELECT pg_sleep(2); CREATE TABLE third_record (id int PRIMARY KEY);";
const MADE: &str = "\
SELECT to_regclass('first_record') IS NOT NULL, to_regclass('second_record') IS NOT NULL, \
  to_regclass('third_record') IS NOT NULL";

async fn migrations(folder: &str, upto: usize) -> Migrator {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(folder)
        .join(format!("upto_{upto}"));
    fs::create_dir_all(&path).unwrap();
    for (number, statement) in [FIRST, SECOND, THIRD].into_iter().take(upto).enumerate() {
        fs::write(
            path.join(format!("000{}_record.sql", number + 1)),
            statement,
        )
        .unwrap();
    }
    Migrator::new(path.as_path()).await.unwrap()
}

async fn made(database: &Database) -> (bool, bool, bool) {
    sqlx::query_as(MADE)
        .fetch_one(database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_database_without_the_migration_asked_for_is_refused_and_not_migrated() {
    let folder = "a_database_without_the_migration_asked_for";
    let (_container, database) = support::postgres().await;
    database.migrate(migrations(folder, 1).await).await.unwrap();

    let refused = database.migrate_since(migrations(folder, 3).await, 2).await;

    assert!(
        matches!(
            refused,
            Err(NotMigrated::OlderThan {
                since: 2,
                newest: 1
            })
        ),
        "{refused:?}"
    );
    assert_eq!(made(&database).await, (true, false, false));
}

#[tokio::test]
async fn a_database_with_the_migration_asked_for_is_migrated() {
    let folder = "a_database_with_the_migration_asked_for";
    let (_container, database) = support::postgres().await;
    database.migrate(migrations(folder, 2).await).await.unwrap();

    database
        .migrate_since(migrations(folder, 3).await, 2)
        .await
        .unwrap();

    assert_eq!(made(&database).await, (true, true, true));
}

#[tokio::test]
async fn a_new_database_is_migrated_by_every_instance_that_starts_at_once() {
    let folder = "a_new_database_is_migrated_by_every_instance";
    let (_container, database) = support::postgres().await;
    let (first, second, third) = (
        migrations(folder, 3).await,
        migrations(folder, 3).await,
        migrations(folder, 3).await,
    );

    let started = tokio::join!(
        database.migrate_since(first, 2),
        database.migrate_since(second, 2),
        database.migrate_since(third, 2)
    );

    started.0.unwrap();
    started.1.unwrap();
    started.2.unwrap();
    assert_eq!(made(&database).await, (true, true, true));
}
