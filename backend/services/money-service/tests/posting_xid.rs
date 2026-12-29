mod support;

use std::time::{Duration, Instant};

use money_service::adapter::schema::migrate;
use sqlx::{Connection, PgConnection};
use support::{Money, Postgres, new_request_id};

const BEFORE_THE_TRANSACTION_ID: i64 = 55;
const THE_INDEX: i64 = 57;
const LOCK_WAIT_OF_THE_MIGRATION: Duration = Duration::from_millis(250);
const TABLES_THE_MIGRATION_LOCKS: u32 = 2;
const ENTRY_OF_THE_RELEASE_BEFORE: &str =
    "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())";
const LINE_OF_THE_RELEASE_BEFORE: &str = "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
     VALUES ($1, 'BANK', 'jaypay', 100)";
const IDS_OF_AN_ENTRY: &str = "SELECT entry.posting_xid::text, \
       (SELECT array_agg(DISTINCT line.posting_xid::text) FROM ledger_line line \
        WHERE line.entry_key = entry.entry_key) \
     FROM ledger_entry entry WHERE entry.entry_key = $1";
const THE_INDEX_IS_USABLE: &str = "SELECT coalesce((SELECT indisvalid AND indisready FROM pg_index \
       WHERE indexrelid = to_regclass('ledger_entry_posting_xid')), false)";
const THE_INDEX_IS_RECORDED: &str =
    "SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = $1 AND success)";

async fn migrated_up_to(postgres: &Postgres, version: i64) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(version, &mut connection)
        .await
        .unwrap();
    connection
}

async fn posted_by_the_release_before(connection: &mut PgConnection) -> String {
    let key = format!("before-{}", new_request_id());
    let mut transaction = connection.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(&key)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(LINE_OF_THE_RELEASE_BEFORE)
        .bind(&key)
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    key
}

async fn ids_of(connection: &mut PgConnection, key: &str) -> (Option<String>, Vec<Option<String>>) {
    sqlx::query_as(IDS_OF_AN_ENTRY)
        .bind(key)
        .fetch_one(connection)
        .await
        .unwrap()
}

fn refused_by(failure: &sqlx::Error, constraint: &str) -> bool {
    failure.as_database_error().is_some_and(|database| {
        database.code().as_deref() == Some("23514") && database.constraint() == Some(constraint)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn every_entry_and_its_lines_carry_the_id_of_the_transaction_that_posted_them() {
    let money = Money::start().await;
    let payer = money.member_with_balance(10_000).await;
    let merchant = money.member_with_balance(0).await;
    money
        .pay(&new_request_id(), &payer, &merchant, 3_000, "0")
        .await;
    let mut connection = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();

    let (entries, without, apart, ids): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE entry.posting_xid IS NULL), \
           count(*) FILTER (WHERE EXISTS (SELECT 1 FROM ledger_line line \
             WHERE line.entry_key = entry.entry_key AND line.posting_xid IS DISTINCT FROM entry.posting_xid)), \
           count(DISTINCT entry.posting_xid) \
         FROM ledger_entry entry",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();

    assert!(entries >= 2, "{entries} entries");
    assert_eq!((without, apart), (0, 0));
    assert_eq!(ids, entries);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_inserts_of_the_release_before_get_the_id_of_their_transaction() {
    let postgres = Postgres::start_unmigrated().await;
    postgres
        .owner()
        .await
        .migrate(postgres.migrations())
        .await
        .unwrap();
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let key = format!("before-{}", new_request_id());

    let mut transaction = connection.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(&key)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(LINE_OF_THE_RELEASE_BEFORE)
        .bind(&key)
        .execute(&mut *transaction)
        .await
        .unwrap();
    let current: String = sqlx::query_scalar("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();

    assert_eq!(
        ids_of(&mut connection, &key).await,
        (Some(current.clone()), vec![Some(current)])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_or_a_line_without_a_transaction_id_is_refused() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = migrated_up_to(&postgres, BEFORE_THE_TRANSACTION_ID).await;
    let legacy = posted_by_the_release_before(&mut connection).await;
    postgres.migrations().run(&mut connection).await.unwrap();

    let entry = sqlx::query(
        "INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) VALUES ($1, now(), NULL)",
    )
    .bind(format!("without-{}", new_request_id()))
    .execute(&mut connection)
    .await
    .unwrap_err();
    let line = sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, posting_xid) \
         VALUES ($1, 'BANK', 'jaypay', 1, NULL)",
    )
    .bind(&legacy)
    .execute(&mut connection)
    .await
    .unwrap_err();

    assert!(
        refused_by(&entry, "ledger_entry_posted_under_a_transaction_id"),
        "{entry}"
    );
    assert!(
        refused_by(&line, "ledger_line_posted_under_a_transaction_id"),
        "{line}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_posted_before_the_migration_keep_no_transaction_id_and_rows_after_it_have_one() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = migrated_up_to(&postgres, BEFORE_THE_TRANSACTION_ID).await;
    let legacy = posted_by_the_release_before(&mut connection).await;

    postgres.migrations().run(&mut connection).await.unwrap();
    let after = posted_by_the_release_before(&mut connection).await;

    assert_eq!(ids_of(&mut connection, &legacy).await, (None, vec![None]));
    let (entry, lines) = ids_of(&mut connection, &after).await;
    assert!(entry.is_some());
    assert_eq!(lines, vec![entry]);
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_of_one_transaction_share_its_id_and_a_savepoint_rolled_back_leaves_nothing() {
    let postgres = Postgres::start_unmigrated().await;
    postgres
        .owner()
        .await
        .migrate(postgres.migrations())
        .await
        .unwrap();
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let keys: Vec<String> = (0..3)
        .map(|n| format!("together-{n}-{}", new_request_id()))
        .collect();

    let mut transaction = connection.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(&keys[0])
        .execute(&mut *transaction)
        .await
        .unwrap();
    let mut savepoint = transaction.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(&keys[1])
        .execute(&mut *savepoint)
        .await
        .unwrap();
    savepoint.rollback().await.unwrap();
    let mut kept = transaction.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(&keys[2])
        .execute(&mut *kept)
        .await
        .unwrap();
    kept.commit().await.unwrap();
    transaction.commit().await.unwrap();

    let ids: Vec<(String, String)> = sqlx::query_as(
        "SELECT entry_key, posting_xid::text FROM ledger_entry WHERE entry_key = ANY($1) ORDER BY entry_key",
    )
    .bind(&keys)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(ids[0].0, keys[0]);
    assert_eq!(ids[1].0, keys[2]);
    assert_eq!(ids[0].1, ids[1].1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_migration_gives_up_while_a_writer_holds_the_journal_and_succeeds_once_it_ended() {
    let postgres = Postgres::start_unmigrated().await;
    let mut migrating = migrated_up_to(&postgres, BEFORE_THE_TRANSACTION_ID).await;
    let mut writer = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut held = writer.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(format!("held-{}", new_request_id()))
        .execute(&mut *held)
        .await
        .unwrap();

    let started = Instant::now();
    let refused = postgres.migrations().run(&mut migrating).await.unwrap_err();
    let waited = started.elapsed();
    held.commit().await.unwrap();
    postgres.migrations().run(&mut migrating).await.unwrap();

    assert!(refused.to_string().contains("lock timeout"), "{refused}");
    assert!(waited >= LOCK_WAIT_OF_THE_MIGRATION, "{waited:?}");
    assert!(waited < LOCK_WAIT_OF_THE_MIGRATION * 4, "{waited:?}");
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut migrating)
            .await
            .unwrap();
    assert!(applied >= THE_INDEX, "{applied}");
    assert!(
        sqlx::query_scalar::<_, bool>(THE_INDEX_IS_USABLE)
            .fetch_one(&mut migrating)
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_left_invalid_by_an_interrupted_build_is_built_again() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'ledger_entry_posting_xid'::regclass")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
        .bind(THE_INDEX)
        .execute(&mut connection)
        .await
        .unwrap();
    assert!(
        !sqlx::query_scalar::<_, bool>(THE_INDEX_IS_USABLE)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    );

    migrate(&migrator).await.unwrap();

    assert!(
        sqlx::query_scalar::<_, bool>(THE_INDEX_IS_USABLE)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    );
    assert!(
        sqlx::query_scalar::<_, bool>(THE_INDEX_IS_RECORDED)
            .bind(THE_INDEX)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_index_of_the_payouts_for_a_batch_is_built_again_after_an_interrupted_build() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::raw_sql(
        "UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'payout_obligation_in_the_order_of_a_batch'::regclass; \
         DELETE FROM _sqlx_migrations WHERE version = 96",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    migrate(&migrator).await.unwrap();

    let usable: bool = sqlx::query_scalar(
        "SELECT indisvalid AND indisready FROM pg_index \
         WHERE indexrelid = 'payout_obligation_in_the_order_of_a_batch'::regclass",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert!(usable);
    let (again, logged) = support::logged(migrate(&migrator)).await;
    again.unwrap();
    assert!(
        !logged.text().contains("is left for a person to look at"),
        "{}",
        logged.text()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_built_before_its_migration_was_recorded_is_kept() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let before: i64 =
        sqlx::query_scalar("SELECT 'ledger_entry_posting_xid'::regclass::oid::bigint")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
        .bind(THE_INDEX)
        .execute(&mut connection)
        .await
        .unwrap();

    migrate(&migrator).await.unwrap();

    let after: i64 = sqlx::query_scalar("SELECT 'ledger_entry_posting_xid'::regclass::oid::bigint")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
    assert!(
        sqlx::query_scalar::<_, bool>(THE_INDEX_IS_RECORDED)
            .bind(THE_INDEX)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_of_the_name_on_other_columns_is_replaced() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("DROP INDEX ledger_entry_posting_xid")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("CREATE INDEX ledger_entry_posting_xid ON ledger_entry (recorded_at)")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
        .bind(THE_INDEX)
        .execute(&mut connection)
        .await
        .unwrap();

    migrate(&migrator).await.unwrap();

    let definition: String =
        sqlx::query_scalar("SELECT pg_get_indexdef('ledger_entry_posting_xid'::regclass)")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert!(definition.ends_with("(posting_xid)"), "{definition}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_index_whose_migration_is_recorded_is_left_for_a_person() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let before: i64 =
        sqlx::query_scalar("SELECT 'ledger_entry_posting_xid'::regclass::oid::bigint")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    sqlx::query("UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'ledger_entry_posting_xid'::regclass")
        .execute(&mut connection)
        .await
        .unwrap();

    let (migrated, logged) = support::logged(migrate(&migrator)).await;

    migrated.unwrap();
    let after: i64 = sqlx::query_scalar("SELECT 'ledger_entry_posting_xid'::regclass::oid::bigint")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
    assert!(
        logged.text().contains("is left for a person to look at"),
        "{}",
        logged.text()
    );
}

#[test]
fn the_migration_waits_for_the_locks_of_the_ledger_less_than_a_writer_does() {
    assert!(
        LOCK_WAIT_OF_THE_MIGRATION * TABLES_THE_MIGRATION_LOCKS
            < jaypay_common::database::LOCK_WAIT
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_writer_is_not_refused_while_the_migration_waits_and_the_service_tries_it_again() {
    let postgres = Postgres::start_unmigrated().await;
    drop(migrated_up_to(&postgres, BEFORE_THE_TRANSACTION_ID).await);
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut holder = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut held = holder.begin().await.unwrap();
    sqlx::query(ENTRY_OF_THE_RELEASE_BEFORE)
        .bind(format!("held-{}", new_request_id()))
        .execute(&mut *held)
        .await
        .unwrap();

    let mut writer = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("SELECT set_config('lock_timeout', $1, false)")
        .bind(jaypay_common::database::LOCK_WAIT.as_millis().to_string())
        .execute(&mut writer)
        .await
        .unwrap();
    let writing = async {
        let mut written = 0;
        let until = Instant::now() + LOCK_WAIT_OF_THE_MIGRATION * 6;
        while Instant::now() < until {
            posted_by_the_release_before(&mut writer).await;
            written += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        held.commit().await.unwrap();
        written
    };
    let (migrated, written) = tokio::join!(migrate(&migrator), writing);
    migrated.unwrap();

    assert!(written > 0);
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut writer)
            .await
            .unwrap();
    assert!(applied >= THE_INDEX, "{applied}");
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_that_start_at_once_apply_the_migrations_one_after_the_other() {
    let postgres = Postgres::start_unmigrated().await;
    drop(migrated_up_to(&postgres, BEFORE_THE_TRANSACTION_ID).await);
    postgres.handed_to_the_owner().await;
    let first = postgres.migrator().await;
    let second = postgres.migrator().await;
    let third = postgres.migrator().await;

    let (one, two, three) = tokio::join!(migrate(&first), migrate(&second), migrate(&third));

    one.unwrap();
    two.unwrap();
    three.unwrap();
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    assert!(
        sqlx::query_scalar::<_, bool>(THE_INDEX_IS_USABLE)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    );
}
