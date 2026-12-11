mod support;

use jaypay_common::http_client::Url;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{Members, Money, Postgres, new_member};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use uuid::Uuid;

const WRITTEN: &str = include_str!("fixtures/answers.json");
const NGINX: &str = "nginx";
const NGINX_TAG: &str =
    "1.31.10-alpine-slim@sha256:c293b28729906d97fa5302fce3bd79bd27a3ea9a5d9604e21c6ff0ebf14549fc";
const ANSWERED_WITH_500_UNTIL_ISSUE_484: [(&str, &str); 12] = [
    ("/money/create-member-money", r#"{"membershipId":"x"}"#),
    ("/money/create-member-money", r#"{}"#),
    ("/money/create-member-money", r#"{"membershipId":null}"#),
    (
        "/money/create-member-money",
        r#"{"membershipId":"99999999999999999999"}"#,
    ),
    ("/money/create-member-money", r#""x""#),
    ("/money/create-member-money", r#""""#),
    ("/money/create-member-money", r#"" 43 ""#),
    ("/money/create-member-money", r#""null""#),
    ("/money/member-money", r#"{"targetMembershipIds":["x"]}"#),
    ("/money/member-money", r#"{"targetMembershipIds":null}"#),
    ("/money/member-money", r#"{}"#),
    ("/money/member-money", r#"{"targetMembershipIds":[null]}"#),
];
const ID: &str = "{id}";
const PAYMENT: &str = "{payment}";

struct Membership {
    url: Url,
    _container: ContainerAsync<GenericImage>,
}

impl Membership {
    async fn start() -> Self {
        let container = GenericImage::new(NGINX, NGINX_TAG)
            .with_wait_for(WaitFor::message_on_stderr("start worker processes"))
            .with_mapped_port(support::free_port(), 80.tcp())
            .with_copy_to("/etc/nginx/conf.d/default.conf", members_by_id())
            .start()
            .await
            .unwrap();
        let url = Url::parse(&format!(
            "http://127.0.0.1:{}",
            container.get_host_port_ipv4(80).await.unwrap()
        ))
        .unwrap();
        Self {
            url,
            _container: container,
        }
    }
}

fn members_by_id() -> Vec<u8> {
    let member = |id: &str, valid: bool| {
        format!(
            "  location = /memberships/{id} {{ return 200 '{}'; }}\n",
            json!({ "membershipId": id, "valid": valid })
        )
    };
    format!(
        "server {{\n  listen 80;\n  default_type application/json;\n{}{}{}{}  \
         location = /memberships/5 {{ return 500; }}\n  \
         location = /memberships/7 {{ return 200 ''; }}\n  \
         location / {{ return 404; }}\n}}\n",
        member("1", true),
        member("2", true),
        member("12", true),
        member("3", false),
    )
    .into_bytes()
}

#[derive(Clone)]
struct Ask {
    method: Method,
    path: String,
    body: Option<String>,
    content_type: &'static str,
    headers: &'static [(&'static str, &'static str)],
}

fn get(path: &str) -> Ask {
    Ask {
        method: Method::GET,
        path: path.to_owned(),
        body: None,
        content_type: "application/json",
        headers: &[],
    }
}

fn post(path: &str, body: impl Into<String>) -> Ask {
    Ask {
        method: Method::POST,
        path: path.to_owned(),
        body: Some(body.into()),
        content_type: "application/json",
        headers: &[],
    }
}

impl Ask {
    fn sent_by(self, headers: &'static [(&'static str, &'static str)]) -> Self {
        Self { headers, ..self }
    }

    fn typed(self, content_type: &'static str) -> Self {
        Self {
            content_type,
            ..self
        }
    }

    fn replaced(&self, names: &[(&str, &str)]) -> Self {
        let mut ask = self.clone();
        for (placeholder, value) in names {
            ask.path = ask.path.replace(placeholder, value);
            ask.body = ask.body.map(|body| body.replace(placeholder, value));
        }
        ask
    }

    async fn send(&self, client: &reqwest::Client, base: &str) -> (StatusCode, String) {
        let mut request = client.request(self.method.clone(), format!("{base}{}", self.path));
        if let Some(body) = &self.body {
            request = request
                .header("content-type", self.content_type)
                .body(body.clone());
        }
        for (name, value) in self.headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.unwrap();
        (response.status(), response.text().await.unwrap())
    }
}

const CHANGES_WITH_TIME: [&str; 3] = ["timestamp", "requestedAt", "oldestItemAgeSeconds"];

fn without_what_changes_with_time(answer: &mut Value) {
    match answer {
        Value::Object(fields) => {
            for name in CHANGES_WITH_TIME {
                fields.remove(name);
            }
            fields.values_mut().for_each(without_what_changes_with_time);
        }
        Value::Array(items) => items.iter_mut().for_each(without_what_changes_with_time),
        _ => {}
    }
}

struct Answered {
    ask: Ask,
    id: String,
    payment: String,
    status: StatusCode,
    answer: String,
}

impl Answered {
    async fn to(client: &reqwest::Client, money: &Money, ask: Ask) -> Self {
        let id = format!("r{}", Uuid::new_v4().simple());
        let payment = new_member();
        let (status, answer) = ask
            .replaced(&[(ID, &id), (PAYMENT, &payment)])
            .send(client, &money.service)
            .await;
        Self {
            ask,
            id,
            payment,
            status,
            answer,
        }
    }

    fn written(&self, all: &[Self]) -> Value {
        let general = all.iter().fold(self.answer.clone(), |answer, other| {
            answer
                .replace(&other.id, ID)
                .replace(&other.payment, PAYMENT)
        });
        let mut answer = serde_json::from_str::<Value>(&general).unwrap_or(Value::String(general));
        without_what_changes_with_time(&mut answer);
        json!({
            "method": self.ask.method.as_str(),
            "path": self.ask.path,
            "body": self.ask.body,
            "contentType": self.ask.content_type,
            "headers": self.ask.headers.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>(),
            "status": self.status.as_u16(),
            "answer": answer,
        })
    }
}

async fn answered(client: &reqwest::Client, base: &str, ask: Ask) -> Value {
    let (status, answer) = ask.send(client, base).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    serde_json::from_str(&answer).unwrap_or(Value::Null)
}

fn change(request_id: &str, member: &str, amount: &str) -> String {
    format!(r#"{{"requestId":"{request_id}","targetMembershipId":"{member}","amount":{amount}}}"#)
}

fn payment(request_id: &str, payer: &str, merchant: &str, amount: &str, fee: &str) -> String {
    format!(
        r#"{{"requestId":"{request_id}","targetMembershipId":"{payer}","amount":{amount},"merchantId":"{merchant}","fee":{fee}}}"#
    )
}

fn transfer(request_id: &str, member: &str, amount: &str) -> String {
    format!(
        r#"{{"requestId":"{request_id}","targetMembershipId":"{member}","amount":{amount},"bankTransfer":true}}"#
    )
}

fn payout(payment_id: &str, debit: &str, merchant: &str, amount: &str) -> String {
    format!(
        r#"{{"paymentId":"{payment_id}","debitRequestId":"{debit}","merchantId":"{merchant}","amount":{amount}}}"#
    )
}

fn refund(request_id: &str, refunded: &str) -> String {
    json!({ "requestId": request_id, "refundedRequestId": refunded }).to_string()
}

const SITE_1: &[(&str, &str)] = &[
    ("x-jaypay-customer-site", "true"),
    ("x-jaypay-member-id", "1"),
];
const SITE: &[(&str, &str)] = &[("x-jaypay-customer-site", "true")];

async fn fill(client: &reqwest::Client, base: &str, side: &str) {
    for ask in [
        post("/money/create-member-money", r#"{"membershipId":"1"}"#),
        post("/money/increase", change(&format!("{side}-1"), "1", "5000")),
        post("/money/increase", change(&format!("{side}-2"), "2", "3000")),
        post(
            "/money/decrease",
            payment(&format!("{side}-pay"), "1", "12", "3000", "90"),
        ),
        post(
            "/money/decrease",
            change(&format!("{side}-plain"), "2", "500"),
        ),
        post(
            "/money/decrease",
            transfer(&format!("remittance-{side}-decrease"), "2", "1000"),
        ),
        post(
            "/money/increase",
            change(&format!("remittance-{side}-increase"), "12", "1000"),
        ),
        post(
            "/money/decrease",
            change(&format!("{side}-refused"), "2", "999999"),
        ),
        post(
            "/money/refund",
            refund(&format!("{side}-refund"), &format!("{side}-plain")),
        ),
        post(
            "/ledger/transfers/confirm",
            json!({ "requestId": format!("remittance-{side}-decrease") }).to_string(),
        ),
    ] {
        answered(client, base, ask).await;
    }
}

async fn payouts(client: &reqwest::Client, base: &str, side: &str, payment_id: &str) {
    answered(
        client,
        base,
        post(
            "/ledger/payouts",
            payout(payment_id, &format!("{side}-pay"), "12", "2910"),
        ),
    )
    .await;
    answered(
        client,
        base,
        post(
            "/ledger/payouts/confirm",
            json!({ "paymentId": payment_id }).to_string(),
        ),
    )
    .await;
}

fn reads() -> Vec<Ask> {
    vec![
        post(
            "/money/member-money",
            r#"{"targetMembershipIds":["1","2","12"]}"#,
        ),
        get("/ledger/reconciliation"),
        get("/money/top-ups/1"),
        get("/money/top-ups/2"),
        get("/money/top-ups/12"),
    ]
}

fn replays(side: &str) -> Vec<Ask> {
    vec![
        post("/money/increase", change(&format!("{side}-1"), "1", "5000")),
        post("/money/increase", change(&format!("{side}-1"), "1", "5001")),
        post("/money/increase", change(&format!("{side}-1"), "2", "5000")),
        post(
            "/money/increase-eda",
            change(&format!("{side}-1"), "1", "5000"),
        ),
        post(
            "/money/increase-eda",
            change(&format!("{side}-1"), "1", "5001"),
        ),
        post(
            "/money/increase-eda",
            change(&format!("{side}-pay"), "1", "3000"),
        ),
        post(
            "/money/increase-eda",
            change(&format!("{side}-refused"), "2", "999999"),
        ),
        post(
            "/money/decrease",
            payment(&format!("{side}-pay"), "1", "12", "3000", "90"),
        ),
        post(
            "/money/decrease",
            change(&format!("{side}-refused"), "2", "999999"),
        ),
        post(
            "/money/refund",
            refund(&format!("{side}-refund"), &format!("{side}-plain")),
        ),
        post(
            "/money/refund",
            refund(&format!("{side}-other-refund"), &format!("{side}-plain")),
        ),
        post(
            "/money/refund",
            refund(&format!("{side}-1"), &format!("{side}-pay")),
        ),
        post("/money/refund", refund("{id}", &format!("{side}-refused"))),
    ]
}

fn amounts() -> [&'static str; 12] {
    [
        "100", "null", "0", "-1", "10000000", "10000001", "1.5", "1e30", "true", "[1]", "{}",
        "\"0x10\"",
    ]
}

fn edges() -> Vec<Ask> {
    let mut asks = Vec::new();
    for amount in amounts() {
        asks.push(post("/money/increase", change("{id}", "1", amount)));
        asks.push(post("/money/increase-eda", change("{id}", "1", amount)));
        asks.push(post("/money/decrease", change("{id}", "3", amount)));
    }
    for member in [
        "3",
        "404",
        "5",
        "7",
        "007",
        "x",
        "",
        "1234567890123456789",
        "-1",
        "+1",
    ] {
        asks.push(post("/money/increase", change("{id}", member, "10")));
        asks.push(post("/money/increase-eda", change("{id}", member, "10")));
        asks.push(post("/money/decrease", change("{id}", member, "10")));
    }
    for body in [
        r#"{"requestId":"has space","targetMembershipId":"1","amount":1}"#.to_owned(),
        r#"{"requestId":"","targetMembershipId":"1","amount":1}"#.to_owned(),
        r#"{"targetMembershipId":"1","amount":1}"#.to_owned(),
        format!(
            r#"{{"requestId":"{}","targetMembershipId":"1","amount":1}}"#,
            "a".repeat(65)
        ),
        r#"{"requestId":"{id}","targetMembershipId":{},"amount":1}"#.to_owned(),
        r#"{"requestId":["x"],"targetMembershipId":"1","amount":1}"#.to_owned(),
        r#"{"requestId":"{id}","targetMembershipId":"1","amount":1,"unknown":[1]}"#.to_owned(),
    ] {
        asks.push(post("/money/increase", body.clone()));
        asks.push(post("/money/increase-eda", body.clone()));
        asks.push(post("/money/decrease", body));
    }
    for fee in [
        "-1", "11", "1.5", "\"ten\"", "null", "true", "0", "10", "{}",
    ] {
        asks.push(post(
            "/money/decrease",
            payment("{id}", "3", "12", "10", fee),
        ));
    }
    for merchant in [r#""m""#, r#""""#, "null", "{}"] {
        asks.push(post(
            "/money/decrease",
            format!(r#"{{"requestId":"{{id}}","targetMembershipId":"3","amount":10,"merchantId":{merchant},"fee":1}}"#),
        ));
    }
    for flag in ["true", "\"yes\"", "null", "false", "1.0"] {
        asks.push(post(
            "/money/decrease",
            format!(r#"{{"requestId":"{{id}}","targetMembershipId":"3","amount":10,"bankTransfer":{flag}}}"#),
        ));
    }
    for body in [
        refund("{id}", "never-decreased"),
        refund("{id}", "has space"),
        refund("has space", "x"),
        r#"{"requestId":"{id}"}"#.to_owned(),
        r#"{"refundedRequestId":"x"}"#.to_owned(),
        r#"{"requestId":"{id}","refundedRequestId":{}}"#.to_owned(),
    ] {
        asks.push(post("/money/refund", body));
    }
    for body in [
        r#"{"membershipId":"x"}"#,
        r#"{}"#,
        r#"{"membershipId":null}"#,
        r#"{"membershipId":"-5"}"#,
        r#"{"membershipId":"+8"}"#,
        r#"{"membershipId":"99999999999999999999"}"#,
        r#"{"membershipId":[1]}"#,
        r#""x""#,
        r#""41""#,
        r#""""#,
        r#"" 43 ""#,
        r#""-44""#,
        r#""null""#,
        r#"41"#,
        r#"true"#,
        r#"["42"]"#,
        r#"[]"#,
    ] {
        asks.push(post("/money/create-member-money", body));
    }
    for body in [
        r#"{"targetMembershipIds":["x"]}"#,
        r#"{"targetMembershipIds":null}"#,
        r#"{}"#,
        r#"{"targetMembershipIds":[]}"#,
        r#"{"targetMembershipIds":"1"}"#,
        r#"{"targetMembershipIds":[null]}"#,
        r#"{"targetMembershipIds":["1","+1","01"]}"#,
        r#"{"targetMembershipIds":[{}]}"#,
        r#"["1"]"#,
        r#"[1,2]"#,
        r#"[]"#,
        r#""1""#,
        r#"1"#,
        r#"[null]"#,
        r#"["x"]"#,
    ] {
        asks.push(post("/money/member-money", body));
    }
    for (body, headers) in [
        (r#"{"targetMembershipIds":["1"]}"#, SITE_1),
        (r#"{"targetMembershipIds":["1","1"]}"#, SITE_1),
        (r#"{"targetMembershipIds":["1","2"]}"#, SITE_1),
        (r#"{"targetMembershipIds":[]}"#, SITE_1),
        (r#"{"targetMembershipIds":null}"#, SITE_1),
        (r#"{"targetMembershipIds":["1"]}"#, SITE),
    ] {
        asks.push(post("/money/member-money", body).sent_by(headers));
    }
    asks.push(post("/money/increase-eda", change("{id}", "1", "10")).sent_by(SITE_1));
    for (body, headers) in [
        (change("{id}", "1", "10"), SITE_1),
        (change("{id}", "2", "10"), SITE_1),
        (change("{id}", "1", "10"), SITE),
        (r#"{"requestId":"{id}","amount":10}"#.to_owned(), SITE_1),
        (change("{id}", "2", "10"), SITE),
    ] {
        asks.push(post("/money/increase", body.clone()).sent_by(headers));
        asks.push(post("/money/decrease", body.replace("\"2\"", "\"3\"")).sent_by(headers));
    }
    for path in [
        "/money/top-ups/x",
        "/money/top-ups/007",
        "/money/top-ups/-1",
        "/money/top-ups/+1",
        "/money/top-ups/1234567890123456789",
        "/money/top-ups/%20",
        "/money/top-ups/",
        "/money/top-ups/1/x",
        "/money/nowhere",
        "/ledger/nowhere",
    ] {
        asks.push(get(path));
    }
    for path in ["/money/top-ups/1", "/money/top-ups/2", "/money/top-ups/x"] {
        asks.push(get(path).sent_by(SITE_1));
    }
    for body in [
        payout("x1", "d-1", "12", "10"),
        payout("{payment}", "d:1", "12", "10"),
        payout("{payment}", "d-1", "m", "10"),
        payout("1234567890123456789", "d-1", "12", "10"),
        r#"{"debitRequestId":"d-1","merchantId":"12","amount":10}"#.to_owned(),
        r#"{"paymentId":"1","merchantId":"12","amount":10}"#.to_owned(),
        r#"{"paymentId":"1","debitRequestId":"d-1","amount":10}"#.to_owned(),
    ] {
        asks.push(post("/ledger/payouts", body));
    }
    for body in [
        r#"{"paymentId":"{payment}"}"#,
        r#"{"paymentId":"p-1"}"#,
        r#"{}"#,
        r#"{"paymentId":"1234567890123456789"}"#,
        r#"{"paymentId":[1]}"#,
    ] {
        asks.push(post("/ledger/payouts/confirm", body));
    }
    for body in [
        r#"{"requestId":"{id}"}"#,
        r#"{"requestId":"has space"}"#,
        r#"{}"#,
        r#"{"requestId":{}}"#,
    ] {
        asks.push(post("/ledger/transfers/confirm", body));
    }
    let posted = [
        "/money/increase",
        "/money/increase-eda",
        "/money/decrease",
        "/money/refund",
        "/money/create-member-money",
        "/money/member-money",
        "/ledger/payouts",
        "/ledger/payouts/confirm",
        "/ledger/transfers/confirm",
    ];
    for path in posted {
        for body in [
            "",
            "not json",
            "null",
            "[]",
            "\"x\"",
            "{\"requestId\":\"x\",}",
        ] {
            asks.push(post(path, body));
        }
        asks.push(post(path, "{}").typed("text/plain"));
        asks.push(get(path));
    }
    asks.push(post("/ledger/reconciliation", "{}"));
    asks
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_each_read_repeat_and_malformed_request_as_it_is_written() {
    let membership = Membership::start().await;
    let money = Money::start_with(
        Postgres::start().await,
        Members::default(),
        membership.url.clone(),
    )
    .await;
    let client = reqwest::Client::new();
    fill(&client, &money.service, "first").await;
    let payment_id = new_member();
    payouts(&client, &money.service, "first", &payment_id).await;
    let mut asks = reads();
    asks.extend(replays("first"));
    asks.push(post(
        "/ledger/payouts",
        payout(ID, "first-pay", "12", "2910"),
    ));
    asks.extend(edges());
    asks.retain(|ask| {
        ask.content_type != "application/json"
            || !ask.headers.is_empty()
            || !ANSWERED_WITH_500_UNTIL_ISSUE_484
                .contains(&(ask.path.as_str(), ask.body.as_deref().unwrap_or_default()))
    });

    let mut answered = Vec::new();
    for ask in asks {
        answered.push(Answered::to(&client, &money, ask).await);
    }
    let answers: Vec<Value> = answered
        .iter()
        .map(|answer| answer.written(&answered))
        .collect();

    if let Ok(path) = std::env::var("WRITE_ANSWERS") {
        std::fs::write(path, serde_json::to_string_pretty(&answers).unwrap()).unwrap();
    }
    let written: Vec<Value> = serde_json::from_str(WRITTEN).unwrap();
    assert_eq!(answers.len(), written.len());
    let differences: Vec<String> = answers
        .iter()
        .zip(&written)
        .filter(|(answer, written)| answer != written)
        .map(|(answer, written)| format!("answered {answer}\n written {written}"))
        .collect();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
