use std::{ops::Deref, time::Duration};

use jaypay_common::jobs;
use remittance_service::adapter::{
    ledger::Ledger,
    ledger_pass::{LedgerPass, Pass, PassTiming, Phase, Stepped},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::sleep;
use uuid::Uuid;

use super::{Postgres, ledger::MoneyLedger};

pub const AMOUNT: i64 = 7_000;
pub const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    start_after: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    ledger_waited_for_at_most: Duration::from_secs(1800),
    reads_again_for: Duration::ZERO,
    reads_again_until_it_is: Duration::from_secs(3300),
};
pub const READS_AGAIN: PassTiming = PassTiming {
    reads_again_for: Duration::from_secs(20 * 60),
    ..AT_ONCE
};
pub const ALONE: &str = "ENTRY_WITHOUT_A_REMITTANCE";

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
    pub named_id: String,
    pub kind: String,
    pub passes_seen: i64,
    pub first_pass_id: i64,
    pub last_pass_id: i64,
    pub cleared_pass_id: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Sent {
    pub id: Uuid,
    pub sender: i64,
    pub receiver: Option<i64>,
    pub amount: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct Line {
    pub line_id: i64,
    pub account_type: String,
    pub account_owner: String,
    pub amount: i64,
}

#[derive(Clone, Copy, Debug)]
pub enum Swapped {
    Lines,
    Amounts,
    OwnersOf(&'static str),
}

pub fn ordered(batch: u32, place: usize) -> Uuid {
    Uuid::parse_str(&format!("{batch:08x}-0000-4000-8000-{place:012x}")).unwrap()
}

pub fn count(pass: &Value, column: &str) -> i64 {
    pass[column]
        .as_i64()
        .unwrap_or_else(|| panic!("{column} of {pass}"))
}

pub fn counts(pass: &Value) -> [i64; 5] {
    [
        "remittances_read",
        "matched",
        "in_progress",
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

pub fn cursor_of(key: &str) -> String {
    key.bytes().map(|byte| format!("{byte:02x}")).collect()
}

pub fn debit_of(id: &str) -> String {
    format!("remittance-{id}-decrease")
}

pub fn credit_of(id: &str) -> String {
    format!("remittance-{id}-increase")
}

pub fn refund_of(id: &str) -> String {
    format!("remittance-{id}-refund")
}

pub fn member() -> i64 {
    i64::try_from(Uuid::new_v4().as_u128() % 900_000_000_000 + 100_000_000_000).unwrap()
}

impl Stack {
    pub async fn start() -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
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

    pub async fn wallet_of(&self, member: i64, balance: i64) {
        self.money
            .done(
                "/money/create-member-money",
                json!({"membershipId": member.to_string()}),
            )
            .await;
        if balance > 0 {
            self.applied(
                "/money/increase",
                &Uuid::new_v4().to_string(),
                member,
                balance,
            )
            .await;
        }
    }

    pub async fn applied(&self, path: &str, request_id: &str, member: i64, amount: i64) {
        let answer = self
            .money
            .done(
                path,
                json!({"requestId": request_id, "targetMembershipId": member.to_string(), "amount": amount}),
            )
            .await;
        assert_eq!(answer["moneyChangingResultStatus"], 1, "{answer}");
    }

    pub async fn debited(&self, id: &str, sender: i64, amount: i64, to_a_bank_account: bool) {
        let mut body = json!({"requestId": debit_of(id), "targetMembershipId": sender.to_string(), "amount": amount});
        if to_a_bank_account {
            body["bankTransfer"] = json!(true);
        }
        let answer = self.money.done("/money/decrease", body).await;
        assert_eq!(answer["moneyChangingResultStatus"], 1, "{answer}");
    }

    pub async fn credited(&self, id: &str, receiver: i64, amount: i64) {
        self.applied("/money/increase", &credit_of(id), receiver, amount)
            .await;
    }

    pub async fn refunded(&self, request_id: &str, id: &str) {
        self.money
            .done(
                "/money/refund",
                json!({"requestId": request_id, "refundedRequestId": debit_of(id)}),
            )
            .await;
    }

    pub async fn confirmed(&self, id: &str) {
        self.money
            .done(
                "/ledger/transfers/confirm",
                json!({"requestId": debit_of(id)}),
            )
            .await;
    }

    pub async fn stored_by_0_22_0(&self, sent: &Sent, status: &str) {
        sqlx::query(
            "INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
             to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now(), now())",
        )
        .bind(sent.id)
        .bind(sent.id.to_string())
        .bind(sent.sender)
        .bind(if sent.receiver.is_some() { "MEMBER" } else { "BANK_ACCOUNT" })
        .bind(sent.receiver)
        .bind(sent.receiver.is_none().then_some("bank"))
        .bind(sent.receiver.is_none().then_some("100-200"))
        .bind(sent.amount)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn stored(&self, sent: &Sent, status: &str) {
        self.stored_by_0_22_0(sent, status).await;
        self.lists(&[sent.id]).await;
    }

    pub async fn lists(&self, ids: &[Uuid]) {
        sqlx::query(
            "INSERT INTO remittance_ledger_to_compare (remittance_id) SELECT unnest($1::uuid[])",
        )
        .bind(ids)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn these(&self, ids: &[Uuid], status: &str) {
        sqlx::query(
            "WITH stored AS (INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, \
             to_membership_id, amount, remittance_status, requested_at, updated_at) \
             SELECT id, id::text, 1, 'MEMBER', 2, $2, $3, now(), now() FROM unnest($1::uuid[]) id RETURNING remittance_id) \
             INSERT INTO remittance_ledger_to_compare (remittance_id) SELECT remittance_id FROM stored",
        )
        .bind(ids)
        .bind(AMOUNT)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn at_rest_long_ago(&self, batch: u32, many: usize) -> Vec<Uuid> {
        let ids: Vec<Uuid> = (0..many).map(|place| ordered(batch, place)).collect();
        sqlx::query(
            "INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, \
             to_membership_id, amount, remittance_status, requested_at, updated_at) \
             SELECT id, id::text, 1, 'MEMBER', 2, $2, 'FAILED', now(), now() FROM unnest($1::uuid[]) id",
        )
        .bind(&ids)
        .bind(AMOUNT)
        .execute(&self.pool)
        .await
        .unwrap();
        ids
    }

    pub async fn lap(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(lap) - 'started_at' - 'moved_at' FROM remittance_ledger_lap lap ORDER BY lap_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn laps(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM remittance_ledger_lap")
            .fetch_one(&self.pool)
            .await
            .unwrap()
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
            "UPDATE remittance_ledger_pass SET {column} = now() - make_interval(mins => $1) WHERE ended_at IS NULL"
        )))
        .bind(minutes)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), 1);
    }

    pub async fn requested(&self) -> Uuid {
        let id = Uuid::now_v7();
        self.these(&[id], "REQUESTED").await;
        id
    }

    pub async fn to_a_member(&self, amount: i64) -> Sent {
        let sent = Sent {
            id: Uuid::now_v7(),
            sender: member(),
            receiver: Some(member()),
            amount,
        };
        self.wallet_of(sent.sender, 1_000_000).await;
        self.wallet_of(sent.receiver.unwrap(), 0).await;
        sent
    }

    pub async fn to_a_bank_account(&self, amount: i64) -> Sent {
        let sent = Sent {
            id: Uuid::now_v7(),
            sender: member(),
            receiver: None,
            amount,
        };
        self.wallet_of(sent.sender, 1_000_000).await;
        sent
    }

    pub async fn completed(&self, amount: i64) -> Sent {
        let sent = self.to_a_member(amount).await;
        let id = sent.id.to_string();
        self.debited(&id, sent.sender, amount, false).await;
        self.credited(&id, sent.receiver.unwrap(), amount).await;
        self.stored(&sent, "COMPLETED").await;
        sent
    }

    pub async fn completed_to_a_bank_account(&self, amount: i64) -> Sent {
        let sent = self.to_a_bank_account(amount).await;
        let id = sent.id.to_string();
        self.debited(&id, sent.sender, amount, true).await;
        self.confirmed(&id).await;
        self.stored(&sent, "COMPLETED").await;
        sent
    }

    pub async fn orphan(&self) -> String {
        let id = Uuid::new_v4().to_string();
        let receiver = member();
        self.wallet_of(receiver, 0).await;
        self.credited(&id, receiver, AMOUNT).await;
        id
    }

    pub async fn listed(&self) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT remittance_id FROM remittance_ledger_to_compare ORDER BY remittance_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    pub async fn place(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(place) - 'moved_at' FROM remittance_ledger_place place")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn moves(&self, ids: &[Uuid]) {
        let moved = sqlx::query(
            "UPDATE remittance SET updated_at = updated_at + interval '1 millisecond' WHERE remittance_id = ANY($1)",
        )
        .bind(ids)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), ids.len() as u64);
    }

    pub async fn stands(&self, id: Uuid, status: &str) {
        let moved = sqlx::query(
            "UPDATE remittance SET remittance_status = $2, updated_at = now() WHERE remittance_id = $1",
        )
        .bind(id)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(moved.rows_affected(), 1);
    }

    pub async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM remittance_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    pub async fn passes(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM remittance_ledger_pass")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn kept(&self) -> Vec<Kept> {
        sqlx::query_as(
            "SELECT named_id, kind, passes_seen, first_pass_id, last_pass_id, cleared_pass_id \
             FROM remittance_ledger_finding ORDER BY finding_id",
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
            .map(|kept| (kept.named_id, kept.kind))
            .collect();
        open.sort();
        open
    }

    pub async fn evidence(&self, named_id: &str) -> (String, String) {
        sqlx::query_as(
            "SELECT remittance_service, ledger FROM remittance_ledger_finding \
             WHERE named_id = $1 AND cleared_at IS NULL ORDER BY finding_id DESC LIMIT 1",
        )
        .bind(named_id)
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
        pass
    }

    pub async fn walked(&self, worker: &Worker) -> Pass {
        let mut pass = worker.leased().await.unwrap().unwrap();
        while pass.phase == Phase::Walking {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    pub async fn step_while_they_move(&self, worker: &Worker, pass: &Pass, ids: &[Uuid]) -> Pass {
        let answered = &self.money.reads.answered;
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

    pub async fn step_while_its_writes_wait<Changed: Future<Output = ()>>(
        &self,
        worker: &Worker,
        pass: &Pass,
        changed: Changed,
    ) -> Pass {
        let mut holding = self.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE remittance_ledger_pass IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *holding)
            .await
            .unwrap();
        let stepping = tokio::spawn({
            let (worker, pass) = (worker.clone(), pass.clone());
            async move { worker.step(&pass).await }
        });
        for _ in 0..400 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE NOT granted AND relation = 'remittance_ledger_pass'::regclass",
            )
            .fetch_one(&mut *holding)
            .await
            .unwrap();
            if waiting > 0 {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        changed.await;
        holding.commit().await.unwrap();
        moved(stepping.await.unwrap().unwrap())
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
            "UPDATE remittance_ledger_pass SET leased_until = now() - interval '1 second' WHERE lease_id IS NOT NULL",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(expired.rows_affected(), 1);
    }

    pub fn asked(&self) -> usize {
        self.money.reads.asked_for_entries() + self.money.reads.asked_by_id()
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

    pub async fn posts(&self, key: &str, lines: &[((&str, &str), i64)]) {
        let mut entry = self.money.pool.begin().await.unwrap();
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(key)
            .execute(&mut *entry)
            .await
            .unwrap();
        for ((account, owner), amount) in lines {
            sqlx::query(
                "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
            )
            .bind(key)
            .bind(account)
            .bind(owner)
            .bind(amount)
            .execute(&mut *entry)
            .await
            .unwrap();
        }
        entry.commit().await.unwrap();
    }

    pub async fn fills_the_journal(&self, named: &str, many: i32) {
        sqlx::query(
            "INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT $1 || lpad(place::text, 6, '0'), now() FROM generate_series(1, $2) AS place",
        )
        .bind(named)
        .bind(many)
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    pub async fn journal(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT entry_key::text FROM ledger_entry ORDER BY entry_key")
            .fetch_all(&self.money.pool)
            .await
            .unwrap()
    }

    pub async fn erased(&self, key: &str) {
        sqlx::query(
            "WITH facts AS (DELETE FROM ledger_fact WHERE entry_key = $1), \
                 lines AS (DELETE FROM ledger_line WHERE entry_key = $1) \
             DELETE FROM ledger_entry WHERE entry_key = $1",
        )
        .bind(key)
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    pub async fn acted(&self, id: Uuid, action: &str, outcome: Option<&str>) {
        sqlx::query(
            "INSERT INTO review_action (remittance_id, action, outcome, status_before, reason_code, reason, staff) \
             VALUES ($1, $2, $3, 'TRANSFERRING', 'OTHER', 'a reason', 'staff')",
        )
        .bind(id)
        .bind(action)
        .bind(outcome)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    pub async fn lines_of(&self, key: &str) -> Vec<Line> {
        sqlx::query_as(
            "SELECT line_id, account_type::text, account_owner::text, amount FROM ledger_line \
             WHERE entry_key = $1 ORDER BY line_id",
        )
        .bind(key)
        .fetch_all(&self.money.pool)
        .await
        .unwrap()
    }

    pub async fn journal_of_the_remittances(&self) -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'remittance-%' OR entry_key LIKE 'confirmed:%'), \
             (SELECT coalesce(sum(amount) FILTER (WHERE amount > 0), 0)::bigint FROM ledger_line \
                 WHERE entry_key LIKE 'remittance-%' OR entry_key LIKE 'confirmed:%')",
        )
        .fetch_one(&self.money.pool)
        .await
        .unwrap()
    }

    pub async fn swaps(&self, one: &str, other: &str, swapped: Swapped) {
        let (mine, theirs) = (self.lines_of(one).await, self.lines_of(other).await);
        assert_eq!((mine.len(), theirs.len()), (2, 2), "{one} {other}");
        let mut changed = 0;
        for (here, there) in mine.iter().zip(&theirs).chain(theirs.iter().zip(&mine)) {
            assert_eq!(here.account_type, there.account_type);
            let (owner, amount) = match swapped {
                Swapped::Lines => (&there.account_owner, there.amount),
                Swapped::Amounts => (&here.account_owner, there.amount),
                Swapped::OwnersOf(account) if here.account_type == account => {
                    (&there.account_owner, here.amount)
                }
                Swapped::OwnersOf(_) => continue,
            };
            sqlx::query(
                "UPDATE ledger_line SET account_owner = $2, amount = $3 WHERE line_id = $1",
            )
            .bind(here.line_id)
            .bind(owner)
            .bind(amount)
            .execute(&self.money.pool)
            .await
            .unwrap();
            changed += 1;
        }
        assert!(changed >= 2, "{one} {other}");
    }

    pub async fn kept_by_both(&self) -> (Value, Value) {
        let own = sqlx::query_scalar(
            "SELECT jsonb_build_array( \
                 (SELECT coalesce(jsonb_agg(to_jsonb(remittance) ORDER BY remittance_id), '[]') FROM remittance), \
                 (SELECT coalesce(jsonb_agg(to_jsonb(review_action) ORDER BY action_id), '[]') FROM review_action))",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let ledger = sqlx::query_scalar(
            "SELECT jsonb_build_array( \
                 (SELECT coalesce(jsonb_agg(to_jsonb(ledger_entry) ORDER BY entry_key), '[]') FROM ledger_entry), \
                 (SELECT coalesce(jsonb_agg(to_jsonb(ledger_line) ORDER BY line_id), '[]') FROM ledger_line), \
                 (SELECT coalesce(jsonb_agg(to_jsonb(account_balance) ORDER BY account_type, account_owner), '[]') \
                     FROM account_balance))",
        )
        .fetch_one(&self.money.pool)
        .await
        .unwrap();
        (own, ledger)
    }
}
