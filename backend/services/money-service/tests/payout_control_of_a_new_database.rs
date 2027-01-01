mod support;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use sqlx::{Connection, PgConnection};
use support::Postgres;
use tokio::time::{Instant, sleep};

const THE_RELEASE_BEFORE: i64 = 69;
const EVIDENCE_OF_A_NEW_DATABASE_IS_YOUNGER_THAN: i32 = 300;
const CONTROL: &str = "SELECT enforced_since IS NOT NULL, evidence_max_age_seconds, revision, \
       incarnation::text, changed_at::text FROM payout_control";
const A_RECONCILIATION_RAN: &str = "INSERT INTO ledger_reconciliation_run \
       (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
     VALUES ('SCHEDULED', now(), 3, 'of the release before', 'RUNNING', now(), now() + interval '1 minute')";
const AN_ENTRY_WAS_POSTED: &str =
    "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('of the release before', now())";
const A_BLOCK_WAS_OPENED: &str = "INSERT INTO payout_block \
       (scope, cause, opened_incarnation, opened_at, opened_revision, \
        last_observed_incarnation, last_observed_revision) \
     SELECT 'GLOBAL', 'STAFF', incarnation, now(), 1, incarnation, 1 FROM payout_control";
const A_COMMAND_WAS_ANSWERED: &str = "INSERT INTO payout_control_command \
       (command_key, operation, fingerprint, staff, reason_code, reason, outcome, incarnation, \
        revision, answered_at) \
     SELECT 'of the release before', 'LIFT', 'none', 'kim', 'OTHER', 'Nothing was stopped.', \
       'BLOCK_NOT_FOUND', incarnation, 1, now() FROM payout_control";
const THE_CONTROL_CHANGED: &str =
    "UPDATE payout_control SET revision = revision + 1, changed_at = now()";
const A_HANDOVER_ENFORCED_IT: &str = "UPDATE payout_control SET revision = revision + 1, \
       enforced_since = now() - interval '1 day', evidence_max_age_seconds = 900";
const IT_WAS_ENFORCED_AT_ITS_FIRST_REVISION: &str = "UPDATE payout_control SET \
       enforced_since = now() - interval '1 day', evidence_max_age_seconds = 900";
const THE_LOCKS_OF_A_PAYOUT: &str =
    "SELECT pg_advisory_xact_lock_shared(hashtext('payout_control'))";
const THE_ROW_OF_A_PAYOUT: &str = "SELECT incarnation FROM payout_control FOR SHARE";
const THE_ENTRY_OF_A_PAYOUT: &str =
    "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:1', now())";
const THE_OBLIGATION_OF_A_PAYOUT: &str = "INSERT INTO payout_obligation \
       (payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, sent, provenance) \
     VALUES (1, 'payment-1-decrease', 'payout:1', 5, 100, 0, 100, 'VERIFIED_LEGACY')";
const WAITS_FOR_THE_CONTROL: &str = "SELECT count(*) FROM pg_locks \
     WHERE locktype = 'advisory' AND NOT granted AND pid <> pg_backend_pid()";
const THE_MIGRATION_ENDS_WITHIN: Duration = Duration::from_secs(4);

type Control = (bool, Option<i32>, i64, String, String);

async fn of_the_release_before(postgres: &Postgres) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    connection
}

async fn migrated(connection: &mut PgConnection, postgres: &Postgres) {
    postgres.migrations().run(connection).await.unwrap();
}

async fn control(connection: &mut PgConnection) -> Control {
    sqlx::query_as(CONTROL).fetch_one(connection).await.unwrap()
}

async fn left_as_it_is_after(used: &'static str) {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    sqlx::raw_sql(used).execute(&mut connection).await.unwrap();
    let before = control(&mut connection).await;

    migrated(&mut connection, &postgres).await;

    assert_eq!(control(&mut connection).await, before, "after {used}");
}

#[tokio::test]
async fn a_database_nobody_used_gets_its_control_enforced() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();

    let (enforced, max_age, revision, _, _) = control(&mut connection).await;

    assert!(enforced);
    assert_eq!(max_age, Some(EVIDENCE_OF_A_NEW_DATABASE_IS_YOUNGER_THAN));
    assert_eq!(revision, 2);
    let (activations, runs): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_control_activation), \
           (SELECT count(*) FROM ledger_reconciliation_run)",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!((activations, runs), (0, 0));
}

#[tokio::test]
async fn a_database_of_the_release_before_that_nobody_used_gets_its_control_enforced() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    let (enforced, _, revision, incarnation, _) = control(&mut connection).await;
    assert!(!enforced);
    assert_eq!(revision, 1);

    migrated(&mut connection, &postgres).await;

    let (enforced, max_age, revision, kept, _) = control(&mut connection).await;
    assert!(enforced);
    assert_eq!(max_age, Some(EVIDENCE_OF_A_NEW_DATABASE_IS_YOUNGER_THAN));
    assert_eq!(revision, 2);
    assert_eq!(kept, incarnation);
}

#[tokio::test]
async fn a_database_that_ran_a_reconciliation_is_left_as_it_is() {
    left_as_it_is_after(A_RECONCILIATION_RAN).await;
}

#[tokio::test]
async fn a_database_with_an_entry_in_its_journal_is_left_as_it_is() {
    left_as_it_is_after(AN_ENTRY_WAS_POSTED).await;
}

#[tokio::test]
async fn a_database_with_a_block_of_the_payouts_is_left_as_it_is() {
    left_as_it_is_after(A_BLOCK_WAS_OPENED).await;
}

#[tokio::test]
async fn a_database_that_answered_a_command_of_the_control_is_left_as_it_is() {
    left_as_it_is_after(A_COMMAND_WAS_ANSWERED).await;
}

#[tokio::test]
async fn a_database_whose_control_changed_is_left_as_it_is() {
    left_as_it_is_after(THE_CONTROL_CHANGED).await;
}

#[tokio::test]
async fn a_control_that_a_handover_enforced_keeps_what_the_handover_gave_it() {
    left_as_it_is_after(A_HANDOVER_ENFORCED_IT).await;
}

#[tokio::test]
async fn a_control_that_enforces_at_its_first_revision_keeps_the_age_of_its_evidence() {
    left_as_it_is_after(IT_WAS_ENFORCED_AT_ITS_FIRST_REVISION).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_recorded_while_the_migration_waits_keeps_the_database_as_it_is() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    let before = control(&mut connection).await;
    let mut payout = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut recording = payout.begin().await.unwrap();
    for statement in [
        THE_LOCKS_OF_A_PAYOUT,
        THE_ROW_OF_A_PAYOUT,
        THE_ENTRY_OF_A_PAYOUT,
        THE_OBLIGATION_OF_A_PAYOUT,
    ] {
        sqlx::raw_sql(statement)
            .execute(&mut *recording)
            .await
            .unwrap();
    }
    let migrations = postgres.migrations();
    let mut migrator = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let ended = AtomicBool::new(false);
    let migration = async {
        migrations.run(&mut migrator).await.unwrap();
        ended.store(true, Ordering::SeqCst);
    };
    let recorded = async {
        let asked = Instant::now();
        while sqlx::query_scalar::<_, i64>(WAITS_FOR_THE_CONTROL)
            .fetch_one(&mut connection)
            .await
            .unwrap()
            == 0
        {
            assert!(
                !ended.load(Ordering::SeqCst),
                "the migration did not wait for the payout that was being recorded"
            );
            assert!(
                asked.elapsed() < THE_MIGRATION_ENDS_WITHIN,
                "the migration never asked for the lock of the control"
            );
            sleep(Duration::from_millis(20)).await;
        }
        recording.commit().await.unwrap();
    };

    tokio::join!(migration, recorded);

    assert_eq!(control(&mut connection).await, before);
}
