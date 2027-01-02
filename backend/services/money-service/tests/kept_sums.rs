mod support;

use money_service::adapter::schema::migrate;
use sqlx::{Connection, PgConnection, Row, postgres::PgQueryResult};
use support::Postgres;

const THE_RELEASE_BEFORE: i64 = 122;
const THE_INDEX: i64 = 125;
const NOT_UNIQUE: &str = "23505";
const CHECKED: &str = "23514";
const THE_INDEX_IS_USABLE: &str = "SELECT coalesce((SELECT indisvalid AND indisready FROM pg_index \
       WHERE indexrelid = to_regclass('ledger_line_posting_xid')), false)";

const A_READING: &str = "\
INSERT INTO ledger_reconciliation_run \
  (reason, algorithm_version, instance, outcome, result, started_at, deadline_at, read_at, snapshot_xmin, ended_at, \
   entries_counted, lines_counted, wallet_balances, bank_claims, scope, merchant_overflow, merchant_differences) \
VALUES ('ON_DEMAND', 3, 'here', 'COMPLETED', 'PASS', clock_timestamp(), clock_timestamp() + interval '8 seconds', \
  clock_timestamp(), 1, clock_timestamp() + interval '1 second', 0, 0, 0, 0, 'CLEAN', false, 0) \
RETURNING run_id";

const A_ROOT: &str = "\
INSERT INTO ledger_kept_sum (entries, run_id, incarnation, algorithm_version) \
SELECT 7, $1, incarnation, 3 FROM payout_control RETURNING kept_sum_id";

const MOVED: &str = "\
INSERT INTO ledger_kept_sum (built_on_kept_sum_id, root_kept_sum_id, entries, run_id) \
VALUES ($1, $2, 9, $3) ON CONFLICT (built_on_kept_sum_id) DO NOTHING";

const SEALED: &str = "\
INSERT INTO ledger_seal (root_kept_sum_id, from_kept_sum_id, to_kept_sum_id, business_date, checked_by, agrees, \
  lines_recounted, entries_recounted, run_id) \
VALUES ($1, $2, $3, $4::text::date, $5, $6, 4, 2, $7)";

const ACCOUNTS_MOVED: &str = "\
MERGE INTO ledger_account_sum kept \
USING (VALUES ('WALLET', '42', 'KRW', $1::numeric, timestamptz '2027-01-02')) \
  AS came (account_type, account_owner, currency, total, opened_at) \
ON kept.account_type = came.account_type AND kept.account_owner = came.account_owner AND kept.currency = came.currency \
WHEN MATCHED AND kept.total + came.total = 0 THEN DELETE \
WHEN MATCHED THEN UPDATE SET total = kept.total + came.total \
WHEN NOT MATCHED THEN INSERT VALUES (came.account_type, came.account_owner, came.currency, came.total, came.opened_at)";

fn refusal(answered: Result<PgQueryResult, sqlx::Error>) -> (String, String) {
    let failure = answered.expect_err("the database refuses it");
    let refused = failure
        .as_database_error()
        .unwrap_or_else(|| panic!("not a refusal of the database: {failure}"));
    (
        refused.code().unwrap_or_default().into_owned(),
        refused.constraint().unwrap_or_default().to_owned(),
    )
}

async fn a_reading(connection: &mut PgConnection) -> i64 {
    sqlx::query_scalar(A_READING)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn a_root(connection: &mut PgConnection) -> i64 {
    let run = a_reading(&mut *connection).await;
    sqlx::query_scalar(A_ROOT)
        .bind(run)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn moved(connection: &mut PgConnection, built_on: i64, root: i64) -> u64 {
    let run = a_reading(&mut *connection).await;
    sqlx::query(MOVED)
        .bind(built_on)
        .bind(root)
        .bind(run)
        .execute(connection)
        .await
        .unwrap()
        .rows_affected()
}

async fn sealed(
    connection: &mut PgConnection,
    (root, from, to): (i64, i64, i64),
    day: &str,
    checked_by: &str,
    agrees: bool,
) -> Result<PgQueryResult, sqlx::Error> {
    let run = a_reading(&mut *connection).await;
    sqlx::query(SEALED)
        .bind(root)
        .bind(from)
        .bind(to)
        .bind(day)
        .bind(checked_by)
        .bind(agrees)
        .bind(run)
        .execute(connection)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_instances_that_move_one_sum_one_moves_it() {
    let postgres = Postgres::start().await;
    let mut one = PgConnection::connect(&postgres.url).await.unwrap();
    let mut other = PgConnection::connect(&postgres.url).await.unwrap();
    let root = a_root(&mut one).await;

    let (by_one, by_other) =
        tokio::join!(moved(&mut one, root, root), moved(&mut other, root, root));

    assert_eq!(by_one + by_other, 1);
    let run = a_reading(&mut one).await;
    let without_asking = sqlx::query(
        "INSERT INTO ledger_kept_sum (built_on_kept_sum_id, root_kept_sum_id, entries, run_id) \
         VALUES ($1, $1, 9, $2)",
    )
    .bind(root)
    .bind(run)
    .execute(&mut one)
    .await;
    assert_eq!(
        refusal(without_asking),
        (
            NOT_UNIQUE.to_owned(),
            "ledger_kept_sum_has_one_next".to_owned()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_reading_writes_one_kept_sum() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let run = a_reading(&mut service).await;
    sqlx::query(A_ROOT)
        .bind(run)
        .execute(&mut service)
        .await
        .unwrap();

    let again = sqlx::query(A_ROOT).bind(run).execute(&mut service).await;

    assert_eq!(
        refusal(again),
        (
            NOT_UNIQUE.to_owned(),
            "ledger_kept_sum_one_of_a_reading".to_owned()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_root_names_where_it_was_built_and_an_increment_names_what_it_was_built_on() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let root = a_root(&mut service).await;
    let run = a_reading(&mut service).await;
    let attempts = [
        "INSERT INTO ledger_kept_sum (entries, run_id, algorithm_version) \
         VALUES (0, $1, 3 + 0 * $2)",
        "INSERT INTO ledger_kept_sum (entries, run_id, incarnation) \
         SELECT 0 * $2, $1, incarnation FROM payout_control",
        "INSERT INTO ledger_kept_sum (entries, run_id, built_on_kept_sum_id) \
         VALUES (0, $1, $2)",
        "INSERT INTO ledger_kept_sum (entries, run_id, root_kept_sum_id) \
         VALUES (0, $1, $2)",
        "INSERT INTO ledger_kept_sum (entries, run_id, built_on_kept_sum_id, root_kept_sum_id, timeline) \
         VALUES (0, $1, $2, $2, 1)",
        "INSERT INTO ledger_kept_sum (entries, run_id, built_on_kept_sum_id, root_kept_sum_id, \
           incarnation, algorithm_version) \
         SELECT 0, $1, $2, $2, incarnation, 3 FROM payout_control",
    ];

    for attempt in attempts {
        let answered = sqlx::query(attempt)
            .bind(run)
            .bind(root)
            .execute(&mut service)
            .await;
        assert_eq!(
            refusal(answered),
            (
                CHECKED.to_owned(),
                "ledger_kept_sum_is_a_root_or_an_increment".to_owned()
            ),
            "{attempt}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_is_sealed_once_under_one_root() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let root = a_root(&mut service).await;
    assert_eq!(moved(&mut service, root, root).await, 1);
    let head: i64 = sqlx::query_scalar("SELECT max(kept_sum_id) FROM ledger_kept_sum")
        .fetch_one(&mut service)
        .await
        .unwrap();
    let day = "2027-01-02";
    let of_the_day = (root, root, head);
    sealed(&mut service, of_the_day, day, "DAY_RECOUNT", true)
        .await
        .unwrap();

    let again = sealed(&mut service, of_the_day, day, "DAY_RECOUNT", true).await;

    assert_eq!(
        refusal(again),
        (NOT_UNIQUE.to_owned(), "ledger_seal_one_of_a_day".to_owned())
    );
    let backwards = sealed(
        &mut service,
        (root, head, root),
        "2027-01-03",
        "DAY_RECOUNT",
        true,
    )
    .await;
    assert_eq!(
        refusal(backwards),
        (
            CHECKED.to_owned(),
            "ledger_seal_ends_where_it_starts_or_later".to_owned()
        )
    );
    sealed(&mut service, of_the_day, day, "FULL_READING", true)
        .await
        .unwrap();
    sealed(
        &mut service,
        (root, head, head),
        "2027-01-03",
        "DAY_RECOUNT",
        true,
    )
    .await
    .unwrap();
    let rebuilt = a_root(&mut service).await;
    sealed(
        &mut service,
        (rebuilt, rebuilt, rebuilt),
        day,
        "DAY_RECOUNT",
        true,
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_that_does_not_agree_is_kept_after_one_of_the_day_that_did() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let root = a_root(&mut service).await;

    for checked_by in ["DAY_RECOUNT", "FULL_READING"] {
        for agrees in [true, false, false] {
            sealed(
                &mut service,
                (root, root, root),
                "2027-01-02",
                checked_by,
                agrees,
            )
            .await
            .unwrap_or_else(|failure| panic!("{checked_by} {agrees}: {failure}"));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_comes_back_to_zero_keeps_no_row() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let kept = "SELECT total::bigint FROM ledger_account_sum";

    for (came, left) in [(-500_i64, vec![-500_i64]), (200, vec![-300]), (300, vec![])] {
        sqlx::query(ACCOUNTS_MOVED)
            .bind(came)
            .execute(&mut service)
            .await
            .unwrap();
        let totals: Vec<i64> = sqlx::query_scalar(kept)
            .fetch_all(&mut service)
            .await
            .unwrap();
        assert_eq!(totals, left, "after {came}");
    }

    let zero = sqlx::query(ACCOUNTS_MOVED)
        .bind(0_i64)
        .execute(&mut service)
        .await;
    assert_eq!(
        refusal(zero),
        (
            CHECKED.to_owned(),
            "ledger_account_sum_is_not_zero".to_owned()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kept_part_of_a_total_is_whole_and_within_what_its_reading_read() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let run = a_reading(&mut service).await;
    let insert = "INSERT INTO ledger_reconciliation_total \
        (run_id, account_type, currency, total, lines, open_items, kept_total, kept_lines) \
        VALUES ($1, $2, 'KRW', 10, 3, 0, $3::bigint, $4)";

    for (kept_total, kept_lines) in [
        (Some(10_i64), None),
        (None, Some(3_i64)),
        (Some(10), Some(4)),
        (Some(10), Some(-1)),
    ] {
        let answered = sqlx::query(insert)
            .bind(run)
            .bind("BANK")
            .bind(kept_total)
            .bind(kept_lines)
            .execute(&mut service)
            .await;
        assert_eq!(
            refusal(answered),
            (
                CHECKED.to_owned(),
                "ledger_reconciliation_total_kept_part_is_whole".to_owned()
            ),
            "{kept_total:?} {kept_lines:?}"
        );
    }
    for (account_type, kept_total, kept_lines) in [
        ("BANK", Some(10_i64), Some(3_i64)),
        ("WALLET", Some(0), Some(0)),
        ("FEE_REVENUE", None, None),
    ] {
        sqlx::query(insert)
            .bind(run)
            .bind(account_type)
            .bind(kept_total)
            .bind(kept_lines)
            .execute(&mut service)
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_release_before_gets_empty_tables_and_columns_and_checked_constraints() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut owner)
        .await
        .unwrap();
    let run = a_reading(&mut owner).await;
    sqlx::query(
        "INSERT INTO ledger_reconciliation_total (run_id, account_type, currency, total, lines, open_items) \
         VALUES ($1, 'BANK', 'KRW', 10, 3, 0)",
    )
    .bind(run)
    .execute(&mut owner)
    .await
    .unwrap();

    postgres.migrations().run(&mut owner).await.unwrap();

    let empty: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM ledger_kept_sum) AND NOT EXISTS (SELECT 1 FROM ledger_account_sum) \
           AND NOT EXISTS (SELECT 1 FROM ledger_seal) \
           AND (SELECT bool_and(num_nulls(run.built_on_kept_sum_id, run.increment_lines, run.tail_lines, \
                  run.sums_agree, total.kept_total, total.kept_lines) = 6) \
                FROM ledger_reconciliation_run run JOIN ledger_reconciliation_total total USING (run_id))",
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert!(empty);
    let not_checked: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint WHERE NOT convalidated AND conrelid IN \
           ('ledger_kept_sum'::regclass, 'ledger_account_sum'::regclass, 'ledger_seal'::regclass, \
            'ledger_reconciliation_run'::regclass, 'ledger_reconciliation_total'::regclass)",
    )
    .fetch_all(&mut owner)
    .await
    .unwrap();
    assert_eq!(not_checked, Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_came_into_the_journal_since_a_transaction_id_is_found_by_the_index() {
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) VALUES ('many', now(), '1'); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, posting_xid) \
         SELECT 'many', 'BANK', 'jaypay', 1, (1000 + place)::text::xid8 FROM generate_series(1, 20000) place; \
         ANALYZE ledger_line",
    )
    .execute(&mut owner)
    .await
    .unwrap();
    let usable: bool = sqlx::query_scalar(THE_INDEX_IS_USABLE)
        .fetch_one(&mut owner)
        .await
        .unwrap();
    assert!(usable);
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();

    let plan = sqlx::query(
        "EXPLAIN SELECT account_type, currency, sum(amount), count(*) FROM ledger_line \
         WHERE posting_xid >= '20900'::xid8 GROUP BY account_type, currency",
    )
    .fetch_all(&mut service)
    .await
    .unwrap()
    .iter()
    .map(|row| row.get::<String, _>(0))
    .collect::<Vec<_>>()
    .join("\n");

    assert!(plan.contains("ledger_line_posting_xid"), "{plan}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_index_of_the_lines_is_built_again_after_an_interrupted_build() {
    let postgres = Postgres::start_unmigrated().await;
    let database = postgres.owner().await;
    database.migrate(postgres.migrations()).await.unwrap();
    postgres.handed_to_the_owner().await;
    let migrator = postgres.migrator().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query(
        "UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'ledger_line_posting_xid'::regclass",
    )
    .execute(&mut owner)
    .await
    .unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
        .bind(THE_INDEX)
        .execute(&mut owner)
        .await
        .unwrap();

    migrate(&migrator).await.unwrap();

    let usable: bool = sqlx::query_scalar(THE_INDEX_IS_USABLE)
        .fetch_one(&mut owner)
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
