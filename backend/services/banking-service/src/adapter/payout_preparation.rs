use std::sync::Arc;

use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_common::{body, service_identity::DirectPeer};
use jaypay_id::PayoutPublicId;
use serde::{Deserialize, de::DeserializeOwned};
use sqlx::types::Uuid;

use super::{
    dispatch_grant::{Client, Inquired, Prepared},
    payout_attempt::{Batch, Control},
};
use crate::{NAME, PAYOUT_BATCH_AMOUNT_MAX, domain::CURRENCY};

pub fn routes(client: Client) -> Router {
    Router::new()
        .route("/banking/payout-batches/prepare", post(prepare))
        .route("/banking/payout-batches/inquire", post(inquire))
        .with_state(Arc::new(client))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preparation {
    batch_id: String,
    merchant_id: String,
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
