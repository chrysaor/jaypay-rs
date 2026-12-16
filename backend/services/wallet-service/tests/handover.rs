mod support;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{approval::Tiers, flow::FlowEvents, http_client::Url, metrics::Metrics};
use outlast::saga::Saga;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Postgres, serve};
use tokio::sync::Semaphore;
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        comparison::{ComparisonGauges, Handover},
        top_up::{Failure, Review, Stage, TopUp, TopUpOrder, TopUpState, TopUpTiming},
    },
};

const AMOUNT: i64 = 5_000;
const STAFF: &str = "operator-kim";
const MEMBER: &str = "1";
const OLD_AT: &str = "2026-11-30T10:00:00Z";
const AN_HOUR: Duration = Duration::from_secs(60 * 60);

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

impl Clone for Gate {
    fn clone(&self) -> Self {
        Self {
            held: self.held.clone(),
            reached: self.reached.clone(),
            open: self.open.clone(),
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
    on_the_ledger: Vec<Value>,
    on_the_ledger_when_read_again: HashMap<String, Option<Value>>,
    the_ledger_does_not_answer: bool,
    old_top_ups: Vec<Value>,
    left: Option<Value>,
    old_top_ups_in_a_page: Option<usize>,
    left_after_the_first_page: Option<Option<Value>>,
    retired_as: Option<String>,
    retired_as_after_the_first_page: Option<Option<String>>,
    legacy: Vec<Value>,
    uses: HashMap<String, String>,
    problems: HashMap<String, Vec<String>>,
}

#[derive(Clone, Default)]
struct World {
    script: Arc<Mutex<Script>>,
    ledger: Gate,
}

fn id_of(top_up: &Value) -> String {
    top_up["requestId"].as_str().unwrap().to_owned()
}

fn chosen(all: &[Value], asked: &HashMap<String, String>) -> Vec<Value> {
    let mut found: Vec<Value> = all
        .iter()
        .filter(|one| match (asked.get("requestId"), asked.get("after")) {
            (Some(only), _) => &id_of(one) == only,
            (None, Some(after)) => &id_of(one) > after,
            (None, None) => true,
        })
        .cloned()
        .collect();
    found.sort_by_key(id_of);
    found
}

async fn ledger_top_ups(
    State(world): State<World>,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    world.ledger.pass().await;
    let script = world.script.lock().unwrap();
    if script.the_ledger_does_not_answer {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let found = match asked
        .get("requestId")
        .and_then(|only| script.on_the_ledger_when_read_again.get(only))
    {
        Some(again) => again.iter().cloned().collect(),
        None => chosen(&script.on_the_ledger, &asked),
    };
    Json(json!({"topUps": found, "next": null})).into_response()
}

async fn old_top_ups(
    State(world): State<World>,
    Query(asked): Query<HashMap<String, String>>,
) -> Response {
    let script = world.script.lock().unwrap();
    let mut found = chosen(&script.old_top_ups, &asked);
    let next = match script.old_top_ups_in_a_page {
        Some(size) if !asked.contains_key("requestId") && found.len() > size => {
            found.truncate(size);
            Some(id_of(&found[size - 1]))
        }
        _ => None,
    };
    let left = match &script.left_after_the_first_page {
        Some(later) if asked.contains_key("after") => later.clone(),
        _ => script.left.clone(),
    };
    let retired_as = match &script.retired_as_after_the_first_page {
        Some(later) if asked.contains_key("after") => later.clone(),
        _ => script.retired_as.clone(),
    };
    let mut page = json!({
        "topUps": found,
        "next": next,
        "startsTopUps": false,
        "requestIdTaken": false,
    });
    if let Some(mut left) = left {
        if let Some(retired_as) = retired_as {
            left["retirementId"] = json!(retired_as);
        }
        page["drain"] = left;
    }
    Json(page).into_response()
}

async fn legacy_top_ups(State(world): State<World>) -> Response {
    let script = world.script.lock().unwrap();
    Json(json!({"topUps": script.legacy, "next": null})).into_response()
}

async fn request_id_used(State(world): State<World>, Path(request_id): Path<String>) -> Response {
    let script = world.script.lock().unwrap();
    let used_as = script
        .uses
        .get(&request_id)
        .cloned()
        .unwrap_or_else(|| "NONE".to_owned());
    let problems = script
        .problems
        .get(&request_id)
        .cloned()
        .unwrap_or_default();
    Json(json!({"requestId": request_id, "use": used_as, "problems": problems})).into_response()
}

const RETIRED: &str = "0193d5a0-0000-7000-8000-000000000572";
const RETIRED_AGAIN: &str = "0193d5a0-0000-7000-8000-000000000573";

fn legacy(request_id: &str, used_as: &str) -> Value {
    json!({"requestId": request_id, "use": used_as})
}

fn on_the_ledger(request_id: &str, status: &str, credited: i64, held: i64) -> Value {
    json!({
        "requestId": request_id, "membershipId": MEMBER, "amount": AMOUNT,
        "status": status, "credited": credited, "held": held,
    })
}

fn old_top_up(request_id: &str, status: &str) -> Value {
    json!({
        "requestId": request_id, "membershipId": MEMBER, "amount": AMOUNT, "status": status,
        "requestedAt": OLD_AT, "running": false, "inReview": false,
    })
}

fn left(messages: i64) -> Value {
    json!({
        "version": 2, "running": 0, "inReview": 0, "unsettled": 0, "held": 0, "refunds": 0,
        "messages": messages, "deadlines": 0, "approvals": 0, "setAside": 0, "notices": 0,
        "unknown": 0, "startsTopUps": false, "drained": messages == 0,
    })
}

const COPY_FINISHED: &str = "UPDATE old_top_up_copy SET finished_at = now(), drain_version = 2, drain_version_finished_at = now()";

fn old_top_up_of(request_id: &str, member: &str, amount: i64, status: &str) -> Value {
    json!({
        "requestId": request_id, "membershipId": member, "amount": amount, "status": status,
        "requestedAt": OLD_AT, "running": false, "inReview": false,
    })
}

struct Stack {
    postgres: Postgres,
    pool: PgPool,
    world: World,
    settings: Settings,
    route: String,
    client: reqwest::Client,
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
        let money = serve(
            Router::new()
                .route("/ledger/top-ups", get(ledger_top_ups))
                .route("/money/old-top-ups", get(old_top_ups))
                .route("/ledger/legacy-top-ups", get(legacy_top_ups))
                .route("/ledger/request-ids/{requestId}", get(request_id_used))
                .with_state(world.clone()),
        )
        .await;
        let settings = Settings {
            membership: Url::parse("http://127.0.0.1:9").unwrap(),
            banking: Url::parse("http://127.0.0.1:9").unwrap(),
            money: Url::parse(&money).unwrap(),
            request_timeout: Duration::from_secs(5),
            timing: TopUpTiming::default(),
            deadline_attempts: 10,
            top_ups_open: true,
            copy_old_top_ups_every: wallet_service::COPY_OLD_TOP_UPS_EVERY,
            approval: Tiers::new(100_000, 1_000_000, 10_000_000).unwrap(),
            approval_waits_at_most: AN_HOUR,
            compare_the_handover_every: AN_HOUR,
            confirm_a_difference_after: Duration::ZERO,
        };
        let pool = database.pool().clone();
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
            client: reqwest::Client::new(),
        }
    }

    fn handover(&self) -> Handover {
        wallet_service::staff(self.pool.clone(), &self.settings, &Metrics::default())
            .unwrap()
            .handover
    }

    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.world.script.lock().unwrap()
    }

    async fn kept_as(&self, stage: Stage, ended: bool) -> String {
        let request_id = Uuid::new_v4().to_string();
        let state = serde_json::to_value(TopUpState {
            order: TopUpOrder::new(&request_id, MEMBER, AMOUNT, "bank", "1234"),
            stage,
        })
        .unwrap();
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at) VALUES ($1, $2, $3, now())",
        )
        .bind(&request_id)
        .bind(MEMBER)
        .bind(AMOUNT)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outlast_saga (kind, id, state, version, started_at, ended_at) \
             VALUES ($1, $2, $3, 1, now(), CASE WHEN $4 THEN now() END)",
        )
        .bind(TopUp::KIND)
        .bind(&request_id)
        .bind(state)
        .bind(ended)
        .execute(&self.pool)
        .await
        .unwrap();
        request_id
    }

    async fn copied(&self, request_id: &str, status: &str) {
        sqlx::query(
            "INSERT INTO top_up (request_id, membership_id, amount, requested_at, copied_status) \
             VALUES ($1, $2, $3, now(), $4)",
        )
        .bind(request_id)
        .bind(MEMBER)
        .bind(AMOUNT)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn execute(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap();
    }

    async fn comparison(&self, comparison_id: i64) -> (bool, Option<String>, Option<i64>) {
        sqlx::query_as(
            "SELECT ended_at IS NOT NULL, failure, differences FROM handover_comparison WHERE comparison_id = $1",
        )
        .bind(comparison_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn differences(&self, comparison_id: i64) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT request_id, kind FROM handover_difference WHERE comparison_id = $1 ORDER BY kind, request_id",
        )
        .bind(comparison_id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn comparisons(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM handover_comparison")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn shown(&self) -> Value {
        let answer = self
            .client
            .get(format!("{}/wallet/handover-comparisons", self.route))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        answer.json().await.unwrap()
    }

    async fn certified_as(&self) -> (Option<String>, Option<i64>) {
        sqlx::query_as("SELECT retirement_id::text, final_comparison_id FROM old_top_up_copy")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn retired_with(&self, old: &[&str]) {
        for request_id in old {
            self.copied(request_id, "SUCCEEDED").await;
        }
        {
            let mut script = self.script();
            script.old_top_ups = old
                .iter()
                .map(|request_id| old_top_up(request_id, "SUCCEEDED"))
                .collect();
            script.legacy = old
                .iter()
                .map(|request_id| legacy(request_id, "LEGACY_TOP_UP"))
                .collect();
            script.left = Some(left(0));
            script.retired_as = Some(RETIRED.to_owned());
        }
        self.execute(COPY_FINISHED).await;
    }

    async fn stop(self) {
        self.postgres.container.stop().await.unwrap();
    }
}

#[tokio::test]
async fn the_comparison_finds_nothing_while_the_books_agree_and_keeps_each_top_up_that_differs() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    let succeeded = stack.kept_as(Stage::Recharged, true).await;
    let failed = stack.kept_as(Stage::RolledBack, true).await;
    let waiting = stack
        .kept_as(
            Stage::ReviewNeeded {
                attempts: 0,
                reason: Review::ChargeRefusedButMoved,
            },
            true,
        )
        .await;
    let running = stack.kept_as(Stage::Charging, false).await;
    stack.copied("old-and-copied", "SUCCEEDED").await;
    {
        let mut script = stack.script();
        script.on_the_ledger = vec![
            on_the_ledger(&succeeded, "SUCCEEDED", AMOUNT, 0),
            on_the_ledger(&failed, "FAILED", 0, 0),
            on_the_ledger(&waiting, "CHARGE_REFUSED_BUT_MOVED", 0, AMOUNT),
            on_the_ledger(&running, "PENDING", 0, 0),
        ];
        script.old_top_ups = vec![old_top_up("old-and-copied", "SUCCEEDED")];
        script.left = Some(left(2));
    }

    let agreed = handover.compare().await.unwrap();

    assert_eq!(agreed.differences, []);
    assert_eq!(
        (agreed.compared, agreed.in_flight, agreed.old_top_ups),
        (3, 1, 1)
    );
    assert_eq!((agreed.succeeded, agreed.succeeded_amount), (1, AMOUNT));
    assert_eq!((agreed.credited, agreed.credited_amount), (1, AMOUNT));
    assert_eq!(
        (
            agreed.waiting_for_a_person,
            agreed.waiting_for_a_person_amount
        ),
        (1, AMOUNT)
    );
    assert_eq!((agreed.held, agreed.held_amount), (1, AMOUNT));
    assert_eq!(
        agreed
            .money_service_left
            .map(|left| (left.messages, left.drained)),
        Some((2, false))
    );

    let only_here = stack.kept_as(Stage::Recharged, true).await;
    let by_both = stack
        .kept_as(Stage::Failed(Failure::ChargeRefused), true)
        .await;
    stack.copied("old-and-changed", "FAILED").await;
    stack.execute(COPY_FINISHED).await;
    {
        let mut script = stack.script();
        script.on_the_ledger[0] = on_the_ledger(&succeeded, "FAILED", 0, 0);
        script
            .on_the_ledger
            .push(on_the_ledger("only-on-the-ledger", "SUCCEEDED", AMOUNT, 0));
        script
            .on_the_ledger
            .push(on_the_ledger(&by_both, "FAILED", 0, 0));
        script.old_top_ups.extend([
            old_top_up("old-and-changed", "SUCCEEDED"),
            old_top_up("old-and-never-copied", "SUCCEEDED"),
            old_top_up(&by_both, "FAILED"),
        ]);
        script.left = Some(left(0));
    }

    let comparison_id = handover.run(None).await.unwrap();

    let mut expected = vec![
        (
            "old-and-changed".to_owned(),
            "OLD_TOP_UP_DIFFERS".to_owned(),
        ),
        (
            "old-and-never-copied".to_owned(),
            "OLD_TOP_UP_NOT_COPIED".to_owned(),
        ),
        (only_here.clone(), "ONLY_IN_WALLET_SERVICE".to_owned()),
        (
            "only-on-the-ledger".to_owned(),
            "ONLY_ON_THE_LEDGER".to_owned(),
        ),
        (by_both.clone(), "RUN_BY_BOTH".to_owned()),
        (succeeded.clone(), "TOP_UP_DIFFERS".to_owned()),
    ];
    expected.sort_by(|one, other| (&one.1, &one.0).cmp(&(&other.1, &other.0)));
    assert_eq!(stack.differences(comparison_id).await, expected);
    assert_eq!(stack.comparison(comparison_id).await, (true, None, Some(6)));
    let shown = stack.shown().await;
    let newest = &shown["comparisons"][0];
    assert_eq!(newest["comparisonId"], comparison_id);
    assert_eq!(newest["differences"], 6);
    assert_eq!(newest["copyFinished"], true);
    assert_eq!(newest["moneyServiceDrained"], true);
    assert_eq!(newest["moneyServiceLeft"], left(0));
    assert_eq!(newest["found"].as_array().unwrap().len(), 6, "{shown}");
    assert!(newest.get("beingMoved").is_none(), "{shown}");

    let gauges = Metrics::default();
    ComparisonGauges::new(&gauges)
        .read(&stack.pool)
        .await
        .unwrap();
    assert!(
        gauges
            .encode()
            .lines()
            .any(|line| line == "jaypay_wallet_handover_differences 6"),
        "{}",
        gauges.encode()
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_difference_gone_when_read_again_is_not_kept_and_a_comparison_that_cannot_read_fails() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    let ended = stack.kept_as(Stage::Recharged, true).await;
    {
        let mut script = stack.script();
        script.on_the_ledger = vec![on_the_ledger(&ended, "PENDING", 0, 0)];
        script.on_the_ledger_when_read_again.insert(
            ended.clone(),
            Some(on_the_ledger(&ended, "SUCCEEDED", AMOUNT, 0)),
        );
    }

    let comparison_id = handover.run(None).await.unwrap();
    assert_eq!(stack.differences(comparison_id).await, []);
    assert_eq!(stack.comparison(comparison_id).await, (true, None, Some(0)));
    let shown = stack.shown().await;
    assert_eq!(shown["comparisons"][0]["moneyServiceDrained"], Value::Null);

    stack.script().the_ledger_does_not_answer = true;
    let failed = handover.run(None).await.unwrap();
    let (ended, failure, differences) = stack.comparison(failed).await;
    assert!(ended);
    assert!(failure.is_some_and(|failure| failure.contains("/ledger/top-ups")));
    assert_eq!(differences, None);
    stack.stop().await;
}

#[tokio::test]
async fn a_comparison_a_person_asks_for_is_answered_at_once_and_goes_on_apart_from_the_request() {
    let stack = Stack::start().await;
    let asking = || {
        stack
            .client
            .post(format!("{}/wallet/handover-comparisons", stack.route))
    };

    let unnamed = asking().send().await.unwrap();
    assert_eq!(unnamed.status(), StatusCode::FORBIDDEN);
    assert_eq!(stack.comparisons().await, 0);

    stack.world.ledger.hold_the_next(1);
    let answer = asking()
        .header("x-jaypay-staff", STAFF)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::ACCEPTED);
    let begun: Value = answer.json().await.unwrap();
    let comparison_id = begun["comparisonId"].as_i64().unwrap();
    assert_eq!(begun, json!({"comparisonId": comparison_id}));
    stack.world.ledger.reached().await;
    assert_eq!(stack.comparison(comparison_id).await, (false, None, None));
    let shown = stack.shown().await;
    assert_eq!(shown["comparisons"][0]["askedBy"], STAFF);
    assert_eq!(shown["comparisons"][0]["endedAt"], Value::Null);

    stack.world.ledger.let_one_through();
    let ended = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if stack.comparison(comparison_id).await.0 {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(ended.is_ok(), "the comparison did not end");
    assert_eq!(stack.comparison(comparison_id).await, (true, None, Some(0)));
    stack.stop().await;
}

#[tokio::test]
async fn a_comparison_that_never_ended_is_closed_by_the_next_one_only_after_ten_minutes() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    let begun_ago = |minutes: i32| {
        let pool = stack.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO handover_comparison (started_at) VALUES (now() - make_interval(mins => $1)) RETURNING comparison_id",
            )
            .bind(minutes)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (long_ago, just_now) = (begun_ago(11).await, begun_ago(9).await);

    let next = handover.run(None).await.unwrap();

    assert_eq!(stack.comparison(next).await, (true, None, Some(0)));
    let (ended, failure, differences) = stack.comparison(long_ago).await;
    assert!(ended);
    assert_eq!(
        failure.as_deref(),
        Some("The comparison did not end within 600 seconds")
    );
    assert_eq!(differences, None);
    assert_eq!(stack.comparison(just_now).await, (false, None, None));

    handover.finish(long_ago).await.unwrap();
    assert_eq!(stack.comparison(long_ago).await.2, None);
    stack.stop().await;
}

#[tokio::test]
async fn one_of_two_instances_compares_when_a_comparison_is_due_and_once_more_after_the_copy_finished()
 {
    let stack = Stack::start().await;
    let (one, two) = (stack.handover(), stack.handover());

    stack.world.ledger.hold_the_next(1);
    let first = tokio::spawn(async move { one.turn(AN_HOUR).await.unwrap() });
    stack.world.ledger.reached().await;
    assert_eq!(two.turn(AN_HOUR).await.unwrap(), None);
    assert_eq!(stack.comparisons().await, 1);
    stack.world.ledger.let_one_through();
    assert!(first.await.unwrap().is_some());

    assert_eq!(two.turn(AN_HOUR).await.unwrap(), None);
    assert_eq!(stack.comparisons().await, 1);

    stack
        .execute("UPDATE handover_comparison SET started_at = started_at - interval '61 minutes'")
        .await;
    assert!(two.turn(AN_HOUR).await.unwrap().is_some());
    assert_eq!(stack.comparisons().await, 2);

    stack.execute(COPY_FINISHED).await;
    assert!(two.turn(AN_HOUR).await.unwrap().is_some());
    assert_eq!(stack.comparisons().await, 3);
    stack
        .execute(
            "UPDATE handover_comparison SET started_at = started_at + interval '1 second' \
             WHERE comparison_id = (SELECT max(comparison_id) FROM handover_comparison)",
        )
        .await;
    stack
        .execute("UPDATE old_top_up_copy SET comparison_claimed_at = now() - interval '3 hours'")
        .await;
    assert_eq!(two.turn(AN_HOUR).await.unwrap(), None);
    assert_eq!(stack.comparisons().await, 3);

    stack.script().the_ledger_does_not_answer = true;
    stack
        .execute("UPDATE old_top_up_copy SET finished_at = now() + interval '1 minute', drain_version_finished_at = now() + interval '1 minute'")
        .await;
    let failed = two.turn(AN_HOUR).await.unwrap().unwrap();
    assert!(stack.comparison(failed).await.1.is_some());
    stack.script().the_ledger_does_not_answer = false;
    assert!(
        two.turn(AN_HOUR).await.unwrap().is_some(),
        "a comparison that failed is tried again without waiting an hour"
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_comparison_is_drained_only_when_every_page_money_service_sent_says_so_in_this_version() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.copied("old-1", "SUCCEEDED").await;
    stack.copied("old-2", "SUCCEEDED").await;
    {
        let mut script = stack.script();
        script.old_top_ups = vec![
            old_top_up("old-1", "SUCCEEDED"),
            old_top_up("old-2", "SUCCEEDED"),
        ];
        script.old_top_ups_in_a_page = Some(1);
        script.left = Some(left(0));
    }
    let drained = |compared: &wallet_service::adapter::comparison::Compared| {
        compared.money_service_left.map(|left| left.drained)
    };

    let every_page_drained = handover.compare().await.unwrap();
    assert_eq!(every_page_drained.old_top_ups, 2);
    assert_eq!(drained(&every_page_drained), Some(true));

    stack.script().left_after_the_first_page = Some(Some(left(1)));
    let second_page_not_drained = handover.compare().await.unwrap();
    assert_eq!(drained(&second_page_not_drained), Some(false));
    assert_eq!(
        second_page_not_drained
            .money_service_left
            .map(|left| left.messages),
        Some(1)
    );

    let mut of_the_release_before = left(0);
    of_the_release_before
        .as_object_mut()
        .unwrap()
        .remove("version");
    stack.script().left_after_the_first_page = Some(Some(of_the_release_before));
    assert_eq!(drained(&handover.compare().await.unwrap()), Some(false));

    let mut of_a_later_release = left(0);
    of_a_later_release["version"] = json!(3);
    stack.script().left_after_the_first_page = Some(Some(of_a_later_release));
    assert_eq!(drained(&handover.compare().await.unwrap()), Some(false));

    stack.script().left_after_the_first_page = Some(None);
    assert_eq!(drained(&handover.compare().await.unwrap()), None);
    stack.stop().await;
}

#[tokio::test]
async fn a_finished_copy_is_compared_both_ways_with_the_old_top_ups_money_service_lists() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    for (request_id, status) in [
        ("same", "SUCCEEDED"),
        ("amount-changed", "SUCCEEDED"),
        ("member-changed", "SUCCEEDED"),
        ("status-changed", "FAILED"),
        ("copied-alone", "SUCCEEDED"),
    ] {
        stack.copied(request_id, status).await;
    }
    {
        let mut script = stack.script();
        script.old_top_ups = vec![
            old_top_up_of("same", MEMBER, AMOUNT, "SUCCEEDED"),
            old_top_up_of("amount-changed", MEMBER, AMOUNT + 1, "SUCCEEDED"),
            old_top_up_of("member-changed", "2", AMOUNT, "SUCCEEDED"),
            old_top_up_of("status-changed", MEMBER, AMOUNT, "SUCCEEDED"),
            old_top_up_of("only-in-money-service", MEMBER, AMOUNT, "SUCCEEDED"),
        ];
        script.left = Some(left(0));
    }

    let while_copying = handover.run(None).await.unwrap();
    assert_eq!(
        stack.differences(while_copying).await,
        [
            ("amount-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
            ("member-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
            ("status-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
        ]
    );

    stack.execute(COPY_FINISHED).await;
    let finished = handover.run(None).await.unwrap();

    assert_eq!(
        stack.differences(finished).await,
        [
            (
                "copied-alone".to_owned(),
                "COPIED_NOT_IN_MONEY_SERVICE".to_owned()
            ),
            ("amount-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
            ("member-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
            ("status-changed".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned()),
            (
                "only-in-money-service".to_owned(),
                "OLD_TOP_UP_NOT_COPIED".to_owned()
            ),
        ]
    );
    let shown = stack.shown().await;
    let alone = shown["comparisons"][0]["found"]
        .as_array()
        .unwrap()
        .iter()
        .find(|found| found["requestId"] == "copied-alone")
        .cloned()
        .unwrap();
    assert_eq!(
        alone,
        json!({
            "requestId": "copied-alone", "kind": "COPIED_NOT_IN_MONEY_SERVICE",
            "walletService": format!("member {MEMBER}, amount {AMOUNT}, status SUCCEEDED"),
            "moneyService": null,
        })
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_copy_finished_by_the_drain_of_an_earlier_release_is_neither_compared_as_finished_nor_counted_as_compared_after_it()
 {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.copied("copied-alone", "SUCCEEDED").await;
    stack.script().left = Some(left(0));
    for sql in [
        "UPDATE old_top_up_copy SET finished_at = now() - interval '2 hours'",
        "INSERT INTO handover_comparison (started_at, ended_at, differences) VALUES (now() - interval '1 hour', now() - interval '1 hour', 0)",
    ] {
        stack.execute(sql).await;
    }
    let age = async || {
        let gauges = Metrics::default();
        ComparisonGauges::new(&gauges)
            .read(&stack.pool)
            .await
            .unwrap();
        gauges
            .encode()
            .lines()
            .find_map(|line| line.strip_prefix("jaypay_wallet_handover_comparison_age_seconds "))
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };

    assert!(age().await >= 3600.0);
    assert!(!handover.compare().await.unwrap().copy_finished);

    stack
        .execute(
            "UPDATE old_top_up_copy SET drain_version = 2, drain_version_finished_at = finished_at",
        )
        .await;
    assert_eq!(age().await, 0.0);
    assert!(handover.compare().await.unwrap().copy_finished);

    stack
        .execute("UPDATE old_top_up_copy SET finished_at = now() - interval '90 minutes'")
        .await;
    assert!(age().await >= 3600.0);
    assert!(!handover.compare().await.unwrap().copy_finished);
    stack.stop().await;
}

#[tokio::test]
async fn a_finished_copy_compared_after_the_retirement_without_a_legacy_difference_is_certified_once()
 {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["old-1", "old-2"]).await;

    let first = handover.run(None).await.unwrap();
    stack.script().retired_as = Some(RETIRED_AGAIN.to_owned());
    let second = handover.run(None).await.unwrap();

    assert_eq!(stack.comparison(first).await, (true, None, Some(0)));
    assert_eq!(stack.comparison(second).await, (true, None, Some(0)));
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(first))
    );
    let shown = stack.shown().await;
    assert_eq!(shown["certification"]["retirementId"], RETIRED, "{shown}");
    assert_eq!(
        shown["certification"]["finalComparisonId"], first,
        "{shown}"
    );
    assert!(shown["certification"]["certifiedAt"].is_string(), "{shown}");
    stack.stop().await;
}

#[tokio::test]
async fn a_copy_is_certified_only_when_the_first_page_already_names_the_retirement_and_every_page_names_the_same()
 {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["old-1", "old-2"]).await;
    stack.script().old_top_ups_in_a_page = Some(1);
    let shown_before_the_retirement = stack.shown().await;

    {
        let mut script = stack.script();
        script.retired_as = None;
        script.retired_as_after_the_first_page = Some(Some(RETIRED.to_owned()));
    }
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    {
        let mut script = stack.script();
        script.retired_as = Some(RETIRED.to_owned());
        script.retired_as_after_the_first_page = Some(Some(RETIRED_AGAIN.to_owned()));
    }
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    {
        let mut script = stack.script();
        script.retired_as_after_the_first_page = Some(None);
    }
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack.script().retired_as_after_the_first_page = None;
    let certified = handover.run(None).await.unwrap();
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(certified))
    );
    assert_eq!(
        shown_before_the_retirement["certification"],
        Value::Null,
        "{shown_before_the_retirement}"
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_legacy_difference_keeps_the_copy_from_being_certified_and_a_difference_of_a_new_top_up_does_not()
 {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["old-1", "old-2"]).await;
    stack.script().old_top_ups[1] = old_top_up("old-2", "FAILED");

    let differs = handover.run(None).await.unwrap();
    assert_eq!(
        stack.differences(differs).await,
        [("old-2".to_owned(), "OLD_TOP_UP_DIFFERS".to_owned())]
    );
    assert_eq!(stack.certified_as().await, (None, None));

    {
        let mut script = stack.script();
        script.old_top_ups[1] = old_top_up("old-2", "SUCCEEDED");
        script.on_the_ledger = vec![on_the_ledger("new-1", "SUCCEEDED", AMOUNT, 0)];
    }
    let new_differs = handover.run(None).await.unwrap();
    assert_eq!(
        stack.differences(new_differs).await,
        [("new-1".to_owned(), "ONLY_ON_THE_LEDGER".to_owned())]
    );
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(new_differs))
    );
    stack.stop().await;
}

#[tokio::test]
async fn the_two_lists_of_old_top_ups_may_differ_only_by_a_direct_credit_before_the_copy_is_certified()
 {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["credit-1", "old-1"]).await;
    stack.script().legacy = vec![legacy("old-1", "LEGACY_TOP_UP")];

    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack
        .script()
        .uses
        .insert("credit-1".to_owned(), "OTHER_CHANGE".to_owned());
    stack.script().legacy.push(legacy("java-1", "UNKNOWN"));
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack.script().legacy = vec![
        legacy("old-1", "LEGACY_TOP_UP"),
        legacy("only-legacy", "LEGACY_TOP_UP"),
    ];
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack.script().legacy = vec![json!({
        "requestId": "old-1", "use": "LEGACY_TOP_UP", "problems": ["JOURNAL_DIFFERS"],
    })];
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack.script().legacy = vec![legacy("old-1", "LEGACY_TOP_UP")];
    stack
        .script()
        .problems
        .insert("credit-1".to_owned(), vec!["RESULT_DIFFERS".to_owned()]);
    handover.run(None).await.unwrap();
    assert_eq!(stack.certified_as().await, (None, None));

    stack.script().problems.clear();
    let certified = handover.run(None).await.unwrap();
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(certified))
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_copy_round_after_the_certification_writes_nothing_and_the_copy_stays_certified() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["old-1"]).await;
    let certified = handover.run(None).await.unwrap();
    let copy = wallet_service::old_top_ups(stack.pool.clone(), &stack.settings, Metrics::default())
        .unwrap();
    let state = async || -> (i64, i64, Option<String>) {
        sqlx::query_as(
            "SELECT copy.rounds, copy.revision, top_up.copied_status FROM old_top_up_copy copy \
             LEFT JOIN top_up ON top_up.request_id = 'old-1'",
        )
        .fetch_one(&stack.pool)
        .await
        .unwrap()
    };
    let before = state().await;
    stack.script().old_top_ups = vec![
        old_top_up("old-1", "FAILED"),
        old_top_up("old-2", "SUCCEEDED"),
    ];

    copy.round().await.unwrap();
    copy.read_those_of(MEMBER).await.unwrap();

    assert_eq!(state().await, before);
    let not_copied: i64 =
        sqlx::query_scalar("SELECT count(*) FROM top_up WHERE request_id = 'old-2'")
            .fetch_one(&stack.pool)
            .await
            .unwrap();
    assert_eq!(not_copied, 0);
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(certified))
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_top_up_of_wallet_service_started_without_a_row_still_gets_one_after_the_certification() {
    let stack = Stack::start().await;
    stack.retired_with(&["old-1"]).await;
    stack.handover().run(None).await.unwrap();
    assert_eq!(stack.certified_as().await.0.as_deref(), Some(RETIRED));
    let started = stack.kept_as(Stage::Recharged, false).await;
    sqlx::query("DELETE FROM top_up WHERE request_id = $1")
        .bind(&started)
        .execute(&stack.pool)
        .await
        .unwrap();
    let copy = wallet_service::old_top_ups(stack.pool.clone(), &stack.settings, Metrics::default())
        .unwrap();
    let turns = tokio::spawn(copy.copy_every(Duration::from_millis(50)));

    let mut kept = 0_i64;
    for _ in 0..200 {
        kept = sqlx::query_scalar("SELECT count(*) FROM top_up WHERE request_id = $1")
            .bind(&started)
            .fetch_one(&stack.pool)
            .await
            .unwrap();
        if kept == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    turns.abort();

    assert_eq!(kept, 1);
    assert_eq!(stack.certified_as().await.0.as_deref(), Some(RETIRED));
    stack.stop().await;
}

#[tokio::test]
async fn a_copy_that_changed_while_it_was_compared_is_not_certified_by_that_comparison() {
    let stack = Stack::start().await;
    let handover = stack.handover();
    stack.retired_with(&["old-1"]).await;
    stack.world.ledger.hold_the_next(1);

    let comparing = {
        let handover = handover.clone();
        tokio::spawn(async move { handover.run(None).await.unwrap() })
    };
    stack.world.ledger.reached().await;
    stack
        .execute("UPDATE old_top_up_copy SET revision = revision + 1")
        .await;
    stack.world.ledger.let_one_through();
    let changed = comparing.await.unwrap();

    assert_eq!(stack.comparison(changed).await, (true, None, Some(0)));
    assert_eq!(stack.certified_as().await, (None, None));
    let certified = handover.run(None).await.unwrap();
    assert_eq!(
        stack.certified_as().await,
        (Some(RETIRED.to_owned()), Some(certified))
    );
    stack.stop().await;
}

#[tokio::test]
async fn a_copy_is_certified_with_all_three_of_its_columns_or_none() {
    let stack = Stack::start().await;

    let half = sqlx::query("UPDATE old_top_up_copy SET certified_at = now()")
        .execute(&stack.pool)
        .await;

    assert!(half.is_err());
    stack.stop().await;
}
