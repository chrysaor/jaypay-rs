use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    body::{self, BodyRefused, Sent},
    database,
    error::{Refusal, default_error},
    paging::Page,
    staff::{self, ReasonSent},
};
use serde::Deserialize;
use serde_json::json;
use tracing::{error, info};

use crate::adapter::{
    ledger_findings::{Finding, LedgerFindings, Refused, Shown, Sides},
    settlement_site,
};

const INVALID_STATE: Refusal = Refusal {
    error: "INVALID_STATE",
    message: "Send state as open, the default, accepted, not-compared, still-open or all.",
};

const ACCEPTED_WITHOUT_EVIDENCE: Refusal = Refusal {
    error: "EVIDENCE_REQUIRED",
    message: "Send in reference where the evidence for accepting this finding is kept, 1 to 200 characters.",
};

pub fn routes(findings: LedgerFindings) -> Router {
    Router::new()
        .route("/payment/ledger-findings", get(listed))
        .route("/payment/ledger-findings/{findingId}/actions", get(actions))
        .route("/payment/ledger-findings/{findingId}/accept", post(accept))
        .route(
            "/payment/ledger-findings/{findingId}/withdraw",
            post(withdraw),
        )
        .route("/payment/ledger-passes", get(passes))
        .with_state(Arc::new(findings))
}

fn unavailable(failure: sqlx::Error, path: &str) -> Response {
    database::noted(&failure);
    error!(error = %failure, "The findings of the check of the payments against the ledger could not be read or acted on");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

fn refused(refused: Refused, path: &str) -> Response {
    let (error, message) = match refused {
        Refused::Unknown => {
            return Refusal {
                error: "FINDING_NOT_FOUND",
                message: "No finding of the check of the payments against the ledger has this id.",
            }
            .answer(StatusCode::NOT_FOUND);
        }
        Refused::NeedsASettlementManager => {
            return Refusal {
                error: "FINDING_NEEDS_A_SETTLEMENT_MANAGER",
                message: "This finding stops payouts, so only an operator who also has the role settlement-manager or settlement-admin accepts it. Nothing changed.",
            }
            .answer(StatusCode::FORBIDDEN);
        }
        Refused::Database(failure) => return unavailable(failure, path),
        Refused::Cleared => (
            "FINDING_CLEARED",
            "A later pass no longer found this difference, so there is nothing to accept or to withdraw.",
        ),
        Refused::NoDifference => (
            "FINDING_NOT_ACCEPTABLE",
            "This payment or refund was not compared or has not ended, so there is no difference to accept. The next pass looks at it again.",
        ),
        Refused::EvidenceCut => (
            "FINDING_EVIDENCE_CUT",
            "What this finding shows was cut at its longest length, so a later change behind the cut would not be seen. Mend what differs.",
        ),
        Refused::Changed => (
            "FINDING_CHANGED",
            "The finding does not show the paymentService and the ledger that were sent, so nothing changed. Read it again.",
        ),
        Refused::AlreadyAccepted => (
            "FINDING_ALREADY_ACCEPTED",
            "This finding is accepted as it is now, so nothing changed. Read who accepted it.",
        ),
        Refused::NotAccepted => (
            "FINDING_NOT_ACCEPTED",
            "The last action on this finding accepted nothing, so there is nothing to withdraw.",
        ),
    };
    info!(path, error, "An action on a finding was refused");
    Refusal { error, message }.answer(StatusCode::CONFLICT)
}

fn finding_id(sent: &str) -> Result<i64, Refused> {
    sent.parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or(Refused::Unknown)
}

fn state_asked(query: &[(String, String)]) -> Option<Shown> {
    let mut states = query
        .iter()
        .filter(|(name, _)| name == "state")
        .map(|(_, state)| state.as_str());
    match (states.next(), states.next()) {
        (None, _) => Some(Shown::Open),
        (Some(state), None) => Shown::named(state),
        _ => None,
    }
}

fn acted_on(acted: Result<Finding, Refused>, headers: &HeaderMap, path: &str) -> Response {
    match acted {
        Ok(finding) => Json(finding.for_a_reader(staff::names_staff(headers))).into_response(),
        Err(why) => refused(why, path),
    }
}

async fn listed(
    State(findings): State<Arc<LedgerFindings>>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(shown) = state_asked(&query) else {
        return INVALID_STATE.answer(StatusCode::BAD_REQUEST);
    };
    let page = match Page::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match findings.listed(shown, &page).await {
        Ok(listed) => {
            let names_staff = staff::names_staff(&headers);
            let findings: Vec<Finding> = listed
                .items
                .into_iter()
                .map(|finding| finding.for_a_reader(names_staff))
                .collect();
            Json(json!({"findings": findings, "nextBefore": listed.next_before})).into_response()
        }
        Err(failure) => unavailable(failure, uri.path()),
    }
}

async fn actions(
    State(findings): State<Arc<LedgerFindings>>,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let page = match Page::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let listing = async {
        findings
            .actions(finding_id(&id)?, &page, staff::names_staff(&headers))
            .await
    };
    match listing.await {
        Ok(listed) => {
            Json(json!({"actions": listed.items, "nextBefore": listed.next_before})).into_response()
        }
        Err(why) => refused(why, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptSent {
    #[serde(default)]
    reason: Sent<String>,
    #[serde(default)]
    reason_code: Sent<String>,
    #[serde(default)]
    reference: Sent<String>,
    #[serde(default)]
    payment_service: Sent<String>,
    #[serde(default)]
    ledger: Sent<String>,
}

async fn accept(
    State(findings): State<Arc<LedgerFindings>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let path = uri.path();
    let sent: AcceptSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(path),
    };
    let (Ok(payment_service), Ok(ledger)) = (sent.payment_service.read(), sent.ledger.read())
    else {
        return BodyRefused::Unreadable.answer(path);
    };
    let reason = ReasonSent {
        reason: sent.reason,
        reason_code: sent.reason_code,
        reference: sent.reference,
    };
    let by = match staff::staff_reason(reason, &headers) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    if by.reference.is_none() {
        return ACCEPTED_WITHOUT_EVIDENCE.answer(StatusCode::BAD_REQUEST);
    }
    let shown = Sides {
        payment_service,
        ledger,
    };
    let role = settlement_site::highest_role(&headers);
    let accepting = async { findings.accept(finding_id(&id)?, &shown, &by, role).await };
    acted_on(accepting.await, &headers, path)
}

async fn withdraw(
    State(findings): State<Arc<LedgerFindings>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let sent: ReasonSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let by = match staff::staff_reason(sent, &headers) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    let withdrawing = async { findings.withdraw(finding_id(&id)?, &by).await };
    acted_on(withdrawing.await, &headers, uri.path())
}

async fn passes(
    State(findings): State<Arc<LedgerFindings>>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let page = match Page::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match findings.passes(&page).await {
        Ok(listed) => {
            Json(json!({"passes": listed.items, "nextBefore": listed.next_before})).into_response()
        }
        Err(failure) => unavailable(failure, uri.path()),
    }
}
