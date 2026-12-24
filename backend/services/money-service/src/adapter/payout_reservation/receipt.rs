use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_common::{body, database::Database, service_identity::DirectPeer};
use serde::Deserialize;

use super::{
    ConfirmedMovement, Prepared, commit_movement, confirmed_movement, eligible, lock_budget,
};
use crate::{
    adapter::payout_control::lock_obligation,
    domain::{CURRENCY, Entry, PayoutObligation, well_formed_request_id},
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
    match record(&database, &movement).await {
        Ok(true) => StatusCode::OK,
        Ok(false) => StatusCode::CONFLICT,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn record(database: &Database, movement: &ConfirmedMovement) -> Result<bool, sqlx::Error> {
    let mut tx = lock_budget(database).await?;
    let payment_id = movement.payment_id.to_string();
    let entry_key = Entry::payout_key(&payment_id);
    lock_obligation(&mut tx, &entry_key).await?;
    let confirmation = format!("confirmed:{entry_key}");
    if let Some(prior) = confirmed_movement(&mut tx, &confirmation).await? {
        return Ok(&prior == movement);
    }
    let Some((debit_request_id, merchant_id, owed, offset, control_revision)) =
        sqlx::query_as::<_, (String, String, i64, i64, i64)>(
            "SELECT debit_request_id, merchant_id::text, owed, offset_kept, control_revision
             FROM payout_obligation WHERE payment_id = $1 AND entry_key = $2
               AND provenance = 'LIVE' AND control_revision > 0",
        )
        .bind(movement.payment_id)
        .bind(&entry_key)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(false);
    };
    let binding = PayoutObligation {
        payment_id,
        debit_request_id,
        merchant_id,
        owed,
        offset,
        entry_key,
        control_revision: Some(control_revision),
    };
    let attempt = Prepared {
        payment_id: movement.payment_id,
        merchant_id: movement.merchant_id,
        account_id: movement.account_id,
        amount: movement.amount,
        currency: &movement.currency,
        attempt_key: &movement.attempt_key,
    };
    if !eligible(
        &mut tx,
        &binding,
        &attempt,
        movement.transaction_number,
        None,
    )
    .await?
    {
        return Ok(false);
    }
    commit_movement(
        tx,
        &binding,
        movement.payment_id,
        movement.amount,
        movement.transaction_number,
    )
    .await
}
