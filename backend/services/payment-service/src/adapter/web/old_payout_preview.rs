use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    database,
    error::{Refusal, default_error},
    paging::KeyPage,
    staff::{Requester, requester},
};
use serde_json::json;
use tracing::error;

use crate::adapter::old_payout_preview::OldPayoutPreview;

const ONLY_FOR_STAFF: Refusal = Refusal {
    error: "OLD_PAYOUT_PREVIEW_ONLY_FOR_STAFF",
    message: "Only the staff read what the cutover would do with the payouts of the old sender.",
};

pub fn routes(preview: OldPayoutPreview) -> Router {
    Router::new()
        .route("/payment/old-payouts/preview", get(page))
        .with_state(preview)
}

async fn page(
    State(preview): State<OldPayoutPreview>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    if requester(&headers) != Requester::AdminConsole {
        return ONLY_FOR_STAFF.answer(StatusCode::FORBIDDEN);
    }
    let asked = match KeyPage::<i64>::asked(&query) {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    let listed = match preview.page(&asked).await {
        Ok(listed) => listed,
        Err(failure) => {
            database::noted(&failure);
            error!(error = %failure, "The payouts of the old sender could not be read for the preview of the cutover");
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
    };
    let mut counts = BTreeMap::<&str, i64>::new();
    for merchant in &listed.items {
        for (verdict, counted) in &merchant.payments {
            *counts.entry(verdict).or_default() += counted.payments;
        }
    }
    Json(json!({
        "counts": counts,
        "merchants": listed.items,
        "nextAfter": listed.next_after,
    }))
    .into_response()
}
