mod support;

use payment_service::{
    LAST_MIGRATION_OF_0_22_0, OLD_PAYOUTS_BEFORE_THIS_RELEASE, OLD_PAYOUTS_NOT_ENDED, upgrade,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use support::{Postgres, old_payouts as old};

const LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT: i64 = 82;
const THE_TABLE_IS_MADE: i64 = 83;
const NEWEST: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";
const EVERY_ROW: &str = "\
SELECT string_agg(format('SELECT %L || md5(coalesce(jsonb_agg(to_jsonb(kept) ORDER BY to_jsonb(kept)::text)::text, '''')) FROM %I kept', \
                         tablename || ':', tablename), ' UNION ALL ' ORDER BY tablename) \
FROM pg_tables WHERE schemaname = 'public'";
const SCHEMA: &str = "\
SELECT md5(string_agg(table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable, ',' \
                      ORDER BY table_name, column_name)) \
FROM information_schema.columns WHERE table_schema = 'public'";
const KEPT_AS_IT_WAS: &str = "\
SELECT count(*) FROM payout JOIN payout_payment USING (payout_id) JOIN old_payout kept USING (payout_id) \
WHERE to_jsonb(kept) = to_jsonb(payout) || jsonb_build_object('payment_id', payout_payment.payment_id, \
                                                              'attempt', payout_payment.attempt)";

struct Seen {
    newest: i64,
    schema: String,
    rows: Vec<String>,
}

async fn seen(connection: &mut PgConnection) -> Seen {
    let every_row: String = sqlx::query_scalar(EVERY_ROW)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let mut rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(every_row))
        .fetch_all(&mut *connection)
        .await
        .unwrap();
    rows.sort();
    Seen {
        newest: sqlx::query_scalar(NEWEST)
            .fetch_one(&mut *connection)
            .await
            .unwrap(),
        schema: sqlx::query_scalar(SCHEMA)
            .fetch_one(&mut *connection)
            .await
            .unwrap(),
        rows,
    }
}

async fn refused(postgres: &Postgres, connection: &mut PgConnection, says: &[&str]) {
    let before = seen(connection).await;

    let refused = upgrade(&postgres.database().await)
        .await
        .expect_err(&says.join(", "))
        .to_string();

    assert!(
        refused.starts_with(&format!("{OLD_PAYOUTS_NOT_ENDED}: ")),
        "{refused}"
    );
    assert!(refused.contains("Nothing was changed"), "{refused}");
    assert!(
        refused.contains(OLD_PAYOUTS_BEFORE_THIS_RELEASE),
        "{refused}"
    );
    for said in says {
        assert!(refused.contains(said), "{said}: {refused}");
    }
    let after = seen(connection).await;
    assert_eq!(after.newest, before.newest, "{refused}");
    assert_eq!(after.schema, before.schema, "{refused}");
    assert_eq!(after.rows, before.rows, "{refused}");
}

async fn count(connection: &mut PgConnection, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(connection).await.unwrap()
}

#[tokio::test]
async fn a_database_of_0_22_0_with_a_payout_that_is_not_ended_is_refused_before_anything_changes() {
    for (left, says) in [
        (old::Left::Open("UNCONFIRMED"), "1 OLD_PAYOUT_OPEN"),
        (old::Left::Open("PROCESSING"), "1 OLD_PAYOUT_OPEN"),
        (old::Left::Open("NEEDS_REVIEW"), "1 OLD_PAYOUT_OPEN"),
        (
            old::Left::ClosedWithoutTheBank,
            "1 OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK",
        ),
        (
            old::Left::NotAcknowledged("CLOSED_BUT_PAID"),
            "1 OLD_PAYOUT_NOT_ACKNOWLEDGED",
        ),
        (
            old::Left::NotAcknowledged("PAID_DESPITE_REFUSAL"),
            "1 OLD_PAYOUT_NOT_ACKNOWLEDGED",
        ),
        (old::Left::ClaimNotBooked, "1 OLD_PAYOUT_CLAIM_NOT_BOOKED"),
        (
            old::Left::PayoutOfNoPayment,
            "1 OLD_PAYOUT_NOT_OF_ONE_PAYMENT",
        ),
        (
            old::Left::PayoutOfTwoPayments,
            "1 OLD_PAYOUT_NOT_OF_ONE_PAYMENT",
        ),
        (
            old::Left::WithoutAPublicId,
            "1 OLD_PAYOUT_WITHOUT_A_PUBLIC_ID",
        ),
        (
            old::Left::PaidOutNotSettled,
            "1 PAYMENT_PAID_OUT_NOT_SETTLED",
        ),
        (old::Left::RefusedAndStillPaid, "1 PAYMENT_NOT_PAID_OUT"),
        (old::Left::QuotedAndNeverTried, "1 PAYMENT_NOT_PAID_OUT"),
        (old::Left::StartedAndNeverQuoted, "1 PAYMENT_NOT_PAID_OUT"),
        (old::Left::PreparedBy0_22_0, "1 PAYMENT_NOT_PAID_OUT"),
    ] {
        let postgres = Postgres::start().await;
        let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
        old::ended(&mut connection).await;
        left.left(&mut connection).await;

        refused(&postgres, &mut connection, &[says]).await;

        assert_eq!(
            seen(&mut connection).await.newest,
            LAST_MIGRATION_OF_0_22_0,
            "{says}"
        );
    }
}

#[tokio::test]
async fn everything_that_is_left_is_counted_in_one_refusal() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
    for left in [
        old::Left::Open("PROCESSING"),
        old::Left::Open("NEEDS_REVIEW"),
        old::Left::RefusedAndStillPaid,
        old::Left::NotAcknowledged("CLOSED_BUT_PAID"),
        old::Left::PaidOutNotSettled,
    ] {
        left.left(&mut connection).await;
    }

    refused(
        &postgres,
        &mut connection,
        &[
            "2 OLD_PAYOUT_OPEN (payouts that are UNCONFIRMED, PROCESSING or NEEDS_REVIEW",
            "1 OLD_PAYOUT_NOT_ACKNOWLEDGED (",
            "3 PAYMENT_NOT_PAID_OUT (",
            "1 PAYMENT_PAID_OUT_NOT_SETTLED (",
        ],
    )
    .await;
}

#[tokio::test]
async fn the_ended_payouts_of_0_22_0_are_kept_as_they_were_and_a_second_start_changes_nothing() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
    let ended = old::ended(&mut connection).await;
    let nobody_took = old::payment(&mut connection, 7, "PAID", old::Payout::NotStarted).await;

    upgrade(&postgres.database().await).await.unwrap();

    let payouts = count(&mut connection, "SELECT count(*) FROM payout").await;
    assert_eq!(payouts, ended.payouts);
    assert_eq!(
        count(&mut connection, "SELECT count(*) FROM old_payout").await,
        payouts
    );
    assert_eq!(count(&mut connection, KEPT_AS_IT_WAS).await, payouts);
    assert_eq!(
        count(
            &mut connection,
            "SELECT count(*) FROM review_action JOIN old_payout kept USING (payout_id) \
             JOIN payout USING (payout_id) \
             WHERE kept.public_id = payout.public_id AND kept.payment_id = review_action.payment_id"
        )
        .await,
        ended.actions
    );
    let still_free: bool = sqlx::query_scalar(
        "SELECT payout_owed IS NULL AND payout_started_at IS NULL FROM payment WHERE payment_id = $1",
    )
    .bind(nobody_took)
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert!(still_free);
    let after_the_first = seen(&mut connection).await;

    upgrade(&postgres.database().await).await.unwrap();

    let after_the_second = seen(&mut connection).await;
    assert_eq!(after_the_second.newest, after_the_first.newest);
    assert_eq!(after_the_second.rows, after_the_first.rows);
}

#[tokio::test]
async fn a_database_that_handed_its_old_payouts_over_to_the_batches_goes_on() {
    let postgres = Postgres::start().await;
    let mut connection =
        old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT).await;
    let ended = old::ended(&mut connection).await;
    let of_the_batches = old::of_the_batches(&mut connection).await;

    upgrade(&postgres.database().await).await.unwrap();

    assert_eq!(
        count(&mut connection, "SELECT count(*) FROM old_payout").await,
        ended.payouts + of_the_batches.payouts
    );
    assert_eq!(
        count(&mut connection, KEPT_AS_IT_WAS).await,
        ended.payouts + of_the_batches.payouts
    );
}

#[tokio::test]
async fn a_handover_that_is_asked_or_refused_and_not_taken_is_refused() {
    for (handover, says) in [
        (old::Handover::Asked, "1 OLD_PAYOUT_HANDOVER_NOT_ENDED"),
        (old::Handover::Refused, "1 OLD_PAYOUT_HANDOVER_NOT_ENDED"),
    ] {
        let postgres = Postgres::start().await;
        let mut connection =
            old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT).await;
        old::of_the_batches(&mut connection).await;
        old::handover(&mut connection, handover).await;

        refused(&postgres, &mut connection, &[says]).await;
    }
}

#[tokio::test]
async fn a_paid_payment_of_the_old_sender_beside_the_batches_is_refused() {
    let postgres = Postgres::start().await;
    let mut connection =
        old::migrated_to(&postgres, LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT).await;
    old::of_the_batches(&mut connection).await;
    old::Left::RefusedAndStillPaid.left(&mut connection).await;
    old::Left::QuotedAndNeverTried.left(&mut connection).await;

    refused(&postgres, &mut connection, &["2 PAYMENT_NOT_PAID_OUT"]).await;
}

#[tokio::test]
async fn what_an_instance_of_0_22_0_writes_after_the_copy_refuses_the_next_start() {
    for (written, says) in [
        (
            old::WrittenBy0_22_0::ANewAttempt,
            vec![
                "1 OLD_PAYOUT_OPEN",
                "1 OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT",
            ],
        ),
        (
            old::WrittenBy0_22_0::AnAnswerOfTheBank,
            vec!["1 OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT"],
        ),
    ] {
        let postgres = Postgres::start().await;
        let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
        old::ended(&mut connection).await;
        let paid = old::payment(&mut connection, 7, "PAID", old::Payout::NotStarted).await;
        upgrade(&postgres.database().await).await.unwrap();
        written.written(&mut connection, paid).await;

        refused(&postgres, &mut connection, &says).await;
    }
}

#[tokio::test]
async fn a_payout_that_opens_between_the_check_and_the_copy_fails_the_copy_and_is_not_lost() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, THE_TABLE_IS_MADE).await;
    old::ended(&mut connection).await;
    old::Left::Open("PROCESSING").left(&mut connection).await;

    let mut starting = PgConnection::connect(&postgres.url).await.unwrap();
    let failed = postgres
        .migrations()
        .run(&mut starting)
        .await
        .expect_err("the copy took a payout that is not ended")
        .to_string();
    starting.close().await.unwrap();

    assert!(
        failed.contains("old_payout_payout_status_check"),
        "{failed}"
    );
    assert_eq!(seen(&mut connection).await.newest, THE_TABLE_IS_MADE);
    assert_eq!(
        count(&mut connection, "SELECT count(*) FROM old_payout").await,
        0
    );
    refused(&postgres, &mut connection, &["1 OLD_PAYOUT_OPEN"]).await;
}

#[tokio::test]
async fn instances_that_start_together_keep_each_old_payout_once() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
    let ended = old::ended(&mut connection).await;
    let (first, second, third) = (
        postgres.database().await,
        postgres.database().await,
        postgres.database().await,
    );

    let started = tokio::join!(upgrade(&first), upgrade(&second), upgrade(&third));

    started.0.unwrap();
    started.1.unwrap();
    started.2.unwrap();
    assert_eq!(
        count(&mut connection, "SELECT count(*) FROM old_payout").await,
        ended.payouts
    );
    assert_eq!(count(&mut connection, KEPT_AS_IT_WAS).await, ended.payouts);
}

#[tokio::test]
async fn the_statements_of_0_22_0_still_run_on_the_schema_this_release_leaves() {
    let postgres = Postgres::start().await;
    let mut connection = old::migrated_to(&postgres, LAST_MIGRATION_OF_0_22_0).await;
    old::ended(&mut connection).await;
    let paid = old::payment(&mut connection, 7, "PAID", old::Payout::NotStarted).await;
    upgrade(&postgres.database().await).await.unwrap();

    old::every_statement_of_0_22_0(&mut connection, paid).await;
}
