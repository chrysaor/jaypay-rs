use jaypay_common::{
    bank_ids::RECHARGE_PREFIX,
    http_client::{HttpClient, Reply, Unanswered, Url},
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tracing::warn;

use super::NotAnswered;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeAnswer {
    Succeeded,
    Refused,
    Unconfirmed,
    RefusedButMoved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeInquiry {
    Applied,
    RefusedButMoved,
    NotSettled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundAnswer {
    Finished,
    Unconfirmed,
    Refused,
}

const REFUSED: &str = "REFUSED";

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InfoRequest<'a> {
    bank_name: &'a str,
    bank_account_number: &'a str,
}

#[derive(Deserialize)]
struct Info {
    #[serde(default)]
    valid: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChargeRequest<'a> {
    recharge_request_id: &'a str,
    from_bank_name: &'a str,
    from_bank_account_number: &'a str,
    money_amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Charge {
    status: Option<u8>,
    #[serde(default)]
    bank_decision: Option<String>,
    #[serde(default)]
    money_moved: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InquiryRequest<'a> {
    request_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inquired {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RollbackRequest<'a> {
    recharge_request_id: &'a str,
}

#[derive(Deserialize)]
struct Rollback {
    outcome: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registered {
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredAccount {
    pub bank_name: String,
    pub bank_account_number: String,
}

enum Answer<T> {
    Body(T),
    Refused,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub async fn registered_account(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredAccount>, NotAnswered> {
        let reply = self
            .client
            .get::<Registered>(&self.base, "/banking/account/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "banking-service did not answer about the registered account of a member: {unanswered}"
                ))
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let Some(account) = reply.body else {
            return Err(NotAnswered(format!(
                "banking-service answered about the registered account of a member with the status {}",
                reply.status.as_u16()
            )));
        };
        Ok(account
            .bank_account_number
            .filter(|number| !number.trim().is_empty())
            .map(|bank_account_number| RegisteredAccount {
                bank_name: account.bank_name.unwrap_or_default(),
                bank_account_number,
            }))
    }

    pub async fn check_account(
        &self,
        bank_name: &str,
        bank_account_number: &str,
    ) -> Result<bool, NotAnswered> {
        let request = InfoRequest {
            bank_name,
            bank_account_number,
        };
        match self.ask::<_, Info>("/banking/info", &request).await? {
            Answer::Body(info) => Ok(info.valid),
            Answer::Refused => Ok(false),
        }
    }

    pub async fn charge(
        &self,
        recharge_request_id: &str,
        bank_name: &str,
        bank_account_number: &str,
        amount: i64,
    ) -> Result<ChargeAnswer, NotAnswered> {
        let request = ChargeRequest {
            recharge_request_id,
            from_bank_name: bank_name,
            from_bank_account_number: bank_account_number,
            money_amount: amount,
        };
        match self
            .ask::<_, Charge>("/banking/firmbanking/recharge", &request)
            .await?
        {
            Answer::Body(Charge {
                status: Some(0),
                bank_decision: Some(decision),
                money_moved: Some(true),
            }) if decision == REFUSED => Ok(ChargeAnswer::RefusedButMoved),
            Answer::Body(Charge {
                status: Some(0), ..
            }) => Ok(ChargeAnswer::Succeeded),
            Answer::Body(Charge {
                status: Some(1), ..
            })
            | Answer::Refused => Ok(ChargeAnswer::Refused),
            Answer::Body(Charge {
                status: Some(2), ..
            }) => Ok(ChargeAnswer::Unconfirmed),
            Answer::Body(Charge { status, .. }) => Err(NotAnswered(format!(
                "banking-service answered the charge {recharge_request_id} with the status {status:?}"
            ))),
        }
    }

    pub async fn inquire_charge(
        &self,
        recharge_request_id: &str,
    ) -> Result<ChargeInquiry, NotAnswered> {
        let request_id = format!("{RECHARGE_PREFIX}{recharge_request_id}");
        let request = InquiryRequest {
            request_id: &request_id,
        };
        match self
            .ask::<_, Inquired>("/banking/firmbanking/inquire", &request)
            .await?
        {
            Answer::Body(Inquired {
                request_id: Some(answered),
                outcome: Some(outcome),
            }) if answered == request_id => Ok(match outcome.as_str() {
                "APPLIED" => ChargeInquiry::Applied,
                "REFUSED_BUT_MOVED" => ChargeInquiry::RefusedButMoved,
                _ => ChargeInquiry::NotSettled,
            }),
            _ => Err(NotAnswered(format!(
                "banking-service did not answer the inquiry about the charge {recharge_request_id}"
            ))),
        }
    }

    pub async fn roll_back(&self, recharge_request_id: &str) -> Result<RefundAnswer, NotAnswered> {
        let request = RollbackRequest {
            recharge_request_id,
        };
        match self
            .ask::<_, Rollback>("/banking/firmbanking/recharge/rollback", &request)
            .await?
        {
            Answer::Body(Rollback { outcome }) => match outcome.as_deref() {
                Some("FINISHED") => Ok(RefundAnswer::Finished),
                Some("UNCONFIRMED") => Ok(RefundAnswer::Unconfirmed),
                Some("REFUSED") => Ok(RefundAnswer::Refused),
                _ => Err(NotAnswered(format!(
                    "banking-service answered the rollback of {recharge_request_id} with the outcome {outcome:?}"
                ))),
            },
            Answer::Refused => Ok(RefundAnswer::Refused),
        }
    }

    async fn ask<B: Serialize, T: DeserializeOwned>(
        &self,
        route: &'static str,
        body: &B,
    ) -> Result<Answer<T>, NotAnswered> {
        let reply: Reply<T> = self
            .client
            .post(&self.base, route, &[], body)
            .await
            .map_err(|unanswered: Unanswered| {
                NotAnswered(format!(
                    "banking-service did not answer {route}: {unanswered}"
                ))
            })?;
        match reply.body {
            Some(body) => Ok(Answer::Body(body)),
            None if reply.status.is_client_error() => {
                warn!(
                    route,
                    status = reply.status.as_u16(),
                    "banking-service refused a step of a top-up"
                );
                Ok(Answer::Refused)
            }
            None => Err(NotAnswered(format!(
                "banking-service answered {route} with the status {}",
                reply.status.as_u16()
            ))),
        }
    }
}
