use std::{collections::HashMap, sync::Arc};
use time::OffsetDateTime;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{
        HeaderMap, StatusCode, Uri,
        header::{AUTHORIZATION, CONTENT_TYPE},
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use jaypay_common::{
    customer::{NotYourMembership, SITE_HEADER, may_act_for},
    error::{Refusal as Answer, default_error},
    java,
    staff::{self, Requester, STAFF_HEADER},
};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{
    adapter::settlement_site,
    application::{
        ActionRefused, ApprovalRefused, KeyRefused, LiftRefused, MerchantRefused, PaymentRefused,
        PaymentUseCases, ReconcileRefused, ReviewRefused, ScheduleRefused, SessionRefused,
        SettlementRefused, StopRefused, Swept,
    },
    domain::{
        ApiKey, ChangedBy, Checkout, CloseOutcome, DEBIT_NOT_CONFIRMED, FeeRate, IssuedKey,
        KeyChange, Listed, MembershipId, Merchant, MerchantPayout, MerchantReconciliation,
        MerchantStanding, MerchantStatus, NewPayment, NewSession, OrderId, Page, Payment,
        PaymentStatus, Payout, PayoutStatus, PayoutStop, Period, Price, Reason, ReasonCode,
        ReceivedFilter, ReceivedPayment, ReconcileEvery, ReconcileSchedule, RecordedChange,
        Refusal, RequestId, ReturnUrl, Sales, ScheduleChange, SessionId, StoredMismatch,
        UnpaidPayment,
    },
};

const LONGEST_LIFT_REASON: usize = 1000;
const LONGEST_REVIEW_REASON: usize = 1000;
const LONGEST_REVIEW_REFERENCE: usize = 200;
const FEE_RATE_MAX: i64 = 1_000;
const LONGEST_ORDER_NAME: usize = 100;
const BEARER: &str = "Bearer ";

const INVALID_API_KEY: Answer = Answer {
    error: "INVALID_API_KEY",
    message: "Send an API key of the merchant that is not revoked as Authorization: Bearer <key>.",
};

const SESSION_NOT_FOUND: Answer = Answer {
    error: "SESSION_NOT_FOUND",
    message: "No checkout session has this id.",
};

const NOT_YOUR_MERCHANT: Answer = Answer {
    error: "NOT_YOUR_MERCHANT",
    message: "The API key belongs to another merchant.",
};

const INVALID_REQUEST: Answer = Answer {
    error: "INVALID_REQUEST",
    message: "Send a JSON body with the fields this endpoint documents.",
};

struct Web<S> {
    payments: Arc<S>,
    amount_max: i64,
}

pub fn routes<S: PaymentUseCases>(payments: Arc<S>, amount_max: i64) -> Router {
    Router::new()
        .route("/payment/request", post(request::<S>))
        .route("/payment/normal-status", get(payable::<S>))
        .route("/payment/reviews", get(reviews::<S>))
        .route(
            "/payment/reviews/{paymentId}/retry",
            post(retry_review::<S>),
        )
        .route("/payment/finish-settlement", post(finish_settlement::<S>))
        .route("/payment/history/{membershipId}", get(history::<S>))
        .route(
            "/merchants/{merchantId}",
            get(merchant::<S>).put(change_merchant::<S>),
        )
        .route("/merchants/{merchantId}/payments", get(received::<S>))
        .route("/merchants/{merchantId}/payments/summary", get(sales::<S>))
        .route("/merchants/{merchantId}/payouts", get(payouts_of::<S>))
        .route(
            "/merchants/{merchantId}/reconciliation",
            get(reconciliation_of::<S>),
        )
        .route(
            "/merchants/{merchantId}/changes",
            get(merchant_changes::<S>),
        )
        .route(
            "/merchants/{merchantId}/api-keys",
            get(keys::<S>).post(issue_key::<S>),
        )
        .route(
            "/merchants/{merchantId}/api-keys/{keyId}",
            delete(revoke_key::<S>),
        )
        .route(
            "/merchants/{merchantId}/api-key-changes",
            get(key_changes::<S>),
        )
        .route("/checkout/sessions", post(open_session::<S>))
        .route(
            "/checkout/sessions/{sessionId}",
            get(session_of_merchant::<S>),
        )
        .route("/payment/checkout/{sessionId}", get(session::<S>))
        .route(
            "/payment/checkout/{sessionId}/approve",
            post(approve_session::<S>),
        )
        .merge(settlement_routes::<S>())
        .with_state(Arc::new(Web {
            payments,
            amount_max,
        }))
}

fn settlement_routes<S: PaymentUseCases>() -> Router<Arc<Web<S>>> {
    Router::new()
        .route(
            "/settlement/payout-stop",
            get(payout_stop::<S>).post(stop_payouts::<S>),
        )
        .route(
            "/settlement/payout-stop/merchants",
            get(merchant_payout_stops::<S>),
        )
        .route("/settlement/payout-stop/lift", post(lift::<S>))
        .route("/settlement/unpaid-payments", get(unpaid::<S>))
        .route("/settlement/payouts", get(payouts::<S>))
        .route(
            "/settlement/payouts/{payoutId}/ask-again",
            post(ask_bank_again::<S>),
        )
        .route(
            "/settlement/payouts/{payoutId}/new-attempt",
            post(send_new_attempt::<S>),
        )
        .route(
            "/settlement/payouts/{payoutId}/acknowledge",
            post(acknowledge::<S>),
        )
        .route(
            "/settlement/payouts/{payoutId}/acknowledge-closed-but-paid",
            post(acknowledge_closed_but_paid::<S>),
        )
        .route(
            "/settlement/payouts/{payoutId}/close-as-paid",
            post(close_as_paid::<S>),
        )
        .route(
            "/settlement/payouts/{payoutId}/close-as-not-paid",
            post(close_as_not_paid::<S>),
        )
        .route(
            "/settlement/unpaid-payments/{paymentId}/settle-again",
            post(settle_again::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation",
            get(merchant_mismatches::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation/{merchantId}/reconcile-again",
            post(reconcile_again::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation/schedule",
            get(reconcile_schedule::<S>).put(change_reconcile_schedule::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation/schedule/changes",
            get(reconcile_schedule_changes::<S>),
        )
        .route_layer(middleware::from_fn(settlement_site::admit))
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

fn instant(at: &OffsetDateTime) -> String {
    jaypay_common::instant::text(*at)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentDetail<'a> {
    payment_id: i64,
    request_id: &'a str,
    request_membership_id: &'a str,
    franchise_id: &'a str,
    request_price: i64,
    fee_rate_basis_points: i32,
    fee: i64,
    payout: i64,
    payment_status: &'static str,
    requested_at: String,
    approved_at: Option<String>,
}

impl<'a> From<&'a Payment> for PaymentDetail<'a> {
    fn from(payment: &'a Payment) -> Self {
        Self {
            payment_id: payment.id,
            request_id: payment.request.request_id.as_str(),
            request_membership_id: payment.request.payer.as_str(),
            franchise_id: payment.request.merchant.as_str(),
            request_price: payment.request.price.amount(),
            fee_rate_basis_points: payment.fee_rate.basis_points(),
            fee: payment.charge.fee,
            payout: payment.charge.payout,
            payment_status: payment.status.as_str(),
            requested_at: instant(&payment.requested_at),
            approved_at: payment.approved_at.as_ref().map(instant),
        }
    }
}

fn payments(payments: &[Payment]) -> Response {
    Json(payments.iter().map(PaymentDetail::from).collect::<Vec<_>>()).into_response()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettlementResult {
    payment_id: i64,
    payment_status: &'static str,
    already_settled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantDetail<'a> {
    merchant_id: &'a str,
    fee_rate_basis_points: i32,
    merchant_status: &'static str,
    suspended_at: Option<String>,
    suspension_reason_code: Option<&'a str>,
    suspension_reason: Option<&'a str>,
}

impl<'a> From<&'a MerchantStanding> for MerchantDetail<'a> {
    fn from(standing: &'a MerchantStanding) -> Self {
        let merchant = &standing.merchant;
        let suspension = standing.suspension.as_ref();
        Self {
            merchant_id: merchant.id.as_str(),
            fee_rate_basis_points: merchant.fee_rate.basis_points(),
            merchant_status: merchant.status.as_str(),
            suspended_at: suspension.map(|change| instant(&change.changed_at)),
            suspension_reason_code: suspension.map(|change| change.reason_code.as_str()),
            suspension_reason: suspension.map(|change| change.reason.as_str()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeDetail<'a> {
    change_id: i64,
    term: &'static str,
    value_before: Option<&'a str>,
    value_after: &'a str,
    reason_code: &'a str,
    reason: &'a str,
    reference: Option<&'a str>,
    changed_by: &'static str,
    staff: Option<&'a str>,
    changed_at: String,
}

impl<'a> ChangeDetail<'a> {
    fn of(recorded: &'a RecordedChange, names_staff: bool) -> Self {
        Self {
            change_id: recorded.id,
            term: recorded.change.term.as_str(),
            value_before: recorded.change.before.as_deref(),
            value_after: &recorded.change.after,
            reason_code: &recorded.reason_code,
            reason: &recorded.reason,
            reference: recorded.reference.as_deref(),
            changed_by: if recorded.staff.is_some() {
                "STAFF"
            } else {
                "SYSTEM"
            },
            staff: recorded.staff.as_deref().filter(|_| names_staff),
            changed_at: instant(&recorded.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeList<'a> {
    changes: Vec<ChangeDetail<'a>>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutStopDetail<'a> {
    stopped: bool,
    reason: Option<&'a str>,
    stopped_at: Option<String>,
    lifted_by: Option<&'a str>,
    lift_reason: Option<&'a str>,
    lifted_at: Option<String>,
    cause: Option<&'static str>,
    merchant_id: Option<&'a str>,
    stopped_by: Option<&'a str>,
    reason_code: Option<&'static str>,
    reference: Option<&'a str>,
}

impl<'a> From<Option<&'a PayoutStop>> for PayoutStopDetail<'a> {
    fn from(latest: Option<&'a PayoutStop>) -> Self {
        let lift = latest.and_then(|stop| stop.lift.as_ref());
        let by = latest.and_then(|stop| stop.stopped_by.as_ref());
        Self {
            stopped: latest.is_some_and(PayoutStop::active),
            reason: latest.map(|stop| stop.reason.as_str()),
            stopped_at: latest.map(|stop| instant(&stop.stopped_at)),
            lifted_by: lift.map(|lift| lift.lifted_by.as_str()),
            lift_reason: lift.map(|lift| lift.reason.as_str()),
            lifted_at: lift.map(|lift| instant(&lift.lifted_at)),
            cause: latest.map(|stop| stop.cause().as_str()),
            merchant_id: latest.and_then(|stop| stop.merchant.as_ref().map(MembershipId::as_str)),
            stopped_by: by.map(|by| by.staff.as_str()),
            reason_code: by.map(|by| by.code.as_str()),
            reference: by.and_then(|by| by.reference.as_deref()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyDetail<'a> {
    key_id: i64,
    prefix: &'a str,
    created_at: String,
    revoked_at: Option<String>,
}

impl<'a> From<&'a IssuedKey> for KeyDetail<'a> {
    fn from(key: &'a IssuedKey) -> Self {
        Self {
            key_id: key.id,
            prefix: &key.prefix,
            created_at: instant(&key.created_at),
            revoked_at: key.revoked_at.as_ref().map(instant),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownKey<'a> {
    key_id: i64,
    key: &'a str,
    prefix: &'a str,
    created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionDetail<'a> {
    session_id: &'a str,
    merchant_id: &'a str,
    order_id: &'a str,
    order_name: &'a str,
    amount: i64,
    return_url: &'a str,
    status: &'static str,
    payment_id: Option<i64>,
    created_at: String,
    expires_at: String,
}

impl<'a> From<&'a Checkout> for SessionDetail<'a> {
    fn from(checkout: &'a Checkout) -> Self {
        let session = &checkout.session;
        Self {
            session_id: session.id.as_str(),
            merchant_id: session.order.merchant.as_str(),
            order_id: session.order.order_id.as_str(),
            order_name: &session.order.order_name,
            amount: session.order.price.amount(),
            return_url: session.order.return_url.as_str(),
            status: checkout.status().as_str(),
            payment_id: checkout.payment().map(|payment| payment.id),
            created_at: instant(&session.created_at),
            expires_at: instant(&session.expires_at),
        }
    }
}

enum NotTheMerchant {
    AnotherMember(NotYourMembership),
    NoMerchant(Rejected),
}

impl IntoResponse for NotTheMerchant {
    fn into_response(self) -> Response {
        match self {
            NotTheMerchant::AnotherMember(not_yours) => not_yours.into_response(),
            NotTheMerchant::NoMerchant(rejection) => rejection.into_response(),
        }
    }
}

fn of_merchant(headers: &HeaderMap, merchant: &str) -> Result<MembershipId, NotTheMerchant> {
    may_act_for(headers, Some(merchant)).map_err(NotTheMerchant::AnotherMember)?;
    merchant_id(merchant).map_err(NotTheMerchant::NoMerchant)
}

fn key_changed_by(
    headers: &HeaderMap,
    body: &[u8],
    path: &str,
) -> Result<ChangedBy, Box<Response>> {
    if staff::requester(headers) == Requester::CustomerSite {
        return Ok(ChangedBy::Member);
    }
    let fields = if body.is_empty() {
        Fields::default()
    } else {
        Fields::json(headers, body).map_err(|refused| Box::new(refused.answer(path)))?
    };
    Ok(ChangedBy::Staff(review_reason(&fields, headers)?))
}

async fn issue_key<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let merchant = match of_merchant(&headers, &merchant) {
        Ok(merchant) => merchant,
        Err(refused) => return refused.into_response(),
    };
    let by = match key_changed_by(&headers, &body, uri.path()) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    match web.payments.issue_key(&merchant, &by).await {
        Ok((key, issued)) => Json(ShownKey {
            key_id: issued.id,
            key: key.reveal(),
            prefix: &issued.prefix,
            created_at: instant(&issued.created_at),
        })
        .into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

async fn keys<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match of_merchant(&headers, &merchant) {
        Ok(merchant) => merchant,
        Err(refused) => return refused.into_response(),
    };
    match web.payments.keys(&merchant).await {
        Ok(keys) => Json(keys.iter().map(KeyDetail::from).collect::<Vec<_>>()).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn revoke_key<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path((merchant, key_id)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let merchant = match of_merchant(&headers, &merchant) {
        Ok(merchant) => merchant,
        Err(refused) => return refused.into_response(),
    };
    let by = match key_changed_by(&headers, &body, uri.path()) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    let revoked = match member_number(&key_id) {
        Some(key_id) => web.payments.revoke_key(&merchant, key_id, &by).await,
        None => Err(KeyRefused::NotFound),
    };
    match revoked {
        Ok(revoked) => Json(KeyDetail::from(&revoked)).into_response(),
        Err(KeyRefused::NotFound) => Answer {
            error: "API_KEY_NOT_FOUND",
            message: "The merchant has no API key with this keyId.",
        }
        .answer(StatusCode::NOT_FOUND),
        Err(KeyRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn presented_key(headers: &HeaderMap) -> Option<ApiKey> {
    let mut sent = headers.get_all(AUTHORIZATION).iter();
    let (Some(only), None) = (sent.next(), sent.next()) else {
        return None;
    };
    let only = only.to_str().ok()?;
    let (scheme, key) = only.split_at_checked(BEARER.len())?;
    scheme
        .eq_ignore_ascii_case(BEARER)
        .then(|| ApiKey::parse(key))
        .flatten()
}

enum KeyNotTaken {
    Invalid,
    StoreFailed,
}

impl KeyNotTaken {
    fn answer(self, path: &str) -> Response {
        match self {
            KeyNotTaken::Invalid => INVALID_API_KEY.answer(StatusCode::UNAUTHORIZED),
            KeyNotTaken::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
        }
    }
}

async fn key_holder<S: PaymentUseCases>(
    web: &Web<S>,
    headers: &HeaderMap,
) -> Result<MembershipId, KeyNotTaken> {
    let key = presented_key(headers).ok_or(KeyNotTaken::Invalid)?;
    web.payments
        .key_holder(&key)
        .await
        .map_err(|_| KeyNotTaken::StoreFailed)?
        .ok_or(KeyNotTaken::Invalid)
}

async fn open_session<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let merchant = match key_holder(&web, &headers).await {
        Ok(merchant) => merchant,
        Err(refused) => return refused.answer(uri.path()),
    };
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(body) = SessionBody::read(&fields) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let order = match body.parse(merchant, web.amount_max) {
        Ok(order) => order,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.open_session(order).await {
        Ok(checkout) => Json(SessionDetail::from(&checkout)).into_response(),
        Err(refused) => session_refused(refused, uri.path()),
    }
}

async fn session_of_merchant<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(session_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match key_holder(&web, &headers).await {
        Ok(merchant) => merchant,
        Err(refused) => return refused.answer(uri.path()),
    };
    match read_session(&web, &session_id).await {
        Ok(checkout) if checkout.session.order.merchant == merchant => {
            Json(SessionDetail::from(&checkout)).into_response()
        }
        Ok(_) => SESSION_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(refused) => session_refused(refused, uri.path()),
    }
}

async fn session<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(session_id): Path<String>,
    uri: Uri,
) -> Response {
    match read_session(&web, &session_id).await {
        Ok(checkout) => Json(SessionDetail::from(&checkout)).into_response(),
        Err(refused) => session_refused(refused, uri.path()),
    }
}

async fn read_session<S: PaymentUseCases>(
    web: &Web<S>,
    session_id: &str,
) -> Result<Checkout, SessionRefused> {
    let id = SessionId::parse(session_id).ok_or(SessionRefused::NotFound)?;
    web.payments.session(&id).await
}

async fn approve_session<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(session_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(member) = fields.text("membershipId") else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    if let Err(not_yours) = may_act_for(&headers, member.as_deref()) {
        return not_yours.into_response();
    }
    let Some(payer) = member.as_deref().and_then(MembershipId::parse) else {
        return rejected("INVALID_PAYER", "Send the membershipId as a member number.")
            .into_response();
    };
    let Some(id) = SessionId::parse(&session_id) else {
        return SESSION_NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    match web.payments.approve_session(&id, payer).await {
        Ok(checkout) => Json(SessionDetail::from(&checkout)).into_response(),
        Err(ApprovalRefused::NotFound) => SESSION_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(ApprovalRefused::Expired) => Answer {
            error: "SESSION_EXPIRED",
            message: "The checkout session expired before it was approved. The merchant opens another one.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ApprovalRefused::AlreadyApproved) => Answer {
            error: "SESSION_ALREADY_APPROVED",
            message: "Another payment already took this checkout session.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ApprovalRefused::Payment(refused)) => payment_refused(refused, uri.path()),
    }
}

fn session_refused(refused: SessionRefused, path: &str) -> Response {
    match refused {
        SessionRefused::NotFound => SESSION_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        SessionRefused::MerchantSuspended => Answer {
            error: "MERCHANT_SUSPENDED",
            message: "The merchant is switched off and takes no payments.",
        }
        .answer(StatusCode::BAD_REQUEST),
        SessionRefused::OrderIdReused => Answer {
            error: "ORDER_ID_REUSED",
            message: "This orderId already has a checkout session with another amount.",
        }
        .answer(StatusCode::CONFLICT),
        SessionRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

async fn request<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(body) = PaymentBody::read(&fields) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    if let Err(not_yours) = may_act_for(&headers, body.request_membership_id.as_deref()) {
        return not_yours.into_response();
    }
    let requested = match body.parse(web.amount_max) {
        Ok(requested) => requested,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.request(requested).await {
        Ok(payment) => Json(PaymentDetail::from(&payment)).into_response(),
        Err(refused) => payment_refused(refused, uri.path()),
    }
}

async fn payable<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.payable().await {
        Ok(payable) => payments(&payable),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDetail<'a> {
    payment_id: i64,
    request_id: &'a str,
    request_membership_id: &'a str,
    franchise_id: &'a str,
    amount: i64,
    state: &'static str,
    requested_at: String,
    age_seconds: i64,
    attempts: i32,
    last_error: &'static str,
}

impl<'a> From<&'a Swept> for ReviewDetail<'a> {
    fn from(swept: &'a Swept) -> Self {
        let payment = &swept.payment;
        Self {
            payment_id: payment.id,
            request_id: payment.request.request_id.as_str(),
            request_membership_id: payment.request.payer.as_str(),
            franchise_id: payment.request.merchant.as_str(),
            amount: payment.request.price.amount(),
            state: payment.status.as_str(),
            requested_at: jaypay_common::instant::text(payment.requested_at),
            age_seconds: (OffsetDateTime::now_utc() - payment.requested_at)
                .whole_seconds()
                .max(0),
            attempts: swept.attempt,
            last_error: DEBIT_NOT_CONFIRMED,
        }
    }
}

async fn reviews<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.reviews().await {
        Ok(waiting) => {
            Json(waiting.iter().map(ReviewDetail::from).collect::<Vec<_>>()).into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn retry_review<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payment_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let not_in_review = Answer {
        error: "NOT_IN_REVIEW",
        message: "No payment with this id waits for review, so nothing changed.",
    };
    let Ok(id) = payment_id.parse::<i64>() else {
        return not_in_review.answer(StatusCode::CONFLICT);
    };
    match web.payments.retry_review(id, reason).await {
        Ok(payment) => Json(PaymentDetail::from(&payment)).into_response(),
        Err(ReviewRefused::NotInReview) => not_in_review.answer(StatusCode::CONFLICT),
        Err(ReviewRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn review_reason(fields: &Fields, headers: &HeaderMap) -> Result<Reason, Box<Response>> {
    let trimmed = |field: &str, longest: usize| {
        fields
            .text(field)
            .ok()
            .flatten()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value.chars().count() <= longest)
    };
    let Some(note) = trimmed("reason", LONGEST_REVIEW_REASON) else {
        return Err(Box::new(
            rejected(
                "REVIEW_REASON_REQUIRED",
                "Send the reason for this action, 1 to 1000 characters.",
            )
            .into_response(),
        ));
    };
    let Some(code) = trimmed("reasonCode", 64).and_then(|code| ReasonCode::parse(&code)) else {
        return Err(Box::new(rejected(
            "REVIEW_REASON_CODE_UNKNOWN",
            "Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER.",
        )
        .into_response()));
    };
    let Some(staff) = staff::staff_named(headers) else {
        return Err(Box::new(
            staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        ));
    };
    Ok(Reason {
        code,
        note,
        reference: trimmed("reference", LONGEST_REVIEW_REFERENCE),
        staff: staff.to_owned(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnpaidDetail<'a> {
    payment_id: i64,
    request_id: &'a str,
    franchise_id: &'a str,
    amount: i64,
    reason: &'static str,
    paid_at: String,
    waiting_seconds: i64,
    payout_id: Option<i64>,
    payout_status: Option<&'static str>,
}

impl<'a> From<&'a UnpaidPayment> for UnpaidDetail<'a> {
    fn from(unpaid: &'a UnpaidPayment) -> Self {
        let payment = &unpaid.payment;
        Self {
            payment_id: payment.id,
            request_id: payment.request.request_id.as_str(),
            franchise_id: payment.request.merchant.as_str(),
            amount: payment.charge.payout,
            reason: unpaid.reason.as_str(),
            paid_at: instant(&payment.paid_at()),
            waiting_seconds: payment.waiting_seconds(OffsetDateTime::now_utc()),
            payout_id: unpaid.last_payout.map(|(id, _)| id),
            payout_status: unpaid.last_payout.map(|(_, status)| status.as_str()),
        }
    }
}

async fn unpaid<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.unpaid().await {
        Ok(unpaid) => {
            Json(unpaid.iter().map(UnpaidDetail::from).collect::<Vec<_>>()).into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutDetail<'a> {
    payout_id: i64,
    request_id: String,
    payment_id: i64,
    attempt: i32,
    merchant_id: &'a str,
    amount: i64,
    bank_name: &'a str,
    bank_account_number: &'a str,
    payout_status: &'static str,
    refusal_code: Option<&'a str>,
    refusal_message: Option<&'a str>,
    payment_status: &'static str,
    last_attempt: bool,
    requested_at: String,
    answered_at: Option<String>,
    acknowledged_at: Option<String>,
    outcome: Option<&'static str>,
    waiting_seconds: i64,
}

impl<'a> From<&'a Payout> for PayoutDetail<'a> {
    fn from(payout: &'a Payout) -> Self {
        Self {
            payout_id: payout.id,
            request_id: payout.attempt.request_id(),
            payment_id: payout.attempt.payment_id,
            attempt: payout.attempt.attempt,
            merchant_id: payout.merchant.as_str(),
            amount: payout.amount,
            bank_name: &payout.attempt.account.bank_name,
            bank_account_number: &payout.attempt.account.account_number,
            payout_status: payout.status.as_str(),
            refusal_code: payout.refusal.as_ref().map(|refusal| refusal.code.as_str()),
            refusal_message: payout
                .refusal
                .as_ref()
                .map(|refusal| refusal.message.as_str()),
            payment_status: payout.payment_status.as_str(),
            last_attempt: payout.last_attempt,
            requested_at: instant(&payout.requested_at),
            answered_at: payout.answered_at.as_ref().map(instant),
            acknowledged_at: payout.acknowledged_at.as_ref().map(instant),
            outcome: payout.outcome.map(CloseOutcome::as_str),
            waiting_seconds: (payout.answered_at.unwrap_or_else(OffsetDateTime::now_utc)
                - payout.requested_at)
                .whole_seconds()
                .max(0),
        }
    }
}

async fn payouts<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    let status = uri
        .query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .find_map(|pair| pair.strip_prefix("status="))
        .and_then(PayoutStatus::parse);
    let Some(status) = status else {
        return rejected(
            "PAYOUT_STATUS_UNKNOWN",
            "Send the status UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID or CLOSED_BUT_PAID as a query parameter.",
        )
        .into_response();
    };
    match web.payments.payouts(status).await {
        Ok(payouts) => {
            Json(payouts.iter().map(PayoutDetail::from).collect::<Vec<_>>()).into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

enum PayoutAction {
    AskAgain,
    NewAttempt,
    Acknowledge,
    AcknowledgeClosedButPaid,
    Close(PayoutStatus),
}

impl PayoutAction {
    fn not_waiting(&self) -> Answer {
        Answer {
            error: "PAYOUT_NOT_WAITING",
            message: match self {
                Self::AskAgain => {
                    "No payout with this id is the unconfirmed, processing or reviewed last attempt of a paid payment of a merchant that is switched on, so nothing changed."
                }
                Self::NewAttempt => {
                    "No payout with this id is the refused last attempt of a paid payment of a merchant that is switched on, so nothing was sent."
                }
                Self::Acknowledge => {
                    "No payout with this id was refused by the bank although its money moved and waits to be acknowledged, so nothing changed."
                }
                Self::AcknowledgeClosedButPaid => {
                    "No payout with this id was closed as not paid without the bank, paid by the bank later and waits to be acknowledged, so nothing changed."
                }
                Self::Close(_) => {
                    "No payout with this id is the last attempt of a paid payment that needs review, so nothing changed."
                }
            },
        }
    }
}

fn action_refused(refused: ActionRefused, not_waiting: Answer, path: &str) -> Response {
    match refused {
        ActionRefused::NotWaiting => not_waiting.answer(StatusCode::CONFLICT),
        ActionRefused::NotHeld => Answer {
            error: "PAYMENT_NOT_HELD_BY_THE_LEDGER",
            message: "No paid payment with this id of a merchant that is switched on waits because the ledger refused its payout, so nothing changed.",
        }
        .answer(StatusCode::CONFLICT),
        ActionRefused::PayoutsStopped => Answer {
            error: "PAYOUTS_STOPPED",
            message: "Settlement pays nothing out until a settlement manager lifts the payout stop, so the bank was not asked.",
        }
        .answer(StatusCode::CONFLICT),
        ActionRefused::LedgerNotRead => Answer {
            error: "LEDGER_NOT_READ",
            message: "The reconciliation of the ledger could not be read, so the bank was not asked. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        ActionRefused::BankAnswered => Answer {
            error: "BANK_ANSWERED",
            message: "The bank answered the inquiry made before the close, so the payout follows the bank and nothing was closed.",
        }
        .answer(StatusCode::CONFLICT),
        ActionRefused::TransferNotCancelled => Answer {
            error: "TRANSFER_NOT_CANCELLED",
            message: "banking-service could not cancel the transfer of the payout or close it as not paid, so nothing was closed. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        ActionRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

async fn act_on_payout<S: PaymentUseCases>(
    web: &Web<S>,
    action: PayoutAction,
    payout_id: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let fields = match Fields::json(headers, body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    if matches!(action, PayoutAction::AcknowledgeClosedButPaid) && reason.reference.is_none() {
        return rejected(
            "REVIEW_REFERENCE_REQUIRED",
            "Send the reference of the evidence from the bank, 1 to 200 characters.",
        )
        .into_response();
    }
    let not_waiting = action.not_waiting();
    let Ok(id) = payout_id.parse::<i64>() else {
        return not_waiting.answer(StatusCode::CONFLICT);
    };
    let acted = match action {
        PayoutAction::AskAgain => web.payments.ask_bank_again(id, reason).await,
        PayoutAction::NewAttempt => web.payments.send_new_attempt(id, reason).await,
        PayoutAction::Acknowledge => {
            web.payments
                .acknowledge(id, PayoutStatus::PaidDespiteRefusal, reason)
                .await
        }
        PayoutAction::AcknowledgeClosedButPaid => {
            web.payments
                .acknowledge(id, PayoutStatus::ClosedButPaid, reason)
                .await
        }
        PayoutAction::Close(closed_as) => web.payments.close_payout(id, closed_as, reason).await,
    };
    match acted {
        Ok(payout) => Json(PayoutDetail::from(&payout)).into_response(),
        Err(refused) => action_refused(refused, not_waiting, uri.path()),
    }
}

async fn ask_bank_again<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_payout(
        &web,
        PayoutAction::AskAgain,
        &payout_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn send_new_attempt<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_payout(
        &web,
        PayoutAction::NewAttempt,
        &payout_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn acknowledge<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_payout(
        &web,
        PayoutAction::Acknowledge,
        &payout_id,
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn acknowledge_closed_but_paid<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let action = PayoutAction::AcknowledgeClosedButPaid;
    act_on_payout(&web, action, &payout_id, &uri, &headers, &body).await
}

async fn close_as_paid<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let action = PayoutAction::Close(PayoutStatus::ClosedAsPaid);
    act_on_payout(&web, action, &payout_id, &uri, &headers, &body).await
}

async fn close_as_not_paid<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payout_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let action = PayoutAction::Close(PayoutStatus::ClosedAsNotPaid);
    act_on_payout(&web, action, &payout_id, &uri, &headers, &body).await
}

async fn settle_again<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payment_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let not_waiting = PayoutAction::NewAttempt.not_waiting();
    let Ok(id) = payment_id.parse::<i64>() else {
        return action_refused(ActionRefused::NotHeld, not_waiting, uri.path());
    };
    match web.payments.settle_again(id, reason).await {
        Ok(payment) => Json(PaymentDetail::from(&payment)).into_response(),
        Err(refused) => action_refused(refused, not_waiting, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MismatchDetail {
    mismatch_id: i64,
    merchant_id: Option<String>,
    equation: &'static str,
    expected: i64,
    in_flight: i64,
    found: i64,
    first_seen_at: String,
    last_checked_at: String,
    holds_payouts: bool,
}

impl From<&StoredMismatch> for MismatchDetail {
    fn from(stored: &StoredMismatch) -> Self {
        Self {
            mismatch_id: stored.id,
            merchant_id: stored
                .mismatch
                .merchant
                .map(|merchant| merchant.to_string()),
            equation: stored.mismatch.equation.as_str(),
            expected: stored.mismatch.expected,
            in_flight: stored.mismatch.in_flight,
            found: stored.mismatch.found,
            first_seen_at: instant(&stored.first_seen_at),
            last_checked_at: instant(&stored.last_checked_at),
            holds_payouts: stored.holds_payouts(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MismatchList {
    checked_at: Option<String>,
    mismatches: Vec<MismatchDetail>,
}

impl From<&MerchantReconciliation> for MismatchList {
    fn from(reconciliation: &MerchantReconciliation) -> Self {
        Self {
            checked_at: reconciliation.checked_at.as_ref().map(instant),
            mismatches: reconciliation
                .mismatches
                .iter()
                .map(MismatchDetail::from)
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconciliationDetail {
    merchant_id: String,
    status: &'static str,
    checked_at: Option<String>,
    since: Option<String>,
}

impl ReconciliationDetail {
    fn of(merchant: &MembershipId, reconciliation: &MerchantReconciliation) -> Self {
        Self {
            merchant_id: merchant.as_str().to_owned(),
            status: reconciliation.state().as_str(),
            checked_at: reconciliation.checked_at.as_ref().map(instant),
            since: reconciliation.since().as_ref().map(instant),
        }
    }
}

async fn merchant_mismatches<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
) -> Response {
    match web.payments.merchant_mismatches().await {
        Ok(reconciliation) => Json(MismatchList::from(&reconciliation)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn reconciliation_of<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match web.payments.merchant_reconciliation(&merchant).await {
        Ok(reconciliation) => {
            Json(ReconciliationDetail::of(&merchant, &reconciliation)).into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn reconcile_again<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let merchant = match merchant_id(&merchant) {
        Ok(merchant) => merchant,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.reconcile_merchant_again(&merchant, reason).await {
        Ok(reconciliation) => Json(MerchantReconciledAgain {
            reconciliation: ReconciliationDetail::of(&merchant, &reconciliation),
            mismatches: MismatchList::from(&reconciliation).mismatches,
        })
        .into_response(),
        Err(ReconcileRefused::LedgerNotRead) => Answer {
            error: "LEDGER_NOT_READ",
            message: "The ledger of each merchant could not be read, so the payments were not reconciled. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReconcileRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleDetail {
    every_seconds: i64,
    changed_at: Option<String>,
    checked_at: Option<String>,
    due_at: Option<String>,
}

impl From<&ReconcileSchedule> for ScheduleDetail {
    fn from(schedule: &ReconcileSchedule) -> Self {
        Self {
            every_seconds: schedule.every.seconds(),
            changed_at: schedule.changed_at.as_ref().map(instant),
            checked_at: schedule.checked_at.as_ref().map(instant),
            due_at: schedule.due_at().as_ref().map(instant),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleChangeDetail<'a> {
    every_seconds_before: i64,
    every_seconds_after: i64,
    reason_code: &'a str,
    reason: &'a str,
    reference: Option<&'a str>,
    staff: &'a str,
    changed_at: String,
}

impl<'a> From<&'a ScheduleChange> for ScheduleChangeDetail<'a> {
    fn from(change: &'a ScheduleChange) -> Self {
        Self {
            every_seconds_before: change.every_before,
            every_seconds_after: change.every_after,
            reason_code: &change.reason_code,
            reason: &change.reason,
            reference: change.reference.as_deref(),
            staff: &change.staff,
            changed_at: instant(&change.changed_at),
        }
    }
}

async fn reconcile_schedule<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
) -> Response {
    match web.payments.reconcile_schedule().await {
        Ok(schedule) => Json(ScheduleDetail::from(&schedule)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn change_reconcile_schedule<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let Some(every) = fields
        .decimal("everySeconds")
        .ok()
        .flatten()
        .and_then(|seconds| {
            seconds.whole_within(
                ReconcileEvery::SHORTEST_SECONDS,
                ReconcileEvery::LONGEST_SECONDS,
            )
        })
        .and_then(ReconcileEvery::of_seconds)
    else {
        return rejected(
            "RECONCILE_EVERY_OUT_OF_RANGE",
            format!(
                "Send everySeconds as a whole number of seconds from {} to {}.",
                ReconcileEvery::SHORTEST_SECONDS,
                ReconcileEvery::LONGEST_SECONDS
            ),
        )
        .into_response();
    };
    match web.payments.change_reconcile_schedule(every, reason).await {
        Ok(schedule) => Json(ScheduleDetail::from(&schedule)).into_response(),
        Err(ScheduleRefused::Unchanged) => Answer {
            error: "RECONCILE_EVERY_UNCHANGED",
            message: "The reconciliation of each merchant already runs on this schedule, so nothing changed.",
        }
        .answer(StatusCode::CONFLICT),
        Err(ScheduleRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

async fn reconcile_schedule_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
) -> Response {
    match web.payments.reconcile_schedule_changes().await {
        Ok(changes) => Json(
            changes
                .iter()
                .map(ScheduleChangeDetail::from)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantReconciledAgain {
    #[serde(flatten)]
    reconciliation: ReconciliationDetail,
    mismatches: Vec<MismatchDetail>,
}

async fn finish_settlement<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(payment_id) = fields.text("paymentId") else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let Some(payment_id) = payment_id.as_deref().and_then(member_number) else {
        return rejected("INVALID_PAYMENT_ID", "Send the paymentId as a number.").into_response();
    };
    match web.payments.finish_settlement(payment_id).await {
        Ok(settled) => Json(SettlementResult {
            payment_id: settled.payment.id,
            payment_status: settled.payment.status.as_str(),
            already_settled: settled.already_settled,
        })
        .into_response(),
        Err(refused) => {
            let (status, error, message) = match refused {
                SettlementRefused::PaymentNotFound => (
                    StatusCode::NOT_FOUND,
                    "PAYMENT_NOT_FOUND",
                    "No payment has this paymentId.",
                ),
                SettlementRefused::PaymentNotPaid => (
                    StatusCode::CONFLICT,
                    "PAYMENT_NOT_PAID",
                    "Only a paid payment can be settled.",
                ),
                SettlementRefused::PayoutNotRecorded => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "PAYOUT_NOT_RECORDED",
                    "The ledger did not record the payout, so the payment stays paid. Send the same request again.",
                ),
                SettlementRefused::StoreFailed => {
                    return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path());
                }
            };
            Answer { error, message }.answer(status)
        }
    }
}

async fn history<S: PaymentUseCases>(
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
    match web.payments.history(&membership_id).await {
        Ok(history) => payments(&history),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

fn merchant_id(value: &str) -> Result<MembershipId, Rejected> {
    MembershipId::parse(value).ok_or_else(|| {
        rejected(
            "INVALID_MERCHANT_ID",
            "Send the merchantId as the member number of a corporate member.",
        )
    })
}

async fn merchant<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match web.payments.merchant(&merchant).await {
        Ok(merchant) => Json(MerchantDetail::from(&merchant)).into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

async fn reader<S: PaymentUseCases>(
    web: &Web<S>,
    headers: &HeaderMap,
    merchant: &str,
    path: &str,
) -> Result<MembershipId, Box<Response>> {
    let refused = |answer: Response| Box::new(answer);
    may_act_for(headers, Some(merchant)).map_err(|not_yours| refused(not_yours.into_response()))?;
    let merchant = merchant_id(merchant).map_err(|rejection| refused(rejection.into_response()))?;
    if headers.contains_key(SITE_HEADER)
        || headers.contains_key(STAFF_HEADER)
        || !headers.contains_key(AUTHORIZATION)
    {
        return Ok(merchant);
    }
    match key_holder(web, headers).await {
        Ok(holder) if holder == merchant => Ok(merchant),
        Ok(_) => Err(refused(NOT_YOUR_MERCHANT.answer(StatusCode::FORBIDDEN))),
        Err(not_taken) => Err(refused(not_taken.answer(path))),
    }
}

struct Asked(Vec<(String, String)>);

struct Repeated;

impl Asked {
    fn one(&self, name: &str) -> Result<Option<&str>, Repeated> {
        let mut values = self
            .0
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str());
        match (values.next(), values.next()) {
            (value, None) => Ok(value),
            _ => Err(Repeated),
        }
    }

    fn period(&self) -> Result<Period, Rejected> {
        let at = |name: &str| -> Result<Option<OffsetDateTime>, Repeated> {
            self.one(name)?
                .map(|text| jaypay_common::instant::parse(text).ok_or(Repeated))
                .transpose()
        };
        let invalid = || {
            rejected(
                "INVALID_PERIOD",
                "Send from and to as RFC 3339 instants, from before to.",
            )
        };
        let (Ok(from), Ok(to)) = (at("from"), at("to")) else {
            return Err(invalid());
        };
        Period::new(from, to).ok_or_else(invalid)
    }

    fn page(&self) -> Result<Page, Rejected> {
        let whole = |name: &str| -> Result<Option<i64>, Repeated> {
            self.one(name)?
                .map(|text| text.parse::<i64>().map_err(|_| Repeated))
                .transpose()
        };
        let invalid = || {
            rejected(
                "INVALID_PAGE",
                "Send size as a whole number from 1 to 200 and before as the nextBefore of the page before.",
            )
        };
        let (Ok(before), Ok(size)) = (whole("before"), whole("size")) else {
            return Err(invalid());
        };
        Page::new(before, size).ok_or_else(invalid)
    }

    fn received(&self, merchant: MembershipId) -> Result<ReceivedFilter, Rejected> {
        let status = match self.one("status") {
            Ok(None) => None,
            Ok(Some(status)) => Some(PaymentStatus::parse(status).ok_or(Repeated)),
            Err(repeated) => Some(Err(repeated)),
        }
        .transpose()
        .map_err(|_| {
            rejected(
                "PAYMENT_STATUS_UNKNOWN",
                "Send the status REQUESTED, PAID, FAILED or SETTLED.",
            )
        })?;
        let order_id = match self.one("orderId") {
            Ok(None) => None,
            Ok(Some(order_id)) => Some(OrderId::parse(order_id).ok_or(Repeated)),
            Err(repeated) => Some(Err(repeated)),
        }
        .transpose()
        .map_err(|_| {
            rejected(
                "INVALID_ORDER_ID",
                "Send an orderId of 1 to 64 letters, digits, '-' or '_'.",
            )
        })?;
        Ok(ReceivedFilter {
            merchant,
            period: self.period()?,
            status,
            order_id,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReceivedDetail<'a> {
    payment_id: i64,
    request_id: &'a str,
    order_id: Option<&'a str>,
    amount: i64,
    fee_rate_basis_points: i32,
    fee: i64,
    payout: i64,
    payment_status: &'static str,
    unpaid_reason: Option<&'static str>,
    requested_at: String,
    approved_at: Option<String>,
}

impl<'a> From<&'a ReceivedPayment> for ReceivedDetail<'a> {
    fn from(received: &'a ReceivedPayment) -> Self {
        let payment = &received.payment;
        Self {
            payment_id: payment.id,
            request_id: payment.request.request_id.as_str(),
            order_id: received.order_id.as_ref().map(OrderId::as_str),
            amount: payment.request.price.amount(),
            fee_rate_basis_points: payment.fee_rate.basis_points(),
            fee: payment.charge.fee,
            payout: payment.charge.payout,
            payment_status: payment.status.as_str(),
            unpaid_reason: received.unpaid.map(|reason| reason.as_str()),
            requested_at: instant(&payment.requested_at),
            approved_at: payment.approved_at.as_ref().map(instant),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReceivedList<'a> {
    payments: Vec<ReceivedDetail<'a>>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SalesDetail<'a> {
    merchant_id: &'a str,
    from: Option<String>,
    to: Option<String>,
    count: i64,
    sales: i64,
    fees: i64,
    paid_out: i64,
    not_paid_out: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoveredPayment {
    payment_id: i64,
    attempt: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaidOutDetail<'a> {
    payout_id: i64,
    request_id: &'a str,
    amount: i64,
    bank_name: &'a str,
    bank_account_number: &'a str,
    payout_status: &'static str,
    not_paid_reason: Option<&'static str>,
    refusal_code: Option<&'a str>,
    requested_at: String,
    answered_at: Option<String>,
    payments: Vec<CoveredPayment>,
}

impl<'a> From<&'a MerchantPayout> for PaidOutDetail<'a> {
    fn from(payout: &'a MerchantPayout) -> Self {
        Self {
            payout_id: payout.id,
            request_id: &payout.request_id,
            amount: payout.amount,
            bank_name: &payout.account.bank_name,
            bank_account_number: &payout.account.account_number,
            payout_status: payout.status.as_str(),
            not_paid_reason: payout.status.unpaid_reason().map(|reason| reason.as_str()),
            refusal_code: payout.refusal_code.as_deref(),
            requested_at: instant(&payout.requested_at),
            answered_at: payout.answered_at.as_ref().map(instant),
            payments: payout
                .payments
                .iter()
                .map(|&(payment_id, attempt)| CoveredPayment {
                    payment_id,
                    attempt,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaidOutList<'a> {
    payouts: Vec<PaidOutDetail<'a>>,
    next_before: Option<i64>,
}

async fn received<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let asked = Asked(asked);
    let (filter, page) = match (asked.received(merchant), asked.page()) {
        (Ok(filter), Ok(page)) => (filter, page),
        (Err(rejection), _) | (_, Err(rejection)) => return rejection.into_response(),
    };
    match web.payments.received(&filter, page).await {
        Ok(Listed { items, next_before }) => Json(ReceivedList {
            payments: items.iter().map(ReceivedDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn sales<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let period = match Asked(asked).period() {
        Ok(period) => period,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.sales(&merchant, period).await {
        Ok(Sales {
            count,
            sales,
            fees,
            paid_out,
            not_paid_out,
        }) => Json(SalesDetail {
            merchant_id: merchant.as_str(),
            from: period.from.as_ref().map(instant),
            to: period.to.as_ref().map(instant),
            count,
            sales,
            fees,
            paid_out,
            not_paid_out,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn payouts_of<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let asked = Asked(asked);
    let (period, page) = match (asked.period(), asked.page()) {
        (Ok(period), Ok(page)) => (period, page),
        (Err(rejection), _) | (_, Err(rejection)) => return rejection.into_response(),
    };
    match web.payments.payouts_of(&merchant, period, page).await {
        Ok(Listed { items, next_before }) => Json(PaidOutList {
            payouts: items.iter().map(PaidOutDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn change_merchant<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let (Ok(fee_rate), Ok(status)) = (
        fields.decimal("feeRateBasisPoints"),
        fields.text("merchantStatus"),
    ) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let changed = match merchant_id(&merchant).and_then(|id| {
        let fee_rate = fee_rate
            .and_then(|fee_rate| fee_rate.whole_within(0, FEE_RATE_MAX))
            .and_then(FeeRate::new)
            .ok_or_else(|| {
                rejected(
                    "INVALID_FEE_RATE",
                    "Send a feeRateBasisPoints that is a whole number from 0 to 1000.",
                )
            })?;
        let status = status
            .as_deref()
            .and_then(MerchantStatus::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_MERCHANT_STATUS",
                    "Send a merchantStatus of ACTIVE or SUSPENDED.",
                )
            })?;
        Ok(Merchant {
            id,
            fee_rate,
            status,
        })
    }) {
        Ok(changed) => changed,
        Err(rejection) => return rejection.into_response(),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    match web.payments.change_merchant(changed, reason).await {
        Ok(standing) => Json(MerchantDetail::from(&standing)).into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyChangeDetail<'a> {
    change_id: i64,
    key_id: i64,
    prefix: &'a str,
    action: &'static str,
    changed_by: &'a str,
    staff: Option<&'a str>,
    reason_code: Option<&'a str>,
    reason: Option<&'a str>,
    reference: Option<&'a str>,
    service: Option<&'a str>,
    changed_at: String,
}

impl<'a> KeyChangeDetail<'a> {
    fn of(change: &'a KeyChange, names_staff: bool) -> Self {
        Self {
            change_id: change.id,
            key_id: change.key_id,
            prefix: &change.prefix,
            action: change.action.as_str(),
            changed_by: &change.changed_by,
            staff: change.staff.as_deref().filter(|_| names_staff),
            reason_code: change.reason_code.as_deref(),
            reason: change.reason.as_deref(),
            reference: change.reference.as_deref(),
            service: change.service.as_deref(),
            changed_at: instant(&change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyChangeList<'a> {
    changes: Vec<KeyChangeDetail<'a>>,
    next_before: Option<i64>,
}

async fn key_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    let names_staff = staff::names_staff(&headers);
    match web.payments.key_changes(&merchant, page).await {
        Ok(Listed { items, next_before }) => Json(KeyChangeList {
            changes: items
                .iter()
                .map(|change| KeyChangeDetail::of(change, names_staff))
                .collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn merchant_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    let names_staff = staff::names_staff(&headers);
    match web.payments.merchant_changes(&merchant, page).await {
        Ok(Listed { items, next_before }) => Json(ChangeList {
            changes: items
                .iter()
                .map(|change| ChangeDetail::of(change, names_staff))
                .collect(),
            next_before,
        })
        .into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

async fn payout_stop<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.payout_stop().await {
        Ok(latest) => Json(PayoutStopDetail::from(latest.as_ref())).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn merchant_payout_stops<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
) -> Response {
    match web.payments.merchant_payout_stops().await {
        Ok(stops) => Json(
            stops
                .iter()
                .map(|stop| PayoutStopDetail::from(Some(stop)))
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

fn stopped_merchant(fields: &Fields) -> Result<Option<MembershipId>, Box<Response>> {
    match fields.text("merchantId") {
        Ok(None) => Ok(None),
        Ok(Some(merchant)) => merchant_id(&merchant)
            .map(Some)
            .map_err(|rejected| Box::new(rejected.into_response())),
        Err(_) => Err(Box::new(INVALID_REQUEST.answer(StatusCode::BAD_REQUEST))),
    }
}

async fn stop_payouts<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let merchant = match stopped_merchant(&fields) {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match web.payments.stop_payouts(merchant, reason).await {
        Ok(stopped) => Json(PayoutStopDetail::from(Some(&stopped))).into_response(),
        Err(StopRefused::AlreadyStopped) => Answer {
            error: "PAYOUTS_ALREADY_STOPPED",
            message: "A stop of these payouts is in force, so nothing changed. Lift it first to stop them for another reason.",
        }
        .answer(StatusCode::CONFLICT),
        Err(StopRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

async fn lift<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields = match Fields::json(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(reason) = fields.text("reason") else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let Some(staff) = headers
        .get(STAFF_HEADER)
        .and_then(|staff| staff.to_str().ok())
        .map(java::strip)
        .filter(|staff| !staff.is_empty())
    else {
        return Answer {
            error: "STAFF_NOT_NAMED",
            message: "Lift the stop through the settlement site, which names the staff member who lifts it.",
        }
        .answer(StatusCode::FORBIDDEN);
    };
    let merchant = match stopped_merchant(&fields) {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let reason = java::strip(reason.as_deref().unwrap_or_default());
    if reason.is_empty() || java::length(reason) > LONGEST_LIFT_REASON {
        return rejected(
            "LIFT_REASON_REQUIRED",
            "Send the reason for lifting the stop, 1 to 1000 characters.",
        )
        .into_response();
    }
    let whole = merchant.is_none();
    match web.payments.lift_payout_stop(merchant, staff, reason).await {
        Ok(lifted) => Json(PayoutStopDetail::from(Some(&lifted))).into_response(),
        Err(LiftRefused::NotStopped) => Answer {
            error: "PAYOUTS_NOT_STOPPED",
            message: if whole {
                "Settlement pays out, so there is no stop to lift."
            } else {
                "No stop of the payouts of this merchant is in force, so there is nothing to lift."
            },
        }
        .answer(StatusCode::CONFLICT),
        Err(LiftRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn payment_refused(refused: PaymentRefused, path: &str) -> Response {
    let (status, error, message) = match refused {
        PaymentRefused::Refused(Refusal::InvalidPayer) => (
            StatusCode::BAD_REQUEST,
            "INVALID_PAYER",
            "The paying member does not exist or is not valid.",
        ),
        PaymentRefused::Refused(Refusal::InvalidMerchant) => (
            StatusCode::BAD_REQUEST,
            "INVALID_MERCHANT",
            "The merchant is not a valid corporate member.",
        ),
        PaymentRefused::Refused(Refusal::MerchantSuspended) => (
            StatusCode::BAD_REQUEST,
            "MERCHANT_SUSPENDED",
            "The merchant is switched off and takes no payments.",
        ),
        PaymentRefused::RequestIdReused => (
            StatusCode::CONFLICT,
            "REQUEST_ID_REUSED",
            "This requestId was already used for a different payment.",
        ),
        PaymentRefused::NotConfirmed => (
            StatusCode::SERVICE_UNAVAILABLE,
            "PAYMENT_NOT_CONFIRMED",
            "The wallet did not confirm the payment. Send the same request again.",
        ),
        PaymentRefused::MembershipNotConfirmed => return membership_not_confirmed(),
        PaymentRefused::StoreFailed => {
            return default_error(StatusCode::INTERNAL_SERVER_ERROR, path);
        }
    };
    Answer { error, message }.answer(status)
}

fn merchant_refused(refused: MerchantRefused, path: &str) -> Response {
    match refused {
        MerchantRefused::NotFound => Answer {
            error: "MERCHANT_NOT_FOUND",
            message: "The merchantId names no merchant.",
        }
        .answer(StatusCode::NOT_FOUND),
        MerchantRefused::MembershipNotConfirmed => membership_not_confirmed(),
        MerchantRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

fn membership_not_confirmed() -> Response {
    Answer {
        error: "MEMBERSHIP_NOT_CONFIRMED",
        message: "A member could not be checked, so nothing changed. Send the same request again.",
    }
    .answer(StatusCode::SERVICE_UNAVAILABLE)
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("application/json"))
}

fn member_number(value: &str) -> Option<i64> {
    MembershipId::parse(value).map(|number| number.number())
}

#[derive(Default)]
struct Fields(HashMap<String, Box<RawValue>>);

struct Unreadable;

enum BodyRefused {
    NotJson,
    Unreadable,
}

impl BodyRefused {
    fn answer(self, path: &str) -> Response {
        match self {
            BodyRefused::NotJson => default_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, path),
            BodyRefused::Unreadable => INVALID_REQUEST.answer(StatusCode::BAD_REQUEST),
        }
    }
}

impl Fields {
    fn json(headers: &HeaderMap, body: &[u8]) -> Result<Self, BodyRefused> {
        if !is_json(headers) {
            return Err(BodyRefused::NotJson);
        }
        serde_json::from_slice(body)
            .map(Self)
            .map_err(|_| BodyRefused::Unreadable)
    }

    fn raw(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|raw| raw.get())
    }

    fn text(&self, name: &str) -> Result<Option<String>, Unreadable> {
        text(self.raw(name))
    }

    fn decimal(&self, name: &str) -> Result<Option<Decimal>, Unreadable> {
        decimal(self.raw(name))
    }
}

struct PaymentBody {
    request_id: Option<String>,
    request_membership_id: Option<String>,
    franchise_id: Option<String>,
    request_price: Option<Decimal>,
}

impl PaymentBody {
    fn read(fields: &Fields) -> Result<Self, Unreadable> {
        Ok(Self {
            request_id: fields.text("requestId")?,
            request_membership_id: fields.text("requestMembershipId")?,
            franchise_id: fields.text("franchiseId")?,
            request_price: fields.decimal("requestPrice")?,
        })
    }

    fn parse(self, amount_max: i64) -> Result<NewPayment, Rejected> {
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
        let payer = self
            .request_membership_id
            .as_deref()
            .and_then(MembershipId::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_PAYER",
                    "Send the requestMembershipId as a member number.",
                )
            })?;
        let merchant = self
            .franchise_id
            .as_deref()
            .and_then(MembershipId::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_MERCHANT",
                    "Send the franchiseId as the member number of a corporate member.",
                )
            })?;
        let price = self
            .request_price
            .and_then(|price| price.whole_within(1, amount_max))
            .and_then(Price::new)
            .ok_or_else(|| {
                rejected(
                    "INVALID_AMOUNT",
                    format!("Send a requestPrice that is a whole number from 1 to {amount_max}."),
                )
            })?;
        Ok(NewPayment {
            request_id,
            payer,
            merchant,
            price,
        })
    }
}

struct SessionBody {
    order_id: Option<String>,
    amount: Option<Decimal>,
    order_name: Option<String>,
    return_url: Option<String>,
}

impl SessionBody {
    fn read(fields: &Fields) -> Result<Self, Unreadable> {
        Ok(Self {
            order_id: fields.text("orderId")?,
            amount: fields.decimal("amount")?,
            order_name: fields.text("orderName")?,
            return_url: fields.text("returnUrl")?,
        })
    }

    fn parse(self, merchant: MembershipId, amount_max: i64) -> Result<NewSession, Rejected> {
        let order_id = self
            .order_id
            .as_deref()
            .and_then(OrderId::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_ORDER_ID",
                    "Send an orderId of 1 to 64 letters, digits, '-' or '_'.",
                )
            })?;
        let price = self
            .amount
            .and_then(|amount| amount.whole_within(1, amount_max))
            .and_then(Price::new)
            .ok_or_else(|| {
                rejected(
                    "INVALID_AMOUNT",
                    format!("Send an amount that is a whole number from 1 to {amount_max}."),
                )
            })?;
        let order_name = self
            .order_name
            .as_deref()
            .map(java::strip)
            .filter(|name| !name.is_empty() && java::length(name) <= LONGEST_ORDER_NAME)
            .ok_or_else(|| {
                rejected(
                    "INVALID_ORDER_NAME",
                    "Send an orderName of 1 to 100 characters.",
                )
            })?
            .to_owned();
        let return_url = self
            .return_url
            .as_deref()
            .and_then(ReturnUrl::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_RETURN_URL",
                    "Send a returnUrl that starts with https://, or with http://localhost or http://127.0.0.1 for development.",
                )
            })?;
        Ok(NewSession {
            merchant,
            order_id,
            order_name,
            price,
            return_url,
        })
    }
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

    fn whole_within(&self, min: i64, max: i64) -> Option<i64> {
        if self.digits.is_empty() {
            return (min..=max).contains(&0).then_some(0);
        }
        if self.negative || self.exponent < 0 {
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
        (min..=max).contains(&value).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(text: &str, min: i64, max: i64) -> Option<i64> {
        Decimal::parse(text)?.whole_within(min, max)
    }

    #[test]
    fn takes_a_price_that_is_a_positive_whole_number_within_the_limit() {
        assert_eq!(whole("10000000", 1, 10_000_000), Some(10_000_000));
        assert_eq!(whole("3000.00", 1, 10_000_000), Some(3000));
        assert_eq!(whole("1e3", 1, 10_000_000), Some(1000));
        assert_eq!(whole("12.5E1", 1, 10_000_000), Some(125));
    }

    #[test]
    fn refuses_a_price_that_is_not_a_positive_whole_number_within_the_limit() {
        for refused in [
            "-1000",
            "0",
            "0.0",
            "-0",
            "10000001",
            "1.5",
            "9223372036854775808",
            "1e400",
        ] {
            assert_eq!(whole(refused, 1, 10_000_000), None, "{refused}");
        }
        assert_eq!(Decimal::parse("ten"), None);
    }

    #[test]
    fn takes_a_fee_rate_from_zero_to_one_thousand_basis_points() {
        for (text, expected) in [
            ("0", Some(0)),
            ("-0", Some(0)),
            ("0.000", Some(0)),
            ("100", Some(100)),
            ("1000", Some(1000)),
            ("1E+3", Some(1000)),
            ("1e3", Some(1000)),
            ("1001", None),
            ("10000", None),
            ("-1", None),
            ("99.5", None),
        ] {
            assert_eq!(whole(text, 0, FEE_RATE_MAX), expected, "{text}");
        }
    }

    #[test]
    fn reads_a_number_or_a_string_where_a_text_field_is_expected() {
        assert_eq!(text(Some("\"7\"")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("7")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("null")).ok(), Some(None));
        assert!(text(Some("{}")).is_err());
    }
}
