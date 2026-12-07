mod support;

use std::time::Duration;

use remittance_service::{SWEEP, adapter::persistence::migrations};
use reqwest::StatusCode;
use serde_json::Value;
use support::{Postgres, Remittance, request_id, to_member};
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
const JAVA: &str = "ghcr.io/chrysaor/jaypay-remittance-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:b3b79be76b8751f4f5e646b72f1786a5273998c6b2af545ba6236f638d00ba27";
const NOWHERE: &str = "127.0.0.1:9";

struct Java {
    container: ContainerAsync<GenericImage>,
    url: String,
}

async fn java_0_9_0(network: &str, postgres: &str) -> Java {
    let container = GenericImage::new(JAVA, JAVA_0_9_0)
        .with_wait_for(WaitFor::message_on_stdout("Started RemittanceApplication"))
        .with_mapped_port(support::free_port(), 8080.tcp())
        .with_network(network)
        .with_env_var(
            "SPRING_DATASOURCE_URL",
            format!("jdbc:postgresql://{postgres}:5432/remittance"),
        )
        .with_env_var("SPRING_DATASOURCE_PASSWORD", Uuid::new_v4().to_string())
        .with_env_var("KAFKA_BOOTSTRAP_SERVERS", NOWHERE)
        .with_env_var("AXON_AXONSERVER_SERVERS", NOWHERE)
        .with_env_var("SERVICE_MEMBERSHIP_URL", format!("http://{NOWHERE}"))
        .with_env_var("SERVICE_MONEY_URL", format!("http://{NOWHERE}"))
        .with_env_var("SERVICE_BANKING_URL", format!("http://{NOWHERE}"))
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
    let network = format!("remittance-{}", Uuid::new_v4());
    let name = format!("postgres-{}", Uuid::new_v4());
    let postgres = Postgres::start_in(Some((&network, &name))).await;
    (postgres, network, name)
}

async fn text(request: reqwest::RequestBuilder) -> (StatusCode, String) {
    let response = request.send().await.unwrap();
    (response.status(), response.text().await.unwrap())
}

async fn scalar_text(remittance: &Remittance, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(remittance.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_over_a_database_the_java_service_created_keeps_its_rows_and_checks_and_drops_what_only_java_read()
 {
    let (postgres, network, name) = postgres_on_a_network().await;
    let java = java_0_9_0(&network, &name).await;
    drop(java);
    sqlx::query(
        "insert into remittance (amount, from_membership_id, requested_at, to_membership_id, updated_at, remittance_id, \
         remittance_type, request_id, remittance_status) \
         values (1000, 1, now(), 2, now(), gen_random_uuid(), 'MEMBER', 'upgrade-1', 'COMPLETED'), \
                (1000, 3, now(), 4, now(), gen_random_uuid(), 'MEMBER', 'upgrade-2', 'REQUESTED')",
    )
    .execute(postgres.database().await.pool())
    .await
    .unwrap();

    let remittance = Remittance::start_on(postgres, SWEEP).await;

    assert_eq!(
        scalar_text(
            &remittance,
            "select version::text from _sqlx_migrations order by version"
        )
        .await,
        ["1", "2", "3", "4", "5", "6", "7", "8", "9"]
    );
    assert_eq!(
        scalar_text(&remittance, LEFT_OF_JAVA).await,
        Vec::<String>::new()
    );
    let history = remittance.history("1").await;
    assert_eq!(history[0]["requestId"], "upgrade-1");
    remittance.sweep().await;
    assert_eq!(
        scalar_text(
            &remittance,
            "select sweep_attempts::text from remittance order by request_id"
        )
        .await,
        ["0", "0"]
    );
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let remitted = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;
    assert_eq!(remitted["remittanceStatus"], "COMPLETED");
    let checks = scalar_text(
        &remittance,
        "select conname::text from pg_constraint where contype = 'c'",
    )
    .await;
    for stays in [
        "remittance_amount_positive",
        "remittance_receiver_matches_type",
    ] {
        assert!(checks.iter().any(|check| check == stays), "{checks:?}");
    }
    let changed =
        sqlx::query("update remittance set remittance_status = 'ADDED_IN_A_LATER_VERSION'")
            .execute(remittance.database.pool())
            .await
            .unwrap();
    assert!(changed.rows_affected() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_java_service_runs_on_the_schema_rust_0_10_0_left_and_answers_like_rust() {
    let (postgres, network, name) = postgres_on_a_network().await;
    let postgres = postgres.beside_java();
    let remittance = Remittance::start_on(postgres, SWEEP).await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let account = format!("1002-{sender}");
    remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;
    remittance
        .remit(&support::to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &account,
            "2000",
        ))
        .await;

    let java = java_0_9_0(&network, &name).await;

    assert_eq!(
        scalar_text(
            &remittance,
            "select version || ' ' || type from flyway_schema_history order by installed_rank"
        )
        .await[0],
        "1 BASELINE"
    );
    let client = remittance.client();
    for member in [&sender, &receiver] {
        let path = format!("/remittance/{member}");
        let from_java = text(client.get(format!("{}{path}", java.url))).await;
        let from_rust = text(client.get(format!("{}{path}", remittance.service))).await;
        assert_eq!(from_rust, from_java, "{path}");
    }
    for body in refused_bodies(&sender, &receiver) {
        let send = |base: &str| {
            client
                .post(format!("{base}/remittance/request"))
                .header("content-type", "application/json")
                .body(body.clone())
        };
        let (java_status, java_answer) = text(send(&java.url)).await;
        let (rust_status, rust_answer) = text(send(&remittance.service)).await;
        assert_eq!(rust_status, java_status, "{body}: {java_answer}");
        assert_eq!(
            serde_json::from_str::<Value>(&rust_answer).unwrap(),
            serde_json::from_str::<Value>(&java_answer).unwrap(),
            "{body}"
        );
    }
    let without_json = |base: &str| {
        client
            .post(format!("{base}/remittance/request"))
            .header("content-type", "text/plain")
            .body("{}")
    };
    let (java_status, java_answer) = text(without_json(&java.url)).await;
    let (rust_status, rust_answer) = text(without_json(&remittance.service)).await;
    assert_eq!(rust_status, java_status);
    let keys = |answer: &str| {
        let mut answer = serde_json::from_str::<Value>(answer).unwrap();
        answer.as_object_mut().unwrap().remove("timestamp");
        answer
    };
    assert_eq!(keys(&rust_answer), keys(&java_answer));
    drop(java.container);

    remittance.database.migrate(migrations()).await.unwrap();
    assert_eq!(
        scalar_text(&remittance, LEFT_OF_JAVA).await,
        Vec::<String>::new()
    );
    assert_eq!(
        remittance.history(&sender).await.as_array().unwrap().len(),
        2
    );
}

fn refused_bodies(sender: &str, receiver: &str) -> Vec<String> {
    let with = |fields: &str| format!(r#"{{"requestId":"parity-1",{fields}}}"#);
    let member = |amount: &str| {
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":{amount}"#
        ))
    };
    let typed = |remittance_type: &str| {
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":{remittance_type},"amount":1000"#
        ))
    };
    vec![
        String::new(),
        "null".into(),
        "[]".into(),
        "\"text\"".into(),
        "{".into(),
        "{}".into(),
        member("-1000"),
        member("0"),
        member("10000001"),
        member("1.5"),
        member("\"ten\""),
        member("null"),
        member("9223372036854775808"),
        member("1e400"),
        member("true"),
        member("{}"),
        typed("2"),
        typed("-1"),
        typed("null"),
        typed("\"bank\""),
        typed("4294967296"),
        typed("true"),
        typed("[0]"),
        format!(
            r#"{{"fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        format!(
            r#"{{"requestId":"has spaces","fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        format!(
            r#"{{"requestId":["r"],"fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
        ),
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{sender}","remittanceType":0,"amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"-1","toMembershipId":"{receiver}","remittanceType":0,"amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":{sender},"toMembershipId":"not-a-number","remittanceType":"0","amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","remittanceType":1,"toBankName":" ","toBankAccountNumber":"1002","amount":1000"#
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","remittanceType":1,"toBankName":"Jay Bank","toBankAccountNumber":"{}","amount":1000"#,
            "1".repeat(65)
        )),
        with(&format!(
            r#""fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0.9,"amount":"0","unknown":1"#
        )),
    ]
}
