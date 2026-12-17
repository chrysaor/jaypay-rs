mod support;

use support::Postgres;

const OLD: [&str; 1] = ["durably_outbox"];
const COLUMNS_OF_THE_TABLES: i64 = 11;

const COLUMNS: &str = "SELECT count(*) FROM information_schema.columns old \
    JOIN information_schema.columns new \
      ON new.table_name = replace(old.table_name, 'durably_', 'outlast_') \
     AND new.column_name = old.column_name AND new.data_type = old.data_type \
    WHERE old.table_name = ANY($1)";

#[tokio::test(flavor = "multi_thread")]
async fn the_release_before_reads_and_writes_the_tables_of_the_crate_under_their_old_names() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    postgres.migrations().run(database.pool()).await.unwrap();
    let old: Vec<String> = OLD.iter().map(|name| (*name).to_owned()).collect();

    let shared: i64 = sqlx::query_scalar(COLUMNS)
        .bind(&old)
        .fetch_one(database.pool())
        .await
        .unwrap();
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM durably_outbox")
        .fetch_one(database.pool())
        .await
        .unwrap();

    assert_eq!(read, 0);
    assert_eq!(shared, COLUMNS_OF_THE_TABLES);
}

const STOP_OF_0_20_0: &str =
    "INSERT INTO payout_stop (reason, stopped_at) VALUES ($1, now()) ON CONFLICT DO NOTHING";
const STAFF_STOP_OF_0_20_0: &str = "INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code, reference) \
     VALUES ($1, now(), 'STAFF', $2::bigint, $3, $4, $5) ON CONFLICT DO NOTHING";
const LATEST_OF_0_20_0: &str = "SELECT stop_id, reason, stopped_at, lifted_by, lift_reason, lifted_at, cause, \
     merchant_id::text AS merchant_id, stopped_by, reason_code, reference, lift_reason_code, lift_reference \
     FROM payout_stop WHERE merchant_id IS NULL ORDER BY stop_id DESC LIMIT 1";
const LIFT_OF_0_20_0: &str = "UPDATE payout_stop SET lifted_by = $1, lift_reason = $2, lifted_at = now(), \
     lift_reason_code = $4, lift_reference = $5 \
     WHERE lifted_at IS NULL AND merchant_id IS NOT DISTINCT FROM $3::bigint";
const FENCE: &str = "payout_stop_ledger_lift_requires_evidence";
const FIRST_MIGRATION_OF_THE_FENCE: i64 = 44;

async fn lift_of_0_20_0(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    sqlx::query(LIFT_OF_0_20_0)
        .bind("manager-kim")
        .bind("corrected")
        .bind(None::<i64>)
        .bind("OTHER")
        .bind(None::<String>)
        .execute(pool)
        .await
        .map(|done| done.rows_affected())
}

async fn in_force(pool: &sqlx::PgPool) -> Option<bool> {
    use sqlx::Row;
    sqlx::query(LATEST_OF_0_20_0)
        .fetch_optional(pool)
        .await
        .unwrap()
        .map(|row| {
            row.get::<Option<time::OffsetDateTime>, _>("lifted_at")
                .is_none()
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_release_before_still_stops_on_the_ledger_and_cannot_lift_that_stop_without_evidence() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    postgres.migrations().run(database.pool()).await.unwrap();

    sqlx::query(STOP_OF_0_20_0)
        .bind("the ledger does not reconcile")
        .execute(database.pool())
        .await
        .unwrap();
    let stopped = in_force(database.pool()).await;
    let lift = lift_of_0_20_0(database.pool()).await;

    assert_eq!(stopped, Some(true));
    match lift {
        Err(sqlx::Error::Database(failure)) => {
            assert_eq!(failure.constraint(), Some(FENCE), "{failure}")
        }
        other => panic!("expected the fence to refuse the lift, got {other:?}"),
    }
    assert_eq!(in_force(database.pool()).await, Some(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_release_before_still_lifts_a_stop_by_staff() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    postgres.migrations().run(database.pool()).await.unwrap();

    sqlx::query(STAFF_STOP_OF_0_20_0)
        .bind("a bank holiday")
        .bind(None::<i64>)
        .bind("manager-kim")
        .bind("OTHER")
        .bind(None::<String>)
        .execute(database.pool())
        .await
        .unwrap();
    let lifted = lift_of_0_20_0(database.pool()).await.unwrap();

    assert_eq!(lifted, 1);
    assert_eq!(in_force(database.pool()).await, Some(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_stop_lifted_before_the_fence_keeps_its_history_and_the_fence_is_not_validated() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut before = postgres.migrations();
    before.migrations = before
        .iter()
        .filter(|migration| migration.version < FIRST_MIGRATION_OF_THE_FENCE)
        .cloned()
        .collect();
    before.run(database.pool()).await.unwrap();
    sqlx::query(STOP_OF_0_20_0)
        .bind("the ledger does not reconcile")
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(lift_of_0_20_0(database.pool()).await.unwrap(), 1);
    sqlx::query(STOP_OF_0_20_0)
        .bind("the ledger does not reconcile again")
        .execute(database.pool())
        .await
        .unwrap();
    const KEPT: &str = "SELECT stop_id, reason, cause, lifted_by, lift_reason, lifted_at IS NOT NULL \
         FROM payout_stop ORDER BY stop_id";
    type Kept = (i64, String, String, Option<String>, Option<String>, bool);
    let lifted_before: Vec<Kept> = sqlx::query_as(KEPT)
        .fetch_all(database.pool())
        .await
        .unwrap();

    postgres.migrations().run(database.pool()).await.unwrap();

    let kept: Vec<Kept> = sqlx::query_as(KEPT)
        .fetch_all(database.pool())
        .await
        .unwrap();
    let evidence: Vec<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT run_id, lift_run_id FROM payout_stop ORDER BY stop_id")
            .fetch_all(database.pool())
            .await
            .unwrap();
    let validated: bool =
        sqlx::query_scalar("SELECT convalidated FROM pg_constraint WHERE conname = $1")
            .bind(FENCE)
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(kept, lifted_before);
    assert_eq!(kept.len(), 2);
    assert_eq!(evidence, [(None, None), (None, None)]);
    assert!(!validated);
    assert_eq!(in_force(database.pool()).await, Some(true));
    assert!(lift_of_0_20_0(database.pool()).await.is_err());
}
