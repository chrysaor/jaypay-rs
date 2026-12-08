use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header::AUTHORIZATION},
    response::{IntoResponse, Response},
};
use jaypay_common::{
    body::Sent,
    customer::{MEMBER_HEADER, SITE_HEADER, may_act_for},
    error::{Refusal as Answer, default_error},
    staff::{self, ReasonSent},
};
use serde::{Deserialize, Serialize};

use super::{
    Asked, NOT_YOUR_MERCHANT, STAFF_NOT_NAMED, Web, instant, key_holder, merchant_id,
    presented_key, read, reader, rejected, staff_named,
};
use crate::{
    adapter::webhook::webhook_url,
    application::{PaymentUseCases, StatementRefused, WebhookRefused},
    domain::{
        KeyScope, Listed, MembershipId, OrderId, ReasonCode,
        webhook::{
            Actor, ChangeReason, DeliveryStatus, EndpointChangeRecord, LONGEST_STATEMENT,
            MOST_STATEMENT_LINES, MOST_WEBHOOK_ENDPOINTS, Statement, StatementLine, UrlRefused,
            WebhookDelivery, WebhookEndpoint,
        },
    },
};

const NO_ACTOR: Answer = Answer {
    error: "INVALID_API_KEY",
    message: "Send an API key of the merchant with the WEBHOOK scope as Authorization: Bearer <key>.",
};

const ENDPOINT_NOT_FOUND: Answer = Answer {
    error: "WEBHOOK_ENDPOINT_NOT_FOUND",
    message: "The merchant has no webhook endpoint with this id.",
};

const ENDPOINT_NOT_ENABLED: Answer = Answer {
    error: "WEBHOOK_ENDPOINT_DISABLED",
    message: "The webhook endpoint is disabled. Add a new endpoint instead.",
};

const DELIVERY_NOT_FOUND: Answer = Answer {
    error: "WEBHOOK_DELIVERY_NOT_FOUND",
    message: "No webhook delivery of the merchant has this id.",
};

const DELIVERY_PENDING: Answer = Answer {
    error: "WEBHOOK_DELIVERY_PENDING",
    message: "The delivery is still tried. Resend it after it succeeds or fails.",
};

async fn webhook_actor<S: PaymentUseCases>(
    web: &Web<S>,
    headers: &HeaderMap,
    merchant: &str,
    path: &str,
) -> Result<(MembershipId, Actor), Box<Response>> {
    may_act_for(headers, Some(merchant))
        .map_err(|not_yours| Box::new(not_yours.into_response()))?;
    let merchant =
        merchant_id(merchant).map_err(|rejection| Box::new(rejection.into_response()))?;
    if let Some(staff) = staff_named(headers) {
        return Ok((merchant, Actor::Staff(staff)));
    }
    if headers.contains_key(SITE_HEADER) {
        let member = headers
            .get(MEMBER_HEADER)
            .and_then(|member| member.to_str().ok())
            .unwrap_or_default();
        return Ok((merchant, Actor::Member(format!("member:{member}"))));
    }
    if !headers.contains_key(AUTHORIZATION) {
        return Err(Box::new(NO_ACTOR.answer(StatusCode::UNAUTHORIZED)));
    }
    match key_holder(web, headers, KeyScope::Webhook).await {
        Ok(holder) if holder == merchant => {
            let prefix = presented_key(headers)
                .map(|key| key.prefix().to_owned())
                .unwrap_or_default();
            Ok((merchant, Actor::Member(format!("key:{prefix}"))))
        }
        Ok(_) => Err(Box::new(NOT_YOUR_MERCHANT.answer(StatusCode::FORBIDDEN))),
        Err(not_taken) => Err(Box::new(not_taken.answer(path))),
    }
}

fn change_reason(sent: ReasonSent, actor: Actor) -> Result<ChangeReason, Box<Response>> {
    let trimmed = |field: Sent<String>, longest: usize| {
        field
            .read()
            .ok()
            .flatten()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value.chars().count() <= longest)
    };
    let Some(note) = trimmed(sent.reason, staff::LONGEST_REASON) else {
        return Err(Box::new(
            rejected(
                "REASON_REQUIRED",
                "Send the reason for this change, 1 to 1000 characters.",
            )
            .into_response(),
        ));
    };
    let Some(code) = trimmed(sent.reason_code, 64).and_then(|code| ReasonCode::parse(&code)) else {
        return Err(Box::new(rejected(
            "REASON_CODE_UNKNOWN",
            "Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER.",
        )
        .into_response()));
    };
    Ok(ChangeReason {
        code,
        note,
        reference: trimmed(sent.reference, staff::LONGEST_REFERENCE),
        actor,
    })
}

#[derive(Deserialize)]
struct EndpointSent {
    #[serde(default)]
    url: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

fn refused(refusal: WebhookRefused, path: &str) -> Response {
    match refusal {
        WebhookRefused::Url(UrlRefused::NotHttps) => rejected(
            "WEBHOOK_URL_NOT_HTTPS",
            "Send a webhook URL that starts with https://.",
        )
        .into_response(),
        WebhookRefused::Url(UrlRefused::NotPublic) => rejected(
            "WEBHOOK_URL_NOT_PUBLIC",
            "Send a webhook URL whose host is a public name or address, not a private, loopback or link-local one.",
        )
        .into_response(),
        WebhookRefused::Url(UrlRefused::Unreadable | UrlRefused::HasCredentials) => rejected(
            "INVALID_WEBHOOK_URL",
            "Send url as an https URL of at most 2048 characters without a user name or password.",
        )
        .into_response(),
        WebhookRefused::TooManyEndpoints => (
            StatusCode::CONFLICT,
            Json(rejected(
                "TOO_MANY_WEBHOOK_ENDPOINTS",
                format!(
                    "A merchant has at most {MOST_WEBHOOK_ENDPOINTS} enabled webhook endpoints. Disable one first."
                ),
            )),
        )
            .into_response(),
        WebhookRefused::NotFound => ENDPOINT_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        WebhookRefused::NotEnabled => ENDPOINT_NOT_ENABLED.answer(StatusCode::CONFLICT),
        WebhookRefused::StillPending => DELIVERY_PENDING.answer(StatusCode::CONFLICT),
        WebhookRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointDetail<'a> {
    endpoint_id: i64,
    merchant_id: &'a str,
    url: &'a str,
    endpoint_status: &'static str,
    created_at: String,
    disabled_at: Option<String>,
    previous_signing_secret_valid_until: Option<String>,
}

impl<'a> From<&'a WebhookEndpoint> for EndpointDetail<'a> {
    fn from(endpoint: &'a WebhookEndpoint) -> Self {
        Self {
            endpoint_id: endpoint.id,
            merchant_id: endpoint.merchant.as_str(),
            url: &endpoint.url,
            endpoint_status: endpoint.status.as_str(),
            created_at: instant(&endpoint.created_at),
            disabled_at: endpoint.disabled_at.as_ref().map(instant),
            previous_signing_secret_valid_until: endpoint
                .previous_signing_secret_until
                .as_ref()
                .map(instant),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointWithSigningSecret<'a> {
    #[serde(flatten)]
    endpoint: EndpointDetail<'a>,
    signing_secret: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointList<'a> {
    endpoints: Vec<EndpointDetail<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointChangeDetail<'a> {
    change_id: i64,
    endpoint_id: i64,
    merchant_id: &'a str,
    change: &'static str,
    url: &'a str,
    changed_by: &'static str,
    staff: Option<&'a str>,
    member: Option<&'a str>,
    reason_code: &'static str,
    reason: &'a str,
    reference: Option<&'a str>,
    changed_at: String,
}

impl<'a> From<&'a EndpointChangeRecord> for EndpointChangeDetail<'a> {
    fn from(change: &'a EndpointChangeRecord) -> Self {
        Self {
            change_id: change.id,
            endpoint_id: change.endpoint_id,
            merchant_id: change.merchant.as_str(),
            change: change.change.as_str(),
            url: &change.url,
            changed_by: change.reason.actor.changed_by(),
            staff: change.reason.actor.staff(),
            member: change.reason.actor.member(),
            reason_code: change.reason.code.as_str(),
            reason: &change.reason.note,
            reference: change.reason.reference.as_deref(),
            changed_at: instant(&change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointChangeList<'a> {
    changes: Vec<EndpointChangeDetail<'a>>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeliveryDetail<'a> {
    delivery_id: i64,
    event_id: &'a str,
    event_type: &'a str,
    refund_id: i64,
    endpoint_id: i64,
    merchant_id: &'a str,
    url: &'a str,
    delivery_status: &'static str,
    attempts: i32,
    last_status_code: Option<i32>,
    last_error: Option<&'a str>,
    last_tried_at: Option<String>,
    next_attempt_at: Option<String>,
    delivered_at: Option<String>,
    failed_at: Option<String>,
    created_at: String,
}

impl<'a> From<&'a WebhookDelivery> for DeliveryDetail<'a> {
    fn from(delivery: &'a WebhookDelivery) -> Self {
        Self {
            delivery_id: delivery.id,
            event_id: &delivery.event_id,
            event_type: &delivery.event_type,
            refund_id: delivery.refund_id,
            endpoint_id: delivery.endpoint_id,
            merchant_id: delivery.merchant.as_str(),
            url: &delivery.url,
            delivery_status: delivery.status.as_str(),
            attempts: delivery.attempts,
            last_status_code: delivery.last_status_code,
            last_error: delivery.last_error.as_deref(),
            last_tried_at: delivery.last_tried_at.as_ref().map(instant),
            next_attempt_at: delivery.next_attempt_at.as_ref().map(instant),
            delivered_at: delivery.delivered_at.as_ref().map(instant),
            failed_at: delivery.failed_at.as_ref().map(instant),
            created_at: instant(&delivery.created_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeliveryList<'a> {
    deliveries: Vec<DeliveryDetail<'a>>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatementLineDetail<'a> {
    kind: &'static str,
    payment_id: i64,
    refund_id: Option<i64>,
    at: String,
    amount: i64,
    fee: Option<i64>,
    fee_back: Option<i64>,
    net: i64,
    order_id: Option<&'a str>,
}

impl<'a> From<&'a StatementLine> for StatementLineDetail<'a> {
    fn from(line: &'a StatementLine) -> Self {
        let refund = line.refund_id.is_some();
        Self {
            kind: line.kind.as_str(),
            payment_id: line.payment_id,
            refund_id: line.refund_id,
            at: instant(&line.at),
            amount: line.amount,
            fee: (!refund).then_some(line.fee),
            fee_back: refund.then_some(line.fee),
            net: if refund {
                line.fee - line.amount
            } else {
                line.amount - line.fee
            },
            order_id: line.order_id.as_ref().map(OrderId::as_str),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatementDetail<'a> {
    merchant_id: &'a str,
    from: String,
    to: String,
    lines: Vec<StatementLineDetail<'a>>,
    sales: i64,
    fees: i64,
    refunds: i64,
    fees_back: i64,
    net: i64,
}

fn delivery_status(
    asked: &Asked,
    default: Option<DeliveryStatus>,
) -> Result<Option<DeliveryStatus>, Box<Response>> {
    match asked.one("status") {
        Ok(None) => Ok(default),
        Ok(Some(status)) => DeliveryStatus::parse(status).map(Some).ok_or_else(|| {
            Box::new(
                rejected(
                    "INVALID_DELIVERY_STATUS",
                    "Send status as PENDING, SUCCEEDED or FAILED.",
                )
                .into_response(),
            )
        }),
        Err(_) => Err(Box::new(
            rejected(
                "INVALID_DELIVERY_STATUS",
                "Send status once, as PENDING, SUCCEEDED or FAILED.",
            )
            .into_response(),
        )),
    }
}

fn whole_id(value: &str, error: &'static str) -> Result<i64, Box<Response>> {
    value
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| {
            Box::new(rejected(error, "Send the id as a whole number above 0.").into_response())
        })
}

pub(super) async fn add_endpoint<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (merchant, actor) = match webhook_actor(&web, &headers, &merchant, uri.path()).await {
        Ok(acting) => acting,
        Err(refusal) => return *refusal,
    };
    let fields: EndpointSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refusal) => return refusal.answer(uri.path()),
    };
    let reason = match change_reason(fields.reason, actor) {
        Ok(reason) => reason,
        Err(refusal) => return *refusal,
    };
    let Ok(Some(url)) = fields.url.read() else {
        return refused(WebhookRefused::Url(UrlRefused::Unreadable), uri.path());
    };
    match web
        .payments
        .add_webhook_endpoint(&merchant, webhook_url(&url), reason)
        .await
    {
        Ok((endpoint, signing_secret)) => (
            StatusCode::CREATED,
            Json(EndpointWithSigningSecret {
                endpoint: EndpointDetail::from(&endpoint),
                signing_secret: &signing_secret,
            }),
        )
            .into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub(super) async fn endpoints<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let (merchant, _) = match webhook_actor(&web, &headers, &merchant, uri.path()).await {
        Ok(acting) => acting,
        Err(refusal) => return *refusal,
    };
    match web.payments.webhook_endpoints(&merchant).await {
        Ok(endpoints) => Json(EndpointList {
            endpoints: endpoints.iter().map(EndpointDetail::from).collect(),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn endpoint_change<S: PaymentUseCases>(
    web: &Web<S>,
    merchant: &str,
    endpoint: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<(MembershipId, i64, ChangeReason), Box<Response>> {
    let (merchant, actor) = webhook_actor(web, headers, merchant, uri.path()).await?;
    let endpoint = whole_id(endpoint, "INVALID_WEBHOOK_ENDPOINT_ID")?;
    let sent: ReasonSent =
        read(headers, body).map_err(|refusal| Box::new(refusal.answer(uri.path())))?;
    let reason = change_reason(sent, actor)?;
    Ok((merchant, endpoint, reason))
}

pub(super) async fn disable_endpoint<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path((merchant, endpoint)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (merchant, endpoint, reason) =
        match endpoint_change(&web, &merchant, &endpoint, &uri, &headers, &body).await {
            Ok(change) => change,
            Err(refusal) => return *refusal,
        };
    match web
        .payments
        .disable_webhook_endpoint(&merchant, endpoint, reason)
        .await
    {
        Ok(endpoint) => Json(EndpointDetail::from(&endpoint)).into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub(super) async fn rotate_signing_secret<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path((merchant, endpoint)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (merchant, endpoint, reason) =
        match endpoint_change(&web, &merchant, &endpoint, &uri, &headers, &body).await {
            Ok(change) => change,
            Err(refusal) => return *refusal,
        };
    match web
        .payments
        .rotate_signing_secret(&merchant, endpoint, reason)
        .await
    {
        Ok((endpoint, signing_secret)) => Json(EndpointWithSigningSecret {
            endpoint: EndpointDetail::from(&endpoint),
            signing_secret: &signing_secret,
        })
        .into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

pub(super) async fn endpoint_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path((merchant, endpoint)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let (merchant, _) = match webhook_actor(&web, &headers, &merchant, uri.path()).await {
        Ok(acting) => acting,
        Err(refusal) => return *refusal,
    };
    let endpoint = match whole_id(&endpoint, "INVALID_WEBHOOK_ENDPOINT_ID") {
        Ok(endpoint) => endpoint,
        Err(refusal) => return *refusal,
    };
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web
        .payments
        .webhook_endpoint_changes(&merchant, endpoint, page)
        .await
    {
        Ok(Listed { items, next_before }) => Json(EndpointChangeList {
            changes: items.iter().map(EndpointChangeDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(refusal) => refused(refusal, uri.path()),
    }
}

async fn listed_deliveries<S: PaymentUseCases>(
    web: &Web<S>,
    merchant: Option<&MembershipId>,
    asked: Asked,
    default: Option<DeliveryStatus>,
    path: &str,
) -> Response {
    let status = match delivery_status(&asked, default) {
        Ok(status) => status,
        Err(refusal) => return *refusal,
    };
    let page = match asked.page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web
        .payments
        .webhook_deliveries(merchant, status, page)
        .await
    {
        Ok(Listed { items, next_before }) => Json(DeliveryList {
            deliveries: items.iter().map(DeliveryDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

pub(super) async fn merchant_deliveries<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let (merchant, _) = match webhook_actor(&web, &headers, &merchant, uri.path()).await {
        Ok(acting) => acting,
        Err(refusal) => return *refusal,
    };
    listed_deliveries(&web, Some(&merchant), Asked(asked), None, uri.path()).await
}

pub(super) async fn all_deliveries<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    if staff_named(&headers).is_none() {
        return STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    }
    listed_deliveries(
        &web,
        None,
        Asked(asked),
        Some(DeliveryStatus::Failed),
        uri.path(),
    )
    .await
}

async fn resend<S: PaymentUseCases>(
    web: &Web<S>,
    merchant: Option<&MembershipId>,
    delivery: &str,
    reason: ChangeReason,
    path: &str,
) -> Response {
    let delivery = match whole_id(delivery, "INVALID_WEBHOOK_DELIVERY_ID") {
        Ok(delivery) => delivery,
        Err(refusal) => return *refusal,
    };
    match web
        .payments
        .resend_webhook_delivery(merchant, delivery, reason)
        .await
    {
        Ok(delivery) => Json(DeliveryDetail::from(&delivery)).into_response(),
        Err(WebhookRefused::NotFound) => DELIVERY_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(refusal) => refused(refusal, path),
    }
}

pub(super) async fn resend_merchant_delivery<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path((merchant, delivery)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (merchant, actor) = match webhook_actor(&web, &headers, &merchant, uri.path()).await {
        Ok(acting) => acting,
        Err(refusal) => return *refusal,
    };
    let fields: ReasonSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refusal) => return refusal.answer(uri.path()),
    };
    let reason = match change_reason(fields, actor) {
        Ok(reason) => reason,
        Err(refusal) => return *refusal,
    };
    resend(&web, Some(&merchant), &delivery, reason, uri.path()).await
}

pub(super) async fn resend_any_delivery<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(delivery): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(staff) = staff_named(&headers) else {
        return STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    };
    let fields: ReasonSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refusal) => return refusal.answer(uri.path()),
    };
    let reason = match change_reason(fields, Actor::Staff(staff)) {
        Ok(reason) => reason,
        Err(refusal) => return *refusal,
    };
    resend(&web, None, &delivery, reason, uri.path()).await
}

pub(super) async fn statement<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refusal) => return *refusal,
    };
    let period = match Asked(asked).period() {
        Ok(period) => period,
        Err(rejection) => return rejection.into_response(),
    };
    let days = LONGEST_STATEMENT.as_secs() / 86_400;
    match web.payments.statement(&merchant, period).await {
        Ok(statement) => {
            let Statement {
                lines,
                sales,
                fees,
                refunds,
                fees_back,
            } = &statement;
            Json(StatementDetail {
                merchant_id: merchant.as_str(),
                from: period.from.as_ref().map(instant).unwrap_or_default(),
                to: period.to.as_ref().map(instant).unwrap_or_default(),
                lines: lines.iter().map(StatementLineDetail::from).collect(),
                sales: *sales,
                fees: *fees,
                refunds: *refunds,
                fees_back: *fees_back,
                net: statement.net(),
            })
            .into_response()
        }
        Err(StatementRefused::PeriodRequired) => rejected(
            "STATEMENT_PERIOD_REQUIRED",
            format!("Send from and to, at most {days} days apart."),
        )
        .into_response(),
        Err(StatementRefused::PeriodTooLong) => rejected(
            "STATEMENT_PERIOD_TOO_LONG",
            format!("Send from and to at most {days} days apart."),
        )
        .into_response(),
        Err(StatementRefused::TooManyLines) => rejected(
            "STATEMENT_TOO_LONG",
            format!(
                "The period holds more than {MOST_STATEMENT_LINES} lines. Ask for a shorter period."
            ),
        )
        .into_response(),
        Err(StatementRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}
