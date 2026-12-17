use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use crate::{
    application::{LedgerPage, Wallet},
    domain::{
        Debit, DebitVoiding, ENTRY_NOT_POSTABLE, LedgerAnswer, MerchantLedger, PaidTwice, Payment,
        Reason, Reconciliation, Refund, RefundLedgerAnswer, RefundRefusal, SettlementHold,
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

#[derive(Deserialize)]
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
}

impl PayoutAnswer {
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
            payment_id: None,
            entry_key: defect.entry_key,
            error: Some(defect.error),
            reason: defect.reason,
        });
    PayoutAnswer::not_postable(status, answer.as_ref(), request)
}

const NO_WALLET_TO_RECEIVE: &str = "NO_WALLET_TO_RECEIVE";
const MERCHANT_MONEY_HELD: &str = "MERCHANT_MONEY_HELD";
const PAYOUTS_BLOCKED: &str = "PAYOUTS_BLOCKED";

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
    ) -> LedgerAnswer {
        let Some((status, answer)) = self.ledger_reply(route, payment_id, request).await else {
            return LedgerAnswer::NotAnswered;
        };
        if status.is_success()
            && answer
                .as_ref()
                .is_some_and(|answer| answer.of_payment(payment_id))
        {
            return LedgerAnswer::Recorded;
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
            fee: payment.fee_kept(),
            offset: payment.payout_offset(),
        };
        self.ledger("/ledger/payouts", &payment_id, &request).await
    }

    async fn record_refund(&self, refund: &Refund) -> RefundLedgerAnswer {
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
            after_payout: refund.after_payout,
        };
        let Some((status, answer)) = self
            .ledger_reply("/ledger/refunds", &payment_id, &request)
            .await
        else {
            return RefundLedgerAnswer::NotAnswered;
        };
        if status.is_success()
            && let Some(PayoutAnswer {
                entry_key: Some(entry_key),
                ..
            }) = answer
        {
            return RefundLedgerAnswer::Recorded(entry_key);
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
        self.ledger("/ledger/payouts/confirm", &payment_id, &request)
            .await
            == LedgerAnswer::Recorded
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
