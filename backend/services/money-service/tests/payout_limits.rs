mod support;

use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use support::{Postgres, generated};

#[tokio::test]
async fn neither_operation_is_available_to_the_service_or_an_unassigned_login() {
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("CREATE ROLE observer LOGIN")
        .execute(&mut owner)
        .await
        .unwrap();
    for role in ["money_service", "observer"] {
        for signature in [
            "public.request_payout_limit(text,bigint,bigint[],bigint[],text,text)",
            "public.approve_payout_limit(text)",
        ] {
            let allowed: Option<bool> = sqlx::query_scalar(
                "SELECT has_function_privilege($1, to_regprocedure($2), 'EXECUTE')",
            )
            .bind(role)
            .bind(signature)
            .fetch_one(&mut owner)
            .await
            .unwrap();
            assert_eq!(allowed, Some(false), "{role} {signature}");
        }
    }
}

const GLOBAL: [i64; 4] = [10, 5000, 8, 4000];
const MERCHANT: [i64; 4] = [5, 2500, 3, 1500];
const STOP: &str = "INSERT INTO payout_block
    (scope, cause, opened_incarnation, opened_at, opened_revision,
     last_observed_incarnation, last_observed_revision)
    SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision FROM payout_control";

struct Operators {
    postgres: Postgres,
    owner: PgConnection,
    maker: PgConnection,
    checker: PgConnection,
}

impl Operators {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
        sqlx::raw_sql("CREATE ROLE maker LOGIN;
            CREATE ROLE checker LOGIN;
            GRANT CONNECT ON DATABASE money TO maker, checker;
            GRANT USAGE ON SCHEMA public TO maker, checker;
            GRANT EXECUTE ON FUNCTION public.request_payout_limit(text,bigint,bigint[],bigint[],text,text)
                TO maker;
            GRANT EXECUTE ON FUNCTION public.approve_payout_limit(text) TO maker, checker")
            .execute(&mut owner).await.unwrap();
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

    async fn counts(&mut self) -> (i64, i64, i64) {
        sqlx::query_as("SELECT (SELECT count(*) FROM payout_limit_request),
            (SELECT count(*) FROM payout_limit_receipt), (SELECT count(*) FROM payout_budget_limit)")
            .fetch_one(&mut self.owner).await.unwrap()
    }

    async fn limits(&mut self) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_agg(jsonb_build_array(merchant_id, round_id, round_count,
                round_amount, unresolved_count, unresolved_amount) ORDER BY merchant_id NULLS FIRST)
            FROM payout_budget_limit WHERE incarnation = (SELECT incarnation FROM payout_control)",
        )
        .fetch_one(&mut self.owner)
        .await
        .unwrap()
    }
}

async fn request(
    connection: &mut PgConnection,
    key: &str,
    global: &[i64],
) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT public.request_payout_limit($1, 42, $2, $3, 'Review exposure', 'CASE-1')",
    )
    .bind(key)
    .bind(global)
    .bind(MERCHANT.as_slice())
    .fetch_one(connection)
    .await
}

async fn approve(connection: &mut PgConnection, key: &str) -> Result<Value, sqlx::Error> {
    sqlx::query_scalar("SELECT public.approve_payout_limit($1)")
        .bind(key)
        .fetch_one(connection)
        .await
}

#[tokio::test]
async fn only_a_second_login_can_apply_both_limits_and_retries_keep_the_original_answers() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    let key = generated(32);
    assert!(request(&mut ops.checker, &key, &GLOBAL).await.is_err());
    let proposal = request(&mut ops.maker, &key, &GLOBAL).await.unwrap();
    assert_eq!(proposal["requested_by"], "maker");
    assert_eq!(proposal["reason"], "Review exposure");
    assert_eq!(proposal["reference"], "CASE-1");
    assert_eq!(proposal["merchant_id"], 42);
    assert_eq!(proposal["global_limits"], json!(GLOBAL));
    assert_eq!(proposal["merchant_limits"], json!(MERCHANT));
    assert_eq!(proposal["base_version"], 0);
    assert!(approve(&mut ops.maker, &key).await.is_err());
    assert!(
        request(&mut ops.maker, &key, &[9, 5000, 8, 4000])
            .await
            .is_err()
    );
    assert_eq!(ops.counts().await, (1, 0, 0));

    let receipt = approve(&mut ops.checker, &key).await.unwrap();
    assert_eq!(receipt["approved_by"], "checker");
    assert_eq!(receipt["version"], 1);
    assert_eq!(receipt["request_key"], key);
    assert_eq!(
        ops.limits().await,
        json!([[null, 1, 10, 5000, 8, 4000], [42, 1, 5, 2500, 3, 1500]])
    );

    ops.run(
        "UPDATE payout_control SET revision = revision + 1;
             UPDATE payout_block SET closed_at = now(), closed_revision = opened_revision + 1,
                closed_incarnation = opened_incarnation",
    )
    .await;
    assert_eq!(
        request(&mut ops.maker, &key, &GLOBAL).await.unwrap(),
        proposal
    );
    assert_eq!(approve(&mut ops.checker, &key).await.unwrap(), receipt);
    assert!(approve(&mut ops.maker, &key).await.is_err());
    assert_eq!(ops.counts().await, (1, 1, 2));
}

#[tokio::test]
async fn an_aborted_approval_leaves_a_retryable_request_and_no_partial_limits() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    let key = generated(32);
    request(&mut ops.maker, &key, &GLOBAL).await.unwrap();
    let mut checker = PgConnection::connect(&ops.postgres.url_of("checker"))
        .await
        .unwrap();
    let mut tx = checker.begin().await.unwrap();
    approve(&mut tx, &key).await.unwrap();
    assert_eq!(ops.counts().await, (1, 0, 0));
    tx.rollback().await.unwrap();
    assert_eq!(ops.counts().await, (1, 0, 0));
    approve(&mut ops.checker, &key).await.unwrap();
    assert_eq!(ops.counts().await, (1, 1, 2));
}

#[tokio::test]
async fn competing_approvals_have_one_winner_and_cannot_apply_a_stale_proposal() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    let first = generated(32);
    let second = generated(32);
    request(&mut ops.maker, &first, &GLOBAL).await.unwrap();
    let other = [12, 6000, 9, 4500];
    request(&mut ops.maker, &second, &other).await.unwrap();
    let mut peer = PgConnection::connect(&ops.postgres.url_of("checker"))
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        approve(&mut ops.checker, &first),
        approve(&mut peer, &second)
    );
    let (won, lost, limits) = match (a, b) {
        (Ok(_), Err(_)) => (&first, &second, GLOBAL),
        (Err(_), Ok(_)) => (&second, &first, other),
        result => panic!("Expected one approval, got {result:?}"),
    };
    assert!(approve(&mut peer, lost).await.is_err());
    let (a, b) = tokio::join!(approve(&mut ops.checker, won), approve(&mut peer, won));
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(ops.counts().await, (2, 1, 2));
    assert_eq!(
        ops.limits().await,
        json!([
            [null, 1, limits[0], limits[1], limits[2], limits[3]],
            [42, 1, 5, 2500, 3, 1500]
        ])
    );
}

#[tokio::test]
async fn both_steps_require_enforcement_a_global_staff_stop_and_no_deciding_run() {
    let mut ops = Operators::start().await;
    let key = generated(32);
    assert!(request(&mut ops.maker, &key, &GLOBAL).await.is_err());
    ops.run(STOP).await;
    request(&mut ops.maker, &key, &GLOBAL).await.unwrap();
    for change in [
        "UPDATE payout_block SET cause = 'LEDGER'",
        "UPDATE payout_block SET cause = 'STAFF', scope = 'MERCHANT', merchant_id = '42'",
        "UPDATE payout_block SET scope = 'GLOBAL', merchant_id = NULL;
         UPDATE payout_control SET enforced_since = NULL, evidence_max_age_seconds = NULL",
        "INSERT INTO ledger_reconciliation_run
            (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at)
            VALUES ('SCHEDULED', now(), 3, 'test', 'RUNNING', now(), now() + interval '1 minute');
         UPDATE payout_control SET enforced_since = now(), evidence_max_age_seconds = 300,
            deciding_run_id = (SELECT max(run_id) FROM ledger_reconciliation_run),
            deciding_incarnation = incarnation, deciding_revision = revision",
    ] {
        ops.run(change).await;
        assert!(
            request(&mut ops.maker, &generated(32), &GLOBAL)
                .await
                .is_err(),
            "{change}"
        );
        assert!(approve(&mut ops.checker, &key).await.is_err(), "{change}");
    }
    ops.run(
        "UPDATE payout_control SET deciding_run_id = NULL, deciding_revision = NULL,
        deciding_incarnation = NULL, revision = revision + 1",
    )
    .await;
    assert!(approve(&mut ops.checker, &key).await.is_err());
    assert_eq!(ops.counts().await, (1, 0, 0));
}

#[tokio::test]
async fn limits_change_without_resetting_usage_or_opening_another_round() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    let first = generated(32);
    request(&mut ops.maker, &first, &GLOBAL).await.unwrap();
    let original = approve(&mut ops.checker, &first).await.unwrap();
    ops.run("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:7', now());
        INSERT INTO payout_obligation (payment_id,debit_request_id,entry_key,merchant_id,owed,
            offset_kept,sent,provenance,control_incarnation,control_revision)
            SELECT 7, 'payment-7-decrease','payout:7',42,500,0,500,'LIVE',incarnation,revision
            FROM payout_control;
        INSERT INTO payout_reservation (payment_id,attempt_key,sent,currency,merchant_id,
            incarnation,control_revision,round_id,account_id)
            SELECT 7,gen_random_uuid()::text,500,'KRW',42,incarnation,revision,1,1 FROM payout_control").await;
    let usage = "SELECT to_jsonb(r) FROM payout_reservation r";
    let before: Value = sqlx::query_scalar(usage)
        .fetch_one(&mut ops.owner)
        .await
        .unwrap();
    let second = generated(32);
    let proposal = request(&mut ops.maker, &second, &[0; 4]).await.unwrap();
    assert_eq!(proposal["previous_global"], json!(GLOBAL));
    assert_eq!(proposal["previous_merchant"], json!(MERCHANT));
    let receipt = approve(&mut ops.checker, &second).await.unwrap();
    assert_eq!(receipt["version"], 2);
    assert_eq!(approve(&mut ops.checker, &first).await.unwrap(), original);
    assert_eq!(
        ops.limits().await,
        json!([[null, 1, 0, 0, 0, 0], [42, 1, 5, 2500, 3, 1500]])
    );
    assert_eq!(ops.counts().await, (2, 2, 2));
    let after: Value = sqlx::query_scalar(usage)
        .fetch_one(&mut ops.owner)
        .await
        .unwrap();
    assert_eq!(before, after);
    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), sum(sent)::bigint,
        (SELECT count(*) FROM ledger_entry) FROM payout_reservation",
    )
    .fetch_one(&mut ops.owner)
    .await
    .unwrap();
    assert_eq!(totals, (1, 500, 1));
}

#[tokio::test]
async fn a_skipped_merchant_write_cannot_leave_a_global_limit_or_a_receipt() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    let key = generated(32);
    request(&mut ops.maker, &key, &GLOBAL).await.unwrap();
    ops.run(
        "CREATE FUNCTION skip_merchant() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RETURN NULL; END; $$;
             CREATE TRIGGER skip_merchant BEFORE INSERT ON payout_budget_limit
             FOR EACH ROW WHEN (NEW.merchant_id IS NOT NULL) EXECUTE FUNCTION skip_merchant()",
    )
    .await;
    assert!(approve(&mut ops.checker, &key).await.is_err());
    assert_eq!(ops.counts().await, (1, 0, 0));
    ops.run("DROP TRIGGER skip_merchant ON payout_budget_limit")
        .await;
    approve(&mut ops.checker, &key).await.unwrap();
    assert_eq!(ops.counts().await, (1, 1, 2));
}

#[tokio::test]
async fn execution_grants_cannot_change_tables_or_replace_the_session_identity() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    for connection in [&mut ops.maker, &mut ops.checker] {
        for statement in [
            "UPDATE payout_budget_limit SET round_amount = 1",
            "DELETE FROM payout_limit_receipt",
            "INSERT INTO payout_limit_request DEFAULT VALUES",
            "SELECT public.change_payout_limit(true, NULL, NULL, NULL, NULL, NULL, NULL)",
        ] {
            let err = sqlx::query(statement)
                .execute(&mut *connection)
                .await
                .unwrap_err();
            assert_eq!(
                err.as_database_error().unwrap().code().as_deref(),
                Some("42501"),
                "{statement}"
            );
        }
    }
    ops.run("GRANT checker TO maker").await;
    let key = generated(32);
    request(&mut ops.maker, &key, &GLOBAL).await.unwrap();
    sqlx::query("SET ROLE checker")
        .execute(&mut ops.maker)
        .await
        .unwrap();
    assert!(approve(&mut ops.maker, &key).await.is_err());
    assert_eq!(ops.counts().await, (1, 0, 0));
    approve(&mut ops.checker, &key).await.unwrap();
    for statement in [
        "UPDATE payout_limit_request SET reason = 'changed'",
        "DELETE FROM payout_limit_receipt",
        "TRUNCATE payout_limit_receipt",
    ] {
        assert!(
            sqlx::query(statement)
                .execute(&mut ops.owner)
                .await
                .is_err()
        );
    }
    assert_eq!(ops.counts().await, (1, 1, 2));
}

#[tokio::test]
async fn malformed_limits_and_a_snapshot_older_than_the_lock_are_rejected() {
    let mut ops = Operators::start().await;
    ops.run(STOP).await;
    for invalid in [&[][..], &[1, 2, 3], &[1, 2, 3, -1], &[1, 2, 3, 4, 5]] {
        assert!(
            request(&mut ops.maker, &generated(32), invalid)
                .await
                .is_err()
        );
    }
    let key = generated(32);
    let mut tx = ops.maker.begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(request(&mut tx, &key, &GLOBAL).await.is_err());
    tx.rollback().await.unwrap();
    assert_eq!(ops.counts().await, (0, 0, 0));
    let mut tx = ops.maker.begin().await.unwrap();
    request(&mut tx, &key, &GLOBAL).await.unwrap();
    let locks: (bool, bool, bool) = sqlx::query_as(
        "SELECT
        pg_try_advisory_xact_lock(hashtext('payout-budget'),hashtext('KRW')),
        pg_try_advisory_xact_lock(hashtext('payout_control')),
        pg_try_advisory_xact_lock_shared(hashtext('payout_control'))",
    )
    .fetch_one(&mut ops.owner)
    .await
    .unwrap();
    assert_eq!(locks, (false, false, true));
    tx.rollback().await.unwrap();
    assert_eq!(ops.counts().await, (0, 0, 0));
}
