mod support;

use jaypay_common::consumer::Consumer;
use jaypay_common::metrics::Metrics;
use rskafka::{
    client::{
        Client, ClientBuilder,
        partition::{Compression, UnknownTopicHandling},
    },
    record::Record,
};
use serde_json::{Value, json};
use support::{EventFlow, Kafka, Postgres, TOPIC};

const WRITTEN: &str = include_str!("fixtures/answers.json");
const PARTITIONS: i32 = 3;
const A_TIME: &str = "{time}";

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

const NO_ROUTE: [&str; 5] = [
    "/flows/RECHARGE",
    "/flows/RECHARGE/",
    "/flows/",
    "/flows/RECHARGE/r-1/steps",
    "/flow",
];

async fn read_through(kafka: &Kafka, group: &'static str, records: i64) {
    support::group::read_through(&kafka.from_host, group, TOPIC, records).await;
}

const GROUP_A: &str = "event-flow-rust-a";
const GROUP_B: &str = "event-flow-rust-b";

fn consume(flows: &EventFlow, kafka: &Kafka, group: &'static str) -> Consumer {
    jaypay_common::flow::consume_steps(
        group,
        &kafka.from_host,
        flows.database.clone(),
        &Metrics::default(),
        event_flow_service::adapter::kafka::FlowStepRecords::new(flows.flows.clone()),
    )
}

async fn answers(client: &reqwest::Client, base: &str, paths: &[String]) -> Value {
    let mut answers = Vec::new();
    for path in paths {
        let response = client.get(format!("{base}{path}")).send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        let mut body = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
        if let Some(time) = body
            .as_object_mut()
            .and_then(|fields| fields.get_mut("timestamp"))
        {
            *time = Value::String(A_TIME.into());
        }
        answers.push(json!({ "ask": format!("GET {path}"), "status": status, "body": body }));
    }
    Value::Array(answers)
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_with_their_own_databases_answer_every_read_as_written_after_the_same_records()
 {
    let (kafka, postgres_a, postgres_b) =
        tokio::join!(Kafka::start(), Postgres::start(), Postgres::start());
    let client = reqwest::Client::new();
    let mut topic = Topic::create(&kafka.from_host).await;
    for (partition, values) in first_batch() {
        topic.produce(partition, &values).await;
    }
    let paths: Vec<String> = paths()
        .into_iter()
        .chain(NO_ROUTE.map(String::from))
        .collect();
    let (flows_a, flows_b) = tokio::join!(
        EventFlow::start_on(postgres_a),
        EventFlow::start_on(postgres_b)
    );
    let consumer_a = consume(&flows_a, &kafka, GROUP_A);
    read_through(&kafka, GROUP_A, topic.produced).await;
    let after_the_first = answers(&client, &flows_a.service, &paths).await;

    for (partition, values) in second_batch() {
        topic.produce(partition, &values).await;
    }
    read_through(&kafka, GROUP_A, topic.produced).await;
    consumer_a.stop();
    let consumer_a = consume(&flows_a, &kafka, GROUP_A);
    for (partition, values) in third_batch() {
        topic.produce(partition, &values).await;
    }
    let consumer_b = consume(&flows_b, &kafka, GROUP_B);
    read_through(&kafka, GROUP_A, topic.produced).await;
    read_through(&kafka, GROUP_B, topic.produced).await;
    consumer_a.stop();
    consumer_b.stop();
    let after_all = answers(&client, &flows_a.service, &paths).await;
    assert_eq!(answers(&client, &flows_b.service, &paths).await, after_all);
    let answers = json!({ "afterTheFirstRecords": after_the_first, "afterAllRecords": after_all });

    if let Ok(path) = std::env::var("WRITE_ANSWERS") {
        std::fs::write(path, serde_json::to_string_pretty(&answers).unwrap() + "\n").unwrap();
        return;
    }
    let written: Value = serde_json::from_str(WRITTEN).unwrap();
    for part in ["afterTheFirstRecords", "afterAllRecords"] {
        let (answers, written) = (
            answers[part].as_array().unwrap(),
            written[part].as_array().unwrap(),
        );
        for (answer, written) in answers.iter().zip(written) {
            assert_eq!(answer, written, "{part}");
        }
        assert_eq!(answers.len(), written.len(), "{part}");
    }
}
