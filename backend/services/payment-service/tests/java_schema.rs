mod support;

use std::time::Duration;

use payment_service::adapter::persistence::migrations;
use reqwest::StatusCode;
use serde_json::Value;
use support::{Payment, Postgres, id, payment, request_id};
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
const JAVA: &str = "ghcr.io/chrysaor/jaypay-payment-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:59b8f90f59534bd28758330e3f5ae7fdf48fad7bf4fcfd91d047a3d4f3a27d1e";
const NOWHERE: &str = "127.0.0.1:9";

struct Java {
    container: ContainerAsync<GenericImage>,
    url: String,
}

async fn java_0_9_0(network: &str, postgres: &str) -> Java {
    let container = GenericImage::new(JAVA, JAVA_0_9_0)
        .with_wait_for(WaitFor::message_on_stdout("Started PaymentApplication"))
        .with_mapped_port(support::free_port(), 8080.tcp())
        .with_network(network)
        .with_env_var(
            "SPRING_DATASOURCE_URL",
            format!("jdbc:postgresql://{postgres}:5432/payment"),
        )
        .with_env_var("SPRING_DATASOURCE_PASSWORD", Uuid::new_v4().to_string())
        .with_env_var("KAFKA_BOOTSTRAP_SERVERS", NOWHERE)
        .with_env_var("AXON_AXONSERVER_SERVERS", NOWHERE)
        .with_env_var("SERVICE_MEMBERSHIP_URL", format!("http://{NOWHERE}"))
        .with_env_var("SERVICE_MONEY_URL", format!("http://{NOWHERE}"))
        .with_env_var("SERVICE_BANKING_URL", format!("http://{NOWHERE}"))
        .with_env_var("PAYMENT_SETTLEMENT_ENABLED", "false")
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(8080).await.unwrap();
    Java {
        container,
        url: format!("http://127.0.0.1:{port}"),
    }
}

async fn postgres_on_a_network() -> (Postgres, String, String) {
    let network = format!("payment-{}", Uuid::new_v4());
    let name = format!("postgres-{}", Uuid::new_v4());
    let postgres = Postgres::start_in(Some((&network, &name))).await;
    (postgres, network, name)
}

const ADDED_TO_THE_PAYOUT_STOP: [&str; 5] = [
    "cause",
    "merchantId",
    "stoppedBy",
    "reasonCode",
    "reference",
];

async fn text(request: reqwest::RequestBuilder) -> (StatusCode, String) {
    let (client, request) = request.build_split();
    let mut request = request.unwrap();
    if request.url().path().starts_with("/settlement/") {
        request.headers_mut().insert(
            "x-jaypay-service",
            reqwest::header::HeaderValue::from_static(support::TEST_SERVICE),
        );
    }
    let response = client.execute(request).await.unwrap();
    (response.status(), response.text().await.unwrap())
}

fn as_java_answers(answer: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(answer) else {
        return answer.replace("the settlement site", "the admin console");
    };
    if let Some(fields) = value.as_object_mut() {
        for field in ADDED_TO_THE_PAYOUT_STOP {
            fields.remove(field);
        }
    }
    value
        .to_string()
        .replace("the settlement site", "the admin console")
}

fn as_json(answer: &str) -> String {
    serde_json::from_str::<Value>(answer)
        .map(|value| value.to_string())
        .unwrap_or_else(|_| answer.to_owned())
}

async fn texts(service: &Payment, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

fn without_timestamp(answer: &str) -> Value {
    let mut answer = serde_json::from_str::<Value>(answer).unwrap_or(Value::Null);
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("timestamp");
    }
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_database_the_java_service_created_keeps_its_rows_and_checks_and_drops_what_only_java_read()
 {
    let (postgres, network, name) = postgres_on_a_network().await;
    let java = java_0_9_0(&network, &name).await;
    drop(java);
    sqlx::raw_sql(
        "insert into payment (request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, fee, payout, \
         payment_status, requested_at, approved_at) values \
         ('upgrade-1', 7, 9001, 10000, 300, 300, 9700, 'PAID', now(), now()), \
         ('upgrade-2', 7, 9001, 1000, 300, 30, 970, 'REQUESTED', now(), null); \
         insert into merchant (merchant_id, fee_rate_basis_points, merchant_status) values (9001, 100, 'ACTIVE'); \
         insert into payout_stop (reason, stopped_at, lifted_by, lift_reason, lifted_at) \
         values ('the ledger does not reconcile: difference -1, unbalancedEntries 0, mismatchedWalletCount 0', now(), 'ops-admin', 'checked', now())",
    )
    .execute(postgres.database().await.pool())
    .await
    .unwrap();

    let service = Payment::start_on(postgres).await;

    assert_eq!(
        texts(
            &service,
            "select version::text from _sqlx_migrations order by _sqlx_migrations.version"
        )
        .await,
        [
            "1", "2", "3", "4", "5", "6", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17",
            "18", "19", "20", "21"
        ]
    );
    assert_eq!(texts(&service, LEFT_OF_JAVA).await, Vec::<String>::new());
    assert_eq!(
        texts(
            &service,
            "select merchant_id || ' ' || fee_rate_basis_points || ' ' || merchant_status from merchant"
        )
        .await,
        ["9001 100 ACTIVE"]
    );
    let (_, history) = service.get("/payment/history/7").await;
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(service.payout_stop().await["liftedBy"], "ops-admin");
    service.sweep().await;
    assert_eq!(
        texts(
            &service,
            "select payment_status || ' ' || sweep_attempts from payment order by request_id"
        )
        .await,
        ["PAID 0", "FAILED 1"]
    );

    service.jaypay.with(|ledger| ledger.next_member = 1);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    assert_eq!(merchant, "9002");
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            "9001".to_owned(),
            ("jaybank".to_owned(), "100-9001".to_owned()),
        )
    });
    let payer = service.jaypay.member_with_balance(5000);
    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;
    assert_eq!(paid["paymentStatus"], "PAID");
    service.settle().await;
    assert_eq!(service.status_of(id(&paid)).await, "SETTLED");
    assert_eq!(
        texts(
            &service,
            "select payment_status from payment where request_id = 'upgrade-1'"
        )
        .await,
        ["SETTLED"]
    );
    let checks = texts(
        &service,
        "select conname::text from pg_constraint where contype = 'c'",
    )
    .await;
    for stays in [
        "payment_price_positive",
        "payment_fee_rate_in_range",
        "payment_fee_and_payout_make_the_price",
        "merchant_fee_rate_in_range",
        "payout_amount_not_negative",
        "payout_stop_lifted_by_someone_with_a_reason",
    ] {
        assert!(checks.iter().any(|check| check == stays), "{checks:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_runs_on_the_schema_rust_0_10_0_left_and_answers_like_rust() {
    let (postgres, network, name) = postgres_on_a_network().await;
    let postgres = postgres.beside_java();
    let service = Payment::start_on(postgres).await;
    let payer = service.jaypay.member_with_balance(10000);
    let poor = service.jaypay.member_with_balance(0);
    let merchant = service.jaypay.merchant_with_account("jaybank", "100-1");
    let suspended = service.jaypay.merchant();
    let paid_out = service.jaypay.merchant_with_account("otherbank", "200-2");
    let settled = id(&service
        .pay(&payment(&request_id(), &payer, &paid_out, "3000"))
        .await);
    service.settle().await;
    assert_eq!(service.status_of(settled).await, "SETTLED");
    let paid = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "1000"))
        .await);
    let failed = id(&service
        .pay(&payment(&request_id(), &poor, &merchant, "1000"))
        .await);
    service
        .change_merchant(
            &format!("/merchants/{suspended}"),
            r#"{"feeRateBasisPoints":120,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;
    service.jaypay.reconciliation_answers(
        200,
        r#"{"difference":0,"unbalancedEntries":0,"mismatchedWalletCount":3}"#,
    );
    service.settle().await;
    assert_eq!(service.payout_stop().await["stopped"], true);

    let java = java_0_9_0(&network, &name).await;

    assert_eq!(
        texts(
            &service,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await,
        ["4 BASELINE"]
    );
    let client = service.client();
    let get_paths = [
        format!("/payment/history/{payer}"),
        format!("/payment/history/{poor}"),
        "/payment/history/12345".to_owned(),
        "/payment/history/not-a-number".to_owned(),
        "/payment/normal-status".to_owned(),
        "/merchants/12345".to_owned(),
        "/merchants/not-a-number".to_owned(),
        "/settlement/payout-stop".to_owned(),
    ];
    for path in &get_paths {
        let (java_status, from_java) = text(client.get(format!("{}{path}", java.url))).await;
        let (rust_status, from_rust) = text(client.get(format!("{}{path}", service.service))).await;
        assert_eq!(rust_status, java_status, "{path}");
        assert_eq!(as_java_answers(&from_rust), as_json(&from_java), "{path}");
    }
    for path in [
        format!("/merchants/{merchant}"),
        format!("/merchants/{suspended}"),
    ] {
        let (java_status, java_answer) = text(client.get(format!("{}{path}", java.url))).await;
        let (rust_status, rust_answer) =
            text(client.get(format!("{}{path}", service.service))).await;
        let mut rust_answer = serde_json::from_str::<Value>(&rust_answer).unwrap();
        let added = rust_answer.as_object_mut().unwrap();
        for field in ["suspendedAt", "suspensionReasonCode", "suspensionReason"] {
            added.remove(field);
        }
        assert_eq!(rust_status, java_status, "{path}");
        assert_eq!(
            rust_answer,
            serde_json::from_str::<Value>(&java_answer).unwrap(),
            "{path}"
        );
    }
    for (path, body) in refused_posts(&payer, &merchant, failed) {
        let send = |base: &str| {
            client
                .post(format!("{base}{path}"))
                .header("content-type", "application/json")
                .body(body.clone())
        };
        let (java_status, java_answer) = text(send(&java.url)).await;
        let (rust_status, rust_answer) = text(send(&service.service)).await;
        assert_eq!(rust_status, java_status, "{path} {body}: {java_answer}");
        assert_eq!(
            without_timestamp(&rust_answer),
            without_timestamp(&java_answer),
            "{path} {body}"
        );
    }
    for body in refused_merchant_changes() {
        let send = |base: &str| {
            client
                .put(format!("{base}/merchants/{merchant}"))
                .header("content-type", "application/json")
                .body(body.clone())
        };
        let (java_status, java_answer) = text(send(&java.url)).await;
        let (rust_status, rust_answer) = text(send(&service.service)).await;
        assert_eq!(rust_status, java_status, "{body}: {java_answer}");
        assert_eq!(
            without_timestamp(&rust_answer),
            without_timestamp(&java_answer.replace(HIGHEST_FEE_RATE_OF_JAVA, HIGHEST_FEE_RATE)),
            "{body}"
        );
    }
    for (staff, body) in [
        (None, r#"{"reason":"checked"}"#.to_owned()),
        (Some(" "), r#"{"reason":"checked"}"#.to_owned()),
        (Some("ops-admin"), "{}".to_owned()),
        (Some("ops-admin"), r#"{"reason":"  "}"#.to_owned()),
        (
            Some("ops-admin"),
            format!(r#"{{"reason":"{}"}}"#, "x".repeat(1001)),
        ),
        (Some("ops-admin"), "not json".to_owned()),
    ] {
        let send = |base: &str| {
            let request = client
                .post(format!("{base}/settlement/payout-stop/lift"))
                .header("content-type", "application/json")
                .body(body.clone());
            match staff {
                Some(staff) => request.header("X-JayPay-Staff", staff),
                None => request,
            }
        };
        let (java_status, java_answer) = text(send(&java.url)).await;
        let (rust_status, rust_answer) = text(send(&service.service)).await;
        assert_eq!(rust_status, java_status, "{staff:?} {body}: {java_answer}");
        assert_eq!(
            without_timestamp(&as_java_answers(&rust_answer)),
            without_timestamp(&java_answer),
            "{staff:?} {body}"
        );
    }
    let without_json = |base: &str| {
        client
            .post(format!("{base}/payment/request"))
            .header("content-type", "text/plain")
            .body("{}")
    };
    let (java_status, java_answer) = text(without_json(&java.url)).await;
    let (rust_status, rust_answer) = text(without_json(&service.service)).await;
    assert_eq!(rust_status, java_status);
    assert_eq!(
        without_timestamp(&rust_answer),
        without_timestamp(&java_answer)
    );

    let (lifted, by_java) = text(
        client
            .post(format!("{}/settlement/payout-stop/lift", java.url))
            .header("content-type", "application/json")
            .header("X-JayPay-Staff", "ops-admin")
            .body(r#"{"reason":"wallets corrected"}"#),
    )
    .await;
    assert_eq!(lifted, StatusCode::OK, "{by_java}");
    let (after_status, after_the_java_lift) =
        text(client.get(format!("{}/settlement/payout-stop", service.service))).await;
    assert_eq!(after_status, StatusCode::OK);
    assert_eq!(as_java_answers(&after_the_java_lift), as_json(&by_java));
    drop(java.container);

    service.database.migrate(migrations()).await.unwrap();
    assert_eq!(texts(&service, LEFT_OF_JAVA).await, Vec::<String>::new());
    service.jaypay.reconciliation_answers(
        200,
        r#"{"difference":0,"unbalancedEntries":0,"mismatchedWalletCount":0}"#,
    );
    service.settle().await;
    assert_eq!(service.status_of(paid).await, "SETTLED");
}

fn refused_posts(payer: &str, merchant: &str, failed: i64) -> Vec<(&'static str, String)> {
    let request = |fields: &str| ("/payment/request", format!("{{{fields}}}"));
    let priced = |price: &str| {
        request(&format!(
            r#""requestId":"parity-1","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":{price}"#
        ))
    };
    let finish = |body: &str| ("/payment/finish-settlement", body.to_owned());
    vec![
        ("/payment/request", String::new()),
        ("/payment/request", "null".into()),
        ("/payment/request", "[]".into()),
        ("/payment/request", "\"text\"".into()),
        ("/payment/request", "{".into()),
        request(""),
        priced("-1000"),
        priced("0"),
        priced("10000001"),
        priced("1.5"),
        priced("\"ten\""),
        priced("null"),
        priced("9223372036854775808"),
        priced("1e400"),
        priced("true"),
        priced("{}"),
        request(&format!(
            r#""requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        request(&format!(
            r#""requestId":"has spaces","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        request(&format!(
            r#""requestId":"{}","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#,
            "r".repeat(65)
        )),
        request(&format!(
            r#""requestId":["r"],"requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000"#
        )),
        finish(""),
        finish("{}"),
        finish(r#"{"paymentId":"one"}"#),
        finish(r#"{"paymentId":null}"#),
        finish(r#"{"paymentId":"-1"}"#),
        finish(r#"{"paymentId":"9999999999999999999"}"#),
        finish(r#"{"paymentId":"999999999"}"#),
        finish(&format!(r#"{{"paymentId":"{failed}"}}"#)),
        finish(&format!(r#"{{"paymentId":{failed}}}"#)),
    ]
}

const HIGHEST_FEE_RATE_OF_JAVA: &str = "from 0 to 10000.";
const HIGHEST_FEE_RATE: &str = "from 0 to 1000.";

fn refused_merchant_changes() -> Vec<String> {
    [
        r#"{"feeRateBasisPoints":-1,"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":10001,"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":1.5,"merchantStatus":"ACTIVE"}"#,
        r#"{"merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":250,"merchantStatus":"CLOSED"}"#,
        r#"{"feeRateBasisPoints":250}"#,
        r#"{"feeRateBasisPoints":"ten","merchantStatus":"ACTIVE"}"#,
        r#"{"feeRateBasisPoints":250,"merchantStatus":"active"}"#,
        "",
        "{",
        "[]",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}
