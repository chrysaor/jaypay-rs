mod support;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode as AxumStatus},
    response::{IntoResponse, Response},
    routing::post,
};
use hmac::{Hmac, KeyInit, Mac};
use payment_service::{
    adapter::webhook::HttpWebhookSender,
    application::{OutgoingWebhook, WebhookSender},
    failpoints::{FailPointRegistry, WEBHOOK_AFTER_SEND},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::Sha256;
use support::{Payment, Postgres, logged, payment, request_id, serve, test_policy};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Barrier;
use uuid::Uuid;

const PRICE: i64 = 10_000;
const OPERATOR: &str = "operator-1";
const TOLERANCE_SECONDS: i64 = 300;

#[derive(Clone, Copy)]
enum Answer {
    Status(u16),
    Silent,
}

#[derive(Clone, Debug)]
struct Received {
    event_id: String,
    event_type: String,
    signature: String,
    body: String,
}

#[derive(Clone, Default)]
struct Receiver {
    answers: Arc<Mutex<VecDeque<Answer>>>,
    received: Arc<Mutex<Vec<Received>>>,
}

impl Receiver {
    async fn start() -> (Self, String) {
        let receiver = Self::default();
        let address = serve(
            Router::new()
                .route("/hooks", post(receive))
                .with_state(receiver.clone()),
        )
        .await;
        (receiver, format!("http://{address}/hooks"))
    }

    fn answers(&self, answers: &[Answer]) {
        self.answers.lock().unwrap().extend(answers.iter().copied());
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

async fn receive(State(receiver): State<Receiver>, headers: HeaderMap, body: Bytes) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    receiver.received.lock().unwrap().push(Received {
        event_id: header("jaypay-event-id"),
        event_type: header("jaypay-event-type"),
        signature: header("jaypay-signature"),
        body: String::from_utf8(body.to_vec()).unwrap(),
    });
    let answer = receiver
        .answers
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or(Answer::Status(200));
    match answer {
        Answer::Status(code) => AxumStatus::from_u16(code).unwrap().into_response(),
        Answer::Silent => std::future::pending().await,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signed_by(received: &Received, signing_secret: &str) -> bool {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in received.signature.split(',') {
        if let Some(value) = part.strip_prefix("t=") {
            timestamp = value.parse::<i64>().ok();
        } else if let Some(value) = part.strip_prefix("v1=") {
            signatures.push(value.to_owned());
        }
    }
    let Some(timestamp) = timestamp else {
        return false;
    };
    if (OffsetDateTime::now_utc().unix_timestamp() - timestamp).abs() > TOLERANCE_SECONDS {
        return false;
    }
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(signing_secret.as_bytes()).unwrap();
    mac.update(format!("{timestamp}.{}", received.body).as_bytes());
    signatures.contains(&hex(&mac.finalize().into_bytes()))
}

fn signatures(received: &Received) -> usize {
    received
        .signature
        .split(',')
        .filter(|part| part.starts_with("v1="))
        .count()
}

struct Shop {
    merchant: String,
    credential: String,
    payment_id: i64,
}

async fn issued(service: &Payment, merchant: &str, scopes: Value) -> String {
    let (status, key) = service
        .send(
            service
                .client()
                .post(format!("{}/merchants/{merchant}/api-keys", service.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", support::MERCHANT_STAFF)
                .body(
                    json!({
                        "scopes": scopes,
                        "reasonCode": "CUSTOMER_REQUEST",
                        "reason": "The merchant asked for it",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{key}");
    key["key"].as_str().unwrap().to_owned()
}

async fn shop(service: &Payment) -> Shop {
    let merchant = service
        .jaypay
        .merchant_with_account("KB", &format!("acct-{}", Uuid::new_v4().simple()));
    let payer = service.jaypay.member_with_balance(1_000_000);
    let answer = service
        .pay(&payment(
            &request_id(),
            &payer,
            &merchant,
            &PRICE.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    let credential = issued(service, &merchant, json!(["READ", "REFUND", "WEBHOOK"])).await;
    Shop {
        merchant,
        credential,
        payment_id: answer["paymentId"].as_i64().unwrap(),
    }
}

fn because() -> Value {
    json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the shop asked for it"})
}

async fn by_key(
    service: &Payment,
    credential: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let url = format!("{}{path}", service.service);
    let request = match body {
        Some(body) => service
            .client()
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string()),
        None => service.client().get(url),
    };
    service.send(request.bearer_auth(credential)).await
}

async fn by_staff(service: &Payment, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let url = format!("{}{path}", service.service);
    let request = match body {
        Some(body) => service
            .client()
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string()),
        None => service.client().get(url),
    };
    service
        .send(request.header("x-jaypay-staff", OPERATOR))
        .await
}

async fn registered(service: &Payment, shop: &Shop, url: &str) -> (i64, String) {
    let mut body = because();
    body["url"] = json!(url);
    let (status, answer) = by_key(
        service,
        &shop.credential,
        &format!("/merchants/{}/webhook-endpoints", shop.merchant),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    (
        answer["endpointId"].as_i64().unwrap(),
        answer["signingSecret"].as_str().unwrap().to_owned(),
    )
}

async fn refunded(service: &Payment, shop: &Shop, amount: i64) -> Value {
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, shop.payment_id
                ))
                .header("content-type", "application/json")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .bearer_auth(&shop.credential)
                .body(json!({"amount": amount, "reason": "DUPLICATE"}).to_string()),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    answer
}

async fn dispatched(service: &Payment) {
    service.dispatch_webhooks().await;
}

async fn what_is_due_now_was_due_a_minute_ago(service: &Payment) {
    sqlx::query(
        "UPDATE webhook_delivery SET next_attempt_at = next_attempt_at - interval '1 minute' \
         WHERE delivery_status = 'PENDING' AND next_attempt_at <= now() + interval '5 seconds'",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn delivered(service: &Payment) -> usize {
    what_is_due_now_was_due_a_minute_ago(service).await;
    service.payments.deliver_webhooks().await.unwrap()
}

async fn deliveries(service: &Payment, shop: &Shop) -> Vec<Value> {
    let (status, answer) = by_key(
        service,
        &shop.credential,
        &format!("/merchants/{}/webhook-deliveries", shop.merchant),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let mut listed = answer["deliveries"].as_array().unwrap().clone();
    listed.reverse();
    listed
}

async fn the_retry_is_due(service: &Payment) {
    sqlx::query(
        "UPDATE webhook_delivery SET next_attempt_at = now() - interval '1 hour' \
         WHERE delivery_status = 'PENDING'",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn the_lease_runs_out(service: &Payment) {
    sqlx::query(
        "UPDATE webhook_delivery SET lease_until = now() - interval '1 hour' \
         WHERE lease_until IS NOT NULL",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
}

fn status_and_attempts(delivery: &Value) -> (String, i64) {
    (
        delivery["deliveryStatus"].as_str().unwrap().to_owned(),
        delivery["attempts"].as_i64().unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_delivery_of_these_tests_takes_a_webhook_that_became_due_after_the_clock_of_the_database()
 {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (_receiver, url) = Receiver::start().await;
    registered(&service, &shop, &url).await;
    refunded(&service, &shop, 4_000).await;
    dispatched(&service).await;
    sqlx::query("UPDATE webhook_delivery SET next_attempt_at = now() + interval '2 seconds'")
        .execute(service.database.pool())
        .await
        .unwrap();

    assert_eq!(delivered(&service).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_dispatch_of_these_tests_takes_an_event_written_after_the_clock_of_the_database() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (_receiver, url) = Receiver::start().await;
    registered(&service, &shop, &url).await;
    refunded(&service, &shop, 4_000).await;
    sqlx::query("UPDATE outlast_outbox SET available_at = now() + interval '2 seconds'")
        .execute(service.database.pool())
        .await
        .unwrap();

    dispatched(&service).await;

    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM webhook_event")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(events, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_is_told_to_the_merchant_signed_and_a_500_is_tried_again_with_the_same_event() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    let (_, signing_secret) = registered(&service, &shop, &url).await;
    receiver.answers(&[Answer::Status(500)]);

    let refund = refunded(&service, &shop, 4_000).await;
    let waiting = service.payments.webhook_backlog().await.unwrap();
    assert_eq!(waiting.outbox_messages, 2);
    dispatched(&service).await;
    assert_eq!(
        service
            .payments
            .webhook_backlog()
            .await
            .unwrap()
            .outbox_messages,
        0
    );
    assert_eq!(delivered(&service).await, 1);

    let first = deliveries(&service, &shop).await;
    assert_eq!(
        first
            .iter()
            .map(|delivery| (
                delivery["eventType"].as_str().unwrap().to_owned(),
                status_and_attempts(delivery)
            ))
            .collect::<Vec<_>>(),
        [
            ("refund.created".to_owned(), ("PENDING".to_owned(), 1)),
            ("refund.succeeded".to_owned(), ("PENDING".to_owned(), 0)),
        ]
    );
    assert_eq!(first[0]["lastStatusCode"], 500);
    assert!(first[0]["nextAttemptAt"].is_string(), "{}", first[0]);

    the_retry_is_due(&service).await;
    while delivered(&service).await > 0 {}

    let received = receiver.received();
    assert_eq!(received.len(), 3);
    assert!(received.iter().all(|one| signed_by(one, &signing_secret)));
    assert_eq!(received[0].event_id, received[1].event_id);
    assert_eq!(received[0].body, received[1].body);
    assert_ne!(received[1].event_id, received[2].event_id);
    assert_eq!(
        received
            .iter()
            .map(|one| one.event_type.as_str())
            .collect::<Vec<_>>(),
        ["refund.created", "refund.created", "refund.succeeded"]
    );
    let told: Value = serde_json::from_str(&received[2].body).unwrap();
    assert_eq!(told["id"], received[2].event_id.as_str());
    assert_eq!(told["type"], "refund.succeeded");
    assert!(told["createdAt"].is_string());
    assert_eq!(told["data"]["refund"]["refundId"], refund["refundId"]);
    assert_eq!(told["data"]["refund"]["amount"], 4_000);
    assert_eq!(told["data"]["refund"]["feeBack"], refund["feeBack"]);
    assert_eq!(told["data"]["payment"]["paymentId"], shop.payment_id);
    assert_eq!(told["data"]["payment"]["refundedAmount"], 4_000);
    assert!(told["data"]["refund"].get("reference").is_none());
    assert!(told["data"]["refund"].get("requester").is_none());
    assert!(told["data"]["refund"].get("payerId").is_none(), "{told}");
    let after = deliveries(&service, &shop).await;
    assert_eq!(
        after.iter().map(status_and_attempts).collect::<Vec<_>>(),
        [("SUCCEEDED".to_owned(), 2), ("SUCCEEDED".to_owned(), 1)]
    );
    assert_eq!(after[0]["lastStatusCode"], 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endpoint_that_does_not_answer_is_tried_until_the_last_attempt_and_then_listed_as_failed_until_resent()
 {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    let (_, signing_secret) = registered(&service, &shop, &url).await;
    receiver.answers(&[Answer::Silent, Answer::Status(503), Answer::Silent]);
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, shop.payment_id
                ))
                .header("content-type", "application/json")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .header("x-jaypay-staff", OPERATOR)
                .body(
                    json!({"amount": 1_000, "reason": "DUPLICATE", "reference": "ticket-77", "memo": "said on the phone"})
                        .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    dispatched(&service).await;

    for _ in 0..3 {
        assert_eq!(delivered(&service).await, 1);
        the_retry_is_due(&service).await;
    }
    let tried = deliveries(&service, &shop).await;
    assert_eq!(status_and_attempts(&tried[0]), ("FAILED".to_owned(), 3));
    assert!(tried[0]["failedAt"].is_string());
    assert!(
        tried[0]["lastError"]
            .as_str()
            .unwrap()
            .contains("did not answer"),
        "{}",
        tried[0]
    );
    assert_eq!(service.payments.webhook_backlog().await.unwrap().failed, 1);
    let (status, failed) = by_key(
        &service,
        &shop.credential,
        &format!(
            "/merchants/{}/webhook-deliveries?status=FAILED",
            shop.merchant
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(failed["deliveries"].as_array().unwrap().len(), 1);
    let (status, failed_everywhere) =
        by_staff(&service, "/settlement/webhook-deliveries", None).await;
    assert_eq!(status, StatusCode::OK);
    let delivery_id = tried[0]["deliveryId"].as_i64().unwrap();
    assert!(
        failed_everywhere["deliveries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["deliveryId"] == delivery_id)
    );

    let (status, resent) = by_staff(
        &service,
        &format!("/settlement/webhook-deliveries/{delivery_id}/resend"),
        Some(because()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resent}");
    assert_eq!(status_and_attempts(&resent), ("PENDING".to_owned(), 0));
    let (status, again) = by_staff(
        &service,
        &format!("/settlement/webhook-deliveries/{delivery_id}/resend"),
        Some(because()),
    )
    .await;
    assert_eq!(
        (status, &again["error"]),
        (StatusCode::CONFLICT, &json!("WEBHOOK_DELIVERY_PENDING"))
    );
    while delivered(&service).await > 0 {}
    let recorded: Vec<(String, i32, String, Option<String>)> = sqlx::query_as(
        "SELECT status_before, attempts_before, changed_by, staff FROM webhook_delivery_action",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(
        recorded,
        [(
            "FAILED".to_owned(),
            3,
            "STAFF".to_owned(),
            Some(OPERATOR.to_owned())
        )]
    );

    let everything = receiver.received();
    assert_eq!(everything.len(), 5);
    assert!(everything.iter().all(|one| signed_by(one, &signing_secret)));
    let received: Vec<_> = everything
        .into_iter()
        .filter(|one| one.event_type == "refund.created")
        .collect();
    assert_eq!(received.len(), 4);
    assert!(
        received
            .iter()
            .all(|one| one.event_id == received[0].event_id && one.body == received[0].body)
    );
    let told: Value = serde_json::from_str(&received[0].body).unwrap();
    assert!(!received[0].body.contains("ticket-77"));
    assert!(!received[0].body.contains(OPERATOR));
    assert!(!received[0].body.contains("said on the phone"));
    assert_eq!(told["data"]["refund"]["requesterKind"], "STAFF");
    assert_eq!(
        status_and_attempts(&deliveries(&service, &shop).await[0]),
        ("SUCCEEDED".to_owned(), 1)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delivery_whose_sender_dies_after_sending_is_sent_again_with_the_same_event_id_after_the_lease()
 {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    let (_, signing_secret) = registered(&service, &shop, &url).await;
    let refund = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, shop.payment_id
                ))
                .header("content-type", "application/json")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .header("x-jaypay-staff", OPERATOR)
                .body(
                    json!({"amount": PRICE, "reason": "DUPLICATE", "memo": "asked twice"})
                        .to_string(),
                ),
        )
        .await;
    assert_eq!(refund.0, StatusCode::CREATED, "{}", refund.1);
    dispatched(&service).await;
    let failpoints: Arc<FailPointRegistry> = service.payments.failpoints();

    what_is_due_now_was_due_a_minute_ago(&service).await;
    fail_parallel::cfg(failpoints.clone(), WEBHOOK_AFTER_SEND, "panic").unwrap();
    let payments = service.payments.clone();
    let died = tokio::spawn(async move { payments.deliver_webhooks().await }).await;
    fail_parallel::remove(failpoints, WEBHOOK_AFTER_SEND);
    assert!(died.is_err_and(|death| death.is_panic()));

    assert_eq!(receiver.received().len(), 1);
    let waiting = deliveries(&service, &shop).await;
    assert_eq!(status_and_attempts(&waiting[0]), ("PENDING".to_owned(), 1));
    assert_eq!(waiting[0]["lastStatusCode"], Value::Null);
    assert_eq!(delivered(&service).await, 0);

    the_lease_runs_out(&service).await;
    while delivered(&service).await > 0 {}

    let received = receiver.received();
    assert_eq!(received.len(), 3);
    assert_eq!(received[0].event_id, received[1].event_id);
    assert_eq!(received[0].body, received[1].body);
    assert!(received.iter().all(|one| signed_by(one, &signing_secret)));
    assert_eq!(
        deliveries(&service, &shop)
            .await
            .iter()
            .map(status_and_attempts)
            .collect::<Vec<_>>(),
        [("SUCCEEDED".to_owned(), 2), ("SUCCEEDED".to_owned(), 1)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_url_to_a_private_address_is_refused_and_nothing_is_sent_to_a_host_that_resolves_to_one()
{
    let service = Payment::start_with(
        Postgres::start().await,
        payment_service::Policy {
            webhook: payment_service::domain::webhook::WebhookPolicy {
                private_addresses_allowed: false,
                ..support::TEST_WEBHOOKS
            },
            ..test_policy()
        },
    )
    .await;
    let shop = shop(&service).await;
    for (url, refused) in [
        ("https://127.0.0.1/hooks", "WEBHOOK_URL_NOT_PUBLIC"),
        ("https://10.0.0.8/hooks", "WEBHOOK_URL_NOT_PUBLIC"),
        ("https://169.254.169.254/latest", "WEBHOOK_URL_NOT_PUBLIC"),
        ("https://[::1]/hooks", "WEBHOOK_URL_NOT_PUBLIC"),
        ("https://localhost/hooks", "WEBHOOK_URL_NOT_PUBLIC"),
        ("http://shop.example.com/hooks", "WEBHOOK_URL_NOT_HTTPS"),
        ("https://user:pass@shop.example.com/", "INVALID_WEBHOOK_URL"),
    ] {
        let mut body = because();
        body["url"] = json!(url);
        let (status, answer) = by_key(
            &service,
            &shop.credential,
            &format!("/merchants/{}/webhook-endpoints", shop.merchant),
            Some(body),
        )
        .await;
        assert_eq!(
            (status, answer["error"].as_str().unwrap_or_default()),
            (StatusCode::BAD_REQUEST, refused),
            "{url}"
        );
    }

    let (receiver, url) = Receiver::start().await;
    let sent = HttpWebhookSender::new(false)
        .send(&OutgoingWebhook {
            url: &url.replace("http://127.0.0.1", "https://localhost"),
            event_id: "event",
            event_type: "refund.created",
            signature: "t=1,v1=0",
            body: "{}",
            timeout: Duration::from_secs(1),
        })
        .await;

    assert_eq!(sent.status_code, None);
    assert!(sent.error.unwrap().contains("not public"));
    assert!(receiver.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rotated_signing_secret_signs_beside_the_previous_one_for_a_while_and_no_secret_is_logged_or_recorded()
 {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    let ((endpoint, previous), logs) = logged(registered(&service, &shop, &url)).await;

    let ((status, rotated), rotation_logs) = logged(by_key(
        &service,
        &shop.credential,
        &format!(
            "/merchants/{}/webhook-endpoints/{endpoint}/rotate-signing-secret",
            shop.merchant
        ),
        Some(because()),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let current = rotated["signingSecret"].as_str().unwrap().to_owned();
    assert_ne!(current, previous);
    assert!(rotated["previousSigningSecretValidUntil"].is_string());
    refunded(&service, &shop, 1_000).await;
    dispatched(&service).await;
    let (_, delivery_logs) = logged(async { while delivered(&service).await > 0 {} }).await;

    let received = receiver.received();
    assert_eq!(received.len(), 2);
    assert!(received.iter().all(|one| signatures(one) == 2));
    assert!(received.iter().all(|one| signed_by(one, &current)));
    assert!(received.iter().all(|one| signed_by(one, &previous)));

    let (status, listed) = by_key(
        &service,
        &shop.credential,
        &format!("/merchants/{}/webhook-endpoints", shop.merchant),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, changes) = by_key(
        &service,
        &shop.credential,
        &format!(
            "/merchants/{}/webhook-endpoints/{endpoint}/changes",
            shop.merchant
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        changes["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| (
                change["change"].as_str().unwrap(),
                change["changedBy"].as_str().unwrap(),
                change["member"].as_str().unwrap().starts_with("key:")
            ))
            .collect::<Vec<_>>(),
        [
            ("SIGNING_SECRET_ROTATED", "MEMBER", true),
            ("CREATED", "MEMBER", true)
        ]
    );
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT sealed_signing_secret || coalesce(sealed_previous_signing_secret, '') FROM webhook_endpoint",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    let everything = format!(
        "{listed}{changes}{stored:?}{:?}{:?}{:?}",
        logs.lines(),
        rotation_logs.lines(),
        delivery_logs.lines()
    );
    for signing_secret in [&previous, &current] {
        assert!(!everything.contains(signing_secret.as_str()));
    }

    let (status, disabled) = by_key(
        &service,
        &shop.credential,
        &format!(
            "/merchants/{}/webhook-endpoints/{endpoint}/disable",
            shop.merchant
        ),
        Some(because()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled}");
    assert_eq!(disabled["endpointStatus"], "DISABLED");
    refunded(&service, &shop, 1_000).await;
    dispatched(&service).await;
    assert_eq!(delivered(&service).await, 0);
    assert_eq!(receiver.received().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_senders_that_pick_at_once_take_a_delivery_only_once() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    registered(&service, &shop, &url).await;
    refunded(&service, &shop, 1_000).await;
    dispatched(&service).await;
    let together = Arc::new(Barrier::new(2));

    let picks: Vec<_> = (0..2)
        .map(|_| {
            let payments = service.payments.clone();
            let together = together.clone();
            tokio::spawn(async move {
                together.wait().await;
                payments.claim_webhooks(4).await.unwrap()
            })
        })
        .collect();
    let mut taken = Vec::new();
    for pick in picks {
        taken.extend(pick.await.unwrap());
    }

    assert_eq!(taken.len(), 1);
    assert!(receiver.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_skips_a_delivery_another_sender_holds_and_answers_at_once() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (receiver, url) = Receiver::start().await;
    registered(&service, &shop, &url).await;
    refunded(&service, &shop, 1_000).await;
    dispatched(&service).await;
    let mut other_sender = service.database.pool().begin().await.unwrap();
    sqlx::query(
        "SELECT d.delivery_id FROM webhook_delivery d \
         JOIN webhook_endpoint e ON e.endpoint_id = d.endpoint_id \
         FOR NO KEY UPDATE OF d, e",
    )
    .fetch_all(&mut *other_sender)
    .await
    .unwrap();

    let started = Instant::now();
    let taken = service.payments.claim_webhooks(4).await.unwrap();
    let waited = started.elapsed();
    other_sender.rollback().await.unwrap();

    assert!(taken.is_empty());
    assert!(waited < Duration::from_millis(500), "{waited:?}");
    assert_eq!(service.payments.claim_webhooks(4).await.unwrap().len(), 1);
    assert!(receiver.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_meets_a_retry_being_recorded_leaves_it_to_its_next_attempt() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let (_receiver, url) = Receiver::start().await;
    registered(&service, &shop, &url).await;
    refunded(&service, &shop, 1_000).await;
    dispatched(&service).await;
    let first = service.payments.claim_webhooks(4).await.unwrap();
    assert_eq!(first.len(), 1);
    let retried = first[0].delivery.id;
    let pool = service.database.pool();
    sqlx::query(
        "UPDATE webhook_delivery SET lease_until = now() - interval '1 minute' \
         WHERE delivery_id = $1",
    )
    .bind(retried)
    .execute(pool)
    .await
    .unwrap();
    let mut recorder = pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE webhook_delivery SET next_attempt_at = now() + interval '30 seconds', \
         lease_token = NULL, lease_until = NULL WHERE delivery_id = $1",
    )
    .bind(retried)
    .execute(&mut *recorder)
    .await
    .unwrap();

    let payments = service.payments.clone();
    let pick = tokio::spawn(async move { payments.claim_webhooks(4).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    recorder.commit().await.unwrap();
    let taken = pick.await.unwrap().unwrap();
    let (attempts, leased): (i32, bool) = sqlx::query_as(
        "SELECT attempts, lease_token IS NOT NULL FROM webhook_delivery WHERE delivery_id = $1",
    )
    .bind(retried)
    .fetch_one(pool)
    .await
    .unwrap();

    assert!(taken.iter().all(|claimed| claimed.delivery.id != retried));
    assert_eq!((attempts, leased), (1, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_merchant_with_a_webhook_key_or_staff_manage_its_endpoints() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let other = self::shop(&service).await;
    let reader = issued(&service, &shop.merchant, json!(["READ", "REFUND"])).await;
    let (_, url) = Receiver::start().await;
    let mut body = because();
    body["url"] = json!(url);
    let path = format!("/merchants/{}/webhook-endpoints", shop.merchant);

    let (status, answer) = by_key(&service, &reader, &path, Some(body.clone())).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("API_KEY_SCOPE_MISSING"))
    );
    let (status, answer) = by_key(&service, &other.credential, &path, Some(body.clone())).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("NOT_YOUR_MERCHANT"))
    );
    let (status, _) = service
        .send(service.client().get(format!("{}{path}", service.service)))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, answer) =
        by_key(&service, &shop.credential, &path, Some(json!({"url": url}))).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("REASON_REQUIRED"))
    );
    let (status, answer) = by_staff(&service, &path, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, changes) = by_staff(
        &service,
        &format!("{path}/{}/changes", answer["endpointId"]),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changes["changes"][0]["staff"], OPERATOR);
    assert_eq!(changes["changes"][0]["changedBy"], "STAFF");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statement_has_a_line_per_sale_and_per_refund_with_the_fee_given_back() {
    let service = Payment::start().await;
    let shop = shop(&service).await;
    let refund = refunded(&service, &shop, PRICE).await;
    let now = OffsetDateTime::now_utc();
    let at = |shift: time::Duration| (now + shift).format(&Rfc3339).unwrap();
    let path = |from: &str, to: &str| {
        format!(
            "/merchants/{}/statement?from={}&to={}",
            shop.merchant,
            from.replace('+', "%2B"),
            to.replace('+', "%2B")
        )
    };

    let (status, statement) = by_key(
        &service,
        &shop.credential,
        &path(
            &at(-time::Duration::hours(1)),
            &at(time::Duration::hours(1)),
        ),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{statement}");
    let fee_back = refund["feeBack"].as_i64().unwrap();
    assert!(fee_back > 0);
    let mut lines = statement["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            (
                line["kind"].as_str().unwrap().to_owned(),
                line["amount"].as_i64().unwrap(),
                line["fee"].as_i64(),
                line["feeBack"].as_i64(),
                line["refundId"].as_i64(),
            )
        })
        .collect::<Vec<_>>();
    lines.sort();
    assert_eq!(
        lines,
        [
            (
                "REFUND".to_owned(),
                PRICE,
                None,
                Some(fee_back),
                refund["refundId"].as_i64()
            ),
            ("SALE".to_owned(), PRICE, Some(fee_back), None, None),
        ]
    );
    assert_eq!(
        (
            &statement["sales"],
            &statement["fees"],
            &statement["refunds"],
            &statement["feesBack"],
            &statement["net"]
        ),
        (
            &json!(PRICE),
            &json!(fee_back),
            &json!(PRICE),
            &json!(fee_back),
            &json!(0)
        )
    );
    let (status, answer) = by_key(
        &service,
        &shop.credential,
        &path(
            &at(-time::Duration::days(40)),
            &at(time::Duration::hours(1)),
        ),
        None,
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("STATEMENT_PERIOD_TOO_LONG"))
    );
    let (status, answer) = by_key(
        &service,
        &shop.credential,
        &format!("/merchants/{}/statement", shop.merchant),
        None,
    )
    .await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("STATEMENT_PERIOD_REQUIRED"))
    );
}
