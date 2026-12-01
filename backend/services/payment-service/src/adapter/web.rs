use std::{collections::HashMap, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, SecondsFormat, Utc};
use jaypay_common::{
    customer::may_act_for,
    error::{Refusal as Answer, default_error},
};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{
    application::{
        LiftRefused, MerchantRefused, PaymentRefused, PaymentUseCases, SettlementRefused,
    },
    domain::{
        FeeRate, MembershipId, Merchant, MerchantStatus, NewPayment, Payment, PayoutStop, Price,
        Refusal, RequestId,
    },
};

pub const STAFF_HEADER: &str = "x-jaypay-staff";
const LONGEST_LIFT_REASON: usize = 1000;
const FEE_RATE_MAX: i64 = 10_000;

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
        .route("/payment/finish-settlement", post(finish_settlement::<S>))
        .route("/payment/history/{membershipId}", get(history::<S>))
        .route(
            "/merchants/{merchantId}",
            get(merchant::<S>).put(change_merchant::<S>),
        )
        .route("/settlement/payout-stop", get(payout_stop::<S>))
        .route("/settlement/payout-stop/lift", post(lift::<S>))
        .with_state(Arc::new(Web {
            payments,
            amount_max,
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

fn instant(at: &DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::AutoSi, true)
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
}

impl<'a> From<&'a Merchant> for MerchantDetail<'a> {
    fn from(merchant: &'a Merchant) -> Self {
        Self {
            merchant_id: merchant.id.as_str(),
            fee_rate_basis_points: merchant.fee_rate.basis_points(),
            merchant_status: merchant.status.as_str(),
        }
    }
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
}

impl<'a> From<Option<&'a PayoutStop>> for PayoutStopDetail<'a> {
    fn from(latest: Option<&'a PayoutStop>) -> Self {
        let lift = latest.and_then(|stop| stop.lift.as_ref());
        Self {
            stopped: latest.is_some_and(PayoutStop::active),
            reason: latest.map(|stop| stop.reason.as_str()),
            stopped_at: latest.map(|stop| instant(&stop.stopped_at)),
            lifted_by: lift.map(|lift| lift.lifted_by.as_str()),
            lift_reason: lift.map(|lift| lift.reason.as_str()),
            lifted_at: lift.map(|lift| instant(&lift.lifted_at)),
        }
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
) -> Response {
    let merchant = match merchant_id(&merchant) {
        Ok(merchant) => merchant,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.merchant(&merchant).await {
        Ok(merchant) => Json(MerchantDetail::from(&merchant)).into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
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
                    "Send a feeRateBasisPoints that is a whole number from 0 to 10000.",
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
    match web.payments.change_merchant(changed).await {
        Ok(merchant) => Json(MerchantDetail::from(&merchant)).into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

async fn payout_stop<S: PaymentUseCases>(State(web): State<Arc<Web<S>>>, uri: Uri) -> Response {
    match web.payments.payout_stop().await {
        Ok(latest) => Json(PayoutStopDetail::from(latest.as_ref())).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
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
        .map(java_strip)
        .filter(|staff| !staff.is_empty())
    else {
        return Answer {
            error: "STAFF_NOT_NAMED",
            message: "Lift the stop through the admin console, which names the staff member who lifts it.",
        }
        .answer(StatusCode::FORBIDDEN);
    };
    let reason = java_strip(reason.as_deref().unwrap_or_default());
    if reason.is_empty() || reason.encode_utf16().count() > LONGEST_LIFT_REASON {
        return rejected(
            "LIFT_REASON_REQUIRED",
            "Send the reason for lifting the stop, 1 to 1000 characters.",
        )
        .into_response();
    }
    match web.payments.lift_payout_stop(staff, reason).await {
        Ok(lifted) => Json(PayoutStopDetail::from(Some(&lifted))).into_response(),
        Err(LiftRefused::NotStopped) => Answer {
            error: "PAYOUTS_NOT_STOPPED",
            message: "Settlement pays out, so there is no stop to lift.",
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

fn java_whitespace(character: char) -> bool {
    matches!(character, '\t'..='\r' | '\u{1c}'..='\u{1f}')
        || character.is_whitespace()
            && !matches!(character, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}

fn java_strip(value: &str) -> &str {
    value.trim_matches(java_whitespace)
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
    fn takes_a_fee_rate_from_zero_to_ten_thousand_basis_points() {
        for (text, expected) in [
            ("0", Some(0)),
            ("-0", Some(0)),
            ("0.000", Some(0)),
            ("100", Some(100)),
            ("10000", Some(10000)),
            ("1E+4", Some(10000)),
            ("1e4", Some(10000)),
            ("10001", None),
            ("-1", None),
            ("99.5", None),
        ] {
            assert_eq!(whole(text, 0, FEE_RATE_MAX), expected, "{text}");
        }
    }

    #[test]
    fn strips_the_whitespace_java_strips() {
        assert_eq!(java_strip(" \t ops-admin \u{2003}"), "ops-admin");
        assert_eq!(java_strip("\u{a0}reason\u{a0}"), "\u{a0}reason\u{a0}");
        assert_eq!(java_strip(" \n "), "");
    }

    #[test]
    fn reads_a_number_or_a_string_where_a_text_field_is_expected() {
        assert_eq!(text(Some("\"7\"")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("7")).ok(), Some(Some("7".to_owned())));
        assert_eq!(text(Some("null")).ok(), Some(None));
        assert!(text(Some("{}")).is_err());
    }
}
