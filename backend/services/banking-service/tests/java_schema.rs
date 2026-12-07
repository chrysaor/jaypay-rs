mod support;

use std::time::Duration;

use jaypay_common::http_client::Url;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Banking, Members, Postgres, generated, registration, transfer_body};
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
const JAVA: &str = "ghcr.io/chrysaor/jaypay-banking-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:17524e36e31e92018d97cc7f883e7f9bd4a0f279a66054baaa1a15b8b7c8722d";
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
        let network = format!("banking-{}", Uuid::new_v4());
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
            .with_wait_for(WaitFor::message_on_stdout("Started BankingApplication"))
            .with_mapped_port(support::free_port(), 8080.tcp())
            .with_network(&self.network)
            .with_env_var(
                "SPRING_DATASOURCE_URL",
                format!("jdbc:postgresql://{}:5432/banking", self.postgres_name),
            )
            .with_env_var("SPRING_DATASOURCE_PASSWORD", generated(16))
            .with_env_var(
                "SERVICE_MEMBERSHIP_URL",
                format!("http://{}", self.membership_name),
            )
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

    async fn rust(&self, postgres: Postgres) -> Banking {
        Banking::start_with(postgres, Members::new(), self.membership_url.clone()).await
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

async fn text(request: reqwest::RequestBuilder) -> (StatusCode, String) {
    let response = request.send().await.unwrap();
    (response.status(), response.text().await.unwrap())
}

fn comparable(answer: &str) -> Value {
    let mut answer =
        serde_json::from_str::<Value>(answer).unwrap_or(Value::String(answer.to_owned()));
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("timestamp");
        fields.remove("registeredBankAccountId");
        fields.remove("aggregateIdentifier");
        fields.remove("requestId");
        for only_rust_answers in [
            "bankDecision",
            "moneyMoved",
            "refusalCode",
            "refusalMessage",
        ] {
            fields.remove(only_rust_answers);
        }
    }
    answer
}

async fn texts(service: &Banking, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

type Sender = Box<dyn Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder>;

async fn same_answer(
    client: &reqwest::Client,
    java: &Java,
    rust: &Banking,
    send: Sender,
    what: &str,
) {
    let (java_status, java_answer) = text(send(client, &java.url)).await;
    let (rust_status, rust_answer) = text(send(client, &rust.service)).await;
    assert_eq!(
        rust_status, java_status,
        "{what}: java answered {java_answer}, rust {rust_answer}"
    );
    assert_eq!(
        comparable(&rust_answer),
        comparable(&java_answer),
        "{what}: java answered {java_answer}, rust {rust_answer}"
    );
}

fn post(path: &'static str, body: String) -> Sender {
    post_with(path, body, &[])
}

fn post_with(
    path: &'static str,
    body: String,
    headers: &'static [(&'static str, &'static str)],
) -> Sender {
    Box::new(move |client, base| {
        let mut request = client
            .post(format!("{base}{path}"))
            .header("content-type", "application/json")
            .body(body.clone());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request
    })
}

fn get(path: String, headers: &'static [(&'static str, &'static str)]) -> Sender {
    Box::new(move |client, base| {
        let mut request = client.get(format!("{base}{path}"));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request
    })
}

fn each_side_its_own(path: &'static str, java_url: String, body: String) -> Sender {
    let java_id = format!("j{}", generated(12));
    let rust_id = format!("r{}", generated(12));
    Box::new(move |client, base| {
        let id = if base == java_url { &java_id } else { &rust_id };
        client
            .post(format!("{base}{path}"))
            .header("content-type", "application/json")
            .body(body.replace("{id}", id))
    })
}

async fn answered(client: &reqwest::Client, base: &str, send: Sender) -> Value {
    let (status, answer) = text(send(client, base)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    serde_json::from_str(&answer).unwrap()
}

const SITE_1: &[(&str, &str)] = &[
    ("x-jaypay-customer-site", "true"),
    ("x-jaypay-member-id", "1"),
];
const SITE: &[(&str, &str)] = &[("x-jaypay-customer-site", "true")];

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_database_the_java_service_filled_and_answers_every_endpoint_as_java_does() {
    let (stack, postgres) = Stack::start().await;
    let java = stack.java().await;
    let client = support::named_client();
    let first = answered(
        &client,
        &java.url,
        post(
            "/banking/account/register",
            registration("1", "100-1", true),
        ),
    )
    .await;
    answered(
        &client,
        &java.url,
        post(
            "/banking/account/register",
            registration("2", "100-2", true),
        ),
    )
    .await;
    assert_eq!(first["registeredBankAccountId"], "1");
    let sent_by_java = transfer_body("java-1", "222", "5000");
    answered(
        &client,
        &java.url,
        post("/banking/firmbanking/request", sent_by_java.clone()),
    )
    .await;
    let refused_by_java = transfer_body("java-2", "x-refused", "5000");
    answered(
        &client,
        &java.url,
        post("/banking/firmbanking/request", refused_by_java.clone()),
    )
    .await;

    let rust = stack.rust(postgres).await;

    assert_eq!(
        texts(
            &rust,
            "select version::text from _sqlx_migrations order by _sqlx_migrations.version"
        )
        .await,
        ["1", "10", "11", "3", "4", "5", "6", "7", "8", "9"]
    );
    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 SQL"]
    );
    let by_rust = answered(
        &client,
        &rust.service,
        post(
            "/banking/account/register",
            registration("1", "100-3", false),
        ),
    )
    .await;
    assert_eq!(by_rust["registeredBankAccountId"], "52");
    let by_java = answered(
        &client,
        &java.url,
        post(
            "/banking/account/register",
            registration("2", "100-4", true),
        ),
    )
    .await;
    assert_eq!(by_java["registeredBankAccountId"], "3");
    assert_eq!(
        answered(
            &client,
            &java.url,
            get("/banking/account/1".to_owned(), &[])
        )
        .await,
        by_rust
    );

    for path in [
        "/banking/account/1",
        "/banking/account/2",
        "/banking/account/9",
        "/banking/account/x",
        "/banking/account/%20",
        "/banking/account/",
        "/banking/account/1/x",
        "/banking/info",
        "/banking/nowhere",
    ] {
        same_answer(&client, &java, &rust, get(path.to_owned(), &[]), path).await;
    }
    for (path, headers) in [
        ("/banking/account/1", SITE_1),
        ("/banking/account/2", SITE_1),
        ("/banking/account/1", SITE),
    ] {
        same_answer(&client, &java, &rust, get(path.to_owned(), headers), path).await;
    }

    for body in [
        sent_by_java.clone(),
        refused_by_java,
        transfer_body("java-1", "222", "5001"),
        transfer_body("java-1", "223", "5000"),
    ] {
        same_answer(
            &client,
            &java,
            &rust,
            post("/banking/firmbanking/request", body.clone()),
            &body,
        )
        .await;
    }
    for body in transfer_bodies() {
        same_answer(
            &client,
            &java,
            &rust,
            each_side_its_own(
                "/banking/firmbanking/request",
                java.url.clone(),
                body.clone(),
            ),
            &body,
        )
        .await;
    }
    for body in unreadable_bodies() {
        for path in [
            "/banking/firmbanking/request",
            "/banking/account/register",
            "/banking/account/register-eda",
            "/banking/info",
        ] {
            same_answer(
                &client,
                &java,
                &rust,
                post(path, body.to_owned()),
                &format!("{path} {body}"),
            )
            .await;
        }
    }
    for body in registration_bodies() {
        same_answer(
            &client,
            &java,
            &rust,
            post("/banking/account/register", body.clone()),
            &body,
        )
        .await;
        same_answer(
            &client,
            &java,
            &rust,
            post("/banking/info", body.clone()),
            &body,
        )
        .await;
    }
    for (body, headers) in [
        (registration("1", "100-5", true), SITE_1),
        (registration("2", "100-5", true), SITE_1),
        (r#"{"bankName":"KB"}"#.to_owned(), SITE_1),
    ] {
        same_answer(
            &client,
            &java,
            &rust,
            post_with("/banking/account/register", body.clone(), headers),
            &body,
        )
        .await;
    }
    for path in [
        "/banking/firmbanking/request",
        "/banking/account/register",
        "/banking/account/register-eda",
        "/banking/info",
    ] {
        same_answer(
            &client,
            &java,
            &rust,
            Box::new(move |client, base| {
                client
                    .post(format!("{base}{path}"))
                    .header("content-type", "text/plain")
                    .body("{}")
            }),
            path,
        )
        .await;
    }
    same_answer(
        &client,
        &java,
        &rust,
        post(
            "/banking/account/register-eda",
            registration("12", "100-12", true),
        ),
        "register-eda",
    )
    .await;
}

fn transfer_bodies() -> Vec<String> {
    let body = |amount: &str| {
        format!(
            r#"{{"requestId":"{{id}}","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":{amount}}}"#
        )
    };
    [
        "100", "\"100\"", "\" 1e2 \"", "1.0", "\".5e1\"", "\"+7\"", "10000000", "\"\"", "\"null\"", "null", "0", "-1",
        "10000001", "1.5", "1e30", "true", "[1]", "{}", "\"0x10\"", "\"NaN\"", "\"1e99999999999\"",
    ]
    .iter()
    .map(|amount| body(amount))
    .chain(
        [
            r#"{"requestId":"{id}","toBankName":" ","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":"KB","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":"KB","toBankAccountNumber":"x-refused","moneyAmount":1}"#,
            r#"{"requestId":"{id}","fromBankName":"jaypay","fromBankAccountNumber":"7","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":2}"#,
            r#"{"requestId":"has space","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"","toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"toBankName":"KB","toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":{},"toBankAccountNumber":"1","moneyAmount":1}"#,
            r#"{"requestId":"{id}","toBankName":12,"toBankAccountNumber":true,"moneyAmount":1}"#,
        ]
        .map(str::to_owned),
    )
    .collect()
}

fn unreadable_bodies() -> [&'static str; 6] {
    [
        "",
        "not json",
        "null",
        "[]",
        "\"x\"",
        "{\"bankName\":\"KB\",}",
    ]
}

fn registration_bodies() -> Vec<String> {
    [
        registration("1", "100-6", true),
        registration("3", "100-6", true),
        registration("404", "100-6", true),
        registration("5", "100-6", true),
        registration("7", "100-6", true),
        r#"{"membershipId":12,"bankName":true,"bankAccountNumber":1.50,"valid":"TRUE","unknown":[1]}"#.to_owned(),
        r#"{"membershipId":"1","bankName":"KB","bankAccountNumber":"1","isValid":true}"#.to_owned(),
        r#"{"membershipId":"1","bankName":"KB","bankAccountNumber":"1","valid":1}"#.to_owned(),
        r#"{"membershipId":"1","bankName":"KB","bankAccountNumber":"1","valid":"maybe"}"#.to_owned(),
        r#"{"membershipId":"1","bankName":{"x":1}}"#.to_owned(),
        r#"{"bankName":"KB","bankAccountNumber":"1"}"#.to_owned(),
        "{}".to_owned(),
    ]
    .to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_starts_on_the_schema_rust_0_10_0_left_and_reads_what_rust_wrote() {
    let (stack, postgres) = Stack::start().await;
    let rust = stack.rust(postgres).await;
    let client = support::named_client();
    let by_rust = answered(
        &client,
        &rust.service,
        post(
            "/banking/account/register",
            registration("1", "100-1", true),
        ),
    )
    .await;
    assert_eq!(by_rust["registeredBankAccountId"], "1");
    let sent_by_rust = transfer_body("rust-1", "222", "5000");
    answered(
        &client,
        &rust.service,
        post("/banking/firmbanking/request", sent_by_rust.clone()),
    )
    .await;

    let java = stack.java().await;

    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 BASELINE"]
    );
    let by_java = answered(
        &client,
        &java.url,
        post(
            "/banking/account/register",
            registration("2", "100-2", true),
        ),
    )
    .await;
    assert_eq!(by_java["registeredBankAccountId"], "52");
    assert_eq!(
        answered(
            &client,
            &java.url,
            get("/banking/account/1".to_owned(), &[])
        )
        .await,
        by_rust
    );
    for body in [sent_by_rust, transfer_body("rust-1", "222", "5001")] {
        same_answer(
            &client,
            &java,
            &rust,
            post("/banking/firmbanking/request", body.clone()),
            &body,
        )
        .await;
    }
    for path in ["/banking/account/1", "/banking/account/2"] {
        same_answer(&client, &java, &rust, get(path.to_owned(), &[]), path).await;
    }
}

#[tokio::test]
async fn migrates_the_schema_java_0_7_0_left_keeps_its_rows_and_drops_what_only_java_read() {
    let postgres = Postgres::start().await;
    sqlx::raw_sql(include_str!("fixtures/schema-0.7.0.sql"))
        .execute(postgres.database().await.pool())
        .await
        .unwrap();

    let rust = Banking::start_on(postgres).await;

    assert_eq!(
        rust.get("/banking/account/1").await,
        (
            StatusCode::OK,
            json!({
                "registeredBankAccountId": "1",
                "membershipId": "1",
                "bankName": "jaypay-bank",
                "bankAccountNumber": "100-200-300",
                "linkedStatusIsValid": true,
                "aggregateIdentifier": "upgrade-account-1",
            })
        )
    );
    assert_eq!(
        rust.post_json(
            "/banking/firmbanking/request",
            r#"{"requestId":"upgrade-1","toBankName":"jaypay-bank","toBankAccountNumber":"100-200-300","moneyAmount":1000}"#,
        )
        .await,
        (
            StatusCode::OK,
            json!({
                "requestId": "upgrade-1",
                "fromBankName": null,
                "fromBankAccountNumber": null,
                "toBankName": "jaypay-bank",
                "toBankAccountNumber": "100-200-300",
                "moneyAmount": 1000,
                "transferStatus": "SUCCEEDED",
                "bankDecision": null,
                "moneyMoved": true,
                "refusalCode": null,
                "refusalMessage": null,
            })
        )
    );
    assert_eq!(rust.bank.asked("upgrade-1"), 0);
    assert_eq!(texts(&rust, LEFT_OF_JAVA).await, Vec::<String>::new());
}
