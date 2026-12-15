mod support;

use std::{
    collections::{HashSet, VecDeque},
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
use outlast::saga::Timeouts;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Postgres, serve};
use time::OffsetDateTime;
use tokio::time::{Instant, sleep};
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        entries::LedgerEntryRecords,
        top_up::{Begun, Calls, INBOX_CONSUMER, Stage, StartError, TopUp, TopUpOrder, TopUpTiming},
    },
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
    charges: VecDeque<Value>,
    charged: usize,
    inquiry: Option<&'static str>,
    rollbacks: VecDeque<&'static str>,
    rolled_back: usize,
    ledger: Vec<LedgerCall>,
    carried: HashSet<(String, String, Value)>,
    ledger_answers: VecDeque<(StatusCode, Value)>,
    lose_the_next_ledger_answer: bool,
    order: Vec<String>,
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
    Json(json!({"valid": !world.with(|script| script.account_invalid)}))
}

async fn charge(State(world): State<World>) -> Json<Value> {
    Json(world.with(|script| {
        script.charged += 1;
        script.order.push("charge".to_owned());
        script
            .charges
            .pop_front()
            .unwrap_or_else(|| json!({"status": 0}))
    }))
}

async fn inquire(State(world): State<World>, Json(body): Json<Value>) -> Json<Value> {
    let outcome = world.with(|script| script.inquiry.unwrap_or("NOT_SETTLED"));
    Json(json!({"requestId": body["requestId"], "outcome": outcome}))
}

async fn rollback(State(world): State<World>) -> Json<Value> {
    Json(world.with(|script| {
        script.rolled_back += 1;
        script.order.push("rollback".to_owned());
        json!({"outcome": script.rollbacks.pop_front().unwrap_or("FINISHED")})
    }))
}

async fn ledger_step(
    State(world): State<World>,
    Path((request_id, step)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    world.with(|script| {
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
    DispatcherConfig {
        lease: Duration::from_secs(30),
        poll_interval: Duration::from_millis(20),
        backoff: Backoff {
            first: Duration::from_secs(600),
            max: Duration::from_secs(600),
        },
        concurrency: 1,
    }
}

impl Stack {
    async fn start() -> Self {
        Self::start_with(TopUpTiming::default()).await
    }

    async fn start_with(timing: TopUpTiming) -> Self {
        let postgres = Postgres::start().await;
        let metrics = Metrics::default();
        let database = postgres.database(&metrics).await;
        database
            .migrate(wallet_service::migrations())
            .await
            .unwrap();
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
                .route("/banking/firmbanking/recharge", post(charge))
                .route("/banking/firmbanking/inquire", post(inquire))
                .route("/banking/firmbanking/recharge/rollback", post(rollback))
                .with_state(world.clone()),
        )
        .await;
        let money = serve(
            Router::new()
                .route("/ledger/top-ups/{requestId}/{step}", post(ledger_step))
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
            top_ups_open: true,
        };
        let pool = database.pool().clone();
        let steps =
            wallet_service::top_up_steps(pool.clone(), &settings, flow.clone(), metrics, retries())
                .unwrap();
        let deadlines = wallet_service::top_up_deadlines(pool.clone(), &settings);
        let route = serve(
            wallet_service::serving(Metrics::default(), database, &settings, flow.clone(), None)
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
async fn while_the_ledger_takes_no_top_ups_from_wallet_service_the_step_waits_and_is_sent_again() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script
            .ledger_answers
            .push_back((StatusCode::CONFLICT, json!({"error": "TOP_UPS_NOT_OPEN"})))
    });

    stack.start_top_up(&request_id, &member).await;
    assert!(matches!(
        stack.settle().await,
        Some(Sent::Retrying { attempt: 1, .. })
    ));
    assert_eq!(stack.waiting_messages().await, 1);
    assert_eq!(stack.settle().await, None);

    assert_eq!(
        stack.world.steps_on_the_ledger(),
        [step("credit"), step("credit")]
    );
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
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
async fn a_closed_route_refuses_every_top_up_and_starts_nothing() {
    let stack = Stack::start().await;
    let metrics = Metrics::default();
    let closed = Settings {
        top_ups_open: false,
        ..stack.settings.clone()
    };
    let route = serve(
        wallet_service::serving(
            metrics.clone(),
            stack.postgres.database(&metrics).await,
            &closed,
            stack.flow.clone(),
            None,
        )
        .service,
    )
    .await;
    let request_id = new_request_id();

    let (status, refused) = posted(&route, &top_up_body(&request_id, &new_member())).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UPS_NOT_OPEN", "{refused}");
    assert_eq!(stack.waiting_messages().await, 0);
    assert!(stack.told.named(&request_id).is_empty());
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

    assert_eq!(listed["count"], json!(1));
    assert_eq!(
        listed["records"][0]["topic"],
        json!("jaypay.ledger.entries")
    );
    assert_eq!(taken.status(), StatusCode::OK);
    assert_eq!(stack.state(&request_id).await, (json!("Recharged"), true));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_entries_taken_long_ago_are_forgotten_and_the_recent_ones_kept() {
    let stack = Stack::start().await;
    let (old, recent) = (Uuid::new_v4(), Uuid::new_v4());
    for (id, age) in [(old, "31 days"), (recent, "1 day")] {
        sqlx::query(
            "INSERT INTO outlast_inbox (consumer, message_id, received_at) VALUES ($1, $2, now() - $3::interval)",
        )
        .bind(INBOX_CONSUMER)
        .bind(id)
        .bind(age)
        .execute(&stack.pool)
        .await
        .unwrap();
    }

    let forgotten =
        wallet_service::forget_taken_entries(&stack.pool, wallet_service::KEEP_TAKEN_ENTRIES)
            .await
            .unwrap();

    assert_eq!(forgotten, 1);
    assert_eq!(stack.taken().await, [recent]);
    stack.stop().await;
}
