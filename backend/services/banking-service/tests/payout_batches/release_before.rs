use sqlx::{Connection, PgConnection};

use super::support::Postgres;

#[tokio::test]
async fn upgrading_an_existing_attempt_removes_the_trigger_and_keeps_the_binding() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(12, &mut connection)
        .await
        .unwrap();
    let objects = "SELECT EXISTS (SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'payout_attempt'::regclass AND tgname = 'payout_attempt_is_kept'),
        to_regprocedure('payout_attempt_is_kept()') IS NOT NULL";
    let before: (bool, bool) = sqlx::query_as(objects)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(before, (true, true));
    sqlx::raw_sql(
        "INSERT INTO registered_bank_account (registered_bank_account_id,membership_id,bank_name,bank_account_number,linked_status_is_valid)
         VALUES (1,'1','KB bank','100-1',true);
         INSERT INTO bank_account_change (membership_id,account_before,account_after,changed_by)
         VALUES ('1',NULL,1,'MEMBER');
         INSERT INTO payout_attempt (payment_id,attempt_key,merchant_id,account_id,amount,currency)
         VALUES (10,'settlement-10',1,1,5000,'KRW')",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let after: (bool, bool) = sqlx::query_as(objects)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, (false, false));
    let kept: (i64, i64, i64, bool) = sqlx::query_as(
        "SELECT payment_id, account_id, amount,
                control_incarnation IS NULL AND control_revision IS NULL AND obligation_revision IS NULL
         FROM payout_attempt",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(kept, (10, 1, 5000, true));
    let batches: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_batch_attempt")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(batches, 0);
}

#[tokio::test]
async fn the_migration_names_every_delivery_of_before_a_cancellation_and_takes_none_without_a_name()
{
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(25, &mut connection)
        .await
        .unwrap();
    let delivery = |columns: &str, values: &str| {
        sqlx::AssertSqlSafe(format!(
            "INSERT INTO payout_cancellation_delivery
                 (attempt_key, payment_id, merchant_id, account_id, amount, currency,
                  control_incarnation, control_revision, obligation_revision,
                  transaction_number{columns})
             VALUES ('settlement-' || {values})"
        ))
    };
    let terms = "1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3";
    sqlx::raw_sql("SET session_replication_role = replica")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query(delivery("", &format!("7, 7, {terms}, 71")))
        .execute(&mut connection)
        .await
        .unwrap();

    postgres
        .migrations()
        .run_to(26, &mut connection)
        .await
        .unwrap();

    let named: Vec<String> = sqlx::query_scalar("SELECT outcome FROM payout_cancellation_delivery")
        .fetch_all(&mut connection)
        .await
        .unwrap();
    assert_eq!(named, ["CANCELLED"]);
    for (statement, constraint) in [
        (delivery("", &format!("8, 8, {terms}, 72")), "outcome"),
        (
            delivery(", outcome", &format!("8, 8, {terms}, 72, 'LANDED'")),
            "payout_cancellation_delivery_outcome_check",
        ),
    ] {
        let refused = sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains(constraint), "{refused}");
    }
}
