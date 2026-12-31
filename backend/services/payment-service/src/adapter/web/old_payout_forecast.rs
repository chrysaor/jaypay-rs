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

use crate::adapter::old_payout_forecast::{MOST_PAYMENTS_OF_A_BATCH, OldPayoutForecast};

const MOST_DAYS: i64 = 31;

const ONLY_FOR_STAFF: Refusal = Refusal {
    error: "OLD_PAYOUT_FORECAST_ONLY_FOR_STAFF",
    message: "Only the staff read how many payments would wait for a merchant after a stop of the payouts.",
};
const INVALID_DAYS: Refusal = Refusal {
    error: "INVALID_FORECAST_DAYS",
    message: "Send days once, the number of days the payouts are stopped, from 1 to 31.",
};

pub fn routes(forecast: OldPayoutForecast) -> Router {
    Router::new()
        .route("/payment/old-payouts/forecast", get(page))
        .with_state(forecast)
}

fn days_asked(query: &[(String, String)]) -> Option<i64> {
    let mut sent = query.iter().filter(|(key, _)| key == "days");
    let (_, days) = sent.next()?;
    if sent.next().is_some() {
        return None;
    }
    days.parse()
        .ok()
        .filter(|days| (1..=MOST_DAYS).contains(days))
}

async fn page(
    State(forecast): State<OldPayoutForecast>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    if requester(&headers) != Requester::AdminConsole {
        return ONLY_FOR_STAFF.answer(StatusCode::FORBIDDEN);
    }
    let Some(days) = days_asked(&query) else {
        return INVALID_DAYS.answer(StatusCode::BAD_REQUEST);
    };
    let asked = match KeyPage::<i64>::asked(&query) {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    let listed = match forecast.page(&asked, days).await {
        Ok(listed) => listed,
        Err(failure) => {
            database::noted(&failure);
            error!(error = %failure, "The payments of the merchants could not be read for the forecast of the cutover");
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
    };
    let over = listed
        .items
        .iter()
        .filter(|merchant| merchant.over_a_batch)
        .count();
    Json(json!({
        "days": days,
        "mostPaymentsOfABatch": MOST_PAYMENTS_OF_A_BATCH,
        "counts": { "merchants": listed.items.len(), "overABatch": over },
        "merchants": listed.items,
        "nextAfter": listed.next_after,
    }))
    .into_response()
}
