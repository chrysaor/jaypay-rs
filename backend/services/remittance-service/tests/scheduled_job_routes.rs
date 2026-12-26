mod support;

use std::time::Duration;

use jaypay_common::{
    instant,
    jobs::{self, Admitted},
};
use remittance_service::adapter::{
    ledger_findings::LedgerFindings,
    ledger_pass::{JOB, PassTiming},
    ledger_routes,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    Remittance,
    passes::{AMOUNT, AT_ONCE, Stack},
    serve,
};
use time::OffsetDateTime;
use uuid::Uuid;

const OPERATOR: &str = "operator-kim";
const ADMIN: &str = "admin-lee";
const HOURLY: PassTiming = PassTiming {
    start_every: Duration::from_secs(60 * 60),
    start_after: Duration::from_secs(15 * 60),
    ..AT_ONCE
};

fn because(reason: &str) -> Value {
    json!({
        "requestKey": Uuid::now_v7().to_string(),
        "reasonCode": "SYSTEM_FAULT",
        "reason": reason,
        "reference": "OPS-1038",
    })
}

async fn pausing(pool: &PgPool) -> Value {
    let until: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp() + interval '1 hour'")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut body = because("the ledger is restored tonight");
    body["until"] = json!(instant::text(until));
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

struct Desk {
    service: String,
    client: reqwest::Client,
}

impl Desk {
    fn at(service: String) -> Self {
        Self {
            service,
            client: reqwest::Client::new(),
        }
    }

    async fn sent(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Value {
        let request = self
            .client
            .get(format!("{}{path}", self.service))
            .header("x-jaypay-staff", OPERATOR);
        let (status, body) = self.sent(request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    fn asking(&self, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/remittance/jobs/{JOB}/{action}", self.service))
            .json(body)
    }

    async fn act(&self, staff: &str, action: &str, body: &Value) -> Value {
        let (status, answer) = self
            .sent(self.asking(action, body).header("x-jaypay-staff", staff))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_service_as_it_is_assembled_serves_the_routes_of_the_check_of_the_remittances() {
    let remittance = Remittance::start().await;
    let desk = Desk::at(remittance.service.clone());
    let pool = remittance.database.pool();

    let listed = desk.get("/remittance/jobs").await;
    let jobs = listed["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1, "{listed}");
    assert_eq!(jobs[0]["name"], JOB);
    assert_eq!(jobs[0]["periodSeconds"], 3600);
    assert_eq!(jobs[0]["offsetSeconds"], 900);
    assert_eq!(states(&jobs[0]), ["IDLE"]);

    let whole = pausing(pool).await;
    for action in ["pause", "resume", "run-now"] {
        let (status, body) = desk.sent(desk.asking(action, &whole)).await;
        assert_eq!(
            (status, &body["error"]),
            (StatusCode::FORBIDDEN, &json!("STAFF_NOT_NAMED")),
            "{action}: {body}"
        );
    }

    let pause = desk.act(ADMIN, "pause", &whole).await;
    assert_eq!(states(&pause["job"]), ["PAUSED"]);
    assert_eq!(pause["change"]["staff"], ADMIN);
    let resume = desk
        .act(OPERATOR, "resume", &because("the ledger is back"))
        .await;
    assert_eq!(states(&resume["job"]), ["IDLE"]);
    let run = desk
        .act(OPERATOR, "run-now", &because("compare it now"))
        .await;
    assert_eq!(states(&run["job"]), ["RUN_ASKED"]);

    let changes = desk.get(&format!("/remittance/jobs/{JOB}/changes")).await;
    let actions: Vec<&str> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["RUN_NOW", "RESUME", "PAUSE"]);
    assert_eq!(
        desk.get(&format!("/remittance/jobs/{JOB}")).await["runAsked"]["changeId"],
        run["change"]["changeId"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_passes_tell_which_pause_stopped_one_and_which_request_of_staff_started_one() {
    let stack = Stack::start().await;
    let worker = stack.timed("a", HOURLY);
    let routes = ledger_routes::routes(LedgerFindings::new(stack.pool.clone())).merge(
        jobs::routes("/remittance", stack.pool.clone(), (*worker).clone()),
    );
    let desk = Desk::at(format!("http://{}", serve(routes).await));
    stack.completed(AMOUNT).await;
    let comparing = stack.walked(&worker).await;
    worker.release(&comparing).await.unwrap();

    let pause = desk.act(ADMIN, "pause", &pausing(&stack.pool).await).await;
    assert_eq!(states(&pause["job"]), ["PAUSED", "STOPPING"]);
    assert_eq!(
        jobs::look(&stack.pool, &*worker).await.unwrap(),
        Admitted::GoesOn
    );

    let listed = desk.get("/remittance/ledger-passes").await;
    let stopped = &listed["passes"][0];
    assert_eq!(stopped["result"], "INCOMPLETE", "{stopped}");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["stopAskedByChange"], pause["change"]["changeId"]);
    assert_eq!(stopped["startedBy"], "TIMER");
    assert_eq!(stopped["askedByChange"], Value::Null);
    assert_eq!(stopped.get("stopAsked"), None);

    desk.act(OPERATOR, "resume", &because("the ledger is back"))
        .await;
    let run = desk
        .act(OPERATOR, "run-now", &because("compare it now"))
        .await;
    stack.ended(&worker).await;

    let listed = desk.get("/remittance/ledger-passes").await;
    let asked_for = &listed["passes"][0];
    assert_eq!(asked_for["result"], "PASS", "{asked_for}");
    assert_eq!(asked_for["startedBy"], "STAFF");
    assert_eq!(asked_for["askedByChange"], run["change"]["changeId"]);
    assert_eq!(asked_for["stopped"], false);
    assert_eq!(asked_for["stopAskedByChange"], Value::Null);
    assert_eq!(listed["passes"][1]["passId"], stopped["passId"]);
}
