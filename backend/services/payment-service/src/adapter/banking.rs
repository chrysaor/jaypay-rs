use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{
    application::{Bank, BankNotAnswered},
    domain::{
        AccountCheck, AccountOnFile, AccountRefusal, BankAccount, BankAnswer, BankRefusal,
        MembershipId, PayoutPreparation, Reason, TransferCancel,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountAsked<'a> {
    bank_name: &'a str,
    bank_account_number: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountAnswered {
    #[serde(default)]
    valid: Option<bool>,
    #[serde(default)]
    refusal_code: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preparation {
    payment_id: String,
    merchant_id: String,
    amount: i64,
    currency: &'static str,
    attempt_key: String,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreparationInquiry {
    attempt_key: String,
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
    #[serde(default)]
    outcome: Option<String>,
    #[serde(default)]
    bank_decision: Option<String>,
    #[serde(default)]
    money_moved: Option<bool>,
    #[serde(default)]
    refusal_code: Option<String>,
    #[serde(default)]
    refusal_message: Option<String>,
}

impl TransferResult {
    fn refusal(&self) -> BankRefusal {
        BankRefusal {
            code: self
                .refusal_code
                .clone()
                .unwrap_or_else(|| "OTHER".to_owned()),
            message: self.refusal_message.clone().unwrap_or_default(),
        }
    }

    fn refused_by_the_bank(&self) -> bool {
        self.bank_decision.as_deref() == Some("REFUSED")
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InquiryRequest<'a> {
    request_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelRequest<'a> {
    request_id: &'a str,
    reason_code: &'static str,
    reason: &'a str,
    reference: Option<&'a str>,
    staff: &'a str,
}

impl BankingService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl BankingService {
    async fn cancel(
        &self,
        path: &'static str,
        request_id: &str,
        reason: &Reason,
    ) -> Option<TransferCancel> {
        let request = CancelRequest {
            request_id,
            reason_code: reason.code.as_str(),
            reason: &reason.note,
            reference: reason.reference.as_deref(),
            staff: &reason.staff,
        };
        let reply = match self
            .client
            .post::<_, TransferResult>(&self.base, path, &[], &request)
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(request_id, path, error = %unanswered, "banking-service did not answer the cancel of a payout");
                return None;
            }
        };
        let cancel = reply
            .body
            .filter(|result| result.request_id.as_deref() == Some(request_id))
            .and_then(|result| result.outcome)
            .and_then(|outcome| TransferCancel::named(&outcome));
        if cancel.is_none() {
            warn!(
                request_id,
                path,
                status = reply.status.as_u16(),
                "banking-service did not answer the cancel of a payout"
            );
        }
        cancel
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

    async fn check_account(&self, account: &BankAccount) -> Result<AccountCheck, BankNotAnswered> {
        let asked = AccountAsked {
            bank_name: &account.bank_name,
            bank_account_number: &account.account_number,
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
                answered
                    .refusal_code
                    .as_deref()
                    .and_then(AccountRefusal::parse),
            )
        });
        match answered {
            Some((Some(true), _)) => Ok(AccountCheck::Confirmed),
            Some((Some(false), Some(refusal))) => Ok(AccountCheck::Refused(refusal)),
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

    async fn prepare(&self, payout: PayoutPreparation, control_revision: i64) {
        let request = Preparation {
            payment_id: payout.payment_id.to_string(),
            merchant_id: payout.merchant_id.to_string(),
            amount: payout.amount,
            currency: "KRW",
            attempt_key: format!("settlement-{}", payout.payment_id),
            control_incarnation: payout.fence.incarnation.to_string(),
            control_revision,
            obligation_revision: payout.fence.revision,
        };
        match self
            .client
            .post::<_, ()>(&self.base, "/banking/payouts/prepare", &[], &request)
            .await
        {
            Ok(reply) if reply.status == StatusCode::ACCEPTED => {}
            Ok(reply) => warn!(
                payment_id = payout.payment_id,
                status = reply.status.as_u16(),
                "Payout preparation was not accepted, so the next run sends it again"
            ),
            Err(_) => warn!(
                payment_id = payout.payment_id,
                "Payout preparation was not answered, so the next run sends it again"
            ),
        }
    }

    async fn inquire_preparation(&self, payment_id: i64) {
        let request = PreparationInquiry {
            attempt_key: format!("settlement-{payment_id}"),
        };
        match self
            .client
            .post::<_, ()>(&self.base, "/banking/payouts/inquire", &[], &request)
            .await
        {
            Ok(reply) if reply.status == StatusCode::ACCEPTED => {}
            Ok(reply) => {
                warn!(
                    payment_id,
                    status = reply.status.as_u16(),
                    "Banking did not confirm the preparation and the payout remains unresolved"
                );
            }
            Err(_) => {
                warn!(
                    payment_id,
                    "Banking did not answer the preparation inquiry and the payout remains unresolved"
                );
            }
        }
    }

    async fn pay(&self, request_id: &str, account: &BankAccount, amount: i64) -> BankAnswer {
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
                warn!(request_id, error = %unanswered, "banking-service did not answer the payout");
                return BankAnswer::NotAnswered;
            }
        };
        if let Some(result) = &reply.body
            && result.request_id.as_deref() == Some(request_id)
        {
            match result.transfer_status.as_deref() {
                Some("SUCCEEDED")
                    if result.refused_by_the_bank() && result.money_moved != Some(false) =>
                {
                    return BankAnswer::LandedDespiteRefusal(result.refusal());
                }
                Some("SUCCEEDED") => return BankAnswer::Landed,
                Some("FAILED") if result.refused_by_the_bank() => {
                    return BankAnswer::Refused(result.refusal());
                }
                _ => {}
            }
        }
        if reply.status == StatusCode::BAD_REQUEST {
            info!(request_id, "banking-service refused the payout as invalid");
            return BankAnswer::Refused(BankRefusal {
                code: "INVALID_REQUEST".to_owned(),
                message: "banking-service refused the payout as invalid".to_owned(),
            });
        }
        warn!(
            request_id,
            status = reply.status.as_u16(),
            "banking-service did not confirm the payout, so the next run asks the bank about it"
        );
        BankAnswer::NotAnswered
    }

    async fn inquire(&self, request_id: &str) -> BankAnswer {
        let reply = match self
            .client
            .post::<_, TransferResult>(
                &self.base,
                "/banking/firmbanking/inquire",
                &[],
                &InquiryRequest { request_id },
            )
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(request_id, error = %unanswered, "banking-service did not answer an inquiry about a payout");
                return BankAnswer::NotAnswered;
            }
        };
        let Some(result) = reply
            .body
            .filter(|result| result.request_id.as_deref() == Some(request_id))
        else {
            warn!(
                request_id,
                status = reply.status.as_u16(),
                "banking-service did not answer an inquiry about a payout"
            );
            return BankAnswer::NotAnswered;
        };
        match result.outcome.as_deref() {
            Some("APPLIED") => BankAnswer::Landed,
            Some("REFUSED") => BankAnswer::Refused(result.refusal()),
            Some("REFUSED_BUT_MOVED") => BankAnswer::LandedDespiteRefusal(result.refusal()),
            Some("NEVER_RECEIVED" | "VOIDED") => BankAnswer::NeverReceived,
            Some("STILL_PROCESSING") => BankAnswer::StillProcessing,
            Some("NO_TRANSFER") => BankAnswer::NoTransfer,
            outcome => {
                info!(
                    request_id,
                    outcome, "the bank did not answer an inquiry about a payout"
                );
                BankAnswer::NotAnswered
            }
        }
    }

    async fn void(&self, request_id: &str, reason: &Reason) -> Option<TransferCancel> {
        self.cancel("/banking/firmbanking/void", request_id, reason)
            .await
    }

    async fn close_as_not_paid(&self, request_id: &str, reason: &Reason) -> Option<TransferCancel> {
        self.cancel("/banking/firmbanking/close-as-not-paid", request_id, reason)
            .await
    }
}
