mod support;

use payment_service::{LAST_MIGRATION_OF_0_22_0, upgrade};
use serde_json::Value;
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::Postgres;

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
const THE_SETTLED_PAYMENT_OF_THAT_PAYOUT: &str = "\
WITH settled AS ( \
  INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
    fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, settled_at, public_id) \
  VALUES ('payment-of-before', 1, 7, 1, 0, 0, 1, 'SETTLED', now() - interval '2 days', \
    now() - interval '2 days', now() - interval '1 day', gen_random_uuid()) \
  RETURNING payment_id) \
INSERT INTO payout_payment (payout_id, payment_id, attempt) \
SELECT payout.payout_id, settled.payment_id, 1 FROM payout, settled \
WHERE payout.request_id = 'settlement-of-before'";
const IN_THE_MIDDLE_OF_THE_HANDOVER: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = md5('nothing in force'), environment = 'test', paused_at = now(), \
  paused_by = 'admin-kim', pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops'";
const HANDED_OVER_BY_0_21_0: &str = include_str!("fixtures/handed_over_by_0_21_0.json");
const WHAT_0_21_0_NEEDS_TO_END_THE_HANDOVER: &str = "\
SELECT to_regclass('payout_handover_receipt') IS NOT NULL AND EXISTS ( \
  SELECT 1 FROM pg_trigger WHERE tgname = 'payment_takes_the_order_of_its_session')";
const A_PASS_OF_0_22_0: &str = "\
INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at, \
  phase, ended_at, findings, result) VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 0, 'INCOMPLETE')";
const NEWEST: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";

async fn as_0_22_0_leaves_it(postgres: &Postgres) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(LAST_MIGRATION_OF_0_22_0, &mut connection)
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

        let refused = upgrade(&postgres.database().await)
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
        assert_eq!(newest, LAST_MIGRATION_OF_0_22_0, "{left_before}");
        let jobs: bool = sqlx::query_scalar("SELECT to_regclass('scheduled_job') IS NOT NULL")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert!(!jobs, "{left_before}");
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
    sqlx::raw_sql(THE_SETTLED_PAYMENT_OF_THAT_PAYOUT)
        .execute(&mut connection)
        .await
        .unwrap();

    sqlx::raw_sql(A_PASS_OF_0_22_0)
        .execute(&mut connection)
        .await
        .unwrap();

    upgrade(&postgres.database().await).await.unwrap();

    let passes: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT started_by, asked_by_change, stop_asked_by_change FROM payment_ledger_pass",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(passes, [("TIMER".to_owned(), None, None)]);
    let jobs: Vec<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT job_name, paused_by_change, run_asked_by_change FROM scheduled_job ORDER BY job_name")
            .fetch_all(&mut connection)
            .await
            .unwrap();
    assert_eq!(
        jobs,
        [
            ("check-payments-against-the-ledger".to_owned(), None, None),
            ("designate-first-payout-accounts".to_owned(), None, None),
            ("pay-merchants-by-batch".to_owned(), None, None),
        ]
    );
    let not_validated: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint WHERE NOT convalidated \
         AND conrelid IN ('payment_ledger_pass'::regclass, 'scheduled_job'::regclass, 'scheduled_job_change'::regclass)",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    assert_eq!(not_validated, [] as [String; 0]);

    let stops: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_stop")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(
        usize::try_from(stops).unwrap(),
        handed_over["payout_stop"].as_array().unwrap().len()
    );
}
