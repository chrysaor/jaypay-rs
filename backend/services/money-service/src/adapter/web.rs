use jaypay_common::instant::text;
use std::{collections::BTreeSet, sync::Arc, time::SystemTime};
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
    approval::{Needed, Why},
    approval_book::{
        ALONE_ROUTE, APPROVAL_ALREADY_OPEN, AloneAction, EVIDENCE_REQUIRED, Gate, NewApproval,
        Opened, gate, open_in, waiting_answer,
    },
    body::{self, BodyRefused, Sent, Unreadable, Whole},
    customer::{NotYourMembership, SITE_HEADER, may_act_for},
    error::{Refusal, default_error},
    paging::{HistoryPage, INVALID_PAGE, KeyPage, Mark, MarkId, Page, QueuePage, sends_no_page},
    service_identity::may_call,
    staff::{
        LONGEST_STAFF, ReasonSent, Requester, SERVICE_HEADER, SERVICE_NOT_NAMED, STAFF_NOT_NAMED,
        StaffReason, reason_of, requester, service_named, staff_named, staff_reason,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    AMOUNT_MAX,
    adapter::{
        adjustment_requests::{self, AdjustmentAsked, Answer},
        approvals::{self, Adjustment, AdjustmentLine, StaffActions},
        balance_rows,
        bank_balance::{PgBalances, day_text},
        banking::BankingService,
        cursor::{cursor_of, key_of_cursor},
        facts::PostedLine,
        flow::Flow,
        holds,
        membership::MembershipService,
        new_entries::{self, NotWalked, Place},
        payment_entries::{self, PaymentEntry},
        payment_records::{
            self, ChangeShown, CommandKept, Disagreement, EntryKept, EventKept, Evidence, Kept,
            PaymentRecords,
        },
        payout_control::{
            self, Activate, Activated, Activation, Commanded, Control, Covered, Import,
            ImportedCause, LedgerLift, Lift, LiftAsked, OpenBlock, Receipt, Stop, WholeControl,
        },
        persistence::{PgMoney, retired_until_the_commit},
        reconciliation::PgReconciliations,
        refund_records::{
            self, PaymentTotal, REFUNDS_ASKED_AT_ONCE, RefundAsked, RefundEvidence, RefundKept,
            RefundNoted, RefundRecords, RefundedEvent,
        },
        top_up_entries::{self, TopUpEntry, TopUpRecords, Walk},
    },
    application::{
        Asked, BalanceActFailed, BankBalances, Caller, ChangeFailed, ClaimFailed,
        DEADLINE_SCHEDULED, DRAIN_VERSION, Freshness, Held, LateWorkFailed, LedgerReconciliations,
        MESSAGE_CANCELLED, MESSAGE_SET_ASIDE, MESSAGE_WAITING, MoneyService, OldTopUpsAsked,
        OnDemand, Pace, PaidTwiceFailed, PayoutFailed, PayoutRequest, ReadRefused, RefundFailed,
        RefundLineBy, RequestIdUse, RequestIdUsed, Retirement, RetirementAsked, RetirementFailed,
        RetirementState, ReviewFailed, StoreFailed, TopUpAnswer, TopUpCommand, TopUpDrain,
        TopUpStep, VoidFailed, WalletStep,
    },
    domain::{
        Account, AccountBalanceMismatch, AccountType, BalanceDifference, BalanceDifferenceAction,
        BalanceDifferenceChange, ChangeType, Clearing, ComparedDay, DebitMismatch, Finding,
        KeptRun, LONGEST_HOLD_SECONDS, LateDeadline, LateMessage, LateWork, LegacyNotices,
        MerchantDifference, MerchantLedger, MerchantLedgerPage, MerchantLedgers, NewHold,
        PaidTwice, Payee, PaymentRefund, PayoutObligation, Reason, ReasonCode, Reconciliation,
        RefundMismatch, Resolution, Review, Scoped, SetAsideMessage, TopUp, Wallet, WalletChange,
        WalletMismatch, canonical_number,
        checkpoint::{Facts, LedgerVector, Standing},
        repair::{CheckpointView, IntegrityFinding, Owed, Owing, RepairView},
        steps::{
            FINDINGS_A_REQUEST, FindingEvent, Grant, LONGEST_DISPOSITION, LONGEST_EXPLANATION,
            LONGEST_TRACKED_AT, Step, StepAsked, StepFailed, StepRefused, StepSent,
        },
        well_formed_digest, well_formed_number, well_formed_request_id,
    },
};

use crate::domain::CURRENCY;

pub type Money = MoneyService<PgMoney, MembershipService, BankingService, Flow>;

type Service = State<Arc<Money>>;

pub type Balances = BankBalances<PgBalances, BankingService>;

pub type Reconciliations = LedgerReconciliations<PgReconciliations>;

type ReconciliationService = State<Arc<Reconciliations>>;

type BalanceService = State<Arc<Balances>>;

pub const MERCHANT_LEDGER_PAGE: i64 = 200;
pub const LARGEST_MERCHANT_LEDGER_PAGE: i64 = 1000;

pub fn routes(money: Arc<Money>) -> Router {
    Router::new()
        .route("/money/increase", post(increase))
        .route("/money/increase/void", post(void_increase))
        .route("/money/decrease/void", post(void_decrease))
        .route("/money/increase-eda", post(recharge))
        .route("/money/decrease", post(decrease))
        .route("/money/refund", post(refund))
        .route("/money/create-member-money", post(create_member_money))
        .route("/money/member-money", post(member_money))
        .route("/money/top-ups/{membershipId}", get(top_ups))
        .route(OLD_TOP_UPS_ROUTE, get(old_top_ups))
        .route(
            RETIREMENT_ROUTE,
            get(top_up_retirement).post(retire_top_ups),
        )
        .route(RETIREMENT_NOTICES_ROUTE, get(legacy_notices))
        .route("/money/reviews", get(reviews))
        .route("/money/late-work", get(late_work))
        .route("/money/late-work/deadlines", get(late_deadlines))
        .route("/money/late-work/messages", get(late_messages))
        .route("/money/late-work/set-aside", get(set_aside_messages))
        .route(
            "/money/late-work/deadlines/{deadlineId}/run-again",
            post(run_deadline_again),
        )
        .route(
            "/money/late-work/messages/{messageId}/cancel",
            post(cancel_message),
        )
        .route(
            "/money/late-work/messages/{messageId}/set-aside",
            post(set_message_aside),
        )
        .route(
            "/money/late-work/set-aside/{messageId}/send-again",
            post(send_message_again),
        )
        .route("/money/reviews/{requestId}", get(review_evidence))
        .route("/money/reviews/{requestId}/ask-again", post(ask_again))
        .route("/ledger/payouts", post(record_payout))
        .route("/ledger/payouts/confirm", post(confirm_payout))
        .route("/ledger/refunds", post(record_refund))
        .route("/ledger/refunds/void", post(void_refund))
        .route(
            "/ledger/refund-decisions",
            post(record_refund_the_ledger_decides),
        )
        .route("/ledger/transfers/confirm", post(confirm_transfer))
        .route("/ledger/commands/{scope}/{businessId}", get(command_of))
        .route(REQUEST_IDS_ROUTE, get(request_id_used))
        .route(LEGACY_TOP_UPS_ROUTE, get(legacy_top_ups))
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryNotPostable<'a> {
    error: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    entry_key: Option<&'a str>,
    reason: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NotRefundableDetail<'a> {
    error: &'static str,
    message: &'static str,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    refunded_by: Option<&'a str>,
}

enum Refused {
    Rejected(Rejection),
    Conflict(Rejection),
    NotFound(Rejection),
    Unavailable(Rejection),
    Overloaded(Rejection, std::time::Duration),
    NotYours(NotYourMembership),
    Body(BodyRefused),
    Answered(Box<Response>),
    Defect(crate::domain::NotPosted),
    Failed,
}

impl Refused {
    fn answer(self, path: &str) -> Response {
        match self {
            Self::Rejected(rejection) => (StatusCode::BAD_REQUEST, Json(rejection)).into_response(),
            Self::Conflict(rejection) => (StatusCode::CONFLICT, Json(rejection)).into_response(),
            Self::NotFound(rejection) => (StatusCode::NOT_FOUND, Json(rejection)).into_response(),
            Self::Unavailable(rejection) => {
                (StatusCode::SERVICE_UNAVAILABLE, Json(rejection)).into_response()
            }
            Self::Overloaded(rejection, retry_after) => (
                StatusCode::TOO_MANY_REQUESTS,
                [(
                    axum::http::header::RETRY_AFTER,
                    retry_after.as_secs().to_string(),
                )],
                Json(rejection),
            )
                .into_response(),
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
            Self::Answered(answer) => *answer,
            Self::Defect(defect) => {
                let entry_key =
                    Some(defect.entry_key.as_str()).filter(|key| !key.trim().is_empty());
                let mut answer = (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(EntryNotPostable {
                        error: crate::domain::ENTRY_NOT_POSTABLE,
                        message: format!(
                            "The entry {} cannot be posted: {}. Nothing was recorded, and the same request fails the same way.",
                            entry_key.unwrap_or("without a key"),
                            defect.reason.name()
                        ),
                        entry_key,
                        reason: defect.reason.name(),
                    }),
                )
                    .into_response();
                answer.extensions_mut().insert(defect);
                answer
            }
            Self::Failed => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
        }
    }
}

impl From<crate::application::Unrecorded> for Refused {
    fn from(unrecorded: crate::application::Unrecorded) -> Self {
        use crate::application::Unrecorded;
        match unrecorded {
            Unrecorded::Store => Self::Failed,
            Unrecorded::NotPosted(defect) => Self::Defect(defect),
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
            ChangeFailed::TopUpsMoved => Self::Conflict(Rejection::new(
                "TOP_UPS_MOVED",
                "wallet-service starts the top-ups now. money-service only finishes the ones it started, and nothing changed.",
            )),
            ChangeFailed::NotRefundable(why) => Self::Answered(Box::new(
                (
                    StatusCode::CONFLICT,
                    Json(NotRefundableDetail {
                        error: "NOT_REFUNDABLE",
                        message: "The refundedRequestId names no decrease that succeeded and is not refunded under another requestId, so nothing changed.",
                        reason: why.name(),
                        refunded_by: why.refunded_by(),
                    }),
                )
                    .into_response(),
            )),
            ChangeFailed::MembershipNotConfirmed => Self::Unavailable(Rejection::new(
                "MEMBERSHIP_NOT_CONFIRMED",
                "The member could not be checked, so nothing changed. Send the same request again.",
            )),
            ChangeFailed::AccountNotConfirmed => Self::Unavailable(Rejection::new(
                "REGISTERED_ACCOUNT_NOT_CONFIRMED",
                "The registered bank account could not be checked, so nothing changed. Send the same request again.",
            )),
            ChangeFailed::MoneyHeld => Self::Conflict(Rejection::new(
                MERCHANT_MONEY_HELD,
                "The refund takes what an open hold set aside of what the merchant is owed, so it was not recorded.",
            )),
            ChangeFailed::NotPosted(defect) => Self::Defect(defect),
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

fn refused_by_the_evidence(refusal: jaypay_top_up_review::Refusal) -> Rejection {
    use jaypay_top_up_review::Refusal as R;
    match refusal {
        R::NotOwnedHere => Rejection::new(
            "TOP_UP_OWNED_ELSEWHERE",
            "Another service opened this top-up and settles it, so nothing changed here.",
        ),
        R::NotInReview => Rejection::new(
            "NOT_IN_REVIEW",
            "No top-up with this requestId waits for review, so nothing changed.",
        ),
        R::AnotherActionPending => Rejection::new(
            "REVIEW_ACTION_NOT_FINISHED",
            "Another action on this top-up has not finished, so nothing changed.",
        ),
        R::ApprovalMissing => Rejection::new(
            "APPROVAL_MISSING",
            "This action needs an approval it does not have, so nothing changed.",
        ),
        R::EvidenceConflicts => Rejection::new(
            "REFUND_EVIDENCE_CONFLICTS",
            "The bank said both that the refund finished and that it was refused, so nothing changed and no action settles this top-up.",
        ),
        R::RefundedByTheBank => Rejection::new(
            "REFUNDED_BY_THE_BANK",
            "The bank refunded this top-up, so it cannot be settled as charged and nothing changed.",
        ),
        R::RefundNotSettled => Rejection::new(
            "REFUND_NOT_SETTLED",
            "The bank has not said for good what became of the refund, so nothing changed. Ask the bank again.",
        ),
        R::ChargeNotConfirmed => Rejection::new(
            "CHARGE_NOT_CONFIRMED",
            "The bank did not confirm that the charge moved the money, so nothing changed.",
        ),
        R::ChargeOfAnotherAmount => Rejection::new(
            "CHARGE_OF_ANOTHER_AMOUNT",
            "The bank moved another amount than this top-up asks for, so nothing changed.",
        ),
        R::NotHeldOnTheLedger => Rejection::new(
            "NOT_HELD_ON_THE_LEDGER",
            "The ledger does not hold the amount of this top-up, so nothing changed.",
        ),
    }
}

impl From<ReviewFailed> for Refused {
    fn from(failed: ReviewFailed) -> Self {
        match failed {
            ReviewFailed::NotInReview => Self::Conflict(Rejection::new(
                "NOT_IN_REVIEW",
                "No top-up with this requestId waits for review, so nothing changed.",
            )),
            ReviewFailed::Refused(refusal) => Self::Conflict(refused_by_the_evidence(refusal)),
            ReviewFailed::NotPosted(defect) => Self::Defect(defect),
            ReviewFailed::TopUpsRetired => Self::Conflict(top_ups_retired()),
            ReviewFailed::StoreFailed => Self::Failed,
        }
    }
}

fn top_ups_retired() -> Rejection {
    Rejection::new(
        approvals::TOP_UPS_RETIRED,
        "The old top-ups of money-service were retired, so no action of staff starts their work again. Nothing changed.",
    )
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
            LateWorkFailed::MessageIsNoNotice => (
                "MESSAGE_IS_NO_NOTICE",
                "Only the notice of a credited top-up on its way to Kafka is set aside. Cancel a call of a top-up instead. Nothing changed.",
            ),
            LateWorkFailed::MessageNotSetAside => (
                "MESSAGE_NOT_SET_ASIDE",
                "No notice with this id is set aside, or it waits to be sent again already, so nothing changed.",
            ),
            LateWorkFailed::TopUpHasNoDeadline => (
                "TOP_UP_HAS_NO_DEADLINE",
                "The top-up of this message runs and has no deadline, so nothing would end it once the call is cancelled. Nothing changed.",
            ),
            LateWorkFailed::TopUpsRetired => return Self::Conflict(top_ups_retired()),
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
            PayoutFailed::OffsetOverTheReceivable => Self::Conflict(Rejection::new(
                "OFFSET_OVER_THE_RECEIVABLE",
                "The merchant owes less than the offset, so the payout was not recorded.",
            )),
            PayoutFailed::MoneyHeld => Self::Conflict(Rejection::new(
                MERCHANT_MONEY_HELD,
                "The payout takes what an open hold set aside of what the merchant is owed, so it was not recorded.",
            )),
            PayoutFailed::PayableShort => Self::Conflict(Rejection::new(
                "PAYABLE_SHORT",
                "What the merchant is owed does not cover this payout, so the payout was not recorded.",
            )),
            PayoutFailed::QuoteStale => Self::Conflict(Rejection::new(
                "PAYOUT_QUOTE_STALE",
                "A refund recorded before this payout changed what the merchant is owed, so the payout was not recorded. Ask again with what is owed now.",
            )),
            PayoutFailed::NotRecorded => Self::Conflict(Rejection::new(
                "PAYOUT_NOT_RECORDED",
                "The payout of this paymentId was not recorded, so nothing was confirmed. Record it first.",
            )),
            PayoutFailed::EvidenceRequired => Self::Conflict(Rejection::new(
                "PAYOUT_EVIDENCE_REQUIRED",
                "This payout has a reservation and needs verified bank evidence for confirmation.",
            )),
            PayoutFailed::PayoutsBlocked => Self::Conflict(Rejection::new(
                PAYOUTS_BLOCKED,
                "A block of the payouts of this merchant or of every payout is open, so the payout was not recorded. Send the same request again after the block is lifted.",
            )),
            PayoutFailed::ControlNotRead => Self::Unavailable(payout_control_not_read()),
            PayoutFailed::NotPosted(defect) => Self::Defect(defect),
            PayoutFailed::StoreFailed => Self::Failed,
        }
    }
}

impl From<RefundFailed> for Refused {
    fn from(failed: RefundFailed) -> Self {
        let conflict = |error, message| Self::Conflict(Rejection::new(error, message));
        match failed {
            RefundFailed::RecordedOtherwise => conflict(
                "REFUND_RECORDED_OTHERWISE",
                "The refund of this paymentId and refundId was already recorded with other fields.",
            ),
            RefundFailed::LineUnproven => Self::Failed,
            RefundFailed::DecidedByLedger => Self::Unavailable(Rejection::new(
                "REFUNDS_DECIDED_BY_THE_LEDGER",
                "The ledger decides whether a refund is before or after the payout here, so the refund was not recorded on this route. Ask on /ledger/refund-decisions.",
            )),
            RefundFailed::PayoutRecorded => conflict(
                "PAYOUT_RECORDED",
                "The payout of this payment is recorded, so the refund was not recorded.",
            ),
            RefundFailed::MoneyHeld => conflict(
                MERCHANT_MONEY_HELD,
                "The refund takes what an open hold set aside of what the merchant is owed, so it was not recorded.",
            ),
            RefundFailed::RefundedWhole => conflict(
                "PAYMENT_REFUNDED_OTHERWISE",
                "The debit of this payment was given back whole through /money/refund, so the refund was not recorded.",
            ),
            RefundFailed::Voided => conflict(
                "REFUND_VOIDED",
                "The refund of this paymentId and refundId was made void, so it is never recorded.",
            ),
            RefundFailed::Mismatch(RefundMismatch::DebitNotInLedger) => conflict(
                "PAYMENT_DEBIT_NOT_IN_LEDGER",
                "The ledger holds no debit of a payment under this debitRequestId, so the refund was not recorded.",
            ),
            RefundFailed::Mismatch(RefundMismatch::ForAnotherMerchant) => conflict(
                "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
                "The debit under this debitRequestId paid another merchant, so the refund was not recorded.",
            ),
            RefundFailed::Mismatch(RefundMismatch::OfAnotherPayer) => conflict(
                "PAYMENT_DEBIT_OF_ANOTHER_PAYER",
                "The debit under this debitRequestId took the money of another member, so the refund was not recorded.",
            ),
            RefundFailed::Mismatch(RefundMismatch::OverThePayment) => conflict(
                "REFUND_OVER_THE_PAYMENT",
                "The refunds of this payment would give back more than its debit took, so the refund was not recorded.",
            ),
            RefundFailed::Mismatch(RefundMismatch::OverTheFee) => conflict(
                "REFUND_OVER_THE_FEE",
                "The refunds of this payment would give back more fee than its debit took, so the refund was not recorded.",
            ),
            RefundFailed::NoWalletToReceive => conflict(
                "NO_WALLET_TO_RECEIVE",
                "The member who paid cannot receive money any more, so the refund was not recorded.",
            ),
            RefundFailed::MembershipNotConfirmed => Self::Unavailable(Rejection::new(
                "MEMBERSHIP_NOT_CONFIRMED",
                "The member could not be checked, so nothing changed. Send the same request again.",
            )),
            RefundFailed::NotPosted(defect) => Self::Defect(defect),
            RefundFailed::StoreFailed => Self::Failed,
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

fn amount(value: Option<Whole>) -> Result<i64, Rejection> {
    value
        .and_then(|value| value.up_to(AMOUNT_MAX.unsigned_abs()))
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_AMOUNT",
                format!("Send an amount that is a whole number from 1 to {AMOUNT_MAX}."),
            )
        })
}

fn payout_fee(value: Option<Whole>) -> Result<Option<i64>, Rejection> {
    value
        .map(|fee| {
            fee.from_zero_up_to(AMOUNT_MAX.unsigned_abs())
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeBody {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    target_membership_id: Option<String>,
    #[serde(default)]
    amount: Option<Whole>,
    #[serde(default)]
    merchant_id: Option<String>,
    #[serde(default)]
    fee: Option<Whole>,
    #[serde(default)]
    bank_transfer: Option<bool>,
}

impl ChangeBody {
    fn read(headers: &HeaderMap, body: &[u8]) -> Result<Self, Refused> {
        Ok(body::read(headers, body)?)
    }

    fn command(&self) -> Result<ChangeCommand, Rejection> {
        Ok(ChangeCommand {
            request_id: request_id(self.request_id.clone())?,
            membership_id: member_number(self.target_membership_id.clone(), "targetMembershipId")?,
            amount: amount(self.amount)?,
        })
    }

    fn payee(&self, command: &ChangeCommand) -> Result<Option<Payee>, Rejection> {
        let Some(merchant_id) = self.merchant_id.clone() else {
            return Ok(None);
        };
        let merchant_id = member_number(Some(merchant_id), "merchantId")?;
        let fee = self
            .fee
            .and_then(|fee| fee.from_zero_up_to(command.amount.unsigned_abs()))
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
            .increase(
                service_named(&headers),
                &command.request_id,
                &command.membership_id,
                command.amount,
            )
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
    void(money, ChangeType::Increase, uri, headers, body).await
}

async fn void_decrease(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    void(money, ChangeType::Decrease, uri, headers, body).await
}

async fn void(
    money: Arc<Money>,
    change_type: ChangeType,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let body = ChangeBody::read(&headers, &body)?;
        let command = body.command()?;
        let voiding = money
            .void(
                service_named(&headers),
                change_type,
                &command.request_id,
                &command.membership_id,
                command.amount,
            )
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
        let caller = service_named(&headers);
        let change = match body.payee(&command)? {
            Some(payee) => {
                money
                    .pay_merchant(caller, request_id, membership_id, amount, &payee)
                    .await?
            }
            None if body.bank_transfer == Some(true) => {
                money
                    .transfer_to_bank_account(caller, request_id, membership_id, amount)
                    .await?
            }
            None => {
                money
                    .decrease(caller, request_id, membership_id, amount)
                    .await?
            }
        };
        Ok(ChangeDetail::from(change))
    };
    answered(uri.path(), answer.await)
}

async fn refund(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        let sent: RefundSent = body::read(&headers, &body)?;
        let request_id = request_id(sent.request_id.read()?)?;
        let refunded_request_id = self::request_id(sent.refunded_request_id.read()?)?;
        let ahead_of_bank = sent.ahead_of_bank.read()?.unwrap_or(false);
        let change = money
            .refund(
                service_named(&headers),
                &request_id,
                &refunded_request_id,
                ahead_of_bank,
            )
            .await?;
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
        let sent = match body::text(&headers, &body) {
            Some(membership_id) => Some(membership_id),
            None => body::read::<MemberSent>(&headers, &body)?
                .membership_id
                .read()?,
        };
        let membership_id = member_number(sent, "membershipId")?;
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
        let sent: MembersSent = body::read(&headers, &body)?;
        let membership_ids = sent.target_membership_ids.read()?;
        may_act_for_all(&headers, membership_ids.as_deref())?;
        let membership_ids = membership_ids
            .unwrap_or_else(|| vec![None])
            .into_iter()
            .map(|membership_id| member_number(membership_id, "targetMembershipIds"))
            .collect::<Result<Vec<_>, _>>()?;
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpHistory {
    top_ups: Vec<TopUpDetail>,
    next_before: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum TopUpsAnswer {
    Whole(Vec<TopUpDetail>),
    Paged(TopUpHistory),
}

async fn top_ups(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(membership_id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        may_act_for(&headers, Some(&membership_id))?;
        let membership_id = member_number(Some(membership_id), "membershipId")?;
        if sends_no_page(&pairs) {
            let top_ups = money.top_ups(&membership_id).await?;
            return Ok(TopUpsAnswer::Whole(
                top_ups.into_iter().map(TopUpDetail::from).collect(),
            ));
        }
        let page = HistoryPage::<String>::asked(&pairs).map_err(Refused::Answered)?;
        let before = page.before.clone().map(|mark| (mark.since, mark.id));
        let found = money
            .top_up_page(&membership_id, before, page.one_more())
            .await?;
        let listed = page.cut(found, |top_up: &TopUp| Mark {
            since: OffsetDateTime::from(top_up.requested_at),
            id: top_up.request_id.clone(),
        });
        Ok(TopUpsAnswer::Paged(TopUpHistory {
            top_ups: listed.items.into_iter().map(TopUpDetail::from).collect(),
            next_before: listed.next_before,
        }))
    };
    answered(uri.path(), answer.await)
}

pub const OLD_TOP_UPS_ROUTE: &str = "/money/old-top-ups";
pub const OLD_TOP_UPS_PAGE: i64 = 500;
pub const LARGEST_OLD_TOP_UPS_PAGE: i64 = 1000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OldTopUpDetail {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
    requested_at: String,
    running: bool,
    in_review: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OldTopUpsPage {
    top_ups: Vec<OldTopUpDetail>,
    next: Option<String>,
    starts_top_ups: bool,
    request_id_taken: bool,
    drain: Option<Drain>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Drain {
    version: u32,
    running: i64,
    in_review: i64,
    unsettled: i64,
    held: i64,
    refunds: i64,
    messages: i64,
    deadlines: i64,
    approvals: i64,
    set_aside: i64,
    notices: i64,
    unknown: i64,
    starts_top_ups: bool,
    drained: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    retirement_id: Option<String>,
}

impl From<TopUpDrain> for Drain {
    fn from(left: TopUpDrain) -> Self {
        Self {
            version: DRAIN_VERSION,
            running: left.running,
            in_review: left.in_review,
            unsettled: left.unsettled,
            held: left.held,
            refunds: left.refunds,
            messages: left.messages,
            deadlines: left.deadlines,
            approvals: left.approvals,
            set_aside: left.set_aside,
            notices: left.notices,
            unknown: left.unknown,
            starts_top_ups: left.starts_top_ups,
            drained: left.drained(),
            retirement_id: None,
        }
    }
}

fn old_top_ups_asked(pairs: &[(String, String)]) -> Option<(OldTopUpsAsked, i64)> {
    let (mut after, mut only, mut size, mut member) = (None, None, None, None);
    for (key, value) in pairs {
        let slot = match key.as_str() {
            "after" => &mut after,
            "requestId" => &mut only,
            "membershipId" => &mut member,
            "size" => &mut size,
            _ => continue,
        };
        if slot.replace(value.as_str()).is_some() {
            return None;
        }
    }
    let size = match size {
        None => OLD_TOP_UPS_PAGE,
        Some(text) => text
            .parse()
            .ok()
            .filter(|size| (1..=LARGEST_OLD_TOP_UPS_PAGE).contains(size))?,
    };
    let named = |id: &str| well_formed_request_id(id).then(|| id.to_owned());
    let after = match after {
        Some(after) => Some(named(after)?),
        None => None,
    };
    let asked = match (only, member) {
        (Some(_), Some(_)) => return None,
        (Some(_), None) if after.is_some() => return None,
        (Some(only), None) => OldTopUpsAsked::Only(named(only)?),
        (None, Some(member)) => OldTopUpsAsked::OfMember {
            member: member
                .parse()
                .ok()
                .filter(|_| member.bytes().all(|byte| byte.is_ascii_digit()))?,
            after,
        },
        (None, None) => OldTopUpsAsked::After(after),
    };
    Some((asked, size))
}

async fn old_top_ups(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let caller = top_up_caller(&headers, "GET /money/old-top-ups")?;
        let (asked, size) = old_top_ups_asked(&pairs).ok_or_else(|| {
            Refused::Answered(Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST)))
        })?;
        let request_id_taken = match &asked {
            OldTopUpsAsked::Only(request_id) => money.request_id_taken(request_id, caller).await?,
            _ => false,
        };
        let mut found = money.old_top_ups(&asked, size + 1).await?;
        let more = found.len() > usize::try_from(size).unwrap_or(usize::MAX);
        found.truncate(usize::try_from(size).unwrap_or(usize::MAX));
        let next = more
            .then(|| found.last().map(|last| last.request_id.clone()))
            .flatten();
        let ends_a_walk_of_every_top_up = match &asked {
            OldTopUpsAsked::After(after) => after.is_none() || next.is_none(),
            OldTopUpsAsked::Only(_) | OldTopUpsAsked::OfMember { .. } => false,
        };
        let retirement = if ends_a_walk_of_every_top_up {
            Some(money.retirement().await?)
        } else {
            None
        };
        let starts_top_ups = match &retirement {
            Some(retirement) => retirement.drain.starts_top_ups,
            None => money.starts_top_ups().await?,
        };
        let drain = retirement.map(|retirement| Drain {
            retirement_id: retirement
                .record
                .map(|record| record.retirement_id.to_string()),
            ..Drain::from(retirement.drain)
        });
        Ok(OldTopUpsPage {
            top_ups: found
                .into_iter()
                .map(|top_up| OldTopUpDetail {
                    request_id: top_up.request_id,
                    membership_id: top_up.membership_id,
                    amount: top_up.amount,
                    status: top_up.status.name(),
                    requested_at: instant(top_up.requested_at),
                    running: top_up.running,
                    in_review: top_up.in_review,
                })
                .collect(),
            next,
            starts_top_ups,
            request_id_taken,
            drain,
        })
    };
    answered(uri.path(), answer.await)
}

pub const REQUEST_IDS_ROUTE: &str = "/ledger/request-ids/{requestId}";
pub const LEGACY_TOP_UPS_ROUTE: &str = "/ledger/legacy-top-ups";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandUsed {
    scope: String,
    operation: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestIdDetail {
    request_id: String,
    #[serde(rename = "use")]
    used_as: &'static str,
    registered_in: Option<&'static str>,
    opened_by: Option<String>,
    operation: Option<String>,
    membership_id: Option<String>,
    amount: Option<i64>,
    status: Option<String>,
    change_type: Option<String>,
    requested_at: Option<String>,
    in_review: bool,
    running: bool,
    commands: Vec<CommandUsed>,
    problems: Vec<&'static str>,
}

impl From<RequestIdUsed> for RequestIdDetail {
    fn from(used: RequestIdUsed) -> Self {
        let (in_review, running) = (used.in_review(), used.running());
        let registered_in = match used.used_as {
            RequestIdUse::LegacyTopUp(record) => Some(record.name()),
            _ => None,
        };
        let records = used.records;
        let change_type = records
            .change
            .as_ref()
            .map(|change| change.change_type.clone());
        let shown = match used.used_as {
            RequestIdUse::None | RequestIdUse::OtherChange => None,
            _ => records.change,
        };
        Self {
            request_id: records.request_id,
            used_as: used.used_as.name(),
            registered_in,
            opened_by: records.opened_by,
            operation: used.operation,
            membership_id: shown.as_ref().map(|change| change.membership_id.clone()),
            amount: shown.as_ref().map(|change| change.amount),
            status: shown.as_ref().map(|change| change.status.clone()),
            change_type,
            requested_at: shown.as_ref().map(|change| instant(change.requested_at)),
            in_review,
            running,
            commands: records
                .commands
                .into_iter()
                .map(|command| CommandUsed {
                    scope: command.scope,
                    operation: command.operation,
                })
                .collect(),
            problems: used.problems.iter().map(|problem| problem.name()).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LegacyTopUpsPage {
    top_ups: Vec<RequestIdDetail>,
    next: Option<String>,
}

async fn request_id_used(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Response {
    let answer = async {
        top_up_caller(&headers, "GET /ledger/request-ids/{requestId}")?;
        let request_id = self::request_id(Some(request_id))?;
        Ok(RequestIdDetail::from(
            money.request_id_used(&request_id).await?,
        ))
    };
    answered(uri.path(), answer.await)
}

async fn legacy_top_ups(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        top_up_caller(&headers, "GET /ledger/legacy-top-ups")?;
        let Some((after, size)) = legacy_top_ups_asked(&pairs) else {
            return Err(Refused::Answered(Box::new(
                INVALID_PAGE.answer(StatusCode::BAD_REQUEST),
            )));
        };
        let found = money
            .legacy_top_ups(
                after.as_deref(),
                usize::try_from(size).unwrap_or(usize::MAX),
            )
            .await?;
        Ok(LegacyTopUpsPage {
            top_ups: found
                .top_ups
                .into_iter()
                .map(RequestIdDetail::from)
                .collect(),
            next: found.next.as_deref().map(cursor_of),
        })
    };
    answered(uri.path(), answer.await)
}

fn legacy_top_ups_asked(pairs: &[(String, String)]) -> Option<(Option<String>, i64)> {
    let (mut after, mut size) = (None, None);
    for (key, value) in pairs {
        let slot = match key.as_str() {
            "after" => &mut after,
            "size" => &mut size,
            "requestId" | "membershipId" => return None,
            _ => continue,
        };
        if slot.replace(value.as_str()).is_some() {
            return None;
        }
    }
    let size = match size {
        None => OLD_TOP_UPS_PAGE,
        Some(text) => text
            .parse()
            .ok()
            .filter(|size| (1..=LARGEST_OLD_TOP_UPS_PAGE).contains(size))?,
    };
    let after = match after {
        Some(after) => Some(key_of_cursor(after)?),
        None => None,
    };
    Some((after, size))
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewQueue {
    reviews: Vec<ReviewDetail>,
    next_after: Option<String>,
    total: i64,
}

fn review_mark(review: &Review) -> Mark<String> {
    Mark {
        since: OffsetDateTime::from(review.review_needed_at),
        id: review
            .deadline_id
            .clone()
            .unwrap_or_else(|| review.request_id.clone()),
    }
}

async fn reviews(
    State(money): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if sends_no_page(&pairs) {
        let answer = async {
            Ok(money
                .reviews()
                .await?
                .into_iter()
                .map(ReviewDetail::from)
                .collect::<Vec<_>>())
        };
        return answered(uri.path(), answer.await);
    }
    let page: QueuePage<String> = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.clone().map(|mark| (mark.since, mark.id));
    let answer = async {
        let (found, total) = money.review_page(after, page.one_more()).await?;
        let queued = page.cut(found, review_mark);
        Ok(ReviewQueue {
            reviews: queued.items.into_iter().map(ReviewDetail::from).collect(),
            next_after: queued.next_after,
            total,
        })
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
#[serde(rename_all = "camelCase")]
struct SetAsideDetail {
    message_id: String,
    request_id: String,
    membership_id: String,
    attempts: u32,
    last_error: Option<String>,
    set_aside_at: String,
    age_seconds: u64,
}

impl From<SetAsideMessage> for SetAsideDetail {
    fn from(message: SetAsideMessage) -> Self {
        Self {
            message_id: message.message_id,
            request_id: message.request_id,
            membership_id: message.membership_id,
            attempts: message.attempts,
            last_error: message.last_error,
            set_aside_at: text(message.since),
            age_seconds: message.set_aside.as_secs(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LateWorkDetail {
    deadlines: Vec<LateDeadlineDetail>,
    messages: Vec<LateMessageDetail>,
    set_aside: Vec<SetAsideDetail>,
}

impl From<LateDeadline> for LateDeadlineDetail {
    fn from(deadline: LateDeadline) -> Self {
        Self {
            deadline_id: deadline.deadline_id,
            request_id: deadline.request_id,
            kind: deadline.kind,
            attempts: deadline.attempts,
            last_error: deadline.last_error,
            due_at: text(deadline.since),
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
            published_at: text(message.since),
            age_seconds: message.waited.as_secs(),
        }
    }
}

impl From<LateWork> for LateWorkDetail {
    fn from(work: LateWork) -> Self {
        Self {
            deadlines: work.deadlines.into_iter().map(Into::into).collect(),
            messages: work.messages.into_iter().map(Into::into).collect(),
            set_aside: work.set_aside.into_iter().map(Into::into).collect(),
        }
    }
}

async fn late_work(State(money): Service, uri: Uri) -> Response {
    let answer = async { Ok(LateWorkDetail::from(money.late_work().await?)) };
    answered(uri.path(), answer.await)
}

fn late_mark(since: OffsetDateTime, id: &str) -> Mark<Uuid> {
    Mark {
        since,
        id: Uuid::parse_str(id).unwrap_or_default(),
    }
}

async fn late_queue<T, D, Load>(
    pairs: &[(String, String)],
    uri: &Uri,
    field: &str,
    mark: impl Fn(&T) -> Mark<Uuid>,
    load: impl FnOnce(Option<(OffsetDateTime, Uuid)>, i64) -> Load,
) -> Response
where
    D: Serialize + From<T>,
    Load: Future<Output = Result<(Vec<T>, i64), StoreFailed>>,
{
    let page: QueuePage<Uuid> = match QueuePage::asked(pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page.after.map(|mark| (mark.since, mark.id));
    let answer = async {
        let (found, total) = load(after, page.one_more()).await?;
        let queued = page.cut(found, mark);
        let rows: Vec<D> = queued.items.into_iter().map(D::from).collect();
        Ok(json!({ field: rows, "nextAfter": queued.next_after, "total": total }))
    };
    answered(uri.path(), answer.await)
}

async fn late_deadlines(
    State(money): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    late_queue::<_, LateDeadlineDetail, _>(
        &pairs,
        &uri,
        "deadlines",
        |deadline: &LateDeadline| late_mark(deadline.since, &deadline.deadline_id),
        |after, limit| money.late_deadlines(after, limit),
    )
    .await
}

async fn late_messages(
    State(money): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    late_queue::<_, LateMessageDetail, _>(
        &pairs,
        &uri,
        "messages",
        |message: &LateMessage| late_mark(message.since, &message.message_id),
        |after, limit| money.late_messages(after, limit),
    )
    .await
}

async fn set_aside_messages(
    State(money): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    late_queue::<_, SetAsideDetail, _>(
        &pairs,
        &uri,
        "setAside",
        |message: &SetAsideMessage| late_mark(message.since, &message.message_id),
        |after, limit| money.set_aside_messages(after, limit),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewActed {
    request_id: String,
    outcome: &'static str,
}

struct Acting {
    reason: Reason,
    sent: ActingSent,
}

#[derive(Deserialize)]
struct ActingSent {
    #[serde(flatten)]
    reason: ReasonSent,
    #[serde(default)]
    incident: Sent<String>,
    #[serde(default, rename = "requestId")]
    request_id: Sent<String>,
    #[serde(default)]
    lines: Sent<Vec<AdjustmentLine>>,
    #[serde(default)]
    outcome: Sent<String>,
    #[serde(default, rename = "accountType")]
    account_type: Sent<String>,
    #[serde(default, rename = "accountOwner")]
    account_owner: Sent<String>,
    #[serde(default)]
    currency: Sent<String>,
    #[serde(default, rename = "membershipId")]
    membership_id: Sent<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    refunded_request_id: Sent<String>,
    #[serde(default)]
    ahead_of_bank: Sent<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemberSent {
    #[serde(default)]
    membership_id: Sent<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MembersSent {
    #[serde(default)]
    target_membership_ids: Sent<Vec<Option<String>>>,
}

#[derive(Deserialize)]
struct AloneSent {
    #[serde(default)]
    staff: Sent<String>,
    #[serde(default)]
    service: Sent<String>,
    #[serde(default)]
    action: Sent<String>,
    #[serde(default)]
    subject: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    limit: Sent<Whole>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaimSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    bank_paid: Sent<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayoutSent {
    #[serde(default)]
    payment_id: Sent<String>,
    #[serde(default)]
    debit_request_id: Sent<String>,
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    fee: Sent<Whole>,
    #[serde(default)]
    offset: Sent<Whole>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentRefundSent {
    #[serde(default)]
    payment_id: Sent<String>,
    #[serde(default)]
    refund_id: Sent<String>,
    #[serde(default)]
    debit_request_id: Sent<String>,
    #[serde(default)]
    payer_id: Sent<String>,
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    fee: Sent<Whole>,
    #[serde(default)]
    after_payout: Sent<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmedSent {
    #[serde(default)]
    payment_id: Sent<String>,
    #[serde(default)]
    request_id: Sent<String>,
}

fn acting(headers: &HeaderMap, body: &Bytes) -> Result<Acting, Refused> {
    let mut sent: ActingSent = body::read(headers, body)?;
    let reason =
        staff_reason(std::mem::take(&mut sent.reason), headers).map_err(Refused::Answered)?;
    let code = ReasonCode::named(reason.code).ok_or(Refused::Failed)?;
    Ok(Acting {
        reason: Reason {
            code,
            note: reason.note,
            reference: reason.reference,
            staff: reason.staff,
        },
        sent,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewEvidenceDetail {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
    in_review: bool,
    review_needed_at: Option<String>,
    attempts: i32,
    last_error: Option<String>,
    owner: String,
    refund_safety: &'static str,
    actions: Vec<ReviewActionDetail>,
    ledger_entries: Vec<LedgerEntryDetail>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewActionDetail {
    action: String,
    outcome: String,
    observed: Option<String>,
    staff: String,
    reason_code: Option<String>,
    reference: Option<String>,
    reason: String,
    acted_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LedgerEntryDetail {
    entry_key: String,
    recorded_at: String,
}

async fn review_evidence(
    State(money): Service,
    uri: Uri,
    Path(request_id): Path<String>,
) -> Response {
    let answer = async {
        let (evidence, safety) = money
            .review_evidence(&request_id)
            .await?
            .ok_or_else(top_up_not_found)?;
        Ok(ReviewEvidenceDetail {
            in_review: evidence.in_review(),
            request_id: evidence.change.request_id,
            membership_id: evidence.change.membership_id,
            amount: evidence.change.amount,
            status: evidence.change.status.name(),
            review_needed_at: evidence.review_needed_at.map(instant),
            attempts: evidence.attempts,
            last_error: evidence.last_error,
            owner: evidence
                .opened_by
                .unwrap_or_else(|| "money-service".to_owned()),
            refund_safety: safety.name(),
            actions: evidence
                .actions
                .into_iter()
                .map(|kept| ReviewActionDetail {
                    action: kept.action,
                    outcome: kept.outcome,
                    observed: kept.observed,
                    staff: kept.staff,
                    reason_code: kept.reason_code,
                    reference: kept.reference,
                    reason: kept.reason,
                    acted_at: instant(kept.acted_at),
                })
                .collect(),
            ledger_entries: evidence
                .entries
                .into_iter()
                .map(|(entry_key, recorded_at)| LedgerEntryDetail {
                    entry_key,
                    recorded_at: instant(recorded_at),
                })
                .collect(),
        })
    };
    answered(uri.path(), answer.await)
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

const OPEN_A_HOLD: &str = "POST /ledger/holds";
const RELEASE_A_HOLD: &str = "POST /ledger/holds/{holdKey}/release";
const CAPTURE_A_HOLD: &str = "POST /ledger/holds/{holdKey}/capture";

pub struct Holds {
    pub pool: sqlx::PgPool,
    pub open: bool,
}

const HOLDS_NOT_FOR_THIS_SERVICE: Refusal = Refusal {
    error: "HOLDS_NOT_FOR_THIS_SERVICE",
    message: "Only a service that may hold money opens, captures or releases a hold.",
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CounterLineSent {
    #[serde(default)]
    account_type: Sent<String>,
    #[serde(default)]
    account_owner: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldSent {
    #[serde(default)]
    hold_key: Sent<String>,
    #[serde(default)]
    account_type: Sent<String>,
    #[serde(default)]
    account_owner: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    expires_in_seconds: Sent<Whole>,
    #[serde(default)]
    counter_lines: Sent<Vec<CounterLineSent>>,
}

fn hold_caller<'a>(headers: &'a HeaderMap, route: &str) -> Result<&'a str, Refused> {
    let Some(caller) = service_named(headers) else {
        return Err(Refused::Answered(Box::new(
            SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        )));
    };
    if may_call(crate::NAME, route, caller) {
        Ok(caller)
    } else {
        Err(Refused::Answered(Box::new(
            HOLDS_NOT_FOR_THIS_SERVICE.answer(StatusCode::FORBIDDEN),
        )))
    }
}

fn new_hold(sent: HoldSent) -> Result<Option<NewHold>, Unreadable> {
    let (key, kind, owner, amount, expires_in, lines) = (
        sent.hold_key.read()?,
        sent.account_type.read()?,
        sent.account_owner.read()?,
        sent.amount.read()?,
        sent.expires_in_seconds.read()?,
        sent.counter_lines.read()?,
    );
    let mut credited = Vec::new();
    for line in lines.unwrap_or_default() {
        let (kind, owner, amount) = (
            line.account_type.read()?,
            line.account_owner.read()?,
            line.amount.read()?,
        );
        let account = kind
            .as_deref()
            .and_then(AccountType::named)
            .and_then(|kind| Account::new(kind, owner.as_deref().unwrap_or_default()));
        let amount = amount.and_then(|amount| amount.within(1, AMOUNT_MAX));
        let (Some(account), Some(amount)) = (account, amount) else {
            return Ok(None);
        };
        credited.push((account, amount));
    }
    let account = kind
        .as_deref()
        .and_then(AccountType::named)
        .and_then(|kind| Account::new(kind, owner.as_deref().unwrap_or_default()));
    let amount = amount.and_then(|amount| amount.within(1, AMOUNT_MAX));
    let expires_in = expires_in
        .and_then(|seconds| seconds.within(1, i64::from(LONGEST_HOLD_SECONDS)))
        .and_then(|seconds| u32::try_from(seconds).ok());
    let (Some(key), Some(account), Some(amount), Some(expires_in)) =
        (key, account, amount, expires_in)
    else {
        return Ok(None);
    };
    Ok(NewHold::new(&key, account, amount, expires_in, credited))
}

fn hold_not_found() -> Refused {
    Refused::NotFound(Rejection::new("HOLD_NOT_FOUND", "No hold has that key."))
}

fn a_key_a_hold_can_have(key: &str) -> Result<(), Refused> {
    if crate::domain::well_formed_request_id(key) {
        Ok(())
    } else {
        Err(hold_not_found())
    }
}

const MERCHANT_MONEY_HELD: &str = "MERCHANT_MONEY_HELD";

async fn open_hold(
    State(holds): State<Arc<Holds>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let caller = hold_caller(&headers, OPEN_A_HOLD)?;
        let sent: HoldSent = body::read(&headers, &body)?;
        let hold = new_hold(sent)?.ok_or_else(|| {
            Refused::from(Rejection::new(
                "INVALID_HOLD",
                format!(
                    "Send a holdKey of 1 to 64 letters, digits, '-' or '_', the accountType WALLET with the member number or MERCHANT_PAYABLES with the merchant number as accountOwner, without leading zeros, an amount from 1 to {AMOUNT_MAX}, expiresInSeconds from 1 to {LONGEST_HOLD_SECONDS}, and for a WALLET counterLines on MERCHANT_PAYABLES or FEE_REVENUE, each with an amount from 1, that add up to the amount. A hold on MERCHANT_PAYABLES has no counterLines."
                ),
            ))
        })?;
        if !holds.open {
            return Err(Refused::Conflict(Rejection::new(
                "HOLDS_NOT_OPEN",
                "This service does not open holds yet. Every instance must first run a release that leaves held money alone.",
            )));
        }
        let written = async {
            let mut transaction = holds.pool.begin().await?;
            let opened = holds::open(&mut transaction, caller, &hold).await?;
            transaction.commit().await?;
            Ok::<_, holds::NotOpened>(opened)
        };
        written.await.map_err(|refused| match refused {
            holds::NotOpened::KeyReused => Refused::Conflict(Rejection::new(
                "HOLD_KEY_REUSED",
                "This holdKey was already used for a different hold.",
            )),
            holds::NotOpened::NoWallet => Refused::NotFound(Rejection::new(
                "WALLET_NOT_FOUND",
                "That member has no wallet.",
            )),
            holds::NotOpened::NotEnough => Refused::Conflict(Rejection::new(
                "NOT_ENOUGH_AVAILABLE",
                "The account has less available than the amount: its balance less what its open holds set aside.",
            )),
            holds::NotOpened::Store(failed) => store_failed(failed),
        })
    };
    answered(uri.path(), answer.await)
}

async fn release_hold(
    State(holds): State<Arc<Holds>>,
    uri: Uri,
    headers: HeaderMap,
    Path(hold_key): Path<String>,
) -> Response {
    let answer = async {
        let caller = hold_caller(&headers, RELEASE_A_HOLD)?;
        a_key_a_hold_can_have(&hold_key)?;
        let written = async {
            let mut transaction = holds.pool.begin().await?;
            let released = holds::release(&mut transaction, caller, &hold_key).await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(released)
        };
        match written.await.map_err(store_failed)? {
            holds::Released::Released(hold) => Ok(hold),
            holds::Released::NotOpen(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_NOT_OPEN",
                format!("The hold is {} and is not released.", hold.status),
            ))),
            holds::Released::NotFound => Err(hold_not_found()),
        }
    };
    answered(uri.path(), answer.await)
}

async fn capture_hold(
    State(holds): State<Arc<Holds>>,
    uri: Uri,
    headers: HeaderMap,
    Path(hold_key): Path<String>,
) -> Response {
    let answer = async {
        let caller = hold_caller(&headers, CAPTURE_A_HOLD)?;
        a_key_a_hold_can_have(&hold_key)?;
        let written = async {
            let mut transaction = holds.pool.begin().await?;
            let captured = holds::capture(&mut transaction, caller, &hold_key).await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(captured)
        };
        match written.await.map_err(store_failed)? {
            holds::Captured::Captured(hold) => Ok(hold),
            holds::Captured::NotOpen(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_NOT_OPEN",
                format!("The hold is {} and is not captured.", hold.status),
            ))),
            holds::Captured::PastItsTime(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_PAST_ITS_TIME",
                format!(
                    "The hold expired at {} and is not captured. Hold the money again.",
                    hold.expires_at
                ),
            ))),
            holds::Captured::NotCapturable(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_NOT_CAPTURABLE",
                format!(
                    "A hold on {} is released or expires and is not captured.",
                    hold.account_type
                ),
            ))),
            holds::Captured::NotFound => Err(hold_not_found()),
        }
    };
    answered(uri.path(), answer.await)
}

async fn hold(State(holds): State<Arc<Holds>>, uri: Uri, Path(hold_key): Path<String>) -> Response {
    let answer = async {
        a_key_a_hold_can_have(&hold_key)?;
        let found = async {
            let mut connection = holds.pool.acquire().await?;
            holds::find(&mut connection, &hold_key).await
        };
        found
            .await
            .map_err(store_failed)?
            .ok_or_else(hold_not_found)
    };
    answered(uri.path(), answer.await)
}

pub fn hold_routes(holds: Arc<Holds>) -> Router {
    Router::new()
        .route("/ledger/holds", post(open_hold))
        .route("/ledger/holds/{holdKey}", get(hold))
        .route("/ledger/holds/{holdKey}/release", post(release_hold))
        .route("/ledger/holds/{holdKey}/capture", post(capture_hold))
        .with_state(holds)
}

pub const PAYOUTS_BLOCKED: &str = "PAYOUTS_BLOCKED";
const PAYOUT_CONTROL_ROUTE: &str = "GET /ledger/payout-control";
const PAYOUT_STOP_ROUTE: &str = "POST /ledger/payout-blocks";
const PAYOUT_LIFT_ROUTE: &str = "POST /ledger/payout-blocks/{blockId}/lift";
const PAYOUT_IMPORT_ROUTE: &str = "POST /ledger/payout-blocks/imported";
const PAYOUT_COMMAND_ROUTE: &str = "GET /ledger/payout-control/commands/{commandKey}";
const PAYOUT_ACTIVATION_ROUTE: &str = "POST /ledger/payout-control/activation";
const PAYOUT_HANDOVER_RECONCILIATION_ROUTE: &str =
    "POST /ledger/payout-control/handover-reconciliations";
const PAYOUT_LEDGER_LIFT_ROUTE: &str =
    "POST /ledger/payout-blocks/{blockId}/lift-by-reconciliation";

const PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE: Refusal = Refusal {
    error: "PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE",
    message: "Only the service that pays merchants out reads the payout control and stops or lifts payouts.",
};

fn payout_control_not_read() -> Rejection {
    Rejection::new(
        "PAYOUT_CONTROL_NOT_READ",
        "The control row of the payouts was not read, so no payout was recorded. Send the same request again.",
    )
}

pub fn payout_control_routes(pool: sqlx::PgPool) -> Router {
    Router::new()
        .route("/ledger/payout-control", get(payout_control_read))
        .route("/ledger/payout-blocks", post(stop_payouts))
        .route(
            "/ledger/payout-blocks/{blockId}/lift",
            post(lift_payout_block),
        )
        .route("/ledger/payout-blocks/imported", post(import_payout_block))
        .route(
            "/ledger/payout-control/commands/{commandKey}",
            get(payout_command_read),
        )
        .route(
            "/ledger/payout-control/activation",
            post(activate_payout_control),
        )
        .with_state(pool)
}

pub fn payout_ledger_lift_routes(reconciliations: Arc<Reconciliations>) -> Router {
    Router::new()
        .route(
            "/ledger/payout-blocks/{blockId}/lift-by-reconciliation",
            post(lift_ledger_block),
        )
        .route(
            "/ledger/payout-control/handover-reconciliations",
            post(reconcile_for_a_handover),
        )
        .with_state(reconciliations)
}

fn payout_control_caller(headers: &HeaderMap, route: &str) -> Result<(), Refused> {
    let Some(caller) = service_named(headers) else {
        return Err(Refused::Answered(Box::new(
            SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        )));
    };
    if may_call(crate::NAME, route, caller) {
        Ok(())
    } else {
        Err(Refused::Answered(Box::new(
            PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE.answer(StatusCode::FORBIDDEN),
        )))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayoutCommandSent {
    #[serde(default)]
    command_key: Sent<String>,
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    revision: Sent<i64>,
    #[serde(default)]
    incarnation: Sent<String>,
    #[serde(default)]
    staff: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

struct PayoutCommand {
    key: String,
    by: StaffReason,
    sent: PayoutCommandSent,
}

fn payout_command(headers: &HeaderMap, body: &Bytes) -> Result<PayoutCommand, Refused> {
    let mut sent: PayoutCommandSent = body::read(headers, body)?;
    let key = std::mem::take(&mut sent.command_key)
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
    let staff = std::mem::take(&mut sent.staff)
        .read()
        .ok()
        .flatten()
        .map(|staff| staff.trim().to_owned())
        .filter(|staff| {
            !staff.is_empty() && staff.chars().count() <= jaypay_common::staff::LONGEST_STAFF
        });
    let by =
        reason_of(std::mem::take(&mut sent.reason), staff.as_deref()).map_err(Refused::Answered)?;
    Ok(PayoutCommand { key, by, sent })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutCommandDetail {
    block_id: i64,
    outcome: String,
    scope: Option<String>,
    merchant_id: Option<String>,
    cause: Option<String>,
    incarnation: String,
    revision: i64,
    run_id: Option<i64>,
}

fn payout_command_answer(commanded: Commanded) -> Result<PayoutCommandDetail, Refused> {
    let receipt = match commanded {
        Commanded::Answered(receipt) => receipt,
        Commanded::OtherContent => {
            return Err(Refused::Conflict(Rejection::new(
                "COMMAND_KEY_REUSED",
                "This commandKey was used for a command with another content. Nothing changed.",
            )));
        }
        Commanded::NotCommitted => {
            return Err(Refused::Unavailable(Rejection::new(
                "PAYOUT_COMMAND_NOT_COMMITTED",
                "The control row of the payouts was not given in time, so the command was not committed and nothing changed. Send it again under the same commandKey.",
            )));
        }
        Commanded::NoControl => return Err(Refused::Unavailable(payout_control_not_read())),
        Commanded::Enforced => return Err(Refused::Conflict(already_enforced())),
    };
    let Receipt {
        block_id,
        outcome,
        incarnation,
        revision,
        scope,
        merchant_id,
        cause,
        run_id,
        ..
    } = receipt;
    match (outcome.as_str(), block_id) {
        (
            payout_control::OPENED | payout_control::OBSERVED | payout_control::LIFTED,
            Some(block_id),
        ) => Ok(PayoutCommandDetail {
            block_id,
            outcome,
            scope,
            merchant_id,
            cause,
            incarnation: incarnation.to_string(),
            revision,
            run_id,
        }),
        (payout_control::REQUESTED, _) => Err(Refused::Conflict(Rejection::new(
            "PAYOUT_LIFT_NOT_ENDED",
            "The reconciliation of the ledger for this lift has not ended, so nothing is lifted yet. Send the same commandKey again shortly to read its answer.",
        ))),
        (payout_control::MISMATCH_FOUND, _) => Err(Refused::Conflict(Rejection::new(
            "LEDGER_MISMATCH_FOUND",
            "The reconciliation of the ledger for this lift found a mismatch, so the block stays. Read the run, correct the ledger and send a new command.",
        ))),
        (payout_control::NOT_PROOF, _) => Err(Refused::Conflict(Rejection::new(
            "RECONCILIATION_NOT_A_PROOF",
            "The reconciliation of the ledger for this lift did not both pass and find nothing, so it lifts nothing. The block stays.",
        ))),
        (payout_control::ALGORITHM_NOT_SUPPORTED, _) => Err(Refused::Conflict(Rejection::new(
            "RECONCILIATION_ALGORITHM_NOT_SUPPORTED",
            "This instance reconciles the ledger with an algorithm that the payout control does not accept, so nothing was lifted. Send a new command once every instance runs the same release.",
        ))),
        (payout_control::NOT_READ, _) => Err(Refused::Unavailable(Rejection::new(
            "LEDGER_NOT_READ_FOR_THE_LIFT",
            "The ledger was not read for this lift, so nothing was lifted. Send a new command under a new commandKey.",
        ))),
        (payout_control::BLOCK_NOT_OF_LEDGER, _) => Err(Refused::Conflict(Rejection::new(
            "PAYOUT_BLOCK_NOT_OF_THE_LEDGER",
            "A reconciliation of the ledger lifts only a block that a mismatch of the ledger opened. Nothing changed.",
        ))),
        (payout_control::STALE_EVIDENCE, _) => Err(Refused::Conflict(Rejection::new(
            "STALE_EVIDENCE",
            "The payout control changed since it was read for this lift, so nothing was lifted. Read it again and send a new command.",
        ))),
        (payout_control::BLOCK_NOT_OPEN, _) => Err(Refused::Conflict(Rejection::new(
            "PAYOUT_BLOCK_NOT_OPEN",
            "The block was lifted before. Nothing changed.",
        ))),
        (payout_control::BLOCK_NOT_OF_STAFF, _) => Err(Refused::Conflict(Rejection::new(
            "PAYOUT_BLOCK_NOT_OF_STAFF",
            "Staff lift only a block that staff opened. A block of the ledger or of missing evidence is lifted by a reconciliation of the ledger. Nothing changed.",
        ))),
        (payout_control::HELD_FOR_THE_HANDOVER, _) => Err(Refused::Conflict(Rejection::new(
            "PAYOUT_BLOCK_HELD_FOR_THE_HANDOVER",
            "The block came from a stop that is handed over, and the payout control is not enforced yet, so it is not lifted before the handover ends. Nothing changed.",
        ))),
        (payout_control::BLOCK_NOT_FOUND, _) => Err(Refused::NotFound(Rejection::new(
            "PAYOUT_BLOCK_NOT_FOUND",
            "No block of the payouts has this blockId.",
        ))),
        _ => Err(Refused::Failed),
    }
}

async fn stop_payouts(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_STOP_ROUTE)?;
        let PayoutCommand { key, by, sent } = payout_command(&headers, &body)?;
        let merchant_id = match sent.merchant_id.read()? {
            Some(merchant) => Some(member_number(Some(merchant), "merchantId")?),
            None => None,
        };
        let stopped = async {
            let mut transaction = pool.begin().await?;
            let stopped = payout_control::stop(
                &mut transaction,
                &Stop {
                    key: &key,
                    merchant_id: merchant_id.as_deref(),
                    by: &by,
                },
            )
            .await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(stopped)
        };
        payout_command_answer(stopped.await.map_err(store_failed)?)
    };
    answered(uri.path(), answer.await)
}

fn block_id_of(sent: &str) -> Result<i64, Rejection> {
    sent.parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && well_formed_number(sent))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_BLOCK_ID",
                "Send the blockId as the number of the block.",
            )
        })
}

async fn ledger_lift_read(
    reconciliations: Arc<Reconciliations>,
    seat: tokio::sync::OwnedSemaphorePermit,
    lift: crate::domain::LiftOf,
) -> Result<Commanded, sqlx::Error> {
    let key = lift.key.clone();
    if reconciliations.read_for_a_lift(lift).await.is_err() {
        tracing::warn!(
            "The reconciliation of the ledger for a lift of a block of the payouts was not kept"
        );
    }
    drop(seat);
    let mut transaction = reconciliations.store().writes().begin().await?;
    let ended = payout_control::ledger_lift_ended(&mut transaction, &key).await?;
    transaction.commit().await?;
    if let Commanded::Answered(receipt) = &ended {
        reconciliations.store().lift_answered(&receipt.outcome);
    }
    Ok(ended)
}

async fn lift_ledger_block(
    State(reconciliations): ReconciliationService,
    uri: Uri,
    headers: HeaderMap,
    Path(block_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_LEDGER_LIFT_ROUTE)?;
        let PayoutCommand { key, by, .. } = payout_command(&headers, &body)?;
        let block_id = block_id_of(&block_id)?;
        let seat = reconciliations.lift_seat();
        let asked = async {
            let mut transaction = reconciliations.store().writes().begin().await?;
            let lift = LedgerLift {
                key: &key,
                block_id,
                by: &by,
            };
            let asked = payout_control::ledger_lift_asked(&mut transaction, &lift).await?;
            if asked == LiftAsked::ToRead && seat.is_none() {
                transaction.rollback().await?;
            } else {
                transaction.commit().await?;
            }
            Ok::<_, sqlx::Error>(asked)
        };
        let lifted = match (asked.await.map_err(store_failed)?, seat) {
            (LiftAsked::Answered(answer), _) => answer,
            (LiftAsked::ToRead, None) => {
                return Err(Refused::Overloaded(
                    Rejection::new(
                        "PAYOUT_LIFT_IN_PROGRESS",
                        "Another lift of a block of the ledger reads the ledger on this instance, so this command was not recorded and nothing changed. Send it again after the seconds of Retry-After.",
                    ),
                    reconciliations.timing().on_demand_budget,
                ));
            }
            (LiftAsked::ToRead, Some(seat)) => {
                let lift = crate::domain::LiftOf { key, block_id };
                tokio::spawn(ledger_lift_read(reconciliations.clone(), seat, lift))
                    .await
                    .map_err(|_| Refused::Failed)?
                    .map_err(store_failed)?
            }
        };
        payout_command_answer(lifted)
    };
    answered(uri.path(), answer.await)
}

fn already_enforced() -> Rejection {
    Rejection::new(
        "PAYOUT_CONTROL_ALREADY_ENFORCED",
        "The payout control is enforced already, so nothing is imported and no other handover activates it. Nothing changed.",
    )
}

fn handover_field(name: &str) -> Rejection {
    Rejection::new(
        "INVALID_HANDOVER",
        format!("Send a well-formed {name} of the handover."),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportSent {
    cause: Option<String>,
    source: Option<serde_json::Value>,
}

fn key_of_a_legacy_stop(key: &str) -> bool {
    key.strip_prefix("payment-stop-").is_some_and(|stop| {
        !stop.is_empty() && !stop.starts_with('0') && stop.bytes().all(|byte| byte.is_ascii_digit())
    })
}

async fn import_payout_block(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_IMPORT_ROUTE)?;
        let PayoutCommand { key, by, sent } = payout_command(&headers, &body)?;
        if !key_of_a_legacy_stop(&key) {
            return Err(Refused::Rejected(Rejection::new(
                "INVALID_COMMAND_KEY",
                "Send the commandKey of an imported stop as payment-stop-<stopId>.",
            )));
        }
        let ImportSent { cause, source } = body::read(&headers, &body)?;
        let cause = cause
            .as_deref()
            .and_then(ImportedCause::named)
            .ok_or_else(|| handover_field("cause, STAFF or LEDGER,"))?;
        let source = source
            .filter(serde_json::Value::is_object)
            .ok_or_else(|| handover_field("source"))?;
        let merchant_id = match sent.merchant_id.read()? {
            Some(merchant) => Some(member_number(Some(merchant), "merchantId")?),
            None => None,
        };
        if cause == ImportedCause::Ledger && merchant_id.is_some() {
            return Err(Refused::Rejected(handover_field(
                "cause: a stop of the ledger covers every merchant, so it names none,",
            )));
        }
        let imported = async {
            let mut transaction = pool.begin().await?;
            let imported = payout_control::import(
                &mut transaction,
                &Import {
                    key: &key,
                    cause,
                    merchant_id: merchant_id.as_deref(),
                    by: &by,
                    source: &source,
                },
            )
            .await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(imported)
        };
        payout_command_answer(imported.await.map_err(store_failed)?)
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutReceiptDetail {
    command_key: String,
    operation: String,
    block_id: Option<i64>,
    outcome: String,
    scope: Option<String>,
    merchant_id: Option<String>,
    cause: Option<String>,
    incarnation: String,
    revision: i64,
    run_id: Option<i64>,
}

async fn payout_command_read(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_COMMAND_ROUTE)?;
        if !well_formed_request_id(&key) {
            return Err(Refused::Rejected(Rejection::new(
                "INVALID_COMMAND_KEY",
                "Send a commandKey of 1 to 64 letters, digits, '-' or '_'.",
            )));
        }
        let read = async {
            let mut connection = pool.acquire().await?;
            payout_control::receipt(&mut connection, &key).await
        };
        let receipt = read.await.map_err(store_failed)?.ok_or_else(|| {
            Refused::NotFound(Rejection::new(
                "PAYOUT_COMMAND_NOT_FOUND",
                "No command of the payout control was kept under this commandKey.",
            ))
        })?;
        Ok(PayoutReceiptDetail {
            command_key: key,
            operation: receipt.operation,
            block_id: receipt.block_id,
            outcome: receipt.outcome,
            scope: receipt.scope,
            merchant_id: receipt.merchant_id,
            cause: receipt.cause,
            incarnation: receipt.incarnation.to_string(),
            revision: receipt.revision,
            run_id: receipt.run_id,
        })
    };
    answered(uri.path(), answer.await)
}

const SHORTEST_EVIDENCE_AGE: i32 = 60;
const LONGEST_EVIDENCE_AGE: i32 = 86_400;
const LONGEST_HANDOVER_TEXT: usize = 128;
const MOST_COVERED: usize = 10_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoverSent {
    cutover_id: Option<String>,
    source_digest: Option<String>,
}

fn handover_of(sent: HandoverSent) -> Result<crate::domain::HandoverOf, Rejection> {
    let cutover_id = sent
        .cutover_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| handover_field("cutoverId"))?;
    let source_digest = sent
        .source_digest
        .filter(|digest| {
            (1..=LONGEST_HANDOVER_TEXT).contains(&digest.len())
                && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .ok_or_else(|| handover_field("sourceDigest"))?;
    Ok(crate::domain::HandoverOf {
        cutover_id,
        source_digest,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HandoverRunDetail {
    run_id: i64,
    outcome: &'static str,
    result: &'static str,
}

async fn reconcile_for_a_handover(
    State(reconciliations): ReconciliationService,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_HANDOVER_RECONCILIATION_ROUTE)?;
        let handover = handover_of(body::read(&headers, &body)?)?;
        let Some(seat) = reconciliations.lift_seat() else {
            return Err(Refused::Overloaded(
                Rejection::new(
                    "PAYOUT_LIFT_IN_PROGRESS",
                    "A lift of a block of the ledger reads the ledger on this instance, so the ledger was not read for the handover. Send it again after the seconds of Retry-After.",
                ),
                reconciliations.timing().on_demand_budget,
            ));
        };
        let read = tokio::spawn(async move {
            let read = reconciliations.read_for_a_handover(&handover).await;
            drop(seat);
            read
        });
        let (run_id, ended) = read
            .await
            .map_err(|_| Refused::Failed)?
            .map_err(|_| Refused::Failed)?;
        Ok(match ended {
            crate::application::Ended::Kept(outcome, result) => HandoverRunDetail {
                run_id,
                outcome: outcome.name(),
                result: result.name(),
            },
            crate::application::Ended::Fenced => HandoverRunDetail {
                run_id,
                outcome: crate::domain::RunOutcome::Abandoned.name(),
                result: crate::domain::ControlResult::Incomplete.name(),
            },
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoveredSent {
    command_key: String,
    block_id: i64,
    scope: String,
    merchant_id: Option<String>,
    cause: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationSent {
    #[serde(flatten)]
    handover: HandoverSent,
    environment: Option<String>,
    run_id: Option<i64>,
    evidence_max_age_seconds: Option<i32>,
    #[serde(default)]
    empty_ledger_accepted: bool,
    covered: Option<Vec<CoveredSent>>,
    preflight: Option<serde_json::Value>,
}

async fn activate_payout_control(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_ACTIVATION_ROUTE)?;
        let PayoutCommand { key, by, .. } = payout_command(&headers, &body)?;
        let ActivationSent {
            handover,
            environment,
            run_id,
            evidence_max_age_seconds,
            empty_ledger_accepted,
            covered,
            preflight,
        } = body::read(&headers, &body)?;
        let handover = handover_of(handover)?;
        let environment = environment
            .filter(|environment| {
                (1..=64).contains(&environment.len())
                    && environment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            })
            .ok_or_else(|| handover_field("environment"))?;
        let run_id = run_id
            .filter(|run| *run > 0)
            .ok_or_else(|| handover_field("runId"))?;
        let evidence_max_age_seconds = evidence_max_age_seconds
            .filter(|age| (SHORTEST_EVIDENCE_AGE..=LONGEST_EVIDENCE_AGE).contains(age))
            .ok_or_else(|| {
                Rejection::new(
                    "INVALID_EVIDENCE_MAX_AGE",
                    format!(
                        "Send evidenceMaxAgeSeconds from {SHORTEST_EVIDENCE_AGE} to {LONGEST_EVIDENCE_AGE}."
                    ),
                )
            })?;
        let covered: Vec<Covered> = covered
            .filter(|covered| covered.len() <= MOST_COVERED)
            .ok_or_else(|| handover_field("covered"))?
            .into_iter()
            .map(|item| Covered {
                key: item.command_key,
                block_id: item.block_id,
                scope: item.scope,
                merchant_id: item.merchant_id,
                cause: item.cause,
            })
            .collect();
        let preflight = preflight
            .filter(serde_json::Value::is_object)
            .ok_or_else(|| handover_field("preflight"))?;
        let activated = async {
            let mut transaction = pool.begin().await?;
            let activated = payout_control::activate(
                &mut transaction,
                &Activate {
                    key: &key,
                    cutover_id: handover.cutover_id,
                    source_digest: &handover.source_digest,
                    environment: &environment,
                    run_id,
                    evidence_max_age_seconds,
                    empty_ledger_accepted,
                    by: &by,
                    covered: &covered,
                    preflight: &preflight,
                },
            )
            .await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(activated)
        };
        match activated.await.map_err(store_failed)? {
            Activated::Enforced(kept) => Ok(ActivationDetail::from(kept)),
            Activated::OtherActivation => Err(Refused::Conflict(already_enforced())),
            Activated::NotCurrent(why) => Err(Refused::Conflict(Rejection::new(
                "ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION",
                format!(
                    "The run named is not a reconciliation of the ledger that this handover asked for, that saw the payout control as it is now and that is young enough ({}). Nothing changed. Ask for a new reconciliation of the handover and send its runId.",
                    why.name()
                ),
            ))),
            Activated::NotCovered(command) => Err(Refused::Conflict(Rejection::new(
                "HANDOVER_NOT_COVERED",
                format!(
                    "The imported stop {command} is not covered by an open block of the same scope and cause that the list names. Nothing changed."
                ),
            ))),
            Activated::NotInForce => Err(Refused::Conflict(Rejection::new(
                "ACTIVATION_NOT_IN_FORCE",
                "This handover enforced the payout control, and the control is not enforced now or has another incarnation, so the activation that was kept is not answered as done. Nothing changed. Follow the recovery of the payout control.",
            ))),
            Activated::NotCommitted => Err(Refused::Unavailable(Rejection::new(
                "PAYOUT_COMMAND_NOT_COMMITTED",
                "The control row of the payouts was not given in time, so the command was not committed and nothing changed. Send it again under the same commandKey.",
            ))),
            Activated::NoControl => Err(Refused::Unavailable(payout_control_not_read())),
        }
    };
    answered(uri.path(), answer.await)
}

async fn lift_payout_block(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    Path(block_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_LIFT_ROUTE)?;
        let PayoutCommand { key, by, sent } = payout_command(&headers, &body)?;
        let block_id = block_id_of(&block_id)?;
        let incarnation = sent
            .incarnation
            .read()?
            .and_then(|incarnation| Uuid::parse_str(&incarnation).ok());
        let seen = match (sent.revision.read()?, incarnation) {
            (Some(revision), Some(incarnation)) => Control {
                incarnation,
                revision,
            },
            _ => {
                return Err(Refused::from(Rejection::new(
                    "INVALID_CONTROL_SEEN",
                    "Send the revision and the incarnation of the payout control as they were read for this lift.",
                )));
            }
        };
        let lifted = async {
            let mut transaction = pool.begin().await?;
            let lifted = payout_control::lift(
                &mut transaction,
                &Lift {
                    key: &key,
                    block_id,
                    seen,
                    by: &by,
                },
            )
            .await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(lifted)
        };
        payout_command_answer(lifted.await.map_err(store_failed)?)
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutBlockDetail {
    block_id: i64,
    scope: String,
    merchant_id: Option<String>,
    cause: String,
    opened_at: String,
    opened_revision: i64,
    last_observed_revision: i64,
    staff: Option<String>,
    reason_code: Option<String>,
    reason: Option<String>,
    reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    imported: Option<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivationDetail {
    activation_key: String,
    cutover_id: String,
    source_digest: String,
    environment: String,
    incarnation: String,
    activation_revision: i64,
    run_id: i64,
    evidence_max_age_seconds: i32,
    activated_at: String,
}

impl From<Activation> for ActivationDetail {
    fn from(kept: Activation) -> Self {
        Self {
            activation_key: kept.activation_key,
            cutover_id: kept.cutover_id.to_string(),
            source_digest: kept.source_digest,
            environment: kept.environment,
            incarnation: kept.incarnation.to_string(),
            activation_revision: kept.activation_revision,
            run_id: kept.run_id,
            evidence_max_age_seconds: kept.evidence_max_age_seconds,
            activated_at: text(kept.activated_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutControlDetail {
    incarnation: String,
    revision: i64,
    algorithm_version: i32,
    enforced_since: Option<String>,
    evidence_max_age_seconds: Option<i32>,
    evidence_read_at: Option<String>,
    runs_past_their_deadline: i64,
    blocks: Vec<PayoutBlockDetail>,
    activation: Option<ActivationDetail>,
}

async fn payout_control_read(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        payout_control_caller(&headers, PAYOUT_CONTROL_ROUTE)?;
        let read = async {
            let mut transaction = pool.begin().await?;
            payout_control::read(&mut transaction).await
        };
        let WholeControl {
            control,
            blocks,
            activation,
        } = read
            .await
            .map_err(store_failed)?
            .ok_or_else(|| Refused::Unavailable(payout_control_not_read()))?;
        Ok(PayoutControlDetail {
            incarnation: control.incarnation.to_string(),
            revision: control.revision,
            algorithm_version: control.algorithm_version,
            enforced_since: control.enforced_since.map(text),
            evidence_max_age_seconds: control.evidence_max_age_seconds,
            evidence_read_at: control.evidence_read_at.map(text),
            runs_past_their_deadline: control.runs_past_their_deadline,
            blocks: blocks
                .into_iter()
                .map(|block: OpenBlock| PayoutBlockDetail {
                    block_id: block.block_id,
                    scope: block.scope,
                    merchant_id: block.merchant_id,
                    cause: block.cause,
                    opened_at: text(block.opened_at),
                    opened_revision: block.opened_revision,
                    last_observed_revision: block.last_observed_revision,
                    staff: block.staff,
                    reason_code: block.reason_code,
                    reason: block.reason,
                    reference: block.reference,
                    imported: block.imported,
                })
                .collect(),
            activation: activation.map(ActivationDetail::from),
        })
    };
    answered(uri.path(), answer.await)
}

pub fn staff_routes(staff: Arc<StaffActions>) -> Router {
    Router::new()
        .route("/money/reviews/{requestId}/resolve", post(resolve_review))
        .route("/ledger/adjustment-requests", post(ask_adjustment))
        .route("/ledger/clearing/direct-top-ups", get(open_direct_top_ups))
        .route("/ledger/open-items", get(open_items))
        .route("/ledger/open-holds", get(open_holds))
        .route("/ledger/entries-not-posted", get(entries_not_posted))
        .route(
            "/ledger/entries-not-posted/{defectId}/close",
            post(close_entry_not_posted),
        )
        .route(
            "/ledger/open-holds/{holdKey}/release",
            post(release_hold_by_staff),
        )
        .route("/ledger/wallets/reserved/recount", post(recount_reserved))
        .route(
            "/ledger/clearing/direct-top-ups/{requestId}/settle",
            post(settle_direct_top_up),
        )
        .route(
            "/ledger/account-balances/recount",
            post(recount_balance_row),
        )
        .route(ALONE_ROUTE, post(record_alone))
        .route("/ledger/bank-claims/answer", post(answer_bank_claim))
        .route("/ledger/bank-claims/paid-twice", post(claim_paid_twice))
        .route("/ledger/bank-claims/recover", post(recover_bank_claim))
        .with_state(staff)
}

type Staff = State<Arc<StaffActions>>;

fn evidence_required() -> Response {
    EVIDENCE_REQUIRED.answer(StatusCode::BAD_REQUEST)
}

async fn gated(
    staff: &StaffActions,
    action: AloneAction<'_>,
    new: impl FnOnce(Needed, Why) -> NewApproval,
) -> Option<Response> {
    gated_on(staff, action, new, false).await
}

async fn opened_while_top_ups_kept(
    staff: &StaffActions,
    new: &NewApproval,
) -> Result<Option<Opened>, sqlx::Error> {
    let mut transaction = staff.money.store().pool().begin().await?;
    if retired_until_the_commit(&mut transaction).await? {
        return Ok(None);
    }
    let opened = open_in(&mut transaction, new).await?;
    transaction.commit().await?;
    Ok(Some(opened))
}

async fn gated_on(
    staff: &StaffActions,
    action: AloneAction<'_>,
    new: impl FnOnce(Needed, Why) -> NewApproval,
    of_an_old_top_up: bool,
) -> Option<Response> {
    match staff.approvals.book.open_on(action.subject).await {
        Ok(None) => {}
        Ok(Some(_)) => return Some(APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT)),
        Err(_) => {
            return Some(default_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "approvals",
            ));
        }
    }
    let Gate::NeedsApproval(needed, why) = gate(staff.tiers, &staff.alone, &action).await else {
        return None;
    };
    let new = new(needed, why);
    let opened = if of_an_old_top_up {
        opened_while_top_ups_kept(staff, &new).await
    } else {
        staff.approvals.book.open(&new).await.map(Some)
    };
    Some(match opened {
        Ok(Some(Opened::Waiting(request))) => waiting_answer(&request),
        Ok(Some(Opened::AlreadyOpen(_))) => APPROVAL_ALREADY_OPEN.answer(StatusCode::CONFLICT),
        Ok(None) => (StatusCode::CONFLICT, Json(top_ups_retired())).into_response(),
        Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, "approvals"),
    })
}

fn asked_by(headers: &HeaderMap) -> Option<String> {
    staff_named(headers)
        .map(crate::ledger::staff_named)
        .or_else(|| service_named(headers).map(str::to_owned))
}

fn staff_reason_of(reason: &Reason) -> StaffReason {
    StaffReason {
        code: reason.code.name(),
        note: reason.note.clone(),
        reference: reason.reference.clone(),
        staff: reason.staff.clone(),
    }
}

fn clearing_item_not_open() -> Refused {
    Refused::Conflict(Rejection::new(
        "CLEARING_ITEM_NOT_OPEN",
        "No direct top-up with that request id is open in the clearing account. It was settled, or it never was a direct top-up.",
    ))
}

fn store_failed(failure: sqlx::Error) -> Refused {
    jaypay_common::database::noted(&failure);
    Refused::Failed
}

fn correction_failed(failure: sqlx::Error) -> Refused {
    if payout_control::not_held(&failure) {
        return Refused::Unavailable(control_not_held_for_a_correction());
    }
    store_failed(failure)
}

fn adjustment_failed(failure: sqlx::Error, path: &str) -> Response {
    if payout_control::not_held(&failure) {
        return answered::<()>(
            path,
            Err(Refused::Unavailable(control_not_held_for_a_correction())),
        );
    }
    jaypay_common::database::noted(&failure);
    default_error(StatusCode::INTERNAL_SERVER_ERROR, path)
}

fn control_not_held_for_a_correction() -> Rejection {
    Rejection::new(
        "PAYOUT_CONTROL_NOT_READ",
        "The control row of the payouts was not held, so nothing was changed. Send the same request again.",
    )
}

fn older_than(pairs: &[(String, String)]) -> Result<i64, Refused> {
    match single(pairs, "olderThanSeconds") {
        Ok(None) => Ok(0),
        Ok(Some(seconds)) => seconds.parse::<u32>().map(i64::from).map_err(|_| ()),
        Err(()) => Err(()),
    }
    .map_err(|()| {
        Refused::from(Rejection::new(
            "INVALID_AGE",
            "Send olderThanSeconds once, as a whole number of seconds from 0.",
        ))
    })
}

async fn open_items(
    State(staff): Staff,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let account = single(&pairs, "account")
            .ok()
            .flatten()
            .and_then(AccountType::named)
            .filter(|account| approvals::WITH_OPEN_ITEMS.contains(account))
            .ok_or_else(|| {
                Refused::from(Rejection::new(
                    "INVALID_ACCOUNT_OF_OPEN_ITEMS",
                    "Send account once, as BANK_TRANSFER_CLEARING, DIRECT_TOP_UP_CLEARING or RECHARGE_SUSPENSE.",
                ))
            })?;
        let older_than = older_than(&pairs)?;
        let pool = staff.money.store().pool();
        if sends_no_page(&pairs) {
            let items = approvals::open_items(pool, account, older_than)
                .await
                .map_err(store_failed)?;
            return Ok(json!(items));
        }
        let page: QueuePage<approvals::OpenItemKey> =
            QueuePage::asked(&pairs).map_err(Refused::Answered)?;
        let found = approvals::open_items_after(
            pool,
            account,
            older_than,
            page.after.as_ref(),
            page.one_more(),
        )
        .await
        .map_err(store_failed)?;
        let total = approvals::count_open_items(pool, account, older_than)
            .await
            .map_err(store_failed)?;
        let queued = page.cut(found, approvals::open_item_mark);
        Ok(json!({ "openItems": queued.items, "nextAfter": queued.next_after, "total": total }))
    };
    answered(uri.path(), answer.await)
}

async fn open_holds(
    State(staff): Staff,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let owner = single(&pairs, "accountOwner")
            .ok()
            .filter(|owner| owner.is_none_or(crate::domain::well_formed_number))
            .ok_or_else(|| {
                Refused::from(Rejection::new(
                    "INVALID_OWNER_OF_HOLDS",
                    "Send accountOwner once, as the number of a member or of a merchant, or not at all.",
                ))
            })?;
        let kind = single(&pairs, "accountType")
            .ok()
            .and_then(|kind| match kind {
                None => Some(None),
                Some(kind) => AccountType::named(kind)
                    .filter(|kind| kind.reserves_holds())
                    .map(Some),
            })
            .ok_or_else(|| {
                Refused::from(Rejection::new(
                    "INVALID_OWNER_OF_HOLDS",
                    "Send accountType once, as WALLET or MERCHANT_PAYABLES, or not at all.",
                ))
            })?;
        let listed = async {
            let mut connection = staff.money.store().pool().acquire().await?;
            holds::open_holds(&mut connection, kind, owner).await
        };
        listed.await.map_err(store_failed)
    };
    answered(uri.path(), answer.await)
}

async fn entries_not_posted(State(staff): Staff, uri: Uri) -> Response {
    let listed = crate::adapter::defects::newest(staff.money.store().pool())
        .await
        .map_err(store_failed);
    answered(uri.path(), listed)
}

async fn close_entry_not_posted(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    Path(defect_id): Path<String>,
    body: Bytes,
) -> Response {
    use crate::adapter::defects::{Closed, close};

    let answer = async {
        let acting = acting(&headers, &body)?;
        let not_found = || {
            Refused::NotFound(Rejection::new(
                "ENTRY_NOT_POSTED_NOT_FOUND",
                "No entry that was not posted has that id.",
            ))
        };
        let id = defect_id.parse::<i64>().map_err(|_| not_found())?;
        let by = staff_reason_of(&acting.reason);
        match close(staff.money.store().pool(), id, &by)
            .await
            .map_err(store_failed)?
        {
            Closed::Closed => Ok(EntryNotPostedClosed { defect_id: id }),
            Closed::ClosedBefore => Err(Refused::Conflict(Rejection::new(
                "ENTRY_NOT_POSTED_CLOSED",
                "A staff member closed it before. Nothing was changed.",
            ))),
            Closed::NotFound => Err(not_found()),
        }
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryNotPostedClosed {
    defect_id: i64,
}

pub async fn note_entries_not_posted(
    State(pool): State<sqlx::PgPool>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let met_at = format!("{} {}", request.method(), request.uri().path());
    let mut answer = next.run(request).await;
    if let Some(defect) = answer.extensions_mut().remove::<crate::domain::NotPosted>() {
        crate::adapter::defects::note(&pool, &defect, &met_at).await;
    }
    answer
}

async fn release_hold_by_staff(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    Path(hold_key): Path<String>,
    body: Bytes,
) -> Response {
    let pool = staff.money.store().pool();
    let answer = async {
        let acting = acting(&headers, &body)?;
        a_key_a_hold_can_have(&hold_key)?;
        let by = staff_reason_of(&acting.reason);
        let released = async {
            let mut transaction = pool.begin().await?;
            let released = holds::release_by_staff(&mut transaction, &hold_key, &by).await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(released)
        };
        match released.await.map_err(store_failed)? {
            holds::ReleasedByStaff::Released(hold) => Ok(hold),
            holds::ReleasedByStaff::NotOpen(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_NOT_OPEN",
                format!("The hold is {} and is not released.", hold.status),
            ))),
            holds::ReleasedByStaff::NotPastItsTime(hold) => Err(Refused::Conflict(Rejection::new(
                "HOLD_NOT_PAST_ITS_TIME",
                format!(
                    "The hold expires at {} and its service can still capture it. It is not released.",
                    hold.expires_at
                ),
            ))),
            holds::ReleasedByStaff::ReservesLess { reserved, hold } => {
                Err(Refused::Conflict(Rejection::new(
                    "RESERVED_LESS_THAN_THE_HOLD",
                    if hold.account_type == AccountType::Wallet.name() {
                        format!(
                            "The wallet reserves {reserved} and the hold sets aside {}. Count what the wallet reserves again, then release the hold.",
                            hold.remaining
                        )
                    } else {
                        format!(
                            "The account reserves {reserved} and the hold sets aside {}. Count the balance row of the account again, then release the hold.",
                            hold.remaining
                        )
                    },
                )))
            }
            holds::ReleasedByStaff::NotFound => Err(hold_not_found()),
        }
    };
    answered(uri.path(), answer.await)
}

async fn recount_reserved(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let pool = staff.money.store().pool();
    let answer = async {
        let acting = acting(&headers, &body)?;
        let member = acting
            .sent
            .membership_id
            .read()
            .ok()
            .flatten()
            .filter(|member| {
                crate::domain::well_formed_number(member)
                    && !(member.len() > 1 && member.starts_with('0'))
            })
            .and_then(|member| member.parse::<i64>().ok())
            .ok_or_else(|| {
                Refused::Rejected(Rejection::new(
                    "INVALID_WALLET_TO_RECOUNT",
                    "Send the membershipId of the wallet, as a string of digits without leading zeros.",
                ))
            })?;
        let by = staff_reason_of(&acting.reason);
        let recounted = async {
            let mut transaction = pool.begin().await?;
            let recounted = holds::recount_reserved(&mut transaction, member, &by).await?;
            transaction.commit().await?;
            Ok::<_, sqlx::Error>(recounted)
        };
        match recounted.await.map_err(store_failed)? {
            holds::Recount::Recounted(recounted) => Ok(recounted),
            holds::Recount::NotDifferent => Err(Refused::Conflict(Rejection::new(
                "RESERVED_NOT_DIFFERENT",
                "The wallet reserves what its open holds set aside. Nothing was changed.",
            ))),
            holds::Recount::NoWallet => Err(Refused::NotFound(Rejection::new(
                "WALLET_NOT_FOUND",
                "That member has no wallet.",
            ))),
        }
    };
    answered(uri.path(), answer.await)
}

async fn open_direct_top_ups(
    State(staff): Staff,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let older_than = older_than(&pairs)?;
        let pool = staff.money.store().pool();
        if sends_no_page(&pairs) {
            let items = approvals::open_direct_top_ups(pool, older_than)
                .await
                .map_err(store_failed)?;
            return Ok(json!(items));
        }
        let page: QueuePage<String> = QueuePage::asked(&pairs).map_err(Refused::Answered)?;
        let found = approvals::open_direct_top_ups_after(
            pool,
            older_than,
            page.after.as_ref(),
            page.one_more(),
        )
        .await
        .map_err(store_failed)?;
        let total = approvals::count_open_direct_top_ups(pool, older_than)
            .await
            .map_err(store_failed)?;
        let queued = page.cut(found, approvals::open_direct_top_up_mark);
        Ok(json!({ "directTopUps": queued.items, "nextAfter": queued.next_after, "total": total }))
    };
    answered(uri.path(), answer.await)
}

async fn recount_balance_row(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let pool = staff.money.store().pool();
    let answer = async {
        let acting = acting(&headers, &body)?;
        let kind = acting.sent.account_type.read().ok().flatten();
        let owner = acting.sent.account_owner.read().ok().flatten();
        let currency = match acting.sent.currency.read() {
            Ok(None) => Some(CURRENCY.to_owned()),
            Ok(Some(currency)) => Some(currency),
            Err(_) => None,
        }
        .filter(|currency| currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_uppercase()));
        let account = kind
            .as_deref()
            .and_then(AccountType::named)
            .filter(|kind| kind.keeps_a_balance_row())
            .and_then(|kind| Account::new(kind, owner.as_deref().unwrap_or_default()));
        let (Some(account), Some(currency)) = (account, currency) else {
            return Err(Refused::Rejected(Rejection::new(
                "INVALID_ACCOUNT_TO_RECOUNT",
                "Send the accountType MERCHANT_PAYABLES, the accountOwner, and the currency as three capital letters or not at all. Only an account with a balance row is counted again.",
            )));
        };
        let by = staff_reason_of(&acting.reason);
        let written = async {
            let mut transaction = pool.begin().await?;
            payout_control::corrected(&mut transaction).await?;
            let recounted =
                balance_rows::recount(&mut transaction, &account, &currency, &by).await?;
            if recounted.is_some() {
                transaction.commit().await?;
            }
            Ok::<_, sqlx::Error>(recounted)
        };
        written.await.map_err(correction_failed)?.ok_or_else(|| {
            Refused::Conflict(Rejection::new(
                "ACCOUNT_BALANCE_NOT_DIFFERENT",
                "The balance row of that account is equal to the sum of its lines, and it reserves what its open holds set aside. Nothing was changed.",
            ))
        })
    };
    answered(uri.path(), answer.await)
}

async fn settle_direct_top_up(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    body: Bytes,
) -> Response {
    let pool = staff.money.store().pool();
    let answer = async {
        let acting = acting(&headers, &body)?;
        let outcome = acting
            .sent
            .outcome
            .read()?
            .as_deref()
            .and_then(approvals::ClearingOutcome::named)
            .ok_or_else(|| {
                Rejection::new(
                    "SETTLEMENT_OUTCOME_UNKNOWN",
                    "Send the outcome RECEIVED_BY_THE_BANK, when the statement of the bank shows the money, or WRITTEN_OFF, when the money never came.",
                )
            })?;
        if acting.reason.reference.is_none() {
            return Ok(Err(evidence_required()));
        }
        let open = async {
            let mut connection = pool.acquire().await?;
            approvals::open_amount_of_direct_top_up(&mut connection, &request_id).await
        };
        let Some(amount) = open.await.map_err(store_failed)? else {
            return Err(clearing_item_not_open());
        };
        let by = staff_reason_of(&acting.reason);
        let subject = format!("money:direct-top-up:{request_id}");
        let action = AloneAction {
            staff: &by.staff,
            amount,
            service: approvals::SERVICE,
            action: approvals::SETTLE_DIRECT_TOP_UP,
            subject: &subject,
        };
        if let Some(waiting) = gated(&staff, action, |needed, why| NewApproval {
            action: approvals::SETTLE_DIRECT_TOP_UP,
            subject: subject.clone(),
            amount,
            needed,
            why,
            reason: by.clone(),
            detail: json!({"requestId": request_id, "outcome": outcome.name()}),
        })
        .await
        {
            return Ok(Err(waiting));
        }
        let written = async {
            let mut transaction = pool.begin().await?;
            let settled =
                approvals::settle_direct_top_up(&mut transaction, &request_id, outcome, &by, None)
                    .await?;
            if settled.is_some() {
                transaction.commit().await?;
            }
            Ok::<_, sqlx::Error>(settled)
        };
        match written.await.map_err(correction_failed)? {
            Some(settled) => Ok(Ok(settled)),
            None => Err(clearing_item_not_open()),
        }
    };
    match answer.await {
        Ok(Ok(settled)) => Json(settled).into_response(),
        Ok(Err(waiting)) => waiting,
        Err(refused) => refused.answer(uri.path()),
    }
}

async fn ask_adjustment(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    adjustment_asked(&staff, uri.path(), &headers, &body).await
}

fn adjustment_request_id(sent: &Sent<String>) -> Option<Uuid> {
    let Sent::As(text) = sent else {
        return None;
    };
    Uuid::parse_str(text)
        .ok()
        .filter(|id| id.hyphenated().to_string() == text.to_ascii_lowercase())
}

fn invalid_adjustment(message: &'static str) -> Refused {
    Refused::Rejected(Rejection::new("INVALID_ADJUSTMENT", message))
}

async fn adjustment_asked(
    staff: &StaffActions,
    path: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let acting = match acting(headers, body) {
        Ok(acting) => acting,
        Err(refused) => return refused.answer(path),
    };
    if acting.reason.reference.is_none() {
        return evidence_required();
    }
    let Some(request_id) = adjustment_request_id(&acting.sent.request_id) else {
        return invalid_adjustment(
            "Send the requestId of the adjustment, a UUID made once for it and sent again with every copy.",
        )
        .answer(path);
    };
    let incident = acting.sent.incident.read().ok().flatten();
    let Some(adjustment) = acting
        .sent
        .lines
        .read()
        .ok()
        .flatten()
        .map(trimmed_owners)
        .and_then(|lines| Adjustment::read(lines, incident))
    else {
        return invalid_adjustment(
            "Send the incident, 1 to 200 characters, and 2 to 20 lines of accountType, accountOwner and a whole amount other than 0 that add up to 0. A debit is positive.",
        )
        .answer(path);
    };
    let asked = AdjustmentAsked {
        request_id,
        adjustment,
        by: staff_reason_of(&acting.reason),
    };
    let pool = staff.money.store().pool();
    match adjustment_requests::ask(pool, staff.tiers, &asked).await {
        Ok(Answer::Recorded(adjusted)) => (StatusCode::CREATED, Json(adjusted)).into_response(),
        Ok(Answer::Opened(request)) => waiting_answer(&request),
        Ok(Answer::StillWaiting(approval_id)) => {
            match staff.approvals.book.find(approval_id).await {
                Ok(Some(request)) => waiting_answer(&request),
                Ok(None) | Err(_) => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
            }
        }
        Ok(Answer::Ended) => Refused::Conflict(Rejection::new(
            "ADJUSTMENT_REQUEST_ENDED",
            "The approval of this request ended without an adjustment. Send a new requestId to ask again.",
        ))
        .answer(path),
        Ok(Answer::UsedForAnother) => Refused::Conflict(Rejection::new(
            "REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT",
            "This requestId was sent with another adjustment or by another staff member. Send the first one again, or a new requestId for a new adjustment.",
        ))
        .answer(path),
        Ok(Answer::Held) => Refused::Conflict(Rejection::new(
            MERCHANT_MONEY_HELD,
            "The adjustment takes what an open hold set aside of what the merchant is owed, so it was not recorded.",
        ))
        .answer(path),
        Ok(Answer::Inconsistent(_)) => Refused::Unavailable(Rejection::new(
            "ADJUSTMENT_REQUEST_INCONSISTENT",
            "What the ledger keeps of this request does not agree, so nothing was posted. Do not send it again; an operator checks the request first.",
        ))
        .answer(path),
        Err(failure) => adjustment_failed(failure, path),
    }
}

fn trimmed_owners(lines: Vec<AdjustmentLine>) -> Vec<AdjustmentLine> {
    lines
        .into_iter()
        .map(|line| AdjustmentLine {
            account_owner: line.account_owner.trim().to_owned(),
            ..line
        })
        .collect()
}

async fn record_alone(State(staff): Staff, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    if service_named(&headers).is_none() {
        return SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    }
    let answer = async {
        let sent: AloneSent = body::read(&headers, &body)?;
        let text = |field: Sent<String>| {
            field
                .read()
                .ok()
                .flatten()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty() && value.chars().count() <= 255)
        };
        let whole = |field: Sent<Whole>| {
            field
                .read()
                .ok()
                .flatten()
                .and_then(|value| value.from_zero_up_to(AMOUNT_MAX.unsigned_abs()))
                .and_then(|value| i64::try_from(value).ok())
        };
        let (Some(by), Some(service), Some(action), Some(subject), Some(amount), Some(limit)) = (
            text(sent.staff),
            text(sent.service),
            text(sent.action),
            text(sent.subject),
            whole(sent.amount),
            whole(sent.limit),
        ) else {
            return Err(Refused::Rejected(Rejection::new(
                "INVALID_ALONE_ACTION",
                "Send the staff, service, action, subject, amount and limit of the action taken alone.",
            )));
        };
        staff
            .alone
            .record(
                &AloneAction {
                    staff: &by,
                    amount,
                    service: &service,
                    action: &action,
                    subject: &subject,
                },
                limit,
            )
            .await
            .map_err(|_| Refused::Failed)
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimAnswered {
    request_id: String,
    status: &'static str,
}

async fn answer_bank_claim(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let sent: ClaimSent = body::read(&headers, &body)?;
        let debit = request_id(sent.request_id.read()?)?;
        let bank_paid = match sent.bank_paid.read() {
            Ok(Some(bank_paid)) => bank_paid,
            _ => {
                return Err(Refused::Rejected(Rejection::new(
                    "INVALID_BANK_ANSWER",
                    "Send bankPaid true when the bank paid the transfer, false when it did not.",
                )));
            }
        };
        let caller = asked_by(&headers);
        match staff
            .money
            .answer_bank_claim(caller.as_deref(), &debit, bank_paid)
            .await
        {
            Ok(status) => Ok(ClaimAnswered {
                request_id: debit,
                status: status.name(),
            }),
            Err(ClaimFailed::NotFound) => Err(Refused::Conflict(Rejection::new(
                "NO_BANK_CLAIM",
                "No refund ahead of the bank waits for the answer of this transfer.",
            ))),
            Err(ClaimFailed::AnsweredOtherwise(status)) => Err(Refused::Conflict(Rejection::new(
                "BANK_CLAIM_ANSWERED_OTHERWISE",
                format!(
                    "The claim was already answered as {}, so nothing changed.",
                    status.name()
                ),
            ))),
            Err(ClaimFailed::NotPosted(defect)) => Err(Refused::Defect(defect)),
            Err(ClaimFailed::StoreFailed) => Err(Refused::Failed),
        }
    };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaidTwiceSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    payment_id: Sent<String>,
    #[serde(default)]
    merchant_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
}

async fn claim_paid_twice(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let sent: PaidTwiceSent = body::read(&headers, &body)?;
        let paid = PaidTwice {
            debit_request_id: request_id(sent.request_id.read()?)?,
            payment_id: payment_id(sent.payment_id.read()?)?,
            merchant_id: member_number(sent.merchant_id.read()?, "merchantId")?,
            amount: amount(sent.amount.read()?)?,
        };
        let refused = |error: &'static str, message: &'static str| {
            Err(Refused::Conflict(Rejection::new(error, message)))
        };
        let caller = asked_by(&headers);
        match staff
            .money
            .claim_payout_paid_twice(caller.as_deref(), &paid)
            .await
        {
            Ok(status) => Ok(ClaimAnswered {
                request_id: paid.debit_request_id,
                status: status.name(),
            }),
            Err(PaidTwiceFailed::PayoutNotConfirmed) => refused(
                "PAYOUT_NOT_CONFIRMED",
                "The ledger holds no confirmed payout of this payment, so a second transfer is not booked yet.",
            ),
            Err(PaidTwiceFailed::NotTheAmount) => refused(
                "NOT_THE_AMOUNT_OF_THE_PAYOUT",
                "The amount is not what the payout of this payment sent to the bank.",
            ),
            Err(PaidTwiceFailed::NotTheMerchant) => refused(
                "NOT_THE_MERCHANT_OF_THE_PAYOUT",
                "The payout of this payment went to another merchant.",
            ),
            Err(PaidTwiceFailed::RecordedOtherwise) => refused(
                "REQUEST_ID_REUSED",
                "This requestId was already used for a different transfer.",
            ),
            Err(PaidTwiceFailed::NotPosted(defect)) => Err(Refused::Defect(defect)),
            Err(PaidTwiceFailed::StoreFailed) => Err(Refused::Failed),
        }
    };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoveredSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    staff: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

async fn recover_bank_claim(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let sent: RecoveredSent = body::read(&headers, &body)?;
        let debit = request_id(sent.request_id.read()?)?;
        let named = sent.staff.read().ok().flatten();
        let reason = reason_of(sent.reason, named.as_deref()).map_err(Refused::Answered)?;
        if reason.reference.is_none() {
            return Err(Refused::Answered(Box::new(evidence_required())));
        }
        let reason = Reason {
            code: ReasonCode::named(reason.code).ok_or(Refused::Failed)?,
            note: reason.note,
            reference: reason.reference,
            staff: reason.staff,
        };
        match staff.money.recover_bank_claim(&debit, &reason).await {
            Ok(status) => Ok(ClaimAnswered {
                request_id: debit,
                status: status.name(),
            }),
            Err(ClaimFailed::NotFound) => Err(Refused::Conflict(Rejection::new(
                "NO_BANK_CLAIM",
                "No claim is kept for this transfer.",
            ))),
            Err(ClaimFailed::AnsweredOtherwise(status)) => Err(Refused::Conflict(Rejection::new(
                "BANK_CLAIM_NOT_RECOVERABLE",
                format!(
                    "The claim is {}, and only a claim the bank paid can be recovered.",
                    status.name()
                ),
            ))),
            Err(ClaimFailed::NotPosted(defect)) => Err(Refused::Defect(defect)),
            Err(ClaimFailed::StoreFailed) => Err(Refused::Failed),
        }
    };
    answered(uri.path(), answer.await)
}

async fn resolve_review(
    State(staff): Staff,
    uri: Uri,
    headers: HeaderMap,
    Path(request_id): Path<String>,
    body: Bytes,
) -> Response {
    let money = &staff.money;
    let answer = async {
        let acting = acting(&headers, &body)?;
        let resolution = acting
            .sent
            .outcome
            .read()?
            .as_deref()
            .and_then(Resolution::named)
            .ok_or_else(|| {
                Rejection::new(
                    "REVIEW_OUTCOME_UNKNOWN",
                    "Send the outcome REFUNDED, when the bank refunded the charge or never made it, or CHARGED, when the bank kept it.",
                )
            })?;
        if acting.reason.reference.is_none() {
            return Ok(Err(evidence_required()));
        }
        let change = match money.may_resolve(&request_id, resolution).await {
            Ok(change) => change,
            Err(failed) => return Err(Refused::from(failed)),
        };
        let by = staff_reason_of(&acting.reason);
        let subject = format!("money:review:{request_id}");
        let action = AloneAction {
            staff: &by.staff,
            amount: change.amount,
            service: approvals::SERVICE,
            action: approvals::RESOLVE_REVIEW,
            subject: &subject,
        };
        if let Some(waiting) = gated_on(
            &staff,
            action,
            |needed, why| NewApproval {
                action: approvals::RESOLVE_REVIEW,
                subject: subject.clone(),
                amount: change.amount,
                needed,
                why,
                reason: by.clone(),
                detail: json!({"requestId": request_id, "outcome": resolution.name()}),
            },
            true,
        )
        .await
        {
            return Ok(Err(waiting));
        }
        money
            .resolve_review(&request_id, resolution, &acting.reason, None)
            .await?;
        Ok(Ok(ReviewActed {
            request_id,
            outcome: resolution.name(),
        }))
    };
    match answer.await {
        Ok(Ok(acted)) => Json(acted).into_response(),
        Ok(Err(waiting)) => waiting,
        Err(refused) => refused.answer(uri.path()),
    }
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

async fn set_message_aside(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let named = money.set_message_aside(&message_id, &acting.reason).await?;
        Ok(MessageCancelled {
            message_id: named.message_id,
            request_id: named.request_id,
            outcome: MESSAGE_SET_ASIDE,
        })
    };
    answered(uri.path(), answer.await)
}

async fn send_message_again(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let acting = acting(&headers, &body)?;
        let named = money
            .send_message_again(&message_id, &acting.reason)
            .await?;
        Ok(MessageCancelled {
            message_id: named.message_id,
            request_id: named.request_id,
            outcome: MESSAGE_WAITING,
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
    recorded: &'static str,
    debit_request_id: Option<String>,
    entry_key: String,
    currency: &'static str,
    owed: i64,
    offset: i64,
    sent: i64,
    control_revision: Option<i64>,
}

async fn record_payout(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let asked: PayoutSent = body::read(&headers, &body)?;
        let (payment, debit, merchant, sent, fee) = (
            asked.payment_id.read()?,
            asked.debit_request_id.read()?,
            asked.merchant_id.read()?,
            asked.amount.read()?,
            asked.fee.read()?,
        );
        let offset = asked.offset;
        let sent = amount(sent)?;
        let asked = PayoutRequest {
            payment_id: payment_id(payment.filter(|id| canonical_number(id)))?,
            debit_request_id: request_id(debit)?,
            merchant_id: member_number(merchant.filter(|id| canonical_number(id)), "merchantId")?,
            amount: sent,
            fee: payout_fee(fee)?,
            offset: payout_offset(offset.read()?, sent)?,
        };
        let fact = money.record_payout(service_named(&headers), &asked).await?;
        let sent = fact.obligation.sent();
        let PayoutObligation {
            payment_id,
            debit_request_id,
            merchant_id,
            owed,
            offset,
            entry_key,
            control_revision,
        } = fact.obligation;
        Ok(PayoutDetail {
            payment_id,
            merchant_id,
            amount: owed,
            recorded: fact.recorded.name(),
            debit_request_id: fact.debit_proved.then_some(debit_request_id),
            entry_key,
            currency: "KRW",
            owed,
            offset,
            sent,
            control_revision,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundDetail {
    payment_id: String,
    refund_id: String,
    entry_key: String,
    amount: i64,
    fee: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    after_payout: Option<bool>,
}

fn refund_id(value: Option<String>) -> Result<String, Rejection> {
    value
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_REFUND_ID",
                "Send the refundId as the number of the refund.",
            )
        })
}

fn refund_fee(value: Option<Whole>, amount: i64) -> Result<i64, Rejection> {
    value
        .and_then(|fee| fee.from_zero_up_to(amount.unsigned_abs()))
        .and_then(|fee| i64::try_from(fee).ok())
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_FEE",
                "Send the fee given back as a whole number from 0 to the amount.",
            )
        })
}

fn payout_offset(value: Option<Whole>, amount: i64) -> Result<i64, Rejection> {
    value
        .map_or(Some(0), |offset| {
            offset
                .from_zero_up_to(amount.unsigned_abs())
                .and_then(|offset| i64::try_from(offset).ok())
        })
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_OFFSET",
                "Send the offset kept for what the merchant owes as a whole number from 0 to the amount, or no offset.",
            )
        })
}

async fn record_refund(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    refund_recorded(money, uri, headers, body, RefundLineBy::Caller).await
}

async fn record_refund_the_ledger_decides(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    refund_recorded(money, uri, headers, body, RefundLineBy::Ledger).await
}

async fn refund_recorded(
    money: Arc<Money>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    line: RefundLineBy,
) -> Response {
    let answer = async {
        let fields: PaymentRefundSent = body::read(&headers, &body)?;
        let sent = amount(fields.amount.read()?)?;
        let asked = PaymentRefund {
            payment_id: payment_id(fields.payment_id.read()?)?,
            refund_id: refund_id(fields.refund_id.read()?)?,
            debit_request_id: request_id(fields.debit_request_id.read()?)?,
            payer_id: member_number(fields.payer_id.read()?, "payerId")?,
            merchant_id: member_number(fields.merchant_id.read()?, "merchantId")?,
            amount: sent,
            fee: refund_fee(fields.fee.read()?, sent)?,
            after_payout: fields.after_payout.read()?.unwrap_or(false),
        };
        let after_payout = money
            .record_refund(service_named(&headers), &asked, line)
            .await?;
        Ok(RefundDetail {
            after_payout: (line == RefundLineBy::Ledger).then_some(after_payout),
            entry_key: asked.key(),
            payment_id: asked.payment_id,
            refund_id: asked.refund_id,
            amount: asked.amount,
            fee: asked.fee,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundVoidSent {
    #[serde(default)]
    payment_id: Sent<String>,
    #[serde(default)]
    refund_id: Sent<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundVoidDetail {
    payment_id: String,
    refund_id: String,
    outcome: &'static str,
}

async fn void_refund(State(money): Service, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let answer = async {
        payment_caller(&headers, "POST /ledger/refunds/void")?;
        let sent: RefundVoidSent = body::read(&headers, &body)?;
        let payment_id = payment_id(sent.payment_id.read()?)?;
        let refund_id = refund_id(sent.refund_id.read()?)?;
        let voiding = money
            .void_refund(service_named(&headers), &payment_id, &refund_id)
            .await?;
        Ok(RefundVoidDetail {
            payment_id,
            refund_id,
            outcome: voiding.name(),
        })
    };
    answered(uri.path(), answer.await)
}

const TOP_UPS_NOT_FOR_THIS_SERVICE: Refusal = Refusal {
    error: "TOP_UPS_NOT_FOR_THIS_SERVICE",
    message: "Only the service that runs top-ups moves the ledger for one or asks for one.",
};

fn top_up_caller<'a>(headers: &'a HeaderMap, route: &str) -> Result<&'a str, Refused> {
    let Some(caller) = service_named(headers) else {
        return Err(Refused::Answered(Box::new(
            SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        )));
    };
    if may_call(crate::NAME, route, caller) {
        Ok(caller)
    } else {
        Err(Refused::Answered(Box::new(
            TOP_UPS_NOT_FOR_THIS_SERVICE.answer(StatusCode::FORBIDDEN),
        )))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopUpSent {
    #[serde(default)]
    membership_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    held: Sent<String>,
}

#[derive(Clone, Copy)]
enum TopUpRoute {
    Credit,
    Void,
    Hold,
    Release,
}

impl TopUpRoute {
    fn route(self) -> &'static str {
        match self {
            Self::Credit => "POST /ledger/top-ups/{requestId}/credit",
            Self::Void => "POST /ledger/top-ups/{requestId}/void",
            Self::Hold => "POST /ledger/top-ups/{requestId}/hold",
            Self::Release => "POST /ledger/top-ups/{requestId}/release",
        }
    }

    fn step(self, held: Option<Held>) -> Option<TopUpStep> {
        match (self, held) {
            (Self::Credit, None) => Some(TopUpStep::Credit),
            (Self::Credit, Some(held)) => Some(TopUpStep::CreditHeld(held)),
            (Self::Void, None) => Some(TopUpStep::Void),
            (Self::Hold, Some(held)) => Some(TopUpStep::Hold(held)),
            (Self::Release, Some(held)) => Some(TopUpStep::Release(held)),
            _ => None,
        }
    }
}

fn held_named(name: Option<String>) -> Result<Option<Held>, Rejection> {
    match name.as_deref() {
        None => Ok(None),
        Some("REFUSED_CHARGE") => Ok(Some(Held::RefusedCharge)),
        Some("REFUND_UNCONFIRMED") => Ok(Some(Held::RefundUnconfirmed)),
        Some(_) => Err(invalid_top_up_step()),
    }
}

fn invalid_top_up_step() -> Rejection {
    Rejection::new(
        "INVALID_TOP_UP_STEP",
        "Send held as REFUSED_CHARGE or REFUND_UNCONFIRMED to hold, to release, or to credit from a hold, and no held to credit or to void a pending top-up.",
    )
}

fn top_up_not_found() -> Refused {
    Refused::NotFound(Rejection::new(
        "TOP_UP_NOT_FOUND",
        "The ledger has no top-up with that requestId.",
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LedgerTopUp {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<&'static str>,
}

impl LedgerTopUp {
    fn of(change: &WalletChange, answer: Option<&'static str>) -> Self {
        Self {
            request_id: change.request_id.clone(),
            membership_id: change.membership_id.clone(),
            amount: change.amount,
            status: change.status.name(),
            answer,
        }
    }
}

#[derive(Serialize)]
struct TopUpConflict {
    error: &'static str,
    message: &'static str,
    #[serde(flatten)]
    top_up: LedgerTopUp,
}

fn top_up_conflict(error: &'static str, message: &'static str, change: &WalletChange) -> Refused {
    Refused::Answered(Box::new(
        (
            StatusCode::CONFLICT,
            Json(TopUpConflict {
                error,
                message,
                top_up: LedgerTopUp::of(change, None),
            }),
        )
            .into_response(),
    ))
}

pub struct TopUps {
    pub money: Arc<Money>,
    pub open: bool,
}

pub fn top_up_routes(top_ups: Arc<TopUps>) -> Router {
    Router::new()
        .route("/ledger/top-up-entries", get(top_up_entries_after))
        .route("/ledger/top-up-records", post(top_up_records_of))
        .route("/ledger/top-ups", get(top_ups_opened_by_the_caller))
        .route("/ledger/top-ups/{requestId}", get(top_up_of))
        .route("/ledger/top-ups/{requestId}/credit", post(credit_top_up))
        .route("/ledger/top-ups/{requestId}/void", post(void_top_up))
        .route("/ledger/top-ups/{requestId}/hold", post(hold_top_up))
        .route("/ledger/top-ups/{requestId}/release", post(release_top_up))
        .with_state(top_ups)
}

async fn carried(
    top_ups: &TopUps,
    to: TopUpRoute,
    request_id: String,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<LedgerTopUp, Refused> {
    let caller = top_up_caller(headers, to.route())?;
    if !top_ups.open {
        return Err(Refused::Conflict(Rejection::new(
            "TOP_UPS_NOT_OPEN",
            "This service does not take the steps of a top-up from another service yet. Its own saga runs every top-up until the saga moves to wallet-service.",
        )));
    }
    let request_id = self::request_id(Some(request_id))?;
    let sent: TopUpSent = body::read(headers, body)?;
    let membership_id = member_number(sent.membership_id.read()?, "membershipId")?;
    let amount = amount(sent.amount.read()?)?;
    let step = to
        .step(held_named(sent.held.read()?)?)
        .ok_or_else(invalid_top_up_step)?;
    let command = TopUpCommand::new(step, &request_id, &membership_id, amount);
    let answer = match top_ups.money.carry_top_up_asked(caller, &command).await? {
        WalletStep::Answered(answer) => answer,
        WalletStep::OpenedElsewhere => {
            return Err(Refused::Conflict(Rejection::new(
                "TOP_UP_OPENED_ELSEWHERE",
                "Another flow of money-service recorded this requestId, so only that flow moves it, and the ledger is unchanged.",
            )));
        }
    };
    match answer {
        TopUpAnswer::Now(change) => Ok(LedgerTopUp::of(&change, Some("NOW"))),
        TopUpAnswer::Before(change) => Ok(LedgerTopUp::of(&change, Some("BEFORE"))),
        TopUpAnswer::Refused(change) => Err(top_up_conflict(
            "TOP_UP_STEP_REFUSED",
            "The top-up is in a state this step does not follow, and the ledger is unchanged.",
            &change,
        )),
        TopUpAnswer::OtherContent(change) => Err(top_up_conflict(
            "REQUEST_ID_REUSED",
            "The requestId names another member, amount or kind of change, and the ledger is unchanged.",
            &change,
        )),
        TopUpAnswer::Unknown => Err(top_up_not_found()),
    }
}

async fn credit_top_up(
    State(top_ups): State<Arc<TopUps>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = carried(&top_ups, TopUpRoute::Credit, request_id, &headers, &body).await;
    answered(uri.path(), answer)
}

async fn void_top_up(
    State(top_ups): State<Arc<TopUps>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = carried(&top_ups, TopUpRoute::Void, request_id, &headers, &body).await;
    answered(uri.path(), answer)
}

async fn hold_top_up(
    State(top_ups): State<Arc<TopUps>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = carried(&top_ups, TopUpRoute::Hold, request_id, &headers, &body).await;
    answered(uri.path(), answer)
}

async fn release_top_up(
    State(top_ups): State<Arc<TopUps>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = carried(&top_ups, TopUpRoute::Release, request_id, &headers, &body).await;
    answered(uri.path(), answer)
}

async fn top_up_of(
    State(top_ups): State<Arc<TopUps>>,
    Path(request_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let caller = top_up_caller(&headers, "GET /ledger/top-ups/{requestId}")?;
        let request_id = self::request_id(Some(request_id))?;
        let change = top_ups
            .money
            .top_up(caller, &request_id)
            .await?
            .ok_or_else(top_up_not_found)?;
        Ok(LedgerTopUp::of(&change, None))
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenedTopUpDetail {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
    credited: i64,
    held: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenedTopUpsPage {
    top_ups: Vec<OpenedTopUpDetail>,
    next: Option<String>,
}

async fn top_ups_opened_by_the_caller(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let caller = top_up_caller(&headers, "GET /ledger/top-ups")?;
        let invalid = || Refused::Answered(Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST)));
        let (asked, size) = old_top_ups_asked(&pairs).ok_or_else(invalid)?;
        let (after, only) = match &asked {
            OldTopUpsAsked::After(after) => (after.as_deref(), None),
            OldTopUpsAsked::Only(request_id) => (None, Some(request_id.as_str())),
            OldTopUpsAsked::OfMember { .. } => return Err(invalid()),
        };
        let shown = usize::try_from(size).unwrap_or(usize::MAX);
        let mut found = top_ups
            .money
            .top_ups_opened_by(caller, after, only, size + 1)
            .await?;
        let more = found.len() > shown;
        found.truncate(shown);
        let next = more
            .then(|| found.last().map(|last| last.change.request_id.clone()))
            .flatten();
        Ok(OpenedTopUpsPage {
            top_ups: found
                .into_iter()
                .map(|top_up| OpenedTopUpDetail {
                    request_id: top_up.change.request_id,
                    membership_id: top_up.change.membership_id,
                    amount: top_up.change.amount,
                    status: top_up.change.status.name(),
                    credited: top_up.credited,
                    held: top_up.held,
                })
                .collect(),
            next,
        })
    };
    answered(uri.path(), answer.await)
}

pub const TOP_UPS_ASKED_AT_ONCE: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordsSent {
    #[serde(default)]
    request_ids: Sent<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpEntryDetail {
    entry_key: String,
    request_id: String,
    recorded_at: String,
    lines: Vec<PostedLine>,
}

impl From<TopUpEntry> for TopUpEntryDetail {
    fn from(entry: TopUpEntry) -> Self {
        Self {
            entry_key: entry.key,
            request_id: entry.request_id,
            recorded_at: text(entry.recorded_at),
            lines: entry.lines,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpRecordsDetail {
    request_id: String,
    records: &'static str,
    membership_id: Option<String>,
    amount: Option<i64>,
    result: Option<&'static str>,
    entries: Vec<TopUpEntryDetail>,
}

impl From<TopUpRecords> for TopUpRecordsDetail {
    fn from(top_up: TopUpRecords) -> Self {
        let records = top_up.kept.name();
        let agreed = top_up.kept.agreed();
        Self {
            request_id: top_up.request_id,
            records,
            amount: agreed.as_ref().map(|agreed| agreed.amount),
            result: agreed.as_ref().map(|agreed| agreed.result.name()),
            membership_id: agreed.map(|agreed| agreed.membership_id),
            entries: top_up.entries.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpRecordsRead {
    top_ups: Vec<TopUpRecordsDetail>,
    read_at: String,
    watermark: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpEntriesPage {
    entries: Vec<TopUpEntryDetail>,
    of_another_flow: usize,
    after: Option<String>,
    until: Option<String>,
    next: Option<String>,
    read: usize,
    counted: i64,
    counted_of_top_ups: i64,
    watermark: String,
}

fn top_up_entries_asked(pairs: &[(String, String)]) -> Option<Walk> {
    let (after, size) = legacy_top_ups_asked(pairs)?;
    let mut bounds = pairs.iter().filter(|(key, _)| key == "until");
    let until = match bounds.next() {
        Some((_, until)) => Some(key_of_cursor(until)?),
        None => None,
    };
    bounds
        .next()
        .is_none()
        .then_some(Walk { after, until, size })
}

fn request_ids_asked(sent: Sent<Vec<String>>, at_once: usize) -> Option<Vec<String>> {
    let ids = sent.read().ok().flatten()?;
    let different: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    ((1..=at_once).contains(&ids.len())
        && different.len() == ids.len()
        && ids.iter().all(|id| well_formed_request_id(id)))
    .then_some(ids)
}

async fn top_up_records_of(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let caller = top_up_caller(&headers, "POST /ledger/top-up-records")?;
        let sent: RecordsSent = body::read(&headers, &body)?;
        let ids = request_ids_asked(sent.request_ids, TOP_UPS_ASKED_AT_ONCE).ok_or_else(|| {
            Rejection::new(
                "INVALID_REQUEST_IDS",
                "Send requestIds as 1 to 200 different ids of 1 to 64 letters, digits, '-' or '_'.",
            )
        })?;
        let read = top_up_entries::records_of(top_ups.money.store().pool(), caller, &ids).await?;
        Ok(TopUpRecordsRead {
            top_ups: read
                .top_ups
                .into_iter()
                .map(TopUpRecordsDetail::from)
                .collect(),
            read_at: text(read.read_at),
            watermark: read.watermark,
        })
    };
    answered(uri.path(), answer.await)
}

pub const PAYMENTS_ASKED_AT_ONCE: usize = 200;
pub const PAGE_OF_NEW_ENTRIES: i64 = 500;
pub const LARGEST_PAGE_OF_NEW_ENTRIES: i64 = 1000;

const PAYMENTS_NOT_FOR_THIS_SERVICE: Refusal = Refusal {
    error: "PAYMENTS_NOT_FOR_THIS_SERVICE",
    message: "Only the service that runs payments asks what the ledger keeps of them.",
};

pub fn payment_routes(pool: sqlx::PgPool) -> Router {
    Router::new()
        .route("/ledger/payment-entries", get(payment_entries_after))
        .route("/ledger/payment-records", post(payment_records_of))
        .route("/ledger/refund-records", post(refund_records_of))
        .with_state(pool)
}

const LEDGER_WENT_BACK: Refusal = Refusal {
    error: "LEDGER_WENT_BACK",
    message: "The ledger is behind the transaction ids that this walk or its own entries name, as after a restore or a copy to another server, so no page is answered.",
};

fn payment_caller<'a>(headers: &'a HeaderMap, route: &str) -> Result<&'a str, Refused> {
    let refused =
        |refusal: Refusal| Refused::Answered(Box::new(refusal.answer(StatusCode::FORBIDDEN)));
    let caller = service_named(headers).ok_or_else(|| refused(SERVICE_NOT_NAMED))?;
    if may_call(crate::NAME, route, caller) {
        Ok(caller)
    } else {
        Err(refused(PAYMENTS_NOT_FOR_THIS_SERVICE))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentRecordsSent {
    #[serde(default)]
    debit_request_ids: Sent<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeShownDetail {
    change_type: String,
    status: String,
    membership_id: Option<String>,
    amount: Option<i64>,
    requested_at: String,
}

impl From<ChangeShown> for ChangeShownDetail {
    fn from(change: ChangeShown) -> Self {
        Self {
            change_type: change.change_type,
            status: change.status,
            membership_id: change.member,
            amount: change.amount,
            requested_at: text(change.requested_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandKeptDetail {
    scope: String,
    operation: String,
    caller: Option<String>,
    result: String,
    entry_keys: Vec<Option<String>>,
    entry_key_count: i64,
    recorded_at: String,
}

impl From<CommandKept> for CommandKeptDetail {
    fn from(command: CommandKept) -> Self {
        Self {
            scope: command.scope,
            operation: command.operation,
            caller: command.caller,
            result: command.result,
            entry_keys: command.entry_keys,
            entry_key_count: command.entry_key_count,
            recorded_at: text(command.recorded_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryKeptDetail {
    recorded_at: String,
    lines: Vec<PostedLine>,
    line_count: i64,
}

impl From<EntryKept> for EntryKeptDetail {
    fn from(entry: EntryKept) -> Self {
        Self {
            recorded_at: text(entry.recorded_at),
            lines: entry.lines,
            line_count: entry.line_count,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EventKeptDetail {
    membership_id: String,
    merchant_id: Option<String>,
    amount: Option<i64>,
    recorded_at: String,
}

impl From<EventKept> for EventKeptDetail {
    fn from(event: EventKept) -> Self {
        Self {
            membership_id: event.member,
            merchant_id: event.merchant,
            amount: event.amount,
            recorded_at: text(event.recorded_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceDetail {
    reason: Disagreement,
    wallet_change: Option<ChangeShownDetail>,
    commands: Vec<CommandKeptDetail>,
    entry: Option<EntryKeptDetail>,
    event: Option<EventKeptDetail>,
}

impl From<Evidence> for EvidenceDetail {
    fn from(evidence: Evidence) -> Self {
        Self {
            reason: evidence.reason,
            wallet_change: evidence.change.map(Into::into),
            commands: evidence.commands.into_iter().map(Into::into).collect(),
            entry: evidence.entry.map(Into::into),
            event: evidence.event.map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentRecordsDetail {
    debit_request_id: String,
    records: &'static str,
    payer_id: Option<String>,
    merchant_id: Option<String>,
    price: Option<i64>,
    fee: Option<i64>,
    currency: Option<&'static str>,
    evidence: Option<EvidenceDetail>,
}

impl From<PaymentRecords> for PaymentRecordsDetail {
    fn from(payment: PaymentRecords) -> Self {
        let nothing = Self {
            debit_request_id: payment.debit_request_id,
            records: payment.kept.name(),
            payer_id: None,
            merchant_id: None,
            price: None,
            fee: None,
            currency: None,
            evidence: None,
        };
        match payment.kept {
            Kept::Nothing => nothing,
            Kept::Debited {
                payer,
                merchant,
                price,
                fee,
            } => Self {
                payer_id: Some(payer),
                merchant_id: Some(merchant),
                price: Some(price),
                fee: Some(fee),
                currency: Some(CURRENCY),
                ..nothing
            },
            Kept::Failed { payer, price } | Kept::Voided { payer, price } => Self {
                payer_id: Some(payer),
                price: Some(price),
                currency: Some(CURRENCY),
                ..nothing
            },
            Kept::Disagrees(evidence) => Self {
                evidence: Some((*evidence).into()),
                ..nothing
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentRecordsRead {
    payments: Vec<PaymentRecordsDetail>,
    read_at: String,
    watermark: String,
}

async fn payment_records_of(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let caller = payment_caller(&headers, "POST /ledger/payment-records")?;
        let sent: PaymentRecordsSent = body::read(&headers, &body)?;
        let ids = request_ids_asked(sent.debit_request_ids, PAYMENTS_ASKED_AT_ONCE).ok_or_else(|| {
            Rejection::new(
                "INVALID_DEBIT_REQUEST_IDS",
                "Send debitRequestIds as 1 to 200 different ids of 1 to 64 letters, digits, '-' or '_'.",
            )
        })?;
        let read = payment_records::records_of(&pool, caller, &ids).await?;
        Ok(PaymentRecordsRead {
            payments: read.payments.into_iter().map(Into::into).collect(),
            read_at: text(read.read_at),
            watermark: read.watermark,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundNamed {
    payment_id: String,
    refund_id: String,
}

#[derive(Deserialize)]
struct RefundRecordsSent {
    #[serde(default)]
    refunds: Sent<Vec<RefundNamed>>,
}

fn refunds_asked(sent: Sent<Vec<RefundNamed>>) -> Option<BTreeSet<RefundAsked>> {
    let named = sent.read().ok().flatten()?;
    let refunds = named
        .iter()
        .map(|refund| RefundAsked::named(&refund.payment_id, &refund.refund_id))
        .collect::<Option<BTreeSet<_>>>()?;
    ((1..=REFUNDS_ASKED_AT_ONCE).contains(&named.len()) && refunds.len() == named.len())
        .then_some(refunds)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundNotedDetail {
    entry_key: String,
    payment_id: String,
    refund_id: String,
    debit_request_id: String,
    payer_id: String,
    merchant_id: String,
    amount: i64,
    fee: i64,
    after_payout: bool,
    asked_after_payout: Option<bool>,
    recorded_at: String,
}

impl From<RefundNoted> for RefundNotedDetail {
    fn from(noted: RefundNoted) -> Self {
        Self {
            entry_key: noted.entry_key,
            payment_id: noted.refund.payment_id,
            refund_id: noted.refund.refund_id,
            debit_request_id: noted.refund.debit_request_id,
            payer_id: noted.refund.payer_id,
            merchant_id: noted.refund.merchant_id,
            amount: noted.refund.amount,
            fee: noted.refund.fee,
            after_payout: noted.refund.after_payout,
            asked_after_payout: noted.asked_after_payout,
            recorded_at: text(noted.recorded_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundedEventDetail {
    membership_id: String,
    request_id: Option<String>,
    debit_request_id: Option<String>,
    amount: Option<i64>,
    recorded_at: String,
}

impl From<RefundedEvent> for RefundedEventDetail {
    fn from(event: RefundedEvent) -> Self {
        Self {
            membership_id: event.member,
            request_id: event.request_id,
            debit_request_id: event.debit_request_id,
            amount: event.amount,
            recorded_at: text(event.recorded_at),
        }
    }
}

#[derive(Serialize)]
struct RefundEvidenceDetail {
    reason: &'static str,
    refund: Option<RefundNotedDetail>,
    command: Option<CommandKeptDetail>,
    entry: Option<EntryKeptDetail>,
    event: Option<RefundedEventDetail>,
}

impl From<RefundEvidence> for RefundEvidenceDetail {
    fn from(evidence: RefundEvidence) -> Self {
        Self {
            reason: evidence.reason.name(),
            refund: evidence.noted.map(Into::into),
            command: evidence.command.map(Into::into),
            entry: evidence.entry.map(Into::into),
            event: evidence.event.map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundRecordsDetail {
    payment_id: String,
    refund_id: String,
    entry_key: String,
    records: &'static str,
    debit_request_id: Option<String>,
    payer_id: Option<String>,
    merchant_id: Option<String>,
    amount: Option<i64>,
    fee: Option<i64>,
    currency: Option<&'static str>,
    after_payout: Option<bool>,
    asked_after_payout: Option<bool>,
    evidence: Option<RefundEvidenceDetail>,
}

impl From<RefundRecords> for RefundRecordsDetail {
    fn from(refund: RefundRecords) -> Self {
        let nothing = Self {
            payment_id: refund.asked.payment_id.to_string(),
            refund_id: refund.asked.refund_id.to_string(),
            entry_key: refund.asked.key(),
            records: refund.kept.name(),
            debit_request_id: None,
            payer_id: None,
            merchant_id: None,
            amount: None,
            fee: None,
            currency: None,
            after_payout: None,
            asked_after_payout: None,
            evidence: None,
        };
        match refund.kept {
            RefundKept::Nothing => nothing,
            RefundKept::Refunded(noted) => Self {
                debit_request_id: Some(noted.refund.debit_request_id),
                payer_id: Some(noted.refund.payer_id),
                merchant_id: Some(noted.refund.merchant_id),
                amount: Some(noted.refund.amount),
                fee: Some(noted.refund.fee),
                currency: Some(CURRENCY),
                after_payout: Some(noted.refund.after_payout),
                asked_after_payout: noted.asked_after_payout,
                ..nothing
            },
            RefundKept::Disagrees(evidence) => Self {
                evidence: Some((*evidence).into()),
                ..nothing
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentTotalDetail {
    payment_id: String,
    debit_request_id: String,
    refund_count: i64,
    amount: i64,
    fee: i64,
    reversed_whole: bool,
}

impl From<PaymentTotal> for PaymentTotalDetail {
    fn from(total: PaymentTotal) -> Self {
        Self {
            payment_id: total.payment_id.to_string(),
            debit_request_id: total.debit_request_id,
            refund_count: total.refund_count,
            amount: total.amount,
            fee: total.fee,
            reversed_whole: total.reversed_whole,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundRecordsRead {
    refunds: Vec<RefundRecordsDetail>,
    payments: Vec<PaymentTotalDetail>,
    read_at: String,
    watermark: String,
}

async fn refund_records_of(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        payment_caller(&headers, "POST /ledger/refund-records")?;
        let sent: RefundRecordsSent = body::read(&headers, &body)?;
        let asked = refunds_asked(sent.refunds).ok_or_else(|| {
            Rejection::new(
                "INVALID_REFUNDS",
                "Send refunds as 1 to 200 different pairs of a paymentId and a refundId, each the number as text without a leading zero.",
            )
        })?;
        let read = refund_records::records_of(&pool, &asked).await?;
        Ok(RefundRecordsRead {
            refunds: read.refunds.into_iter().map(Into::into).collect(),
            payments: read.payments.into_iter().map(Into::into).collect(),
            read_at: text(read.read_at),
            watermark: read.watermark,
        })
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentEntryDetail {
    entry_key: String,
    posting_xid: String,
    recorded_at: String,
    lines: Vec<PostedLine>,
    line_count: i64,
}

impl From<PaymentEntry> for PaymentEntryDetail {
    fn from(payment: PaymentEntry) -> Self {
        Self {
            entry_key: payment.entry.key,
            posting_xid: payment.entry.posting_xid.text(),
            recorded_at: text(payment.entry.recorded_at),
            lines: payment.lines,
            line_count: payment.line_count,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentEntriesPage {
    entries: Vec<PaymentEntryDetail>,
    of_another_flow: usize,
    after: Option<String>,
    until: String,
    next: Option<String>,
    read: usize,
    counted: i64,
    counted_of_payments: i64,
    watermark: String,
    incarnation: Option<String>,
    entries_without_a_transaction_id: bool,
}

fn new_entries_asked(pairs: &[(String, String)]) -> Option<new_entries::Walk> {
    let (mut after, mut until, mut size) = (None, None, None);
    for (key, value) in pairs {
        let slot = match key.as_str() {
            "after" => &mut after,
            "until" => &mut until,
            "size" => &mut size,
            _ => return None,
        };
        if slot.replace(value.as_str()).is_some() {
            return None;
        }
    }
    Some(new_entries::Walk {
        after: match after {
            Some(after) => Some(Place::named(after)?),
            None => None,
        },
        until: match until {
            Some(until) => Some(Place::named(until)?.before_a_transaction()?),
            None => None,
        },
        size: match size {
            Some(size) => size
                .parse()
                .ok()
                .filter(|size| (1..=LARGEST_PAGE_OF_NEW_ENTRIES).contains(size))?,
            None => PAGE_OF_NEW_ENTRIES,
        },
    })
}

async fn payment_entries_after(
    State(pool): State<sqlx::PgPool>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        payment_caller(&headers, "GET /ledger/payment-entries")?;
        let refused = |refusal: Refusal, status: StatusCode| {
            Refused::Answered(Box::new(refusal.answer(status)))
        };
        let asked = new_entries_asked(&pairs)
            .ok_or_else(|| refused(INVALID_PAGE, StatusCode::BAD_REQUEST))?;
        let read = payment_entries::entries_after(&pool, &asked)
            .await
            .map_err(|failure| match failure {
                NotWalked::EndsBeforeItStarts => refused(INVALID_PAGE, StatusCode::BAD_REQUEST),
                NotWalked::LedgerWentBack => refused(LEDGER_WENT_BACK, StatusCode::CONFLICT),
                NotWalked::StoreFailed => StoreFailed.into(),
            })?;
        Ok(PaymentEntriesPage {
            entries: read.entries.into_iter().map(Into::into).collect(),
            of_another_flow: read.of_another_flow,
            after: asked.after.as_ref().map(Place::text),
            until: read.walked.until.text(),
            next: read.walked.next.as_ref().map(Place::text),
            read: read.read,
            counted: read.counted,
            counted_of_payments: read.counted_of_payments,
            watermark: read.walked.watermark.text(),
            incarnation: read.walked.incarnation,
            entries_without_a_transaction_id: read.walked.some_have_no_transaction_id,
        })
    };
    answered(uri.path(), answer.await)
}

async fn top_up_entries_after(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let caller = top_up_caller(&headers, "GET /ledger/top-up-entries")?;
        let invalid = || Refused::Answered(Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST)));
        let asked = top_up_entries_asked(&pairs).ok_or_else(invalid)?;
        let after = asked.after.as_deref().map(cursor_of);
        let read =
            top_up_entries::entries_after(top_ups.money.store().pool(), caller, &asked, cursor_of)
                .await?
                .ok_or_else(invalid)?;
        Ok(TopUpEntriesPage {
            entries: read.entries.into_iter().map(Into::into).collect(),
            of_another_flow: read.of_another_flow,
            after,
            until: read.until.as_deref().map(cursor_of),
            next: read.next,
            read: read.read,
            counted: read.counted,
            counted_of_top_ups: read.counted_of_top_ups,
            watermark: read.watermark,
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
        let sent = body::read::<ConfirmedSent>(&headers, &body)?
            .payment_id
            .read()?;
        money
            .confirm_payout(service_named(&headers), &payment_id(sent.clone())?)
            .await?;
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
        let sent = body::read::<ConfirmedSent>(&headers, &body)?
            .request_id
            .read()?;
        money
            .confirm_transfer(service_named(&headers), &request_id(sent.clone())?)
            .await?;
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
struct AccountBalanceDetail {
    account_type: String,
    account_owner: String,
    currency: String,
    booked: i64,
    ledger_balance: i64,
    reserved: i64,
    open_holds: i64,
}

impl From<AccountBalanceMismatch> for AccountBalanceDetail {
    fn from(mismatch: AccountBalanceMismatch) -> Self {
        Self {
            account_type: mismatch.account_type,
            account_owner: mismatch.account_owner,
            currency: mismatch.currency,
            booked: mismatch.booked,
            ledger_balance: mismatch.ledger_balance,
            reserved: mismatch.reserved,
            open_holds: mismatch.open_holds,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MismatchDetail {
    membership_id: String,
    currency: String,
    wallet_balance: i64,
    ledger_balance: i64,
}

impl From<WalletMismatch> for MismatchDetail {
    fn from(mismatch: WalletMismatch) -> Self {
        Self {
            membership_id: mismatch.membership_id,
            currency: mismatch.currency,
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
    merchant_receivables: i64,
    paid_ahead_of_bank: i64,
    adjustments: i64,
    bank_claims: i64,
    bank_claims_difference: i64,
    mismatched_account_balance_count: i64,
    mismatched_account_balances: Vec<AccountBalanceDetail>,
    mismatched_reserved_count: i64,
    mismatched_reserved: Vec<ReservedDetail>,
    run_id: i64,
    result: &'static str,
    read_at: String,
    findings: Vec<FindingView>,
    contract: u8,
    freshness: &'static str,
    #[serde(flatten)]
    scoped: ScopedView,
}

const RECONCILIATION_CONTRACT: u8 = 2;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedView {
    scope: &'static str,
    merchant_overflow: bool,
    merchant_difference_count: i64,
    merchants_differing: Vec<String>,
    merchant_differences: Vec<MerchantDifferenceView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantDifferenceView {
    merchant_id: String,
    currency: String,
    booked: i64,
    ledger_balance: i64,
    reserved: i64,
    open_holds: i64,
}

impl From<MerchantDifference> for MerchantDifferenceView {
    fn from(row: MerchantDifference) -> Self {
        Self {
            merchant_id: row.merchant_id.to_string(),
            currency: row.currency,
            booked: row.booked,
            ledger_balance: row.ledger_balance,
            reserved: row.reserved,
            open_holds: row.open_holds,
        }
    }
}

impl From<Scoped> for ScopedView {
    fn from(scoped: Scoped) -> Self {
        Self {
            scope: scoped.scope.name(),
            merchant_overflow: scoped.overflow,
            merchant_difference_count: scoped.differences,
            merchants_differing: scoped
                .merchants_differing()
                .into_iter()
                .map(|merchant| merchant.to_string())
                .collect(),
            merchant_differences: scoped.merchants.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReservedDetail {
    membership_id: String,
    currency: String,
    reserved: i64,
    open_holds: i64,
}

impl From<OnDemand> for ReconciliationDetail {
    fn from(read: OnDemand) -> Self {
        let reconciliation: Reconciliation = read.reconciliation;
        Self {
            run_id: read.run_id,
            result: read.result.name(),
            read_at: text(read.read_at),
            findings: read.findings.into_iter().map(Into::into).collect(),
            contract: RECONCILIATION_CONTRACT,
            freshness: read.freshness.name(),
            scoped: read.scoped.into(),
            bank: reconciliation.bank,
            wallets: reconciliation.wallets,
            merchant_payables: reconciliation.merchant_payables,
            merchant_receivables: reconciliation.merchant_receivables,
            fee_revenue: reconciliation.fee_revenue,
            direct_top_up_clearing: reconciliation.direct_top_up_clearing.into(),
            bank_transfer_clearing: reconciliation.bank_transfer_clearing.into(),
            recharge_suspense: reconciliation.recharge_suspense.into(),
            paid_ahead_of_bank: reconciliation.paid_ahead_of_bank,
            adjustments: reconciliation.adjustments,
            bank_claims: reconciliation.bank_claims,
            bank_claims_difference: reconciliation.bank_claims_difference,
            wallet_balances: reconciliation.wallet_balances,
            difference: reconciliation.difference,
            unbalanced_entries: reconciliation.unbalanced_entries,
            mismatched_wallet_count: reconciliation.mismatched_wallet_count,
            mismatched_wallets: reconciliation
                .mismatched_wallets
                .into_iter()
                .map(MismatchDetail::from)
                .collect(),
            mismatched_account_balance_count: reconciliation.mismatched_account_balance_count,
            mismatched_account_balances: reconciliation
                .mismatched_account_balances
                .into_iter()
                .map(AccountBalanceDetail::from)
                .collect(),
            mismatched_reserved_count: reconciliation.mismatched_reserved_count,
            mismatched_reserved: reconciliation
                .mismatched_reserved
                .into_iter()
                .map(|wallet| ReservedDetail {
                    membership_id: wallet.membership_id,
                    currency: wallet.currency,
                    reserved: wallet.reserved,
                    open_holds: wallet.open_holds,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WalletEventMismatchesAnswer {
    mismatched_wallet_count: i64,
    wallets_not_matching_the_journal_count: i64,
    wallets_not_matching_the_journal: Vec<EventsAndJournalAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_after: Option<Option<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EventsAndJournalAnswer {
    membership_id: String,
    event_balance: i64,
    journal_balance: i64,
}

async fn wallet_event_mismatches(
    State(money): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = if sends_no_page(&pairs) {
        None
    } else {
        match KeyPage::<i64>::asked(&pairs) {
            Ok(page) => Some(page),
            Err(refused) => return *refused,
        }
    };
    let answer = async {
        let found = match page {
            None => money.wallets_not_matching_events().await?,
            Some(page) => {
                money
                    .wallets_not_matching_events_after(page.after, page.one_more())
                    .await?
            }
        };
        let (wallets, next_after) = match page {
            None => (found.not_matching_the_journal, None),
            Some(page) => {
                let queued = page.cut(found.not_matching_the_journal, |wallet| {
                    wallet.membership_id.parse().unwrap_or_default()
                });
                (queued.items, Some(queued.next_after))
            }
        };
        Ok(WalletEventMismatchesAnswer {
            mismatched_wallet_count: found.not_matching_the_wallet,
            wallets_not_matching_the_journal_count: found.not_matching_the_journal_count,
            wallets_not_matching_the_journal: wallets
                .into_iter()
                .map(|wallet| EventsAndJournalAnswer {
                    membership_id: wallet.membership_id,
                    event_balance: wallet.event_balance,
                    journal_balance: wallet.journal_balance,
                })
                .collect(),
            next_after,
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
    refunds: i64,
    receivable: i64,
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
                         refunds,
                         receivable,
                     }| MerchantLedgerDetail {
                        merchant_id,
                        payables,
                        open_payouts,
                        confirmed_payouts,
                        refunds,
                        receivable,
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

const COMMANDS_NOT_FOR_THIS_SERVICE: Refusal = Refusal {
    error: "COMMANDS_NOT_FOR_THIS_SERVICE",
    message: "Only a service that sends commands to the ledger asks for their results.",
};

const COMMAND_OF_ANOTHER_CALLER: Refusal = Refusal {
    error: "COMMAND_OF_ANOTHER_CALLER",
    message: "Another caller sent this command. A service asks only for the results of its own commands.",
};

async fn command_of(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    Path((scope, business_id)): Path<(String, String)>,
) -> Response {
    use crate::adapter::commands;

    let answer = async {
        let Some(caller) = service_named(&headers) else {
            return Err(Refused::Answered(Box::new(
                SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
            )));
        };
        if !may_call(
            crate::NAME,
            "GET /ledger/commands/{scope}/{businessId}",
            caller,
        ) {
            return Err(Refused::Answered(Box::new(
                COMMANDS_NOT_FOR_THIS_SERVICE.answer(StatusCode::FORBIDDEN),
            )));
        }
        let scope = crate::ledger::Scope::named(&scope)
            .filter(|_| commands::a_business_id_the_ledger_can_hold(&business_id))
            .ok_or_else(|| {
                Refused::from(Rejection::new(
                    "INVALID_COMMAND_IDENTITY",
                    format!(
                        "Send the scope of a command of the ledger, such as CHANGE, PAYOUT or PAYMENT_REFUND, and its business id of 1 to {} letters, digits, '-', '_' or ':'.",
                        commands::LONGEST_BUSINESS_ID
                    ),
                ))
            })?;
        let answer = commands::of(money.store().pool(), scope, &business_id)
            .await
            .map_err(store_failed)?;
        if answer.sent_by_another(caller) {
            return Err(Refused::Answered(Box::new(
                COMMAND_OF_ANOTHER_CALLER.answer(StatusCode::FORBIDDEN),
            )));
        }
        Ok(answer)
    };
    answered(uri.path(), answer.await)
}

pub fn reconciliation_routes(reconciliations: Arc<Reconciliations>) -> Router {
    Router::new()
        .route("/ledger/reconciliation", get(reconcile))
        .route("/ledger/reconciliation/runs", get(reconciliation_runs))
        .route(
            "/ledger/reconciliation/runs/{runId}",
            get(reconciliation_run),
        )
        .with_state(reconciliations)
}

impl From<ReadRefused> for Refused {
    fn from(refused: ReadRefused) -> Self {
        match refused {
            ReadRefused::Busy => Self::Unavailable(Rejection::new(
                "LEDGER_RECONCILIATION_BUSY",
                "Every connection kept for the reconciliation of the ledger is in use, so the ledger was not read. Ask again shortly.",
            )),
            ReadRefused::TimedOut => Self::Unavailable(Rejection::new(
                "LEDGER_RECONCILIATION_TIMED_OUT",
                "The reconciliation of the ledger did not end within its budget, so it gives no result. Ask again shortly.",
            )),
            ReadRefused::Failed => Self::Failed,
            ReadRefused::Overloaded(retry_after) => Self::Overloaded(
                Rejection::new(
                    "RECONCILIATION_BUSY",
                    "Too many reconciliations of the ledger are asked for, or none can start before the deadline of this request. Ask again after the seconds of Retry-After.",
                ),
                retry_after,
            ),
        }
    }
}

const DEADLINE_HEADER: &str = "x-jaypay-deadline-ms";

fn invalid_reconciliation_request() -> Refused {
    Refused::Rejected(Rejection::new(
        "INVALID_RECONCILIATION_REQUEST",
        format!(
            "Send freshness as strict or leave it out, at most once, and {DEADLINE_HEADER} as a whole number of milliseconds that leaves the time of a read of the ledger and two seconds more, or leave it out."
        ),
    ))
}

fn freshness(pairs: &[(String, String)]) -> Result<Freshness, Refused> {
    match pairs {
        [] => Ok(Freshness::Shared),
        [(name, value)] if name == "freshness" && value == "strict" => Ok(Freshness::Strict),
        _ => Err(invalid_reconciliation_request()),
    }
}

fn asked_deadline(
    headers: &HeaderMap,
    shortest: std::time::Duration,
) -> Result<Option<std::time::Duration>, Refused> {
    let mut sent = headers.get_all(DEADLINE_HEADER).iter();
    match (sent.next(), sent.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value
            .to_str()
            .ok()
            .filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse::<u64>().ok())
            .map(std::time::Duration::from_millis)
            .filter(|asked| *asked >= shortest)
            .map(Some)
            .ok_or_else(invalid_reconciliation_request),
        (Some(_), Some(_)) => Err(invalid_reconciliation_request()),
    }
}

async fn reconcile(
    State(reconciliations): ReconciliationService,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let arrived = std::time::Instant::now();
    let answer = async {
        let freshness = freshness(&pairs)?;
        let timing = reconciliations.timing();
        let asked = asked_deadline(&headers, timing.shortest_asked_wait())?;
        let caller = match (requester(&headers), service_named(&headers)) {
            (Requester::Network, Some(_)) => Caller::Service,
            _ => Caller::NotAService,
        };
        let pace = match (freshness, asked, caller) {
            (Freshness::Shared, None, Caller::Service) => Pace::AtOnce,
            _ => Pace::Spaced,
        };
        let read = reconciliations
            .read(Asked {
                freshness,
                deadline: timing.asked.deadline(arrived, asked),
                pace,
                caller,
            })
            .await?;
        Ok::<_, Refused>(ReconciliationDetail::from(read))
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FindingView {
    invariant: &'static str,
    currency: Option<String>,
    gating: bool,
    counted: i64,
    amount: Option<i64>,
    sample: Vec<String>,
}

impl From<Finding> for FindingView {
    fn from(finding: Finding) -> Self {
        Self {
            invariant: finding.invariant.name(),
            currency: Some(finding.currency).filter(|currency| !currency.is_empty()),
            gating: finding.invariant.gating(),
            counted: finding.counted,
            amount: finding.amount,
            sample: finding.sample,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunView {
    run_id: i64,
    reason: &'static str,
    slot: Option<String>,
    algorithm_version: i32,
    instance: String,
    outcome: &'static str,
    result: Option<&'static str>,
    started_at: String,
    deadline_at: String,
    read_at: Option<String>,
    snapshot_xmin: Option<i64>,
    ended_at: Option<String>,
    entries_counted: Option<i64>,
    lines_counted: Option<i64>,
    failure: Option<String>,
    findings: Vec<FindingView>,
    #[serde(flatten)]
    scoped: Option<ScopedView>,
}

impl From<KeptRun> for RunView {
    fn from(run: KeptRun) -> Self {
        Self {
            run_id: run.run_id,
            reason: run.reason.name(),
            slot: run.slot.map(text),
            algorithm_version: run.algorithm_version,
            instance: run.instance,
            outcome: run.outcome.name(),
            result: run.result.map(|result| result.name()),
            started_at: text(run.started_at),
            deadline_at: text(run.deadline_at),
            read_at: run.read_at.map(text),
            snapshot_xmin: run.snapshot_xmin,
            ended_at: run.ended_at.map(text),
            entries_counted: run.entries_counted,
            lines_counted: run.lines_counted,
            failure: run.failure,
            findings: run.findings.into_iter().map(Into::into).collect(),
            scoped: run.scoped.map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunList {
    runs: Vec<RunView>,
    next_before: Option<i64>,
}

fn run_not_found() -> Refused {
    Refused::NotFound(Rejection::new(
        "RECONCILIATION_RUN_NOT_FOUND",
        "No reconciliation of the ledger has this id.",
    ))
}

async fn reconciliation_runs(
    State(reconciliations): ReconciliationService,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = page(&pairs)?;
        let listed = page.cut(
            reconciliations.kept(page.before, page.one_more()).await?,
            |run| run.run_id,
        );
        Ok::<_, Refused>(RunList {
            runs: listed.items.into_iter().map(Into::into).collect(),
            next_before: listed.next_before,
        })
    };
    answered(uri.path(), answer.await)
}

async fn reconciliation_run(
    State(reconciliations): ReconciliationService,
    uri: Uri,
    Path(sent): Path<String>,
) -> Response {
    let answer = async {
        let run_id = sent
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(run_not_found)?;
        let kept: Option<KeptRun> = reconciliations.kept_run(run_id).await?;
        let run = kept.ok_or_else(run_not_found)?;
        Ok::<_, Refused>(RunView::from(run))
    };
    answered(uri.path(), answer.await)
}

pub fn bank_balance_routes(balances: Arc<Balances>) -> Router {
    Router::new()
        .route("/ledger/bank-balance/checkpoint", get(balance_checkpoint))
        .route("/ledger/bank-balance/checkpoint/works", get(owed_works))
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
        .route(
            "/ledger/bank-balance/checkpoints/candidates/{candidateId}/approval",
            post(approve_checkpoint_candidate),
        )
        .route(
            "/ledger/bank-balance/integrity-findings/events",
            post(record_integrity_finding_events),
        )
        .route(
            "/ledger/bank-balance/checkpoints/repairs/{repairId}/disposition",
            post(dispose_checkpoint_reads),
        )
        .route(
            "/ledger/bank-balance/checkpoints/restart",
            post(restart_checkpoint_history),
        )
        .route(
            "/ledger/bank-balance/coverage-obligations/{obligationId}/end",
            post(end_coverage_obligation),
        )
        .with_state(balances)
}

const CHECKPOINT_STEP_NOT_GRANTED: Refusal = Refusal {
    error: "CHECKPOINT_STEP_NOT_GRANTED",
    message: "Your role in the admin console does not grant this step on the checkpoint of the bank balance.",
};

fn checkpoint_step_staff(headers: &HeaderMap, step: Step) -> Result<String, Refused> {
    use jaypay_common::settlement_staff::{ROLES_HEADER, listed};
    let refused = |refusal: Refusal| {
        Err(Refused::Answered(Box::new(
            refusal.answer(StatusCode::FORBIDDEN),
        )))
    };
    use jaypay_common::staff::{
        LONGEST_STAFF, Requester, SERVICE_HEADER, STAFF_NOT_NAMED, requester, staff_named,
    };
    match requester(headers) {
        Requester::AdminConsole if !headers.contains_key(SERVICE_HEADER) => {}
        Requester::Network => return refused(STAFF_NOT_NAMED),
        _ => return refused(CHECKPOINT_STEP_NOT_GRANTED),
    }
    let Some(staff) = staff_named(headers).filter(|staff| staff.chars().count() <= LONGEST_STAFF)
    else {
        return refused(STAFF_NOT_NAMED);
    };
    let granting: &[&str] = match step.needs() {
        Grant::Operator => &["operator", "admin"],
        Grant::Admin => &["admin"],
    };
    if listed(headers, ROLES_HEADER)
        .iter()
        .any(|role| granting.contains(&role.as_str()))
    {
        Ok(staff.to_owned())
    } else {
        refused(CHECKPOINT_STEP_NOT_GRANTED)
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointStepSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    revision: Sent<i64>,
    #[serde(default)]
    reason: Sent<String>,
    #[serde(default)]
    event: Sent<String>,
    #[serde(default)]
    finding_ids: Sent<Vec<i64>>,
    #[serde(default)]
    tracked_at: Sent<String>,
    #[serde(default)]
    explanation: Sent<String>,
    #[serde(default)]
    disposition: Sent<String>,
}

fn invalid_step(error: &'static str, message: &str) -> Refused {
    Refused::Rejected(Rejection::new(error, message))
}

fn written_text(sent: Sent<String>, longest: usize) -> Result<Option<String>, ()> {
    match sent.read() {
        Ok(None) => Ok(None),
        Ok(Some(text)) => {
            let text = text.trim().to_owned();
            if text.is_empty() || text.contains('\0') || text.chars().count() > longest {
                Err(())
            } else {
                Ok(Some(text))
            }
        }
        Err(_) => Err(()),
    }
}

fn checkpoint_step_asked(
    sent: &mut CheckpointStepSent,
    staff: String,
) -> Result<StepAsked, Refused> {
    let request_id = std::mem::take(&mut sent.request_id)
        .read()
        .ok()
        .flatten()
        .and_then(|id| Uuid::parse_str(id.trim()).ok())
        .ok_or_else(|| invalid_step("INVALID_REQUEST_ID", "Send a requestId that is a UUID."))?;
    let revision = std::mem::take(&mut sent.revision)
        .read()
        .ok()
        .flatten()
        .filter(|revision| *revision >= 0)
        .ok_or_else(|| {
            invalid_step(
                "INVALID_STATE_REVISION",
                "Send the revision of the state of the checkpoint you read, a number from 0.",
            )
        })?;
    let reason = written_text(std::mem::take(&mut sent.reason), LONGEST_STEP_REASON)
        .ok()
        .flatten()
        .ok_or_else(|| {
            invalid_step(
                "REASON_REQUIRED",
                "Send a reason of 1 to 1000 characters for the step.",
            )
        })?;
    Ok(StepAsked {
        request_id,
        staff,
        reason,
        revision,
    })
}

const LONGEST_STEP_REASON: usize = 1000;

async fn checkpoint_step(
    balances: &Balances,
    headers: &HeaderMap,
    body: &Bytes,
    step: Step,
    sent_of: impl FnOnce(&mut CheckpointStepSent) -> Result<StepSent, Refused>,
) -> Result<serde_json::Value, Refused> {
    let staff = checkpoint_step_staff(headers, step)?;
    let mut sent: CheckpointStepSent = body::read(headers, body)?;
    let asked = checkpoint_step_asked(&mut sent, staff)?;
    let step_sent = sent_of(&mut sent)?;
    let answer = balances.step(&asked, &step_sent).await?;
    serde_json::from_str(&answer.json).map_err(|_| Refused::Failed)
}

fn path_id(sent: &str, error: &'static str, what: &str) -> Result<i64, Refused> {
    sent.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| invalid_step(error, &format!("Send the id of {what}, a number from 1.")))
}

async fn approve_checkpoint_candidate(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let candidate_id = path_id(&sent, "INVALID_CANDIDATE_ID", "the candidate")?;
        checkpoint_step(&balances, &headers, &body, Step::ApproveCandidate, |_| {
            Ok(StepSent::ApproveCandidate { candidate_id })
        })
        .await
    };
    answered(uri.path(), answer.await)
}

async fn record_integrity_finding_events(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = checkpoint_step(
        &balances,
        &headers,
        &body,
        Step::RecordFindingEvents,
        |sent| {
            let event = std::mem::take(&mut sent.event)
                .read()
                .ok()
                .flatten()
                .and_then(|event| FindingEvent::named(&event))
                .ok_or_else(|| {
                    invalid_step(
                        "INVALID_FINDING_EVENT",
                        "Send an event, REPORTED or ACCEPTED_AS_POSTED.",
                    )
                })?;
            let mut finding_ids = std::mem::take(&mut sent.finding_ids)
                .read()
                .ok()
                .flatten()
                .filter(|ids| {
                    !ids.is_empty()
                        && ids.len() <= FINDINGS_A_REQUEST
                        && ids.iter().all(|id| *id > 0)
                })
                .ok_or_else(|| {
                    invalid_step(
                        "INVALID_FINDING_IDS",
                        "Send findingIds, 1 to 100 ids of findings, each a number from 1.",
                    )
                })?;
            finding_ids.sort_unstable();
            if finding_ids.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(invalid_step(
                    "INVALID_FINDING_IDS",
                    "Send each id of a finding once.",
                ));
            }
            let tracked_at = written_text(std::mem::take(&mut sent.tracked_at), LONGEST_TRACKED_AT)
                .map_err(|()| {
                    invalid_step(
                        "INVALID_TRACKED_AT",
                        "Send trackedAt, 1 to 200 characters that say where the incident is tracked.",
                    )
                })?;
            let explanation =
                written_text(std::mem::take(&mut sent.explanation), LONGEST_EXPLANATION).map_err(
                    |()| {
                        invalid_step(
                            "INVALID_EXPLANATION",
                            "Send an explanation of 1 to 1000 characters.",
                        )
                    },
                )?;
            match event {
                FindingEvent::Reported if tracked_at.is_none() => Err(invalid_step(
                    "TRACKED_AT_REQUIRED",
                    "A report sends trackedAt, where the incident is tracked.",
                )),
                FindingEvent::AcceptedAsPosted if explanation.is_none() => Err(invalid_step(
                    "EXPLANATION_REQUIRED",
                    "An acceptance of the lines as posted sends an explanation.",
                )),
                _ => Ok(StepSent::RecordFindingEvents {
                    event,
                    finding_ids,
                    tracked_at,
                    explanation,
                }),
            }
        },
    );
    answered(uri.path(), answer.await)
}

async fn dispose_checkpoint_reads(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let repair_id = path_id(&sent, "INVALID_REPAIR_ID", "the repair")?;
        checkpoint_step(&balances, &headers, &body, Step::DisposeReads, |sent| {
            let disposition =
                written_text(std::mem::take(&mut sent.disposition), LONGEST_DISPOSITION)
                    .ok()
                    .flatten()
                    .ok_or_else(|| {
                        invalid_step(
                            "DISPOSITION_REQUIRED",
                            "Send a disposition of 1 to 1000 characters that says what was found.",
                        )
                    })?;
            Ok(StepSent::DisposeReads {
                repair_id,
                disposition,
            })
        })
        .await
    };
    answered(uri.path(), answer.await)
}

async fn restart_checkpoint_history(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = checkpoint_step(&balances, &headers, &body, Step::RestartHistory, |_| {
        Ok(StepSent::RestartHistory)
    });
    answered(uri.path(), answer.await)
}

async fn end_coverage_obligation(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    let answer = async {
        let obligation_id = path_id(&sent, "INVALID_OBLIGATION_ID", "the obligation")?;
        checkpoint_step(&balances, &headers, &body, Step::EndObligation, |_| {
            Ok(StepSent::EndObligation { obligation_id })
        })
        .await
    };
    answered(uri.path(), answer.await)
}

impl From<StepFailed> for Refused {
    fn from(failed: StepFailed) -> Self {
        match failed {
            StepFailed::StoreFailed => Self::Failed,
            StepFailed::Refused(StepRefused::Activated) => Self::Conflict(Rejection::new(
                "CHECKPOINT_SUPERSEDED",
                "The payout control was activated, so the checkpoint of the bank balance takes no step of a person here.",
            )),
            StepFailed::Refused(StepRefused::Busy) => Self::Unavailable(Rejection::new(
                "CHECKPOINT_BUSY",
                "A comparison of the bank balance holds the checkpoint; send the same request again.",
            )),
            StepFailed::Refused(StepRefused::RequestReused) => Self::Conflict(Rejection::new(
                "REQUEST_ID_REUSED",
                "This requestId was used for another step; send a new one.",
            )),
            StepFailed::Refused(StepRefused::StateMoved) => Self::Conflict(Rejection::new(
                "STATE_MOVED",
                "The state of the checkpoint moved since you read it; read it again and send its revision.",
            )),
            StepFailed::Refused(StepRefused::NotFound(error)) => Self::NotFound(Rejection::new(
                error,
                "Nothing of the checkpoint of the bank balance has this id.",
            )),
            StepFailed::Refused(StepRefused::Conflict(error)) => Self::Conflict(Rejection::new(
                error,
                "The checkpoint of the bank balance is not in a state that takes this step; read it again.",
            )),
        }
    }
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

fn single<'a>(pairs: &'a [(String, String)], key: &str) -> Result<Option<&'a str>, ()> {
    let mut sent = pairs.iter().filter(|(name, _)| name == key);
    let first = sent.next().map(|(_, value)| value.as_str());
    if sent.next().is_some() {
        return Err(());
    }
    Ok(first)
}

fn page(pairs: &[(String, String)]) -> Result<Page, Refused> {
    Page::asked(pairs).map_err(Refused::Answered)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparisonList {
    comparisons: Vec<ComparisonView>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BalanceDifferenceList {
    differences: Vec<BalanceDifferenceView>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BalanceChangeList {
    changes: Vec<BalanceChangeView>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparisonView {
    comparison_id: i64,
    day: String,
    outcome: &'static str,
    attempts: i32,
    cut_off: Option<String>,
    statement_revision: Option<i32>,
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
    built_on_comparison_id: Option<i64>,
    built_on_sums_state: Option<&'static str>,
    built_on_verification_id: Option<i64>,
    completion_mode: Option<&'static str>,
    evidence: Option<&'static str>,
    revisable: bool,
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
            statement_revision: compared.statement_revision,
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
            built_on_comparison_id: compared.built_on.map(|on| on.comparison_id),
            built_on_sums_state: compared.built_on.map(|on| on.sums.name()),
            built_on_verification_id: compared.built_on.and_then(|on| on.verification_id),
            completion_mode: compared.completion_mode.map(|mode| mode.name()),
            evidence: compared.original.map(|original| original.evidence.name()),
            revisable: compared.original.is_some_and(|original| original.revisable),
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

fn checkpoint_reader(headers: &HeaderMap) -> Result<(), Refused> {
    match (
        requester(headers),
        headers.contains_key(SERVICE_HEADER),
        staff_named(headers).filter(|staff| staff.chars().count() <= LONGEST_STAFF),
    ) {
        (Requester::AdminConsole, false, Some(_)) => Ok(()),
        _ => Err(Refused::Answered(Box::new(
            STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        ))),
    }
}

async fn owed_works(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        checkpoint_reader(&headers)?;
        let page: QueuePage<OwedKey> = QueuePage::asked(&pairs).map_err(Refused::Answered)?;
        let after = page
            .after
            .map(|mark| (mark.since, mark.id.owing, mark.id.id));
        let (found, total) = balances.owed_works(after, page.one_more()).await?;
        let queued = page.cut(found, |owed| Mark {
            since: owed.since,
            id: OwedKey {
                owing: owed.owing,
                id: owed.id,
            },
        });
        let works: Vec<OwedWorkView> = queued.items.into_iter().map(Into::into).collect();
        Ok(json!({ "works": works, "nextAfter": queued.next_after, "total": total }))
    };
    answered(uri.path(), answer.await)
}

async fn balance_checkpoint(
    State(balances): BalanceService,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        checkpoint_reader(&headers)?;
        let page = page(&pairs)?;
        let mut view = balances.checkpoint(page.before, page.one_more()).await?;
        let listed = page.cut(std::mem::take(&mut view.findings), |found| found.finding_id);
        Ok(CheckpointStateView::of(
            view,
            listed.items,
            listed.next_before,
        ))
    };
    answered(uri.path(), answer.await)
}

async fn balance_comparisons(
    State(balances): BalanceService,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = page(&pairs)?;
        let listed = page.cut(
            balances.comparisons(page.before, page.one_more()).await?,
            |row| row.comparison_id,
        );
        Ok(ComparisonList {
            comparisons: listed.items.into_iter().map(Into::into).collect(),
            next_before: listed.next_before,
        })
    };
    answered(uri.path(), answer.await)
}

async fn balance_differences(
    State(balances): BalanceService,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let page = page(&pairs)?;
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
        let listed = page.cut(
            balances
                .differences(unresolved_only, page.before, page.one_more())
                .await?,
            |row| row.difference_id,
        );
        Ok(BalanceDifferenceList {
            differences: listed.items.into_iter().map(Into::into).collect(),
            next_before: listed.next_before,
        })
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
        let page = page(&pairs)?;
        let listed = page.cut(
            balances
                .difference_changes(id, page.before, page.one_more())
                .await?
                .ok_or(BalanceActFailed::NotFound)?,
            |row| row.change_id,
        );
        Ok(BalanceChangeList {
            changes: listed.items.into_iter().map(Into::into).collect(),
            next_before: listed.next_before,
        })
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

pub const RETIREMENT_ROUTE: &str = "/money/top-up-retirement";
pub const RETIREMENT_NOTICES_ROUTE: &str = "/money/top-up-retirement/notices";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RetirementDetail {
    retirement_id: String,
    method: &'static str,
    drain_version: i32,
    admission_closed_at: String,
    certified_at: String,
    certified_by: String,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    legacy_top_ups: i64,
    notices_expected: i64,
    notice_set_digest: String,
    notice_evidence_digest: String,
    notice_evidence_reference: String,
}

impl From<Retirement> for RetirementDetail {
    fn from(kept: Retirement) -> Self {
        Self {
            retirement_id: kept.retirement_id.to_string(),
            method: kept.method.name(),
            drain_version: kept.drain_version,
            admission_closed_at: text(kept.admission_closed_at),
            certified_at: text(kept.certified_at),
            certified_by: kept.certified_by,
            reason_code: kept.reason_code,
            reason: kept.reason_note,
            reference: kept.reason_reference,
            legacy_top_ups: kept.legacy_top_ups,
            notices_expected: kept.notices_expected,
            notice_set_digest: kept.notice_set_digest,
            notice_evidence_digest: kept.notice_evidence_digest,
            notice_evidence_reference: kept.notice_evidence_reference,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RetirementStateDetail {
    retired: bool,
    safe_now: bool,
    admission_closed_at: Option<String>,
    record: Option<RetirementDetail>,
    drain: Drain,
}

impl From<RetirementState> for RetirementStateDetail {
    fn from(state: RetirementState) -> Self {
        let safe_now = state.safe_now();
        Self {
            retired: state.record.is_some(),
            safe_now,
            admission_closed_at: state.admission_closed_at.map(text),
            drain: state.drain.into(),
            record: state.record.map(RetirementDetail::from),
        }
    }
}

async fn top_up_retirement(State(money): Service) -> Response {
    match money.retirement().await {
        Ok(state) => Json(RetirementStateDetail::from(state)).into_response(),
        Err(StoreFailed) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Rejection::new(
                "RETIREMENT_UNREADABLE",
                "The retirement of the old top-ups and what is left of them could not be read. Nothing is known about them until they are.",
            )),
        )
            .into_response(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LegacyNoticeDetail {
    message_id: String,
    request_id: String,
    membership_id: String,
    amount: String,
    recharged_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LegacyNoticesDetail {
    count: i64,
    digest: String,
    notices: Vec<LegacyNoticeDetail>,
}

impl From<LegacyNotices> for LegacyNoticesDetail {
    fn from(set: LegacyNotices) -> Self {
        Self {
            count: set.count(),
            digest: set.digest,
            notices: set
                .notices
                .into_iter()
                .map(|notice| LegacyNoticeDetail {
                    message_id: notice.message_id,
                    request_id: notice.request_id,
                    membership_id: notice.membership_id,
                    amount: notice.amount,
                    recharged_at: notice.recharged_at,
                })
                .collect(),
        }
    }
}

async fn legacy_notices(State(money): Service, uri: Uri) -> Response {
    let answer = async { Ok(LegacyNoticesDetail::from(money.legacy_notices().await?)) };
    answered(uri.path(), answer.await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetirementSent {
    #[serde(flatten)]
    reason: ReasonSent,
    #[serde(default)]
    notices_expected: Sent<Whole>,
    #[serde(default)]
    notice_set_digest: Sent<String>,
    #[serde(default)]
    notice_evidence_digest: Sent<String>,
    #[serde(default)]
    notice_evidence_reference: Sent<String>,
}

fn invalid_retirement() -> Refused {
    Refused::Rejected(Rejection::new(
        "INVALID_RETIREMENT",
        "Send noticesExpected as a count of 0 or more, noticeSetDigest and noticeEvidenceDigest as 64 small hex digits, and noticeEvidenceReference naming where the evidence is kept.",
    ))
}

fn retirement_asked(headers: &HeaderMap, body: &Bytes) -> Result<RetirementAsked, Refused> {
    let sent: RetirementSent = body::read(headers, body)?;
    let reason = staff_reason(sent.reason, headers).map_err(Refused::Answered)?;
    if reason.reference.is_none() {
        return Err(Refused::Answered(Box::new(evidence_required())));
    }
    let code = ReasonCode::named(reason.code).ok_or(Refused::Failed)?;
    let digest = |sent: Sent<String>| {
        sent.read()
            .ok()
            .flatten()
            .filter(|digest| well_formed_digest(digest))
    };
    let notices_expected = sent
        .notices_expected
        .read()
        .ok()
        .flatten()
        .and_then(|count| count.within(0, i64::MAX))
        .ok_or_else(invalid_retirement)?;
    let notice_set_digest = digest(sent.notice_set_digest).ok_or_else(invalid_retirement)?;
    let notice_evidence_digest =
        digest(sent.notice_evidence_digest).ok_or_else(invalid_retirement)?;
    let notice_evidence_reference = sent
        .notice_evidence_reference
        .read()
        .ok()
        .flatten()
        .map(|reference| reference.trim().to_owned())
        .filter(|reference| !reference.is_empty() && reference.chars().count() <= 500)
        .ok_or_else(invalid_retirement)?;
    Ok(RetirementAsked {
        reason: Reason {
            code,
            note: reason.note,
            reference: reason.reference,
            staff: reason.staff,
        },
        notices_expected,
        notice_set_digest,
        notice_evidence_digest,
        notice_evidence_reference,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RetirementRefused {
    error: &'static str,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    drain: Option<Drain>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notices: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notice_set_digest: Option<String>,
}

impl From<RetirementFailed> for Refused {
    fn from(failed: RetirementFailed) -> Self {
        let refused = |error, message, drain, notices: Option<(i64, String)>| {
            let (notices, notice_set_digest) = notices.unzip();
            Self::Answered(Box::new(
                (
                    StatusCode::CONFLICT,
                    Json(RetirementRefused {
                        error,
                        message,
                        drain,
                        notices,
                        notice_set_digest,
                    }),
                )
                    .into_response(),
            ))
        };
        match failed {
            RetirementFailed::NotClosed => refused(
                "TOP_UPS_NOT_CLOSED",
                "money-service still starts top-ups, so its old top-ups are not retired. Close the admission first. Nothing changed.",
                None,
                None,
            ),
            RetirementFailed::NotDrained(drain) => refused(
                "TOP_UPS_NOT_DRAINED",
                "Work of the old top-ups is left, as drain says, so they are not retired. Nothing changed.",
                Some(drain.into()),
                None,
            ),
            RetirementFailed::NoticesChanged { count, digest } => refused(
                "NOTICES_CHANGED",
                "The notices sent again are not the set the evidence was checked against. Read them again, check them again and send the new count and digest. Nothing changed.",
                None,
                Some((count, digest)),
            ),
            RetirementFailed::StoreFailed => Self::Failed,
        }
    }
}

async fn retire_top_ups(
    State(money): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let asked = retirement_asked(&headers, &body)?;
        Ok(RetirementStateDetail::from(
            money.retire_top_ups(&asked).await?,
        ))
    };
    answered(uri.path(), answer.await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SumsView {
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    entries: i64,
    lines: i64,
}

impl From<LedgerVector> for SumsView {
    fn from(vector: LedgerVector) -> Self {
        Self {
            openings: vector.sums.openings,
            remittances: vector.sums.remittances,
            payouts: vector.sums.payouts,
            other: vector.sums.other,
            recharges_held: vector.sums.recharges_held,
            entries: vector.entries,
            lines: vector.lines,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointFactsView {
    history_stopped: Option<&'static str>,
    quarantined_from_checkpoint_id: Option<i64>,
    lines_unseen: i64,
    findings_unsettled: i64,
    reads_differ: bool,
    candidate_confirmed: bool,
    head_standing: &'static str,
    verification_owed_for_checkpoint_id: Option<i64>,
}

impl From<Facts> for CheckpointFactsView {
    fn from(facts: Facts) -> Self {
        Self {
            history_stopped: facts.stopped.map(|stop| stop.eligibility().name()),
            quarantined_from_checkpoint_id: facts.quarantined_from,
            lines_unseen: facts.incident.lines_unseen,
            findings_unsettled: facts.incident.findings_unsettled,
            reads_differ: facts.incident.reads_differ,
            candidate_confirmed: facts.candidate_confirmed,
            head_standing: match facts.standing {
                Standing::Verified => "VERIFIED",
                Standing::Unverified => "UNVERIFIED",
                Standing::VerificationFailed => "VERIFICATION_FAILED",
            },
            verification_owed_for_checkpoint_id: facts.verification_owed_for,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointHeadView {
    checkpoint_id: i64,
    origin: String,
    watermark: String,
    cut_off: String,
    summed: Option<SumsView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepairReadView {
    ordinal: i32,
    summed: Option<SumsView>,
    complete: bool,
    scan_finished: bool,
    lines_not_of_their_entry: Option<i64>,
    lines_unseen: Option<i64>,
    findings_unsettled: Option<i64>,
    failure: Option<String>,
    read_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepairCandidateView {
    candidate_id: i64,
    summed: SumsView,
    pending_revision: i64,
    confirmed_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointRepairView {
    repair_id: i64,
    state: &'static str,
    quarantined_from_checkpoint_id: i64,
    scope: Option<String>,
    scope_reason: Option<String>,
    earliest_invalid_checkpoint_id: Option<i64>,
    cursor_checkpoint_id: Option<i64>,
    last_failure: Option<String>,
    started_at: String,
    changed_at: String,
    reads_kept: i64,
    reads: Vec<RepairReadView>,
    candidate: Option<RepairCandidateView>,
}

impl From<RepairView> for CheckpointRepairView {
    fn from(run: RepairView) -> Self {
        Self {
            repair_id: run.repair_id,
            state: run.state.name(),
            quarantined_from_checkpoint_id: run.quarantined_from,
            scope: run.scope,
            scope_reason: run.scope_reason,
            earliest_invalid_checkpoint_id: run.earliest_invalid_checkpoint_id,
            cursor_checkpoint_id: run.cursor_checkpoint_id,
            last_failure: run.last_failure,
            started_at: text(run.started_at),
            changed_at: text(run.changed_at),
            reads_kept: run.reads_kept,
            reads: run
                .reads
                .into_iter()
                .map(|read| RepairReadView {
                    ordinal: read.ordinal,
                    summed: read.vector.map(Into::into),
                    complete: read.complete,
                    scan_finished: read.scan_finished,
                    lines_not_of_their_entry: read.lines_not_of_their_entry,
                    lines_unseen: read.lines_unseen,
                    findings_unsettled: read.findings_unsettled,
                    failure: read.failure,
                    read_at: text(read.read_at),
                })
                .collect(),
            candidate: run.candidate.map(|candidate| RepairCandidateView {
                candidate_id: candidate.candidate_id,
                summed: candidate.vector.into(),
                pending_revision: candidate.pending_revision,
                confirmed_at: text(candidate.confirmed_at),
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IntegrityEventView {
    event: String,
    recorded_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IntegrityFindingView {
    finding_id: i64,
    line_id: i64,
    entry_key: String,
    account_type: String,
    amount: i64,
    found_by: String,
    found_at: String,
    settled: bool,
    events: Vec<IntegrityEventView>,
}

impl From<IntegrityFinding> for IntegrityFindingView {
    fn from(found: IntegrityFinding) -> Self {
        Self {
            finding_id: found.finding_id,
            line_id: found.line_id,
            entry_key: found.entry_key,
            account_type: found.account_type,
            amount: found.amount,
            found_by: found.found_by,
            found_at: text(found.found_at),
            settled: found.settled,
            events: found
                .events
                .into_iter()
                .map(|event| IntegrityEventView {
                    event: event.event,
                    recorded_at: text(event.recorded_at),
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwedWorkView {
    work: &'static str,
    id: i64,
    reason: String,
    generation_id: i64,
    first_day: Option<String>,
    next_day: Option<String>,
    last_day: Option<String>,
    since: String,
}

impl From<Owed> for OwedWorkView {
    fn from(owed: Owed) -> Self {
        Self {
            work: owed.owing.name(),
            id: owed.id,
            reason: owed.reason,
            generation_id: owed.generation_id,
            first_day: owed.first_day.map(day_text),
            next_day: owed.next_day.map(day_text),
            last_day: owed.last_day.map(day_text),
            since: text(owed.since),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OwedKey {
    owing: Owing,
    id: i64,
}

impl MarkId for OwedKey {
    fn written(&self) -> String {
        format!("{}-{}", self.owing.name(), self.id)
    }

    fn read(text: &str) -> Option<Self> {
        let (owing, id) = text.split_once('-')?;
        Some(Self {
            owing: Owing::named(owing)?,
            id: id.parse().ok().filter(|id| *id > 0)?,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointStateView {
    revision: i64,
    eligibility: &'static str,
    trusted: bool,
    blockers: Vec<&'static str>,
    facts: CheckpointFactsView,
    head: Option<CheckpointHeadView>,
    repair: Option<CheckpointRepairView>,
    works_open: i64,
    findings: Vec<IntegrityFindingView>,
    next_before: Option<i64>,
}

impl CheckpointStateView {
    fn of(view: CheckpointView, findings: Vec<IntegrityFinding>, next_before: Option<i64>) -> Self {
        Self {
            revision: view.revision,
            eligibility: view.eligibility.name(),
            trusted: view.facts.trusted(),
            blockers: view.facts.blockers(),
            facts: view.facts.into(),
            head: view.head.map(|head| CheckpointHeadView {
                checkpoint_id: head.checkpoint_id,
                origin: head.origin,
                watermark: head.watermark,
                cut_off: text(head.cut_off),
                summed: head.summed.map(Into::into),
            }),
            repair: view.repair.map(Into::into),
            works_open: view.works_open,
            findings: findings.into_iter().map(Into::into).collect(),
            next_before,
        }
    }
}
