mod support;

use std::time::Duration;

use jaypay_common::metrics::Metrics;
use remittance_service::adapter::{
    ledger_findings::LedgerFindings,
    ledger_pass::{ACCEPTED, FINDINGS, PassGauges, PassTiming},
    ledger_routes,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Remittance,
    passes::{ALONE, AMOUNT, AT_ONCE, READS_AGAIN, Sent, Stack, Worker, credit_of, debit_of},
    serve,
};
use tokio::{task::JoinHandle, time::sleep};

const STAFF: &str = "operator-kim";
const ANOTHER: &str = "operator-lee";

struct Desk {
    stack: Stack,
    worker: Worker,
    route: String,
    client: reqwest::Client,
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
        "remittanceService": finding["remittanceService"],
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

async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

impl Desk {
    async fn start() -> Self {
        let stack = Stack::start().await;
        let route = serve(ledger_routes::routes(LedgerFindings::new(
            stack.pool.clone(),
        )))
        .await;
        Self {
            worker: stack.worker("a"),
            stack,
            route: format!("http://{route}"),
            client: reqwest::Client::new(),
        }
    }

    async fn ended(&self) -> Value {
        self.stack.ended(&self.worker).await
    }

    async fn lacks_its_credit(&self) -> Sent {
        let sent = self.stack.to_a_member(AMOUNT).await;
        self.stack
            .debited(&sent.id.to_string(), sent.sender, AMOUNT, false)
            .await;
        self.stack.stored(&sent, "COMPLETED").await;
        sent
    }

    async fn missing(&self) -> (Sent, Value) {
        let sent = self.lacks_its_credit().await;
        assert_eq!(self.ended().await["result"], "MISMATCH");
        (sent, self.only("open").await)
    }

    async fn taken(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM remittance_ledger_finding_action")
            .fetch_one(&self.stack.pool)
            .await
            .unwrap()
    }

    async fn counted(&self) -> [i64; 2] {
        let metrics = Metrics::default();
        PassGauges::new(&metrics, AT_ONCE)
            .read(&self.stack.pool)
            .await
            .unwrap();
        [FINDINGS, ACCEPTED].map(|name| gauge(&metrics, name))
    }

    fn getting(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.route))
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = sent(self.getting(path).header("x-jaypay-staff", STAFF)).await;
        assert_eq!(status, StatusCode::OK, "{path} {body}");
        body
    }

    async fn findings(&self, state: &str) -> Vec<Value> {
        let body = self
            .get(&format!("/remittance/ledger-findings?state={state}"))
            .await;
        body["findings"].as_array().unwrap().clone()
    }

    async fn only(&self, state: &str) -> Value {
        let mut found = self.findings(state).await;
        assert_eq!(found.len(), 1, "{state} {found:?}");
        found.remove(0)
    }

    fn posting(&self, finding: i64, action: &str) -> reqwest::RequestBuilder {
        self.client.post(format!(
            "{}/remittance/ledger-findings/{finding}/{action}",
            self.route
        ))
    }

    fn acting(&self, finding: i64, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.posting(finding, action)
            .header("x-jaypay-staff", STAFF)
            .json(body)
    }

    async fn accept(&self, finding: &Value) -> (StatusCode, Value) {
        sent(self.acting(id_of(finding), "accept", &accepting(finding))).await
    }

    async fn withdraw(&self, finding: &Value) -> (StatusCode, Value) {
        sent(self.acting(id_of(finding), "withdraw", &withdrawing())).await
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

    fn accepting_as(&self, finding: &Value, staff: &str) -> JoinHandle<(StatusCode, Value)> {
        tokio::spawn(sent(
            self.posting(id_of(finding), "accept")
                .header("x-jaypay-staff", staff)
                .json(&accepting(finding)),
        ))
    }

    async fn wait_for_the_row(&self, many: i64) {
        for _ in 0..500 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.stack.pool)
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
        let mut held = self.stack.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM remittance_ledger_finding WHERE finding_id = $1 FOR UPDATE")
            .bind(id_of(finding))
            .execute(&mut *held)
            .await
            .unwrap();
        held
    }

    async fn walked_and_not_asked(&self) {
        self.stack.money.reads.by_id_fail(true);
        let silent = self.stack.timed(
            "a",
            PassTiming {
                ledger_waited_for_at_most: Duration::ZERO,
                ..AT_ONCE
            },
        );
        let unasked = self.stack.ended(&silent).await;
        assert_eq!(unasked["entries_not_asked"], 1, "{unasked}");
        self.stack.money.reads.by_id_fail(false);
    }

    async fn alone_and_only_walked(&self) -> (String, Value) {
        assert_eq!(self.ended().await["result"], "PASS");
        let id = self.stack.orphan().await;
        self.walked_and_not_asked().await;
        (id, self.only("open").await)
    }
}

#[tokio::test]
async fn accepting_keeps_who_why_and_what_was_shown_and_changes_no_remittance_no_entry_and_no_pass()
{
    let desk = Desk::start().await;
    let (sent, finding) = desk.missing().await;
    assert_eq!(finding["namedId"], sent.id.to_string());
    assert_eq!(finding["kind"], "MISSING");
    assert_eq!(finding["state"], "OPEN");
    assert_eq!(finding["lastAction"], Value::Null);
    assert_eq!(desk.counted().await, [1, 0]);
    let before = desk.stack.kept_by_both().await;
    let pass = desk.stack.pass().await;

    let accepted = desk.accepted(&finding).await;

    let action = &accepted["lastAction"];
    assert_eq!(action["action"], "ACCEPT");
    assert_eq!(action["staff"], STAFF);
    assert_eq!(action["reasonCode"], "CONFIRMED_WITH_THE_OTHER_SIDE");
    assert_eq!(action["reason"], "Looked at both sides");
    assert_eq!(action["reference"], "INC-7");
    assert_eq!(action["remittanceService"], finding["remittanceService"]);
    assert_eq!(action["ledger"], finding["ledger"]);
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.findings("open").await, Vec::<Value>::new());
    assert_eq!(id_of(&desk.only("accepted").await), id_of(&finding));
    assert_eq!(desk.stack.kept_by_both().await, before);
    assert_eq!(desk.stack.pass().await, pass);

    let seen_again = desk.ended().await;
    assert_eq!(seen_again["result"], "MISMATCH", "{seen_again}");
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.only("accepted").await["passesSeen"], 2);
}

#[tokio::test]
async fn an_action_without_its_evidence_its_reason_or_its_staff_member_is_refused_and_keeps_nothing()
 {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;
    let id = id_of(&finding);
    let whole = accepting(&finding);
    let without = |field: &str| {
        let mut body = whole.clone();
        body.as_object_mut().unwrap().remove(field);
        body
    };

    refused(
        sent(desk.acting(id, "accept", &without("reference"))).await,
        StatusCode::BAD_REQUEST,
        "EVIDENCE_REQUIRED",
    );
    let mut blank = whole.clone();
    blank["reference"] = json!("  ");
    refused(
        sent(desk.acting(id, "accept", &blank)).await,
        StatusCode::BAD_REQUEST,
        "EVIDENCE_REQUIRED",
    );
    refused(
        sent(desk.acting(id, "accept", &without("reason"))).await,
        StatusCode::BAD_REQUEST,
        "REVIEW_REASON_REQUIRED",
    );
    refused(
        sent(desk.acting(id, "accept", &without("reasonCode"))).await,
        StatusCode::BAD_REQUEST,
        "REVIEW_REASON_CODE_UNKNOWN",
    );
    refused(
        sent(desk.posting(id, "accept").json(&whole)).await,
        StatusCode::FORBIDDEN,
        "STAFF_NOT_NAMED",
    );
    refused(
        sent(desk.posting(id, "withdraw").json(&withdrawing())).await,
        StatusCode::FORBIDDEN,
        "STAFF_NOT_NAMED",
    );
    let (not_json, _) = sent(
        desk.posting(id, "accept")
            .header("x-jaypay-staff", STAFF)
            .body("not json"),
    )
    .await;
    assert_eq!(not_json, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(desk.taken().await, 0);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[tokio::test]
async fn only_what_the_finding_shows_now_is_accepted() {
    let desk = Desk::start().await;
    let (sent_, finding) = desk.missing().await;
    let id = id_of(&finding);

    for side in ["remittanceService", "ledger"] {
        let mut other = accepting(&finding);
        other[side] = json!("what an older page showed");
        refused(
            sent(desk.acting(id, "accept", &other)).await,
            StatusCode::CONFLICT,
            "FINDING_CHANGED",
        );
        let mut lacking = accepting(&finding);
        lacking.as_object_mut().unwrap().remove(side);
        refused(
            sent(desk.acting(id, "accept", &lacking)).await,
            StatusCode::CONFLICT,
            "FINDING_CHANGED",
        );
    }
    assert_eq!(desk.taken().await, 0);

    desk.stack.erased(&debit_of(&sent_.id.to_string())).await;
    desk.ended().await;
    refused(
        desk.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CHANGED",
    );
    assert_eq!(desk.taken().await, 0);
    let now = desk.only("open").await;
    assert_ne!(now["ledger"], finding["ledger"]);
    desk.accepted(&now).await;
}

#[tokio::test]
async fn an_accepted_finding_that_shows_something_else_counts_as_open_again_beside_what_was_accepted()
 {
    let desk = Desk::start().await;
    let (sent_, finding) = desk.missing().await;
    desk.accepted(&finding).await;
    assert_eq!(desk.counted().await, [0, 1]);

    desk.stack.erased(&debit_of(&sent_.id.to_string())).await;
    let changed = desk.ended().await;

    assert_eq!(changed["result"], "MISMATCH", "{changed}");
    assert_eq!(desk.counted().await, [1, 0]);
    assert_eq!(desk.findings("accepted").await, Vec::<Value>::new());
    let open = desk.only("open").await;
    assert_eq!(id_of(&open), id_of(&finding));
    assert_eq!(open["state"], "OPEN");
    assert_ne!(open["ledger"], finding["ledger"]);
    assert_eq!(open["lastAction"]["action"], "ACCEPT");
    assert_eq!(open["lastAction"]["ledger"], finding["ledger"]);

    desk.accepted(&open).await;
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.taken().await, 2);
}

#[tokio::test]
async fn a_finding_that_was_mended_and_comes_back_the_same_is_a_new_finding_nobody_accepted() {
    let desk = Desk::start().await;
    let (sent_, finding) = desk.missing().await;
    desk.accepted(&finding).await;
    let id = sent_.id.to_string();

    desk.stack
        .credited(&id, sent_.receiver.unwrap(), AMOUNT)
        .await;
    assert_eq!(desk.ended().await["result"], "PASS");
    assert_eq!(desk.counted().await, [0, 0]);
    refused(
        desk.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CLEARED",
    );
    refused(
        desk.withdraw(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CLEARED",
    );

    desk.stack.lists(&[sent_.id]).await;
    desk.stack.erased(&credit_of(&id)).await;
    assert_eq!(desk.ended().await["result"], "MISMATCH");
    let back = desk.only("open").await;
    assert_ne!(id_of(&back), id_of(&finding));
    assert_eq!(back["lastAction"], Value::Null);
    assert_eq!(desk.counted().await, [1, 0]);
    let all = desk.findings("all").await;
    assert_eq!(
        all.iter().map(|found| &found["state"]).collect::<Vec<_>>(),
        ["OPEN", "CLEARED"]
    );
}

#[tokio::test]
async fn two_staff_members_who_accept_at_once_keep_one_acceptance_and_the_second_is_told_who_did() {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;

    let held = desk.hold(&finding).await;
    let (one, other) = (
        desk.accepting_as(&finding, STAFF),
        desk.accepting_as(&finding, ANOTHER),
    );
    desk.wait_for_the_row(2).await;
    held.commit().await.unwrap();
    let mut answers = [one.await.unwrap(), other.await.unwrap()];
    answers.sort_by_key(|(status, _)| status.as_u16());

    let [(first, kept), second] = answers;
    assert_eq!(first, StatusCode::OK, "{kept}");
    refused(second, StatusCode::CONFLICT, "FINDING_ALREADY_ACCEPTED");
    assert_eq!(desk.taken().await, 1);
    assert_eq!(desk.counted().await, [0, 1]);
    let accepted = desk.only("accepted").await;
    assert_eq!(accepted["lastAction"]["staff"], kept["lastAction"]["staff"]);
}

#[tokio::test]
async fn two_staff_members_who_withdraw_at_once_keep_one_withdrawal_and_the_second_is_told_that_nothing_was_accepted()
 {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;
    desk.accepted(&finding).await;

    let held = desk.hold(&finding).await;
    let (one, other) = (
        tokio::spawn(sent(desk.acting(
            id_of(&finding),
            "withdraw",
            &withdrawing(),
        ))),
        tokio::spawn(sent(desk.acting(
            id_of(&finding),
            "withdraw",
            &withdrawing(),
        ))),
    );
    desk.wait_for_the_row(2).await;
    held.commit().await.unwrap();
    let mut answers = [one.await.unwrap(), other.await.unwrap()];
    answers.sort_by_key(|(status, _)| status.as_u16());

    let [(first, kept), second] = answers;
    assert_eq!(
        (first, &kept["state"]),
        (StatusCode::OK, &json!("OPEN")),
        "{kept}"
    );
    refused(second, StatusCode::CONFLICT, "FINDING_NOT_ACCEPTED");
    assert_eq!(desk.taken().await, 2);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[tokio::test]
async fn a_withdrawn_acceptance_counts_again_and_can_be_given_again() {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;
    refused(
        desk.withdraw(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTED",
    );
    desk.accepted(&finding).await;
    refused(
        desk.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_ALREADY_ACCEPTED",
    );

    let (status, withdrawn) = desk.withdraw(&finding).await;

    assert_eq!(status, StatusCode::OK, "{withdrawn}");
    assert_eq!(withdrawn["state"], "OPEN");
    assert_eq!(withdrawn["lastAction"]["action"], "WITHDRAW");
    assert_eq!(withdrawn["lastAction"]["reference"], Value::Null);
    assert_eq!(withdrawn["lastAction"]["ledger"], Value::Null);
    assert_eq!(desk.counted().await, [1, 0]);
    refused(
        desk.withdraw(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTED",
    );
    desk.accepted(&finding).await;
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.taken().await, 3);
}

#[tokio::test]
async fn a_remittance_that_was_not_compared_is_not_accepted_and_counts_for_neither_gauge() {
    let desk = Desk::start().await;
    let moving = desk.stack.completed(AMOUNT).await;
    let comparing = desk.stack.walked(&desk.worker).await;
    let mut pass = desk
        .stack
        .step_while_they_move(&desk.worker, &comparing, &[moving.id])
        .await;
    while pass.phase != remittance_service::adapter::ledger_pass::Phase::LookingAgain {
        pass = support::passes::moved(desk.worker.step(&pass).await.unwrap());
    }
    let pass = desk
        .stack
        .step_while_they_move(&desk.worker, &pass, &[moving.id])
        .await;
    let incomplete = desk.stack.finished(&desk.worker, pass).await;
    assert_eq!(incomplete["result"], "INCOMPLETE", "{incomplete}");

    assert_eq!(desk.findings("open").await, Vec::<Value>::new());
    let left = desk.only("not-compared").await;
    assert_eq!(left["kind"], "NOT_COMPARED");
    assert_eq!(left["state"], "NOT_COMPARED");
    refused(
        desk.accept(&left).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTABLE",
    );
    assert_eq!(desk.taken().await, 0);
    assert_eq!(desk.counted().await, [0, 0]);
}

#[tokio::test]
async fn an_entry_alone_is_accepted_only_after_a_step_asked_the_ledger_for_all_its_entries_and_counts_again_when_one_joins()
 {
    let desk = Desk::start().await;
    let (id, walked) = desk.alone_and_only_walked().await;
    assert_eq!(walked["kind"], ALONE);
    assert_eq!(walked["namedId"], id);
    assert!(
        walked["ledger"]
            .as_str()
            .unwrap()
            .starts_with("entries walked "),
        "{walked}"
    );
    refused(
        desk.accept(&walked).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTABLE",
    );
    assert_eq!(desk.taken().await, 0);

    assert_eq!(desk.ended().await["result"], "MISMATCH");
    let whole = desk.only("open").await;
    assert_ne!(whole["ledger"], walked["ledger"]);
    desk.accepted(&whole).await;
    assert_eq!(desk.ended().await["result"], "MISMATCH");
    assert_eq!(desk.counted().await, [0, 1]);

    let sender = support::passes::member();
    desk.stack.wallet_of(sender, 1_000_000).await;
    desk.stack.debited(&id, sender, AMOUNT, false).await;
    desk.ended().await;

    assert_eq!(desk.counted().await, [1, 0]);
    let joined = desk.only("open").await;
    assert_eq!(id_of(&joined), id_of(&whole));
    assert_eq!(joined["lastAction"]["ledger"], whole["ledger"]);
}

#[tokio::test]
async fn an_entry_alone_the_lap_found_is_accepted_only_after_a_pass_asked_the_ledger_and_stays_accepted_when_a_later_lap_reads_the_same_entry()
 {
    let desk = Desk::start().await;
    let id = desk.stack.orphan().await;
    assert_eq!(desk.ended().await["result"], "PASS");
    let reading = desk.stack.timed("b", READS_AGAIN);
    assert_eq!(desk.stack.ended(&reading).await["result"], "MISMATCH");
    let walked = desk.only("open").await;
    assert_eq!(walked["kind"], ALONE);
    assert_eq!(walked["namedId"], id);
    assert_eq!(
        walked["ledger"],
        format!("entries walked {}", credit_of(&id))
    );
    refused(
        desk.accept(&walked).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTABLE",
    );
    assert_eq!(desk.taken().await, 0);

    assert_eq!(desk.ended().await["result"], "MISMATCH");
    let whole = desk.only("open").await;
    assert_ne!(whole["ledger"], walked["ledger"]);
    desk.accepted(&whole).await;
    assert_eq!(desk.counted().await, [0, 1]);

    let laps = desk.stack.laps().await;
    desk.stack.ended(&reading).await;

    assert_eq!(desk.stack.laps().await, laps + 1);
    let lap = desk.stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert!(lap["entries_read"].as_i64().unwrap() > 0, "{lap}");
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.findings("open").await, Vec::<Value>::new());
    let kept = desk.only("accepted").await;
    assert_eq!(id_of(&kept), id_of(&whole));
    assert_eq!(kept["ledger"], whole["ledger"]);
    assert_eq!(desk.taken().await, 1);
}

#[tokio::test]
async fn an_entry_that_joins_an_accepted_one_opens_it_at_once_and_is_not_accepted_before_the_ledger_was_asked_again()
 {
    let desk = Desk::start().await;
    let (id, _) = desk.alone_and_only_walked().await;
    desk.ended().await;
    let whole = desk.only("open").await;
    desk.accepted(&whole).await;
    assert_eq!(desk.counted().await, [0, 1]);

    let sender = support::passes::member();
    desk.stack.wallet_of(sender, 1_000_000).await;
    desk.stack.debited(&id, sender, AMOUNT, false).await;
    desk.walked_and_not_asked().await;

    assert_eq!(desk.counted().await, [1, 0]);
    let joined = desk.only("open").await;
    assert_eq!(id_of(&joined), id_of(&whole));
    assert_eq!(
        joined["ledger"],
        format!("entries walked {}", debit_of(&id))
    );
    refused(
        desk.accept(&joined).await,
        StatusCode::CONFLICT,
        "FINDING_NOT_ACCEPTABLE",
    );
    assert_eq!(desk.taken().await, 1);

    assert_eq!(desk.ended().await["result"], "MISMATCH");
    let asked = desk.only("open").await;
    let ledger = asked["ledger"].as_str().unwrap();
    assert!(ledger.starts_with("entries "), "{ledger}");
    assert!(
        ledger.contains(&format!("DEBIT {}", debit_of(&id))),
        "{ledger}"
    );
    assert!(ledger.contains("CREDIT "), "{ledger}");
    desk.accepted(&asked).await;
    assert_eq!(desk.counted().await, [0, 1]);
}

#[tokio::test]
async fn what_a_finding_shows_up_to_its_longest_length_is_not_accepted() {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;
    sqlx::query("UPDATE remittance_ledger_finding SET ledger = rpad(ledger, 4000, '.')")
        .execute(&desk.stack.pool)
        .await
        .unwrap();
    let cut = desk.only("open").await;
    assert_eq!(id_of(&cut), id_of(&finding));

    refused(
        desk.accept(&cut).await,
        StatusCode::CONFLICT,
        "FINDING_EVIDENCE_CUT",
    );
    assert_eq!(desk.taken().await, 0);
}

#[tokio::test]
async fn the_findings_are_listed_by_state_and_page_newest_first_and_name_staff_only_to_the_admin_console()
 {
    let desk = Desk::start().await;
    for _ in 0..3 {
        desk.lacks_its_credit().await;
    }
    assert_eq!(desk.ended().await["findings"], 3);
    let open = desk.findings("open").await;
    let ids: Vec<i64> = open.iter().map(id_of).collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.is_sorted_by(|newer, older| newer > older), "{ids:?}");
    desk.accepted(&open[2]).await;

    let first = desk
        .get("/remittance/ledger-findings?state=all&size=2")
        .await;
    assert_eq!(
        first["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(id_of)
            .collect::<Vec<_>>(),
        ids[..2]
    );
    assert_eq!(first["nextBefore"], ids[1]);
    let second = desk
        .get(&format!(
            "/remittance/ledger-findings?state=all&size=2&before={}",
            ids[1]
        ))
        .await;
    assert_eq!(second["findings"].as_array().unwrap().len(), 1);
    assert_eq!(id_of(&second["findings"][0]), ids[2]);
    assert_eq!(second["nextBefore"], Value::Null);
    assert_eq!(second["findings"][0]["lastAction"]["staff"], STAFF);

    let default = desk.get("/remittance/ledger-findings").await;
    assert_eq!(default["findings"].as_array().unwrap().len(), 2);
    let paged = desk
        .get("/remittance/ledger-findings?state=open&size=1")
        .await;
    assert_eq!(id_of(&paged["findings"][0]), ids[0]);
    assert_eq!(paged["nextBefore"], ids[0]);

    let (status, unnamed) = sent(desk.getting("/remittance/ledger-findings?state=accepted")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unnamed["findings"][0]["lastAction"]["staff"], Value::Null);
    assert_eq!(
        unnamed["findings"][0]["lastAction"]["reason"],
        "Looked at both sides"
    );

    for query in [
        "state=closed",
        "state=open&state=all",
        "size=0",
        "size=201",
        "before=0",
        "before=x",
    ] {
        let answer = sent(
            desk.getting(&format!("/remittance/ledger-findings?{query}"))
                .header("x-jaypay-staff", STAFF),
        )
        .await;
        let error = if query.starts_with("state") {
            "INVALID_STATE"
        } else {
            "INVALID_PAGE"
        };
        refused(answer, StatusCode::BAD_REQUEST, error);
    }
}

#[tokio::test]
async fn the_actions_on_a_finding_are_listed_newest_first_by_page_and_an_unknown_finding_is_not_found()
 {
    let desk = Desk::start().await;
    let (_, finding) = desk.missing().await;
    let id = id_of(&finding);
    desk.accepted(&finding).await;
    desk.withdraw(&finding).await;
    desk.accepted(&finding).await;

    let path = format!("/remittance/ledger-findings/{id}/actions");
    let first = desk.get(&format!("{path}?size=2")).await;
    let actions = first["actions"].as_array().unwrap();
    assert_eq!(
        actions
            .iter()
            .map(|action| &action["action"])
            .collect::<Vec<_>>(),
        ["ACCEPT", "WITHDRAW"]
    );
    assert_eq!(actions[0]["staff"], STAFF);
    let second = desk
        .get(&format!("{path}?size=2&before={}", first["nextBefore"]))
        .await;
    assert_eq!(second["actions"].as_array().unwrap().len(), 1);
    assert_eq!(second["actions"][0]["action"], "ACCEPT");
    assert_eq!(second["nextBefore"], Value::Null);
    let (_, unnamed) = sent(desk.getting(&path)).await;
    assert_eq!(unnamed["actions"][0]["staff"], Value::Null);

    for unknown in ["999999", "0", "x", "-1"] {
        refused(
            sent(desk.getting(&format!("/remittance/ledger-findings/{unknown}/actions"))).await,
            StatusCode::NOT_FOUND,
            "FINDING_NOT_FOUND",
        );
    }
    refused(
        sent(desk.acting(999_999, "accept", &accepting(&finding))).await,
        StatusCode::NOT_FOUND,
        "FINDING_NOT_FOUND",
    );
    refused(
        sent(desk.acting(999_999, "withdraw", &withdrawing())).await,
        StatusCode::NOT_FOUND,
        "FINDING_NOT_FOUND",
    );
}

#[tokio::test]
async fn a_pass_is_listed_with_the_lap_it_read_as_the_lap_is_now() {
    let desk = Desk::start().await;
    desk.stack.at_rest_long_ago(3, 450).await;
    assert_eq!(desk.ended().await["result"], "PASS");
    let reading = desk.stack.timed("b", READS_AGAIN);
    let mut pass = desk.stack.reads_the_lap(&reading).await;

    let listed = desk.get("/remittance/ledger-passes").await;
    let [open, without] = listed["passes"].as_array().unwrap().as_slice() else {
        panic!("{listed}");
    };
    assert_eq!(without["lap"], Value::Null);
    assert_eq!(without["lapReadSince"], Value::Null);
    assert!(
        open["lapReadSince"].as_str().unwrap().ends_with('Z'),
        "{open}"
    );
    assert!(open.get("lapId").is_none());
    let lap = &open["lap"];
    assert_eq!(
        json!([
            lap["lapId"],
            lap["reads"],
            lap["remittancesRead"],
            lap["entriesRead"],
            lap["afterTheLedgerWentBack"],
            lap["endedAt"],
            lap["heldBy"],
            lap["givenUpBy"]
        ]),
        json!([1, "REMITTANCES", 0, 0, false, null, null, null]),
        "{lap}"
    );
    for at in ["startedAt", "movedAt"] {
        assert!(lap[at].as_str().unwrap().ends_with('Z'), "{lap}");
    }
    assert_eq!(lap.as_object().unwrap().len(), 10);

    pass = support::passes::moved(reading.step(&pass).await.unwrap());
    let part = desk.get("/remittance/ledger-passes").await["passes"][0]["lap"].clone();
    assert_eq!(
        json!([part["remittancesRead"], part["endedAt"]]),
        json!([200, null])
    );
    desk.stack.money.reads.by_id_fail(true);
    desk.stack.finished(&reading, pass).await;
    let held = desk.get("/remittance/ledger-passes").await["passes"][0].clone();
    assert_eq!(held["phase"], "ENDED");
    assert_eq!(held["lap"]["remittancesRead"], 200);
    assert_eq!(held["lap"]["endedAt"], Value::Null);
    assert!(held["lap"]["heldBy"].is_string(), "{held}");

    desk.stack.money.reads.by_id_fail(false);
    desk.stack.ended(&reading).await;
    let passes = desk.get("/remittance/ledger-passes").await["passes"].clone();
    for pass in [&passes[0], &passes[1]] {
        assert_eq!(pass["lap"]["lapId"], 1);
        assert_eq!(pass["lap"]["remittancesRead"], 450);
        assert_eq!(pass["lap"]["reads"], "ENTRIES");
        assert_eq!(
            pass["lap"]["entriesRead"],
            i64::try_from(desk.stack.journal().await.len()).unwrap()
        );
        assert_eq!(pass["lap"]["heldBy"], Value::Null);
        assert!(pass["lap"]["endedAt"].is_string(), "{pass}");
    }
    assert_eq!(passes[2]["lap"], Value::Null);
}

#[tokio::test]
async fn the_passes_are_listed_newest_first_with_what_they_counted_and_with_what_waits_on_the_list()
{
    let desk = Desk::start().await;
    let none = desk.get("/remittance/ledger-passes").await;
    assert_eq!(none["passes"], json!([]));
    assert_eq!(
        none["listed"],
        json!({"remittances": 0, "oldestListedAt": null})
    );

    desk.stack.completed(AMOUNT).await;
    assert_eq!(desk.ended().await["result"], "PASS");
    desk.lacks_its_credit().await;
    desk.stack.requested().await;
    assert_eq!(desk.ended().await["result"], "MISMATCH");
    desk.worker.leased().await.unwrap().unwrap();

    let listed = desk.get("/remittance/ledger-passes?size=2").await;
    let passes = listed["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 2);
    let (running, ended) = (&passes[0], &passes[1]);
    assert_eq!(running["passId"], 3);
    assert_eq!(running["phase"], "WALKING");
    assert_eq!(running["result"], Value::Null);
    assert_eq!(running["endedAt"], Value::Null);
    assert_eq!(running["leasedBy"], "a");
    assert_eq!(running["startedBy"], "TIMER");
    assert_eq!(ended["passId"], 2);
    assert_eq!(ended["phase"], "ENDED");
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(ended["findings"], 1);
    assert_eq!(ended["walked"], true);
    assert_eq!(ended["stopped"], false);
    assert_eq!(ended["stopAskedByChange"], Value::Null);
    assert_eq!(ended["ledgerWentBack"], false);
    assert_eq!(ended["entriesNotAsked"], 0);
    assert_eq!(ended["entriesOfRemittances"], 1);
    assert!(ended["entriesWalked"].as_i64().unwrap() >= 1, "{ended}");
    assert_eq!(
        [
            "remittancesRead",
            "matched",
            "inProgress",
            "differing",
            "notCompared"
        ]
        .map(|count| ended[count].as_i64().unwrap()),
        [2, 0, 1, 1, 0]
    );
    assert!(
        ended["startedAt"].as_str().unwrap().ends_with('Z'),
        "{ended}"
    );
    assert_eq!(listed["nextBefore"], 2);
    assert_eq!(listed["listed"]["remittances"], 2);
    assert!(listed["listed"]["oldestListedAt"].is_string(), "{listed}");

    let older = desk.get("/remittance/ledger-passes?before=2").await;
    assert_eq!(older["passes"].as_array().unwrap().len(), 1);
    assert_eq!(older["passes"][0]["result"], "PASS");
    assert_eq!(older["passes"][0]["matched"], 1);
    assert_eq!(older["nextBefore"], Value::Null);
    refused(
        sent(desk.getting("/remittance/ledger-passes?size=many")).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
}

#[tokio::test]
async fn the_routes_of_the_check_are_served_beside_the_history_of_a_member() {
    let service = Remittance::start().await;
    let get = |path: &'static str| {
        service.send_once(
            service
                .client()
                .get(format!("{}{path}", service.service))
                .header("x-jaypay-staff", STAFF),
        )
    };

    let (status, passes) = get("/remittance/ledger-passes").await;
    assert_eq!(status, StatusCode::OK, "{passes}");
    assert_eq!(passes["passes"], json!([]));
    let (status, findings) = get("/remittance/ledger-findings").await;
    assert_eq!(status, StatusCode::OK, "{findings}");
    assert_eq!(findings["findings"], json!([]));
    let (status, actions) = get("/remittance/ledger-findings/1/actions").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{actions}");
    assert_eq!(actions["error"], "FINDING_NOT_FOUND");
    for action in ["accept", "withdraw"] {
        let (status, answer) = service
            .send_once(
                service
                    .client()
                    .post(format!(
                        "{}/remittance/ledger-findings/1/{action}",
                        service.service
                    ))
                    .header("x-jaypay-staff", STAFF)
                    .json(
                        &json!({"reasonCode": "OTHER", "reason": "Checked", "reference": "INC-1"}),
                    ),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        assert_eq!(answer["error"], "FINDING_NOT_FOUND");
    }
    let (status, history) = get("/remittance/12").await;
    assert_eq!(status, StatusCode::OK, "{history}");
}
