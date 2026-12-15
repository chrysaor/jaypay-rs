use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    bank_ids::LONGEST_RECHARGE_REQUEST_ID,
    body::{self, BodyRefused, Sent, Whole},
    consumer::Handler,
    database,
    error::default_error,
    parked::{self, ParkedRecords},
};
use outlast::outbox::Wake;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tracing::{error, info};

use super::{
    flow::Flow,
    top_up::{Begun, StartError, TopUp, TopUpOrder},
};

pub const AMOUNT_MAX: u64 = 10_000_000;
const LONGEST_NUMBER: usize = 18;
const LONGEST_BANK_FIELD: usize = 100;

pub struct TopUps {
    pub open: bool,
    pub pool: PgPool,
    pub saga: TopUp,
    pub flow: Flow,
    pub steps: Option<Wake>,
}

pub fn routes(top_ups: Arc<TopUps>) -> Router {
    Router::new()
        .route("/wallet/top-ups", post(start_top_up))
        .with_state(top_ups)
}

pub fn parked<H: Handler>(records: ParkedRecords, handler: Arc<H>) -> Router {
    Router::new()
        .route("/wallet/parked-records", get(parked::open::<H>))
        .route(
            "/wallet/parked-records/{topic}/{partition}/{offset}/process-again",
            post(parked::process_again::<H>),
        )
        .route(
            "/wallet/parked-records/{topic}/{partition}/{offset}/close",
            post(parked::close::<H>),
        )
        .with_state(parked::Reader::new(records, handler))
}

#[derive(Serialize)]
struct Refusal {
    error: &'static str,
    message: String,
}

enum Refused {
    Body(BodyRefused),
    Rejected(Refusal),
    Conflict(Refusal),
    Unavailable,
}

impl Refused {
    fn answer(self, path: &str) -> Response {
        match self {
            Self::Body(refused) => refused.answer(path),
            Self::Rejected(refusal) => (StatusCode::BAD_REQUEST, Json(refusal)).into_response(),
            Self::Conflict(refusal) => (StatusCode::CONFLICT, Json(refusal)).into_response(),
            Self::Unavailable => default_error(StatusCode::SERVICE_UNAVAILABLE, path),
        }
    }
}

fn rejected(error: &'static str, message: impl Into<String>) -> Refused {
    Refused::Rejected(Refusal {
        error,
        message: message.into(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopUpSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    membership_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    bank_name: Sent<String>,
    #[serde(default)]
    bank_account_number: Sent<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpAnswer {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
}

fn well_formed_request_id(value: &str) -> bool {
    (1..=LONGEST_RECHARGE_REQUEST_ID).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn well_formed_number(value: &str) -> bool {
    (1..=LONGEST_NUMBER).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn bank_field(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty() && value.chars().count() <= LONGEST_BANK_FIELD)
}

fn order_of(sent: TopUpSent) -> Result<TopUpOrder, Refused> {
    let unreadable = |_| Refused::Body(BodyRefused::Unreadable);
    let request_id = sent
        .request_id
        .read()
        .map_err(unreadable)?
        .filter(|value| well_formed_request_id(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_REQUEST_ID",
                format!("Send a requestId of 1 to {LONGEST_RECHARGE_REQUEST_ID} letters, digits, '-' or '_'."),
            )
        })?;
    let member = sent
        .membership_id
        .read()
        .map_err(unreadable)?
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_MEMBERSHIP_ID",
                "Send the membershipId as a member number.",
            )
        })?;
    let amount = sent
        .amount
        .read()
        .map_err(unreadable)?
        .and_then(|amount| amount.up_to(AMOUNT_MAX))
        .and_then(|amount| i64::try_from(amount).ok())
        .ok_or_else(|| {
            rejected(
                "INVALID_AMOUNT",
                format!("Send an amount that is a whole number from 1 to {AMOUNT_MAX}."),
            )
        })?;
    let bank = (
        bank_field(sent.bank_name.read().map_err(unreadable)?),
        bank_field(sent.bank_account_number.read().map_err(unreadable)?),
    );
    let (Some(bank_name), Some(bank_account)) = bank else {
        return Err(rejected(
            "INVALID_BANK_ACCOUNT",
            "Send the bankName and the bankAccountNumber of the account to charge.",
        ));
    };
    Ok(TopUpOrder::new(
        &request_id,
        &member,
        amount,
        &bank_name,
        &bank_account,
    ))
}

async fn start_top_up(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    match started(&top_ups, &headers, &sent).await {
        Ok(answer) => Json(answer).into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

async fn started(
    top_ups: &TopUps,
    headers: &HeaderMap,
    sent: &[u8],
) -> Result<TopUpAnswer, Refused> {
    if !top_ups.open {
        return Err(Refused::Conflict(Refusal {
            error: "TOP_UPS_NOT_OPEN",
            message: "wallet-service does not start top-ups yet, and nothing changed.".to_owned(),
        }));
    }
    let order = order_of(body::read(headers, sent).map_err(Refused::Body)?)?;
    let unavailable = |failure: sqlx::Error| {
        database::noted(&failure);
        error!(error = %failure, "A top-up could not be recorded");
        Refused::Unavailable
    };
    let mut transaction = top_ups.pool.begin().await.map_err(unavailable)?;
    let begun = top_ups.saga.start(&mut transaction, order.clone()).await;
    let (first, status) = match begun {
        Ok(Begun::Started) => {
            transaction.commit().await.map_err(unavailable)?;
            info!(
                request_id = order.request_id,
                membership_id = order.member,
                "A top-up started"
            );
            top_ups.flow.requested(&order);
            if let Some(steps) = &top_ups.steps {
                steps.wake();
            }
            (order, "PENDING")
        }
        Ok(Begun::Repeated(first)) => {
            transaction.rollback().await.map_err(unavailable)?;
            let status = first.stage.status();
            (first.order, status)
        }
        Err(StartError::RequestIdReused { first }) => {
            info!(
                request_id = first.request_id,
                "A top-up was refused, because its requestId names another order"
            );
            return Err(Refused::Conflict(Refusal {
                error: "REQUEST_ID_REUSED",
                message: "The requestId names a top-up of another member, amount or bank account, and nothing changed.".to_owned(),
            }));
        }
        Err(StartError::Saga(failure)) => {
            if let outlast::saga::Error::Database(failure) = &failure {
                database::noted(failure);
            }
            error!(error = %failure, "A top-up could not be recorded");
            return Err(Refused::Unavailable);
        }
    };
    Ok(TopUpAnswer {
        request_id: first.request_id,
        membership_id: first.member,
        amount: first.amount,
        status,
    })
}
