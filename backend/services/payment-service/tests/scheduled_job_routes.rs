mod support;

use jaypay_common::{instant, jobs};
use payment_service::adapter::{
    ledger_findings::LedgerFindings,
    ledger_pass::{JOB, Pass, Stepped},
    web::ledger_findings::routes,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use support::{
    passes::{Stack, Worker, moved},
    serve,
};
use time::OffsetDateTime;
use uuid::Uuid;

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

fn states(job: &Value) -> Vec<&str> {
    job["states"]
        .as_array()
        .unwrap_or_else(|| panic!("{job}"))
        .iter()
        .map(|state| state.as_str().unwrap())
        .collect()
}

async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

impl Desk {
    async fn open() -> Self {
        let stack = Stack::start().await;
        let worker = stack.worker("a");
        let options = (*stack.pool().connect_options()).clone();
        let second = PgPoolOptions::new()
            .max_connections(3)
            .connect_with(options)
            .await
            .unwrap();
        let second = serve(
            routes(LedgerFindings::new(second.clone())).merge(jobs::routes(
                "/payment",
                second,
                (*worker).clone(),
            )),
        )
        .await;
        Self {
            worker,
            instances: [
                stack.beside.service.service.clone(),
                format!("http://{second}"),
            ],
            client: reqwest::Client::new(),
            stack,
        }
    }

    fn getting(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.instances[0]))
            .header("x-jaypay-staff", OPERATOR)
    }

    async fn get(&self, path: &str) -> Value {
        done(sent(self.getting(path)).await)
    }

    async fn job(&self) -> Value {
        self.get(&format!("/payment/jobs/{JOB}")).await
    }

    fn asking(&self, at: usize, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!(
                "{}/payment/jobs/{JOB}/{action}",
                self.instances[at]
            ))
            .json(body)
    }

    async fn act(&self, staff: &str, action: &str, body: &Value) -> (StatusCode, Value) {
        sent(self.asking(0, action, body).header("x-jaypay-staff", staff)).await
    }

    async fn pausing(&self, long: &str) -> Value {
        let until: OffsetDateTime =
            sqlx::query_scalar("SELECT clock_timestamp() + $1::text::interval")
                .bind(long)
                .fetch_one(self.stack.pool())
                .await
                .unwrap();
        let mut body = because("the ledger is restored tonight");
        body["until"] = json!(instant::text(until));
        body
    }

    async fn paused(&self) -> Value {
        let body = self.pausing("1 hour").await;
        done(self.act(ADMIN, "pause", &body).await)
    }

    async fn resumed(&self) -> Value {
        done(
            self.act(OPERATOR, "resume", &because("the ledger is back"))
                .await,
        )
    }

    async fn ended_after_the_step_it_was_in(&self, pass: &Pass) {
        let in_flight = moved(self.worker.step(pass).await.unwrap());
        let stepped = self.worker.step(&in_flight).await.unwrap();
        assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    }

    async fn kept(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT to_jsonb(change) FROM scheduled_job_change change ORDER BY change_id",
        )
        .fetch_all(self.stack.pool())
        .await
        .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn staff_pause_the_check_of_the_payments_resume_it_and_ask_for_a_run_of_it() {
    let desk = Desk::open().await;

    let listed = desk.get("/payment/jobs").await;
    let jobs = listed["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1, "{listed}");
    assert_eq!(jobs[0]["name"], JOB);
    assert_eq!(jobs[0]["periodSeconds"], 3600);
    assert_eq!(jobs[0]["offsetSeconds"], 1800);
    assert_eq!(states(&jobs[0]), ["IDLE"]);
    let next = instant::parse(jobs[0]["nextSlotAt"].as_str().unwrap()).unwrap();
    assert_eq!(
        (next.minute(), next.second(), next.nanosecond()),
        (30, 0, 0)
    );

    let whole = desk.pausing("1 hour").await;
    for action in ACTIONS {
        refused(
            sent(desk.asking(0, action, &whole)).await,
            StatusCode::FORBIDDEN,
            "STAFF_NOT_NAMED",
        );
    }
    refused(
        desk.act(OPERATOR, "resume", &because("nothing is paused"))
            .await,
        StatusCode::CONFLICT,
        "JOB_NOT_PAUSED",
    );
    assert_eq!(desk.kept().await, Vec::<Value>::new());

    let pass = desk.stack.leased(&desk.worker).await;
    assert_eq!(states(&desk.job().await), ["RUNNING"]);
    refused(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
        StatusCode::CONFLICT,
        "JOB_RUNNING",
    );

    let pause = desk.paused().await;
    assert_eq!(states(&pause["job"]), ["PAUSED", "STOPPING"]);
    assert_eq!(pause["job"]["openRun"]["runId"], pass.pass_id);
    assert_eq!(
        pause["job"]["openRun"]["stopAskedByChange"],
        pause["change"]["changeId"]
    );
    desk.ended_after_the_step_it_was_in(&pass).await;
    assert_eq!(states(&desk.job().await), ["PAUSED"]);
    refused(
        desk.act(OPERATOR, "run-now", &because("compare it now"))
            .await,
        StatusCode::CONFLICT,
        "JOB_PAUSED",
    );

    let resumed = desk.resumed().await;
    assert_eq!(states(&resumed["job"]), ["IDLE"]);
    let run = done(
        desk.act(OPERATOR, "run-now", &because("compare what the pause left"))
            .await,
    );
    assert_eq!(states(&run["job"]), ["RUN_ASKED"]);
    let asked_for = desk.stack.leased(&desk.worker).await;
    let running = desk.job().await;
    assert_eq!(states(&running), ["RUNNING"]);
    assert_eq!(running["openRun"]["runId"], asked_for.pass_id);
    assert_eq!(running["openRun"]["startedBy"], "STAFF");

    let changes = desk.get(&format!("/payment/jobs/{JOB}/changes")).await;
    assert_eq!(
        changes["changes"],
        json!([run["change"], resumed["change"], pause["change"]])
    );
    let kept = desk.kept().await;
    assert_eq!(kept[0]["staff"], ADMIN);
    assert_eq!(kept[0]["reason"], "the ledger is restored tonight");
    assert_eq!(kept[0]["reason_code"], "SYSTEM_FAULT");
    assert_eq!(kept[0]["reference"], "OPS-1038");
    assert_eq!(kept[1]["staff"], OPERATOR);

    let passes = desk.get("/payment/ledger-passes").await;
    let [of_staff, stopped] = [0, 1].map(|at| passes["passes"][at].clone());
    assert_eq!(of_staff["startedBy"], "STAFF", "{of_staff}");
    assert_eq!(of_staff["askedByChange"], run["change"]["changeId"]);
    assert_eq!(of_staff["stopAskedByChange"], Value::Null);
    assert_eq!(of_staff["stopped"], false);
    assert_eq!(stopped["startedBy"], "TIMER", "{stopped}");
    assert_eq!(stopped["askedByChange"], Value::Null);
    assert_eq!(stopped["stopAskedByChange"], pause["change"]["changeId"]);
    assert_eq!(stopped["result"], "INCOMPLETE");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["gaveUp"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_the_ledger_left_waiting_gave_up_and_a_pass_ended_by_a_pause_was_stopped() {
    let desk = Desk::open().await;
    let (stack, worker) = (&desk.stack, &desk.worker);
    stack.these("FAILED", 350).await;
    stack.one("PAID").await;
    stack.reads_the_ceiling(worker).await;
    let pass = stack.begun_comparing(worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    worker.release(&pass).await.unwrap();
    stack.beside.faults.fail_with(Some(StatusCode::NOT_FOUND));
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    stack.the_last_pass_was(1_801).await;
    stack.ended(worker).await;
    stack.beside.faults.fail_with(None);

    let silent = desk.get("/payment/ledger-passes").await["passes"][0].clone();
    assert_eq!(silent["result"], "INCOMPLETE", "{silent}");
    assert_eq!(silent["gaveUp"], true);
    assert_eq!(silent["stopped"], false);
    assert_eq!(silent["stopAskedByChange"], Value::Null);

    let open = stack.leased(worker).await;
    let pause = desk.paused().await;
    desk.ended_after_the_step_it_was_in(&open).await;
    let kept = stack.pass().await;
    assert_eq!(kept["gave_up"], true, "{kept}");
    let ended = desk.get("/payment/ledger-passes").await["passes"][0].clone();
    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(ended["gaveUp"], false);
    assert_eq!(ended["stopped"], true);
    assert_eq!(ended["stopAskedByChange"], pause["change"]["changeId"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_of_the_payments_asked_to_pause_at_once_keep_one_change_under_one_key() {
    let desk = Desk::open().await;

    for round in 1..=5 {
        let asked = desk.pausing("1 hour").await;
        let (first, second) = tokio::join!(
            sent(
                desk.asking(0, "pause", &asked)
                    .header("x-jaypay-staff", ADMIN)
            ),
            sent(
                desk.asking(1, "pause", &asked)
                    .header("x-jaypay-staff", ADMIN)
            ),
        );
        let (first, second) = (done(first), done(second));
        assert_eq!(first["change"], second["change"]);
        assert_eq!(desk.kept().await.len(), round);
        assert_eq!(states(&first["job"]), ["PAUSED"]);
    }
}
