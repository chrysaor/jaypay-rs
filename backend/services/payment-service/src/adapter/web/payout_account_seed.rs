use axum::{
    Json, Router,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use jaypay_common::{
    body::Sent,
    database,
    error::{Refusal as Answer, default_error},
    paging::KeyPage,
    staff::{self, ReasonSent, Requester},
};
use serde::Deserialize;
use serde_json::json;
use tracing::error;
use uuid::Uuid;

use super::{INVALID_REQUEST, read, review_reason};
use crate::adapter::{
    payout_account_seed::PayoutAccountSeed,
    settlement_site::{self, SettlementRole},
};

const NEEDS_AN_ADMIN: Answer = Answer {
    error: "PAYOUT_ACCOUNT_SEED_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin seeds the first payout accounts of the merchants of before.",
};

const SWITCHED_OFF: Answer = Answer {
    error: "PAYOUT_ACCOUNT_SEED_SWITCHED_OFF",
    message: "This instance does not designate first payout accounts, so nothing was seeded. Switch PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS on in every instance first.",
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeedSent {
    #[serde(default)]
    run_id: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

pub fn routes(seed: PayoutAccountSeed) -> Router {
    Router::new()
        .route("/payment/payout-accounts/seed", post(page))
        .with_state(seed)
}

async fn page(
    State(seed): State<PayoutAccountSeed>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    body: Bytes,
) -> Response {
    let admin = settlement_site::highest_role(&headers) == Some(SettlementRole::Admin);
    if staff::requester(&headers) != Requester::AdminConsole || !admin {
        return NEEDS_AN_ADMIN.answer(StatusCode::FORBIDDEN);
    }
    let asked = match KeyPage::<i64>::asked(&query) {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    let fields: SeedSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(run_id) = fields
        .run_id
        .read()
        .ok()
        .flatten()
        .and_then(|run| Uuid::parse_str(&run).ok())
    else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    if !seed.switched_on() {
        return SWITCHED_OFF.answer(StatusCode::CONFLICT);
    }
    match seed.page(&asked, run_id, &reason).await {
        Ok(seeded) => Json(json!({
            "runId": run_id.to_string(),
            "fixed": seeded.fixed,
            "refused": seeded.refused,
            "skipped": seeded.skipped,
            "notedBefore": seeded.noted_before,
            "nextAfter": seeded.next_after,
        }))
        .into_response(),
        Err(failure) => {
            database::noted(&failure);
            error!(error = %failure, "The first payout accounts of a seed could not be read or kept");
            default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path())
        }
    }
}
