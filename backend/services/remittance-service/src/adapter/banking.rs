use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{
    application::{Bank, BankAccountNotConfirmed},
    domain::{BankAccount, Outcome, Voiding},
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidRequest<'a> {
    request_id: &'a str,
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

    async fn transfer(&self, request_id: &str, account: &BankAccount, amount: i64) -> Outcome {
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
                return Outcome::Unconfirmed;
            }
        };
        if let Some(result) = &reply.body
            && result.request_id.as_deref() == Some(request_id)
        {
            match result.transfer_status.as_deref() {
                Some("SUCCEEDED") => return Outcome::Succeeded,
                Some("FAILED") => return Outcome::Failed,
                _ => {}
            }
        }
        if reply.status == StatusCode::BAD_REQUEST {
            info!(
                request_id,
                "banking-service refused the transfer as invalid"
            );
            return Outcome::Failed;
        }
        warn!(
            request_id,
            status = reply.status.as_u16(),
            "banking-service did not confirm the transfer"
        );
        Outcome::Unconfirmed
    }

    async fn void_transfer(&self, request_id: &str) -> Voiding {
        match self
            .client
            .post::<_, VoidResult>(
                &self.base,
                "/banking/firmbanking/void",
                &[],
                &VoidRequest { request_id },
            )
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
                        _ => {}
                    }
                }
                warn!(
                    request_id,
                    status = reply.status.as_u16(),
                    "banking-service did not confirm that the transfer is void"
                );
            }
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "banking-service did not answer the void of a transfer");
            }
        }
        Voiding::Unconfirmed
    }
}
