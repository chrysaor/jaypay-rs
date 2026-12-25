use std::sync::Arc;

use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_common::{body, service_identity::DirectPeer};
use serde::Deserialize;
use sqlx::types::Uuid;

use super::{
    dispatch_grant::{Client, Decision, Fence},
    payout_attempt::Attempt,
};
use crate::{AMOUNT_MAX, NAME, domain::CURRENCY};

pub fn routes(client: Client) -> Router {
    Router::new()
        .route("/banking/payouts/prepare", post(prepare))
        .with_state(Arc::new(client))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preparation {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    amount: i64,
    currency: String,
    attempt_key: String,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
}

fn positive(value: &str) -> Result<i64, StatusCode> {
    value
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .ok_or(StatusCode::BAD_REQUEST)
}

impl Preparation {
    fn terms(&self) -> Result<(Attempt<'_>, Fence), StatusCode> {
        if self.currency != CURRENCY
            || !(1..=AMOUNT_MAX).contains(&self.amount)
            || self.attempt_key != format!("settlement-{}", self.payment_id)
            || self.obligation_revision <= 0
            || self.control_revision < self.obligation_revision
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let incarnation = Uuid::parse_str(&self.control_incarnation)
            .ok()
            .filter(|id| !id.is_nil() && id.to_string() == self.control_incarnation)
            .ok_or(StatusCode::BAD_REQUEST)?;
        Ok((
            Attempt {
                payment_id: positive(&self.payment_id)?,
                merchant_id: positive(&self.merchant_id)?,
                account_id: positive(&self.account_id)?,
                amount: self.amount,
                currency: &self.currency,
                attempt_key: &self.attempt_key,
            },
            Fence {
                incarnation,
                revision: self.control_revision,
                obligation_revision: self.obligation_revision,
            },
        ))
    }
}

async fn prepare(
    State(client): State<Arc<Client>>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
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
    let preparation: Preparation =
        body::read(&parts.headers, &bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    let (attempt, fence) = preparation.terms()?;
    match client.prepare(&attempt, fence).await {
        Ok(Decision::GrantedNow | Decision::InquireOnly) => Ok(StatusCode::ACCEPTED),
        Ok(Decision::Refused) => Err(StatusCode::CONFLICT),
        Err(_) => Err(StatusCode::SERVICE_UNAVAILABLE),
    }
}
