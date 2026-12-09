use std::fmt;

use jaypay_common::{
    http_client::{HttpClient, Reply, Unanswered, Url},
    java::is_blank,
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tracing::warn;

use crate::{
    application::{AccountNotConfirmed, Accounts, Refunds},
    domain::{RefundAsked, RegisteredAccount},
};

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

const RECHARGE_PREFIX: &str = "recharge-";
const REFUSED: &str = "REFUSED";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundAnswer {
    Finished,
    Unconfirmed,
    Refused,
}

#[derive(Debug)]
pub struct NotAnswered(String);

impl fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAnswered {}

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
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

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub(super) fn client(&self) -> &HttpClient {
        &self.client
    }

    pub(super) fn base(&self) -> &Url {
        &self.base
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
                    "banking-service refused a step of a recharge"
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

enum Answer<T> {
    Body(T),
    Refused,
}

impl Refunds for BankingService {
    async fn ask_refund(&self, request_id: &str) -> RefundAsked {
        match self.roll_back(request_id).await {
            Ok(RefundAnswer::Finished) => RefundAsked::Finished,
            Ok(RefundAnswer::Unconfirmed) => RefundAsked::Unconfirmed,
            Ok(RefundAnswer::Refused) => RefundAsked::Refused,
            Err(unanswered) => {
                warn!(request_id, error = %unanswered.0, "banking-service did not answer an operator who asked about a refund again");
                RefundAsked::NotAnswered
            }
        }
    }
}

impl Accounts for BankingService {
    async fn registered_account(
        &self,
        membership_id: &str,
    ) -> Result<Option<RegisteredAccount>, AccountNotConfirmed> {
        let reply = self
            .client
            .get::<Account>(&self.base, "/banking/account/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                warn!(membership_id, error = %unanswered, "banking-service did not answer about the registered account of a member");
                AccountNotConfirmed
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let Some(account) = reply.body else {
            warn!(
                membership_id,
                status = reply.status.as_u16(),
                "banking-service did not confirm the registered account of a member"
            );
            return Err(AccountNotConfirmed);
        };
        Ok(account
            .bank_account_number
            .filter(|number| !is_blank(number))
            .map(|bank_account_number| RegisteredAccount {
                bank_name: account.bank_name.unwrap_or_default(),
                bank_account_number,
            }))
    }
}
