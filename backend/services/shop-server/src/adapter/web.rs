use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    error::{JsonBody, Refusal},
    instant,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    application::{JayPay, NotConfirmed, NotPlaced, Shop},
    domain::{CATALOGUE, Order, OrderStatus},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProductDetail {
    product_id: &'static str,
    name: &'static str,
    description: &'static str,
    price: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    product_id: String,
    quantity: u32,
}

#[derive(Deserialize)]
struct NewOrder {
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Returned {
    session_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineDetail {
    product_id: &'static str,
    name: &'static str,
    unit_price: i64,
    quantity: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderDetail {
    order_id: String,
    order_name: String,
    amount: i64,
    status: &'static str,
    items: Vec<LineDetail>,
    created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlacedDetail {
    order: OrderDetail,
    checkout_url: String,
}

impl From<&Order> for OrderDetail {
    fn from(order: &Order) -> Self {
        Self {
            order_id: order.id.clone(),
            order_name: order.basket.name(),
            amount: order.amount,
            status: match order.status {
                OrderStatus::Pending => "PENDING",
                OrderStatus::Paid => "PAID",
                OrderStatus::Failed => "FAILED",
                OrderStatus::Expired => "EXPIRED",
            },
            items: order
                .basket
                .lines()
                .iter()
                .map(|line| LineDetail {
                    product_id: line.product.id,
                    name: line.product.name,
                    unit_price: line.product.price,
                    quantity: line.quantity,
                })
                .collect(),
            created_at: instant::text_in_millis(OffsetDateTime::from(order.placed_at)),
        }
    }
}

pub fn routes<J: JayPay + Send + Sync + 'static>(shop: Shop<J>) -> Router {
    Router::new()
        .route("/api/products", get(products))
        .route("/api/orders", get(orders::<J>).post(place::<J>))
        .route("/api/orders/{orderId}/confirm", post(confirm::<J>))
        .with_state(Arc::new(shop))
}

async fn products() -> Response {
    let products: Vec<ProductDetail> = CATALOGUE
        .iter()
        .map(|product| ProductDetail {
            product_id: product.id,
            name: product.name,
            description: product.description,
            price: product.price,
        })
        .collect();
    Json(products).into_response()
}

async fn orders<J: JayPay + Sync>(State(shop): State<Arc<Shop<J>>>) -> Response {
    let orders: Vec<OrderDetail> = shop.orders().iter().map(OrderDetail::from).collect();
    Json(orders).into_response()
}

async fn place<J: JayPay + Sync>(
    State(shop): State<Arc<Shop<J>>>,
    JsonBody(request): JsonBody<NewOrder>,
) -> Response {
    let items: Vec<(String, u32)> = request
        .items
        .into_iter()
        .map(|item| (item.product_id, item.quantity))
        .collect();
    match shop.place(&items).await {
        Ok(placed) => Json(PlacedDetail {
            order: OrderDetail::from(&placed.order),
            checkout_url: placed.checkout_url,
        })
        .into_response(),
        Err(NotPlaced::InvalidBasket) => Refusal {
            error: "INVALID_ORDER",
            message: "An order holds products of the shop, each once, in a quantity from 1 to 20.",
        }
        .answer(StatusCode::BAD_REQUEST),
        Err(NotPlaced::CheckoutNotOpened) => Refusal {
            error: "CHECKOUT_NOT_OPENED",
            message: "JayPay did not open a checkout for the order. Nothing was ordered, try again.",
        }
        .answer(StatusCode::BAD_GATEWAY),
    }
}

async fn confirm<J: JayPay + Sync>(
    State(shop): State<Arc<Shop<J>>>,
    Path(order_id): Path<String>,
    JsonBody(returned): JsonBody<Returned>,
) -> Response {
    match shop.confirm(&order_id, &returned.session_id).await {
        Ok(order) => Json(OrderDetail::from(&order)).into_response(),
        Err(NotConfirmed::OrderNotFound) => Refusal {
            error: "ORDER_NOT_FOUND",
            message: "The shop holds no order with this id.",
        }
        .answer(StatusCode::NOT_FOUND),
        Err(NotConfirmed::AnotherSession) => Refusal {
            error: "SESSION_MISMATCH",
            message: "This is not the checkout session of the order. The order is not completed.",
        }
        .answer(StatusCode::CONFLICT),
        Err(NotConfirmed::JayPayNotAnswered) => Refusal {
            error: "PAYMENT_NOT_CONFIRMED",
            message: "JayPay did not say whether the order is paid. Ask again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
    }
}
