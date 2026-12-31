use axum::{
    Json, Router,
    extract::{Request, State},
    http::StatusCode,
    routing::get,
};
use jaypay_common::{database::Database, instant::text, staff};
use serde::Deserialize;
use serde_json::{Value, json};

use super::payout_receipt::{called_by, canonical_uuid, read_up_to};
use crate::adapter::payout_reservation::{
    ClosedUnderTheStop, Closing, SingleGrantClosure, close_single_grants_under_the_stop,
    single_grant_closure,
};

const PAYMENT: &str = "payment-service";
const MOST_BYTES_OF_A_CLOSING: usize = 8 * 1024;

pub fn single_grant_closure_routes(database: Database) -> Router {
    Router::new()
        .route(
            "/ledger/payouts/single-grant-closure",
            get(read).post(close),
        )
        .with_state(database)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClosingSent {
    run_id: String,
    staff: String,
    reason_code: String,
    reason: String,
    #[serde(default)]
    reference: Option<String>,
}

struct ClosingAsked {
    run_id: uuid::Uuid,
    staff: String,
    reason_code: String,
    reason: String,
    reference: Option<String>,
}

impl ClosingSent {
    fn asked(self) -> Option<ClosingAsked> {
        let trimmed = |text: &str, longest: usize| {
            let text = text.trim();
            (!text.is_empty() && text.chars().count() <= longest).then(|| text.to_owned())
        };
        let reference = match self.reference.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(reference) => Some(trimmed(reference, staff::LONGEST_REFERENCE)?),
        };
        Some(ClosingAsked {
            run_id: canonical_uuid(&self.run_id).ok()?,
            staff: trimmed(&self.staff, staff::LONGEST_STAFF)?,
            reason_code: trimmed(&self.reason_code, 64)?,
            reason: trimmed(&self.reason, staff::LONGEST_REASON)?,
            reference,
        })
    }
}

fn not_answered(failure: &sqlx::Error) -> StatusCode {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "The closure of the single grant was not answered, and the same request can be sent again");
    StatusCode::SERVICE_UNAVAILABLE
}

fn shown(closure: &SingleGrantClosure) -> Value {
    json!({
        "closedAt": text(closure.closed_at), "staff": closure.staff,
        "reasonCode": closure.reason_code, "reference": closure.reference,
        "service": closure.service,
    })
}

async fn close(
    State(database): State<Database>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    let asked = read_up_to::<ClosingSent>(request, PAYMENT, MOST_BYTES_OF_A_CLOSING)
        .await?
        .asked()
        .ok_or(StatusCode::BAD_REQUEST)?;
    let by = Closing {
        staff: &asked.staff,
        reason_code: &asked.reason_code,
        reason: &asked.reason,
        reference: asked.reference.as_deref(),
        service: PAYMENT,
    };
    let answer = close_single_grants_under_the_stop(&database, &by)
        .await
        .map_err(|failure| not_answered(&failure))?;
    match answer {
        ClosedUnderTheStop::Closed(closure) => {
            tracing::warn!(
                run = %asked.run_id,
                asked_by = asked.staff,
                closed_by = closure.staff,
                "The single grant of a payout is closed for good, by {} at {}, and no payout of one payment is granted again",
                closure.staff,
                text(closure.closed_at)
            );
            let mut shown = shown(&closure);
            shown["decision"] = json!("CLOSED");
            Ok(Json(shown))
        }
        ClosedUnderTheStop::PayoutsNotStopped => {
            tracing::warn!(
                run = %asked.run_id,
                asked_by = asked.staff,
                "The single grant of a payout is not closed, because the staff did not stop every payout"
            );
            Ok(Json(
                json!({"decision": "REFUSED", "reason": "PAYOUTS_NOT_STOPPED"}),
            ))
        }
        ClosedUnderTheStop::ControlNotRead => Err(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn read(
    State(database): State<Database>,
    request: Request,
) -> Result<Json<Value>, StatusCode> {
    called_by(&request, PAYMENT)?;
    let read = single_grant_closure(&database)
        .await
        .map_err(|failure| not_answered(&failure))?;
    let mut answer = match &read.closure {
        None => json!({"closed": false}),
        Some(closure) => {
            let mut shown = shown(closure);
            shown["closed"] = json!(true);
            shown["refused"] = json!(closure.refused);
            shown["lastRefusedAt"] = json!(closure.last_refused_at.map(text));
            shown["lastRefusedAttemptKey"] = json!(closure.last_refused_attempt_key);
            shown
        }
    };
    answer["payoutsStoppedByTheStaff"] = json!(read.stopped_by_the_staff);
    Ok(Json(answer))
}
