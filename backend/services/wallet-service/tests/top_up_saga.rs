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
use jaypay_common::{http_client::Url, metrics::Metrics};
use outlast::deadline::{DeadlineWorker, Outcome as Woken};
use outlast::outbox::{Backoff, Dispatcher, DispatcherConfig, Outcome as Sent};
use outlast::saga::Timeouts;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Postgres, serve};
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::top_up::{Begun, Calls, Stage, StartError, TopUp, TopUpOrder, TopUpTiming},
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

struct Stack {
    postgres: Postgres,
    pool: PgPool,
    world: World,
    settings: Settings,
    steps: Dispatcher<Calls>,
    deadlines: DeadlineWorker<Timeouts<TopUp>>,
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
        };
        let pool = database.pool().clone();
        let steps = wallet_service::top_up_steps(
            pool.clone(),
            &settings,
            metrics,
            DispatcherConfig {
                lease: Duration::from_secs(30),
                poll_interval: Duration::from_millis(20),
                backoff: Backoff {
                    first: Duration::from_secs(600),
                    max: Duration::from_secs(600),
                },
                concurrency: 1,
            },
        )
        .unwrap();
        let deadlines = wallet_service::top_up_deadlines(pool.clone(), &settings);
        Self {
            postgres,
            pool,
            world,
            settings,
            steps,
            deadlines,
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
        loop {
            sqlx::query("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
                .execute(&self.pool)
                .await
                .unwrap();
            match self.steps.run_once().await.unwrap() {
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

    async fn stop(self) {
        self.postgres.container.stop().await.unwrap();
    }
}

fn order(request_id: &str, member: &str) -> TopUpOrder {
    TopUpOrder::new(request_id, member, AMOUNT, BANK, ACCOUNT)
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
