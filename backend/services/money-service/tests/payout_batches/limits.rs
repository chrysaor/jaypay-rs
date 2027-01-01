use banking_service::PAYOUT_BATCH_AMOUNT_MAX;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use super::support::{Postgres, THE_OLD_PAYOUT_TABLES_ARE_DROPPED, generated};

pub(super) const REQUEST: &str =
    "public.request_payout_batch_limit(text,text,bigint,bigint[],text,text)";
pub(super) const APPROVE: &str = "public.approve_payout_batch_limit(text)";
const STOP: &str = "INSERT INTO payout_block
    (scope, cause, opened_incarnation, opened_at, opened_revision,
     last_observed_incarnation, last_observed_revision)
    SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision FROM payout_control";
const TOTAL: (&str, Option<i64>) = ("TOTAL", None);
const DEFAULT: (&str, Option<i64>) = ("DEFAULT", None);
const MERCHANT: (&str, Option<i64>) = ("MERCHANT", Some(42));
const ONE_PERSON: (&str, Option<i64>) = ("ONE_PERSON", None);

struct Operators {
    postgres: Postgres,
    owner: PgConnection,
    maker: PgConnection,
    checker: PgConnection,
}

impl Operators {
    async fn stopped() -> Self {
        let mut ops = Self::start().await;
        ops.run(STOP).await;
        ops
    }

    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE ROLE maker LOGIN;
             CREATE ROLE checker LOGIN;
             GRANT CONNECT ON DATABASE money TO maker, checker;
             GRANT USAGE ON SCHEMA public TO maker, checker;
             GRANT EXECUTE ON FUNCTION {REQUEST} TO maker;
             GRANT EXECUTE ON FUNCTION {APPROVE} TO maker, checker"
        )))
        .execute(&mut owner)
        .await
        .unwrap();
        let maker = PgConnection::connect(&postgres.url_of("maker"))
            .await
            .unwrap();
        let checker = PgConnection::connect(&postgres.url_of("checker"))
            .await
            .unwrap();
        Self {
            postgres,
            owner,
            maker,
            checker,
        }
    }

    async fn run(&mut self, statement: &'static str) {
        sqlx::raw_sql(statement)
            .execute(&mut self.owner)
            .await
            .unwrap();
    }

    async fn agreed(
        &mut self,
        scope: (&str, Option<i64>),
        limits: &[i64],
    ) -> Result<Value, sqlx::Error> {
        let key = generated(32);
        request(&mut self.maker, &key, scope, limits).await?;
        approve(&mut self.checker, &key).await
    }

    async fn kept(&mut self) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_build_array(
                (SELECT jsonb_build_array(round_amount, unresolved_amount) FROM payout_total_limit),
                (SELECT jsonb_object_agg(coalesce(merchant_id::text, 'default'), maximum)
                 FROM payout_merchant_limit),
                (SELECT jsonb_build_array(round_id, round_amount, unresolved_amount)
                 FROM payout_usage WHERE incarnation = (SELECT incarnation FROM payout_control)))",
        )
        .fetch_one(&mut self.owner)
        .await
        .unwrap()
    }
}

pub(super) async fn request(
    connection: &mut PgConnection,
    key: &str,
    (scope, merchant): (&str, Option<i64>),
    limits: &[i64],
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT public.request_payout_batch_limit($1, $2, $3, $4, 'Review exposure', 'CASE-1')",
    )
    .bind(key)
    .bind(scope)
    .bind(merchant)
    .bind(limits)
    .fetch_one(connection)
    .await
}

pub(super) async fn approve(
    connection: &mut PgConnection,
    key: &str,
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar("SELECT public.approve_payout_batch_limit($1)")
        .bind(key)
        .fetch_one(connection)
        .await
}

pub(super) fn refusal<T: std::fmt::Debug>(answer: Result<T, sqlx::Error>) -> String {
    answer
        .unwrap_err()
        .as_database_error()
        .unwrap()
        .message()
        .to_owned()
}

#[tokio::test]
async fn the_limits_of_a_batch_are_changed_by_two_people_and_never_by_the_service() {
    let mut ops = Operators::stopped().await;
    for signature in [REQUEST, APPROVE] {
        for role in ["money_service", "public"] {
            let allowed: bool = sqlx::query_scalar(
                "SELECT has_function_privilege($1, to_regprocedure($2), 'EXECUTE')",
            )
            .bind(role)
            .bind(signature)
            .fetch_one(&mut ops.owner)
            .await
            .unwrap();
            assert!(!allowed, "{role} {signature}");
        }
    }
    let key = generated(32);
    assert!(
        request(&mut ops.checker, &key, TOTAL, &[500, 900])
            .await
            .is_err()
    );
    let proposal = request(&mut ops.maker, &key, TOTAL, &[500, 900])
        .await
        .unwrap();
    assert_eq!(proposal["requested_by"], "maker");
    assert_eq!(
        request(&mut ops.maker, &key, TOTAL, &[500, 900])
            .await
            .unwrap(),
        proposal
    );
    assert_eq!(
        refusal(request(&mut ops.maker, &key, TOTAL, &[501, 900]).await),
        "Conflicting payout limit request"
    );
    assert_eq!(
        refusal(approve(&mut ops.maker, &key).await),
        "A different person must approve the request"
    );
    assert_eq!(ops.kept().await, json!([null, null, null]));
    let receipt = approve(&mut ops.checker, &key).await.unwrap();
    assert_eq!(
        (&receipt["version"], &receipt["approved_by"]),
        (&json!(1), &json!("checker"))
    );
    assert_eq!(approve(&mut ops.checker, &key).await.unwrap(), receipt);
    ops.agreed(DEFAULT, &[300]).await.unwrap();
    ops.agreed(MERCHANT, &[500]).await.unwrap();
    assert_eq!(
        ops.kept().await,
        json!([[500, 900], {"default": 300, "42": 500}, [1, 0, 0]])
    );
}

#[tokio::test]
async fn a_total_below_the_largest_batch_of_a_merchant_is_refused_from_both_sides() {
    let mut ops = Operators::stopped().await;
    let above = "The largest batch of a merchant cannot be above a total limit";
    let below = "A total limit cannot be below the largest batch of a merchant";
    assert_eq!(refusal(ops.agreed(DEFAULT, &[1]).await), above);
    ops.agreed(TOTAL, &[500, 400]).await.unwrap();
    assert_eq!(refusal(ops.agreed(DEFAULT, &[401]).await), above);
    assert_eq!(refusal(ops.agreed(MERCHANT, &[401]).await), above);
    ops.agreed(DEFAULT, &[300]).await.unwrap();
    ops.agreed(MERCHANT, &[400]).await.unwrap();
    assert_eq!(refusal(ops.agreed(TOTAL, &[399, 400]).await), below);
    assert_eq!(refusal(ops.agreed(TOTAL, &[400, 399]).await), below);
    ops.agreed(TOTAL, &[400, 400]).await.unwrap();
    let (raised, lowered) = (generated(32), generated(32));
    ops.agreed(MERCHANT, &[100]).await.unwrap();
    request(&mut ops.maker, &raised, MERCHANT, &[400])
        .await
        .unwrap();
    request(&mut ops.maker, &lowered, TOTAL, &[300, 300])
        .await
        .unwrap();
    approve(&mut ops.checker, &lowered).await.unwrap();
    assert_eq!(refusal(approve(&mut ops.checker, &raised).await), above);
    assert_eq!(
        ops.kept().await,
        json!([[300, 300], {"default": 300, "42": 100}, [1, 0, 0]])
    );
}

#[tokio::test]
async fn the_largest_batch_of_a_merchant_is_at_most_what_banking_sends_in_one_transfer() {
    let mut ops = Operators::stopped().await;
    let (largest, total) = (PAYOUT_BATCH_AMOUNT_MAX, 2 * PAYOUT_BATCH_AMOUNT_MAX);
    ops.agreed(TOTAL, &[total, total]).await.unwrap();
    for scope in [DEFAULT, MERCHANT] {
        let refused = request(&mut ops.maker, &generated(32), scope, &[largest + 1]).await;
        assert_eq!(
            refused
                .unwrap_err()
                .as_database_error()
                .and_then(sqlx::error::DatabaseError::constraint),
            Some("payout_batch_limit_request_within_one_transfer")
        );
        ops.agreed(scope, &[largest]).await.unwrap();
    }
    assert_eq!(
        ops.kept().await,
        json!([[total, total], {"default": largest, "42": largest}, [1, 0, 0]])
    );
    let written = sqlx::query("UPDATE payout_merchant_limit SET maximum = maximum + 1")
        .execute(&mut ops.owner)
        .await;
    assert_eq!(
        written
            .unwrap_err()
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::constraint),
        Some("payout_merchant_limit_within_one_transfer")
    );
}

#[tokio::test]
async fn an_approval_made_stale_by_another_change_is_refused_and_one_of_two_at_once_wins() {
    let mut ops = Operators::stopped().await;
    let (one, other, late) = (generated(32), generated(32), generated(32));
    for (key, limits) in [
        (&one, [500, 500]),
        (&other, [600, 600]),
        (&late, [700, 700]),
    ] {
        request(&mut ops.maker, key, TOTAL, &limits).await.unwrap();
    }
    let mut peer = PgConnection::connect(&ops.postgres.url_of("checker"))
        .await
        .unwrap();
    let (a, b) = tokio::join!(approve(&mut ops.checker, &one), approve(&mut peer, &other));
    assert_eq!(
        usize::from(a.is_ok()) + usize::from(b.is_ok()),
        1,
        "{a:?} {b:?}"
    );
    assert_eq!(
        refusal(approve(&mut ops.checker, &late).await),
        "Stale payout limit request"
    );
}

#[tokio::test]
async fn both_steps_need_a_global_staff_stop_and_values_of_their_scope() {
    let mut ops = Operators::start().await;
    let key = generated(32);
    assert!(request(&mut ops.maker, &key, TOTAL, &[1, 1]).await.is_err());
    ops.run(STOP).await;
    for (scope, limits) in [
        (TOTAL, vec![1]),
        (TOTAL, vec![1, 1, 1]),
        (TOTAL, vec![-1, 1]),
        (("TOTAL", Some(42)), vec![1, 1]),
        (("MERCHANT", None), vec![0]),
        (("DEFAULT", Some(42)), vec![0]),
        (DEFAULT, vec![0, 0]),
        (("OTHER", None), vec![0]),
        (("MERCHANT", Some(0)), vec![0]),
    ] {
        assert!(
            request(&mut ops.maker, &generated(32), scope, &limits)
                .await
                .is_err(),
            "{scope:?} {limits:?}"
        );
    }
    request(&mut ops.maker, &key, TOTAL, &[1, 1]).await.unwrap();
    ops.run("UPDATE payout_block SET cause = 'LEDGER'").await;
    assert!(approve(&mut ops.checker, &key).await.is_err());
    ops.run("UPDATE payout_block SET cause = 'STAFF'").await;
    ops.run("UPDATE payout_control SET revision = revision + 1")
        .await;
    assert_eq!(
        refusal(approve(&mut ops.checker, &key).await),
        "Stale payout limit request"
    );
}

#[tokio::test]
async fn batches_get_their_limits_once_the_tables_of_the_payouts_sent_alone_are_dropped() {
    let mut ops = Operators::stopped().await;
    ops.run(THE_OLD_PAYOUT_TABLES_ARE_DROPPED).await;

    ops.agreed(TOTAL, &[2, 2]).await.unwrap();
    ops.agreed(DEFAULT, &[1]).await.unwrap();

    assert_eq!(ops.kept().await[0], json!([2, 2]));
}

#[tokio::test]
async fn the_most_one_person_may_set_is_changed_by_two_people_under_the_stop_like_a_total() {
    let mut ops = Operators::start().await;
    let one_person = "SELECT jsonb_agg(jsonb_build_array(round_amount, unresolved_amount, largest_by_one_person))
        FROM payout_total_limit";
    assert_eq!(
        refusal(ops.agreed(ONE_PERSON, &[700]).await),
        "Payout limits require enforcement, a global staff stop and no deciding run"
    );
    ops.run(STOP).await;
    let key = generated(32);
    let proposal = request(&mut ops.maker, &key, ONE_PERSON, &[700])
        .await
        .unwrap();
    assert_eq!(
        json!([
            proposal["scope"],
            proposal["merchant_id"],
            proposal["limits"],
            proposal["previous"]
        ]),
        json!(["ONE_PERSON", null, [700], null])
    );
    assert_eq!(
        refusal(approve(&mut ops.maker, &key).await),
        "A different person must approve the request"
    );
    let kept: Option<Value> = sqlx::query_scalar(one_person)
        .fetch_one(&mut ops.owner)
        .await
        .unwrap();
    assert_eq!(kept, None);
    let receipt = approve(&mut ops.checker, &key).await.unwrap();
    assert_eq!(receipt["version"], 1);
    let kept: Value = sqlx::query_scalar(one_person)
        .fetch_one(&mut ops.owner)
        .await
        .unwrap();
    assert_eq!(kept, json!([[0, 0, 700]]));

    ops.agreed(TOTAL, &[500, 900]).await.unwrap();
    let again = request(&mut ops.maker, &generated(32), ONE_PERSON, &[300])
        .await
        .unwrap();
    assert_eq!(again["previous"], json!([700]));
    ops.agreed(ONE_PERSON, &[0]).await.unwrap();
    assert_eq!(
        refusal(approve(&mut ops.checker, again["request_key"].as_str().unwrap()).await),
        "Stale payout limit request"
    );
    ops.agreed(ONE_PERSON, &[PAYOUT_BATCH_AMOUNT_MAX])
        .await
        .unwrap();
    let kept: Value = sqlx::query_scalar(one_person)
        .fetch_one(&mut ops.owner)
        .await
        .unwrap();
    assert_eq!(kept, json!([[500, 900, PAYOUT_BATCH_AMOUNT_MAX]]));
    for refused in [&[PAYOUT_BATCH_AMOUNT_MAX + 1][..], &[-1], &[1, 2], &[]] {
        assert!(
            ops.agreed(ONE_PERSON, refused).await.is_err(),
            "{refused:?}"
        );
    }
    assert!(
        request(
            &mut ops.maker,
            &generated(32),
            ("ONE_PERSON", Some(42)),
            &[1]
        )
        .await
        .is_err()
    );
    assert_eq!(
        ops.kept().await[1],
        Value::Null,
        "the most of one person is no limit of a merchant"
    );
}
