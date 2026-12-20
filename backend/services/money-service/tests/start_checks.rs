mod support;

use money_service::adapter::schema::{SchemaFailed, ready_to_serve};
use sqlx::PgPool;
use support::{ADMINISTRATOR, MIGRATOR, Postgres};

async fn refusal(pool: &PgPool) -> SchemaFailed {
    ready_to_serve(pool)
        .await
        .expect_err("the check let the service start")
}

async fn as_administrator(postgres: &Postgres, statement: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
        .execute(postgres.owner().await.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_service_starts_on_a_migrated_database_as_money_service() {
    let postgres = Postgres::start().await;

    ready_to_serve(postgres.database().await.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_service_signed_in_as_the_administrator_does_not_start() {
    let postgres = Postgres::start().await;

    let refused = refusal(postgres.owner().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(role, _) if role == ADMINISTRATOR),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_signed_in_as_the_migrator_does_not_start() {
    let postgres = Postgres::start().await;

    let refused = refusal(postgres.signed_in_as(MIGRATOR).await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(role, why) if role == MIGRATOR && why.iter().any(|it| it.contains("money_owner"))),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_given_the_owner_by_hand_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(&postgres, "GRANT money_owner TO money_service").await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(_, why) if why.iter().any(|it| it.contains("money_owner"))),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_that_may_rewrite_the_journal_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "GRANT UPDATE (amount) ON ledger_line TO money_service",
    )
    .await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(_, why) if why.iter().any(|it| it.contains("ledger_line"))),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_that_may_create_in_the_schema_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(&postgres, "GRANT CREATE ON SCHEMA public TO money_service").await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(_, why) if why.iter().any(|it| it.contains("CREATE"))),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_that_owns_an_object_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(&postgres, "ALTER TABLE wallet OWNER TO money_service").await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::HoldsTooMuch(_, why) if why.iter().any(|it| it.contains("owns"))),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_on_a_database_nobody_migrated_does_not_start() {
    let postgres = Postgres::start_unmigrated().await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(matches!(refused, SchemaFailed::NotMigrated(_)), "{refused}");
}

#[tokio::test]
async fn the_service_before_its_last_migration_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "DELETE FROM _sqlx_migrations WHERE version = (SELECT max(version) FROM _sqlx_migrations)",
    )
    .await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(
        matches!(&refused, SchemaFailed::NotMigrated(missing) if missing.len() == 1),
        "{refused}"
    );
}

#[tokio::test]
async fn the_service_beside_a_failed_migration_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "UPDATE _sqlx_migrations SET success = false WHERE version = 64",
    )
    .await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(matches!(refused, SchemaFailed::NotMigrated(_)), "{refused}");
}

#[tokio::test]
async fn the_service_on_a_migration_of_another_checksum_does_not_start() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "UPDATE _sqlx_migrations SET checksum = '\\x00'::bytea WHERE version = 30",
    )
    .await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(matches!(refused, SchemaFailed::NotMigrated(_)), "{refused}");
}

#[tokio::test]
async fn the_service_starts_beside_a_newer_migration_it_does_not_know() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES (999999, 'of the release after', true, '\\x00'::bytea, 0)",
    )
    .await;

    ready_to_serve(postgres.database().await.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_service_does_not_start_beside_an_unknown_migration_between_those_it_knows() {
    let postgres = Postgres::start().await;
    as_administrator(
        &postgres,
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES (18, 'of nobody', true, '\\x00'::bytea, 0)",
    )
    .await;

    let refused = refusal(postgres.database().await.pool()).await;

    assert!(matches!(refused, SchemaFailed::NotMigrated(_)), "{refused}");
}

#[tokio::test]
async fn the_release_before_signed_in_as_money_service_cannot_run_its_migration() {
    let postgres = Postgres::start().await;

    let failed = postgres
        .database()
        .await
        .migrate(money_service::adapter::persistence::migrations())
        .await;

    assert!(
        failed
            .as_ref()
            .is_err_and(|it| it.to_string().contains("permission denied")),
        "{failed:?}"
    );
}
