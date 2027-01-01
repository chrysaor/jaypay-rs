use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::warn;
use uuid::Uuid;

use crate::{
    application::{Bank, BankNotAnswered, PayoutBank},
    domain::{
        AccountCheck, AccountOnFile, AccountRefusal, BankAccount, BusinessNumber, Currency,
        MembershipId, MoneyControl, PayoutAccountId, payout_batch::PayoutBatch,
    },
};

pub struct BankingService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisteredAccount {
    registered_bank_account_id: Option<String>,
    membership_id: Option<String>,
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    linked_status_is_valid: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesignatedAccount {
    merchant_id: String,
    account_id: String,
}

impl DesignatedAccount {
    fn of(&self, merchant: &MembershipId) -> Option<PayoutAccountId> {
        self.account_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == self.account_id)
            .filter(|_| self.merchant_id == merchant.as_str())
            .map(PayoutAccountId)
    }
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

const NOT_DESIGNATED: &str = "PAYOUT_ACCOUNT_NOT_DESIGNATED";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountAsked<'a> {
    bank_name: &'a str,
    bank_account_number: &'a str,
    holder_business_number: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountAnswered {
    #[serde(default)]
    valid: Option<bool>,
    #[serde(default)]
    refusal_code: Option<String>,
    #[serde(default)]
    holder_confirmed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchToPrepare<'a> {
    batch_id: String,
    merchant_id: &'a str,
    payout_day: String,
    amount: i64,
    currency: &'static str,
    control_incarnation: &'a str,
    control_revision: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchInquiry {
    batch_id: String,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl BankingService {
    async fn about_a_batch(
        &self,
        route: &'static str,
        batch_id: Uuid,
        request: &impl Serialize,
    ) -> bool {
        match self
            .client
            .exchange(Method::POST, &self.base, route, &[], |builder| {
                builder.json(request)
            })
            .await
        {
            Ok(reply) if reply.status == StatusCode::ACCEPTED => true,
            Ok(reply) => {
                warn!(
                    %batch_id,
                    route,
                    status = reply.status.as_u16(),
                    "banking-service did not take a batch, so the next run asks again"
                );
                !reply.status.is_server_error()
            }
            Err(unanswered) => {
                warn!(%batch_id, route, error = %unanswered, "banking-service did not answer about a batch, so the next run asks again");
                false
            }
        }
    }
}

fn java_blank(value: &str) -> bool {
    value.chars().all(|character| {
        matches!(character, '\t'..='\r' | '\u{1c}'..='\u{1f}')
            || character.is_whitespace()
                && !matches!(character, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
    })
}

impl Bank for BankingService {
    async fn registered_account(
        &self,
        merchant: &MembershipId,
    ) -> Result<AccountOnFile, BankNotAnswered> {
        let reply = self
            .client
            .get::<RegisteredAccount>(&self.base, "/banking/account/{membershipId}", &[merchant.as_str()])
            .await
            .map_err(|unanswered| {
                warn!(merchant_id = merchant.as_str(), error = %unanswered, "banking-service did not answer about the account of a merchant");
                BankNotAnswered
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(AccountOnFile::Missing);
        }
        if !reply.status.is_success() {
            warn!(
                merchant_id = merchant.as_str(),
                status = reply.status.as_u16(),
                "banking-service did not answer about the account of a merchant"
            );
            return Err(BankNotAnswered);
        }
        let Some(registered) = reply.body else {
            warn!(
                merchant_id = merchant.as_str(),
                status = reply.status.as_u16(),
                "banking-service answered about the account of a merchant with no body"
            );
            return Err(BankNotAnswered);
        };
        let Some(account_number) = registered
            .bank_account_number
            .filter(|number| !java_blank(number))
        else {
            return Ok(AccountOnFile::Missing);
        };
        if registered.linked_status_is_valid != Some(true) {
            return Ok(AccountOnFile::Missing);
        }
        let account = BankAccount {
            bank_name: registered.bank_name.unwrap_or_default(),
            account_number,
        };
        let registration = registered
            .registered_bank_account_id
            .filter(|_| registered.membership_id.as_deref() == Some(merchant.as_str()))
            .and_then(|id| {
                id.parse::<i64>()
                    .ok()
                    .filter(|n| *n > 0 && n.to_string() == id)
            });
        Ok(AccountOnFile::Valid(account, registration))
    }

    async fn check_account(
        &self,
        account: &BankAccount,
        holder: &BusinessNumber,
    ) -> Result<AccountCheck, BankNotAnswered> {
        let asked = AccountAsked {
            bank_name: &account.bank_name,
            bank_account_number: &account.account_number,
            holder_business_number: holder.as_str(),
        };
        let reply = self
            .client
            .post::<_, AccountAnswered>(&self.base, "/banking/info", &[], &asked)
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, "banking-service did not answer the check of the account of a merchant");
                BankNotAnswered
            })?;
        let answered = reply.body.as_ref().map(|answered| {
            (
                answered.valid,
                answered.holder_confirmed,
                answered
                    .refusal_code
                    .as_deref()
                    .and_then(AccountRefusal::parse),
            )
        });
        match answered {
            Some((Some(true), true, _)) => Ok(AccountCheck::Confirmed),
            Some((Some(false), _, Some(refusal))) => Ok(AccountCheck::Refused(refusal)),
            _ => {
                warn!(
                    status = reply.status.as_u16(),
                    refusal_code = reply.body.and_then(|answered| answered.refusal_code),
                    "banking-service answered the check of the account of a merchant with nothing this version reads"
                );
                Err(BankNotAnswered)
            }
        }
    }
}

impl PayoutBank for BankingService {
    async fn payout_account(
        &self,
        merchant: &MembershipId,
    ) -> Result<Option<PayoutAccountId>, BankNotAnswered> {
        let reply = self
            .client
            .exchange(
                Method::GET,
                &self.base,
                "/banking/payout-accounts/{merchantId}",
                &[merchant.as_str()],
                |request| request,
            )
            .await
            .map_err(|unanswered| {
                warn!(merchant_id = merchant.as_str(), error = %unanswered, "banking-service did not answer about the payout account of a merchant");
                BankNotAnswered
            })?;
        let answered = match reply.status {
            StatusCode::OK => serde_json::from_slice::<DesignatedAccount>(&reply.body)
                .ok()
                .and_then(|account| account.of(merchant))
                .map(Some),
            StatusCode::NOT_FOUND => serde_json::from_slice::<Refused>(&reply.body)
                .ok()
                .filter(|refused| refused.error == NOT_DESIGNATED)
                .map(|_| None),
            _ => None,
        };
        answered.ok_or_else(|| {
            warn!(
                merchant_id = merchant.as_str(),
                status = reply.status.as_u16(),
                "banking-service answered about the payout account of a merchant with nothing this version reads"
            );
            BankNotAnswered
        })
    }

    async fn prepare_batch(&self, batch: &PayoutBatch, control: &MoneyControl) -> bool {
        self.about_a_batch(
            "/banking/payout-batches/prepare",
            batch.batch_id,
            &BatchToPrepare {
                batch_id: batch.batch_id.to_string(),
                merchant_id: batch.merchant.as_str(),
                payout_day: batch.payout_day.to_string(),
                amount: batch.amount,
                currency: Currency::Krw.as_str(),
                control_incarnation: &control.incarnation,
                control_revision: control.revision,
            },
        )
        .await
    }

    async fn inquire_batch(&self, batch_id: Uuid) -> bool {
        self.about_a_batch(
            "/banking/payout-batches/inquire",
            batch_id,
            &BatchInquiry {
                batch_id: batch_id.to_string(),
            },
        )
        .await
    }
}
