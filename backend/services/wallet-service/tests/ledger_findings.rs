mod support;

use std::time::Duration;

use jaypay_common::{approval::Tiers, flow::FlowEvents, http_client::Url, metrics::Metrics};
use outlast::saga::Saga;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use support::{Postgres, ledger::MoneyLedger, passes::Worker, serve};
use tokio::{task::JoinHandle, time::sleep};
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        history::OPEN,
        ledger::{Held, LedgerAnswer, LedgerStep},
        ledger_pass::{Pass, PassGauges, PassTiming, Phase, Stepped},
        top_up::{Stage, TopUp, TopUpOrder, TopUpTiming},
    },
};

const AMOUNT: i64 = 7_000;
const MEMBER: &str = "7";
const STAFF: &str = "operator-kim";
const AT_ONCE: PassTiming = PassTiming {
    start_every: Duration::ZERO,
    leased_for: Duration::from_secs(300),
    walk_waits_at_most: Duration::from_secs(1800),
    reads_again_for: Duration::ZERO,
    reads_again_until_it_is: Duration::from_secs(3300),
};
const FINDINGS: &str = "jaypay_wallet_top_up_ledger_findings";
const ACCEPTED: &str = "jaypay_wallet_top_up_ledger_findings_accepted";

struct Stack {
    _postgres: Postgres,
    pool: PgPool,
    money: MoneyLedger,
    worker: Worker,
    route: String,
    client: reqwest::Client,
}

fn moved(stepped: Stepped) -> Pass {
    match stepped {
        Stepped::Moved(pass) => pass,
        other => panic!("{other:?}"),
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

fn id_of(finding: &Value) -> i64 {
    finding["findingId"]
        .as_i64()
        .unwrap_or_else(|| panic!("{finding}"))
}

fn accepting(finding: &Value) -> Value {
    json!({
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "Looked at both sides",
        "reference": "INC-7",
        "walletService": finding["walletService"],
        "ledger": finding["ledger"],
    })
}

fn withdrawing() -> Value {
    json!({"reasonCode": "OTHER", "reason": "Accepted by mistake"})
}

fn refused((status, body): (StatusCode, Value), expected: StatusCode, error: &str) {
    assert_eq!(
        (status, &body["error"]),
        (expected, &json!(error)),
        "{body}"
    );
}

impl Stack {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let metrics = Metrics::default();
        let database = postgres.database(&metrics).await;
        database
            .migrate(wallet_service::migrations())
            .await
            .unwrap();
        let pool = database.pool().clone();
        let money = MoneyLedger::start(&postgres).await;
        let nowhere = Url::parse("http://127.0.0.1:9").unwrap();
        let settings = Settings {
            membership: nowhere.clone(),
            banking: nowhere,
            money: Url::parse(&money.url).unwrap(),
            request_timeout: Duration::from_secs(5),
            timing: TopUpTiming::default(),
            deadline_attempts: 10,
            approval: Tiers::new(100_000, 1_000_000, 10_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            ledger_pass: AT_ONCE,
        };
        let (flow, _waiting) = FlowEvents::waiting();
        let route = serve(
            wallet_service::serving(metrics, database, &settings, flow, None)
                .unwrap()
                .service,
        )
        .await;
        Self {
            worker: Worker::new(pool.clone(), money.ledger.clone(), "a".to_owned(), AT_ONCE),
            _postgres: postgres,
            pool,
            money,
            route,
            client: reqwest::Client::new(),
        }
    }

    async fn at(&self, stage: &Stage) -> String {
        let id = Uuid::new_v4().to_string();
        sqlx::query(OPEN)
            .bind(&id)
            .bind(MEMBER)
            .bind(AMOUNT)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO outlast_saga (kind, id, state, version) VALUES ($1, $2, $3, 4)")
            .bind(TopUp::KIND)
            .bind(&id)
            .bind(json!({"order": TopUpOrder::new(&id, MEMBER, AMOUNT, "bank", "110"), "stage": stage}))
            .execute(&self.pool)
            .await
            .unwrap();
        id
    }

    async fn stands_at(&self, id: &str, stage: &Stage) {
        sqlx::query(
            "UPDATE outlast_saga SET state = jsonb_set(state, '{stage}', $2) WHERE id = $1",
        )
        .bind(id)
        .bind(json!(stage))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn moves(&self, id: &str) {
        let moved = sqlx::query("UPDATE outlast_saga SET version = version + 1 WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        assert_eq!(moved.rows_affected(), 1);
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

    async fn journals(&self, keys: &[String]) {
        sqlx::query(
            "WITH posted AS (INSERT INTO ledger_entry (entry_key, recorded_at) \
             SELECT key, now() FROM unnest($1::text[]) key RETURNING entry_key) \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             SELECT entry_key, account_type, account_owner, amount FROM posted \
             CROSS JOIN (VALUES ('WALLET', '7', 10::bigint), ('MERCHANT_PAYABLES', '9', -10::bigint)) \
                 line (account_type, account_owner, amount)",
        )
        .bind(keys)
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    async fn posts(&self, key: &str, id: &str) {
        self.journals(&[key.to_owned()]).await;
        let named = sqlx::query(
            "UPDATE ledger_line SET account_type = 'RECHARGE_SUSPENSE', account_owner = $2 \
             WHERE entry_key = $1 AND account_type = 'WALLET'",
        )
        .bind(key)
        .bind(id)
        .execute(&self.money.pool)
        .await
        .unwrap();
        assert_eq!(named.rows_affected(), 1);
    }

    async fn held_alone_before_a_page_of_other_entries(&self) -> String {
        self.ended().await;
        let id = Uuid::new_v4().to_string();
        self.carried(&id, LedgerStep::Hold(Held::RefusedCharge), AMOUNT)
            .await;
        let keys: Vec<String> = (0..1_000).map(|place| format!("g{place:06}")).collect();
        self.journals(&keys).await;
        id
    }

    async fn ended(&self) -> Value {
        let turned = self.worker.turn().await.unwrap();
        assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
        self.pass().await
    }

    async fn pass(&self) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM top_up_ledger_pass pass ORDER BY pass_id DESC LIMIT 1",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn rows(&self, table: &str) -> Vec<Value> {
        sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT to_jsonb(kept) FROM {table} kept ORDER BY 1"
        )))
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn taken(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM top_up_ledger_finding_action")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn counted(&self) -> [i64; 2] {
        let metrics = Metrics::default();
        PassGauges::new(&metrics, TopUpTiming::default(), AT_ONCE)
            .read(&self.pool)
            .await
            .unwrap();
        [FINDINGS, ACCEPTED].map(|name| gauge(&metrics, name))
    }

    async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    fn getting(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.route))
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = Self::sent(self.getting(path).header("x-jaypay-staff", STAFF)).await;
        assert_eq!(status, StatusCode::OK, "{path} {body}");
        body
    }

    async fn findings(&self, state: &str) -> Vec<Value> {
        let body = self
            .get(&format!("/wallet/ledger-findings?state={state}"))
            .await;
        body["findings"].as_array().unwrap().clone()
    }

    async fn only(&self, state: &str) -> Value {
        let mut found = self.findings(state).await;
        assert_eq!(found.len(), 1, "{state} {found:?}");
        found.remove(0)
    }

    async fn missing(&self) -> (String, Value) {
        let id = self.at(&Stage::Recharged).await;
        self.ended().await;
        (id, self.only("open").await)
    }

    fn acting(&self, finding: i64, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!(
                "{}/wallet/ledger-findings/{finding}/{action}",
                self.route
            ))
            .header("x-jaypay-staff", STAFF)
            .json(body)
    }

    async fn accept(&self, finding: &Value) -> (StatusCode, Value) {
        Self::sent(self.acting(id_of(finding), "accept", &accepting(finding))).await
    }

    async fn withdraw(&self, finding: &Value) -> (StatusCode, Value) {
        Self::sent(self.acting(id_of(finding), "withdraw", &withdrawing())).await
    }

    async fn accepted(&self, finding: &Value) -> Value {
        let (status, body) = self.accept(finding).await;
        assert_eq!(
            (status, &body["state"]),
            (StatusCode::OK, &json!("ACCEPTED")),
            "{body}"
        );
        body
    }

    fn sending(&self, finding: &Value, action: &str) -> JoinHandle<(StatusCode, Value)> {
        let body = match action {
            "accept" => accepting(finding),
            _ => withdrawing(),
        };
        tokio::spawn(Self::sent(self.acting(id_of(finding), action, &body)))
    }

    async fn wait_for_the_row(&self, many: i64) {
        for _ in 0..500 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE datname = 'wallet' AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if waiting == many {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("{many} statements did not wait for the row");
    }

    async fn hold(&self, finding: &Value) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut held = self.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM top_up_ledger_finding WHERE finding_id = $1 FOR UPDATE")
            .bind(id_of(finding))
            .execute(&mut *held)
            .await
            .unwrap();
        held
    }

    async fn walked(&self) -> Pass {
        let mut pass = self.worker.leased().await.unwrap().unwrap();
        while pass.phase == Phase::Walking {
            pass = moved(self.worker.step(&pass).await.unwrap());
        }
        pass
    }

    async fn walks(&self, steps: usize) -> Pass {
        let mut pass = self.worker.leased().await.unwrap().unwrap();
        for _ in 0..steps {
            pass = moved(self.worker.step(&pass).await.unwrap());
        }
        assert_eq!(pass.phase, Phase::Walking);
        pass
    }

    async fn stops_asking_the_ledger(&self, pass: Pass) {
        self.worker.release(&pass).await.unwrap();
        self.money.faults.reads.entries_fail(true);
        self.money.faults.reads.named_fail(true);
        let impatient = Worker::new(
            self.pool.clone(),
            self.money.ledger.clone(),
            "b".to_owned(),
            PassTiming {
                walk_waits_at_most: Duration::ZERO,
                ..AT_ONCE
            },
        );
        let ended = impatient.turn().await.unwrap();
        self.money.faults.reads.entries_fail(false);
        self.money.faults.reads.named_fail(false);
        assert!(matches!(ended, Some(Stepped::Ended(_))), "{ended:?}");
        let given_up = self.pass().await;
        assert_eq!(
            (&given_up["pass_id"], &given_up["result"]),
            (&json!(pass.pass_id), &json!("INCOMPLETE"))
        );
        assert_eq!(given_up["entries_not_asked"], 1);
    }

    async fn walking(&self) -> String {
        sqlx::query_scalar(
            "SELECT ledger FROM top_up_ledger_finding WHERE kind = 'ENTRY_WITHOUT_A_TOP_UP' AND cleared_at IS NULL",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn finished(&self, mut pass: Pass) {
        while let Stepped::Moved(next) = self.worker.step(&pass).await.unwrap() {
            pass = next;
        }
        assert_eq!(self.pass().await["phase"], "ENDED");
    }
}

#[tokio::test]
async fn accepting_keeps_who_why_and_what_was_shown_and_changes_no_finding_and_no_pass() {
    let stack = Stack::start().await;
    let (id, finding) = stack.missing().await;
    assert_eq!(finding["requestId"], json!(id));
    assert_eq!(finding["kind"], "MISSING");
    assert_eq!(finding["state"], "OPEN");
    assert_eq!(finding["lastAction"], Value::Null);
    assert_eq!(stack.counted().await, [1, 0]);
    let before = (
        stack.rows("top_up_ledger_finding").await,
        stack.rows("top_up_ledger_pass").await,
    );

    let accepted = stack.accepted(&finding).await;
    let action = &accepted["lastAction"];
    for (field, expected) in [
        ("action", json!("ACCEPT")),
        ("staff", json!(STAFF)),
        ("reasonCode", json!("CONFIRMED_WITH_THE_OTHER_SIDE")),
        ("reason", json!("Looked at both sides")),
        ("reference", json!("INC-7")),
        ("walletService", finding["walletService"].clone()),
        ("ledger", finding["ledger"].clone()),
    ] {
        assert_eq!(action[field], expected, "{field}");
    }
    assert!(finding["walletService"].is_string() && finding["ledger"].is_string());

    assert_eq!(
        before,
        (
            stack.rows("top_up_ledger_finding").await,
            stack.rows("top_up_ledger_pass").await,
        )
    );
    let kept = stack.rows("top_up_ledger_finding_action").await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["staff"], STAFF);
    assert_eq!(kept[0]["wallet_service"], finding["walletService"]);
    assert_eq!(kept[0]["ledger"], finding["ledger"]);
    assert_eq!(stack.counted().await, [0, 1]);
    assert_eq!(stack.only("accepted").await, accepted);
    assert_eq!(stack.findings("open").await, [] as [Value; 0]);
}

#[tokio::test]
async fn a_pass_that_sees_the_same_again_leaves_it_accepted_and_still_ends_as_a_mismatch() {
    let stack = Stack::start().await;
    let (_, finding) = stack.missing().await;
    stack.accepted(&finding).await;

    let pass = stack.ended().await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(pass["findings"], 1);
    let accepted = stack.only("accepted").await;
    assert_eq!(accepted["passesSeen"], 2);
    assert_eq!(accepted["findingId"], finding["findingId"]);
    assert_eq!(stack.counted().await, [0, 1]);
}

#[tokio::test]
async fn a_finding_that_shows_something_else_counts_again_beside_what_was_accepted() {
    let stack = Stack::start().await;
    let (id, finding) = stack.missing().await;
    stack.accepted(&finding).await;

    stack.moves(&id).await;
    stack.ended().await;
    let changed = stack.only("open").await;
    assert_eq!(changed["findingId"], finding["findingId"]);
    assert_eq!(changed["state"], "OPEN");
    assert_ne!(changed["walletService"], finding["walletService"]);
    assert_eq!(changed["lastAction"]["action"], "ACCEPT");
    assert_eq!(
        changed["lastAction"]["walletService"],
        finding["walletService"]
    );
    assert_eq!(stack.counted().await, [1, 0]);

    refused(
        stack.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CHANGED",
    );
    stack.accepted(&changed).await;
    assert_eq!(stack.counted().await, [0, 1]);
    assert_eq!(stack.taken().await, 2);
}

#[tokio::test]
async fn a_finding_that_was_mended_and_comes_back_the_same_is_not_accepted() {
    let stack = Stack::start().await;
    let id = stack.at(&Stage::Charging).await;
    stack.carried(&id, LedgerStep::Credit, AMOUNT).await;
    stack.ended().await;
    let finding = stack.only("open").await;
    assert_eq!(finding["kind"], "UNEXPECTED");
    stack.accepted(&finding).await;

    stack.stands_at(&id, &Stage::Recharged).await;
    assert_eq!(stack.ended().await["result"], "PASS");
    assert_eq!(stack.counted().await, [0, 0]);
    let cleared = stack.only("all").await;
    assert_eq!(cleared["state"], "CLEARED");
    assert_eq!(cleared["lastAction"]["action"], "ACCEPT");
    assert!(cleared["clearedAt"].is_string() && cleared["clearedPassId"].is_i64());

    stack.stands_at(&id, &Stage::Charging).await;
    sqlx::query("INSERT INTO top_up_ledger_to_compare (request_id) VALUES ($1)")
        .bind(&id)
        .execute(&stack.pool)
        .await
        .unwrap();
    stack.ended().await;
    let again = stack.only("open").await;
    assert_ne!(again["findingId"], finding["findingId"]);
    for side in ["walletService", "ledger"] {
        assert_eq!(again[side], finding[side], "{side}");
    }
    assert_eq!(again["lastAction"], Value::Null);
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn another_kind_of_difference_of_an_accepted_top_up_counts() {
    let stack = Stack::start().await;
    let (id, finding) = stack.missing().await;
    stack.accepted(&finding).await;

    stack.carried(&id, LedgerStep::Credit, AMOUNT + 1).await;
    stack.ended().await;
    let other = stack.only("open").await;
    assert_eq!(other["kind"], "MISMATCH");
    assert_ne!(other["findingId"], finding["findingId"]);
    assert_eq!(stack.findings("accepted").await, [] as [Value; 0]);
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn only_what_the_finding_shows_now_is_accepted() {
    let stack = Stack::start().await;
    let (_, finding) = stack.missing().await;

    for (side, shown) in [
        ("walletService", json!("something else")),
        ("ledger", json!("something else")),
        ("ledger", Value::Null),
    ] {
        let mut other = finding.clone();
        other[side] = shown;
        refused(
            stack.accept(&other).await,
            StatusCode::CONFLICT,
            "FINDING_CHANGED",
        );
    }
    let mut number = accepting(&finding);
    number["ledger"] = json!(7);
    let (status, _) = Stack::sent(stack.acting(id_of(&finding), "accept", &number)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(stack.taken().await, 0);
    assert_eq!(stack.counted().await, [1, 0]);
}

#[derive(Clone, Copy, Debug)]
enum Judged {
    TheSame,
    Another,
    Mended,
}

#[tokio::test]
async fn a_step_and_an_action_on_the_same_finding_follow_each_other_in_either_order() {
    let stack = Stack::start().await;
    for judged in [Judged::TheSame, Judged::Another, Judged::Mended] {
        for step_first in [true, false] {
            let case = format!("{judged:?}, the step first: {step_first}");
            let (id, finding) = stack.missing().await;
            let taken = stack.taken().await;
            let pass = stack.walked().await;
            match judged {
                Judged::TheSame => {}
                Judged::Another => stack.moves(&id).await,
                Judged::Mended => stack.carried(&id, LedgerStep::Credit, AMOUNT).await,
            }

            let held = stack.hold(&finding).await;
            let step = || {
                let (worker, pass) = (stack.worker.clone(), pass.clone());
                tokio::spawn(async move { worker.step(&pass).await })
            };
            let (stepping, acting) = if step_first {
                let stepping = step();
                stack.wait_for_the_row(1).await;
                (stepping, stack.sending(&finding, "accept"))
            } else {
                let acting = stack.sending(&finding, "accept");
                stack.wait_for_the_row(1).await;
                (step(), acting)
            };
            stack.wait_for_the_row(2).await;
            held.commit().await.unwrap();
            let pass = moved(stepping.await.unwrap().unwrap());
            let (status, body) = acting.await.unwrap();

            let expected = match (step_first, judged) {
                (false, _) | (true, Judged::TheSame) => None,
                (true, Judged::Another) => Some("FINDING_CHANGED"),
                (true, Judged::Mended) => Some("FINDING_CLEARED"),
            };
            match expected {
                None => {
                    assert_eq!(status, StatusCode::OK, "{case} {body}");
                    assert_eq!(stack.taken().await, taken + 1, "{case}");
                }
                Some(error) => {
                    refused((status, body), StatusCode::CONFLICT, error);
                    assert_eq!(stack.taken().await, taken, "{case}");
                }
            }
            let (state, counted) = match judged {
                Judged::TheSame => ("ACCEPTED", [0, 1]),
                Judged::Another => ("OPEN", [1, 0]),
                Judged::Mended => ("CLEARED", [0, 0]),
            };
            assert_eq!(stack.findings("all").await[0]["state"], state, "{case}");
            assert_eq!(stack.counted().await, counted, "{case}");
            stack.finished(pass).await;
            assert_eq!(stack.counted().await, counted, "{case}");

            sqlx::query("DELETE FROM outlast_saga")
                .execute(&stack.pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM top_up_ledger_to_compare")
                .execute(&stack.pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM top_up")
                .execute(&stack.pool)
                .await
                .unwrap();
            sqlx::query("UPDATE top_up_ledger_finding SET cleared_at = now(), cleared_pass_id = last_pass_id WHERE cleared_at IS NULL")
                .execute(&stack.pool)
                .await
                .unwrap();
            sqlx::query("UPDATE ledger_top_up_opened SET opened_by = 'another'")
                .execute(&stack.money.pool)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn an_action_that_waits_longer_than_a_statement_may_run_keeps_nothing() {
    let stack = Stack::start().await;
    let (_, finding) = stack.missing().await;

    let held = stack.hold(&finding).await;
    let (status, _) = stack.accept(&finding).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    held.commit().await.unwrap();
    assert_eq!(stack.taken().await, 0);
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn two_actions_at_once_follow_each_other_and_the_second_sees_what_the_first_did() {
    let stack = Stack::start().await;
    let (_, finding) = stack.missing().await;

    let held = stack.hold(&finding).await;
    let both = [
        stack.sending(&finding, "accept"),
        stack.sending(&finding, "accept"),
    ];
    stack.wait_for_the_row(2).await;
    held.commit().await.unwrap();
    let mut answers = Vec::new();
    for answer in both {
        let (status, body) = answer.await.unwrap();
        answers.push((status.as_u16(), body["error"].clone()));
    }
    answers.sort_by_key(|(status, _)| *status);
    assert_eq!(
        answers,
        [(200, Value::Null), (409, json!("FINDING_ALREADY_ACCEPTED"))]
    );
    assert_eq!(stack.taken().await, 1);
    refused(
        stack.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_ALREADY_ACCEPTED",
    );
    assert_eq!(stack.taken().await, 1);

    for (actions, statuses, counted) in [
        (["withdraw", "accept"], [200, 200], [0, 1]),
        (["accept", "withdraw"], [409, 200], [1, 0]),
    ] {
        let held = stack.hold(&finding).await;
        let first = stack.sending(&finding, actions[0]);
        stack.wait_for_the_row(1).await;
        let second = stack.sending(&finding, actions[1]);
        stack.wait_for_the_row(2).await;
        held.commit().await.unwrap();
        let answered = [first.await.unwrap(), second.await.unwrap()];
        assert_eq!(
            answered.clone().map(|(status, _)| status.as_u16()),
            statuses,
            "{actions:?} {answered:?}"
        );
        assert_eq!(stack.counted().await, counted, "{actions:?}");
    }
}

#[tokio::test]
async fn what_is_no_judged_difference_shown_whole_is_not_accepted() {
    let stack = Stack::start().await;
    let (id, finding) = stack.missing().await;
    let made = async |kind: &str, wallet_service: i32, ledger: i32, cleared: bool| -> Value {
        let made: i64 = sqlx::query_scalar(
            "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id, \
                 wallet_service, ledger, cleared_pass_id, cleared_at) \
             SELECT gen_random_uuid()::text, $1, pass_id, pass_id, repeat('é', $2), repeat('é', $3), \
                 CASE WHEN $4 THEN pass_id END, CASE WHEN $4 THEN now() END \
             FROM top_up_ledger_pass RETURNING finding_id",
        )
        .bind(kind)
        .bind(wallet_service)
        .bind(ledger)
        .bind(cleared)
        .fetch_one(&stack.pool)
        .await
        .unwrap();
        stack
            .findings("all")
            .await
            .into_iter()
            .find(|finding| id_of(finding) == made)
            .unwrap()
    };

    for (finding, error) in [
        (
            made("NOT_COMPARED", 5, 5, false).await,
            "FINDING_NOT_ACCEPTABLE",
        ),
        (made("MISSING", 5, 5, true).await, "FINDING_CLEARED"),
        (
            made("MISSING", 2_000, 5, false).await,
            "FINDING_EVIDENCE_CUT",
        ),
        (
            made("MISSING", 5, 4_000, false).await,
            "FINDING_EVIDENCE_CUT",
        ),
    ] {
        refused(stack.accept(&finding).await, StatusCode::CONFLICT, error);
    }
    for unknown in ["999999", "0", "-1", "a", "99999999999999999999"] {
        for action in ["accept", "withdraw"] {
            let path = format!("{}/wallet/ledger-findings/{unknown}/{action}", stack.route);
            let request = stack
                .client
                .post(path)
                .header("x-jaypay-staff", STAFF)
                .json(&accepting(&finding));
            refused(
                Stack::sent(request).await,
                StatusCode::NOT_FOUND,
                "FINDING_NOT_FOUND",
            );
        }
        let path = format!("/wallet/ledger-findings/{unknown}/actions");
        refused(
            Stack::sent(stack.getting(&path)).await,
            StatusCode::NOT_FOUND,
            "FINDING_NOT_FOUND",
        );
    }
    assert_eq!(stack.taken().await, 0);

    let longest = made("MISSING", 1_999, 3_999, false).await;
    stack.accepted(&longest).await;
    assert_eq!(stack.counted().await, [3, 1]);

    stack.accepted(&finding).await;
    assert_eq!(stack.counted().await, [2, 2]);
    sqlx::query(
        "UPDATE top_up_ledger_finding SET ledger = repeat('a', 4000) WHERE request_id = $1",
    )
    .bind(&id)
    .execute(&stack.pool)
    .await
    .unwrap();
    assert_eq!(stack.counted().await, [3, 1]);
    let (status, body) = stack.withdraw(&finding).await;
    assert_eq!((status, &body["state"]), (StatusCode::OK, &json!("OPEN")));

    for walked_whole in [
        "ledger_walked_whole = 'a'",
        "kind = 'ENTRY_WITHOUT_A_TOP_UP', ledger_walked_whole = repeat('a', 4001)",
    ] {
        let sql = format!("UPDATE top_up_ledger_finding SET {walked_whole} WHERE request_id = $1");
        let error = sqlx::query(AssertSqlSafe(sql))
            .bind(&id)
            .execute(&stack.pool)
            .await
            .expect_err(walked_whole)
            .to_string();
        assert!(error.contains("walked_whole"), "{walked_whole}: {error}");
    }
}

#[tokio::test]
async fn an_action_names_its_staff_member_its_reason_and_the_evidence_of_what_it_accepts() {
    let stack = Stack::start().await;
    let (_, finding) = stack.missing().await;
    let without = |field: &str| {
        let mut body = accepting(&finding);
        body.as_object_mut().unwrap().remove(field);
        body
    };
    let mut unknown = accepting(&finding);
    unknown["reasonCode"] = json!("BECAUSE");

    for (body, error) in [
        (without("reason"), "REVIEW_REASON_REQUIRED"),
        (unknown, "REVIEW_REASON_CODE_UNKNOWN"),
        (without("reference"), "EVIDENCE_REQUIRED"),
    ] {
        let request = stack.acting(id_of(&finding), "accept", &body);
        refused(Stack::sent(request).await, StatusCode::BAD_REQUEST, error);
    }
    let path = format!("{}/wallet/ledger-findings/{}", stack.route, id_of(&finding));
    for (action, body) in [("accept", accepting(&finding)), ("withdraw", withdrawing())] {
        let nobody = stack.client.post(format!("{path}/{action}")).json(&body);
        refused(
            Stack::sent(nobody).await,
            StatusCode::FORBIDDEN,
            "STAFF_NOT_NAMED",
        );
        refused(
            Stack::sent(stack.acting(id_of(&finding), action, &json!({}))).await,
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_REQUIRED",
        );
    }
    assert_eq!(stack.taken().await, 0);

    let action = "INSERT INTO top_up_ledger_finding_action \
        (finding_id, action, staff, reason_code, reason, reference, wallet_service, ledger) SELECT finding_id,";
    for values in [
        "'ACCEPT', 'kim', 'OTHER', 'r', NULL, 'a', 'b'",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', repeat('a', 2000), 'b'",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', 'a', repeat('b', 4000)",
        "'WITHDRAW', 'kim', 'OTHER', 'r', 'e', 'a', NULL",
        "'CLOSE', 'kim', 'OTHER', 'r', 'e', NULL, NULL",
        "'WITHDRAW', '', 'OTHER', 'r', 'e', NULL, NULL",
    ] {
        let sql = format!("{action} {values} FROM top_up_ledger_finding");
        let error = sqlx::query(AssertSqlSafe(sql))
            .execute(&stack.pool)
            .await
            .expect_err(values)
            .to_string();
        assert!(
            error.contains("top_up_ledger_finding_action"),
            "{values}: {error}"
        );
    }
}

#[tokio::test]
async fn a_withdrawn_acceptance_counts_again_and_can_be_given_again() {
    let stack = Stack::start().await;
    let (id, finding) = stack.missing().await;
    let not_accepted = |answer| refused(answer, StatusCode::CONFLICT, "FINDING_NOT_ACCEPTED");
    not_accepted(stack.withdraw(&finding).await);
    stack.accepted(&finding).await;

    let (status, body) = stack.withdraw(&finding).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "OPEN");
    assert_eq!(body["lastAction"]["action"], "WITHDRAW");
    for field in ["reference", "walletService", "ledger"] {
        assert_eq!(body["lastAction"][field], Value::Null, "{field}");
    }
    assert_eq!(stack.counted().await, [1, 0]);
    not_accepted(stack.withdraw(&finding).await);
    stack.accepted(&finding).await;
    assert_eq!(stack.counted().await, [0, 1]);

    stack.moves(&id).await;
    stack.ended().await;
    let (status, _) = stack.withdraw(&finding).await;
    assert_eq!(status, StatusCode::OK);
    stack.accepted(&stack.only("open").await).await;
    stack.carried(&id, LedgerStep::Credit, AMOUNT).await;
    stack.ended().await;
    refused(
        stack.withdraw(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CLEARED",
    );
    assert_eq!(stack.taken().await, 5);
}

#[tokio::test]
async fn the_findings_are_listed_by_state_and_page_and_name_staff_only_to_the_admin_console() {
    let stack = Stack::start().await;
    for _ in 0..3 {
        stack.at(&Stage::Recharged).await;
    }
    stack.ended().await;
    let open = stack.findings("open").await;
    assert_eq!(open.len(), 3);
    assert!(open.is_sorted_by_key(|finding| -id_of(finding)));
    stack.accepted(&open[1]).await;
    stack.withdraw(&open[1]).await;
    stack.accepted(&open[1]).await;
    sqlx::query("UPDATE top_up_ledger_finding SET kind = 'NOT_COMPARED' WHERE finding_id = $1")
        .bind(id_of(&open[2]))
        .execute(&stack.pool)
        .await
        .unwrap();

    let ids =
        async |state: &str| -> Vec<i64> { stack.findings(state).await.iter().map(id_of).collect() };
    assert_eq!(ids("open").await, [id_of(&open[0])]);
    assert_eq!(ids("accepted").await, [id_of(&open[1])]);
    assert_eq!(ids("not-compared").await, [id_of(&open[2])]);
    assert_eq!(ids("all").await.len(), 3);
    let by_default = stack.get("/wallet/ledger-findings").await;
    assert_eq!(by_default["findings"], json!(stack.findings("open").await));
    assert_eq!(by_default["nextBefore"], Value::Null);

    let first = stack.get("/wallet/ledger-findings?state=all&size=2").await;
    assert_eq!(first["findings"].as_array().unwrap().len(), 2);
    assert_eq!(first["nextBefore"], open[1]["findingId"]);
    let rest = stack
        .get(&format!(
            "/wallet/ledger-findings?state=all&size=2&before={}",
            first["nextBefore"]
        ))
        .await;
    assert_eq!(rest["findings"][0]["findingId"], open[2]["findingId"]);
    assert_eq!(rest["nextBefore"], Value::Null);

    let path = format!("/wallet/ledger-findings/{}/actions", id_of(&open[1]));
    let taken = stack.get(&path).await;
    let named: Vec<&Value> = taken["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| &action["action"])
        .collect();
    assert_eq!(named, ["ACCEPT", "WITHDRAW", "ACCEPT"]);
    assert_eq!(taken["actions"][0]["staff"], STAFF);
    let last = stack.get(&format!("{path}?size=1")).await;
    assert_eq!(last["nextBefore"], last["actions"][0]["actionId"]);

    let (_, unnamed) = Stack::sent(stack.getting(&path)).await;
    assert_eq!(unnamed["actions"][0]["staff"], Value::Null);
    assert_eq!(unnamed["actions"][0]["reason"], "Looked at both sides");
    let (_, unnamed) = Stack::sent(stack.getting("/wallet/ledger-findings?state=accepted")).await;
    assert_eq!(unnamed["findings"][0]["lastAction"]["staff"], Value::Null);

    for (query, error) in [
        ("?state=closed", "INVALID_STATE"),
        ("?state=open&state=all", "INVALID_STATE"),
        ("?size=0", "INVALID_PAGE"),
        ("?size=201", "INVALID_PAGE"),
        ("?before=a", "INVALID_PAGE"),
    ] {
        refused(
            Stack::sent(stack.getting(&format!("/wallet/ledger-findings{query}"))).await,
            StatusCode::BAD_REQUEST,
            error,
        );
    }
    refused(
        Stack::sent(stack.getting(&format!("{path}?size=0"))).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
}

#[tokio::test]
async fn the_passes_are_listed_newest_first_with_what_they_counted() {
    let stack = Stack::start().await;
    assert_eq!(
        stack.get("/wallet/ledger-passes").await,
        json!({"passes": [], "nextBefore": null})
    );
    stack.missing().await;
    let running = stack.worker.leased().await.unwrap().unwrap();

    let listed = stack.get("/wallet/ledger-passes").await;
    let [open, ended] = listed["passes"].as_array().unwrap().as_slice() else {
        panic!("{listed}");
    };
    assert_eq!(open["passId"], running.pass_id);
    assert_eq!(open["phase"], "WALKING");
    assert_eq!(open["leasedBy"], "a");
    assert!(open["leasedUntil"].is_string());
    for field in ["result", "findings", "endedAt"] {
        assert_eq!(open[field], Value::Null, "{field}");
    }
    let kept = &stack.rows("top_up_ledger_pass").await[0];
    for (field, column) in [
        ("passId", "pass_id"),
        ("phase", "phase"),
        ("result", "result"),
        ("walkVerified", "walk_verified"),
        ("walked", "walked"),
        ("entriesFrom", "entries_from"),
        ("entriesUntil", "entries_until"),
        ("entriesNotAsked", "entries_not_asked"),
        ("ledgerWentBack", "ledger_went_back"),
        ("asksFailed", "asks_failed"),
        ("topUpsRead", "top_ups_read"),
        ("matched", "matched"),
        ("inProgress", "in_progress"),
        ("refused", "refused"),
        ("differing", "differing"),
        ("notCompared", "not_compared"),
        ("findings", "findings"),
        ("entriesWalked", "entries_walked"),
        ("entriesOfTopUps", "entries_of_top_ups"),
        ("leasedBy", "leased_by"),
    ] {
        assert_eq!(ended[field], kept[column], "{field}");
    }
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(ended["movedByAnotherBuild"], false);
    assert!(ended["entriesUntil"].is_string(), "{ended}");
    for at in ["startedAt", "movedAt", "endedAt"] {
        assert!(ended[at].is_string(), "{at}");
    }
    let first = stack.get("/wallet/ledger-passes?size=1").await;
    assert_eq!(first["nextBefore"], open["passId"]);
    refused(
        Stack::sent(stack.getting("/wallet/ledger-passes?size=0")).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
}

#[tokio::test]
async fn a_pass_is_listed_with_the_lap_it_read_as_the_lap_is_now() {
    let stack = Stack::start().await;
    let agreed = stack.at(&Stage::Recharged).await;
    stack.carried(&agreed, LedgerStep::Credit, AMOUNT).await;
    stack.ended().await;
    let reading = Worker::new(
        stack.pool.clone(),
        stack.money.ledger.clone(),
        "b".to_owned(),
        PassTiming {
            reads_again_for: Duration::from_secs(1200),
            ..AT_ONCE
        },
    );
    let mut pass = reading.leased().await.unwrap().unwrap();
    while stack.pass().await["lap_id"].is_null() {
        pass = moved(reading.step(&pass).await.unwrap());
    }

    let listed = stack.get("/wallet/ledger-passes").await;
    let [open, without] = listed["passes"].as_array().unwrap().as_slice() else {
        panic!("{listed}");
    };
    assert_eq!(without["lap"], Value::Null);
    assert_eq!(without["lapReadSince"], Value::Null);
    assert!(open["lapReadSince"].is_string(), "{open}");
    let lap = &open["lap"];
    assert_eq!(
        json!([
            lap["lapId"],
            lap["reads"],
            lap["topUpsRead"],
            lap["entriesRead"],
            lap["afterTheLedgerWentBack"],
            lap["endedAt"],
            lap["heldBy"],
            lap["givenUpBy"]
        ]),
        json!([1, "TOP_UPS", 0, 0, false, null, null, null]),
        "{lap}"
    );
    for at in ["startedAt", "movedAt"] {
        assert!(lap[at].is_string(), "{at}");
    }
    assert_eq!(lap.as_object().unwrap().len(), 10);

    pass = moved(reading.step(&pass).await.unwrap());
    let half = stack.get("/wallet/ledger-passes").await["passes"][0]["lap"].clone();
    assert_eq!(
        json!([half["reads"], half["topUpsRead"], half["endedAt"]]),
        json!(["ENTRIES", 1, null])
    );
    while let Stepped::Moved(next) = reading.step(&pass).await.unwrap() {
        pass = next;
    }
    let ended = stack.get("/wallet/ledger-passes").await["passes"][0]["lap"].clone();
    assert!(ended["endedAt"].is_string(), "{ended}");
    assert_eq!(ended["entriesRead"], 1);
    assert!(open.get("lapId").is_none());
}

#[tokio::test]
async fn an_entry_that_joins_an_accepted_entry_alone_counts_again() {
    let stack = Stack::start().await;
    let id = stack.held_alone_before_a_page_of_other_entries().await;
    stack.ended().await;
    let finding = stack.only("open").await;
    assert_eq!(finding["kind"], "ENTRY_WITHOUT_A_TOP_UP");
    stack.accepted(&finding).await;
    stack.ended().await;
    assert_eq!(stack.counted().await, [0, 1]);

    stack.posts(&id, &id).await;
    stack.ended().await;
    let joined = stack.only("open").await;
    assert_eq!(joined["findingId"], finding["findingId"]);
    let (now, before) = (
        joined["ledger"].as_str().unwrap(),
        finding["ledger"].as_str().unwrap(),
    );
    assert!(now.starts_with(&format!("{id} ")), "{now}");
    assert!(now.ends_with(&format!("; {before}")), "{now}");
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn an_accepted_entry_alone_stays_accepted_while_a_pass_walks_and_after_one_could_not_ask_about_it()
 {
    let stack = Stack::start().await;
    stack.held_alone_before_a_page_of_other_entries().await;
    stack.ended().await;
    let finding = stack.only("open").await;
    stack.accepted(&finding).await;

    let mut pass = stack.worker.leased().await.unwrap().unwrap();
    let mut steps = 0;
    while pass.phase == Phase::Walking {
        pass = moved(stack.worker.step(&pass).await.unwrap());
        steps += 1;
        assert_eq!(
            stack.only("accepted").await["ledger"],
            finding["ledger"],
            "{steps}"
        );
        assert_eq!(stack.counted().await, [0, 1], "{steps}");
    }
    assert_eq!(steps, 3);
    stack.finished(pass).await;
    assert_eq!(stack.counted().await, [0, 1]);

    let pass = stack.walks(1).await;
    stack.stops_asking_the_ledger(pass).await;
    assert_eq!(stack.counted().await, [0, 1]);

    let pass = stack.walks(2).await;
    assert_eq!(stack.only("accepted").await["lastPassId"], pass.pass_id);
    assert_eq!(stack.counted().await, [0, 1]);
    let (status, withdrawn) = stack.withdraw(&finding).await;
    assert_eq!(
        (status, &withdrawn["state"]),
        (StatusCode::OK, &json!("OPEN"))
    );
    assert_eq!(withdrawn["ledger"], finding["ledger"]);
    stack.accepted(&finding).await;
    stack.finished(pass).await;
    assert_eq!(stack.counted().await, [0, 1]);
    assert_eq!(stack.only("accepted").await["passesSeen"], 3);
}

#[tokio::test]
async fn the_part_a_page_of_the_walk_shows_of_an_accepted_entry_alone_is_not_what_it_shows() {
    let stack = Stack::start().await;
    let id = stack.held_alone_before_a_page_of_other_entries().await;
    stack.ended().await;
    let finding = stack.only("open").await;
    stack.accepted(&finding).await;

    stack.posts(&id, &id).await;
    let pass = stack.walks(1).await;
    let part = stack.only("accepted").await;
    assert_eq!(part["lastPassId"], pass.pass_id);
    assert_eq!(part["ledger"], finding["ledger"]);
    assert_ne!(json!(stack.walking().await), finding["ledger"]);
    stack.stops_asking_the_ledger(pass).await;
    assert_eq!(stack.only("accepted").await["ledger"], finding["ledger"]);
    assert_eq!(stack.counted().await, [0, 1]);

    let pass = stack.walked().await;
    assert_eq!(stack.counted().await, [1, 0]);
    let joined = stack.only("open").await;
    assert_eq!(joined["findingId"], finding["findingId"]);
    let (now, before) = (
        joined["ledger"].as_str().unwrap(),
        finding["ledger"].as_str().unwrap(),
    );
    assert!(now.starts_with(&format!("{id} ")), "{now}");
    assert!(now.ends_with(&format!("; {before}")), "{now}");
    stack.finished(pass).await;
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn an_entry_that_joined_after_the_acceptance_counts_from_the_step_that_asked_about_it_through_the_passes_that_follow()
 {
    let stack = Stack::start().await;
    let id = stack.held_alone_before_a_page_of_other_entries().await;
    stack.ended().await;
    let finding = stack.only("open").await;
    stack.accepted(&finding).await;

    stack.posts(&format!("released:{id}"), &id).await;
    let pass = stack.walks(1).await;
    assert_eq!(stack.counted().await, [0, 1]);
    let pass = moved(stack.worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::Walking);
    assert_eq!(stack.counted().await, [1, 0]);
    let joined = stack.only("open").await;
    assert_ne!(joined["ledger"], finding["ledger"]);
    assert_eq!(joined["lastAction"]["ledger"], finding["ledger"]);
    stack.finished(pass).await;

    let pass = stack.walks(1).await;
    assert_eq!(stack.only("open").await["ledger"], joined["ledger"]);
    assert_eq!(stack.counted().await, [1, 0]);
    refused(
        stack.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CHANGED",
    );
    stack.stops_asking_the_ledger(pass).await;
    assert_eq!(stack.only("open").await["ledger"], joined["ledger"]);
    assert_eq!(stack.counted().await, [1, 0]);

    stack.ended().await;
    let whole = stack.only("open").await;
    assert_eq!(whole["ledger"], joined["ledger"]);
    stack.accepted(&whole).await;
    stack.ended().await;
    assert_eq!(stack.counted().await, [0, 1]);
}

#[tokio::test]
async fn an_entry_that_left_an_accepted_entry_alone_counts_again() {
    let stack = Stack::start().await;
    let id = stack.held_alone_before_a_page_of_other_entries().await;
    stack.posts(&id, &id).await;
    stack.ended().await;
    let finding = stack.only("open").await;
    stack.accepted(&finding).await;

    for table in ["ledger_line", "ledger_entry"] {
        sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE entry_key = $1"
        )))
        .bind(&id)
        .execute(&stack.money.pool)
        .await
        .unwrap();
    }
    let pass = stack.walks(1).await;
    assert_eq!(stack.counted().await, [0, 1]);
    stack.finished(pass).await;
    let left = stack.only("open").await;
    assert_eq!(left["findingId"], finding["findingId"]);
    let (now, before) = (
        left["ledger"].as_str().unwrap(),
        finding["ledger"].as_str().unwrap(),
    );
    assert!(before.ends_with(&format!("; {now}")), "{before} {now}");
    assert_eq!(stack.counted().await, [1, 0]);
}

#[tokio::test]
async fn an_entry_alone_is_not_accepted_before_a_step_asked_the_ledger_for_all_its_entries() {
    let stack = Stack::start().await;
    stack.held_alone_before_a_page_of_other_entries().await;
    let not_shown_whole = async || {
        let part = stack.only("open").await;
        assert!(part["ledger"].is_string(), "{part}");
        refused(
            stack.accept(&part).await,
            StatusCode::CONFLICT,
            "FINDING_NOT_ACCEPTABLE",
        );
    };

    let pass = stack.walks(1).await;
    not_shown_whole().await;
    stack.stops_asking_the_ledger(pass).await;
    not_shown_whole().await;
    let pass = stack.walks(2).await;
    not_shown_whole().await;
    assert_eq!(stack.taken().await, 0);

    let pass = moved(stack.worker.step(&pass).await.unwrap());
    stack.accepted(&stack.only("open").await).await;
    stack.finished(pass).await;
    assert_eq!(stack.counted().await, [0, 1]);
}

const ADDS_THE_CHECK_OF_A_FINDING: i64 = 15;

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

async fn check_of_the_id_of_a_finding(pool: &PgPool) -> (bool, bool) {
    let validated = sqlx::query_scalar(
        "SELECT convalidated FROM pg_constraint \
         WHERE conname = 'top_up_ledger_finding_names_what_an_entry_names'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let refused = sqlx::query(
        "WITH pass AS (INSERT INTO top_up_ledger_pass DEFAULT VALUES RETURNING pass_id) \
         INSERT INTO top_up_ledger_finding \
             (request_id, kind, first_pass_id, last_pass_id, wallet_service, ledger) \
         SELECT repeat('r', 256), 'MISSING', pass_id, pass_id, 'one', 'other' FROM pass",
    )
    .execute(pool)
    .await
    .unwrap_err();
    let refused_by_the_check = refused.as_database_error().unwrap().constraint()
        == Some("top_up_ledger_finding_names_what_an_entry_names");
    (validated, refused_by_the_check)
}

#[tokio::test]
async fn the_check_of_the_id_of_a_finding_holds_for_new_rows_before_a_later_migration_reads_the_old_ones()
 {
    let postgres = Postgres::start().await;
    let pool = on_schema(&postgres, "findings", ADDS_THE_CHECK_OF_A_FINDING).await;
    assert_eq!(check_of_the_id_of_a_finding(&pool).await, (false, true));

    wallet_service::migrations().run(&pool).await.unwrap();

    assert_eq!(check_of_the_id_of_a_finding(&pool).await, (true, true));
    postgres.container.stop().await.unwrap();
}
