use jaypay_common::instant::text;
use std::sync::Arc;
use time::OffsetDateTime;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::error::{Refusal, default_error};
use jaypay_common::{
    consumer::Handler,
    parked::{self, ParkedRecords},
};
use serde::Serialize;

use jaypay_common::paging::{self, HistoryPage, Mark};

use crate::{
    application::{FlowUseCases, FlowsAsked},
    domain::{Flow, FlowRef, FlowStatus, FlowSummary, FlowType, RecordedStep},
};

const FLOW_NOT_FOUND: Refusal = Refusal {
    error: "FLOW_NOT_FOUND",
    message: "No flow has this type and id.",
};
const INVALID_STATUS: Refusal = Refusal {
    error: "INVALID_STATUS",
    message: "Ask for the status IN_PROGRESS, SUCCEEDED or FAILED, or for none.",
};
const INVALID_FLOW_TYPE: Refusal = Refusal {
    error: "INVALID_FLOW_TYPE",
    message: "Ask for one of the flow types [RECHARGE, REMITTANCE, PAYMENT, SETTLEMENT], or for none.",
};

pub fn routes<S: FlowUseCases>(flows: Arc<S>) -> Router {
    Router::new()
        .route("/flows", get(recent::<S>))
        .route("/flows/{flowType}/{flowId}", get(timeline::<S>))
        .with_state(flows)
}

fn time(at: OffsetDateTime) -> String {
    text(at)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FlowView<'a> {
    flow_type: &'static str,
    flow_id: &'a str,
    status: &'static str,
    membership_id: Option<&'a str>,
    amount: Option<i64>,
    started_at: String,
    updated_at: String,
    last_step: &'static str,
    failed_step: Option<&'static str>,
    step_count: i32,
}

impl<'a> From<&'a FlowSummary> for FlowView<'a> {
    fn from(flow: &'a FlowSummary) -> Self {
        Self {
            flow_type: flow.flow.flow_type().as_str(),
            flow_id: flow.flow.flow_id(),
            status: flow.status.as_str(),
            membership_id: flow.membership_id.as_deref(),
            amount: flow.amount,
            started_at: time(flow.started_at),
            updated_at: time(flow.updated_at),
            last_step: flow.last_step.as_str(),
            failed_step: flow.failed_step.map(|step| step.as_str()),
            step_count: flow.step_count,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StepView<'a> {
    step: &'static str,
    service: &'a str,
    outcome: &'static str,
    reason: Option<&'a str>,
    occurred_at: String,
}

impl<'a> From<&'a RecordedStep> for StepView<'a> {
    fn from(step: &'a RecordedStep) -> Self {
        Self {
            step: step.step.as_str(),
            service: &step.service,
            outcome: step.outcome.as_str(),
            reason: step.reason.as_deref(),
            occurred_at: time(step.occurred_at),
        }
    }
}

#[derive(Serialize)]
struct TimelineView<'a> {
    #[serde(flatten)]
    summary: FlowView<'a>,
    steps: Vec<StepView<'a>>,
}

impl<'a> From<&'a Flow> for TimelineView<'a> {
    fn from(flow: &'a Flow) -> Self {
        Self {
            summary: FlowView::from(&flow.summary),
            steps: flow.steps.iter().map(StepView::from).collect(),
        }
    }
}

fn parameter(query: &[(String, String)], name: &str) -> Option<String> {
    let values: Vec<&str> = query
        .iter()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .collect();
    (!values.is_empty()).then(|| values.join(","))
}

async fn recent<S: FlowUseCases>(
    State(flows): State<Arc<S>>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let flow_type = match parameter(&query, "flowType").map(|value| FlowType::parse(&value)) {
        None => None,
        Some(Some(flow_type)) => Some(flow_type),
        Some(None) => return INVALID_FLOW_TYPE.answer(StatusCode::BAD_REQUEST),
    };
    let status = match parameter(&query, "status").map(|value| FlowStatus::parse(&value)) {
        None => None,
        Some(Some(status)) => Some(status),
        Some(None) => return INVALID_STATUS.answer(StatusCode::BAD_REQUEST),
    };
    let search = parameter(&query, "q").filter(|search| !search.trim().is_empty());
    if paging::sends_no_page(&query) {
        let asked = FlowsAsked {
            flow_type,
            status,
            search,
            before: None,
        };
        return match flows.recent(&asked).await {
            Ok(found) => Json(found.iter().map(FlowView::from).collect::<Vec<_>>()).into_response(),
            Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
        };
    }
    let page = match HistoryPage::<String>::asked(&query) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let asked = FlowsAsked {
        flow_type,
        status,
        search,
        before: page.before.clone().map(|mark| (mark.since, mark.id)),
    };
    match flows.page(&asked, page.one_more()).await {
        Ok(found) => {
            let listed = page.cut(found, |flow| Mark {
                since: flow.started_at,
                id: flow.flow.key(),
            });
            Json(FlowPage {
                flows: listed.items.iter().map(FlowView::from).collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FlowPage<'a> {
    flows: Vec<FlowView<'a>>,
    next_before: Option<String>,
}

async fn timeline<S: FlowUseCases>(
    State(flows): State<Arc<S>>,
    Path((flow_type, flow_id)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let Some(flow) = FlowType::parse(&flow_type).and_then(|kind| FlowRef::new(kind, &flow_id))
    else {
        return FLOW_NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    match flows.flow(&flow).await {
        Ok(Some(found)) => Json(TimelineView::from(&found)).into_response(),
        Ok(None) => FLOW_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub fn parked<H: Handler>(records: ParkedRecords, handler: Arc<H>) -> Router {
    Router::new()
        .route("/flows/parked-records", get(parked::open::<H>))
        .route(
            "/flows/parked-records/{topic}/{partition}/{offset}/process-again",
            post(parked::process_again::<H>),
        )
        .route(
            "/flows/parked-records/{topic}/{partition}/{offset}/close",
            post(parked::close::<H>),
        )
        .with_state(parked::Reader::new(records, handler))
}
