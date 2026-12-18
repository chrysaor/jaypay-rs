use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    middleware,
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
    adapter::settlement_site::{self, SettlementRole},
    application::{HandedOver, HandoverTerms, Paused, PaymentUseCases},
    domain::{
        Activation, Cutover, FrozenStop, OpenPermit, PayoutAuthorityNow, PayoutAuthorityState,
    },
};

const LONGEST_ENVIRONMENT: usize = 64;

const NOT_AN_ADMIN: Answer = Answer {
    error: "HANDOVER_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin pauses, holds or ends the handover of the payout authority.",
};

pub(super) fn routes<S: PaymentUseCases>() -> Router<Arc<Web<S>>> {
    Router::new()
        .route("/settlement/payout-authority", get(authority::<S>))
        .route("/settlement/payout-authority/pause", post(pause::<S>))
        .route(
            "/settlement/payout-authority/activation",
            post(activation::<S>),
        )
        .route("/settlement/payout-authority/hold", post(hold::<S>))
        .route(
            "/settlement/payout-authority/hold/release",
            post(release::<S>),
        )
        .route(
            "/settlement/payout-authority/permits/{permitId}/retirement",
            post(retirement::<S>),
        )
        .route_layer(middleware::from_fn(settlement_site::admit))
}

fn admin(headers: &HeaderMap) -> Result<(), Box<Response>> {
    let named = settlement_site::highest_role(headers) == Some(SettlementRole::Admin);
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
    activation: Option<ActivationDetail<'a>>,
    open_permits: Vec<OpenPermitDetail<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivationDetail<'a> {
    activation_key: &'a str,
    cutover_id: String,
    source_digest: &'a str,
    environment: &'a str,
    incarnation: &'a str,
    activation_revision: i64,
    run_id: i64,
    evidence_max_age_seconds: i32,
    activated_at: &'a str,
}

impl<'a> From<&'a Activation> for ActivationDetail<'a> {
    fn from(kept: &'a Activation) -> Self {
        Self {
            activation_key: &kept.activation_key,
            cutover_id: kept.cutover_id.to_string(),
            source_digest: &kept.source_digest,
            environment: &kept.environment,
            incarnation: &kept.incarnation,
            activation_revision: kept.activation_revision,
            run_id: kept.run_id,
            evidence_max_age_seconds: kept.evidence_max_age_seconds,
            activated_at: &kept.activated_at,
        }
    }
}

fn permits(permits: &[OpenPermit]) -> Vec<OpenPermitDetail<'_>> {
    permits
        .iter()
        .map(|permit| OpenPermitDetail {
            permit_id: permit.id,
            effect: permit.effect.as_str(),
            payment_id: permit.payment_id,
            request_id: &permit.request_id,
            executor: &permit.executor,
            opened_at: instant(&permit.opened_at),
        })
        .collect()
}

fn detail<'a>(now: &'a PayoutAuthorityNow, permits: &'a [OpenPermit]) -> AuthorityDetail<'a> {
    AuthorityDetail {
        authority: now.state.as_str(),
        new_effects_admitted: now.state != PayoutAuthorityState::Cutover,
        drained: permits.is_empty(),
        cutover: now.cutover.as_ref().map(CutoverDetail::from),
        activation: now.activation.as_ref().map(ActivationDetail::from),
        open_permits: self::permits(permits),
    }
}

async fn authority<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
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
            (1..=LONGEST_ENVIRONMENT).contains(&environment.len())
                && environment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        });
    let (Some(environment), Some(evidence @ Value::Object(_))) = (environment, sent.evidence)
    else {
        return Answer {
            error: "INVALID_HANDOVER",
            message: "Send environment, 1 to 64 letters, digits, hyphens and underscores of ASCII, and evidence, an object that says which processes and jobs of payment-service were checked before the pause.",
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

const SHORTEST_EVIDENCE_AGE: i32 = 60;
const LONGEST_EVIDENCE_AGE: i32 = 86_400;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationSent {
    #[serde(default)]
    evidence_max_age_seconds: Sent<i32>,
    #[serde(default)]
    empty_ledger_accepted: Sent<bool>,
    #[serde(default)]
    preflight: Option<Value>,
    #[serde(flatten)]
    reason: ReasonSent,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HandoverStopped<'a> {
    error: &'static str,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answered_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answered_error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answered_message: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_permits: Option<Vec<OpenPermitDetail<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activation: Option<ActivationDetail<'a>>,
}

impl HandoverStopped<'_> {
    fn of(error: &'static str, message: &'static str) -> Self {
        Self {
            error,
            message,
            step: None,
            answered_status: None,
            answered_error: None,
            answered_message: None,
            open_permits: None,
            activation: None,
        }
    }
}

const NOT_PAUSED: Answer = Answer {
    error: "PAYOUT_AUTHORITY_NOT_PAUSED",
    message: "The authority over the stops of the payouts is not paused for a handover, so there is nothing to hand over, hold or retire.",
};

const HELD: Answer = Answer {
    error: "HANDOVER_HELD",
    message: "A staff member holds the handover of the payout authority, so it does not go on until the hold is released.",
};

async fn activation<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    let sent: ActivationSent = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&sent.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let age = sent
        .evidence_max_age_seconds
        .read()
        .ok()
        .flatten()
        .filter(|age| (SHORTEST_EVIDENCE_AGE..=LONGEST_EVIDENCE_AGE).contains(age));
    let empty = sent
        .empty_ledger_accepted
        .read()
        .ok()
        .map(Option::unwrap_or_default);
    let (
        Some(evidence_max_age_seconds),
        Some(empty_ledger_accepted),
        Some(preflight @ Value::Object(_)),
    ) = (age, empty, sent.preflight)
    else {
        return Answer {
            error: "INVALID_HANDOVER",
            message: "Send evidenceMaxAgeSeconds, 60 to 86400, preflight, an object that says what was checked before the activation, and emptyLedgerAccepted as true or false when it is sent.",
        }
        .answer(StatusCode::BAD_REQUEST);
    };
    let handed = web
        .payments
        .hand_payout_authority_over(
            HandoverTerms {
                evidence_max_age_seconds,
                empty_ledger_accepted,
                preflight: preflight.to_string(),
            },
            reason,
        )
        .await;
    match handed {
        Ok(HandedOver::Finalized(kept)) => Json(ActivationDetail::from(kept.as_ref())).into_response(),
        Ok(HandedOver::NotPaused) => NOT_PAUSED.answer(StatusCode::CONFLICT),
        Ok(HandedOver::Held) => HELD.answer(StatusCode::CONFLICT),
        Ok(HandedOver::PermitsOpen(open)) => (
            StatusCode::CONFLICT,
            Json(HandoverStopped {
                open_permits: Some(permits(&open)),
                ..HandoverStopped::of(
                    "PAYOUT_EFFECTS_NOT_DRAINED",
                    "A ledger entry or a bank send of a payout that was permitted before the pause has not reported back, and the bank does not hold its request, so the handover waits for it or for a staff member to retire its permit with evidence.",
                )
            }),
        )
            .into_response(),
        Ok(HandedOver::ActivatedForAnotherHandover(kept)) => (
            StatusCode::CONFLICT,
            Json(HandoverStopped {
                activation: Some(ActivationDetail::from(kept.as_ref())),
                ..HandoverStopped::of(
                    "ACTIVATED_FOR_ANOTHER_HANDOVER",
                    "money-service keeps an activation that is not of this handover or not of the control row it enforces now, so this handover does not end by itself.",
                )
            }),
        )
            .into_response(),
        Ok(HandedOver::NotAnswered(step)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HandoverStopped {
                step: Some(step.name()),
                ..HandoverStopped::of(
                    "HANDOVER_NOT_ANSWERED",
                    "money-service did not answer a step of the handover. Nothing was decided here, and the same request goes on from what money-service kept.",
                )
            }),
        )
            .into_response(),
        Ok(HandedOver::Refused {
            step,
            status,
            error,
            message,
        }) => (
            StatusCode::CONFLICT,
            Json(HandoverStopped {
                step: Some(step.name()),
                answered_status: Some(status),
                answered_error: Some(&error),
                answered_message: Some(&message),
                ..HandoverStopped::of(
                    "HANDOVER_REFUSED",
                    "money-service refused a step of the handover, so the authority stays paused here and money-service enforces nothing new.",
                )
            }),
        )
            .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Deserialize)]
struct ReasonOnly {
    #[serde(flatten)]
    reason: ReasonSent,
}

async fn held<S: PaymentUseCases>(
    web: Arc<Web<S>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    held: bool,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    let sent: ReasonOnly = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&sent.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    match web.payments.hold_payout_handover(held, reason).await {
        Ok(Some(cutover)) => Json(CutoverDetail::from(&cutover)).into_response(),
        Ok(None) => NOT_PAUSED.answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn hold<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    held(web, uri, headers, body, true).await
}

async fn release<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    held(web, uri, headers, body, false).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Retired {
    permit_id: i64,
    retired: bool,
}

async fn retirement<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(permit): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    let sent: ReasonOnly = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&sent.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let Ok(permit_id) = permit.parse::<i64>() else {
        return default_error(StatusCode::NOT_FOUND, uri.path());
    };
    if reason.reference.is_none() {
        return Answer {
            error: "INVALID_HANDOVER",
            message: "Send reference, which names the evidence of what became of the effect of this permit, that the receiver holds it or that it did not happen and will not, such as the ticket of the check with the bank or the entry in the ledger.",
        }
        .answer(StatusCode::BAD_REQUEST);
    }
    match web.payments.retire_payout_permit(permit_id, reason).await {
        Ok(true) => Json(Retired {
            permit_id,
            retired: true,
        })
        .into_response(),
        Ok(false) => Answer {
            error: "PERMIT_NOT_OPEN",
            message: "No open permit of a payout effect has this id while the authority is paused for a handover.",
        }
        .answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}
