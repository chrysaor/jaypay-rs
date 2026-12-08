mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Shop, order_id};

async fn ordered(shop: &Shop, items: Value) -> (String, String) {
    let placed = shop.place(items).await;
    let id = order_id(&placed).to_owned();
    let session_id = shop.jaypay.session_of(&id);
    (id, session_id)
}

fn kettle() -> Value {
    json!([{"productId": "pouring-kettle", "quantity": 1}])
}

fn filters() -> Value {
    json!([{"productId": "paper-filters", "quantity": 1}])
}

#[tokio::test]
async fn an_order_is_completed_when_jaypay_says_its_session_is_paid() {
    let shop = Shop::start().await;
    let (id, session_id) = ordered(&shop, kettle()).await;
    shop.jaypay.change(&session_id, "status", json!("PAID"));
    shop.jaypay.change(&session_id, "paymentId", json!(41));

    let (status, order) = shop.confirm(&id, &session_id).await;

    assert_eq!(status, StatusCode::OK, "{order}");
    assert_eq!(order["orderId"], id.as_str());
    assert_eq!(order["status"], "PAID");
    assert_eq!(order["amount"], 38000);
    assert_eq!(shop.status_of(&id).await, "PAID");
    assert_eq!(shop.jaypay.read(), [session_id]);
    assert_eq!(
        shop.jaypay.authorizations().last().unwrap(),
        &format!("Bearer {}", shop.credential)
    );
}

#[tokio::test]
async fn returning_does_not_complete_an_order_that_jaypay_does_not_call_paid() {
    for (answered, expected) in [
        ("OPEN", "PENDING"),
        ("FAILED", "FAILED"),
        ("EXPIRED", "EXPIRED"),
    ] {
        let shop = Shop::start().await;
        let (id, session_id) = ordered(&shop, kettle()).await;
        shop.jaypay.change(&session_id, "status", json!(answered));

        let (status, order) = shop.confirm(&id, &session_id).await;

        assert_eq!(status, StatusCode::OK, "{answered} {order}");
        assert_eq!(order["status"], expected, "{answered}");
        assert_eq!(shop.status_of(&id).await, expected, "{answered}");
    }
}

#[tokio::test]
async fn an_order_left_open_is_completed_once_it_is_paid() {
    let shop = Shop::start().await;
    let (id, session_id) = ordered(&shop, kettle()).await;
    assert_eq!(shop.confirm(&id, &session_id).await.1["status"], "PENDING");

    shop.jaypay.change(&session_id, "status", json!("PAID"));

    assert_eq!(shop.confirm(&id, &session_id).await.1["status"], "PAID");
}

#[tokio::test]
async fn a_paid_session_of_another_amount_or_order_completes_nothing() {
    for (field, value) in [
        ("amount", json!(100)),
        ("amount", json!(38001)),
        ("orderId", json!("order-of-someone-else")),
    ] {
        let shop = Shop::start().await;
        let (id, session_id) = ordered(&shop, kettle()).await;
        shop.jaypay.change(&session_id, "status", json!("PAID"));
        shop.jaypay.change(&session_id, field, value.clone());

        let (status, answer) = shop.confirm(&id, &session_id).await;

        assert_eq!(status, StatusCode::CONFLICT, "{field} {value} {answer}");
        assert_eq!(answer["error"], "SESSION_MISMATCH", "{field} {value}");
        assert_eq!(shop.status_of(&id).await, "PENDING", "{field} {value}");
    }
}

#[tokio::test]
async fn jaypay_answering_another_session_than_the_one_asked_for_completes_nothing() {
    let shop = Shop::start().await;
    let (id, session_id) = ordered(&shop, kettle()).await;
    let (_, cheap_session) = ordered(&shop, filters()).await;
    shop.jaypay.change(&session_id, "status", json!("PAID"));
    shop.jaypay
        .change(&session_id, "sessionId", json!(cheap_session));

    let (status, answer) = shop.confirm(&id, &session_id).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(shop.status_of(&id).await, "PENDING");
}

#[tokio::test]
async fn the_paid_session_of_a_cheap_order_does_not_complete_another_order() {
    let shop = Shop::start().await;
    let (kettle_order, kettle_session) = ordered(&shop, kettle()).await;
    let (filters_order, filters_session) = ordered(&shop, filters()).await;
    shop.jaypay
        .change(&filters_session, "status", json!("PAID"));

    let (status, answer) = shop.confirm(&kettle_order, &filters_session).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "SESSION_MISMATCH");
    assert_eq!(shop.status_of(&kettle_order).await, "PENDING");
    assert_eq!(shop.status_of(&filters_order).await, "PENDING");
    assert_eq!(shop.jaypay.read(), Vec::<String>::new());

    assert_eq!(
        shop.confirm(&filters_order, &filters_session).await.1["status"],
        "PAID"
    );
    assert_eq!(shop.status_of(&kettle_order).await, "PENDING");
    assert_eq!(
        shop.confirm(&kettle_order, &kettle_session).await.1["status"],
        "PENDING"
    );
}

#[tokio::test]
async fn a_session_id_the_shop_never_opened_completes_nothing_and_is_not_sent_to_jaypay() {
    let shop = Shop::start().await;
    let (id, _) = ordered(&shop, kettle()).await;

    for returned in [
        format!("cs_{}", "0".repeat(32)),
        String::new(),
        "PAID".to_owned(),
        "../../merchants/7/api-keys".to_owned(),
    ] {
        let (status, answer) = shop.confirm(&id, &returned).await;

        assert_eq!(status, StatusCode::CONFLICT, "{returned} {answer}");
        assert_eq!(answer["error"], "SESSION_MISMATCH", "{returned}");
    }
    assert_eq!(shop.status_of(&id).await, "PENDING");
    assert_eq!(shop.jaypay.read(), Vec::<String>::new());
}

#[tokio::test]
async fn an_order_the_shop_does_not_hold_is_not_found() {
    let shop = Shop::start().await;
    let (_, session_id) = ordered(&shop, kettle()).await;
    shop.jaypay.change(&session_id, "status", json!("PAID"));

    let (status, answer) = shop.confirm("order-unknown", &session_id).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["error"], "ORDER_NOT_FOUND");
    assert_eq!(shop.jaypay.read(), Vec::<String>::new());
}

#[tokio::test]
async fn an_order_stays_pending_while_jaypay_does_not_answer_and_is_completed_afterwards() {
    let shop = Shop::start().await;
    let (id, session_id) = ordered(&shop, kettle()).await;
    shop.jaypay.change(&session_id, "status", json!("PAID"));

    for (status, body) in [
        (StatusCode::INTERNAL_SERVER_ERROR, ""),
        (
            StatusCode::UNAUTHORIZED,
            r#"{"error":"INVALID_API_KEY","message":"no"}"#,
        ),
        (
            StatusCode::NOT_FOUND,
            r#"{"error":"SESSION_NOT_FOUND","message":"no"}"#,
        ),
        (StatusCode::OK, "not json"),
        (StatusCode::OK, r#"{"status":"PAID"}"#),
        (
            StatusCode::OK,
            r#"{"sessionId":"x","orderId":"y","amount":38000,"status":"SETTLED"}"#,
        ),
    ] {
        shop.jaypay.answers(status, body);

        let (answered, answer) = shop.confirm(&id, &session_id).await;

        assert_eq!(answered, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(answer["error"], "PAYMENT_NOT_CONFIRMED", "{body}");
        assert_eq!(shop.status_of(&id).await, "PENDING", "{body}");
    }

    shop.jaypay.recover();
    assert_eq!(shop.confirm(&id, &session_id).await.1["status"], "PAID");
}

#[tokio::test]
async fn an_order_that_is_over_is_answered_without_asking_jaypay_again() {
    let shop = Shop::start().await;
    let (id, session_id) = ordered(&shop, kettle()).await;
    shop.jaypay.change(&session_id, "status", json!("PAID"));
    shop.confirm(&id, &session_id).await;
    shop.jaypay.change(&session_id, "status", json!("FAILED"));

    let (status, order) = shop.confirm(&id, &session_id).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(order["status"], "PAID");
    assert_eq!(shop.jaypay.read().len(), 1);
}

#[tokio::test]
async fn a_confirmation_without_a_session_id_is_a_bad_request() {
    let shop = Shop::start().await;
    let (id, _) = ordered(&shop, kettle()).await;

    let (status, _) = shop
        .post(&format!("/api/orders/{id}/confirm"), json!({}))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}
