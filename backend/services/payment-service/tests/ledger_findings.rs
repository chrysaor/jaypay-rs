mod support;

use std::time::Duration;

use jaypay_common::metrics::Metrics;
use payment_service::{
    adapter::{
        ledger_findings::LedgerFindings,
        ledger_pass::{ACCEPTED, FINDINGS, Pass, PassGauges, Phase, Stepped},
        web::ledger_findings::routes,
    },
    domain::{debit_request_id, ledger_check::Finding},
};
use reqwest::StatusCode;
use serde_json::{Map, Value, json};
use sqlx::{AssertSqlSafe, postgres::PgPoolOptions};
use support::{
    beside::{PRICE, Terms},
    faults::went_back,
    passes::{Stack, Worker, moved},
    request_id, serve,
};
use tokio::{task::JoinHandle, time::sleep};

const STAFF: &str = "operator-kim";
const ENTRY: &str = "paid:by hand";

struct Desk {
    stack: Stack,
    worker: Worker,
    instances: [String; 2],
    client: reqwest::Client,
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
        "paymentService": finding["paymentService"],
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

fn summed(metrics: &Metrics, name: &str) -> i64 {
    let text = metrics.encode();
    let counts: Vec<i64> = text
        .lines()
        .filter(|line| line.starts_with(&format!("{name}{{")))
        .map(|line| line.rsplit(' ').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(counts.len(), Finding::ALL.len(), "{name} in {text}");
    counts.into_iter().sum()
}

async fn sent(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

impl Desk {
    async fn open() -> Self {
        let stack = Stack::start().await;
        let options = (*stack.pool().connect_options()).clone();
        let second = PgPoolOptions::new()
            .max_connections(3)
            .connect_with(options)
            .await
            .unwrap();
        let second = serve(routes(LedgerFindings::new(second))).await;
        Self {
            worker: stack.worker("a"),
            instances: [
                stack.beside.service.service.clone(),
                format!("http://{second}"),
            ],
            client: reqwest::Client::new(),
            stack,
        }
    }

    async fn ended(&self) -> Value {
        self.stack.ended(&self.worker).await
    }

    async fn missing(&self) -> (i64, Value) {
        let id = self.stack.one("PAID").await;
        self.stack.compared(&self.worker).await;
        (id, self.only("open").await)
    }

    async fn debited_although_failed(&self) -> (i64, Value) {
        let id = self.stack.debited("FAILED").await;
        self.stack.compared(&self.worker).await;
        (id, self.only("open").await)
    }

    async fn entry_of_nobody(&self) -> Value {
        self.stack.posts(ENTRY, &self.stack.terms).await;
        self.stack.every_entry_is_behind_the_bound().await;
        self.ended().await;
        self.only("open").await
    }

    fn getting(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.instances[0]))
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = sent(self.getting(path).header("x-jaypay-staff", STAFF)).await;
        assert_eq!(status, StatusCode::OK, "{path} {body}");
        body
    }

    async fn findings(&self, state: &str) -> Vec<Value> {
        let body = self
            .get(&format!("/payment/ledger-findings?state={state}"))
            .await;
        body["findings"].as_array().unwrap().clone()
    }

    async fn only(&self, state: &str) -> Value {
        let mut found = self.findings(state).await;
        assert_eq!(found.len(), 1, "{state} {found:?}");
        found.remove(0)
    }

    fn acting_at(
        &self,
        instance: usize,
        finding: i64,
        action: &str,
        body: &Value,
    ) -> reqwest::RequestBuilder {
        self.client
            .post(format!(
                "{}/payment/ledger-findings/{finding}/{action}",
                self.instances[instance]
            ))
            .header("x-jaypay-staff", STAFF)
            .json(body)
    }

    fn acting(&self, finding: i64, action: &str, body: &Value) -> reqwest::RequestBuilder {
        self.acting_at(0, finding, action, body)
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

    fn sending(
        &self,
        instance: usize,
        finding: &Value,
        action: &str,
    ) -> JoinHandle<(StatusCode, Value)> {
        let body = match action {
            "accept" => accepting(finding),
            _ => withdrawing(),
        };
        tokio::spawn(sent(self.acting_at(
            instance,
            id_of(finding),
            action,
            &body,
        )))
    }

    async fn counted(&self) -> [i64; 2] {
        let metrics = Metrics::default();
        PassGauges::new(&metrics)
            .read(self.stack.pool())
            .await
            .unwrap();
        [FINDINGS, ACCEPTED].map(|name| summed(&metrics, name))
    }

    async fn taken(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM payment_ledger_finding_action")
            .fetch_one(self.stack.pool())
            .await
            .unwrap()
    }

    async fn everything_but_the_actions(&self) -> [Value; 3] {
        let payments = sqlx::query_scalar(
            "SELECT jsonb_build_array( \
                 (SELECT jsonb_agg(payment ORDER BY payment_id) FROM payment), \
                 (SELECT jsonb_agg(batch ORDER BY batch_id) FROM payout_batch batch), \
                 (SELECT jsonb_agg(kept ORDER BY payout_id) FROM old_payout kept), \
                 (SELECT jsonb_agg(refund ORDER BY refund_id) FROM refund))",
        )
        .fetch_one(self.stack.pool())
        .await
        .unwrap();
        let ledger = sqlx::query_scalar(
            "SELECT jsonb_build_array( \
                 (SELECT jsonb_agg(entry ORDER BY entry_key) FROM ledger_entry entry), \
                 (SELECT jsonb_agg(line ORDER BY line_id) FROM ledger_line line), \
                 (SELECT jsonb_agg(command ORDER BY scope, business_id) FROM ledger_command command))",
        )
        .fetch_one(self.stack.beside.money.pool())
        .await
        .unwrap();
        [self.stack.everything_kept().await, payments, ledger]
    }

    async fn is_changed(&self, sql: &'static str, finding: &Value) {
        let changed = sqlx::query(sql)
            .bind(id_of(finding))
            .execute(self.stack.pool())
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 1, "{sql}");
    }

    async fn the_ledger_has_another_incarnation(&self) {
        sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
            .execute(self.stack.beside.money.pool())
            .await
            .unwrap();
    }

    async fn wait_for_the_row(&self, many: i64) {
        for _ in 0..500 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(self.stack.pool())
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
        let mut held = self.stack.pool().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM payment_ledger_finding WHERE finding_id = $1 FOR UPDATE")
            .bind(id_of(finding))
            .execute(&mut *held)
            .await
            .unwrap();
        held
    }

    async fn at(&self, phase: Phase) -> Pass {
        let mut pass = self.stack.leased(&self.worker).await;
        while pass.phase != phase {
            pass = moved(self.worker.step(&pass).await.unwrap());
        }
        pass
    }

    async fn a_step_and_an_acceptance(
        &self,
        finding: &Value,
        pass: &Pass,
        step_first: bool,
    ) -> (Pass, (StatusCode, Value)) {
        let held = self.hold(finding).await;
        let step = || {
            let (worker, pass) = (self.worker.clone(), pass.clone());
            tokio::spawn(async move { worker.step(&pass).await })
        };
        let (stepping, acting) = if step_first {
            let stepping = step();
            self.wait_for_the_row(1).await;
            (stepping, self.sending(1, finding, "accept"))
        } else {
            let acting = self.sending(1, finding, "accept");
            self.wait_for_the_row(1).await;
            (step(), acting)
        };
        self.wait_for_the_row(2).await;
        held.commit().await.unwrap();
        (
            moved(stepping.await.unwrap().unwrap()),
            acting.await.unwrap(),
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_difference_of_a_payout_is_accepted_only_with_the_role_of_a_settlement_manager() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;
    desk.is_changed(
        "UPDATE payment_ledger_finding SET kind = 'PAYOUT_DIFFERS' WHERE finding_id = $1",
        &finding,
    )
    .await;
    let as_a = |roles: &str| {
        desk.acting(id_of(&finding), "accept", &accepting(&finding))
            .header("x-jaypay-staff-roles", roles)
    };

    let needs = "FINDING_NEEDS_A_SETTLEMENT_MANAGER";
    refused(desk.accept(&finding).await, StatusCode::FORBIDDEN, needs);
    for roles in [
        "operator",
        "admin,settlement-viewer",
        "operator,settlement-operator",
    ] {
        refused(sent(as_a(roles)).await, StatusCode::FORBIDDEN, needs);
    }
    assert_eq!(desk.taken().await, 0);

    for roles in ["operator,settlement-manager", "operator,settlement-admin"] {
        let (status, accepted) = sent(as_a(roles)).await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["state"], "ACCEPTED", "{accepted}");
        let (status, withdrawn) = desk.withdraw(&finding).await;
        assert_eq!(status, StatusCode::OK, "{withdrawn}");
        assert_eq!(withdrawn["state"], "OPEN", "{withdrawn}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_keeps_who_why_and_what_was_shown_and_changes_nothing_else() {
    let desk = Desk::open().await;
    let (id, finding) = desk.missing().await;
    assert_eq!(finding["paymentId"], id);
    assert_eq!(finding["refundId"], Value::Null);
    assert_eq!(finding["entryKey"], Value::Null);
    assert_eq!(finding["postingXid"], Value::Null);
    assert_eq!(finding["kind"], "PAYMENT_WITHOUT_A_DEBIT");
    assert_eq!(finding["state"], "OPEN");
    assert_eq!(finding["lastAction"], Value::Null);
    assert_eq!(desk.counted().await, [1, 0]);
    let before = desk.everything_but_the_actions().await;

    let accepted = desk.accepted(&finding).await;
    let action = &accepted["lastAction"];
    for (field, expected) in [
        ("action", json!("ACCEPT")),
        ("staff", json!(STAFF)),
        ("reasonCode", json!("CONFIRMED_WITH_THE_OTHER_SIDE")),
        ("reason", json!("Looked at both sides")),
        ("reference", json!("INC-7")),
        ("paymentService", finding["paymentService"].clone()),
        ("ledger", finding["ledger"].clone()),
    ] {
        assert_eq!(action[field], expected, "{field}");
    }
    assert!(finding["paymentService"].is_string() && finding["ledger"].is_string());
    assert!(action["actedAt"].is_string() && action["actionId"].is_i64());

    assert_eq!(before, desk.everything_but_the_actions().await);
    let kept: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(kept) FROM payment_ledger_finding_action kept ORDER BY action_id",
    )
    .fetch_all(desk.stack.pool())
    .await
    .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["staff"], STAFF);
    assert_eq!(kept[0]["payment_service"], finding["paymentService"]);
    assert_eq!(kept[0]["ledger"], finding["ledger"]);
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.only("accepted").await, accepted);
    assert_eq!(desk.findings("open").await, [] as [Value; 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_sees_the_same_again_leaves_it_accepted_and_still_ends_as_a_mismatch() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;
    desk.accepted(&finding).await;

    let pass = desk.ended().await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(pass["findings"], 1);
    let accepted = desk.only("accepted").await;
    assert_eq!(accepted["passesSeen"], 2);
    assert_eq!(accepted["findingId"], finding["findingId"]);
    assert_eq!(desk.counted().await, [0, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_shows_something_else_on_either_side_counts_again() {
    let desk = Desk::open().await;
    let (id, finding) = desk.missing().await;
    desk.accepted(&finding).await;

    desk.stack.costs_another_fee(id).await;
    desk.ended().await;
    let changed = desk.only("open").await;
    assert_eq!(changed["findingId"], finding["findingId"]);
    assert_ne!(changed["paymentService"], finding["paymentService"]);
    assert_eq!(changed["ledger"], finding["ledger"]);
    assert_eq!(changed["lastAction"]["action"], "ACCEPT");
    assert_eq!(
        changed["lastAction"]["paymentService"],
        finding["paymentService"]
    );
    assert_eq!(desk.counted().await, [1, 0]);
    refused(
        desk.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CHANGED",
    );
    desk.accepted(&changed).await;
    assert_eq!(desk.counted().await, [0, 1]);

    let merchant = &desk.stack.terms.merchant;
    desk.stack
        .beside
        .ledger(
            "/money/decrease",
            json!({
                "requestId": debit_request_id(id),
                "targetMembershipId": desk.stack.beside.payer_with(1).await,
                "amount": PRICE, "merchantId": merchant, "fee": 250,
            }),
        )
        .await;
    desk.ended().await;
    let refused_debit = desk.only("open").await;
    assert_eq!(refused_debit["findingId"], finding["findingId"]);
    assert_eq!(refused_debit["paymentService"], changed["paymentService"]);
    assert_ne!(refused_debit["ledger"], changed["ledger"]);
    assert_eq!(desk.counted().await, [1, 0]);
    assert_eq!(desk.taken().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_was_mended_and_comes_back_the_same_is_not_accepted() {
    let desk = Desk::open().await;
    let (id, finding) = desk.debited_although_failed().await;
    assert_eq!(finding["kind"], "DEBIT_OF_A_FAILED_PAYMENT");
    desk.accepted(&finding).await;

    desk.stack.become_(&[id], "PAID").await;
    assert_eq!(desk.ended().await["result"], "PASS");
    assert_eq!(desk.counted().await, [0, 0]);
    let cleared = desk.only("all").await;
    assert_eq!(cleared["state"], "CLEARED");
    assert_eq!(cleared["lastAction"]["action"], "ACCEPT");
    assert!(cleared["clearedAt"].is_string() && cleared["clearedPassId"].is_i64());

    desk.stack.become_(&[id], "FAILED").await;
    desk.the_ledger_has_another_incarnation().await;
    desk.ended().await;
    let again = desk.only("open").await;
    assert_ne!(again["findingId"], finding["findingId"]);
    for side in ["paymentService", "ledger"] {
        assert_eq!(again[side], finding[side], "{side}");
    }
    assert_eq!(again["lastAction"], Value::Null);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_kind_of_difference_of_an_accepted_payment_counts_and_an_unread_one_stays_accepted()
{
    let desk = Desk::open().await;
    let (id, finding) = desk.missing().await;
    desk.accepted(&finding).await;

    desk.stack.beside.faults.fail_for([debit_request_id(id)]);
    assert_eq!(desk.ended().await["result"], "INCOMPLETE");
    assert_eq!(desk.only("not-compared").await["paymentId"], id);
    assert_eq!(
        desk.only("accepted").await["findingId"],
        finding["findingId"]
    );
    assert_eq!(desk.counted().await, [0, 1]);
    desk.stack.beside.faults.fail_for([]);

    let other = Terms {
        price: PRICE + 1,
        ..desk.stack.terms.clone()
    };
    desk.stack.beside.is_debited_as(id, &other).await;
    desk.ended().await;
    let differs = desk.only("open").await;
    assert_eq!(differs["kind"], "DEBIT_DIFFERS");
    assert_ne!(differs["findingId"], finding["findingId"]);
    assert_eq!(desk.findings("accepted").await, [] as [Value; 0]);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_accepted_debit_of_a_failed_payment_gives_nothing_back_and_stays_accepted_after_it_was()
{
    let desk = Desk::open().await;
    let (id, finding) = desk.debited_although_failed().await;
    let Terms {
        payer, merchant, ..
    } = &desk.stack.terms;
    desk.stack
        .beside
        .asks(
            "/ledger/adjustment-requests",
            json!({
                "requestId": request_id(),
                "lines": [
                    {"accountType": "WALLET", "accountOwner": payer, "amount": -PRICE},
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": PRICE},
                ],
                "incident": "INC-8", "reasonCode": "SYSTEM_FAULT",
                "reason": format!("The failed payment {id} was debited"), "reference": "ticket 8",
            }),
        )
        .await;
    desk.stack.every_entry_is_behind_the_bound().await;
    desk.ended().await;
    assert_eq!(desk.only("open").await["findingId"], finding["findingId"]);
    let entries = desk.stack.entries_in_the_journal().await;

    desk.accepted(&finding).await;
    assert_eq!(desk.ended().await["result"], "MISMATCH");
    assert_eq!(desk.counted().await, [0, 1]);
    assert_eq!(desk.stack.entries_in_the_journal().await, entries);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_that_names_no_payment_is_accepted_and_counts_again_once_it_shows_something_else()
{
    let desk = Desk::open().await;
    let finding = desk.entry_of_nobody().await;
    let posted: String = sqlx::query_scalar(
        "SELECT posting_xid::text FROM ledger_entry WHERE entry_key = 'paid:by hand'",
    )
    .fetch_one(desk.stack.beside.money.pool())
    .await
    .unwrap();
    assert_eq!(finding["kind"], "DEBIT_WITHOUT_A_PAYMENT");
    assert_eq!(finding["paymentId"], Value::Null);
    assert_eq!(finding["entryKey"], ENTRY);
    assert_eq!(finding["postingXid"], json!(posted));

    let accepted = desk.accepted(&finding).await;
    assert_eq!(accepted["entryKey"], ENTRY);
    for passes_seen in 2..=3 {
        assert_eq!(desk.ended().await["result"], "MISMATCH");
        let still = desk.only("accepted").await;
        assert_eq!(still["passesSeen"], passes_seen);
        assert_eq!(desk.counted().await, [0, 1]);
    }

    desk.stack
        .in_the_ledger(
            "UPDATE ledger_line SET account_owner = '987654' \
             WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'",
            ENTRY,
        )
        .await;
    desk.ended().await;
    let changed = desk.only("open").await;
    assert_eq!(changed["findingId"], finding["findingId"]);
    assert_ne!(changed["ledger"], finding["ledger"]);
    assert_eq!(changed["lastAction"]["ledger"], finding["ledger"]);
    assert_eq!(desk.counted().await, [1, 0]);
    desk.accepted(&changed).await;

    desk.stack.is_taken_out_of_the_journal(ENTRY).await;
    assert_eq!(desk.ended().await["result"], "PASS");
    assert_eq!(desk.only("all").await["state"], "CLEARED");
    assert_eq!(desk.counted().await, [0, 0]);

    let gone = desk.stack.one("PAID").await;
    desk.stack
        .beside
        .is_debited_as(gone, &desk.stack.terms)
        .await;
    sqlx::query("DELETE FROM payment WHERE payment_id = $1")
        .bind(gone)
        .execute(desk.stack.pool())
        .await
        .unwrap();
    desk.stack.every_entry_is_behind_the_bound().await;
    desk.stack.compared(&desk.worker).await;
    let without_a_row = desk.only("open").await;
    assert_eq!(without_a_row["kind"], "DEBIT_WITHOUT_A_PAYMENT");
    assert_eq!(without_a_row["paymentId"], gone);
    assert_eq!(without_a_row["entryKey"], Value::Null);
    assert_eq!(without_a_row["paymentService"], "no payment");
    desk.accepted(&without_a_row).await;
    desk.ended().await;
    assert_eq!(desk.counted().await, [0, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_of_a_refund_names_it_is_listed_like_the_others_and_accepted_until_it_changes() {
    let desk = Desk::open().await;
    let stack = &desk.stack;
    let payment = stack.debited("PAID").await;
    let made = stack.refunded(payment, "AWAITING_APPROVAL").await;
    let waits = stack.refund(payment, "AWAITING_APPROVAL").await;
    let unknown = stack.refund(payment, "LOST").await;
    stack.compared(&desk.worker).await;

    let finding = desk.only("open").await;
    assert_eq!(
        [
            &finding["paymentId"],
            &finding["refundId"],
            &finding["kind"]
        ],
        [
            &json!(payment),
            &json!(made),
            &json!("ENTRY_OF_A_REFUND_NOT_MADE")
        ]
    );
    for (state, kind, refund) in [
        ("not-compared", "REFUND_NOT_COMPARED", unknown),
        ("still-open", "REFUND_STILL_OPEN", waits),
    ] {
        let listed = desk.only(state).await;
        assert_eq!(listed["kind"], kind);
        assert_eq!(listed["refundId"], refund);
        assert_eq!(listed["state"], state.replace('-', "_").to_uppercase());
    }

    desk.accepted(&finding).await;
    assert_eq!(desk.counted().await, [0, 1]);
    desk.ended().await;
    assert_eq!(desk.counted().await, [0, 1]);
    stack.refund_becomes(made, "REFUSED").await;
    desk.ended().await;
    assert_eq!(desk.counted().await, [1, 0]);
    assert_eq!(id_of(&desk.only("open").await), id_of(&finding));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_what_the_finding_shows_now_is_accepted() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;

    for (side, shown) in [
        ("paymentService", json!("something else")),
        ("ledger", json!("something else")),
        ("paymentService", Value::Null),
        ("ledger", Value::Null),
    ] {
        let mut other = finding.clone();
        other[side] = shown;
        refused(
            desk.accept(&other).await,
            StatusCode::CONFLICT,
            "FINDING_CHANGED",
        );
    }
    let mut number = accepting(&finding);
    number["ledger"] = json!(7);
    let (status, _) = sent(desk.acting(id_of(&finding), "accept", &number)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(desk.taken().await, 0);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[derive(Clone, Copy, Debug)]
enum Judged {
    TheSame,
    Another,
    Mended,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_and_an_action_on_the_same_payment_follow_each_other_in_either_order() {
    let desk = Desk::open().await;
    for judged in [Judged::TheSame, Judged::Another, Judged::Mended] {
        for step_first in [true, false] {
            let case = format!("{judged:?}, the step first: {step_first}");
            let (id, finding) = desk.missing().await;
            let taken = desk.taken().await;
            let pass = desk.at(Phase::LookingBack).await;
            match judged {
                Judged::TheSame => {}
                Judged::Another => desk.stack.costs_another_fee(id).await,
                Judged::Mended => desk.stack.beside.is_debited_as(id, &desk.stack.terms).await,
            }

            let (pass, (status, body)) = desk
                .a_step_and_an_acceptance(&finding, &pass, step_first)
                .await;

            let expected = match (step_first, judged) {
                (false, _) | (true, Judged::TheSame) => None,
                (true, Judged::Another) => Some("FINDING_CHANGED"),
                (true, Judged::Mended) => Some("FINDING_CLEARED"),
            };
            match expected {
                None => {
                    assert_eq!(status, StatusCode::OK, "{case} {body}");
                    assert_eq!(desk.taken().await, taken + 1, "{case}");
                }
                Some(error) => {
                    refused((status, body), StatusCode::CONFLICT, error);
                    assert_eq!(desk.taken().await, taken, "{case}");
                }
            }
            let (state, counted) = match judged {
                Judged::TheSame => ("ACCEPTED", [0, 1]),
                Judged::Another => ("OPEN", [1, 0]),
                Judged::Mended => ("CLEARED", [0, 0]),
            };
            assert_eq!(desk.findings("all").await[0]["state"], state, "{case}");
            assert_eq!(desk.counted().await, counted, "{case}");
            desk.stack.finished(&desk.worker, pass).await;
            assert_eq!(desk.counted().await, counted, "{case}");

            sqlx::query(
                "UPDATE payment_ledger_finding SET cleared_at = now(), cleared_pass_id = last_pass_id \
                 WHERE cleared_at IS NULL",
            )
            .execute(desk.stack.pool())
            .await
            .unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_and_an_action_on_the_same_entry_follow_each_other_in_either_order() {
    let desk = Desk::open().await;
    for mended in [false, true] {
        for step_first in [true, false] {
            let case = format!("mended: {mended}, the step first: {step_first}");
            let finding = desk.entry_of_nobody().await;
            let pass = desk.at(Phase::LookingAtEntries).await;
            if mended {
                desk.stack.is_taken_out_of_the_journal(ENTRY).await;
            }

            let (pass, (status, body)) = desk
                .a_step_and_an_acceptance(&finding, &pass, step_first)
                .await;

            if mended && step_first {
                refused((status, body), StatusCode::CONFLICT, "FINDING_CLEARED");
            } else {
                assert_eq!(status, StatusCode::OK, "{case} {body}");
            }
            let (state, counted) = if mended {
                ("CLEARED", [0, 0])
            } else {
                ("ACCEPTED", [0, 1])
            };
            assert_eq!(desk.findings("all").await[0]["state"], state, "{case}");
            assert_eq!(desk.counted().await, counted, "{case}");
            desk.stack.finished(&desk.worker, pass).await;
            assert_eq!(desk.counted().await, counted, "{case}");

            if !mended {
                desk.stack.is_taken_out_of_the_journal(ENTRY).await;
                desk.ended().await;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_accepted_at_one_instance_while_a_pass_runs_holds_at_every_step_of_another() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;
    desk.stack.posts(ENTRY, &desk.stack.terms).await;
    desk.stack.every_entry_is_behind_the_bound().await;
    desk.ended().await;
    let entry = desk.findings("open").await[0].clone();
    assert_eq!(entry["entryKey"], ENTRY);

    let pass = desk.stack.leased(&desk.worker).await;
    let mut pass = moved(desk.worker.step(&pass).await.unwrap());
    for finding in [&finding, &entry] {
        let (status, body) = desk.sending(1, finding, "accept").await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    desk.worker.release(&pass).await.unwrap();
    let other = desk.stack.worker("b");
    let mut steps = 0;
    pass = other.leased().await.unwrap().unwrap();
    loop {
        assert_eq!(desk.counted().await, [0, 2], "{:?}", pass.phase);
        assert_eq!(desk.findings("accepted").await.len(), 2);
        match other.step(&pass).await.unwrap() {
            Stepped::Moved(next) => pass = *next,
            Stepped::Ended(ended) => {
                assert_eq!((ended.result.as_str(), ended.findings), ("MISMATCH", 2));
                break;
            }
            stepped => panic!("{stepped:?}"),
        }
        steps += 1;
    }
    assert!(steps >= 4, "{steps}");
    assert_eq!(desk.counted().await, [0, 2]);

    let (status, body) = desk.sending(0, &entry, "withdraw").await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, seen) = sent(
        desk.client
            .get(format!("{}/payment/ledger-findings", desk.instances[1])),
    )
    .await;
    assert_eq!(seen["findings"][0]["entryKey"], ENTRY);
    assert_eq!(seen["findings"][0]["lastAction"]["action"], "WITHDRAW");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_action_that_waits_longer_than_a_statement_may_run_keeps_nothing() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;

    let held = desk.hold(&finding).await;
    let (status, _) = desk.accept(&finding).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    held.commit().await.unwrap();
    assert_eq!(desk.taken().await, 0);
    assert_eq!(desk.counted().await, [1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_actions_at_two_instances_follow_each_other_and_the_second_sees_the_first() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;

    let held = desk.hold(&finding).await;
    let both = [
        desk.sending(0, &finding, "accept"),
        desk.sending(1, &finding, "accept"),
    ];
    desk.wait_for_the_row(2).await;
    held.commit().await.unwrap();
    let mut answers = Vec::new();
    for answer in both {
        let (status, body) = answer.await.unwrap();
        answers.push((status.as_u16(), body["error"].clone()));
    }
    answers.sort_by_key(|(status, _)| *status);
    assert_eq!(
        answers,
        [(200, Value::Null), (409, json!("FINDING_ALREADY_ACCEPTED"))]
    );
    assert_eq!(desk.taken().await, 1);
    refused(
        desk.accept(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_ALREADY_ACCEPTED",
    );
    assert_eq!(desk.taken().await, 1);

    for (actions, statuses, counted) in [
        (["withdraw", "accept"], [200, 200], [0, 1]),
        (["accept", "withdraw"], [409, 200], [1, 0]),
    ] {
        let held = desk.hold(&finding).await;
        let first = desk.sending(0, &finding, actions[0]);
        desk.wait_for_the_row(1).await;
        let second = desk.sending(1, &finding, actions[1]);
        desk.wait_for_the_row(2).await;
        held.commit().await.unwrap();
        let answered = [first.await.unwrap(), second.await.unwrap()];
        assert_eq!(
            answered.clone().map(|(status, _)| status.as_u16()),
            statuses,
            "{actions:?} {answered:?}"
        );
        assert_eq!(desk.counted().await, counted, "{actions:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_no_difference_shown_whole_is_not_accepted() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;
    let made = async |kind: &str, ledger: i32, cleared: bool| -> Value {
        let made: i64 = sqlx::query_scalar(
            "INSERT INTO payment_ledger_finding (payment_id, kind, first_pass_id, last_pass_id, \
                 payment_service, ledger, cleared_pass_id, cleared_at) \
             SELECT (SELECT max(payment_id) + 1 FROM payment_ledger_finding), $1, pass_id, pass_id, \
                 repeat('é', 2000), repeat('é', $2), \
                 CASE WHEN $3 THEN pass_id END, CASE WHEN $3 THEN now() END \
             FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 1 RETURNING finding_id",
        )
        .bind(kind)
        .bind(ledger)
        .bind(cleared)
        .fetch_one(desk.stack.pool())
        .await
        .unwrap();
        desk.findings("all")
            .await
            .into_iter()
            .find(|finding| id_of(finding) == made)
            .unwrap()
    };

    let of_a_refund = async |kind: &str| -> Value {
        let made: i64 = sqlx::query_scalar(
            "INSERT INTO payment_ledger_finding (payment_id, refund_id, kind, first_pass_id, last_pass_id, \
                 payment_service, ledger) \
             SELECT 1, 1, $1, max(pass_id), max(pass_id), '', '' FROM payment_ledger_pass RETURNING finding_id",
        )
        .bind(kind)
        .fetch_one(desk.stack.pool())
        .await
        .unwrap();
        desk.findings("all")
            .await
            .into_iter()
            .find(|finding| id_of(finding) == made)
            .unwrap()
    };
    for (finding, error) in [
        (
            made("NOT_COMPARED", 5, false).await,
            "FINDING_NOT_ACCEPTABLE",
        ),
        (made("STILL_OPEN", 5, false).await, "FINDING_NOT_ACCEPTABLE"),
        (
            of_a_refund("REFUND_NOT_COMPARED").await,
            "FINDING_NOT_ACCEPTABLE",
        ),
        (
            of_a_refund("REFUND_STILL_OPEN").await,
            "FINDING_NOT_ACCEPTABLE",
        ),
        (made("DEBIT_DIFFERS", 5, true).await, "FINDING_CLEARED"),
        (
            made("DEBIT_DIFFERS", 4_000, false).await,
            "FINDING_EVIDENCE_CUT",
        ),
    ] {
        refused(desk.accept(&finding).await, StatusCode::CONFLICT, error);
    }
    for unknown in ["999999", "0", "-1", "a", "99999999999999999999"] {
        for action in ["accept", "withdraw"] {
            let path = format!(
                "{}/payment/ledger-findings/{unknown}/{action}",
                desk.instances[0]
            );
            let request = desk
                .client
                .post(path)
                .header("x-jaypay-staff", STAFF)
                .json(&accepting(&finding));
            refused(
                sent(request).await,
                StatusCode::NOT_FOUND,
                "FINDING_NOT_FOUND",
            );
        }
        let path = format!("/payment/ledger-findings/{unknown}/actions");
        refused(
            sent(desk.getting(&path)).await,
            StatusCode::NOT_FOUND,
            "FINDING_NOT_FOUND",
        );
    }
    assert_eq!(desk.taken().await, 0);

    let longest = made("DEBIT_DIFFERS", 3_999, false).await;
    desk.accepted(&longest).await;
    assert_eq!(desk.counted().await, [2, 1]);
    desk.accepted(&finding).await;
    assert_eq!(desk.counted().await, [1, 2]);
    desk.is_changed(
        "UPDATE payment_ledger_finding SET ledger = repeat('a', 4000) WHERE finding_id = $1",
        &finding,
    )
    .await;
    assert_eq!(desk.counted().await, [2, 1]);
    let (status, body) = desk.withdraw(&finding).await;
    assert_eq!((status, &body["state"]), (StatusCode::OK, &json!("OPEN")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_action_names_its_staff_member_its_reason_and_the_evidence_of_what_it_accepts() {
    let desk = Desk::open().await;
    let (_, finding) = desk.missing().await;
    let without = |field: &str| {
        let mut body = accepting(&finding);
        body.as_object_mut().unwrap().remove(field);
        body
    };
    let mut unknown = accepting(&finding);
    unknown["reasonCode"] = json!("BECAUSE");

    for (body, error) in [
        (without("reason"), "REVIEW_REASON_REQUIRED"),
        (unknown, "REVIEW_REASON_CODE_UNKNOWN"),
        (without("reference"), "EVIDENCE_REQUIRED"),
    ] {
        let request = desk.acting(id_of(&finding), "accept", &body);
        refused(sent(request).await, StatusCode::BAD_REQUEST, error);
    }
    let path = format!(
        "{}/payment/ledger-findings/{}",
        desk.instances[0],
        id_of(&finding)
    );
    for (action, body) in [("accept", accepting(&finding)), ("withdraw", withdrawing())] {
        let nobody = desk.client.post(format!("{path}/{action}")).json(&body);
        refused(sent(nobody).await, StatusCode::FORBIDDEN, "STAFF_NOT_NAMED");
        refused(
            sent(desk.acting(id_of(&finding), action, &json!({}))).await,
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_REQUIRED",
        );
    }
    assert_eq!(desk.taken().await, 0);

    let action = "INSERT INTO payment_ledger_finding_action \
        (finding_id, action, staff, reason_code, reason, reference, payment_service, ledger) SELECT finding_id,";
    for values in [
        "'ACCEPT', 'kim', 'OTHER', 'r', NULL, 'a', 'b'",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', NULL, 'b'",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', 'a', NULL",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', repeat('a', 2001), 'b'",
        "'ACCEPT', 'kim', 'OTHER', 'r', 'e', 'a', repeat('b', 4000)",
        "'WITHDRAW', 'kim', 'OTHER', 'r', 'e', 'a', NULL",
        "'WITHDRAW', 'kim', 'OTHER', 'r', 'e', NULL, 'b'",
        "'CLOSE', 'kim', 'OTHER', 'r', 'e', NULL, NULL",
        "'WITHDRAW', '', 'OTHER', 'r', 'e', NULL, NULL",
    ] {
        let sql = format!("{action} {values} FROM payment_ledger_finding");
        let error = sqlx::query(AssertSqlSafe(sql))
            .execute(desk.stack.pool())
            .await
            .expect_err(values)
            .to_string();
        assert!(
            error.contains("payment_ledger_finding_action"),
            "{values}: {error}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withdrawn_acceptance_counts_again_and_can_be_given_again() {
    let desk = Desk::open().await;
    let (id, finding) = desk.missing().await;
    let not_accepted = |answer| refused(answer, StatusCode::CONFLICT, "FINDING_NOT_ACCEPTED");
    not_accepted(desk.withdraw(&finding).await);
    desk.accepted(&finding).await;

    let (status, body) = desk.withdraw(&finding).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "OPEN");
    assert_eq!(body["lastAction"]["action"], "WITHDRAW");
    for field in ["reference", "paymentService", "ledger"] {
        assert_eq!(body["lastAction"][field], Value::Null, "{field}");
    }
    assert_eq!(desk.counted().await, [1, 0]);
    not_accepted(desk.withdraw(&finding).await);
    desk.accepted(&finding).await;
    assert_eq!(desk.counted().await, [0, 1]);

    desk.stack.costs_another_fee(id).await;
    desk.ended().await;
    let (status, _) = desk.withdraw(&finding).await;
    assert_eq!(status, StatusCode::OK);
    desk.accepted(&desk.only("open").await).await;
    desk.stack.beside.is_debited_as(id, &desk.stack.terms).await;
    desk.ended().await;
    refused(
        desk.withdraw(&finding).await,
        StatusCode::CONFLICT,
        "FINDING_CLEARED",
    );
    assert_eq!(desk.taken().await, 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_findings_are_listed_by_state_and_page_and_name_staff_only_to_the_admin_console() {
    let desk = Desk::open().await;
    desk.stack.these("PAID", 3).await;
    let waiting = desk.stack.one("REQUESTED").await;
    desk.stack.compared(&desk.worker).await;
    let open = desk.findings("open").await;
    assert_eq!(open.len(), 3);
    assert!(open.is_sorted_by_key(|finding| -id_of(finding)));
    let still_open = desk.only("still-open").await;
    assert_eq!(still_open["paymentId"], waiting);
    assert_eq!(still_open["state"], "STILL_OPEN");
    desk.accepted(&open[1]).await;
    desk.withdraw(&open[1]).await;
    desk.accepted(&open[1]).await;
    desk.is_changed(
        "UPDATE payment_ledger_finding SET kind = 'NOT_COMPARED' WHERE finding_id = $1",
        &open[2],
    )
    .await;

    let ids =
        async |state: &str| -> Vec<i64> { desk.findings(state).await.iter().map(id_of).collect() };
    assert_eq!(ids("open").await, [id_of(&open[0])]);
    assert_eq!(ids("accepted").await, [id_of(&open[1])]);
    assert_eq!(ids("not-compared").await, [id_of(&open[2])]);
    let all = ids("all").await;
    assert_eq!(all.len(), 4);
    let by_default = desk.get("/payment/ledger-findings").await;
    assert_eq!(by_default["findings"], json!(desk.findings("open").await));
    assert_eq!(by_default["nextBefore"], Value::Null);

    let first = desk.get("/payment/ledger-findings?state=all&size=3").await;
    assert_eq!(first["findings"].as_array().unwrap().len(), 3);
    assert_eq!(first["nextBefore"], all[2]);
    let rest = desk
        .get(&format!(
            "/payment/ledger-findings?state=all&size=3&before={}",
            first["nextBefore"]
        ))
        .await;
    assert_eq!(rest["findings"][0]["findingId"], all[3]);
    assert_eq!(rest["nextBefore"], Value::Null);
    desk.accepted(&open[0]).await;
    let first = desk
        .get("/payment/ledger-findings?state=accepted&size=1")
        .await;
    assert_eq!(first["findings"][0]["findingId"], open[0]["findingId"]);
    let next = format!(
        "/payment/ledger-findings?state=accepted&size=1&before={}",
        first["nextBefore"]
    );
    let next = desk.get(&next).await;
    assert_eq!(next["findings"][0]["findingId"], open[1]["findingId"]);
    assert_eq!(next["nextBefore"], Value::Null);

    let path = format!("/payment/ledger-findings/{}/actions", id_of(&open[1]));
    let taken = desk.get(&path).await;
    let named: Vec<&Value> = taken["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| &action["action"])
        .collect();
    assert_eq!(named, ["ACCEPT", "WITHDRAW", "ACCEPT"]);
    assert_eq!(taken["actions"][0]["staff"], STAFF);
    let last = desk.get(&format!("{path}?size=1")).await;
    assert_eq!(last["nextBefore"], last["actions"][0]["actionId"]);

    let (_, unnamed) = sent(desk.getting(&path)).await;
    assert_eq!(unnamed["actions"][0]["staff"], Value::Null);
    assert_eq!(unnamed["actions"][0]["reason"], "Looked at both sides");
    let (_, unnamed) = sent(desk.getting("/payment/ledger-findings?state=accepted")).await;
    assert_eq!(unnamed["findings"][0]["lastAction"]["staff"], Value::Null);

    for (query, error) in [
        ("?state=closed", "INVALID_STATE"),
        ("?state=open&state=all", "INVALID_STATE"),
        ("?size=0", "INVALID_PAGE"),
        ("?size=201", "INVALID_PAGE"),
        ("?before=a", "INVALID_PAGE"),
    ] {
        refused(
            sent(desk.getting(&format!("/payment/ledger-findings{query}"))).await,
            StatusCode::BAD_REQUEST,
            error,
        );
    }
    refused(
        sent(desk.getting(&format!("{path}?size=0"))).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
}

fn as_answered(pass: &Value) -> Map<String, Value> {
    let hidden = [
        "ceiling_id",
        "refund_ceiling_id",
        "ceiling_read_at",
        "looked_after",
        "looked_after_payment",
        "steps",
        "lease_id",
        "entry_asked_after",
        "ledger_incarnation",
    ];
    let asked_to_stop = pass["stop_asked_by_change"] != Value::Null;
    let told_apart = [
        ("stopped", pass["result"] == "INCOMPLETE" && asked_to_stop),
        ("gave_up", pass["gave_up"] == true && !asked_to_stop),
    ]
    .map(|(column, value)| (column.to_owned(), json!(value)));
    let of_the_lap = [
        "lap_started_at",
        "lap_moved_at",
        "lap_ended_at",
        "lap_payments_read_to",
        "lap_payments_until",
        "lap_refunds_read_to",
        "lap_refunds_until",
        "lap_held_by",
    ]
    .map(|column| (column.to_owned(), Value::Null));
    assert_eq!(pass["lap_id"], Value::Null, "{pass}");
    pass.as_object()
        .unwrap()
        .iter()
        .filter(|(column, _)| !hidden.contains(&column.as_str()) && column.as_str() != "gave_up")
        .map(|(column, value)| (column.clone(), value.clone()))
        .chain(of_the_lap)
        .chain(told_apart)
        .map(|(column, value)| {
            let mut words = column.split('_');
            let first = words.next().unwrap().to_owned();
            let field = words.fold(first, |field, word| {
                field + &word[..1].to_uppercase() + &word[1..]
            });
            (field, value.clone())
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_passes_are_listed_newest_first_with_what_they_read_and_why_they_are_not_whole() {
    let desk = Desk::open().await;
    assert_eq!(
        desk.get("/payment/ledger-passes").await,
        json!({"passes": [], "nextBefore": null})
    );
    desk.missing().await;
    desk.stack.beside.faults.pages_follow(|_, page| {
        page["counted"] = json!(77);
        None
    });
    let stopped = desk.ended().await;
    desk.stack.beside.faults.pages_follow(|query, page| {
        query.contains("after=").then(|| {
            *page = went_back();
            StatusCode::CONFLICT
        })
    });
    let back = desk.ended().await;
    desk.stack.beside.faults.pages_are_right();
    let running = desk.stack.leased(&desk.worker).await;

    let listed = desk.get("/payment/ledger-passes").await;
    let passes = listed["passes"].as_array().unwrap();
    assert_eq!(passes.len(), 5);
    assert_eq!(passes[0]["passId"], running.pass_id);
    assert_eq!(passes[0]["phase"], "WALKING");
    assert_eq!(passes[0]["leasedBy"], "a");
    assert!(passes[0]["leasedUntil"].is_string());
    for field in ["result", "findings", "endedAt"] {
        assert_eq!(passes[0][field], Value::Null, "{field}");
    }
    assert_eq!(passes[0]["walkFrom"], back["walk_until"]);

    assert_eq!(passes[1]["ledgerWentBack"], true);
    assert_eq!(passes[1]["compareFrom"], 0);
    assert_eq!(passes[1]["walkFrom"], Value::Null);
    assert_eq!(passes[2]["result"], "INCOMPLETE");
    assert_eq!(passes[2]["walked"], false);
    assert!(
        passes[2]["walkStoppedBy"]
            .as_str()
            .unwrap()
            .contains("wrongly"),
        "{}",
        passes[2]
    );
    assert_eq!(passes[3]["result"], "MISMATCH");
    assert_eq!(passes[3]["comparedTo"], passes[3]["compareUntil"]);
    assert_eq!(passes[3]["paymentsRead"], 1);
    for (answered, kept) in [(&passes[1], &back), (&passes[2], &stopped)] {
        let expected = as_answered(kept);
        let answered = answered.as_object().unwrap();
        assert_eq!(
            answered.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        for (field, value) in &expected {
            if field.ends_with("At") || field == "walkBoundSince" {
                assert_eq!(answered[field].is_string(), value.is_string(), "{field}");
            } else {
                assert_eq!(&answered[field], value, "{field}");
            }
        }
    }

    let first = desk.get("/payment/ledger-passes?size=1").await;
    assert_eq!(first["nextBefore"], running.pass_id);
    let next = desk
        .get(&format!(
            "/payment/ledger-passes?size=1&before={}",
            running.pass_id
        ))
        .await;
    assert_eq!(next["passes"][0]["passId"], back["pass_id"]);
    refused(
        sent(desk.getting("/payment/ledger-passes?size=0")).await,
        StatusCode::BAD_REQUEST,
        "INVALID_PAGE",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_read_old_payments_again_is_listed_with_its_lap_as_the_lap_is_now() {
    let desk = Desk::open().await;
    let old = desk.stack.these("FAILED", 201).await;
    desk.stack.compared(&desk.worker).await;
    let reader = desk.stack.reader("b");
    let pass = desk.stack.leased(&reader).await;
    let pass = desk.stack.reads_of_the_lap(&reader, pass, 200).await;

    let listed = desk.get("/payment/ledger-passes?size=2").await;
    let (reading, before) = (&listed["passes"][0], &listed["passes"][1]);
    assert_eq!(reading["lapId"], 1, "{reading}");
    assert_eq!(
        [&reading["lapPaymentsReadTo"], &reading["lapPaymentsUntil"]],
        [&json!(old[199]), &json!(old[200])]
    );
    assert_eq!(
        [&reading["lapRefundsReadTo"], &reading["lapRefundsUntil"]],
        [&json!(0), &json!(0)]
    );
    for field in ["lapReadSince", "lapStartedAt", "lapMovedAt"] {
        assert!(reading[field].is_string(), "{field} of {reading}");
    }
    for field in ["lapEndedAt", "lapHeldBy"] {
        assert_eq!(reading[field], Value::Null, "{field} of {reading}");
    }
    assert_eq!(before["lapId"], Value::Null, "{before}");
    assert_eq!(before["lapStartedAt"], Value::Null, "{before}");

    desk.stack.finished(&reader, pass).await;
    let ended = &desk.get("/payment/ledger-passes?size=1").await["passes"][0];
    assert_eq!(ended["lapPaymentsReadTo"], old[200], "{ended}");
    assert!(ended["lapEndedAt"].is_string(), "{ended}");
}
