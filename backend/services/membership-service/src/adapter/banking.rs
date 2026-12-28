use jaypay_common::http_client::{HttpClient, Url};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{
    application::members_of_before::{BankAccounts, Finding, Refusal},
    domain::MembershipId,
};

const NO_ACCOUNT: &str = "BANK_ACCOUNT_NOT_FOUND";

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountAnswered {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    linked_status_is_valid: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckAsked<'a> {
    bank_name: &'a str,
    bank_account_number: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckAnswered {
    #[serde(default)]
    valid: Option<bool>,
    #[serde(default)]
    refusal_code: Option<String>,
}

enum OnFile {
    Account { bank_name: String, number: String },
    Nothing,
    NotAnswered,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn on_file(&self, member: &str) -> OnFile {
        let reply = match self
            .client
            .exchange(
                Method::GET,
                &self.base,
                "/banking/account/{membershipId}",
                &[member],
                |request| request,
            )
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(membership_id = member, error = %unanswered, "banking-service did not answer about the account of a member");
                return OnFile::NotAnswered;
            }
        };
        let answered = serde_json::from_slice::<AccountAnswered>(&reply.body).ok();
        let read = match (reply.status, answered) {
            (StatusCode::NOT_FOUND, Some(answered))
                if answered.error.as_deref() == Some(NO_ACCOUNT) =>
            {
                Some(OnFile::Nothing)
            }
            (StatusCode::OK, Some(answered)) => match answered.linked_status_is_valid {
                Some(false) => Some(OnFile::Nothing),
                Some(true) => answered
                    .bank_account_number
                    .filter(|number| !number.trim().is_empty())
                    .map(|number| OnFile::Account {
                        bank_name: answered.bank_name.unwrap_or_default(),
                        number,
                    }),
                None => None,
            },
            _ => None,
        };
        read.unwrap_or_else(|| {
            warn!(
                membership_id = member,
                status = reply.status.as_u16(),
                "banking-service answered about the account of a member with nothing this version reads"
            );
            OnFile::NotAnswered
        })
    }
}

impl BankAccounts for BankingService {
    async fn current_account_of(&self, id: MembershipId) -> Finding {
        let member = id.to_string();
        let (bank_name, number) = match self.on_file(&member).await {
            OnFile::Account { bank_name, number } => (bank_name, number),
            OnFile::Nothing => return Finding::NoBankAccount,
            OnFile::NotAnswered => return Finding::NotAnswered,
        };
        let asked = CheckAsked {
            bank_name: &bank_name,
            bank_account_number: &number,
        };
        let reply = match self
            .client
            .post::<_, CheckAnswered>(&self.base, "/banking/info", &[], &asked)
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(membership_id = member, error = %unanswered, "banking-service did not answer the check of the account of a member");
                return Finding::NotAnswered;
            }
        };
        let answered = reply.body.as_ref().map(|answered| {
            (
                answered.valid,
                answered.refusal_code.as_deref().and_then(Refusal::named),
            )
        });
        match answered {
            Some((Some(true), _)) => Finding::Confirmed,
            Some((Some(false), Some(refusal))) => Finding::Refused(refusal),
            _ => {
                warn!(
                    membership_id = member,
                    status = reply.status.as_u16(),
                    refusal_code = reply.body.and_then(|answered| answered.refusal_code),
                    "banking-service answered the check of the account of a member with nothing this version reads"
                );
                Finding::NotAnswered
            }
        }
    }
}
