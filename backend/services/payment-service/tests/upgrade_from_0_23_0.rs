mod support;

use payment_service::upgrade;
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use support::{Postgres, old_payouts as old};

const LAST_MIGRATION_OF_0_22_0: i64 = 55;
const LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT: i64 = 82;
const THE_TABLE_IS_MADE: i64 = 83;
const LAST_MIGRATION_OF_0_23_0: i64 = 84;
const THE_CHECK_OF_THE_OLD_WORK: i64 = 85;
const THE_CHECK_OF_THE_REFUNDS: i64 = 86;
const REFUND_CONTROLS_OF_0_23_0: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/refund-controls.md";
const A_REFUND: &str = "\
INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
  merchant_share, reason, requester_kind, requester, refund_status, requested_at) \
VALUES ($1, 7, 1, gen_random_uuid()::text, 2000, 50, 1950, 'DUPLICATE', 'MERCHANT', '7', $2, now())";
const NOT_THROUGH_0_23_0: &str = "NOT_UPGRADED_THROUGH_0_23_0";
const OLD_PAYOUTS_NOT_ENDED: &str = "OLD_PAYOUTS_NOT_ENDED";
const RUNBOOK_OF_0_23_0: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/old-payouts-before-0-23-0.md";
const RUNBOOK: &str = "docs/runbooks/old-payouts-before-0-23-0.md";
const HANDOVER: &str = "docs/runbooks/payout-authority-cutover.md";
const REFUND_LINE: &str = "docs/runbooks/refund-line-by-ledger.md";
const TABLE_OF_THE_MIGRATIONS: &str = "\
CREATE TABLE _sqlx_migrations (version bigint PRIMARY KEY, description text NOT NULL, \
  installed_on timestamptz NOT NULL DEFAULT now(), success boolean NOT NULL, \
  checksum bytea NOT NULL, execution_time bigint NOT NULL)";
const NEWEST: &str = "SELECT max(version) FROM _sqlx_migrations WHERE success";
const EVERY_ROW: &str = "\
SELECT string_agg(format('SELECT %L || md5(coalesce(jsonb_agg(to_jsonb(kept) ORDER BY to_jsonb(kept)::text)::text, '''')) FROM %I kept', \
                         tablename || ':', tablename), ' UNION ALL ' ORDER BY tablename) \
FROM pg_tables WHERE schemaname = 'public'";
const SCHEMA: &str = "\
SELECT md5(string_agg(table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable, ',' \
                      ORDER BY table_name, column_name)) \
FROM information_schema.columns WHERE table_schema = 'public'";
const TABLES_0_23_0_READS: [&str; 6] = [
    "payout",
    "payout_payment",
    "payout_stop",
    "refund_line_authority",
    "old_payout",
    "old_payout_handover",
];
const PAUSED: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = 'digest', environment = 'test', paused_at = now(), paused_by = 'admin-kim', \
  pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops', evidence = NULL, \
  held_at = NULL, held_by = NULL, hold_reason = NULL, activation = NULL, finalized_at = NULL, \
  finalized_by = NULL";
const NEVER_HANDED_OVER: &str = "\
UPDATE payout_authority SET state = 'LEGACY', cutover_id = NULL, source = NULL, source_digest = NULL, \
  environment = NULL, paused_at = NULL, paused_by = NULL, pause_reason_code = NULL, \
  pause_reason = NULL, pause_reference = NULL, evidence = NULL, held_at = NULL, held_by = NULL, \
  hold_reason = NULL, activation = NULL, finalized_at = NULL, finalized_by = NULL";

#[derive(Debug, PartialEq)]
struct Seen {
    newest: Option<i64>,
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

async fn of_0_23_0(postgres: &Postgres) -> PgConnection {
    let mut connection =
        old::migrated_to(postgres, LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT).await;
    old::ended(&mut connection).await;
    old::of_the_batches(&mut connection).await;
    connection
}

async fn through_0_23_0(postgres: &Postgres, connection: &mut PgConnection) {
    postgres
        .migrations()
        .run_to(LAST_MIGRATION_OF_0_23_0, connection)
        .await
        .unwrap();
}

async fn changes(connection: &mut PgConnection, statement: &'static str, rows: u64) {
    let changed = sqlx::query(statement).execute(connection).await.unwrap();
    assert_eq!(changed.rows_affected(), rows, "{statement}");
}

async fn refused_by_the_check(postgres: &Postgres, connection: &mut PgConnection, says: &[&str]) {
    let before = seen(connection).await;
    assert_eq!(before.newest, Some(LAST_MIGRATION_OF_0_23_0));

    let refused = upgrade(&postgres.database().await)
        .await
        .expect_err(&says.join(", "))
        .to_string();

    for said in says {
        assert!(refused.contains(said), "{said}: {refused}");
    }
    assert_eq!(seen(connection).await, before, "{refused}");
}

#[tokio::test]
async fn a_database_that_did_not_go_through_0_23_0_is_refused_before_anything_changes() {
    for version in [
        LAST_MIGRATION_OF_0_22_0,
        LAST_MIGRATION_OF_0_22_0 + 1,
        LAST_MIGRATION_BEFORE_THE_OLD_PAYOUTS_ARE_KEPT,
        THE_TABLE_IS_MADE,
    ] {
        let postgres = Postgres::start().await;
        let mut connection = old::migrated_to(&postgres, version).await;
        old::ended(&mut connection).await;
        let before = seen(&mut connection).await;
        assert_eq!(before.newest, Some(version));

        let refused = upgrade(&postgres.database().await)
            .await
            .expect_err("a database that 0.23.0 did not finish was upgraded")
            .to_string();

        assert!(
            refused.starts_with(&format!("{NOT_THROUGH_0_23_0}: ")),
            "{version}: {refused}"
        );
        assert!(refused.contains("Nothing was changed"), "{refused}");
        assert!(refused.contains(RUNBOOK_OF_0_23_0), "{refused}");
        assert_eq!(seen(&mut connection).await, before, "{version}");
    }
}

#[tokio::test]
async fn a_new_database_and_one_that_stopped_before_its_first_migration_are_migrated() {
    let new = Postgres::start().await;
    upgrade(&new.database().await).await.unwrap();

    let stopped = Postgres::start().await;
    let mut connection = PgConnection::connect(&stopped.url).await.unwrap();
    sqlx::raw_sql(TABLE_OF_THE_MIGRATIONS)
        .execute(&mut connection)
        .await
        .unwrap();
    upgrade(&stopped.database().await).await.unwrap();

    let newest = new.migrations().iter().map(|one| one.version).max();
    assert!(newest >= Some(THE_CHECK_OF_THE_OLD_WORK));
    assert_eq!(seen(&mut connection).await.newest, newest);
    let mut connection = PgConnection::connect(&new.url).await.unwrap();
    assert_eq!(seen(&mut connection).await.newest, newest);
}

#[tokio::test]
async fn instances_that_start_together_on_a_new_database_all_start() {
    let postgres = Postgres::start().await;
    let (first, second, third) = (
        postgres.database().await,
        postgres.database().await,
        postgres.database().await,
    );

    let started = tokio::join!(upgrade(&first), upgrade(&second), upgrade(&third));

    started.0.unwrap();
    started.1.unwrap();
    started.2.unwrap();
}

#[tokio::test]
async fn a_database_of_0_23_0_is_upgraded_with_its_old_tables_and_a_second_start_changes_nothing() {
    let postgres = Postgres::start().await;
    let mut connection = of_0_23_0(&postgres).await;
    through_0_23_0(&postgres, &mut connection).await;
    let of_0_23_0 = seen(&mut connection).await;
    let (first, second, third) = (
        postgres.database().await,
        postgres.database().await,
        postgres.database().await,
    );

    let started = tokio::join!(upgrade(&first), upgrade(&second), upgrade(&third));

    started.0.unwrap();
    started.1.unwrap();
    started.2.unwrap();
    let upgraded = seen(&mut connection).await;
    assert!(upgraded.newest >= Some(THE_CHECK_OF_THE_OLD_WORK));
    for table in TABLES_0_23_0_READS {
        let kept = |seen: &Seen| {
            seen.rows
                .iter()
                .find(|row| row.starts_with(&format!("{table}:")))
                .cloned()
                .unwrap()
        };
        assert_eq!(kept(&upgraded), kept(&of_0_23_0));
    }

    upgrade(&postgres.database().await).await.unwrap();

    assert_eq!(seen(&mut connection).await, upgraded);
}

#[tokio::test]
async fn a_payout_0_22_0_wrote_after_the_old_payouts_were_kept_is_refused_and_nothing_changes() {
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
        let mut connection = of_0_23_0(&postgres).await;
        let paid = old::payment(&mut connection, 7, "PAID", old::Payout::NotStarted).await;
        through_0_23_0(&postgres, &mut connection).await;
        written.written(&mut connection, paid).await;

        let mut says = says;
        says.extend([OLD_PAYOUTS_NOT_ENDED, "Nothing was changed", RUNBOOK]);
        refused_by_the_check(&postgres, &mut connection, &says).await;
    }
}

#[tokio::test]
async fn a_handover_that_is_asked_or_refused_and_not_taken_is_refused_and_nothing_changes() {
    for handover in [old::Handover::Asked, old::Handover::Refused] {
        let postgres = Postgres::start().await;
        let mut connection = of_0_23_0(&postgres).await;
        old::handover(&mut connection, handover).await;
        through_0_23_0(&postgres, &mut connection).await;

        refused_by_the_check(
            &postgres,
            &mut connection,
            &[
                OLD_PAYOUTS_NOT_ENDED,
                "Left: 1 OLD_PAYOUT_HANDOVER_NOT_ENDED,",
                RUNBOOK,
            ],
        )
        .await;
    }
}

#[tokio::test]
async fn old_work_in_the_tables_this_release_stops_reading_is_refused_and_nothing_changes() {
    for (left, rows, says) in [
        (
            "DELETE FROM payout_payment WHERE payout_id = (SELECT min(payout_id) FROM payout)",
            1,
            "Left: 1 OLD_PAYOUT_NOT_OF_ONE_PAYMENT,",
        ),
        (
            "UPDATE payout SET public_id = NULL WHERE payout_id = (SELECT min(payout_id) FROM payout)",
            1,
            "Left: 1 OLD_PAYOUT_WITHOUT_A_PUBLIC_ID,",
        ),
        (
            "UPDATE payout_preparation SET batch_source = 'QUOTE' \
             WHERE payment_id = (SELECT min(payment_id) FROM payout_preparation WHERE batch_source = 'HANDOVER')",
            1,
            "Left: 1 OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK,",
        ),
        (
            "DELETE FROM old_payout_handover \
             WHERE payment_id = (SELECT min(payment_id) FROM payout_preparation WHERE batch_source = 'HANDOVER')",
            1,
            "Left: 1 OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK,",
        ),
    ] {
        let postgres = Postgres::start().await;
        let mut connection = of_0_23_0(&postgres).await;
        through_0_23_0(&postgres, &mut connection).await;
        changes(&mut connection, left, rows).await;

        refused_by_the_check(
            &postgres,
            &mut connection,
            &[OLD_PAYOUTS_NOT_ENDED, says, "Nothing was changed", RUNBOOK],
        )
        .await;
    }
}

#[tokio::test]
async fn a_database_that_0_21_0_did_not_hand_over_is_refused_and_nothing_changes() {
    for (left, says, runbook) in [
        (
            "UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL",
            "REFUND_LINE_NOT_TURNED: ",
            REFUND_LINE,
        ),
        (PAUSED, "HANDOVER_NOT_ENDED: ", HANDOVER),
        (NEVER_HANDED_OVER, "NOT_HANDED_OVER: ", HANDOVER),
    ] {
        let postgres = Postgres::start().await;
        let mut connection = of_0_23_0(&postgres).await;
        through_0_23_0(&postgres, &mut connection).await;
        changes(&mut connection, left, 1).await;

        refused_by_the_check(
            &postgres,
            &mut connection,
            &[says, "Nothing was changed", runbook],
        )
        .await;
    }
}

async fn refund(connection: &mut PgConnection, status: &str) {
    let paid = old::payment(connection, 7, "PAID", old::Payout::NotStarted).await;
    sqlx::query(A_REFUND)
        .bind(paid)
        .bind(status)
        .execute(connection)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_database_with_a_refund_that_waits_for_a_wallet_is_refused_and_the_refund_is_left_as_it_is()
 {
    let postgres = Postgres::start().await;
    let mut connection = of_0_23_0(&postgres).await;
    through_0_23_0(&postgres, &mut connection).await;
    for status in ["REQUESTED", "NO_WALLET_TO_RECEIVE", "NO_WALLET_TO_RECEIVE"] {
        refund(&mut connection, status).await;
    }
    let before = seen(&mut connection).await;

    let refused = upgrade(&postgres.database().await)
        .await
        .expect_err("a refund that waits for a wallet was taken")
        .to_string();

    for said in [
        "REFUND_WAITS_FOR_A_WALLET: 2 refunds",
        "Nothing was changed",
        REFUND_CONTROLS_OF_0_23_0,
    ] {
        assert!(refused.contains(said), "{said}: {refused}");
    }
    let after = seen(&mut connection).await;
    assert_eq!(after.newest, Some(THE_CHECK_OF_THE_OLD_WORK));
    assert_eq!(after.schema, before.schema);
    let but_the_migrations = |seen: &Seen| {
        seen.rows
            .iter()
            .filter(|row| !row.starts_with("_sqlx_migrations:"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(but_the_migrations(&after), but_the_migrations(&before));
}

#[tokio::test]
async fn a_database_whose_refunds_wait_for_no_wallet_passes_the_check_of_the_refunds() {
    let postgres = Postgres::start().await;
    let mut connection = of_0_23_0(&postgres).await;
    through_0_23_0(&postgres, &mut connection).await;
    for status in ["REQUESTED", "AWAITING_APPROVAL", "SUCCEEDED", "REFUSED"] {
        refund(&mut connection, status).await;
    }
    let before = seen(&mut connection).await;

    upgrade(&postgres.database().await).await.unwrap();

    let after = seen(&mut connection).await;
    assert!(after.newest >= Some(THE_CHECK_OF_THE_REFUNDS));
    let refunds = |seen: &Seen| {
        seen.rows
            .iter()
            .find(|row| row.starts_with("refund:"))
            .cloned()
            .unwrap()
    };
    assert_eq!(refunds(&after), refunds(&before));
}
