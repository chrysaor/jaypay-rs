use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    approval::Tiers,
    approval_book::{
        APPROVAL_ALREADY_OPEN, AloneAction, Gate, HttpAloneBook, NewApproval, Opened, gate,
        waiting_answer,
    },
    body::{self, Whole},
    customer::may_act_for,
    error::{Refusal as Answer, default_error},
    paging::{HistoryPage, Mark, QueuePage},
    service_identity::DirectPeer,
    staff::{self, ReasonSent, StaffReason},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    RemittanceApprovals,
    adapter::approvals,
    application::{Acted, RemittanceRefused, RemittanceUseCases, Review, ReviewRefused},
    domain::{
        BankAccount, MembershipId, NewRemittance, Reason, ReasonCode, Receiver, RefundRefusal,
        Refusal, Remittance, RequestId, ReviewActionKind, ReviewReason, Status,
    },
};

const BANK_FIELD_MAX: usize = 64;

const INVALID_REQUEST: Answer = Answer {
    error: "INVALID_REQUEST",
    message: "Send a JSON body with the fields this endpoint documents.",
};

pub struct StaffGate {
    pub tiers: Tiers,
    pub alone: HttpAloneBook,
    pub approvals: Arc<RemittanceApprovals>,
}

struct Web<S> {
    remittances: Arc<S>,
    amount_max: i64,
    gate: StaffGate,
    transfer_proofs: bool,
}

pub fn routes<S: RemittanceUseCases>(
    remittances: Arc<S>,
    amount_max: i64,
    gate: StaffGate,
    transfer_proofs: bool,
) -> Router {
    Router::new()
        .route("/remittance/request", post(request::<S>))
        .route("/remittance/transfer-proof", post(transfer_proof::<S>))
        .route("/remittance/reviews", get(reviews::<S>))
        .route("/remittance/reviews/{remittanceId}/retry", post(retry::<S>))
        .route(
            "/remittance/reviews/{remittanceId}/refund",
            post(refund_by_hand::<S>),
        )
        .route(
            "/remittance/reviews/{remittanceId}/confirm-bank-mismatch",
            post(confirm_bank_mismatch::<S>),
        )
        .route(
            "/remittance/reviews/{remittanceId}/close-as-paid",
            post(close_as_paid::<S>),
        )
        .route(
            "/remittance/reviews/{remittanceId}/close-as-not-paid",
            post(close_as_not_paid::<S>),
        )
        .route(
            "/remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid",
            post(acknowledge_refunded_but_paid::<S>),
        )
        .route(
            "/remittance/reviews/{remittanceId}/close-refused-refund",
            post(close_refused_refund::<S>),
        )
        .route("/remittance/{membershipId}", get(history::<S>))
        .with_state(Arc::new(Web {
            remittances,
            amount_max,
            gate,
            transfer_proofs,
        }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProofRequest {
    remittance_id: String,
}

async fn transfer_proof<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    peer: Option<axum::Extension<DirectPeer>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !web.transfer_proofs {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !peer.is_some_and(|peer| peer.matches(crate::NAME, "banking-service")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let request: ProofRequest = match body::read(&headers, &body) {
        Ok(request) => request,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(id) = uuid::Uuid::parse_str(&request.remittance_id) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    if id.to_string() != request.remittance_id {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    }
    let proof = match web.remittances.transfer_proof(id).await {
        Ok(Some(proof)) => proof,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let (Some(bank), Some(account)) = (
        bank_field(Some(proof.destination.bank_name)),
        bank_field(Some(proof.destination.account_number)),
    ) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if !(1..=web.amount_max).contains(&proof.amount) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({
        "remittanceId": id.to_string(),
        "requestId": proof.request_id,
        "destinationBank": bank,
        "destinationAccount": account,
        "amount": proof.amount,
    }))
    .into_response()
}

#[derive(Serialize)]
struct Rejected {
    error: &'static str,
    message: String,
}

fn rejected(error: &'static str, message: impl Into<String>) -> Rejected {
    Rejected {
        error,
        message: message.into(),
    }
}

impl IntoResponse for Rejected {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(self)).into_response()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemittanceDetail<'a> {
    remittance_id: String,
    request_id: &'a str,
    from_membership_id: &'a str,
    remittance_type: u8,
    to_membership_id: Option<&'a str>,
    to_bank_name: Option<&'a str>,
    to_bank_account_number: Option<&'a str>,
    amount: i64,
    remittance_status: &'static str,
    requested_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClosedDetail<'a> {
    #[serde(flatten)]
    remittance: RemittanceDetail<'a>,
    decided_by: &'static str,
    outcome: &'static str,
    bank_answer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refund_refusal: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refunded_by: Option<&'a str>,
}

impl<'a> From<&'a Acted> for ClosedDetail<'a> {
    fn from(acted: &'a Acted) -> Self {
        Self {
            remittance: RemittanceDetail::from(&acted.remittance),
            decided_by: if acted.outcome.decided_by_the_bank() {
                "BANK"
            } else if acted.outcome.decided_by_the_ledger() {
                "LEDGER"
            } else {
                "STAFF"
            },
            outcome: acted.outcome.as_str(),
            bank_answer: acted.remittance.bank.answer.as_deref(),
            refund_refusal: acted.remittance.refund.refusal.map(RefundRefusal::as_str),
            refunded_by: acted.remittance.refund.refunded_by.as_deref(),
        }
    }
}

impl<'a> From<&'a Remittance> for RemittanceDetail<'a> {
    fn from(remittance: &'a Remittance) -> Self {
        let request = &remittance.request;
        let (remittance_type, to_membership_id, to_bank_name, to_bank_account_number) =
            match &request.receiver {
                Receiver::Member(member) => (0, Some(member.as_str()), None, None),
                Receiver::BankAccount(account) => (
                    1,
                    None,
                    Some(account.bank_name.as_str()),
                    Some(account.account_number.as_str()),
                ),
            };
        Self {
            remittance_id: remittance.id.to_string(),
            request_id: request.request_id.as_str(),
            from_membership_id: request.from.as_str(),
            remittance_type,
            to_membership_id,
            to_bank_name,
            to_bank_account_number,
            amount: request.amount,
            remittance_status: remittance.status.as_str(),
            requested_at: jaypay_common::instant::text(remittance.requested_at),
        }
    }
}

async fn request<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_json(&headers) {
        return default_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, uri.path());
    }
    let Ok(body) = body::read::<Body>(&headers, &body) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    if let Err(not_yours) = may_act_for(&headers, body.from_membership_id.as_deref()) {
        return not_yours.into_response();
    }
    let requested = match body.parse(web.amount_max) {
        Ok(requested) => requested,
        Err(rejection) => return rejection.into_response(),
    };
    match web.remittances.request(requested).await {
        Ok(remittance) => Json(RemittanceDetail::from(&remittance)).into_response(),
        Err(refused) => answer(refused, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemittanceHistory<'a> {
    remittances: Vec<RemittanceDetail<'a>>,
    next_before: Option<String>,
}

async fn history<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(membership_id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Err(not_yours) = may_act_for(&headers, Some(&membership_id)) {
        return not_yours.into_response();
    }
    let Some(membership_id) = MembershipId::parse(&membership_id) else {
        return rejected(
            "INVALID_MEMBERSHIP_ID",
            "Send the membershipId as a member number.",
        )
        .into_response();
    };
    let page = match HistoryPage::<uuid::Uuid>::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let before = page.before.map(|mark| (mark.since, mark.id));
    match web
        .remittances
        .history_page(&membership_id, before, page.one_more())
        .await
    {
        Ok(found) => {
            let listed = page.cut(found, |remittance: &Remittance| Mark {
                since: remittance.requested_at,
                id: remittance.id,
            });
            Json(RemittanceHistory {
                remittances: listed.items.iter().map(RemittanceDetail::from).collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDetail<'a> {
    remittance_id: String,
    request_id: &'a str,
    from_membership_id: &'a str,
    amount: i64,
    state: &'static str,
    requested_at: String,
    age_seconds: i64,
    attempts: i32,
    last_error: String,
    review_reason: &'static str,
    bank_answer: Option<&'a str>,
    bank_answered_at: Option<String>,
    bank_processing_since: Option<String>,
    bank_unreached_since: Option<String>,
    refusal_code: Option<&'a str>,
    refusal_message: Option<&'a str>,
    bank_answer_mismatch: bool,
    refund_refusal: Option<&'static str>,
    refund_refused_at: Option<String>,
}

fn waits_in_review_for(review: &Review) -> String {
    let waits = match review.reason {
        ReviewReason::RefundRefused => {
            return format!(
                "money-service refuses the refund of the sender: {}. Close the refused refund with the evidence of what was done for the sender, which asks the ledger once more",
                review
                    .remittance
                    .refund
                    .refusal
                    .unwrap_or(RefundRefusal::NotRefundable)
                    .means()
            );
        }
        ReviewReason::SweepGaveUp => review.remittance.waits_for(),
        ReviewReason::BankStillProcessing => {
            "The sender is debited and the bank still processes the transfer, which the sweep keeps asking about. Close it as paid or as not paid with the evidence from the bank"
        }
        ReviewReason::BankNotReached => {
            "The sender is debited and the inquiry about the transfer has not reached the bank, which the sweep keeps asking. Close it as paid or as not paid with the evidence from the bank"
        }
        ReviewReason::BankAnswerMismatch => {
            "The bank refused the transfer although its money moved, so the remittance completed. Confirm it with the evidence from the bank"
        }
        ReviewReason::RefundedButPaid => {
            "A person closed the transfer as not paid without an answer of the bank and the sender was refunded, and the bank then answered that it paid the receiver, so the money went out twice. Claim it back, then acknowledge it with the evidence"
        }
    };
    waits.to_owned()
}

impl<'a> From<&'a Review> for ReviewDetail<'a> {
    fn from(review: &'a Review) -> Self {
        let remittance = &review.remittance;
        let bank = &remittance.bank;
        let refused = review
            .last_outcome
            .and_then(|outcome| outcome.why_an_action_was_refused());
        Self {
            remittance_id: remittance.id.to_string(),
            request_id: remittance.request.request_id.as_str(),
            from_membership_id: remittance.request.from.as_str(),
            amount: remittance.request.amount,
            state: remittance.status.as_str(),
            requested_at: jaypay_common::instant::text(remittance.requested_at),
            age_seconds: (time::OffsetDateTime::now_utc() - remittance.requested_at)
                .whole_seconds()
                .max(0),
            attempts: review.attempt,
            last_error: match refused {
                Some(refused) => format!("{}. {refused}", waits_in_review_for(review)),
                None => waits_in_review_for(review),
            },
            review_reason: review.reason.as_str(),
            bank_answer: bank.answer.as_deref(),
            bank_answered_at: bank.answered_at.map(jaypay_common::instant::text),
            bank_processing_since: bank.processing_since.map(jaypay_common::instant::text),
            bank_unreached_since: bank.unreached_since.map(jaypay_common::instant::text),
            refusal_code: bank.refusal.as_ref().map(|refusal| refusal.code.as_str()),
            refusal_message: bank
                .refusal
                .as_ref()
                .map(|refusal| refusal.message.as_str()),
            bank_answer_mismatch: bank.answer_mismatch,
            refund_refusal: remittance.refund.refusal.map(RefundRefusal::as_str),
            refund_refused_at: remittance
                .refund
                .refused_at
                .map(jaypay_common::instant::text),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewQueue<'a> {
    reviews: Vec<ReviewDetail<'a>>,
    next_after: Option<String>,
    total: i64,
}

async fn reviews<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match web.remittances.review_page(after, page.one_more()).await {
        Ok((found, total)) => {
            let queued = page.cut(found, |review| Mark {
                since: review.remittance.requested_at,
                id: review.remittance.id,
            });
            Json(ReviewQueue {
                reviews: queued.items.iter().map(ReviewDetail::from).collect(),
                next_after: queued.next_after,
                total,
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn retry<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::Retry,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn refund_by_hand<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::Refund,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn confirm_bank_mismatch<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::ConfirmBankMismatch,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn acknowledge_refunded_but_paid<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::AcknowledgeRefundedButPaid,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn close_as_paid<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::CloseAsPaid,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn close_as_not_paid<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::CloseAsNotPaid,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn close_refused_refund<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(remittance_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act(
        &web,
        ReviewActionKind::CloseRefusedRefund,
        &remittance_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn act<S: RemittanceUseCases>(
    web: &Web<S>,
    kind: ReviewActionKind,
    remittance_id: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let sent: ReasonSent = body::read(headers, body).unwrap_or_default();
    let StaffReason {
        code,
        note,
        reference,
        staff,
    } = match staff::staff_reason(sent, headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let Some(code) = ReasonCode::parse(code) else {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path());
    };
    let not_in_review = Answer {
        error: "NOT_IN_REVIEW",
        message: "No remittance with this id waits for review, so nothing changed.",
    };
    let Ok(id) = uuid::Uuid::parse_str(remittance_id) else {
        return not_in_review.answer(StatusCode::CONFLICT);
    };
    if kind.needs_evidence() && reference.is_none() {
        return rejected(
            "REVIEW_REFERENCE_REQUIRED",
            "Send the reference of the evidence, 1 to 200 characters.",
        )
        .into_response();
    }
    let reason = Reason {
        code,
        note,
        reference,
        staff,
    };
    if kind.needs_approval_by_amount() {
        match gated(web, id, kind, &reason).await {
            Ok(None) => {}
            Ok(Some(waiting)) => return waiting,
            Err(refused) => return reviewed(Err(refused), kind, uri, not_in_review),
        }
    }
    reviewed(
        web.remittances.act_on_review(id, kind, reason, None).await,
        kind,
        uri,
        not_in_review,
    )
}

async fn gated<S: RemittanceUseCases>(
    web: &Web<S>,
    id: uuid::Uuid,
    kind: ReviewActionKind,
    reason: &Reason,
) -> Result<Option<Response>, ReviewRefused> {
    let review = web
        .remittances
        .in_review(id)
        .await?
        .ok_or(ReviewRefused::NotInReview)?;
    if !kind.fits(review.reason) {
        return Err(ReviewRefused::ActionDoesNotFit);
    }
    let amount = review.remittance.request.amount;
    let subject = approvals::subject(id);
    match web.gate.approvals.book.open_on(&subject).await {
        Ok(None) => {}
        Ok(Some(_)) => return Ok(Some(APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT))),
        Err(_) => return Err(ReviewRefused::StoreFailed),
    }
    let action = AloneAction {
        staff: &reason.staff,
        amount,
        service: approvals::SERVICE,
        action: kind.as_str(),
        subject: &subject,
    };
    let Gate::NeedsApproval(needed, why) = gate(web.gate.tiers, &web.gate.alone, &action).await
    else {
        return Ok(None);
    };
    let new = NewApproval {
        action: kind.as_str(),
        subject: subject.clone(),
        amount,
        needed,
        why,
        reason: approvals::staff_reason(reason),
        detail: json!({"remittanceId": id.to_string(), "kind": kind.as_str()}),
    };
    Ok(Some(match web.gate.approvals.book.open(&new).await {
        Ok(Opened::Waiting(request)) => waiting_answer(&request),
        Ok(Opened::AlreadyOpen(_)) => APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, "approvals"),
    }))
}

fn reviewed(
    acted: Result<Acted, ReviewRefused>,
    kind: ReviewActionKind,
    uri: &Uri,
    not_in_review: Answer,
) -> Response {
    match acted {
        Ok(acted) if kind.answers_who_decided() => {
            Json(ClosedDetail::from(&acted)).into_response()
        }
        Ok(acted) => Json(RemittanceDetail::from(&acted.remittance)).into_response(),
        Err(ReviewRefused::NotInReview) => not_in_review.answer(StatusCode::CONFLICT),
        Err(ReviewRefused::DebitNotConfirmed) => Answer {
            error: "DEBIT_NOT_CONFIRMED",
            message: "Nobody knows whether the sender was debited, so there is nothing to refund yet. Try the remittance again instead.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::Arrived(Status::Completed)) => Answer {
            error: "REMITTANCE_ARRIVED",
            message: "The money already arrived at the receiver, so the sender is not refunded. The remittance is completed now.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::Arrived(_)) => Answer {
            error: "REMITTANCE_ARRIVED",
            message: "The money already arrived at the receiver, so the sender is not refunded. Try the remittance again to complete it.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::BankAnswerUnknown) => Answer {
            error: "BANK_ANSWER_UNKNOWN",
            message: "The bank still processes the transfer, or the inquiry did not reach it, so the sender is not refunded. The sweep asks the bank again, and the review list says what it answered.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::ActionDoesNotFit) => Answer {
            error: "ACTION_DOES_NOT_FIT",
            message: "This action does not fit why the remittance waits for review, so nothing changed. A remittance the bank refused although its money moved is only confirmed, and only such a remittance is. Only a transfer the bank still processes or that the inquiry does not reach is closed as paid or as not paid. A refunded remittance the bank paid after a person closed it is only acknowledged. Only a refund that money-service refuses is closed as a refused refund.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::TransferNeverSent) => Answer {
            error: "TRANSFER_NEVER_SENT",
            message: "banking-service has no record of the transfer, so it never reached the bank and the remittance is not closed as paid. The sweep sends the transfer under the same request id.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ReviewRefused::LedgerNotConfirmed) => Answer {
            error: "LEDGER_NOT_CONFIRMED",
            message: "The ledger did not confirm the transfer, so the remittance is not closed as paid. Close it again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::RefundNotConfirmed) => Answer {
            error: "REFUND_NOT_CONFIRMED",
            message: "money-service did not answer whether it still refuses the refund, so the refused refund is not closed. Close it again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::EntryNotPostable) => Answer {
            error: "ENTRY_NOT_POSTABLE",
            message: "money-service still cannot post the entry of the refund, so the refused refund is not closed. Close it again once the defect is fixed.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::BankClaimNotRecovered) => Answer {
            error: "BANK_CLAIM_NOT_RECOVERED",
            message: "The ledger did not record the claim for the transfer the bank paid after the refund as recovered, so the remittance is not acknowledged. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::VoidNotConfirmed) => Answer {
            error: "VOID_NOT_CONFIRMED",
            message: "The service that would move the money did not confirm that it never will, so the sender is not refunded. Refund the remittance again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn answer(refused: RemittanceRefused, path: &str) -> Response {
    let (status, error, message) = match refused {
        RemittanceRefused::Refused(Refusal::InvalidSender) => (
            StatusCode::BAD_REQUEST,
            "INVALID_SENDER",
            "The sending member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
        RemittanceRefused::Refused(Refusal::InvalidReceiver) => (
            StatusCode::BAD_REQUEST,
            "INVALID_RECEIVER",
            "The receiving member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
        RemittanceRefused::Refused(Refusal::InvalidBankAccount) => (
            StatusCode::BAD_REQUEST,
            "INVALID_BANK_ACCOUNT",
            "The bank does not know this account.",
        ),
        RemittanceRefused::RequestIdReused => (
            StatusCode::CONFLICT,
            "REQUEST_ID_REUSED",
            "This requestId was already used for a different remittance.",
        ),
        RemittanceRefused::NotConfirmed => (
            StatusCode::SERVICE_UNAVAILABLE,
            "REMITTANCE_NOT_CONFIRMED",
            "The wallet did not confirm the remittance. Send the same request again.",
        ),
        RemittanceRefused::MembershipNotConfirmed => (
            StatusCode::SERVICE_UNAVAILABLE,
            "MEMBERSHIP_NOT_CONFIRMED",
            "A member could not be checked, so nothing changed. Send the same request again.",
        ),
        RemittanceRefused::BankAccountNotConfirmed => (
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
            "The bank account could not be checked, so nothing changed. Send the same request again.",
        ),
        RemittanceRefused::StoreFailed => {
            return default_error(StatusCode::INTERNAL_SERVER_ERROR, path);
        }
    };
    Answer { error, message }.answer(status)
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("application/json"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    from_membership_id: Option<String>,
    #[serde(default)]
    remittance_type: Option<i32>,
    #[serde(default)]
    to_membership_id: Option<String>,
    #[serde(default)]
    to_bank_name: Option<String>,
    #[serde(default)]
    to_bank_account_number: Option<String>,
    #[serde(default)]
    amount: Option<Whole>,
}

impl Body {
    fn parse(self, amount_max: i64) -> Result<NewRemittance, Rejected> {
        let request_id = self
            .request_id
            .as_deref()
            .and_then(RequestId::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_REQUEST_ID",
                    "Send a requestId of 1 to 64 letters, digits, '-' or '_'.",
                )
            })?;
        let from = self
            .from_membership_id
            .as_deref()
            .and_then(MembershipId::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_SENDER",
                    "Send the fromMembershipId as a member number.",
                )
            })?;
        let receiver = match self.remittance_type {
            Some(0) => {
                let member = self
                    .to_membership_id
                    .as_deref()
                    .and_then(MembershipId::parse)
                    .ok_or_else(|| {
                        rejected(
                            "INVALID_RECEIVER",
                            "Send the toMembershipId as a member number.",
                        )
                    })?;
                if member == from {
                    return Err(rejected(
                        "INVALID_RECEIVER",
                        "Send the money to a member other than the sender.",
                    ));
                }
                Receiver::Member(member)
            }
            Some(1) => match (
                bank_field(self.to_bank_name),
                bank_field(self.to_bank_account_number),
            ) {
                (Some(bank_name), Some(account_number)) => Receiver::BankAccount(BankAccount {
                    bank_name,
                    account_number,
                }),
                _ => {
                    return Err(rejected(
                        "INVALID_BANK_ACCOUNT",
                        format!(
                            "Send a toBankName and a toBankAccountNumber of 1 to {BANK_FIELD_MAX} characters."
                        ),
                    ));
                }
            },
            _ => {
                return Err(rejected(
                    "INVALID_REMITTANCE_TYPE",
                    "Send a remittanceType of 0 for a member or 1 for a bank account.",
                ));
            }
        };
        let amount = self
            .amount
            .and_then(|amount| amount.up_to(amount_max.unsigned_abs()))
            .and_then(|amount| i64::try_from(amount).ok())
            .ok_or_else(|| {
                rejected(
                    "INVALID_AMOUNT",
                    format!("Send an amount that is a whole number from 1 to {amount_max}."),
                )
            })?;
        Ok(NewRemittance {
            request_id,
            from,
            receiver,
            amount,
        })
    }
}

fn bank_field(value: Option<String>) -> Option<String> {
    value.filter(|value| {
        !value.chars().all(java_whitespace) && value.encode_utf16().count() <= BANK_FIELD_MAX
    })
}

fn java_whitespace(character: char) -> bool {
    matches!(character, '\t'..='\r' | '\u{1c}'..='\u{1f}')
        || character.is_whitespace()
            && !matches!(character, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(text: &str) -> Option<Body> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
        body::read(&headers, text.as_bytes()).ok()
    }

    fn amount(text: &str) -> Option<Result<i64, String>> {
        let sent = body(&format!(
            r#"{{"requestId":"r-1","fromMembershipId":"1","remittanceType":0,"toMembershipId":"2","amount":{text}}}"#
        ))?;
        Some(
            sent.parse(10_000_000)
                .map(|remittance| remittance.amount)
                .map_err(|refused| refused.error.to_owned()),
        )
    }

    #[test]
    fn takes_an_amount_that_is_a_json_integer_within_the_limit() {
        assert_eq!(amount("1"), Some(Ok(1)));
        assert_eq!(amount("10000000"), Some(Ok(10_000_000)));
    }

    #[test]
    fn refuses_an_amount_that_is_not_a_json_integer_within_the_limit() {
        for outside in [
            "-1000",
            "0",
            "0.0",
            "3000.00",
            "1e3",
            "1.5",
            "10000001",
            "9223372036854775808",
            "null",
        ] {
            assert_eq!(
                amount(outside),
                Some(Err("INVALID_AMOUNT".to_owned())),
                "{outside}"
            );
        }
        for unreadable in [r#""1000""#, r#""ten""#, "true", "1e400", "[1]"] {
            assert_eq!(amount(unreadable), None, "{unreadable}");
        }
    }

    #[test]
    fn reads_a_field_only_in_its_own_json_type() {
        for unreadable in [
            r#"{"remittanceType":"1"}"#,
            r#"{"remittanceType":1.0}"#,
            r#"{"remittanceType":true}"#,
            r#"{"remittanceType":4294967296}"#,
            r#"{"requestId":7}"#,
            r#"{"fromMembershipId":1}"#,
            r#"{"toBankName":[]}"#,
            r#"[]"#,
        ] {
            assert!(body(unreadable).is_none(), "{unreadable}");
        }
        assert!(body(r#"{"remittanceType":1,"unknown":{"a":1}}"#).is_some());
        assert!(body(r#"{"requestId":null,"amount":null}"#).is_some());
    }

    #[test]
    fn takes_a_bank_field_that_is_not_blank_the_way_java_reads_blank() {
        assert_eq!(
            bank_field(Some("Jay Bank".into())).as_deref(),
            Some("Jay Bank")
        );
        assert_eq!(bank_field(Some("\u{a0}".into())).as_deref(), Some("\u{a0}"));
        assert_eq!(
            bank_field(Some("é".repeat(64))).map(|field| field.chars().count()),
            Some(64)
        );
        for refused in [
            "",
            " \t\n",
            "\u{1f}",
            "\u{2003}",
            &"x".repeat(65),
            &"😀".repeat(33),
        ] {
            assert_eq!(bank_field(Some(refused.into())), None, "{refused:?}");
        }
        assert_eq!(bank_field(None), None);
    }
}
