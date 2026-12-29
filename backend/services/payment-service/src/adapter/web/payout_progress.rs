use axum::{
    Json, Router,
    extract::{Query, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    database,
    error::{Refusal, default_error},
    instant::text,
    paging::{LARGEST_PAGE, QueuePage},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tracing::error;
use uuid::Uuid;

use crate::adapter::payout_progress::{self, BatchSettled, MerchantWait, Which};

const INVALID_WAITS_ASKED: Refusal = Refusal {
    error: "INVALID_WAITS_ASKED",
    message: "Send stuck at most once, as true: only the merchants that something keeps from their payout are listed.",
};

const INVALID_BATCHES_ASKED: Refusal = Refusal {
    error: "INVALID_BATCHES_ASKED",
    message: "Send batchId 1 to 200 times, each the id of a payout batch, and nothing else.",
};

#[derive(Clone)]
struct Desk {
    pool: PgPool,
    pays_by_batch: bool,
}

pub fn routes(pool: PgPool, pays_by_batch: bool) -> Router {
    Router::new()
        .route("/payment/payout-progress/waits", get(waits))
        .route("/payment/payout-progress/batches", get(batches))
        .with_state(Desk {
            pool,
            pays_by_batch,
        })
}

fn unavailable(failure: &sqlx::Error, path: &str) -> Response {
    database::noted(failure);
    error!(error = %failure, "The progress of the payout batches could not be read");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

fn which(query: &[(String, String)]) -> Option<Which> {
    let mut sent = query.iter().filter(|(name, _)| name == "stuck");
    match (sent.next(), sent.next()) {
        (None, _) => Some(Which::Every),
        (Some((_, value)), None) if value == "true" => Some(Which::Stuck),
        _ => None,
    }
}

async fn waits(
    State(desk): State<Desk>,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let Some(which) = which(&query) else {
        return INVALID_WAITS_ASKED.answer(StatusCode::BAD_REQUEST);
    };
    let page = match QueuePage::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match payout_progress::waits(&desk.pool, which, &page).await {
        Ok(found) => {
            let listed = page.cut(found, MerchantWait::mark);
            Json(json!({
                "paysByBatch": desk.pays_by_batch,
                "waits": listed.items.iter().map(shown_wait).collect::<Vec<_>>(),
                "nextAfter": listed.next_after,
            }))
            .into_response()
        }
        Err(failure) => unavailable(&failure, uri.path()),
    }
}

fn batches_named(query: &[(String, String)]) -> Option<Vec<Uuid>> {
    let named = query
        .iter()
        .map(|(name, value)| {
            (name == "batchId")
                .then(|| Uuid::parse_str(value).ok())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    let most = usize::try_from(LARGEST_PAGE).unwrap_or(usize::MAX);
    (1..=most).contains(&named.len()).then_some(named)
}

async fn batches(
    State(desk): State<Desk>,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let Some(named) = batches_named(&query) else {
        return INVALID_BATCHES_ASKED.answer(StatusCode::BAD_REQUEST);
    };
    match payout_progress::settled(&desk.pool, &named).await {
        Ok(found) => Json(json!({ "batches": found.iter().map(shown_batch).collect::<Vec<_>>() }))
            .into_response(),
        Err(failure) => unavailable(&failure, uri.path()),
    }
}

fn shown_wait(wait: &MerchantWait) -> Value {
    json!({
        "merchantId": wait.merchant_id.to_string(),
        "reason": wait.reason,
        "since": text(wait.since),
        "amount": wait.amount,
        "waitsFor": wait.waits_for.map(|batch| batch.to_string()),
        "notedAt": text(wait.noted_at),
        "stuck": wait.stuck,
    })
}

fn shown_batch(batch: &BatchSettled) -> Value {
    json!({
        "batchId": batch.batch_id.to_string(),
        "payments": batch.payments,
        "linkedPayments": batch.linked_payments,
        "linkedAt": batch.linked_at.map(text),
        "outcome": batch.outcome,
        "concludedAt": batch.concluded_at.map(text),
        "settledPayments": batch.settled_payments,
        "settledAt": batch.settled_at.map(text),
        "returnToldAt": batch.return_told_at.map(text),
        "returnNumber": batch.return_number.map(|number| number.to_string()),
    })
}
