use std::sync::Arc;
use time::OffsetDateTime;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use jaypay_common::{
    body::{Sent, Whole},
    error::{Refusal as Answer, default_error},
    paging::{HistoryPage, Mark, QueuePage},
    staff::ReasonSent,
};
use serde::{Deserialize, Serialize};

use super::{
    Asked, INVALID_REQUEST, PaymentDetail, Rejected, Settling, Web, instant, merchant_id,
    payment_mark, read, reader, rejected, review_reason,
};
use crate::{
    application::{
        LiftCommand, LiftRefused, MoneyRefusal, PaymentUseCases, ReconcileRefused, ScheduleRefused,
        SettleAgainRefused, SettlementUseCases, StopRefused,
    },
    domain::{
        BatchPayout, BySender, CloseOutcome, ControlBlock, ControlReceipt, ControlSeen, Listed,
        MembershipId, MerchantPayout, MerchantReconciliation, MoneyControl, NegativeBalance,
        NewPayoutsHeldBy, Payout, PayoutMark, PayoutPage, PayoutStatus, PayoutsListed,
        ReconcileEvery, ReconcileSchedule, ScheduleChange, StoredMismatch, UnpaidPayment,
        UnpaidReason,
    },
};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PayoutStopDetail<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    block_id: Option<i64>,
    stop_id: Option<i64>,
    stopped: bool,
    reason: Option<&'a str>,
    stopped_at: Option<&'a str>,
    lifted_by: Option<&'a str>,
    lift_reason: Option<&'a str>,
    lifted_at: Option<&'a str>,
    cause: Option<&'static str>,
    merchant_id: Option<&'a str>,
    stopped_by: Option<&'a str>,
    reason_code: Option<&'a str>,
    reference: Option<&'a str>,
    lift_reason_code: Option<&'a str>,
    lift_reference: Option<&'a str>,
}

impl<'a> PayoutStopDetail<'a> {
    pub(super) fn of_a_block(block: &'a ControlBlock) -> Self {
        Self {
            block_id: Some(block.block_id),
            stopped: true,
            reason: block.reason.as_deref(),
            stopped_at: Some(&block.opened_at),
            cause: Some(match block.cause.as_str() {
                "STAFF" => "STAFF",
                "LEDGER" => "LEDGER_DOES_NOT_RECONCILE",
                "EVIDENCE_GAP" => "EVIDENCE_GAP",
                "PAYMENT_CHECK" => "PAYMENT_CHECK",
                _ => "UNKNOWN",
            }),
            merchant_id: block.merchant_id.as_deref(),
            stopped_by: block.staff.as_deref(),
            reason_code: block.reason_code.as_deref(),
            reference: block.reference.as_deref(),
            ..Self::default()
        }
    }

    fn of_money(control: Option<&'a MoneyControl>) -> Self {
        let blocks = control.map(|control| control.blocks.as_slice());
        let of_all = |by_staff: bool| {
            blocks.and_then(|blocks| {
                blocks
                    .iter()
                    .find(|block| block.of_every_merchant() && block.by_staff() == by_staff)
            })
        };
        match of_all(true).or_else(|| of_all(false)) {
            Some(block) => Self::of_a_block(block),
            None => Self {
                stopped: control.is_none(),
                ..Self::default()
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlBlockDetail<'a> {
    block_id: i64,
    scope: &'a str,
    merchant_id: Option<&'a str>,
    cause: &'a str,
    opened_at: &'a str,
    staff: Option<&'a str>,
    reason_code: Option<&'a str>,
    reason: Option<&'a str>,
    reference: Option<&'a str>,
}

impl<'a> From<&'a ControlBlock> for ControlBlockDetail<'a> {
    fn from(block: &'a ControlBlock) -> Self {
        Self {
            block_id: block.block_id,
            scope: &block.scope,
            merchant_id: block.merchant_id.as_deref(),
            cause: &block.cause,
            opened_at: &block.opened_at,
            staff: block.staff.as_deref(),
            reason_code: block.reason_code.as_deref(),
            reason: block.reason.as_deref(),
            reference: block.reference.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ControlDetail<'a> {
    read: bool,
    incarnation: Option<&'a str>,
    revision: Option<i64>,
    evidence_read_at: Option<&'a str>,
    evidence_max_age_seconds: Option<i32>,
    runs_past_their_deadline: Option<i64>,
    blocks: Vec<ControlBlockDetail<'a>>,
}

impl<'a> From<Option<&'a MoneyControl>> for ControlDetail<'a> {
    fn from(control: Option<&'a MoneyControl>) -> Self {
        Self {
            read: control.is_some(),
            incarnation: control.map(|control| control.incarnation.as_str()),
            revision: control.map(|control| control.revision),
            evidence_read_at: control.and_then(|control| control.evidence_read_at.as_deref()),
            evidence_max_age_seconds: control.and_then(|control| control.evidence_max_age_seconds),
            runs_past_their_deadline: control.map(|control| control.runs_past_their_deadline),
            blocks: control
                .map(|control| {
                    control
                        .blocks
                        .iter()
                        .map(ControlBlockDetail::from)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutStopNow<'a> {
    #[serde(flatten)]
    stop: PayoutStopDetail<'a>,
    new_payouts_start: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_payouts_held_by: Option<&'static str>,
    control: ControlDetail<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandedDetail<'a> {
    command_key: &'a str,
    outcome: &'a str,
    stopped: bool,
    block_id: i64,
    scope: &'a str,
    merchant_id: Option<&'a str>,
    cause: &'a str,
    incarnation: &'a str,
    revision: i64,
}

pub(super) fn commanded(receipt: &ControlReceipt) -> Response {
    Json(CommandedDetail {
        command_key: &receipt.command_key,
        outcome: &receipt.outcome,
        stopped: receipt.outcome == "OPENED",
        block_id: receipt.block_id,
        scope: &receipt.scope,
        merchant_id: receipt.merchant_id.as_deref(),
        cause: &receipt.cause,
        incarnation: &receipt.incarnation,
        revision: receipt.revision,
    })
    .into_response()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefusedByMoney<'a> {
    error: &'static str,
    message: &'static str,
    answered_status: u16,
    answered_error: &'a str,
    answered_message: &'a str,
}

fn refused_by_money(refusal: &MoneyRefusal) -> Response {
    (
        StatusCode::CONFLICT,
        Json(RefusedByMoney {
            error: "PAYOUT_CONTROL_REFUSED",
            message: "money-service holds the authority over the stops of the payouts and refused this command, so nothing changed here. answeredError names why.",
            answered_status: refusal.status,
            answered_error: &refusal.error,
            answered_message: &refusal.message,
        }),
    )
        .into_response()
}

pub(super) const CONTROL_NOT_READ: Answer = Answer {
    error: "PAYOUT_CONTROL_NOT_READ",
    message: "money-service holds the authority over the stops of the payouts and did not answer its control in a form that is read, so nothing changed and nothing new of a payout starts. Send the same request again.",
};

const COMMAND_NOT_NAMED: Answer = Answer {
    error: "PAYOUT_COMMAND_NOT_NAMED",
    message: "money-service holds the authority over the stops of the payouts. Send commandKey, one for each stop or lift a staff member means, and for a lift the blockId, and for a block of staff the revision and the incarnation of the control as they were read.",
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayableQueue<'a> {
    payments: Vec<PaymentDetail<'a>>,
    next_after: Option<String>,
    total: i64,
}

pub(super) async fn payable<S: PaymentUseCases, P: SettlementUseCases>(
    State(web): State<Arc<Web<S>>>,
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match settlement.payable_page(after, page.one_more()).await {
        Ok((found, total)) => {
            let queued = page.cut(found, payment_mark);
            Json(PayableQueue {
                payments: queued
                    .items
                    .iter()
                    .map(|payment| web.detail(payment))
                    .collect(),
                next_after: queued.next_after,
                total,
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UnpaidDetail<'a> {
    payment_id: i64,
    public_id: Option<String>,
    request_id: &'a str,
    franchise_id: &'a str,
    amount: i64,
    reason: &'static str,
    paid_at: String,
    waiting_seconds: i64,
    payout_prepared: bool,
}

impl<'a> From<&'a UnpaidPayment> for UnpaidDetail<'a> {
    fn from(unpaid: &'a UnpaidPayment) -> Self {
        let payment = &unpaid.payment;
        Self {
            payment_id: payment.id,
            public_id: payment.public_id.map(|id| id.to_string()),
            request_id: payment.request.request_id.as_str(),
            franchise_id: payment.request.merchant.as_str(),
            amount: payment.payout_due(),
            reason: unpaid.reason.as_str(),
            paid_at: instant(&payment.paid_at()),
            waiting_seconds: payment.waiting_seconds(OffsetDateTime::now_utc()),
            payout_prepared: unpaid.payout_prepared,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnpaidOfReasonDetail {
    reason: &'static str,
    payments: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnpaidQueue<'a> {
    payments: Vec<UnpaidDetail<'a>>,
    next_after: Option<String>,
    total: i64,
    by_reason: Vec<UnpaidOfReasonDetail>,
}

pub(super) fn unpaid_reason_asked(asked: &Asked) -> Result<Option<UnpaidReason>, Box<Response>> {
    let unknown = || {
        Box::new(
            rejected(
                "UNPAID_REASON_UNKNOWN",
                "Send reason as one of the reasons the list of the unpaid payments answers, or leave it out for every reason.",
            )
            .into_response(),
        )
    };
    match asked.one("reason") {
        Ok(None) => Ok(None),
        Ok(Some(name)) => UnpaidReason::ALL
            .into_iter()
            .find(|reason| reason.as_str() == name)
            .map(Some)
            .ok_or_else(unknown),
        Err(_) => Err(unknown()),
    }
}

pub(super) async fn unpaid<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let reason = match unpaid_reason_asked(&Asked(pairs)) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match settlement.unpaid_page(reason, after, page.one_more()).await {
        Ok(found) => {
            let queued = page.cut(found.payments, |unpaid| payment_mark(&unpaid.payment));
            Json(UnpaidQueue {
                payments: queued.items.iter().map(UnpaidDetail::from).collect(),
                next_after: queued.next_after,
                total: found.total,
                by_reason: found
                    .by_reason
                    .into_iter()
                    .map(|(reason, payments)| UnpaidOfReasonDetail {
                        reason: reason.as_str(),
                        payments,
                    })
                    .collect(),
            })
            .into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PayoutDetail<'a> {
    payout_id: Option<i64>,
    public_id: Option<String>,
    request_id: String,
    payment_id: Option<i64>,
    attempt: Option<i32>,
    merchant_id: &'a str,
    amount: i64,
    bank_name: Option<&'a str>,
    bank_account_number: Option<&'a str>,
    batch_id: Option<String>,
    payout_day: Option<String>,
    payment_count: i64,
    transaction_number: Option<i64>,
    return_number: Option<i64>,
    payout_status: &'static str,
    refusal_code: Option<&'a str>,
    refusal_message: Option<&'a str>,
    payment_status: Option<&'static str>,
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
            payout_id: Some(payout.id),
            public_id: payout.public_id.map(|id| id.to_string()),
            request_id: payout.attempt.request_id(),
            payment_id: Some(payout.attempt.payment_id),
            attempt: Some(payout.attempt.attempt),
            merchant_id: payout.merchant.as_str(),
            amount: payout.amount,
            bank_name: Some(&payout.attempt.account.bank_name),
            bank_account_number: Some(&payout.attempt.account.account_number),
            batch_id: None,
            payout_day: None,
            payment_count: 1,
            transaction_number: None,
            return_number: None,
            payout_status: payout.status.as_str(),
            refusal_code: payout.refusal.as_ref().map(|refusal| refusal.code.as_str()),
            refusal_message: payout
                .refusal
                .as_ref()
                .map(|refusal| refusal.message.as_str()),
            payment_status: Some(payout.payment_status.as_str()),
            last_attempt: payout.last_attempt,
            requested_at: instant(&payout.requested_at),
            answered_at: payout.answered_at.as_ref().map(instant),
            acknowledged_at: payout.acknowledged_at.as_ref().map(instant),
            outcome: payout.outcome.map(CloseOutcome::as_str),
            waiting_seconds: waited(payout.requested_at, payout.answered_at),
        }
    }
}

fn waited(from: OffsetDateTime, until: Option<OffsetDateTime>) -> i64 {
    (until.unwrap_or_else(OffsetDateTime::now_utc) - from)
        .whole_seconds()
        .max(0)
}

impl<'a> From<&'a BatchPayout> for PayoutDetail<'a> {
    fn from(payout: &'a BatchPayout) -> Self {
        let batch = &payout.batch;
        Self {
            payout_id: None,
            public_id: None,
            request_id: payout.request_id(),
            payment_id: None,
            attempt: None,
            merchant_id: batch.merchant.as_str(),
            amount: batch.amount,
            bank_name: None,
            bank_account_number: None,
            batch_id: Some(batch.batch_id.to_string()),
            payout_day: Some(batch.payout_day.to_string()),
            payment_count: batch.payments,
            transaction_number: payout.transaction_number(),
            return_number: payout.return_number(),
            payout_status: payout.status().as_str(),
            refusal_code: None,
            refusal_message: None,
            payment_status: None,
            last_attempt: true,
            requested_at: instant(&batch.made_at),
            answered_at: payout.concluded_at.as_ref().map(instant),
            acknowledged_at: None,
            outcome: payout.close_outcome().map(CloseOutcome::as_str),
            waiting_seconds: waited(batch.made_at, payout.concluded_at),
        }
    }
}

impl<'a> From<&'a BySender<Payout>> for PayoutDetail<'a> {
    fn from(payout: &'a BySender<Payout>) -> Self {
        match payout {
            BySender::Batch(batch) => Self::from(batch),
            BySender::Old(sent) => Self::from(sent),
        }
    }
}

impl Asked {
    fn payout_page(&self) -> Result<PayoutPage, Rejected> {
        let invalid = || {
            rejected(
                "INVALID_PAGE",
                "Send size as a whole number from 1 to 200 and before as the nextBefore of the page before.",
            )
        };
        let before = match self.one("before") {
            Ok(None) => None,
            Ok(Some(mark)) => Some(PayoutMark::parse(mark).ok_or_else(invalid)?),
            Err(_) => return Err(invalid()),
        };
        let size = match self.one("size") {
            Ok(None) => None,
            Ok(Some(size)) => Some(size.parse::<i64>().map_err(|_| invalid())?),
            Err(_) => return Err(invalid()),
        };
        PayoutPage::new(before, size).ok_or_else(invalid)
    }
}

pub(super) fn payout_status_unknown() -> Rejected {
    rejected(
        "PAYOUT_STATUS_UNKNOWN",
        "Send the status UNCONFIRMED, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID or CLOSED_BUT_PAID as a query parameter.",
    )
}

#[derive(Serialize)]
#[serde(untagged)]
enum NextPayouts {
    OfTheOldSender(i64),
    Batch(String),
}

impl From<PayoutMark> for NextPayouts {
    fn from(mark: PayoutMark) -> Self {
        match mark {
            PayoutMark::OfTheOldSender(payout) => Self::OfTheOldSender(payout),
            PayoutMark::Batch(_) => Self::Batch(mark.to_string()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutList<'a> {
    payouts: Vec<PayoutDetail<'a>>,
    next_before: Option<NextPayouts>,
}

pub(super) async fn payouts<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = Asked(asked);
    let Some(status) = asked
        .one("status")
        .ok()
        .flatten()
        .and_then(PayoutStatus::parse)
    else {
        return payout_status_unknown().into_response();
    };
    let page = match asked.payout_page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match settlement.payouts(status, page).await {
        Ok(PayoutsListed { items, next_before }) => Json(PayoutList {
            payouts: items.iter().map(PayoutDetail::from).collect(),
            next_before: next_before.map(NextPayouts::from),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

const NOT_HELD_BY_THE_LEDGER: Answer = Answer {
    error: "PAYMENT_NOT_HELD_BY_THE_LEDGER",
    message: "No paid payment with this id of a merchant that is switched on waits because the ledger refused its payout, so nothing changed.",
};

pub(super) async fn settle_again<S: PaymentUseCases, P: SettlementUseCases>(
    State(web): State<Arc<Web<S>>>,
    State(Settling(settlement)): State<Settling<P>>,
    Path(payment_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: ReasonSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let Ok(id) = payment_id.parse::<i64>() else {
        return NOT_HELD_BY_THE_LEDGER.answer(StatusCode::CONFLICT);
    };
    match settlement.settle_again(id, reason).await {
        Ok(payment) => Json(web.detail(&payment)).into_response(),
        Err(SettleAgainRefused::NotHeld) => NOT_HELD_BY_THE_LEDGER.answer(StatusCode::CONFLICT),
        Err(SettleAgainRefused::PayoutsStopped) => Answer {
            error: "PAYOUTS_STOPPED",
            message: "Settlement pays nothing out until a settlement manager lifts the payout stop, so nothing was sent to the bank.",
        }
        .answer(StatusCode::CONFLICT),
        Err(SettleAgainRefused::ControlNotRead) => {
            CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(SettleAgainRefused::LedgerNotRead) => Answer {
            error: "LEDGER_NOT_READ",
            message: "The reconciliation of the ledger could not be read, so nothing was sent to the bank. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(SettleAgainRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MismatchDetail {
    mismatch_id: i64,
    merchant_id: Option<String>,
    equation: &'static str,
    expected: i64,
    in_flight: i64,
    found: i64,
    given_up: i64,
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
            given_up: stored.mismatch.given_up,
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

pub(super) async fn merchant_mismatches<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
) -> Response {
    match settlement.merchant_mismatches().await {
        Ok(reconciliation) => Json(MismatchList::from(&reconciliation)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub(super) async fn reconciliation_of<S: PaymentUseCases, P: SettlementUseCases>(
    State(web): State<Arc<Web<S>>>,
    State(Settling(settlement)): State<Settling<P>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match settlement.merchant_reconciliation(&merchant).await {
        Ok(reconciliation) => {
            Json(ReconciliationDetail::of(&merchant, &reconciliation)).into_response()
        }
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub(super) async fn reconcile_again<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: ReasonSent = match read(&headers, &body) {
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
    match settlement.reconcile_merchant_again(&merchant, reason).await {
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
pub(super) struct ScheduleChangeDetail<'a> {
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

pub(super) async fn reconcile_schedule<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
) -> Response {
    match settlement.reconcile_schedule().await {
        Ok(schedule) => Json(ScheduleDetail::from(&schedule)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub(super) async fn change_reconcile_schedule<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: EverySent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let Some(every) = fields
        .every_seconds
        .read()
        .ok()
        .flatten()
        .and_then(|seconds| {
            seconds.within(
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
    match settlement.change_reconcile_schedule(every, reason).await {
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleChangePage<'a> {
    changes: Vec<ScheduleChangeDetail<'a>>,
    next_before: Option<String>,
}

pub(super) async fn reconcile_schedule_changes<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match HistoryPage::<i64>::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let before = page.before.map(|mark| (mark.since, mark.id));
    match settlement
        .reconcile_schedule_changes_page(before, page.one_more())
        .await
    {
        Ok(found) => {
            let listed = page.cut(found, |change: &ScheduleChange| Mark {
                since: change.changed_at,
                id: change.change_id,
            });
            Json(ScheduleChangePage {
                changes: listed
                    .items
                    .iter()
                    .map(ScheduleChangeDetail::from)
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoveredDetail {
    payment_id: i64,
    public_id: Option<String>,
    attempt: Option<i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaidOutDetail<'a> {
    payout_id: Option<i64>,
    public_id: Option<String>,
    request_id: String,
    amount: i64,
    bank_name: Option<&'a str>,
    bank_account_number: Option<&'a str>,
    payout_status: &'static str,
    not_paid_reason: Option<&'static str>,
    returned: bool,
    refusal_code: Option<&'a str>,
    requested_at: String,
    answered_at: Option<String>,
    payout_day: Option<String>,
    payment_count: i64,
    payments: Vec<CoveredDetail>,
}

impl<'a> From<&'a MerchantPayout> for PaidOutDetail<'a> {
    fn from(payout: &'a MerchantPayout) -> Self {
        Self {
            payout_id: Some(payout.id),
            public_id: payout.public_id.map(|id| id.to_string()),
            request_id: payout.request_id.clone(),
            amount: payout.amount,
            bank_name: Some(&payout.account.bank_name),
            bank_account_number: Some(&payout.account.account_number),
            payout_status: payout.status.as_str(),
            not_paid_reason: payout.status.unpaid_reason().map(|reason| reason.as_str()),
            returned: false,
            refusal_code: payout.refusal_code.as_deref(),
            requested_at: instant(&payout.requested_at),
            answered_at: payout.answered_at.as_ref().map(instant),
            payout_day: None,
            payment_count: i64::try_from(payout.payments.len()).unwrap_or(i64::MAX),
            payments: payout
                .payments
                .iter()
                .map(|payment| CoveredDetail {
                    payment_id: payment.id,
                    public_id: payment.public_id.map(|id| id.to_string()),
                    attempt: Some(payment.attempt),
                })
                .collect(),
        }
    }
}

impl<'a> From<&'a BatchPayout> for PaidOutDetail<'a> {
    fn from(payout: &'a BatchPayout) -> Self {
        let batch = &payout.batch;
        let status = payout.status();
        Self {
            payout_id: None,
            public_id: None,
            request_id: payout.request_id(),
            amount: batch.amount,
            bank_name: None,
            bank_account_number: None,
            payout_status: status.as_str(),
            not_paid_reason: status.unpaid_reason().map(|reason| reason.as_str()),
            returned: payout.return_number().is_some(),
            refusal_code: None,
            requested_at: instant(&batch.made_at),
            answered_at: payout.concluded_at.as_ref().map(instant),
            payout_day: Some(batch.payout_day.to_string()),
            payment_count: batch.payments,
            payments: payout
                .first_payments
                .iter()
                .map(|(payment_id, public_id)| CoveredDetail {
                    payment_id: *payment_id,
                    public_id: public_id.map(|id| id.to_string()),
                    attempt: None,
                })
                .collect(),
        }
    }
}

impl<'a> From<&'a BySender<MerchantPayout>> for PaidOutDetail<'a> {
    fn from(payout: &'a BySender<MerchantPayout>) -> Self {
        match payout {
            BySender::Batch(batch) => Self::from(batch),
            BySender::Old(sent) => Self::from(sent),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaidOutList<'a> {
    payouts: Vec<PaidOutDetail<'a>>,
    next_before: Option<NextPayouts>,
}

pub(super) async fn payouts_of<S: PaymentUseCases, P: SettlementUseCases>(
    State(web): State<Arc<Web<S>>>,
    State(Settling(settlement)): State<Settling<P>>,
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
    let (period, page) = match (asked.period(), asked.payout_page()) {
        (Ok(period), Ok(page)) => (period, page),
        (Err(rejection), _) | (_, Err(rejection)) => return rejection.into_response(),
    };
    match settlement.payouts_of(&merchant, period, page).await {
        Ok(PayoutsListed { items, next_before }) => Json(PaidOutList {
            payouts: items.iter().map(PaidOutDetail::from).collect(),
            next_before: next_before.map(NextPayouts::from),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

pub(super) async fn payout_stop<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
) -> Response {
    let Ok(control) = settlement.payout_control_now().await else {
        return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path());
    };
    let control = control.as_ref();
    let held_by = NewPayoutsHeldBy::of(control, OffsetDateTime::now_utc());
    Json(PayoutStopNow {
        new_payouts_start: held_by.is_none(),
        new_payouts_held_by: held_by.map(NewPayoutsHeldBy::as_str),
        stop: PayoutStopDetail::of_money(control),
        control: ControlDetail::from(control),
    })
    .into_response()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutStopList<'a> {
    stops: Vec<PayoutStopDetail<'a>>,
    next_before: Option<i64>,
}

pub(super) async fn merchant_payout_stops<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = Asked(asked);
    let page = match asked.page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    let control = match settlement.payout_control_now().await {
        Ok(Some(control)) => control,
        Ok(None) => return CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(_) => return default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    };
    let blocks: Vec<_> = control
        .blocks
        .iter()
        .filter(|block| !block.of_every_merchant())
        .collect();
    let Listed { items, next_before } = page.of_every(blocks, |block| block.block_id);
    Json(PayoutStopList {
        stops: items
            .into_iter()
            .map(PayoutStopDetail::of_a_block)
            .collect(),
        next_before,
    })
    .into_response()
}

fn stopped_merchant(sent: Sent<String>) -> Result<Option<MembershipId>, Box<Response>> {
    match sent.read() {
        Ok(None) => Ok(None),
        Ok(Some(merchant)) => merchant_id(&merchant)
            .map(Some)
            .map_err(|rejected| Box::new(rejected.into_response())),
        Err(_) => Err(Box::new(INVALID_REQUEST.answer(StatusCode::BAD_REQUEST))),
    }
}

pub(super) async fn stop_payouts<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: StopSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let merchant = match stopped_merchant(fields.merchant_id) {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let command_key = fields.command_key.read().ok().flatten();
    match settlement
        .stop_payouts(merchant, reason, command_key)
        .await
    {
        Ok(receipt) => commanded(&receipt),
        Err(StopRefused::CommandNotNamed) => COMMAND_NOT_NAMED.answer(StatusCode::BAD_REQUEST),
        Err(StopRefused::ControlNotRead) => {
            CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(StopRefused::RefusedByMoney(refusal)) => refused_by_money(&refusal),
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

pub(super) async fn lift<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: StopSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let merchant = match stopped_merchant(fields.merchant_id) {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    let whole = merchant.is_none();
    let command = LiftCommand {
        key: fields.command_key.read().ok().flatten(),
        block_id: fields.block_id.read().ok().flatten(),
        seen: match (
            fields.incarnation.read().ok().flatten(),
            fields.revision.read().ok().flatten(),
        ) {
            (Some(incarnation), Some(revision)) => Some(ControlSeen {
                incarnation,
                revision,
            }),
            _ => None,
        },
    };
    match settlement.lift_payout_stop(merchant, reason, command).await {
        Ok(receipt) => commanded(&receipt),
        Err(LiftRefused::CommandNotNamed) => COMMAND_NOT_NAMED.answer(StatusCode::BAD_REQUEST),
        Err(LiftRefused::ControlNotRead) => {
            CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(LiftRefused::RefusedByMoney(refusal)) => refused_by_money(&refusal),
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NegativeBalanceDetail {
    merchant_id: String,
    balance: i64,
    owed: i64,
    receivable: i64,
    negative_since: String,
    overdue: bool,
}

impl From<&NegativeBalance> for NegativeBalanceDetail {
    fn from(negative: &NegativeBalance) -> Self {
        Self {
            merchant_id: negative.merchant.to_string(),
            balance: negative.balance(),
            owed: negative.owed,
            receivable: negative.receivable,
            negative_since: instant(&negative.since),
            overdue: negative.overdue,
        }
    }
}

#[derive(Serialize)]
struct NegativeBalanceList {
    merchants: Vec<NegativeBalanceDetail>,
}

pub(super) async fn negative_balances<P: SettlementUseCases>(
    State(Settling(settlement)): State<Settling<P>>,
    uri: Uri,
) -> Response {
    match settlement.negative_balances().await {
        Ok(negative) => Json(NegativeBalanceList {
            merchants: negative.iter().map(NegativeBalanceDetail::from).collect(),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EverySent {
    #[serde(default)]
    every_seconds: Sent<Whole>,
    #[serde(flatten)]
    reason: ReasonSent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopSent {
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    command_key: Sent<String>,
    #[serde(default)]
    block_id: Sent<i64>,
    #[serde(default)]
    revision: Sent<i64>,
    #[serde(default)]
    incarnation: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}
