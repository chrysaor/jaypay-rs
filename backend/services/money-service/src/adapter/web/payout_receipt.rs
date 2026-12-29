use crate::adapter::{
    payout_control::Control,
    payout_reservation::{Grant, record_cancellation, request_dispatch},
};
use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_common::{body, database::Database, service_identity::DirectPeer};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    adapter::payout_reservation::{
        ConfirmedMovement, Prepared, payout_outcome, record_evidence_hold, record_movement,
    },
    domain::{CURRENCY, PayoutClosing, well_formed_request_id},
};

pub fn movement_routes(database: Database) -> Router {
    Router::new()
        .route("/ledger/payouts/movements", post(receive))
        .route("/ledger/payouts/evidence-holds", post(hold))
        .with_state(database)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    transaction_number: String,
    #[serde(default)]
    return_number: body::Sent<String>,
    attempt_key: String,
    amount: i64,
    currency: String,
    outcome: String,
}

pub(super) fn positive(value: &str) -> Option<i64> {
    let number = value.parse::<i64>().ok()?;
    (number > 0 && number.to_string() == value).then_some(number)
}

impl Receipt {
    fn movement(self, outcome: &str) -> Option<ConfirmedMovement> {
        if self.outcome != outcome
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Terms {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: String,
    amount: i64,
    currency: String,
}

impl Terms {
    fn attempt(&self) -> Option<Prepared<'_>> {
        if self.currency != CURRENCY
            || self.amount <= 0
            || !well_formed_request_id(&self.attempt_key)
        {
            return None;
        }
        Some(Prepared {
            payment_id: positive(&self.payment_id)?,
            merchant_id: positive(&self.merchant_id)?,
            account_id: positive(&self.account_id)?,
            amount: self.amount,
            currency: &self.currency,
            attempt_key: &self.attempt_key,
        })
    }
}

pub(super) async fn read<T: serde::de::DeserializeOwned>(
    request: Request,
    caller: &str,
) -> Result<T, StatusCode> {
    read_up_to(request, caller, 4096).await
}

pub(super) async fn read_up_to<T: serde::de::DeserializeOwned>(
    request: Request,
    caller: &str,
    most_bytes: usize,
) -> Result<T, StatusCode> {
    called_by(&request, caller)?;
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, most_bytes)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    body::read(&parts.headers, &bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) fn called_by(request: &Request, caller: &str) -> Result<(), StatusCode> {
    request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches("money-service", caller))
        .then_some(())
        .ok_or(StatusCode::FORBIDDEN)
}

async fn receive(
    State(database): State<Database>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let receipt = read::<Receipt>(request, "banking-service").await?;
    if receipt.return_number.was_sent() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let movement = receipt.movement("LANDED").ok_or(StatusCode::BAD_REQUEST)?;
    Ok(response(record_movement(&database, &movement, None).await))
}

async fn returned(
    State(database): State<Database>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let receipt = read::<Receipt>(request, "banking-service").await?;
    let body::Sent::As(number) = &receipt.return_number else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let number = positive(number).ok_or(StatusCode::BAD_REQUEST)?;
    let original = receipt
        .movement("RETURNED")
        .ok_or(StatusCode::BAD_REQUEST)?;
    if number == original.transaction_number {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(response(
        record_movement(&database, &original, Some(number)).await,
    ))
}

async fn hold(
    State(database): State<Database>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let hold = read::<Terms>(request, "banking-service").await?;
    let attempt = hold.attempt().ok_or(StatusCode::BAD_REQUEST)?;
    Ok(response(record_evidence_hold(&database, &attempt).await))
}

fn response(result: Result<bool, sqlx::Error>) -> StatusCode {
    match result {
        Ok(true) => StatusCode::OK,
        Ok(false) => StatusCode::CONFLICT,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

pub fn dispatch_routes(database: Database) -> Router {
    Router::new()
        .route("/ledger/payouts/dispatch-grants", post(dispatch))
        .route("/ledger/payouts/returns", post(returned))
        .route("/ledger/payouts/outcome", post(outcome))
        .route("/ledger/payouts/cancellations", post(cancelled))
        .with_state(database)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Dispatch {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: String,
    amount: i64,
    currency: String,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
    call_id: String,
}

pub(super) fn canonical_uuid(value: &str) -> Result<Uuid, StatusCode> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
        .ok_or(StatusCode::BAD_REQUEST)
}

pub(super) fn named_call(value: &str) -> Result<(), StatusCode> {
    let call = canonical_uuid(value)?;
    (call.get_version_num() == 4 && call.get_variant() == uuid::Variant::RFC4122)
        .then_some(())
        .ok_or(StatusCode::BAD_REQUEST)
}

async fn dispatch(
    State(database): State<Database>,
    request: Request,
) -> Result<axum::Json<serde_json::Value>, StatusCode> {
    let body = read::<Dispatch>(request, "banking-service").await?;
    named_call(&body.call_id)?;
    if body.obligation_revision <= 0 || body.control_revision < body.obligation_revision {
        return Err(StatusCode::BAD_REQUEST);
    }
    let seen = Control {
        incarnation: canonical_uuid(&body.control_incarnation)?,
        revision: body.control_revision,
    };
    let terms = Terms {
        payment_id: body.payment_id,
        merchant_id: body.merchant_id,
        account_id: body.account_id,
        attempt_key: body.attempt_key,
        amount: body.amount,
        currency: body.currency,
    };
    let prepared = terms.attempt().ok_or(StatusCode::BAD_REQUEST)?;
    let reserved_at = match request_dispatch(&database, seen, body.obligation_revision, &prepared)
        .await
    {
        Ok(Grant::GrantedNow) => seen.revision,
        Ok(Grant::GrantedAgain { control_revision }) => control_revision,
        Ok(Grant::InquireOnly) => {
            return Ok(axum::Json(serde_json::json!({
                "callId": body.call_id, "attemptKey": terms.attempt_key, "decision": "INQUIRE_ONLY"
            })));
        }
        Ok(Grant::Refused) => return Err(StatusCode::CONFLICT),
        Err(_) => return Err(StatusCode::SERVICE_UNAVAILABLE),
    };
    Ok(axum::Json(serde_json::json!({
        "callId": body.call_id, "attemptKey": terms.attempt_key, "decision": "GRANTED_NOW",
        "controlRevision": reserved_at
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutcomeRequest {
    payment_id: String,
}

async fn outcome(
    State(database): State<Database>,
    request: Request,
) -> Result<axum::Json<serde_json::Value>, StatusCode> {
    let body = read::<OutcomeRequest>(request, "payment-service").await?;
    let payment_id = positive(&body.payment_id).ok_or(StatusCode::BAD_REQUEST)?;
    let result = payout_outcome(&database, payment_id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::CONFLICT)?;
    let movement = result.movement;
    let mut body = serde_json::json!({
        "paymentId": movement.payment_id.to_string(),
        "merchantId": movement.merchant_id.to_string(),
        "accountId": movement.account_id.to_string(),
        "attemptKey": movement.attempt_key,
        "amount": movement.amount,
        "currency": movement.currency,
        "transactionNumber": movement.transaction_number.to_string(),
        "controlIncarnation": result.control_incarnation.to_string(),
        "obligationRevision": result.obligation_revision,
        "outcome": match (result.closed_as, result.return_number) {
            (Some(closing), _) => closing.name(),
            (None, Some(_)) => "RETURNED",
            (None, None) => "CONFIRMED",
        }
    });
    if let Some(number) = result.return_number {
        body["returnNumber"] = serde_json::json!(number.to_string());
    }
    Ok(axum::Json(body))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cancellation {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: String,
    amount: i64,
    currency: String,
    transaction_number: String,
    outcome: String,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
}

async fn cancelled(
    State(database): State<Database>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let body = read::<Cancellation>(request, "banking-service").await?;
    let closing = PayoutClosing::named(&body.outcome).ok_or(StatusCode::BAD_REQUEST)?;
    if body.obligation_revision <= 0 || body.control_revision < body.obligation_revision {
        return Err(StatusCode::BAD_REQUEST);
    }
    let seen = Control {
        incarnation: canonical_uuid(&body.control_incarnation)?,
        revision: body.control_revision,
    };
    let number = positive(&body.transaction_number).ok_or(StatusCode::BAD_REQUEST)?;
    let terms = Terms {
        payment_id: body.payment_id,
        merchant_id: body.merchant_id,
        account_id: body.account_id,
        attempt_key: body.attempt_key,
        amount: body.amount,
        currency: body.currency,
    };
    let prepared = terms.attempt().ok_or(StatusCode::BAD_REQUEST)?;
    Ok(response(
        record_cancellation(
            &database,
            seen,
            body.obligation_revision,
            &prepared,
            number,
            closing,
        )
        .await,
    ))
}
