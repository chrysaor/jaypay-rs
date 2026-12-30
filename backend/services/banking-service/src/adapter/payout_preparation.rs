use std::sync::Arc;

use axum::{
    Json, Router,
    body::{Bytes, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use jaypay_common::{
    body,
    error::{Refusal, default_error},
    instant,
    service_identity::DirectPeer,
    staff::{self, ReasonSent},
};
use jaypay_id::PayoutPublicId;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::types::Uuid;
use time::{Date, format_description::well_known::Iso8601};

use super::{
    dispatch_grant::{CancelAsked, CancelRequest, Client, Inquired, Prepared},
    payout_attempt::{Batch, Control},
};
use crate::{NAME, PAYOUT_BATCH_AMOUNT_MAX, domain::CURRENCY};

pub fn routes(client: Client) -> Router {
    Router::new()
        .route("/banking/payout-batches/prepare", post(prepare))
        .route("/banking/payout-batches/inquire", post(inquire))
        .route(
            "/banking/payout-batches/{batchId}/cancel-requests",
            post(ask_to_cancel).get(asked_to_cancel),
        )
        .with_state(Arc::new(client))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preparation {
    batch_id: String,
    merchant_id: String,
    payout_day: String,
    amount: i64,
    currency: String,
    control_incarnation: String,
    control_revision: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inquiry {
    batch_id: String,
}

fn canonical_uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
}

fn batch_named(value: &str) -> Option<PayoutPublicId> {
    PayoutPublicId::try_from(canonical_uuid(value)?).ok()
}

fn day_named(value: &str) -> Option<Date> {
    Date::parse(value, &Iso8601::DATE)
        .ok()
        .filter(|day| day.to_string() == value)
}

impl Preparation {
    fn batch(&self) -> Option<Batch> {
        if self.currency != CURRENCY
            || !(1..=PAYOUT_BATCH_AMOUNT_MAX).contains(&self.amount)
            || self.control_revision <= 0
        {
            return None;
        }
        let merchant_id = self
            .merchant_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == self.merchant_id)?;
        Some(Batch {
            batch_id: batch_named(&self.batch_id)?,
            merchant_id,
            payout_day: day_named(&self.payout_day)?,
            amount: self.amount,
            control: Control {
                incarnation: canonical_uuid(&self.control_incarnation)?,
                revision: self.control_revision,
            },
        })
    }
}

async fn payment_request<T: DeserializeOwned>(request: Request) -> Result<T, StatusCode> {
    if !request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches(NAME, "payment-service"))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 4096)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    body::read(&parts.headers, &bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

fn not_kept(failure: &sqlx::Error) -> StatusCode {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "A payout batch was not answered, and the same request can be sent again");
    StatusCode::SERVICE_UNAVAILABLE
}

async fn prepare(
    State(client): State<Arc<Client>>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let batch = payment_request::<Preparation>(request)
        .await?
        .batch()
        .ok_or(StatusCode::BAD_REQUEST)?;
    match client
        .prepare(&batch)
        .await
        .map_err(|failure| not_kept(&failure))?
    {
        Prepared::Accepted => Ok(StatusCode::ACCEPTED),
        Prepared::Refused => Err(StatusCode::CONFLICT),
    }
}

async fn inquire(
    State(client): State<Arc<Client>>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let batch_id = batch_named(&payment_request::<Inquiry>(request).await?.batch_id)
        .ok_or(StatusCode::BAD_REQUEST)?;
    match client
        .inquire(batch_id)
        .await
        .map_err(|failure| not_kept(&failure))?
    {
        Inquired::Answered => Ok(StatusCode::ACCEPTED),
        Inquired::Unknown => Err(StatusCode::NOT_FOUND),
        Inquired::OfAnotherTransfer => Err(StatusCode::CONFLICT),
    }
}

const NOT_FOUND: Refusal = Refusal {
    error: "PAYOUT_BATCH_NOT_FOUND",
    message: "The banking service keeps no transfer of a payout batch with this id.",
};
const NOT_SENT: Refusal = Refusal {
    error: "PAYOUT_BATCH_NOT_SENT",
    message: "Nothing shows that the transfer of this batch was sent to the bank, so there is nothing to cancel and it can still be sent.",
};
const OUTCOME_PROVEN: Refusal = Refusal {
    error: "PAYOUT_BATCH_OUTCOME_PROVEN",
    message: "The bank proved what became of the transfer of this batch, and the ledger is told. A cancel changes nothing.",
};
const OF_ANOTHER_TRANSFER: Refusal = Refusal {
    error: "PAYOUT_REQUEST_OF_ANOTHER_TRANSFER",
    message: "Another transfer of the banking service carries the request id of this batch, so a person reads both before anything is cancelled.",
};

fn shown(asked: &CancelRequest) -> Value {
    json!({
        "cancelId": asked.cancel_id.to_string(),
        "batchId": asked.batch_id.as_uuid().to_string(),
        "answer": asked.answer,
        "cancelledNumber": asked.cancelled_number.map(|number| number.to_string()),
        "askedBy": asked.staff,
        "reasonCode": asked.reason_code,
        "reason": asked.reason,
        "reference": asked.reference,
        "askedAt": instant::text(asked.asked_at),
    })
}

fn not_asked(path: &str, failure: &sqlx::Error) -> Response {
    jaypay_common::database::noted(failure);
    tracing::warn!(error = %failure, "A cancel of a payout batch was not kept, and the same request can be sent again");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

async fn ask_to_cancel(
    State(client): State<Arc<Client>>,
    uri: Uri,
    Path(id): Path<String>,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let path = uri.path();
    let sent: ReasonSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(path),
    };
    let by = match staff::staff_reason(sent, &headers) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    let Some(batch_id) = batch_named(&id) else {
        return NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    match client.ask_to_cancel(batch_id, &by).await {
        Ok(CancelAsked::Asked(asked)) => (StatusCode::CREATED, Json(shown(&asked))).into_response(),
        Ok(CancelAsked::Unknown) => NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Ok(CancelAsked::NotSent) => NOT_SENT.answer(StatusCode::CONFLICT),
        Ok(CancelAsked::OutcomeProven) => OUTCOME_PROVEN.answer(StatusCode::CONFLICT),
        Ok(CancelAsked::OfAnotherTransfer) => OF_ANOTHER_TRANSFER.answer(StatusCode::CONFLICT),
        Err(failure) => not_asked(path, &failure),
    }
}

async fn asked_to_cancel(
    State(client): State<Arc<Client>>,
    uri: Uri,
    Path(id): Path<String>,
) -> Response {
    let Some(batch_id) = batch_named(&id) else {
        return NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    match client.asked_to_cancel(batch_id).await {
        Ok(Some(requests)) => Json(json!({
            "cancelRequests": requests.asked.iter().map(shown).collect::<Vec<_>>(),
            "cancelledNumber": requests.cancelled_number.map(|number| number.to_string()),
        }))
        .into_response(),
        Ok(None) => NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(failure) => not_asked(uri.path(), &failure),
    }
}
