mod support;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    consumer::{Handler, Refused},
    flow::{FlowEvents, FlowOutcome, FlowStepEvent, WaitingSteps},
    http_client::Url,
    metrics::Metrics,
};
use money_service::{adapter::facts::EntryPosted, domain::Entry};
use outlast::deadline::{DeadlineWorker, Outcome as Woken};
use outlast::outbox::{Backoff, Dispatcher, DispatcherConfig, Outcome as Sent};
use outlast::saga::{Delivery, Timeouts, deliver};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Postgres, serve};
use time::OffsetDateTime;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        entries::LedgerEntryRecords,
        top_up::{
            Begun, Calls, INBOX_CONSUMER, STEPS_CONSUMER, Stage, StartError, TopUp, TopUpOrder,
            TopUpTiming,
        },
        top_up_reads::read_these,
    },
    domain::top_up_check::{Look, Seen, Standing},
};

const BANK: &str = "jaypay-bank";
const AMOUNT: i64 = 7000;
const ACCOUNT: &str = "1234-5678";

#[derive(Clone, Debug, PartialEq, Eq)]
struct LedgerCall {
    request_id: String,
    step: String,
    body: Value,
    caller: Option<String>,
}

#[derive(Default)]
struct Script {
    invalid_members: HashSet<String>,
    members_asked: usize,
    account_invalid: bool,
    account_refusal: Option<&'static str>,
    charges: VecDeque<Value>,
    charged: usize,
    inquiry: Option<&'static str>,
    inquiry_refusal: Option<&'static str>,
    rollbacks: VecDeque<&'static str>,
    rolled_back: usize,
    ledger: Vec<LedgerCall>,
    claims: Vec<String>,
    claim_answers: VecDeque<(StatusCode, Value)>,
    carried: HashSet<(String, String, Value)>,
    ledger_answers: VecDeque<(StatusCode, Value)>,
    lose_the_next_ledger_answer: bool,
    order: Vec<String>,
    members_without_an_account: HashSet<String>,
    registered_account_fails_with: Option<(StatusCode, Value)>,
    hold_the_next_registered_account: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    registered_accounts_asked: usize,
    uses_of_request_ids: HashMap<String, &'static str>,
    request_ids_unanswered: bool,
    request_ids_asked: Vec<String>,
    hold_the_next_charge: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
}

#[derive(Clone, Default)]
struct World(Arc<Mutex<Script>>);

impl World {
    fn with<T>(&self, change: impl FnOnce(&mut Script) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn ledger(&self) -> Vec<LedgerCall> {
        self.with(|script| script.ledger.clone())
    }

    fn steps_on_the_ledger(&self) -> Vec<(String, Option<String>)> {
        self.ledger()
            .into_iter()
            .map(|call| (call.step, call.body["held"].as_str().map(str::to_owned)))
            .collect()
    }
}

async fn member(State(world): State<World>, Path(member): Path<String>) -> Json<Value> {
    let valid = world.with(|script| {
        script.members_asked += 1;
        !script.invalid_members.contains(&member)
    });
    Json(json!({"membershipId": member, "valid": valid}))
}

async fn info(State(world): State<World>) -> Json<Value> {
    world.with(|script| {
        let valid = !script.account_invalid && script.account_refusal.is_none();
        Json(json!({"valid": valid, "refusalCode": script.account_refusal}))
    })
}

async fn registered_account(State(world): State<World>, Path(member): Path<String>) -> Response {
    let (answer, held) = world.with(|script| {
        script.registered_accounts_asked += 1;
        let answer = if let Some((status, body)) = script.registered_account_fails_with.clone() {
            (status, Json(body)).into_response()
        } else if script.members_without_an_account.contains(&member) {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "BANK_ACCOUNT_NOT_FOUND"})),
            )
                .into_response()
        } else {
            Json(json!({
                "membershipId": member,
                "bankName": BANK,
                "bankAccountNumber": ACCOUNT,
                "valid": true,
            }))
            .into_response()
        };
        (answer, script.hold_the_next_registered_account.take())
    });
    if let Some((answered, released)) = held {
        answered.send(()).unwrap();
        released.await.unwrap();
    }
    answer
}

const DROPS_THE_TABLES_OF_THE_COPY: i64 = 20;
const ADDS_THE_LIST_OF_TOP_UPS: i64 = 3;
fn asked_by_wallet_service(headers: &HeaderMap) {
    assert_eq!(
        headers
            .get("x-jaypay-service")
            .and_then(|value| value.to_str().ok()),
        Some("wallet-service")
    );
}

async fn use_of_a_request_id(
    State(world): State<World>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Response {
    asked_by_wallet_service(&headers);
    world.with(|script| {
        script.request_ids_asked.push(request_id.clone());
        if script.request_ids_unanswered {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let used = script
            .uses_of_request_ids
            .get(&request_id)
            .copied()
            .unwrap_or("NONE");
        Json(json!({"requestId": request_id, "use": used, "problems": []})).into_response()
    })
}

async fn charge(State(world): State<World>, Json(body): Json<Value>) -> Json<Value> {
    if let Some((sent, released)) = world.with(|script| script.hold_the_next_charge.take()) {
        sent.send(()).unwrap();
        released.await.unwrap();
    }
    let mut answer = world.with(|script| {
        script.charged += 1;
        script.order.push("charge".to_owned());
        script
            .charges
            .pop_front()
            .unwrap_or_else(|| json!({"status": 0}))
    });
    answer["rechargeRequestId"] = body["rechargeRequestId"].clone();
    answer["moneyAmount"] = body["moneyAmount"].clone();
    Json(answer)
}

async fn inquire(State(world): State<World>, Json(body): Json<Value>) -> Json<Value> {
    let (outcome, refusal) = world.with(|script| {
        (
            script.inquiry.unwrap_or("NOT_SETTLED"),
            script.inquiry_refusal,
        )
    });
    Json(json!({"requestId": body["requestId"], "outcome": outcome, "refusalCode": refusal}))
}

async fn rollback(State(world): State<World>, Json(body): Json<Value>) -> Json<Value> {
    let outcome = world.with(|script| {
        script.rolled_back += 1;
        script.order.push("rollback".to_owned());
        script.rollbacks.pop_front().unwrap_or("FINISHED")
    });
    Json(json!({"rechargeRequestId": body["rechargeRequestId"], "outcome": outcome}))
}

async fn ledger_step(
    State(world): State<World>,
    Path((request_id, step)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    world.with(|script| {
        if step == "claim" {
            let first = !script.claims.contains(&request_id);
            script.claims.push(request_id.clone());
            if let Some((status, answer)) = script.claim_answers.pop_front() {
                return (status, Json(answer)).into_response();
            }
            return Json(json!({
                "requestId": request_id,
                "membershipId": body["membershipId"],
                "amount": body["amount"],
                "status": "PENDING",
                "answer": if first { "NOW" } else { "BEFORE" },
            }))
            .into_response();
        }
        script.order.push(format!("ledger {step}"));
        script.ledger.push(LedgerCall {
            request_id: request_id.clone(),
            step: step.clone(),
            body: body.clone(),
            caller: headers
                .get("x-jaypay-service")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        });
        if let Some((status, answer)) = script.ledger_answers.pop_front() {
            return (status, Json(answer)).into_response();
        }
        let first = script
            .carried
            .insert((request_id.clone(), step.clone(), body["held"].clone()));
        if std::mem::take(&mut script.lose_the_next_ledger_answer) {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        Json(json!({
            "requestId": request_id,
            "membershipId": body["membershipId"],
            "amount": body["amount"],
            "status": "SUCCEEDED",
            "answer": if first { "NOW" } else { "BEFORE" },
        }))
        .into_response()
    })
}

struct Told {
    waiting: Mutex<WaitingSteps>,
    seen: Mutex<Vec<FlowStepEvent>>,
}

impl Told {
    fn steps_of(&self, flow_id: &str) -> Vec<(String, FlowOutcome, Option<String>)> {
        let mut waiting = self.waiting.lock().unwrap();
        let mut seen = self.seen.lock().unwrap();
        while let Ok((step, _)) = waiting.try_recv() {
            seen.push(step);
        }
        seen.iter()
            .filter(|step| step.flow_id == flow_id)
            .inspect(|step| {
                assert_eq!(
                    (step.flow_type, step.service),
                    ("RECHARGE", "wallet-service")
                );
                assert_eq!(step.amount, Some(AMOUNT));
            })
            .map(|step| {
                (
                    step.step.to_owned(),
                    step.outcome,
                    step.reason.map(str::to_owned),
                )
            })
            .collect()
    }

    fn named(&self, flow_id: &str) -> Vec<String> {
        self.steps_of(flow_id)
            .into_iter()
            .map(|(step, _, _)| step)
            .collect()
    }
}

struct Instance {
    route: String,
    steps: Dispatcher<Calls>,
}

struct Stack {
    postgres: Postgres,
    pool: PgPool,
    world: World,
    settings: Settings,
    flow: FlowEvents,
    told: Told,
    steps: Dispatcher<Calls>,
    deadlines: DeadlineWorker<Timeouts<TopUp>>,
    route: String,
}

fn retries() -> DispatcherConfig {
    let mut config = DispatcherConfig::default();
    config.lease = Duration::from_secs(30);
    config.poll_interval = Duration::from_millis(20);
    config.backoff = Backoff::new(Duration::from_secs(600), Duration::from_secs(600));
    config.concurrency = 1;
    config
}

impl Stack {
    async fn start() -> Self {
        Self::start_with(TopUpTiming::default()).await
    }

    async fn start_with(timing: TopUpTiming) -> Self {
        Self::on_schema(timing, wallet_service::migrations()).await
    }

    async fn on_schema(timing: TopUpTiming, migrations: sqlx::migrate::Migrator) -> Self {
        let postgres = Postgres::start().await;
        let metrics = Metrics::default();
        let database = postgres.database(&metrics).await;
        database.migrate(migrations).await.unwrap();
        let (flow, waiting) = FlowEvents::waiting();
        let world = World::default();
        let membership = serve(
            Router::new()
                .route("/memberships/{membershipId}", get(member))
                .with_state(world.clone()),
        )
        .await;
        let banking = serve(
            Router::new()
                .route("/banking/info", post(info))
                .route("/banking/account/{membershipId}", get(registered_account))
                .route("/banking/firmbanking/recharge", post(charge))
                .route("/banking/firmbanking/inquire", post(inquire))
                .route("/banking/firmbanking/recharge/rollback", post(rollback))
                .with_state(world.clone()),
        )
        .await;
        let money = serve(
            Router::new()
                .route("/ledger/top-ups/{requestId}/{step}", post(ledger_step))
                .route("/ledger/request-ids/{requestId}", get(use_of_a_request_id))
                .with_state(world.clone()),
        )
        .await;
        let settings = Settings {
            membership: Url::parse(&membership).unwrap(),
            banking: Url::parse(&banking).unwrap(),
            money: Url::parse(&money).unwrap(),
            request_timeout: Duration::from_secs(5),
            timing,
            deadline_attempts: 10,
            approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            ledger_pass: wallet_service::adapter::ledger_pass::PassTiming::default(),
        };
        let pool = database.pool().clone();
        let steps =
            wallet_service::top_up_steps(pool.clone(), &settings, flow.clone(), metrics, retries())
                .unwrap();
        let deadlines = wallet_service::top_up_deadlines(pool.clone(), &settings);
        let route = serve(
            wallet_service::serving(Metrics::default(), database, &settings, flow.clone(), None)
                .unwrap()
                .service,
        )
        .await;
        Self {
            postgres,
            pool,
            world,
            settings,
            flow,
            told: Told {
                waiting: Mutex::new(waiting),
                seen: Mutex::default(),
            },
            steps,
            deadlines,
            route,
        }
    }

    async fn another_instance(&self) -> Instance {
        let metrics = Metrics::default();
        let database = self.postgres.database(&metrics).await;
        let steps = wallet_service::top_up_steps(
            database.pool().clone(),
            &self.settings,
            self.flow.clone(),
            metrics.clone(),
            retries(),
        )
        .unwrap();
        let route = serve(
            wallet_service::serving(metrics, database, &self.settings, self.flow.clone(), None)
                .unwrap()
                .service,
        )
        .await;
        Instance { route, steps }
    }

    async fn running_instance(&self) -> String {
        let metrics = Metrics::default();
        let database = self.postgres.database(&metrics).await;
        serve(
            wallet_service::running(metrics, database, &self.settings, self.flow.clone())
                .unwrap()
                .service,
        )
        .await
    }

    async fn ended_within(&self, request_id: &str, within: Duration) -> Value {
        let until = Instant::now() + within;
        loop {
            let (stage, ended) = self.state(request_id).await;
            if ended {
                return stage;
            }
            assert!(
                Instant::now() < until,
                "the top-up {request_id} is still {stage} after {within:?}"
            );
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn start_top_up(&self, request_id: &str, member: &str) {
        assert_eq!(
            self.ordered(order(request_id, member)).await.unwrap(),
            Begun::Started
        );
    }

    async fn ordered(&self, order: TopUpOrder) -> Result<Begun, StartError> {
        let mut transaction = self.pool.begin().await.unwrap();
        let started = TopUp::new(self.settings.timing)
            .start(&mut transaction, order)
            .await;
        match started {
            Ok(begun) => {
                transaction.commit().await.unwrap();
                Ok(begun)
            }
            Err(refusal) => {
                transaction.rollback().await.unwrap();
                Err(refusal)
            }
        }
    }

    async fn stored(&self, request_id: &str) -> (Value, bool) {
        sqlx::query_as::<_, (Value, bool)>(
            "SELECT state, ended_at IS NOT NULL FROM outlast_saga WHERE kind = 'top-up' AND id = $1",
        )
        .bind(request_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn settle(&self) -> Option<Sent> {
        self.settle_by(&self.steps).await
    }

    async fn settle_by(&self, steps: &Dispatcher<Calls>) -> Option<Sent> {
        loop {
            sqlx::query("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
                .execute(&self.pool)
                .await
                .unwrap();
            match steps.run_once().await.unwrap() {
                None => return None,
                Some(Sent::Delivered(_)) => {}
                Some(other) => return Some(other),
            }
        }
    }

    async fn deadline_passes(&self) {
        sqlx::query("UPDATE outlast_deadline SET due_at = now() - interval '1 second'")
            .execute(&self.pool)
            .await
            .unwrap();
        let woken = self.deadlines.run_once().await.unwrap();
        assert!(matches!(woken, Some(Woken::Completed(_))), "{woken:?}");
    }

    async fn state(&self, request_id: &str) -> (Value, bool) {
        sqlx::query_as::<_, (Value, bool)>(
            "SELECT state -> 'stage', ended_at IS NOT NULL FROM outlast_saga WHERE kind = 'top-up' AND id = $1",
        )
        .bind(request_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn refused(&self, other: TopUpOrder, first: &TopUpOrder) {
        match self.ordered(other.clone()).await {
            Err(StartError::RequestIdReused { first: stored }) => {
                assert!(stored.is_the_same_order_as(first), "{stored:?}")
            }
            answer => panic!("{other:?} was not refused: {answer:?}"),
        }
    }

    async fn waiting_messages(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outlast_outbox")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn copied_by_the_release_before(&self, request_id: &str, member: &str, status: &str) {
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at, copied_status) \
             SELECT $1, $2, $3, '2026-12-01T10:00:00Z'::timestamptz + count(*) * interval '1 minute', $4 \
             FROM top_up",
        )
        .bind(request_id)
        .bind(member)
        .bind(AMOUNT)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    fn request_ids_asked(&self) -> usize {
        self.world.with(|script| script.request_ids_asked.len())
    }

    async fn sagas(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outlast_saga")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    fn entries(&self) -> LedgerEntryRecords {
        wallet_service::ledger_entries(self.pool.clone(), &self.settings, self.flow.clone())
    }

    async fn told_by_the_ledger(&self, record: &[u8]) {
        assert_eq!(self.entries().handle(Some(record)).await, Ok(()));
    }

    fn the_ledger_does_not_answer(&self, times: usize) {
        self.world.with(|script| {
            for _ in 0..times {
                script
                    .ledger_answers
                    .push_back((StatusCode::BAD_GATEWAY, json!({})));
            }
        });
    }

    async fn taken(&self) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT message_id FROM outlast_inbox WHERE consumer = $1 ORDER BY received_at",
        )
        .bind(INBOX_CONSUMER)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn handled(&self) -> BTreeMap<String, i64> {
        sqlx::query_as("SELECT consumer, count(*) FROM outlast_inbox GROUP BY consumer")
            .fetch_all(&self.pool)
            .await
            .unwrap()
            .into_iter()
            .collect()
    }

    async fn stop(self) {
        self.postgres.container.stop().await.unwrap();
    }
}

fn posted_entry(entry: &Entry) -> (Uuid, Vec<u8>) {
    let id = Uuid::new_v4();
    let envelope = EntryPosted::of(entry, OffsetDateTime::now_utc())
        .envelope(&id.to_string())
        .unwrap();
    (id, serde_json::to_vec(&envelope).unwrap())
}

fn credited(request_id: &str, member: &str) -> (Uuid, Vec<u8>) {
    posted_entry(&Entry::bank_to_wallet(request_id, member, AMOUNT))
}

fn order(request_id: &str, member: &str) -> TopUpOrder {
    TopUpOrder::new(request_id, member, AMOUNT, BANK, ACCOUNT)
}

fn top_up_body(request_id: &str, member: &str) -> Value {
    json!({
        "requestId": request_id,
        "membershipId": member,
        "amount": AMOUNT,
        "bankName": BANK,
        "bankAccountNumber": ACCOUNT,
    })
}

async fn posted(route: &str, body: &Value) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("{route}/wallet/top-ups"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

fn answered(body: &Value) -> (&str, &str, i64, &str) {
    (
        body["requestId"].as_str().unwrap_or_default(),
        body["membershipId"].as_str().unwrap_or_default(),
        body["amount"].as_i64().unwrap_or_default(),
        body["status"].as_str().unwrap_or_default(),
    )
}

fn other_orders(request_id: &str, member: &str) -> [TopUpOrder; 4] {
    [
        order(request_id, &new_member()),
        TopUpOrder::new(request_id, member, AMOUNT + 1, BANK, ACCOUNT),
        TopUpOrder::new(request_id, member, AMOUNT, "other-bank", ACCOUNT),
        TopUpOrder::new(request_id, member, AMOUNT, BANK, "9999-0000"),
    ]
}

fn new_request_id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn new_member() -> String {
    (Uuid::new_v4().as_u128() % 900_000_000_000 + 100_000_000_000).to_string()
}

fn step(name: &str) -> (String, Option<String>) {
    (name.to_owned(), None)
}

fn held(name: &str, held: &str) -> (String, Option<String>) {
    (name.to_owned(), Some(held.to_owned()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_the_bank_charged_is_credited_on_the_ledger_under_its_request_id_by_wallet_service()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.ledger(),
        [LedgerCall {
            request_id: request_id.clone(),
            step: "credit".to_owned(),
            body: json!({"membershipId": member, "amount": AMOUNT}),
            caller: Some("wallet-service".to_owned()),
        }]
    );
    assert_eq!(stack.world.with(|script| script.charged), 1);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.waiting_messages().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_membership_service_does_not_confirm_voids_the_top_up_and_charges_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.invalid_members.insert(member.clone());
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert_eq!(
        stack.state(&request_id).await,
        (json!({"Failed": "MemberNotConfirmed"}), true)
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_the_bank_does_not_confirm_and_a_refused_charge_void_the_top_up() {
    let stack = Stack::start().await;
    let (first, second, member) = (new_request_id(), new_request_id(), new_member());
    stack.world.with(|script| script.account_invalid = true);
    stack.start_top_up(&first, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.world.with(|script| {
        script.account_invalid = false;
        script.charges.push_back(json!({"status": 1}));
    });
    stack.start_top_up(&second, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [step("void"), step("void")]
    );
    assert_eq!(
        stack.state(&first).await,
        (json!({"Failed": "BankAccountNotConfirmed"}), true)
    );
    assert_eq!(
        stack.state(&second).await,
        (json!({"Failed": "ChargeRefused"}), true)
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_refused_although_the_money_moved_is_held_for_a_review() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script
            .charges
            .push_back(json!({"status": 0, "bankDecision": "REFUSED", "moneyMoved": true}))
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [held("hold", "REFUSED_CHARGE")]
    );
    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"ReviewNeeded": {"attempts": 0, "reason": "ChargeRefusedButMoved"}}),
            true
        )
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unconfirmed_charge_that_stays_unsettled_is_voided_before_the_bank_is_asked_to_roll_it_back()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .world
        .with(|script| script.charges.push_back(json!({"status": 2})));

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&request_id).await, (json!("Charging"), false));
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    assert_eq!(
        stack.world.with(|script| script.order.clone()),
        ["charge", "ledger void", "rollback"]
    );
    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_does_not_confirm_is_held_in_suspense_and_released_once_the_bank_confirms_it()
 {
    let stack = Stack::start_with(TopUpTiming {
        rollback_attempts: 1,
        asks: 2,
        ..TopUpTiming::default()
    })
    .await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 2}));
        script.rollbacks.push_back("UNCONFIRMED");
        script.rollbacks.push_back("UNCONFIRMED");
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    assert_eq!(
        stack.state(&request_id).await.0["Asking"]["asked"],
        json!(0)
    );
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [
            step("void"),
            held("hold", "REFUND_UNCONFIRMED"),
            held("release", "REFUND_UNCONFIRMED")
        ]
    );
    assert_eq!(stack.world.with(|script| script.rolled_back), 3);
    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_refuses_holds_the_money_and_leaves_the_top_up_for_a_review() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 2}));
        script.rollbacks.push_back("REFUSED");
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [step("void"), held("hold", "REFUND_UNCONFIRMED")]
    );
    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"ReviewNeeded": {"attempts": 1, "reason": "RefundRefused"}}),
            true
        )
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_whose_answer_the_ledger_lost_is_sent_again_under_the_same_request_id() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .world
        .with(|script| script.lose_the_next_ledger_answer = true);

    stack.start_top_up(&request_id, &member).await;
    assert!(matches!(
        stack.settle().await,
        Some(Sent::Retrying { attempt: 1, .. })
    ));
    assert_eq!(stack.settle().await, None);

    let calls = stack.world.ledger();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0], calls[1]);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_the_ledger_cannot_post_stops_trying_and_leaves_the_top_up_with_the_reason() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.ledger_answers.push_back((
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "ENTRY_NOT_POSTABLE", "entryKey": "recharge", "reason": "NOT_BALANCED"}),
        ))
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"LedgerRefused": {"step": "Credit", "error": "ENTRY_NOT_POSTABLE"}}),
            true
        )
    );
    assert_eq!(stack.waiting_messages().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_the_ledger_refuses_ends_the_top_up_with_the_refusal() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.ledger_answers.push_back((
            StatusCode::CONFLICT,
            json!({"error": "TOP_UP_OPENED_ELSEWHERE"}),
        ))
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"LedgerRefused": {"step": "Credit", "error": "TOP_UP_OPENED_ELSEWHERE"}}),
            true
        )
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_money_service_holds_on_the_ledger_is_charged_once_and_never_rolled_back_by_wallet_service()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.ledger_answers.push_back((
            StatusCode::CONFLICT,
            json!({"error": "TOP_UP_OPENED_ELSEWHERE"}),
        ))
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    sqlx::query("UPDATE outlast_deadline SET due_at = now() - interval '1 second'")
        .execute(&stack.pool)
        .await
        .unwrap();
    while stack.deadlines.run_once().await.unwrap().is_some() {}
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"LedgerRefused": {"step": "Credit", "error": "TOP_UP_OPENED_ELSEWHERE"}}),
            true
        )
    );
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    assert_eq!(
        stack
            .world
            .with(|script| (script.charged, script.rolled_back)),
        (1, 0)
    );
    assert_eq!(stack.waiting_messages().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_started_twice_runs_once() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());

    stack.start_top_up(&request_id, &member).await;
    let mut traced = order(&request_id, &member);
    traced
        .trace
        .insert("traceparent".to_owned(), "another-request".to_owned());
    assert!(matches!(
        stack.ordered(traced.clone()).await,
        Ok(Begun::Repeated(first))
            if first.stage == Stage::CheckingMembership && first.order == order(&request_id, &member)
    ));
    assert_eq!(stack.waiting_messages().await, 1);
    assert_eq!(stack.settle().await, None);
    let ended = stack.stored(&request_id).await;
    assert!(matches!(
        stack.ordered(traced).await,
        Ok(Begun::Repeated(first)) if first.stage == Stage::Recharged
    ));

    assert_eq!(stack.stored(&request_id).await, ended);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(stack.world.with(|script| script.members_asked), 1);
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_reused_for_another_order_while_the_top_up_runs_is_refused_and_the_first_order_goes_on()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.start_top_up(&request_id, &member).await;
    let first = stack.stored(&request_id).await;

    for other in other_orders(&request_id, &member) {
        stack.refused(other, &order(&request_id, &member)).await;
    }

    assert_eq!(stack.stored(&request_id).await, first);
    assert_eq!(stack.waiting_messages().await, 1);
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.world.with(|script| script.members_asked), 1);
    assert_eq!(
        stack.world.ledger(),
        [LedgerCall {
            request_id: request_id.clone(),
            step: "credit".to_owned(),
            body: json!({"membershipId": member, "amount": AMOUNT}),
            caller: Some("wallet-service".to_owned()),
        }]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_reused_for_another_order_after_the_top_up_ended_is_refused() {
    let stack = Stack::start().await;
    let (recharged, failed, member) = (new_request_id(), new_request_id(), new_member());
    stack.start_top_up(&recharged, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.world.with(|script| script.account_invalid = true);
    stack.start_top_up(&failed, &member).await;
    assert_eq!(stack.settle().await, None);
    let ended = [stack.stored(&recharged).await, stack.stored(&failed).await];
    let calls = stack.world.ledger();

    for request_id in [&recharged, &failed] {
        for other in other_orders(request_id, &member) {
            stack.refused(other, &order(request_id, &member)).await;
        }
    }

    assert_eq!(
        [stack.stored(&recharged).await, stack.stored(&failed).await,],
        ended
    );
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(stack.world.ledger(), calls);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_starts_a_top_up_the_workers_credit_and_tells_each_step_of_it() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());

    let (status, started) = posted(&stack.route, &top_up_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(
        answered(&started),
        (request_id.as_str(), member.as_str(), AMOUNT, "PENDING")
    );
    assert_eq!(stack.settle().await, None);

    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    assert_eq!(
        stack.told.steps_of(&request_id),
        [
            (
                "RECHARGE_REQUESTED".to_owned(),
                FlowOutcome::Succeeded,
                None
            ),
            (
                "MEMBERSHIP_CHECKED".to_owned(),
                FlowOutcome::Succeeded,
                None
            ),
            (
                "BANK_ACCOUNT_CHECKED".to_owned(),
                FlowOutcome::Succeeded,
                None
            ),
            ("BANK_CHARGED".to_owned(), FlowOutcome::Succeeded, None),
            ("WALLET_INCREASED".to_owned(), FlowOutcome::Succeeded, None),
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_request_answers_the_first_top_up_as_it_stands_and_starts_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = top_up_body(&request_id, &member);
    posted(&stack.route, &body).await;

    let (status, running) = posted(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{running}");
    assert_eq!(answered(&running).3, "PENDING");
    assert_eq!(stack.waiting_messages().await, 1);
    assert_eq!(stack.settle().await, None);
    let ended = stack.stored(&request_id).await;
    let (status, credited) = posted(&stack.route, &body).await;

    assert_eq!(status, StatusCode::OK, "{credited}");
    assert_eq!(
        answered(&credited),
        (request_id.as_str(), member.as_str(), AMOUNT, "SUCCEEDED")
    );
    assert_eq!(stack.stored(&request_id).await, ended);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(stack.world.with(|script| script.charged), 1);
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    assert_eq!(
        stack
            .told
            .named(&request_id)
            .iter()
            .filter(|step| *step == "RECHARGE_REQUESTED")
            .count(),
        1
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_refuses_a_request_id_reused_for_another_order_with_409_and_changes_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    posted(&stack.route, &top_up_body(&request_id, &member)).await;
    let first = stack.stored(&request_id).await;

    for (field, value) in [
        ("membershipId", json!(new_member())),
        ("amount", json!(AMOUNT + 1)),
        ("bankName", json!("other-bank")),
        ("bankAccountNumber", json!("9999-0000")),
    ] {
        let mut other = top_up_body(&request_id, &member);
        other[field] = value;
        let (status, refused) = posted(&stack.route, &other).await;
        assert_eq!(status, StatusCode::CONFLICT, "{field}: {refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED", "{refused}");
    }

    assert_eq!(stack.stored(&request_id).await, first);
    assert_eq!(stack.waiting_messages().await, 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_that_fails_tells_why_and_a_repeat_answers_it_failed() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.invalid_members.insert(member.clone());
    });
    let body = top_up_body(&request_id, &member);

    posted(&stack.route, &body).await;
    assert_eq!(stack.settle().await, None);
    let (status, failed) = posted(&stack.route, &body).await;

    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(answered(&failed).3, "FAILED");
    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    assert_eq!(
        stack.told.steps_of(&request_id)[1..],
        [
            (
                "MEMBERSHIP_CHECKED".to_owned(),
                FlowOutcome::Failed,
                Some("The member does not exist or is not valid".to_owned())
            ),
            (
                "RECHARGE_FAILED".to_owned(),
                FlowOutcome::Failed,
                Some("membership-service did not confirm the member".to_owned())
            ),
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_given_up_tells_the_recharge_failed_once_even_when_the_ledger_answers_the_void_again()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 2}));
        script.lose_the_next_ledger_answer = true;
    });

    posted(&stack.route, &top_up_body(&request_id, &member)).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert!(matches!(
        stack.settle().await,
        Some(Sent::Retrying { attempt: 1, .. })
    ));
    assert_eq!(stack.settle().await, None);

    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    let failed: Vec<_> = stack
        .told
        .steps_of(&request_id)
        .into_iter()
        .filter(|(step, _, _)| step == "RECHARGE_FAILED")
        .collect();
    assert_eq!(
        failed,
        [(
            "RECHARGE_FAILED".to_owned(),
            FlowOutcome::Failed,
            Some("The recharge did not finish before its deadline".to_owned())
        )]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_refuses_an_order_it_cannot_take_and_starts_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());

    for (field, value, error) in [
        ("requestId", json!("not well formed!"), "INVALID_REQUEST_ID"),
        ("requestId", json!("x".repeat(49)), "INVALID_REQUEST_ID"),
        ("membershipId", json!("12a"), "INVALID_MEMBERSHIP_ID"),
        ("membershipId", json!("007"), "INVALID_MEMBERSHIP_ID"),
        ("amount", json!(0), "INVALID_AMOUNT"),
        ("amount", json!(10_000_001), "INVALID_AMOUNT"),
        ("bankName", json!(" "), "INVALID_BANK_ACCOUNT"),
        ("bankAccountNumber", Value::Null, "INVALID_BANK_ACCOUNT"),
    ] {
        let mut body = top_up_body(&request_id, &member);
        body[field] = value;
        let (status, refused) = posted(&stack.route, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {refused}");
        assert_eq!(refused["error"], error, "{field}: {refused}");
    }

    assert_eq!(stack.waiting_messages().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_take_the_same_top_up_at_once_charge_and_credit_it_once() {
    let stack = Stack::start().await;
    let other = stack.another_instance().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = top_up_body(&request_id, &member);

    let answers = tokio::join!(
        posted(&stack.route, &body),
        posted(&other.route, &body),
        posted(&stack.route, &body),
        posted(&other.route, &body),
    );
    for (status, answer) in [answers.0, answers.1, answers.2, answers.3] {
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answered(&answer).0, request_id);
    }
    loop {
        let (one, two) = tokio::join!(stack.settle(), stack.settle_by(&other.steps));
        assert_eq!((one, two), (None, None));
        if stack.waiting_messages().await == 0 {
            break;
        }
    }

    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(
        stack
            .world
            .with(|script| (script.members_asked, script.charged)),
        (1, 1)
    );
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    let told = stack.told.named(&request_id);
    for once in ["RECHARGE_REQUESTED", "BANK_CHARGED", "WALLET_INCREASED"] {
        assert_eq!(
            told.iter().filter(|step| *step == once).count(),
            1,
            "{told:?}"
        );
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_answer_that_comes_after_another_instance_took_the_step_over_moves_the_top_up_once()
 {
    let stack = Stack::start().await;
    let other = stack.another_instance().await;
    let (request_id, member) = (new_request_id(), new_member());
    let (sent, charge_sent) = oneshot::channel();
    let (release, released) = oneshot::channel();
    stack
        .world
        .with(|script| script.hold_the_next_charge = Some((sent, released)));
    stack.start_top_up(&request_id, &member).await;

    let (late, taken_over) = tokio::join!(stack.settle(), async {
        charge_sent.await.unwrap();
        sqlx::query("UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'")
            .execute(&stack.pool)
            .await
            .unwrap();
        let taken_over = other.steps.run_once().await.unwrap();
        release.send(()).unwrap();
        taken_over
    });

    assert!(
        matches!(taken_over, Some(Sent::Delivered(_))),
        "{taken_over:?}"
    );
    assert!(matches!(late, Some(Sent::Fenced(_))), "{late:?}");
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.world.with(|script| script.charged), 2);
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    let told = stack.told.named(&request_id);
    for once in ["BANK_CHARGED", "WALLET_INCREASED"] {
        assert_eq!(
            told.iter().filter(|step| *step == once).count(),
            1,
            "{told:?}"
        );
    }
    assert_eq!(stack.waiting_messages().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_workers_of_two_running_instances_carry_a_top_up_to_its_end_once() {
    let stack = Stack::start().await;
    let (one, two) = (
        stack.running_instance().await,
        stack.running_instance().await,
    );
    let (first, second, member) = (new_request_id(), new_request_id(), new_member());

    let body = top_up_body(&first, &member);
    let (answered_one, answered_two) = tokio::join!(posted(&one, &body), posted(&two, &body));
    assert_eq!(answered_one.0, StatusCode::OK, "{}", answered_one.1);
    assert_eq!(answered_two.0, StatusCode::OK, "{}", answered_two.1);
    posted(&two, &top_up_body(&second, &member)).await;

    for request_id in [&first, &second] {
        assert_eq!(
            stack
                .ended_within(request_id, Duration::from_secs(30))
                .await,
            json!("Recharged")
        );
    }
    assert_eq!(stack.world.with(|script| script.charged), 2);
    let credited: Vec<_> = stack
        .world
        .ledger()
        .into_iter()
        .map(|call| (call.request_id, call.step))
        .collect();
    assert_eq!(credited.len(), 2, "{credited:?}");
    assert!(credited.contains(&(first.clone(), "credit".to_owned())));
    assert!(credited.contains(&(second.clone(), "credit".to_owned())));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_longest_request_id_the_route_takes_is_one_the_bank_charges_and_refunds() {
    let stack = Stack::start().await;
    let (request_id, member) = ("x".repeat(48), new_member());

    let (status, started) = posted(&stack.route, &top_up_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let (status, refused) = posted(&stack.route, &top_up_body(&"y".repeat(49), &member)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_REQUEST_ID", "{refused}");

    assert_eq!(
        format!("recharge-{request_id}-refund").len(),
        jaypay_common::bank_ids::LONGEST_REQUEST_ID
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_comes_after_its_stage_ended_tells_no_step() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    posted(&stack.route, &top_up_body(&request_id, &member)).await;
    sqlx::query("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
        .execute(&stack.pool)
        .await
        .unwrap();
    assert!(matches!(
        stack.steps.run_once().await.unwrap(),
        Some(Sent::Delivered(_))
    ));
    assert_eq!(
        stack.state(&request_id).await,
        (json!("CheckingAccount"), false)
    );

    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.state(&request_id).await,
        (json!({"Failed": "DeadlinePassed"}), true)
    );
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert_eq!(
        stack.told.named(&request_id),
        [
            "RECHARGE_REQUESTED",
            "MEMBERSHIP_CHECKED",
            "RECHARGE_FAILED"
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_instance_counts_the_deadlines_that_gave_up_and_the_steps_that_wait() {
    let stack = Stack::start().await;
    stack.start_top_up(&new_request_id(), &new_member()).await;
    sqlx::query("UPDATE outlast_deadline SET failed_at = now()")
        .execute(&stack.pool)
        .await
        .unwrap();
    let metrics = Metrics::default();
    let database = stack.postgres.database(&metrics).await;
    let _running = wallet_service::running(
        metrics.clone(),
        database,
        &stack.settings,
        stack.flow.clone(),
    )
    .unwrap();

    let until = Instant::now() + Duration::from_secs(10);
    let text = loop {
        let text = metrics.encode();
        if text
            .lines()
            .any(|line| line == "jaypay_deadlines_failed 1.0")
            || Instant::now() > until
        {
            break text;
        }
        sleep(Duration::from_millis(50)).await;
    };

    for series in [
        "jaypay_deadlines_failed 1.0",
        "jaypay_deadline_oldest_overdue_seconds 0.0",
    ] {
        assert!(
            text.lines().any(|line| line == series),
            "{series} in {text}"
        );
    }
    for name in [
        "jaypay_outbox_messages ",
        "jaypay_outbox_oldest_message_age_seconds ",
        "jaypay_kafka_parked_records ",
    ] {
        assert!(
            text.lines().any(|line| line.starts_with(name)),
            "{name} in {text}"
        );
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_credit_the_ledger_posted_ends_the_top_up_as_recharged_when_its_answer_was_lost() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    assert!(matches!(
        stack.settle().await,
        Some(Sent::Retrying { attempt: 1, .. })
    ));
    assert_eq!(stack.state(&request_id).await, (json!("Crediting"), false));

    let (event_id, record) = credited(&request_id, &member);
    stack.told_by_the_ledger(&record).await;

    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.taken().await, [event_id]);
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(
        stack.told.named(&request_id),
        [
            "MEMBERSHIP_CHECKED",
            "BANK_ACCOUNT_CHECKED",
            "BANK_CHARGED",
            "WALLET_INCREASED"
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_fact_received_twice_and_at_once_moves_the_top_up_once() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    stack.settle().await;
    let (event_id, record) = credited(&request_id, &member);
    let (one, other) = (stack.entries(), stack.entries());

    let (first, second) = tokio::join!(one.handle(Some(&record)), other.handle(Some(&record)));
    stack.told_by_the_ledger(&record).await;

    assert_eq!((first, second), (Ok(()), Ok(())));
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.taken().await, [event_id]);
    assert_eq!(
        stack
            .told
            .named(&request_id)
            .iter()
            .filter(|step| *step == "WALLET_INCREASED")
            .count(),
        1
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fact_that_comes_after_the_answer_of_the_ledger_changes_nothing_and_is_kept_as_taken() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    let before = stack.stored(&request_id).await;

    let (event_id, record) = credited(&request_id, &member);
    stack.told_by_the_ledger(&record).await;

    assert_eq!(stack.stored(&request_id).await, before);
    assert_eq!(stack.taken().await, [event_id]);
    assert_eq!(
        stack.told.named(&request_id),
        [
            "MEMBERSHIP_CHECKED",
            "BANK_ACCOUNT_CHECKED",
            "BANK_CHARGED",
            "WALLET_INCREASED"
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_of_other_flows_and_of_another_order_leave_a_top_up_that_waits_for_its_credit() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    stack.settle().await;
    let before = stack.stored(&request_id).await;

    let others = [
        credited(&new_request_id(), &member),
        posted_entry(&Entry::recharge_released(&request_id, AMOUNT)),
        posted_entry(&Entry::recharge_held(&request_id, AMOUNT)),
        posted_entry(&Entry::direct_top_up(&request_id, &member, AMOUNT)),
        posted_entry(&Entry::bank_to_wallet(&request_id, &member, AMOUNT + 1)),
        credited(&request_id, &new_member()),
    ];
    for (_, record) in &others {
        stack.told_by_the_ledger(record).await;
    }

    assert_eq!(stack.stored(&request_id).await, before);
    assert_eq!(stack.state(&request_id).await, (json!("Crediting"), false));
    assert_eq!(
        stack.taken().await.len(),
        others.len(),
        "every entry read is kept as taken"
    );
    assert!(matches!(
        stack.entries().handle(Some(b"not json")).await,
        Err(Refused::Never(_))
    ));
    assert!(
        !stack
            .told
            .named(&request_id)
            .contains(&"WALLET_INCREASED".to_owned())
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_of_a_charge_refused_although_the_money_moved_ends_in_review_by_its_fact() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script
            .charges
            .push_back(json!({"status": 0, "bankDecision": "REFUSED", "moneyMoved": true}))
    });
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    stack.settle().await;

    let (_, record) = posted_entry(&Entry::recharge_held(&request_id, AMOUNT));
    stack.told_by_the_ledger(&record).await;

    assert_eq!(
        stack.state(&request_id).await,
        (
            json!({"ReviewNeeded": {"attempts": 0, "reason": "ChargeRefusedButMoved"}}),
            true
        )
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_and_a_release_of_an_unconfirmed_refund_move_the_top_up_by_their_facts() {
    let stack = Stack::start_with(TopUpTiming {
        rollback_attempts: 1,
        asks: 2,
        ..TopUpTiming::default()
    })
    .await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 2}));
        script.rollbacks.push_back("UNCONFIRMED");
    });
    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    stack.the_ledger_does_not_answer(1);
    stack.settle().await;
    assert_eq!(
        stack.state(&request_id).await,
        (json!("HoldingToAsk"), false)
    );

    let (_, held) = posted_entry(&Entry::recharge_held_by_the_release_before(
        &request_id,
        AMOUNT,
    ));
    stack.told_by_the_ledger(&held).await;
    assert_eq!(
        stack.state(&request_id).await.0["Asking"]["asked"],
        json!(0)
    );
    assert_eq!(stack.settle().await, None);
    assert_eq!(
        stack.state(&request_id).await.0["Asking"]["asked"],
        json!(0)
    );
    stack.deadline_passes().await;
    stack.the_ledger_does_not_answer(1);
    stack.settle().await;
    assert_eq!(stack.state(&request_id).await, (json!("Releasing"), false));

    let (_, released) = posted_entry(&Entry::recharge_released(&request_id, AMOUNT));
    stack.told_by_the_ledger(&released).await;

    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_parked_for_the_entries_of_the_ledger_is_listed_and_taken_again_by_its_route() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    stack.settle().await;
    let (_, record) = credited(&request_id, &member);
    sqlx::query(
        "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
         VALUES ('wallet-service', 'jaypay.ledger.entries', 0, 7, $1, 'The handler asked 8 times to get the record again later', 8)",
    )
    .bind(&record)
    .execute(&stack.pool)
    .await
    .unwrap();
    let client = reqwest::Client::new();

    let listed: Value = client
        .get(format!("{}/wallet/parked-records", stack.route))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let taken = client
        .post(format!(
            "{}/wallet/parked-records/jaypay.ledger.entries/0/7/process-again",
            stack.route
        ))
        .header("x-jaypay-staff", "operator-1")
        .json(&json!({"reasonCode": "SYSTEM_FAULT", "reason": "PostgreSQL was away"}))
        .send()
        .await
        .unwrap();

    assert_eq!(listed["total"], json!(1));
    assert_eq!(listed["nextAfter"], Value::Null);
    assert_eq!(
        listed["records"][0]["topic"],
        json!("jaypay.ledger.entries")
    );
    assert_eq!(taken.status(), StatusCode::OK);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_messages_handled_long_ago_are_forgotten_and_the_recent_ones_kept() {
    let stack = Stack::start().await;
    let request_id = new_request_id();
    stack.start_top_up(&request_id, &new_member()).await;
    let consumers = stack.handled().await.into_keys().collect::<Vec<_>>();
    assert_eq!(consumers, [STEPS_CONSUMER]);
    sqlx::query("DELETE FROM outlast_inbox")
        .execute(&stack.pool)
        .await
        .unwrap();
    for consumer in [INBOX_CONSUMER, STEPS_CONSUMER] {
        for (age, rows) in [("14 days 1 minute", 3), ("13 days 23 hours", 2)] {
            sqlx::query(
                "INSERT INTO outlast_inbox (consumer, message_id, received_at) \
                 SELECT $1, gen_random_uuid(), now() - $2::interval FROM generate_series(1, $3)",
            )
            .bind(consumer)
            .bind(age)
            .bind(rows)
            .execute(&stack.pool)
            .await
            .unwrap();
        }
    }

    let forgotten =
        wallet_service::forget_handled_messages(&stack.pool, wallet_service::KEEP_HANDLED_MESSAGES)
            .await
            .unwrap();

    assert_eq!(forgotten, 6);
    assert_eq!(
        stack.handled().await,
        BTreeMap::from([
            (INBOX_CONSUMER.to_owned(), 2),
            (STEPS_CONSUMER.to_owned(), 2)
        ])
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_comes_again_after_it_was_forgotten_moves_no_top_up() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.start_top_up(&request_id, &member).await;
    stack.settle().await;
    let (event_id, record) = credited(&request_id, &member);
    stack.told_by_the_ledger(&record).await;
    let ended = stack.state(&request_id).await;
    assert_eq!(ended, (json!("Recharged"), true));
    let (charged, steps) = stack
        .world
        .with(|script| (script.charged, script.ledger.len()));
    assert_eq!(charged, 1);
    sqlx::query("UPDATE outlast_inbox SET received_at = received_at - interval '15 days'")
        .execute(&stack.pool)
        .await
        .unwrap();
    wallet_service::forget_handled_messages(&stack.pool, wallet_service::KEEP_HANDLED_MESSAGES)
        .await
        .unwrap();
    assert_eq!(stack.handled().await, BTreeMap::new());

    stack.told_by_the_ledger(&record).await;
    let again = stack.ordered(order(&request_id, &member)).await.unwrap();
    assert!(matches!(again, Begun::Repeated(_)));
    stack.settle().await;

    assert_eq!(stack.taken().await, [event_id]);
    assert_eq!(stack.state(&request_id).await, ended);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(
        stack
            .world
            .with(|script| (script.charged, script.ledger.len())),
        (charged, steps)
    );
    stack.stop().await;
}

fn change_body(request_id: &str, member: &str) -> Value {
    json!({"requestId": request_id, "targetMembershipId": member, "amount": AMOUNT})
}

async fn asked_as(
    route: &str,
    body: &Value,
    headers: &[(&'static str, &str)],
) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new()
        .post(format!("{route}/money/increase-eda"))
        .header("content-type", "application/json")
        .body(body.to_string());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

async fn asked(route: &str, body: &Value) -> (StatusCode, Value) {
    asked_as(route, body, &[]).await
}

fn change(request_id: &str, status: u8) -> Value {
    json!({
        "moneyChangingRequestId": request_id,
        "moneyChangingType": 1,
        "moneyChangingResultStatus": status,
        "amount": AMOUNT,
    })
}

async fn listed_as(
    route: &str,
    member: &str,
    query: &str,
    headers: &[(&'static str, &str)],
) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new().get(format!("{route}/money/top-ups/{member}{query}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

async fn listed(route: &str, member: &str, query: &str) -> Value {
    let (status, list) = listed_as(route, member, query, &[]).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list
}

fn no_top_ups() -> Value {
    json!({ "topUps": [], "nextBefore": null })
}

fn ids_and_statuses(list: &Value) -> Vec<(String, String)> {
    list["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| {
            (
                top_up["requestId"].as_str().unwrap().to_owned(),
                top_up["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_customers_use_charges_the_registered_account_and_answers_as_money_service_did() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = change_body(&request_id, &member);

    let (status, started) = asked(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started, change(&request_id, 0));
    assert_eq!(stack.settle().await, None);
    let (status, repeated) = asked(&stack.route, &body).await;

    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 1));
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    let (stored, _) = stack.stored(&request_id).await;
    assert_eq!(
        (
            &stored["order"]["bank_name"],
            &stored["order"]["bank_account"]
        ),
        (&json!(BANK), &json!(ACCOUNT))
    );
    assert_eq!(stack.world.steps_on_the_ledger(), [step("credit")]);
    assert_eq!(stack.world.with(|script| script.charged), 1);
    assert_eq!(
        stack.told.named(&request_id),
        [
            "RECHARGE_REQUESTED",
            "MEMBERSHIP_CHECKED",
            "BANK_ACCOUNT_CHECKED",
            "BANK_CHARGED",
            "WALLET_INCREASED"
        ]
    );
    let list = listed(&stack.route, &member, "").await;
    assert_eq!(
        ids_and_statuses(&list),
        [(request_id.clone(), "SUCCEEDED".to_owned())]
    );
    assert_eq!(list["topUps"][0]["amount"], AMOUNT);
    assert!(
        OffsetDateTime::parse(
            list["topUps"][0]["requestedAt"].as_str().unwrap(),
            &time::format_description::well_known::Rfc3339
        )
        .is_ok(),
        "{list}"
    );
    stack.stop().await;
}

async fn nothing_is_stored(stack: &Stack, request_id: &str, member: &str) {
    let stored: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM top_up) + (SELECT count(*) FROM top_up_ledger_to_compare) \
         + (SELECT count(*) FROM outlast_saga) + (SELECT count(*) FROM outlast_outbox)",
    )
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(stored, 0);
    assert_eq!(stack.world.ledger(), []);
    assert_eq!(listed(&stack.route, member, "").await, no_top_ups());
    assert!(stack.told.named(request_id).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_without_a_registered_account_is_refused_and_the_same_request_starts_once_one_is_registered()
 {
    let stack = Stack::start().await;
    let other = stack.another_instance().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.members_without_an_account.insert(member.clone());
    });
    let body = change_body(&request_id, &member);

    for route in [&stack.route, &other.route, &stack.route] {
        let (status, refused) = asked(route, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "BANK_ACCOUNT_NOT_REGISTERED");
    }
    assert_eq!(stack.settle().await, None);
    nothing_is_stored(&stack, &request_id, &member).await;

    stack.world.with(|script| {
        script.members_without_an_account.remove(&member);
    });
    let (first, second) = tokio::join!(asked(&stack.route, &body), asked(&other.route, &body));
    assert_eq!(first, (StatusCode::OK, change(&request_id, 0)));
    assert_eq!(second, (StatusCode::OK, change(&request_id, 0)));
    assert_eq!(stack.sagas().await, 1);
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    assert_eq!(stack.world.with(|script| script.charged), 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_top_up_keeps_its_answers_when_the_member_has_no_registered_account_any_more() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = change_body(&request_id, &member);
    let (_, started) = asked(&stack.route, &body).await;
    assert_eq!(started, change(&request_id, 0));
    stack.world.with(|script| {
        script.members_without_an_account.insert(member.clone());
    });

    assert_eq!(
        asked(&stack.route, &body).await,
        (StatusCode::OK, change(&request_id, 0))
    );
    assert_eq!(stack.settle().await, None);
    assert_eq!(
        asked(&stack.route, &body).await,
        (StatusCode::OK, change(&request_id, 1))
    );
    let mut another_amount = body.clone();
    another_amount["amount"] = json!(AMOUNT + 1);
    for reused in [another_amount, change_body(&request_id, &new_member())] {
        let (status, refused) = asked(&stack.route, &reused).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    }
    assert_eq!(
        stack.world.with(|script| script.registered_accounts_asked),
        1
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_read_no_account_answers_the_top_up_another_instance_started_meanwhile() {
    let stack = Stack::start().await;
    let other = stack.another_instance().await;
    let (request_id, member) = (new_request_id(), new_member());
    let (answered, account_read) = oneshot::channel();
    let (release, released) = oneshot::channel();
    stack.world.with(|script| {
        script.members_without_an_account.insert(member.clone());
        script.hold_the_next_registered_account = Some((answered, released));
    });
    let body = change_body(&request_id, &member);
    let (route, sent) = (stack.route.clone(), body.clone());
    let early = tokio::spawn(async move { asked(&route, &sent).await });
    account_read.await.unwrap();
    stack.world.with(|script| {
        script.members_without_an_account.remove(&member);
    });

    let late = asked(&other.route, &body).await;
    release.send(()).unwrap();

    assert_eq!(late, (StatusCode::OK, change(&request_id, 0)));
    assert_eq!(
        early.await.unwrap(),
        (StatusCode::OK, change(&request_id, 0))
    );
    assert_eq!(stack.sagas().await, 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_say_there_is_no_account_starts_nothing_and_the_same_request_starts_it_later()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = change_body(&request_id, &member);

    for unanswered in [
        (StatusCode::BAD_GATEWAY, json!({})),
        (StatusCode::NOT_FOUND, json!({})),
        (StatusCode::NOT_FOUND, json!({"error": "Not Found"})),
    ] {
        stack
            .world
            .with(|script| script.registered_account_fails_with = Some(unanswered.clone()));
        let (status, refused) = asked(&stack.route, &body).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{unanswered:?} {refused}"
        );
        assert_eq!(refused["error"], "REGISTERED_ACCOUNT_NOT_CONFIRMED");
    }
    nothing_is_stored(&stack, &request_id, &member).await;

    stack
        .world
        .with(|script| script.registered_account_fails_with = None);
    let (status, started) = asked(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(stack.sagas().await, 1);
    stack.stop().await;
}

async fn started_without_an_account_by_0_22_0_and_upgraded(
    stack: &Stack,
    request_id: &str,
    member: &str,
) {
    let order = json!({
        "request_id": request_id,
        "member": member,
        "amount": AMOUNT,
        "bank_name": "",
        "bank_account": "",
        "trace": {},
    });
    sqlx::query("INSERT INTO top_up (request_id, membership_id, amount) VALUES ($1, $2, $3)")
        .bind(request_id)
        .bind(member)
        .bind(AMOUNT)
        .execute(&stack.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version) VALUES ('top-up', $1, $2, 1)")
        .bind(request_id)
        .bind(json!({"order": order, "stage": {"Voiding": "BankAccountNotConfirmed"}}))
        .execute(&stack.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES ($1, $2, 'ledger-step', $3)",
    )
    .bind(Uuid::new_v4())
    .bind(request_id)
    .bind(json!({"order": order, "step": "Void", "failure": "BankAccountNotConfirmed"}))
    .execute(&stack.pool)
    .await
    .unwrap();
}

async fn status_and_refusal(stack: &Stack, request_id: &str, member: &str) -> (String, Value) {
    let list = listed(&stack.route, member, "").await;
    let top_up = list["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|top_up| top_up["requestId"] == request_id)
        .unwrap();
    assert!(
        top_up.as_object().unwrap().contains_key("refusalCode"),
        "{top_up}"
    );
    (
        top_up["status"].as_str().unwrap().to_owned(),
        top_up["refusalCode"].clone(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_top_up_keeps_the_code_the_bank_refused_it_with_and_the_list_answers_it() {
    let stack = Stack::start().await;
    let member = new_member();
    let codes = [
        ("NO_SUCH_ACCOUNT", "NO_SUCH_ACCOUNT"),
        ("ACCOUNT_SUSPENDED", "ACCOUNT_SUSPENDED"),
        ("LIMIT_EXCEEDED", "LIMIT_EXCEEDED"),
        ("HOLDER_MISMATCH", "HOLDER_MISMATCH"),
        ("COMPANY_ACCOUNT", "COMPANY_ACCOUNT"),
        ("BANK_ERROR", "BANK_ERROR"),
        ("OTHER", "OTHER"),
        ("A_CODE_OF_A_LATER_RELEASE", "OTHER"),
    ];
    for (told, kept) in codes {
        let at_the_check = new_request_id();
        stack
            .world
            .with(|script| script.account_refusal = Some(told));
        stack.start_top_up(&at_the_check, &member).await;
        assert_eq!(
            status_and_refusal(&stack, &at_the_check, &member).await,
            ("PENDING".to_owned(), Value::Null)
        );
        assert_eq!(stack.settle().await, None);
        let at_the_charge = new_request_id();
        stack.world.with(|script| {
            script.account_refusal = None;
            script.charges.push_back(json!({
                "status": 1,
                "bankDecision": "REFUSED",
                "moneyMoved": false,
                "refusalCode": told,
                "refusalMessage": "In the words of the bank",
            }));
        });
        stack.start_top_up(&at_the_charge, &member).await;
        assert_eq!(stack.settle().await, None);

        for (request_id, failure) in [
            (&at_the_check, "BankAccountNotConfirmed"),
            (&at_the_charge, "ChargeRefused"),
        ] {
            assert_eq!(
                stack.state(request_id).await,
                (json!({"Failed": failure}), true),
                "{told}"
            );
            assert_eq!(
                status_and_refusal(&stack, request_id, &member).await,
                ("FAILED".to_owned(), json!(kept)),
                "{told} {failure}"
            );
        }
    }
    assert!(
        stack
            .world
            .steps_on_the_ledger()
            .iter()
            .all(|taken| *taken == step("void"))
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_the_bank_told_only_when_asked_again_is_kept_until_the_top_up_is_rolled_back() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 2}));
        script.inquiry = Some("REFUSED");
        script.inquiry_refusal = Some("LIMIT_EXCEEDED");
    });

    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.with(|script| script.order.clone()),
        ["charge", "ledger void", "rollback"]
    );
    assert_eq!(stack.state(&request_id).await, (json!("RolledBack"), true));
    assert_eq!(
        status_and_refusal(&stack, &request_id, &member).await,
        ("FAILED".to_owned(), json!("LIMIT_EXCEEDED"))
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_although_the_money_moved_keeps_its_code_whoever_told_it() {
    let stack = Stack::start().await;
    let (at_the_charge, when_asked, member) = (new_request_id(), new_request_id(), new_member());
    stack.world.with(|script| {
        script.charges.push_back(json!({
            "status": 0,
            "bankDecision": "REFUSED",
            "moneyMoved": true,
            "refusalCode": "HOLDER_MISMATCH",
        }));
        script.charges.push_back(json!({"status": 2}));
        script.inquiry = Some("REFUSED_BUT_MOVED");
        script.inquiry_refusal = Some("HOLDER_MISMATCH");
    });

    stack.start_top_up(&at_the_charge, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.start_top_up(&when_asked, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);

    for request_id in [&at_the_charge, &when_asked] {
        assert_eq!(
            status_and_refusal(&stack, request_id, &member).await,
            (
                "CHARGE_REFUSED_BUT_MOVED".to_owned(),
                json!("HOLDER_MISMATCH")
            )
        );
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_without_a_code_of_the_bank_is_listed_with_none() {
    let stack = Stack::start().await;
    let member = new_member();
    let (by_0_22_0, copied) = (new_request_id(), new_request_id());
    let (refused, unsettled, charged) = (new_request_id(), new_request_id(), new_request_id());
    started_without_an_account_by_0_22_0_and_upgraded(&stack, &by_0_22_0, &member).await;
    stack
        .copied_by_the_release_before(&copied, &member, "FAILED")
        .await;
    stack.world.with(|script| {
        script.charges.push_back(json!({"status": 1}));
        script.charges.push_back(json!({"status": 2}));
    });
    stack.start_top_up(&refused, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.start_top_up(&unsettled, &member).await;
    assert_eq!(stack.settle().await, None);
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    stack.start_top_up(&charged, &member).await;
    assert_eq!(stack.settle().await, None);

    for (request_id, status) in [
        (&by_0_22_0, "FAILED"),
        (&copied, "FAILED"),
        (&refused, "FAILED"),
        (&unsettled, "FAILED"),
        (&charged, "SUCCEEDED"),
    ] {
        assert_eq!(
            status_and_refusal(&stack, request_id, &member).await,
            (status.to_owned(), Value::Null)
        );
    }
    stack.stop().await;
}

#[derive(Serialize, Deserialize)]
struct OrderOf0_22_0 {
    request_id: String,
    member: String,
    amount: i64,
    bank_name: String,
    bank_account: String,
    #[serde(default)]
    trace: HashMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
enum FailureOf0_22_0 {
    NoBankAccount,
    MemberNotConfirmed,
    BankAccountNotConfirmed,
    ChargeRefused,
    DeadlinePassed,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum StageOf0_22_0 {
    Voiding(FailureOf0_22_0),
    Failed(FailureOf0_22_0),
}

#[derive(Serialize, Deserialize)]
struct StateOf0_22_0 {
    order: OrderOf0_22_0,
    stage: StageOf0_22_0,
}

#[derive(Deserialize)]
struct LedgerOrderOf0_22_0 {
    order: OrderOf0_22_0,
    step: String,
    #[serde(default)]
    failure: Option<FailureOf0_22_0>,
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_kept_with_its_code_is_read_by_0_22_0_and_a_void_it_ends_stays_listed() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script
            .charges
            .push_back(json!({"status": 1, "refusalCode": "ACCOUNT_SUSPENDED"}))
    });
    stack.the_ledger_does_not_answer(1);
    stack.start_top_up(&request_id, &member).await;
    assert!(matches!(
        stack.settle().await,
        Some(Sent::Retrying { attempt: 1, .. })
    ));

    let (voiding, ended) = stack.stored(&request_id).await;
    assert!(!ended);
    assert_eq!(voiding["refusal"], "ACCOUNT_SUSPENDED");
    let mut taken: StateOf0_22_0 = serde_json::from_value(voiding).unwrap();
    assert_eq!(
        taken.stage,
        StageOf0_22_0::Voiding(FailureOf0_22_0::ChargeRefused)
    );
    let waiting: Value = sqlx::query_scalar("SELECT payload FROM outlast_outbox WHERE key = $1")
        .bind(&request_id)
        .fetch_one(&stack.pool)
        .await
        .unwrap();
    let waiting: LedgerOrderOf0_22_0 = serde_json::from_value(waiting).unwrap();
    assert_eq!(waiting.order.request_id, request_id);
    assert_eq!(waiting.step, "Void");
    assert_eq!(waiting.failure, Some(FailureOf0_22_0::ChargeRefused));

    taken.stage = StageOf0_22_0::Failed(FailureOf0_22_0::ChargeRefused);
    let by_0_22_0 = new_request_id();
    taken.order.request_id.clone_from(&by_0_22_0);
    sqlx::query("INSERT INTO top_up (request_id, membership_id, amount) VALUES ($1, $2, $3)")
        .bind(&by_0_22_0)
        .bind(&member)
        .bind(AMOUNT)
        .execute(&stack.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('top-up', $1, $2, 5, now())")
        .bind(&by_0_22_0)
        .bind(serde_json::to_value(&taken).unwrap())
        .execute(&stack.pool)
        .await
        .unwrap();
    assert_eq!(stack.settle().await, None);

    let (failed, ended) = stack.stored(&request_id).await;
    assert!(ended);
    let read: StateOf0_22_0 = serde_json::from_value(failed).unwrap();
    assert_eq!(
        read.stage,
        StageOf0_22_0::Failed(FailureOf0_22_0::ChargeRefused)
    );
    for (request_id, code) in [
        (&request_id, json!("ACCOUNT_SUSPENDED")),
        (&by_0_22_0, Value::Null),
    ] {
        assert_eq!(
            status_and_refusal(&stack, request_id, &member).await,
            ("FAILED".to_owned(), code)
        );
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_0_22_0_started_without_an_account_is_voided_to_its_end_under_the_word_the_upgrade_wrote()
 {
    let stack = Stack::start().await;
    let (voided, ended, member) = (new_request_id(), new_request_id(), new_member());
    let refused = new_request_id();
    for request_id in [&voided, &ended, &refused] {
        started_without_an_account_by_0_22_0_and_upgraded(&stack, request_id, &member).await;
    }
    sqlx::query("DELETE FROM outlast_outbox WHERE key = $1")
        .bind(&ended)
        .execute(&stack.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE outlast_saga SET version = 2, ended_at = now(), \
         state = jsonb_set(state, '{stage}', '{\"Failed\": \"BankAccountNotConfirmed\"}') WHERE id = $1",
    )
    .bind(&ended)
    .execute(&stack.pool)
    .await
    .unwrap();
    for (request_id, status) in [(&voided, 0), (&ended, 2)] {
        assert_eq!(
            asked(&stack.route, &change_body(request_id, &member)).await,
            (StatusCode::OK, change(request_id, status))
        );
    }
    sqlx::query("UPDATE outlast_outbox SET available_at = now() + interval '1 day' WHERE key = $1")
        .bind(&refused)
        .execute(&stack.pool)
        .await
        .unwrap();
    assert!(matches!(
        stack.steps.run_once().await.unwrap(),
        Some(Sent::Delivered(_))
    ));
    stack.world.with(|script| {
        script.ledger_answers.push_back((
            StatusCode::CONFLICT,
            json!({"error": "TOP_UP_OPENED_ELSEWHERE"}),
        ));
    });
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [step("void"), step("void")]
    );
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert_eq!(
        stack.state(&refused).await,
        (json!({"Failed": "RequestIdReused"}), true)
    );
    for request_id in [&voided, &ended, &refused] {
        assert!(stack.state(request_id).await.1);
        assert_eq!(
            asked(&stack.route, &change_body(request_id, &member)).await,
            (StatusCode::OK, change(request_id, 2))
        );
    }
    assert_eq!(stack.told.named(&voided), ["RECHARGE_FAILED"]);
    let list = ids_and_statuses(&listed(&stack.route, &member, "").await);
    assert_eq!(list.len(), 3);
    let looks = read_these(&stack.pool, &[voided, ended, refused])
        .await
        .unwrap();
    assert_eq!(looks.len(), 3);
    for look in looks.values() {
        assert!(
            matches!(
                look,
                Look::Read(Seen { top_up, .. })
                    if matches!(top_up.standing, Standing::Failed | Standing::ClaimRefused)
            ),
            "{look:?}"
        );
    }
    assert!(
        list.iter().all(|(_, status)| status == "FAILED"),
        "{list:?}"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_route_customers_use_refuses_what_money_service_refused_and_starts_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let body = change_body(&request_id, &member);
    asked(&stack.route, &body).await;
    let site = ("x-jaypay-customer-site", "true");

    let reused = [
        json!({"requestId": request_id, "targetMembershipId": member, "amount": AMOUNT + 1}),
        change_body(&request_id, &new_member()),
    ];
    for other in &reused {
        let (status, refused) = asked(&stack.route, other).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED", "{other}");
    }
    let wrong = [
        (
            json!({"targetMembershipId": member, "amount": AMOUNT}),
            "INVALID_REQUEST_ID",
        ),
        (
            json!({"requestId": "a".repeat(49), "targetMembershipId": member, "amount": AMOUNT}),
            "INVALID_REQUEST_ID",
        ),
        (
            json!({"requestId": new_request_id(), "targetMembershipId": "seven", "amount": AMOUNT}),
            "INVALID_MEMBERSHIP_ID",
        ),
        (
            json!({"requestId": new_request_id(), "targetMembershipId": member, "amount": 0}),
            "INVALID_AMOUNT",
        ),
        (
            json!({"requestId": new_request_id(), "targetMembershipId": member, "amount": 10_000_001}),
            "INVALID_AMOUNT",
        ),
    ];
    for (body, error) in &wrong {
        let (status, refused) = asked(&stack.route, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {refused}");
        assert_eq!(&refused["error"], error, "{body}");
    }
    let other = new_member();
    let (status, refused) = asked_as(
        &stack.route,
        &change_body(&new_request_id(), &member),
        &[site, ("x-jaypay-member-id", &other)],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "NOT_YOUR_MEMBERSHIP");
    let (status, refused) = listed_as(
        &stack.route,
        &member,
        "",
        &[site, ("x-jaypay-member-id", &other)],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "NOT_YOUR_MEMBERSHIP");
    let (status, own) = listed_as(
        &stack.route,
        &member,
        "",
        &[site, ("x-jaypay-member-id", &member)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{own}");
    assert_eq!(own["topUps"].as_array().unwrap().len(), 1);

    assert_eq!(stack.sagas().await, 1);
    stack.stop().await;
}

async fn saga_without_history(stack: &Stack, request_id: &str, member: &str) {
    let state = serde_json::to_value(wallet_service::adapter::top_up::TopUpState::new(
        order(request_id, member),
        Stage::Recharged,
    ))
    .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('top-up', $1, $2, 1, now())")
        .bind(request_id)
        .bind(&state)
        .execute(&stack.pool)
        .await
        .unwrap();
}

const OPEN_OF_A_BUILD_BEFORE_THE_LIST_OF_THE_PASS: &str = "INSERT INTO top_up (request_id, membership_id, amount) VALUES ($1, $2, $3) ON CONFLICT (request_id) DO NOTHING";

fn migrations_before(version: i64) -> sqlx::migrate::Migrator {
    let mut before = wallet_service::migrations();
    before.migrations = before
        .migrations
        .iter()
        .filter(|migration| migration.version < version)
        .cloned()
        .collect();
    before
}

async fn before_history_repair() -> Stack {
    Stack::on_schema(TopUpTiming::default(), migrations_before(10)).await
}

#[tokio::test]
async fn history_repair_recovers_the_original_order_once_and_concurrent_retries_do_not_charge() {
    let stack = before_history_repair().await;
    let (request_id, member) = (new_request_id(), new_member());
    saga_without_history(&stack, &request_id, &member).await;
    sqlx::query("INSERT INTO top_up (request_id, membership_id, amount, copied_status) VALUES ('copied', '33', 1000, 'SUCCEEDED')")
        .execute(&stack.pool)
        .await
        .unwrap();

    let mut writer = stack.pool.begin().await.unwrap();
    let current = order("during-upgrade", "32");
    let saga = TopUp::new(stack.settings.timing);
    let opened = sqlx::query(OPEN_OF_A_BUILD_BEFORE_THE_LIST_OF_THE_PASS)
        .bind(&current.request_id)
        .bind(&current.member)
        .bind(current.amount)
        .execute(&mut *writer)
        .await
        .unwrap();
    assert_eq!(opened.rows_affected(), 1);
    let requested = wallet_service::adapter::top_up::TopUpMessage::Requested(current.clone());
    assert_eq!(
        deliver(&mut writer, &saga, Uuid::new_v4(), &requested)
            .await
            .unwrap(),
        Delivery::Started
    );
    let db = stack.postgres.database(&Metrics::default()).await;
    let (first, second) = tokio::join!(
        db.migrate(migrations_before(DROPS_THE_TABLES_OF_THE_COPY)),
        db.migrate(migrations_before(DROPS_THE_TABLES_OF_THE_COPY))
    );
    first.unwrap();
    second.unwrap();
    writer.commit().await.unwrap();
    assert!(matches!(
        stack.ordered(current).await.unwrap(),
        Begun::Repeated(_)
    ));
    let kept = wallet_service::adapter::history::find(&stack.pool, "during-upgrade")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.member, "32");
    let listed_for_the_pass: Vec<String> =
        sqlx::query_scalar("SELECT request_id FROM top_up_ledger_to_compare ORDER BY request_id")
            .fetch_all(&stack.pool)
            .await
            .unwrap();
    assert_eq!(listed_for_the_pass, std::slice::from_ref(&request_id));

    let recovered: (String, i64, bool, Option<String>) = sqlx::query_as(
        "SELECT membership_id, amount, requested_at = saga.started_at, copied_status \
         FROM top_up JOIN outlast_saga saga ON saga.id = top_up.request_id AND saga.kind = 'top-up' \
         WHERE request_id = $1",
    )
    .bind(&request_id)
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(recovered, (member.clone(), AMOUNT, true, None));
    let copied: String =
        sqlx::query_scalar("SELECT copied_status FROM top_up WHERE request_id = 'copied'")
            .fetch_one(&stack.pool)
            .await
            .unwrap();
    assert_eq!(copied, "SUCCEEDED");

    let other = stack.another_instance().await;
    let change_request = change_body(&request_id, &member);
    let direct = top_up_body(&request_id, &member);
    let ((status, repeated), (again, reply)) = tokio::join!(
        asked(&stack.route, &change_request),
        posted(&other.route, &direct)
    );
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 1));
    assert_eq!(again, StatusCode::OK, "{reply}");
    assert_eq!(reply["status"], "SUCCEEDED");
    assert_eq!(stack.request_ids_asked(), 0);
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert_eq!(
        ids_and_statuses(&listed_as(&stack.route, &member, "", &[]).await.1),
        [(request_id, "SUCCEEDED".to_owned())]
    );
    stack.stop().await;
}

#[tokio::test]
async fn history_repair_rolls_back_when_a_row_belongs_to_another_order() {
    let stack = before_history_repair().await;
    saga_without_history(&stack, "missing", "77").await;
    saga_without_history(&stack, "different", "77").await;
    sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount) VALUES ('different', '78', $1)",
    )
    .bind(AMOUNT)
    .execute(&stack.pool)
    .await
    .unwrap();
    let db = stack.postgres.database(&Metrics::default()).await;
    let failure = db.migrate(wallet_service::migrations()).await.unwrap_err();
    assert!(failure.to_string().contains("top-up history"), "{failure}");
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT request_id, membership_id FROM top_up")
            .fetch_all(&stack.pool)
            .await
            .unwrap();
    assert_eq!(rows, [("different".into(), "78".into())]);
    stack.stop().await;
}

#[tokio::test]
async fn history_repair_does_not_run_on_a_lookup_after_the_upgrade() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    saga_without_history(&stack, &request_id, &member).await;
    let (status, _) = asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(stack.request_ids_asked(), 0);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up")
        .fetch_one(&stack.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_history_migration_lists_earlier_top_ups() {
    let postgres = Postgres::start().await;
    let metrics = Metrics::default();
    let database = postgres.database(&metrics).await;
    database
        .migrate(migrations_before(ADDS_THE_LIST_OF_TOP_UPS))
        .await
        .unwrap();
    let state = serde_json::to_value(wallet_service::adapter::top_up::TopUpState::new(
        order("before-the-list", "77"),
        Stage::Recharged,
    ))
    .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('top-up', 'before-the-list', $1, 1, now())")
        .bind(&state)
        .execute(database.pool())
        .await
        .unwrap();

    database
        .migrate(migrations_before(DROPS_THE_TABLES_OF_THE_COPY))
        .await
        .unwrap();

    let kept: (String, i64, Option<String>) = sqlx::query_as(
        "SELECT membership_id, amount, copied_status FROM top_up WHERE request_id = 'before-the-list'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(kept, ("77".to_owned(), AMOUNT, None));
    postgres.container.stop().await.unwrap();
}

type Scripted = Box<dyn Fn(&mut Script)>;

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_of_a_top_up_money_service_started_answers_the_copy_and_asks_nobody() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .copied_by_the_release_before(&request_id, &member, "SUCCEEDED")
        .await;
    stack
        .world
        .with(|script| script.request_ids_unanswered = true);

    let (status, repeated) = asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 1));
    let (status, refused) = asked(
        &stack.route,
        &json!({"requestId": request_id, "targetMembershipId": member, "amount": AMOUNT + 1}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    let (status, refused) = posted(&stack.route, &top_up_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    assert!(matches!(
        stack.ordered(order(&request_id, &member)).await,
        Err(StartError::RunByMoneyService)
    ));

    assert_eq!(stack.sagas().await, 0);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(stack.request_ids_asked(), 0);
    assert_eq!(
        stack
            .world
            .with(|script| (script.registered_accounts_asked, script.charged)),
        (0, 0)
    );
    assert!(stack.told.named(&request_id).is_empty());
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_the_ledger_used_for_another_flow_is_refused_before_anything_is_charged() {
    let stack = Stack::start().await;
    let member = new_member();

    for used in ["OTHER_CHANGE", "LEGACY_TOP_UP"] {
        let request_id = new_request_id();
        stack
            .world
            .with(|script| script.uses_of_request_ids.insert(request_id.clone(), used));
        let (status, refused) = asked(&stack.route, &change_body(&request_id, &member)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{used}: {refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED", "{used}");
        let (status, refused) = posted(&stack.route, &top_up_body(&request_id, &member)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{used}: {refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED", "{used}");
    }

    assert_eq!(stack.sagas().await, 0);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(
        stack
            .world
            .with(|script| (script.registered_accounts_asked, script.charged)),
        (0, 0)
    );
    assert_eq!(listed(&stack.route, &member, "").await, no_top_ups());
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_whose_use_the_ledger_does_not_settle_starts_nothing_until_it_does() {
    let stack = Stack::start().await;
    let (member, request_id) = (new_member(), new_request_id());
    let (by_the_customer, between_services) = (
        change_body(&request_id, &member),
        top_up_body(&new_request_id(), &member),
    );
    let not_settled: [(&str, Scripted); 4] = [
        ("UNKNOWN", Box::new(|_| ())),
        ("CONTRADICTORY", Box::new(|_| ())),
        ("A_USE_OF_A_LATER_RELEASE", Box::new(|_| ())),
        (
            "no answer",
            Box::new(|script| script.request_ids_unanswered = true),
        ),
    ];

    for (used, change) in &not_settled {
        stack.world.with(|script| {
            for body in [&by_the_customer, &between_services] {
                script
                    .uses_of_request_ids
                    .insert(body["requestId"].as_str().unwrap().to_owned(), used);
            }
            change(script);
        });
        for (status, refused) in [
            asked(&stack.route, &by_the_customer).await,
            posted(&stack.route, &between_services).await,
        ] {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{used}: {refused}");
            assert_eq!(refused["error"], "OLD_TOP_UP_NOT_CONFIRMED", "{used}");
        }
        assert_eq!(stack.sagas().await, 0, "{used}");
        assert_eq!(
            stack
                .world
                .with(|script| (script.registered_accounts_asked, script.charged)),
            (0, 0),
            "{used}"
        );
    }

    stack.world.with(|script| {
        script.uses_of_request_ids.clear();
        script.request_ids_unanswered = false;
        script.uses_of_request_ids.insert(
            between_services["requestId"].as_str().unwrap().to_owned(),
            "WALLET_TOP_UP",
        );
    });
    let (status, started) = asked(&stack.route, &by_the_customer).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let (status, started) = posted(&stack.route, &between_services).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(stack.sagas().await, 2);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_shows_the_copied_top_ups_with_the_new_ones_and_asks_money_service_nothing() {
    let stack = Stack::start().await;
    let member = new_member();
    let copied = [
        ("old-1", "SUCCEEDED"),
        ("old-2", "FAILED"),
        ("old-3", "ROLLBACK_UNCONFIRMED"),
        ("old-4", "CHARGE_REFUSED_BUT_MOVED"),
        ("old-5", "PENDING"),
    ];
    for (request_id, status) in copied {
        stack
            .copied_by_the_release_before(request_id, &member, status)
            .await;
    }
    stack
        .copied_by_the_release_before("old-of-another", &new_member(), "SUCCEEDED")
        .await;
    stack
        .world
        .with(|script| script.request_ids_unanswered = true);
    let mut expected: Vec<(String, String)> = copied
        .iter()
        .rev()
        .map(|(request_id, status)| ((*request_id).to_owned(), (*status).to_owned()))
        .collect();

    for with_a_new_one in [false, true] {
        if with_a_new_one {
            stack
                .world
                .with(|script| script.request_ids_unanswered = false);
            let request_id = new_request_id();
            let (status, started) = asked(&stack.route, &change_body(&request_id, &member)).await;
            assert_eq!(status, StatusCode::OK, "{started}");
            expected.insert(0, (request_id, "PENDING".to_owned()));
        }
        assert_eq!(
            ids_and_statuses(&listed(&stack.route, &member, "").await),
            expected
        );
        let first = listed(&stack.route, &member, "?size=4").await;
        let next = first["nextBefore"].as_str().unwrap();
        let second = listed(&stack.route, &member, &format!("?size=4&before={next}")).await;
        let mut paged = ids_and_statuses(&first);
        paged.extend(ids_and_statuses(&second));
        assert_eq!(paged, expected);
        assert_eq!(second["nextBefore"], Value::Null);
    }

    assert_eq!(stack.request_ids_asked(), 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_instance_asks_money_service_for_the_use_of_a_request_id_only_when_a_top_up_comes()
 {
    let stack = Stack::start().await;
    let route = stack.running_instance().await;

    sleep(Duration::from_secs(1)).await;
    assert_eq!(stack.request_ids_asked(), 0);
    assert_eq!(listed(&route, &new_member(), "").await, no_top_ups());
    assert_eq!(stack.request_ids_asked(), 0);

    let (status, started) = asked(&route, &change_body(&new_request_id(), &new_member())).await;

    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(stack.request_ids_asked(), 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_a_page_gets_the_newest_fifty_top_ups_and_the_mark_of_the_next_page() {
    let stack = Stack::start().await;
    let member = new_member();
    sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount, requested_at, copied_status) \
         SELECT 'top-up-' || number, $1, $2, now() - make_interval(secs => number), 'SUCCEEDED' \
         FROM generate_series(1, 51) AS number",
    )
    .bind(&member)
    .bind(AMOUNT)
    .execute(&stack.pool)
    .await
    .unwrap();

    let first = listed(&stack.route, &member, "").await;
    let mark = first["nextBefore"].as_str().unwrap();
    let second = listed(&stack.route, &member, &format!("?before={mark}")).await;

    assert_eq!(ids_and_statuses(&first).len(), 50);
    assert_eq!(first["topUps"][0]["requestId"], "top-up-1");
    assert_eq!(
        ids_and_statuses(&second),
        [("top-up-51".to_owned(), "SUCCEEDED".to_owned())]
    );
    assert_eq!(second["nextBefore"], Value::Null);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_competing_balance_change_wins_before_the_bank_is_called() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.claim_answers.push_back((
            StatusCode::CONFLICT,
            json!({"error": "TOP_UP_OPENED_ELSEWHERE"}),
        ));
    });
    stack.start_top_up(&request_id, &member).await;
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.world.with(|s| (s.charged, s.rolled_back)), (0, 0));
    stack
        .world
        .with(|s| assert_eq!(s.claims, std::slice::from_ref(&request_id)));
    assert!(stack.world.ledger().is_empty());
    assert_eq!(
        stack.state(&request_id).await,
        (json!({"Failed":"RequestIdReused"}), true)
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_answer_lost_or_unsupported_permits_no_charge_until_confirmed() {
    let stack = Stack::start().await;
    let (id, member) = (new_request_id(), new_member());
    stack.world.with(|s| {
        s.claim_answers.extend([
            (StatusCode::NOT_FOUND,json!({"error":"TOP_UP_NOT_FOUND"})),
            (StatusCode::BAD_GATEWAY,Value::Null),
            (StatusCode::OK,json!({"requestId":id,"membershipId":member,"amount":AMOUNT,"answer":"BEFORE","status":"FAILED"})),
            (StatusCode::OK,json!({"requestId":id,"membershipId":member,"amount":AMOUNT+1,"answer":"NOW","status":"PENDING"})),
        ]);
    });
    stack.start_top_up(&id, &member).await;
    for _ in 0..4 {
        assert!(matches!(stack.settle().await, Some(Sent::Retrying { .. })));
        assert_eq!(stack.world.with(|s| s.charged), 0);
        assert_eq!(stack.state(&id).await, (json!("CheckingAccount"), false));
    }
    let other = stack.another_instance().await;
    assert_eq!(stack.settle_by(&other.steps).await, None);
    assert_eq!(stack.world.with(|s| (s.charged, s.claims.len())), (1, 5));
    assert_eq!(stack.state(&id).await, (json!("Recharged"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_answer_after_its_deadline_cannot_reopen_a_charge() {
    let stack = Stack::start().await;
    let (id, member) = (new_request_id(), new_member());
    stack.world.with(|s| {
        s.claim_answers
            .push_back((StatusCode::BAD_GATEWAY, Value::Null))
    });
    stack.start_top_up(&id, &member).await;
    assert!(matches!(stack.settle().await, Some(Sent::Retrying { .. })));
    sqlx::query("UPDATE outlast_deadline SET first_due_at = now() - interval '1 second', attempts = 1, due_at = now() + interval '1 minute'")
        .execute(&stack.pool)
        .await
        .unwrap();
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.state(&id).await, (json!("CheckingAccount"), false));
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    assert_eq!(stack.world.with(|s| (s.charged, s.rolled_back)), (0, 0));
    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    assert_eq!(
        stack.state(&id).await,
        (json!({"Failed":"DeadlinePassed"}), true)
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_conflict_first_reported_by_the_void_never_asks_the_bank() {
    let stack = Stack::start().await;
    let (id, member) = (new_request_id(), new_member());
    stack.world.with(|s| {
        s.claim_answers
            .push_back((StatusCode::BAD_GATEWAY, Value::Null));
        let conflict = (
            StatusCode::CONFLICT,
            json!({"error":"TOP_UP_OPENED_ELSEWHERE"}),
        );
        s.claim_answers.push_back(conflict.clone());
        s.ledger_answers.push_back(conflict);
    });
    stack.start_top_up(&id, &member).await;
    assert!(matches!(stack.settle().await, Some(Sent::Retrying { .. })));
    stack.deadline_passes().await;
    assert_eq!(stack.settle().await, None);
    assert_eq!(
        stack.state(&id).await,
        (json!({"Failed":"RequestIdReused"}), true)
    );
    assert_eq!(stack.world.with(|s| (s.charged, s.rolled_back)), (0, 0));
    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    stack.stop().await;
}
