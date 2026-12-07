use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{
    application::{Bank, BankAccountNotConfirmed},
    domain::{BankAccount, BankAnswer, BankRefusal, Reason, Voiding},
};

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BankingInfoRequest<'a> {
    bank_name: &'a str,
    bank_account_number: &'a str,
}

#[derive(Deserialize)]
struct BankingInfo {
    #[serde(default)]
    valid: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferRequest<'a> {
    request_id: &'a str,
    to_bank_name: &'a str,
    to_bank_account_number: &'a str,
    money_amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferResult {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    transfer_status: Option<String>,
    #[serde(flatten)]
    bank: BankSaid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BankSaid {
    #[serde(default)]
    bank_decision: Option<String>,
    #[serde(default)]
    money_moved: Option<bool>,
    #[serde(default)]
    refusal_code: Option<String>,
    #[serde(default)]
    refusal_message: Option<String>,
}

impl BankSaid {
    fn refusal(&self) -> Option<BankRefusal> {
        self.refusal_code.as_ref().map(|code| BankRefusal {
            code: code.clone(),
            message: self.refusal_message.clone().unwrap_or_default(),
        })
    }

    fn refused(&self) -> bool {
        self.bank_decision.as_deref() == Some("REFUSED")
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InquiryRequest<'a> {
    request_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InquiryResult {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
    #[serde(flatten)]
    bank: BankSaid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidRequest<'a> {
    request_id: &'a str,
    reason_code: &'static str,
    reason: &'a str,
    reference: Option<&'a str>,
    staff: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoidResult {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Bank for BankingService {
    async fn is_valid(&self, account: &BankAccount) -> Result<bool, BankAccountNotConfirmed> {
        let request = BankingInfoRequest {
            bank_name: &account.bank_name,
            bank_account_number: &account.account_number,
        };
        let reply = self
            .client
            .post::<_, BankingInfo>(&self.base, "/banking/info", &[], &request)
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, "banking-service did not answer about a bank account");
                BankAccountNotConfirmed
            })?;
        if !reply.status.is_success() {
            warn!(
                status = reply.status.as_u16(),
                "banking-service did not confirm a bank account"
            );
            return Err(BankAccountNotConfirmed);
        }
        Ok(reply.body.is_some_and(|info| info.valid))
    }

    async fn transfer(&self, request_id: &str, account: &BankAccount, amount: i64) -> BankAnswer {
        let request = TransferRequest {
            request_id,
            to_bank_name: &account.bank_name,
            to_bank_account_number: &account.account_number,
            money_amount: amount,
        };
        let reply = match self
            .client
            .post::<_, TransferResult>(&self.base, "/banking/firmbanking/request", &[], &request)
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "banking-service did not answer the transfer");
                return BankAnswer::BankingDidNotAnswer;
            }
        };
        if let Some(result) = &reply.body
            && result.request_id.as_deref() == Some(request_id)
        {
            let refusal = result.bank.refusal();
            match (
                result.transfer_status.as_deref(),
                result.bank.refused(),
                result.bank.money_moved,
            ) {
                (Some("SUCCEEDED" | "FAILED"), true, Some(true)) => {
                    return BankAnswer::RefusedButMoved(refusal);
                }
                (Some("SUCCEEDED"), _, _) => return BankAnswer::Applied,
                (Some("FAILED"), _, _) => return BankAnswer::Refused(refusal),
                _ => {}
            }
        }
        if reply.status == StatusCode::BAD_REQUEST {
            info!(
                request_id,
                "banking-service refused the transfer as invalid"
            );
            return BankAnswer::Refused(None);
        }
        if reply.status == StatusCode::SERVICE_UNAVAILABLE {
            warn!(request_id, "the bank did not confirm the transfer");
            return BankAnswer::BankDidNotAnswer;
        }
        warn!(
            request_id,
            status = reply.status.as_u16(),
            "banking-service did not confirm the transfer"
        );
        BankAnswer::BankingDidNotAnswer
    }

    async fn inquire(&self, request_id: &str) -> BankAnswer {
        match self
            .client
            .post::<_, InquiryResult>(
                &self.base,
                "/banking/firmbanking/inquire",
                &[],
                &InquiryRequest { request_id },
            )
            .await
        {
            Ok(reply) => {
                if let Some(result) = &reply.body
                    && result.request_id.as_deref() == Some(request_id)
                    && let Some(outcome) = result.outcome.as_deref()
                {
                    return BankAnswer::of_an_inquiry(outcome, result.bank.refusal());
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "banking-service did not answer the inquiry about a transfer"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "banking-service did not answer the inquiry about a transfer");
            }
        }
        BankAnswer::BankingDidNotAnswer
    }

    async fn void_transfer(&self, request_id: &str, reason: &Reason) -> Voiding {
        self.voided("/banking/firmbanking/void", request_id, reason)
            .await
    }

    async fn close_transfer_as_not_paid(&self, request_id: &str, reason: &Reason) -> Voiding {
        self.voided("/banking/firmbanking/close-as-not-paid", request_id, reason)
            .await
    }
}

impl BankingService {
    async fn voided(&self, path: &'static str, request_id: &str, reason: &Reason) -> Voiding {
        let request = VoidRequest {
            request_id,
            reason_code: reason.code.as_str(),
            reason: &reason.note,
            reference: reason.reference.as_deref(),
            staff: &reason.staff,
        };
        match self
            .client
            .post::<_, VoidResult>(&self.base, path, &[], &request)
            .await
        {
            Ok(reply) => {
                if let Some(result) = &reply.body
                    && result.request_id.as_deref() == Some(request_id)
                {
                    match result.outcome.as_deref() {
                        Some("VOIDED" | "FAILED") => return Voiding::Voided,
                        Some("APPLIED") => return Voiding::Applied,
                        Some("BANK_ANSWER_UNKNOWN") => return Voiding::BankAnswerUnknown,
                        Some("CLOSED_AS_NOT_PAID") => return Voiding::ClosedByHand,
                        _ => {}
                    }
                }
                warn!(
                    request_id,
                    path,
                    status = reply.status.as_u16(),
                    "banking-service did not confirm that the transfer is void"
                );
            }
            Err(unanswered) => {
                warn!(request_id, path, error = %unanswered, "banking-service did not answer the void of a transfer");
            }
        }
        Voiding::Unconfirmed
    }
}
