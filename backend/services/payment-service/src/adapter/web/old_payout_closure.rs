use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    body::Sent,
    database,
    error::{Refusal as Answer, default_error},
    staff::{self, ReasonSent, Requester},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{error, warn};
use uuid::Uuid;

use super::{INVALID_REQUEST, read, review_reason};
use crate::adapter::{
    old_payout_closure::{Closure, OldPayoutClosures, Side},
    settlement_site::{self, SettlementRole},
};

const ONLY_FOR_STAFF: Answer = Answer {
    error: "OLD_PAYOUT_CLOSURE_ONLY_FOR_STAFF",
    message: "Only the staff read whether the old payout sender and the single grant are closed.",
};

const NEEDS_AN_ADMIN: Answer = Answer {
    error: "OLD_PAYOUT_CLOSURE_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin closes the old payout sender and the single grant.",
};

const NOT_CONFIRMED: Answer = Answer {
    error: "OLD_PAYOUT_CLOSURE_NOT_CONFIRMED",
    message: "The closure cannot be undone, and nothing changed. Send irreversible as true to confirm that.",
};

const NEEDS_THE_STOP: Answer = Answer {
    error: "OLD_PAYOUT_CLOSURE_NEEDS_THE_STOP",
    message: "The staff did not stop every payout, so nothing is closed. Stop every payout, then send the same request again.",
};

const OVER_A_BATCH: Answer = Answer {
    error: "OLD_PAYOUT_CLOSURE_OVER_A_BATCH",
    message: "A merchant waits for more payments than one batch carries, so nothing is closed. merchantIds names the first of them.",
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosureSent {
    #[serde(default)]
    run_id: Sent<String>,
    #[serde(default)]
    irreversible: Option<Value>,
    #[serde(flatten)]
    reason: ReasonSent,
}

pub fn routes(closures: OldPayoutClosures) -> Router {
    Router::new()
        .route("/payment/old-payouts/closure", get(seen).post(close))
        .with_state(closures)
}

async fn close(
    State(closures): State<OldPayoutClosures>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let admin = settlement_site::highest_role(&headers) == Some(SettlementRole::Admin);
    if staff::requester(&headers) != Requester::AdminConsole || !admin {
        return NEEDS_AN_ADMIN.answer(StatusCode::FORBIDDEN);
    }
    let fields: ClosureSent = match read(&headers, &body) {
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
    if fields.irreversible != Some(Value::Bool(true)) {
        return NOT_CONFIRMED.answer(StatusCode::BAD_REQUEST);
    }
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let closure = match closures.close(run_id, &reason).await {
        Ok(closure) => closure,
        Err(failure) => {
            database::noted(&failure);
            error!(error = %failure, "The payments that wait could not be counted before the closure of the old payouts, so nothing was closed");
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
    };
    let run = run_id.to_string();
    match closure {
        Closure::Closed { ledger, banking } => {
            warn!(
                run,
                asked_by = reason.staff,
                closed_by = ledger.staff,
                "The old payout sender and the single grant are closed for good"
            );
            Json(json!({
                "decision": "CLOSED", "runId": run, "ledger": ledger, "banking": banking,
            }))
            .into_response()
        }
        Closure::Asked { waits_for, ledger } => {
            let mut answer = json!({"decision": "ASKED", "runId": run, "waitsFor": waits_for});
            if let Some(ledger) = ledger {
                answer["ledger"] = json!(ledger);
            }
            Json(answer).into_response()
        }
        Closure::NeedsTheStop => NEEDS_THE_STOP.answer(StatusCode::CONFLICT),
        Closure::OverABatch(merchants) => {
            let merchants: Vec<String> = merchants.iter().map(i64::to_string).collect();
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": OVER_A_BATCH.error, "message": OVER_A_BATCH.message,
                    "merchantIds": merchants,
                })),
            )
                .into_response()
        }
    }
}

fn shown(side: &Side) -> Value {
    match side {
        Side::Closed {
            kept,
            refused,
            last_refused_at,
        } => {
            let mut shown = json!(kept);
            shown["state"] = json!("CLOSED");
            shown["refused"] = json!(refused);
            shown["lastRefusedAt"] = json!(last_refused_at);
            shown
        }
        Side::Open => json!({"state": "OPEN"}),
        Side::NotRead => json!({"state": "NOT_READ"}),
    }
}

async fn seen(State(closures): State<OldPayoutClosures>, headers: HeaderMap) -> Response {
    if staff::requester(&headers) != Requester::AdminConsole {
        return ONLY_FOR_STAFF.answer(StatusCode::FORBIDDEN);
    }
    let seen = closures.seen().await;
    let remaining: Vec<&str> = [("LEDGER", &seen.ledger), ("BANKING", &seen.banking)]
        .into_iter()
        .filter(|(_, side)| !side.is_closed())
        .map(|(name, _)| name)
        .collect();
    Json(json!({
        "closed": remaining.is_empty(), "remaining": remaining,
        "payoutsStoppedByTheStaff": seen.payouts_stopped_by_the_staff,
        "ledger": shown(&seen.ledger), "banking": shown(&seen.banking),
    }))
    .into_response()
}
