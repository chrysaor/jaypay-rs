use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use jaypay_common::error::{JsonBody, Refusal, default_error};
use serde::Deserialize;
use tracing::error;

use crate::application::MoneySumByAddress;

#[derive(Deserialize)]
struct SumRequest {
    address: Option<String>,
}

const NOT_CONFIRMED: Refusal = Refusal {
    error: "MONEY_SUM_NOT_CONFIRMED",
    message: "A service the sum is read from did not answer. Send the same request again.",
};

pub fn routes<S: MoneySumByAddress + Send + Sync + 'static>(sum: S) -> Router {
    Router::new()
        .route(
            "/money/aggregation/get-money-sum-by-address",
            post(money_sum_by_address::<S>),
        )
        .with_state(Arc::new(sum))
}

async fn money_sum_by_address<S: MoneySumByAddress>(
    State(sum): State<Arc<S>>,
    uri: Uri,
    JsonBody(request): JsonBody<SumRequest>,
) -> Response {
    let Some(address) = request.address else {
        error!("a request for a money sum named no address");
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path());
    };
    match sum.money_sum_at(&address).await {
        Ok(sum) => Json(sum).into_response(),
        Err(_) => NOT_CONFIRMED.answer(StatusCode::SERVICE_UNAVAILABLE),
    }
}
