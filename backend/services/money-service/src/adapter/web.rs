use jaypay_common::instant::text;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};
use time::OffsetDateTime;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    customer::{NotYourMembership, SITE_HEADER, may_act_for},
    error::default_error,
    jackson::{BodyRefused, Decimal, Fields, Unreadable, is_json},
    staff::{STAFF_NOT_NAMED, staff_named},
};
use serde::Serialize;

use crate::{
    AMOUNT_MAX,
    adapter::{
        bank_balance::{PgBalances, day_text},
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        persistence::PgMoney,
    },
    application::{
        BalanceActFailed, BankBalances, ChangeFailed, DEADLINE_SCHEDULED, LateWorkFailed,
        MESSAGE_CANCELLED, MoneyService, PayoutFailed, PayoutRequest, ReviewFailed, StoreFailed,
        VoidFailed,
    },
    domain::{
        BalanceDifference, BalanceDifferenceAction, BalanceDifferenceChange, Clearing, ComparedDay,
        DebitMismatch, LateDeadline, LateMessage, LateWork, MerchantLedger, MerchantLedgerPage,
        MerchantLedgers, Payee, Reason, ReasonCode, Reconciliation, Resolution, Review, TopUp,
        Wallet, WalletChange, WalletMismatch, well_formed_number, well_formed_request_id,
    },
};

pub type Money = MoneyService<PgMoney, MembershipService, BankingService, Flow>;

type Service = State<Arc<Money>>;

pub type Balances = BankBalances<PgBalances, BankingService>;

type BalanceService = State<Arc<Balances>>;

pub const BANK_BALANCE_PAGE: i64 = 50;
pub const LARGEST_BANK_BALANCE_PAGE: i64 = 200;

const LONGEST_REVIEW_REASON: usize = 1000;
const LONGEST_REVIEW_REFERENCE: usize = 200;
pub const MERCHANT_LEDGER_PAGE: i64 = 200;
pub const LARGEST_MERCHANT_LEDGER_PAGE: i64 = 1000;

pub fn routes(money: Arc<Money>) -> Router {
    Router::new()
        .route("/money/increase", post(increase))
        .route("/money/increase/void", post(void_increase))
        .route("/money/increase-eda", post(recharge))
        .route("/money/decrease", post(decrease))
        .route("/money/refund", post(refund))
        .route("/money/create-member-money", post(create_member_money))
        .route("/money/member-money", post(member_money))
        .route("/money/top-ups/{membershipId}", get(top_ups))
        .route("/money/reviews", get(reviews))
        .route("/money/late-work", get(late_work))
        .route(
            "/money/late-work/deadlines/{deadlineId}/run-again",
            post(run_deadline_again),
        )
        .route(
            "/money/late-work/messages/{messageId}/cancel",
            post(cancel_message),
        )
        .route("/money/reviews/{requestId}/ask-again", post(ask_again))
        .route("/money/reviews/{requestId}/resolve", post(resolve_review))
        .route("/ledger/payouts", post(record_payout))
        .route("/ledger/payouts/confirm", post(confirm_payout))
        .route("/ledger/transfers/confirm", post(confirm_transfer))
        .route("/ledger/reconciliation", get(reconcile))
        .route("/ledger/merchants", get(merchant_ledgers))
        .route(
            "/ledger/wallet-events/mismatches",
            get(wallet_event_mismatches),
        )
        .with_state(money)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Rejection {
    error: &'static str,
    message: String,
}

impl Rejection {
    fn new(error: &'static str, message: impl Into<String>) -> Self {
        Self {
            error,
            message: message.into(),
        }
    }
}

enum Refused {
    Rejected(Rejection),
    Conflict(Rejection),
    Forbidden(Rejection),
    NotFound(Rejection),
    Unavailable(Rejection),
    NotYours(NotYourMembership),
    Body(BodyRefused),
    Failed,
}

impl Refused {
    fn answer(self, path: &str) -> Response {
        match self {
            Self::Rejected(rejection) => (StatusCode::BAD_REQUEST, Json(rejection)).into_response(),
            Self::Conflict(rejection) => (StatusCode::CONFLICT, Json(rejection)).into_response(),
            Self::Forbidden(rejection) => (StatusCode::FORBIDDEN, Json(rejection)).into_response(),
            Self::NotFound(rejection) => (StatusCode::NOT_FOUND, Json(rejection)).into_response(),
            Self::Unavailable(rejection) => {
                (StatusCode::SERVICE_UNAVAILABLE, Json(rejection)).into_response()
            }
            Self::NotYours(refused) => refused.into_response(),
            Self::Body(BodyRefused::NotJson) => BodyRefused::NotJson.answer(path),
            Self::Body(BodyRefused::Unreadable) => (
                StatusCode::BAD_REQUEST,
                Json(Rejection::new(
                    "INVALID_REQUEST",
                    "Send a JSON body with requestId, targetMembershipId and amount.",
                )),
            )
                .into_response(),
            Self::Failed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
        }
    }
}

impl From<Rejection> for Refused {
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

impl From<NotYourMembership> for Refused {
    fn from(refused: NotYourMembership) -> Self {
        Self::NotYours(refused)
    }
}

impl From<BodyRefused> for Refused {
    fn from(refused: BodyRefused) -> Self {
        Self::Body(refused)
    }
}

impl From<Unreadable> for Refused {
    fn from(_: Unreadable) -> Self {
        Self::Body(BodyRefused::Unreadable)
    }
}

impl From<StoreFailed> for Refused {
    fn from(_: StoreFailed) -> Self {
        Self::Failed
    }
}

impl From<ChangeFailed> for Refused {
    fn from(failed: ChangeFailed) -> Self {
        match failed {
            ChangeFailed::RequestIdReused => Self::Conflict(Rejection::new(
                "REQUEST_ID_REUSED",
                "This requestId was already used for a different change.",
            )),
            ChangeFailed::NotRefundable => Self::Conflict(Rejection::new(
                "NOT_REFUNDABLE",
                "The refundedRequestId names no decrease that succeeded and is not refunded under another requestId, so nothing changed.",
            )),
            ChangeFailed::MembershipNotConfirmed => Self::Unavailable(Rejection::new(
                "MEMBERSHIP_NOT_CONFIRMED",
                "The member could not be checked, so nothing changed. Send the same request again.",
            )),
            ChangeFailed::AccountNotConfirmed => Self::Unavailable(Rejection::new(
                "REGISTERED_ACCOUNT_NOT_CONFIRMED",
                "The registered bank account could not be checked, so nothing changed. Send the same request again.",
            )),
            ChangeFailed::StoreFailed => Self::Failed,
        }
    }
}

impl From<VoidFailed> for Refused {
    fn from(failed: VoidFailed) -> Self {
        match failed {
            VoidFailed::RequestIdReused => Self::Conflict(Rejection::new(
                "REQUEST_ID_REUSED",
                "This requestId was already used for a different change.",
            )),
            VoidFailed::StoreFailed => Self::Failed,
        }
    }
}

impl From<ReviewFailed> for Refused {
    fn from(failed: ReviewFailed) -> Self {
        match failed {
            ReviewFailed::NotInReview => Self::Conflict(Rejection::new(
                "NOT_IN_REVIEW",
                "No top-up with this requestId waits for review, so nothing changed.",
            )),
            ReviewFailed::StoreFailed => Self::Failed,
        }
    }
}

impl From<LateWorkFailed> for Refused {
    fn from(failed: LateWorkFailed) -> Self {
        let (error, message) = match failed {
            LateWorkFailed::DeadlineNotFailed => (
                "DEADLINE_NOT_FAILED",
                "No deadline with this id is failed, so nothing changed.",
            ),
            LateWorkFailed::DeadlineNamesNoTopUp => (
                "DEADLINE_NAMES_NO_TOP_UP",
                "This deadline names no top-up, so another run would fail the same way. Nothing changed.",
            ),
            LateWorkFailed::MessageNotWaiting => (
                "MESSAGE_NOT_WAITING",
                "No message with this id waits to be sent, so nothing changed.",
            ),
            LateWorkFailed::MessageBeingSent => (
                "MESSAGE_BEING_SENT",
                "A sender has this message right now, so it was not cancelled. Send the request again in a minute.",
            ),
            LateWorkFailed::MessageIsNoCall => (
                "MESSAGE_IS_NO_CALL",
                "Only a call of a top-up to membership-service or banking-service is cancelled, because the deadline of the top-up finishes its work. Nothing else would tell what this message tells, so nothing changed.",
            ),
            LateWorkFailed::TopUpHasNoDeadline => (
                "TOP_UP_HAS_NO_DEADLINE",
                "The top-up of this message runs and has no deadline, so nothing would end it once the call is cancelled. Nothing changed.",
            ),
            LateWorkFailed::StoreFailed => return Self::Failed,
        };
        Self::Conflict(Rejection::new(error, message))
    }
}

impl From<PayoutFailed> for Refused {
    fn from(failed: PayoutFailed) -> Self {
        match failed {
            PayoutFailed::RecordedOtherwise => Self::Conflict(Rejection::new(
                "PAYOUT_RECORDED_OTHERWISE",
                "The payout of this paymentId was already recorded for another merchant or amount.",
            )),
            PayoutFailed::DebitMismatch(DebitMismatch::NotInLedger) => {
                Self::Conflict(Rejection::new(
                    "PAYMENT_DEBIT_NOT_IN_LEDGER",
                    "The ledger holds no debit of a payment under this debitRequestId, so the payout was not recorded.",
                ))
            }
            PayoutFailed::DebitMismatch(DebitMismatch::ForAnotherMerchant) => {
                Self::Conflict(Rejection::new(
                    "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
                    "The debit under this debitRequestId paid another merchant, so the payout was not recorded.",
                ))
            }
            PayoutFailed::DebitMismatch(DebitMismatch::OfAnotherAmount) => {
                Self::Conflict(Rejection::new(
                    "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
                    "The debit under this debitRequestId owes the merchant another amount, so the payout was not recorded.",
                ))
            }
            PayoutFailed::DebitMismatch(DebitMismatch::OfAnotherFee) => {
                Self::Conflict(Rejection::new(
                    "PAYMENT_DEBIT_OF_ANOTHER_FEE",
                    "The debit under this debitRequestId took another fee, so the payout was not recorded.",
                ))
            }
            PayoutFailed::NotRecorded => Self::Conflict(Rejection::new(
                "PAYOUT_NOT_RECORDED",
                "The payout of this paymentId was not recorded, so nothing was confirmed. Record it first.",
            )),
            PayoutFailed::StoreFailed => Self::Failed,
        }
    }
}

fn answered<T: Serialize>(path: &str, answer: Result<T, Refused>) -> Response {
    match answer {
        Ok(body) => Json(body).into_response(),
        Err(refused) => refused.answer(path),
    }
}

fn request_id(value: Option<String>) -> Result<String, Rejection> {
    value
        .filter(|value| well_formed_request_id(value))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_REQUEST_ID",
                "Send a requestId of 1 to 64 letters, digits, '-' or '_'.",
            )
        })
}

fn member_number(value: Option<String>, field: &str) -> Result<String, Rejection> {
    value
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_MEMBERSHIP_ID",
                format!("Send the {field} as a member number."),
            )
        })
}

fn payment_id(value: Option<String>) -> Result<String, Rejection> {
    value
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_PAYMENT_ID",
                "Send the paymentId as a payment number.",
            )
        })
}

fn amount(value: Option<Decimal>) -> Result<i64, Rejection> {
    value
        .and_then(|value| value.whole_number_up_to(AMOUNT_MAX.unsigned_abs()))
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_AMOUNT",
                format!("Send an amount that is a whole number from 1 to {AMOUNT_MAX}."),
            )
        })
}

fn payout_fee(value: Option<Decimal>) -> Result<Option<i64>, Rejection> {
    value
        .map(|fee| {
            fee.whole_number_from_zero_up_to(AMOUNT_MAX.unsigned_abs())
                .and_then(|fee| i64::try_from(fee).ok())
                .ok_or_else(|| {
                    Rejection::new(
                        "INVALID_FEE",
                        format!(
                            "Send a fee that is a whole number from 0 to {AMOUNT_MAX}, or no fee."
                        ),
                    )
                })
        })
        .transpose()
}

struct ChangeBody {
    request_id: Option<String>,
    target_membership_id: Option<String>,
    amount: Option<Decimal>,
    merchant_id: Option<String>,
    fee: Option<Decimal>,
    bank_transfer: bool,
}

impl ChangeBody {
    fn read(headers: &HeaderMap, body: &[u8]) -> Result<Self, Refused> {
        let fields = Fields::json(headers, body)?;
        Ok(Self {
            request_id: fields.text("requestId")?,
            target_membership_id: fields.text("targetMembershipId")?,
            amount: fields.decimal("amount")?,
            merchant_id: fields.text("merchantId")?,
            fee: fields.decimal("fee")?,
            bank_transfer: fields.flag("bankTransfer")?,
        })
    }

    fn command(&self) -> Result<ChangeCommand, Rejection> {
        Ok(ChangeCommand {
            request_id: request_id(self.request_id.clone())?,
            membership_id: member_number(self.target_membership_id.clone(), "targetMembershipId")?,
            amount: amount(self.amount.clone())?,
        })
    }

    fn payee(&self, command: &ChangeCommand) -> Result<Option<Payee>, Rejection> {
        let Some(merchant_id) = self.merchant_id.clone() else {
            return Ok(None);
        };
        let merchant_id = member_number(Some(merchant_id), "merchantId")?;
        let fee = self
            .fee
            .as_ref()
            .and_then(|fee| fee.whole_number_from_zero_up_to(command.amount.unsigned_abs()))
            .and_then(|fee| i64::try_from(fee).ok())
            .ok_or_else(|| {
                Rejection::new(
                    "INVALID_FEE",
                    "Send a fee that is a whole number from 0 to the amount.",
                )
            })?;
        Ok(Some(Payee { merchant_id, fee }))
    }
}

struct ChangeCommand {
    request_id: String,
    membership_id: String,
    amount: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeDetail {
    money_changing_request_id: String,
    money_changing_type: u8,
    money_changing_result_status: u8,
    amount: i64,
}

impl From<WalletChange> for ChangeDetail {
    fn from(change: WalletChange) -> Self {
        Self {
            money_changing_request_id: change.request_id,
            money_changing_type: change.change_type.code(),
            money_changing_result_status: change.status.code(),
            amount: change.amount,
        }
    }
}

async fn increase(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        let body = ChangeBody::read(&headers, &body)?;
        may_act_for(&headers, body.target_membership_id.as_deref())?;
        let command = body.command()?;
        let change = money
            .increase(&command.request_id, &command.membership_id, command.amount)
            .await?;
        Ok(ChangeDetail::from(change))
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidDetail {
    request_id: String,
    outcome: &'static str,
}

async fn void_increase(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let body = ChangeBody::read(&headers, &body)?;
        let command = body.command()?;
        let voiding = money
            .void_increase(&command.request_id, &command.membership_id, command.amount)
            .await?;
        Ok(VoidDetail {
            request_id: command.request_id,
            outcome: voiding.name(),
        })
    };
    answered(uri.path(), answer.await)
}

async fn recharge(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        let body = ChangeBody::read(&headers, &body)?;
        may_act_for(&headers, body.target_membership_id.as_deref())?;
        let command = body.command()?;
        let change = money
            .recharge(&command.request_id, &command.membership_id, command.amount)
            .await?;
        Ok(ChangeDetail::from(change))
    };
    answered(uri.path(), answer.await)
}

async fn decrease(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        let body = ChangeBody::read(&headers, &body)?;
        let command = body.command()?;
        let (request_id, membership_id, amount) =
            (&command.request_id, &command.membership_id, command.amount);
        let change = match body.payee(&command)? {
            Some(payee) => {
                money
                    .pay_merchant(request_id, membership_id, amount, &payee)
                    .await?
            }
            None if body.bank_transfer => {
                money
                    .transfer_to_bank_account(request_id, membership_id, amount)
                    .await?
            }
            None => money.decrease(request_id, membership_id, amount).await?,
        };
        Ok(ChangeDetail::from(change))
    };
    answered(uri.path(), answer.await)
}

async fn refund(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        let fields = Fields::json(&headers, &body)?;
        let (requested, refunded) = (fields.text("requestId")?, fields.text("refundedRequestId")?);
        let request_id = request_id(requested)?;
        let refunded_request_id = self::request_id(refunded)?;
        let change = money.refund(&request_id, &refunded_request_id).await?;
        Ok(ChangeDetail::from(change))
    };
    answered(uri.path(), answer.await)
}

async fn create_member_money(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let membership_id = match serde_json::from_slice::<String>(&body) {
            Ok(membership_id) if is_json(&headers) => membership_id,
            _ => Fields::json(&headers, &body)?
                .text("membershipId")?
                .ok_or(Refused::Failed)?,
        };
        money.create_member_money(&membership_id).await?;
        Ok::<_, Refused>(())
    };
    match answer.await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

fn may_act_for_all(
    headers: &HeaderMap,
    membership_ids: Option<&[Option<String>]>,
) -> Result<(), NotYourMembership> {
    if !headers.contains_key(SITE_HEADER) {
        return Ok(());
    }
    match membership_ids {
        Some(membership_ids) if !membership_ids.is_empty() => membership_ids
            .iter()
            .try_for_each(|membership_id| may_act_for(headers, membership_id.as_deref())),
        _ => Err(NotYourMembership),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberMoney {
    member_money_id: String,
    membership_id: String,
    balance: i64,
}

impl From<Wallet> for MemberMoney {
    fn from(wallet: Wallet) -> Self {
        Self {
            member_money_id: wallet.member_money_id.to_string(),
            membership_id: wallet.membership_id.to_string(),
            balance: wallet.balance,
        }
    }
}

async fn member_money(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let fields = Fields::json(&headers, &body)?;
        let membership_ids = fields.texts("targetMembershipIds")?;
        may_act_for_all(&headers, membership_ids.as_deref())?;
        let membership_ids = membership_ids
            .ok_or(Refused::Failed)?
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(Refused::Failed)?;
        let wallets = money.member_money(&membership_ids).await?;
        Ok(wallets
            .into_iter()
            .map(MemberMoney::from)
            .collect::<Vec<_>>())
    };
    answered(uri.path(), answer.await)
}

fn instant(at: SystemTime) -> String {
    text(OffsetDateTime::from(at))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpDetail {
    request_id: String,
    amount: i64,
    status: &'static str,
    requested_at: String,
}

impl From<TopUp> for TopUpDetail {
    fn from(top_up: TopUp) -> Self {
        Self {
            request_id: top_up.request_id,
            amount: top_up.amount,
            status: top_up.status.name(),
            requested_at: instant(top_up.requested_at),
        }
    }
}

async fn top_ups(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(membership_id): Path<String>,
) -> Response {
    let answer = async {
        may_act_for(&headers, Some(&membership_id))?;
        let membership_id = member_number(Some(membership_id), "membershipId")?;
        let top_ups = money.top_ups(&membership_id).await?;
        Ok(top_ups
            .into_iter()
            .map(TopUpDetail::from)
            .collect::<Vec<_>>())
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDetail {
    request_id: String,
    membership_id: String,
    amount: i64,
    state: &'static str,
    review_needed_at: String,
    age_seconds: u64,
    attempts: i32,
    last_error: Option<String>,
    deadline_id: Option<String>,
}

impl From<Review> for ReviewDetail {
    fn from(review: Review) -> Self {
        Self {
            request_id: review.request_id,
            membership_id: review.membership_id,
            amount: review.amount,
            state: review.state.name(),
            review_needed_at: instant(review.review_needed_at),
            age_seconds: review
                .review_needed_at
                .elapsed()
                .unwrap_or_default()
                .as_secs(),
            attempts: review.attempts,
            last_error: review.last_error,
            deadline_id: review.deadline_id,
        }
    }
}

async fn reviews(State(money): Service, uri: Uri) -> Response {
    let answer = async {
        Ok(money
            .reviews()
            .await?
            .into_iter()
            .map(ReviewDetail::from)
            .collect::<Vec<_>>())
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LateDeadlineDetail {
    deadline_id: String,
    request_id: Option<String>,
    kind: String,
    attempts: u32,
    last_error: Option<String>,
    due_at: String,
    age_seconds: u64,
    failed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LateMessageDetail {
    message_id: String,
    request_id: Option<String>,
    kind: String,
    attempts: u32,
    last_error: Option<String>,
    published_at: String,
    age_seconds: u64,
}

#[derive(Serialize)]
struct LateWorkDetail {
    deadlines: Vec<LateDeadlineDetail>,
    messages: Vec<LateMessageDetail>,
}

fn ago(age: Duration) -> String {
    let now = SystemTime::now();
    instant(now.checked_sub(age).unwrap_or(now))
}

impl From<LateDeadline> for LateDeadlineDetail {
    fn from(deadline: LateDeadline) -> Self {
        Self {
            deadline_id: deadline.deadline_id,
            request_id: deadline.request_id,
            kind: deadline.kind,
            attempts: deadline.attempts,
            last_error: deadline.last_error,
            due_at: ago(deadline.late),
            age_seconds: deadline.late.as_secs(),
            failed: deadline.failed,
        }
    }
}

impl From<LateMessage> for LateMessageDetail {
    fn from(message: LateMessage) -> Self {
        Self {
            message_id: message.message_id,
            request_id: message.request_id,
            kind: message.kind,
            attempts: message.attempts,
            last_error: message.last_error,
            published_at: ago(message.waited),
            age_seconds: message.waited.as_secs(),
        }
    }
}

impl From<LateWork> for LateWorkDetail {
    fn from(work: LateWork) -> Self {
        Self {
            deadlines: work.deadlines.into_iter().map(Into::into).collect(),
            messages: work.messages.into_iter().map(Into::into).collect(),
        }
    }
}

async fn late_work(State(money): Service, uri: Uri) -> Response {
    let answer = async { Ok(LateWorkDetail::from(money.late_work().await?)) };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewActed {
    request_id: String,
    outcome: &'static str,
}

struct Acting {
    reason: Reason,
    fields: Fields,
}

fn acting(headers: &HeaderMap, body: &Bytes) -> Result<Acting, Refused> {
    let fields = Fields::json(headers, body)?;
    let trimmed = |field: &str, longest: usize| {
        Ok::<_, Refused>(
            fields
                .text(field)?
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty() && value.chars().count() <= longest),
        )
    };
    let note = trimmed("reason", LONGEST_REVIEW_REASON)?.ok_or_else(|| {
        Rejection::new(
            "REVIEW_REASON_REQUIRED",
            "Send the reason for this action, 1 to 1000 characters.",
        )
    })?;
    let code = trimmed("reasonCode", 64)?
        .as_deref()
        .and_then(ReasonCode::named)
        .ok_or_else(|| {
            Rejection::new(
                "REVIEW_REASON_CODE_UNKNOWN",
                "Send the reasonCode SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST or OTHER.",
            )
        })?;
    let reference = trimmed("reference", LONGEST_REVIEW_REFERENCE)?;
    let staff = staff_named(headers)
        .ok_or_else(|| {
            Refused::Forbidden(Rejection::new(
                STAFF_NOT_NAMED.error,
                STAFF_NOT_NAMED.message,
            ))
        })?
        .to_owned();
    Ok(Acting {
        reason: Reason {
            code,
            note,
            reference,
            staff,
        },
        fields,
    })
}

async fn ask_again(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let asked = money.ask_again(&request_id, &acting.reason).await?;
        Ok(ReviewActed {
            request_id,
            outcome: asked.name(),
        })
    };
    answered(uri.path(), answer.await)
}

async fn resolve_review(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let resolution = acting
            .fields
            .text("outcome")?
            .as_deref()
            .and_then(Resolution::named)
            .ok_or_else(|| {
                Rejection::new(
                    "REVIEW_OUTCOME_UNKNOWN",
                    "Send the outcome REFUNDED, when the bank refunded the charge or never made it, or CHARGED, when the bank kept it.",
                )
            })?;
        money
            .resolve_review(&request_id, resolution, &acting.reason)
            .await?;
        Ok(ReviewActed {
            request_id,
            outcome: resolution.name(),
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeadlineRunsAgain {
    deadline_id: String,
    request_id: String,
    outcome: &'static str,
}

async fn run_deadline_again(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(deadline_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let request_id = money
            .run_deadline_again(&deadline_id, &acting.reason)
            .await?;
        Ok(DeadlineRunsAgain {
            deadline_id,
            request_id,
            outcome: DEADLINE_SCHEDULED,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MessageCancelled {
    message_id: String,
    request_id: String,
    outcome: &'static str,
}

async fn cancel_message(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let request_id = money.cancel_message(&message_id, &acting.reason).await?;
        Ok(MessageCancelled {
            message_id,
            request_id,
            outcome: MESSAGE_CANCELLED,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutDetail {
    payment_id: String,
    merchant_id: String,
    amount: i64,
}

async fn record_payout(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let fields = Fields::json(&headers, &body)?;
        let (payment, debit, merchant, sent, fee) = (
            fields.text("paymentId")?,
            fields.text("debitRequestId")?,
            fields.text("merchantId")?,
            fields.decimal("amount")?,
            fields.decimal("fee")?,
        );
        let asked = PayoutRequest {
            payment_id: payment_id(payment)?,
            debit_request_id: request_id(debit)?,
            merchant_id: member_number(merchant, "merchantId")?,
            amount: amount(sent)?,
            fee: payout_fee(fee)?,
        };
        money.record_payout(&asked).await?;
        let PayoutRequest {
            payment_id,
            merchant_id,
            amount,
            ..
        } = asked;
        Ok(PayoutDetail {
            payment_id,
            merchant_id,
            amount,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutConfirmation {
    payment_id: Option<String>,
}

async fn confirm_payout(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let fields = Fields::json(&headers, &body)?;
        let sent = fields.text("paymentId")?;
        money.confirm_payout(&payment_id(sent.clone())?).await?;
        Ok(PayoutConfirmation { payment_id: sent })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferConfirmation {
    request_id: Option<String>,
}

async fn confirm_transfer(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let fields = Fields::json(&headers, &body)?;
        let sent = fields.text("requestId")?;
        money.confirm_transfer(&request_id(sent.clone())?).await?;
        Ok(TransferConfirmation { request_id: sent })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClearingDetail {
    balance: i64,
    items: i64,
    oldest_item_age_seconds: Option<i64>,
}

impl From<Clearing> for ClearingDetail {
    fn from(clearing: Clearing) -> Self {
        Self {
            balance: clearing.balance,
            items: clearing.items,
            oldest_item_age_seconds: clearing.oldest_item_age_seconds,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MismatchDetail {
    membership_id: String,
    wallet_balance: i64,
    ledger_balance: i64,
}

impl From<WalletMismatch> for MismatchDetail {
    fn from(mismatch: WalletMismatch) -> Self {
        Self {
            membership_id: mismatch.membership_id,
            wallet_balance: mismatch.wallet_balance,
            ledger_balance: mismatch.ledger_balance,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconciliationDetail {
    bank: i64,
    wallets: i64,
    merchant_payables: i64,
    fee_revenue: i64,
    direct_top_up_clearing: ClearingDetail,
    bank_transfer_clearing: ClearingDetail,
    wallet_balances: i64,
    difference: i64,
    unbalanced_entries: i64,
    mismatched_wallet_count: i64,
    mismatched_wallets: Vec<MismatchDetail>,
    recharge_suspense: ClearingDetail,
}

impl From<Reconciliation> for ReconciliationDetail {
    fn from(reconciliation: Reconciliation) -> Self {
        Self {
            bank: reconciliation.bank,
            wallets: reconciliation.wallets,
            merchant_payables: reconciliation.merchant_payables,
            fee_revenue: reconciliation.fee_revenue,
            direct_top_up_clearing: reconciliation.direct_top_up_clearing.into(),
            bank_transfer_clearing: reconciliation.bank_transfer_clearing.into(),
            recharge_suspense: reconciliation.recharge_suspense.into(),
            wallet_balances: reconciliation.wallet_balances,
            difference: reconciliation.difference,
            unbalanced_entries: reconciliation.unbalanced_entries,
            mismatched_wallet_count: reconciliation.mismatched_wallet_count,
            mismatched_wallets: reconciliation
                .mismatched_wallets
                .into_iter()
                .map(MismatchDetail::from)
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WalletEventMismatches {
    mismatched_wallet_count: i64,
}

async fn wallet_event_mismatches(State(money): Service, uri: Uri) -> Response {
    let answer = async {
        Ok(WalletEventMismatches {
            mismatched_wallet_count: money.wallets_not_matching_events().await?,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantLedgerDetail {
    merchant_id: String,
    payables: i64,
    open_payouts: i64,
    confirmed_payouts: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantLedgersDetail {
    fee_revenue: i64,
    merchants: Vec<MerchantLedgerDetail>,
    next_after: Option<String>,
}

impl From<MerchantLedgers> for MerchantLedgersDetail {
    fn from(ledgers: MerchantLedgers) -> Self {
        Self {
            fee_revenue: ledgers.fee_revenue,
            merchants: ledgers
                .merchants
                .into_iter()
                .map(
                    |MerchantLedger {
                         merchant_id,
                         payables,
                         open_payouts,
                         confirmed_payouts,
                     }| MerchantLedgerDetail {
                        merchant_id,
                        payables,
                        open_payouts,
                        confirmed_payouts,
                    },
                )
                .collect(),
            next_after: ledgers.next_after,
        }
    }
}

fn merchant_ledger_page(asked: &[(String, String)]) -> Result<MerchantLedgerPage, Rejection> {
    let one = |name: &str| -> Result<Option<&str>, ()> {
        let mut values = asked
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str());
        match (values.next(), values.next()) {
            (value, None) => Ok(value),
            _ => Err(()),
        }
    };
    let invalid_up_to = || {
        Rejection::new(
            "INVALID_PAYMENT_ID",
            "Send upTo as the number of the last payment to count, or leave it out.",
        )
    };
    let up_to = match one("upTo") {
        Ok(None) => None,
        Ok(Some(text)) if well_formed_number(text) => {
            Some(text.parse::<i64>().map_err(|_| invalid_up_to())?)
        }
        _ => return Err(invalid_up_to()),
    };
    let page = || {
        Rejection::new(
            "INVALID_PAGE",
            format!(
                "Send size as a whole number from 1 to {LARGEST_MERCHANT_LEDGER_PAGE} and after as the nextAfter of the page before."
            ),
        )
    };
    let after = one("after")
        .map_err(|_| page())?
        .map(|text| {
            if well_formed_number(text) {
                Ok(text.to_owned())
            } else {
                Err(page())
            }
        })
        .transpose()?;
    let size = match one("size").map_err(|_| page())? {
        None => MERCHANT_LEDGER_PAGE,
        Some(text) => text
            .parse::<i64>()
            .ok()
            .filter(|size| (1..=LARGEST_MERCHANT_LEDGER_PAGE).contains(size))
            .ok_or_else(page)?,
    };
    Ok(MerchantLedgerPage { up_to, after, size })
}

async fn merchant_ledgers(
    State(money): Service,
    uri: Uri,
    Query(asked): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = merchant_ledger_page(&asked)?;
        let ledgers = money.merchant_ledgers(&page).await?;
        Ok(MerchantLedgersDetail::from(ledgers))
    };
    answered(uri.path(), answer.await)
}

async fn reconcile(State(money): Service, uri: Uri) -> Response {
    let answer = async {
        let reconciliation = money.reconcile().await?;
        Ok(ReconciliationDetail::from(reconciliation))
    };
    answered(uri.path(), answer.await)
}

pub fn bank_balance_routes(balances: Arc<Balances>) -> Router {
    Router::new()
        .route("/ledger/bank-balance/comparisons", get(balance_comparisons))
        .route("/ledger/bank-balance/differences", get(balance_differences))
        .route(
            "/ledger/bank-balance/differences/{differenceId}/changes",
            get(balance_difference_changes),
        )
        .route(
            "/ledger/bank-balance/differences/{differenceId}/investigate",
            post(investigate_balance_difference),
        )
        .route(
            "/ledger/bank-balance/differences/{differenceId}/resolve",
            post(resolve_balance_difference),
        )
        .with_state(balances)
}

impl From<BalanceActFailed> for Refused {
    fn from(failed: BalanceActFailed) -> Self {
        match failed {
            BalanceActFailed::NotFound => Self::NotFound(Rejection::new(
                "DIFFERENCE_NOT_FOUND",
                "No bank balance difference has this id.",
            )),
            BalanceActFailed::StateConflict => Self::Conflict(Rejection::new(
                "DIFFERENCE_STATE_CONFLICT",
                "The difference is not in a state that allows this action, so nothing changed.",
            )),
            BalanceActFailed::EvidenceRequired => Self::Rejected(Rejection::new(
                "EVIDENCE_REQUIRED",
                "Send the reference of the evidence that resolves the difference, 1 to 200 characters.",
            )),
            BalanceActFailed::StoreFailed => Self::Failed,
        }
    }
}

struct BalancePage {
    before: Option<i64>,
    size: i64,
}

fn single<'a>(pairs: &'a [(String, String)], key: &str) -> Result<Option<&'a str>, ()> {
    let mut sent = pairs.iter().filter(|(name, _)| name == key);
    let first = sent.next().map(|(_, value)| value.as_str());
    if sent.next().is_some() {
        return Err(());
    }
    Ok(first)
}

fn balance_page(pairs: &[(String, String)]) -> Result<BalancePage, Rejection> {
    let refused = || {
        Rejection::new(
            "INVALID_PAGE",
            format!(
                "Send size once, as a whole number from 1 to {LARGEST_BANK_BALANCE_PAGE}, and before once, as the nextBefore of the page before."
            ),
        )
    };
    let before = match single(pairs, "before").map_err(|()| refused())? {
        None => None,
        Some(sent) => Some(
            sent.parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(refused)?,
        ),
    };
    let size = match single(pairs, "size").map_err(|()| refused())? {
        None => BANK_BALANCE_PAGE,
        Some(sent) => sent
            .parse::<i64>()
            .ok()
            .filter(|size| (1..=LARGEST_BANK_BALANCE_PAGE).contains(size))
            .ok_or_else(refused)?,
    };
    Ok(BalancePage { before, size })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed<T> {
    items: Vec<T>,
    next_before: Option<i64>,
}

fn listed<R, T>(
    rows: Vec<R>,
    page: &BalancePage,
    id: fn(&R) -> i64,
    view: fn(R) -> T,
) -> Listed<T> {
    let next_before = (rows.len() as i64 == page.size)
        .then(|| rows.last().map(id))
        .flatten();
    Listed {
        items: rows.into_iter().map(view).collect(),
        next_before,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparisonView {
    comparison_id: i64,
    day: String,
    outcome: &'static str,
    attempts: i32,
    cut_off: Option<String>,
    ledger_balance: Option<i64>,
    bank_balance: Option<i64>,
    opening_balances: Option<i64>,
    statement_differences: Option<i64>,
    booked_after_the_cut_off: Option<i64>,
    payouts_in_flight: Option<i64>,
    remittances_in_flight: Option<i64>,
    top_ups_in_flight: Option<i64>,
    unexplained: Option<i64>,
    first_tried_at: String,
    last_tried_at: String,
    compared_at: Option<String>,
}

impl From<ComparedDay> for ComparisonView {
    fn from(compared: ComparedDay) -> Self {
        let figures = compared.figures;
        Self {
            comparison_id: compared.comparison_id,
            day: day_text(compared.day),
            outcome: compared.outcome.name(),
            attempts: compared.attempts,
            cut_off: compared.cut_off.map(text),
            ledger_balance: figures.map(|f| f.ledger_balance),
            bank_balance: figures.map(|f| f.bank_balance),
            opening_balances: figures.map(|f| f.opening_balances),
            statement_differences: figures.map(|f| f.statement_differences),
            booked_after_the_cut_off: figures.map(|f| f.booked_after_the_cut_off),
            payouts_in_flight: figures.map(|f| f.payouts_in_flight),
            remittances_in_flight: figures.map(|f| f.remittances_in_flight),
            top_ups_in_flight: figures.map(|f| f.top_ups_in_flight),
            unexplained: figures.map(|f| f.unexplained),
            first_tried_at: text(compared.first_tried_at),
            last_tried_at: text(compared.last_tried_at),
            compared_at: compared.compared_at.map(text),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BalanceDifferenceView {
    difference_id: i64,
    day: String,
    amount: i64,
    state: &'static str,
    resolution: Option<String>,
    closed_by_day: Option<String>,
    found_at: String,
    resolved_at: Option<String>,
}

impl From<BalanceDifference> for BalanceDifferenceView {
    fn from(difference: BalanceDifference) -> Self {
        Self {
            difference_id: difference.difference_id,
            day: day_text(difference.day),
            amount: difference.amount,
            state: difference.state.name(),
            resolution: difference.resolution,
            closed_by_day: difference.closed_by_day.map(day_text),
            found_at: text(difference.found_at),
            resolved_at: difference.resolved_at.map(text),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BalanceChangeView {
    change_id: i64,
    action: String,
    state_before: Option<String>,
    state_after: String,
    changed_by: String,
    staff: Option<String>,
    service: Option<String>,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    changed_at: String,
}

impl From<BalanceDifferenceChange> for BalanceChangeView {
    fn from(change: BalanceDifferenceChange) -> Self {
        Self {
            change_id: change.change_id,
            action: change.action,
            state_before: change.state_before,
            state_after: change.state_after,
            changed_by: change.changed_by,
            staff: change.staff,
            service: change.service,
            reason_code: change.reason_code,
            reason: change.reason,
            reference: change.reference,
            changed_at: text(change.changed_at),
        }
    }
}

async fn balance_comparisons(
    State(balances): BalanceService,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = balance_page(&pairs)?;
        let rows = balances.comparisons(page.before, page.size).await?;
        Ok(listed(
            rows,
            &page,
            |row| row.comparison_id,
            ComparisonView::from,
        ))
    };
    answered(uri.path(), answer.await)
}

async fn balance_differences(
    State(balances): BalanceService,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = balance_page(&pairs)?;
        let unresolved_only = match single(&pairs, "state") {
            Ok(None | Some("unresolved")) => true,
            Ok(Some("all")) => false,
            _ => {
                return Err(Refused::from(Rejection::new(
                    "INVALID_STATE",
                    "Send state once, as unresolved or all.",
                )));
            }
        };
        let rows = balances
            .differences(unresolved_only, page.before, page.size)
            .await?;
        Ok(listed(
            rows,
            &page,
            |row| row.difference_id,
            BalanceDifferenceView::from,
        ))
    };
    answered(uri.path(), answer.await)
}

fn difference_id(sent: &str) -> Result<i64, Refused> {
    sent.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| {
            Refused::NotFound(Rejection::new(
                "DIFFERENCE_NOT_FOUND",
                "No bank balance difference has this id.",
            ))
        })
}

async fn balance_difference_changes(
    State(balances): BalanceService,
    uri: Uri,
    Path(sent): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let id = difference_id(&sent)?;
        let page = balance_page(&pairs)?;
        let rows = balances
            .difference_changes(id, page.before, page.size)
            .await?
            .ok_or(BalanceActFailed::NotFound)?;
        Ok(listed(
            rows,
            &page,
            |row| row.change_id,
            BalanceChangeView::from,
        ))
    };
    answered(uri.path(), answer.await)
}

async fn act_on_balance_difference(
    balances: &Balances,
    headers: &HeaderMap,
    sent: &str,
    body: &Bytes,
    action: BalanceDifferenceAction,
) -> Result<BalanceDifferenceView, Refused> {
    let id = difference_id(sent)?;
    let acting = acting(headers, body)?;
    Ok(balances.act(id, action, &acting.reason).await?.into())
}

async fn investigate_balance_difference(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    let answer = act_on_balance_difference(
        &balances,
        &headers,
        &sent,
        &body,
        BalanceDifferenceAction::Investigate,
    );
    answered(uri.path(), answer.await)
}

async fn resolve_balance_difference(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    let answer = act_on_balance_difference(
        &balances,
        &headers,
        &sent,
        &body,
        BalanceDifferenceAction::Resolve,
    );
    answered(uri.path(), answer.await)
}
