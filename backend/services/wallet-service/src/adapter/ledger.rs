use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::NotAnswered;

pub const TOP_UPS_NOT_OPEN: &str = "TOP_UPS_NOT_OPEN";
pub const ENTRY_NOT_POSTABLE: &str = "ENTRY_NOT_POSTABLE";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    RefusedCharge,
    RefundUnconfirmed,
}

impl Held {
    pub fn name(self) -> &'static str {
        match self {
            Self::RefusedCharge => "REFUSED_CHARGE",
            Self::RefundUnconfirmed => "REFUND_UNCONFIRMED",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerStep {
    Credit,
    Void,
    Hold(Held),
    Release(Held),
}

impl LedgerStep {
    fn route(self) -> &'static str {
        match self {
            Self::Credit => "/ledger/top-ups/{requestId}/credit",
            Self::Void => "/ledger/top-ups/{requestId}/void",
            Self::Hold(_) => "/ledger/top-ups/{requestId}/hold",
            Self::Release(_) => "/ledger/top-ups/{requestId}/release",
        }
    }

    fn held(self) -> Option<Held> {
        match self {
            Self::Credit | Self::Void => None,
            Self::Hold(held) | Self::Release(held) => Some(held),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerAnswer {
    Carried,
    Refused(String),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StepSent<'a> {
    membership_id: &'a str,
    amount: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<&'static str>,
}

#[derive(Deserialize)]
struct Carried {
    answer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerTopUp {
    pub amount: i64,
    pub status: String,
}

#[derive(Deserialize)]
struct TopUpRead {
    amount: i64,
    status: String,
}

const TOP_UP: &str = "/ledger/top-ups/{requestId}";
const CREDIT: &str = "/ledger/top-ups/{requestId}/credit";

#[derive(Clone)]
pub struct Ledger {
    client: HttpClient,
    base: Url,
}

impl Ledger {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub async fn top_up(&self, request_id: &str) -> Result<Option<LedgerTopUp>, NotAnswered> {
        let reply = self
            .client
            .get::<TopUpRead>(&self.base, TOP_UP, &[request_id])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {TOP_UP}: {unanswered}"
                ))
            })?;
        match (reply.status, reply.body) {
            (StatusCode::NOT_FOUND, _) => Ok(None),
            (status, Some(read)) if status.is_success() => Ok(Some(LedgerTopUp {
                amount: read.amount,
                status: read.status,
            })),
            (status, _) => Err(NotAnswered(format!(
                "money-service answered {TOP_UP} with the status {}",
                status.as_u16()
            ))),
        }
    }

    pub async fn credit_held(
        &self,
        held: Held,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        self.send(CREDIT, Some(held), request_id, membership_id, amount)
            .await
    }

    pub async fn carry(
        &self,
        step: LedgerStep,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        self.send(step.route(), step.held(), request_id, membership_id, amount)
            .await
    }

    async fn send(
        &self,
        route: &'static str,
        held: Option<Held>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        let sent = StepSent {
            membership_id,
            amount,
            held: held.map(Held::name),
        };
        let reply = self
            .client
            .exchange(Method::POST, &self.base, route, &[request_id], |request| {
                request.json(&sent)
            })
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {route}: {unanswered}"
                ))
            })?;
        if reply.status.is_success() {
            return match serde_json::from_slice::<Carried>(&reply.body) {
                Ok(Carried {
                    answer: Some(answer),
                }) if answer == "NOW" || answer == "BEFORE" => Ok(LedgerAnswer::Carried),
                _ => Err(NotAnswered(format!(
                    "money-service answered {route} with a body that says neither NOW nor BEFORE"
                ))),
            };
        }
        let error = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|body| body["error"].as_str().map(str::to_owned));
        let status = reply.status;
        match (status, error) {
            (StatusCode::CONFLICT, Some(error)) if error == TOP_UPS_NOT_OPEN => {
                Err(NotAnswered(format!(
                    "money-service does not take the steps of a top-up yet and answered {route} with {TOP_UPS_NOT_OPEN}"
                )))
            }
            (StatusCode::INTERNAL_SERVER_ERROR, Some(error)) if error == ENTRY_NOT_POSTABLE => {
                Ok(LedgerAnswer::Refused(error))
            }
            (
                StatusCode::BAD_REQUEST
                | StatusCode::NOT_FOUND
                | StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY,
                error,
            ) => Ok(LedgerAnswer::Refused(
                error.unwrap_or_else(|| format!("STATUS_{}", status.as_u16())),
            )),
            _ => Err(NotAnswered(format!(
                "money-service answered {route} with the status {}",
                status.as_u16()
            ))),
        }
    }
}
