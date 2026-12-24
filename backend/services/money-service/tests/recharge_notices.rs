mod support;

use jaypay_common::metrics::Metrics;
use std::{sync::Arc, time::Duration};

use money_service::adapter::{
    notices::{NOTICES, RechargeNotices, WORKERS_OF_THE_NOTICES},
    recharge::{TOPIC, WALLET_RECHARGED, WalletRecharged, key_of_the_notices},
};
use outlast::{
    events::{Expected, NewEvent, Recorded, Stream, append},
    projection::status,
    relay::{Outcome, Part, Relay, Runner, RunnerConfig, Undelivered},
};
use serde_json::{Value, json};
use support::{
    Money,
    kafka::{kafka, one_partition_topic, records},
    new_request_id,
};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};
use uuid::Uuid;

const KAFKA_ANSWERS_WITHIN: Duration = Duration::from_secs(30);
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(200);

struct Recharging {
    money: Money,
}

impl Recharging {
    async fn start() -> Self {
        Self {
            money: Money::start().await,
        }
    }

    async fn credit(&self, member: &str, amount: i64) -> String {
        let id = new_request_id();
        let request = self
            .money
            .client()
            .post(format!("{}/ledger/top-ups/{id}/credit", self.money.service))
            .header("x-jaypay-service", "wallet-service")
            .header("content-type", "application/json")
            .body(json!({"membershipId": member, "amount": amount}).to_string());
        let (status, body) = self.money.send(request).await;
        assert_eq!(status, reqwest::StatusCode::OK, "{body}");
        assert_eq!(body["status"], "SUCCEEDED", "{body}");
        id
    }

    async fn event_of(&self, request_id: &str) -> Uuid {
        sqlx::query_scalar(
            "SELECT event_id FROM outlast_event \
             WHERE event_type = 'wallet-charged-from-bank' AND payload->>'requestId' = $1",
        )
        .bind(request_id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    fn runners(&self, broker: &str) -> Vec<Runner<RechargeNotices>> {
        money_service::recharge_notices(
            self.money.database.pool().clone(),
            broker,
            &Metrics::default(),
        )
    }

    async fn read_to_the_end(&self, broker: &str) {
        let runners = self.runners(broker);
        let mut failed = Vec::new();
        let read = timeout(KAFKA_ANSWERS_WITHIN, async {
            for runner in &runners {
                loop {
                    match runner.run_once().await.unwrap() {
                        None => break,
                        Some(Outcome::Applied { .. }) => {}
                        Some(other) => {
                            failed.push(format!("{other:?}"));
                            sleep(ASK_AGAIN_AFTER).await;
                        }
                    }
                }
                runner.release().await.unwrap();
            }
        })
        .await;
        read.unwrap_or_else(|_| {
            panic!("Kafka did not take the notices within {KAFKA_ANSWERS_WITHIN:?}: {failed:?}")
        });
    }
}

async fn told_on(broker: &str) -> Vec<Value> {
    records(broker, TOPIC)
        .await
        .iter()
        .map(|record| serde_json::from_slice(record.value.as_deref().unwrap()).unwrap())
        .collect()
}

fn once_each(told: Vec<Value>) -> Vec<Value> {
    let mut first: Vec<Value> = Vec::new();
    for notice in told {
        match first
            .iter()
            .find(|seen| seen["messageId"] == notice["messageId"])
        {
            Some(seen) => assert_eq!(*seen, notice, "a repeat differs from its first notice"),
            None => first.push(notice),
        }
    }
    first
}

async fn told_once_each(broker: &str) -> Vec<Value> {
    once_each(told_on(broker).await)
}

fn part_of(member: &str) -> Part {
    Part::every(WORKERS_OF_THE_NOTICES.len() as u32)
        .into_iter()
        .find(|part| part.holds(&Stream::new("wallet", member)))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credited_recharge_is_told_on_kafka_from_its_event_keyed_by_its_member_with_the_id_of_the_event()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    let id = recharging.credit(&member, 700).await;
    let event = recharging.event_of(&id).await;

    recharging.read_to_the_end(&broker).await;
    recharging.read_to_the_end(&broker).await;

    let in_the_outbox: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outlast_outbox WHERE kind = 'wallet-recharged'")
            .fetch_one(recharging.money.database.pool())
            .await
            .unwrap();
    assert_eq!(in_the_outbox, 0);
    let records = records(&broker, TOPIC).await;
    assert!(
        records
            .iter()
            .all(|record| record.key.as_deref() == Some(member.as_bytes()))
    );
    let told = once_each(
        records
            .iter()
            .map(|record| serde_json::from_slice(record.value.as_deref().unwrap()).unwrap())
            .collect(),
    );
    assert_eq!(told.len(), 1, "{told:?}");
    let value = &told[0];
    assert_eq!(value["rechargingRequestId"], id.as_str());
    assert_eq!(value["membershipId"], member.as_str());
    assert_eq!(value["amount"], 700);
    assert!(value["rechargedAt"].is_string(), "{value}");
    assert_eq!(value["messageId"], event.to_string());
    assert_eq!(value.as_object().unwrap().len(), 5, "{value}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_recharges_of_many_members_are_each_told_once_and_those_of_one_member_in_their_order() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let mut credited = Vec::new();
    let mut members = Vec::new();
    for _ in 0..8 {
        members.push(recharging.money.member_with_balance(0).await);
    }
    for amount in [100, 200, 300] {
        for member in &members {
            credited.push((member.clone(), recharging.credit(member, amount).await));
        }
        recharging.read_to_the_end(&broker).await;
    }

    let told = told_once_each(&broker).await;

    assert_eq!(told.len(), credited.len(), "{told:?}");
    for member in &members {
        let of_member = |pairs: Vec<(String, String)>| -> Vec<String> {
            pairs
                .into_iter()
                .filter(|(of, _)| of == member)
                .map(|(_, id)| id)
                .collect()
        };
        let told_of_member = of_member(
            told.iter()
                .map(|notice| {
                    (
                        notice["membershipId"].as_str().unwrap().to_owned(),
                        notice["rechargingRequestId"].as_str().unwrap().to_owned(),
                    )
                })
                .collect(),
        );
        assert_eq!(told_of_member, of_member(credited.clone()));
    }
    let parts_used = members
        .iter()
        .map(|member| part_of(member))
        .collect::<std::collections::HashSet<_>>();
    assert!(parts_used.len() > 1, "{parts_used:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_the_release_before_wrote_is_not_told_from_the_events() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    let mut transaction = recharging.money.database.pool().begin().await.unwrap();
    append(
        &mut transaction,
        &Stream::new("wallet", member.clone()),
        Expected::Any,
        &[NewEvent::new(
            "wallet-charged-from-bank",
            &json!({"requestId": new_request_id(), "amount": 500}),
        )
        .unwrap()],
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    let id = recharging.credit(&member, 700).await;

    recharging.read_to_the_end(&broker).await;

    let told = told_once_each(&broker).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["rechargingRequestId"], id.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_waits_at_its_event_while_kafka_is_unreachable_and_is_told_once_it_is_back() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    let id = recharging.credit(&member, 700).await;
    let event = recharging.event_of(&id).await;
    let part = part_of(&member);
    let name = part.name_of(NOTICES);
    let pool = recharging.money.database.pool().clone();

    let unreachable = Runner::of_part(
        pool.clone(),
        NOTICES,
        part,
        RechargeNotices::new("127.0.0.1:9", &Metrics::default()),
        RunnerConfig::default(),
    );
    let stopped = timeout(KAFKA_ANSWERS_WITHIN, unreachable.run_once())
        .await
        .unwrap()
        .unwrap();
    let waiting = status(&pool, &name).await.unwrap().unwrap();
    unreachable.release().await.unwrap();
    recharging.read_to_the_end(&broker).await;

    assert!(
        matches!(stopped, Some(Outcome::Stopped { .. })),
        "{stopped:?}"
    );
    assert_eq!(waiting.applied, 0);
    assert_eq!(waiting.failures, 1);
    assert!(waiting.failed_event.is_some());
    assert!(waiting.lag_events > 0);
    let after = status(&pool, &name).await.unwrap().unwrap();
    assert_eq!(after.failed_event, None);
    assert!(after.caught_up());
    let told = told_once_each(&broker).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["messageId"], event.to_string());
}

struct StopsAfterKafkaHasThem {
    notices: RechargeNotices,
    on_kafka: Arc<Notify>,
    held: Arc<Notify>,
}

impl Relay for StopsAfterKafkaHasThem {
    async fn deliver(&self, events: &[Recorded]) -> Result<(), Undelivered> {
        while self.notices.deliver(events).await.is_err() {
            sleep(ASK_AGAIN_AFTER).await;
        }
        self.on_kafka.notify_one();
        self.held.notified().await;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_stopped_while_it_held_a_part_is_taken_over_and_no_notice_is_lost_or_out_of_order()
 {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    let first = recharging.credit(&member, 100).await;
    let second = recharging.credit(&member, 200).await;
    let part = part_of(&member);
    let on_kafka = Arc::new(Notify::new());
    let held = Arc::new(Notify::new());
    let stopping = Runner::of_part(
        recharging.money.database.pool().clone(),
        NOTICES,
        part,
        StopsAfterKafkaHasThem {
            notices: RechargeNotices::new(&broker, &Metrics::default()),
            on_kafka: on_kafka.clone(),
            held: held.clone(),
        },
        a_lease_of(Duration::from_millis(300)),
    );

    let (stopped, third) = tokio::join!(stopping.run_once(), async {
        timeout(KAFKA_ANSWERS_WITHIN, on_kafka.notified())
            .await
            .expect("Kafka did not take the notices of the process that stops");
        let third = recharging.credit(&member, 300).await;
        let name = part.name_of(NOTICES);
        timeout(KAFKA_ANSWERS_WITHIN, async {
            while status(recharging.money.database.pool(), &name)
                .await
                .unwrap()
                .unwrap()
                .held
            {
                sleep(ASK_AGAIN_AFTER).await;
            }
        })
        .await
        .expect("the stopped runner still holds the part");
        recharging.read_to_the_end(&broker).await;
        held.notify_one();
        third
    });

    assert_eq!(stopped.unwrap(), Some(Outcome::Fenced));
    let told = told_on(&broker).await;
    let of = |notices: &[Value]| -> Vec<String> {
        notices
            .iter()
            .map(|notice| notice["rechargingRequestId"].as_str().unwrap().to_owned())
            .collect()
    };
    let sent = of(&told);
    assert_eq!(
        of(&once_each(told.clone())),
        [first.clone(), second.clone(), third]
    );
    assert!(
        sent.iter().filter(|id| **id == first).count() >= 2
            && sent.iter().filter(|id| **id == second).count() >= 2,
        "the process that took the part over did not send again what the stopped one held: {sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_that_kafka_is_slow_to_take_holds_no_connection_of_the_database() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    recharging.credit(&member, 100).await;
    let options = recharging.money.database.pool().connect_options();
    let only_connection = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(2))
        .connect_with((*options).clone())
        .await
        .unwrap();
    let on_kafka = Arc::new(Notify::new());
    let held = Arc::new(Notify::new());
    let slow = Runner::of_part(
        only_connection.clone(),
        NOTICES,
        part_of(&member),
        StopsAfterKafkaHasThem {
            notices: RechargeNotices::new(&broker, &Metrics::default()),
            on_kafka: on_kafka.clone(),
            held: held.clone(),
        },
        RunnerConfig::default(),
    );

    let (told, free) = tokio::join!(slow.run_once(), async {
        timeout(KAFKA_ANSWERS_WITHIN, on_kafka.notified())
            .await
            .expect("Kafka did not take the notice");
        let free = sqlx::query("SELECT 1").execute(&only_connection).await;
        held.notify_one();
        free
    });

    assert!(
        free.is_ok(),
        "the only connection was held while the notice waited: {free:?}"
    );
    let told = told.unwrap();
    assert!(matches!(told, Some(Outcome::Applied { .. })), "{told:?}");
    assert_eq!(told_once_each(&broker).await.len(), 1);
}

async fn credited_by_the_release_before(
    recharging: &Recharging,
    member: &str,
    amount: i64,
) -> String {
    let id = new_request_id();
    let mut transaction = recharging.money.database.pool().begin().await.unwrap();
    append(
        &mut transaction,
        &Stream::new("wallet", member),
        Expected::Any,
        &[NewEvent::new(
            "wallet-charged-from-bank",
            &json!({"requestId": id, "amount": amount}),
        )
        .unwrap()],
    )
    .await
    .unwrap();
    outlast::outbox::publish(
        &mut *transaction,
        &key_of_the_notices(member),
        WALLET_RECHARGED,
        &WalletRecharged {
            recharging_request_id: id.clone(),
            membership_id: member.to_owned(),
            amount,
            recharged_at: "2026-12-10T00:00:00.000Z".to_owned(),
            message_id: None,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn recharges_credited_by_the_release_before_and_by_this_one_in_turn_are_each_told_once() {
    let (_kafka, broker) = kafka().await;
    one_partition_topic(&broker, TOPIC).await;
    let recharging = Recharging::start().await;
    let member = recharging.money.member_with_balance(0).await;
    let mut credited = Vec::new();
    for amount in [100, 200] {
        credited.push(credited_by_the_release_before(&recharging, &member, amount).await);
        credited.push(recharging.credit(&member, amount + 50).await);
    }
    recharging.money.new_steps_are_due().await;

    let relay = money_service::wallet_recharges(
        recharging.money.database.pool().clone(),
        &broker,
        &Metrics::default(),
    );
    timeout(KAFKA_ANSWERS_WITHIN, async {
        let mut sent = 0;
        while sent < 2 {
            match relay.run_once().await.unwrap() {
                Some(outlast::outbox::Outcome::Delivered(_)) => sent += 1,
                _ => sleep(ASK_AGAIN_AFTER).await,
            }
        }
    })
    .await
    .expect("Kafka did not take the notices of the release before");
    recharging.read_to_the_end(&broker).await;

    let mut told: Vec<String> = told_once_each(&broker)
        .await
        .iter()
        .map(|notice| notice["rechargingRequestId"].as_str().unwrap().to_owned())
        .collect();
    told.sort();
    credited.sort();
    assert_eq!(told, credited);
}

fn a_lease_of(lease: Duration) -> RunnerConfig {
    let mut config = RunnerConfig::default();
    config.lease = lease;
    config
}
