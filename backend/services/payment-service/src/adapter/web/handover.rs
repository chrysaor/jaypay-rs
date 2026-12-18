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
    body::Sent,
    error::{Refusal as Answer, default_error},
    staff::{self, ReasonSent, Requester},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Web, instant, read, review_reason};
use crate::{
    adapter::settlement_site::roles_named,
    application::{Paused, PaymentUseCases},
    domain::{Cutover, FrozenStop, OpenPermit, PayoutAuthorityNow, PayoutAuthorityState},
};

pub const ADMIN_OF_THE_SETTLEMENT: &str = "settlement-admin";
const LONGEST_ENVIRONMENT: usize = 64;

const NOT_AN_ADMIN: Answer = Answer {
    error: "HANDOVER_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin pauses, holds or ends the handover of the payout authority.",
};

pub(super) fn routes<S: PaymentUseCases>() -> Router<Arc<Web<S>>> {
    Router::new()
        .route("/payout-authority", get(authority::<S>))
        .route("/payout-authority/pause", post(pause::<S>))
}

fn admin(headers: &HeaderMap) -> Result<(), Box<Response>> {
    let named = roles_named(headers)
        .iter()
        .any(|role| role == ADMIN_OF_THE_SETTLEMENT);
    if staff::requester(headers) == Requester::AdminConsole && named {
        Ok(())
    } else {
        Err(Box::new(NOT_AN_ADMIN.answer(StatusCode::FORBIDDEN)))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FrozenStopDetail<'a> {
    stop_id: i64,
    command_key: String,
    cause: &'static str,
    merchant_id: Option<String>,
    stopped_at: &'a str,
    stopped_by: Option<&'a str>,
    reason_code: Option<&'a str>,
    reason: &'a str,
    reference: Option<&'a str>,
}

impl<'a> From<&'a FrozenStop> for FrozenStopDetail<'a> {
    fn from(stop: &'a FrozenStop) -> Self {
        Self {
            stop_id: stop.stop_id,
            command_key: stop.command_key(),
            cause: stop.cause.as_str(),
            merchant_id: stop.merchant_id.map(|id| id.to_string()),
            stopped_at: &stop.stopped_at,
            stopped_by: stop.stopped_by.as_deref(),
            reason_code: stop.reason_code.as_deref(),
            reason: &stop.reason,
            reference: stop.reference.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CutoverDetail<'a> {
    cutover_id: String,
    source_digest: &'a str,
    environment: &'a str,
    paused_at: String,
    paused_by: &'a str,
    held_by: Option<&'a str>,
    stops: Vec<FrozenStopDetail<'a>>,
}

impl<'a> From<&'a Cutover> for CutoverDetail<'a> {
    fn from(cutover: &'a Cutover) -> Self {
        Self {
            cutover_id: cutover.id.to_string(),
            source_digest: &cutover.source_digest,
            environment: &cutover.environment,
            paused_at: instant(&cutover.paused_at),
            paused_by: &cutover.paused_by,
            held_by: cutover.held_by.as_deref(),
            stops: cutover.source.iter().map(FrozenStopDetail::from).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenPermitDetail<'a> {
    permit_id: i64,
    effect: &'static str,
    payment_id: i64,
    request_id: &'a str,
    executor: &'a str,
    opened_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthorityDetail<'a> {
    authority: &'static str,
    new_effects_admitted: bool,
    drained: bool,
    cutover: Option<CutoverDetail<'a>>,
    open_permits: Vec<OpenPermitDetail<'a>>,
}

fn detail<'a>(now: &'a PayoutAuthorityNow, permits: &'a [OpenPermit]) -> AuthorityDetail<'a> {
    AuthorityDetail {
        authority: now.state.as_str(),
        new_effects_admitted: now.state != PayoutAuthorityState::Cutover,
        drained: permits.is_empty(),
        cutover: now.cutover.as_ref().map(CutoverDetail::from),
        open_permits: permits
            .iter()
            .map(|permit| OpenPermitDetail {
                permit_id: permit.id,
                effect: permit.effect.as_str(),
                payment_id: permit.payment_id,
                request_id: &permit.request_id,
                executor: &permit.executor,
                opened_at: instant(&permit.opened_at),
            })
            .collect(),
    }
}

async fn authority<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.payout_authority().await {
        Ok((now, permits)) => Json(detail(&now, &permits)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PauseSent {
    #[serde(default)]
    environment: Sent<String>,
    #[serde(default)]
    evidence: Option<Value>,
    #[serde(flatten)]
    reason: ReasonSent,
}

async fn pause<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    let sent: PauseSent = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&sent.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let environment = sent
        .environment
        .read()
        .ok()
        .flatten()
        .map(|environment| environment.trim().to_owned())
        .filter(|environment| {
            !environment.is_empty() && environment.chars().count() <= LONGEST_ENVIRONMENT
        });
    let (Some(environment), Some(evidence @ Value::Object(_))) = (environment, sent.evidence)
    else {
        return Answer {
            error: "INVALID_HANDOVER",
            message: "Send environment, at most 64 characters, and evidence, an object that says which processes and jobs of payment-service were checked before the pause.",
        }
        .answer(StatusCode::BAD_REQUEST);
    };
    match web
        .payments
        .pause_payout_authority(environment, evidence.to_string(), reason)
        .await
    {
        Ok(Paused::Now(cutover)) | Ok(Paused::Before(cutover)) => {
            Json(CutoverDetail::from(&cutover)).into_response()
        }
        Ok(Paused::HandedOver) => Answer {
            error: "PAYOUT_AUTHORITY_HANDED_OVER",
            message: "money-service holds the authority over the stops of the payouts, so there is nothing to pause.",
        }
        .answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}
