mod support;

use serde_json::Value;
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::Postgres;

const THE_LAST_OF_0_22_0: i64 = 56;
const A_REFUND_LINE_THAT_WAS_NOT_TURNED: &str =
    "UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL";
const A_STOP_IN_FORCE: &str = "\
INSERT INTO payout_stop (reason, stopped_at) VALUES ('The ledger does not reconcile', now())";
const A_PERMIT: &str = "\
INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor, closed_at, closed_as) \
VALUES ('BANK_SEND', 0, 'settlement-of-before', 'of-before', now(), 'RETURNED')";
const A_HANDOVER_THAT_WAS_RESUMED: &str = "\
INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
VALUES (gen_random_uuid(), 'RESUMED', 'admin-kim', '{}')";
const A_PAYOUT_THAT_WAS_PAID: &str = "\
INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, \
  requested_at, answered_at, public_id) \
VALUES ('settlement-of-before', 7, 1, 'jaybank', '100-1', 'PAID', now() - interval '1 day', \
  now() - interval '1 day', gen_random_uuid())";
const IN_THE_MIDDLE_OF_THE_HANDOVER: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = md5('nothing in force'), environment = 'test', paused_at = now(), \
  paused_by = 'admin-kim', pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops'";
const HANDED_OVER_BY_0_21_0: &str = include_str!("fixtures/handed_over_by_0_21_0.json");
const WHAT_0_21_0_NEEDS_TO_END_THE_HANDOVER: &str = "\
SELECT to_regclass('payout_handover_receipt') IS NOT NULL AND EXISTS ( \
  SELECT 1 FROM pg_trigger WHERE tgname = 'payment_takes_the_order_of_its_session')";
const NEWEST: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";

async fn as_0_22_0_leaves_it(postgres: &Postgres) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_LAST_OF_0_22_0, &mut connection)
        .await
        .unwrap();
    connection
}

#[tokio::test]
async fn a_database_0_22_0_did_not_start_on_is_refused_and_keeps_what_0_21_0_needs() {
    for (left_before, code) in [
        (A_REFUND_LINE_THAT_WAS_NOT_TURNED, "REFUND_LINE_NOT_TURNED"),
        (A_STOP_IN_FORCE, "NOT_HANDED_OVER"),
        (A_PERMIT, "NOT_HANDED_OVER"),
        (A_HANDOVER_THAT_WAS_RESUMED, "NOT_HANDED_OVER"),
        (A_PAYOUT_THAT_WAS_PAID, "NOT_HANDED_OVER"),
        (IN_THE_MIDDLE_OF_THE_HANDOVER, "HANDOVER_NOT_ENDED"),
    ] {
        let postgres = Postgres::start().await;
        let mut connection = as_0_22_0_leaves_it(&postgres).await;
        sqlx::raw_sql(left_before)
            .execute(&mut connection)
            .await
            .unwrap();

        let refused = postgres
            .migrations()
            .run(&mut connection)
            .await
            .expect_err(left_before)
            .to_string();

        assert!(refused.contains(&format!("{code}: ")), "{refused}");
        assert!(refused.contains("blob/v0.21.0/docs/runbooks/"), "{refused}");
        let still_there: bool = sqlx::query_scalar(WHAT_0_21_0_NEEDS_TO_END_THE_HANDOVER)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert!(still_there, "{left_before}");
        let newest: i64 = sqlx::query_scalar(NEWEST)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert_eq!(newest, THE_LAST_OF_0_22_0, "{left_before}");
    }
}

#[tokio::test]
async fn a_database_that_was_handed_over_goes_on_with_its_stops_as_history() {
    let postgres = Postgres::start().await;
    let mut connection = as_0_22_0_leaves_it(&postgres).await;
    let handed_over: Value = serde_json::from_str(HANDED_OVER_BY_0_21_0).unwrap();
    sqlx::raw_sql("DELETE FROM payout_authority")
        .execute(&mut connection)
        .await
        .unwrap();
    for table in ["payout_authority", "payout_authority_change", "payout_stop"] {
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {table} OVERRIDING SYSTEM VALUE \
             SELECT * FROM jsonb_populate_recordset(NULL::{table}, $1)"
        )))
        .bind(&handed_over[table])
        .execute(&mut connection)
        .await
        .unwrap();
    }
    sqlx::raw_sql(A_PAYOUT_THAT_WAS_PAID)
        .execute(&mut connection)
        .await
        .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let stops: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_stop")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(
        usize::try_from(stops).unwrap(),
        handed_over["payout_stop"].as_array().unwrap().len()
    );
}
