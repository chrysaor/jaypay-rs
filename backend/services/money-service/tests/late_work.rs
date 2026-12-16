mod support;

use jaypay_common::metrics::Metrics;
use money_service::adapter::metrics::GaveUpGauges;
use outlast::deadline::Outcome;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT,
    banking::{Banking, Charge},
    change_body, new_request_id,
};

const STAFF: &str = "operator-kim";
const REASON: &str = "The cause is gone";

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct Action {
    request_id: String,
    action: String,
    outcome: String,
    reason: String,
    staff: String,
    reason_code: String,
    reference: Option<String>,
    subject: Option<String>,
}

struct Stack {
    money: Money,
    banking: Banking,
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
            banking,
            process,
            member,
            id: new_request_id(),
        }
    }

    async fn with_a_failed_deadline() -> Self {
        let stack = Self::start().await;
        stack.money.members.unanswered(&stack.member);
        stack.recharge().await;
        stack.the_books_refuse_every_change().await;
        for _ in 0..stack.money.settings.deadline_attempts {
            stack.the_deadline_is_due().await;
            stack.process.deadlines.run_once().await.unwrap();
        }
        stack.two_minutes_pass().await;
        stack
    }

    async fn the_books_refuse_every_change(&self) {
        self.money
            .execute(
                "CREATE FUNCTION books_are_closed() RETURNS trigger LANGUAGE plpgsql AS \
                 $$ BEGIN RAISE EXCEPTION 'the books are closed'; END $$; \
                 CREATE TRIGGER books_are_closed BEFORE UPDATE ON wallet_change \
                 FOR EACH ROW EXECUTE FUNCTION books_are_closed()",
            )
            .await;
    }

    async fn the_books_take_changes_again(&self) {
        self.money
            .execute("DROP TRIGGER books_are_closed ON wallet_change")
            .await;
    }

    async fn the_deadline_is_due(&self) {
        self.money
            .execute(
                "UPDATE outlast_deadline SET due_at = now() - interval '1 second' \
                 WHERE failed_at IS NULL",
            )
            .await;
    }

    async fn failed_deadline(&self) -> String {
        let (deadlines, _) = self.late_work().await;
        assert_eq!(deadlines.len(), 1, "{deadlines:?}");
        assert_eq!(deadlines[0]["failed"], true, "{deadlines:?}");
        deadlines[0]["deadlineId"].as_str().unwrap().to_owned()
    }

    async fn waiting_message(&self) -> String {
        let (_, messages) = self.late_work().await;
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages[0]["messageId"].as_str().unwrap().to_owned()
    }

    async fn waiting_message_of(&self, kind: &str) -> String {
        let (_, messages) = self.late_work().await;
        let message = messages.iter().find(|message| message["kind"] == kind);
        message.unwrap_or_else(|| panic!("{kind} in {messages:?}"))["messageId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self.money.get("/money/reviews").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_array().unwrap().clone()
    }

    async fn act(&self, path: &str, staff: Option<&str>) -> (StatusCode, Value) {
        self.send(
            path,
            staff,
            json!({"reasonCode": "SYSTEM_FAULT", "reason": REASON, "reference": " CASE-7 "}),
        )
        .await
    }

    async fn send(&self, path: &str, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut request = self
            .money
            .client()
            .post(format!("{}{path}", self.money.service))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&self.id)
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn actions(&self) -> Vec<Action> {
        sqlx::query_as(
            "SELECT request_id, action, outcome, reason, staff, reason_code, reference, subject \
             FROM review_action ORDER BY action_id",
        )
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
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
        if self.money.balance_of(&self.member).await == 700 {
            self.money
                .tell_as_the_release_before_did(&self.id, &self.member, 700)
                .await;
        }
    }

    async fn two_minutes_pass(&self) {
        self.money
            .execute(
                "UPDATE outlast_outbox SET published_at = published_at - interval '2 minutes'; \
                 UPDATE outlast_deadline SET due_at = due_at - interval '2 minutes', \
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
async fn a_deadline_of_a_top_up_that_keeps_failing_is_failed_after_its_attempts_and_the_top_up_needs_review()
 {
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    stack.the_books_refuse_every_change().await;
    let attempts = stack.money.settings.deadline_attempts;

    let mut outcomes = Vec::new();
    for _ in 0..attempts {
        stack.the_deadline_is_due().await;
        outcomes.push(stack.process.deadlines.run_once().await.unwrap());
    }
    stack.the_deadline_is_due().await;
    let after_the_last = stack.process.deadlines.run_once().await.unwrap();
    let (deadlines, _) = stack.late_work().await;
    let reviews = stack.reviews().await;
    let (metrics, gauges) = stack.gauges();
    gauges.read(stack.money.database.pool()).await.unwrap();
    let text = metrics.encode();

    assert_eq!(attempts, 10);
    let (last, retried) = outcomes.split_last().unwrap();
    assert!(
        retried
            .iter()
            .all(|outcome| matches!(outcome, Some(Outcome::Retrying { .. }))),
        "{retried:?}"
    );
    assert!(matches!(last, Some(Outcome::Failed(_))), "{last:?}");
    assert_eq!(after_the_last, None);
    assert_eq!(deadlines.len(), 1, "{deadlines:?}");
    let deadline = &deadlines[0];
    assert_eq!(deadline["requestId"], json!(stack.id), "{deadline}");
    assert_eq!(deadline["kind"], "durably-saga:recharge", "{deadline}");
    assert_eq!(deadline["attempts"], attempts, "{deadline}");
    assert_eq!(deadline["failed"], true, "{deadline}");
    assert_eq!(value(&text, "jaypay_deadlines_failed "), 1.0);
    assert_eq!(reviews.len(), 1, "{reviews:?}");
    let review = &reviews[0];
    assert_eq!(review["requestId"], json!(stack.id), "{review}");
    assert_eq!(review["membershipId"], json!(stack.member), "{review}");
    assert_eq!(review["amount"], 700, "{review}");
    assert_eq!(review["state"], "DEADLINE_FAILED", "{review}");
    assert_eq!(review["deadlineId"], deadline["deadlineId"], "{review}");
    assert_eq!(review["attempts"], attempts, "{review}");
    assert_eq!(review["lastError"], deadline["lastError"], "{review}");
    assert!(
        review["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "{review}"
    );
    assert!(review["reviewNeededAt"].as_str().is_some(), "{review}");
    assert_eq!(stack.status().await, "PENDING");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_deadline_that_is_run_again_ends_its_top_up_and_the_action_is_recorded() {
    let stack = Stack::with_a_failed_deadline().await;
    let deadline = stack.failed_deadline().await;
    let run_again = format!("/money/late-work/deadlines/{deadline}/run-again");
    stack.the_books_take_changes_again().await;

    let (status, body) = stack.act(&run_again, Some(STAFF)).await;
    let listed_as_failed = stack.late_work().await.0[0]["failed"].clone();
    let reviews_before_it_ran = stack.reviews().await;
    let ran = stack.process.deadlines.run_once().await.unwrap();
    let (a_second_time, refusal) = stack.act(&run_again, Some(STAFF)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"deadlineId": deadline, "requestId": stack.id, "outcome": "SCHEDULED"})
    );
    assert_eq!(listed_as_failed, false);
    assert_eq!(reviews_before_it_ran, Vec::<Value>::new());
    assert!(matches!(ran, Some(Outcome::Completed(_))), "{ran:?}");
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.late_work().await.0, Vec::<Value>::new());
    assert_eq!(a_second_time, StatusCode::CONFLICT, "{refusal}");
    assert_eq!(refusal["error"], "DEADLINE_NOT_FAILED", "{refusal}");
    assert_eq!(
        stack.actions().await,
        vec![Action {
            request_id: stack.id.clone(),
            action: "RUN_DEADLINE_AGAIN".to_owned(),
            outcome: "SCHEDULED".to_owned(),
            reason: REASON.to_owned(),
            staff: STAFF.to_owned(),
            reason_code: "SYSTEM_FAULT".to_owned(),
            reference: Some("CASE-7".to_owned()),
            subject: Some(format!("deadline {deadline}")),
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn running_a_deadline_again_is_refused_when_it_did_not_fail_or_nobody_is_named() {
    let stack = Stack::with_a_failed_deadline().await;
    let failed = stack.failed_deadline().await;
    let other = Stack::start().await;
    other.money.members.unanswered(&other.member);
    other.recharge().await;
    other.two_minutes_pass().await;
    let late = other.late_work().await.0[0]["deadlineId"]
        .as_str()
        .unwrap()
        .to_owned();
    stack
        .money
        .execute(
            "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at, failed_at) \
             VALUES ('5f0f3f2e-1d55-4f0a-9d0b-0a4e3c1f7b01', 'durably-saga:recharge', \
             '{\"not\": \"a request id\"}', now(), now(), now())",
        )
        .await;

    let nobody = stack
        .act(
            &format!("/money/late-work/deadlines/{failed}/run-again"),
            None,
        )
        .await;
    let no_reason = stack
        .send(
            &format!("/money/late-work/deadlines/{failed}/run-again"),
            Some(STAFF),
            json!({"reasonCode": "SYSTEM_FAULT", "reason": " "}),
        )
        .await;
    let not_failed = other
        .act(
            &format!("/money/late-work/deadlines/{late}/run-again"),
            Some(STAFF),
        )
        .await;
    let unknown = stack
        .act(
            &format!(
                "/money/late-work/deadlines/{}/run-again",
                uuid::Uuid::new_v4()
            ),
            Some(STAFF),
        )
        .await;
    let no_id = stack
        .act(
            "/money/late-work/deadlines/not-an-id/run-again",
            Some(STAFF),
        )
        .await;
    let of_no_top_up = stack
        .act(
            "/money/late-work/deadlines/5f0f3f2e-1d55-4f0a-9d0b-0a4e3c1f7b01/run-again",
            Some(STAFF),
        )
        .await;

    assert_eq!(nobody.0, StatusCode::FORBIDDEN, "{}", nobody.1);
    assert_eq!(nobody.1["error"], "STAFF_NOT_NAMED");
    assert_eq!(no_reason.0, StatusCode::BAD_REQUEST, "{}", no_reason.1);
    assert_eq!(no_reason.1["error"], "REVIEW_REASON_REQUIRED");
    for refused in [&not_failed, &unknown, &no_id] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], "DEADLINE_NOT_FAILED", "{}", refused.1);
    }
    assert_eq!(of_no_top_up.0, StatusCode::CONFLICT, "{}", of_no_top_up.1);
    assert_eq!(of_no_top_up.1["error"], "DEADLINE_NAMES_NO_TOP_UP");
    assert_eq!(stack.late_work().await.0[0]["failed"], true);
    assert_eq!(stack.actions().await, Vec::new());
    assert_eq!(other.actions().await, Vec::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_call_is_never_sent_again_and_the_deadline_fails_its_top_up() {
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    stack.two_minutes_pass().await;
    let message = stack.waiting_message().await;
    let cancel = format!("/money/late-work/messages/{message}/cancel");
    let asked = stack.money.members.asked(&stack.member);

    let (status, body) = stack.act(&cancel, Some(STAFF)).await;
    let (a_second_time, refusal) = stack.act(&cancel, Some(STAFF)).await;
    stack.money.settle(&stack.process).await;
    let ran = stack.process.deadlines.run_once().await.unwrap();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"messageId": message, "requestId": stack.id, "outcome": "CANCELLED"})
    );
    assert_eq!(a_second_time, StatusCode::CONFLICT, "{refusal}");
    assert_eq!(refusal["error"], "MESSAGE_NOT_WAITING", "{refusal}");
    assert_eq!(stack.money.members.asked(&stack.member), asked);
    assert!(matches!(ran, Some(Outcome::Completed(_))), "{ran:?}");
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.late_work().await, (Vec::new(), Vec::new()));
    assert_eq!(
        stack.actions().await,
        vec![Action {
            request_id: stack.id.clone(),
            action: "CANCEL_MESSAGE".to_owned(),
            outcome: "CANCELLED".to_owned(),
            reason: REASON.to_owned(),
            staff: STAFF.to_owned(),
            reason_code: "SYSTEM_FAULT".to_owned(),
            reference: Some("CASE-7".to_owned()),
            subject: Some(format!("message {message} check-membership")),
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_charge_lets_the_rollback_behind_it_go_to_the_bank() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unanswered);
    stack.recharge().await;
    stack.the_deadline_is_due().await;
    let timed_out = stack.process.deadlines.run_once().await.unwrap();
    stack.money.settle(&stack.process).await;
    let held_back = stack.banking.rollbacks_of(&stack.id);
    stack.two_minutes_pass().await;
    let message = stack.waiting_message_of("request-firm-banking").await;

    let (status, body) = stack
        .act(
            &format!("/money/late-work/messages/{message}/cancel"),
            Some(STAFF),
        )
        .await;
    stack.money.settle(&stack.process).await;

    assert!(
        matches!(timed_out, Some(Outcome::Completed(_))),
        "{timed_out:?}"
    );
    assert_eq!(held_back, 0);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.late_work().await.1, Vec::<Value>::new());
    assert_eq!(
        stack.actions().await[0].subject,
        Some(format!("message {message} request-firm-banking"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_message_is_refused_when_nothing_else_would_finish_its_work() {
    let credited = Stack::start().await;
    credited.recharge().await;
    credited.two_minutes_pass().await;
    let event = credited.waiting_message().await;
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    stack.two_minutes_pass().await;
    let call = stack.waiting_message().await;
    let cancel = format!("/money/late-work/messages/{call}/cancel");

    let of_a_credited_top_up = credited
        .act(
            &format!("/money/late-work/messages/{event}/cancel"),
            Some(STAFF),
        )
        .await;
    let nobody = stack.act(&cancel, None).await;
    stack
        .money
        .execute("UPDATE outlast_outbox SET lease_until = now() + interval '1 minute'")
        .await;
    let being_sent = stack.act(&cancel, Some(STAFF)).await;
    stack
        .money
        .execute(
            "UPDATE outlast_outbox SET lease_until = NULL; \
             UPDATE outlast_saga SET deadline_id = NULL; DELETE FROM outlast_deadline",
        )
        .await;
    let without_a_deadline = stack.act(&cancel, Some(STAFF)).await;
    let unknown = stack
        .act(
            &format!("/money/late-work/messages/{}/cancel", uuid::Uuid::new_v4()),
            Some(STAFF),
        )
        .await;
    let no_id = stack
        .act("/money/late-work/messages/not-an-id/cancel", Some(STAFF))
        .await;

    assert_eq!(nobody.0, StatusCode::FORBIDDEN, "{}", nobody.1);
    assert_eq!(nobody.1["error"], "STAFF_NOT_NAMED");
    for (refused, error) in [
        (&of_a_credited_top_up, "MESSAGE_IS_NO_CALL"),
        (&being_sent, "MESSAGE_BEING_SENT"),
        (&without_a_deadline, "TOP_UP_HAS_NO_DEADLINE"),
        (&unknown, "MESSAGE_NOT_WAITING"),
        (&no_id, "MESSAGE_NOT_WAITING"),
    ] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], error, "{}", refused.1);
    }
    assert_eq!(credited.waiting_message().await, event);
    assert_eq!(stack.waiting_message().await, call);
    assert_eq!(stack.actions().await, Vec::new());
    assert_eq!(credited.actions().await, Vec::new());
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

#[tokio::test(flavor = "multi_thread")]
async fn setting_a_notice_aside_is_recorded_with_who_asked_and_counted_until_it_is_sent_again() {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.two_minutes_pass().await;
    let message = stack.waiting_message().await;
    let (metrics, gauges) = stack.gauges();

    let (status, body) = stack
        .act(
            &format!("/money/late-work/messages/{message}/set-aside"),
            Some(STAFF),
        )
        .await;
    gauges.read(stack.money.database.pool()).await.unwrap();
    let aside = value(&metrics.encode(), "jaypay_wallet_recharged_set_aside ");
    let (deadlines, messages) = stack.late_work().await;
    let (again, answer) = stack
        .act(
            &format!("/money/late-work/set-aside/{message}/send-again"),
            Some(STAFF),
        )
        .await;
    gauges.read(stack.money.database.pool()).await.unwrap();
    let sent_again = value(&metrics.encode(), "jaypay_wallet_recharged_set_aside ");

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(again, StatusCode::OK, "{answer}");
    assert_eq!((aside, sent_again), (1.0, 0.0));
    assert_eq!((deadlines, messages), (Vec::new(), Vec::new()));
    let actions = stack.actions().await;
    assert_eq!(
        actions,
        vec![
            Action {
                request_id: stack.id.clone(),
                action: "SET_MESSAGE_ASIDE".to_owned(),
                outcome: "SET_ASIDE".to_owned(),
                reason: REASON.to_owned(),
                staff: STAFF.to_owned(),
                reason_code: "SYSTEM_FAULT".to_owned(),
                reference: Some("CASE-7".to_owned()),
                subject: Some(format!("message {message} wallet-recharged")),
            },
            Action {
                request_id: stack.id.clone(),
                action: "SEND_MESSAGE_AGAIN".to_owned(),
                outcome: "WAITING".to_owned(),
                reason: REASON.to_owned(),
                staff: STAFF.to_owned(),
                reason_code: "SYSTEM_FAULT".to_owned(),
                reference: Some("CASE-7".to_owned()),
                subject: Some(format!("message {message} wallet-recharged")),
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_set_aside_keeps_money_service_from_being_drained_until_it_was_sent_again_and_left()
 {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.two_minutes_pass().await;
    let message = stack.waiting_message().await;
    let left = async || {
        let (status, page) = stack
            .money
            .send(
                stack
                    .money
                    .client()
                    .get(format!("{}/money/old-top-ups?size=1", stack.money.service))
                    .header("x-jaypay-service", "wallet-service"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        (
            page["drain"]["setAside"].as_i64().unwrap(),
            page["drain"]["notices"].as_i64().unwrap(),
        )
    };
    assert_eq!(left().await, (0, 1));

    let (status, body) = stack
        .act(
            &format!("/money/late-work/messages/{message}/set-aside"),
            Some(STAFF),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(left().await, (1, 0));

    let (again, answer) = stack
        .act(
            &format!("/money/late-work/set-aside/{message}/send-again"),
            Some(STAFF),
        )
        .await;
    assert_eq!(again, StatusCode::OK, "{answer}");
    assert_eq!(left().await, (0, 1));
    let first_id: Option<String> = sqlx::query_scalar(
        "SELECT payload ->> 'messageId' FROM outlast_outbox WHERE kind = 'wallet-recharged'",
    )
    .fetch_one(stack.money.database.pool())
    .await
    .unwrap();
    assert_eq!(first_id.as_deref(), Some(message.as_str()));

    stack
        .money
        .execute("DELETE FROM outlast_outbox WHERE kind = 'wallet-recharged'")
        .await;
    assert_eq!(left().await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn setting_aside_and_sending_again_are_refused_when_they_would_lose_or_repeat_something() {
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    stack.two_minutes_pass().await;
    let call = stack.waiting_message().await;
    let unknown = uuid::Uuid::new_v4();

    let (a_call, no_notice) = stack
        .act(
            &format!("/money/late-work/messages/{call}/set-aside"),
            Some(STAFF),
        )
        .await;
    let (nothing, not_waiting) = stack
        .act(
            &format!("/money/late-work/messages/{unknown}/set-aside"),
            Some(STAFF),
        )
        .await;
    let (nobody, _) = stack
        .act(&format!("/money/late-work/messages/{call}/set-aside"), None)
        .await;
    let (never_aside, not_set_aside) = stack
        .act(
            &format!("/money/late-work/set-aside/{call}/send-again"),
            Some(STAFF),
        )
        .await;

    assert_eq!(a_call, StatusCode::CONFLICT, "{no_notice}");
    assert_eq!(no_notice["error"], "MESSAGE_IS_NO_NOTICE", "{no_notice}");
    assert_eq!(nothing, StatusCode::CONFLICT, "{not_waiting}");
    assert_eq!(not_waiting["error"], "MESSAGE_NOT_WAITING", "{not_waiting}");
    assert_eq!(nobody, StatusCode::FORBIDDEN);
    assert_eq!(never_aside, StatusCode::CONFLICT, "{not_set_aside}");
    assert_eq!(
        not_set_aside["error"], "MESSAGE_NOT_SET_ASIDE",
        "{not_set_aside}"
    );
    assert_eq!(stack.waiting_message().await, call);
    assert_eq!(stack.actions().await, Vec::new());
}

async fn late_rows(stack: &Stack) -> [Vec<String>; 3] {
    let mut lists = [Vec::new(), Vec::new(), Vec::new()];
    for seconds_ago in [300.0, 100.0, 100.0] {
        let id = uuid::Uuid::new_v4();
        stack
            .money
            .execute_with(
                "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at, attempts, failed_at) \
                 VALUES ($1, 'recharge-timeout', '\"late-request\"', date_trunc('second', now()) - make_interval(secs => $2), \
                 date_trunc('second', now()) - make_interval(secs => $2), 10, now())",
                id,
                seconds_ago,
            )
            .await;
        lists[0].push(id.to_string());
        let id = uuid::Uuid::new_v4();
        stack
            .money
            .execute_with(
                "INSERT INTO outlast_outbox (message_id, key, kind, payload, available_at, published_at) \
                 VALUES ($1, 'late-request', 'bank-charge', '{}', now() + interval '1 day', \
                 date_trunc('second', now()) - make_interval(secs => $2))",
                id,
                seconds_ago,
            )
            .await;
        lists[1].push(id.to_string());
        let id = uuid::Uuid::new_v4();
        stack
            .money
            .execute_with(
                "INSERT INTO wallet_recharged_set_aside (message_id, request_id, membership_id, payload, attempts, set_aside_at) \
                 VALUES ($1, 'late-request', '7', '{}', 3, date_trunc('second', now()) - make_interval(secs => $2))",
                id,
                seconds_ago,
            )
            .await;
        lists[2].push(id.to_string());
    }
    for list in &mut lists {
        list[1..].sort();
    }
    lists
}

#[tokio::test(flavor = "multi_thread")]
async fn each_list_of_late_work_pages_oldest_first_after_a_mark_that_tells_rows_of_the_same_time_apart()
 {
    let stack = Stack::start().await;
    let lists = late_rows(&stack).await;
    let parts = [
        ("deadlines", "deadlines", "deadlineId"),
        ("messages", "messages", "messageId"),
        ("set-aside", "setAside", "messageId"),
    ];

    for ((path, field, id), expected) in parts.into_iter().zip(&lists) {
        let listed = |body: &Value| {
            body[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[id].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let (code, first) = stack
            .money
            .get(&format!("/money/late-work/{path}?size=2"))
            .await;
        assert_eq!(code, StatusCode::OK, "{path} {first}");
        let mark = first["nextAfter"].as_str().unwrap().to_owned();
        let (_, second) = stack
            .money
            .get(&format!("/money/late-work/{path}?size=2&after={mark}"))
            .await;

        assert_eq!(listed(&first), expected[..2], "{path} {first}");
        assert_eq!(first["total"], 3, "{path} {first}");
        assert_eq!(listed(&second), expected[2..], "{path} {second}");
        assert_eq!(second["nextAfter"], Value::Null, "{path} {second}");
        for refused in ["?size=0", "?after=x", "?size=2&size=3", "?before=1"] {
            let (code, body) = stack
                .money
                .get(&format!("/money/late-work/{path}{refused}"))
                .await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{path}{refused} {body}");
            assert_eq!(
                body["error"], "INVALID_QUEUE_PAGE",
                "{path}{refused} {body}"
            );
        }
    }
    let (deadlines, messages) = stack.late_work().await;
    assert_eq!((deadlines.len(), messages.len()), (3, 3));
}
