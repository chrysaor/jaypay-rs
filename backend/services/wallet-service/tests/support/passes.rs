use std::{ops::Deref, time::Duration};

use jaypay_common::{jobs, metrics::Metrics};
use outlast::saga::Saga;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use wallet_service::{
    adapter::{
        ledger::{Ledger, LedgerAnswer, LedgerStep},
        ledger_pass::{LedgerPass, Pass, PassTiming, Phase, Stepped},
        top_up::{Stage, TopUp, TopUpOrder},
    },
    domain::top_up_check::Finding,
};

use super::{Postgres, ledger::MoneyLedger};

pub const AMOUNT: i64 = 7_000;
pub const MEMBER: &str = "7";
pub const READS_AGAIN: PassTiming = PassTiming {
    reads_again_for: Duration::from_secs(20 * 60),
    ..AT_ONCE
};
pub const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    walk_waits_at_most: Duration::from_secs(1800),
    reads_again_for: Duration::ZERO,
    reads_again_until_it_is: Duration::from_secs(3300),
};

#[derive(Clone)]
pub struct Worker {
    pool: PgPool,
    pass: LedgerPass,
}

impl Worker {
    pub fn new(pool: PgPool, ledger: Ledger, instance: String, timing: PassTiming) -> Self {
        Self {
            pass: LedgerPass::new(pool.clone(), ledger, instance, timing),
            pool,
        }
    }

    pub async fn leased(&self) -> Result<Option<Pass>, sqlx::Error> {
        jobs::admit(&self.pool, &self.pass).await?;
        self.pass.leased().await
    }

    pub async fn turn(&self) -> Result<Option<Stepped>, sqlx::Error> {
        jobs::admit(&self.pool, &self.pass).await?;
        self.pass.turn().await
    }
}

impl Deref for Worker {
    type Target = LedgerPass;

    fn deref(&self) -> &LedgerPass {
        &self.pass
    }
}

pub struct Stack {
    pub _postgres: Postgres,
    pub pool: PgPool,
    pub money: MoneyLedger,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Kept {
    pub request_id: String,
    pub kind: String,
    pub passes_seen: i64,
    pub first_pass_id: i64,
    pub last_pass_id: i64,
    pub cleared_pass_id: Option<i64>,
}

pub fn ordered(batch: u32, place: usize) -> String {
    format!("{batch:08x}-0000-4000-8000-{place:012x}")
}

pub fn count(pass: &Value, column: &str) -> i64 {
    pass[column]
        .as_i64()
        .unwrap_or_else(|| panic!("{column} of {pass}"))
}

pub fn counts(pass: &Value) -> [i64; 6] {
    [
        "top_ups_read",
        "matched",
        "in_progress",
        "refused",
        "differing",
        "not_compared",
    ]
    .map(|column| count(pass, column))
}

pub fn moved(stepped: Stepped) -> Pass {
    match stepped {
        Stepped::Moved(pass) => pass,
        other => panic!("{other:?}"),
    }
}

impl Stack {
    pub async fn start() -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database(&Metrics::default()).await;
        database
            .migrate(wallet_service::migrations())
            .await
            .unwrap();
        let pool = database.pool().clone();
        let money = MoneyLedger::start(&postgres).await;
        Self {
            _postgres: postgres,
            pool,
            money,
        }
    }

    pub fn timed(&self, instance: &str, timing: PassTiming) -> Worker {
        Worker::new(
            self.pool.clone(),
            self.money.ledger.clone(),
            instance.to_owned(),
            timing,
        )
    }

    pub fn worker(&self, instance: &str) -> Worker {
        self.timed(instance, AT_ONCE)
    }

    pub async fn history(&self, id: &str, copied: Option<&str>) {
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(MEMBER)
        .bind(AMOUNT)
        .bind(copied)
        .execute(&self.pool)
        .await
        .unwrap();
        if copied.is_none() {
            self.lists(std::slice::from_ref(&id.to_owned())).await;
        }
    }

    pub async fn lists(&self, ids: &[String]) {
        sqlx::query("INSERT INTO top_up_ledger_to_compare (request_id) SELECT unnest($1::text[])")
            .bind(ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    pub async fn listed(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT request_id FROM top_up_ledger_to_compare ORDER BY request_id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    pub async fn place(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(place) - 'moved_at' FROM top_up_ledger_place place")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn these(&self, ids: &[String], stage: &Stage) {
        self.begun_by_0_22_0(ids, stage).await;
        self.lists(ids).await;
    }

    pub async fn begun_by_0_22_0(&self, ids: &[String], stage: &Stage) {
        let states: Vec<Value> = ids
            .iter()
            .map(|id| json!({"order": TopUpOrder::new(id, MEMBER, AMOUNT, "bank", "110"), "stage": stage}))
            .collect();
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount) SELECT id, $2, $3 FROM unnest($1::text[]) id",
        )
        .bind(ids)
        .bind(MEMBER)
        .bind(AMOUNT)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outlast_saga (kind, id, state, version) \
             SELECT $1, id, state, 4 FROM unnest($2::text[], $3::jsonb[]) AS given (id, state)",
        )
        .bind(TopUp::KIND)
        .bind(ids)
        .bind(states)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn at(&self, stage: &Stage) -> String {
        let id = Uuid::new_v4().to_string();
        self.these(std::slice::from_ref(&id), stage).await;
        id
    }

    pub async fn carried(&self, id: &str, step: LedgerStep, amount: i64) {
        let answer = self
            .money
            .ledger
            .carry(step, id, MEMBER, amount)
            .await
            .unwrap();
        assert_eq!(answer, LedgerAnswer::Carried, "{step:?}");
    }

    pub async fn credited(&self) -> String {
        let id = self.at(&Stage::Recharged).await;
        self.carried(&id, LedgerStep::Credit, AMOUNT).await;
        id
    }

    pub async fn moves(&self, ids: &[String]) {
        let moved = sqlx::query(
            "UPDATE outlast_saga SET version = version + 1 WHERE kind = $1 AND id = ANY($2)",
        )
        .bind(TopUp::KIND)
        .bind(ids)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), ids.len() as u64);
    }

    pub async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM top_up_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn passes(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_pass")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn kept(&self) -> Vec<Kept> {
        sqlx::query_as(
            "SELECT request_id, kind, passes_seen, first_pass_id, last_pass_id, cleared_pass_id \
             FROM top_up_ledger_finding ORDER BY finding_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    pub async fn open(&self) -> Vec<(String, String)> {
        let mut open: Vec<(String, String)> = self
            .kept()
            .await
            .into_iter()
            .filter(|kept| kept.cleared_pass_id.is_none())
            .map(|kept| (kept.request_id, kept.kind))
            .collect();
        open.sort();
        open
    }

    pub async fn open_of(&self, kind: Finding) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM top_up_ledger_finding WHERE kind = $1 AND cleared_at IS NULL",
        )
        .bind(kind.name())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn ended(&self, worker: &Worker) -> Value {
        let turned = worker.turn().await.unwrap();
        assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
        let pass = self.pass().await;
        assert_eq!(pass["phase"], "ENDED");
        assert_eq!(pass["lease_id"], Value::Null);
        let [read, matched, in_progress, refused, differing, not_compared] = counts(&pass);
        assert_eq!(
            read,
            matched + in_progress + refused + differing + not_compared
        );
        pass
    }

    pub async fn walked(&self, worker: &Worker) -> Pass {
        let mut pass = worker.leased().await.unwrap().unwrap();
        while pass.phase == Phase::Walking {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn step_while_they_move(&self, worker: &Worker, pass: &Pass, ids: &[String]) -> Pass {
        let answered = &self.money.faults.reads.answered;
        answered.hold_the_next();
        let stepping = tokio::spawn({
            let (worker, pass) = (worker.clone(), pass.clone());
            async move { worker.step(&pass).await }
        });
        answered.reached().await;
        self.moves(ids).await;
        answered.let_through();
        moved(stepping.await.unwrap().unwrap())
    }

    pub async fn ended_while_they_move_at_both_looks(
        &self,
        worker: &Worker,
        ids: &[String],
    ) -> Value {
        let pass = self.walked(worker).await;
        let pass = self.step_while_they_move(worker, &pass, ids).await;
        let pass = moved(worker.step(&pass).await.unwrap());
        assert_eq!(pass.phase, Phase::LookingAgain);
        let pass = self.step_while_they_move(worker, &pass, ids).await;
        self.finished(worker, pass).await
    }

    pub async fn finished(&self, worker: &Worker, mut pass: Pass) -> Value {
        loop {
            match worker.step(&pass).await.unwrap() {
                Stepped::Moved(next) => pass = next,
                Stepped::Ended(_) => return self.pass().await,
                other => panic!("{other:?}"),
            }
        }
    }

    pub async fn lease_runs_out(&self) {
        let expired = sqlx::query(
            "UPDATE top_up_ledger_pass SET leased_until = now() - interval '1 second' WHERE lease_id IS NOT NULL",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(expired.rows_affected(), 1);
    }

    pub async fn asked(&self) -> usize {
        let reads = &self.money.faults.reads;
        reads.asked_for_records()
            + reads.asked_for_entries()
            + reads.asked_for_named()
            + reads.asked_for_old_entries()
    }

    pub async fn lap(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(lap) - 'started_at' - 'moved_at' FROM top_up_ledger_lap lap ORDER BY lap_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn laps(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_lap")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn agreed_long_ago(&self, worker: &Worker, many: usize) -> Vec<String> {
        let mut ids = Vec::new();
        for _ in 0..many {
            ids.push(self.credited().await);
        }
        ids.sort();
        let pass = self.ended(worker).await;
        assert_eq!(pass["result"], "PASS");
        assert_eq!(self.listed().await, Vec::<String>::new());
        ids
    }

    pub async fn reads_the_lap(&self, worker: &Worker) -> Pass {
        let mut pass = worker.leased().await.unwrap().unwrap();
        while self.pass().await["lap_id"].is_null() {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn the_pass_has_read_the_lap_for(&self, minutes: i32) {
        self.back_by("lap_read_since", minutes).await;
    }

    pub async fn the_pass_started(&self, minutes_ago: i32) {
        self.back_by("started_at", minutes_ago).await;
    }

    async fn back_by(&self, column: &str, minutes: i32) {
        let moved = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE top_up_ledger_pass SET {column} = now() - make_interval(mins => $1) WHERE ended_at IS NULL"
        )))
        .bind(minutes)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), 1);
    }

    pub async fn posts(&self, key: &str, owner: &str) {
        self.posts_within(&self.money.pool, key, owner).await;
    }

    pub async fn posts_within<'c>(
        &self,
        ledger: impl sqlx::PgExecutor<'c>,
        key: &str,
        owner: &str,
    ) {
        sqlx::query(
            "WITH posted AS (INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now()) RETURNING entry_key) \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT entry_key, account_type, account_owner, amount FROM posted \
             CROSS JOIN (VALUES ('RECHARGE_SUSPENSE', $2, 10::bigint), ('MERCHANT_PAYABLES', '9', -10::bigint)) \
                 line (account_type, account_owner, amount)",
        )
        .bind(key)
        .bind(owner)
        .execute(ledger)
        .await
        .unwrap();
    }

    pub async fn stands_at(&self, id: &str, stage: &Stage) {
        let moved = sqlx::query(
            "UPDATE outlast_saga SET state = jsonb_set(state, '{stage}', $2), version = version + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(json!(stage))
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), 1);
    }

    pub async fn the_ledger_is_restored(&self) {
        sqlx::raw_sql(
            "TRUNCATE ledger_entry, ledger_line, ledger_top_up_opened, wallet_change, ledger_command CASCADE; \
             UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()",
        )
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    pub async fn ended_before(&self, result: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO top_up_ledger_pass (phase, walk_verified, findings, result, ended_at, not_compared, top_ups_read) \
             VALUES ('ENDED', $1 <> 'INCOMPLETE', ($1 = 'MISMATCH')::int, $1, now(), \
                 ($1 = 'INCOMPLETE')::int, ($1 = 'INCOMPLETE')::int) \
             RETURNING pass_id",
        )
        .bind(result)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn found_before(&self, pass_id: i64, kind: Finding, many: i32) {
        sqlx::query(
            "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id) \
             SELECT 'z-before-' || lpad(place::text, 6, '0'), $2, $1, $1 FROM generate_series(1, $3) place",
        )
        .bind(pass_id)
        .bind(kind.name())
        .bind(many)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn journals(&self, keys: &str, many: i32) {
        sqlx::query(
            "WITH posted AS (INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT $1 || lpad(place::text, 6, '0'), now() FROM generate_series(1, $2) place RETURNING entry_key) \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT entry_key, account_type, account_owner, amount FROM posted \
             CROSS JOIN (VALUES ('WALLET', '7', 10::bigint), ('MERCHANT_PAYABLES', '9', -10::bigint)) \
                 line (account_type, account_owner, amount)",
        )
        .bind(keys)
        .bind(many)
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    pub async fn orphan(&self) -> String {
        let id = Uuid::new_v4().to_string();
        self.carried(&id, LedgerStep::Credit, AMOUNT).await;
        id
    }

    pub async fn of_another_flow(&self, id: &str) {
        let changed = sqlx::query(
            "UPDATE ledger_top_up_opened SET opened_by = 'another' WHERE request_id = $1",
        )
        .bind(id)
        .execute(&self.money.pool)
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    }
}
