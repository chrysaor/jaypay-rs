mod support;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use sqlx::{Connection, PgConnection};
use support::Postgres;
use tokio::time::{Instant, sleep};

const THE_RELEASE_BEFORE: i64 = 48;
const THE_MIGRATION_OF_THE_TURN: i64 = 49;
const NOT_TURNED: &str = "REFUND_LINE_NOT_TURNED";
const THE_TURN: &str = include_str!("../migrations/0049_refund_line_of_a_new_database.sql");
const LINE: &str = "SELECT mode, activated_at::text FROM refund_line_authority";
const A_REFUND_THAT_WAS_NEVER_SENT: &str = "\
WITH paid AS ( \
  INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
    fee_rate_basis_points, fee, payout, payment_status, requested_at) \
  VALUES ('of-the-release-before', 1, 2, 10000, 250, 250, 9750, 'PAID', now()) RETURNING payment_id) \
INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
  merchant_share, reason, requester_kind, requester, refund_status, requested_at) \
SELECT payment_id, 2, 1, 'of-the-release-before', 2000, 50, 1950, 'DUPLICATE', 'STAFF', 'kim', \
  'REQUESTED', now() FROM paid";
const IT_WAS_SENT_THE_EARLIER_WAY: &str = "UPDATE refund SET ledger_attempts = 1, line_mode = 'LEGACY', \
  asked_after_payout = after_payout";
const IT_WAS_SENT_BEFORE_THE_MODE_WAS_KEPT: &str = "UPDATE refund SET ledger_attempts = 1";
const IT_WAS_RECORDED_BEFORE_ATTEMPTS_WERE_COUNTED: &str = "UPDATE refund SET \
  refund_status = 'SUCCEEDED', concluded_at = now(), \
  ledger_entry_key = concat_ws(':', 'refund', payment_id, refund_id)";
const IT_FOUND_NO_WALLET_BEFORE_ATTEMPTS_WERE_COUNTED: &str =
    "UPDATE refund SET refund_status = 'NO_WALLET_TO_RECEIVE'";
const THE_RELEASE_BEFORE_TURNED_IT: &str = "UPDATE refund_line_authority SET mode = 'LEDGER', \
  activated_at = now() - interval '1 day'";
const THE_LINE_AS_THE_RELEASE_BEFORE_READS_IT: &str =
    "SELECT mode FROM refund_line_authority FOR SHARE";
const WAITS_FOR_THE_LINE: &str = "SELECT count(*) FROM pg_stat_activity \
  WHERE wait_event_type = 'Lock' AND query LIKE '%refund_line_authority%' \
    AND pid <> pg_backend_pid()";
const IT_ENDS_WITHIN: Duration = Duration::from_secs(4);

type Line = (String, Option<String>);

async fn of_the_release_before(postgres: &Postgres) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    connection
}

async fn line(connection: &mut PgConnection) -> Line {
    sqlx::query_as(LINE).fetch_one(connection).await.unwrap()
}

async fn ran(connection: &mut PgConnection, sql: &'static str) {
    sqlx::raw_sql(sql).execute(connection).await.unwrap();
}

async fn someone_waits_for_the_line(connection: &mut PgConnection, ended: &AtomicBool) {
    let asked = Instant::now();
    while sqlx::query_scalar::<_, i64>(WAITS_FOR_THE_LINE)
        .fetch_one(&mut *connection)
        .await
        .unwrap()
        == 0
    {
        assert!(!ended.load(Ordering::SeqCst), "nobody waited for the line");
        assert!(
            asked.elapsed() < IT_ENDS_WITHIN,
            "nobody asked for the line"
        );
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_database_that_never_sent_a_refund_lets_the_ledger_decide() {
    for before in ["SELECT 1", A_REFUND_THAT_WAS_NEVER_SENT] {
        let postgres = Postgres::start().await;
        let mut connection = of_the_release_before(&postgres).await;
        ran(&mut connection, before).await;
        assert_eq!(line(&mut connection).await, ("LEGACY".to_owned(), None));

        postgres.migrations().run(&mut connection).await.unwrap();

        let (mode, activated_at) = line(&mut connection).await;
        assert_eq!(mode, "LEDGER", "after {before}");
        assert!(activated_at.is_some(), "after {before}");
    }
}

#[tokio::test]
async fn a_database_that_sent_a_refund_is_left_as_it_is() {
    for sent in [
        IT_WAS_SENT_THE_EARLIER_WAY,
        IT_WAS_SENT_BEFORE_THE_MODE_WAS_KEPT,
        IT_WAS_RECORDED_BEFORE_ATTEMPTS_WERE_COUNTED,
        IT_FOUND_NO_WALLET_BEFORE_ATTEMPTS_WERE_COUNTED,
    ] {
        let postgres = Postgres::start().await;
        let mut connection = of_the_release_before(&postgres).await;
        ran(&mut connection, A_REFUND_THAT_WAS_NEVER_SENT).await;
        ran(&mut connection, sent).await;

        postgres
            .migrations()
            .run_to(THE_MIGRATION_OF_THE_TURN, &mut connection)
            .await
            .unwrap();

        assert_eq!(
            line(&mut connection).await,
            ("LEGACY".to_owned(), None),
            "after {sent}"
        );
        let refused = postgres
            .migrations()
            .run(&mut connection)
            .await
            .expect_err("a database that was not turned was migrated to this release")
            .to_string();
        assert!(refused.contains(NOT_TURNED), "{refused}");
        assert_eq!(
            line(&mut connection).await,
            ("LEGACY".to_owned(), None),
            "after {sent}"
        );
    }
}

#[tokio::test]
async fn a_database_the_release_before_turned_keeps_the_time_it_was_turned() {
    let postgres = Postgres::start().await;
    let mut connection = of_the_release_before(&postgres).await;
    ran(&mut connection, THE_RELEASE_BEFORE_TURNED_IT).await;
    let before = line(&mut connection).await;

    postgres.migrations().run(&mut connection).await.unwrap();

    assert_eq!(line(&mut connection).await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_release_before_sends_while_the_migration_waits_keeps_the_database_as_it_is() {
    let postgres = Postgres::start().await;
    let mut connection = of_the_release_before(&postgres).await;
    ran(&mut connection, A_REFUND_THAT_WAS_NEVER_SENT).await;
    let mut other = PgConnection::connect(&postgres.url).await.unwrap();
    let mut sending = other.begin().await.unwrap();
    ran(&mut sending, THE_LINE_AS_THE_RELEASE_BEFORE_READS_IT).await;
    ran(&mut sending, IT_WAS_SENT_THE_EARLIER_WAY).await;
    let migrations = postgres.migrations();
    let mut migrator = PgConnection::connect(&postgres.url).await.unwrap();
    let ended = AtomicBool::new(false);
    let migration = async {
        migrations
            .run_to(THE_MIGRATION_OF_THE_TURN, &mut migrator)
            .await
            .unwrap();
        ended.store(true, Ordering::SeqCst);
    };
    let sent = async {
        someone_waits_for_the_line(&mut connection, &ended).await;
        sending.commit().await.unwrap();
    };

    tokio::join!(migration, sent);

    assert_eq!(line(&mut connection).await, ("LEGACY".to_owned(), None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_release_before_begins_while_the_migration_runs_is_sent_by_the_ledger() {
    let postgres = Postgres::start().await;
    let mut connection = of_the_release_before(&postgres).await;
    ran(&mut connection, A_REFUND_THAT_WAS_NEVER_SENT).await;
    let mut migrator = PgConnection::connect(&postgres.url).await.unwrap();
    let mut turning = migrator.begin().await.unwrap();
    ran(&mut turning, THE_TURN).await;
    let mut other = PgConnection::connect(&postgres.url).await.unwrap();
    let ended = AtomicBool::new(false);
    let begun = async {
        let mode: String = sqlx::query_scalar(THE_LINE_AS_THE_RELEASE_BEFORE_READS_IT)
            .fetch_one(&mut other)
            .await
            .unwrap();
        ended.store(true, Ordering::SeqCst);
        mode
    };
    let turned = async {
        someone_waits_for_the_line(&mut connection, &ended).await;
        turning.commit().await.unwrap();
    };

    let (mode, ()) = tokio::join!(begun, turned);

    assert_eq!(mode, "LEDGER");
}
