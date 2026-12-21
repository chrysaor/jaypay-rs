use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use crate::{
    application::{LedgerPage, PayoutControl, Wallet},
    domain::{
        Activation, ActivationAsked, Asked, ControlBlock, ControlReceipt, ControlSeen, Cutover,
        Debit, DebitVoiding, ENTRY_NOT_POSTABLE, FrozenStop, HandoverRun, LedgerAnswer,
        MembershipId, MerchantLedger, MoneyControl, PaidTwice, Payment, Posted, Reason,
        Reconciliation, Refund, RefundDispatch, RefundLedgerAnswer, RefundLineMode, RefundRefusal,
        SettlementHold, StopCause,
    },
};

const RECOVERABLE: &str = "RECOVERABLE";
const RECOVERED: &str = "RECOVERED";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaidTwiceClaim<'a> {
    request_id: &'a str,
    payment_id: String,
    merchant_id: String,
    amount: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimRecovery<'a> {
    request_id: &'a str,
    staff: &'a str,
    reason_code: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaimAnswer {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

const SUCCEEDED: i64 = 1;
const FAILED: i64 = 2;
const VOIDED: i64 = 4;

pub struct MoneyService {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MoneyChangingRequest<'a> {
    request_id: &'a str,
    target_membership_id: &'a str,
    amount: i64,
    merchant_id: &'a str,
    fee: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoneyChangingResult {
    #[serde(default)]
    money_changing_request_id: Option<String>,
    #[serde(default)]
    money_changing_result_status: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidRequest<'a> {
    request_id: &'a str,
    target_membership_id: &'a str,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoidResult {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutRecord<'a> {
    payment_id: &'a str,
    debit_request_id: &'a str,
    merchant_id: &'a str,
    amount: i64,
    fee: i64,
    offset: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutConfirmation<'a> {
    payment_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundRecord<'a> {
    payment_id: &'a str,
    refund_id: &'a str,
    debit_request_id: &'a str,
    payer_id: &'a str,
    merchant_id: &'a str,
    amount: i64,
    fee: i64,
    after_payout: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayoutAnswer {
    #[serde(default)]
    payment_id: Option<String>,
    #[serde(default)]
    entry_key: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    recorded: Option<String>,
    #[serde(default)]
    debit_request_id: Option<String>,
    #[serde(default)]
    merchant_id: Option<String>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    owed: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    sent: Option<i64>,
    #[serde(default)]
    refund_id: Option<String>,
    #[serde(default)]
    amount: Option<i64>,
    #[serde(default)]
    fee: Option<i64>,
    #[serde(default)]
    after_payout: Option<bool>,
}

impl PayoutAnswer {
    fn posted(&self) -> Option<Posted> {
        Posted::named(self.recorded.as_deref())
    }

    fn of_the_payout(&self, asked: &PayoutRecord<'_>) -> bool {
        let debit_matches = match (self.posted(), self.debit_request_id.as_deref()) {
            (Some(Posted::Now | Posted::Before), Some(id)) => id == asked.debit_request_id,
            (Some(Posted::Before), None) => true,
            _ => false,
        };
        debit_matches
            && self
                .entry_key
                .as_deref()
                .and_then(|key| key.strip_prefix("payout:"))
                == Some(asked.payment_id)
            && self.merchant_id.as_deref() == Some(asked.merchant_id)
            && self.currency.as_deref() == Some("KRW")
            && self.amount == Some(asked.amount)
            && self.owed == Some(asked.amount)
            && self.offset == Some(asked.offset)
            && self.sent == Some(asked.amount - asked.offset)
    }

    fn of_payment(&self, payment_id: &str) -> bool {
        self.payment_id.as_deref() == Some(payment_id)
    }

    fn not_postable(status: StatusCode, answer: Option<&Self>, request: &str) -> bool {
        let defect = answer.filter(|answer| {
            status == StatusCode::INTERNAL_SERVER_ERROR
                && answer.error.as_deref() == Some(ENTRY_NOT_POSTABLE)
        });
        if let Some(defect) = defect {
            error!(
                request,
                entry_key = defect.entry_key.as_deref(),
                reason = defect.reason.as_deref(),
                "money-service cannot post the entry of {}, so it is not sent again by itself",
                request
            );
        }
        defect.is_some()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Defect {
    error: String,
    #[serde(default)]
    entry_key: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

fn not_postable(status: StatusCode, body: &[u8], request: &str) -> bool {
    let answer = serde_json::from_slice::<Defect>(body)
        .ok()
        .map(|defect| PayoutAnswer {
            entry_key: defect.entry_key,
            error: Some(defect.error),
            reason: defect.reason,
            ..PayoutAnswer::default()
        });
    PayoutAnswer::not_postable(status, answer.as_ref(), request)
}

const NO_WALLET_TO_RECEIVE: &str = "NO_WALLET_TO_RECEIVE";
const MERCHANT_MONEY_HELD: &str = "MERCHANT_MONEY_HELD";
const PAYOUTS_BLOCKED: &str = "PAYOUTS_BLOCKED";
const PAYOUT_QUOTE_STALE: &str = "PAYOUT_QUOTE_STALE";

const GATING_FOUND: &str = "MISMATCH";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LedgerReconciliation {
    #[serde(default)]
    difference: Option<i64>,
    #[serde(default)]
    unbalanced_entries: Option<i64>,
    #[serde(default)]
    mismatched_wallet_count: Option<i64>,
    #[serde(default)]
    result: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MerchantLedgerAnswer {
    merchant_id: String,
    payables: i64,
    open_payouts: i64,
    confirmed_payouts: i64,
    #[serde(default)]
    refunds: i64,
    #[serde(default)]
    receivable: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MerchantLedgersAnswer {
    fee_revenue: i64,
    merchants: Vec<MerchantLedgerAnswer>,
    next_after: Option<String>,
}

impl MerchantLedgersAnswer {
    fn page(self) -> Option<LedgerPage> {
        Some(LedgerPage {
            fee_revenue: self.fee_revenue,
            merchants: self
                .merchants
                .into_iter()
                .map(|merchant| {
                    Some((
                        merchant.merchant_id.parse::<i64>().ok()?,
                        MerchantLedger {
                            payables: merchant.payables,
                            open_payouts: merchant.open_payouts,
                            confirmed_payouts: merchant.confirmed_payouts,
                            refunds: merchant.refunds,
                            receivable: merchant.receivable,
                        },
                    ))
                })
                .collect::<Option<Vec<_>>>()?,
            next_after: self.next_after,
        })
    }
}

impl MoneyService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn ledger_reply(
        &self,
        route: &'static str,
        payment_id: &str,
        request: &impl Serialize,
    ) -> Option<(StatusCode, Option<PayoutAnswer>)> {
        match self
            .client
            .exchange(Method::POST, &self.base, route, &[], |builder| {
                builder.json(request)
            })
            .await
        {
            Ok(reply) => Some((
                reply.status,
                serde_json::from_slice::<PayoutAnswer>(&reply.body).ok(),
            )),
            Err(unanswered) => {
                warn!(payment_id, route, error = %unanswered, "money-service did not answer about a payment");
                None
            }
        }
    }

    async fn ledger(
        &self,
        route: &'static str,
        payment_id: &str,
        request: &impl Serialize,
        as_asked: impl Fn(&PayoutAnswer) -> bool,
    ) -> LedgerAnswer {
        let Some((status, answer)) = self.ledger_reply(route, payment_id, request).await else {
            return LedgerAnswer::NotAnswered;
        };
        if status.is_success()
            && let Some(answer) = answer
                .as_ref()
                .filter(|answer| answer.of_payment(payment_id))
        {
            return match answer.posted().filter(|_| as_asked(answer)) {
                Some(posted) => LedgerAnswer::Recorded(posted),
                None => {
                    error!(
                        payment_id,
                        route,
                        recorded = answer.recorded.as_deref(),
                        owed = answer.owed,
                        offset = answer.offset,
                        sent = answer.sent,
                        "money-service answered a payout recorded with other facts than the one that was asked, so nothing is sent for it"
                    );
                    LedgerAnswer::Refused(SettlementHold::LedgerRefused)
                }
            };
        }
        warn!(
            payment_id,
            route,
            status = status.as_u16(),
            "money-service did not record the payout of a payment in the ledger"
        );
        if PayoutAnswer::not_postable(status, answer.as_ref(), payment_id) {
            return LedgerAnswer::Refused(SettlementHold::EntryNotPostable);
        }
        let error = answer.and_then(|answer| answer.error);
        if status == StatusCode::CONFLICT
            && matches!(
                error.as_deref(),
                Some(MERCHANT_MONEY_HELD | PAYOUTS_BLOCKED)
            )
        {
            return LedgerAnswer::NotAnswered;
        }
        if status == StatusCode::CONFLICT && error.as_deref() == Some(PAYOUT_QUOTE_STALE) {
            return LedgerAnswer::QuoteStale;
        }
        if matches!(status, StatusCode::BAD_REQUEST | StatusCode::CONFLICT) {
            return LedgerAnswer::Refused(SettlementHold::of_the_ledger_refusal(error.as_deref()));
        }
        LedgerAnswer::NotAnswered
    }
}

impl MoneyService {
    async fn claim(
        &self,
        route: &'static str,
        request_id: &str,
        request: &impl Serialize,
    ) -> Option<String> {
        match self
            .client
            .post::<_, ClaimAnswer>(&self.base, route, &[], request)
            .await
        {
            Ok(reply) if reply.status.is_success() => reply
                .body
                .filter(|answer| answer.request_id.as_deref() == Some(request_id))
                .and_then(|answer| answer.status),
            Ok(reply) => {
                warn!(
                    request_id,
                    route,
                    status = reply.status.as_u16(),
                    "money-service refused a claim on a merchant"
                );
                None
            }
            Err(unanswered) => {
                warn!(request_id, route, error = %unanswered, "money-service did not answer about a claim on a merchant");
                None
            }
        }
    }
}

impl Wallet for MoneyService {
    async fn debit(&self, payment: &Payment) -> Debit {
        let request_id = payment.debit_request_id();
        let request = MoneyChangingRequest {
            request_id: &request_id,
            target_membership_id: payment.request.payer.as_str(),
            amount: payment.request.price.amount(),
            merchant_id: payment.request.merchant.as_str(),
            fee: payment.charge.fee,
        };
        match self
            .client
            .exchange(
                Method::POST,
                &self.base,
                "/money/decrease",
                &[],
                |builder| builder.json(&request),
            )
            .await
        {
            Ok(reply) => {
                if not_postable(reply.status, &reply.body, &request_id) {
                    return Debit::NotPostable;
                }
                if reply.status.is_success()
                    && let Ok(result) = serde_json::from_slice::<MoneyChangingResult>(&reply.body)
                    && result.money_changing_request_id.as_deref() == Some(request_id.as_str())
                {
                    match result.money_changing_result_status {
                        SUCCEEDED => return Debit::Succeeded,
                        FAILED | VOIDED => return Debit::Failed,
                        _ => {}
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm the debit"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the debit");
            }
        }
        Debit::Unconfirmed
    }

    async fn void_debit(&self, payment: &Payment) -> DebitVoiding {
        let request_id = payment.debit_request_id();
        let request = VoidRequest {
            request_id: &request_id,
            target_membership_id: payment.request.payer.as_str(),
            amount: payment.request.price.amount(),
        };
        match self
            .client
            .post::<_, VoidResult>(&self.base, "/money/decrease/void", &[], &request)
            .await
        {
            Ok(reply) => {
                if let Some(result) = &reply.body
                    && result.request_id.as_deref() == Some(request_id.as_str())
                {
                    let voiding =
                        DebitVoiding::named(result.outcome.as_deref().unwrap_or_default());
                    if voiding != DebitVoiding::Unconfirmed {
                        return voiding;
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm what became of the debit"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the void of the debit");
            }
        }
        DebitVoiding::Unconfirmed
    }

    async fn record_payout(&self, payment: &Payment) -> LedgerAnswer {
        let payment_id = payment.id.to_string();
        let request = PayoutRecord {
            payment_id: &payment_id,
            debit_request_id: &payment.debit_request_id(),
            merchant_id: payment.request.merchant.as_str(),
            amount: payment.payout_owed(),
            fee: payment.payout_fee(),
            offset: payment.payout_offset(),
        };
        self.ledger("/ledger/payouts", &payment_id, &request, |answer| {
            answer.of_the_payout(&request)
        })
        .await
    }

    async fn record_refund(
        &self,
        refund: &Refund,
        dispatch: &RefundDispatch,
    ) -> RefundLedgerAnswer {
        let payment_id = refund.payment_id.to_string();
        let refund_id = refund.id.to_string();
        let request = RefundRecord {
            payment_id: &payment_id,
            refund_id: &refund_id,
            debit_request_id: &refund.debit_request_id(),
            payer_id: refund.payer.as_str(),
            merchant_id: refund.merchant.as_str(),
            amount: refund.split.amount,
            fee: refund.split.fee_back,
            after_payout: dispatch.asked_after_payout,
        };
        let by_ledger = dispatch.mode == RefundLineMode::Ledger;
        let route = if by_ledger {
            "/ledger/refund-decisions"
        } else {
            "/ledger/refunds"
        };
        let Some((status, answer)) = self.ledger_reply(route, &payment_id, &request).await else {
            return RefundLedgerAnswer::NotAnswered;
        };
        if status.is_success() && by_ledger {
            return match answer {
                Some(PayoutAnswer {
                    payment_id: Some(of_payment),
                    refund_id: Some(of_refund),
                    entry_key: Some(entry_key),
                    amount: Some(amount),
                    fee: Some(fee),
                    after_payout: Some(after_payout),
                    ..
                }) if of_payment == payment_id
                    && of_refund == refund_id
                    && amount == refund.split.amount
                    && fee == refund.split.fee_back =>
                {
                    RefundLedgerAnswer::Recorded(entry_key, Some(after_payout))
                }
                _ => {
                    error!(
                        refund_id = refund.id,
                        payment_id = refund.payment_id,
                        status = status.as_u16(),
                        "money-service answered refund {} of payment {} as recorded without naming that refund, its amount, its fee and the side it is recorded on, so the refund is not concluded on this answer and it is not sent again by itself",
                        refund.id,
                        refund.payment_id
                    );
                    RefundLedgerAnswer::NotPostable
                }
            };
        }
        if status.is_success()
            && let Some(PayoutAnswer {
                entry_key: Some(entry_key),
                ..
            }) = answer
        {
            return RefundLedgerAnswer::Recorded(entry_key, None);
        }
        if PayoutAnswer::not_postable(status, answer.as_ref(), &refund_id) {
            return RefundLedgerAnswer::NotPostable;
        }
        let error = answer.and_then(|answer| answer.error);
        warn!(
            refund_id = refund.id,
            payment_id = refund.payment_id,
            status = status.as_u16(),
            error = error.as_deref(),
            "money-service did not record the refund of a payment in the ledger"
        );
        match status {
            StatusCode::CONFLICT if error.as_deref() == Some(NO_WALLET_TO_RECEIVE) => {
                RefundLedgerAnswer::NoWalletToReceive
            }
            StatusCode::CONFLICT if error.as_deref() == Some(MERCHANT_MONEY_HELD) => {
                RefundLedgerAnswer::NotAnswered
            }
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT if by_ledger => {
                match RefundRefusal::of_nothing_recorded(error.as_deref()) {
                    Some(refusal) => RefundLedgerAnswer::Refused(refusal),
                    None => {
                        error!(
                            refund_id = refund.id,
                            payment_id = refund.payment_id,
                            status = status.as_u16(),
                            error = error.as_deref(),
                            "money-service refused refund {} of payment {} with an answer that does not say that nothing was recorded, so the refund is not refused, what it set aside is kept, and it is not sent again by itself",
                            refund.id,
                            refund.payment_id
                        );
                        RefundLedgerAnswer::NotPostable
                    }
                }
            }
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT => {
                RefundLedgerAnswer::Refused(RefundRefusal::of_the_ledger(error.as_deref()))
            }
            _ => RefundLedgerAnswer::NotAnswered,
        }
    }

    async fn confirm_payout(&self, payment: &Payment) -> bool {
        let payment_id = payment.id.to_string();
        let request = PayoutConfirmation {
            payment_id: &payment_id,
        };
        matches!(
            self.ledger("/ledger/payouts/confirm", &payment_id, &request, |_| true)
                .await,
            LedgerAnswer::Recorded(_)
        )
    }

    async fn claim_paid_twice(&self, paid: &PaidTwice) -> bool {
        let request = PaidTwiceClaim {
            request_id: &paid.request_id,
            payment_id: paid.payment_id.to_string(),
            merchant_id: paid.merchant_id.to_string(),
            amount: paid.amount,
        };
        self.claim("/ledger/bank-claims/paid-twice", &paid.request_id, &request)
            .await
            .is_some_and(|status| status == RECOVERABLE || status == RECOVERED)
    }

    async fn recover_claim(&self, request_id: &str, reason: &Reason) -> bool {
        let request = ClaimRecovery {
            request_id,
            staff: &reason.staff,
            reason_code: reason.code.as_str(),
            reason: &reason.note,
            reference: reason.reference.as_deref(),
        };
        self.claim("/ledger/bank-claims/recover", request_id, &request)
            .await
            .is_some_and(|status| status == RECOVERED)
    }

    async fn reconcile(&self) -> Option<Reconciliation> {
        match self
            .client
            .get::<LedgerReconciliation>(&self.base, "/ledger/reconciliation", &[])
            .await
        {
            Ok(reply) => {
                if let Some(LedgerReconciliation {
                    difference: Some(difference),
                    unbalanced_entries: Some(unbalanced_entries),
                    mismatched_wallet_count: Some(mismatched_wallet_count),
                    result,
                }) = reply.body
                {
                    return Some(Reconciliation {
                        difference,
                        unbalanced_entries,
                        mismatched_wallet_count,
                        gating_found: result.as_deref() == Some(GATING_FOUND),
                    });
                }
                warn!(
                    status = reply.status.as_u16(),
                    "money-service did not answer the reconciliation of the ledger"
                );
            }
            Err(unanswered) => {
                warn!(error = %unanswered, "money-service did not answer the reconciliation of the ledger");
            }
        }
        None
    }

    async fn merchant_ledgers(&self, up_to: i64, after: Option<&str>) -> Option<LedgerPage> {
        let up_to = up_to.to_string();
        let mut query = vec![("upTo", up_to.as_str())];
        if let Some(after) = after {
            query.push(("after", after));
        }
        match self
            .client
            .exchange(
                Method::GET,
                &self.base,
                "/ledger/merchants",
                &[],
                |builder| builder.query(&query),
            )
            .await
        {
            Ok(reply) => {
                let page = serde_json::from_slice::<MerchantLedgersAnswer>(&reply.body)
                    .ok()
                    .filter(|_| reply.status.is_success())
                    .and_then(MerchantLedgersAnswer::page);
                if page.is_none() {
                    warn!(
                        status = reply.status.as_u16(),
                        "money-service did not answer the ledger of each merchant"
                    );
                }
                page
            }
            Err(unanswered) => {
                warn!(error = %unanswered, "money-service did not answer the ledger of each merchant");
                None
            }
        }
    }
}

const HANDOVER_WAITS_AT_MOST: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReceiptAnswer {
    block_id: i64,
    outcome: String,
    scope: String,
    merchant_id: Option<String>,
    cause: String,
    incarnation: String,
    revision: i64,
}

impl ReceiptAnswer {
    fn of(self, command_key: &str) -> ControlReceipt {
        ControlReceipt {
            command_key: command_key.to_owned(),
            block_id: self.block_id,
            outcome: self.outcome,
            scope: self.scope,
            merchant_id: self.merchant_id,
            cause: self.cause,
            incarnation: self.incarnation,
            revision: self.revision,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptReceiptAnswer {
    block_id: Option<i64>,
    outcome: String,
    scope: Option<String>,
    merchant_id: Option<String>,
    cause: Option<String>,
    incarnation: String,
    revision: i64,
}

impl KeptReceiptAnswer {
    fn of(self, command_key: &str) -> Option<ControlReceipt> {
        Some(
            ReceiptAnswer {
                block_id: self.block_id?,
                outcome: self.outcome,
                scope: self.scope?,
                merchant_id: self.merchant_id,
                cause: self.cause?,
                incarnation: self.incarnation,
                revision: self.revision,
            }
            .of(command_key),
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunAnswer {
    run_id: i64,
    outcome: String,
    result: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivationAnswer {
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

impl ActivationAnswer {
    fn read(self) -> Option<Activation> {
        let answer = self;
        Some(Activation {
            activation_key: answer.activation_key,
            cutover_id: uuid::Uuid::parse_str(&answer.cutover_id).ok()?,
            source_digest: answer.source_digest,
            environment: answer.environment,
            incarnation: answer.incarnation,
            activation_revision: answer.activation_revision,
            run_id: answer.run_id,
            evidence_max_age_seconds: answer.evidence_max_age_seconds,
            activated_at: answer.activated_at,
        })
    }
}

fn read<T>(asked: Asked<Option<T>>) -> Asked<T> {
    match asked {
        Asked::Answered(Some(answer)) => Asked::Answered(answer),
        Asked::Answered(None) | Asked::NotAnswered => Asked::NotAnswered,
        Asked::Refused {
            status,
            error,
            message,
        } => Asked::Refused {
            status,
            error,
            message,
        },
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockAnswer {
    block_id: i64,
    scope: String,
    merchant_id: Option<String>,
    cause: String,
    opened_at: String,
    staff: Option<String>,
    reason_code: Option<String>,
    reason: Option<String>,
    reference: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControlAnswer {
    incarnation: String,
    revision: i64,
    enforced_since: Option<String>,
    evidence_max_age_seconds: Option<i32>,
    evidence_read_at: Option<String>,
    #[serde(default)]
    runs_past_their_deadline: i64,
    blocks: Vec<BlockAnswer>,
    activation: Option<ActivationAnswer>,
}

#[derive(Deserialize)]
struct RefusalAnswer {
    error: Option<String>,
    message: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ByStaff<'a> {
    staff: &'a str,
    reason_code: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
}

impl<'a> ByStaff<'a> {
    fn of(by: &'a Reason) -> Self {
        Self {
            staff: &by.staff,
            reason_code: by.code.as_str(),
            reason: &by.note,
            reference: by.reference.as_deref(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeenSent<'a> {
    incarnation: &'a str,
    revision: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandSent<'a> {
    command_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    merchant_id: Option<&'a str>,
    #[serde(flatten)]
    seen: Option<SeenSent<'a>>,
    #[serde(flatten)]
    by: ByStaff<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportSource<'a> {
    stop_id: i64,
    stopped_at: &'a str,
    stopped_by: Option<&'a str>,
    reason_code: Option<&'a str>,
    reason: &'a str,
    reference: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportAsked<'a> {
    command_key: &'a str,
    cause: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    merchant_id: Option<String>,
    source: ImportSource<'a>,
    #[serde(flatten)]
    by: ByStaff<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HandoverNamed<'a> {
    cutover_id: String,
    source_digest: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoveredStop<'a> {
    command_key: &'a str,
    block_id: i64,
    scope: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    merchant_id: Option<&'a str>,
    cause: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivationSent<'a> {
    command_key: &'a str,
    #[serde(flatten)]
    handover: HandoverNamed<'a>,
    environment: &'a str,
    run_id: i64,
    evidence_max_age_seconds: i32,
    empty_ledger_accepted: bool,
    covered: Vec<CoveredStop<'a>>,
    preflight: serde_json::Value,
    #[serde(flatten)]
    by: ByStaff<'a>,
}

impl MoneyService {
    async fn control_asked<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        route: &'static str,
        variables: &[&str],
        request: Option<&(impl Serialize + Sync)>,
    ) -> Asked<T> {
        let read = method == Method::GET;
        let reply = self
            .client
            .exchange(method, &self.base, route, variables, |builder| {
                let builder = if read {
                    builder
                } else {
                    builder.timeout(HANDOVER_WAITS_AT_MOST)
                };
                match request {
                    Some(request) => builder.json(request),
                    None => builder,
                }
            })
            .await;
        let reply = match reply {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(route, error = %unanswered, "money-service did not answer about the payout control");
                return Asked::NotAnswered;
            }
        };
        if reply.status.as_u16() == 429 || reply.status.is_server_error() {
            warn!(
                route,
                status = reply.status.as_u16(),
                "money-service did not take the request about the payout control now, so it is sent again"
            );
            return Asked::NotAnswered;
        }
        if reply.status.is_success() {
            return match serde_json::from_slice::<T>(&reply.body) {
                Ok(answer) => Asked::Answered(answer),
                Err(_) => {
                    warn!(
                        route,
                        "money-service answered about the payout control in a form that is not read"
                    );
                    Asked::NotAnswered
                }
            };
        }
        let refusal = serde_json::from_slice::<RefusalAnswer>(&reply.body).ok();
        let (error, message) = refusal
            .map(|refusal| (refusal.error, refusal.message))
            .unwrap_or_default();
        Asked::Refused {
            status: reply.status.as_u16(),
            error: error.unwrap_or_default(),
            message: message.unwrap_or_default(),
        }
    }
}

fn mapped<T, U>(asked: Asked<T>, map: impl FnOnce(T) -> U) -> Asked<U> {
    match asked {
        Asked::Answered(answer) => Asked::Answered(map(answer)),
        Asked::Refused {
            status,
            error,
            message,
        } => Asked::Refused {
            status,
            error,
            message,
        },
        Asked::NotAnswered => Asked::NotAnswered,
    }
}

const NOTHING_SENT: Option<&()> = None;

impl PayoutControl for MoneyService {
    async fn control(&self) -> Asked<MoneyControl> {
        read(mapped(
            self.control_asked::<ControlAnswer>(
                Method::GET,
                "/ledger/payout-control",
                &[],
                NOTHING_SENT,
            )
            .await,
            |answer| {
                let activation = match answer.activation {
                    Some(kept) => Some(kept.read()?),
                    None => None,
                };
                Some(MoneyControl {
                    incarnation: answer.incarnation,
                    revision: answer.revision,
                    enforced: answer.enforced_since.is_some(),
                    activation,
                    evidence_max_age_seconds: answer.evidence_max_age_seconds,
                    evidence_read_at: answer.evidence_read_at,
                    runs_past_their_deadline: answer.runs_past_their_deadline,
                    blocks: answer
                        .blocks
                        .into_iter()
                        .map(|block| ControlBlock {
                            block_id: block.block_id,
                            scope: block.scope,
                            merchant_id: block.merchant_id,
                            cause: block.cause,
                            opened_at: block.opened_at,
                            staff: block.staff,
                            reason_code: block.reason_code,
                            reason: block.reason,
                            reference: block.reference,
                        })
                        .collect(),
                })
            },
        ))
    }

    async fn receipt(&self, command_key: &str) -> Asked<Option<ControlReceipt>> {
        match self
            .control_asked::<KeptReceiptAnswer>(
                Method::GET,
                "/ledger/payout-control/commands/{commandKey}",
                &[command_key],
                NOTHING_SENT,
            )
            .await
        {
            Asked::Refused { status: 404, .. } => Asked::Answered(None),
            asked => mapped(asked, |answer| answer.of(command_key)),
        }
    }

    async fn import(&self, stop: &FrozenStop, by: &Reason) -> Asked<ControlReceipt> {
        let command_key = stop.command_key();
        let asked = ImportAsked {
            command_key: &command_key,
            cause: match stop.cause {
                StopCause::Staff => "STAFF",
                StopCause::LedgerDoesNotReconcile => "LEDGER",
            },
            merchant_id: stop.merchant_id.map(|id| id.to_string()),
            source: ImportSource {
                stop_id: stop.stop_id,
                stopped_at: &stop.stopped_at,
                stopped_by: stop.stopped_by.as_deref(),
                reason_code: stop.reason_code.as_deref(),
                reason: &stop.reason,
                reference: stop.reference.as_deref(),
            },
            by: ByStaff::of(by),
        };
        mapped(
            self.control_asked::<ReceiptAnswer>(
                Method::POST,
                "/ledger/payout-blocks/imported",
                &[],
                Some(&asked),
            )
            .await,
            |answer| answer.of(&command_key),
        )
    }

    async fn stop(
        &self,
        command_key: &str,
        merchant: Option<&MembershipId>,
        by: &Reason,
    ) -> Asked<ControlReceipt> {
        let merchant_id = merchant.map(|merchant| merchant.number().to_string());
        mapped(
            self.control_asked::<ReceiptAnswer>(
                Method::POST,
                "/ledger/payout-blocks",
                &[],
                Some(&CommandSent {
                    command_key,
                    merchant_id: merchant_id.as_deref(),
                    seen: None,
                    by: ByStaff::of(by),
                }),
            )
            .await,
            |answer| answer.of(command_key),
        )
    }

    async fn lift(
        &self,
        command_key: &str,
        block_id: i64,
        seen: Option<&ControlSeen>,
        by: &Reason,
    ) -> Asked<ControlReceipt> {
        let block = block_id.to_string();
        let sent = CommandSent {
            command_key,
            merchant_id: None,
            seen: seen.map(|seen| SeenSent {
                incarnation: &seen.incarnation,
                revision: seen.revision,
            }),
            by: ByStaff::of(by),
        };
        let asked = match seen {
            Some(_) => {
                self.control_asked::<ReceiptAnswer>(
                    Method::POST,
                    "/ledger/payout-blocks/{blockId}/lift",
                    &[&block],
                    Some(&sent),
                )
                .await
            }
            None => {
                self.control_asked::<ReceiptAnswer>(
                    Method::POST,
                    "/ledger/payout-blocks/{blockId}/lift-by-reconciliation",
                    &[&block],
                    Some(&sent),
                )
                .await
            }
        };
        mapped(asked, |answer| answer.of(command_key))
    }

    async fn reconcile_for(&self, cutover: &Cutover) -> Asked<HandoverRun> {
        mapped(
            self.control_asked::<RunAnswer>(
                Method::POST,
                "/ledger/payout-control/handover-reconciliations",
                &[],
                Some(&HandoverNamed {
                    cutover_id: cutover.id.to_string(),
                    source_digest: &cutover.source_digest,
                }),
            )
            .await,
            |answer| HandoverRun {
                run_id: answer.run_id,
                outcome: answer.outcome,
                result: answer.result,
            },
        )
    }

    async fn activate(&self, asked: &ActivationAsked<'_>) -> Asked<Activation> {
        let Ok(preflight) = serde_json::from_str::<serde_json::Value>(asked.preflight) else {
            return Asked::NotAnswered;
        };
        let sent = ActivationSent {
            command_key: asked.command_key,
            handover: HandoverNamed {
                cutover_id: asked.cutover.id.to_string(),
                source_digest: &asked.cutover.source_digest,
            },
            environment: &asked.cutover.environment,
            run_id: asked.run_id,
            evidence_max_age_seconds: asked.evidence_max_age_seconds,
            empty_ledger_accepted: asked.empty_ledger_accepted,
            covered: asked
                .covered
                .iter()
                .map(|receipt| CoveredStop {
                    command_key: &receipt.command_key,
                    block_id: receipt.block_id,
                    scope: &receipt.scope,
                    merchant_id: receipt.merchant_id.as_deref(),
                    cause: &receipt.cause,
                })
                .collect(),
            preflight,
            by: ByStaff::of(asked.by),
        };
        read(mapped(
            self.control_asked::<ActivationAnswer>(
                Method::POST,
                "/ledger/payout-control/activation",
                &[],
                Some(&sent),
            )
            .await,
            ActivationAnswer::read,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_500_that_names_entry_not_postable_is_a_defect_of_the_ledger() {
        let defect = br#"{"error":"ENTRY_NOT_POSTABLE","message":"m","entryKey":"k","reason":"NOT_BALANCED"}"#;
        let without_fields = br#"{"error":"ENTRY_NOT_POSTABLE","message":"m"}"#;

        assert!(not_postable(StatusCode::INTERNAL_SERVER_ERROR, defect, "r"));
        assert!(not_postable(
            StatusCode::INTERNAL_SERVER_ERROR,
            without_fields,
            "r"
        ));
        for (status, body) in [
            (StatusCode::INTERNAL_SERVER_ERROR, &br#"{"status":500}"#[..]),
            (StatusCode::INTERNAL_SERVER_ERROR, b""),
            (StatusCode::INTERNAL_SERVER_ERROR, b"not json"),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                br#"{"error":"STORE_FAILED"}"#,
            ),
            (StatusCode::SERVICE_UNAVAILABLE, &defect[..]),
            (StatusCode::CONFLICT, &defect[..]),
            (StatusCode::OK, &defect[..]),
        ] {
            assert!(!not_postable(status, body, "r"), "{status}");
        }
    }
}
