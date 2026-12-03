mod support;

use event_flow_service::GROUP;
use jaypay_common::consumer::Consumer;
use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use rskafka::{
    client::{
        Client, ClientBuilder,
        partition::{Compression, UnknownTopicHandling},
    },
    record::Record,
};
use serde_json::{Value, json};
use std::time::Duration;
use support::{EventFlow, Kafka, Postgres, TOPIC};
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
const JAVA: &str = "ghcr.io/chrysaor/jaypay-event-flow-service";
const JAVA_0_9_0: &str =
    "v0.9.0@sha256:32bf5913ad93de7f18e21768e2bdb0182792ab2b01f1e83f882c73f4e724a05a";
const NOWHERE: &str = "127.0.0.1:9";
const PARTITIONS: i32 = 3;

struct Java {
    container: ContainerAsync<GenericImage>,
    url: String,
}

async fn java_0_9_0(network: &str, postgres: &str, kafka: &str) -> Java {
    let container = GenericImage::new(JAVA, JAVA_0_9_0)
        .with_wait_for(WaitFor::message_on_stdout("Started EventFlowApplication"))
        .with_mapped_port(support::free_port(), 8080.tcp())
        .with_network(network)
        .with_env_var(
            "SPRING_DATASOURCE_URL",
            format!("jdbc:postgresql://{postgres}:5432/event_flow"),
        )
        .with_env_var("SPRING_DATASOURCE_PASSWORD", Uuid::new_v4().to_string())
        .with_env_var("KAFKA_BOOTSTRAP_SERVERS", kafka)
        .with_env_var("AXON_AXONSERVER_SERVERS", NOWHERE)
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

struct Topic {
    client: Client,
    produced: i64,
}

impl Topic {
    async fn create(broker: &str) -> Self {
        let client = ClientBuilder::new(vec![broker.to_owned()])
            .build()
            .await
            .unwrap();
        client
            .controller_client()
            .unwrap()
            .create_topic(TOPIC, PARTITIONS, 1, 5_000)
            .await
            .unwrap();
        Self {
            client,
            produced: 0,
        }
    }

    async fn produce(&mut self, partition: i32, values: &[String]) {
        let records = values
            .iter()
            .map(|value| Record {
                key: None,
                value: Some(value.as_bytes().to_vec()),
                headers: Default::default(),
                timestamp: jaypay_common::producer::timestamp(time::OffsetDateTime::now_utc()),
            })
            .collect();
        self.client
            .partition_client(TOPIC, partition, UnknownTopicHandling::Retry)
            .await
            .unwrap()
            .produce(records, Compression::NoCompression)
            .await
            .unwrap();
        self.produced += i64::try_from(values.len()).unwrap();
    }

    async fn sentinels(&mut self, batch: u8) -> Vec<String> {
        let mut paths = Vec::new();
        for partition in 0..PARTITIONS {
            let id = format!("sentinel-{batch}-{partition}");
            let at = format!("2026-11-2{batch}T00:0{partition}:00Z");
            self.produce(
                partition,
                &[record(
                    "PAYMENT",
                    &id,
                    "PAYMENT_REQUESTED",
                    "SUCCEEDED",
                    None,
                    &at,
                )],
            )
            .await;
            paths.push(format!("/flows/PAYMENT/{id}"));
        }
        paths
    }
}

fn record(
    flow_type: &str,
    flow_id: &str,
    step: &str,
    outcome: &str,
    reason: Option<&str>,
    at: &str,
) -> String {
    json!({
        "flowType": flow_type,
        "flowId": flow_id,
        "step": step,
        "service": "parity-service",
        "outcome": outcome,
        "reason": reason,
        "occurredAt": at,
        "membershipId": "12",
        "amount": 3000,
    })
    .to_string()
}

fn with(record: &str, change: impl FnOnce(&mut serde_json::Map<String, Value>)) -> String {
    let mut value: Value = serde_json::from_str(record).unwrap();
    change(value.as_object_mut().unwrap());
    value.to_string()
}

fn first_batch() -> Vec<(i32, Vec<String>)> {
    let long_reason = "r".repeat(500);
    let partition_0 = vec![
        "not json".to_owned(),
        String::new(),
        "{}".to_owned(),
        "null".to_owned(),
        with(
            &record(
                "RECHARGE",
                "r-1",
                "BANK_CHARGED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:01:00.030Z",
            ),
            |r| {
                r.insert("membershipId".into(), Value::Null);
            },
        ),
        record(
            "RECHARGE",
            "r-1",
            "RECHARGE_REQUESTED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:01:00.1234565Z",
        ),
        record(
            "RECHARGE",
            "r-1",
            "MEMBERSHIP_CHECKED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:01:00.010Z",
        ),
        record(
            "RECHARGE",
            "r-1",
            "BANK_ACCOUNT_CHECKED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:01:00.020Z",
        ),
        record(
            "RECHARGE",
            "r-1",
            "WALLET_INCREASED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:01:00.0400004Z",
        ),
        with(
            &record(
                "PAYMENT",
                "p-1",
                "PAYMENT_REQUESTED",
                "IN_PROGRESS",
                Some("waits"),
                "2026-11-20T00:04:00Z",
            ),
            |r| {
                r.insert("extra".into(), json!({"ignored": true}));
            },
        ),
        record(
            "RECHARGE",
            "r-x",
            "NO_SUCH_STEP",
            "SUCCEEDED",
            None,
            "2026-11-20T00:09:00Z",
        ),
        record(
            "PAYMENT",
            "x-1",
            "SENDER_DEBITED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:09:01Z",
        ),
        record(
            "PAYMENT",
            " ",
            "PAYMENT_REQUESTED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:09:02Z",
        ),
        record(
            "PAYMENT",
            &"i".repeat(256),
            "PAYMENT_REQUESTED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:09:03Z",
        ),
        record(
            "SETTLEMENT",
            &"f".repeat(250),
            "SETTLEMENT_STARTED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:09:04Z",
        ),
        record(
            "RECHARGE",
            "long-reason",
            "RECHARGE_REQUESTED",
            "FAILED",
            Some(&"r".repeat(501)),
            "2026-11-20T00:09:05Z",
        ),
        with(
            &record(
                "RECHARGE",
                "no-service",
                "RECHARGE_REQUESTED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:09:06Z",
            ),
            |r| {
                r.insert("service".into(), json!(" "));
            },
        ),
        with(
            &record(
                "RECHARGE",
                "no-outcome",
                "RECHARGE_REQUESTED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:09:07Z",
            ),
            |r| {
                r.remove("outcome");
            },
        ),
        with(
            &record(
                "RECHARGE",
                "no-time",
                "RECHARGE_REQUESTED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:09:08Z",
            ),
            |r| {
                r.insert("occurredAt".into(), Value::Null);
            },
        ),
        with(
            &record(
                "RECHARGE",
                "long-member",
                "RECHARGE_REQUESTED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:09:09Z",
            ),
            |r| {
                r.insert("membershipId".into(), json!("7".repeat(256)));
            },
        ),
    ];
    let partition_1 = vec![
        record(
            "RECHARGE",
            "r-2",
            "RECHARGE_REQUESTED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:02:00Z",
        ),
        record(
            "RECHARGE",
            "r-2",
            "MEMBERSHIP_CHECKED",
            "FAILED",
            Some("Kein Mitglied gefunden — no member"),
            "2026-11-20T00:02:00.5Z",
        ),
        record(
            "RECHARGE",
            "r-2",
            "MEMBERSHIP_CHECKED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:02:00.6Z",
        ),
        record(
            "RECHARGE",
            "r-2",
            "RECHARGE_FAILED",
            "FAILED",
            Some("membership-service did not confirm the member"),
            "2026-11-20T00:02:01Z",
        ),
        record(
            "RECHARGE",
            "r-2",
            "CHARGE_ROLLED_BACK",
            "SUCCEEDED",
            None,
            "2026-11-20T00:01:59Z",
        ),
        with(
            &record(
                "SETTLEMENT",
                "settlement Überweisung € 1",
                "SETTLEMENT_STARTED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:05:00Z",
            ),
            |r| {
                r.insert("membershipId".into(), Value::Null);
                r.insert("amount".into(), Value::Null);
            },
        ),
        with(
            &record(
                "SETTLEMENT",
                "settlement Überweisung € 1",
                "MERCHANT_PAID_OUT",
                "SUCCEEDED",
                None,
                "2026-11-20T00:05:00.000001Z",
            ),
            |r| {
                r.remove("membershipId");
                r.remove("amount");
            },
        ),
    ];
    let partition_2 = vec![
        record(
            "REMITTANCE",
            "m-1",
            "SENDER_DEBITED",
            "SUCCEEDED",
            None,
            "2026-11-20T09:03:00.25+09:00",
        ),
        record(
            "REMITTANCE",
            "m-1",
            "REMITTANCE_REQUESTED",
            "SUCCEEDED",
            None,
            "2026-11-20T09:03:00+09:00",
        ),
        record(
            "REMITTANCE",
            "m-1",
            "BANK_TRANSFERRED",
            "FAILED",
            Some("The bank refused the transfer"),
            "2026-11-20T00:03:00.5Z",
        ),
        record(
            "REMITTANCE",
            "m-1",
            "SENDER_REFUNDED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:03:01Z",
        ),
        with(
            &record(
                "PAYMENT",
                "p-2",
                "PAYMENT_REQUESTED",
                "FAILED",
                Some(&long_reason),
                "2026-11-20T00:06:00.100Z",
            ),
            |r| {
                r.insert("amount".into(), json!(-5));
            },
        ),
        record(
            "PAYMENT",
            "p-2",
            "PAYER_DEBITED",
            "SUCCEEDED",
            None,
            "2026-11-20T00:06:01Z",
        ),
    ];
    vec![(0, partition_0), (1, partition_1), (2, partition_2)]
}

fn second_batch() -> Vec<(i32, Vec<String>)> {
    vec![
        (
            0,
            vec![
                record(
                    "PAYMENT",
                    "p-1",
                    "PAYER_DEBITED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:04:30Z",
                ),
                record(
                    "RECHARGE",
                    "r-1",
                    "BANK_CHARGED",
                    "FAILED",
                    Some("a later copy"),
                    "2026-11-20T00:01:09Z",
                ),
                record(
                    "RECHARGE",
                    "r-3",
                    "RECHARGE_REQUESTED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:07:00Z",
                ),
            ],
        ),
        (
            1,
            vec![
                record(
                    "REMITTANCE",
                    "m-2",
                    "REMITTANCE_REQUESTED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:08:00Z",
                ),
                record(
                    "REMITTANCE",
                    "m-2",
                    "SENDER_DEBITED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:08:01Z",
                ),
            ],
        ),
    ]
}

fn third_batch() -> Vec<(i32, Vec<String>)> {
    vec![
        (
            1,
            vec![record(
                "REMITTANCE",
                "m-2",
                "RECEIVER_CREDITED",
                "SUCCEEDED",
                None,
                "2026-11-20T00:08:02Z",
            )],
        ),
        (
            2,
            vec![
                record(
                    "SETTLEMENT",
                    "s-2",
                    "SETTLEMENT_STARTED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:10:00Z",
                ),
                record(
                    "SETTLEMENT",
                    "s-2",
                    "MERCHANT_PAID_OUT",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:10:01Z",
                ),
                record(
                    "SETTLEMENT",
                    "s-2",
                    "PAYMENT_SETTLED",
                    "SUCCEEDED",
                    None,
                    "2026-11-20T00:10:02Z",
                ),
            ],
        ),
    ]
}

fn encoded(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || byte == b'-' {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn paths() -> Vec<String> {
    let mut paths: Vec<String> = [
        ("RECHARGE", "r-1"),
        ("RECHARGE", "r-2"),
        ("RECHARGE", "r-3"),
        ("REMITTANCE", "m-1"),
        ("REMITTANCE", "m-2"),
        ("PAYMENT", "p-1"),
        ("PAYMENT", "p-2"),
        ("SETTLEMENT", "settlement Überweisung € 1"),
        ("SETTLEMENT", "s-2"),
        ("RECHARGE", "r-x"),
        ("PAYMENT", "x-1"),
        ("PAYMENT", " "),
        ("PAYMENT", &"i".repeat(256)),
        ("SETTLEMENT", &"f".repeat(250)),
        ("RECHARGE", "long-reason"),
        ("RECHARGE", "no-service"),
        ("RECHARGE", "no-outcome"),
        ("RECHARGE", "no-time"),
        ("RECHARGE", "long-member"),
        ("REMITTANCE", "r-1"),
        ("recharge", "r-1"),
        ("NO_SUCH_TYPE", "r-1"),
    ]
    .iter()
    .map(|(flow_type, flow_id)| format!("/flows/{flow_type}/{}", encoded(flow_id)))
    .collect();
    paths.push("/flows".into());
    for flow_type in ["", "RECHARGE", "REMITTANCE", "PAYMENT", "SETTLEMENT"] {
        for status in ["", "IN_PROGRESS", "SUCCEEDED", "FAILED"] {
            let mut query = Vec::new();
            if !flow_type.is_empty() {
                query.push(format!("flowType={flow_type}"));
            }
            if !status.is_empty() {
                query.push(format!("status={status}"));
            }
            if !query.is_empty() {
                paths.push(format!("/flows?{}", query.join("&")));
            }
        }
    }
    paths.extend(
        [
            "/flows?status=",
            "/flows?flowType=",
            "/flows?status=LOST",
            "/flows?status=failed",
            "/flows?flowType=payment",
            "/flows?flowType=TRANSFER&status=LOST",
            "/flows?flowType=PAYMENT&flowType=PAYMENT",
            "/flows?status=FAILED&status=FAILED",
            "/flows?flowType=PAYMENT&unknown=1",
            "/flows?flowType=PAYMENT%20",
            "/flows?flowtype=TRANSFER",
            "/flows?flowType",
        ]
        .map(String::from),
    );
    paths
}

async fn answers(
    client: &reqwest::Client,
    base: &str,
    paths: &[String],
) -> Vec<(String, StatusCode, String)> {
    let mut answers = Vec::new();
    for path in paths {
        let response = client.get(format!("{base}{path}")).send().await.unwrap();
        let status = response.status();
        answers.push((path.clone(), status, response.text().await.unwrap()));
    }
    answers
}

fn without_timestamp(
    answers: Vec<(String, StatusCode, String)>,
) -> Vec<(String, StatusCode, Value)> {
    answers
        .into_iter()
        .map(|(path, status, body)| {
            let mut body: Value = serde_json::from_str(&body).unwrap_or(Value::String(body));
            if let Some(fields) = body.as_object_mut() {
                fields.remove("timestamp");
            }
            (path, status, body)
        })
        .collect()
}

const NO_ROUTE: [&str; 5] = [
    "/flows/RECHARGE",
    "/flows/RECHARGE/",
    "/flows/",
    "/flows/RECHARGE/r-1/steps",
    "/flow",
];

fn assert_same(rust: &[(String, StatusCode, String)], java: &[(String, StatusCode, String)]) {
    for (rust, java) in rust.iter().zip(java) {
        assert_eq!(rust, java, "{}", java.0);
    }
    assert_eq!(rust.len(), java.len());
}

async fn eventually_answers(client: &reqwest::Client, base: &str, paths: &[String]) {
    for _ in 0..1200 {
        let mut all = true;
        for path in paths {
            let found = client.get(format!("{base}{path}")).send().await;
            all &= found.is_ok_and(|found| found.status() == StatusCode::OK);
        }
        if all {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("{base} did not answer {paths:?} within 120 seconds");
}

async fn read_through(flows: &EventFlow, records: i64) {
    for _ in 0..1200 {
        let read = flows
            .rows("SELECT coalesce(sum(next_offset), 0)::bigint FROM kafka_consumer_offset")
            .await;
        if read == records {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("the consumer did not read {records} records within 120 seconds");
}

fn consume(flows: &EventFlow, kafka: &Kafka) -> Consumer {
    event_flow_service::consume(
        &kafka.from_host,
        flows.database.clone(),
        &Metrics::default(),
        flows.flows.clone(),
    )
}

async fn scalar_texts(flows: &EventFlow, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(flows.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn records_and_answers_like_the_java_service_takes_over_its_database_and_hands_both_databases_back()
 {
    let network = format!("event-flow-{}", Uuid::new_v4());
    let (kafka_name, java_first, rust_first) = (
        format!("kafka-{}", Uuid::new_v4()),
        format!("postgres-{}", Uuid::new_v4()),
        format!("postgres-{}", Uuid::new_v4()),
    );
    let (kafka, postgres_a, postgres_b) = tokio::join!(
        Kafka::start_in(Some((&network, &kafka_name))),
        Postgres::start_in(Some((&network, &java_first))),
        Postgres::start_in(Some((&network, &rust_first))),
    );
    let (postgres_a, postgres_b) = (postgres_a.beside_java(), postgres_b.beside_java());
    let inside = kafka.from_network.clone().unwrap();
    let client = reqwest::Client::new();
    let mut topic = Topic::create(&kafka.from_host).await;
    for (partition, values) in first_batch() {
        topic.produce(partition, &values).await;
    }
    let first_sentinels = topic.sentinels(1).await;
    let paths: Vec<String> = paths().into_iter().chain(first_sentinels.clone()).collect();

    let (java, rust_b) = tokio::join!(
        java_0_9_0(&network, &java_first, &inside),
        EventFlow::start_on(postgres_b)
    );
    let consumer_b = consume(&rust_b, &kafka);
    eventually_answers(&client, &java.url, &first_sentinels).await;
    read_through(&rust_b, topic.produced).await;
    let from_java = answers(&client, &java.url, &paths).await;
    assert_same(&answers(&client, &rust_b.service, &paths).await, &from_java);
    let no_route: Vec<String> = NO_ROUTE.map(String::from).to_vec();
    assert_eq!(
        without_timestamp(answers(&client, &rust_b.service, &no_route).await),
        without_timestamp(answers(&client, &java.url, &no_route).await)
    );
    drop(java.container);

    let rust_a = EventFlow::start_on(postgres_a).await;
    let steps_java_kept = rust_a.rows("SELECT count(*) FROM flow_step").await;
    let consumer_a = consume(&rust_a, &kafka);
    read_through(&rust_a, topic.produced).await;
    assert_same(&answers(&client, &rust_a.service, &paths).await, &from_java);
    assert_eq!(
        rust_a.rows("SELECT count(*) FROM flow_step").await,
        steps_java_kept
    );

    for (partition, values) in second_batch() {
        topic.produce(partition, &values).await;
    }
    read_through(&rust_a, topic.produced).await;
    consumer_a.stop();
    let consumer_a = consume(&rust_a, &kafka);
    for (partition, values) in third_batch() {
        topic.produce(partition, &values).await;
    }
    read_through(&rust_a, topic.produced).await;
    read_through(&rust_b, topic.produced).await;
    consumer_a.stop();
    consumer_b.stop();
    assert_same(
        &answers(&client, &rust_a.service, &paths).await,
        &answers(&client, &rust_b.service, &paths).await,
    );
    let steps_rust_kept = rust_a.rows("SELECT count(*) FROM flow_step").await;

    let java = java_0_9_0(&network, &java_first, &inside).await;
    let back_sentinels = topic.sentinels(2).await;
    eventually_answers(&client, &java.url, &back_sentinels).await;
    assert_eq!(
        rust_a.rows("SELECT count(*) FROM flow_step").await,
        steps_rust_kept + i64::from(PARTITIONS)
    );
    let paths_back: Vec<String> = paths.iter().cloned().chain(back_sentinels).collect();
    assert_same(
        &answers(&client, &rust_a.service, &paths_back).await,
        &answers(&client, &java.url, &paths_back).await,
    );
    drop(java.container);

    let java = java_0_9_0(&network, &rust_first, &inside).await;
    assert_eq!(
        scalar_texts(
            &rust_b,
            "SELECT version || ' ' || type FROM flyway_schema_history ORDER BY installed_rank"
        )
        .await[0],
        "1 BASELINE"
    );
    assert_same(
        &answers(&client, &rust_b.service, &paths).await,
        &answers(&client, &java.url, &paths).await,
    );
    drop(java.container);
    rust_b
        .database
        .migrate(event_flow_service::adapter::persistence::migrations())
        .await
        .unwrap();
    assert_eq!(
        scalar_texts(&rust_b, LEFT_OF_JAVA).await,
        Vec::<String>::new()
    );
    assert_eq!(
        scalar_texts(
            &rust_b,
            "SELECT DISTINCT consumer_group FROM kafka_consumer_offset"
        )
        .await,
        [GROUP]
    );
}
