mod support;

use std::time::Duration;

use jaypay_common::http_client::Url;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{Members, Money, Postgres, generated, new_member};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use uuid::Uuid;

const LEFT_OF_JAVA: &str = "select relname::text from pg_class where relname in \
    ('association_value_entry', 'dead_letter_entry', 'domain_event_entry', 'saga_entry', \
     'snapshot_event_entry', 'token_entry', 'flyway_schema_history', \
     'association_value_entry_seq', 'domain_event_entry_seq')";
const JAVA: &str = "ghcr.io/chrysaor/jaypay-money-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:96f9490f1682ab8b54837b26926c60704794e64497b900ea226cf9d2c719f4f8";
const NGINX: &str = "nginx";
const NGINX_TAG: &str =
    "1.31.10-alpine-slim@sha256:c293b28729906d97fa5302fce3bd79bd27a3ea9a5d9604e21c6ff0ebf14549fc";
const NOWHERE: &str = "127.0.0.1:9";

struct Stack {
    network: String,
    postgres_name: String,
    membership_name: String,
    membership_url: Url,
    _membership: ContainerAsync<GenericImage>,
}

impl Stack {
    async fn start() -> (Self, Postgres) {
        let network = format!("money-{}", Uuid::new_v4());
        let postgres_name = format!("postgres-{}", Uuid::new_v4());
        let membership_name = format!("membership-{}", Uuid::new_v4());
        let postgres = Postgres::start_in(Some((&network, &postgres_name)))
            .await
            .beside_java();
        let membership = GenericImage::new(NGINX, NGINX_TAG)
            .with_wait_for(WaitFor::message_on_stderr("start worker processes"))
            .with_mapped_port(support::free_port(), 80.tcp())
            .with_network(&network)
            .with_container_name(&membership_name)
            .with_copy_to("/etc/nginx/conf.d/default.conf", members_by_id())
            .start()
            .await
            .unwrap();
        let membership_url = Url::parse(&format!(
            "http://127.0.0.1:{}",
            membership.get_host_port_ipv4(80).await.unwrap()
        ))
        .unwrap();
        let stack = Self {
            network,
            postgres_name,
            membership_name,
            membership_url,
            _membership: membership,
        };
        (stack, postgres)
    }

    async fn java(&self) -> Java {
        let container = GenericImage::new(JAVA, JAVA_0_9_0)
            .with_wait_for(WaitFor::message_on_stdout("Started MoneyApplication"))
            .with_mapped_port(support::free_port(), 8080.tcp())
            .with_network(&self.network)
            .with_env_var(
                "SPRING_DATASOURCE_URL",
                format!("jdbc:postgresql://{}:5432/money", self.postgres_name),
            )
            .with_env_var("SPRING_DATASOURCE_PASSWORD", generated(16))
            .with_env_var(
                "SERVICE_MEMBERSHIP_URL",
                format!("http://{}", self.membership_name),
            )
            .with_env_var("SERVICE_BANKING_URL", format!("http://{NOWHERE}"))
            .with_env_var("KAFKA_BOOTSTRAP_SERVERS", NOWHERE)
            .with_env_var("AXON_AXONSERVER_ENABLED", "false")
            .with_startup_timeout(Duration::from_secs(180))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(8080).await.unwrap();
        Java {
            _container: container,
            url: format!("http://127.0.0.1:{port}"),
        }
    }

    async fn rust(&self, postgres: Postgres) -> Money {
        Money::start_with(postgres, Members::default(), self.membership_url.clone()).await
    }
}

struct Java {
    _container: ContainerAsync<GenericImage>,
    url: String,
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

fn named<'a>(ids: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    ids.iter()
        .map(|(placeholder, value)| (*placeholder, value.as_str()))
        .collect()
}

fn comparable(answer: &str) -> Value {
    let mut answer =
        serde_json::from_str::<Value>(answer).unwrap_or(Value::String(answer.to_owned()));
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("timestamp");
        fields.remove("rechargeSuspense");
        fields.remove("merchantReceivables");
        fields.remove("paidAheadOfBank");
        fields.remove("adjustments");
        fields.remove("bankClaims");
        fields.remove("bankClaimsDifference");
        if fields.get("error") == Some(&json!("NOT_REFUNDABLE")) {
            fields.remove("reason");
            fields.remove("refundedBy");
        }
        for clearing in ["directTopUpClearing", "bankTransferClearing"] {
            if let Some(clearing) = fields.get_mut(clearing).and_then(Value::as_object_mut) {
                clearing.remove("oldestItemAgeSeconds");
            }
        }
    }
    answer
}

async fn difference(
    client: &reqwest::Client,
    java: &Java,
    rust: &Money,
    ask: Ask,
) -> Option<String> {
    let java_ids = [
        ("{id}", format!("j{}", generated(12))),
        ("{payment}", new_member()),
    ];
    let rust_ids = [
        ("{id}", format!("r{}", generated(12))),
        ("{payment}", new_member()),
    ];
    let (java_status, java_answer) = ask
        .replaced(&named(&java_ids))
        .send(client, &java.url)
        .await;
    let (rust_status, rust_answer) = ask
        .replaced(&named(&rust_ids))
        .send(client, &rust.service)
        .await;
    let general = |answer: &str, ids: &[(&'static str, String); 2]| {
        ids.iter()
            .fold(answer.to_owned(), |answer, (placeholder, value)| {
                answer.replace(value.as_str(), placeholder)
            })
    };
    (rust_status != java_status
        || comparable(&general(&rust_answer, &rust_ids))
            != comparable(&general(&java_answer, &java_ids)))
    .then(|| {
        format!(
            "{} {} {:?} {:?}: java answered {java_status} {java_answer}, rust {rust_status} {rust_answer}",
            ask.method, ask.path, ask.body, ask.headers
        )
    })
}

async fn same_answer(client: &reqwest::Client, java: &Java, rust: &Money, ask: Ask) {
    same_answers(client, java, rust, vec![ask]).await;
}

async fn answered(client: &reqwest::Client, base: &str, ask: Ask) -> Value {
    let (status, answer) = ask.send(client, base).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    serde_json::from_str(&answer).unwrap_or(Value::Null)
}

async fn texts(service: &Money, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(service.database.pool())
        .await
        .unwrap()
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

fn amounts() -> [&'static str; 18] {
    [
        "100",
        "\"100\"",
        "\" 1e2 \"",
        "1.0",
        "1e2",
        "\"\"",
        "\"null\"",
        "null",
        "0",
        "-1",
        "10000000",
        "10000001",
        "1.5",
        "1e30",
        "true",
        "[1]",
        "{}",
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
        r#"{"requestId":12,"targetMembershipId":1,"amount":"1"}"#.to_owned(),
        r#"{"requestId":"{id}","targetMembershipId":true,"amount":1}"#.to_owned(),
        r#"{"requestId":"{id}","targetMembershipId":{},"amount":1}"#.to_owned(),
        r#"{"requestId":["x"],"targetMembershipId":"1","amount":1}"#.to_owned(),
        r#"{"requestId":"{id}","targetMembershipId":"1","amount":1,"unknown":[1]}"#.to_owned(),
    ] {
        asks.push(post("/money/increase", body.clone()));
        asks.push(post("/money/increase-eda", body.clone()));
        asks.push(post("/money/decrease", body));
    }
    for fee in [
        "-1", "11", "1.5", "\"ten\"", "null", "\"\"", "true", "0", "-0", "10", "\"5\"", "{}",
    ] {
        asks.push(post(
            "/money/decrease",
            payment("{id}", "3", "12", "10", fee),
        ));
    }
    for merchant in [r#""m""#, r#""""#, "null", "12", "true", "{}"] {
        asks.push(post(
            "/money/decrease",
            format!(r#"{{"requestId":"{{id}}","targetMembershipId":"3","amount":10,"merchantId":{merchant},"fee":1}}"#),
        ));
    }
    for flag in [
        "true", "\"true\"", "1", "0", "\"yes\"", "null", "false", "\"\"", "1.0",
    ] {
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
        r#"{"membershipId":77}"#,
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
        r#"{"targetMembershipIds":[1,"1","+1","01"]}"#,
        r#"{"targetMembershipIds":[{}]}"#,
        r#"{"targetMembershipIds":[true]}"#,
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
        r#"{"paymentId":1,"debitRequestId":"d-1","merchantId":12,"amount":10}"#.to_owned(),
    ] {
        asks.push(post("/ledger/payouts", body));
    }
    for body in [
        r#"{"paymentId":"{payment}"}"#,
        r#"{"paymentId":"p-1"}"#,
        r#"{}"#,
        r#"{"paymentId":12}"#,
        r#"{"paymentId":"1234567890123456789"}"#,
        r#"{"paymentId":[1]}"#,
    ] {
        asks.push(post("/ledger/payouts/confirm", body));
    }
    for body in [
        r#"{"requestId":"{id}"}"#,
        r#"{"requestId":"has space"}"#,
        r#"{}"#,
        r#"{"requestId":12}"#,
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

async fn same_answers(client: &reqwest::Client, java: &Java, rust: &Money, asks: Vec<Ask>) {
    let mut differences = Vec::new();
    for ask in asks {
        differences.extend(difference(client, java, rust, ask).await);
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_database_the_java_service_filled_and_answers_every_endpoint_as_java_does() {
    let (stack, postgres) = Stack::start().await;
    let java = stack.java().await;
    let client = reqwest::Client::new();
    fill(&client, &java.url, "java").await;
    let paid_by_java = new_member();
    payouts(&client, &java.url, "java", &paid_by_java).await;
    let aggregate_by_java: Vec<String> = {
        let database = postgres.database().await;
        sqlx::query_scalar("SELECT aggregate_identifier FROM wallet WHERE membership_id = 1")
            .fetch_all(database.pool())
            .await
            .unwrap()
    };

    let rust = stack.rust(postgres).await;

    assert_eq!(
        texts(
            &rust,
            "select version::text from _sqlx_migrations order by version"
        )
        .await,
        [
            "1", "10", "11", "13", "14", "15", "16", "2", "20", "3", "5", "6", "7", "8", "9"
        ]
    );
    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 SQL", "2 SQL", "3 SQL"]
    );
    assert_eq!(
        texts(
            &rust,
            "SELECT aggregate_identifier FROM wallet WHERE membership_id = 1"
        )
        .await,
        aggregate_by_java
    );
    same_answers(&client, &java, &rust, reads()).await;
    same_answers(&client, &java, &rust, replays("java")).await;
    same_answer(
        &client,
        &java,
        &rust,
        post(
            "/ledger/payouts",
            payout(&paid_by_java, "java-pay", "12", "2910"),
        ),
    )
    .await;
    same_answer(
        &client,
        &java,
        &rust,
        post(
            "/ledger/payouts/confirm",
            json!({ "paymentId": paid_by_java }).to_string(),
        ),
    )
    .await;
    same_answers(&client, &java, &rust, edges()).await;

    fill(&client, &rust.service, "rust").await;
    payouts(&client, &rust.service, "rust", &new_member()).await;
    same_answers(&client, &java, &rust, reads()).await;
    same_answers(&client, &java, &rust, replays("rust")).await;
    let reconciliation = rust.reconciliation().await;
    assert_eq!(reconciliation["difference"], 0, "{reconciliation}");
    assert_eq!(reconciliation["unbalancedEntries"], 0, "{reconciliation}");
    assert_eq!(
        reconciliation["mismatchedWalletCount"], 0,
        "{reconciliation}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_starts_on_the_schema_rust_0_10_0_left_and_reads_what_rust_wrote() {
    let (stack, postgres) = Stack::start().await;
    let rust = stack.rust(postgres).await;
    let client = reqwest::Client::new();
    fill(&client, &rust.service, "rust").await;
    payouts(&client, &rust.service, "rust", &new_member()).await;

    let java = stack.java().await;

    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["3 BASELINE"]
    );
    same_answers(&client, &java, &rust, reads()).await;
    same_answers(&client, &java, &rust, replays("rust")).await;
    fill(&client, &java.url, "java").await;
    payouts(&client, &java.url, "java", &new_member()).await;
    same_answers(&client, &java, &rust, reads()).await;
    same_answers(&client, &java, &rust, replays("java")).await;
    let reconciliation = rust.reconciliation().await;
    assert_eq!(reconciliation["difference"], 0, "{reconciliation}");
    assert_eq!(
        reconciliation["mismatchedWalletCount"], 0,
        "{reconciliation}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_starts_on_the_schema_of_0_7_0_after_rust_took_it_over() {
    let (stack, postgres) = Stack::start().await;
    sqlx::raw_sql(include_str!("fixtures/schema-0.7.0.sql"))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();
    let rust = stack.rust(postgres).await;

    let java = stack.java().await;

    same_answers(
        &client(),
        &java,
        &rust,
        vec![
            post("/money/member-money", r#"{"targetMembershipIds":["1"]}"#),
            get("/ledger/reconciliation"),
            get("/money/top-ups/1"),
            post("/money/increase", change("upgrade-1", "1", "1000")),
            post("/money/increase", change("upgrade-1", "1", "999")),
        ],
    )
    .await;
    let reconciliation = rust.reconciliation().await;
    assert_eq!(reconciliation["bank"], 1000, "{reconciliation}");
    assert_eq!(reconciliation["difference"], 0, "{reconciliation}");
}

#[tokio::test(flavor = "multi_thread")]
async fn migrates_the_schema_java_0_7_0_left_keeps_its_rows_and_drops_what_only_java_read() {
    let postgres = Postgres::start().await;
    sqlx::raw_sql(include_str!("fixtures/schema-0.7.0.sql"))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    let rust = Money::start_on(postgres).await;

    assert_eq!(texts(&rust, LEFT_OF_JAVA).await, Vec::<String>::new());
    assert_eq!(
        texts(
            &rust,
            "SELECT balance::text FROM wallet WHERE membership_id = 1"
        )
        .await,
        ["1000"]
    );
    let reconciliation = rust.reconciliation().await;
    assert_eq!(reconciliation["bank"], 1000, "{reconciliation}");
    assert_eq!(reconciliation["difference"], 0, "{reconciliation}");
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}
