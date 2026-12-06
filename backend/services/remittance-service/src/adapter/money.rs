use jaypay_common::http_client::{HttpClient, Url};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{
    application::Wallet,
    domain::{MembershipId, Outcome, Voiding},
};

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
    bank_transfer: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundRequest<'a> {
    request_id: &'a str,
    refunded_request_id: &'a str,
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
            .post::<_, MoneyChangingResult>(&self.base, route, &[], request)
            .await
        {
            Ok(reply) => {
                if let Some(result) = &reply.body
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
        let request = MoneyChangingRequest {
            request_id,
            target_membership_id: membership_id.as_str(),
            amount,
            bank_transfer: false,
        };
        match self
            .client
            .post::<_, VoidResult>(&self.base, "/money/increase/void", &[], &request)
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
                    "money-service did not confirm that the increase is void"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "money-service did not answer the void of an increase");
            }
        }
        Voiding::Unconfirmed
    }

    async fn refund(&self, request_id: &str, refunded_request_id: &str) -> Outcome {
        let request = RefundRequest {
            request_id,
            refunded_request_id,
        };
        self.change("/money/refund", request_id, &request).await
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
