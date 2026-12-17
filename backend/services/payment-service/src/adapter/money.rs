use std::time::Duration;

use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use crate::{
    adapter::metrics::LedgerGateUnread,
    application::{LedgerPage, Wallet},
    domain::{
        CleanRead, Debit, DebitVoiding, ENTRY_NOT_POSTABLE, Freshness, LedgerAnswer,
        LedgerCounters, LedgerMismatch, LedgerRead, LedgerUnread, MembershipId, MerchantLedger,
        PaidTwice, Payment, Reason, Refund, RefundLedgerAnswer, RefundRefusal, SettlementHold,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrictRead {
    pub deadline: Duration,
    pub timeout: Duration,
}

pub struct MoneyService {
    client: HttpClient,
    base: Url,
    strict_read: StrictRead,
    unread: LedgerGateUnread,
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

const RECONCILIATION: &str = "/ledger/reconciliation";
const DEADLINE_HEADER: &str = "x-jaypay-deadline-ms";
const STRICT: [(&str, &str); 1] = [("freshness", "strict")];
const CONTRACT_WITH_A_SCOPE: i64 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LedgerResult {
    Pass,
    NotApplicable,
    Mismatch,
}

impl LedgerResult {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "PASS" => Some(Self::Pass),
            "NOT_APPLICABLE" => Some(Self::NotApplicable),
            "MISMATCH" => Some(Self::Mismatch),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LedgerScope {
    Clean,
    MerchantOnly,
    Global,
}

impl LedgerScope {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "CLEAN" => Some(Self::Clean),
            "MERCHANT_ONLY" => Some(Self::MerchantOnly),
            "GLOBAL" => Some(Self::Global),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LedgerReconciliation {
    contract: Option<i64>,
    difference: Option<i64>,
    unbalanced_entries: Option<i64>,
    mismatched_wallet_count: Option<i64>,
    result: Option<String>,
    run_id: Option<i64>,
    scope: Option<String>,
    freshness: Option<String>,
    merchant_overflow: Option<bool>,
    merchant_difference_count: Option<i64>,
    merchants_differing: Option<Vec<String>>,
}

impl LedgerReconciliation {
    fn read(self) -> Option<LedgerRead> {
        let counters = LedgerCounters {
            difference: self.difference?,
            unbalanced_entries: self.unbalanced_entries?,
            mismatched_wallet_count: self.mismatched_wallet_count?,
        };
        let result = match self.result.as_deref() {
            Some(result) => Some(LedgerResult::parse(result)?),
            None => None,
        };
        let run_id = self.run_id.filter(|run_id| *run_id > 0);
        let found = LedgerMismatch {
            counters,
            gating_found: result == Some(LedgerResult::Mismatch),
            run_id,
        };
        match self.contract {
            None if found.gating_found || !counters.all_zero() => {
                Some(LedgerRead::GlobalMismatch(found))
            }
            None => Some(LedgerRead::Clean(CleanRead::NotStrict)),
            Some(CONTRACT_WITH_A_SCOPE) => self.read_with_a_scope(found, result?, run_id?),
            Some(_) => None,
        }
    }

    fn read_with_a_scope(
        self,
        found: LedgerMismatch,
        result: LedgerResult,
        run_id: i64,
    ) -> Option<LedgerRead> {
        let scope = LedgerScope::parse(self.scope.as_deref()?)?;
        let strict = match self.freshness.as_deref()? {
            "STRICT" => true,
            "SHARED" => false,
            _ => return None,
        };
        let overflow = self.merchant_overflow?;
        let rows = self.merchant_difference_count?;
        let merchants = self
            .merchants_differing?
            .iter()
            .map(|merchant| MembershipId::parse(merchant))
            .collect::<Option<Vec<_>>>()?;
        if !found.counters.all_zero() {
            return Some(LedgerRead::GlobalMismatch(found));
        }
        let named = i64::try_from(merchants.len()).ok()?;
        match (result, scope) {
            (LedgerResult::Pass | LedgerResult::NotApplicable, LedgerScope::Clean)
                if !overflow && rows == 0 && merchants.is_empty() =>
            {
                Some(LedgerRead::Clean(if strict {
                    CleanRead::Strict { run_id }
                } else {
                    CleanRead::NotStrict
                }))
            }
            (LedgerResult::Mismatch, LedgerScope::Global) => {
                Some(LedgerRead::GlobalMismatch(found))
            }
            (LedgerResult::Mismatch, LedgerScope::MerchantOnly) if overflow => {
                Some(LedgerRead::GlobalMismatch(found))
            }
            (LedgerResult::Mismatch, LedgerScope::MerchantOnly) if named > 0 && rows >= named => {
                Some(LedgerRead::MerchantMismatch { found, merchants })
            }
            _ => None,
        }
    }
}

fn ledger_read(status: StatusCode, body: &[u8]) -> LedgerRead {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return LedgerRead::Unread(LedgerUnread::Busy);
    }
    if !status.is_success() {
        return LedgerRead::Unread(LedgerUnread::Unread);
    }
    serde_json::from_slice::<LedgerReconciliation>(body)
        .ok()
        .and_then(LedgerReconciliation::read)
        .unwrap_or(LedgerRead::Unread(LedgerUnread::InvalidContract))
}

fn as_proof_of(freshness: Freshness, read: LedgerRead) -> LedgerRead {
    match (freshness, read) {
        (Freshness::Strict, LedgerRead::Clean(CleanRead::NotStrict)) => {
            LedgerRead::Unread(LedgerUnread::NotStrict)
        }
        (_, read) => read,
    }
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
    pub fn new(
        client: HttpClient,
        base: Url,
        strict_read: StrictRead,
        unread: LedgerGateUnread,
    ) -> Self {
        Self {
            client,
            base,
            strict_read,
            unread,
        }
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
        if status == StatusCode::CONFLICT && error.as_deref() == Some(MERCHANT_MONEY_HELD) {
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

    async fn reconcile(&self, freshness: Freshness) -> LedgerRead {
        let strict = self.strict_read;
        let answered = self
            .client
            .exchange(
                Method::GET,
                &self.base,
                RECONCILIATION,
                &[],
                |builder| match freshness {
                    Freshness::Shared => builder,
                    Freshness::Strict => builder
                        .query(&STRICT)
                        .header(DEADLINE_HEADER, strict.deadline.as_millis().to_string())
                        .timeout(strict.timeout),
                },
            )
            .await;
        let (status, read) = match answered {
            Ok(reply) => (
                Some(reply.status.as_u16()),
                as_proof_of(freshness, ledger_read(reply.status, &reply.body)),
            ),
            Err(unanswered) => {
                warn!(error = %unanswered, "money-service did not answer the reconciliation of the ledger");
                (None, LedgerRead::Unread(LedgerUnread::Unread))
            }
        };
        if let LedgerRead::Unread(reason) = &read {
            self.unread.count(*reason);
            warn!(
                status,
                reason = reason.as_str(),
                "The reconciliation of the ledger was not read as {}, so no payout moves and no stop is lifted on it",
                reason.as_str()
            );
        }
        read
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

    const COUNTERS: &str = r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":0"#;

    fn with_a_scope(fields: &str) -> String {
        format!(r#"{{"contract":2,"runId":41,{fields}}}"#)
    }

    fn clean(freshness: &str) -> String {
        with_a_scope(&format!(
            r#"{COUNTERS},"result":"PASS","scope":"CLEAN","freshness":"{freshness}","merchantOverflow":false,"merchantDifferenceCount":0,"merchantsDiffering":[]"#
        ))
    }

    fn differing(scope: &str, overflow: bool, rows: i64, merchants: &str) -> String {
        with_a_scope(&format!(
            r#"{COUNTERS},"result":"MISMATCH","scope":"{scope}","freshness":"SHARED","merchantOverflow":{overflow},"merchantDifferenceCount":{rows},"merchantsDiffering":{merchants}"#
        ))
    }

    fn found(difference: i64, gating_found: bool, run_id: Option<i64>) -> LedgerMismatch {
        LedgerMismatch {
            counters: LedgerCounters {
                difference,
                unbalanced_entries: 0,
                mismatched_wallet_count: 0,
            },
            gating_found,
            run_id,
        }
    }

    fn read(body: &str) -> LedgerRead {
        ledger_read(StatusCode::OK, body.as_bytes())
    }

    #[test]
    fn a_clean_answer_with_a_scope_is_clean_and_is_proof_only_when_it_is_strict() {
        assert_eq!(
            read(&clean("STRICT")),
            LedgerRead::Clean(CleanRead::Strict { run_id: 41 })
        );
        assert_eq!(
            read(&clean("SHARED")),
            LedgerRead::Clean(CleanRead::NotStrict)
        );
        assert_eq!(
            read(&clean("STRICT").replace("PASS", "NOT_APPLICABLE")),
            LedgerRead::Clean(CleanRead::Strict { run_id: 41 })
        );
    }

    #[test]
    fn a_mismatch_of_merchants_alone_names_each_merchant_and_its_run() {
        assert_eq!(
            read(&differing("MERCHANT_ONLY", false, 3, r#"["7","12"]"#)),
            LedgerRead::MerchantMismatch {
                found: found(0, true, Some(41)),
                merchants: vec![
                    MembershipId::parse("7").unwrap(),
                    MembershipId::parse("12").unwrap()
                ],
            }
        );
    }

    #[test]
    fn a_global_scope_an_overflow_or_a_counter_that_is_not_zero_is_a_global_mismatch() {
        let global = LedgerRead::GlobalMismatch(found(0, true, Some(41)));

        assert_eq!(read(&differing("GLOBAL", false, 0, "[]")), global);
        assert_eq!(read(&differing("GLOBAL", false, 2, r#"["7"]"#)), global);
        assert_eq!(read(&differing("GLOBAL", true, 101, r#"["7"]"#)), global);
        assert_eq!(
            read(&differing("MERCHANT_ONLY", true, 101, r#"["7"]"#)),
            global
        );
        assert_eq!(
            read(&clean("STRICT").replace(r#""difference":0"#, r#""difference":-5"#)),
            LedgerRead::GlobalMismatch(found(-5, false, Some(41)))
        );
        assert_eq!(
            read(
                &differing("MERCHANT_ONLY", false, 1, r#"["7"]"#)
                    .replace(r#""difference":0"#, r#""difference":9"#)
            ),
            LedgerRead::GlobalMismatch(found(9, true, Some(41)))
        );
    }

    #[test]
    fn an_answer_of_the_release_before_is_never_strict_and_never_takes_a_scope() {
        assert_eq!(
            read(&format!("{{{COUNTERS}}}")),
            LedgerRead::Clean(CleanRead::NotStrict)
        );
        assert_eq!(
            read(&format!(r#"{{{COUNTERS},"result":"PASS","runId":8}}"#)),
            LedgerRead::Clean(CleanRead::NotStrict)
        );
        assert_eq!(
            read(&format!(
                r#"{{{COUNTERS},"result":"PASS","runId":8,"scope":"CLEAN","freshness":"STRICT"}}"#
            )),
            LedgerRead::Clean(CleanRead::NotStrict)
        );
        assert_eq!(
            read(&format!(r#"{{{COUNTERS},"result":"MISMATCH","runId":8}}"#)),
            LedgerRead::GlobalMismatch(found(0, true, Some(8)))
        );
        assert_eq!(
            read(&format!(
                r#"{{{COUNTERS},"result":"MISMATCH","runId":8,"scope":"MERCHANT_ONLY","merchantsDiffering":["7"]}}"#
            )),
            LedgerRead::GlobalMismatch(found(0, true, Some(8)))
        );
        assert_eq!(
            read(r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#),
            LedgerRead::GlobalMismatch(found(5, false, None))
        );
    }

    #[test]
    fn an_answer_that_is_not_2xx_is_unread_whatever_its_body_says() {
        let clean = clean("STRICT");
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::NOT_FOUND,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
            StatusCode::MOVED_PERMANENTLY,
        ] {
            assert_eq!(
                ledger_read(status, clean.as_bytes()),
                LedgerRead::Unread(LedgerUnread::Unread),
                "{status}"
            );
        }
        assert_eq!(
            ledger_read(StatusCode::TOO_MANY_REQUESTS, clean.as_bytes()),
            LedgerRead::Unread(LedgerUnread::Busy)
        );
        assert_eq!(
            ledger_read(
                StatusCode::TOO_MANY_REQUESTS,
                br#"{"error":"RECONCILIATION_BUSY"}"#
            ),
            LedgerRead::Unread(LedgerUnread::Busy)
        );
    }

    #[test]
    fn an_answer_with_a_field_missing_unknown_or_contradictory_is_unread() {
        let clean = clean("STRICT");
        let merchants = differing("MERCHANT_ONLY", false, 1, r#"["7"]"#);
        let unreadable = [
            String::new(),
            "not json".to_owned(),
            "[]".to_owned(),
            "{}".to_owned(),
            r#"{"difference":0,"unbalancedEntries":0}"#.to_owned(),
            r#"{"difference":"0","unbalancedEntries":0,"mismatchedWalletCount":0}"#.to_owned(),
            format!(r#"{{{COUNTERS},"result":"UNKNOWN"}}"#),
            format!(r#"{{{COUNTERS},"result":7}}"#),
            clean.replace(r#""contract":2"#, r#""contract":3"#),
            clean.replace(r#""contract":2"#, r#""contract":1"#),
            clean.replace(r#""contract":2"#, r#""contract":"2""#),
            clean.replace(r#""runId":41,"#, ""),
            clean.replace(r#""runId":41"#, r#""runId":0"#),
            clean.replace(r#""runId":41"#, r#""runId":-3"#),
            clean.replace(r#""result":"PASS","#, ""),
            clean.replace("PASS", "INCOMPLETE"),
            clean.replace(r#""scope":"CLEAN","#, ""),
            clean.replace("CLEAN", "PARTIAL"),
            clean.replace(r#""freshness":"STRICT","#, ""),
            clean.replace("STRICT", "FRESH"),
            clean.replace(r#""merchantOverflow":false,"#, ""),
            clean.replace(r#""merchantDifferenceCount":0,"#, ""),
            clean.replace(r#","merchantsDiffering":[]"#, ""),
            clean.replace(r#""merchantsDiffering":[]"#, r#""merchantsDiffering":null"#),
            clean.replace("PASS", "MISMATCH"),
            clean.replace("CLEAN", "GLOBAL"),
            clean.replace("CLEAN", "MERCHANT_ONLY"),
            clean.replace(r#""merchantOverflow":false"#, r#""merchantOverflow":true"#),
            clean.replace(
                r#""merchantDifferenceCount":0"#,
                r#""merchantDifferenceCount":1"#,
            ),
            clean.replace(
                r#""merchantsDiffering":[]"#,
                r#""merchantsDiffering":["7"]"#,
            ),
            merchants.replace(r#"["7"]"#, "[]"),
            merchants.replace(r#"["7"]"#, r#"["seven"]"#),
            merchants.replace(r#"["7"]"#, r#"["7",""]"#),
            merchants.replace(r#"["7"]"#, r#"["7","8"]"#),
            merchants.replace("MISMATCH", "PASS"),
            merchants.replace("MERCHANT_ONLY", "CLEAN"),
        ];

        for body in unreadable {
            assert_eq!(
                read(&body),
                LedgerRead::Unread(LedgerUnread::InvalidContract),
                "{body}"
            );
        }
    }

    #[test]
    fn a_clean_answer_that_is_not_strict_is_no_proof_for_a_read_asked_as_strict() {
        let shared = LedgerRead::Clean(CleanRead::NotStrict);
        let strict = LedgerRead::Clean(CleanRead::Strict { run_id: 41 });
        let global = LedgerRead::GlobalMismatch(found(0, true, Some(41)));

        assert_eq!(
            as_proof_of(Freshness::Strict, shared.clone()),
            LedgerRead::Unread(LedgerUnread::NotStrict)
        );
        assert_eq!(as_proof_of(Freshness::Shared, shared.clone()), shared);
        assert_eq!(as_proof_of(Freshness::Strict, strict.clone()), strict);
        assert_eq!(as_proof_of(Freshness::Shared, strict.clone()), strict);
        assert_eq!(as_proof_of(Freshness::Strict, global.clone()), global);
    }
}
