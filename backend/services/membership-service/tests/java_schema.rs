mod support;

use std::time::Duration;

use jaypay_common::http_client::Url;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Keycloak, Membership, Postgres, Vault, generated};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::sleep;
use uuid::Uuid;

const LEFT_OF_JAVA: &str = "select relname::text from pg_class where relname in \
    ('association_value_entry', 'dead_letter_entry', 'domain_event_entry', 'saga_entry', \
     'snapshot_event_entry', 'token_entry', 'flyway_schema_history', \
     'association_value_entry_seq', 'domain_event_entry_seq')";
const JAVA: &str = "ghcr.io/chrysaor/jaypay-membership-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:2b558402735de625e2a3104cc74b9b0190f7a05f04542cfb48d3be7d2dbc5aaf";
const VAULT: &str = "hashicorp/vault";
const VAULT_TAG: &str =
    "2.2.2@sha256:dfa48c2fa2b0099ccb47681ec5c4804bf5aec9d6879ecfee07ad4b92a5427ad6";
const NGINX: &str = "nginx";
const NGINX_TAG: &str =
    "1.31.10-alpine-slim@sha256:c293b28729906d97fa5302fce3bd79bd27a3ea9a5d9604e21c6ff0ebf14549fc";
const NOWHERE: &str = "127.0.0.1:9";

struct Stack {
    network: String,
    postgres_name: String,
    vault_name: String,
    keycloak_name: String,
    vault: Vault,
    vault_addr: Url,
    _containers: Vec<ContainerAsync<GenericImage>>,
}

impl Stack {
    async fn start() -> (Self, Postgres) {
        let network = format!("membership-{}", Uuid::new_v4());
        let postgres_name = format!("postgres-{}", Uuid::new_v4());
        let vault_name = format!("vault-{}", Uuid::new_v4());
        let keycloak_name = format!("keycloak-{}", Uuid::new_v4());
        let postgres = Postgres::start_in(Some((&network, &postgres_name)))
            .await
            .beside_java();
        let vault = Vault::holding(generated(32));
        let vault_container = GenericImage::new(VAULT, VAULT_TAG)
            .with_wait_for(WaitFor::message_on_stdout("Vault server started!"))
            .with_mapped_port(support::free_port(), 8200.tcp())
            .with_network(&network)
            .with_container_name(&vault_name)
            .with_env_var("VAULT_DEV_ROOT_TOKEN_ID", &vault.token)
            .with_env_var("VAULT_DEV_LISTEN_ADDRESS", "0.0.0.0:8200")
            .with_env_var("SKIP_SETCAP", "true")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let vault_addr = Url::parse(&format!(
            "http://127.0.0.1:{}",
            vault_container.get_host_port_ipv4(8200).await.unwrap()
        ))
        .unwrap();
        write_the_key(&vault, &vault_addr).await;
        let keycloak = GenericImage::new(NGINX, NGINX_TAG)
            .with_wait_for(WaitFor::message_on_stderr("start worker processes"))
            .with_network(&network)
            .with_container_name(&keycloak_name)
            .with_copy_to(
                "/etc/nginx/conf.d/default.conf",
                keycloak_that_takes_everything(),
            )
            .start()
            .await
            .unwrap();
        let stack = Self {
            network,
            postgres_name,
            vault_name,
            keycloak_name,
            vault,
            vault_addr,
            _containers: vec![vault_container, keycloak],
        };
        (stack, postgres)
    }

    async fn java(&self) -> Java {
        let container = GenericImage::new(JAVA, JAVA_0_9_0)
            .with_wait_for(WaitFor::message_on_stdout("Started MembershipApplication"))
            .with_mapped_port(support::free_port(), 8080.tcp())
            .with_network(&self.network)
            .with_env_var(
                "SPRING_DATASOURCE_URL",
                format!("jdbc:postgresql://{}:5432/membership", self.postgres_name),
            )
            .with_env_var("SPRING_DATASOURCE_PASSWORD", generated(16))
            .with_env_var("SPRING_CLOUD_VAULT_HOST", &self.vault_name)
            .with_env_var("SPRING_CLOUD_VAULT_TOKEN", &self.vault.token)
            .with_env_var(
                "CUSTOMER_ACCOUNTS_URL",
                format!("http://{}", self.keycloak_name),
            )
            .with_env_var("CUSTOMER_ACCOUNTS_CLIENT_SECRET", generated(20))
            .with_env_var("KAFKA_BOOTSTRAP_SERVERS", NOWHERE)
            .with_env_var("AXON_AXONSERVER_SERVERS", NOWHERE)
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

    async fn rust(&self, postgres: Postgres) -> Membership {
        let keycloak = Keycloak::new();
        let accounts = keycloak.start().await;
        Membership::start_sharing(
            postgres,
            keycloak,
            accounts,
            self.vault.clone(),
            self.vault_addr.clone(),
        )
        .await
    }
}

struct Java {
    _container: ContainerAsync<GenericImage>,
    url: String,
}

fn keycloak_that_takes_everything() -> Vec<u8> {
    let token = json!({ "access_token": generated(24) }).to_string();
    format!(
        "server {{\n  listen 80;\n  default_type application/json;\n  \
         location ~ /protocol/openid-connect/token$ {{ return 200 '{token}'; }}\n  \
         location ~ /users$ {{\n    if ($request_method = GET) {{ return 200 '[]'; }}\n    return 201;\n  }}\n  \
         location / {{ return 204; }}\n}}\n"
    )
    .into_bytes()
}

async fn write_the_key(vault: &Vault, addr: &Url) {
    let client = reqwest::Client::new();
    let mounted = client
        .post(addr.join("v1/sys/mounts/kv-v1/data/encrypt").unwrap())
        .header("X-Vault-Token", &vault.token)
        .json(&json!({ "type": "kv", "options": { "version": "2" } }))
        .send()
        .await
        .unwrap();
    assert!(mounted.status().is_success(), "{:?}", mounted.text().await);
    let mut last = String::new();
    for _ in 0..60 {
        let written = client
            .post(addr.join("v1/kv-v1/data/encrypt/data/dbkey").unwrap())
            .header("X-Vault-Token", &vault.token)
            .json(&json!({ "data": { "key": vault.key } }))
            .send()
            .await
            .unwrap();
        if written.status().is_success() {
            return;
        }
        last = written.text().await.unwrap();
        sleep(Duration::from_millis(250)).await;
    }
    panic!("Vault did not take the key: {last}");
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
        fields.remove("membershipId");
    }
    answer
}

async fn texts(service: &Membership, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

async fn same_answer(
    client: &reqwest::Client,
    java: &Java,
    rust: &Membership,
    send: impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder,
    what: &str,
) {
    let (java_status, java_answer) = text(send(client, &java.url)).await;
    let (rust_status, rust_answer) = text(send(client, &rust.service)).await;
    assert_eq!(
        rust_status, java_status,
        "{what}: java answered {java_answer}, rust {rust_answer}"
    );
    assert_eq!(comparable(&rust_answer), comparable(&java_answer), "{what}");
}

fn sign_up(name: &str, email: &str, address: &str, corp: bool) -> String {
    json!({ "name": name, "email": email, "password": generated(12), "address": address, "corp": corp }).to_string()
}

fn post(
    path: &'static str,
    body: String,
) -> impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder {
    move |client, base| {
        client
            .post(format!("{base}{path}"))
            .header("content-type", "application/json")
            .body(body.clone())
    }
}

fn put(path: String, body: String) -> impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder {
    move |client, base| {
        client
            .put(format!("{base}{path}"))
            .header("content-type", "application/json")
            .header("x-jaypay-staff", support::STAFF)
            .body(body.clone())
    }
}

fn get(
    path: String,
    headers: &'static [(&'static str, &'static str)],
) -> impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder {
    move |client, base| {
        let mut request = client.get(format!("{base}{path}"));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        request
    }
}

async fn signed_up(client: &reqwest::Client, base: &str, body: String) -> Value {
    let (status, answer) = text(post("/memberships", body)(client, base)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    serde_json::from_str(&answer).unwrap()
}

const SITE: &[(&str, &str)] = &[
    ("x-jaypay-customer-site", "true"),
    ("x-jaypay-member-id", "1"),
];

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_database_the_java_service_filled_and_both_read_what_the_other_sealed() {
    let (stack, postgres) = Stack::start().await;
    let java = stack.java().await;
    let client = support::named_client();
    let kim = signed_up(
        &client,
        &java.url,
        sign_up("Kim", "kim@example.com", "Seoul", true),
    )
    .await;
    signed_up(
        &client,
        &java.url,
        sign_up("Lee_1", "lee@example.com", "Seoul", false),
    )
    .await;
    assert_eq!(kim["membershipId"], "1");

    let rust = stack.rust(postgres).await;

    assert_eq!(
        texts(
            &rust,
            "select version::text from _sqlx_migrations order by version"
        )
        .await,
        ["1", "3", "4", "5", "6"]
    );
    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 SQL", "2 SQL"]
    );
    let by_rust = signed_up(
        &client,
        &rust.service,
        sign_up("Park", "park@example.com", "Busan", true),
    )
    .await;
    assert_eq!(by_rust["membershipId"], "52");
    let by_java = signed_up(
        &client,
        &java.url,
        sign_up("Choi", "choi@example.com", "Busan", false),
    )
    .await;
    assert_eq!(by_java["membershipId"], "3");
    assert_eq!(
        text(client.get(format!("{}/memberships/52", java.url))).await,
        (StatusCode::OK, r#"{"membershipId":"52","name":"Park","email":"park@example.com","address":"Busan","valid":true,"corp":true}"#.to_owned())
    );

    for path in [
        "/memberships/1",
        "/memberships/+1",
        "/memberships/2",
        "/memberships/3",
        "/memberships/52",
        "/memberships/7",
        "/memberships/x",
        "/memberships/1/name",
        "/memberships/52/name",
        "/memberships/7/name",
        "/memberships/x/name",
        "/memberships/merchants",
        "/memberships/address/Seoul",
        "/memberships/address/Busan",
        "/memberships/address/Jeju",
        "/memberships",
        "/memberships?search=l&size=1",
        "/memberships?search=_",
        "/memberships?search=%20KIM%20",
        "/memberships?search=52",
        "/memberships?search=52&page=1",
        "/memberships?search=99999999999999999999",
        "/memberships?page=-1&size=0",
        "/memberships?page=&size=1000",
        "/memberships?page=0x1&size=%201",
        "/memberships?search=a&search=b",
        "/memberships?page=1&page=x",
        "/memberships?page=one",
        "/memberships?size=1.5",
        "/memberships/1/name/x",
        "/memberships/",
    ] {
        same_answer(&client, &java, &rust, get(path.to_owned(), &[]), path).await;
    }
    for path in [
        "/memberships/1",
        "/memberships/2",
        "/memberships",
        "/memberships/2/name",
    ] {
        same_answer(&client, &java, &rust, get(path.to_owned(), SITE), path).await;
    }
    for body in refused_bodies() {
        same_answer(
            &client,
            &java,
            &rust,
            post("/memberships", body.clone()),
            &body,
        )
        .await;
        same_answer(
            &client,
            &java,
            &rust,
            put("/memberships/1".to_owned(), body.clone()),
            &body,
        )
        .await;
    }
    for body in taken_bodies() {
        same_answer(
            &client,
            &java,
            &rust,
            post("/memberships", body.clone()),
            &body,
        )
        .await;
    }
    for (path, body) in [
        (
            "/memberships/999",
            r#"{"membershipId":"999","name":"Kim","email":"kim@example.com","address":"Jeju","valid":true,"reasonCode":"OTHER","reason":"Compared with the Java image"}"#,
        ),
        (
            "/memberships/1",
            r#"{"membershipId":"x1","name":"Kim","email":"kim@example.com","address":"Jeju","valid":true,"reasonCode":"OTHER","reason":"Compared with the Java image"}"#,
        ),
        (
            "/memberships/merchants",
            r#"{"membershipId":"1","name":"Kim Jay","email":"jay@example.com","address":"Jeju","valid":true,"corp":"true","reasonCode":"OTHER","reason":"Compared with the Java image"}"#,
        ),
        (
            "/memberships/2",
            r#"{"membershipId":"1","name":"Kim","email":"kim@example.com","address":"Seoul","valid":1,"corp":true,"reasonCode":"OTHER","reason":"Compared with the Java image"}"#,
        ),
    ] {
        same_answer(
            &client,
            &java,
            &rust,
            put(path.to_owned(), body.to_owned()),
            body,
        )
        .await;
    }
    same_answer(
        &client,
        &java,
        &rust,
        |client, base| {
            client
                .post(format!("{base}/memberships"))
                .header("content-type", "text/plain")
                .body("{}")
        },
        "text/plain",
    )
    .await;
    same_answer(
        &client,
        &java,
        &rust,
        post("/memberships/login", "{}".to_owned()),
        "/memberships/login",
    )
    .await;
}

fn refused_bodies() -> Vec<String> {
    let long = "x".repeat(256);
    let blank = " ";
    let emoji = "\u{1F600}".repeat(128);
    [
        json!({}),
        json!({ "membershipId": " ", "name": "Kim" }),
        json!({ "membershipId": "1", "name": "\u{2003}\t", "valid": true }),
        json!({ "membershipId": "1", "name": long, "valid": true }),
        json!({ "membershipId": "1", "name": emoji, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim @example.com", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@exa.mple..com", "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": blank, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated(12), "address": "\u{a0}", "valid": false }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated(12), "address": long, "valid": true }),
        json!({ "membershipId": "1", "name": "Kim", "email": "kim@example.com", "password": generated(12), "address": " ", "valid": "false" }),
    ]
    .into_iter()
    .map(|body| body.to_string())
    .chain(
        [
            "", "not json", "[]", "\"Kim\"", "null", "{\"name\":{\"first\":\"Kim\"}}", "{\"name\":[\"Kim\"]}",
            "{\"corp\":\"maybe\"}", "{\"corp\":1.5}", "{\"corp\":[true]}", "{\"valid\":{}}", "{\"name\":\"Kim\",}",
        ]
        .map(str::to_owned),
    )
    .collect()
}

fn taken_bodies() -> Vec<String> {
    [
        r#"{"name":12.50,"email":"kim@example.com","password":true,"address":"Seoul","corp":1,"isCorp":false,"unknown":[1]}"#.to_owned(),
        r#"{"name":"Kim","email":"kim@example.com","password":7,"address":"Seoul","corp":"TRUE"}"#.to_owned(),
        taken(r#""corp":"","name":"Lee""#),
        taken(r#""corp":0,"valid":false"#),
        taken(r#""corp":null"#),
        taken(r#""corp":"True""#),
        taken(r#""corp":-0"#),
    ]
    .to_vec()
}

fn taken(rest: &str) -> String {
    format!(
        r#"{{"name":"Kim","email":"kim@example.com","password":{},"address":"Seoul",{rest}}}"#,
        json!(generated(12))
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_starts_on_the_schema_rust_0_10_0_left_and_reads_its_members() {
    let (stack, postgres) = Stack::start().await;
    let rust = stack.rust(postgres).await;
    let client = support::named_client();
    let by_rust = signed_up(
        &client,
        &rust.service,
        sign_up("Kim", "kim@example.com", "Seoul", true),
    )
    .await;
    assert_eq!(by_rust["membershipId"], "1");

    let java = stack.java().await;

    assert_eq!(
        texts(
            &rust,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["1 BASELINE", "2 SQL"]
    );
    let by_java = signed_up(
        &client,
        &java.url,
        sign_up("Lee", "lee@example.com", "Seoul", false),
    )
    .await;
    assert_eq!(by_java["membershipId"], "52");
    for path in [
        "/memberships/1",
        "/memberships/52",
        "/memberships/address/Seoul",
        "/memberships",
        "/memberships/merchants",
    ] {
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

    let rust = Membership::start_on(postgres).await;

    assert_eq!(
        texts(&rust, "select data_type::text from information_schema.columns where table_name = 'membership' and column_name = 'email'").await,
        ["text"]
    );
    assert_eq!(
        rust.get("/memberships/1/name").await,
        (
            StatusCode::OK,
            json!({ "membershipId": "1", "name": "upgrade-name", "corp": false })
        )
    );
    assert_eq!(texts(&rust, LEFT_OF_JAVA).await, Vec::<String>::new());
}
