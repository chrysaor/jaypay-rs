use jaypay_common::http_client::{HttpClient, Method, Url};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use crate::{
    application::Wallet,
    domain::{MembershipId, Outcome, Reason, RefundAnswer, RefundRefusal, RefundRefused, Voiding},
};

const SUCCEEDED: i64 = 1;
const FAILED: i64 = 2;
const VOIDED: i64 = 4;
const NOT_REFUNDABLE: &str = "NOT_REFUNDABLE";
const ENTRY_NOT_POSTABLE: &str = "ENTRY_NOT_POSTABLE";
const REFUSED_STATUS: u16 = 409;
const DEFECT_STATUS: u16 = 500;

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
    bank_transfer: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundRequest<'a> {
    request_id: &'a str,
    refunded_request_id: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    ahead_of_bank: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BankClaimAnswer<'a> {
    request_id: &'a str,
    bank_paid: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BankClaimRecovery<'a> {
    request_id: &'a str,
    staff: &'a str,
    reason_code: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
}

#[derive(Deserialize)]
struct BankClaimAnswered {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferConfirmation {
    #[serde(default)]
    request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoidResult {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundResult {
    #[serde(default)]
    money_changing_request_id: Option<String>,
    #[serde(default)]
    money_changing_result_status: i64,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    refunded_by: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoneyChangingResult {
    #[serde(default)]
    money_changing_request_id: Option<String>,
    #[serde(default)]
    money_changing_result_status: i64,
}

impl MoneyService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn change(
        &self,
        route: &'static str,
        request_id: &str,
        request: &impl Serialize,
    ) -> Outcome {
        match self
            .client
            .exchange(Method::POST, &self.base, route, &[], |builder| {
                builder.json(request)
            })
            .await
        {
            Ok(reply) => {
                if not_postable(reply.status.as_u16(), &reply.body, request_id) {
                    return Outcome::NotPostable;
                }
                if reply.status.is_success()
                    && let Ok(result) = serde_json::from_slice::<MoneyChangingResult>(&reply.body)
                    && result.money_changing_request_id.as_deref() == Some(request_id)
                {
                    match result.money_changing_result_status {
                        SUCCEEDED => return Outcome::Succeeded,
                        FAILED => return Outcome::Failed,
                        VOIDED => {
                            info!(
                                request_id,
                                "money-service refused the change because its request id is void"
                            );
                            return Outcome::Failed;
                        }
                        _ => {}
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm the change"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the change");
            }
        }
        Outcome::Unconfirmed
    }

    async fn void(
        &self,
        route: &'static str,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> Voiding {
        let request = MoneyChangingRequest {
            request_id,
            target_membership_id: membership_id.as_str(),
            amount,
            bank_transfer: false,
        };
        match self
            .client
            .post::<_, VoidResult>(&self.base, route, &[], &request)
            .await
        {
            Ok(reply) => {
                if let Some(result) = &reply.body
                    && result.request_id.as_deref() == Some(request_id)
                {
                    match result.outcome.as_deref() {
                        Some("VOIDED" | "FAILED") => return Voiding::Voided,
                        Some("APPLIED") => return Voiding::Applied,
                        _ => {}
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm that the change is void"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the void of a change");
            }
        }
        Voiding::Unconfirmed
    }
}

impl Wallet for MoneyService {
    async fn decrease(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
        to_bank_account: bool,
    ) -> Outcome {
        let request = MoneyChangingRequest {
            request_id,
            target_membership_id: membership_id.as_str(),
            amount,
            bank_transfer: to_bank_account,
        };
        self.change("/money/decrease", request_id, &request).await
    }

    async fn increase(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> Outcome {
        let request = MoneyChangingRequest {
            request_id,
            target_membership_id: membership_id.as_str(),
            amount,
            bank_transfer: false,
        };
        self.change("/money/increase", request_id, &request).await
    }

    async fn void_increase(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> Voiding {
        self.void("/money/increase/void", request_id, membership_id, amount)
            .await
    }

    async fn void_decrease(
        &self,
        request_id: &str,
        membership_id: &MembershipId,
        amount: i64,
    ) -> Voiding {
        self.void("/money/decrease/void", request_id, membership_id, amount)
            .await
    }

    async fn refund(
        &self,
        request_id: &str,
        refunded_request_id: &str,
        ahead_of_bank: bool,
    ) -> RefundAnswer {
        let request = RefundRequest {
            request_id,
            refunded_request_id,
            ahead_of_bank,
        };
        match self
            .client
            .exchange(Method::POST, &self.base, "/money/refund", &[], |builder| {
                builder.json(&request)
            })
            .await
        {
            Ok(reply) => {
                if not_postable(reply.status.as_u16(), &reply.body, request_id) {
                    return RefundAnswer::refused(RefundRefusal::EntryNotPostable);
                }
                if let Ok(result) = &serde_json::from_slice::<RefundResult>(&reply.body) {
                    if reply.status.as_u16() == REFUSED_STATUS
                        && result.error.as_deref() == Some(NOT_REFUNDABLE)
                    {
                        let why = RefundRefusal::named(result.reason.as_deref());
                        info!(
                            request_id,
                            reason = why.as_str(),
                            "money-service refused the refund"
                        );
                        return RefundAnswer::Refused(RefundRefused {
                            why,
                            refunded_by: result.refunded_by.clone(),
                        });
                    }
                    if result.money_changing_request_id.as_deref() == Some(request_id) {
                        match result.money_changing_result_status {
                            SUCCEEDED => return RefundAnswer::Refunded,
                            FAILED | VOIDED => {
                                info!(
                                    request_id,
                                    status = result.money_changing_result_status,
                                    "money-service answered that the refund under this request id never applies"
                                );
                                return RefundAnswer::refused(RefundRefusal::NotRefundable);
                            }
                            _ => {}
                        }
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm the refund"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the refund");
            }
        }
        RefundAnswer::Unconfirmed
    }

    async fn recover_bank_claim(&self, debit_request_id: &str, reason: &Reason) -> bool {
        let request = BankClaimRecovery {
            request_id: debit_request_id,
            staff: &reason.staff,
            reason_code: reason.code.as_str(),
            reason: &reason.note,
            reference: reason.reference.as_deref(),
        };
        match self
            .client
            .post::<_, BankClaimAnswered>(&self.base, "/ledger/bank-claims/recover", &[], &request)
            .await
        {
            Ok(reply) if reply.status.is_success() => {
                reply.body.and_then(|answered| answered.status).as_deref() == Some("RECOVERED")
            }
            Ok(reply) => {
                let refusal = reply.body.and_then(|answered| answered.error);
                if refusal.as_deref() == Some("NO_BANK_CLAIM") {
                    info!(
                        request_id = debit_request_id,
                        "money-service holds no claim for this transfer, so there is nothing to mark recovered"
                    );
                    return true;
                }
                warn!(
                    request_id = debit_request_id,
                    status = reply.status.as_u16(),
                    error = refusal.as_deref(),
                    "money-service did not mark the claim of a transfer paid after its refund recovered"
                );
                false
            }
            Err(unanswered) => {
                warn!(request_id = debit_request_id, error = %unanswered, "money-service did not answer about the recovery of a claim");
                false
            }
        }
    }

    async fn answer_bank_claim(&self, debit_request_id: &str, bank_paid: bool) -> bool {
        let request = BankClaimAnswer {
            request_id: debit_request_id,
            bank_paid,
        };
        match self
            .client
            .post::<_, BankClaimAnswered>(&self.base, "/ledger/bank-claims/answer", &[], &request)
            .await
        {
            Ok(reply) if reply.status.is_success() => {
                info!(
                    request_id = debit_request_id,
                    bank_paid,
                    status = reply.body.and_then(|answered| answered.status).as_deref(),
                    "money-service took the answer of the bank to the claim of a refund paid ahead of it"
                );
                true
            }
            Ok(reply) => match reply.body.and_then(|answered| answered.error).as_deref() {
                Some("NO_BANK_CLAIM") => {
                    info!(
                        request_id = debit_request_id,
                        "money-service holds no claim on the bank for this transfer, so there is nothing to answer"
                    );
                    true
                }
                Some("BANK_CLAIM_ANSWERED_OTHERWISE") => {
                    error!(
                        request_id = debit_request_id,
                        bank_paid,
                        "money-service already holds the other answer of the bank to the claim of this transfer, so the ledger and the bank disagree"
                    );
                    true
                }
                _ => {
                    warn!(
                        request_id = debit_request_id,
                        status = reply.status.as_u16(),
                        "money-service did not take the answer of the bank to a claim, the sweep tries again"
                    );
                    false
                }
            },
            Err(unanswered) => {
                warn!(request_id = debit_request_id, error = %unanswered, "money-service did not answer the claim on the bank, the sweep tries again");
                false
            }
        }
    }

    async fn confirm_transfer(&self, debit_request_id: &str) -> bool {
        let request = TransferConfirmation {
            request_id: Some(debit_request_id.to_owned()),
        };
        match self
            .client
            .post::<_, TransferConfirmation>(&self.base, "/ledger/transfers/confirm", &[], &request)
            .await
        {
            Ok(reply) => {
                if reply.body.as_ref().is_some_and(|confirmed| {
                    confirmed.request_id.as_deref() == Some(debit_request_id)
                }) {
                    return true;
                }
                warn!(
                    request_id = debit_request_id,
                    status = reply.status.as_u16(),
                    "money-service did not confirm the transfer in the ledger"
                );
            }
            Err(unanswered) => {
                warn!(request_id = debit_request_id, error = %unanswered, "money-service did not answer the confirmation of a transfer");
            }
        }
        false
    }
}

fn not_postable(status: u16, body: &[u8], request_id: &str) -> bool {
    let Ok(defect) = serde_json::from_slice::<Defect>(body) else {
        return false;
    };
    let not_postable =
        status == DEFECT_STATUS && defect.error.as_deref() == Some(ENTRY_NOT_POSTABLE);
    if not_postable {
        error!(
            request_id,
            entry_key = defect.entry_key.as_deref(),
            reason = defect.reason.as_deref(),
            "money-service cannot post the entry of {request_id}"
        );
    }
    not_postable
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Defect {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    entry_key: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_500_that_names_entry_not_postable_is_a_defect_of_the_ledger() {
        let defect = br#"{"error":"ENTRY_NOT_POSTABLE","message":"m","entryKey":"k","reason":"NOT_BALANCED"}"#;

        assert!(not_postable(500, defect, "r"));
        assert!(not_postable(500, br#"{"error":"ENTRY_NOT_POSTABLE"}"#, "r"));
        for (status, body) in [
            (500, &br#"{"status":500}"#[..]),
            (500, b""),
            (500, b"not json"),
            (500, br#"{"error":"STORE_FAILED"}"#),
            (503, &defect[..]),
            (409, &defect[..]),
            (200, &defect[..]),
        ] {
            assert!(!not_postable(status, body, "r"), "{status}");
        }
    }
}
