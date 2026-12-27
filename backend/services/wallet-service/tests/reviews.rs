mod support;

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    approval::Tiers, consumer::Handler, flow::FlowEvents, http_client::Url, metrics::Metrics,
};
use money_service::{adapter::facts::EntryPosted, domain::Entry};
use outlast::saga::Saga;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Postgres, serve};
use time::OffsetDateTime;
use tokio::sync::Semaphore;
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        reviews::{LookedForOwners, OwnersRound, ReviewGauges, Reviews, owners_counted},
        top_up::{Review, Stage, TopUp, TopUpOrder, TopUpState, TopUpTiming},
    },
};

const AMOUNT: i64 = 5_000;
const ALONE_UP_TO: i64 = 100_000;
const STAFF: &str = "operator-kim";
const SECOND: &str = "operator-lee";
const HELD_CHARGE: &str = "CHARGE_REFUSED_BUT_MOVED";
const HELD_REFUND: &str = "ROLLBACK_UNCONFIRMED";

#[derive(Clone)]
struct Gate {
    held: Arc<AtomicUsize>,
    reached: Arc<Semaphore>,
    open: Arc<Semaphore>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            held: Arc::default(),
            reached: Arc::new(Semaphore::new(0)),
            open: Arc::new(Semaphore::new(0)),
        }
    }
}

impl Gate {
    fn hold_the_next(&self, calls: usize) {
        self.held.store(calls, Ordering::SeqCst);
    }

    async fn pass(&self) {
        let held = self
            .held
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if held {
            self.reached.add_permits(1);
            self.open.acquire().await.unwrap().forget();
        }
    }

    async fn reached(&self) {
        self.reached.acquire().await.unwrap().forget();
    }

    fn let_one_through(&self) {
        self.open.add_permits(1);
    }
}

#[derive(Default)]
struct Script {
    charge: Option<(&'static str, Option<i64>)>,
    charge_of: HashMap<String, Option<(&'static str, Option<i64>)>>,
    refunds: VecDeque<Option<&'static str>>,
    refunds_asked: usize,
    inquiries: usize,
    ledger: HashMap<String, (String, i64)>,
    money_service: HashMap<String, (&'static str, &'static str, i64)>,
    credits: usize,
    releases: usize,
    lose_the_next_answer_of_the_ledger: bool,
    refuse_the_next_step_of_the_ledger: bool,
}

#[derive(Clone, Default)]
struct World {
    script: Arc<Mutex<Script>>,
    bank: Gate,
    inquiries: Gate,
    ledger: Gate,
}

async fn inquire(State(world): State<World>, Json(sent): Json<Value>) -> Response {
    world.inquiries.pass().await;
    let mut script = world.script.lock().unwrap();
    script.inquiries += 1;
    let charge = sent["requestId"]
        .as_str()
        .and_then(|asked| asked.strip_prefix("recharge-"))
        .and_then(|request_id| script.charge_of.get(request_id).copied())
        .unwrap_or(script.charge);
    match charge {
        Some((outcome, amount)) => Json(json!({
            "requestId": sent["requestId"],
            "outcome": outcome,
            "moneyAmount": amount,
        }))
        .into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn rollback(State(world): State<World>, Json(sent): Json<Value>) -> Response {
    let answer = {
        let mut script = world.script.lock().unwrap();
        script.refunds_asked += 1;
        script.refunds.pop_front().flatten()
    };
    world.bank.pass().await;
    match answer {
        Some(outcome) => Json(json!({
            "rechargeRequestId": sent["rechargeRequestId"],
            "outcome": outcome,
        }))
        .into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn use_of_a_request_id(
    State(world): State<World>,
    Path(request_id): Path<String>,
) -> Json<Value> {
    let started = world
        .script
        .lock()
        .unwrap()
        .money_service
        .get(&request_id)
        .copied();
    Json(match started {
        Some((used, status, amount)) => json!({
            "requestId": request_id,
            "use": used,
            "amount": amount,
            "status": status,
        }),
        None => json!({"requestId": request_id, "use": "NONE", "amount": null, "status": null}),
    })
}

async fn ledger_top_up(State(world): State<World>, Path(request_id): Path<String>) -> Response {
    match world.script.lock().unwrap().ledger.get(&request_id) {
        Some((status, amount)) => Json(json!({
            "requestId": request_id,
            "membershipId": "1",
            "amount": amount,
            "status": status,
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ledger_step(
    State(world): State<World>,
    Path((request_id, step)): Path<(String, String)>,
    Json(sent): Json<Value>,
) -> Response {
    world.ledger.pass().await;
    let mut script = world.script.lock().unwrap();
    let refused =
        |error: &str| (StatusCode::CONFLICT, Json(json!({"error": error}))).into_response();
    if std::mem::take(&mut script.refuse_the_next_step_of_the_ledger) {
        return refused("TOP_UP_STEP_REFUSED");
    }
    let Some((status, amount)) = script.ledger.get(&request_id).cloned() else {
        return refused("TOP_UP_OPENED_ELSEWHERE");
    };
    let held = match sent["held"].as_str() {
        Some("REFUSED_CHARGE") => HELD_CHARGE,
        Some("REFUND_UNCONFIRMED") => HELD_REFUND,
        _ => return refused("INVALID_TOP_UP_STEP"),
    };
    let settled = match step.as_str() {
        "credit" => "SUCCEEDED",
        "release" => "FAILED",
        _ => return refused("INVALID_TOP_UP_STEP"),
    };
    let answer = if status == held && sent["amount"] == amount {
        script
            .ledger
            .insert(request_id.clone(), (settled.to_owned(), amount));
        match settled {
            "SUCCEEDED" => script.credits += 1,
            _ => script.releases += 1,
        }
        "NOW"
    } else if status == settled {
        "BEFORE"
    } else {
        return refused("TOP_UP_STEP_REFUSED");
    };
    if std::mem::take(&mut script.lose_the_next_answer_of_the_ledger) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Json(json!({"requestId": request_id, "status": settled, "answer": answer})).into_response()
}

async fn alone(Json(_): Json<Value>) -> Json<Value> {
    Json(json!({"recorded": true, "totalBefore": 0, "total_before": 0}))
}

struct Stack {
    postgres: Postgres,
    pool: PgPool,
    world: World,
    settings: Settings,
    route: String,
    reviews: Arc<Reviews>,
    approvals: Arc<wallet_service::adapter::staff_routes::ReviewApprovals>,
    client: reqwest::Client,
}

#[derive(Debug, PartialEq, Eq)]
struct Moved {
    refunds_asked_of_the_bank: usize,
    credits_on_the_ledger: usize,
    releases_on_the_ledger: usize,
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
        let world = World::default();
        let banking = serve(
            Router::new()
                .route("/banking/firmbanking/inquire", post(inquire))
                .route("/banking/firmbanking/recharge/rollback", post(rollback))
                .with_state(world.clone()),
        )
        .await;
        let money = serve(
            Router::new()
                .route("/ledger/top-ups/{requestId}", get(ledger_top_up))
                .route("/ledger/top-ups/{requestId}/{step}", post(ledger_step))
                .route("/ledger/staff-alone-actions", post(alone))
                .route("/ledger/request-ids/{request_id}", get(use_of_a_request_id))
                .with_state(world.clone()),
        )
        .await;
        let settings = Settings {
            membership: Url::parse("http://127.0.0.1:9").unwrap(),
            banking: Url::parse(&banking).unwrap(),
            money: Url::parse(&money).unwrap(),
            request_timeout: Duration::from_secs(5),
            timing: TopUpTiming::default(),
            deadline_attempts: 10,
            approval: Tiers::new(ALONE_UP_TO, 1_000_000, 10_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            ledger_pass: wallet_service::adapter::ledger_pass::PassTiming::default(),
        };
        let pool = database.pool().clone();
        let staff = wallet_service::staff(pool.clone(), &settings, &metrics).unwrap();
        let (reviews, approvals) = (staff.reviews.clone(), staff.approvals.clone());
        let (flow, _waiting) = FlowEvents::waiting();
        let route = serve(
            wallet_service::serving(metrics, database, &settings, flow, None)
                .unwrap()
                .service,
        )
        .await;
        Self {
            postgres,
            pool,
            world,
            settings,
            route,
            reviews,
            approvals,
            client: reqwest::Client::new(),
        }
    }

    async fn ended_as(&self, stage: Stage, amount: i64) -> String {
        let request_id = Uuid::new_v4().to_string();
        let state = serde_json::to_value(TopUpState::new(
            TopUpOrder::new(&request_id, "1", amount, "bank", "1234"),
            stage,
        ))
        .unwrap();
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at) VALUES ($1, '1', $2, now())",
        )
        .bind(&request_id)
        .bind(amount)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outlast_saga (kind, id, state, version, started_at, ended_at) VALUES ($1, $2, $3, 1, now(), now())",
        )
        .bind(TopUp::KIND)
        .bind(&request_id)
        .bind(state)
        .execute(&self.pool)
        .await
        .unwrap();
        request_id
    }

    async fn in_review_of(&self, reason: Review, amount: i64) -> String {
        let request_id = self
            .ended_as(
                Stage::ReviewNeeded {
                    attempts: 0,
                    reason,
                },
                amount,
            )
            .await;
        let held = match reason {
            Review::ChargeRefusedButMoved => HELD_CHARGE,
            _ => HELD_REFUND,
        };
        self.on_the_ledger(&request_id, held, amount);
        request_id
    }

    async fn in_review(&self, reason: Review) -> String {
        self.in_review_of(reason, AMOUNT).await
    }

    async fn looked_for_owners(&self) -> LookedForOwners {
        assert!(matches!(
            self.reviews.look_for_owners().await.unwrap(),
            OwnersRound::Looked { .. }
        ));
        owners_counted(&self.pool).await.unwrap()
    }

    async fn refused_by_the_ledger(&self) -> String {
        self.ended_as(
            Stage::LedgerRefused {
                step: wallet_service::adapter::ledger::LedgerStep::Hold(
                    wallet_service::adapter::ledger::Held::RefusedCharge,
                ),
                error: "TOP_UP_OPENED_ELSEWHERE".to_owned(),
            },
            AMOUNT,
        )
        .await
    }

    fn inquiries(&self) -> usize {
        self.script().inquiries
    }

    fn on_the_ledger(&self, request_id: &str, status: &str, amount: i64) {
        self.script()
            .ledger
            .insert(request_id.to_owned(), (status.to_owned(), amount));
    }

    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.world.script.lock().unwrap()
    }

    fn the_bank_moved(&self, amount: i64) {
        self.script().charge = Some(("REFUSED_BUT_MOVED", Some(amount)));
    }

    fn the_bank_answers_refunds(&self, answers: &[Option<&'static str>]) {
        self.script().refunds.extend(answers.iter().copied());
    }

    fn acting(&self, staff: &str, path: &str, body: Value) -> reqwest::RequestBuilder {
        let mut body = body;
        body["reasonCode"] = json!("SYSTEM_FAULT");
        body["reference"] = json!("CASE-1");
        body["reason"] = json!("The statement of the bank");
        self.client
            .post(format!("{}{path}", self.route))
            .header("x-jaypay-staff", staff)
            .json(&body)
    }

    async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    fn resolving(&self, request_id: &str, outcome: &str) -> reqwest::RequestBuilder {
        self.acting(
            STAFF,
            &format!("/wallet/reviews/{request_id}/resolve"),
            json!({"outcome": outcome}),
        )
    }

    async fn resolve(&self, request_id: &str, outcome: &str) -> (StatusCode, Value) {
        Self::sent(self.resolving(request_id, outcome)).await
    }

    fn asking(&self, request_id: &str) -> reqwest::RequestBuilder {
        self.acting(
            STAFF,
            &format!("/wallet/reviews/{request_id}/ask-again"),
            json!({}),
        )
    }

    async fn ask_again(&self, request_id: &str) -> (StatusCode, Value) {
        Self::sent(self.asking(request_id)).await
    }

    async fn refused(&self, request_id: &str, outcome: &str, error: &str) {
        let (status, body) = self.resolve(request_id, outcome).await;
        assert_eq!(status, StatusCode::CONFLICT, "{outcome} {body}");
        assert_eq!(body["error"], error, "{outcome} {body}");
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        Self::sent(self.client.get(format!("{}{path}", self.route))).await
    }

    async fn state(&self, request_id: &str) -> Value {
        sqlx::query_scalar("SELECT state FROM outlast_saga WHERE kind = $1 AND id = $2")
            .bind(TopUp::KIND)
            .bind(request_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn status(&self, request_id: &str) -> &'static str {
        serde_json::from_value::<TopUpState>(self.state(request_id).await)
            .unwrap()
            .stage
            .status()
    }

    async fn kept(&self, request_id: &str) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT action, outcome, observed FROM top_up_review_action WHERE request_id = $1 ORDER BY action_id",
        )
        .bind(request_id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn pending(&self, request_id: &str) -> Option<String> {
        sqlx::query_scalar("SELECT action FROM top_up_review_pending WHERE request_id = $1")
            .bind(request_id)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
    }

    async fn the_lease_is_over(&self, request_id: &str) {
        let over = sqlx::query(
            "UPDATE top_up_review_pending SET leased_until = now() - interval '1 second' WHERE request_id = $1",
        )
        .bind(request_id)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(over.rows_affected(), 1, "no action is pending");
    }

    fn moved(&self) -> Moved {
        let script = self.script();
        Moved {
            refunds_asked_of_the_bank: script.refunds_asked,
            credits_on_the_ledger: script.credits,
            releases_on_the_ledger: script.releases,
        }
    }

    async fn gauges(&self) -> String {
        let metrics = Metrics::default();
        ReviewGauges::new(&metrics).read(&self.pool).await.unwrap();
        metrics.encode()
    }

    async fn stop(self) {
        self.postgres.container.stop().await.unwrap();
    }
}

fn row(action: &str, outcome: &str, observed: Option<&str>) -> (String, String, Option<String>) {
    (
        action.to_owned(),
        outcome.to_owned(),
        observed.map(str::to_owned),
    )
}

const NOTHING_MOVED: Moved = Moved {
    refunds_asked_of_the_bank: 0,
    credits_on_the_ledger: 0,
    releases_on_the_ledger: 0,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_charge_that_moved_is_charged_once_the_bank_confirms_the_transfer_and_its_amount()
{
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.the_bank_moved(AMOUNT);

    let (status, body) = stack.resolve(&request_id, "CHARGED").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "CHARGED");
    assert_eq!(body["status"], "SUCCEEDED");
    assert_eq!(stack.status(&request_id).await, "SUCCEEDED");
    assert_eq!(
        stack.script().inquiries,
        2,
        "once before the approval is asked for and once before the action begins"
    );
    assert_eq!(
        stack.moved(),
        Moved {
            credits_on_the_ledger: 1,
            ..NOTHING_MOVED
        }
    );
    assert_eq!(
        stack.kept(&request_id).await,
        [row("RESOLVE", "CHARGED", None)]
    );
    assert_eq!(stack.pending(&request_id).await, None);
    stack.refused(&request_id, "CHARGED", "NOT_IN_REVIEW").await;
    stack
        .refused(&request_id, "REFUNDED", "NOT_IN_REVIEW")
        .await;
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_does_not_confirm_or_that_moved_another_amount_is_not_charged() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;

    stack
        .refused(&request_id, "CHARGED", "CHARGE_NOT_CONFIRMED")
        .await;
    stack.script().charge = Some(("NO_TRANSFER", None));
    stack
        .refused(&request_id, "CHARGED", "CHARGE_NOT_CONFIRMED")
        .await;
    stack.script().charge = Some(("PENDING", Some(AMOUNT)));
    stack
        .refused(&request_id, "CHARGED", "CHARGE_NOT_CONFIRMED")
        .await;
    stack.the_bank_moved(AMOUNT + 1);
    stack
        .refused(&request_id, "CHARGED", "CHARGE_OF_ANOTHER_AMOUNT")
        .await;

    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    assert_eq!(stack.moved(), NOTHING_MOVED);
    assert_eq!(stack.kept(&request_id).await, []);
    assert_eq!(stack.pending(&request_id).await, None);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_keeps_the_code_the_bank_refused_the_charge_with_whatever_a_person_does() {
    let stack = Stack::start().await;
    let refused = stack.in_review(Review::ChargeRefusedButMoved).await;
    sqlx::query("UPDATE outlast_saga SET state = state || $2 WHERE id = $1")
        .bind(&refused)
        .bind(json!({"refusal": "LIMIT_EXCEEDED"}))
        .execute(&stack.pool)
        .await
        .unwrap();
    let before = stack.state(&refused).await;
    stack.the_bank_answers_refunds(&[Some("UNCONFIRMED")]);

    let (status, body) = stack.ask_again(&refused).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let asked = stack.state(&refused).await;
    assert_eq!(asked["refusal"], "LIMIT_EXCEEDED");
    assert_eq!(asked["order"], before["order"]);
    assert_ne!(asked["stage"], before["stage"]);

    stack.the_bank_answers_refunds(&[Some("FINISHED")]);
    let (status, body) = stack.ask_again(&refused).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refunded = stack.state(&refused).await;
    assert_eq!(refunded["stage"], "RolledBack");
    assert_eq!(refunded["refusal"], "LIMIT_EXCEEDED");
    assert_eq!(refunded["order"], before["order"]);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_has_not_settled_is_neither_charged_nor_refunded() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::RefundUnconfirmed).await;
    stack.the_bank_moved(AMOUNT);
    stack.the_bank_answers_refunds(&[Some("UNCONFIRMED"), None]);

    for asked in 0..3 {
        stack
            .refused(&request_id, "CHARGED", "REFUND_NOT_SETTLED")
            .await;
        stack
            .refused(&request_id, "REFUNDED", "REFUND_NOT_SETTLED")
            .await;
        match asked {
            0 => {
                let (status, body) = stack.ask_again(&request_id).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["outcome"], "UNCONFIRMED");
                assert_eq!(body["attempts"], 1);
            }
            1 => {
                let (status, body) = stack.ask_again(&request_id).await;
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
                assert_eq!(body["error"], "NOT_CONFIRMED");
            }
            _ => {}
        }
    }

    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 2,
            ..NOTHING_MOVED
        }
    );
    assert_eq!(
        stack.kept(&request_id).await,
        [
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "UNCONFIRMED", Some("UNCONFIRMED")),
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "NOT_ANSWERED", Some("NOT_ANSWERED")),
        ]
    );
    assert_eq!(stack.pending(&request_id).await, None);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_keeps_the_intent_before_the_bank_is_called_and_the_answer_whatever_became_of_the_top_up()
 {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::RefundUnconfirmed).await;
    stack.the_bank_answers_refunds(&[Some("FINISHED"), Some("FINISHED")]);
    stack.world.bank.hold_the_next(1);

    let stale = tokio::spawn(Stack::sent(stack.asking(&request_id)));
    stack.world.bank.reached().await;

    assert_eq!(
        stack.kept(&request_id).await,
        [row("ASK_AGAIN", "REQUESTED", Some("REQUESTED"))]
    );
    assert_eq!(
        stack.pending(&request_id).await.as_deref(),
        Some("ASK_AGAIN")
    );
    let (status, running) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{running}");
    assert_eq!(running["error"], "REVIEW_ACTION_RUNNING");

    stack.the_lease_is_over(&request_id).await;
    let (status, finished) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{finished}");
    assert_eq!(finished["outcome"], "FINISHED");
    assert_eq!(stack.status(&request_id).await, "FAILED");
    let before = stack.kept(&request_id).await;

    stack.world.bank.let_one_through();
    let (status, late) = stale.await.unwrap();

    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(stack.status(&request_id).await, "FAILED");
    let after = stack.kept(&request_id).await;
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(
        after[before.len()..],
        [row("ASK_AGAIN", "FINISHED", Some("FINISHED"))],
        "the late answer of the bank is kept"
    );
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 2,
            credits_on_the_ledger: 0,
            releases_on_the_ledger: 1,
        }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_finished_is_released_and_never_charged() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.the_bank_moved(AMOUNT);
    stack.the_bank_answers_refunds(&[Some("FINISHED")]);
    stack.script().refuse_the_next_step_of_the_ledger = true;

    let (status, body) = stack.ask_again(&request_id).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REFUND_NOT_RELEASED");
    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    assert_eq!(stack.pending(&request_id).await, None);
    stack
        .refused(&request_id, "CHARGED", "REFUNDED_BY_THE_BANK")
        .await;
    assert_eq!(stack.moved().credits_on_the_ledger, 0);

    let (status, body) = stack.resolve(&request_id, "REFUNDED").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.status(&request_id).await, "FAILED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 1,
            credits_on_the_ledger: 0,
            releases_on_the_ledger: 1,
        }
    );
    assert_eq!(
        stack.kept(&request_id).await,
        [
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "FINISHED", Some("FINISHED")),
            row("RESOLVE", "REFUNDED", None),
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_refused_for_good_is_charged_or_refunded_by_a_person() {
    let stack = Stack::start().await;
    let charged = stack.in_review(Review::RefundRefused).await;
    let refunded = stack.in_review(Review::RefundRefused).await;
    stack.the_bank_moved(AMOUNT);
    stack.the_bank_answers_refunds(&[Some("REFUSED"), Some("REFUSED")]);
    for request_id in [&charged, &refunded] {
        stack
            .refused(request_id, "CHARGED", "REFUND_NOT_SETTLED")
            .await;
        let (status, body) = stack.ask_again(request_id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["outcome"], "REFUSED");
        assert_eq!(body["status"], "REVIEW_NEEDED");
    }

    let (status, body) = stack.resolve(&charged, "CHARGED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = stack.resolve(&refunded, "REFUNDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert_eq!(stack.status(&charged).await, "SUCCEEDED");
    assert_eq!(stack.status(&refunded).await, "FAILED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 2,
            credits_on_the_ledger: 1,
            releases_on_the_ledger: 1,
        }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_of_the_bank_that_conflict_close_every_route_and_are_shown_to_a_person() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::RefundUnconfirmed).await;
    stack.the_bank_moved(AMOUNT);
    stack.the_bank_answers_refunds(&[Some("REFUSED"), Some("FINISHED")]);
    let (status, body) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        stack
            .gauges()
            .await
            .contains("jaypay_wallet_top_up_refund_evidence_conflicts 0")
    );

    let (status, body) = stack.ask_again(&request_id).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REFUND_EVIDENCE_CONFLICTS");
    stack
        .refused(&request_id, "CHARGED", "REFUND_EVIDENCE_CONFLICTS")
        .await;
    stack
        .refused(&request_id, "REFUNDED", "REFUND_EVIDENCE_CONFLICTS")
        .await;
    let (status, body) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REFUND_EVIDENCE_CONFLICTS");
    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 2,
            ..NOTHING_MOVED
        }
    );
    assert_eq!(stack.pending(&request_id).await, None);
    assert!(
        stack
            .gauges()
            .await
            .contains("jaypay_wallet_top_up_refund_evidence_conflicts 1")
    );

    let (status, found) = stack.get(&format!("/wallet/reviews/{request_id}")).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["requestId"], request_id.as_str());
    assert_eq!(found["refundSafety"], "CONFLICT");
    assert_eq!(found["ledger"]["ownedByWalletService"], true);
    assert_eq!(found["ledger"]["status"], HELD_REFUND);
    assert_eq!(found["bank"]["charge"], "MOVED");
    let observed: Vec<&str> = found["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|action| action["observed"].as_str())
        .collect();
    assert_eq!(observed, ["REQUESTED", "REFUSED", "REQUESTED", "FINISHED"]);
    assert_eq!(found["actions"][1]["staff"], STAFF);
    assert_eq!(found["actions"][1]["reference"], "CASE-1");
    assert!(found["actions"][1]["actedAt"].is_string());
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_worker_whose_lease_is_over_changes_nothing_once_the_same_action_took_its_place() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.the_bank_moved(AMOUNT);
    stack.world.ledger.hold_the_next(1);

    let stale = tokio::spawn(Stack::sent(stack.resolving(&request_id, "CHARGED")));
    stack.world.ledger.reached().await;

    assert_eq!(stack.pending(&request_id).await.as_deref(), Some("CHARGED"));
    for outcome in ["CHARGED", "REFUNDED"] {
        stack
            .refused(&request_id, outcome, "REVIEW_ACTION_RUNNING")
            .await;
    }
    let (status, running) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{running}");
    assert_eq!(running["error"], "REVIEW_ACTION_RUNNING");

    stack.the_lease_is_over(&request_id).await;
    assert!(
        stack
            .gauges()
            .await
            .contains("jaypay_wallet_top_up_review_actions_not_finished 1")
    );
    stack
        .refused(&request_id, "REFUNDED", "REVIEW_ACTION_NOT_FINISHED")
        .await;
    let (status, other) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REVIEW_ACTION_NOT_FINISHED");
    assert_eq!(stack.moved(), NOTHING_MOVED);

    let (status, taken_over) = stack.resolve(&request_id, "CHARGED").await;
    assert_eq!(status, StatusCode::OK, "{taken_over}");
    assert_eq!(stack.status(&request_id).await, "SUCCEEDED");

    stack.world.ledger.let_one_through();
    let (status, late) = stale.await.unwrap();

    assert_eq!(status, StatusCode::CONFLICT, "{late}");
    assert_eq!(late["error"], "REVIEW_ACTION_RUNNING");
    assert_eq!(stack.status(&request_id).await, "SUCCEEDED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 0,
            credits_on_the_ledger: 1,
            releases_on_the_ledger: 0,
        }
    );
    assert_eq!(
        stack.kept(&request_id).await,
        [row("RESOLVE", "CHARGED", None)]
    );
    assert_eq!(stack.pending(&request_id).await, None);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credit_whose_answer_was_lost_is_finished_only_by_the_same_action() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.the_bank_moved(AMOUNT);
    stack.script().lose_the_next_answer_of_the_ledger = true;

    let (status, lost) = stack.resolve(&request_id, "CHARGED").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{lost}");
    assert_eq!(lost["error"], "NOT_CONFIRMED");
    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    assert_eq!(stack.pending(&request_id).await.as_deref(), Some("CHARGED"));
    stack
        .refused(&request_id, "REFUNDED", "REVIEW_ACTION_RUNNING")
        .await;
    stack.the_lease_is_over(&request_id).await;
    stack
        .refused(&request_id, "REFUNDED", "REVIEW_ACTION_NOT_FINISHED")
        .await;
    let (status, other) = stack.ask_again(&request_id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REVIEW_ACTION_NOT_FINISHED");

    let (status, finished) = stack.resolve(&request_id, "CHARGED").await;

    assert_eq!(status, StatusCode::OK, "{finished}");
    assert_eq!(stack.status(&request_id).await, "SUCCEEDED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 0,
            credits_on_the_ledger: 1,
            releases_on_the_ledger: 0,
        }
    );
    assert_eq!(
        stack.kept(&request_id).await,
        [row("RESOLVE", "CHARGED", None)]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_the_ledger_does_not_keep_for_wallet_service_is_not_settled_or_asked_about_here() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.script().ledger.clear();
    stack.the_bank_moved(AMOUNT);

    stack
        .refused(&request_id, "CHARGED", "TOP_UP_OWNED_ELSEWHERE")
        .await;
    stack
        .refused(&request_id, "REFUNDED", "TOP_UP_OWNED_ELSEWHERE")
        .await;
    let (status, body) = stack.ask_again(&request_id).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UP_OWNED_ELSEWHERE");
    assert_eq!(stack.moved(), NOTHING_MOVED);
    assert_eq!(stack.kept(&request_id).await, []);
    assert_eq!(stack.status(&request_id).await, "REVIEW_NEEDED");
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn money_the_ledger_credited_or_released_is_not_asked_back_or_settled_again() {
    let stack = Stack::start().await;
    let credited = stack.in_review(Review::RefundUnconfirmed).await;
    let released = stack.in_review(Review::RefundRefused).await;
    stack.on_the_ledger(&credited, "SUCCEEDED", AMOUNT);
    stack.on_the_ledger(&released, "FAILED", AMOUNT);
    stack.the_bank_moved(AMOUNT);

    for request_id in [&credited, &released] {
        let (status, body) = stack.ask_again(request_id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], "NOT_HELD_ON_THE_LEDGER");
    }

    assert_eq!(stack.moved(), NOTHING_MOVED);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resolution_above_what_one_person_settles_waits_for_an_approval_and_is_carried_out_by_the_same_rule()
 {
    let stack = Stack::start().await;
    let amount = ALONE_UP_TO + 1;
    let charged = stack
        .in_review_of(Review::ChargeRefusedButMoved, amount)
        .await;
    let overtaken = stack
        .in_review_of(Review::ChargeRefusedButMoved, amount)
        .await;
    stack.the_bank_moved(amount);
    let mut approvals = Vec::new();
    for request_id in [&charged, &overtaken] {
        let (status, waiting) = stack.resolve(request_id, "CHARGED").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{waiting}");
        approvals.push(waiting["approvalId"].as_i64().unwrap());
        let (status, again) = stack.resolve(request_id, "CHARGED").await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");
        assert_eq!(again["error"], "APPROVAL_ALREADY_OPEN");
    }
    assert_eq!(stack.moved(), NOTHING_MOVED);
    stack.the_bank_answers_refunds(&[Some("FINISHED")]);
    stack.script().refuse_the_next_step_of_the_ledger = true;
    let (status, body) = stack.ask_again(&overtaken).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    for approval_id in &approvals {
        let (status, approved) = Stack::sent(stack.acting(
            SECOND,
            &format!("/wallet/approvals/{approval_id}/approve"),
            json!({}),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{approved}");
    }
    stack.approvals.sweep().await.unwrap();

    assert_eq!(stack.status(&charged).await, "SUCCEEDED");
    assert_eq!(stack.status(&overtaken).await, "REVIEW_NEEDED");
    assert_eq!(
        stack.moved(),
        Moved {
            refunds_asked_of_the_bank: 1,
            credits_on_the_ledger: 1,
            releases_on_the_ledger: 0,
        }
    );
    let under: Option<i64> = sqlx::query_scalar(
        "SELECT approval_id FROM top_up_review_action WHERE request_id = $1 AND action = 'RESOLVE'",
    )
    .bind(&charged)
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(under, Some(approvals[0]));
    let ended: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status, outcome FROM approval_request ORDER BY approval_id")
            .fetch_all(&stack.pool)
            .await
            .unwrap();
    assert_eq!(
        ended,
        [
            ("CARRIED_OUT".to_owned(), Some("CHARGED".to_owned())),
            (
                "OVERTAKEN".to_owned(),
                Some("REFUNDED_BY_THE_BANK".to_owned())
            ),
        ]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fact_of_the_ledger_that_comes_after_a_person_settled_the_top_up_changes_nothing() {
    let stack = Stack::start().await;
    let request_id = stack.in_review(Review::ChargeRefusedButMoved).await;
    stack.the_bank_moved(AMOUNT);
    let (status, body) = stack.resolve(&request_id, "CHARGED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (flow, _waiting) = FlowEvents::waiting();
    let entries = wallet_service::ledger_entries(stack.pool.clone(), &stack.settings, flow);

    for entry in [
        Entry::recharge_released(&request_id, AMOUNT),
        Entry::recharge_held(&request_id, AMOUNT),
        Entry::bank_to_wallet(&request_id, "1", AMOUNT),
    ] {
        let envelope = EntryPosted::of(&entry, OffsetDateTime::now_utc())
            .envelope(&Uuid::new_v4().to_string())
            .unwrap();
        entries
            .handle(Some(&serde_json::to_vec(&envelope).unwrap()))
            .await
            .unwrap();
    }

    assert_eq!(stack.status(&request_id).await, "SUCCEEDED");
    assert_eq!(
        stack.kept(&request_id).await,
        [row("RESOLVE", "CHARGED", None)]
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reviews_list_what_waits_with_what_was_done_and_what_is_safe_to_do() {
    let stack = Stack::start().await;
    let waiting = stack.in_review(Review::RefundUnconfirmed).await;
    let refused = stack
        .ended_as(
            Stage::LedgerRefused {
                step: wallet_service::adapter::ledger::LedgerStep::Credit,
                error: "TOP_UP_OPENED_ELSEWHERE".to_owned(),
            },
            AMOUNT,
        )
        .await;
    stack.ended_as(Stage::Recharged, AMOUNT).await;
    stack.the_bank_answers_refunds(&[Some("UNCONFIRMED")]);
    stack.ask_again(&waiting).await;

    let (status, listed) = stack.get("/wallet/reviews").await;

    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["nextAfter"], Value::Null);
    assert_eq!(listed["total"], 2);
    let reviews = listed["reviews"].as_array().unwrap();
    assert_eq!(reviews.len(), 2, "{listed}");
    assert_eq!(reviews[0]["requestId"], waiting.as_str());
    assert_eq!(reviews[0]["status"], "REVIEW_NEEDED");
    assert_eq!(reviews[0]["reason"], "REFUND_UNCONFIRMED");
    assert_eq!(reviews[0]["refundSafety"], "UNKNOWN");
    assert_eq!(reviews[0]["attempts"], 1);
    assert_eq!(reviews[0]["actions"].as_array().unwrap().len(), 2);
    assert_eq!(reviews[1]["requestId"], refused.as_str());
    assert_eq!(reviews[1]["status"], "LEDGER_REFUSED");
    assert_eq!(reviews[1]["error"], "TOP_UP_OPENED_ELSEWHERE");
    let gauges = stack.gauges().await;
    assert!(
        gauges.contains("jaypay_wallet_top_ups_waiting_for_a_person 1"),
        "{gauges}"
    );
    assert!(
        gauges.contains("jaypay_wallet_top_ups_ledger_refused 1"),
        "{gauges}"
    );
    let (status, unknown) = stack.get("/wallet/reviews/not-a-top-up").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_the_ledger_refused_whose_charge_moved_and_that_the_ledger_keeps_for_nobody_here_is_counted_and_shown()
 {
    let stack = Stack::start().await;
    let refused = |error: &str| Stage::LedgerRefused {
        step: wallet_service::adapter::ledger::LedgerStep::Hold(
            wallet_service::adapter::ledger::Held::RefusedCharge,
        ),
        error: error.to_owned(),
    };
    let unowned = stack
        .ended_as(refused("TOP_UP_OPENED_ELSEWHERE"), AMOUNT)
        .await;
    let owned = stack.ended_as(refused("TOP_UP_STEP_REFUSED"), AMOUNT).await;
    stack.on_the_ledger(&owned, "SUCCEEDED", AMOUNT + 700);
    let credited_by_money_service = stack
        .ended_as(refused("TOP_UP_OPENED_ELSEWHERE"), AMOUNT + 700)
        .await;
    let started_with_another_amount = stack
        .ended_as(refused("TOP_UP_OPENED_ELSEWHERE"), AMOUNT + 700)
        .await;
    {
        let mut script = stack.script();
        script.money_service.insert(
            credited_by_money_service.clone(),
            ("LEGACY_TOP_UP", "SUCCEEDED", AMOUNT + 700),
        );
        script.money_service.insert(
            started_with_another_amount.clone(),
            ("LEGACY_TOP_UP", "FAILED", AMOUNT),
        );
    }
    stack.the_bank_moved(AMOUNT + 700);

    assert_eq!(stack.looked_for_owners().await.found, 2);

    let (_, found) = stack
        .get(&format!("/wallet/reviews/{credited_by_money_service}"))
        .await;
    assert_eq!(found["movedWithoutAnOwner"], false, "{found}");
    assert_eq!(found["moneyService"]["status"], "SUCCEEDED");
    assert_eq!(found["moneyService"]["amount"], AMOUNT + 700);
    let (_, found) = stack
        .get(&format!("/wallet/reviews/{started_with_another_amount}"))
        .await;
    assert_eq!(found["movedWithoutAnOwner"], true, "{found}");
    assert_eq!(found["moneyService"]["status"], "FAILED");
    assert_eq!(found["moneyService"]["amount"], AMOUNT);

    let (status, found) = stack.get(&format!("/wallet/reviews/{unowned}")).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["status"], "LEDGER_REFUSED");
    assert_eq!(found["amount"], AMOUNT);
    assert_eq!(found["movedWithoutAnOwner"], true);
    assert_eq!(found["ledger"]["ownedByWalletService"], false);
    assert_eq!(found["moneyService"]["started"], false);
    assert_eq!(found["bank"]["charge"], "MOVED");
    assert_eq!(found["bank"]["amount"], AMOUNT + 700);
    let (_, found) = stack.get(&format!("/wallet/reviews/{owned}")).await;
    assert_eq!(found["movedWithoutAnOwner"], false);
    for request_id in [&unowned, &owned] {
        stack.refused(request_id, "CHARGED", "NOT_IN_REVIEW").await;
        stack.refused(request_id, "REFUNDED", "NOT_IN_REVIEW").await;
        let (status, body) = stack.ask_again(request_id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], "NOT_IN_REVIEW");
    }
    assert_eq!(stack.moved(), NOTHING_MOVED);
    stack.script().charge = Some(("NO_TRANSFER", None));
    assert_eq!(stack.looked_for_owners().await.found, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_top_up_the_ledger_refused_is_looked_at_however_many_came_before_it() {
    let stack = Stack::start().await;
    let refused = || Stage::LedgerRefused {
        step: wallet_service::adapter::ledger::LedgerStep::Hold(
            wallet_service::adapter::ledger::Held::RefusedCharge,
        ),
        error: "TOP_UP_OPENED_ELSEWHERE".to_owned(),
    };
    let before = wallet_service::adapter::reviews::UNOWNED_CHECKED_AT_ONCE * 2 + 1;
    let mut older = Vec::new();
    for _ in 0..before {
        older.push(stack.ended_as(refused(), AMOUNT).await);
    }
    sqlx::query("UPDATE outlast_saga SET ended_at = now() - interval '1 day' WHERE id = ANY($1)")
        .bind(&older)
        .execute(&stack.pool)
        .await
        .unwrap();
    let newest = stack.ended_as(refused(), AMOUNT).await;
    {
        let mut script = stack.script();
        script.charge = Some(("NO_TRANSFER", None));
        script
            .charge_of
            .insert(newest.clone(), Some(("APPLIED", Some(AMOUNT))));
    }

    let looked = stack.looked_for_owners().await;

    assert_eq!(looked.found, 1);
    assert_eq!(looked.not_checked, 0);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_nobody_answers_about_is_counted_apart_and_the_others_are_still_looked_at() {
    let stack = Stack::start().await;
    let refused = || Stage::LedgerRefused {
        step: wallet_service::adapter::ledger::LedgerStep::Hold(
            wallet_service::adapter::ledger::Held::RefusedCharge,
        ),
        error: "TOP_UP_OPENED_ELSEWHERE".to_owned(),
    };
    let unanswered = stack.ended_as(refused(), AMOUNT).await;
    let pending = stack.ended_as(refused(), AMOUNT).await;
    let unowned = stack.ended_as(refused(), AMOUNT).await;
    {
        let mut script = stack.script();
        script.charge = Some(("APPLIED", Some(AMOUNT)));
        script.charge_of.insert(unanswered, None);
        script
            .charge_of
            .insert(pending, Some(("PENDING", Some(AMOUNT))));
    }

    let looked = stack.looked_for_owners().await;

    assert_eq!(looked.found, 1, "{unowned}");
    assert_eq!(looked.not_checked, 2);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_found_without_an_owner_stays_counted_while_nobody_answers_about_it() {
    let stack = Stack::start().await;
    let unowned = stack.refused_by_the_ledger().await;
    stack.the_bank_moved(AMOUNT);
    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 1,
            not_checked: 0
        }
    );

    stack.script().charge = None;
    let looked = stack.looked_for_owners().await;

    assert_eq!(
        looked,
        LookedForOwners {
            found: 1,
            not_checked: 1
        },
        "{unowned}"
    );
    let gauges = stack.gauges().await;
    assert!(
        gauges.contains("jaypay_wallet_top_ups_moved_without_an_owner 1"),
        "{gauges}"
    );
    assert!(
        gauges.contains("jaypay_wallet_top_ups_not_checked_for_an_owner 1"),
        "{gauges}"
    );
    let kept: (String, Option<i64>, bool) = sqlx::query_as(
        "SELECT verdict, moved_amount, failure IS NOT NULL FROM top_up_owner_check WHERE request_id = $1",
    )
    .bind(&unowned)
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(kept, ("BY_NOBODY".to_owned(), Some(AMOUNT), true));

    stack.the_bank_moved(AMOUNT);
    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 1,
            not_checked: 0
        }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_whose_owner_is_settled_is_not_asked_about_again() {
    let stack = Stack::start().await;
    let kept_by_the_ledger = stack.refused_by_the_ledger().await;
    stack.on_the_ledger(&kept_by_the_ledger, "SUCCEEDED", AMOUNT);
    let refused_by_the_bank = stack.refused_by_the_ledger().await;
    let credited_by_money_service = stack.refused_by_the_ledger().await;
    {
        let mut script = stack.script();
        script.charge = Some(("APPLIED", Some(AMOUNT)));
        script
            .charge_of
            .insert(refused_by_the_bank.clone(), Some(("REFUSED", None)));
        script.money_service.insert(
            credited_by_money_service.clone(),
            ("LEGACY_TOP_UP", "SUCCEEDED", AMOUNT),
        );
    }
    assert_eq!(stack.looked_for_owners().await, LookedForOwners::default());
    assert_eq!(stack.inquiries(), 2);

    {
        let mut script = stack.script();
        script.ledger.clear();
        script.charge_of.clear();
        script.money_service.clear();
    }
    let looked = stack.looked_for_owners().await;

    assert_eq!(looked, LookedForOwners::default());
    assert_eq!(stack.inquiries(), 2);
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_the_bank_has_no_transfer_of_or_that_money_service_still_runs_is_asked_about_again()
 {
    let stack = Stack::start().await;
    let no_transfer = stack.refused_by_the_ledger().await;
    let run_by_money_service = stack.refused_by_the_ledger().await;
    {
        let mut script = stack.script();
        script.charge = Some(("APPLIED", Some(AMOUNT)));
        script
            .charge_of
            .insert(no_transfer.clone(), Some(("NO_TRANSFER", None)));
        script.money_service.insert(
            run_by_money_service.clone(),
            ("LEGACY_TOP_UP", "PENDING", AMOUNT),
        );
    }
    assert_eq!(stack.looked_for_owners().await, LookedForOwners::default());
    assert_eq!(stack.inquiries(), 2);

    stack
        .script()
        .charge_of
        .insert(no_transfer.clone(), Some(("APPLIED", Some(AMOUNT))));
    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 1,
            not_checked: 0
        }
    );
    assert_eq!(stack.inquiries(), 4);

    stack.script().money_service.insert(
        run_by_money_service.clone(),
        ("LEGACY_TOP_UP", "FAILED", AMOUNT),
    );
    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 2,
            not_checked: 0
        }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_money_service_names_as_one_of_wallet_service_has_an_owner_once_it_keeps_money() {
    let stack = Stack::start().await;
    let mut kept = Vec::new();
    for status in [
        "SUCCEEDED",
        "CHARGE_REFUSED_BUT_MOVED",
        "ROLLBACK_UNCONFIRMED",
    ] {
        let on_the_ledger = stack.refused_by_the_ledger().await;
        let kept_since = stack.refused_by_the_ledger().await;
        stack.on_the_ledger(&on_the_ledger, status, AMOUNT);
        for request_id in [on_the_ledger, kept_since] {
            stack
                .script()
                .money_service
                .insert(request_id.clone(), ("WALLET_TOP_UP", status, AMOUNT));
            kept.push(request_id);
        }
    }
    stack.the_bank_moved(AMOUNT);

    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 0,
            not_checked: 0
        }
    );
    for request_id in &kept {
        let (_, found) = stack.get(&format!("/wallet/reviews/{request_id}")).await;
        assert_eq!(found["movedWithoutAnOwner"], false, "{found}");
        assert_eq!(
            found["moneyService"],
            json!({"started": false, "status": null, "amount": null}),
            "{found}"
        );
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_use_of_the_ledger_that_is_no_old_top_up_owns_nothing_and_one_it_does_not_settle_is_asked_again()
 {
    let stack = Stack::start().await;
    let direct_credit = stack.refused_by_the_ledger().await;
    let voided = stack.refused_by_the_ledger().await;
    let not_settled = stack.refused_by_the_ledger().await;
    stack.the_bank_moved(AMOUNT);
    {
        let mut script = stack.script();
        for (request_id, used, status) in [
            (&direct_credit, "OTHER_CHANGE", "SUCCEEDED"),
            (&voided, "LEGACY_TOP_UP", "VOIDED"),
            (&not_settled, "UNKNOWN", "SUCCEEDED"),
        ] {
            script
                .money_service
                .insert(request_id.clone(), (used, status, AMOUNT));
        }
    }

    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 2,
            not_checked: 1
        }
    );
    for (request_id, moved) in [
        (&direct_credit, json!(true)),
        (&voided, json!(true)),
        (&not_settled, Value::Null),
    ] {
        let (_, found) = stack.get(&format!("/wallet/reviews/{request_id}")).await;
        assert_eq!(found["movedWithoutAnOwner"], moved, "{found}");
    }

    stack
        .script()
        .money_service
        .insert(not_settled, ("LEGACY_TOP_UP", "SUCCEEDED", AMOUNT));
    assert_eq!(
        stack.looked_for_owners().await,
        LookedForOwners {
            found: 2,
            not_checked: 0
        }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_look_at_once_ask_about_a_top_up_once() {
    let stack = Stack::start().await;
    stack.refused_by_the_ledger().await;
    stack.the_bank_moved(AMOUNT);
    let metrics = Metrics::default();
    let other = wallet_service::staff(
        stack.postgres.database(&metrics).await.pool().clone(),
        &stack.settings,
        &metrics,
    )
    .unwrap()
    .reviews;
    stack.world.inquiries.hold_the_next(1);
    let first = tokio::spawn({
        let reviews = stack.reviews.clone();
        async move { reviews.look_for_owners().await }
    });
    stack.world.inquiries.reached().await;

    let second = other.look_for_owners().await.unwrap();

    assert_eq!(second, OwnersRound::LeftToAnother);
    stack.world.inquiries.let_one_through();
    assert_eq!(
        first.await.unwrap().unwrap(),
        OwnersRound::Looked { asked: 1 }
    );
    assert_eq!(stack.inquiries(), 1);
    assert_eq!(
        owners_counted(&stack.pool).await.unwrap(),
        LookedForOwners {
            found: 1,
            not_checked: 0
        }
    );
    assert_eq!(
        other.look_for_owners().await.unwrap(),
        OwnersRound::Looked { asked: 1 }
    );
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_without_an_owner_that_the_ledger_or_money_service_takes_later_is_no_longer_counted()
 {
    let stack = Stack::start().await;
    let taken_by_the_ledger = stack.refused_by_the_ledger().await;
    let taken_by_money_service = stack.refused_by_the_ledger().await;
    stack.the_bank_moved(AMOUNT);
    assert_eq!(stack.looked_for_owners().await.found, 2);

    stack.on_the_ledger(&taken_by_the_ledger, "SUCCEEDED", AMOUNT);
    assert_eq!(stack.looked_for_owners().await.found, 1);

    stack.script().money_service.insert(
        taken_by_money_service,
        ("LEGACY_TOP_UP", "SUCCEEDED", AMOUNT),
    );
    assert_eq!(stack.looked_for_owners().await, LookedForOwners::default());
    let asked = stack.inquiries();
    assert_eq!(stack.looked_for_owners().await, LookedForOwners::default());
    assert_eq!(stack.inquiries(), asked);
    stack.stop().await;
}

#[test]
fn the_actions_kept_are_only_ever_added() {
    let adapters = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut read = 0;
    let mut left = vec![adapters];
    while let Some(directory) = left.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let text: String = source.split_whitespace().collect::<Vec<_>>().join(" ");
            read += 1;
            for changing in [
                "UPDATE top_up_review_action",
                "DELETE FROM top_up_review_action",
                "TRUNCATE top_up_review_action",
                "INTO top_up_review_action (request_id, action, outcome, observed, staff, reason_code, reason, reference, approval_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT",
            ] {
                assert!(
                    !text.to_lowercase().contains(&changing.to_lowercase()),
                    "{} changes a kept action: {changing}",
                    path.display()
                );
            }
        }
    }
    assert!(read > 5);
    let migrations = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(migrations).unwrap() {
        let source = std::fs::read_to_string(entry.unwrap().path())
            .unwrap()
            .to_lowercase();
        assert!(
            !source.contains("trigger"),
            "the actions are kept by the code, not by a trigger"
        );
        assert!(!source.contains("update top_up_review_action"));
        assert!(!source.contains("delete from top_up_review_action"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reviews_page_to_the_end_of_the_queue_and_name_each_top_up_once() {
    let stack = Stack::start().await;
    let mut waiting = Vec::new();
    for _ in 0..5 {
        waiting.push(stack.in_review(Review::RefundUnconfirmed).await);
    }
    sqlx::query(
        "UPDATE outlast_saga SET ended_at = '2026-12-20T00:00:00.123456Z' WHERE id = ANY($1)",
    )
    .bind(&waiting[1..4])
    .execute(&stack.pool)
    .await
    .unwrap();
    let mut expected = waiting[1..4].to_vec();
    expected.sort();
    expected.extend([waiting[0].clone(), waiting[4].clone()]);

    let (mut seen, mut pages) = (Vec::new(), 0);
    let mut path = "/wallet/reviews?size=2".to_owned();
    loop {
        let (status, page) = stack.get(&path).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["total"], 5);
        pages += 1;
        seen.extend(
            page["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|review| review["requestId"].as_str().unwrap().to_owned()),
        );
        match page["nextAfter"].as_str() {
            Some(after) => path = format!("/wallet/reviews?size=2&after={after}"),
            None => break,
        }
    }

    assert_eq!(pages, 3);
    assert_eq!(seen, expected);
    for refused in ["size=0", "size=201", "after=x", "before=1", "size=2&size=3"] {
        let (status, body) = stack.get(&format!("/wallet/reviews?{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{refused}");
    }
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_alone_cannot_hide_a_charge_without_an_owner() {
    let stack = Stack::start().await;
    let id = stack.refused_by_the_ledger().await;
    stack.the_bank_moved(AMOUNT);
    stack.on_the_ledger(&id, "PENDING", AMOUNT);
    assert_eq!(stack.looked_for_owners().await.found, 1);
    let (_, detail) = stack.get(&format!("/wallet/reviews/{id}")).await;
    assert_eq!(detail["movedWithoutAnOwner"], true, "{detail}");
    stack.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_or_a_void_money_service_names_as_one_of_wallet_service_owns_no_charge() {
    let stack = Stack::start().await;
    stack.the_bank_moved(AMOUNT);
    for (found, status) in [(1, "PENDING"), (2, "FAILED")] {
        let id = stack.refused_by_the_ledger().await;
        stack.on_the_ledger(&id, status, AMOUNT);
        stack
            .script()
            .money_service
            .insert(id.clone(), ("WALLET_TOP_UP", status, AMOUNT));
        assert_eq!(
            stack.looked_for_owners().await,
            LookedForOwners {
                found,
                not_checked: 0
            },
            "{status}"
        );
        let (_, detail) = stack.get(&format!("/wallet/reviews/{id}")).await;
        assert_eq!(detail["movedWithoutAnOwner"], true, "{detail}");
    }
    stack.stop().await;
}
