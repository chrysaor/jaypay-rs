mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{JAYPAY_SITE, JayPay, SHOP_URL, Shop, closed_address, credential, order_id};

#[tokio::test]
async fn lists_the_products_with_their_prices() {
    let shop = Shop::start().await;

    let (status, products) = shop.get("/api/products").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(products.as_array().unwrap().len(), 4);
    assert_eq!(
        products[0],
        json!({"productId": "house-blend", "name": "House blend, 200 g", "description": "Whole beans, roasted on Tuesdays.", "price": 14000})
    );
}

#[tokio::test]
async fn an_order_opens_a_checkout_session_and_answers_the_address_of_the_checkout_screen() {
    let shop = Shop::start().await;

    let placed = shop
        .place(json!([{"productId": "house-blend", "quantity": 2}, {"productId": "paper-filters", "quantity": 1}]))
        .await;

    let id = order_id(&placed);
    let session_id = shop.jaypay.session_of(id);
    assert_eq!(
        placed["checkoutUrl"],
        format!("{JAYPAY_SITE}/checkout/{session_id}")
    );
    assert_eq!(placed["order"]["status"], "PENDING");
    assert_eq!(placed["order"]["amount"], 32500);
    assert_eq!(
        placed["order"]["orderName"],
        "House blend, 200 g and 1 more"
    );
    assert_eq!(
        placed["order"]["items"],
        json!([
            {"productId": "house-blend", "name": "House blend, 200 g", "unitPrice": 14000, "quantity": 2},
            {"productId": "paper-filters", "name": "Paper filters, 100 sheets", "unitPrice": 4500, "quantity": 1},
        ])
    );
    assert!(
        placed["order"]["createdAt"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert_eq!(
        shop.jaypay.opened(),
        [json!({
            "orderId": id,
            "amount": 32500,
            "orderName": "House blend, 200 g and 1 more",
            "returnUrl": format!("{SHOP_URL}/orders/return?orderId={id}"),
        })]
    );
    assert_eq!(
        shop.jaypay.authorizations(),
        [format!("Bearer {}", shop.credential)]
    );
}

#[tokio::test]
async fn the_amount_comes_from_the_price_list_and_not_from_what_the_page_sent() {
    let shop = Shop::start().await;

    let (status, placed) = shop
        .post(
            "/api/orders",
            json!({
                "amount": 1,
                "total": 1,
                "items": [{"productId": "pouring-kettle", "quantity": 2, "price": 1, "unitPrice": 1, "amount": 1}],
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{placed}");
    assert_eq!(placed["order"]["amount"], 76000);
    assert_eq!(shop.jaypay.opened()[0]["amount"], 76000);
}

#[tokio::test]
async fn an_order_of_something_the_shop_does_not_sell_that_way_is_refused_before_jaypay_is_asked() {
    let shop = Shop::start().await;

    for items in [
        json!([]),
        json!([{"productId": "gold-bar", "quantity": 1}]),
        json!([{"productId": "house-blend", "quantity": 0}]),
        json!([{"productId": "house-blend", "quantity": 21}]),
        json!([{"productId": "house-blend", "quantity": 1}, {"productId": "house-blend", "quantity": 1}]),
    ] {
        let (status, answer) = shop.post("/api/orders", json!({"items": items})).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{items}");
        assert_eq!(answer["error"], "INVALID_ORDER", "{items}");
    }
    for body in [
        json!({}),
        json!({"items": [{"productId": "house-blend", "quantity": -1}]}),
        json!({"items": [{"productId": "house-blend", "quantity": 1.5}]}),
        json!({"items": [{"productId": "house-blend"}]}),
    ] {
        let (status, _) = shop.post("/api/orders", body.clone()).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(shop.jaypay.opened(), Vec::<Value>::new());
    assert_eq!(shop.get("/api/orders").await.1, json!([]));
}

#[tokio::test]
async fn nothing_is_ordered_when_jaypay_opens_no_checkout() {
    let shop = Shop::start().await;
    let items = json!({"items": [{"productId": "cone-dripper", "quantity": 1}]});
    let another = format!("cs_{}", "a".repeat(32));
    let session = |order: Value| {
        json!({"sessionId": another, "merchantId": "7", "orderId": order["orderId"], "orderName": "x", "amount": 26000,
               "returnUrl": "https://shop.example", "status": "OPEN", "paymentId": null, "createdAt": "", "expiresAt": ""})
    };

    for (status, body) in [
        (
            StatusCode::UNAUTHORIZED,
            json!({"error": "INVALID_API_KEY", "message": "no"}).to_string(),
        ),
        (StatusCode::INTERNAL_SERVER_ERROR, String::new()),
        (StatusCode::OK, "not json".to_owned()),
        (StatusCode::OK, "{}".to_owned()),
        (
            StatusCode::OK,
            session(json!({"orderId": "order-of-someone-else"})).to_string(),
        ),
        (
            StatusCode::OK,
            json!({"sessionId": "../../admin", "orderId": "x", "amount": 26000, "status": "OPEN"})
                .to_string(),
        ),
    ] {
        shop.jaypay.answers(status, &body);

        let (answered, answer) = shop.post("/api/orders", items.clone()).await;

        assert_eq!(answered, StatusCode::BAD_GATEWAY, "{body}");
        assert_eq!(answer["error"], "CHECKOUT_NOT_OPENED", "{body}");
        assert!(answer.get("checkoutUrl").is_none(), "{answer}");
    }
    assert_eq!(shop.get("/api/orders").await.1, json!([]));
}

#[tokio::test]
async fn a_session_of_another_amount_or_one_that_is_not_open_opens_no_checkout() {
    for (field, value) in [
        ("amount", json!(1)),
        ("status", json!("PAID")),
        ("status", json!("EXPIRED")),
    ] {
        let shop = Shop::start().await;
        shop.jaypay.opens_with(field, value.clone());

        let (status, answer) = shop
            .post(
                "/api/orders",
                json!({"items": [{"productId": "cone-dripper", "quantity": 1}]}),
            )
            .await;

        assert_eq!(status, StatusCode::BAD_GATEWAY, "{field} {value} {answer}");
        assert_eq!(answer["error"], "CHECKOUT_NOT_OPENED");
        assert_eq!(shop.get("/api/orders").await.1, json!([]));
    }
}

#[tokio::test]
async fn nothing_is_ordered_when_jaypay_is_not_there() {
    let credential = credential();
    let shop = Shop::calling(closed_address(), JayPay::taking(&credential), credential).await;

    let (status, answer) = shop
        .post(
            "/api/orders",
            json!({"items": [{"productId": "cone-dripper", "quantity": 1}]}),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(answer["error"], "CHECKOUT_NOT_OPENED");
    assert_eq!(shop.get("/api/orders").await.1, json!([]));
}

#[tokio::test]
async fn lists_the_orders_newest_first() {
    let shop = Shop::start().await;
    let first = shop
        .place(json!([{"productId": "house-blend", "quantity": 1}]))
        .await;
    let second = shop
        .place(json!([{"productId": "paper-filters", "quantity": 3}]))
        .await;

    let (status, orders) = shop.get("/api/orders").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(orders, json!([second["order"], first["order"]]));
}

#[tokio::test]
async fn a_field_the_shop_does_not_know_changes_nothing() {
    for value in [
        json!(null),
        json!("REQUESTED"),
        json!("SETTLED"),
        json!({"later": true}),
    ] {
        let shop = Shop::start().await;
        shop.jaypay.opens_with("paymentStatus", value.clone());

        let (status, answer) = shop
            .post(
                "/api/orders",
                json!({"items": [{"productId": "cone-dripper", "quantity": 1}]}),
            )
            .await;

        assert_eq!(status, StatusCode::OK, "{value} {answer}");
        assert_eq!(answer["order"]["status"], "PENDING", "{value}");
    }
}
