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

use crate::adapter::payout_account_preview::{NotPreviewed, PayoutAccountPreview, Previewed};

const ONLY_FOR_STAFF: Refusal = Refusal {
    error: "PAYOUT_ACCOUNT_PREVIEW_ONLY_FOR_STAFF",
    message: "Only the staff read which merchants can be given a payout account.",
};
const BANKING_DID_NOT_ANSWER: Refusal = Refusal {
    error: "PAYOUT_ACCOUNT_PREVIEW_INCOMPLETE",
    message: "banking-service did not answer for every merchant of this page, so nothing is counted. Ask for the page again.",
};

pub fn routes(preview: PayoutAccountPreview) -> Router {
    Router::new()
        .route("/payment/payout-accounts/preview", get(page))
        .with_state(preview)
}

async fn page(
    State(preview): State<PayoutAccountPreview>,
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
    let found = match preview.page(&asked).await {
        Ok(found) => found,
        Err(NotPreviewed::BankingDidNotAnswer) => {
            return BANKING_DID_NOT_ANSWER.answer(StatusCode::SERVICE_UNAVAILABLE);
        }
        Err(NotPreviewed::Store(failure)) => {
            database::noted(&failure);
            error!(error = %failure, "The admitted merchants could not be read for a preview of their payout accounts");
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
    };
    let listed = asked.cut(found, |merchant: &Previewed| {
        merchant.merchant_id.parse().unwrap_or_default()
    });
    let mut counts = BTreeMap::<&str, u64>::new();
    for merchant in &listed.items {
        *counts.entry(&merchant.outcome).or_default() += 1;
    }
    Json(json!({
        "counts": counts,
        "merchants": listed.items,
        "nextAfter": listed.next_after,
    }))
    .into_response()
}
