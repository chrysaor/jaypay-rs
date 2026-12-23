use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use jaypay_common::{
    approval::Tiers,
    approval_book::{
        APPROVAL_ALREADY_OPEN, AloneAction, Approvals, EVIDENCE_REQUIRED, Gate, HttpAloneBook,
        NewApproval, Opened, gate, waiting_answer,
    },
    body::{self, BodyRefused, Sent},
    database,
    error::{Refusal, default_error},
    paging::Page,
    staff::{self, ReasonSent, StaffReason},
};
use jaypay_top_up_review::Refusal as Decided;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::{Instrument, error, info};

use super::{
    comparison::Handover,
    ledger_findings::{self, Finding, LedgerFindings, Shown, Sides},
    reviews::{self, Refused, ReviewCarry, Reviews},
};

pub type ReviewApprovals = Approvals<ReviewCarry>;

pub struct Staff {
    pub reviews: Arc<Reviews>,
    pub findings: LedgerFindings,
    pub approvals: Arc<ReviewApprovals>,
    pub tiers: Tiers,
    pub alone: HttpAloneBook,
    pub handover: Handover,
}

#[derive(Serialize)]
struct Answered {
    error: String,
    message: &'static str,
}

fn decided(refusal: Decided) -> &'static str {
    match refusal {
        Decided::NotOwnedHere => {
            "The ledger does not keep this top-up for wallet-service, so wallet-service settles nothing of it."
        }
        Decided::NotInReview => {
            "This top-up does not wait for a person, so nothing changed. Read the reviews again."
        }
        Decided::AnotherActionPending => {
            "Another action on this top-up began and did not end, so only that action finishes it. Send that action again."
        }
        Decided::ApprovalMissing => "This action needs an approval it does not have.",
        Decided::EvidenceConflicts => {
            "The bank answered both that the refund finished and that it refused it, so no route settles this top-up. Follow the runbook of the top-ups."
        }
        Decided::RefundedByTheBank => {
            "The bank finished the refund of this top-up, so it is not resolved as CHARGED. Resolve it as REFUNDED."
        }
        Decided::RefundNotSettled => {
            "The bank has not said how the refund of this top-up ended, so nothing changed. Ask the bank again first."
        }
        Decided::ChargeNotConfirmed => {
            "The bank does not confirm that the charge of this top-up moved money, so it is not resolved as CHARGED."
        }
        Decided::ChargeOfAnotherAmount => {
            "The bank moved another amount than this top-up asked for, so it is not resolved as CHARGED."
        }
        Decided::NotHeldOnTheLedger => {
            "The ledger does not hold the money of this top-up, so nothing changed. Compare the top-up with the ledger."
        }
    }
}

fn refused(refused: Refused, path: &str) -> Response {
    let conflict = |error: String, message: &'static str| {
        (StatusCode::CONFLICT, Json(Answered { error, message })).into_response()
    };
    match refused {
        Refused::Unknown => Refusal {
            error: "TOP_UP_NOT_FOUND",
            message: "wallet-service knows no top-up with this requestId.",
        }
        .answer(StatusCode::NOT_FOUND),
        Refused::Decided(refusal) => Refusal {
            error: refusal.name(),
            message: decided(refusal),
        }
        .answer(StatusCode::CONFLICT),
        Refused::Running => Refusal {
            error: "REVIEW_ACTION_RUNNING",
            message: "Another action on this top-up has not ended, so nothing changed. Send the request again in five minutes.",
        }
        .answer(StatusCode::CONFLICT),
        Refused::ByTheLedger(error) => conflict(
            error,
            "The ledger refused to settle this top-up, so nothing changed. Compare the top-up with the ledger.",
        ),
        Refused::RefundNotReleased(_) => Refusal {
            error: "REFUND_NOT_RELEASED",
            message: "The bank finished the refund and the ledger did not release what it holds. The answer of the bank is recorded, and this top-up is resolved as CHARGED no more. Ask again once the ledger can release it.",
        }
        .answer(StatusCode::CONFLICT),
        Refused::NotConfirmed(_) => Refusal {
            error: "NOT_CONFIRMED",
            message: "Another service did not answer, so the action is not confirmed. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Refused::Unavailable => default_error(StatusCode::SERVICE_UNAVAILABLE, path),
    }
}

fn unavailable(failure: sqlx::Error, path: &str) -> Response {
    database::noted(&failure);
    error!(error = %failure, "An action of staff on the top-ups could not be read or recorded");
    default_error(StatusCode::SERVICE_UNAVAILABLE, path)
}

async fn apart_from_the_request<T: Send + 'static>(
    action: impl Future<Output = Result<T, Refused>> + Send + 'static,
) -> Result<T, Refused> {
    tokio::spawn(action.in_current_span())
        .await
        .unwrap_or_else(|stopped| {
            error!(error = %stopped, "An action on a top-up in review stopped before it ended");
            Err(Refused::Unavailable)
        })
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

pub async fn listed(State(staff): State<Arc<Staff>>, uri: Uri) -> Response {
    match staff.reviews.listed().await {
        Ok(list) => Json(list).into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub async fn investigated(
    State(staff): State<Arc<Staff>>,
    Path(request_id): Path<String>,
    uri: Uri,
) -> Response {
    match staff.reviews.investigated(&request_id).await {
        Ok(found) => Json(found).into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveSent {
    #[serde(default)]
    outcome: Sent<String>,
    #[serde(default)]
    reason: Sent<String>,
    #[serde(default)]
    reason_code: Sent<String>,
    #[serde(default)]
    reference: Sent<String>,
}

pub async fn resolve(
    State(staff): State<Arc<Staff>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let sent: ResolveSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(resolution) = sent
        .outcome
        .read()
        .ok()
        .flatten()
        .and_then(|name| reviews::resolution_named(&name))
    else {
        return Refusal {
            error: "INVALID_OUTCOME",
            message: "Send the outcome REFUNDED or CHARGED.",
        }
        .answer(StatusCode::BAD_REQUEST);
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
        return EVIDENCE_REQUIRED.answer(StatusCode::BAD_REQUEST);
    }
    let amount = match staff
        .reviews
        .amount_to_resolve(&request_id, resolution)
        .await
    {
        Ok(amount) => amount,
        Err(refusal) => return refused(refusal, uri.path()),
    };
    let subject = reviews::subject(&request_id);
    match staff.approvals.book.open_on(&subject).await {
        Ok(None) => {}
        Ok(Some(_)) => return APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT),
        Err(failure) => return unavailable(failure, uri.path()),
    }
    let action = AloneAction {
        staff: &by.staff,
        amount,
        service: reviews::SERVICE,
        action: reviews::RESOLVE,
        subject: &subject,
    };
    if let Gate::NeedsApproval(needed, why) = gate(staff.tiers, &staff.alone, &action).await {
        let new = NewApproval {
            action: reviews::RESOLVE,
            subject,
            amount,
            needed,
            why,
            reason: by,
            detail: json!({
                "requestId": request_id,
                "outcome": reviews::resolution_name(resolution),
            }),
        };
        return match staff.approvals.book.open(&new).await {
            Ok(Opened::Waiting(request)) => waiting_answer(&request),
            Ok(Opened::AlreadyOpen(_)) => APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT),
            Err(failure) => unavailable(failure, uri.path()),
        };
    }
    let resolving = async move {
        staff
            .reviews
            .resolve(&request_id, resolution, &by, None)
            .await
    };
    match apart_from_the_request(resolving).await {
        Ok(acted) => Json(acted).into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub async fn ask_again(
    State(staff): State<Arc<Staff>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let by = match reason_sent(&headers, &sent, uri.path()) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    let asking = async move { staff.reviews.ask_again(&request_id, &by).await };
    match apart_from_the_request(asking).await {
        Ok(acted) => Json(acted).into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub async fn comparisons(State(staff): State<Arc<Staff>>, uri: Uri) -> Response {
    let read = async {
        Ok::<_, sqlx::Error>((
            staff.handover.shown(None).await?,
            staff.handover.certification().await?,
        ))
    };
    match read.await {
        Ok((shown, certification)) => {
            Json(json!({"comparisons": shown, "certification": certification})).into_response()
        }
        Err(failure) => unavailable(failure, uri.path()),
    }
}

pub async fn compare(State(staff): State<Arc<Staff>>, uri: Uri, headers: HeaderMap) -> Response {
    let Some(asked_by) = staff::staff_named(&headers) else {
        return staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    };
    let comparison_id = match staff.handover.begin(Some(asked_by)).await {
        Ok(comparison_id) => comparison_id,
        Err(failure) => return unavailable(failure, uri.path()),
    };
    let comparing = async move {
        if let Err(failure) = staff.handover.finish(comparison_id).await {
            error!(comparison_id, error = %failure, "Could not record how a comparison of the handover ended, so the next one records it as failed");
        }
    };
    tokio::spawn(comparing.in_current_span());
    (
        StatusCode::ACCEPTED,
        Json(json!({"comparisonId": comparison_id})),
    )
        .into_response()
}

const INVALID_STATE: Refusal = Refusal {
    error: "INVALID_STATE",
    message: "Send state as open, the default, accepted, not-compared or all.",
};

const ACCEPTED_WITHOUT_EVIDENCE: Refusal = Refusal {
    error: "EVIDENCE_REQUIRED",
    message: "Send in reference where the evidence for accepting this finding is kept, 1 to 200 characters.",
};

fn finding_refused(refused: ledger_findings::Refused, path: &str) -> Response {
    use ledger_findings::Refused;
    let (error, message) = match refused {
        Refused::Unknown => {
            return Refusal {
                error: "FINDING_NOT_FOUND",
                message: "No finding of the check of the top-ups against the ledger has this id.",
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
            "This top-up was not compared, so there is no difference to accept. The next pass looks at it again.",
        ),
        Refused::NotShownWhole => (
            "FINDING_NOT_ACCEPTABLE",
            "The pass that saw this finding last has not walked the whole ledger, so the finding may not show every entry. Read it again after a pass that did.",
        ),
        Refused::EvidenceCut => (
            "FINDING_EVIDENCE_CUT",
            "What this finding shows was cut at its longest length, so a later change behind the cut would not be seen. Mend what differs.",
        ),
        Refused::Changed => (
            "FINDING_CHANGED",
            "The finding does not show the walletService and the ledger that were sent, so nothing changed. Read it again.",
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

fn finding_id(sent: &str) -> Result<i64, ledger_findings::Refused> {
    sent.parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or(ledger_findings::Refused::Unknown)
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

fn acted_on(
    acted: Result<Finding, ledger_findings::Refused>,
    headers: &HeaderMap,
    path: &str,
) -> Response {
    match acted {
        Ok(finding) => Json(finding.for_a_reader(staff::names_staff(headers))).into_response(),
        Err(refused) => finding_refused(refused, path),
    }
}

pub async fn findings(
    State(staff): State<Arc<Staff>>,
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
    match staff.findings.listed(shown, &page).await {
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

pub async fn actions_on_a_finding(
    State(staff): State<Arc<Staff>>,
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
        staff
            .findings
            .actions(finding_id(&id)?, &page, staff::names_staff(&headers))
            .await
    };
    match listing.await {
        Ok(listed) => {
            Json(json!({"actions": listed.items, "nextBefore": listed.next_before})).into_response()
        }
        Err(refused) => finding_refused(refused, uri.path()),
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
    wallet_service: Sent<String>,
    #[serde(default)]
    ledger: Sent<String>,
}

pub async fn accept_a_finding(
    State(staff): State<Arc<Staff>>,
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
    let (Ok(wallet_service), Ok(ledger)) = (sent.wallet_service.read(), sent.ledger.read()) else {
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
        wallet_service,
        ledger,
    };
    let accepting = async { staff.findings.accept(finding_id(&id)?, &shown, &by).await };
    acted_on(accepting.await, &headers, path)
}

pub async fn withdraw_an_acceptance(
    State(staff): State<Arc<Staff>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    let by = match reason_sent(&headers, &sent, uri.path()) {
        Ok(by) => by,
        Err(answer) => return *answer,
    };
    let withdrawing = async { staff.findings.withdraw(finding_id(&id)?, &by).await };
    acted_on(withdrawing.await, &headers, uri.path())
}

pub async fn passes(
    State(staff): State<Arc<Staff>>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let page = match Page::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match staff.findings.passes(&page).await {
        Ok(listed) => {
            Json(json!({"passes": listed.items, "nextBefore": listed.next_before})).into_response()
        }
        Err(failure) => unavailable(failure, uri.path()),
    }
}
