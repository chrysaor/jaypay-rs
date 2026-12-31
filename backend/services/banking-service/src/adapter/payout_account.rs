use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    body,
    customer::may_act_for,
    error::{Refusal, default_error},
    instant,
    service_identity::{DirectPeer, ServiceProof, proof},
    staff::{Requester, requester},
};
use serde::{Deserialize, Serialize};

use super::{
    payout_designation::PgDesignations,
    web::{account_refusal_code, account_refused},
};
use crate::{
    NAME,
    application::{
        Bank, StoreFailed,
        payout_accounts::{FirstAccount, FirstDesignation, NotChanged, PayoutAccounts, Preview},
    },
    domain::{
        BusinessNumber, masked,
        payout_account::{Designation, Destination, Source},
    },
};

const PAYMENT_SERVICE: &str = "payment-service";
const LONGEST_NUMBER: usize = 18;

const ONLY_ITS_MERCHANT: Refusal = Refusal {
    error: "PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT",
    message: "Only the merchant itself changes its payout account, signed in on the customer site.",
};
const NOT_ALLOWED: Refusal = Refusal {
    error: "PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED",
    message: "This caller may not read or designate the payout account of a merchant.",
};
const NOT_A_MERCHANT: Refusal = Refusal {
    error: "INVALID_MEMBERSHIP_ID",
    message: "Name the merchant by its member number.",
};
const INVALID_ACCOUNT: Refusal = Refusal {
    error: "INVALID_PAYOUT_ACCOUNT",
    message: "Send bankCode as the three digits of a listed bank and bankAccountNumber as 1 to 64 characters with a digit in it.",
};
const INVALID_REVISION: Refusal = Refusal {
    error: "INVALID_EXPECTED_REVISION",
    message: "Send expectedRevision as the revision of the payout account this change replaces.",
};
const INVALID_HOLDER: Refusal = Refusal {
    error: "INVALID_BUSINESS_NUMBER",
    message: "Send holderBusinessNumber as the ten digits of a business registration number.",
};
const INVALID_SOURCE: Refusal = Refusal {
    error: "INVALID_DESIGNATION_SOURCE",
    message: "Send the source ADMISSION, SEED or MERCHANT.",
};
const NOT_DESIGNATED: Refusal = Refusal {
    error: "PAYOUT_ACCOUNT_NOT_DESIGNATED",
    message: "This merchant has no payout account, so nothing is paid to it and there is nothing to change.",
};
const OLD_SENDER_NOT_CLOSED: Refusal = Refusal {
    error: "OLD_PAYOUT_SENDER_NOT_CLOSED",
    message: "The sender of one payout for each payment is not closed yet, and no payout account is designated or changed before it is. Nothing changed. Send the same request again after the closure.",
};
const HOLIDAYS_NOT_LISTED: Refusal = Refusal {
    error: "BANK_HOLIDAYS_NOT_LISTED",
    message: "The bank holidays this change has to wait for are not listed in this release, so nothing changed.",
};
const NOT_CONFIRMED: Refusal = Refusal {
    error: "BANK_ACCOUNT_NOT_CONFIRMED",
    message: "The bank account could not be checked, so nothing changed. Send the same request again.",
};
const REGISTRATION_NOT_FOUND: Refusal = Refusal {
    error: "REGISTERED_ACCOUNT_NOT_FOUND",
    message: "This merchant has no registered account with that number.",
};
const BANK_NAME_NOT_LISTED: Refusal = Refusal {
    error: "BANK_NAME_NOT_LISTED",
    message: "The bank name of the registered account names no bank of the list for sure, so nothing was designated.",
};
const CHANGED: &str = "PAYOUT_ACCOUNT_CHANGED";
const CHANGED_MESSAGE: &str = "The payout account is not the one this request saw, so nothing changed. Read it again and send expectedRevision with its revision.";

pub type Accounts<B> = PayoutAccounts<PgDesignations, B>;
type Shared<B> = State<Arc<Accounts<B>>>;

pub fn routes<B: Bank + 'static>(accounts: Arc<Accounts<B>>) -> Router {
    Router::new()
        .route(
            "/banking/payout-accounts/{merchantId}",
            get(current::<B>).put(replace::<B>),
        )
        .route(
            "/banking/payout-accounts/{merchantId}/designation",
            post(designate_first::<B>),
        )
        .route(
            "/banking/payout-accounts/{merchantId}/designation/preview",
            post(preview::<B>),
        )
        .with_state(accounts)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    merchant_id: String,
    account_id: String,
    revision: i64,
    bank_code: &'static str,
    bank_name: &'static str,
    bank_account_number: String,
    source: &'static str,
    designated_at: String,
    eligible_at: String,
}

impl From<&Designation> for View {
    fn from(designation: &Designation) -> Self {
        let bank = designation.destination.bank();
        Self {
            merchant_id: designation.merchant_id.to_string(),
            account_id: designation.account_id.to_string(),
            revision: designation.revision,
            bank_code: bank.code(),
            bank_name: bank.name(),
            bank_account_number: masked(designation.destination.account_number()),
            source: designation.source.name(),
            designated_at: instant::text(designation.designated_at),
            eligible_at: instant::text(designation.eligible_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Changed {
    error: &'static str,
    message: &'static str,
    payout_account: View,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplacementSent {
    #[serde(default)]
    bank_code: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    expected_revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesignationSent {
    #[serde(default)]
    account_registration: Option<String>,
    #[serde(default)]
    bank_code: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    holder_business_number: Option<String>,
    #[serde(default)]
    source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewSent {
    #[serde(default)]
    holder_business_number: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Previewed {
    merchant_id: String,
    outcome: &'static str,
    account_registration: Option<String>,
}

fn previewed(merchant_id: i64, preview: &Preview) -> Previewed {
    let (outcome, registration) = match preview {
        Preview::Ready { registration } => ("READY", Some(registration.to_string())),
        Preview::Designated => ("DESIGNATED", None),
        Preview::NoFundingAccount => ("NO_FUNDING_ACCOUNT", None),
        Preview::Refused(why) => (code_of(why), None),
    };
    Previewed {
        merchant_id: merchant_id.to_string(),
        outcome,
        account_registration: registration,
    }
}

fn code_of(why: &NotChanged) -> &'static str {
    match why {
        NotChanged::ChangedMeanwhile(_) => CHANGED,
        NotChanged::NotDesignated => NOT_DESIGNATED.error,
        NotChanged::OldPayoutSenderOpen => OLD_SENDER_NOT_CLOSED.error,
        NotChanged::AccountRefused(refusal) => account_refusal_code(*refusal),
        NotChanged::AccountNotConfirmed => NOT_CONFIRMED.error,
        NotChanged::RegistrationNotFound => REGISTRATION_NOT_FOUND.error,
        NotChanged::BankNameNotListed => BANK_NAME_NOT_LISTED.error,
        NotChanged::HolidaysNotListed { .. } => HOLIDAYS_NOT_LISTED.error,
        NotChanged::StoreFailed => "STORE_FAILED",
    }
}

fn positive_number(value: &str) -> Option<i64> {
    (value.len() <= LONGEST_NUMBER)
        .then(|| value.parse::<i64>().ok())
        .flatten()
        .filter(|number| *number > 0 && number.to_string() == value)
}

fn destination(bank_code: Option<String>, number: Option<String>) -> Option<Destination> {
    Destination::named(&bank_code?, &number?)
}

fn first_account(
    registration: Option<String>,
    bank_code: Option<String>,
    number: Option<String>,
) -> Option<FirstAccount> {
    match (registration, bank_code, number) {
        (Some(registration), None, None) => {
            positive_number(&registration).map(FirstAccount::Registered)
        }
        (None, bank_code, number) => destination(bank_code, number).map(FirstAccount::Named),
        _ => None,
    }
}

fn is_payment_service(peer: Option<&Extension<DirectPeer>>) -> bool {
    peer.is_some_and(|Extension(peer)| peer.matches(NAME, PAYMENT_SERVICE))
}

fn may_read(
    headers: &HeaderMap,
    peer: Option<&Extension<DirectPeer>>,
    merchant: &str,
) -> Result<(), Box<Response>> {
    match requester(headers) {
        Requester::CustomerSite => may_act_for(headers, Some(merchant))
            .map_err(|refused| Box::new(refused.into_response())),
        Requester::AdminConsole => Ok(()),
        Requester::Network if is_payment_service(peer) => Ok(()),
        Requester::Network => Err(Box::new(NOT_ALLOWED.answer(StatusCode::FORBIDDEN))),
    }
}

fn may_replace(headers: &HeaderMap, merchant: &str) -> Result<(), Box<Response>> {
    let signed_in_there = requester(headers) == Requester::CustomerSite
        && !headers.contains_key(jaypay_common::staff::STAFF_HEADER)
        && proof(headers) == ServiceProof::Proven;
    if !signed_in_there {
        return Err(Box::new(ONLY_ITS_MERCHANT.answer(StatusCode::FORBIDDEN)));
    }
    may_act_for(headers, Some(merchant)).map_err(|refused| Box::new(refused.into_response()))
}

fn answered(path: &str, outcome: Result<Designation, NotChanged>) -> Response {
    match outcome {
        Ok(designation) => Json(View::from(&designation)).into_response(),
        Err(NotChanged::ChangedMeanwhile(now)) => (
            StatusCode::CONFLICT,
            Json(Changed {
                error: CHANGED,
                message: CHANGED_MESSAGE,
                payout_account: View::from(&*now),
            }),
        )
            .into_response(),
        Err(NotChanged::NotDesignated) => NOT_DESIGNATED.answer(StatusCode::CONFLICT),
        Err(NotChanged::OldPayoutSenderOpen) => OLD_SENDER_NOT_CLOSED.answer(StatusCode::CONFLICT),
        Err(NotChanged::AccountRefused(refusal)) => account_refused(refusal),
        Err(NotChanged::AccountNotConfirmed) => {
            NOT_CONFIRMED.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(NotChanged::RegistrationNotFound) => {
            REGISTRATION_NOT_FOUND.answer(StatusCode::NOT_FOUND)
        }
        Err(NotChanged::BankNameNotListed) => BANK_NAME_NOT_LISTED.answer(StatusCode::CONFLICT),
        Err(NotChanged::HolidaysNotListed { year }) => {
            tracing::error!(
                year,
                "The bank holidays of {year} are not listed in this release, so no payout account changes until a release lists them"
            );
            HOLIDAYS_NOT_LISTED.answer(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(NotChanged::StoreFailed) => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}

async fn current<B: Bank + 'static>(
    State(accounts): Shared<B>,
    uri: Uri,
    peer: Option<Extension<DirectPeer>>,
    headers: HeaderMap,
    Path(merchant): Path<String>,
) -> Response {
    if let Err(refused) = may_read(&headers, peer.as_ref(), &merchant) {
        return *refused;
    }
    let Some(merchant_id) = positive_number(&merchant) else {
        return NOT_A_MERCHANT.answer(StatusCode::BAD_REQUEST);
    };
    match accounts.current(merchant_id).await {
        Ok(Some(designation)) => Json(View::from(&designation)).into_response(),
        Ok(None) => NOT_DESIGNATED.answer(StatusCode::NOT_FOUND),
        Err(StoreFailed) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn replace<B: Bank + 'static>(
    State(accounts): Shared<B>,
    uri: Uri,
    headers: HeaderMap,
    Path(merchant): Path<String>,
    sent: Bytes,
) -> Response {
    if let Err(refused) = may_replace(&headers, &merchant) {
        return *refused;
    }
    let Some(merchant_id) = positive_number(&merchant) else {
        return NOT_A_MERCHANT.answer(StatusCode::BAD_REQUEST);
    };
    let sent: ReplacementSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(destination) = destination(sent.bank_code, sent.bank_account_number) else {
        return INVALID_ACCOUNT.answer(StatusCode::BAD_REQUEST);
    };
    let Some(seen) = sent.expected_revision.filter(|revision| *revision > 0) else {
        return INVALID_REVISION.answer(StatusCode::BAD_REQUEST);
    };
    answered(
        uri.path(),
        accounts.replace(merchant_id, destination, seen).await,
    )
}

async fn designate_first<B: Bank + 'static>(
    State(accounts): Shared<B>,
    uri: Uri,
    peer: Option<Extension<DirectPeer>>,
    headers: HeaderMap,
    Path(merchant): Path<String>,
    sent: Bytes,
) -> Response {
    if !is_payment_service(peer.as_ref()) {
        return NOT_ALLOWED.answer(StatusCode::FORBIDDEN);
    }
    let Some(merchant_id) = positive_number(&merchant) else {
        return NOT_A_MERCHANT.answer(StatusCode::BAD_REQUEST);
    };
    let sent: DesignationSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(account) = first_account(
        sent.account_registration,
        sent.bank_code,
        sent.bank_account_number,
    ) else {
        return INVALID_ACCOUNT.answer(StatusCode::BAD_REQUEST);
    };
    let Some(holder) = sent
        .holder_business_number
        .as_deref()
        .and_then(BusinessNumber::parse)
    else {
        return INVALID_HOLDER.answer(StatusCode::BAD_REQUEST);
    };
    let Some(source) = sent.source.as_deref().and_then(Source::parse) else {
        return INVALID_SOURCE.answer(StatusCode::BAD_REQUEST);
    };
    answered(
        uri.path(),
        accounts
            .designate_first(FirstDesignation {
                merchant_id,
                account,
                holder,
                source,
                actor: match source {
                    Source::Merchant => merchant_id.to_string(),
                    Source::Admission | Source::Seed => PAYMENT_SERVICE.to_owned(),
                },
            })
            .await,
    )
}

async fn preview<B: Bank + 'static>(
    State(accounts): Shared<B>,
    uri: Uri,
    peer: Option<Extension<DirectPeer>>,
    headers: HeaderMap,
    Path(merchant): Path<String>,
    sent: Bytes,
) -> Response {
    if !is_payment_service(peer.as_ref()) {
        return NOT_ALLOWED.answer(StatusCode::FORBIDDEN);
    }
    let Some(merchant_id) = positive_number(&merchant) else {
        return NOT_A_MERCHANT.answer(StatusCode::BAD_REQUEST);
    };
    let sent: PreviewSent = match body::read(&headers, &sent) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(holder) = sent
        .holder_business_number
        .as_deref()
        .and_then(BusinessNumber::parse)
    else {
        return INVALID_HOLDER.answer(StatusCode::BAD_REQUEST);
    };
    match accounts.preview(merchant_id, &holder).await {
        Ok(preview) => Json(previewed(merchant_id, &preview)).into_response(),
        Err(StoreFailed) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}
