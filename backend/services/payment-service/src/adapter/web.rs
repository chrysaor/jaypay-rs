use std::sync::Arc;
use time::OffsetDateTime;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header::AUTHORIZATION},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use jaypay_common::{
    approval::Tiers,
    approval_book::{
        APPROVAL_ALREADY_OPEN, AloneAction, EVIDENCE_REQUIRED, Gate, HttpAloneBook, NewApproval,
        Opened, gate, waiting_answer,
    },
    body::{self, Sent, Whole},
    customer::{MEMBER_HEADER, NotYourMembership, SITE_HEADER, may_act_for},
    error::{Refusal as Answer, default_error},
    java,
    paging::{HistoryPage, Mark, QueuePage},
    staff::{self, ReasonSent, STAFF_HEADER},
};
use jaypay_id::PaymentPublicId;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    PaymentApprovals,
    adapter::{approvals, settlement_site},
    application::{
        ActionRefused, AdmissionRefused, ApprovalRefused, KeyRefused, LiftCommand, LiftRefused,
        MerchantRefused, MoneyRefusal, PaymentRefused, PaymentUseCases, ReconcileRefused,
        RefundRefused, ReviewRefused, ScheduleRefused, SessionRefused, SettlementRefused,
        StaffRefundAction, StatisticsRefused, StopRefused, Swept,
    },
    domain::{
        AccountRefusal, AdmissionRequest, AdmittedBy, ApiKey, BatchPayout, BusinessNumber,
        BySender, CLOSE_NOT_FINISHED, ChangedBy, Checkout, CloseOutcome, Confirmation,
        DEBIT_NOT_CONFIRMED, FeeRate, IssuedKey, KeyChange, Listed, MembershipId, Merchant,
        MerchantPayout, MerchantReconciliation, MerchantStanding, MerchantStatus, NewPayment,
        NewSession, OrderId, Page, Payment, PaymentStatus, Payout, PayoutMark, PayoutPage,
        PayoutStatus, PayoutsListed, Period, Price, Reason, ReasonCode, ReceivedFilter,
        ReceivedPayment, ReconcileEvery, ReconcileSchedule, RecordedChange, Refusal,
        RepresentativeName, RequestId, ReturnUrl, Sales, ScheduleChange, SessionId, StoredMismatch,
        UnpaidPayment, UnpaidReason,
    },
    domain::{
        ApprovalDecision, KeyHolder, KeyScope, LONGEST_REFUND_REFERENCE, RefundControlChange,
        RefundControls,
    },
    domain::{
        AskedRefund, LONGEST_IDEMPOTENCY_KEY, LONGEST_REFUND_MEMO, NegativeBalance, Refund,
        RefundAsked, RefundReason, RefundRefusal, RefundStatus, Requester,
    },
    domain::{Bucket, LONGEST_STATISTICS, Statistics, StatisticsUnit, TimeZoneName},
    domain::{ControlBlock, ControlReceipt, ControlSeen, MoneyControl, NewPayoutsHeldBy},
};

mod exports;
pub mod first_payout_account_named;
pub mod ledger_findings;
pub mod old_payout_closure;
pub mod old_payout_forecast;
pub mod old_payout_handover;
pub mod old_payout_preview;
pub mod payout_account_preview;
pub mod payout_account_seed;
mod payout_authority;
pub mod payout_progress;
mod webhooks;

const FEE_RATE_MAX: i64 = 1_000;
const LONGEST_ORDER_NAME: usize = 100;
const BEARER: &str = "Bearer ";
const DAILY_AMOUNT_LIMIT_MAX: i64 = 1_000_000_000_000;
const DAILY_COUNT_LIMIT_MAX: i64 = 100_000;

const API_KEY_SCOPE_MISSING: Answer = Answer {
    error: "API_KEY_SCOPE_MISSING",
    message: "The API key may not do this. Issue a key whose scopes name it.",
};

const STAFF_NOT_NAMED: Answer = Answer {
    error: "STAFF_NOT_NAMED",
    message: "Act through the admin console, which names the staff member who acts.",
};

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

pub struct StaffGate {
    pub tiers: Tiers,
    pub alone: HttpAloneBook,
    pub approvals: Arc<PaymentApprovals>,
}

struct Web<S> {
    payments: Arc<S>,
    amount_max: i64,
    gate: StaffGate,
}

pub fn routes<S: PaymentUseCases>(payments: Arc<S>, amount_max: i64, gate: StaffGate) -> Router {
    Router::new()
        .route("/payment/request", post(request::<S>))
        .route(
            "/merchants/{merchantId}/webhook-endpoints",
            post(webhooks::add_endpoint::<S>).get(webhooks::endpoints::<S>),
        )
        .route(
            "/merchants/{merchantId}/webhook-endpoints/{endpointId}/disable",
            post(webhooks::disable_endpoint::<S>),
        )
        .route(
            "/merchants/{merchantId}/webhook-endpoints/{endpointId}/rotate-signing-secret",
            post(webhooks::rotate_signing_secret::<S>),
        )
        .route(
            "/merchants/{merchantId}/webhook-endpoints/{endpointId}/changes",
            get(webhooks::endpoint_changes::<S>),
        )
        .route(
            "/merchants/{merchantId}/webhook-deliveries",
            get(webhooks::merchant_deliveries::<S>),
        )
        .route(
            "/merchants/{merchantId}/webhook-deliveries/{deliveryId}/resend",
            post(webhooks::resend_merchant_delivery::<S>),
        )
        .route(
            "/merchants/{merchantId}/statement",
            get(webhooks::statement::<S>),
        )
        .route("/payment/normal-status", get(payable::<S>))
        .route("/payment/reviews", get(reviews::<S>))
        .route(
            "/payment/reviews/{paymentId}/retry",
            post(retry_review::<S>),
        )
        .route(
            "/payment/reviews/{paymentId}/close",
            post(close_review::<S>),
        )
        .route("/payment/finish-settlement", post(finish_settlement::<S>))
        .route("/payment/history/{membershipId}", get(history::<S>))
        .route(
            "/merchants/{merchantId}",
            get(merchant::<S>).put(change_merchant::<S>),
        )
        .route("/merchants/{merchantId}/admission", put(admit::<S>))
        .route("/merchants/{merchantId}/payments", get(received::<S>))
        .route("/merchants/{merchantId}/payments/summary", get(sales::<S>))
        .route("/merchants/{merchantId}/statistics", get(statistics::<S>))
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
        .route(
            "/payments/{paymentId}/refunds",
            get(refunds_of_payment::<S>).post(ask_refund::<S>),
        )
        .route(
            "/merchants/{merchantId}/refunds",
            get(refunds_of_merchant::<S>),
        )
        .route(
            "/merchants/{merchantId}/refund-controls",
            get(refund_controls_of::<S>).put(change_refund_controls::<S>),
        )
        .route(
            "/merchants/{merchantId}/refund-controls/changes",
            get(refund_control_changes::<S>),
        )
        .merge(settlement_routes::<S>())
        .merge(payout_authority::routes::<S>())
        .with_state(Arc::new(Web {
            payments,
            amount_max,
            gate,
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
        .route("/settlement/refunds", get(refunds_in::<S>))
        .route(
            "/settlement/refunds/{refundId}/ask-again",
            post(ask_refund_again::<S>),
        )
        .route(
            "/settlement/refunds/{refundId}/close",
            post(close_refund::<S>),
        )
        .route(
            "/settlement/refunds/{refundId}/approve",
            post(approve_refund::<S>),
        )
        .route(
            "/settlement/refunds/{refundId}/refuse",
            post(refuse_refund::<S>),
        )
        .route("/settlement/payout-stop/lift", post(lift::<S>))
        .route("/settlement/unpaid-payments", get(unpaid::<S>))
        .route("/settlement/negative-balances", get(negative_balances::<S>))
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
        .route(
            "/settlement/webhook-deliveries",
            get(webhooks::all_deliveries::<S>),
        )
        .route(
            "/settlement/webhook-deliveries/{deliveryId}/resend",
            post(webhooks::resend_any_delivery::<S>),
        )
        .route("/settlement/payouts/export", get(exports::payouts::<S>))
        .route(
            "/settlement/unpaid-payments/export",
            get(exports::unpaid::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation/export",
            get(exports::mismatches::<S>),
        )
        .route(
            "/settlement/merchant-reconciliation/schedule/changes/export",
            get(exports::schedule_changes::<S>),
        )
        .route(
            "/settlement/payout-stop/merchants/export",
            get(exports::merchant_payout_stops::<S>),
        )
        .route("/settlement/approvals/export", get(exports::approvals::<S>))
        .route("/settlement/refunds/export", get(exports::refunds::<S>))
        .route(
            "/settlement/negative-balances/export",
            get(exports::negative_balances::<S>),
        )
        .route(
            "/settlement/webhook-deliveries/export",
            get(exports::webhook_deliveries::<S>),
        )
        .route("/settlement/exports", get(exports::record::<S>))
        .route("/settlement/exports/export", get(exports::exports::<S>))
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
    public_id: Option<String>,
    request_id: &'a str,
    request_membership_id: &'a str,
    franchise_id: &'a str,
    request_price: i64,
    fee_rate_basis_points: i32,
    fee: i64,
    payout: i64,
    payment_status: &'static str,
    confirmation: Option<&'static str>,
    sweep_attempts: i32,
    requested_at: String,
    approved_at: Option<String>,
}

impl<S: PaymentUseCases> Web<S> {
    fn detail<'a>(&self, payment: &'a Payment) -> PaymentDetail<'a> {
        PaymentDetail::of(payment, self.payments.review_after_attempts())
    }
}

impl<'a> PaymentDetail<'a> {
    fn of(payment: &'a Payment, review_after_attempts: i32) -> Self {
        Self {
            payment_id: payment.id,
            public_id: payment.public_id.map(|id| id.to_string()),
            request_id: payment.request.request_id.as_str(),
            request_membership_id: payment.request.payer.as_str(),
            franchise_id: payment.request.merchant.as_str(),
            request_price: payment.request.price.amount(),
            fee_rate_basis_points: payment.fee_rate.basis_points(),
            fee: payment.charge.fee,
            payout: payment.charge.payout,
            payment_status: payment.status.as_str(),
            confirmation: payment
                .confirmation(review_after_attempts)
                .map(Confirmation::as_str),
            sweep_attempts: payment.sweep_attempts,
            requested_at: instant(&payment.requested_at),
            approved_at: payment.approved_at.as_ref().map(instant),
        }
    }
}

fn refundable(payment: &Payment) -> i64 {
    if payment.status == PaymentStatus::Paid {
        payment.refundable()
    } else {
        0
    }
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
    business_number: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_name: Option<&'a str>,
    admitted_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    payout_account: Option<FirstPayoutAccountDetail<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_payout_account_needed: Option<NewPayoutAccountNeededDetail>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewPayoutAccountNeededDetail {
    account_id: String,
    since: String,
}

#[derive(Serialize)]
struct FirstPayoutAccountDetail<'a> {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}

impl<'a> MerchantDetail<'a> {
    fn shown_to(standing: &'a MerchantStanding, headers: &HeaderMap) -> Self {
        let merchant = &standing.merchant;
        let suspension = standing.suspension.as_ref();
        let admission = &standing.admission;
        let to_the_merchant_or_the_staff =
            headers.contains_key(SITE_HEADER) || headers.contains_key(STAFF_HEADER);
        Self {
            business_number: admission.business_number.as_str(),
            representative_name: to_the_merchant_or_the_staff
                .then(|| admission.representative_name.as_str()),
            admitted_at: instant(&admission.admitted_at),
            merchant_id: merchant.id.as_str(),
            fee_rate_basis_points: merchant.fee_rate.basis_points(),
            merchant_status: merchant.status.as_str(),
            suspended_at: suspension.map(|change| instant(&change.changed_at)),
            suspension_reason_code: suspension.map(|change| change.reason_code.as_str()),
            suspension_reason: suspension.map(|change| change.reason.as_str()),
            new_payout_account_needed: standing.new_payout_account_needed.as_ref().map(|needed| {
                NewPayoutAccountNeededDetail {
                    account_id: needed.account.0.to_string(),
                    since: instant(&needed.since),
                }
            }),
            payout_account: standing.first_payout_account.as_ref().map(|noted| {
                FirstPayoutAccountDetail {
                    state: noted.state(),
                    reason: noted.reason(),
                }
            }),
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

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutStopDetail<'a> {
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
    fn of_a_block(block: &'a ControlBlock) -> Self {
        Self {
            block_id: Some(block.block_id),
            stopped: true,
            reason: block.reason.as_deref(),
            stopped_at: Some(&block.opened_at),
            cause: Some(match block.cause.as_str() {
                "STAFF" => "STAFF",
                "LEDGER" => "LEDGER_DOES_NOT_RECONCILE",
                "EVIDENCE_GAP" => "EVIDENCE_GAP",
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
struct ControlBlockDetail<'a> {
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

fn commanded(receipt: &ControlReceipt) -> Response {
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

const CONTROL_NOT_READ: Answer = Answer {
    error: "PAYOUT_CONTROL_NOT_READ",
    message: "money-service holds the authority over the stops of the payouts and did not answer its control in a form that is read, so nothing changed and nothing new of a payout starts. Send the same request again.",
};

const COMMAND_NOT_NAMED: Answer = Answer {
    error: "PAYOUT_COMMAND_NOT_NAMED",
    message: "money-service holds the authority over the stops of the payouts. Send commandKey, one for each stop or lift a staff member means, and for a lift the blockId, and for a block of staff the revision and the incarnation of the control as they were read.",
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyDetail<'a> {
    key_id: i64,
    prefix: &'a str,
    scopes: Vec<&'static str>,
    created_at: String,
    revoked_at: Option<String>,
}

impl<'a> From<&'a IssuedKey> for KeyDetail<'a> {
    fn from(key: &'a IssuedKey) -> Self {
        Self {
            key_id: key.id,
            prefix: &key.prefix,
            scopes: scope_names(&key.scopes),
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
    scopes: Vec<&'static str>,
    created_at: String,
}

fn scope_names(scopes: &[KeyScope]) -> Vec<&'static str> {
    scopes.iter().map(|scope| scope.as_str()).collect()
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
    payment_public_id: Option<String>,
    created_at: String,
    expires_at: String,
    payment_status: Option<&'static str>,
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
            payment_public_id: checkout
                .payment()
                .and_then(|payment| payment.public_id)
                .map(|id| id.to_string()),
            created_at: instant(&session.created_at),
            expires_at: instant(&session.expires_at),
            payment_status: checkout.payment_status().map(PaymentStatus::as_str),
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

fn asked_scopes(sent: Sent<Vec<String>>) -> Result<Vec<KeyScope>, Box<Response>> {
    let invalid = || {
        rejected(
            "INVALID_SCOPES",
            "Send scopes as a list of one or more of CHECKOUT, READ, REFUND and WEBHOOK, or leave scopes out for CHECKOUT, READ and REFUND.",
        )
        .into_response()
        .into()
    };
    let was_sent = sent.was_sent();
    let named = match sent.read() {
        Ok(Some(named)) => named,
        Ok(None) if !was_sent => return Ok(KeyScope::UNASKED.to_vec()),
        _ => return Err(invalid()),
    };
    let mut scopes = Vec::new();
    for name in &named {
        let scope = KeyScope::parse(name).ok_or_else(invalid)?;
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        return Err(invalid());
    }
    scopes.sort_by_key(|scope| KeyScope::ALL.iter().position(|known| known == scope));
    Ok(scopes)
}

fn key_fields(headers: &HeaderMap, body: &[u8], path: &str) -> Result<KeySent, Box<Response>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(KeySent::default());
    }
    read(headers, body).map_err(|refused| Box::new(refused.answer(path)))
}

fn changed_by(fields: &ReasonSent, headers: &HeaderMap) -> Result<ChangedBy, Box<Response>> {
    if staff::requester(headers) == staff::Requester::CustomerSite {
        return Ok(ChangedBy::Member);
    }
    Ok(ChangedBy::Staff(review_reason(fields, headers)?))
}

fn key_changed_by(
    headers: &HeaderMap,
    body: &[u8],
    path: &str,
) -> Result<ChangedBy, Box<Response>> {
    changed_by(&key_fields(headers, body, path)?.reason, headers)
}

fn key_request(
    headers: &HeaderMap,
    body: &[u8],
    path: &str,
) -> Result<(Vec<KeyScope>, ChangedBy), Box<Response>> {
    let KeySent { scopes, reason } = key_fields(headers, body, path)?;
    Ok((asked_scopes(scopes)?, changed_by(&reason, headers)?))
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
    let (scopes, by) = match key_request(&headers, &body, uri.path()) {
        Ok(request) => request,
        Err(refused) => return *refused,
    };
    match web.payments.issue_key(&merchant, &scopes, &by).await {
        Ok((key, issued)) => Json(ShownKey {
            key_id: issued.id,
            key: key.reveal(),
            prefix: &issued.prefix,
            scopes: scope_names(&issued.scopes),
            created_at: instant(&issued.created_at),
        })
        .into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyList<'a> {
    keys: Vec<KeyDetail<'a>>,
    next_before: Option<i64>,
}

async fn keys<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let merchant = match of_merchant(&headers, &merchant) {
        Ok(merchant) => merchant,
        Err(refused) => return refused.into_response(),
    };
    let asked = Asked(asked);
    let page = match asked.page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.key_page(&merchant, page).await {
        Ok(Listed { items, next_before }) => Json(KeyList {
            keys: items.iter().map(KeyDetail::from).collect(),
            next_before,
        })
        .into_response(),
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
    ScopeMissing,
    StoreFailed,
}

impl KeyNotTaken {
    fn answer(self, path: &str) -> Response {
        match self {
            KeyNotTaken::Invalid => INVALID_API_KEY.answer(StatusCode::UNAUTHORIZED),
            KeyNotTaken::ScopeMissing => API_KEY_SCOPE_MISSING.answer(StatusCode::FORBIDDEN),
            KeyNotTaken::StoreFailed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
        }
    }
}

async fn key_holder<S: PaymentUseCases>(
    web: &Web<S>,
    headers: &HeaderMap,
    scope: KeyScope,
) -> Result<MembershipId, KeyNotTaken> {
    let key = presented_key(headers).ok_or(KeyNotTaken::Invalid)?;
    let holder: KeyHolder = web
        .payments
        .key_holder(&key)
        .await
        .map_err(|_| KeyNotTaken::StoreFailed)?
        .ok_or(KeyNotTaken::Invalid)?;
    if holder.may(scope) {
        Ok(holder.merchant)
    } else {
        Err(KeyNotTaken::ScopeMissing)
    }
}

async fn open_session<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let merchant = match key_holder(&web, &headers, KeyScope::Checkout).await {
        Ok(merchant) => merchant,
        Err(refused) => return refused.answer(uri.path()),
    };
    let fields: SessionBody = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let body = fields;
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
    let merchant = match key_holder(&web, &headers, KeyScope::Checkout).await {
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
    let fields: MemberSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(member) = fields.membership_id.read() else {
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
        SessionRefused::InvalidMerchant => Answer {
            error: "INVALID_MERCHANT",
            message: "The merchant of this key was not admitted, so it opens no checkout session.",
        }
        .answer(StatusCode::BAD_REQUEST),
        SessionRefused::MerchantSuspended => Answer {
            error: "MERCHANT_SUSPENDED",
            message: "The merchant is switched off and takes no payments.",
        }
        .answer(StatusCode::BAD_REQUEST),
        SessionRefused::OrderIdReused => Answer {
            error: "ORDER_ID_REUSED",
            message: "This orderId already has a checkout session with another amount, orderName or returnUrl.",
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
    let fields: PaymentBody = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let body = fields;
    if let Err(not_yours) = may_act_for(&headers, body.request_membership_id.as_deref()) {
        return not_yours.into_response();
    }
    let requested = match body.parse(web.amount_max) {
        Ok(requested) => requested,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.request(requested).await {
        Ok(payment) => Json(web.detail(&payment)).into_response(),
        Err(refused) => payment_refused(refused, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayableQueue<'a> {
    payments: Vec<PaymentDetail<'a>>,
    next_after: Option<String>,
    total: i64,
}

fn payment_mark(payment: &Payment) -> Mark {
    Mark {
        since: payment.requested_at,
        id: payment.id,
    }
}

async fn payable<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match web.payments.payable_page(after, page.one_more()).await {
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
struct ReviewDetail<'a> {
    payment_id: i64,
    public_id: Option<String>,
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
            public_id: payment.public_id.map(|id| id.to_string()),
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
            last_error: if swept.close_unfinished {
                CLOSE_NOT_FINISHED
            } else {
                DEBIT_NOT_CONFIRMED
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewQueue<'a> {
    reviews: Vec<ReviewDetail<'a>>,
    next_after: Option<String>,
    total: i64,
}

async fn reviews<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    match web.payments.review_page(after, page.one_more()).await {
        Ok((found, total)) => {
            let queued = page.cut(found, |swept| Mark {
                since: swept.payment.requested_at,
                id: swept.payment.id,
            });
            Json(ReviewQueue {
                reviews: queued.items.iter().map(ReviewDetail::from).collect(),
                next_after: queued.next_after,
                total,
            })
            .into_response()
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
    let fields: ReasonSent = match read(&headers, &body) {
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
        Ok(payment) => Json(web.detail(&payment)).into_response(),
        Err(ReviewRefused::NotInReview) => not_in_review.answer(StatusCode::CONFLICT),
        Err(ReviewRefused::StoreFailed | ReviewRefused::VoidNotConfirmed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClosedReviewDetail<'a> {
    #[serde(flatten)]
    payment: PaymentDetail<'a>,
    debit: &'static str,
}

async fn close_review<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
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
    let not_in_review = Answer {
        error: "NOT_IN_REVIEW",
        message: "No payment with this id waits for review, so nothing changed.",
    };
    let Ok(id) = payment_id.parse::<i64>() else {
        return not_in_review.answer(StatusCode::CONFLICT);
    };
    match web.payments.close_review(id, reason).await {
        Ok(closed) => Json(ClosedReviewDetail {
            payment: web.detail(&closed.payment),
            debit: closed.debit.as_str(),
        })
        .into_response(),
        Err(ReviewRefused::NotInReview) => not_in_review.answer(StatusCode::CONFLICT),
        Err(ReviewRefused::VoidNotConfirmed) => Answer {
            error: "VOID_NOT_CONFIRMED",
            message: "money-service did not say what became of the debit, so the payment stays in review. Close it again once money-service answers.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(ReviewRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

fn run_of_the_cutover(sent: Sent<String>) -> Option<uuid::Uuid> {
    let run = sent.read().ok().flatten()?;
    uuid::Uuid::parse_str(&run).ok().filter(|run| !run.is_nil())
}

fn review_reason(sent: &ReasonSent, headers: &HeaderMap) -> Result<Reason, Box<Response>> {
    let reason = staff::staff_reason(sent.clone(), headers)?;
    let Some(code) = ReasonCode::parse(reason.code) else {
        return Err(Box::new(default_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "reasonCode",
        )));
    };
    Ok(Reason {
        code,
        note: reason.note,
        reference: reason.reference,
        staff: reason.staff,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnpaidDetail<'a> {
    payment_id: i64,
    public_id: Option<String>,
    request_id: &'a str,
    franchise_id: &'a str,
    amount: i64,
    reason: &'static str,
    paid_at: String,
    waiting_seconds: i64,
    payout_id: Option<i64>,
    payout_status: Option<&'static str>,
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
            payout_id: unpaid.last_payout.map(|(id, _)| id),
            payout_status: unpaid.last_payout.map(|(_, status)| status.as_str()),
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

fn unpaid_reason_asked(asked: &Asked) -> Result<Option<UnpaidReason>, Box<Response>> {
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

async fn unpaid<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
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
    match web
        .payments
        .unpaid_page(reason, after, page.one_more())
        .await
    {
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
struct PayoutDetail<'a> {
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

fn payout_status_unknown() -> Rejected {
    rejected(
        "PAYOUT_STATUS_UNKNOWN",
        "Send the status UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID or CLOSED_BUT_PAID as a query parameter.",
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

async fn payouts<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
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
    match web.payments.payouts(status, page).await {
        Ok(PayoutsListed { items, next_before }) => Json(PayoutList {
            payouts: items.iter().map(PayoutDetail::from).collect(),
            next_before: next_before.map(NextPayouts::from),
        })
        .into_response(),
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
            message: "Settlement pays nothing out until a settlement manager lifts the payout stop, so nothing was sent to the bank.",
        }
        .answer(StatusCode::CONFLICT),
        ActionRefused::ControlNotRead => CONTROL_NOT_READ.answer(StatusCode::SERVICE_UNAVAILABLE),
        ActionRefused::LedgerNotRead => Answer {
            error: "LEDGER_NOT_READ",
            message: "The reconciliation of the ledger could not be read, so nothing was sent to the bank. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        ActionRefused::BankClaimNotRecovered => Answer {
            error: "BANK_CLAIM_NOT_RECOVERED",
            message: "The ledger did not record the claim for the payout paid twice as recovered, so the payout is not acknowledged. Send the same request again.",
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
    let fields: ReasonSent = match read(headers, body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    if matches!(action, PayoutAction::Close(_)) && reason.reference.is_none() {
        return EVIDENCE_REQUIRED.answer(StatusCode::BAD_REQUEST);
    }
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
        PayoutAction::Close(closed_as) => match gated(web, id, closed_as, &reason).await {
            Ok(Some(waiting)) => return waiting,
            Ok(None) => web.payments.close_payout(id, closed_as, reason, None).await,
            Err(refused) => Err(refused),
        },
    };
    match acted {
        Ok(payout) => Json(PayoutDetail::from(&payout)).into_response(),
        Err(refused) => action_refused(refused, not_waiting, uri.path()),
    }
}

async fn gated<S: PaymentUseCases>(
    web: &Web<S>,
    payout_id: i64,
    closed_as: PayoutStatus,
    reason: &Reason,
) -> Result<Option<Response>, ActionRefused> {
    let payout = web
        .payments
        .payout_in_review(payout_id)
        .await?
        .ok_or(ActionRefused::NotWaiting)?;
    let subject = approvals::subject(payout_id);
    match web.gate.approvals.book.open_on(&subject).await {
        Ok(None) => {}
        Ok(Some(_)) => return Ok(Some(APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT))),
        Err(_) => return Err(ActionRefused::StoreFailed),
    }
    let action = AloneAction {
        staff: &reason.staff,
        amount: payout.amount,
        service: approvals::SERVICE,
        action: approvals::action_of(closed_as),
        subject: &subject,
    };
    let Gate::NeedsApproval(needed, why) = gate(web.gate.tiers, &web.gate.alone, &action).await
    else {
        return Ok(None);
    };
    let new = NewApproval {
        action: approvals::action_of(closed_as),
        subject: subject.clone(),
        amount: payout.amount,
        needed,
        why,
        reason: approvals::staff_reason(reason),
        detail: json!({"payoutId": payout_id, "paymentId": payout.attempt.payment_id, "merchantId": payout.merchant.as_str()}),
    };
    Ok(Some(match web.gate.approvals.book.open(&new).await {
        Ok(Opened::Waiting(request)) => waiting_answer(&request),
        Ok(Opened::AlreadyOpen(_)) => APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, "approvals"),
    }))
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
    let fields: ReasonSent = match read(&headers, &body) {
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
        Ok(payment) => Json(web.detail(&payment)).into_response(),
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleChangePage<'a> {
    changes: Vec<ScheduleChangeDetail<'a>>,
    next_before: Option<String>,
}

async fn reconcile_schedule_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match HistoryPage::<i64>::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let before = page.before.map(|mark| (mark.since, mark.id));
    match web
        .payments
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

async fn finish_settlement<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: PaymentSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Ok(payment_id) = fields.payment_id.read() else {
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
                SettlementRefused::PayoutNotPaid => (
                    StatusCode::CONFLICT,
                    "PAYOUT_NOT_PAID",
                    "The bank has not paid this payment out, so only the settlement run settles it.",
                ),
                SettlementRefused::RefundInProgress => (
                    StatusCode::CONFLICT,
                    "REFUND_IN_PROGRESS",
                    "A refund of the payment is open or the payment is refunded in full, so it is not settled.",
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentHistory<'a> {
    payments: Vec<PaymentDetail<'a>>,
    next_before: Option<String>,
}

async fn history<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(membership_id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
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
    let page = match HistoryPage::<i64>::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let before = page.before.map(|mark| (mark.since, mark.id));
    match web
        .payments
        .history_page(&membership_id, before, page.one_more())
        .await
    {
        Ok(found) => {
            let listed = page.cut(found, payment_mark);
            Json(PaymentHistory {
                payments: listed
                    .items
                    .iter()
                    .map(|payment| web.detail(payment))
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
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
        Ok(merchant) => Json(MerchantDetail::shown_to(&merchant, &headers)).into_response(),
        Err(refused) => merchant_refused(refused, uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionSent {
    #[serde(default)]
    business_number: Sent<String>,
    #[serde(default)]
    representative_name: Sent<String>,
    #[serde(default)]
    terms_accepted: Sent<bool>,
}

impl AdmissionSent {
    fn parse(self, merchant: MembershipId, by: AdmittedBy) -> Result<AdmissionRequest, Rejected> {
        let business_number = self
            .business_number
            .read()
            .ok()
            .flatten()
            .as_deref()
            .and_then(BusinessNumber::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_BUSINESS_NUMBER",
                    "Send the businessNumber as the ten digits of a business registration number, with or without its two hyphens, whose last digit is its check digit.",
                )
            })?;
        let representative_name = self
            .representative_name
            .read()
            .ok()
            .flatten()
            .as_deref()
            .and_then(RepresentativeName::parse)
            .ok_or_else(|| {
                rejected(
                    "INVALID_REPRESENTATIVE_NAME",
                    "Send the representativeName as 1 to 100 characters.",
                )
            })?;
        if !matches!(self.terms_accepted, Sent::As(true)) {
            return Err(rejected(
                "TERMS_NOT_ACCEPTED",
                "Send termsAccepted as true once the merchant has accepted the terms.",
            ));
        }
        Ok(AdmissionRequest {
            merchant,
            business_number,
            representative_name,
            by,
        })
    }
}

async fn admit<S: PaymentUseCases>(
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
    let by = match (staff::requester(&headers), staff::staff_named(&headers)) {
        (staff::Requester::CustomerSite, _) => AdmittedBy::Member,
        (_, Some(staff)) => AdmittedBy::Staff(staff.to_owned()),
        (_, None) => return staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN),
    };
    let fields: AdmissionSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let request = match fields.parse(merchant, by) {
        Ok(request) => request,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.admit(request).await {
        Ok(standing) => Json(MerchantDetail::shown_to(&standing, &headers)).into_response(),
        Err(refused) => admission_refused(refused, uri.path()),
    }
}

fn admission_refused(refused: AdmissionRefused, path: &str) -> Response {
    let (status, error, message) = match refused {
        AdmissionRefused::AlreadyAdmitted => (
            StatusCode::CONFLICT,
            "MERCHANT_ALREADY_ADMITTED",
            "The merchant was admitted with another businessNumber or representativeName, and an admission is not changed.",
        ),
        AdmissionRefused::InvalidMerchant => (
            StatusCode::BAD_REQUEST,
            "INVALID_MERCHANT",
            "The merchant is not a valid corporate member.",
        ),
        AdmissionRefused::BusinessNumberTaken => (
            StatusCode::CONFLICT,
            "BUSINESS_NUMBER_TAKEN",
            "Another merchant was admitted with this businessNumber.",
        ),
        AdmissionRefused::NoBankAccount => (
            StatusCode::BAD_REQUEST,
            "NO_BANK_ACCOUNT",
            "The member has no valid bank account registered, so nobody was admitted. Register the account and send the same request again.",
        ),
        AdmissionRefused::AccountRefused(AccountRefusal::UnknownToTheBank) => (
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
            "The bank knows no account with the bank name and account number the member registered, so nobody was admitted.",
        ),
        AdmissionRefused::AccountRefused(AccountRefusal::Suspended) => (
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_SUSPENDED",
            "The bank has suspended the account the member registered, so nobody was admitted.",
        ),
        AdmissionRefused::AccountRefused(AccountRefusal::HolderMismatch) => (
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_HOLDER_MISMATCH",
            "The bank says that someone else holds the account the member registered, so nobody was admitted.",
        ),
        AdmissionRefused::AccountRefused(AccountRefusal::CompanyAccount) => (
            StatusCode::BAD_REQUEST,
            "INVALID_BANK_ACCOUNT",
            "The account the member registered is an account of JayPay itself, so nobody was admitted.",
        ),
        AdmissionRefused::MembershipNotConfirmed => return membership_not_confirmed(),
        AdmissionRefused::BankAccountNotConfirmed => (
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
            "The bank account of the member could not be checked, so nobody was admitted. Send the same request again.",
        ),
        AdmissionRefused::StoreFailed => {
            return default_error(StatusCode::INTERNAL_SERVER_ERROR, path);
        }
    };
    Answer { error, message }.answer(status)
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
    match key_holder(web, headers, KeyScope::Read).await {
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
        let public_id = match self.one("publicId") {
            Ok(None) => None,
            Ok(Some(public_id)) => Some(public_id.parse::<PaymentPublicId>().map_err(|_| Repeated)),
            Err(repeated) => Some(Err(repeated)),
        }
        .transpose()
        .map_err(|_| {
            rejected(
                "INVALID_PUBLIC_ID",
                "Send the publicId of a payment once, as pay_ and 32 lowercase hex digits.",
            )
        })?;
        Ok(ReceivedFilter {
            merchant,
            period: self.period()?,
            status,
            order_id,
            public_id,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReceivedDetail<'a> {
    payment_id: i64,
    public_id: Option<String>,
    request_id: &'a str,
    order_id: Option<&'a str>,
    amount: i64,
    fee_rate_basis_points: i32,
    fee: i64,
    payout: i64,
    payment_status: &'static str,
    confirmation: Option<&'static str>,
    sweep_attempts: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    payout_returned: Option<bool>,
    unpaid_reason: Option<&'static str>,
    requested_at: String,
    approved_at: Option<String>,
    refunded_amount: i64,
    refundable_amount: i64,
}

impl<'a> ReceivedDetail<'a> {
    fn of(received: &'a ReceivedPayment, review_after_attempts: i32) -> Self {
        let payment = &received.payment;
        Self {
            payment_id: payment.id,
            public_id: payment.public_id.map(|id| id.to_string()),
            request_id: payment.request.request_id.as_str(),
            order_id: payment.order_id.as_ref().map(OrderId::as_str),
            amount: payment.request.price.amount(),
            fee_rate_basis_points: payment.fee_rate.basis_points(),
            fee: payment.charge.fee,
            payout: payment.charge.payout,
            payment_status: payment.status.as_str(),
            confirmation: payment
                .confirmation(review_after_attempts)
                .map(Confirmation::as_str),
            sweep_attempts: payment.sweep_attempts,
            payout_returned: received.payout_returned.then_some(true),
            unpaid_reason: received.unpaid.map(|reason| reason.as_str()),
            requested_at: instant(&payment.requested_at),
            approved_at: payment.approved_at.as_ref().map(instant),
            refunded_amount: payment.refunded.amount,
            refundable_amount: refundable(payment),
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
struct Figures {
    count: i64,
    sales: i64,
    refunds: i64,
    fees: i64,
    gross_fees: i64,
    paid_out: i64,
    not_paid_out: i64,
    receivable: i64,
    payments: i64,
    failed: i64,
    waiting_for_payout: i64,
    timed_payouts: i64,
    seconds_to_payout: i64,
}

impl From<&Sales> for Figures {
    fn from(sales: &Sales) -> Self {
        Self {
            count: sales.count,
            sales: sales.sales,
            refunds: sales.refunds,
            fees: sales.fees,
            gross_fees: sales.gross_fees,
            paid_out: sales.paid_out,
            not_paid_out: sales.not_paid_out,
            receivable: sales.receivable,
            payments: sales.payments,
            failed: sales.failed,
            waiting_for_payout: sales.waiting_for_payout,
            timed_payouts: sales.timed_payouts,
            seconds_to_payout: sales.seconds_to_payout,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SalesDetail<'a> {
    merchant_id: &'a str,
    from: Option<String>,
    to: Option<String>,
    #[serde(flatten)]
    figures: Figures,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BucketDetail {
    start: String,
    #[serde(flatten)]
    figures: Figures,
}

impl From<&Bucket> for BucketDetail {
    fn from(bucket: &Bucket) -> Self {
        Self {
            start: instant(&bucket.start),
            figures: Figures::from(&bucket.sales),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatisticsDetail<'a> {
    merchant_id: &'a str,
    from: Option<String>,
    to: Option<String>,
    unit: &'static str,
    time_zone: &'a str,
    buckets: Vec<BucketDetail>,
    total: Figures,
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
            not_paid_reason: payout.not_paid_reason().map(|reason| reason.as_str()),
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
            payments: items
                .iter()
                .map(|received| ReceivedDetail::of(received, web.payments.review_after_attempts()))
                .collect(),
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
        Ok(sales) => Json(SalesDetail {
            merchant_id: merchant.as_str(),
            from: period.from.as_ref().map(instant),
            to: period.to.as_ref().map(instant),
            figures: Figures::from(&sales),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

impl Asked {
    fn unit(&self) -> Result<StatisticsUnit, Rejected> {
        match self.one("unit") {
            Ok(None) => Ok(StatisticsUnit::Day),
            Ok(Some(unit)) => StatisticsUnit::parse(unit).ok_or(Repeated),
            Err(repeated) => Err(repeated),
        }
        .map_err(|_| {
            rejected(
                "STATISTICS_UNIT_UNKNOWN",
                "Send unit once, as DAY, WEEK or MONTH.",
            )
        })
    }

    fn time_zone(&self) -> Result<TimeZoneName, Rejected> {
        match self.one("timeZone") {
            Ok(None) => Ok(TimeZoneName::utc()),
            Ok(Some(zone)) => TimeZoneName::parse(zone).ok_or(Repeated),
            Err(repeated) => Err(repeated),
        }
        .map_err(|_| time_zone_unknown())
    }
}

fn time_zone_unknown() -> Rejected {
    rejected(
        "TIME_ZONE_UNKNOWN",
        "Send timeZone once, as an IANA time zone name such as UTC.",
    )
}

async fn statistics<S: PaymentUseCases>(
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
    let (period, unit, zone) = match (asked.period(), asked.unit(), asked.time_zone()) {
        (Ok(period), Ok(unit), Ok(zone)) => (period, unit, zone),
        (Err(rejection), _, _) | (_, Err(rejection), _) | (_, _, Err(rejection)) => {
            return rejection.into_response();
        }
    };
    let days = LONGEST_STATISTICS.as_secs() / 86_400;
    match web
        .payments
        .statistics(&merchant, period, unit, &zone)
        .await
    {
        Ok(Statistics { buckets, total }) => Json(StatisticsDetail {
            merchant_id: merchant.as_str(),
            from: period.from.as_ref().map(instant),
            to: period.to.as_ref().map(instant),
            unit: unit.as_str(),
            time_zone: zone.as_str(),
            buckets: buckets.iter().map(BucketDetail::from).collect(),
            total: Figures::from(&total),
        })
        .into_response(),
        Err(StatisticsRefused::PeriodRequired) => rejected(
            "STATISTICS_PERIOD_REQUIRED",
            format!("Send from and to, at most {days} days apart."),
        )
        .into_response(),
        Err(StatisticsRefused::PeriodTooLong) => rejected(
            "STATISTICS_PERIOD_TOO_LONG",
            format!("Send from and to at most {days} days apart."),
        )
        .into_response(),
        Err(StatisticsRefused::TimeZoneUnknown) => time_zone_unknown().into_response(),
        Err(StatisticsRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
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
    let (period, page) = match (asked.period(), asked.payout_page()) {
        (Ok(period), Ok(page)) => (period, page),
        (Err(rejection), _) | (_, Err(rejection)) => return rejection.into_response(),
    };
    match web.payments.payouts_of(&merchant, period, page).await {
        Ok(PayoutsListed { items, next_before }) => Json(PaidOutList {
            payouts: items.iter().map(PaidOutDetail::from).collect(),
            next_before: next_before.map(NextPayouts::from),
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
    let fields: MerchantSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let (Ok(fee_rate), Ok(status)) = (
        fields.fee_rate_basis_points.read(),
        fields.merchant_status.read(),
    ) else {
        return INVALID_REQUEST.answer(StatusCode::BAD_REQUEST);
    };
    let changed = match merchant_id(&merchant).and_then(|id| {
        let fee_rate = fee_rate
            .and_then(|fee_rate| fee_rate.within(0, FEE_RATE_MAX))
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
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    match web.payments.change_merchant(changed, reason).await {
        Ok(standing) => Json(MerchantDetail::shown_to(&standing, &headers)).into_response(),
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
    let Ok(control) = web.payments.payout_control_now().await else {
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

async fn merchant_payout_stops<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = Asked(asked);
    let page = match asked.page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    let control = match web.payments.payout_control_now().await {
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

async fn stop_payouts<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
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
    match web
        .payments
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

async fn lift<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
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
    match web
        .payments
        .lift_payout_stop(merchant, reason, command)
        .await
    {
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

fn payment_refused(refused: PaymentRefused, path: &str) -> Response {
    let (status, error, message) = match refused {
        PaymentRefused::Refused(Refusal::InvalidPayer) => (
            StatusCode::BAD_REQUEST,
            "INVALID_PAYER",
            "The paying member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
        PaymentRefused::Refused(Refusal::InvalidMerchant) => (
            StatusCode::BAD_REQUEST,
            "INVALID_MERCHANT",
            "The merchant is not a valid corporate member that was admitted as a merchant. A member is valid once it has registered a bank account.",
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
        PaymentRefused::BeingClosed => (
            StatusCode::CONFLICT,
            "PAYMENT_BEING_CLOSED",
            "A staff member is closing this payment, so it is not paid. Read the payment again later.",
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

fn member_number(value: &str) -> Option<i64> {
    MembershipId::parse(value).map(|number| number.number())
}

const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

const PAYMENT_NOT_FOUND: Answer = Answer {
    error: "PAYMENT_NOT_FOUND",
    message: "No payment of the merchant has this paymentId.",
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundDetail<'a> {
    refund_id: i64,
    public_id: Option<String>,
    payment_id: i64,
    payment_public_id: Option<String>,
    merchant_id: &'a str,
    payer_id: &'a str,
    amount: i64,
    fee_back: i64,
    merchant_share: i64,
    reason: &'static str,
    memo: Option<&'a str>,
    requester_kind: &'static str,
    requester: Option<&'a str>,
    reference: Option<&'a str>,
    refund_status: &'static str,
    refusal_reason: Option<&'static str>,
    approval_reason: Option<&'static str>,
    after_payout: bool,
    ledger_entry_key: Option<&'a str>,
    requested_at: String,
    concluded_at: Option<String>,
    ledger_defect_at: Option<String>,
    order_id: Option<&'a str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Viewer {
    Staff,
    Merchant,
}

impl Viewer {
    fn of(headers: &HeaderMap) -> Self {
        if staff_named(headers).is_some() {
            Self::Staff
        } else {
            Self::Merchant
        }
    }
}

impl<'a> RefundDetail<'a> {
    fn seen_by(viewer: Viewer) -> impl Fn(&'a Refund) -> Self {
        move |refund| {
            let mut detail = Self::from(refund);
            if viewer == Viewer::Merchant {
                detail.ledger_defect_at = None;
            }
            if viewer == Viewer::Merchant && matches!(refund.requester, Requester::Staff(_)) {
                detail.requester = None;
                detail.reference = None;
            }
            detail
        }
    }
}

impl<'a> From<&'a Refund> for RefundDetail<'a> {
    fn from(refund: &'a Refund) -> Self {
        Self {
            refund_id: refund.id,
            public_id: refund.public_id.map(|id| id.to_string()),
            payment_id: refund.payment_id,
            payment_public_id: refund.payment_public_id.map(|id| id.to_string()),
            merchant_id: refund.merchant.as_str(),
            payer_id: refund.payer.as_str(),
            amount: refund.split.amount,
            fee_back: refund.split.fee_back,
            merchant_share: refund.split.merchant_share,
            reason: refund.reason.as_str(),
            memo: refund.memo.as_deref(),
            requester_kind: refund.requester.kind(),
            requester: Some(refund.requester.name()),
            reference: refund.reference.as_deref(),
            refund_status: refund.status.as_str(),
            refusal_reason: refund.refusal.map(RefundRefusal::as_str),
            approval_reason: refund.approval_reason.map(|reason| reason.as_str()),
            after_payout: refund.after_payout,
            ledger_entry_key: refund.ledger_entry_key.as_deref(),
            requested_at: instant(&refund.requested_at),
            concluded_at: refund.concluded_at.as_ref().map(instant),
            ledger_defect_at: refund.ledger_defect_at.as_ref().map(instant),
            order_id: refund.order_id.as_ref().map(OrderId::as_str),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefusedRefund<'a> {
    error: &'static str,
    message: &'static str,
    refund: RefundDetail<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundList<'a> {
    refunds: Vec<RefundDetail<'a>>,
    next_before: Option<i64>,
}

fn refusal_message(refusal: RefundRefusal) -> &'static str {
    match refusal {
        RefundRefusal::PaymentNotPaid => "Only a paid payment can be refunded.",
        RefundRefusal::PayoutStarted => {
            "The payout of the payment has started or is done, so it is not refunded."
        }
        RefundRefusal::RefundWindowExpired => {
            "The payment was paid longer ago than refunds are taken from a merchant."
        }
        RefundRefusal::RefundLimitReached => "The payment has as many refunds as it may have.",
        RefundRefusal::OverThePayment => {
            "Send an amount from 1 up to what is left to refund of the payment."
        }
        RefundRefusal::RefundableAmountChanged => {
            "What is left to refund of the payment is not the expectedRefundableAmount."
        }
        RefundRefusal::DebitNotInLedger
        | RefundRefusal::DebitForAnotherMerchant
        | RefundRefusal::DebitOfAnotherPayer
        | RefundRefusal::RefundedOtherwise
        | RefundRefusal::LedgerRefused => "The ledger refused the refund, so no money moved.",
        RefundRefusal::ClosedByStaff => "A staff member closed the refund, so no money moved.",
        RefundRefusal::RefundsDisabled => "Refunds of this merchant are switched off.",
        RefundRefusal::EvidenceRequired => {
            "A refund past the window or the count of refunds of a payment needs a reference to its evidence."
        }
        RefundRefusal::RefusedByApprover => {
            "An operator refused the refund that waited for approval, so no money moved."
        }
    }
}

fn refund_answer(refund: &Refund, viewer: Viewer) -> Response {
    match (refund.status, refund.refusal) {
        (RefundStatus::Refused, Some(refusal)) => (
            StatusCode::CONFLICT,
            Json(RefusedRefund {
                error: refusal.as_str(),
                message: refusal_message(refusal),
                refund: RefundDetail::seen_by(viewer)(refund),
            }),
        )
            .into_response(),
        _ => (
            StatusCode::CREATED,
            Json(RefundDetail::seen_by(viewer)(refund)),
        )
            .into_response(),
    }
}

fn staff_named(headers: &HeaderMap) -> Option<String> {
    staff::staff_named(headers).map(str::to_owned)
}

async fn refund_requester<S: PaymentUseCases>(
    web: &Web<S>,
    headers: &HeaderMap,
    path: &str,
    scope: KeyScope,
) -> Result<(Option<MembershipId>, Requester), Box<Response>> {
    if let Some(staff) = staff_named(headers) {
        return Ok((None, Requester::Staff(staff)));
    }
    if headers.contains_key(SITE_HEADER) {
        let member = headers
            .get(MEMBER_HEADER)
            .and_then(|member| member.to_str().ok())
            .and_then(MembershipId::parse)
            .filter(|member| may_act_for(headers, Some(member.as_str())).is_ok())
            .ok_or_else(|| Box::new(NotYourMembership.into_response()))?;
        let name = format!("member:{}", member.as_str());
        return Ok((Some(member), Requester::Member(name)));
    }
    let merchant = key_holder(web, headers, scope)
        .await
        .map_err(|not_taken| Box::new(not_taken.answer(path)))?;
    let prefix = presented_key(headers)
        .map(|key| key.prefix().to_owned())
        .unwrap_or_default();
    Ok((Some(merchant), Requester::MerchantKey(prefix)))
}

fn idempotency_key(headers: &HeaderMap) -> Option<String> {
    let mut sent = headers.get_all(IDEMPOTENCY_KEY_HEADER).iter();
    let (Some(only), None) = (sent.next(), sent.next()) else {
        return None;
    };
    let key = only.to_str().ok()?.trim();
    (!key.is_empty()
        && key.len() <= LONGEST_IDEMPOTENCY_KEY
        && key.chars().all(|c| c.is_ascii_graphic()))
    .then(|| key.to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundBody {
    #[serde(default)]
    amount: Option<Whole>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    memo: Option<String>,
    #[serde(default, rename = "expectedRefundableAmount")]
    expected_refundable: Option<Whole>,
    #[serde(default)]
    reference: Option<String>,
}

impl RefundBody {
    fn parse(
        self,
        payment_id: i64,
        idempotency_key: String,
        requester: Requester,
        amount_max: i64,
    ) -> Result<AskedRefund, Rejected> {
        let amount = self
            .amount
            .map(|amount| {
                amount.within(1, amount_max).ok_or_else(|| {
                    rejected(
                        "INVALID_AMOUNT",
                        format!("Send an amount that is a whole number from 1 to {amount_max}, or none to refund what is left."),
                    )
                })
            })
            .transpose()?;
        let expected_refundable = self
            .expected_refundable
            .map(|expected| {
                expected.within(0, amount_max).ok_or_else(|| {
                    rejected(
                        "INVALID_EXPECTED_REFUNDABLE_AMOUNT",
                        format!("Send the expectedRefundableAmount as a whole number from 0 to {amount_max}."),
                    )
                })
            })
            .transpose()?;
        let reason = self
            .reason
            .as_deref()
            .and_then(RefundReason::parse)
            .ok_or_else(|| {
                rejected(
                    "REFUND_REASON_UNKNOWN",
                    "Send the reason REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT or MERCHANT_REQUEST.",
                )
            })?;
        let memo = self
            .memo
            .map(|memo| memo.trim().to_owned())
            .filter(|memo| !memo.is_empty());
        if memo
            .as_ref()
            .is_some_and(|memo| memo.chars().count() > LONGEST_REFUND_MEMO)
        {
            return Err(rejected(
                "INVALID_MEMO",
                "Send a memo of at most 500 characters.",
            ));
        }
        let reference = self
            .reference
            .map(|reference| reference.trim().to_owned())
            .filter(|reference| !reference.is_empty());
        if reference
            .as_ref()
            .is_some_and(|reference| reference.chars().count() > LONGEST_REFUND_REFERENCE)
        {
            return Err(rejected(
                "INVALID_REFERENCE",
                "Send a reference of at most 200 characters.",
            ));
        }
        if matches!(requester, Requester::Staff(_)) && memo.is_none() {
            return Err(rejected(
                "REFUND_MEMO_REQUIRED",
                "A staff member sends the reason for the refund as its memo.",
            ));
        }
        Ok(AskedRefund {
            payment_id,
            idempotency_key,
            amount,
            reason,
            memo,
            expected_refundable,
            requester,
            reference,
        })
    }
}

async fn ask_refund<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payment_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (merchant, requester) =
        match refund_requester(&web, &headers, uri.path(), KeyScope::Refund).await {
            Ok(requester) => requester,
            Err(refused) => return *refused,
        };
    let Some(payment_id) = member_number(&payment_id) else {
        return PAYMENT_NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    let Some(key) = idempotency_key(&headers) else {
        return rejected(
            "IDEMPOTENCY_KEY_REQUIRED",
            "Send an Idempotency-Key header of 1 to 255 visible characters, the same for each try of one refund.",
        )
        .into_response();
    };
    let fields: RefundBody = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let body = fields;
    let asked = match body.parse(payment_id, key, requester, web.amount_max) {
        Ok(asked) => asked,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.ask_refund(asked, merchant).await {
        Ok(
            RefundAsked::Taken(refund)
            | RefundAsked::Refused(refund)
            | RefundAsked::Repeated(refund),
        ) => refund_answer(&refund, Viewer::of(&headers)),
        Ok(RefundAsked::KeyReused) => Answer {
            error: "IDEMPOTENCY_KEY_REUSED",
            message: "This Idempotency-Key was sent with another refund. Send a new key for a new refund.",
        }
        .answer(StatusCode::CONFLICT),
        Ok(RefundAsked::PaymentNotFound) => PAYMENT_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn refunds_of_payment<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(payment_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let (merchant, _) = match refund_requester(&web, &headers, uri.path(), KeyScope::Read).await {
        Ok(requester) => requester,
        Err(refused) => return *refused,
    };
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    let Some(payment_id) = member_number(&payment_id) else {
        return PAYMENT_NOT_FOUND.answer(StatusCode::NOT_FOUND);
    };
    match web
        .payments
        .refunds_of_payment(payment_id, merchant.as_ref(), page)
        .await
    {
        Ok(Some(Listed { items, next_before })) => Json(RefundList {
            refunds: items
                .iter()
                .map(RefundDetail::seen_by(Viewer::of(&headers)))
                .collect(),
            next_before,
        })
        .into_response(),
        Ok(None) => PAYMENT_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NegativeBalanceDetail {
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

async fn negative_balances<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
) -> Response {
    match web.payments.negative_balances().await {
        Ok(negative) => Json(NegativeBalanceList {
            merchants: negative.iter().map(NegativeBalanceDetail::from).collect(),
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn refunds_of_merchant<S: PaymentUseCases>(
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
    match web.payments.refunds_of_merchant(&merchant, page).await {
        Ok(Listed { items, next_before }) => Json(RefundList {
            refunds: items
                .iter()
                .map(RefundDetail::seen_by(Viewer::of(&headers)))
                .collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

fn refund_status_unknown() -> Rejected {
    rejected(
        "REFUND_STATUS_UNKNOWN",
        "Send the status REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED or NO_WALLET_TO_RECEIVE as a query parameter.",
    )
}

async fn refunds_in<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let asked = Asked(asked);
    let Some(status) = asked
        .one("status")
        .ok()
        .flatten()
        .and_then(RefundStatus::parse)
    else {
        return refund_status_unknown().into_response();
    };
    let page = match asked.page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.refunds_in(status, page).await {
        Ok(Listed { items, next_before }) => Json(RefundList {
            refunds: items.iter().map(RefundDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn ask_refund_again<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(refund_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_refund(
        &web,
        &refund_id,
        RefundStep::Action(StaffRefundAction::AskAgain),
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn close_refund<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(refund_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_refund(
        &web,
        &refund_id,
        RefundStep::Action(StaffRefundAction::Close),
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn approve_refund<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(refund_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_refund(
        &web,
        &refund_id,
        RefundStep::Decision(ApprovalDecision::Approve),
        &uri,
        &headers,
        &body,
    )
    .await
}

async fn refuse_refund<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(refund_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    act_on_refund(
        &web,
        &refund_id,
        RefundStep::Decision(ApprovalDecision::Refuse),
        &uri,
        &headers,
        &body,
    )
    .await
}

enum RefundStep {
    Action(StaffRefundAction),
    Decision(ApprovalDecision),
}

async fn act_on_refund<S: PaymentUseCases>(
    web: &Web<S>,
    refund_id: &str,
    step: RefundStep,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    let fields: ReasonSent = match read(headers, body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields, headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let not_waiting = Answer {
        error: "REFUND_NOT_WAITING",
        message: "No refund with this id waits for staff in a state that takes this action, so nothing changed.",
    };
    let Some(id) = member_number(refund_id) else {
        return not_waiting.answer(StatusCode::CONFLICT);
    };
    let acted = match step {
        RefundStep::Action(action) => web.payments.act_on_refund(id, action, reason).await,
        RefundStep::Decision(decision) => web.payments.decide_approval(id, decision, reason).await,
    };
    match acted {
        Ok(refund) => Json(RefundDetail::from(&refund)).into_response(),
        Err(RefundRefused::NotWaiting | RefundRefused::NotFound) => {
            not_waiting.answer(StatusCode::CONFLICT)
        }
        Err(RefundRefused::EvidenceRequired) => Answer {
            error: "REFUND_EVIDENCE_REQUIRED",
            message: "A refund to a payer without a wallet is acted on with a reference to its evidence.",
        }
        .answer(StatusCode::CONFLICT),
        Err(RefundRefused::ApproverIsRequester) => Answer {
            error: "REFUND_APPROVER_IS_REQUESTER",
            message: "Another operator approves a refund than the one who asked for it.",
        }
        .answer(StatusCode::CONFLICT),
        Err(RefundRefused::InTheLedger) => Answer {
            error: "REFUND_IN_THE_LEDGER",
            message: "The ledger recorded this refund, so it was not closed. Ask the ledger again to finish it, and do not refund the payer another way.",
        }
        .answer(StatusCode::CONFLICT),
        Err(RefundRefused::NotVoided) => Answer {
            error: "REFUND_NOT_VOIDED",
            message: "The ledger did not say that this refund is void, so it was not closed. Send the same request again.",
        }
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(RefundRefused::StoreFailed) => {
            default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundControlsDetail<'a> {
    merchant_id: &'a str,
    refunds_enabled: bool,
    daily_amount_limit: Option<i64>,
    daily_count_limit: Option<i32>,
}

impl<'a> RefundControlsDetail<'a> {
    fn of(merchant: &'a MembershipId, controls: RefundControls) -> Self {
        Self {
            merchant_id: merchant.as_str(),
            refunds_enabled: controls.refunds_enabled,
            daily_amount_limit: controls.daily_amount_limit,
            daily_count_limit: controls.daily_count_limit,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundControlChangeDetail<'a> {
    change_id: i64,
    merchant_id: &'a str,
    refunds_enabled_before: bool,
    refunds_enabled: bool,
    daily_amount_limit_before: Option<i64>,
    daily_amount_limit: Option<i64>,
    daily_count_limit_before: Option<i32>,
    daily_count_limit: Option<i32>,
    changed_by: &'static str,
    staff: &'a str,
    reason_code: &'static str,
    reason: &'a str,
    reference: Option<&'a str>,
    changed_at: String,
}

impl<'a> From<&'a RefundControlChange> for RefundControlChangeDetail<'a> {
    fn from(change: &'a RefundControlChange) -> Self {
        Self {
            change_id: change.id,
            merchant_id: change.merchant.as_str(),
            refunds_enabled_before: change.before.refunds_enabled,
            refunds_enabled: change.controls.refunds_enabled,
            daily_amount_limit_before: change.before.daily_amount_limit,
            daily_amount_limit: change.controls.daily_amount_limit,
            daily_count_limit_before: change.before.daily_count_limit,
            daily_count_limit: change.controls.daily_count_limit,
            changed_by: "STAFF",
            staff: &change.reason.staff,
            reason_code: change.reason.code.as_str(),
            reason: &change.reason.note,
            reference: change.reason.reference.as_deref(),
            changed_at: instant(&change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundControlChangeList<'a> {
    changes: Vec<RefundControlChangeDetail<'a>>,
    next_before: Option<i64>,
}

async fn refund_controls_of<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let merchant = match reader(&web, &headers, &merchant, uri.path()).await {
        Ok(merchant) => merchant,
        Err(refused) => return *refused,
    };
    match web.payments.refund_controls(&merchant).await {
        Ok(controls) => Json(RefundControlsDetail::of(&merchant, controls)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

fn asked_controls(fields: ControlsSent) -> Option<RefundControls> {
    let limit = |sent: Sent<Whole>, max: i64| -> Option<Option<i64>> {
        sent.read()
            .ok()?
            .map(|limit| limit.within(0, max))
            .map_or(Some(None), |limit| limit.map(Some))
    };
    Some(RefundControls {
        refunds_enabled: fields.refunds_enabled.read().ok()??,
        daily_amount_limit: limit(fields.daily_amount_limit, DAILY_AMOUNT_LIMIT_MAX)?,
        daily_count_limit: limit(fields.daily_count_limit, DAILY_COUNT_LIMIT_MAX)?
            .map(i32::try_from)
            .transpose()
            .ok()?,
    })
}

async fn change_refund_controls<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: ControlsSent = match read(&headers, &body) {
        Ok(fields) => fields,
        Err(refused) => return refused.answer(uri.path()),
    };
    let reason = match review_reason(&fields.reason, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let merchant = match merchant_id(&merchant) {
        Ok(merchant) => merchant,
        Err(rejection) => return rejection.into_response(),
    };
    let Some(controls) = asked_controls(fields) else {
        return rejected(
            "INVALID_REFUND_CONTROLS",
            format!(
                "Send refundsEnabled as true or false, dailyAmountLimit as null or a whole number from 0 to {DAILY_AMOUNT_LIMIT_MAX}, and dailyCountLimit as null or a whole number from 0 to {DAILY_COUNT_LIMIT_MAX}."
            ),
        )
        .into_response();
    };
    match web
        .payments
        .change_refund_controls(&merchant, controls, reason)
        .await
    {
        Ok(change) => Json(RefundControlsDetail::of(&merchant, change.controls)).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn refund_control_changes<S: PaymentUseCases>(
    State(web): State<Arc<Web<S>>>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    if staff_named(&headers).is_none() {
        return STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    }
    let merchant = match merchant_id(&merchant) {
        Ok(merchant) => merchant,
        Err(rejection) => return rejection.into_response(),
    };
    let page = match Asked(asked).page() {
        Ok(page) => page,
        Err(rejection) => return rejection.into_response(),
    };
    match web.payments.refund_control_changes(&merchant, page).await {
        Ok(Listed { items, next_before }) => Json(RefundControlChangeList {
            changes: items.iter().map(RefundControlChangeDetail::from).collect(),
            next_before,
        })
        .into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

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

fn read<T: DeserializeOwned>(headers: &HeaderMap, body: &[u8]) -> Result<T, BodyRefused> {
    body::read(headers, body).map_err(|refused| match refused {
        body::BodyRefused::NotJson => BodyRefused::NotJson,
        body::BodyRefused::Unreadable => BodyRefused::Unreadable,
    })
}

#[derive(Default, Deserialize)]
struct KeySent {
    #[serde(default)]
    scopes: Sent<Vec<String>>,
    #[serde(flatten)]
    reason: ReasonSent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemberSent {
    #[serde(default)]
    membership_id: Sent<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentSent {
    #[serde(default)]
    payment_id: Sent<String>,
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
struct MerchantSent {
    #[serde(default)]
    fee_rate_basis_points: Sent<Whole>,
    #[serde(default)]
    merchant_status: Sent<String>,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControlsSent {
    #[serde(default)]
    refunds_enabled: Sent<bool>,
    #[serde(default)]
    daily_amount_limit: Sent<Whole>,
    #[serde(default)]
    daily_count_limit: Sent<Whole>,
    #[serde(flatten)]
    reason: ReasonSent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentBody {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    request_membership_id: Option<String>,
    #[serde(default)]
    franchise_id: Option<String>,
    #[serde(default)]
    request_price: Option<Whole>,
}

impl PaymentBody {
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
            .and_then(|price| price.within(1, amount_max))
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionBody {
    #[serde(default)]
    order_id: Option<String>,
    #[serde(default)]
    amount: Option<Whole>,
    #[serde(default)]
    order_name: Option<String>,
    #[serde(default)]
    return_url: Option<String>,
}

impl SessionBody {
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
            .and_then(|amount| amount.within(1, amount_max))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(text: &str, min: i64, max: i64) -> Option<i64> {
        serde_json::from_str::<Whole>(text).ok()?.within(min, max)
    }

    #[test]
    fn takes_a_price_that_is_a_json_integer_within_the_limit() {
        assert_eq!(whole("1", 1, 10_000_000), Some(1));
        assert_eq!(whole("10000000", 1, 10_000_000), Some(10_000_000));
    }

    #[test]
    fn refuses_a_price_that_is_not_a_json_integer_within_the_limit() {
        for refused in [
            "-1000",
            "0",
            "0.0",
            "-0",
            "10000001",
            "1.5",
            "3000.00",
            "1e3",
            "9223372036854775808",
            "1e400",
            "\"1000\"",
            "true",
        ] {
            assert_eq!(whole(refused, 1, 10_000_000), None, "{refused}");
        }
    }

    #[test]
    fn takes_a_fee_rate_from_zero_to_one_thousand_basis_points() {
        for (text, expected) in [
            ("0", Some(0)),
            ("100", Some(100)),
            ("1000", Some(1000)),
            ("1001", None),
            ("10000", None),
            ("-1", None),
            ("99.5", None),
            ("1e3", None),
        ] {
            assert_eq!(whole(text, 0, FEE_RATE_MAX), expected, "{text}");
        }
    }
}
