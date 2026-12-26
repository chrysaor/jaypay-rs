mod support;

use jaypay_common::metrics::Metrics;
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgPool};
use support::Postgres;
use uuid::Uuid;

const THE_RELEASE_BEFORE: i64 = 12;
const RETIREMENT_AS_0_22_0_READS_IT: &str =
    "SELECT retirement_id FROM old_top_up_copy WHERE certified_at IS NOT NULL";
const KEPT: &str = "\
SELECT jsonb_build_object('copy', to_jsonb(copy), 'comparisons', \
  (SELECT coalesce(jsonb_agg(to_jsonb(run) ORDER BY run.comparison_id), '[]') \
   FROM handover_comparison run)) FROM old_top_up_copy copy";
const KEPT_BY_0_22_0: &str = "\
WITH compared AS ( \
  INSERT INTO handover_comparison (asked_by, ended_at, copy_finished, old_top_ups, \
    old_top_ups_not_copied_yet, differences, money_service_drained, money_service_left) \
  VALUES ('wallet-service', now(), true, 0, 0, 0, true, '{\"version\": 2}') RETURNING comparison_id) \
UPDATE old_top_up_copy SET retirement_id = '0193e2a0-7c1d-7b6a-9d55-3f2a1c0b9e77', certified_at = now(), \
  final_comparison_id = compared.comparison_id, finished_at = now(), drain_version = 2, \
  drain_version_finished_at = now(), revision = revision + 1 FROM compared";
const WITHOUT_A_REASON_TO_CERTIFY: [(&str, &str); 8] = [
    ("0.22.0 or 0.21.0 certified it", KEPT_BY_0_22_0),
    (
        "an old top-up was copied",
        "INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ('old-1', '7', 1000, 'SUCCEEDED')",
    ),
    (
        "a top-up is listed",
        "INSERT INTO top_up (request_id, membership_id, amount) VALUES ('new-1', '7', 1000)",
    ),
    (
        "a top-up runs that no list shows",
        "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('top-up', 'new-1', '{}', 1)",
    ),
    (
        "a copy was started",
        "UPDATE old_top_up_copy SET rounds_started = 1",
    ),
    (
        "a copy counted old top-ups that run",
        "UPDATE old_top_up_copy SET rounds = 1, rounds_started = 1, running = 1, last_round_at = now()",
    ),
    (
        "a copy ended without a certification",
        "UPDATE old_top_up_copy SET rounds = 1, rounds_started = 1, last_round_at = now(), finished_at = now()",
    ),
    (
        "a comparison was asked for",
        "INSERT INTO handover_comparison (asked_by, ended_at, differences) VALUES ('operator-kim', now(), 1)",
    ),
];

async fn on_schema(postgres: &Postgres, name: &str, version: i64) -> PgPool {
    let maker = PgPool::connect(&postgres.url("wallet")).await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&maker)
        .await
        .unwrap();
    let pool = PgPool::connect(&postgres.url(name)).await.unwrap();
    let mut connection = pool.acquire().await.unwrap();
    wallet_service::migrations()
        .run_to(version, &mut *connection)
        .await
        .unwrap();
    drop(connection);
    pool
}

async fn kept(pool: &PgPool) -> Value {
    sqlx::query_scalar(KEPT).fetch_one(pool).await.unwrap()
}

async fn starts_top_ups_with_0_22_0(pool: &PgPool) -> bool {
    sqlx::query_scalar::<_, Option<Uuid>>(RETIREMENT_AS_0_22_0_READS_IT)
        .fetch_optional(pool)
        .await
        .unwrap()
        .flatten()
        .is_some()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_database_starts_top_ups_with_0_22_0_beside_a_money_service_without_the_old_route() {
    let postgres = Postgres::start().await;
    let database = postgres.database(&Metrics::default()).await;

    database
        .migrate(wallet_service::migrations())
        .await
        .unwrap();

    assert!(starts_top_ups_with_0_22_0(database.pool()).await);
    let kept = kept(database.pool()).await;
    assert_eq!(kept["copy"]["retirement_id"], Uuid::nil().to_string());
    assert_eq!(kept["copy"]["rounds"], 0);
    let [certified] = kept["comparisons"].as_array().unwrap().as_slice() else {
        panic!("{kept}");
    };
    assert_eq!(certified["asked_by"], "migration 0014");
    assert_eq!(
        kept["copy"]["final_comparison_id"],
        certified["comparison_id"]
    );
    for never_asked in ["old_top_ups", "money_service_drained", "money_service_left"] {
        assert_eq!(certified[never_asked], Value::Null, "{never_asked}");
    }
    postgres.container.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_release_before_is_certified_only_when_nothing_was_ever_copied_or_started()
 {
    let postgres = Postgres::start().await;
    let never_used = on_schema(&postgres, "never_used", THE_RELEASE_BEFORE).await;
    assert!(!starts_top_ups_with_0_22_0(&never_used).await);

    wallet_service::migrations().run(&never_used).await.unwrap();

    assert!(starts_top_ups_with_0_22_0(&never_used).await);
    for (number, (what, made_by)) in WITHOUT_A_REASON_TO_CERTIFY.into_iter().enumerate() {
        let used = on_schema(&postgres, &format!("used_{number}"), THE_RELEASE_BEFORE).await;
        sqlx::raw_sql(made_by).execute(&used).await.unwrap();
        let before = kept(&used).await;

        wallet_service::migrations().run(&used).await.unwrap();

        assert_eq!(kept(&used).await, before, "{what}");
        used.close().await;
    }
    postgres.container.stop().await.unwrap();
}
