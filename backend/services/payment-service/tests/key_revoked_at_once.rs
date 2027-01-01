mod support;

use std::time::Duration;

use payment_service::{
    application::PaymentUseCases,
    domain::{ChangedBy, MembershipId},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Payment, error, test_policy};

const LOOKS: usize = 180;
const BETWEEN_LOOKS: Duration = Duration::from_millis(5);

struct Key {
    id: i64,
    shown: String,
    merchant: MembershipId,
}

async fn key_of(service: &Payment) -> Key {
    let merchant = service.merchant().await;
    let (issued, key) = service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await;
    assert_eq!(issued, StatusCode::OK, "{key}");
    Key {
        id: key["keyId"].as_i64().unwrap(),
        shown: key["key"].as_str().unwrap().to_owned(),
        merchant: MembershipId::parse(&merchant).unwrap(),
    }
}

async fn opens(service: &Payment, key: &Key, order: &str) -> (StatusCode, Value) {
    service
        .send_once(
            service
                .client()
                .post(format!("{}/checkout/sessions", service.service))
                .header("authorization", format!("Bearer {}", key.shown))
                .json(&json!({
                    "orderId": order,
                    "amount": 3000,
                    "orderName": "Two cups of coffee",
                    "returnUrl": "https://shop.example/orders/done"
                })),
        )
        .await
}

async fn revoked_by_another_instance(service: &Payment, key: &Key) {
    service
        .instance(test_policy())
        .revoke_key(&key.merchant, key.id, &ChangedBy::Member)
        .await
        .unwrap();
}

async fn waiting(pool: &PgPool, how_many: i64) {
    for _ in 0..LOOKS {
        let found: i64 = sqlx::query_scalar(
            "SELECT count(DISTINCT pid) FROM pg_locks WHERE NOT granted \
             AND (database IS NULL OR database = (SELECT oid FROM pg_database WHERE datname = current_database()))",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if found == how_many {
            return;
        }
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
    panic!("{how_many} sessions of the database never waited for a lock together");
}

async fn sessions(service: &Payment) -> i64 {
    service.count("SELECT count(*) FROM checkout_session").await
}

async fn opens_while_the_key_is_revoked(
    service: &Payment,
    key: &Key,
    order: &str,
) -> (StatusCode, Value) {
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE merchant IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let (answered, ()) = tokio::join!(opens(service, key, order), async {
        waiting(service.database.pool(), 1).await;
        revoked_by_another_instance(service, key).await;
        held.commit().await.unwrap();
    });
    answered
}

#[tokio::test]
async fn a_key_revoked_after_it_was_read_opens_no_session() {
    let service = Payment::start().await;
    let key = key_of(&service).await;

    let (status, answer) = opens_while_the_key_is_revoked(&service, &key, "order-1").await;

    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(error(&answer), "INVALID_API_KEY");
    assert_eq!(sessions(&service).await, 0);
}

#[tokio::test]
async fn a_key_revoked_after_it_was_read_is_not_answered_the_session_of_its_order() {
    let service = Payment::start().await;
    let key = key_of(&service).await;
    let (opened, answer) = opens(&service, &key, "order-1").await;
    assert_eq!(opened, StatusCode::OK, "{answer}");

    let (status, answer) = opens_while_the_key_is_revoked(&service, &key, "order-1").await;

    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(error(&answer), "INVALID_API_KEY");
    assert_eq!(sessions(&service).await, 1);
}

#[tokio::test]
async fn a_revocation_waits_for_the_session_that_is_being_stored_and_the_session_stays() {
    let service = Payment::start().await;
    let key = key_of(&service).await;
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE checkout_session IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();

    let ((status, answer), (), ()) = tokio::join!(
        opens(&service, &key, "order-1"),
        async {
            waiting(service.database.pool(), 1).await;
            revoked_by_another_instance(&service, &key).await;
        },
        async {
            waiting(service.database.pool(), 2).await;
            held.commit().await.unwrap();
        }
    );

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(sessions(&service).await, 1);
    let (later, answer) = opens(&service, &key, "order-1").await;
    assert_eq!(later, StatusCode::UNAUTHORIZED, "{answer}");
}

#[tokio::test]
async fn sessions_of_one_key_do_not_wait_for_each_other() {
    let service = Payment::start().await;
    let key = key_of(&service).await;
    let mut held = service.database.begin().await.unwrap();
    sqlx::query("SELECT key_id FROM merchant_api_key WHERE key_id = $1 FOR SHARE")
        .bind(key.id)
        .execute(&mut *held)
        .await
        .unwrap();

    let (status, answer) = opens(&service, &key, "order-1").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    held.rollback().await.unwrap();
}
