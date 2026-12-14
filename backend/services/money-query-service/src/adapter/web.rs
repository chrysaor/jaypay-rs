use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    consumer::Handler,
    parked::{self, ParkedRecords},
};
use jaypay_common::{
    error::{JsonBody, Refusal, default_error},
    instant::text_in_millis,
    paging::{self, Mark, QueuePage},
    staff::{self, ReasonSent},
};
use serde::Serialize;
use uuid::Uuid;

use crate::application::{ClosedBy, Closing, RegionTotalUseCases, Waiting};

const RECHARGE_NOT_KEPT: Refusal = Refusal {
    error: "RECHARGE_NOT_KEPT",
    message: "No recharge with this message id was kept to wait for an address.",
};

const RECHARGE_NOT_WAITING: Refusal = Refusal {
    error: "RECHARGE_NOT_WAITING",
    message: "This recharge no longer waits: it was added to the region total or closed before.",
};

pub fn routes<S: RegionTotalUseCases>(totals: Arc<S>) -> Router {
    Router::new()
        .route(
            "/money/query/get-money-sum-by-address/{address}",
            get(total_at::<S>),
        )
        .route(
            "/money/query/recharges-waiting-for-address",
            get(waiting::<S>),
        )
        .route(
            "/money/query/recharges-waiting-for-address/{messageId}/close",
            post(close::<S>),
        )
        .with_state(totals)
}

async fn total_at<S: RegionTotalUseCases>(
    State(totals): State<Arc<S>>,
    Path(address): Path<String>,
    uri: Uri,
) -> Response {
    match totals.total_at(&address).await {
        Ok(total) => Json(total).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WaitingView {
    message_id: String,
    recharging_request_id: String,
    membership_id: String,
    amount: i64,
    recharged_at: String,
    reason: String,
    waiting_since: String,
    tries: i32,
    tried_at: Option<String>,
}

impl From<Waiting> for WaitingView {
    fn from(waiting: Waiting) -> Self {
        Self {
            message_id: waiting.recharge.message_id.to_string(),
            recharging_request_id: waiting.recharge.recharging_request_id,
            membership_id: waiting.recharge.membership_id,
            amount: waiting.recharge.amount,
            recharged_at: text_in_millis(waiting.recharge.recharged_at),
            reason: waiting.reason,
            waiting_since: text_in_millis(waiting.waiting_since),
            tries: waiting.tries,
            tried_at: waiting.tried_at.map(text_in_millis),
        }
    }
}

#[derive(Serialize)]
struct WaitingListView {
    count: i64,
    recharges: Vec<WaitingView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WaitingPageView {
    recharges: Vec<WaitingView>,
    next_after: Option<String>,
    total: i64,
}

async fn waiting<S: RegionTotalUseCases>(
    State(totals): State<Arc<S>>,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    if paging::sends_no_page(&query) {
        return match totals.waiting().await {
            Ok(list) => Json(WaitingListView {
                count: list.count,
                recharges: list.oldest.into_iter().map(WaitingView::from).collect(),
            })
            .into_response(),
            Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
        };
    }
    let page = match QueuePage::<Uuid>::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match totals.waiting_page(after, page.one_more()).await {
        Ok(list) => {
            let queued = page.cut(list.oldest, |waiting| Mark {
                since: waiting.waiting_since,
                id: waiting.recharge.message_id,
            });
            Json(WaitingPageView {
                recharges: queued.items.into_iter().map(WaitingView::from).collect(),
                next_after: queued.next_after,
                total: list.count,
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClosedView {
    message_id: String,
    closed_by: String,
}

async fn close<S: RegionTotalUseCases>(
    State(totals): State<Arc<S>>,
    Path(message_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    JsonBody(sent): JsonBody<ReasonSent>,
) -> Response {
    let Ok(message_id) = Uuid::parse_str(&message_id) else {
        return RECHARGE_NOT_KEPT.answer(StatusCode::NOT_FOUND);
    };
    let reason = match staff::staff_reason(sent, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let by = ClosedBy {
        staff: reason.staff,
        code: reason.code.to_owned(),
        note: reason.note,
        reference: reason.reference,
    };
    match totals.close(message_id, &by).await {
        Ok(Closing::Closed) => Json(ClosedView {
            message_id: message_id.to_string(),
            closed_by: by.staff,
        })
        .into_response(),
        Ok(Closing::Unknown) => RECHARGE_NOT_KEPT.answer(StatusCode::NOT_FOUND),
        Ok(Closing::NotWaiting) => RECHARGE_NOT_WAITING.answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub fn parked<H: Handler>(records: ParkedRecords, handler: Arc<H>) -> Router {
    Router::new()
        .route("/money/query/parked-records", get(parked::open::<H>))
        .route(
            "/money/query/parked-records/{topic}/{partition}/{offset}/process-again",
            post(parked::process_again::<H>),
        )
        .route(
            "/money/query/parked-records/{topic}/{partition}/{offset}/close",
            post(parked::close::<H>),
        )
        .with_state(parked::Reader::new(records, handler))
}
