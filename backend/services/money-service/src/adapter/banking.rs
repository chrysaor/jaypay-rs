use std::fmt;

use jaypay_common::{
    http_client::{HttpClient, Method, Unanswered, Url},
    java::is_blank,
};
use jaypay_top_up_review::ChargeEvidence;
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
const ACCOUNT_NOT_VALID: &str = "INVALID_BANK_ACCOUNT";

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
    #[serde(default)]
    recharge_request_id: Option<String>,
    #[serde(default)]
    money_amount: Option<i64>,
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
    #[serde(default)]
    money_amount: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RollbackRequest<'a> {
    recharge_request_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rollback {
    #[serde(default)]
    recharge_request_id: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
}

#[derive(Deserialize)]
struct Rejected {
    error: String,
}

const CHARGES_NEVER_TAKEN: [(StatusCode, &str); 4] = [
    (StatusCode::BAD_REQUEST, "INVALID_REQUEST_ID"),
    (StatusCode::BAD_REQUEST, "INVALID_BANK_ACCOUNT"),
    (StatusCode::BAD_REQUEST, "INVALID_AMOUNT"),
    (StatusCode::CONFLICT, "REQUEST_ID_REUSED"),
];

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
            Answer::Refused {
                status: StatusCode::BAD_REQUEST,
                error: Some(error),
            } if error == ACCOUNT_NOT_VALID => Ok(false),
            Answer::Refused { status, error } => Err(NotAnswered(format!(
                "banking-service answered the check of an account with the status {} and the error {error:?}, which says nothing about the account",
                status.as_u16()
            ))),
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
        let charge = match self
            .ask::<_, Charge>("/banking/firmbanking/recharge", &request)
            .await?
        {
            Answer::Body(charge) => charge,
            Answer::Refused {
                status,
                error: Some(error),
            } if CHARGES_NEVER_TAKEN.contains(&(status, error.as_str())) => {
                return Ok(ChargeAnswer::Refused);
            }
            Answer::Refused { status, error } => {
                return Err(NotAnswered(format!(
                    "banking-service answered the charge {recharge_request_id} with the status {} and the error {error:?}, which says nothing about the bank",
                    status.as_u16()
                )));
            }
        };
        if charge.recharge_request_id.as_deref() != Some(recharge_request_id)
            || charge.money_amount != Some(amount)
        {
            return Err(NotAnswered(format!(
                "banking-service answered the charge {recharge_request_id} of {amount} about the charge {:?} of {:?}",
                charge.recharge_request_id, charge.money_amount
            )));
        }
        match charge {
            Charge {
                status: Some(0),
                bank_decision: Some(decision),
                money_moved: Some(true),
                ..
            } if decision == REFUSED => Ok(ChargeAnswer::RefusedButMoved),
            Charge {
                status: Some(0), ..
            } => Ok(ChargeAnswer::Succeeded),
            Charge {
                status: Some(1), ..
            } => Ok(ChargeAnswer::Refused),
            Charge {
                status: Some(2), ..
            } => Ok(ChargeAnswer::Unconfirmed),
            Charge { status, .. } => Err(NotAnswered(format!(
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
                ..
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

    pub async fn charge_evidence(
        &self,
        recharge_request_id: &str,
    ) -> Result<ChargeEvidence, NotAnswered> {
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
                money_amount,
            }) if answered == request_id => Ok(match (outcome.as_str(), money_amount) {
                ("APPLIED" | "REFUSED_BUT_MOVED", Some(amount)) => ChargeEvidence::Moved { amount },
                ("REFUSED" | "NEVER_RECEIVED" | "VOIDED" | "NO_TRANSFER", _) => {
                    ChargeEvidence::NotMoved
                }
                _ => ChargeEvidence::Unknown,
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
            Answer::Body(Rollback {
                recharge_request_id: Some(answered),
                outcome: Some(outcome),
            }) if answered == recharge_request_id => match outcome.as_str() {
                "FINISHED" => Ok(RefundAnswer::Finished),
                "UNCONFIRMED" => Ok(RefundAnswer::Unconfirmed),
                "REFUSED" => Ok(RefundAnswer::Refused),
                _ => Err(NotAnswered(format!(
                    "banking-service answered the rollback of {recharge_request_id} with the outcome {outcome:?}"
                ))),
            },
            Answer::Body(Rollback {
                recharge_request_id: answered,
                outcome,
            }) => Err(NotAnswered(format!(
                "banking-service answered the rollback of {recharge_request_id} about {answered:?} with the outcome {outcome:?}"
            ))),
            Answer::Refused { status, error } => Err(NotAnswered(format!(
                "banking-service answered the rollback of {recharge_request_id} with the status {} and the error {error:?}, which says nothing about the bank",
                status.as_u16()
            ))),
        }
    }

    async fn ask<B: Serialize, T: DeserializeOwned>(
        &self,
        route: &'static str,
        body: &B,
    ) -> Result<Answer<T>, NotAnswered> {
        let reply = self
            .client
            .exchange(Method::POST, &self.base, route, &[], |request| {
                request.json(body)
            })
            .await
            .map_err(|unanswered: Unanswered| {
                NotAnswered(format!(
                    "banking-service did not answer {route}: {unanswered}"
                ))
            })?;
        if reply.status.is_success() {
            return serde_json::from_slice(&reply.body)
                .map(Answer::Body)
                .map_err(|unreadable| {
                    NotAnswered(format!(
                        "banking-service answered {route} with a body nobody can read: {unreadable}"
                    ))
                });
        }
        if reply.status.is_client_error() {
            let error = serde_json::from_slice::<Rejected>(&reply.body)
                .ok()
                .map(|rejected| rejected.error);
            warn!(
                route,
                status = reply.status.as_u16(),
                error,
                "banking-service refused a step of a recharge"
            );
            return Ok(Answer::Refused {
                status: reply.status,
                error,
            });
        }
        Err(NotAnswered(format!(
            "banking-service answered {route} with the status {}",
            reply.status.as_u16()
        )))
    }
}

enum Answer<T> {
    Body(T),
    Refused {
        status: StatusCode,
        error: Option<String>,
    },
}

impl Refunds for BankingService {
    async fn charge_of(&self, request_id: &str) -> ChargeEvidence {
        match self.charge_evidence(request_id).await {
            Ok(evidence) => evidence,
            Err(unanswered) => {
                warn!(request_id, error = %unanswered.0, "banking-service did not say whether the charge of a top-up in review moved money");
                ChargeEvidence::Unknown
            }
        }
    }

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
