use jaypay_common::http_client::{HttpClient, Url};
use serde::Deserialize;

use super::{NotAnswered, history::Listed, ledger::keeps_money};

const REQUEST_ID_ROUTE: &str = "/ledger/request-ids/{requestId}";
const VOIDED: &str = "VOIDED";

#[derive(Deserialize)]
struct UseSent {
    #[serde(rename = "use")]
    used_as: String,
    amount: Option<i64>,
    status: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used {
    ByNothing,
    ByATopUpOfWalletService,
    ByAnotherFlow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldTopUp {
    pub amount: i64,
    pub status: Listed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    ByMoneyService(OldTopUp),
    ByWalletService,
    ByNobody,
}

#[derive(Clone)]
pub struct MoneyService {
    client: HttpClient,
    base: Url,
}

impl MoneyService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn use_of(&self, request_id: &str) -> Result<UseSent, NotAnswered> {
        let route = REQUEST_ID_ROUTE;
        let reply = self
            .client
            .get_with_query::<UseSent>(&self.base, route, &[request_id], &[])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {route}: {unanswered}"
                ))
            })?;
        reply
            .body
            .filter(|_| reply.status.is_success())
            .ok_or_else(|| {
                NotAnswered(format!(
                    "money-service answered {route} with the status {}",
                    reply.status.as_u16()
                ))
            })
    }

    pub async fn started(&self, request_id: &str) -> Result<Started, NotAnswered> {
        let sent = self.use_of(request_id).await?;
        match (sent.used_as.as_str(), sent.amount, sent.status.as_deref()) {
            ("NONE" | "OTHER_CHANGE", _, _) | ("LEGACY_TOP_UP", _, Some(VOIDED)) => {
                Ok(Started::ByNobody)
            }
            ("WALLET_TOP_UP", _, Some(status)) => Ok(if keeps_money(status) {
                Started::ByWalletService
            } else {
                Started::ByNobody
            }),
            ("LEGACY_TOP_UP", Some(amount), Some(status)) => {
                let status = Listed::named(status).ok_or_else(|| {
                    NotAnswered(format!(
                        "money-service answered {REQUEST_ID_ROUTE} with the status {status} for the old top-up {request_id}, which wallet-service cannot read"
                    ))
                })?;
                Ok(Started::ByMoneyService(OldTopUp { amount, status }))
            }
            (unsettled, _, _) => Err(not_settled(unsettled, request_id)),
        }
    }

    pub async fn used(&self, request_id: &str) -> Result<Used, NotAnswered> {
        let sent = self.use_of(request_id).await?;
        match sent.used_as.as_str() {
            "NONE" => Ok(Used::ByNothing),
            "WALLET_TOP_UP" => Ok(Used::ByATopUpOfWalletService),
            "LEGACY_TOP_UP" | "OTHER_CHANGE" => Ok(Used::ByAnotherFlow),
            unsettled => Err(not_settled(unsettled, request_id)),
        }
    }
}

fn not_settled(used_as: &str, request_id: &str) -> NotAnswered {
    NotAnswered(format!(
        "money-service answered {REQUEST_ID_ROUTE} with the use {used_as} for {request_id}, which says neither that the id is free nor whose it is"
    ))
}
