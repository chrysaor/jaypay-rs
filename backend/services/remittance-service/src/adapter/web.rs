use std::{collections::HashMap, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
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
    customer::may_act_for,
    error::{Refusal as Answer, default_error},
};
use serde::Serialize;
use serde_json::{json, value::RawValue};

use crate::{
    RemittanceApprovals,
    adapter::approvals,
    application::{Acted, RemittanceRefused, RemittanceUseCases, Review, ReviewRefused},
    domain::{
        BankAccount, MembershipId, NewRemittance, Reason, ReasonCode, Receiver, Refusal,
        Remittance, RequestId, ReviewActionKind, ReviewReason, Status,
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
}

pub fn routes<S: RemittanceUseCases>(
    remittances: Arc<S>,
    amount_max: i64,
    gate: StaffGate,
) -> Router {
    Router::new()
        .route("/remittance/request", post(request::<S>))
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
        .route("/remittance/{membershipId}", get(history::<S>))
        .with_state(Arc::new(Web {
            remittances,
            amount_max,
            gate,
        }))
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
}

impl<'a> From<&'a Acted> for ClosedDetail<'a> {
    fn from(acted: &'a Acted) -> Self {
        Self {
            remittance: RemittanceDetail::from(&acted.remittance),
            decided_by: if acted.outcome.decided_by_the_bank() {
                "BANK"
            } else {
                "STAFF"
            },
            outcome: acted.outcome.as_str(),
            bank_answer: acted.remittance.bank.answer.as_deref(),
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
    let Ok(body) = Body::read(&body) else {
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

async fn history<S: RemittanceUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(membership_id): Path<String>,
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
    match web.remittances.history(&membership_id).await {
        Ok(remittances) => Json(
            remittances
                .iter()
                .map(RemittanceDetail::from)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub const STAFF_HEADER: &str = "x-jaypay-staff";
const LONGEST_REVIEW_REASON: usize = 1000;
const LONGEST_REVIEW_REFERENCE: usize = 200;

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
}

fn waits_in_review_for(review: &Review) -> &'static str {
    match review.reason {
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
    }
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
                None => waits_in_review_for(review).to_owned(),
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
        }
    }
}

async fn reviews<S: RemittanceUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.remittances.reviews().await {
        Ok(waiting) => {
            Json(waiting.iter().map(ReviewDetail::from).collect::<Vec<_>>()).into_response()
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

async fn act<S: RemittanceUseCases>(
    web: &Web<S>,
    kind: ReviewActionKind,
    remittance_id: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let sent = Body::read(body).ok();
    let trimmed = |value: Option<&String>, longest: usize| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value.chars().count() <= longest)
    };
    let field = |pick: fn(&Body) -> Option<&String>| sent.as_ref().and_then(pick);
    let Some(note) = trimmed(field(|body| body.reason.as_ref()), LONGEST_REVIEW_REASON) else {
        return rejected(
            "REVIEW_REASON_REQUIRED",
            "Send the reason for this action, 1 to 1000 characters.",
        )
        .into_response();
    };
    let Some(code) = trimmed(field(|body| body.reason_code.as_ref()), 64)
        .and_then(|code| ReasonCode::parse(&code))
    else {
        return rejected(
            "REVIEW_REASON_CODE_UNKNOWN",
            "Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER.",
        )
        .into_response();
    };
    let Some(staff) = headers
        .get(STAFF_HEADER)
        .and_then(|staff| staff.to_str().ok())
        .map(str::trim)
        .filter(|staff| !staff.is_empty())
    else {
        return Answer {
            error: "STAFF_NOT_NAMED",
            message: "Act through the admin console, which names the staff member who acts.",
        }
        .answer(StatusCode::FORBIDDEN);
    };
    let not_in_review = Answer {
        error: "NOT_IN_REVIEW",
        message: "No remittance with this id waits for review, so nothing changed.",
    };
    let Ok(id) = uuid::Uuid::parse_str(remittance_id) else {
        return not_in_review.answer(StatusCode::CONFLICT);
    };
    let reference = trimmed(
        field(|body| body.reference.as_ref()),
        LONGEST_REVIEW_REFERENCE,
    );
    if kind.needs_evidence() && reference.is_none() {
        return rejected(
            "REVIEW_REFERENCE_REQUIRED",
            "Send the reference of the evidence from the bank, 1 to 200 characters.",
        )
        .into_response();
    }
    let reason = Reason {
        code,
        note,
        reference,
        staff: staff.to_owned(),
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
        Ok(acted) if kind.closes() => Json(ClosedDetail::from(&acted)).into_response(),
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
            message: "This action does not fit why the remittance waits for review, so nothing changed. A remittance the bank refused although its money moved is only confirmed, and only such a remittance is. Only a transfer the bank still processes or that the inquiry does not reach is closed as paid or as not paid. A refunded remittance the bank paid after a person closed it is only acknowledged.",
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
            "The sending member does not exist or is not valid.",
        ),
        RemittanceRefused::Refused(Refusal::InvalidReceiver) => (
            StatusCode::BAD_REQUEST,
            "INVALID_RECEIVER",
            "The receiving member does not exist or is not valid.",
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

struct Body {
    request_id: Option<String>,
    from_membership_id: Option<String>,
    remittance_type: Option<i64>,
    to_membership_id: Option<String>,
    to_bank_name: Option<String>,
    to_bank_account_number: Option<String>,
    amount: Option<Decimal>,
    reason: Option<String>,
    reason_code: Option<String>,
    reference: Option<String>,
}

struct Unreadable;

impl Body {
    fn read(bytes: &[u8]) -> Result<Self, Unreadable> {
        let fields: HashMap<String, Box<RawValue>> =
            serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
        let field = |name: &str| fields.get(name).map(|raw| raw.get());
        Ok(Self {
            request_id: text(field("requestId"))?,
            from_membership_id: text(field("fromMembershipId"))?,
            remittance_type: whole(field("remittanceType"))?,
            to_membership_id: text(field("toMembershipId"))?,
            to_bank_name: text(field("toBankName"))?,
            to_bank_account_number: text(field("toBankAccountNumber"))?,
            amount: decimal(field("amount"))?,
            reason: text(field("reason")).ok().flatten(),
            reason_code: text(field("reasonCode")).ok().flatten(),
            reference: text(field("reference")).ok().flatten(),
        })
    }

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
            .and_then(|amount| amount.whole_within(amount_max))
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

fn text(raw: Option<&str>) -> Result<Option<String>, Unreadable> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    match raw.as_bytes().first() {
        Some(b'"') => serde_json::from_str(raw).map(Some).map_err(|_| Unreadable),
        Some(b'n') => Ok(None),
        Some(b'{' | b'[') | None => Err(Unreadable),
        Some(_) => Ok(Some(raw.to_owned())),
    }
}

fn whole(raw: Option<&str>) -> Result<Option<i64>, Unreadable> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    match raw.as_bytes().first() {
        Some(b'n') => Ok(None),
        Some(b'"') => {
            let text: String = serde_json::from_str(raw).map_err(|_| Unreadable)?;
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            text.parse::<i32>()
                .map(|value| Some(i64::from(value)))
                .map_err(|_| Unreadable)
        }
        Some(b'-' | b'0'..=b'9') => {
            if raw
                .bytes()
                .all(|byte| byte == b'-' || byte.is_ascii_digit())
            {
                raw.parse::<i32>()
                    .map(|value| Some(i64::from(value)))
                    .map_err(|_| Unreadable)
            } else {
                Ok(Decimal::parse(raw).map(|decimal| decimal.truncated()))
            }
        }
        _ => Err(Unreadable),
    }
}

fn decimal(raw: Option<&str>) -> Result<Option<Decimal>, Unreadable> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    match raw.as_bytes().first() {
        Some(b'n') => Ok(None),
        Some(b'"') => {
            let text: String = serde_json::from_str(raw).map_err(|_| Unreadable)?;
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            Decimal::parse(text).map(Some).ok_or(Unreadable)
        }
        Some(b'-' | b'0'..=b'9') => Decimal::parse(raw).map(Some).ok_or(Unreadable),
        _ => Err(Unreadable),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Decimal {
    negative: bool,
    digits: String,
    exponent: i64,
}

impl Decimal {
    fn parse(text: &str) -> Option<Self> {
        let (negative, unsigned) = match text.as_bytes().first()? {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
            Some(at) => (&unsigned[..at], unsigned[at + 1..].parse::<i64>().ok()?),
            None => (unsigned, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if whole.is_empty() && fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{whole}{fraction}");
        let exponent = exponent.checked_sub(i64::try_from(fraction.len()).ok()?)?;
        let significant = digits.trim_start_matches('0');
        let trailing = significant.len() - significant.trim_end_matches('0').len();
        Some(Self {
            negative,
            digits: significant.trim_end_matches('0').to_owned(),
            exponent: if significant.is_empty() {
                0
            } else {
                exponent.checked_add(i64::try_from(trailing).ok()?)?
            },
        })
    }

    fn whole_within(&self, max: i64) -> Option<i64> {
        if self.negative || self.digits.is_empty() || self.exponent < 0 {
            return None;
        }
        let length = i64::try_from(self.digits.len()).ok()? + self.exponent;
        if length > 19 {
            return None;
        }
        let zeros = usize::try_from(self.exponent).ok()?;
        let value: i64 = format!("{}{}", self.digits, "0".repeat(zeros))
            .parse()
            .ok()?;
        (value <= max).then_some(value)
    }

    fn truncated(&self) -> i64 {
        if self.digits.is_empty() {
            return 0;
        }
        let kept = i64::try_from(self.digits.len())
            .unwrap_or(i64::MAX)
            .saturating_add(self.exponent);
        if kept <= 0 {
            return 0;
        }
        let magnitude = if self.exponent >= 0 {
            if kept > 19 {
                i64::MAX
            } else {
                format!("{}{}", self.digits, "0".repeat(self.exponent as usize))
                    .parse()
                    .unwrap_or(i64::MAX)
            }
        } else {
            self.digits[..kept as usize].parse().unwrap_or(i64::MAX)
        };
        if self.negative { -magnitude } else { magnitude }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(text: &str, max: i64) -> Option<i64> {
        Decimal::parse(text)?.whole_within(max)
    }

    #[test]
    fn takes_an_amount_that_is_a_positive_whole_number_within_the_limit() {
        assert_eq!(amount("10000000", 10_000_000), Some(10_000_000));
        assert_eq!(amount("3000.00", 10_000_000), Some(3000));
        assert_eq!(amount("1e3", 10_000_000), Some(1000));
        assert_eq!(amount("12.5E1", 10_000_000), Some(125));
        assert_eq!(amount("0.1e1", 10_000_000), Some(1));
    }

    #[test]
    fn refuses_an_amount_that_is_not_a_positive_whole_number_within_the_limit() {
        for refused in [
            "-1000",
            "0",
            "0.0",
            "10000001",
            "1.5",
            "9223372036854775808",
            "1e400",
            "10000000.0000000001",
        ] {
            assert_eq!(amount(refused, 10_000_000), None, "{refused}");
        }
        assert_eq!(Decimal::parse("ten"), None);
        assert_eq!(Decimal::parse("1e"), None);
        assert_eq!(Decimal::parse("."), None);
    }

    #[test]
    fn reads_a_remittance_type_written_as_a_fraction_as_its_whole_part() {
        assert_eq!(whole(Some("0.9")).ok(), Some(Some(0)));
        assert_eq!(whole(Some("1.0")).ok(), Some(Some(1)));
        assert_eq!(whole(Some("1e0")).ok(), Some(Some(1)));
        assert_eq!(whole(Some("-1.5")).ok(), Some(Some(-1)));
        assert_eq!(whole(Some("\"1\"")).ok(), Some(Some(1)));
        assert!(whole(Some("\"bank\"")).is_err());
        assert!(whole(Some("4294967296")).is_err());
        assert!(whole(Some("true")).is_err());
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

    #[test]
    fn reads_a_number_or_a_string_where_a_text_field_is_expected() {
        assert_eq!(text(Some("\"7\"")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("7")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("null")).ok(), Some(None));
        assert!(text(Some("{}")).is_err());
        assert!(text(Some("[\"7\"]")).is_err());
    }
}
