use jaypay_common::{
    bank_ids::RECHARGE_PREFIX,
    http_client::{HttpClient, Method, Unanswered, Url},
};
use jaypay_top_up_review::ChargeEvidence;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tracing::warn;

use super::NotAnswered;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum BankRefusal {
    NoSuchAccount,
    AccountSuspended,
    LimitExceeded,
    HolderMismatch,
    CompanyAccount,
    BankError,
    Other,
}

impl BankRefusal {
    pub const ALL: [Self; 7] = [
        Self::NoSuchAccount,
        Self::AccountSuspended,
        Self::LimitExceeded,
        Self::HolderMismatch,
        Self::CompanyAccount,
        Self::BankError,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::NoSuchAccount => "NO_SUCH_ACCOUNT",
            Self::AccountSuspended => "ACCOUNT_SUSPENDED",
            Self::LimitExceeded => "LIMIT_EXCEEDED",
            Self::HolderMismatch => "HOLDER_MISMATCH",
            Self::CompanyAccount => "COMPANY_ACCOUNT",
            Self::BankError => "BANK_ERROR",
            Self::Other => "OTHER",
        }
    }
}

impl From<String> for BankRefusal {
    fn from(name: String) -> Self {
        Self::ALL
            .into_iter()
            .find(|refusal| refusal.name() == name)
            .unwrap_or(Self::Other)
    }
}

impl From<BankRefusal> for &'static str {
    fn from(refusal: BankRefusal) -> Self {
        refusal.name()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAnswer {
    Confirmed,
    Refused(Option<BankRefusal>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeAnswer {
    Succeeded,
    Refused(Option<BankRefusal>),
    Unconfirmed,
    RefusedButMoved(Option<BankRefusal>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeInquiry {
    Applied,
    RefusedButMoved(Option<BankRefusal>),
    Refused(Option<BankRefusal>),
    NotSettled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeSeen {
    Moved { amount: i64 },
    NotMovedForGood,
    NoTransfer,
    NotSettled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefundAnswer {
    Finished,
    Unconfirmed,
    Refused,
}

const REFUSED: &str = "REFUSED";
const ACCOUNT_NOT_VALID: &str = "INVALID_BANK_ACCOUNT";
const NO_ACCOUNT_REGISTERED: &str = "BANK_ACCOUNT_NOT_FOUND";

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
#[serde(rename_all = "camelCase")]
struct Info {
    valid: bool,
    #[serde(default)]
    refusal_code: Option<BankRefusal>,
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
    #[serde(default)]
    refusal_code: Option<BankRefusal>,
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
    #[serde(default)]
    refusal_code: Option<BankRefusal>,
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
    Refused {
        status: StatusCode,
        error: Option<String>,
    },
}

fn error_named_in(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<Rejected>(body)
        .ok()
        .map(|rejected| rejected.error)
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
            .exchange(
                Method::GET,
                &self.base,
                "/banking/account/{membershipId}",
                &[membership_id],
                |request| request,
            )
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "banking-service did not answer about the registered account of a member: {unanswered}"
                ))
            })?;
        if !reply.status.is_success() {
            let error = error_named_in(&reply.body);
            if reply.status == StatusCode::NOT_FOUND
                && error.as_deref() == Some(NO_ACCOUNT_REGISTERED)
            {
                return Ok(None);
            }
            return Err(NotAnswered(format!(
                "banking-service answered about the registered account of a member with the status {} and the error {error:?}",
                reply.status.as_u16()
            )));
        }
        let account: Registered = serde_json::from_slice(&reply.body).map_err(|unreadable| {
            NotAnswered(format!(
                "banking-service answered about the registered account of a member with a body nobody can read: {unreadable}"
            ))
        })?;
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
    ) -> Result<AccountAnswer, NotAnswered> {
        let request = InfoRequest {
            bank_name,
            bank_account_number,
        };
        match self.ask::<_, Info>("/banking/info", &request).await? {
            Answer::Body(Info { valid: true, .. }) => Ok(AccountAnswer::Confirmed),
            Answer::Body(Info { refusal_code, .. }) => Ok(AccountAnswer::Refused(refusal_code)),
            Answer::Refused {
                status: StatusCode::BAD_REQUEST,
                error: Some(error),
            } if error == ACCOUNT_NOT_VALID => Ok(AccountAnswer::Refused(None)),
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
                return Ok(ChargeAnswer::Refused(None));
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
                refusal_code,
                ..
            } if decision == REFUSED => Ok(ChargeAnswer::RefusedButMoved(refusal_code)),
            Charge {
                status: Some(0), ..
            } => Ok(ChargeAnswer::Succeeded),
            Charge {
                status: Some(1),
                refusal_code,
                ..
            } => Ok(ChargeAnswer::Refused(refusal_code)),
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
                refusal_code,
                ..
            }) if answered == request_id => Ok(match outcome.as_str() {
                "APPLIED" => ChargeInquiry::Applied,
                "REFUSED_BUT_MOVED" => ChargeInquiry::RefusedButMoved(refusal_code),
                REFUSED => ChargeInquiry::Refused(refusal_code),
                _ => ChargeInquiry::NotSettled,
            }),
            _ => Err(NotAnswered(format!(
                "banking-service did not answer the inquiry about the charge {recharge_request_id}"
            ))),
        }
    }

    pub async fn charge_seen(&self, recharge_request_id: &str) -> Result<ChargeSeen, NotAnswered> {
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
                ..
            }) if answered == request_id => Ok(match (outcome.as_str(), money_amount) {
                ("APPLIED" | "REFUSED_BUT_MOVED", Some(amount)) => ChargeSeen::Moved { amount },
                ("REFUSED" | "NEVER_RECEIVED" | "VOIDED", _) => ChargeSeen::NotMovedForGood,
                ("NO_TRANSFER", _) => ChargeSeen::NoTransfer,
                _ => ChargeSeen::NotSettled,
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
        Ok(match self.charge_seen(recharge_request_id).await? {
            ChargeSeen::Moved { amount } => ChargeEvidence::Moved { amount },
            ChargeSeen::NotMovedForGood | ChargeSeen::NoTransfer => ChargeEvidence::NotMoved,
            ChargeSeen::NotSettled => ChargeEvidence::Unknown,
        })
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
            let error = error_named_in(&reply.body);
            warn!(
                route,
                status = reply.status.as_u16(),
                error,
                "banking-service refused a step of a top-up"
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
