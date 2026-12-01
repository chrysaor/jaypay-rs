use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::error::default_error;

use crate::application::RegionTotalUseCases;

pub fn routes<S: RegionTotalUseCases>(totals: Arc<S>) -> Router {
    Router::new()
        .route(
            "/money/query/get-money-sum-by-address/{address}",
            get(total_at::<S>),
        )
        .with_state(totals)
}

async fn total_at<S: RegionTotalUseCases>(
    State(totals): State<Arc<S>>,
    Path(address): Path<String>,
    uri: Uri,
) -> Response {
    match totals.total_at(&address).await {
        Ok(total) => Json(total).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}
