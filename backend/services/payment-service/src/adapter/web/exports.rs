use std::sync::Arc;

use axum::{
    Extension, Json,
    body::Body,
    extract::{Query, State},
    http::{
        HeaderMap, StatusCode, Uri,
        header::{CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use jaypay_common::{
    approval_book::{ApprovalRequest, ApprovalStatus, ApprovalView},
    error::default_error,
};
use serde::Serialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{
    Asked, CONTROL_NOT_READ, MismatchDetail, NegativeBalanceDetail, PayoutDetail, PayoutStopDetail,
    RefundDetail, STAFF_NOT_NAMED, ScheduleChangeDetail, UnpaidDetail, Web, instant,
    payout_status_unknown, refund_status_unknown, rejected, staff_named, unpaid_reason_asked,
    webhooks::DeliveryDetail,
};
use crate::{
    adapter::{
        csv,
        settlement_site::{Reader, SettlementRole, groups_held, mask_member_ids},
    },
    application::{ControlNow, PaymentUseCases, StoreFailed},
    domain::{
        ControlBlock, Listed, PayoutStatus, RefundStatus,
        export::{
            Bounded, CSV, EXPORT_ROW_LIMIT, ExportOutcome, ExportRecord, MemberIds, NewExport,
            within_the_limit,
        },
        webhook::DeliveryStatus,
    },
};

const DIGITS_OF_AN_ACCOUNT_SHOWN: usize = 4;

struct Export {
    view: &'static str,
    list: &'static str,
    columns: &'static [&'static str],
}

const PAYOUTS: Export = Export {
    view: "payouts",
    list: "payouts",
    columns: &[
        "payoutId",
        "requestId",
        "paymentId",
        "attempt",
        "merchantId",
        "amount",
        "bankName",
        "bankAccountLast4",
        "payoutStatus",
        "refusalCode",
        "refusalMessage",
        "paymentStatus",
        "lastAttempt",
        "requestedAt",
        "answeredAt",
        "acknowledgedAt",
        "outcome",
        "waitingSeconds",
        "publicId",
    ],
};

const UNPAID_PAYMENTS: Export = Export {
    view: "unpaid-payments",
    list: "unpaid-payments",
    columns: &[
        "paymentId",
        "requestId",
        "franchiseId",
        "amount",
        "reason",
        "paidAt",
        "waitingSeconds",
        "payoutId",
        "payoutStatus",
        "publicId",
    ],
};

const MISMATCHES: Export = Export {
    view: "merchant-reconciliation",
    list: "merchant-reconciliation",
    columns: &[
        "mismatchId",
        "merchantId",
        "equation",
        "expected",
        "inFlight",
        "found",
        "givenUp",
        "firstSeenAt",
        "lastCheckedAt",
        "holdsPayouts",
    ],
};

const SCHEDULE_CHANGES: Export = Export {
    view: "reconciliation-schedule",
    list: "reconciliation-schedule-changes",
    columns: &[
        "changedAt",
        "staff",
        "everySecondsBefore",
        "everySecondsAfter",
        "reasonCode",
        "reason",
        "reference",
    ],
};

const MERCHANT_PAYOUT_STOPS: Export = Export {
    view: "payout-stop",
    list: "payout-stop-merchants",
    columns: &[
        "stopId",
        "merchantId",
        "stopped",
        "cause",
        "stoppedAt",
        "stoppedBy",
        "reasonCode",
        "reason",
        "reference",
        "liftedAt",
        "liftedBy",
        "liftReasonCode",
        "liftReason",
        "liftReference",
    ],
};

const MERCHANT_PAYOUT_BLOCKS: Export = Export {
    view: "payout-stop",
    list: "payout-stop-merchants",
    columns: &[
        "stopId",
        "merchantId",
        "stopped",
        "cause",
        "stoppedAt",
        "stoppedBy",
        "reasonCode",
        "reason",
        "reference",
        "liftedAt",
        "liftedBy",
        "liftReasonCode",
        "liftReason",
        "liftReference",
        "authority",
        "blockId",
    ],
};

const APPROVALS: Export = Export {
    view: "approvals",
    list: "approvals",
    columns: &[
        "approvalId",
        "action",
        "subject",
        "amount",
        "needed",
        "why",
        "requestedBy",
        "reasonCode",
        "reason",
        "reference",
        "detail",
        "status",
        "outcome",
        "requestedAt",
        "decisions",
    ],
};

const REFUNDS: Export = Export {
    view: "refunds",
    list: "refunds",
    columns: &[
        "refundId",
        "paymentId",
        "merchantId",
        "payerId",
        "amount",
        "feeBack",
        "merchantShare",
        "reason",
        "memo",
        "requesterKind",
        "requester",
        "reference",
        "refundStatus",
        "refusalReason",
        "approvalReason",
        "afterPayout",
        "ledgerEntryKey",
        "requestedAt",
        "concludedAt",
        "ledgerDefectAt",
        "orderId",
        "publicId",
        "paymentPublicId",
    ],
};

const NEGATIVE_BALANCES: Export = Export {
    view: "refunds",
    list: "negative-balances",
    columns: &[
        "merchantId",
        "balance",
        "owed",
        "receivable",
        "negativeSince",
        "overdue",
    ],
};

const WEBHOOK_DELIVERIES: Export = Export {
    view: "webhook-deliveries",
    list: "webhook-deliveries",
    columns: &[
        "deliveryId",
        "eventId",
        "eventType",
        "refundId",
        "endpointId",
        "merchantId",
        "url",
        "deliveryStatus",
        "attempts",
        "lastStatusCode",
        "lastError",
        "lastTriedAt",
        "nextAttemptAt",
        "deliveredAt",
        "failedAt",
        "createdAt",
    ],
};

const EXPORTS: Export = Export {
    view: "exports",
    list: "exports",
    columns: &[
        "exportId",
        "exportedAt",
        "staff",
        "role",
        "groups",
        "view",
        "list",
        "filter",
        "format",
        "memberIds",
        "outcome",
        "rows",
        "fileName",
    ],
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportDetail<'a> {
    export_id: i64,
    exported_at: String,
    staff: &'a str,
    role: &'a str,
    groups: &'a str,
    view: &'a str,
    list: &'a str,
    filter: &'a str,
    format: &'a str,
    member_ids: &'a str,
    outcome: &'a str,
    rows: i64,
    file_name: Option<&'a str>,
}

impl<'a> From<&'a ExportRecord> for ExportDetail<'a> {
    fn from(export: &'a ExportRecord) -> Self {
        Self {
            export_id: export.id,
            exported_at: instant(&export.exported_at),
            staff: &export.staff,
            role: &export.role,
            groups: &export.groups,
            view: &export.view,
            list: &export.list,
            filter: &export.filter,
            format: &export.format,
            member_ids: &export.member_ids,
            outcome: &export.outcome,
            rows: export.rows,
            file_name: export.file_name.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportList<'a> {
    exports: Vec<ExportDetail<'a>>,
    next_before: Option<i64>,
}

struct Asker {
    staff: String,
    role: SettlementRole,
    groups: String,
    member_ids: MemberIds,
}

fn asker(headers: &HeaderMap, reader: Reader) -> Result<Asker, Box<Response>> {
    match (reader, staff_named(headers)) {
        (Reader::Staff(role), Some(staff)) => Ok(Asker {
            staff,
            role,
            groups: groups_held(headers).join(","),
            member_ids: if reader.sees_member_ids() {
                MemberIds::Whole
            } else {
                MemberIds::Masked
            },
        }),
        _ => Err(Box::new(STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN))),
    }
}

fn shown<D: Serialize>(detail: D) -> Value {
    serde_json::to_value(detail).unwrap_or(Value::Null)
}

fn last_digits(account_number: &str) -> String {
    let characters: Vec<char> = account_number.chars().collect();
    characters[characters.len().saturating_sub(DIGITS_OF_AN_ACCOUNT_SHOWN)..]
        .iter()
        .collect()
}

fn without_the_account_number(mut payout: Value) -> Value {
    if let Some(fields) = payout.as_object_mut() {
        let number = fields.remove("bankAccountNumber");
        let shown = number
            .as_ref()
            .and_then(Value::as_str)
            .map(last_digits)
            .unwrap_or_default();
        fields.insert("bankAccountLast4".to_owned(), Value::String(shown));
    }
    payout
}

fn stamp(at: OffsetDateTime) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

fn file_name(export: &Export, filter: &str, at: OffsetDateTime) -> String {
    let selected = if filter.is_empty() {
        "all".to_owned()
    } else {
        filter.replace(['=', '&'], "-")
    };
    format!("{}-{selected}-{}.csv", export.list, stamp(at))
}

fn too_large(rows: i64) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "EXPORT_TOO_LARGE",
            "message": format!(
                "The filter selects {rows} rows and an export holds at most {EXPORT_ROW_LIMIT}. Narrow the filter and export again."
            ),
            "rows": rows,
            "limit": EXPORT_ROW_LIMIT,
        })),
    )
        .into_response()
}

async fn sent<S: PaymentUseCases, T: Send + 'static>(
    web: &Web<S>,
    asker: Asker,
    export: &'static Export,
    filter: String,
    found: Result<Bounded<T>, StoreFailed>,
    detail: impl Fn(&T) -> Value + Send + 'static,
    path: &str,
) -> Response {
    let Ok(found) = found else {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, path);
    };
    let (outcome, count, name) = match &found {
        Bounded::Rows(rows) => (
            ExportOutcome::Exported,
            i64::try_from(rows.len()).unwrap_or(i64::MAX),
            Some(file_name(export, &filter, OffsetDateTime::now_utc())),
        ),
        Bounded::TooMany(count) => (ExportOutcome::TooManyRows, *count, None),
    };
    let masks = asker.member_ids == MemberIds::Masked;
    let recorded = web
        .payments
        .record_export(NewExport {
            staff: asker.staff,
            role: asker.role.as_str().to_owned(),
            groups: asker.groups,
            view: export.view,
            list: export.list,
            filter,
            format: CSV,
            member_ids: asker.member_ids,
            outcome,
            rows: count,
            file_name: name.clone(),
        })
        .await;
    if recorded.is_err() {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, path);
    }
    let (Bounded::Rows(rows), Some(name)) = (found, name) else {
        return too_large(count);
    };
    let columns = export.columns;
    let lines = std::iter::once(format!("{}{}", csv::BYTE_ORDER_MARK, csv::header(columns))).chain(
        rows.into_iter().map(move |row| {
            let mut row = detail(&row);
            if masks {
                mask_member_ids(&mut row);
            }
            csv::line(columns, &row)
        }),
    );
    (
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::new(csv::Lines::new(lines)),
    )
        .into_response()
}

type Site<S> = State<Arc<Web<S>>>;
type Filter = Query<Vec<(String, String)>>;

pub(super) async fn payouts<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Filter,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let Some(status) = Asked(asked)
        .one("status")
        .ok()
        .flatten()
        .and_then(PayoutStatus::parse)
    else {
        return payout_status_unknown().into_response();
    };
    let found = web.payments.payouts_to_export(status).await;
    sent(
        &web,
        asker,
        &PAYOUTS,
        format!("status={}", status.as_str()),
        found,
        |payout| without_the_account_number(shown(PayoutDetail::from(payout))),
        uri.path(),
    )
    .await
}

pub(super) async fn unpaid<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Filter,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let reason = match unpaid_reason_asked(&Asked(asked)) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let found = web.payments.unpaid_to_export(reason).await;
    sent(
        &web,
        asker,
        &UNPAID_PAYMENTS,
        reason.map_or_else(String::new, |reason| format!("reason={}", reason.as_str())),
        found,
        |unpaid| shown(UnpaidDetail::from(unpaid)),
        uri.path(),
    )
    .await
}

pub(super) async fn mismatches<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let found = web.payments.mismatches_to_export().await;
    sent(
        &web,
        asker,
        &MISMATCHES,
        String::new(),
        found,
        |mismatch| shown(MismatchDetail::from(mismatch)),
        uri.path(),
    )
    .await
}

pub(super) async fn schedule_changes<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let found = web.payments.schedule_changes_to_export().await;
    sent(
        &web,
        asker,
        &SCHEDULE_CHANGES,
        String::new(),
        found,
        |change| shown(ScheduleChangeDetail::from(change)),
        uri.path(),
    )
    .await
}

pub(super) async fn merchant_payout_stops<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    match web.payments.payout_control_now().await {
        Ok(ControlNow::Money(Some(control))) => {
            let blocks: Vec<ControlBlock> = control
                .blocks
                .iter()
                .filter(|block| !block.of_every_merchant())
                .cloned()
                .collect();
            let found = match within_the_limit(blocks) {
                Ok(blocks) => Bounded::Rows(blocks),
                Err(read) => Bounded::TooMany(read),
            };
            return sent(
                &web,
                asker,
                &MERCHANT_PAYOUT_BLOCKS,
                String::new(),
                Ok(found),
                |block| shown(PayoutStopDetail::of_a_block(block)),
                uri.path(),
            )
            .await;
        }
        Ok(ControlNow::Money(None)) => {
            return CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE);
        }
        Ok(ControlNow::Legacy | ControlNow::Cutover) => {}
        Err(_) => return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
    let found = web.payments.merchant_payout_stops_to_export().await;
    sent(
        &web,
        asker,
        &MERCHANT_PAYOUT_STOPS,
        String::new(),
        found,
        |stop| shown(PayoutStopDetail::from(Some(stop))),
        uri.path(),
    )
    .await
}

async fn approvals_to_export<S: PaymentUseCases>(
    web: &Web<S>,
    statuses: &[ApprovalStatus],
) -> Result<Bounded<ApprovalRequest>, StoreFailed> {
    let book = &web.gate.approvals.book;
    let rows = book
        .listed_up_to(statuses, EXPORT_ROW_LIMIT + 1)
        .await
        .map_err(|_| StoreFailed)?;
    match within_the_limit(rows) {
        Ok(rows) => Ok(Bounded::Rows(rows)),
        Err(read) => Ok(Bounded::TooMany(
            book.count_in(statuses)
                .await
                .map_err(|_| StoreFailed)?
                .max(read),
        )),
    }
}

pub(super) async fn approvals<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Filter,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let (statuses, filter) = match Asked(asked).one("status") {
        Ok(None) => (
            vec![ApprovalStatus::Waiting, ApprovalStatus::Approved],
            String::new(),
        ),
        Ok(Some(name)) => match ApprovalStatus::parse(name) {
            Some(status) => (vec![status], format!("status={}", status.as_str())),
            None => return approval_status_unknown(),
        },
        Err(_) => return approval_status_unknown(),
    };
    let found = approvals_to_export(&web, &statuses).await;
    sent(
        &web,
        asker,
        &APPROVALS,
        filter,
        found,
        |request| shown(ApprovalView::from(request)),
        uri.path(),
    )
    .await
}

fn approval_status_unknown() -> Response {
    rejected(
        "INVALID_APPROVAL_STATUS",
        "Send the status WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED or OVERTAKEN, or none for the open requests.",
    )
    .into_response()
}

pub(super) async fn refunds<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Filter,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let Some(status) = Asked(asked)
        .one("status")
        .ok()
        .flatten()
        .and_then(RefundStatus::parse)
    else {
        return refund_status_unknown().into_response();
    };
    let found = web.payments.refunds_to_export(status).await;
    sent(
        &web,
        asker,
        &REFUNDS,
        format!("status={}", status.as_str()),
        found,
        |refund| shown(RefundDetail::from(refund)),
        uri.path(),
    )
    .await
}

pub(super) async fn negative_balances<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let found = web.payments.negative_balances_to_export().await;
    sent(
        &web,
        asker,
        &NEGATIVE_BALANCES,
        String::new(),
        found,
        |negative| shown(NegativeBalanceDetail::from(negative)),
        uri.path(),
    )
    .await
}

pub(super) async fn webhook_deliveries<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let status = DeliveryStatus::Failed;
    let found = web.payments.webhook_deliveries_to_export(status).await;
    sent(
        &web,
        asker,
        &WEBHOOK_DELIVERIES,
        format!("status={}", status.as_str()),
        found,
        |delivery| shown(DeliveryDetail::from(delivery)),
        uri.path(),
    )
    .await
}

pub(super) async fn exports<S: PaymentUseCases>(
    State(web): Site<S>,
    Extension(reader): Extension<Reader>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let asker = match asker(&headers, reader) {
        Ok(asker) => asker,
        Err(refused) => return *refused,
    };
    let found = web.payments.exports_to_export().await;
    sent(
        &web,
        asker,
        &EXPORTS,
        String::new(),
        found,
        |export| shown(ExportDetail::from(export)),
        uri.path(),
    )
    .await
}

pub(super) async fn record<S: PaymentUseCases>(
    State(web): Site<S>,
    uri: Uri,
    Query(asked): Filter,
) -> Response {
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.exports(page).await {
        Ok(Listed { items, next_before }) => Json(ExportList {
            exports: items.iter().map(ExportDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn an_account_number_leaves_with_its_last_four_digits_only() {
        assert_eq!(last_digits("110-234-567890"), "7890");
        assert_eq!(last_digits("123"), "123");
        assert_eq!(last_digits(""), "");
        assert_eq!(
            without_the_account_number(
                json!({"bankName": "KB", "bankAccountNumber": "110-234-567890"})
            ),
            json!({"bankName": "KB", "bankAccountLast4": "7890"})
        );
    }

    #[test]
    fn the_file_name_carries_the_list_the_filter_and_the_time_in_utc() {
        let at = datetime!(2026-12-07 10:15:03 UTC);
        assert_eq!(
            file_name(&PAYOUTS, "status=NEEDS_REVIEW", at),
            "payouts-status-NEEDS_REVIEW-20261207T101503Z.csv"
        );
        assert_eq!(
            file_name(&NEGATIVE_BALANCES, "", at),
            "negative-balances-all-20261207T101503Z.csv"
        );
    }

    #[test]
    fn no_export_names_a_column_twice_or_the_whole_account_number() {
        for export in [
            &PAYOUTS,
            &UNPAID_PAYMENTS,
            &MISMATCHES,
            &SCHEDULE_CHANGES,
            &MERCHANT_PAYOUT_STOPS,
            &APPROVALS,
            &REFUNDS,
            &NEGATIVE_BALANCES,
            &WEBHOOK_DELIVERIES,
            &EXPORTS,
        ] {
            let mut columns = export.columns.to_vec();
            columns.sort_unstable();
            columns.dedup();
            assert_eq!(columns.len(), export.columns.len(), "{}", export.list);
            assert!(!export.columns.contains(&"bankAccountNumber"));
        }
    }
}
