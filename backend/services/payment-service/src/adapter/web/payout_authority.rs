use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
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

use super::{
    INVALID_REQUEST, Served, Settling, instant, read, review_reason,
    settlement::{CONTROL_NOT_READ, ControlBlockDetail},
};
use crate::{
    adapter::settlement_site::{self, SettlementRole},
    application::{AdoptionRefused, IncarnationAdoption, PaymentUseCases, SettlementUseCases},
    domain::{
        Activation, Cutover, FrozenStop, MoneyControl, OpenPermit, PayoutAuthorityNow,
        PayoutAuthorityState, adoption::AdoptionRecord,
    },
};

const NOT_AN_ADMIN: Answer = Answer {
    error: "HANDOVER_NEEDS_AN_ADMIN",
    message: "Only a staff member with the role settlement-admin reads the payout authority or adopts an incarnation of the payout control.",
};

const NOTHING_ADOPTED_YET: Answer = Answer {
    error: "NOTHING_ADOPTED_YET",
    message: "This service adopted no payout control of money-service, so it adopts no incarnation in place of one. Nothing changed.",
};

const NOT_THE_INCARNATION_KEPT: Answer = Answer {
    error: "NOT_THE_INCARNATION_KEPT",
    message: "This service keeps another incarnation than from, so nothing changed. incarnation names the one it keeps.",
};

const NOT_THE_INCARNATION_OF_THE_CONTROL: Answer = Answer {
    error: "NOT_THE_INCARNATION_OF_THE_CONTROL",
    message: "The payout control of money-service is of another incarnation than to, so nothing changed. incarnation names the one it answered.",
};

const CONTROL_NOT_ENFORCED: Answer = Answer {
    error: "PAYOUT_CONTROL_NOT_ENFORCED",
    message: "money-service does not enforce its payout control, so its incarnation is not adopted and nothing changed.",
};

const NO_RECONCILIATION_OF_THE_INCARNATION: Answer = Answer {
    error: "NO_RECONCILIATION_OF_THE_INCARNATION",
    message: "No reconciliation of the ledger completed for this incarnation of the payout control yet, so it is not adopted and nothing changed.",
};

const PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION: Answer = Answer {
    error: "PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION",
    message: "No stop of every payout by a staff member is open in money-service, so the incarnation is not adopted and nothing changed. Stop every payout first.",
};

const STOPS_NOT_PUT_BACK: Answer = Answer {
    error: "STOPS_NOT_PUT_BACK",
    message: "A merchant whose payouts were stopped at the last read of the control this service kept has no open block now, so the incarnation is not adopted and nothing changed. merchantIds names each one.",
};

const ADOPTED: &str = "ADOPTED";
const ADOPTED_BEFORE: &str = "ADOPTED_BEFORE";

pub(super) fn routes<S: PaymentUseCases, P: SettlementUseCases>() -> Router<Served<S, P>> {
    Router::new()
        .route("/settlement/payout-authority", get(authority::<P>))
        .route("/settlement/payout-authority/adoption", post(adopt::<P>))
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

async fn authority<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    match settlement.payout_authority().await {
        Ok((now, permits)) => Json(detail(&now, &permits)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdoptionSent {
    #[serde(default)]
    from: Sent<String>,
    #[serde(default)]
    to: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

fn incarnation(sent: Sent<String>) -> Option<String> {
    let named = sent.read().ok().flatten()?;
    uuid::Uuid::parse_str(&named)
        .ok()
        .map(|incarnation| incarnation.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdoptionDetail<'a> {
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<&'a str>,
    to: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence_read_at: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocks: Option<Vec<ControlBlockDetail<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adopted_by: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adopted_at: Option<String>,
}

fn adopted_now<'a>(from: &'a str, control: &'a MoneyControl) -> AdoptionDetail<'a> {
    AdoptionDetail {
        outcome: ADOPTED,
        from: Some(from),
        to: &control.incarnation,
        revision: Some(control.revision),
        evidence_read_at: control.evidence_read_at.as_deref(),
        blocks: Some(
            control
                .blocks
                .iter()
                .map(ControlBlockDetail::from)
                .collect(),
        ),
        adopted_by: None,
        adopted_at: None,
    }
}

fn adopted_before<'a>(to: &'a str, record: Option<&'a AdoptionRecord>) -> AdoptionDetail<'a> {
    AdoptionDetail {
        outcome: ADOPTED_BEFORE,
        from: record.and_then(|record| record.from.as_deref()),
        to,
        revision: None,
        evidence_read_at: None,
        blocks: None,
        adopted_by: record.map(|record| record.staff.as_str()),
        adopted_at: record.map(|record| instant(&record.adopted_at)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdoptionRefusal {
    error: &'static str,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    incarnation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    merchant_ids: Option<Vec<String>>,
}

fn not_adopted(
    refusal: Answer,
    incarnation: Option<String>,
    merchants: Option<Vec<i64>>,
) -> Response {
    (
        StatusCode::CONFLICT,
        Json(AdoptionRefusal {
            error: refusal.error,
            message: refusal.message,
            incarnation,
            merchant_ids: merchants.map(|merchants| merchants.iter().map(i64::to_string).collect()),
        }),
    )
        .into_response()
}

async fn adopt<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refused) = admin(&headers) {
        return *refused;
    }
    let fields: AdoptionSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let (Some(from), Some(to)) = (incarnation(fields.from), incarnation(fields.to)) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    match settlement.adopt_incarnation(&from, &to, reason).await {
        Ok(IncarnationAdoption::Now(control)) => Json(adopted_now(&from, &control)).into_response(),
        Ok(IncarnationAdoption::Before(record)) => {
            Json(adopted_before(&to, record.as_ref())).into_response()
        }
        Err(AdoptionRefused::NothingAdoptedYet) => not_adopted(NOTHING_ADOPTED_YET, None, None),
        Err(AdoptionRefused::AnotherKept(kept)) => {
            not_adopted(NOT_THE_INCARNATION_KEPT, Some(kept), None)
        }
        Err(AdoptionRefused::ControlNotRead) => {
            CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(AdoptionRefused::NotOfTheControl(answered)) => {
            not_adopted(NOT_THE_INCARNATION_OF_THE_CONTROL, Some(answered), None)
        }
        Err(AdoptionRefused::NotEnforced) => not_adopted(CONTROL_NOT_ENFORCED, None, None),
        Err(AdoptionRefused::NoReconciliation(answered)) => {
            not_adopted(NO_RECONCILIATION_OF_THE_INCARNATION, Some(answered), None)
        }
        Err(AdoptionRefused::PayoutsNotStopped) => {
            not_adopted(PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION, None, None)
        }
        Err(AdoptionRefused::StopsNotPutBack(merchants)) => {
            not_adopted(STOPS_NOT_PUT_BACK, None, Some(merchants))
        }
        Err(AdoptionRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}
