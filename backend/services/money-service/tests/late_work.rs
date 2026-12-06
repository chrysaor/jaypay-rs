mod support;

use durably_deadline::Outcome;
use jaypay_common::metrics::Metrics;
use money_service::adapter::metrics::GaveUpGauges;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, Process, TEST_TIMEOUT, banking::Banking, change_body, new_request_id};

const MORE_ATTEMPTS_THAN_A_WORKER_GIVES_BY_DEFAULT: u32 = 7;

struct Stack {
    money: Money,
    process: Process,
    member: String,
    id: String,
}

impl Stack {
    async fn start() -> Self {
        let banking = Banking::default();
        let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
        let process = money.process().await;
        let member = money.member_with_balance(0).await;
        Self {
            money,
            process,
            member,
            id: new_request_id(),
        }
    }

    async fn recharge(&self) {
        let (status, body) = self
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&self.id, &self.member, "700"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.money.settle(&self.process).await;
    }

    async fn two_minutes_pass(&self) {
        self.money
            .execute(
                "UPDATE durably_outbox SET published_at = published_at - interval '2 minutes'; \
                 UPDATE durably_deadline SET due_at = due_at - interval '2 minutes', \
                 first_due_at = first_due_at - interval '2 minutes'",
            )
            .await;
    }

    async fn late_work(&self) -> (Vec<Value>, Vec<Value>) {
        let (status, body) = self.money.get("/money/late-work").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (
            body["deadlines"].as_array().unwrap().clone(),
            body["messages"].as_array().unwrap().clone(),
        )
    }

    fn gauges(&self) -> (Metrics, GaveUpGauges) {
        let metrics = Metrics::default();
        let gauges = GaveUpGauges::new(&metrics);
        (metrics, gauges)
    }
}

fn value(text: &str, series: &str) -> f64 {
    text.lines()
        .find_map(|line| line.strip_prefix(series)?.trim().parse().ok())
        .unwrap_or_else(|| panic!("{series} in {text}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_of_a_top_up_that_keeps_failing_is_never_marked_failed_and_is_listed_with_its_error()
 {
    let stack = Stack::start().await;
    stack
        .money
        .execute(
            "INSERT INTO durably_deadline (id, kind, payload, due_at, first_due_at) \
             VALUES (gen_random_uuid(), 'durably-saga:recharge', '{\"not\": \"a request id\"}', \
                     now() - interval '5 minutes', now() - interval '5 minutes')",
        )
        .await;

    for attempt in 1..=MORE_ATTEMPTS_THAN_A_WORKER_GIVES_BY_DEFAULT {
        let outcome = stack.process.deadlines.run_once().await.unwrap();
        assert!(
            matches!(outcome, Some(Outcome::Retrying { attempt: failed, .. }) if failed == attempt),
            "{outcome:?}"
        );
        stack
            .money
            .execute("UPDATE durably_deadline SET due_at = now() - interval '1 second'")
            .await;
    }
    let (deadlines, messages) = stack.late_work().await;
    let (metrics, gauges) = stack.gauges();
    gauges.read(stack.money.database.pool()).await.unwrap();
    let text = metrics.encode();

    assert_eq!(messages, Vec::<Value>::new());
    assert_eq!(deadlines.len(), 1, "{deadlines:?}");
    let deadline = &deadlines[0];
    assert_eq!(deadline["requestId"], Value::Null, "{deadline}");
    assert_eq!(deadline["kind"], "durably-saga:recharge", "{deadline}");
    assert_eq!(
        deadline["attempts"], MORE_ATTEMPTS_THAN_A_WORKER_GIVES_BY_DEFAULT,
        "{deadline}"
    );
    assert_eq!(deadline["failed"], false, "{deadline}");
    assert!(
        deadline["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "{deadline}"
    );
    assert!(deadline["deadlineId"].as_str().is_some(), "{deadline}");
    assert!(deadline["dueAt"].as_str().is_some(), "{deadline}");
    let age = deadline["ageSeconds"].as_u64().unwrap();
    assert!((300..400).contains(&age), "{deadline}");
    assert_eq!(value(&text, "jaypay_deadlines_failed "), 0.0);
    let overdue = value(&text, "jaypay_deadline_oldest_overdue_seconds ");
    assert!((300.0..400.0).contains(&overdue), "{overdue}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_whose_call_is_not_answered_and_whose_deadline_did_not_run_is_listed_by_its_request_id()
 {
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    let in_time = stack.late_work().await;

    stack.two_minutes_pass().await;
    let (deadlines, messages) = stack.late_work().await;

    assert_eq!(in_time, (Vec::new(), Vec::new()));
    assert_eq!(deadlines.len(), 1, "{deadlines:?}");
    let deadline = &deadlines[0];
    assert_eq!(deadline["requestId"], json!(stack.id), "{deadline}");
    assert_eq!(deadline["attempts"], 0, "{deadline}");
    assert_eq!(deadline["lastError"], Value::Null, "{deadline}");
    assert_eq!(deadline["failed"], false, "{deadline}");
    let age = deadline["ageSeconds"].as_u64().unwrap();
    assert!((60..120).contains(&age), "{deadline}");
    assert_eq!(messages.len(), 1, "{messages:?}");
    let message = &messages[0];
    assert_eq!(message["requestId"], json!(stack.id), "{message}");
    assert_eq!(message["kind"], "check-membership", "{message}");
    assert_eq!(message["attempts"], 1, "{message}");
    assert!(
        message["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "{message}"
    );
    assert!(message["messageId"].as_str().is_some(), "{message}");
    assert!(message["publishedAt"].as_str().is_some(), "{message}");
    let age = message["ageSeconds"].as_u64().unwrap();
    assert!((120..180).contains(&age), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credited_top_up_that_kafka_did_not_take_is_listed_by_its_request_id() {
    let stack = Stack::start().await;
    stack.recharge().await;
    assert_eq!(stack.money.balance_of(&stack.member).await, 700);

    stack.two_minutes_pass().await;
    let (deadlines, messages) = stack.late_work().await;

    assert_eq!(deadlines, Vec::<Value>::new());
    assert_eq!(messages.len(), 1, "{messages:?}");
    let message = &messages[0];
    assert_eq!(message["requestId"], json!(stack.id), "{message}");
    assert_eq!(message["kind"], "wallet-recharged", "{message}");
    assert_eq!(message["attempts"], 0, "{message}");
    assert_eq!(message["lastError"], Value::Null, "{message}");
}
