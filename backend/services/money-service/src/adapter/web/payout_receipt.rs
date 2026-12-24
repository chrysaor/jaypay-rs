use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_common::{body, database::Database, service_identity::DirectPeer};
use serde::Deserialize;

use crate::{
    adapter::payout_reservation::{ConfirmedMovement, record_movement},
    domain::{CURRENCY, well_formed_request_id},
};

pub fn movement_routes(database: Database) -> Router {
    Router::new()
        .route("/ledger/payouts/movements", post(receive))
        .with_state(database)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    transaction_number: String,
    attempt_key: String,
    amount: i64,
    currency: String,
    outcome: String,
}

fn positive(value: &str) -> Option<i64> {
    let number = value.parse::<i64>().ok()?;
    (number > 0 && number.to_string() == value).then_some(number)
}

impl Receipt {
    fn movement(self) -> Option<ConfirmedMovement> {
        if self.outcome != "LANDED"
            || self.currency != CURRENCY
            || self.amount <= 0
            || !well_formed_request_id(&self.attempt_key)
        {
            return None;
        }
        Some(ConfirmedMovement {
            payment_id: positive(&self.payment_id)?,
            merchant_id: positive(&self.merchant_id)?,
            account_id: positive(&self.account_id)?,
            transaction_number: positive(&self.transaction_number)?,
            attempt_key: self.attempt_key,
            amount: self.amount,
            currency: self.currency,
        })
    }
}

async fn receive(State(database): State<Database>, request: Request) -> StatusCode {
    if !request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches("money-service", "banking-service"))
    {
        return StatusCode::FORBIDDEN;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, 4096).await else {
        return StatusCode::BAD_REQUEST;
    };
    let Ok(receipt) = body::read::<Receipt>(&parts.headers, &bytes) else {
        return StatusCode::BAD_REQUEST;
    };
    let Some(movement) = receipt.movement() else {
        return StatusCode::BAD_REQUEST;
    };
    match record_movement(&database, &movement).await {
        Ok(true) => StatusCode::OK,
        Ok(false) => StatusCode::CONFLICT,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}
