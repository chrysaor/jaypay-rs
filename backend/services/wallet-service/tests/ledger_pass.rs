mod support;

use std::time::Duration;

use jaypay_common::metrics::Metrics;
use outlast::saga::Saga;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use support::{Postgres, ledger::MoneyLedger};
use tokio::time::sleep;
use uuid::Uuid;
use wallet_service::{
    adapter::{
        history::OPEN,
        ledger::{Held, LedgerAnswer, LedgerStep, TOP_UPS_ASKED_AT_ONCE},
        ledger_pass::{
            CHECKED, FINDINGS, LedgerPass, Pass, PassGauges, PassTiming, Phase, RUNNING_TOO_LONG,
            Stepped,
        },
        top_up::{Failure, Review, Stage, TopUp, TopUpOrder, TopUpTiming},
    },
    domain::top_up_check::Finding,
};

const AMOUNT: i64 = 7_000;
const MEMBER: &str = "7";
const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    walk_waits_at_most: Duration::from_secs(1800),
};

struct Stack {
    _postgres: Postgres,
    pool: PgPool,
    money: MoneyLedger,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct Kept {
    request_id: String,
    kind: String,
    passes_seen: i64,
    first_pass_id: i64,
    last_pass_id: i64,
    cleared_pass_id: Option<i64>,
}

fn ordered(batch: u32, place: usize) -> String {
    format!("{batch:08x}-0000-4000-8000-{place:012x}")
}

fn count(pass: &Value, column: &str) -> i64 {
    pass[column]
        .as_i64()
        .unwrap_or_else(|| panic!("{column} of {pass}"))
}

fn counts(pass: &Value) -> [i64; 6] {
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

fn moved(stepped: Stepped) -> Pass {
    match stepped {
        Stepped::Moved(pass) => pass,
        other => panic!("{other:?}"),
    }
}

impl Stack {
    async fn start() -> Self {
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

    fn timed(&self, instance: &str, timing: PassTiming) -> LedgerPass {
        LedgerPass::new(
            self.pool.clone(),
            self.money.ledger.clone(),
            instance.to_owned(),
            timing,
        )
    }

    fn worker(&self, instance: &str) -> LedgerPass {
        self.timed(instance, AT_ONCE)
    }

    async fn history(&self, id: &str, copied: Option<&str>) {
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

    async fn lists(&self, ids: &[String]) {
        sqlx::query("INSERT INTO top_up_ledger_to_compare (request_id) SELECT unnest($1::text[])")
            .bind(ids)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn listed(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT request_id FROM top_up_ledger_to_compare ORDER BY request_id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn place(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(place) - 'moved_at' FROM top_up_ledger_place place")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn these(&self, ids: &[String], stage: &Stage) {
        self.begun_by_0_22_0(ids, stage).await;
        self.lists(ids).await;
    }

    async fn begun_by_0_22_0(&self, ids: &[String], stage: &Stage) {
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

    async fn at(&self, stage: &Stage) -> String {
        let id = Uuid::new_v4().to_string();
        self.these(std::slice::from_ref(&id), stage).await;
        id
    }

    async fn carried(&self, id: &str, step: LedgerStep, amount: i64) {
        let answer = self
            .money
            .ledger
            .carry(step, id, MEMBER, amount)
            .await
            .unwrap();
        assert_eq!(answer, LedgerAnswer::Carried, "{step:?}");
    }

    async fn credited(&self) -> String {
        let id = self.at(&Stage::Recharged).await;
        self.carried(&id, LedgerStep::Credit, AMOUNT).await;
        id
    }

    async fn moves(&self, ids: &[String]) {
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

    async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM top_up_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn passes(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_pass")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn kept(&self) -> Vec<Kept> {
        sqlx::query_as(
            "SELECT request_id, kind, passes_seen, first_pass_id, last_pass_id, cleared_pass_id \
             FROM top_up_ledger_finding ORDER BY finding_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn open(&self) -> Vec<(String, String)> {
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

    async fn open_of(&self, kind: Finding) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM top_up_ledger_finding WHERE kind = $1 AND cleared_at IS NULL",
        )
        .bind(kind.name())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn ended(&self, worker: &LedgerPass) -> Value {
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

    async fn walked(&self, worker: &LedgerPass) -> Pass {
        let mut pass = worker.leased().await.unwrap().unwrap();
        while pass.phase == Phase::Walking {
            pass = moved(worker.step(&pass).await.unwrap());
        }
        pass
    }

    async fn step_while_they_move(&self, worker: &LedgerPass, pass: &Pass, ids: &[String]) -> Pass {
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

    async fn ended_while_they_move_at_both_looks(
        &self,
        worker: &LedgerPass,
        ids: &[String],
    ) -> Value {
        let pass = self.walked(worker).await;
        let pass = self.step_while_they_move(worker, &pass, ids).await;
        let pass = moved(worker.step(&pass).await.unwrap());
        assert_eq!(pass.phase, Phase::LookingAgain);
        let pass = self.step_while_they_move(worker, &pass, ids).await;
        self.finished(worker, pass).await
    }

    async fn finished(&self, worker: &LedgerPass, mut pass: Pass) -> Value {
        loop {
            match worker.step(&pass).await.unwrap() {
                Stepped::Moved(next) => pass = next,
                Stepped::Ended(_) => return self.pass().await,
                other => panic!("{other:?}"),
            }
        }
    }

    async fn lease_runs_out(&self) {
        let expired = sqlx::query(
            "UPDATE top_up_ledger_pass SET leased_until = now() - interval '1 second' WHERE lease_id IS NOT NULL",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(expired.rows_affected(), 1);
    }

    async fn asked(&self) -> usize {
        let reads = &self.money.faults.reads;
        reads.asked_for_records() + reads.asked_for_entries() + reads.asked_for_named()
    }

    async fn posts(&self, key: &str, owner: &str) {
        self.posts_within(&self.money.pool, key, owner).await;
    }

    async fn posts_within<'c>(&self, ledger: impl sqlx::PgExecutor<'c>, key: &str, owner: &str) {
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

    async fn stands_at(&self, id: &str, stage: &Stage) {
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

    async fn the_ledger_is_restored(&self) {
        sqlx::raw_sql(
            "TRUNCATE ledger_entry, ledger_line, ledger_top_up_opened, wallet_change, ledger_command CASCADE; \
             UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()",
        )
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    async fn ended_before(&self, result: &str) -> i64 {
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

    async fn found_before(&self, pass_id: i64, kind: Finding, many: i32) {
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

    async fn journals(&self, keys: &str, many: i32) {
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

    async fn orphan(&self) -> String {
        let id = Uuid::new_v4().to_string();
        self.carried(&id, LedgerStep::Credit, AMOUNT).await;
        id
    }

    async fn of_another_flow(&self, id: &str) {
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

fn gauge(metrics: &Metrics, name: &str) -> i64 {
    let text = metrics.encode();
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} in {text}"));
    line.rsplit(' ').next().unwrap().parse().unwrap()
}

fn refused_by_the_ledger() -> Stage {
    Stage::LedgerRefused {
        step: LedgerStep::Credit,
        error: "TOP_UP_STEP_REFUSED".to_owned(),
    }
}

fn alone(id: &str) -> (String, String) {
    (id.to_owned(), "ENTRY_WITHOUT_A_TOP_UP".to_owned())
}

#[tokio::test]
async fn top_ups_that_agree_end_a_pass_as_pass_and_each_is_counted_once() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");

    let empty = stack.ended(&worker).await;
    assert_eq!(empty["result"], "PASS");
    assert_eq!(empty["walked"], true);
    assert_ne!(empty["entries_until"], empty["entries_from"]);
    assert_eq!(counts(&empty), [0; 6]);
    assert_eq!(count(&empty, "entries_walked"), 0);
    assert_eq!(stack.place().await["walk_from"], empty["entries_until"]);

    stack
        .history(&Uuid::new_v4().to_string(), Some("SUCCEEDED"))
        .await;
    let only_copies = stack.ended(&worker).await;
    assert_eq!(only_copies["result"], "PASS");
    assert_eq!(only_copies["entries_from"], empty["entries_until"]);
    assert_eq!(counts(&only_copies), [0; 6]);

    for _ in 0..3 {
        stack.credited().await;
    }
    let mut running = vec![
        stack.at(&Stage::Charging).await,
        stack.at(&Stage::Charging).await,
    ];
    running.sort();
    stack.at(&refused_by_the_ledger()).await;
    let voided = stack.at(&Stage::Failed(Failure::ChargeRefused)).await;
    stack.carried(&voided, LedgerStep::Void, AMOUNT).await;

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(count(&pass, "findings"), 0);
    assert_eq!(counts(&pass), [7, 4, 2, 1, 0, 0]);
    assert_eq!(count(&pass, "entries_walked"), 3);
    assert_eq!(count(&pass, "entries_of_top_ups"), 3);
    assert_eq!(pass["walk_verified"], true);
    assert_eq!(pass["ledger_went_back"], false);
    assert_eq!(count(&pass, "entries_not_asked"), 0);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.passes().await, 3);
    assert_eq!(stack.listed().await, running);

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(counts(&next), [2, 0, 2, 0, 0, 0]);
    assert_eq!(count(&next, "entries_walked"), 0);
}

#[tokio::test]
async fn a_pass_asks_the_ledger_as_often_beside_two_thousand_old_top_ups_as_beside_fifty() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.journals("g", 1_500).await;
    let first = stack.ended(&worker).await;
    assert_eq!(first["result"], "PASS");
    assert_eq!(count(&first, "entries_walked"), 0);
    let orphan = stack.orphan().await;

    let mut asked_in = Vec::new();
    for (round, old) in [(1, 50), (2, 1_950)] {
        let agreed_long_ago: Vec<String> = (0..old).map(|place| ordered(round, place)).collect();
        stack
            .begun_by_0_22_0(&agreed_long_ago, &Stage::Recharged)
            .await;
        for _ in 0..3 {
            stack.credited().await;
        }
        let before = stack.asked().await;
        let pass = stack.ended(&worker).await;
        asked_in.push(stack.asked().await - before);
        assert_eq!(pass["result"], "MISMATCH", "{round}");
        assert_eq!(counts(&pass), [3, 3, 0, 0, 0, 0], "{round}");
        assert_eq!(count(&pass, "findings"), 1, "{round}");
        assert_eq!(stack.open().await, [alone(&orphan)], "{round}");
        assert_eq!(stack.listed().await, Vec::<String>::new(), "{round}");
    }
    let (pages_of_new_entries, open_entries_asked_again, listed_compared) = (1, 1, 1);
    assert_eq!(
        asked_in,
        [pages_of_new_entries + open_entries_asked_again + listed_compared; 2]
    );
}

#[tokio::test]
async fn a_pass_does_not_start_before_the_time_between_two_passes_is_over() {
    let stack = Stack::start().await;
    let hourly = stack.timed("a", PassTiming::default());

    assert!(matches!(
        hourly.turn().await.unwrap(),
        Some(Stepped::Ended(_))
    ));
    assert_eq!(hourly.turn().await.unwrap(), None);
    assert_eq!(stack.passes().await, 1);

    sqlx::query(
        "UPDATE top_up_ledger_pass SET started_at = now() - interval '61 minutes', \
         moved_at = now() - interval '61 minutes', own_moved_at = now() - interval '61 minutes'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
    assert!(matches!(
        hourly.turn().await.unwrap(),
        Some(Stepped::Ended(_))
    ));
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test]
async fn each_kind_of_difference_is_found_and_what_another_flow_keeps_is_not() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");

    let missing = stack.at(&Stage::Recharged).await;
    let unexpected = stack.at(&Stage::Charging).await;
    stack.carried(&unexpected, LedgerStep::Credit, AMOUNT).await;
    let mismatch = stack.at(&Stage::Recharged).await;
    stack
        .carried(&mismatch, LedgerStep::Credit, AMOUNT + 1)
        .await;
    let ledger_disagrees = stack.credited().await;
    sqlx::query("DELETE FROM ledger_top_up_opened WHERE request_id = $1")
        .bind(&ledger_disagrees)
        .execute(&stack.money.pool)
        .await
        .unwrap();
    let wallet_disagrees = Uuid::new_v4().to_string();
    stack.history(&wallet_disagrees, None).await;
    let entry_alone = stack.orphan().await;
    let only_copied = stack.orphan().await;
    stack.history(&only_copied, Some("SUCCEEDED")).await;

    let of_another = stack.orphan().await;
    stack.of_another_flow(&of_another).await;
    stack
        .history(&Uuid::new_v4().to_string(), Some("PENDING"))
        .await;
    let agreeing = stack.credited().await;

    let pass = stack.ended(&worker).await;
    let mut expected = vec![
        (missing, "MISSING"),
        (unexpected, "UNEXPECTED"),
        (mismatch, "MISMATCH"),
        (ledger_disagrees, "LEDGER_RECORDS_DISAGREE"),
        (wallet_disagrees, "WALLET_RECORDS_DISAGREE"),
        (entry_alone, "ENTRY_WITHOUT_A_TOP_UP"),
        (only_copied, "ENTRY_WITHOUT_A_TOP_UP"),
    ]
    .into_iter()
    .map(|(id, kind)| (id, kind.to_owned()))
    .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(stack.open().await, expected);
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "findings"), 7);
    assert_eq!(counts(&pass), [6, 1, 0, 0, 5, 0]);
    assert!(!expected.iter().any(|(id, _)| *id == agreeing));
    let listed = stack.listed().await;
    assert_eq!(listed.len(), 5);
    assert!(!listed.contains(&agreeing));

    let evidence: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT kind, wallet_service, ledger FROM top_up_ledger_finding ORDER BY finding_id",
    )
    .fetch_all(&stack.pool)
    .await
    .unwrap();
    for (kind, wallet_service, ledger) in evidence {
        assert!(ledger.is_some_and(|ledger| !ledger.is_empty()), "{kind}");
        assert!(wallet_service.is_some(), "{kind}");
    }
}

#[tokio::test]
async fn an_entry_alone_is_cleared_only_by_a_step_that_asked_the_ledger_about_it() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let reads = &stack.money.faults.reads;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let id = stack.orphan().await;
    let open = [alone(&id)];

    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, open);

    let still_there = stack.ended(&worker).await;
    assert_eq!(still_there["result"], "MISMATCH");
    assert_eq!(count(&still_there, "entries_walked"), 0);
    assert_eq!(stack.open().await, open);
    assert_eq!(stack.kept().await[0].passes_seen, 2);

    reads.fail_for(std::slice::from_ref(&id));
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    assert_eq!(stack.pass().await["phase"], "WALKING");
    assert_eq!(stack.pass().await["lease_id"], Value::Null);
    let impatient = stack.timed(
        "b",
        PassTiming {
            walk_waits_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let not_answered = stack.ended(&impatient).await;
    assert_eq!(not_answered["result"], "INCOMPLETE");
    assert_eq!(not_answered["walked"], true);
    assert_eq!(not_answered["walk_verified"], false);
    assert_eq!(count(&not_answered, "entries_not_asked"), 1);
    assert_eq!(count(&not_answered, "findings"), 0);
    assert_eq!(stack.open().await, open);
    assert_eq!(stack.kept().await[0].passes_seen, 2);
    reads.fail_for(&[]);

    stack.of_another_flow(&id).await;
    let gone = stack.ended(&worker).await;
    assert_eq!(gone["result"], "PASS");
    assert_eq!(count(&gone, "entries_walked"), 0);
    assert_eq!(stack.open().await, []);
    assert_eq!(
        stack.kept().await[0].cleared_pass_id,
        Some(count(&gone, "pass_id"))
    );
}

#[tokio::test]
async fn an_entry_alone_whose_top_up_is_there_when_asked_again_is_cleared_and_compared_by_that_pass()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let id = stack.orphan().await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, [alone(&id)]);

    stack
        .begun_by_0_22_0(std::slice::from_ref(&id), &Stage::Recharged)
        .await;
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
}

#[tokio::test]
async fn an_entry_posted_after_a_top_up_agreed_brings_it_back_and_is_found() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.credited().await;
    let agreed = stack.ended(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    assert_eq!(counts(&agreed), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.listed().await, Vec::<String>::new());

    let nothing_new = stack.ended(&worker).await;
    assert_eq!(counts(&nothing_new), [0; 6]);

    stack.posts(&format!("late:{id}"), &id).await;
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "entries_of_top_ups"), 1);
    assert_eq!(counts(&pass), [1, 0, 0, 0, 1, 0]);
    assert_eq!(
        stack.open().await,
        [(id.clone(), "LEDGER_RECORDS_DISAGREE".to_owned())]
    );
    assert_eq!(stack.listed().await, [id]);
}

#[tokio::test]
async fn an_entry_of_a_transaction_that_is_still_open_holds_the_walk_back_and_is_read_once_it_is_there()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");

    let (early, late) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let mut posting = stack.money.pool.begin().await.unwrap();
    stack.posts_within(&mut *posting, &early, &early).await;
    stack.posts(&late, &late).await;

    let reached_the_open_one = stack.ended(&worker).await;
    assert_eq!(reached_the_open_one["result"], "PASS");
    assert_eq!(count(&reached_the_open_one, "entries_walked"), 0);
    let held_back = stack.ended(&worker).await;
    assert_eq!(
        held_back["entries_until"],
        reached_the_open_one["entries_until"]
    );
    assert_eq!(held_back["entries_from"], held_back["entries_until"]);
    assert_eq!(held_back["walked"], true);
    assert_eq!(held_back["result"], "INCOMPLETE");
    assert_eq!(stack.open().await, []);

    posting.commit().await.unwrap();
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["entries_from"], held_back["entries_until"]);
    assert_eq!(count(&pass, "entries_walked"), 2);
    assert_eq!(pass["result"], "MISMATCH");
    let mut both = [alone(&early), alone(&late)];
    both.sort();
    assert_eq!(stack.open().await, both);
}

#[tokio::test]
async fn a_top_up_in_review_stays_listed_and_a_release_the_ledger_lost_after_a_person_settled_it_is_missing()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack
        .at(&Stage::ReviewNeeded {
            attempts: 1,
            reason: Review::ChargeRefusedButMoved,
        })
        .await;
    stack
        .carried(&id, LedgerStep::Hold(Held::RefusedCharge), AMOUNT)
        .await;

    for _ in 0..2 {
        let in_review = stack.ended(&worker).await;
        assert_eq!(in_review["result"], "PASS");
        assert_eq!(counts(&in_review), [1, 1, 0, 0, 0, 0]);
        assert_eq!(stack.listed().await, std::slice::from_ref(&id));
    }

    stack.stands_at(&id, &Stage::RolledBack).await;
    sqlx::query(
        "INSERT INTO top_up_review_action (request_id, action, outcome, staff, reason_code, reason) \
         VALUES ($1, 'RESOLVE', 'REFUNDED', 'kim', 'OTHER', 'seen at the bank')",
    )
    .bind(&id)
    .execute(&stack.pool)
    .await
    .unwrap();
    let settled = stack.ended(&worker).await;
    assert_eq!(settled["result"], "MISMATCH");
    assert_eq!(count(&settled, "entries_walked"), 0);
    assert_eq!(stack.open().await, [(id.clone(), "MISSING".to_owned())]);
    assert_eq!(stack.listed().await, [id]);
}

#[tokio::test]
async fn a_top_up_that_moves_while_the_ledger_answers_is_left_for_the_second_look_of_the_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.at(&Stage::Charging).await;
    let ids = std::slice::from_ref(&id);

    let pass = stack.walked(&worker).await;
    let pass = stack.step_while_they_move(&worker, &pass, ids).await;
    assert_eq!(counts(&stack.pass().await), [1, 0, 0, 0, 0, 1]);
    assert_eq!(
        stack.open().await,
        [(id.clone(), "NOT_COMPARED".to_owned())]
    );
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [1, 0, 1, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.kept().await[0].cleared_pass_id, Some(1));

    let ended = stack
        .ended_while_they_move_at_both_looks(&worker, ids)
        .await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [1, 0, 0, 0, 0, 1]);
    assert_eq!(count(&ended, "findings"), 0);
    assert_eq!(
        stack.open().await,
        [(id.clone(), "NOT_COMPARED".to_owned())]
    );
    assert_eq!(stack.listed().await, std::slice::from_ref(&id));

    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.kept().await[1].cleared_pass_id, Some(3));
}

#[tokio::test]
async fn a_top_up_left_for_the_second_look_stays_listed_though_it_was_begun_by_0_22_0() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.orphan().await;
    stack
        .begun_by_0_22_0(std::slice::from_ref(&id), &Stage::Recharged)
        .await;
    let before = stack.ended_before("INCOMPLETE").await;
    sqlx::query(
        "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id) VALUES ($1, 'MISSING', $2, $2)",
    )
    .bind(&id)
    .bind(before)
    .execute(&stack.pool)
    .await
    .unwrap();
    assert_eq!(stack.listed().await, Vec::<String>::new());

    let ended = stack
        .ended_while_they_move_at_both_looks(&worker, std::slice::from_ref(&id))
        .await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [1, 0, 0, 0, 0, 1]);
    assert_eq!(stack.listed().await, std::slice::from_ref(&id));

    let agreed = stack.ended(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    assert_eq!(counts(&agreed), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
}

#[tokio::test]
async fn top_ups_left_for_the_second_look_are_read_a_batch_at_a_step_by_whoever_holds_the_pass() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let ids: Vec<String> = (0..=TOP_UPS_ASKED_AT_ONCE)
        .map(|place| ordered(1, place))
        .collect();
    stack.these(&ids, &Stage::Charging).await;

    let mut pass = stack.walked(&first).await;
    pass = stack
        .step_while_they_move(&first, &pass, &ids[..TOP_UPS_ASKED_AT_ONCE])
        .await;
    pass = stack
        .step_while_they_move(&first, &pass, &ids[TOP_UPS_ASKED_AT_ONCE..])
        .await;
    assert_eq!(counts(&stack.pass().await), [201, 0, 0, 0, 0, 201]);
    pass = moved(first.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAgain);

    let asked = stack.money.faults.reads.asked_for_records();
    let looked = moved(first.step(&pass).await.unwrap());
    assert_eq!(counts(&stack.pass().await), [201, 0, 200, 0, 0, 1]);
    assert_eq!(stack.money.faults.reads.asked_for_records(), asked + 1);

    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    assert_eq!(first.step(&looked).await.unwrap(), Stepped::Lost);
    assert_eq!(counts(&stack.pass().await), [201, 0, 200, 0, 0, 1]);
    assert_eq!(
        stack.open().await,
        [(
            ids[TOP_UPS_ASKED_AT_ONCE].clone(),
            "NOT_COMPARED".to_owned()
        )]
    );

    let last = moved(second.step(&taken).await.unwrap());
    assert_eq!(counts(&stack.pass().await), [201, 0, 201, 0, 0, 0]);
    assert_eq!(stack.money.faults.reads.asked_for_records(), asked + 3);

    let asked = stack.asked().await;
    let ended = second.step(&last).await.unwrap();
    assert!(matches!(ended, Stepped::Ended(_)), "{ended:?}");
    assert_eq!(stack.asked().await, asked);
    assert_eq!(stack.pass().await["result"], "PASS");
    assert_eq!(stack.pass().await["leased_by"], Value::Null);
    assert_eq!(stack.listed().await, ids);
}

#[tokio::test]
async fn a_top_up_credited_behind_the_bound_of_a_walk_is_compared_by_that_pass_and_again_by_the_next()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let id = Uuid::new_v4().to_string();

    let answered = &stack.money.faults.reads.answered;
    answered.hold_the_next();
    let turning = tokio::spawn({
        let worker = worker.clone();
        async move { worker.turn().await }
    });
    answered.reached().await;
    stack
        .these(std::slice::from_ref(&id), &Stage::Recharged)
        .await;
    stack.carried(&id, LedgerStep::Credit, AMOUNT).await;
    answered.let_through();
    assert!(matches!(
        turning.await.unwrap().unwrap(),
        Some(Stepped::Ended(_))
    ));

    let pass = stack.pass().await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0, 0]);
    assert_eq!(count(&pass, "entries_of_top_ups"), 0);
    assert_eq!(stack.listed().await, Vec::<String>::new());

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(count(&next, "entries_of_top_ups"), 1);
    assert_eq!(counts(&next), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_finding_is_seen_again_cleared_once_mended_and_kept_anew_when_it_comes_back() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = Uuid::new_v4().to_string();
    stack.history(&id, None).await;
    let state = json!({"order": TopUpOrder::new(&id, MEMBER, AMOUNT, "bank", "110"), "stage": Stage::Recharged});
    let kept = |passes_seen, first_pass_id, last_pass_id, cleared_pass_id| Kept {
        request_id: id.clone(),
        kind: "WALLET_RECORDS_DISAGREE".to_owned(),
        passes_seen,
        first_pass_id,
        last_pass_id,
        cleared_pass_id,
    };

    stack.ended(&worker).await;
    assert_eq!(stack.kept().await, [kept(1, 1, 1, None)]);
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.kept().await, [kept(2, 1, 2, None)]);

    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version) VALUES ($1, $2, $3, 4)")
        .bind(TopUp::KIND)
        .bind(&id)
        .bind(&state)
        .execute(&stack.pool)
        .await
        .unwrap();
    stack.carried(&id, LedgerStep::Credit, AMOUNT).await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.kept().await, [kept(2, 1, 2, Some(3))]);
    assert_eq!(stack.listed().await, Vec::<String>::new());

    sqlx::query("DELETE FROM outlast_saga WHERE id = $1")
        .bind(&id)
        .execute(&stack.pool)
        .await
        .unwrap();
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    stack.lists(std::slice::from_ref(&id)).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(
        stack.kept().await,
        [kept(2, 1, 2, Some(3)), kept(1, 5, 5, None)]
    );
}

#[tokio::test]
async fn a_finding_stays_open_while_its_top_up_is_not_compared_and_gives_way_to_another_kind() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.at(&Stage::Recharged).await;
    let ids = std::slice::from_ref(&id);
    let open = |kinds: &[&str]| -> Vec<(String, String)> {
        kinds
            .iter()
            .map(|kind| (id.clone(), (*kind).to_owned()))
            .collect()
    };

    stack.ended(&worker).await;
    assert_eq!(stack.open().await, open(&["MISSING"]));

    let ended = stack
        .ended_while_they_move_at_both_looks(&worker, ids)
        .await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(count(&ended, "findings"), 0);
    assert_eq!(stack.open().await, open(&["MISSING", "NOT_COMPARED"]));
    assert_eq!(stack.kept().await[0].passes_seen, 1);

    stack.carried(&id, LedgerStep::Credit, AMOUNT + 1).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, open(&["MISMATCH"]));
    let kept = stack.kept().await;
    assert_eq!(
        kept.iter()
            .map(|kept| (kept.kind.as_str(), kept.cleared_pass_id))
            .collect::<Vec<_>>(),
        [
            ("MISSING", Some(3)),
            ("NOT_COMPARED", Some(3)),
            ("MISMATCH", None)
        ]
    );
}

#[tokio::test]
async fn a_walk_the_ledger_does_not_answer_ends_the_pass_incomplete_and_asks_about_no_entry_alone()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let reads = &stack.money.faults.reads;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let id = stack.orphan().await;
    let running = stack.at(&Stage::Charging).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let place = stack.place().await;

    reads.entries_fail(true);
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    assert_eq!(stack.pass().await["phase"], "WALKING");
    assert_eq!(stack.pass().await["lease_id"], Value::Null);
    let impatient = stack.timed(
        "b",
        PassTiming {
            walk_waits_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let named = reads.asked_for_named();
    let gave_up = stack.ended(&impatient).await;
    assert_eq!(gave_up["result"], "INCOMPLETE");
    assert_eq!(gave_up["walked"], false);
    assert_eq!(gave_up["walk_verified"], false);
    assert_eq!(gave_up["ledger_went_back"], false);
    assert_eq!(count(&gave_up, "entries_not_asked"), 1);
    assert_eq!(counts(&gave_up), [1, 0, 1, 0, 0, 0]);
    assert_eq!(reads.asked_for_named(), named);
    assert_eq!(stack.open().await, [alone(&id)]);
    assert_eq!(stack.place().await, place);
    assert_eq!(stack.listed().await, [running]);
    reads.entries_fail(false);

    let whole = stack.ended(&worker).await;
    assert_eq!(whole["result"], "MISMATCH");
    assert_eq!(whole["entries_from"], place["walk_from"]);
}

#[tokio::test]
async fn a_difference_is_kept_and_counted_beside_a_thousand_top_ups_that_were_not_compared() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let before = stack.ended_before("INCOMPLETE").await;
    stack
        .found_before(before, Finding::NotCompared, 1_000)
        .await;
    let missing = stack.at(&Stage::Recharged).await;
    let moving = stack.credited().await;
    let metrics = Metrics::default();
    let gauges = PassGauges::new(&metrics, TopUpTiming::default(), PassTiming::default());

    let mut pass = stack.walked(&worker).await;
    pass = stack
        .step_while_they_move(&worker, &pass, std::slice::from_ref(&moving))
        .await;
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, FINDINGS), 1);
    assert_eq!(stack.open_of(Finding::NotCompared).await, 1_001);
    assert_eq!(counts(&stack.pass().await), [2, 0, 0, 0, 1, 1]);

    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "findings"), 1);
    assert_eq!(counts(&ended), [2, 1, 0, 0, 1, 0]);
    assert_eq!(stack.open_of(Finding::NotCompared).await, 1_000);
    assert_eq!(stack.open_of(Finding::Missing).await, 1);
    assert!(
        stack
            .open()
            .await
            .contains(&(missing, "MISSING".to_owned()))
    );
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, FINDINGS), 1);
}

#[tokio::test]
async fn the_entries_of_one_top_up_alone_on_three_pages_are_one_finding_seen_once() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let id = Uuid::new_v4().to_string();
    let review = Held::RefusedCharge;
    stack.carried(&id, LedgerStep::Hold(review), AMOUNT).await;
    stack.journals("g", 1_000).await;
    let credited = stack
        .money
        .ledger
        .credit_held(review, &id, MEMBER, AMOUNT)
        .await
        .unwrap();
    assert_eq!(credited, LedgerAnswer::Carried);
    stack.journals("k", 1_000).await;
    stack.posts(&format!("last:{id}"), &id).await;

    let reads = &stack.money.faults.reads;
    let (pages, named) = (reads.asked_for_entries(), reads.asked_for_named());
    let pass = stack.ended(&worker).await;
    assert_eq!(reads.asked_for_entries(), pages + 3);
    assert_eq!(reads.asked_for_named(), named + 1);
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "findings"), 1);
    assert_eq!(count(&pass, "entries_walked"), 2_004);
    assert_eq!(count(&pass, "entries_of_top_ups"), 4);
    let kept = stack.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (
            kept[0].request_id.as_str(),
            kept[0].kind.as_str(),
            kept[0].passes_seen
        ),
        (id.as_str(), "ENTRY_WITHOUT_A_TOP_UP", 1)
    );
    let evidence = async || -> (String, Option<String>) {
        sqlx::query_as("SELECT ledger, ledger_walked_whole FROM top_up_ledger_finding")
            .fetch_one(&stack.pool)
            .await
            .unwrap()
    };
    let (shown, whole) = evidence().await;
    assert_eq!(whole.as_ref(), Some(&shown));
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT entry_key FROM ledger_entry WHERE strpos(entry_key, $1) > 0 ORDER BY entry_key",
    )
    .bind(&id)
    .fetch_all(&stack.money.pool)
    .await
    .unwrap();
    assert_eq!(keys.len(), 4, "{keys:?}");
    let shown_keys: Vec<&str> = shown
        .split("; ")
        .filter_map(|entry| entry.split_once(" [").map(|(key, _)| key))
        .collect();
    assert_eq!(shown_keys, keys, "{shown}");

    stack.ended(&worker).await;
    assert_eq!(evidence().await, (shown.clone(), Some(shown)));
    assert_eq!(stack.kept().await[0].passes_seen, 2);
}

#[tokio::test]
async fn an_entry_that_joins_a_finding_later_changes_its_evidence() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = Uuid::new_v4().to_string();
    let held = LedgerStep::Hold(Held::RefusedCharge);
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    stack.carried(&id, held, AMOUNT).await;
    let evidence = async || -> String {
        sqlx::query_scalar("SELECT ledger FROM top_up_ledger_finding")
            .fetch_one(&stack.pool)
            .await
            .unwrap()
    };

    stack.ended(&worker).await;
    let before = evidence().await;
    stack.posts(&id, &id).await;
    stack.ended(&worker).await;
    let after = evidence().await;
    assert!(after.starts_with(&format!("{id} [")), "{after}");
    assert!(after.ends_with(&format!("; {before}")), "{after}");
    assert_eq!(stack.kept().await.len(), 1);
}

#[tokio::test]
async fn an_entry_of_a_top_up_under_an_empty_id_is_a_finding_and_stops_no_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    stack.posts("held-for-nobody", "").await;
    let running = stack.at(&Stage::Charging).await;

    for seen in 1..=2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "MISMATCH", "{pass}");
        assert_eq!(count(&pass, "findings"), 1);
        assert_eq!(counts(&pass), [1, 0, 1, 0, 0, 0]);
        assert_eq!(stack.open().await, [alone("")]);
        assert_eq!(stack.kept().await[0].passes_seen, seen);
    }
    let shown: String = sqlx::query_scalar("SELECT ledger FROM top_up_ledger_finding")
        .fetch_one(&stack.pool)
        .await
        .unwrap();
    assert!(shown.starts_with("held-for-nobody ["), "{shown}");
    assert_eq!(stack.listed().await, [running]);

    sqlx::query("DELETE FROM ledger_line WHERE entry_key = 'held-for-nobody'")
        .execute(&stack.money.pool)
        .await
        .unwrap();
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open().await, []);
}

#[tokio::test]
async fn a_pass_handed_over_at_every_step_counts_and_finds_what_one_worker_does() {
    let stack = Stack::start().await;
    let workers = [stack.worker("a"), stack.worker("b")];
    for _ in 0..2 {
        stack.credited().await;
    }
    stack.at(&Stage::Charging).await;
    stack.at(&Stage::Recharged).await;
    assert_eq!(stack.ended(&workers[0]).await["result"], "MISMATCH");
    for _ in 0..2 {
        stack.credited().await;
    }
    stack.orphan().await;

    let mut steps = 0;
    loop {
        let worker = &workers[steps % 2];
        let pass = worker.leased().await.unwrap().unwrap();
        assert_eq!(stack.passes().await, 2);
        assert_eq!(stack.pass().await["leased_by"], ["a", "b"][steps % 2]);
        steps += 1;
        match worker.step(&pass).await.unwrap() {
            Stepped::Moved(pass) => worker.release(&pass).await.unwrap(),
            Stepped::Ended(_) => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(steps >= 6, "{steps}");
    let handed_over = stack.pass().await;
    assert_eq!(counts(&handed_over), [4, 2, 1, 0, 1, 0]);
    assert_eq!(handed_over["result"], "MISMATCH");
    assert_eq!(count(&handed_over, "findings"), 2);
    assert_eq!(count(&handed_over, "entries_walked"), 3);
    assert_eq!(count(&handed_over, "entries_of_top_ups"), 3);
    let found = stack.open().await;
    assert_eq!(found.len(), 2);
    assert_eq!(stack.listed().await.len(), 2);

    let by_one = stack.ended(&workers[0]).await;
    assert_eq!(counts(&by_one), [2, 0, 1, 0, 1, 0]);
    assert_eq!(by_one["result"], "MISMATCH");
    assert_eq!(count(&by_one, "findings"), 2);
    assert_eq!(stack.open().await, found);
    let seen: Vec<i64> = stack
        .kept()
        .await
        .iter()
        .map(|kept| kept.passes_seen)
        .collect();
    assert_eq!(seen, [3, 2]);
}

#[tokio::test]
async fn only_one_pass_is_open_and_only_the_holder_of_its_lease_writes() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    assert_eq!(stack.ended(&first).await["result"], "PASS");

    let mut starting = stack.pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO top_up_ledger_pass (lease_id, leased_by, leased_until) \
         VALUES (gen_random_uuid(), 'c', now() + interval '5 minutes')",
    )
    .execute(&mut *starting)
    .await
    .unwrap();
    let overlapping = tokio::spawn({
        let second = second.clone();
        async move { second.leased().await }
    });
    sleep(Duration::from_millis(500)).await;
    assert!(!overlapping.is_finished());
    starting.commit().await.unwrap();
    assert_eq!(overlapping.await.unwrap().unwrap(), None);
    assert_eq!(stack.passes().await, 2);
    assert_eq!(first.leased().await.unwrap(), None);

    stack.orphan().await;
    let begun_by_0_22_0 = stack.orphan().await;
    stack
        .begun_by_0_22_0(std::slice::from_ref(&begun_by_0_22_0), &Stage::Recharged)
        .await;
    stack.lease_runs_out().await;
    let held = first.leased().await.unwrap().unwrap();
    assert_eq!(second.leased().await.unwrap(), None);

    let answered = &stack.money.faults.reads.answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (first, held) = (first.clone(), held.clone());
        async move { first.step(&held).await }
    });
    answered.reached().await;
    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    let before = (stack.pass().await, stack.place().await);
    answered.let_through();
    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    assert_eq!((stack.pass().await, stack.place().await), before);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
    first.release(&held).await.unwrap();
    assert_eq!(stack.pass().await, before.0);

    stack.lease_runs_out().await;
    let late = moved(second.step(&taken).await.unwrap());
    assert_eq!(late.phase, Phase::Walking);
    assert_eq!(stack.kept().await.len(), 1);
    assert_eq!(stack.listed().await, [begun_by_0_22_0]);
    assert_ne!(stack.place().await, before.1);
    assert_eq!(stack.pass().await["leased_by"], "b");
    let ended = stack.finished(&second, late).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [1, 1, 0, 0, 0, 0]);
}

#[tokio::test]
async fn a_step_whose_answer_was_lost_after_it_was_kept_is_not_taken_again() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let ids: Vec<String> = (0..TOP_UPS_ASKED_AT_ONCE + 50)
        .map(|place| ordered(1, place))
        .collect();
    stack.these(&ids, &Stage::Charging).await;
    stack.orphan().await;

    let mut pass = worker.leased().await.unwrap().unwrap();
    let mut steps = 0;
    loop {
        let before_the_step = pass.clone();
        match worker.step(&pass).await.unwrap() {
            Stepped::Moved(_) => {}
            Stepped::Ended(_) => break,
            other => panic!("{other:?}"),
        }
        steps += 1;
        worker.release(&before_the_step).await.unwrap();
        assert_eq!(
            worker.step(&before_the_step).await.unwrap(),
            Stepped::Lost,
            "{steps}"
        );
        pass = worker.leased().await.unwrap().unwrap();
        assert_ne!(pass, before_the_step, "{steps}");
    }
    assert!(steps >= 5, "{steps}");
    let ended = stack.pass().await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [250, 0, 250, 0, 0, 0]);
    assert_eq!(count(&ended, "entries_walked"), 1);
    assert_eq!(count(&ended, "findings"), 1);
    assert_eq!(stack.kept().await[0].passes_seen, 1);
}

#[tokio::test]
async fn a_pass_waits_where_it_is_while_the_ledger_does_not_answer_and_goes_on_when_it_does() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<String> = (0..3).map(|place| ordered(1, place)).collect();
    stack.these(&ids, &Stage::Charging).await;
    let reads = &stack.money.faults.reads;

    reads.records_fail(true);
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    let stopped = stack.pass().await;
    assert_eq!(stopped["phase"], "COMPARING");
    assert_eq!(count(&stopped, "asks_failed"), 8);
    assert_eq!(stopped["looked_after"], Value::Null);
    assert_eq!(stopped["lease_id"], Value::Null);
    assert_eq!(counts(&stopped), [0; 6]);

    let again = worker.turn().await.unwrap();
    assert!(matches!(again, Some(Stepped::Waits(_))), "{again:?}");
    assert_eq!(stack.pass().await, stopped);
    assert_eq!(stack.passes().await, 1);

    reads.records_fail(false);
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [3, 0, 3, 0, 0, 0]);
    assert_eq!(count(&ended, "asks_failed"), 0);
    assert_eq!(stack.passes().await, 1);
}

#[tokio::test]
async fn top_ups_the_ledger_fails_for_are_not_compared_and_the_others_of_the_batch_are_judged() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<String> = (0..TOP_UPS_ASKED_AT_ONCE)
        .map(|place| ordered(1, place))
        .collect();
    stack.these(&ids, &Stage::Charging).await;
    let failing = &ids[..3];
    stack.money.faults.reads.fail_for(failing);

    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [200, 0, 197, 0, 0, 3]);
    let left: Vec<(String, String)> = failing
        .iter()
        .map(|id| (id.clone(), "NOT_COMPARED".to_owned()))
        .collect();
    assert_eq!(stack.open().await, left);
    let why: Vec<String> =
        sqlx::query_scalar("SELECT ledger FROM top_up_ledger_finding ORDER BY request_id")
            .fetch_all(&stack.pool)
            .await
            .unwrap();
    assert!(why.iter().all(|why| why.contains("503")), "{why:?}");

    stack.money.faults.reads.fail_for(&[]);
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [200, 0, 200, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
}

#[tokio::test]
async fn a_pass_ends_without_being_taken_over_while_the_ledger_takes_two_seconds_an_answer() {
    let stack = Stack::start().await;
    let brief = PassTiming {
        start_every: Duration::from_secs(3600),
        leased_for: Duration::from_secs(10),
        ..AT_ONCE
    };
    let (first, second) = (stack.timed("a", brief), stack.timed("b", brief));
    for _ in 0..3 {
        stack.credited().await;
    }
    stack.money.faults.reads.take(Duration::from_secs(2));

    let turning = tokio::spawn(async move { first.turn().await });
    while stack.passes().await == 0 {
        sleep(Duration::from_millis(20)).await;
    }
    while !turning.is_finished() {
        assert_eq!(second.leased().await.unwrap(), None);
        sleep(Duration::from_millis(200)).await;
    }
    assert!(matches!(
        turning.await.unwrap().unwrap(),
        Some(Stepped::Ended(_))
    ));
    let pass = stack.pass().await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(counts(&pass), [3, 3, 0, 0, 0, 0]);
    assert_eq!(stack.passes().await, 1);
}

#[tokio::test]
async fn a_ledger_whose_watermark_goes_back_within_a_pass_leaves_the_pass_incomplete() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.at(&Stage::Charging).await;
    let reads = &stack.money.faults.reads;
    const FAR: u64 = 1 << 40;

    let mut pass = stack.walked(&worker).await;
    reads.tell_the_watermark(Some(FAR + 150));
    pass = stack
        .step_while_they_move(&worker, &pass, std::slice::from_ref(&id))
        .await;
    assert_eq!(stack.pass().await["ledger_went_back"], false);
    assert_eq!(
        stack.pass().await["ledger_watermark"],
        (FAR + 150).to_string()
    );
    reads.tell_the_watermark(Some(FAR + 120));
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["ledger_went_back"], true);
    assert_eq!(ended["ledger_watermark"], (FAR + 120).to_string());
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [1, 0, 1, 0, 0, 0]);
    let place = stack.place().await;
    assert_eq!(place["walk_from"], ended["entries_until"]);

    reads.tell_the_watermark(None);
    let behind = stack.ended(&worker).await;
    assert_eq!(behind["ledger_went_back"], true);
    assert_eq!(behind["result"], "INCOMPLETE");
    assert_eq!(behind["entries_from"], place["walk_from"]);

    let next = stack.ended(&worker).await;
    assert_eq!(next["ledger_went_back"], false);
    assert_eq!(next["result"], "PASS");
}

#[tokio::test]
async fn a_ledger_of_another_incarnation_costs_the_walk_its_place_and_the_pass_still_compares() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let running = stack.at(&Stage::Charging).await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let gone = stack.orphan().await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let place = stack.place().await;
    assert!(place["walk_from"].is_string() && place["ledger_incarnation"].is_string());

    stack.the_ledger_is_restored().await;
    let mut pass = worker.leased().await.unwrap().unwrap();
    pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::Walking);
    let dropped = stack.pass().await;
    assert_eq!(dropped["ledger_went_back"], true);
    assert_eq!(dropped["entries_from"], Value::Null);
    assert_eq!(
        stack.place().await,
        json!({"only_row": true, "walk_from": null, "ledger_incarnation": null})
    );

    let before = stack.asked().await;
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(stack.asked().await, before + 4);
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["ledger_went_back"], true);
    assert_eq!(ended["walked"], true);
    assert_eq!(counts(&ended), [1, 0, 1, 0, 0, 0]);
    assert_eq!(count(&ended, "entries_not_asked"), 0);
    assert_eq!(stack.open().await, []);
    assert_eq!(
        stack.kept().await[0],
        Kept {
            request_id: gone,
            kind: "ENTRY_WITHOUT_A_TOP_UP".to_owned(),
            passes_seen: 1,
            first_pass_id: 2,
            last_pass_id: 2,
            cleared_pass_id: Some(3),
        }
    );
    let found = stack.place().await;
    assert_eq!(found["walk_from"], ended["entries_until"]);
    assert_ne!(found["ledger_incarnation"], place["ledger_incarnation"]);
    assert!(found["ledger_incarnation"].is_string());

    let before = stack.asked().await;
    let next = stack.ended(&worker).await;
    assert_eq!(stack.asked().await, before + 2);
    assert_eq!(next["result"], "PASS");
    assert_eq!(next["entries_from"], found["walk_from"]);
    assert_eq!(counts(&next), [1, 0, 1, 0, 0, 0]);
    assert_eq!(stack.listed().await, [running]);
}

#[tokio::test]
async fn a_ledger_that_refuses_every_walk_leaves_no_place_and_the_listed_top_ups_are_still_compared()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let reads = &stack.money.faults.reads;
    let missing = stack.at(&Stage::Recharged).await;
    let no_place = json!({"only_row": true, "walk_from": null, "ledger_incarnation": null});

    reads.walk_goes_back(true);
    for _ in 0..2 {
        let pages = reads.asked_for_entries();
        let pass = stack.ended(&worker).await;
        assert_eq!(reads.asked_for_entries(), pages + 2);
        assert_eq!(pass["result"], "INCOMPLETE");
        assert_eq!(pass["ledger_went_back"], true);
        assert_eq!(pass["walked"], false);
        assert_eq!(pass["entries_from"], Value::Null);
        assert_eq!(counts(&pass), [1, 0, 0, 0, 1, 0]);
        assert_eq!(count(&pass, "findings"), 1);
        assert_eq!(stack.place().await, no_place);
        assert_eq!(
            stack.open().await,
            [(missing.clone(), "MISSING".to_owned())]
        );
    }

    reads.walk_goes_back(false);
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(pass["ledger_went_back"], false);
    assert_eq!(stack.place().await["walk_from"], pass["entries_until"]);
}

#[tokio::test]
async fn a_wallet_database_that_went_back_walks_again_from_its_old_place_and_finds_the_entry_of_the_top_up_it_lost()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let old_place = stack.place().await;
    let id = stack.credited().await;
    let agreed = stack.ended(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    assert_eq!(counts(&agreed), [1, 1, 0, 0, 0, 0]);

    for lost in [
        "DELETE FROM top_up_ledger_to_compare",
        "DELETE FROM outlast_saga",
        "DELETE FROM top_up",
    ] {
        sqlx::query(lost).execute(&stack.pool).await.unwrap();
    }
    sqlx::query("UPDATE top_up_ledger_place SET walk_from = $1, ledger_incarnation = $2")
        .bind(old_place["walk_from"].as_str())
        .bind(old_place["ledger_incarnation"].as_str())
        .execute(&stack.pool)
        .await
        .unwrap();

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["entries_from"], old_place["walk_from"]);
    assert_eq!(count(&pass, "entries_walked"), 1);
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(stack.open().await, [alone(&id)]);
}

#[tokio::test]
async fn a_pass_ends_while_top_ups_keep_beginning_and_the_next_pass_reads_them() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let begun: Vec<String> = (0..450).map(|place| ordered(1, place)).collect();
    stack.these(&begun, &Stage::Charging).await;

    let mut pass = stack.walked(&worker).await;
    let mut batch = 1;
    let ended = loop {
        batch += 1;
        let later: Vec<String> = (0..300).map(|place| ordered(batch, place)).collect();
        stack.these(&later, &Stage::Charging).await;
        match worker.step(&pass).await.unwrap() {
            Stepped::Moved(next) => pass = next,
            Stepped::Ended(_) => break stack.pass().await,
            other => panic!("{other:?}"),
        }
        assert!(batch < 20);
    };
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [450, 0, 450, 0, 0, 0]);

    let all = 450 + 300 * i64::from(batch - 1);
    assert!(all >= 1_450, "{all}");
    let next = stack.ended(&worker).await;
    assert_eq!(counts(&next), [all, 0, all, 0, 0, 0]);
}

#[tokio::test]
async fn a_claim_that_was_voided_and_a_claim_that_was_refused_leave_the_list_once_the_ledger_agrees()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("claims");
    let id = stack.at(&Stage::CheckingAccount).await;
    assert_eq!(
        stack.money.ledger.claim(&id, MEMBER, AMOUNT).await.unwrap(),
        LedgerAnswer::Carried
    );
    let lost = stack.at(&Stage::Failed(Failure::RequestIdReused)).await;
    stack
        .money
        .service
        .increase(None, &lost, MEMBER, AMOUNT + 1)
        .await
        .unwrap();
    assert!(
        matches!(stack.money.ledger.claim(&lost,MEMBER,AMOUNT).await.unwrap(),LedgerAnswer::Refused(error) if error == "TOP_UP_OPENED_ELSEWHERE")
    );
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(counts(&pass), [2, 1, 1, 0, 0, 0]);
    assert_eq!(count(&pass, "entries_of_top_ups"), 0);
    assert_eq!(stack.listed().await, std::slice::from_ref(&id));

    stack
        .stands_at(&id, &Stage::Failed(Failure::DeadlinePassed))
        .await;
    let missing = stack.ended(&worker).await;
    assert_eq!(missing["result"], "MISMATCH", "{missing}");
    assert_eq!(stack.listed().await, std::slice::from_ref(&id));

    stack.carried(&id, LedgerStep::Void, AMOUNT).await;
    let voided = stack.ended(&worker).await;
    assert_eq!(voided["result"], "PASS", "{voided}");
    assert_eq!(counts(&voided), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.listed().await, Vec::<String>::new());
    assert_eq!(counts(&stack.ended(&worker).await), [0; 6]);
}

#[tokio::test]
async fn a_top_up_that_cannot_be_listed_is_not_begun() {
    let stack = Stack::start().await;
    let saga = TopUp::new(TopUpTiming::default());
    let order = |id: &str| TopUpOrder::new(id, MEMBER, AMOUNT, "bank", "110");
    let rows = async |id: &str| -> [i64; 3] {
        sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM top_up WHERE request_id = $1), \
             (SELECT count(*) FROM top_up_ledger_to_compare WHERE request_id = $1), \
             (SELECT count(*) FROM outlast_saga WHERE id = $1)",
        )
        .bind(id)
        .fetch_one(&stack.pool)
        .await
        .unwrap()
        .into()
    };

    let begun = Uuid::new_v4().to_string();
    let mut beginning = stack.pool.begin().await.unwrap();
    saga.start(&mut beginning, order(&begun)).await.unwrap();
    assert_eq!(rows(&begun).await, [0, 0, 0]);
    beginning.commit().await.unwrap();
    assert_eq!(rows(&begun).await, [1, 1, 1]);

    sqlx::query(
        "ALTER TABLE top_up_ledger_to_compare ADD CONSTRAINT nothing_more_is_listed CHECK (request_id = '') NOT VALID",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
    let refused = Uuid::new_v4().to_string();
    let mut beginning = stack.pool.begin().await.unwrap();
    assert!(saga.start(&mut beginning, order(&refused)).await.is_err());
    let _ = beginning.commit().await;
    assert_eq!(rows(&refused).await, [0, 0, 0]);
}

#[tokio::test]
async fn the_gauges_tell_the_open_findings_the_last_whole_pass_and_the_top_ups_that_run_too_long() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let metrics = Metrics::default();
    let timing = TopUpTiming::default();
    assert_eq!(timing.longest_planned_wait(), Duration::from_secs(78_120));
    let gauges = PassGauges::new(&metrics, timing, PassTiming::default());
    let now = || async {
        sqlx::query_scalar::<_, i64>("SELECT floor(extract(epoch FROM now()))::bigint")
            .fetch_one(&stack.pool)
            .await
            .unwrap()
    };
    let read = || async {
        gauges.read(&stack.pool).await.unwrap();
        [FINDINGS, CHECKED, RUNNING_TOO_LONG].map(|name| gauge(&metrics, name))
    };

    assert_eq!(read().await, [0, 0, 0]);
    let restarted = Metrics::default();
    PassGauges::new(&restarted, timing, PassTiming::default());
    assert_eq!(gauge(&restarted, CHECKED), 0);
    assert_eq!(gauge(&restarted, FINDINGS), 0);

    let id = stack.credited().await;
    let incomplete = stack
        .ended_while_they_move_at_both_looks(&worker, std::slice::from_ref(&id))
        .await;
    assert_eq!(incomplete["result"], "INCOMPLETE");
    sqlx::query(
        "UPDATE top_up_ledger_pass SET started_at = now() - interval '3 hours', ended_at = now() - interval '1 hour'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
    let [findings, checked, _] = read().await;
    assert_eq!(findings, 0);
    let three_hours_ago = now().await - 3 * 3600;
    assert!((three_hours_ago - 2..=three_hours_ago).contains(&checked));

    stack.at(&Stage::Recharged).await;
    stack.orphan().await;
    let before = now().await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let [findings, checked, running] = read().await;
    assert_eq!(findings, 2);
    assert!((before..=now().await).contains(&checked));
    assert_eq!(running, 0);

    let running: Vec<String> = (0..3).map(|place| ordered(1, place)).collect();
    stack.these(&running, &Stage::Charging).await;
    for (id, started, ended) in [
        (&running[0], 81_800, false),
        (&running[1], 81_600, false),
        (&running[2], 81_800, true),
    ] {
        sqlx::query(
            "UPDATE outlast_saga SET started_at = now() - make_interval(secs => $2), \
             ended_at = CASE WHEN $3 THEN now() END WHERE id = $1",
        )
        .bind(id)
        .bind(f64::from(started))
        .bind(ended)
        .execute(&stack.pool)
        .await
        .unwrap();
    }
    assert_eq!(read().await[2], 1);
}

#[tokio::test]
async fn the_tables_of_a_pass_refuse_a_result_the_pass_did_not_show() {
    let stack = Stack::start().await;
    let pool = &stack.pool;
    let refused = |sql: String| async move {
        let refused = sqlx::query(AssertSqlSafe(sql.clone())).execute(pool).await;
        let error = refused.expect_err(&sql).to_string();
        assert!(error.contains("top_up_ledger_"), "{sql}: {error}");
    };
    let ended = "INSERT INTO top_up_ledger_pass (phase, ended_at, walk_verified, findings, result";

    let before = stack.ended_before("PASS").await;
    for sql in [
        format!("{ended}) VALUES ('ENDED', now(), false, 0, 'PASS')"),
        format!("{ended}) VALUES ('ENDED', now(), true, 0, 'MISMATCH')"),
        format!("{ended}) VALUES ('ENDED', now(), true, 1, 'PASS')"),
        format!("{ended}, ledger_went_back) VALUES ('ENDED', now(), true, 0, 'PASS', true)"),
        format!(
            "{ended}, not_compared, top_ups_read) VALUES ('ENDED', now(), true, 0, 'PASS', 1, 1)"
        ),
        format!("{ended}, matched) VALUES ('ENDED', now(), true, 0, 'PASS', 1)"),
        format!("{ended}) VALUES ('COMPARING', now(), true, 0, 'PASS')"),
        "INSERT INTO top_up_ledger_pass (lease_id) VALUES (gen_random_uuid())".to_owned(),
        "INSERT INTO top_up_ledger_pass (compare_until) VALUES ('a')".to_owned(),
        "INSERT INTO top_up_ledger_pass (asks_failed) VALUES (9)".to_owned(),
        "INSERT INTO top_up_ledger_pass (ledger_watermark) VALUES ('-1')".to_owned(),
        "INSERT INTO top_up_ledger_pass (walk_after) VALUES (repeat('a', 2041))".to_owned(),
        "INSERT INTO top_up_ledger_pass (entries_from) VALUES ('7.6162')".to_owned(),
        "INSERT INTO top_up_ledger_pass (entries_until) VALUES ('seven')".to_owned(),
        "INSERT INTO top_up_ledger_pass (entries_after) VALUES ('')".to_owned(),
        "INSERT INTO top_up_ledger_pass (entries_not_asked) VALUES (-1)".to_owned(),
        "INSERT INTO top_up_ledger_pass (entries_asked_after) VALUES (-1)".to_owned(),
        "INSERT INTO top_up_ledger_pass (walked) VALUES (true)".to_owned(),
        "INSERT INTO top_up_ledger_place (only_row) VALUES (false)".to_owned(),
        "INSERT INTO top_up_ledger_place DEFAULT VALUES".to_owned(),
        "UPDATE top_up_ledger_place SET walk_from = '7.6162'".to_owned(),
        "UPDATE top_up_ledger_place SET ledger_incarnation = 'a'".to_owned(),
    ] {
        refused(sql).await;
    }

    let open: i64 = sqlx::query_scalar(
        "INSERT INTO top_up_ledger_pass (walk_after, walk_until, entries_from, entries_until, entries_after, walked) \
         VALUES (repeat('a', 600), repeat('b', 600), '7', '9', '8.' || repeat('61', 255), true) \
         RETURNING pass_id",
    )
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    refused("INSERT INTO top_up_ledger_pass DEFAULT VALUES".to_owned()).await;

    let found = "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id";
    for accepted in [
        format!("{found}) VALUES ('r', 'MISSING', {before}, {open})"),
        format!("{found}) VALUES ('', 'ENTRY_WITHOUT_A_TOP_UP', {before}, {open})"),
        format!("{found}) VALUES (repeat('a', 255), 'ENTRY_WITHOUT_A_TOP_UP', {before}, {open})"),
    ] {
        sqlx::query(AssertSqlSafe(accepted))
            .execute(&stack.pool)
            .await
            .unwrap();
    }
    for sql in [
        format!("{found}) VALUES ('r', 'MISSING', {open}, {open})"),
        format!("{found}) VALUES ('s', 'MISSING', {open}, {before})"),
        format!("{found}) VALUES ('s', 'ANOTHER', {before}, {before})"),
        format!("{found}) VALUES (repeat('a', 256), 'MISSING', {before}, {before})"),
        format!("{found}, passes_seen) VALUES ('s', 'MISSING', {before}, {before}, 2)"),
        format!(
            "{found}, cleared_pass_id, cleared_at) VALUES ('s', 'MISSING', {open}, {open}, {before}, now())"
        ),
        format!("{found}, cleared_pass_id) VALUES ('s', 'MISSING', {open}, {open}, {open})"),
        format!(
            "{found}) VALUES ('s', 'MISSING', {before}, {})",
            open + 1_000
        ),
    ] {
        refused(sql).await;
    }
    sqlx::query(AssertSqlSafe(format!(
        "{found}, cleared_pass_id, cleared_at) VALUES ('r', 'MISSING', {before}, {before}, {open}, now())"
    )))
    .execute(&stack.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn entries_alone_are_asked_about_two_hundred_at_a_step_by_whoever_holds_the_pass() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    assert_eq!(stack.ended(&first).await["result"], "PASS");
    let before = stack.ended_before("MISMATCH").await;
    stack
        .found_before(before, Finding::EntryWithoutATopUp, 450)
        .await;
    let entry_alone = Finding::EntryWithoutATopUp;
    let reads = &stack.money.faults.reads;

    reads.entries_fail(true);
    let impatient = stack.timed(
        "c",
        PassTiming {
            walk_waits_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let not_asked = stack.ended(&impatient).await;
    assert_eq!(not_asked["result"], "INCOMPLETE");
    assert_eq!(count(&not_asked, "entries_not_asked"), 450);
    assert_eq!(stack.open_of(entry_alone).await, 450);
    reads.entries_fail(false);

    let mut pass = first.leased().await.unwrap().unwrap();
    let named = reads.asked_for_named();
    while reads.asked_for_named() == named {
        pass = moved(first.step(&pass).await.unwrap());
    }
    assert_eq!(pass.phase, Phase::Walking);
    assert_eq!(stack.open_of(entry_alone).await, 250);

    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    assert_eq!(first.step(&pass).await.unwrap(), Stepped::Lost);
    assert_eq!(stack.open_of(entry_alone).await, 250);
    assert_eq!(reads.asked_for_named(), named + 2);

    let taken = moved(second.step(&taken).await.unwrap());
    assert_eq!(stack.open_of(entry_alone).await, 50);
    let ended = stack.finished(&second, taken).await;
    assert_eq!(stack.open_of(entry_alone).await, 0);
    assert_eq!(reads.asked_for_named(), named + 4);
    assert_eq!(ended["result"], "PASS");
    assert_eq!(count(&ended, "entries_not_asked"), 0);
    let cleared_by: Vec<i64> =
        sqlx::query_scalar("SELECT DISTINCT cleared_pass_id FROM top_up_ledger_finding")
            .fetch_all(&stack.pool)
            .await
            .unwrap();
    assert_eq!(cleared_by, [count(&ended, "pass_id")]);
}

#[tokio::test]
async fn two_instances_that_turn_at_once_end_every_pass_once_with_the_same_counts() {
    let stack = Stack::start().await;
    for _ in 0..2 {
        stack.credited().await;
    }
    stack.at(&Stage::Charging).await;
    stack.at(&Stage::Recharged).await;
    stack.orphan().await;

    let turning: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|instance| {
            let worker = stack.worker(instance);
            tokio::spawn(async move {
                loop {
                    worker.turn().await.unwrap();
                }
            })
        })
        .collect();
    let ended = || async {
        sqlx::query_scalar::<_, Value>(
            "SELECT coalesce(jsonb_agg(to_jsonb(pass) ORDER BY pass_id), '[]'::jsonb) \
             FROM top_up_ledger_pass pass WHERE ended_at IS NOT NULL",
        )
        .fetch_one(&stack.pool)
        .await
        .unwrap()
    };
    while ended().await.as_array().unwrap().len() < 5 {
        sleep(Duration::from_millis(20)).await;
    }
    for turning in turning {
        turning.abort();
        assert!(turning.await.unwrap_err().is_cancelled());
    }

    let ended = ended().await;
    let ended = ended.as_array().unwrap();
    assert_eq!(counts(&ended[0]), [4, 2, 1, 0, 1, 0], "{}", ended[0]);
    assert_eq!(count(&ended[0], "findings"), 1);
    assert_eq!(count(&ended[0], "entries_of_top_ups"), 0);
    assert_eq!(counts(&ended[1]), [2, 0, 1, 0, 1, 0], "{}", ended[1]);
    for pass in ended {
        assert_eq!(pass["result"], "MISMATCH");
        assert_eq!(pass["moved_at"], pass["own_moved_at"]);
    }
    for pass in &ended[2..] {
        assert_eq!(counts(pass), [2, 0, 1, 0, 1, 0], "{pass}");
        assert_eq!(count(pass, "findings"), 1);
        assert_eq!(count(pass, "entries_walked"), 0);
    }
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_pass WHERE ended_at IS NULL")
            .fetch_one(&stack.pool)
            .await
            .unwrap();
    assert!(open <= 1);
    let passes = ended.len() as i64;
    let last = count(&ended[ended.len() - 1], "pass_id");
    let kept = stack.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].kind, "MISSING");
    assert_eq!(
        kept[0].passes_seen,
        passes + i64::from(kept[0].last_pass_id > last),
        "{kept:?}"
    );
    assert_eq!(kept[0].cleared_pass_id, None);
    assert_eq!(stack.listed().await.len(), 2);
}

#[tokio::test]
async fn a_step_that_cannot_keep_what_it_found_counts_nothing_and_stays_where_it_was() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.at(&Stage::Recharged).await;
    let agreeing = stack.credited().await;
    sqlx::query(
        "ALTER TABLE top_up_ledger_finding ADD CONSTRAINT nothing_missing_is_kept CHECK (kind <> 'MISSING')",
    )
    .execute(&stack.pool)
    .await
    .unwrap();

    let failure = worker.turn().await.unwrap_err().to_string();
    assert!(failure.contains("nothing_missing_is_kept"), "{failure}");
    let stopped = stack.pass().await;
    assert_eq!(stopped["phase"], "COMPARING");
    assert_eq!(stopped["looked_after"], Value::Null);
    assert_eq!(stopped["lease_id"], Value::Null);
    assert_eq!(counts(&stopped), [0; 6]);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.listed().await.len(), 2);

    sqlx::query("ALTER TABLE top_up_ledger_finding DROP CONSTRAINT nothing_missing_is_kept")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [2, 1, 0, 0, 1, 0]);
    assert_eq!(stack.open().await, [(id.clone(), "MISSING".to_owned())]);
    assert_eq!(stack.passes().await, 1);
    assert_eq!(stack.listed().await, [id]);
    let _ = agreeing;
}

#[test]
fn one_statement_of_the_service_begins_a_top_up_and_it_lists_the_top_up_for_the_pass() {
    fn sources(folder: &std::path::Path, found: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                found.push((path.display().to_string(), text));
            }
        }
    }
    let begins = ["INSERT INTO", "top_up"].join(" ");
    let begun_in = |text: &str| {
        text.match_indices(&begins)
            .filter(|(at, _)| !text[at + begins.len()..].starts_with('_'))
            .count()
    };
    let mut found = Vec::new();
    sources(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    let beginning: Vec<&str> = found
        .iter()
        .filter(|(_, text)| begun_in(text) > 0)
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(beginning.len(), 1, "{beginning:?}");
    assert!(beginning[0].ends_with("src/adapter/history.rs"));
    assert_eq!(begun_in(OPEN), 1);
    assert!(OPEN.contains(
        "INSERT INTO top_up_ledger_to_compare (request_id) SELECT request_id FROM opened"
    ));
    let whole = found.iter().map(|(_, text)| begun_in(text)).sum::<usize>();
    assert_eq!(whole, 1);
}
