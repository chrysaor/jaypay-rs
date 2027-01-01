use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    body::{Sent, Whole},
    error::{Refusal as Answer, default_error},
    paging::{HistoryPage, INVALID_PAGE},
    staff::{self, ReasonSent, STAFF_NOT_NAMED},
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{Asked, Served, Settling, instant, merchant_id, merchant_refused, read, review_reason};
use crate::{
    adapter::settlement_site::{self, Reader},
    application::{LimitRefused, MerchantRefused, PaymentUseCases, SettlementUseCases},
    domain::{
        MembershipId, RequestId,
        payout_limit::{
            ChangeByOnePerson, ChangeByTwoLogins, LimitChange, LimitChangesAsked, LimitCommand,
            PayoutLimit, PayoutWait, SignIn,
        },
    },
};

const INVALID_COMMAND_KEY: Answer = Answer {
    error: "INVALID_COMMAND_KEY",
    message: "Send a commandKey of 1 to 64 letters, digits, '-' or '_'.",
};

const INVALID_PAYOUT_LIMIT: Answer = Answer {
    error: "INVALID_PAYOUT_LIMIT",
    message: "Send either a maximum of 1 to 100000000000 or toDefault true, and as expectedMaximum the own limit of the merchant that was read, or null when it had none.",
};

const LIMITS_NOT_READ: Answer = Answer {
    error: "PAYOUT_LIMITS_NOT_READ",
    message: "money-service did not answer the payout limits in a form that is read. Read them again.",
};

const LIMIT_NOT_CONFIRMED: Answer = Answer {
    error: "PAYOUT_LIMIT_NOT_CONFIRMED",
    message: "money-service did not answer whether it changed the limit, so it may have changed. Send the same request again under the same commandKey: a change that was made is answered and not made twice.",
};

const LIMIT_NOT_JUDGED: Answer = Answer {
    error: "PAYOUT_LIMIT_NOT_JUDGED",
    message: "Your sign-in is older than 5 minutes, and money-service did not answer the default limit that tells whether this change raises what applies. The change was not sent to the ledger, so nothing changed. Send it again.",
};

const FRESH_SIGN_IN_REQUIRED: Answer = Answer {
    error: "FRESH_SIGN_IN_REQUIRED",
    message: "This change raises the limit that applies, which needs a sign-in of the last 5 minutes. It was not sent to the ledger, so it changed nothing. Sign in again and send it again.",
};

pub(super) fn routes<S: PaymentUseCases, P: SettlementUseCases>() -> Router<Served<S, P>> {
    Router::new()
        .route(
            "/settlement/payout-limits",
            get(limit::<P>).post(change::<P>),
        )
        .route("/settlement/payout-limits/changes", get(changes::<P>))
        .route_layer(middleware::from_fn(settlement_site::admit))
}

fn refused(refused: LimitRefused, not_answered: Answer, path: &str) -> Response {
    match refused {
        LimitRefused::NoMerchant => merchant_refused(MerchantRefused::NotFound, path),
        LimitRefused::NotAnswered => not_answered.answer(StatusCode::SERVICE_UNAVAILABLE),
        LimitRefused::NotJudged => LIMIT_NOT_JUDGED.answer(StatusCode::SERVICE_UNAVAILABLE),
        LimitRefused::SignInNotFresh => FRESH_SIGN_IN_REQUIRED.answer(StatusCode::FORBIDDEN),
        LimitRefused::RefusedByMoney(refusal) => (
            StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::CONFLICT),
            Json(json!({"error": refusal.error, "message": refusal.message})),
        )
            .into_response(),
        LimitRefused::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

fn shown(limit: &PayoutLimit, wait: Option<&PayoutWait>) -> Value {
    json!({
        "merchantId": limit.merchant.as_str(),
        "currency": limit.currency.as_str(),
        "applied": limit.applied,
        "own": limit.own,
        "default": limit.default,
        "largestByOnePerson": limit.largest_by_one_person,
        "smallerTotal": limit.smaller_total,
        "wait": wait.map(|wait| json!({
            "reason": wait.reason,
            "amount": wait.amount,
            "since": instant(&wait.since),
            "notedAt": instant(&wait.noted_at),
            "stuck": wait.is_stuck(),
        })),
    })
}

fn by_one_person(change: &ChangeByOnePerson) -> Value {
    json!({
        "by": "ONE_PERSON",
        "changeNumber": change.number,
        "commandKey": change.key,
        "merchantId": change.merchant.as_str(),
        "currency": change.currency.as_str(),
        "ownBefore": change.own_before,
        "ownAfter": change.own_after,
        "defaultThen": change.default_then,
        "staff": change.staff,
        "reasonCode": change.reason_code,
        "reason": change.reason,
        "reference": change.reference,
        "changedAt": change.changed_at,
    })
}

fn by_two_logins(change: &ChangeByTwoLogins) -> Value {
    json!({
        "by": "TWO_LOGINS",
        "requestKey": change.key,
        "version": change.version,
        "merchantId": change.merchant.as_str(),
        "currency": change.currency.as_str(),
        "ownBefore": change.own_before,
        "ownAfter": change.own_after,
        "requestedBy": change.requested_by,
        "approvedBy": change.approved_by,
        "reason": change.reason,
        "reference": change.reference,
        "changedAt": change.changed_at,
    })
}

fn merchant_named(merchant: Option<&str>) -> Result<MembershipId, Box<Response>> {
    merchant_id(merchant.unwrap_or_default()).map_err(|rejected| Box::new(rejected.into_response()))
}

async fn limit<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = Asked(asked);
    let merchant = match merchant_named(asked.one("merchantId").ok().flatten()) {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match settlement.payout_limit(&merchant).await {
        Ok((limit, wait)) => Json(shown(&limit, wait.as_ref())).into_response(),
        Err(not_read) => refused(not_read, LIMITS_NOT_READ, uri.path()),
    }
}

fn changes_asked(asked: Vec<(String, String)>) -> Result<LimitChangesAsked, Box<Response>> {
    let size = HistoryPage::<String>::asked(&asked)?.size;
    let asked = Asked(asked);
    let merchant = match asked.one("merchantId") {
        Ok(None) => None,
        named => Some(merchant_named(named.ok().flatten())?),
    };
    let before = asked
        .one("before")
        .map_err(|_| Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST)))?
        .map(str::to_owned);
    Ok(LimitChangesAsked {
        merchant,
        before,
        size,
    })
}

async fn changes<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = match changes_asked(asked) {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    match settlement.payout_limit_changes(asked).await {
        Ok(page) => Json(json!({
            "changes": page.changes.iter().map(|change| match change {
                LimitChange::OnePerson(change) => by_one_person(change),
                LimitChange::TwoLogins(change) => by_two_logins(change),
            }).collect::<Vec<_>>(),
            "nextBefore": page.next_before,
        }))
        .into_response(),
        Err(not_read) => refused(not_read, LIMITS_NOT_READ, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitSent {
    #[serde(default)]
    command_key: Sent<String>,
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    maximum: Sent<Whole>,
    #[serde(default)]
    to_default: Sent<bool>,
    #[serde(default)]
    expected_maximum: Sent<Whole>,
    #[serde(flatten)]
    reason: ReasonSent,
}

fn amount(sent: Sent<Whole>, least: i64) -> Option<Option<i64>> {
    match sent.read().ok()? {
        None => Some(None),
        Some(amount) => amount.within(least, i64::MAX).map(Some),
    }
}

fn own_limit(maximum: Sent<Whole>, to_default: Sent<bool>) -> Option<Option<i64>> {
    match (
        amount(maximum, 1)?,
        to_default.read().ok()?.unwrap_or(false),
    ) {
        (Some(maximum), false) => Some(Some(maximum)),
        (None, true) => Some(None),
        _ => None,
    }
}

fn commanded(sent: LimitSent, headers: &HeaderMap) -> Result<LimitCommand, Box<Response>> {
    let invalid = |refusal: Answer| Box::new(refusal.answer(StatusCode::BAD_REQUEST));
    let merchant = merchant_named(sent.merchant_id.read().ok().flatten().as_deref())?;
    let key = sent
        .command_key
        .read()
        .ok()
        .flatten()
        .and_then(|key| RequestId::parse(&key))
        .ok_or_else(|| invalid(INVALID_COMMAND_KEY))?;
    let own =
        own_limit(sent.maximum, sent.to_default).ok_or_else(|| invalid(INVALID_PAYOUT_LIMIT))?;
    let seen = amount(sent.expected_maximum, 0).ok_or_else(|| invalid(INVALID_PAYOUT_LIMIT))?;
    Ok(LimitCommand {
        key,
        merchant,
        own,
        seen,
        by: review_reason(&sent.reason, headers)?,
        sign_in: SignIn::judged(staff::signed_in_at(headers), OffsetDateTime::now_utc()),
    })
}

async fn change<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if reader == Reader::Service || staff::staff_named(&headers).is_none() {
        return STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    }
    let sent: LimitSent = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let command = match commanded(sent, &headers) {
        Ok(command) => command,
        Err(refused) => return *refused,
    };
    match settlement.change_payout_limit(command).await {
        Ok(change) => Json(by_one_person(&change)).into_response(),
        Err(not_changed) => refused(not_changed, LIMIT_NOT_CONFIRMED, uri.path()),
    }
}
