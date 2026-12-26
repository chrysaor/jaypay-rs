mod support;

use std::time::Duration;

use jaypay_common::{
    approval::Tiers,
    flow::FlowEvents,
    http_client::Url,
    instant,
    jobs::{self, Admitted, StartedBy},
    metrics::Metrics,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    passes::{AT_ONCE, Stack, Worker},
    serve,
};
use time::OffsetDateTime;
use uuid::Uuid;
use wallet_service::{
    Settings,
    adapter::{
        ledger_pass::{JOB, PassTiming, Stepped},
        top_up::TopUpTiming,
    },
};

const HOURLY: PassTiming = PassTiming {
    start_every: Duration::from_secs(60 * 60),
    ..AT_ONCE
};
const OPERATOR: &str = "operator-kim";
const ADMIN: &str = "admin-lee";
const ACTIONS: [&str; 3] = ["pause", "resume", "run-now"];

struct Desk {
    stack: Stack,
    worker: Worker,
    instances: [String; 2],
    client: reqwest::Client,
}

fn refused((status, body): (StatusCode, Value), expected: StatusCode, error: &str) {
    assert_eq!(
        (status, &body["error"]),
        (expected, &json!(error)),
        "{body}"
    );
}

fn done((status, body): (StatusCode, Value)) -> Value {
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn because(reason: &str) -> Value {
    json!({
        "requestKey": Uuid::now_v7().to_string(),
        "reasonCode": "SYSTEM_FAULT",
        "reason": reason,
        "reference": "OPS-1038",
    })
}

fn with(mut body: Value, name: &str, value: Value) -> Value {
    body[name] = value;
    body
}

fn without(mut body: Value, name: &str) -> Value {
    body.as_object_mut().unwrap().remove(name);
    body
}

fn states(job: &Value) -> Vec<&str> {
    job["states"]
        .as_array()
        .unwrap_or_else(|| panic!("{job}"))
        .iter()
        .map(|state| state.as_str().unwrap())
        .collect()
}

impl Desk {
    async fn open() -> Self {
        let stack = Stack::start().await;
        let nowhere = Url::parse("http://127.0.0.1:9").unwrap();
        let settings = Settings {
            membership: nowhere.clone(),
            banking: nowhere,
            money: Url::parse(&stack.money.url).unwrap(),
            request_timeout: Duration::from_secs(5),
            timing: TopUpTiming::default(),
            deadline_attempts: 10,
            approval: Tiers::new(100_000, 1_000_000, 10_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(3600),
            ledger_pass: HOURLY,
            jobs_run: jaypay_common::jobs::Placement::Here,
        };
        let mut instances = Vec::new();
        for _ in 0..2 {
            let metrics = Metrics::default();
            let database = stack._postgres.database(&metrics).await;
            let (flow, _waiting) = FlowEvents::waiting();
            let app = wallet_service::serving(metrics, database, &settings, flow, None).unwrap();
            instances.push(serve(app.service).await);
        }
        Self {
            worker: stack.timed("a", HOURLY),
            instances: instances.try_into().unwrap(),
            client: reqwest::Client::new(),
            stack,
        }
    }

    async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    fn getting(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.instances[0]))
            .header("x-jaypay-staff", OPERATOR)
    }

    async fn get(&self, path: &str) -> Value {
        done(Self::sent(self.getting(path)).await)
    }

    async fn job(&self) -> Value {
        self.get(&format!("/wallet/jobs/{JOB}")).await
    }

    fn asking(&self, at: usize, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/wallet/jobs/{JOB}/{action}", self.instances[at]))
            .json(body)
    }

    async fn act(&self, staff: &str, action: &str, body: &Value) -> (StatusCode, Value) {
        Self::sent(self.asking(0, action, body).header("x-jaypay-staff", staff)).await
    }

    async fn in_the_database(&self, after: &str) -> String {
        let at: OffsetDateTime =
            sqlx::query_scalar("SELECT clock_timestamp() + $1::text::interval")
                .bind(after)
                .fetch_one(&self.stack.pool)
                .await
                .unwrap();
        instant::text(at)
    }

    async fn pausing(&self, reason: &str, long: &str) -> Value {
        with(
            because(reason),
            "until",
            json!(self.in_the_database(long).await),
        )
    }

    async fn paused(&self) -> Value {
        let body = self
            .pausing("the ledger is restored tonight", "1 hour")
            .await;
        done(self.act(ADMIN, "pause", &body).await)
    }

    async fn kept(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT to_jsonb(change) FROM scheduled_job_change change ORDER BY change_id",
        )
        .fetch_all(&self.stack.pool)
        .await
        .unwrap()
    }

    async fn looked(&self) -> Admitted {
        jobs::admit(&self.stack.pool, &*self.worker).await.unwrap()
    }

    async fn the_pass_of_this_hour_ended(&self) {
        let turned = self.worker.turn().await.unwrap();
        assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_check_is_listed_as_a_job_with_its_schedule_and_what_it_does_now() {
    let desk = Desk::open().await;

    let listed = desk.get("/wallet/jobs").await;
    let jobs = listed["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1, "{listed}");
    let idle = &jobs[0];
    assert_eq!(idle["name"], JOB);
    assert_eq!(idle["periodSeconds"], 3600);
    assert_eq!(idle["offsetSeconds"], 0);
    assert_eq!(states(idle), ["IDLE"]);
    for nothing in ["paused", "runAsked", "openRun"] {
        assert_eq!(idle[nothing], Value::Null, "{idle}");
    }
    let (read, next) = ["readAt", "nextSlotAt"]
        .map(|name| instant::parse(idle[name].as_str().unwrap()).unwrap())
        .into();
    assert!(
        next > read && next <= read + Duration::from_secs(3600),
        "{idle}"
    );
    assert_eq!((next.minute(), next.second(), next.nanosecond()), (0, 0, 0));
    assert_eq!(desk.job().await["name"], JOB);
    refused(
        Desk::sent(desk.getting("/wallet/jobs/check-nothing")).await,
        StatusCode::NOT_FOUND,
        "JOB_NOT_FOUND",
    );

    let pass = desk.worker.leased().await.unwrap().unwrap();
    let running = desk.job().await;
    assert_eq!(states(&running), ["RUNNING"]);
    let open = &running["openRun"];
    assert_eq!(open["runId"], pass.pass_id, "{running}");
    assert_eq!(open["startedBy"], "TIMER");
    assert_eq!(open["leasedBy"], "a");
    assert_eq!(open["stopAskedByChange"], Value::Null);

    desk.stack.lease_runs_out().await;
    assert_eq!(states(&desk.job().await), ["WAITING"]);
    sqlx::query(
        "UPDATE top_up_ledger_pass SET moved_at = clock_timestamp() - interval '601 seconds'",
    )
    .execute(&desk.stack.pool)
    .await
    .unwrap();
    assert_eq!(states(&desk.job().await), ["STALLED"]);

    let pause = desk.paused().await;
    let stopping = desk.job().await;
    assert_eq!(states(&stopping), ["PAUSED", "STOPPING"]);
    assert_eq!(states(&pause["job"]), ["PAUSED", "STOPPING"]);
    assert_eq!(stopping["paused"], pause["change"]);
    assert_eq!(
        stopping["openRun"]["stopAskedByChange"],
        pause["change"]["changeId"]
    );

    desk.the_pass_of_this_hour_ended().await;
    let paused = desk.job().await;
    assert_eq!(states(&paused), ["PAUSED"]);
    assert_eq!(paused["openRun"], Value::Null);

    let resume = done(
        desk.act(OPERATOR, "resume", &because("the ledger is back"))
            .await,
    );
    assert_eq!(states(&resume["job"]), ["IDLE"]);
    assert_eq!(resume["job"]["paused"], Value::Null);

    let run = done(
        desk.act(OPERATOR, "run-now", &because("compare what the pause left"))
            .await,
    );
    assert_eq!(states(&run["job"]), ["RUN_ASKED"]);
    assert_eq!(run["job"]["runAsked"], run["change"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_action_on_the_job_is_taken_without_a_staff_member_a_reason_and_a_key() {
    let desk = Desk::open().await;
    let whole = desk
        .pausing("the ledger is restored tonight", "1 hour")
        .await;

    for action in ACTIONS {
        refused(
            Desk::sent(desk.asking(0, action, &whole)).await,
            StatusCode::FORBIDDEN,
            "STAFF_NOT_NAMED",
        );
        refused(
            desk.act(ADMIN, action, &without(whole.clone(), "reason"))
                .await,
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_REQUIRED",
        );
        refused(
            desk.act(
                ADMIN,
                action,
                &with(whole.clone(), "reasonCode", json!("BECAUSE")),
            )
            .await,
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_CODE_UNKNOWN",
        );
        for key in [
            Value::Null,
            json!(""),
            json!("  "),
            json!("k".repeat(101)),
            json!(7),
        ] {
            refused(
                desk.act(ADMIN, action, &with(whole.clone(), "requestKey", key))
                    .await,
                StatusCode::BAD_REQUEST,
                "INVALID_REQUEST_KEY",
            );
        }
        refused(
            desk.act(ADMIN, action, &without(whole.clone(), "requestKey"))
                .await,
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST_KEY",
        );
        let unknown = desk
            .client
            .post(format!(
                "{}/wallet/jobs/check-nothing/{action}",
                desk.instances[0]
            ))
            .header("x-jaypay-staff", ADMIN)
            .json(&whole);
        refused(
            Desk::sent(unknown).await,
            StatusCode::NOT_FOUND,
            "JOB_NOT_FOUND",
        );
    }

    assert_eq!(desk.kept().await, Vec::<Value>::new());
    assert_eq!(states(&desk.job().await), ["IDLE"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_needs_an_end_after_now_and_at_most_seven_days_later() {
    let desk = Desk::open().await;
    let whole = desk
        .pausing("the ledger is restored tonight", "1 hour")
        .await;

    refused(
        desk.act(ADMIN, "pause", &without(whole.clone(), "until"))
            .await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAUSE_UNTIL",
    );
    for until in [
        Value::Null,
        json!(""),
        json!("tomorrow"),
        json!("2026-12-27"),
        json!(7),
    ] {
        refused(
            desk.act(ADMIN, "pause", &with(whole.clone(), "until", until))
                .await,
            StatusCode::BAD_REQUEST,
            "INVALID_PAUSE_UNTIL",
        );
    }
    for long in ["-1 second", "7 days 1 minute", "400 days"] {
        let until = json!(desk.in_the_database(long).await);
        refused(
            desk.act(ADMIN, "pause", &with(whole.clone(), "until", until))
                .await,
            StatusCode::BAD_REQUEST,
            "PAUSE_TOO_LONG",
        );
    }
    assert_eq!(desk.kept().await, Vec::<Value>::new());

    let until = desk.in_the_database("6 days 23 hours").await;
    let pause = done(
        desk.act(ADMIN, "pause", &with(whole.clone(), "until", json!(until)))
            .await,
    );
    assert_eq!(pause["change"]["action"], "PAUSE");
    assert_eq!(
        instant::parse(pause["change"]["pausedUntil"].as_str().unwrap()),
        instant::parse(&until).map(instant::rounded_to_micros)
    );
    assert_eq!(states(&pause["job"]), ["PAUSED"]);
    assert_eq!(desk.looked().await, Admitted::Paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_key_sent_again_answers_the_change_that_was_kept_and_another_request_under_it_is_refused()
 {
    let desk = Desk::open().await;
    let asked = desk
        .pausing("the ledger is restored tonight", "1 hour")
        .await;

    let first = done(desk.act(ADMIN, "pause", &asked).await);
    let again = done(desk.act(ADMIN, "pause", &asked).await);
    assert_eq!(again["change"], first["change"]);
    assert_eq!(desk.kept().await.len(), 1);

    let another_reason = with(asked.clone(), "reason", json!("another reason"));
    let another_end = with(
        asked.clone(),
        "until",
        json!(desk.in_the_database("2 hours").await),
    );
    for (staff, action, body) in [
        (ADMIN, "pause", &another_reason),
        (ADMIN, "pause", &another_end),
        (OPERATOR, "pause", &asked),
        (ADMIN, "resume", &asked),
        (ADMIN, "run-now", &asked),
    ] {
        refused(
            desk.act(staff, action, body).await,
            StatusCode::CONFLICT,
            "REQUEST_KEY_REUSED",
        );
    }
    assert_eq!(desk.kept().await.len(), 1);

    let resuming = because("the ledger is back");
    let resumed = done(desk.act(OPERATOR, "resume", &resuming).await);
    let again = done(desk.act(OPERATOR, "resume", &resuming).await);
    assert_eq!(again["change"], resumed["change"]);
    assert_eq!(states(&again["job"]), ["IDLE"]);
    assert_eq!(desk.kept().await.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_asked_to_pause_at_once_keep_one_change_under_one_key_and_one_pause_under_two()
 {
    let desk = Desk::open().await;

    for round in 1..=5 {
        let asked = desk
            .pausing("the ledger is restored tonight", "1 hour")
            .await;
        let both = [0, 1].map(|at| {
            Desk::sent(
                desk.asking(at, "pause", &asked)
                    .header("x-jaypay-staff", ADMIN),
            )
        });
        let [first, second] = both;
        let (first, second) = tokio::join!(first, second);
        let (first, second) = (done(first), done(second));
        assert_eq!(first["change"], second["change"]);
        assert_eq!(desk.kept().await.len(), round);
    }

    let [one, other] = [
        desk.pausing("the ledger is restored tonight", "1 hour")
            .await,
        desk.pausing("the bank is down", "2 hours").await,
    ];
    let (first, second) = tokio::join!(
        Desk::sent(
            desk.asking(0, "pause", &one)
                .header("x-jaypay-staff", ADMIN)
        ),
        Desk::sent(
            desk.asking(1, "pause", &other)
                .header("x-jaypay-staff", ADMIN)
        ),
    );
    let ids = [done(first), done(second)].map(|done| done["change"]["changeId"].clone());
    assert_ne!(ids[0], ids[1]);
    let job = desk.job().await;
    assert_eq!(states(&job), ["PAUSED"]);
    let later = ids.iter().max_by_key(|id| id.as_i64()).unwrap();
    assert_eq!(&job["paused"]["changeId"], later);
    assert_eq!(desk.kept().await.len(), 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_is_asked_for_only_while_the_check_rests_and_a_resume_needs_a_pause() {
    let desk = Desk::open().await;

    refused(
        desk.act(OPERATOR, "resume", &because("nothing is paused"))
            .await,
        StatusCode::CONFLICT,
        "JOB_NOT_PAUSED",
    );

    assert_eq!(desk.looked().await, Admitted::Began(StartedBy::Timer));
    refused(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
        StatusCode::CONFLICT,
        "JOB_RUNNING",
    );
    desk.the_pass_of_this_hour_ended().await;

    desk.paused().await;
    refused(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
        StatusCode::CONFLICT,
        "JOB_PAUSED",
    );
    done(
        desk.act(OPERATOR, "resume", &because("the ledger is back"))
            .await,
    );

    let first = done(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
    );
    let second = done(
        desk.act(ADMIN, "run-now", &because("compare it as well"))
            .await,
    );
    assert_eq!(second["change"], first["change"]);
    let change = first["change"]["changeId"].as_i64().unwrap();
    assert_eq!(
        desk.looked().await,
        Admitted::Began(StartedBy::Staff { change })
    );
    let running = desk.job().await;
    assert_eq!(states(&running), ["WAITING"]);
    assert_eq!(running["runAsked"], Value::Null);
    assert_eq!(running["openRun"]["startedBy"], "STAFF");
    let actions: Vec<Value> = desk
        .kept()
        .await
        .iter()
        .map(|change| change["action"].clone())
        .collect();
    assert_eq!(actions, ["PAUSE", "RESUME", "RUN_NOW"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_withdraws_the_run_that_waits_and_a_quick_resume_brings_neither_it_nor_the_stopped_pass_back()
 {
    let desk = Desk::open().await;
    assert_eq!(desk.looked().await, Admitted::Began(StartedBy::Timer));
    desk.the_pass_of_this_hour_ended().await;
    let run = done(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
    );

    let pause = desk.paused().await;
    assert_eq!(pause["change"]["withdrewChange"], run["change"]["changeId"]);
    assert_eq!(pause["job"]["runAsked"], Value::Null);
    assert_eq!(states(&pause["job"]), ["PAUSED"]);
    let resumed = done(
        desk.act(OPERATOR, "resume", &because("paused by mistake"))
            .await,
    );
    assert_eq!(states(&resumed["job"]), ["IDLE"]);
    assert_eq!(desk.looked().await, Admitted::Rests);

    let again = done(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
    );
    let change = again["change"]["changeId"].as_i64().unwrap();
    assert_eq!(
        desk.looked().await,
        Admitted::Began(StartedBy::Staff { change })
    );
    let stopped = desk.paused().await;
    done(
        desk.act(OPERATOR, "resume", &because("paused by mistake"))
            .await,
    );
    assert_eq!(states(&desk.job().await), ["STOPPING"]);
    desk.the_pass_of_this_hour_ended().await;
    assert_eq!(states(&desk.job().await), ["IDLE"]);
    assert_eq!(desk.looked().await, Admitted::Rests);

    let passes = desk.get("/wallet/ledger-passes").await;
    let [last, before] = [0, 1].map(|at| passes["passes"][at].clone());
    assert_eq!(last["startedBy"], "STAFF", "{last}");
    assert_eq!(last["askedByChange"], change);
    assert_eq!(last["stopAskedByChange"], stopped["change"]["changeId"]);
    assert_eq!(last["stopped"], true);
    assert_eq!(last["result"], "INCOMPLETE");
    assert_eq!(before["startedBy"], "TIMER", "{before}");
    assert_eq!(before["askedByChange"], Value::Null);
    assert_eq!(before["stopAskedByChange"], Value::Null);
    assert_eq!(before["stopped"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_changes_of_the_job_are_listed_newest_first_with_who_asked_and_why() {
    let desk = Desk::open().await;
    let pause = desk.paused().await;
    let resume = done(
        desk.act(OPERATOR, "resume", &because("the ledger is back"))
            .await,
    );
    let path = format!("/wallet/jobs/{JOB}/changes");

    let listed = desk.get(&path).await;
    assert_eq!(
        listed["changes"],
        json!([resume["change"], pause["change"]])
    );
    assert_eq!(listed["nextBefore"], Value::Null);
    let paused = &listed["changes"][1];
    assert_eq!(paused["action"], "PAUSE");
    assert_eq!(paused["staff"], ADMIN);
    assert_eq!(paused["reasonCode"], "SYSTEM_FAULT");
    assert_eq!(paused["reason"], "the ledger is restored tonight");
    assert_eq!(paused["reference"], "OPS-1038");
    assert_eq!(listed["changes"][0]["staff"], OPERATOR);
    assert_eq!(listed["changes"][0]["pausedUntil"], Value::Null);
    let kept = desk.kept().await;
    assert_eq!(kept[0]["staff"], ADMIN);
    assert_eq!(kept[0]["reason"], "the ledger is restored tonight");
    assert_eq!(kept[0]["reference"], "OPS-1038");

    let first = desk.get(&format!("{path}?size=1")).await;
    assert_eq!(first["changes"], json!([resume["change"]]));
    let before = first["nextBefore"].as_i64().unwrap();
    let rest = desk.get(&format!("{path}?size=1&before={before}")).await;
    assert_eq!(rest["changes"], json!([pause["change"]]));
    assert_eq!(rest["nextBefore"], Value::Null);
    refused(
        Desk::sent(desk.getting(&format!("{path}?size=0"))).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
    refused(
        Desk::sent(desk.getting("/wallet/jobs/check-nothing/changes")).await,
        StatusCode::NOT_FOUND,
        "JOB_NOT_FOUND",
    );

    let unnamed = desk.client.get(format!("{}{path}", desk.instances[1]));
    let read = done(Desk::sent(unnamed).await);
    assert_eq!(read["changes"][0]["staff"], Value::Null);
    assert_eq!(read["changes"][0]["reason"], "the ledger is back");
}
