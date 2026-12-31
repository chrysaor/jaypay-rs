use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::put,
};
use jaypay_common::{
    body::Sent,
    customer::may_act_for,
    database,
    error::{Refusal as Answer, default_error},
    service_identity::{ServiceProof, proof},
    staff::{self, Requester, STAFF_HEADER},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::error;

use super::{merchant_id, read};
use crate::adapter::first_payout_account_named::{FirstPayoutAccountNamed, Named};

const LONGEST_ACCOUNT_NUMBER: usize = 64;

const ONLY_ITS_MERCHANT: Answer = Answer {
    error: "PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT",
    message: "Only the merchant itself names its first payout account, signed in on the customer site.",
};
const INVALID_ACCOUNT: Answer = Answer {
    error: "INVALID_PAYOUT_ACCOUNT",
    message: "Send bankCode as the three digits of a listed bank and bankAccountNumber as 1 to 64 characters with a digit in it.",
};
const NO_MERCHANT: Answer = Answer {
    error: "MERCHANT_NOT_FOUND",
    message: "The merchantId names no merchant.",
};
const BEING_DESIGNATED: Answer = Answer {
    error: "PAYOUT_ACCOUNT_BEING_DESIGNATED",
    message: "The first payout account of this merchant is not decided from the account it registered yet, so none is taken from the merchant and nothing changed. Read the merchant again later.",
};
const ALREADY_DESIGNATED: Answer = Answer {
    error: "PAYOUT_ACCOUNT_ALREADY_DESIGNATED",
    message: "This merchant already has a payout account, so no first one was taken and nothing changed. Read the payout account, and change it as a payout account is changed.",
};
const NOT_OPEN: Answer = Answer {
    error: "PAYOUT_ACCOUNTS_NOT_OPEN",
    message: "Payout accounts are not taken yet, so nothing changed. Send the same request again later.",
};
const NOT_ANSWERED: Answer = Answer {
    error: "PAYOUT_ACCOUNT_NOT_ANSWERED",
    message: "It is not known whether the payout account was kept, because banking-service gave no answer this service reads. Send the same request again, and the same account ends the same way.",
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountSent {
    #[serde(default)]
    bank_code: Sent<String>,
    #[serde(default)]
    bank_account_number: Sent<String>,
}

impl AccountSent {
    fn parse(self) -> Option<(String, String)> {
        let bank_code = self.bank_code.read().ok().flatten()?;
        let number = self.bank_account_number.read().ok().flatten()?;
        let number = number.trim().to_owned();
        let coded = bank_code.len() == 3 && bank_code.bytes().all(|byte| byte.is_ascii_digit());
        let numbered = (1..=LONGEST_ACCOUNT_NUMBER).contains(&number.chars().count())
            && number.chars().any(|letter| letter.is_ascii_digit())
            && !number.chars().any(char::is_control);
        (coded && numbered).then_some((bank_code, number))
    }
}

pub fn routes(named: FirstPayoutAccountNamed) -> Router {
    Router::new()
        .route("/merchants/{merchantId}/payout-account", put(name))
        .with_state(named)
}

fn account_refused(code: &'static str) -> Response {
    let (status, message) = match code {
        "BANK_ACCOUNT_HOLDER_MISMATCH" => (
            StatusCode::BAD_REQUEST,
            "The bank says that someone else than the merchant holds this account, so no payout account was designated.",
        ),
        "BANK_ACCOUNT_SUSPENDED" => (
            StatusCode::BAD_REQUEST,
            "The bank has suspended this account, so no payout account was designated.",
        ),
        "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK" => (
            StatusCode::BAD_REQUEST,
            "The bank knows no account with this bank and account number, so no payout account was designated.",
        ),
        "INVALID_BANK_ACCOUNT" => (
            StatusCode::BAD_REQUEST,
            "This account is an account of JayPay itself, so no payout account was designated.",
        ),
        "INVALID_PAYOUT_ACCOUNT" => return INVALID_ACCOUNT.answer(StatusCode::BAD_REQUEST),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The bank account could not be checked, so no payout account was designated. Send the same request again.",
        ),
    };
    Answer {
        error: code,
        message,
    }
    .answer(status)
}

fn already_designated(account: Option<Value>) -> Response {
    let mut answer = json!({
        "error": ALREADY_DESIGNATED.error,
        "message": ALREADY_DESIGNATED.message,
    });
    if let Some(account) = account {
        answer["payoutAccount"] = account;
    }
    (StatusCode::CONFLICT, Json(answer)).into_response()
}

async fn name(
    State(named): State<FirstPayoutAccountNamed>,
    Path(merchant): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let signed_in_there = staff::requester(&headers) == Requester::CustomerSite
        && !headers.contains_key(STAFF_HEADER)
        && proof(&headers) == ServiceProof::Proven;
    if !signed_in_there {
        return ONLY_ITS_MERCHANT.answer(StatusCode::FORBIDDEN);
    }
    if let Err(not_yours) = may_act_for(&headers, Some(&merchant)) {
        return not_yours.into_response();
    }
    let merchant = match merchant_id(&merchant) {
        Ok(merchant) => merchant,
        Err(rejection) => return rejection.into_response(),
    };
    let sent: AccountSent = match read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some((bank_code, number)) = sent.parse() else {
        return INVALID_ACCOUNT.answer(StatusCode::BAD_REQUEST);
    };
    match named.name(merchant.number(), &bank_code, &number).await {
        Ok(Named::Kept(account)) => Json(account).into_response(),
        Ok(Named::AlreadyDesignated(account)) => already_designated(account),
        Ok(Named::BeingDesignated) => BEING_DESIGNATED.answer(StatusCode::CONFLICT),
        Ok(Named::NotOpen) => NOT_OPEN.answer(StatusCode::CONFLICT),
        Ok(Named::AccountRefused(code)) => account_refused(code),
        Ok(Named::NotAnswered) => NOT_ANSWERED.answer(StatusCode::SERVICE_UNAVAILABLE),
        Ok(Named::NoMerchant) => NO_MERCHANT.answer(StatusCode::NOT_FOUND),
        Err(failure) => {
            database::noted(&failure);
            error!(
                merchant_id = merchant.as_str(),
                error = %failure,
                "The first payout account a merchant named could not be read or kept"
            );
            default_error(StatusCode::SERVICE_UNAVAILABLE, uri.path())
        }
    }
}
