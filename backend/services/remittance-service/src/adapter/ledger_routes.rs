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
    staff::{self, ReasonSent, StaffReason},
};
use serde::Deserialize;
use serde_json::json;
use tracing::{error, info};

use super::ledger_findings::{Finding, LedgerFindings, Refused, Shown, Sides};

const INVALID_STATE: Refusal = Refusal {
    error: "INVALID_STATE",
    message: "Send state as open, the default, accepted, not-compared or all.",
};

const ACCEPTED_WITHOUT_EVIDENCE: Refusal = Refusal {
    error: "EVIDENCE_REQUIRED",
    message: "Send in reference where the evidence for accepting this finding is kept, 1 to 200 characters.",
};

pub fn routes(findings: LedgerFindings) -> Router {
    Router::new()
        .route("/remittance/ledger-findings", get(listed))
        .route(
            "/remittance/ledger-findings/{findingId}/actions",
            get(actions),
        )
        .route(
            "/remittance/ledger-findings/{findingId}/accept",
            post(accept),
        )
        .route(
            "/remittance/ledger-findings/{findingId}/withdraw",
            post(withdraw),
        )
        .route("/remittance/ledger-passes", get(passes))
        .with_state(Arc::new(findings))
}

fn unavailable(failure: sqlx::Error, path: &str) -> Response {
    database::noted(&failure);
    error!(error = %failure, "The check of the remittances against the ledger could not be read or an action on it recorded");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

fn refused(refused: Refused, path: &str) -> Response {
    let (error, message) = match refused {
        Refused::Unknown => {
            return Refusal {
                error: "FINDING_NOT_FOUND",
                message: "No finding of the check of the remittances against the ledger has this id.",
            }
            .answer(StatusCode::NOT_FOUND);
        }
        Refused::Database(failure) => return unavailable(failure, path),
        Refused::Cleared => (
            "FINDING_CLEARED",
            "A later pass no longer found this difference, so there is nothing to accept or to withdraw.",
        ),
        Refused::NotJudged => (
            "FINDING_NOT_ACCEPTABLE",
            "This remittance was not compared, so there is no difference to accept. The next pass looks at it again.",
        ),
        Refused::NotShownWhole => (
            "FINDING_NOT_ACCEPTABLE",
            "No step of a pass has asked the ledger for all the entries under this id, so the finding may not show every entry. Read it again after a pass that did.",
        ),
        Refused::EvidenceCut => (
            "FINDING_EVIDENCE_CUT",
            "What this finding shows was cut at its longest length, so a later change behind the cut would not be seen. Mend what differs.",
        ),
        Refused::Changed => (
            "FINDING_CHANGED",
            "The finding does not show the remittanceService and the ledger that were sent, so nothing changed. Read it again.",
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
        Err(refusal) => refused(refusal, path),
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
            let found: Vec<Finding> = listed
                .items
                .into_iter()
                .map(|finding| finding.for_a_reader(names_staff))
                .collect();
            Json(json!({"findings": found, "nextBefore": listed.next_before})).into_response()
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
        Err(refusal) => refused(refusal, uri.path()),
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
    remittance_service: Sent<String>,
    #[serde(default)]
    ledger: Sent<String>,
}

fn reason_sent(
    headers: &HeaderMap,
    sent: &Bytes,
    path: &str,
) -> Result<StaffReason, Box<Response>> {
    let sent: ReasonSent =
        body::read(headers, sent).map_err(|refused| Box::new(refused.answer(path)))?;
    staff::staff_reason(sent, headers)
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
    let (Ok(remittance_service), Ok(ledger)) = (sent.remittance_service.read(), sent.ledger.read())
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
        remittance_service,
        ledger,
    };
    let accepting = async { findings.accept(finding_id(&id)?, &shown, &by).await };
    acted_on(accepting.await, &headers, path)
}

async fn withdraw(
    State(findings): State<Arc<LedgerFindings>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let by = match reason_sent(&headers, &sent, uri.path()) {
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
        Ok((listed, waiting)) => Json(
            json!({"passes": listed.items, "nextBefore": listed.next_before, "listed": waiting}),
        )
        .into_response(),
        Err(failure) => unavailable(failure, uri.path()),
    }
}
