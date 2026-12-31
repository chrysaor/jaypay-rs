use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use jaypay_common::{
    body::Sent,
    database,
    error::{Refusal as Answer, default_error},
    staff::{self, ReasonSent, Requester},
};
use serde::Deserialize;
use serde_json::json;
use tracing::error;
use uuid::Uuid;

use super::{INVALID_REQUEST, instant, read, review_reason};
use crate::adapter::{
    old_payout_handover::{Handover, HandoverFailed, OldPayoutHandovers},
    settlement_site::{self, SettlementRole},
};

const NEEDS_AN_ADMIN: Answer = Answer {
    error: "OLD_PAYOUT_HANDOVER_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin hands a payout of the old sender over to the batches.",
};

const NOT_TO_HAND_OVER: Answer = Answer {
    error: "OLD_PAYOUT_NOT_TO_HAND_OVER",
    message: "The payout of this payment is not handed over, and nothing changed. verdict says what its attempts prove or why it is no payout of the old sender.",
};

const OF_ANOTHER_RUN: Answer = Answer {
    error: "OLD_PAYOUT_HANDOVER_OF_ANOTHER_RUN",
    message: "Another run already asked to hand the payout of this payment over, and nothing changed. runId names that run.",
};

const NO_SUCH_PAYMENT: Answer = Answer {
    error: "PAYMENT_NOT_FOUND",
    message: "No payment has this paymentId.",
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoverSent {
    #[serde(default)]
    run_id: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

pub fn routes(handovers: OldPayoutHandovers) -> Router {
    Router::new()
        .route("/payment/old-payouts/{paymentId}/handover", post(hand_over))
        .with_state(handovers)
}

fn refused(status: StatusCode, refusal: Answer, with: (&str, String)) -> Response {
    (
        status,
        Json(json!({ "error": refusal.error, "message": refusal.message, with.0: with.1 })),
    )
        .into_response()
}

async fn hand_over(
    State(handovers): State<OldPayoutHandovers>,
    Path(payment): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let admin = settlement_site::highest_role(&headers) == Some(SettlementRole::Admin);
    if staff::requester(&headers) != Requester::AdminConsole || !admin {
        return NEEDS_AN_ADMIN.answer(StatusCode::FORBIDDEN);
    }
    let Ok(payment_id) = payment.parse::<i64>() else {
        return NO_SUCH_PAYMENT.answer(StatusCode::NOT_FOUND);
    };
    let fields: HandoverSent = match read(&headers, &body) {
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
    let ended = match handovers.hand_over(payment_id, run_id, &reason).await {
        Ok(ended) => ended,
        Err(HandoverFailed::Database(failure)) => {
            database::noted(&failure);
            error!(payment_id, error = %failure, "The handover of a payout of the old sender could not be read or kept");
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
        Err(HandoverFailed::Store) => {
            error!(
                payment_id,
                "The flow was not told that the payout of payment {payment_id} is settled, so the same request tells it again"
            );
            return default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path());
        }
    };
    let payment_id = payment_id.to_string();
    match ended {
        Handover::HandedOver { run_id, at } => Json(json!({
            "decision": "HANDED_OVER", "paymentId": payment_id, "runId": run_id.to_string(),
            "handedOverAt": instant(&at),
        }))
        .into_response(),
        Handover::Raised { run_id, at } => Json(json!({
            "decision": "RAISED", "paymentId": payment_id, "runId": run_id.to_string(),
            "raisedAt": instant(&at),
        }))
        .into_response(),
        Handover::Settled { run_id, at } => Json(json!({
            "decision": "SETTLED", "paymentId": payment_id, "runId": run_id.to_string(),
            "settledAt": instant(&at),
        }))
        .into_response(),
        Handover::Refused { run_id, reason } => Json(json!({
            "decision": "REFUSED", "paymentId": payment_id, "runId": run_id.to_string(), "reason": reason,
        }))
        .into_response(),
        Handover::Asked { run_id, waits_for } => Json(json!({
            "decision": "ASKED", "paymentId": payment_id, "runId": run_id.to_string(), "waitsFor": waits_for,
        }))
        .into_response(),
        Handover::NotToHandOver(verdict) => refused(
            StatusCode::CONFLICT,
            NOT_TO_HAND_OVER,
            ("verdict", verdict.to_owned()),
        ),
        Handover::OfAnotherRun(run) => refused(
            StatusCode::CONFLICT,
            OF_ANOTHER_RUN,
            ("runId", run.to_string()),
        ),
        Handover::NoSuchPayment => NO_SUCH_PAYMENT.answer(StatusCode::NOT_FOUND),
    }
}
