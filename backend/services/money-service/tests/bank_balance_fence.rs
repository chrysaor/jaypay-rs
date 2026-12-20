mod support;

use std::time::Duration;

use jaypay_common::database::Database;
use money_service::adapter::schema::{SchemaFailed, migrate};
use sqlx::{PgPool, Postgres as Pg, Transaction};
use support::{
    Postgres,
    previous_release::{
        COMPLETED_BY_THE_RELEASES_BEFORE, NOT_ANSWERED_BY_THE_RELEASES_BEFORE,
        NOT_READ_BY_THE_RELEASES_BEFORE, NOT_RECONCILED_BY_THE_RELEASES_BEFORE,
        OBSERVED_BY_THE_RELEASE_BEFORE,
    },
};
use tokio::time::sleep;

const FENCE: i64 = 60;
const REPAIR: i64 = 62;
const RETIREMENT: i64 = 63;
const FENCE_LOCKS_FOR_AT_MOST: Duration = Duration::from_secs(5);

const EVIDENCE: &str = "bank_balance_comparison_completed_with_its_evidence";
const PENDING: &str = "bank_balance_comparison_pending_without_completion";
const ONLY_BEFORE_IT: &str = "bank_balance_comparison_before_the_fence_only_before_it";
const OF_ITS_DAY: &str = "bank_balance_comparison_evidence_is_of_its_day";
const OF_ITS_MODE: &str = "bank_balance_observation_has_the_evidence_of_its_mode";
const NOTHING_READ: &str = "bank_balance_observation_failed_with_nothing_read";
const ITS_GENERATION: &str = "bank_balance_observation_baseline_has_the_basis_of_its_mode";
const WHOLE: &str = "bank_balance_observation_sums_are_whole";

struct Schema {
    database: Database,
    postgres: Postgres,
}

impl Schema {
    async fn migrated() -> Self {
        let schema = Self::before_the_fence().await;
        schema.fenced().await;
        schema
    }

    async fn before_the_fence() -> Self {
        Self::before(FENCE).await
    }

    async fn before(version: i64) -> Self {
        let postgres = Postgres::start_unmigrated().await;
        let database = postgres.owner().await;
        let mut before = postgres.migrations();
        before.migrations = before
            .migrations
            .iter()
            .filter(|migration| migration.version < version)
            .cloned()
            .collect();
        before.run(database.pool()).await.unwrap();
        postgres.handed_to_the_owner().await;
        Self { database, postgres }
    }

    async fn fenced(&self) {
        self.postgres
            .migrations()
            .run(self.database.pool())
            .await
            .unwrap();
    }

    fn pool(&self) -> &PgPool {
        self.database.pool()
    }

    async fn refused(&self, sql: &str) -> String {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.pool())
            .await
            .unwrap_err()
            .as_database_error()
            .and_then(|failure| failure.constraint().map(str::to_owned))
            .unwrap_or_default()
    }

    async fn generation(&self) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO bank_balance_generation (incarnation) VALUES (gen_random_uuid()) \
             RETURNING generation_id",
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    async fn observation(&self, day: &str, columns: &str, values: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "INSERT INTO bank_balance_observation (day, cut_off, algorithm_version, compared, \
               payouts_not_confirmed, remittances_not_sent, remittances_not_confirmed, \
               top_ups_not_credited, observed_at, {columns}) \
             VALUES ('{day}', '{day}T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), {values}) \
             RETURNING observation_id"
        )))
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    async fn shadow_of(&self, day: &str) -> i64 {
        self.observation(
            day,
            "mode, chain, observed_watermark, new_total, tail, reference, evidence",
            "'LEGACY_WITH_SHADOW', 'ROOT', '700', '{0,0,0,0,0,0,0}', '{0,0,0,0,0,0,0}', \
             '{0,0,0,0,0,0,0}', 'BOTH_MATCH'",
        )
        .await
    }

    async fn completed(&self, day: &str, extra: &str) -> Result<(), String> {
        let (columns, values) = extra.split_once('|').unwrap_or(("", ""));
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, ledger_balance, \
               bank_balance, unexplained, compared_at, statement_revision{columns}) \
             VALUES ('{day}', 'AGREES', 1, '{day}T15:00:00Z', 0, 0, 0, now(), 1{values})"
        )))
        .execute(self.pool())
        .await
        .map(|_| ())
        .map_err(|failure| {
            failure
                .as_database_error()
                .and_then(|failure| failure.constraint().map(str::to_owned))
                .unwrap_or_else(|| failure.to_string())
        })
    }

    async fn completed_by_the_releases_before(
        &self,
        connection: &mut sqlx::PgConnection,
        day: time::Date,
    ) -> Result<(), sqlx::Error> {
        let cut_off = day.with_hms(15, 0, 0).unwrap().assume_utc();
        sqlx::query(COMPLETED_BY_THE_RELEASES_BEFORE)
            .bind(day)
            .bind("AGREES")
            .bind(cut_off)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(1_i32)
            .bind(cut_off)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(None::<i64>)
            .bind(None::<String>)
            .bind(None::<i64>)
            .execute(connection)
            .await
            .map(|_| ())
    }

    async fn day_row(&self, day: time::Date) -> Option<(String, i32, bool)> {
        sqlx::query_as(
            "SELECT outcome, attempts, compared_at IS NOT NULL FROM bank_balance_comparison \
             WHERE day = $1",
        )
        .bind(day)
        .fetch_optional(self.pool())
        .await
        .unwrap()
    }

    async fn exists(&self, sql: &str) -> bool {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    async fn the_fence_exists(&self) -> bool {
        self.exists(
            "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
               WHERE table_name = 'bank_balance_comparison' AND column_name = 'completion_mode') \
             OR to_regclass('bank_balance_checkpoint_activation') IS NOT NULL \
             OR EXISTS (SELECT 1 FROM pg_constraint WHERE conname LIKE 'bank_balance_observation_%' \
               AND conname IN ('bank_balance_observation_is_of_one_day', \
                 'bank_balance_observation_has_the_evidence_of_its_mode'))",
        )
        .await
    }

    async fn until(&self, what: &str, holds: &str) {
        for _ in 0..4000 {
            if self.exists(holds).await {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
        panic!("{what} did not happen");
    }

    async fn until_the_fence_waits_for_the_lock_of_the_comparison(&self) {
        self.until(
            "the migration waiting for the lock of the comparison",
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted)",
        )
        .await;
    }

    async fn holding_the_lock_of_the_comparison(&self) -> Transaction<'static, Pg> {
        let mut worker = self.pool().begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
            .execute(&mut *worker)
            .await
            .unwrap();
        worker
    }

    fn fencing(&self) -> tokio::task::JoinHandle<Result<(), sqlx::migrate::MigrateError>> {
        let pool = self.pool().clone();
        let migrations = self.postgres.migrations();
        tokio::spawn(async move { migrations.run(&pool).await })
    }
}

fn day(text: &str) -> time::Date {
    time::Date::parse(
        text,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_before_the_fence_cannot_complete_a_day_and_still_records_its_attempts() {
    let schema = Schema::migrated().await;
    let first = day("2026-01-10");
    let mut connection = schema.pool().acquire().await.unwrap();

    let refused = schema
        .completed_by_the_releases_before(&mut connection, first)
        .await
        .unwrap_err();
    sqlx::query(NOT_READ_BY_THE_RELEASES_BEFORE)
        .bind(first)
        .bind(None::<i64>)
        .bind(None::<String>)
        .bind(None::<i64>)
        .execute(schema.pool())
        .await
        .unwrap();
    let refused_over_the_pending_day = schema
        .completed_by_the_releases_before(&mut connection, first)
        .await
        .unwrap_err();
    sqlx::query(NOT_RECONCILED_BY_THE_RELEASES_BEFORE)
        .bind(first)
        .execute(schema.pool())
        .await
        .unwrap();
    sqlx::query(NOT_ANSWERED_BY_THE_RELEASES_BEFORE)
        .execute(schema.pool())
        .await
        .unwrap();

    for failure in [refused, refused_over_the_pending_day] {
        assert_eq!(
            failure.as_database_error().and_then(|f| f.constraint()),
            Some(EVIDENCE)
        );
    }
    assert_eq!(
        schema.day_row(first).await,
        Some(("BANKING_DID_NOT_ANSWER".to_owned(), 3, false))
    );
    assert!(
        !schema
            .exists("SELECT EXISTS (SELECT 1 FROM bank_balance_difference)")
            .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn three_due_days_with_only_a_release_before_the_fence_leave_the_first_pending_and_the_rest_unwritten()
 {
    let schema = Schema::migrated().await;
    let first = day("2026-01-10");
    let mut connection = schema.pool().acquire().await.unwrap();

    for _ in 0..3 {
        let last: Option<time::Date> = sqlx::query_scalar(
            "SELECT max(day) FROM bank_balance_comparison WHERE compared_at IS NOT NULL",
        )
        .fetch_one(schema.pool())
        .await
        .unwrap();
        let due = last.map_or(first, |last| last.next_day().unwrap());
        if schema
            .completed_by_the_releases_before(&mut connection, due)
            .await
            .is_err()
        {
            sqlx::query(NOT_READ_BY_THE_RELEASES_BEFORE)
                .bind(due)
                .bind(None::<i64>)
                .bind(None::<String>)
                .bind(None::<i64>)
                .execute(schema.pool())
                .await
                .unwrap();
        }
    }

    assert_eq!(
        schema.day_row(first).await,
        Some(("LEDGER_NOT_READ".to_owned(), 3, false))
    );
    assert_eq!(schema.day_row(day("2026-01-11")).await, None);
    assert_eq!(schema.day_row(day("2026-01-12")).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_day_is_bound_to_an_observation_of_its_own_day_cut_off_and_mode() {
    let schema = Schema::migrated().await;
    let tenth = schema.shadow_of("2026-01-10").await;
    let eleventh = schema.shadow_of("2026-01-11").await;

    let refused = [
        schema
            .completed(
                "2026-01-10",
                &format!(", completion_mode, observation_id|, 'LEGACY_WITH_SHADOW', {eleventh}"),
            )
            .await,
        schema
            .completed(
                "2026-01-10",
                &format!(", completion_mode, observation_id|, 'CHECKPOINT', {tenth}"),
            )
            .await,
        schema
            .completed("2026-01-10", &format!(", observation_id|, {tenth}"))
            .await,
        schema
            .completed(
                "2026-01-10",
                &format!(", completion_mode, observation_id|, 'SOMETHING_ELSE', {tenth}"),
            )
            .await,
        schema
            .completed("2026-01-10", ", completion_mode|, 'LEGACY_WITH_SHADOW'")
            .await,
    ];
    let other_cut_off = schema
        .refused(&format!(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, ledger_balance, \
               bank_balance, unexplained, compared_at, statement_revision, completion_mode, \
               observation_id) \
             VALUES ('2026-01-10', 'AGREES', 1, '2026-01-10T16:00:00Z', 0, 0, 0, now(), 1, \
               'LEGACY_WITH_SHADOW', {tenth})"
        ))
        .await;
    let pending_with_a_binding = schema
        .refused(&format!(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, completion_mode, \
               observation_id) \
             VALUES ('2026-01-10', 'LEDGER_NOT_READ', 1, 'LEGACY_WITH_SHADOW', {tenth})"
        ))
        .await;
    let bound = schema
        .completed(
            "2026-01-10",
            &format!(", completion_mode, observation_id|, 'LEGACY_WITH_SHADOW', {tenth}"),
        )
        .await;

    assert_eq!(
        refused.map(Result::unwrap_err),
        [OF_ITS_DAY, OF_ITS_DAY, EVIDENCE, EVIDENCE, EVIDENCE].map(str::to_owned)
    );
    assert_eq!(other_cut_off, OF_ITS_DAY);
    assert_eq!(pending_with_a_binding, PENDING);
    assert_eq!(bound, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_observation_carries_the_evidence_its_mode_needs_and_a_failure_carries_nothing_read() {
    let schema = Schema::migrated().await;
    let generation = schema.generation().await;
    let other = schema.generation().await;
    let observed = "INSERT INTO bank_balance_observation (day, cut_off, algorithm_version, compared, \
         payouts_not_confirmed, remittances_not_sent, remittances_not_confirmed, top_ups_not_credited, \
         observed_at, mode, evidence";
    let zeros = "'{0,0,0,0,0,0,0}'";

    let refused = [
        schema
            .refused(&format!(
                "{observed}, chain, observed_watermark, tail) VALUES ('2026-01-10', \
                 '2026-01-10T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), \
                 'LEGACY_WITH_SHADOW', 'NOT_COMPARABLE', 'STOPPED', '700', {zeros})"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, observed_watermark, tail, reference, generation_id) VALUES ('2026-01-10', \
                 '2026-01-10T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'CHECKPOINT', \
                 'NOT_COMPARABLE', '700', {zeros}, {zeros}, {generation})"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, failure) VALUES ('2026-01-10', '2026-01-10T15:00:00Z', 1, \
                 '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'FULL_REFERENCE', 'NOT_COMPARABLE', 'timeout')"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, tail, failure) VALUES ('2026-01-10', '2026-01-10T15:00:00Z', 1, \
                 '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'LEGACY_WITH_SHADOW', 'NOT_COMPARABLE', \
                 {zeros}, 'timeout')"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, chain, observed_watermark, tail, reference) VALUES ('2026-01-10', \
                 '2026-01-10T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), \
                 'LEGACY_WITH_SHADOW', 'NOT_COMPARABLE', 'STOPPED', '700', \
                 '{{0,0,0,0,0,0,NULL}}', {zeros})"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, chain, observed_watermark, tail, reference, generation_id, \
                 baseline_generation_id) VALUES ('2026-01-10', '2026-01-10T15:00:00Z', 1, \
                 '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'LEGACY_WITH_SHADOW', 'NOT_COMPARABLE', \
                 'STOPPED', '700', {zeros}, {zeros}, {generation}, {other})"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, observed_watermark, reference, checkpoint_id) VALUES ('2026-01-10', \
                 '2026-01-10T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'MAYBE', \
                 'NOT_COMPARABLE', '700', {zeros}, NULL)"
            ))
            .await,
        schema
            .refused(&format!(
                "{observed}, new_total) VALUES ('2026-01-10', '2026-01-10T15:00:00Z', 1, \
                 '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), 'FULL_REFERENCE', 'BOTH_MATCH', {zeros})"
            ))
            .await,
    ];
    let full_reference = schema
        .observation(
            "2026-01-12",
            "mode, observed_watermark, reference, evidence",
            &format!("'FULL_REFERENCE', '700', {zeros}, 'NOT_COMPARABLE'"),
        )
        .await;
    let completed = schema
        .completed(
            "2026-01-12",
            &format!(", completion_mode, observation_id|, 'FULL_REFERENCE', {full_reference}"),
        )
        .await;

    assert_eq!(
        refused,
        [
            OF_ITS_MODE,
            OF_ITS_MODE,
            OF_ITS_MODE,
            NOTHING_READ,
            WHOLE,
            ITS_GENERATION,
            OF_ITS_MODE,
            "bank_balance_observation_check",
        ]
        .map(str::to_owned)
    );
    assert_eq!(completed, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkpoint_original_has_its_basis_in_its_published_total_and_needs_no_reference() {
    let schema = Schema::migrated().await;
    let generation = schema.generation().await;
    let checkpoint: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_checkpoint (origin, watermark, cut_off, generation_id, \
           algorithm_version, summed, read_at) \
         VALUES ('REBUILT', '700', '2026-01-10T15:00:00Z', {generation}, 1, '{{0,0,0,0,0,0,0}}', now()) \
         RETURNING checkpoint_id"
    )))
    .fetch_one(schema.pool())
    .await
    .unwrap();
    let zeros = "'{0,0,0,0,0,0,0}'";
    let of_the_checkpoint = "mode, chain, checkpoint_id, observed_watermark, tail, generation_id, \
         baseline_generation_id, evidence";

    let published = schema
        .observation(
            "2026-01-10",
            &format!("{of_the_checkpoint}, new_total"),
            &format!(
                "'CHECKPOINT', 'ROOT', {checkpoint}, '700', {zeros}, {generation}, {generation}, \
                 'NOT_COMPARABLE', {zeros}"
            ),
        )
        .await;
    let without_a_total = schema
        .refused(&format!(
            "INSERT INTO bank_balance_observation (day, cut_off, algorithm_version, compared, \
               payouts_not_confirmed, remittances_not_sent, remittances_not_confirmed, \
               top_ups_not_credited, observed_at, {of_the_checkpoint}) \
             VALUES ('2026-01-11', '2026-01-11T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), \
               'CHECKPOINT', 'ROOT', {checkpoint}, '700', {zeros}, {generation}, {generation}, \
               'NOT_COMPARABLE')"
        ))
        .await;
    let legacy_without_a_reference = schema
        .refused(&format!(
            "INSERT INTO bank_balance_observation (day, cut_off, algorithm_version, compared, \
               payouts_not_confirmed, remittances_not_sent, remittances_not_confirmed, \
               top_ups_not_credited, observed_at, mode, chain, observed_watermark, new_total, tail, \
               generation_id, baseline_generation_id, evidence) \
             VALUES ('2026-01-11', '2026-01-11T15:00:00Z', 1, '{{0,0,0,0,0}}', 0, 0, 0, 0, now(), \
               'LEGACY_WITH_SHADOW', 'ROOT', '700', {zeros}, {zeros}, {generation}, {generation}, \
               'NOT_COMPARABLE')"
        ))
        .await;

    assert!(published > 0);
    assert_eq!(without_a_total, ITS_GENERATION);
    assert_eq!(legacy_without_a_reference, ITS_GENERATION);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completed_day_never_changes_its_evidence() {
    let schema = Schema::migrated().await;
    let tenth = schema.shadow_of("2026-01-10").await;
    let other = schema.shadow_of("2026-01-10").await;
    schema
        .completed(
            "2026-01-10",
            &format!(", completion_mode, observation_id|, 'LEGACY_WITH_SHADOW', {tenth}"),
        )
        .await
        .unwrap();

    let changed = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "UPDATE bank_balance_comparison SET observation_id = {other} WHERE day = '2026-01-10'"
    )))
    .execute(schema.pool())
    .await
    .unwrap_err()
    .to_string();

    assert!(
        changed.contains("a finished comparison of the bank balance does not change"),
        "{changed}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_completed_before_the_fence_is_marked_so_and_no_later_day_can_be() {
    let schema = Schema::before_the_fence().await;
    let tenth = day("2026-01-10");
    let mut connection = schema.pool().acquire().await.unwrap();
    schema
        .completed_by_the_releases_before(&mut connection, tenth)
        .await
        .unwrap();
    sqlx::query(OBSERVED_BY_THE_RELEASE_BEFORE)
        .bind(tenth)
        .bind(tenth.with_hms(15, 0, 0).unwrap().assume_utc())
        .execute(schema.pool())
        .await
        .unwrap();

    schema.fenced().await;
    let later = schema
        .completed("2026-01-11", ", completion_mode|, 'BEFORE_THE_FENCE'")
        .await;

    assert_eq!(
        schema.day_row(tenth).await,
        Some(("AGREES".to_owned(), 1, true))
    );
    assert!(
        schema
            .exists(
                "SELECT completion_mode = 'BEFORE_THE_FENCE' AND observation_id IS NULL \
                 FROM bank_balance_comparison WHERE day = '2026-01-10'"
            )
            .await
    );
    assert_eq!(later.unwrap_err(), ONLY_BEFORE_IT);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_pending_at_the_fence_cannot_be_completed_as_if_before_it() {
    let schema = Schema::before_the_fence().await;
    sqlx::raw_sql(
        "INSERT INTO bank_balance_comparison (day, outcome, attempts, first_tried_at) \
         VALUES ('2026-01-09', 'STATEMENT_NOT_RECONCILED', 3, now())",
    )
    .execute(schema.pool())
    .await
    .unwrap();
    let tenth = day("2026-01-10");
    let mut connection = schema.pool().acquire().await.unwrap();
    schema
        .completed_by_the_releases_before(&mut connection, tenth)
        .await
        .unwrap();

    schema.fenced().await;
    let completed = sqlx::raw_sql(
        "UPDATE bank_balance_comparison SET outcome = 'AGREES', cut_off = '2026-01-09T15:00:00Z', \
           ledger_balance = 0, bank_balance = 0, unexplained = 0, statement_revision = 1, \
           compared_at = now(), completion_mode = 'BEFORE_THE_FENCE' \
         WHERE day = '2026-01-09'",
    )
    .execute(schema.pool())
    .await;

    assert_eq!(
        completed
            .unwrap_err()
            .as_database_error()
            .and_then(|failure| failure.constraint()),
        Some(ONLY_BEFORE_IT)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fence_waits_for_a_worker_that_has_read_the_day_and_commits_after_it() {
    let schema = Schema::before_the_fence().await;
    let tenth = day("2026-01-10");
    let mut worker = schema.holding_the_lock_of_the_comparison().await;
    sqlx::query("SELECT compared_at FROM bank_balance_comparison WHERE day = $1")
        .bind(tenth)
        .fetch_optional(&mut *worker)
        .await
        .unwrap();

    let fencing = schema.fencing();
    schema
        .until_the_fence_waits_for_the_lock_of_the_comparison()
        .await;
    schema
        .completed_by_the_releases_before(&mut worker, tenth)
        .await
        .unwrap();
    sqlx::query(OBSERVED_BY_THE_RELEASE_BEFORE)
        .bind(tenth)
        .bind(tenth.with_hms(15, 0, 0).unwrap().assume_utc())
        .execute(&mut *worker)
        .await
        .unwrap();
    worker.commit().await.unwrap();
    fencing.await.unwrap().unwrap();

    assert_eq!(
        schema.day_row(tenth).await,
        Some(("AGREES".to_owned(), 1, true))
    );
    assert!(schema.the_fence_exists().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fence_that_waits_too_long_for_a_worker_fails_whole_and_runs_again_after_it() {
    let schema = Schema::before_the_fence().await;
    let worker = schema.holding_the_lock_of_the_comparison().await;

    let fencing = schema.fencing();
    schema
        .until_the_fence_waits_for_the_lock_of_the_comparison()
        .await;
    let failed = tokio::time::timeout(FENCE_LOCKS_FOR_AT_MOST * 3, fencing)
        .await
        .unwrap()
        .unwrap();
    let left = schema.the_fence_exists().await;
    worker.rollback().await.unwrap();
    schema.fenced().await;

    assert!(failed.is_err());
    assert!(!left);
    assert!(schema.the_fence_exists().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_repair_migration_that_cannot_read_the_ledger_in_time_fails_whole_and_runs_again_after_it()
 {
    use sqlx::{Connection, PgConnection};
    let schema = Schema::before(REPAIR).await;
    let mut holding = PgConnection::connect(&schema.postgres.owner_url)
        .await
        .unwrap();
    let mut holder = holding.begin().await.unwrap();
    sqlx::query("LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let mut alone = PgConnection::connect(&schema.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("SET lock_timeout = 0; SET statement_timeout = 0")
        .execute(&mut alone)
        .await
        .unwrap();
    let mut migrator = schema.postgres.migrations();
    migrator.set_locking(false);

    let failed = tokio::time::timeout(FENCE_LOCKS_FOR_AT_MOST * 3, migrator.run(&mut alone)).await;
    holder.rollback().await.unwrap();

    assert!(matches!(failed, Ok(Err(_))), "{failed:?}");
    schema.fenced().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_queued_behind_the_fence_cannot_complete_its_day_after_it() {
    let schema = Schema::before_the_fence().await;
    let tenth = day("2026-01-10");
    let holder = schema.holding_the_lock_of_the_comparison().await;
    let fencing = schema.fencing();
    schema
        .until_the_fence_waits_for_the_lock_of_the_comparison()
        .await;
    let pool = schema.pool().clone();
    let queued = tokio::spawn(async move {
        let mut worker = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *worker)
            .await
            .unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))")
            .execute(&mut *worker)
            .await
            .unwrap();
        let completed = sqlx::query(COMPLETED_BY_THE_RELEASES_BEFORE)
            .bind(tenth)
            .bind("AGREES")
            .bind(tenth.with_hms(15, 0, 0).unwrap().assume_utc())
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(1_i32)
            .bind(tenth.with_hms(15, 0, 0).unwrap().assume_utc())
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(0_i64)
            .bind(None::<i64>)
            .bind(None::<String>)
            .bind(None::<i64>)
            .execute(&mut *worker)
            .await;
        worker.rollback().await.unwrap();
        completed
    });
    schema
        .until(
            "the fence and a worker both waiting for the lock of the comparison",
            "SELECT count(*) = 2 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted",
        )
        .await;

    holder.rollback().await.unwrap();
    fencing.await.unwrap().unwrap();
    let completed = queued.await.unwrap();

    assert_eq!(
        completed
            .unwrap_err()
            .as_database_error()
            .and_then(|failure| failure.constraint()),
        Some(EVIDENCE)
    );
}

impl Schema {
    async fn fenced_as_the_job_does(&self) -> Result<(), SchemaFailed> {
        migrate(&self.postgres.migrator().await).await
    }

    async fn reading_the_observations(&self) -> Transaction<'static, Pg> {
        let mut reader = self.pool().begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = 0")
            .execute(&mut *reader)
            .await
            .unwrap();
        sqlx::query("SET LOCAL deadlock_timeout = '1h'")
            .execute(&mut *reader)
            .await
            .unwrap();
        sqlx::query("SELECT count(*) FROM bank_balance_observation")
            .execute(&mut *reader)
            .await
            .unwrap();
        reader
    }

    async fn until_the_fence_waits_for_the_observations(&self) {
        self.until(
            "the fence waiting for the observations",
            "SELECT EXISTS (SELECT 1 FROM pg_locks \
               WHERE relation = 'bank_balance_observation'::regclass AND NOT granted)",
        )
        .await;
    }

    async fn both_tables_read(&self) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM bank_balance_comparison) \
               + (SELECT count(*) FROM bank_balance_observation)",
        )
        .fetch_one(self.pool())
        .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fence_that_loses_a_deadlock_to_a_reader_of_both_tables_runs_again_and_ends() {
    let schema = Schema::before_the_fence().await;
    let mut reader = schema.reading_the_observations().await;
    let reading = async {
        schema.until_the_fence_waits_for_the_observations().await;
        let read = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bank_balance_comparison")
            .fetch_one(&mut *reader)
            .await;
        reader.commit().await.unwrap();
        read
    };

    let (fenced, read) = tokio::join!(schema.fenced_as_the_job_does(), reading);

    assert!(read.is_ok(), "{read:?}");
    fenced.unwrap();
    assert!(schema.the_fence_exists().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fence_and_a_reader_of_both_tables_left_to_their_own_order_both_end() {
    let schema = Schema::before_the_fence().await;
    let done = std::sync::atomic::AtomicBool::new(false);
    let fencing = async {
        let fenced = schema.fenced_as_the_job_does().await;
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        fenced
    };
    let reading = async {
        let mut reads = 0;
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = schema.both_tables_read().await;
            reads += 1;
        }
        reads
    };

    let (fenced, reads) = tokio::join!(fencing, reading);

    fenced.unwrap();
    assert!(reads > 0);
    assert!(schema.the_fence_exists().await);
    let read = schema.both_tables_read().await;
    assert!(read.is_ok(), "{read:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_rule_of_the_fence_holds_for_the_rows_written_before_it() {
    let schema = Schema::before_the_fence().await;
    let tenth = day("2026-01-10");
    sqlx::query(OBSERVED_BY_THE_RELEASE_BEFORE)
        .bind(tenth)
        .bind(tenth.with_hms(15, 0, 0).unwrap().assume_utc())
        .execute(schema.pool())
        .await
        .unwrap();

    schema.fenced().await;

    let not_validated: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint \
         WHERE conrelid IN ('bank_balance_comparison'::regclass, 'bank_balance_observation'::regclass) \
           AND NOT convalidated ORDER BY conname",
    )
    .fetch_all(schema.pool())
    .await
    .unwrap();
    assert!(not_validated.is_empty(), "{not_validated:?}");
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct Basis {
    day: time::Date,
    number: i32,
    source: String,
    original_basis: String,
    total: Vec<i64>,
    tail: Vec<i64>,
    revision_id: Option<i64>,
}

#[tokio::test]
async fn the_repair_counts_the_lines_no_finding_holds_before_it_locks_and_derives_the_eligibility()
{
    let schema = Schema::before(REPAIR).await;
    for sql in [
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('top-up-1', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-1', 'BANK', '', 10), ('top-up-1', 'WALLET', '7', -10)",
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-1', 'BANK', '', 1), ('top-up-1', 'WALLET', '7', -1)",
        "UPDATE bank_balance_checkpoint_state SET eligibility = 'VERIFIED'",
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(schema.pool())
            .await
            .unwrap();
    }

    schema.fenced().await;

    let state: (String, i64) =
        sqlx::query_as("SELECT eligibility, lines_unseen FROM bank_balance_checkpoint_state")
            .fetch_one(schema.pool())
            .await
            .unwrap();
    assert_eq!(state, ("INTEGRITY_FINDING".to_owned(), 2));
}

#[tokio::test]
async fn the_repair_does_not_count_as_unseen_the_lines_a_verification_found_while_it_waited_for_the_lock()
 {
    let schema = Schema::before(REPAIR).await;
    for sql in [
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('top-up-1', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-1', 'BANK', '', 10), ('top-up-1', 'WALLET', '7', -10)",
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('top-up-1', 'BANK', '', 1), ('top-up-1', 'WALLET', '7', -1)",
        "UPDATE bank_balance_checkpoint_state SET eligibility = 'VERIFIED'",
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(schema.pool())
            .await
            .unwrap();
    }
    let mut worker = schema.holding_the_lock_of_the_comparison().await;
    let fencing = schema.fencing();
    schema
        .until_the_fence_waits_for_the_lock_of_the_comparison()
        .await;
    sqlx::query(
        "INSERT INTO bank_balance_integrity_finding (line_id, entry_key, line_posting_xid, \
           entry_posting_xid, account_type, amount, found_by) \
         SELECT line.line_id, line.entry_key, line.posting_xid, entry.posting_xid, \
           line.account_type, line.amount, 'VERIFICATION' \
         FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
         WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid",
    )
    .execute(&mut *worker)
    .await
    .unwrap();
    worker.commit().await.unwrap();

    fencing.await.unwrap().unwrap();

    let state: (String, i64) =
        sqlx::query_as("SELECT eligibility, lines_unseen FROM bank_balance_checkpoint_state")
            .fetch_one(schema.pool())
            .await
            .unwrap();
    assert_eq!(state, ("INTEGRITY_FINDING".to_owned(), 0));
}

#[tokio::test]
async fn the_repair_gives_each_revisable_day_its_original_basis_and_each_revision_the_next_and_keeps_the_stopped_history()
 {
    let schema = Schema::before(REPAIR).await;
    let generation = schema.generation().await;
    let checkpoint: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO bank_balance_checkpoint (origin, watermark, cut_off, generation_id, \
           algorithm_version, summed, read_at) \
         VALUES ('REBUILT', '700', '2026-01-11T15:00:00Z', {generation}, 1, '{{0,0,0,0,0,0,0}}', now()) \
         RETURNING checkpoint_id"
    )))
    .fetch_one(schema.pool())
    .await
    .unwrap();
    let shadow = schema
        .observation(
            "2026-01-10",
            "mode, chain, observed_watermark, new_total, tail, reference, evidence, generation_id, \
             baseline_generation_id",
            &format!(
                "'LEGACY_WITH_SHADOW', 'ROOT', '700', '{{10,0,0,0,0,1,1}}', '{{1,0,0,0,0,1,1}}', \
                 '{{10,0,0,0,0,1,1}}', 'BOTH_MATCH', {generation}, {generation}"
            ),
        )
        .await;
    let published = schema
        .observation(
            "2026-01-11",
            "mode, chain, checkpoint_id, observed_watermark, new_total, tail, reference, evidence, \
             generation_id, baseline_generation_id",
            &format!(
                "'CHECKPOINT', 'ROOT', {checkpoint}, '710', '{{20,0,0,0,0,2,2}}', '{{2,0,0,0,0,1,1}}', \
                 '{{19,0,0,0,0,2,2}}', 'OLD_DIFFERS', {generation}, {generation}"
            ),
        )
        .await;
    let without_a_baseline = schema
        .observation(
            "2026-01-12",
            "mode, chain, observed_watermark, new_total, tail, reference, evidence",
            "'LEGACY_WITH_SHADOW', 'ROOT', '720', '{0,0,0,0,0,0,0}', '{0,0,0,0,0,0,0}', \
             '{0,0,0,0,0,0,0}', 'BOTH_MATCH'",
        )
        .await;
    for (day, mode, observation) in [
        ("2026-01-10", "LEGACY_WITH_SHADOW", shadow),
        ("2026-01-11", "CHECKPOINT", published),
        ("2026-01-12", "LEGACY_WITH_SHADOW", without_a_baseline),
    ] {
        schema
            .completed(
                day,
                &format!(", completion_mode, observation_id|, '{mode}', {observation}"),
            )
            .await
            .unwrap();
    }
    let revision: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "WITH checked AS (INSERT INTO bank_balance_late_entry_check (observation_id, \
             base_observation_id, next_base_observation_id, generation_id, algorithm_version, result, \
             tail_seen, earliest_recorded_at, read_xmin, read_at) \
           VALUES ({published}, {shadow}, {published}, {generation}, 1, 'LATE_ENTRY', \
             '{{1,0,0,0,0,1,1}}', now(), '710', now()) RETURNING check_id), \
         worked AS (INSERT INTO bank_balance_revision_work (check_id, generation_id, \
             algorithm_version, reason, first_day, last_day, next_day, ended_at) \
           SELECT check_id, {generation}, 1, 'LATE_ENTRY', '2026-01-10', '2026-01-10', '2026-01-11', \
             now() FROM checked RETURNING work_id) \
         INSERT INTO bank_balance_comparison_revision (day, number, original_observation_id, work_id, \
           reason, tail, total, changed_from_the_original_reference, changed_from_the_last_accepted, \
           read_xmin, observed_at) \
         SELECT '2026-01-10', 1, {shadow}, work_id, 'LATE_ENTRY', '{{4,0,0,0,0,2,2}}', \
           '{{13,0,0,0,0,2,2}}', '{{3,0,0,0,0,1,1}}', '{{3,0,0,0,0,1,1}}', '711', now() FROM worked \
         RETURNING revision_id"
    )))
    .fetch_one(schema.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE bank_balance_checkpoint_state SET eligibility = 'WATERMARK_REGRESSED'")
        .execute(schema.pool())
        .await
        .unwrap();

    schema.fenced().await;

    let bases: Vec<Basis> = sqlx::query_as(
        "SELECT day, number, source, original_basis, total, tail, revision_id \
         FROM bank_balance_accepted_basis ORDER BY day, number",
    )
    .fetch_all(schema.pool())
    .await
    .unwrap();
    let day = |text: &str| {
        time::Date::parse(
            text,
            time::macros::format_description!("[year]-[month]-[day]"),
        )
        .unwrap()
    };
    assert_eq!(
        bases,
        [
            Basis {
                day: day("2026-01-10"),
                number: 1,
                source: "ORIGINAL".into(),
                original_basis: "REFERENCE".into(),
                total: vec![10, 0, 0, 0, 0, 1, 1],
                tail: vec![1, 0, 0, 0, 0, 1, 1],
                revision_id: None,
            },
            Basis {
                day: day("2026-01-10"),
                number: 2,
                source: "LATE_ENTRY".into(),
                original_basis: "REFERENCE".into(),
                total: vec![13, 0, 0, 0, 0, 2, 2],
                tail: vec![4, 0, 0, 0, 0, 2, 2],
                revision_id: Some(revision),
            },
            Basis {
                day: day("2026-01-11"),
                number: 1,
                source: "ORIGINAL".into(),
                original_basis: "PUBLISHED".into(),
                total: vec![20, 0, 0, 0, 0, 2, 2],
                tail: vec![2, 0, 0, 0, 0, 1, 1],
                revision_id: None,
            },
        ]
    );
    let (original_basis, changed): (String, Vec<i64>) = sqlx::query_as(
        "SELECT original_basis, changed_from_the_original FROM bank_balance_comparison_revision",
    )
    .fetch_one(schema.pool())
    .await
    .unwrap();
    assert_eq!(original_basis, "REFERENCE");
    assert_eq!(changed, [3, 0, 0, 0, 0, 1, 1]);
    let state: (String, Option<String>, String, i64) = sqlx::query_as(
        "SELECT eligibility, history_stopped, head_standing, lines_unseen \
         FROM bank_balance_checkpoint_state",
    )
    .fetch_one(schema.pool())
    .await
    .unwrap();
    assert_eq!(
        state,
        (
            "WATERMARK_REGRESSED".to_owned(),
            Some("WATERMARK_REGRESSED".to_owned()),
            "UNVERIFIED".to_owned(),
            0
        )
    );
}

#[tokio::test]
async fn every_generation_whose_history_was_abandoned_before_the_retirement_is_retired() {
    let schema = Schema::before(RETIREMENT).await;
    sqlx::raw_sql(
        "INSERT INTO bank_balance_generation (incarnation) VALUES (gen_random_uuid()), (gen_random_uuid()); \
         INSERT INTO bank_balance_coverage_obligation (reason, generation_id, algorithm_version, \
           first_day, last_day, next_day) \
         SELECT 'ABANDONED_HISTORY', min(generation_id), 1, '2026-01-10', '2026-01-11', '2026-01-10' \
         FROM bank_balance_generation",
    )
    .execute(schema.pool())
    .await
    .unwrap();

    schema.fenced().await;

    let retired: Vec<bool> = sqlx::query_scalar(
        "SELECT retired_at IS NOT NULL FROM bank_balance_generation ORDER BY generation_id",
    )
    .fetch_all(schema.pool())
    .await
    .unwrap();
    assert_eq!(retired, [true, false]);
}
