mod support;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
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
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        entries::LedgerEntryRecords,
        old_top_ups::{OldTopUps, Round},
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
    members_without_an_account: HashSet<String>,
    registered_account_unanswered: bool,
    registered_accounts_asked: usize,
    old_top_ups: Vec<Value>,
    old_top_ups_unanswered: bool,
    old_top_ups_asked: usize,
    money_service_starts_top_ups: bool,
    money_service_has_work_left: i64,
    money_service_tells_nothing_of_what_is_left: bool,
    money_service_drains_as_the_release_before: bool,
    request_ids_money_service_used: HashSet<String>,
    hold_the_next_page_of_old_top_ups: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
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
    Json(json!({"valid": !world.with(|script| script.account_invalid)}))
}

async fn registered_account(State(world): State<World>, Path(member): Path<String>) -> Response {
    world.with(|script| {
        script.registered_accounts_asked += 1;
        if script.registered_account_unanswered {
            StatusCode::BAD_GATEWAY.into_response()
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
        }
    })
}

const OLD_TOP_UPS_IN_A_PAGE: usize = 2;
const ADDS_THE_LIST_OF_TOP_UPS: i64 = 3;

async fn old_top_ups(
    State(world): State<World>,
    headers: HeaderMap,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    assert_eq!(
        headers
            .get("x-jaypay-service")
            .and_then(|value| value.to_str().ok()),
        Some("wallet-service")
    );
    let held = world.with(|script| {
        script
            .hold_the_next_page_of_old_top_ups
            .take_if(|_| !asked.contains_key("requestId"))
    });
    let answer = world.with(|script| {
        script.old_top_ups_asked += 1;
        if script.old_top_ups_unanswered {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let id = |old: &Value| old["requestId"].as_str().unwrap_or_default().to_owned();
        let mut found: Vec<Value> = script
            .old_top_ups
            .iter()
            .filter(|old| match (asked.get("requestId"), asked.get("after")) {
                (Some(only), _) => &id(old) == only,
                (None, Some(after)) => &id(old) > after,
                (None, None) => true,
            })
            .filter(|old| {
                asked
                    .get("membershipId")
                    .is_none_or(|member| old["membershipId"] == member.as_str())
            })
            .cloned()
            .collect();
        let taken = asked.get("requestId").is_some_and(|only| {
            !found.is_empty() || script.request_ids_money_service_used.contains(only)
        });
        found.sort_by_key(id);
        for old in &mut found {
            if old.get("inReview").is_none() {
                let held = ["ROLLBACK_UNCONFIRMED", "CHARGE_REFUSED_BUT_MOVED"]
                    .contains(&old["status"].as_str().unwrap_or_default());
                old["inReview"] = json!(held && old["running"] == false);
            }
        }
        let next = (found.len() > OLD_TOP_UPS_IN_A_PAGE).then(|| {
            found.truncate(OLD_TOP_UPS_IN_A_PAGE);
            id(&found[OLD_TOP_UPS_IN_A_PAGE - 1])
        });
        let running = script
            .old_top_ups
            .iter()
            .filter(|old| old["running"] == true)
            .count();
        let in_review = script
            .old_top_ups
            .iter()
            .filter(|old| match old.get("inReview") {
                Some(in_review) => in_review == true,
                None => {
                    old["running"] == false
                        && ["ROLLBACK_UNCONFIRMED", "CHARGE_REFUSED_BUT_MOVED"]
                            .contains(&old["status"].as_str().unwrap_or_default())
                }
            })
            .count();
        let starts = script.money_service_starts_top_ups;
        let left = script.money_service_has_work_left;
        let mut page = json!({
            "topUps": found,
            "next": next,
            "startsTopUps": starts,
            "requestIdTaken": taken,
            "drain": {
                "running": running, "inReview": in_review, "messages": left, "deadlines": 0,
                "approvals": 0, "startsTopUps": starts,
                "drained": !starts && running == 0 && in_review == 0 && left == 0,
            },
        });
        if !script.money_service_drains_as_the_release_before {
            page["drain"]["version"] = json!(2);
        }
        if script.money_service_tells_nothing_of_what_is_left {
            page.as_object_mut().unwrap().remove("drain");
        }
        Json(page).into_response()
    });
    if let Some((read, sent_on)) = held {
        read.send(()).unwrap();
        sent_on.await.unwrap();
    }
    answer
}

fn old_top_up(request_id: &str, member: &str, status: &str, at: &str, running: bool) -> Value {
    json!({
        "requestId": request_id,
        "membershipId": member,
        "amount": AMOUNT,
        "status": status,
        "requestedAt": at,
        "running": running,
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
    let outcome = world.with(|script| script.inquiry.unwrap_or("NOT_SETTLED"));
    Json(json!({"requestId": body["requestId"], "outcome": outcome}))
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
                .route("/money/old-top-ups", get(old_top_ups))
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
            copy_old_top_ups_every: Duration::from_millis(100),
            approval: jaypay_common::approval::Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            compare_the_handover_every: std::time::Duration::from_secs(60 * 60),
            confirm_a_difference_after: std::time::Duration::ZERO,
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

    fn old_top_ups(&self) -> OldTopUps {
        wallet_service::old_top_ups(self.pool.clone(), &self.settings, Metrics::default()).unwrap()
    }

    async fn copy_round(&self) -> Round {
        self.old_top_ups().round().await.unwrap()
    }

    async fn sagas(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outlast_saga")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn closed_route(&self) -> String {
        let metrics = Metrics::default();
        let closed = Settings {
            top_ups_open: false,
            ..self.settings.clone()
        };
        serve(
            wallet_service::serving(
                metrics.clone(),
                self.postgres.database(&metrics).await,
                &closed,
                self.flow.clone(),
                None,
            )
            .unwrap()
            .service,
        )
        .await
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
        .unwrap()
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

fn ids_and_statuses(list: &Value) -> Vec<(String, String)> {
    list.as_array()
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
    assert_eq!(list[0]["amount"], AMOUNT);
    assert!(
        OffsetDateTime::parse(
            list[0]["requestedAt"].as_str().unwrap(),
            &time::format_description::well_known::Rfc3339
        )
        .is_ok(),
        "{list}"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_without_a_registered_account_gets_a_top_up_that_fails_and_charges_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.members_without_an_account.insert(member.clone());
    });
    let body = change_body(&request_id, &member);

    let (status, started) = asked(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started, change(&request_id, 0));
    assert_eq!(stack.settle().await, None);
    let (_, repeated) = asked(&stack.route, &body).await;

    assert_eq!(repeated, change(&request_id, 2));
    assert_eq!(
        stack.state(&request_id).await,
        (json!({"Failed": "NoBankAccount"}), true)
    );
    assert_eq!(stack.world.steps_on_the_ledger(), [step("void")]);
    assert_eq!(
        stack
            .world
            .with(|script| (script.members_asked, script.charged)),
        (0, 0)
    );
    assert_eq!(
        stack.told.steps_of(&request_id),
        [(
            "RECHARGE_REQUESTED".to_owned(),
            FlowOutcome::Failed,
            Some("The member has no registered bank account".to_owned())
        )]
    );
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [(request_id.clone(), "FAILED".to_owned())]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registered_account_the_bank_does_not_confirm_starts_nothing_and_the_same_request_starts_it_later()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .world
        .with(|script| script.registered_account_unanswered = true);
    let body = change_body(&request_id, &member);

    let (status, refused) = asked(&stack.route, &body).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "REGISTERED_ACCOUNT_NOT_CONFIRMED");
    assert_eq!(stack.sagas().await, 0);
    assert_eq!(listed(&stack.route, &member, "").await, json!([]));
    assert!(stack.told.named(&request_id).is_empty());

    stack
        .world
        .with(|script| script.registered_account_unanswered = false);
    let (status, started) = asked(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started, change(&request_id, 0));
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
    assert_eq!(own.as_array().unwrap().len(), 1);

    let closed = stack.closed_route().await;
    let (status, refused) = asked(&closed, &change_body(&new_request_id(), &member)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UPS_NOT_OPEN");

    assert_eq!(stack.sagas().await, 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_of_a_top_up_money_service_started_answers_that_top_up_and_starts_nothing() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            &request_id,
            &member,
            "PENDING",
            "2026-12-01T10:00:00Z",
            true,
        ));
    });
    let body = change_body(&request_id, &member);

    let (status, repeated) = asked(&stack.route, &body).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 0));
    let (status, refused) = asked(
        &stack.route,
        &json!({"requestId": request_id, "targetMembershipId": member, "amount": AMOUNT + 1}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    assert!(matches!(
        stack.ordered(order(&request_id, &member)).await,
        Err(StartError::RunByMoneyService)
    ));

    assert_eq!(stack.sagas().await, 0);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(
        stack.world.with(|script| script.registered_accounts_asked),
        0
    );
    assert!(stack.told.named(&request_id).is_empty());
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [(request_id.clone(), "PENDING".to_owned())]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn while_money_service_does_not_say_whether_it_started_a_top_up_no_top_up_starts() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .world
        .with(|script| script.old_top_ups_unanswered = true);

    let (status, refused) = asked(&stack.route, &change_body(&request_id, &member)).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "OLD_TOP_UP_NOT_CONFIRMED");
    assert_eq!(stack.sagas().await, 0);
    assert_eq!(
        stack.world.with(|script| script.registered_accounts_asked),
        0
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_top_ups_money_service_started_are_copied_until_it_runs_none_and_listed_with_the_new_ones()
 {
    let stack = Stack::start().await;
    let member = new_member();
    let ids: Vec<String> = (1..=5).map(|number| format!("old-{number}")).collect();
    let statuses = [
        "SUCCEEDED",
        "FAILED",
        "ROLLBACK_UNCONFIRMED",
        "CHARGE_REFUSED_BUT_MOVED",
        "PENDING",
    ];
    stack.world.with(|script| {
        for (number, (id, status)) in ids.iter().zip(statuses).enumerate() {
            script.old_top_ups.push(old_top_up(
                id,
                &member,
                status,
                &format!("2026-12-0{}T10:00:00.25Z", number + 1),
                status == "PENDING",
            ));
        }
        script.old_top_ups.push(old_top_up(
            "old-of-another-member",
            &new_member(),
            "SUCCEEDED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });
    let own = new_request_id();
    asked(&stack.route, &change_body(&own, &member)).await;

    let first = stack.copy_round().await;

    assert_eq!(
        first,
        Round {
            copied: 6,
            running: 1,
            waiting_for_a_person: 2,
            money_service_starts_top_ups: false,
            money_service_drained: false
        }
    );
    assert!(!stack.old_top_ups().copied().await.unwrap());
    let newest_first = |last: &str| {
        let mut expected = vec![(own.clone(), "PENDING".to_owned())];
        expected.push((ids[4].clone(), last.to_owned()));
        for (id, status) in ids[..4].iter().zip(statuses).rev() {
            expected.push((id.clone(), status.to_owned()));
        }
        expected
    };
    let list = listed(&stack.route, &member, "").await;
    assert_eq!(ids_and_statuses(&list), newest_first("PENDING"));
    assert_eq!(list[1]["requestedAt"], "2026-12-05T10:00:00.250Z");

    stack.world.with(|script| {
        script.old_top_ups[4]["status"] = json!("SUCCEEDED");
        script.old_top_ups[4]["running"] = json!(false);
        script.money_service_starts_top_ups = true;
    });
    let still_starting = stack.copy_round().await;
    assert!(!still_starting.finished(), "{still_starting:?}");
    assert!(!stack.old_top_ups().copied().await.unwrap());

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = false);
    let waiting = stack.copy_round().await;
    assert_eq!(
        (waiting.running, waiting.waiting_for_a_person),
        (0, 2),
        "{waiting:?}"
    );
    assert!(!waiting.finished());
    assert!(!stack.old_top_ups().copied().await.unwrap());

    let statuses = ["SUCCEEDED", "FAILED", "FAILED", "SUCCEEDED", "PENDING"];
    stack.world.with(|script| {
        for (old, status) in script.old_top_ups.iter_mut().zip(statuses).take(4) {
            old["status"] = json!(status);
        }
    });
    let newest_first = |last: &str| {
        let mut expected = vec![(own.clone(), "PENDING".to_owned())];
        expected.push((ids[4].clone(), last.to_owned()));
        for (id, status) in ids[..4].iter().zip(statuses).rev() {
            expected.push((id.clone(), status.to_owned()));
        }
        expected
    };
    let last = stack.copy_round().await;
    assert!(last.finished(), "{last:?}");
    assert!(stack.old_top_ups().copied().await.unwrap());
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        newest_first("SUCCEEDED")
    );

    let page = listed(&stack.route, &member, "?size=4").await;
    assert_eq!(
        ids_and_statuses(&page["topUps"]),
        newest_first("SUCCEEDED")[..4]
    );
    let next = page["nextBefore"].as_str().unwrap();
    let rest = listed(&stack.route, &member, &format!("?size=4&before={next}")).await;
    assert_eq!(
        ids_and_statuses(&rest["topUps"]),
        newest_first("SUCCEEDED")[4..]
    );
    assert_eq!(rest["nextBefore"], Value::Null);
    let (status, refused) = listed_as(&stack.route, &member, "?size=0", &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_PAGE");

    let asked_before = stack.world.with(|script| script.old_top_ups_asked);
    let (status, started) = asked(&stack.route, &change_body(&new_request_id(), &member)).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(
        stack.world.with(|script| script.old_top_ups_asked),
        asked_before + 1,
        "a requestId wallet-service does not know is asked of money-service after the copy too"
    );
    let (status, repeated) = asked(&stack.route, &change_body(&ids[0], &member)).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&ids[0], 1));
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_money_service_left_for_a_person_keeps_the_copy_going_and_answers_as_it_was_settled()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            &request_id,
            &member,
            "ROLLBACK_UNCONFIRMED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });

    let waiting = stack.copy_round().await;

    assert!(!waiting.finished(), "{waiting:?}");
    assert!(!stack.old_top_ups().copied().await.unwrap());
    let (status, repeated) = asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 3));

    stack
        .world
        .with(|script| script.old_top_ups[0]["status"] = json!("FAILED"));
    let (status, repeated) = asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(
        repeated,
        change(&request_id, 2),
        "a repeat answers what a person settled since the last round"
    );
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [(request_id.clone(), "FAILED".to_owned())]
    );

    let settled = stack.copy_round().await;
    assert!(settled.finished(), "{settled:?}");
    assert!(stack.old_top_ups().copied().await.unwrap());
    assert_eq!(stack.sagas().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_money_service_used_for_another_change_is_refused_before_anything_is_charged()
{
    let stack = Stack::start().await;
    let member = new_member();
    let refused_on_both_routes = async |request_id: &str| {
        stack.world.with(|script| {
            script
                .request_ids_money_service_used
                .insert(request_id.to_owned())
        });
        let (status, refused) = asked(&stack.route, &change_body(request_id, &member)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED");
        let (status, refused) = posted(&stack.route, &top_up_body(request_id, &member)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    };

    refused_on_both_routes(&new_request_id()).await;
    assert!(stack.copy_round().await.finished());
    refused_on_both_routes(&new_request_id()).await;

    assert_eq!(stack.sagas().await, 0);
    assert_eq!(stack.waiting_messages().await, 0);
    assert_eq!(
        stack.world.with(|script| script.registered_accounts_asked),
        0
    );
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert!(
        listed(&stack.route, &member, "")
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn while_money_service_does_not_say_whether_a_request_id_is_used_the_route_between_services_starts_nothing()
 {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    stack
        .world
        .with(|script| script.old_top_ups_unanswered = true);

    let (status, refused) = posted(&stack.route, &top_up_body(&request_id, &member)).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "OLD_TOP_UP_NOT_CONFIRMED");
    assert_eq!(stack.sagas().await, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn until_the_copy_is_finished_the_list_reads_the_old_top_ups_of_the_member_from_money_service()
 {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        script.money_service_starts_top_ups = true;
        for (number, status) in ["SUCCEEDED", "PENDING"].into_iter().enumerate() {
            script.old_top_ups.push(old_top_up(
                &format!("old-{number}"),
                &member,
                status,
                &format!("2026-12-0{}T10:00:00Z", number + 1),
                status == "PENDING",
            ));
        }
        script.old_top_ups.push(old_top_up(
            "old-of-another-member",
            &new_member(),
            "SUCCEEDED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });
    let both = |last: &str| {
        [
            ("old-1".to_owned(), last.to_owned()),
            ("old-0".to_owned(), "SUCCEEDED".to_owned()),
        ]
    };

    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        both("PENDING"),
        "no round of the copy ran yet"
    );
    let page = listed(&stack.route, &member, "?size=1").await;
    assert_eq!(ids_and_statuses(&page["topUps"]), both("PENDING")[..1]);

    stack
        .world
        .with(|script| script.old_top_ups_unanswered = true);
    let (status, list) = listed_as(&stack.route, &member, "", &[]).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        ids_and_statuses(&list),
        both("PENDING"),
        "what was read before is answered while money-service does not answer"
    );

    stack.world.with(|script| {
        script.old_top_ups_unanswered = false;
        script.old_top_ups[1]["status"] = json!("SUCCEEDED");
        script.old_top_ups[1]["running"] = json!(false);
    });
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        both("SUCCEEDED")
    );

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = false);
    assert!(stack.copy_round().await.finished());
    let asked_before = stack.world.with(|script| script.old_top_ups_asked);
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        both("SUCCEEDED")
    );
    assert_eq!(
        stack.world.with(|script| script.old_top_ups_asked),
        asked_before,
        "once the copy is finished the list asks money-service nothing"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_copy_opens_again_when_money_service_starts_top_ups_again() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    assert!(stack.copy_round().await.finished());
    assert!(stack.old_top_ups().copied().await.unwrap());
    stack.world.with(|script| {
        script.money_service_starts_top_ups = true;
        script.old_top_ups.push(old_top_up(
            &request_id,
            &member,
            "PENDING",
            "2026-12-01T10:00:00Z",
            true,
        ));
    });

    let (status, repeated) = asked(&stack.route, &change_body(&request_id, &member)).await;

    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated, change(&request_id, 0));
    assert_eq!(stack.sagas().await, 0);
    assert_eq!(stack.world.with(|script| script.charged), 0);
    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "the copy is not finished while money-service starts top-ups"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_instance_copies_again_once_money_service_starts_top_ups_after_the_copy_was_finished()
 {
    let stack = Stack::start().await;
    let member = new_member();
    stack.running_instance().await;
    let copied_within = async |wanted: bool, what: &str| {
        let until = Instant::now() + Duration::from_secs(10);
        while stack.old_top_ups().copied().await.unwrap() != wanted {
            assert!(Instant::now() < until, "{what}");
            sleep(Duration::from_millis(50)).await;
        }
    };
    copied_within(true, "the copy did not finish").await;

    stack.world.with(|script| {
        script.money_service_starts_top_ups = true;
        script.old_top_ups.push(old_top_up(
            "started-after-going-back",
            &member,
            "SUCCEEDED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });
    copied_within(false, "the copy did not open again").await;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let kept: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM top_up WHERE request_id = 'started-after-going-back'",
        )
        .fetch_one(&stack.pool)
        .await
        .unwrap();
        if kept == 1 {
            break;
        }
        assert!(Instant::now() < until, "the top-up was not copied");
        sleep(Duration::from_millis(50)).await;
    }

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = false);
    copied_within(true, "the copy did not finish again").await;
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_that_read_before_another_instance_saw_money_service_start_top_ups_does_not_finish_the_copy()
 {
    let stack = Stack::start().await;
    let other = stack.another_instance().await;
    let (read, page_read) = oneshot::channel();
    let (send_on, sent_on) = oneshot::channel();
    stack
        .world
        .with(|script| script.hold_the_next_page_of_old_top_ups = Some((read, sent_on)));
    let copy = stack.old_top_ups();
    let round = tokio::spawn(async move { copy.round().await.unwrap() });
    page_read.await.unwrap();

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = true);
    let (status, started) =
        asked(&other.route, &change_body(&new_request_id(), &new_member())).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    send_on.send(()).unwrap();
    let round = round.await.unwrap();

    assert!(
        !round.money_service_starts_top_ups,
        "the round read its page before money-service started top-ups: {round:?}"
    );
    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "another instance saw money-service start top-ups while the round ran"
    );

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = false);
    assert!(stack.copy_round().await.finished());
    assert!(stack.old_top_ups().copied().await.unwrap());
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_that_read_before_a_later_round_saw_money_service_start_top_ups_does_not_finish_the_copy()
 {
    let stack = Stack::start().await;
    let (read, page_read) = oneshot::channel();
    let (send_on, sent_on) = oneshot::channel();
    stack
        .world
        .with(|script| script.hold_the_next_page_of_old_top_ups = Some((read, sent_on)));
    let copy = stack.old_top_ups();
    let earlier = tokio::spawn(async move { copy.round().await.unwrap() });
    page_read.await.unwrap();

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = true);
    let later = stack.copy_round().await;
    assert!(later.money_service_starts_top_ups, "{later:?}");
    send_on.send(()).unwrap();
    let earlier = earlier.await.unwrap();

    assert!(
        !earlier.money_service_starts_top_ups,
        "the earlier round read its page before money-service started top-ups: {earlier:?}"
    );
    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "a later round saw money-service start top-ups before the earlier round ended"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_saw_money_service_start_top_ups_keeps_a_round_that_read_before_from_finishing_the_copy()
 {
    let stack = Stack::start().await;
    let (read, page_read) = oneshot::channel();
    let (send_on, sent_on) = oneshot::channel();
    stack
        .world
        .with(|script| script.hold_the_next_page_of_old_top_ups = Some((read, sent_on)));
    let copy = stack.old_top_ups();
    let round = tokio::spawn(async move { copy.round().await.unwrap() });
    page_read.await.unwrap();

    stack
        .world
        .with(|script| script.money_service_starts_top_ups = true);
    listed(&stack.route, &new_member(), "").await;
    send_on.send(()).unwrap();
    round.await.unwrap();

    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "a list saw money-service start top-ups before the round ended"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_top_up_no_review_of_money_service_holds_does_not_keep_the_copy_open() {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        for (id, in_review) in [("never-marked", false), ("in-review", true)] {
            let mut old = old_top_up(
                id,
                &member,
                "ROLLBACK_UNCONFIRMED",
                "2026-12-01T10:00:00Z",
                false,
            );
            old["inReview"] = json!(in_review);
            script.old_top_ups.push(old);
        }
    });

    let waiting = stack.copy_round().await;
    assert_eq!(waiting.waiting_for_a_person, 1, "{waiting:?}");
    assert!(!waiting.finished());

    stack.world.with(|script| {
        script.old_top_ups[1]["status"] = json!("FAILED");
        script.old_top_ups[1]["inReview"] = json!(false);
    });
    let settled = stack.copy_round().await;
    assert_eq!(settled.waiting_for_a_person, 0, "{settled:?}");
    assert!(settled.finished());
    assert!(stack.old_top_ups().copied().await.unwrap());
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [
            ("in-review".to_owned(), "FAILED".to_owned()),
            ("never-marked".to_owned(), "ROLLBACK_UNCONFIRMED".to_owned()),
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn while_money_service_lists_nothing_the_list_answers_the_top_ups_wallet_service_holds() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    let (status, started) = asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    stack
        .world
        .with(|script| script.old_top_ups_unanswered = true);

    let (status, list) = listed_as(&stack.route, &member, "", &[]).await;

    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        ids_and_statuses(&list),
        [(request_id.clone(), "PENDING".to_owned())]
    );
    let (status, page) = listed_as(&stack.route, &member, "?size=10", &[]).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["topUps"].as_array().unwrap().len(), 1);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_first_page_of_a_list_reads_the_old_top_ups_of_the_member_from_money_service() {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        script.money_service_starts_top_ups = true;
        for number in 1..=3 {
            script.old_top_ups.push(old_top_up(
                &format!("old-{number}"),
                &member,
                "SUCCEEDED",
                &format!("2026-12-0{number}T10:00:00Z"),
                false,
            ));
        }
    });
    let asked_of_money_service = || stack.world.with(|script| script.old_top_ups_asked);

    let first = listed(&stack.route, &member, "?size=2").await;
    assert_eq!(first["topUps"].as_array().unwrap().len(), 2);
    let asked_for_the_first_page = asked_of_money_service();
    assert!(asked_for_the_first_page > 0);

    let next = first["nextBefore"].as_str().unwrap();
    let second = listed(&stack.route, &member, &format!("?size=2&before={next}")).await;
    assert_eq!(second["topUps"].as_array().unwrap().len(), 1);
    assert_eq!(
        asked_of_money_service(),
        asked_for_the_first_page,
        "a later page asks money-service nothing"
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_never_replaces_a_top_up_wallet_service_started() {
    let stack = Stack::start().await;
    let (request_id, member) = (new_request_id(), new_member());
    asked(&stack.route, &change_body(&request_id, &member)).await;
    assert_eq!(stack.settle().await, None);
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            &request_id,
            &member,
            "FAILED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });

    assert!(stack.copy_round().await.finished());

    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [(request_id.clone(), "SUCCEEDED".to_owned())]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_instance_copies_the_top_ups_money_service_started_by_itself() {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        for number in 1..=3 {
            script.old_top_ups.push(old_top_up(
                &format!("old-{number}"),
                &member,
                "SUCCEEDED",
                "2026-12-01T10:00:00Z",
                false,
            ));
        }
    });

    let route = stack.running_instance().await;

    let until = Instant::now() + Duration::from_secs(10);
    while !stack.old_top_ups().copied().await.unwrap() {
        assert!(Instant::now() < until, "the old top-ups were not copied");
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        listed(&route, &member, "").await.as_array().unwrap().len(),
        3
    );
    stack.stop().await;
}

async fn saga_without_history(stack: &Stack, request_id: &str, member: &str) {
    let state = serde_json::to_value(wallet_service::adapter::top_up::TopUpState {
        order: order(request_id, member),
        stage: Stage::Recharged,
    })
    .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('top-up', $1, $2, 1, now())")
        .bind(request_id)
        .bind(&state)
        .execute(&stack.pool)
        .await
        .unwrap();
}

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
    assert_eq!(
        saga.start(&mut writer, current.clone()).await.unwrap(),
        Begun::Started
    );
    let db = stack.postgres.database(&Metrics::default()).await;
    let (first, second) = tokio::join!(
        db.migrate(wallet_service::migrations()),
        db.migrate(wallet_service::migrations())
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

    stack
        .world
        .with(|script| script.old_top_ups_unanswered = true);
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
    assert_eq!(stack.world.with(|script| script.old_top_ups_asked), 0);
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
    assert_eq!(stack.world.with(|script| script.old_top_ups_asked), 0);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up")
        .fetch_one(&stack.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_is_dropped_before_it_opened_the_copy_again_keeps_nothing_of_what_it_read() {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            "old-1",
            &member,
            "ROLLBACK_UNCONFIRMED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });
    let mut holds_the_copy = stack.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM old_top_up_copy FOR UPDATE")
        .execute(&mut *holds_the_copy)
        .await
        .unwrap();
    let (copy, of) = (stack.old_top_ups(), member.clone());
    let read = tokio::spawn(async move { copy.read_those_of(&of).await.map_err(|_| ()) });
    let waiting = "SELECT count(*) FROM pg_locks WHERE NOT granted";
    let until = Instant::now() + Duration::from_secs(10);
    while sqlx::query_scalar::<_, i64>(waiting)
        .fetch_one(&stack.pool)
        .await
        .unwrap()
        == 0
    {
        assert!(Instant::now() < until, "the read did not wait for the copy");
        sleep(Duration::from_millis(20)).await;
    }

    read.abort();
    assert!(read.await.unwrap_err().is_cancelled());
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up WHERE request_id = 'old-1'")
        .fetch_one(&stack.pool)
        .await
        .unwrap();
    holds_the_copy.rollback().await.unwrap();

    assert_eq!(
        kept, 0,
        "a top-up that can still change was kept without the copy opened again"
    );
    stack.stop().await;
}

async fn a_list_reads_and_is_held_before_it_keeps(
    stack: &Stack,
    member: &str,
) -> (tokio::task::JoinHandle<Value>, oneshot::Sender<()>) {
    let (read, page_read) = oneshot::channel();
    let (send_on, sent_on) = oneshot::channel();
    stack
        .world
        .with(|script| script.hold_the_next_page_of_old_top_ups = Some((read, sent_on)));
    let (route, member) = (stack.route.clone(), member.to_owned());
    let list = tokio::spawn(async move { listed(&route, &member, "").await });
    page_read.await.unwrap();
    (list, send_on)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_read_a_top_up_as_pending_does_not_put_it_back_after_a_round_copied_it_as_succeeded()
 {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            "old-1",
            &member,
            "PENDING",
            "2026-12-01T10:00:00Z",
            true,
        ));
    });
    let (late_list, send_on) = a_list_reads_and_is_held_before_it_keeps(&stack, &member).await;

    stack.world.with(|script| {
        script.old_top_ups[0]["status"] = json!("SUCCEEDED");
        script.old_top_ups[0]["running"] = json!(false);
    });
    assert!(stack.copy_round().await.finished());
    send_on.send(()).unwrap();
    late_list.await.unwrap();

    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [("old-1".to_owned(), "SUCCEEDED".to_owned())]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_read_an_unsettled_top_up_opens_the_copy_again_so_that_the_next_round_copies_how_it_ended()
 {
    let stack = Stack::start().await;
    let member = new_member();
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            "old-1",
            &member,
            "ROLLBACK_UNCONFIRMED",
            "2026-12-01T10:00:00Z",
            false,
        ));
    });
    let (late_list, send_on) = a_list_reads_and_is_held_before_it_keeps(&stack, &member).await;

    stack
        .world
        .with(|script| script.old_top_ups[0]["status"] = json!("FAILED"));
    assert!(stack.copy_round().await.finished());
    assert!(stack.old_top_ups().copied().await.unwrap());
    send_on.send(()).unwrap();
    late_list.await.unwrap();

    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "the list kept a top-up as it was before the round that finished the copy"
    );
    assert!(stack.copy_round().await.finished());
    assert!(stack.old_top_ups().copied().await.unwrap());
    assert_eq!(
        ids_and_statuses(&listed(&stack.route, &member, "").await),
        [("old-1".to_owned(), "FAILED".to_owned())]
    );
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
    let state = serde_json::to_value(wallet_service::adapter::top_up::TopUpState {
        order: order("before-the-list", "77"),
        stage: Stage::Recharged,
    })
    .unwrap();
    sqlx::query("INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('top-up', 'before-the-list', $1, 1, now())")
        .bind(&state)
        .execute(database.pool())
        .await
        .unwrap();

    database
        .migrate(wallet_service::migrations())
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

#[tokio::test]
async fn the_copy_is_not_finished_while_money_service_has_work_of_a_top_up_left_or_does_not_tell() {
    let stack = Stack::start().await;
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            "old-and-settled",
            &new_member(),
            "SUCCEEDED",
            "2026-11-30T10:00:00Z",
            false,
        ));
        script.money_service_has_work_left = 1;
    });

    let with_work_left = stack.copy_round().await;
    assert_eq!(
        with_work_left,
        Round {
            copied: 1,
            running: 0,
            waiting_for_a_person: 0,
            money_service_starts_top_ups: false,
            money_service_drained: false
        }
    );
    assert!(!with_work_left.finished());
    assert!(!stack.old_top_ups().copied().await.unwrap());

    stack.world.with(|script| {
        script.money_service_has_work_left = 0;
        script.money_service_tells_nothing_of_what_is_left = true;
    });
    let told_nothing = stack.copy_round().await;
    assert!(!told_nothing.finished(), "{told_nothing:?}");
    assert!(!stack.old_top_ups().copied().await.unwrap());

    stack
        .world
        .with(|script| script.money_service_tells_nothing_of_what_is_left = false);
    let drained = stack.copy_round().await;
    assert!(drained.finished(), "{drained:?}");
    assert!(stack.old_top_ups().copied().await.unwrap());
}

#[tokio::test]
async fn a_copy_finished_by_the_drain_of_an_earlier_release_is_finished_again_only_by_a_round_of_this_one()
 {
    let stack = Stack::start().await;
    stack.world.with(|script| {
        script.old_top_ups.push(old_top_up(
            "old-and-settled",
            &new_member(),
            "SUCCEEDED",
            "2026-11-30T10:00:00Z",
            false,
        ));
        script.money_service_drains_as_the_release_before = true;
    });

    let read_as_before = stack.copy_round().await;
    assert!(!read_as_before.finished(), "{read_as_before:?}");
    assert!(!stack.old_top_ups().copied().await.unwrap());

    sqlx::query("UPDATE old_top_up_copy SET finished_at = now() - interval '1 day'")
        .execute(&stack.pool)
        .await
        .unwrap();
    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "a copy finished before the drain had a version is not finished"
    );

    stack
        .world
        .with(|script| script.money_service_drains_as_the_release_before = false);
    let read_now = stack.copy_round().await;
    assert!(read_now.finished(), "{read_now:?}");
    assert!(stack.old_top_ups().copied().await.unwrap());
    let finished_again_now: bool =
        sqlx::query_scalar("SELECT finished_at > now() - interval '1 minute' FROM old_top_up_copy")
            .fetch_one(&stack.pool)
            .await
            .unwrap();
    assert!(finished_again_now);

    sqlx::query("UPDATE old_top_up_copy SET finished_at = finished_at + interval '1 second'")
        .execute(&stack.pool)
        .await
        .unwrap();
    assert!(
        !stack.old_top_ups().copied().await.unwrap(),
        "a copy an instance of the release before finished again is not finished"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_instance_opens_a_finished_copy_again_when_money_service_has_work_of_an_old_top_up_left_again()
 {
    let stack = Stack::start().await;
    stack.running_instance().await;
    let copied_within = async |wanted: bool, what: &str| {
        let until = Instant::now() + Duration::from_secs(10);
        while stack.old_top_ups().copied().await.unwrap() != wanted {
            assert!(Instant::now() < until, "{what}");
            sleep(Duration::from_millis(50)).await;
        }
    };
    copied_within(true, "the copy did not finish").await;

    stack
        .world
        .with(|script| script.money_service_has_work_left = 1);
    copied_within(false, "the copy did not open again").await;

    stack
        .world
        .with(|script| script.money_service_has_work_left = 0);
    copied_within(true, "the copy did not finish again").await;
    stack.stop().await;
}
