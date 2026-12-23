use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    error::{Refusal as Answer, default_error},
    staff::{self, Requester},
};
use serde::Serialize;

use super::{Web, instant};
use crate::{
    adapter::settlement_site::{self, SettlementRole},
    application::PaymentUseCases,
    domain::{
        Activation, Cutover, FrozenStop, OpenPermit, PayoutAuthorityNow, PayoutAuthorityState,
    },
};

const NOT_AN_ADMIN: Answer = Answer {
    error: "HANDOVER_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin reads the payout authority.",
};

pub(super) fn routes<S: PaymentUseCases>() -> Router<Arc<Web<S>>> {
    Router::new()
        .route("/settlement/payout-authority", get(authority::<S>))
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
        new_effects_admitted: now.state == PayoutAuthorityState::Money,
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
