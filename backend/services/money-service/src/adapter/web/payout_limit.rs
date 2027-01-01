use axum::{
    Router,
    body::to_bytes,
    extract::{Path, Query, Request, State},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    body::{self, Sent, Whole},
    database::Database,
    instant::text,
    paging::{HistoryPage, Mark},
    staff::ReasonSent,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Refused, Rejection, answered,
    direct_call::{called_by, positive},
    named_reason, store_failed,
};
use crate::{
    adapter::payout_batch::limit::{
        self, KeptChange, LimitChange, LimitChanged, ListedChange, MerchantLimit,
    },
    domain::{
        CURRENCY,
        payout_limit::{LARGEST_OF_ONE_TRANSFER, LimitAsked, LimitRefused},
        well_formed_request_id,
    },
};

const PAYMENT: &str = "payment-service";
const MOST_BYTES_OF_A_CHANGE: usize = 8 * 1024;

pub(super) fn routes(database: Database) -> Router {
    Router::new()
        .route(
            "/ledger/payout-limits/merchants/{merchantId}",
            get(read).post(change),
        )
        .route("/ledger/payout-limits/changes", get(changes))
        .with_state(database)
}

fn of_payment_service(request: &Request) -> Result<(), Refused> {
    called_by(request, PAYMENT)
        .map_err(|refused| Refused::Answered(Box::new(refused.into_response())))
}

fn merchant_of(sent: &str) -> Result<i64, Refused> {
    positive(sent).ok_or_else(|| {
        Refused::Rejected(Rejection::new(
            "INVALID_MEMBERSHIP_ID",
            "Send the merchantId as a member number.",
        ))
    })
}

fn shown(merchant_id: i64, limit: MerchantLimit) -> Value {
    let now = limit.now();
    json!({
        "merchantId": merchant_id.to_string(), "currency": CURRENCY,
        "applied": limit.applied(), "own": limit.own, "default": limit.default_now(),
        "largestByOnePerson": now.largest_by_one_person, "smallerTotal": now.smaller_total,
    })
}

async fn read(
    State(database): State<Database>,
    Path(merchant): Path<String>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    let caller = of_payment_service(&request);
    drop(request);
    let answer = async {
        caller?;
        let merchant_id = merchant_of(&merchant)?;
        let read = async {
            let mut connection = database.pool().acquire().await?;
            limit::limit_of(&mut connection, merchant_id).await
        };
        Ok(shown(merchant_id, read.await.map_err(store_failed)?))
    };
    answered(&path, answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeSent {
    #[serde(default)]
    command_key: Sent<String>,
    #[serde(default)]
    maximum: Sent<Whole>,
    #[serde(default)]
    to_default: Sent<bool>,
    #[serde(default)]
    expected_maximum: Sent<Whole>,
    #[serde(default)]
    staff: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

fn limit_asked(
    maximum: Sent<Whole>,
    to_default: Sent<bool>,
    seen: Sent<Whole>,
) -> Option<LimitAsked> {
    let amount = |sent: Sent<Whole>, least| match sent.read().ok()? {
        None => Some(None),
        Some(amount) => amount.within(least, LARGEST_OF_ONE_TRANSFER).map(Some),
    };
    let own = match (
        amount(maximum, 1)?,
        to_default.read().ok()?.unwrap_or(false),
    ) {
        (Some(maximum), false) => Some(maximum),
        (None, true) => None,
        _ => return None,
    };
    Some(LimitAsked {
        own,
        seen: amount(seen, 0)?,
    })
}

fn kept(change: &KeptChange) -> Value {
    json!({
        "by": "ONE_PERSON", "changeNumber": change.change_number,
        "commandKey": change.command_key, "merchantId": change.merchant_id.to_string(),
        "currency": change.currency, "ownBefore": change.own_before,
        "ownAfter": change.own_after, "defaultThen": change.default_then,
        "staff": change.staff, "reasonCode": change.reason_code, "reason": change.reason,
        "reference": change.reference, "changedAt": text(change.changed_at),
    })
}

fn refused(refused: LimitRefused) -> Refused {
    Refused::Conflict(Rejection::new(
        refused.name(),
        match refused {
            LimitRefused::ChangedMeanwhile => {
                "The limit of the merchant is no longer the expectedMaximum. Nothing changed. Read the limit again."
            }
            LimitRefused::NotChanged => "The merchant already has this limit. Nothing changed.",
            LimitRefused::AboveOnePerson => {
                "The limit is above the most that one person may set. Nothing changed. A higher limit takes the two logins."
            }
            LimitRefused::AboveTheTotal => {
                "The limit is above a total limit of the payouts. Nothing changed."
            }
        },
    ))
}

async fn change(
    State(database): State<Database>,
    Path(merchant): Path<String>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    let answer = async {
        of_payment_service(&request)?;
        let (parts, sent) = request.into_parts();
        let bytes = to_bytes(sent, MOST_BYTES_OF_A_CHANGE)
            .await
            .map_err(|_| Refused::Body(body::BodyRefused::Unreadable))?;
        let sent: ChangeSent = body::read(&parts.headers, &bytes)?;
        let merchant_id = merchant_of(&merchant)?;
        let key = sent
            .command_key
            .read()
            .ok()
            .flatten()
            .filter(|key| well_formed_request_id(key))
            .ok_or_else(|| {
                Rejection::new(
                    "INVALID_COMMAND_KEY",
                    "Send a commandKey of 1 to 64 letters, digits, '-' or '_'.",
                )
            })?;
        let asked = limit_asked(sent.maximum, sent.to_default, sent.expected_maximum)
            .ok_or_else(|| {
                Rejection::new(
                    "INVALID_PAYOUT_LIMIT",
                    "Send either a maximum of 1 to 100000000000 or toDefault true, and as expectedMaximum the own limit of the merchant that was read, or null when it had none.",
                )
            })?;
        let by = named_reason(sent.staff, sent.reason)?;
        let change = LimitChange {
            key: &key,
            merchant_id,
            asked,
            by: &by,
        };
        match limit::change(&database, &change)
            .await
            .map_err(store_failed)?
        {
            LimitChanged::Kept(change) => Ok(kept(&change)),
            LimitChanged::Refused(because, limit) => {
                tracing::warn!(
                    merchant_id,
                    staff = by.staff,
                    asked = asked.own,
                    seen = asked.seen,
                    own = limit.own,
                    refused = because.name(),
                    "A change of the payout limit of a merchant was refused"
                );
                Err(refused(because))
            }
            LimitChanged::OtherContent => Err(Refused::Conflict(Rejection::new(
                "COMMAND_KEY_REUSED",
                "This commandKey was used for a command with another content. Nothing changed.",
            ))),
            LimitChanged::NotCommitted => Err(Refused::Unavailable(Rejection::new(
                "PAYOUT_LIMIT_NOT_COMMITTED",
                "The locks of the payout limits were not given in time, so the change was not committed and nothing changed. Send it again under the same commandKey.",
            ))),
        }
    };
    answered(&path, answer.await)
}

fn listed(change: &ListedChange) -> Value {
    if !change.by_two_logins {
        return json!({
            "by": "ONE_PERSON", "changeNumber": change.number, "commandKey": change.key,
            "merchantId": change.merchant_id.to_string(), "currency": change.currency,
            "ownBefore": change.own_before, "ownAfter": change.own_after,
            "defaultThen": change.default_then, "staff": change.staff,
            "reasonCode": change.reason_code, "reason": change.reason,
            "reference": change.reference, "changedAt": text(change.changed_at),
        });
    }
    json!({
        "by": "TWO_LOGINS", "requestKey": change.key, "version": change.number,
        "merchantId": change.merchant_id.to_string(), "currency": change.currency,
        "ownBefore": change.own_before, "ownAfter": change.own_after,
        "requestedBy": change.staff, "approvedBy": change.approved_by,
        "reason": change.reason, "reference": change.reference,
        "changedAt": text(change.changed_at),
    })
}

async fn changes(
    State(database): State<Database>,
    Query(query): Query<Vec<(String, String)>>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    let caller = of_payment_service(&request);
    drop(request);
    let answer = async {
        caller?;
        let mut merchants = query.iter().filter(|(name, _)| name == "merchantId");
        let merchant_id = match (merchants.next(), merchants.next()) {
            (None, _) => None,
            (Some((_, merchant)), None) => Some(merchant_of(merchant)?),
            _ => return Err(merchant_of("").unwrap_err()),
        };
        let page = HistoryPage::<String>::asked(&query).map_err(Refused::Answered)?;
        let found = limit::changes(&database, merchant_id, page.before.clone(), page.one_more())
            .await
            .map_err(store_failed)?;
        let history = page.cut(found, |change| Mark {
            since: change.changed_at,
            id: change.id.clone(),
        });
        Ok(json!({
            "changes": history.items.iter().map(listed).collect::<Vec<_>>(),
            "nextBefore": history.next_before,
        }))
    };
    answered(&path, answer.await)
}
