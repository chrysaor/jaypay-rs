use std::{future::pending, panic::resume_unwind, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    body::{self, BodyRefused, Sent, Whole},
    customer::may_act_for,
    error::{JsonBody, default_error},
    instant, java,
    paging::{KeyPage, Page},
    service_identity,
    staff::{self, ReasonSent, Requester},
};
use serde::{Deserialize, Serialize};
use tracing::Instrument;

use crate::{
    adapter::{
        membership::MembershipService, persistence::PgBanking, remittance::RemittanceService,
        statements::PgStatements,
    },
    application::{
        ActFailed, Admission, Bank, BankingService, Inquired, OldTransfers, Recharge,
        RegisterFailed, StatementReconciliation, Statements, StoreFailed, TransferFailed,
    },
    domain::{
        AccountChange, AccountCheck, AccountOfNow, AccountRefusal, BalanceOfADay, BankDecision,
        BankTransfer, BusinessNumber, ChangedBy, ClosedBy, CompanyAccount, Difference,
        DifferenceAction, DifferenceChange, IssuesInForce, LinesInForce, ListedIssue,
        OLD_PAYOUT_REQUEST_PREFIX, OldSenderClosure, OpenDisagreement, RecordedTransfer,
        RegisteredBankAccount, Registration, RevisionChanges, Settlement, StaffReason,
        StatementInForce, StatementLine, StatementRevision, StatementRun, TransferStatus,
        day_named, day_text, masked, revision_changes, well_formed_request_id,
    },
};

pub use jaypay_common::bank_ids::LONGEST_RECHARGE_REQUEST_ID;

pub type Banking<B> = BankingService<PgBanking, B, MembershipService, RemittanceService>;

type Service<B> = State<Arc<Banking<B>>>;

pub fn routes<B: Bank + 'static>(banking: Arc<Banking<B>>) -> Router {
    transfer_routes::<B, false>(banking)
}

pub fn remittance_router<B: Bank + 'static>(banking: Arc<Banking<B>>) -> Router {
    transfer_routes::<B, true>(banking)
}

fn transfer_routes<B: Bank + 'static, const RESTRICTED: bool>(banking: Arc<Banking<B>>) -> Router {
    Router::new()
        .route("/banking/account/{membershipId}", get(account::<B>))
        .route(
            "/banking/account/{membershipId}/changes",
            get(account_changes::<B>),
        )
        .route("/banking/account/register", post(register::<B>))
        .route("/banking/info", post(info::<B>))
        .route(
            "/banking/firmbanking/request",
            post(firm_banking::<B, RESTRICTED>),
        )
        .route("/banking/firmbanking/void", post(void::<B>))
        .route(
            "/banking/firmbanking/close-as-not-paid",
            post(close_as_not_paid::<B>),
        )
        .route("/banking/firmbanking/inquire", post(inquire::<B>))
        .route(
            "/banking/old-payout-sender/transfers",
            get(old_transfers::<B>),
        )
        .route(
            "/banking/old-payout-sender/closure",
            get(old_sender_closure::<B>).post(close_the_old_sender::<B>),
        )
        .route("/banking/firmbanking/recharge", post(charge::<B>))
        .route(
            "/banking/firmbanking/recharge/rollback",
            post(roll_back::<B>),
        )
        .with_state(banking)
}

async fn outliving_its_caller<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> T {
    match jaypay_common::database::on_a_task_of_its_own(work.in_current_span()).await {
        Ok(done) => done,
        Err(stopped) => match stopped.try_into_panic() {
            Ok(panic) => resume_unwind(panic),
            Err(_) => pending().await,
        },
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Rejection {
    error: &'static str,
    message: String,
}

impl Rejection {
    fn new(error: &'static str, message: impl Into<String>) -> Self {
        Self {
            error,
            message: message.into(),
        }
    }

    fn answer(self, status: StatusCode) -> Response {
        (status, Json(self)).into_response()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse<'a> {
    registered_bank_account_id: String,
    membership_id: Option<&'a str>,
    bank_name: Option<&'a str>,
    bank_account_number: Option<&'a str>,
    linked_status_is_valid: bool,
    aggregate_identifier: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    change_id: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangedMeanwhile<'a> {
    error: &'static str,
    message: &'static str,
    change_id: Option<i64>,
    account: Option<AccountResponse<'a>>,
}

impl<'a> From<&'a AccountOfNow> for ChangedMeanwhile<'a> {
    fn from(now: &'a AccountOfNow) -> Self {
        Self {
            error: "BANK_ACCOUNT_CHANGED",
            message: "The bank account of the member is not the one this request saw, so nothing was registered. \
                      Read the account again and send expectedChangeId with its changeId.",
            change_id: now.change_id,
            account: now.account.as_ref().map(AccountResponse::from),
        }
    }
}

impl<'a> From<&'a RegisteredBankAccount> for AccountResponse<'a> {
    fn from(account: &'a RegisteredBankAccount) -> Self {
        Self {
            registered_bank_account_id: account.registered_bank_account_id.to_string(),
            membership_id: account.membership_id.as_deref(),
            bank_name: account.bank_name.as_deref(),
            bank_account_number: account.bank_account_number.as_deref(),
            linked_status_is_valid: account.linked_status_is_valid,
            aggregate_identifier: account.aggregate_identifier.as_deref(),
            change_id: account.change_id,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InfoResponse {
    bank_name: String,
    bank_account_number: String,
    valid: bool,
    refusal_code: Option<&'static str>,
    holder_confirmed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferDetail<'a> {
    request_id: &'a str,
    from_bank_name: Option<&'a str>,
    from_bank_account_number: Option<&'a str>,
    to_bank_name: Option<&'a str>,
    to_bank_account_number: Option<&'a str>,
    money_amount: i64,
    transfer_status: &'static str,
    #[serde(flatten)]
    answer: BankAnswerDetail<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BankAnswerDetail<'a> {
    bank_decision: Option<&'static str>,
    money_moved: Option<bool>,
    refusal_code: Option<&'static str>,
    refusal_message: Option<&'a str>,
}

impl<'a> From<Option<&'a Settlement>> for BankAnswerDetail<'a> {
    fn from(settlement: Option<&'a Settlement>) -> Self {
        let refusal = settlement.and_then(Settlement::refusal);
        Self {
            bank_decision: settlement
                .and_then(|settlement| settlement.decision.as_ref())
                .map(BankDecision::name),
            money_moved: settlement.and_then(Settlement::moved_money),
            refusal_code: refusal.map(|refusal| refusal.code.name()),
            refusal_message: refusal.map(|refusal| refusal.message.as_str()),
        }
    }
}

impl<'a> From<&'a RecordedTransfer> for TransferDetail<'a> {
    fn from(recorded: &'a RecordedTransfer) -> Self {
        let transfer = &recorded.transfer;
        let status = match recorded.status() {
            TransferStatus::Cancelled => TransferStatus::Failed,
            TransferStatus::RefusedButMoved => TransferStatus::Succeeded,
            status => status,
        };
        Self {
            request_id: &transfer.request_id,
            from_bank_name: transfer.from_bank_name.as_deref(),
            from_bank_account_number: transfer.from_bank_account_number.as_deref(),
            to_bank_name: transfer.to_bank_name.as_deref(),
            to_bank_account_number: transfer.to_bank_account_number.as_deref(),
            money_amount: transfer.amount,
            transfer_status: status.name(),
            answer: BankAnswerDetail::from(Some(&recorded.settlement)),
        }
    }
}

async fn account<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    Path(membership_id): Path<String>,
) -> Response {
    if let Err(refused) = may_act_for(&headers, Some(&membership_id)) {
        return refused.into_response();
    }
    match banking.account_of(&membership_id).await {
        Ok(Some(account)) => Json(AccountResponse::from(&account)).into_response(),
        Ok(None) => Rejection::new(
            "BANK_ACCOUNT_NOT_FOUND",
            format!("No bank account is registered for the member {membership_id}."),
        )
        .answer(StatusCode::NOT_FOUND),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationSent {
    #[serde(default)]
    membership_id: Option<String>,
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    expected_change_id: Option<i64>,
    #[serde(flatten)]
    reason: ReasonSent,
}

fn registration(
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(Registration, ReasonSent), BodyRefused> {
    let sent: RegistrationSent = body::read(headers, body)?;
    Ok((
        Registration {
            membership_id: sent.membership_id,
            bank_name: sent.bank_name,
            bank_account_number: sent.bank_account_number,
            seen_change: sent.expected_change_id,
        },
        sent.reason,
    ))
}

const LONGEST_MEMBER_NUMBER: usize = 18;

fn checked(registration: Registration) -> Result<Registration, Rejection> {
    let membership_id = registration
        .membership_id
        .filter(|id| {
            (1..=LONGEST_MEMBER_NUMBER).contains(&id.len())
                && id.bytes().all(|byte| byte.is_ascii_digit())
        })
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_MEMBERSHIP_ID",
                "Send the membershipId as a member number.",
            )
        })?;
    let bank_name = present(registration.bank_name, "member's")?;
    let bank_account_number = present(registration.bank_account_number, "member's")?;
    Ok(Registration {
        membership_id: Some(membership_id),
        bank_name: Some(bank_name.trim().to_owned()),
        bank_account_number: Some(bank_account_number.trim().to_owned()),
        seen_change: registration.seen_change,
    })
}

fn changed_by(sent: ReasonSent, headers: &HeaderMap) -> Result<ChangedBy, Box<Response>> {
    match staff::requester(headers) {
        Requester::CustomerSite => Ok(ChangedBy::Member),
        Requester::Network => staff::service_named(headers)
            .map(|service| ChangedBy::inside(service, service_identity::proof(headers).as_str()))
            .ok_or_else(|| Box::new(staff::SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN))),
        Requester::AdminConsole => {
            let reason = staff::staff_reason(sent, headers)?;
            Ok(ChangedBy::Staff(StaffReason {
                code: reason.code.to_owned(),
                note: reason.note,
                reference: reason.reference,
                staff: reason.staff,
            }))
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountView<'a> {
    registered_bank_account_id: String,
    bank_name: Option<&'a str>,
    bank_account_number: Option<String>,
    linked_status_is_valid: bool,
}

impl<'a> From<&'a RegisteredBankAccount> for AccountView<'a> {
    fn from(account: &'a RegisteredBankAccount) -> Self {
        Self {
            registered_bank_account_id: account.registered_bank_account_id.to_string(),
            bank_name: account.bank_name.as_deref(),
            bank_account_number: account.bank_account_number.as_deref().map(masked),
            linked_status_is_valid: account.linked_status_is_valid,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeView<'a> {
    change_id: i64,
    account_before: Option<AccountView<'a>>,
    account_after: AccountView<'a>,
    changed_by: &'a str,
    staff: Option<&'a str>,
    reason_code: Option<&'a str>,
    reason: Option<&'a str>,
    reference: Option<&'a str>,
    service: Option<&'a str>,
    service_proof: Option<&'a str>,
    changed_at: String,
}

impl<'a> ChangeView<'a> {
    fn of(change: &'a AccountChange, names_staff: bool) -> Self {
        Self {
            change_id: change.id,
            account_before: change.before.as_ref().map(AccountView::from),
            account_after: AccountView::from(&change.after),
            changed_by: &change.changed_by,
            staff: change.staff.as_deref().filter(|_| names_staff),
            reason_code: change.reason_code.as_deref(),
            reason: change.reason.as_deref(),
            reference: change.reference.as_deref(),
            service: change.service.as_deref(),
            service_proof: change.service_proof.as_deref(),
            changed_at: instant::text(change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeList<'a> {
    changes: Vec<ChangeView<'a>>,
    next_before: Option<i64>,
}

async fn account_changes<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    Path(membership_id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if let Err(refused) = may_act_for(&headers, Some(&membership_id)) {
        return refused.into_response();
    }
    let page = match Page::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let names_staff = staff::names_staff(&headers);
    match banking
        .account_changes(&membership_id, page.before, page.one_more())
        .await
    {
        Ok(found) => {
            let listed = page.cut(found, |change| change.id);
            Json(ChangeList {
                changes: listed
                    .items
                    .iter()
                    .map(|change| ChangeView::of(change, names_staff))
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn register<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let (registration, reason) = match registration(&headers, &body) {
        Ok(read) => read,
        Err(refused) => return refused.answer(path),
    };
    if let Err(refused) = may_act_for(&headers, registration.membership_id.as_deref()) {
        return refused.into_response();
    }
    let by = match changed_by(reason, &headers) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    let registration = match checked(registration) {
        Ok(registration) => registration,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let member = registration.membership_id.clone().unwrap_or_default();
    match banking.register(&registration, &by).await {
        Ok(account) => Json(AccountResponse::from(&account)).into_response(),
        Err(RegisterFailed::NoMember) => Rejection::new(
            "MEMBERSHIP_NOT_FOUND",
            format!("No membership has the id {member}."),
        )
        .answer(StatusCode::NOT_FOUND),
        Err(RegisterFailed::AccountRefused(refusal)) => {
            refused_account(refusal).answer(StatusCode::BAD_REQUEST)
        }
        Err(RegisterFailed::AccountNotConfirmed) => account_not_confirmed(),
        Err(RegisterFailed::MembershipNotConfirmed) => Rejection::new(
            "MEMBERSHIP_NOT_CONFIRMED",
            "The member could not be checked, so nothing was registered. Send the same request again.",
        )
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(RegisterFailed::StoreFailed) => store_failed(path),
        Err(RegisterFailed::ChangedMeanwhile(now)) => {
            (StatusCode::CONFLICT, Json(ChangedMeanwhile::from(&*now))).into_response()
        }
        Err(RegisterFailed::MemberNotValidYet) => Rejection::new(
            "MEMBER_NOT_VALID_YET",
            "The bank account is registered, and the member is not valid yet. Send the same request again.",
        )
        .answer(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn info<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let InfoSent {
        bank_name,
        bank_account_number,
        holder_business_number,
    } = match body::read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(path),
    };
    let account = present(bank_name, "checked")
        .and_then(|name| Ok((name, present(bank_account_number, "checked")?)));
    let (bank_name, bank_account_number) = match account {
        Ok(account) => account,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let holder = match holder_business_number
        .map(|number| BusinessNumber::parse(&number).ok_or(()))
        .transpose()
    {
        Ok(holder) => holder,
        Err(()) => {
            return Rejection::new(
                "INVALID_BUSINESS_NUMBER",
                "Send holderBusinessNumber as the ten digits of a business registration number.",
            )
            .answer(StatusCode::BAD_REQUEST);
        }
    };
    let refusal = match banking.check_account(&bank_name, &bank_account_number, holder.as_ref()) {
        AccountCheck::Confirmed => None,
        AccountCheck::Refused(refusal) => Some(refusal),
        AccountCheck::NoAnswer => return account_not_confirmed(),
    };
    Json(InfoResponse {
        bank_name,
        bank_account_number,
        valid: refusal.is_none(),
        refusal_code: refusal.map(AccountRefusal::name),
        holder_confirmed: refusal.is_none() && holder.is_some(),
    })
    .into_response()
}

pub(super) fn account_refusal_code(refusal: AccountRefusal) -> &'static str {
    refused_account(refusal).error
}

pub(super) fn account_refused(refusal: AccountRefusal) -> Response {
    refused_account(refusal).answer(StatusCode::BAD_REQUEST)
}

fn refused_account(refusal: AccountRefusal) -> Rejection {
    match refusal {
        AccountRefusal::CompanyAccount => company_account("member's"),
        AccountRefusal::NoSuchAccount => Rejection::new(
            "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
            "The bank knows no account with this bank name and account number, so nothing was registered.",
        ),
        AccountRefusal::AccountSuspended => Rejection::new(
            "BANK_ACCOUNT_SUSPENDED",
            "The bank has suspended this account, so nothing was registered.",
        ),
        AccountRefusal::HolderMismatch => Rejection::new(
            "BANK_ACCOUNT_HOLDER_MISMATCH",
            "The bank says that someone else holds this account, so nothing was registered.",
        ),
    }
}

fn account_not_confirmed() -> Response {
    Rejection::new(
        "BANK_ACCOUNT_NOT_CONFIRMED",
        "The bank account could not be checked, so nothing changed. Send the same request again.",
    )
    .answer(StatusCode::SERVICE_UNAVAILABLE)
}

fn company_account(side: &str) -> Rejection {
    Rejection::new(
        "INVALID_BANK_ACCOUNT",
        format!("The {side} account cannot be the company account of JayPay."),
    )
}

fn invalid_request() -> Response {
    Rejection::new(
        "INVALID_REQUEST",
        "Send a JSON body with requestId, both bank accounts and moneyAmount.",
    )
    .answer(StatusCode::BAD_REQUEST)
}

fn invalid_amount() -> Rejection {
    Rejection::new(
        "INVALID_AMOUNT",
        format!(
            "Send a moneyAmount that is a whole number from 1 to {}.",
            crate::AMOUNT_MAX
        ),
    )
}

fn invalid_bank_account(side: &str) -> Rejection {
    Rejection::new(
        "INVALID_BANK_ACCOUNT",
        format!("Send the bank name and account number of the {side} account."),
    )
}

fn present(value: Option<String>, side: &str) -> Result<String, Rejection> {
    value
        .filter(|value| !java::is_blank(value))
        .ok_or_else(|| invalid_bank_account(side))
}

fn request_id(sent: Option<String>) -> Result<String, Rejection> {
    sent.filter(|request_id| well_formed_request_id(request_id))
        .ok_or_else(|| {
            Rejection::new(
                "INVALID_REQUEST_ID",
                "Send a requestId of 1 to 64 letters, digits, '-' or '_'.",
            )
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InfoSent {
    #[serde(default)]
    bank_name: Option<String>,
    #[serde(default)]
    bank_account_number: Option<String>,
    #[serde(default)]
    holder_business_number: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferRequest {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    to_bank_name: Option<String>,
    #[serde(default)]
    to_bank_account_number: Option<String>,
    #[serde(default)]
    money_amount: Option<Whole>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Named {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    staff: Sent<String>,
    #[serde(flatten)]
    reason: ReasonSent,
}

impl TransferRequest {
    fn check(self, company: &CompanyAccount) -> Result<BankTransfer, Rejection> {
        let request_id = request_id(self.request_id)?;
        let to_bank_name = present(self.to_bank_name, "receiving")?;
        let to_bank_account_number = present(self.to_bank_account_number, "receiving")?;
        let amount = self
            .money_amount
            .and_then(|amount| amount.up_to(crate::AMOUNT_MAX.unsigned_abs()))
            .and_then(|amount| i64::try_from(amount).ok())
            .ok_or_else(invalid_amount)?;
        Ok(company.send(
            &request_id,
            Some(to_bank_name),
            Some(to_bank_account_number),
            amount,
        ))
    }
}

async fn firm_banking<B: Bank + 'static, const RESTRICTED: bool>(
    peer: Option<axum::Extension<service_identity::DirectPeer>>,
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let admission = if RESTRICTED {
        if !peer.is_some_and(|peer| peer.matches(crate::NAME, "remittance-service")) {
            return StatusCode::FORBIDDEN.into_response();
        }
        Admission::ApprovedRemittance
    } else {
        Admission::Standard
    };
    let request: TransferRequest = match body::read(&headers, &body) {
        Ok(request) => request,
        Err(BodyRefused::Unreadable) => return invalid_request(),
        Err(refused) => return refused.answer(path),
    };
    let transfer = match request.check(banking.company()) {
        Ok(transfer) => transfer,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    match outliving_its_caller(async move { banking.transfer_with(&transfer, admission).await })
        .await
    {
        Ok(recorded) if recorded.is_final() => {
            Json(TransferDetail::from(&recorded)).into_response()
        }
        Ok(_) => Rejection::new(
            "TRANSFER_NOT_CONFIRMED",
            "The bank did not confirm the transfer. Send the same request again.",
        )
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        Err(failed) => transfer_failed(failed, "receiving", path),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoidDetail<'a> {
    request_id: &'a str,
    outcome: &'static str,
}

async fn void<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    voided(&banking, Voids::WithTheBank, &uri, &headers, &body).await
}

async fn close_as_not_paid<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    voided(&banking, Voids::ByAPerson, &uri, &headers, &body).await
}

#[derive(Clone, Copy)]
enum Voids {
    WithTheBank,
    ByAPerson,
}

fn closed_by(
    voids: Voids,
    sent: Sent<String>,
    reason: ReasonSent,
    headers: &HeaderMap,
) -> Result<ClosedBy, Box<Response>> {
    let Some(service) = staff::service_named(headers) else {
        return Err(Box::new(
            staff::SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        ));
    };
    let was_sent = sent.was_sent();
    let named = sent
        .read()
        .ok()
        .flatten()
        .map(|staff| staff.trim().to_owned())
        .filter(|staff| !staff.is_empty() && staff.chars().count() <= staff::LONGEST_STAFF);
    let staff = match (named, voids) {
        (None, Voids::WithTheBank) if !was_sent => None,
        (None, _) => {
            return Err(Box::new(
                staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN),
            ));
        }
        (Some(named), _) => {
            let reason = staff::reason_of(reason, Some(&named))?;
            Some(StaffReason {
                code: reason.code.to_owned(),
                note: reason.note,
                reference: reason.reference,
                staff: reason.staff,
            })
        }
    };
    Ok(ClosedBy {
        service: service.to_owned(),
        proof: service_identity::proof(headers).as_str(),
        staff,
    })
}

async fn voided<B: Bank + 'static>(
    banking: &Banking<B>,
    voids: Voids,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let path = uri.path();
    let named: Named = match body::read(headers, body) {
        Ok(named) => named,
        Err(BodyRefused::Unreadable) => return invalid_request(),
        Err(refused) => return refused.answer(path),
    };
    let request_id = match request_id(named.request_id) {
        Ok(request_id) => request_id,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let by = match closed_by(voids, named.staff, named.reason, headers) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    let voiding = match voids {
        Voids::WithTheBank => banking.void(&request_id, &by).await,
        Voids::ByAPerson => banking.close_as_not_paid(&request_id, &by).await,
    };
    match voiding {
        Ok(voiding) => Json(VoidDetail {
            request_id: &request_id,
            outcome: voiding.name(),
        })
        .into_response(),
        Err(StoreFailed) => store_failed(path),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InquiryDetail<'a> {
    request_id: &'a str,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    money_amount: Option<i64>,
    #[serde(flatten)]
    answer: BankAnswerDetail<'a>,
}

impl<'a> InquiryDetail<'a> {
    fn of(request_id: &'a str, inquired: &'a Inquired, money_amount: Option<i64>) -> Self {
        Self {
            request_id,
            outcome: inquired.inquiry.name(),
            money_amount,
            answer: BankAnswerDetail::from(inquired.settlement.as_ref()),
        }
    }
}

const MOST_OLD_TRANSFERS_ASKED: usize = 100;

fn old_transfers_asked(pairs: Vec<(String, String)>) -> Option<Vec<String>> {
    let asked: Vec<String> = pairs
        .into_iter()
        .map(|(name, value)| (name == "requestId").then_some(value))
        .collect::<Option<_>>()?;
    let all_of_the_old_sender = asked.iter().all(|request_id| {
        well_formed_request_id(request_id) && request_id.starts_with(OLD_PAYOUT_REQUEST_PREFIX)
    });
    ((1..=MOST_OLD_TRANSFERS_ASKED).contains(&asked.len()) && all_of_the_old_sender)
        .then_some(asked)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OldTransferRead<'a> {
    request_id: &'a str,
    kept: Option<&'static str>,
    bank: Option<&'static str>,
    proved: &'static str,
}

#[derive(Serialize)]
struct OldTransfersRead<'a> {
    closed: bool,
    transfers: Vec<OldTransferRead<'a>>,
}

impl<'a> OldTransfersRead<'a> {
    fn of(read: &'a OldTransfers) -> Self {
        Self {
            closed: read.closed,
            transfers: read
                .transfers
                .iter()
                .map(|transfer| OldTransferRead {
                    request_id: &transfer.request_id,
                    kept: transfer.kept.map(TransferStatus::name),
                    bank: transfer.bank.as_ref().map(|bank| bank.name()),
                    proved: transfer.proved.name(),
                })
                .collect(),
        }
    }
}

async fn old_transfers<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if staff::requester(&headers) == Requester::CustomerSite {
        return Rejection::new(
            "OLD_TRANSFERS_NOT_FOR_A_MEMBER",
            "Only the staff and the services read what the transfers of the old payout sender prove.",
        )
        .answer(StatusCode::FORBIDDEN);
    }
    let Some(asked) = old_transfers_asked(pairs) else {
        return Rejection::new(
            "INVALID_OLD_TRANSFERS_ASKED",
            "Send 1 to 100 requestId, each the request id of a payout of the old sender.",
        )
        .answer(StatusCode::BAD_REQUEST);
    };
    match banking.old_transfers(&asked).await {
        Ok(read) => Json(OldTransfersRead::of(&read)).into_response(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

const PAYMENT_SERVICE: &str = "payment-service";

type Peer = Option<axum::Extension<service_identity::DirectPeer>>;

fn is_payment_service(peer: &Peer) -> bool {
    peer.as_ref()
        .is_some_and(|peer| peer.matches(crate::NAME, PAYMENT_SERVICE))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OldSenderClosing {
    run_id: String,
    staff: String,
    reason_code: String,
    reason: String,
    #[serde(default)]
    reference: Option<String>,
}

impl OldSenderClosing {
    fn by(self) -> Option<StaffReason> {
        let trimmed = |text: &str, longest: usize| {
            let text = text.trim();
            (!text.is_empty() && text.chars().count() <= longest).then(|| text.to_owned())
        };
        uuid::Uuid::parse_str(&self.run_id)
            .ok()
            .filter(|run| !run.is_nil() && run.to_string() == self.run_id)?;
        let reference = match self.reference.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(reference) => Some(trimmed(reference, staff::LONGEST_REFERENCE)?),
        };
        Some(StaffReason {
            code: trimmed(&self.reason_code, 64)?,
            note: trimmed(&self.reason, staff::LONGEST_REASON)?,
            reference,
            staff: trimmed(&self.staff, staff::LONGEST_STAFF)?,
        })
    }
}

fn old_sender_closure_shown(closure: &OldSenderClosure) -> serde_json::Value {
    serde_json::json!({
        "closedAt": instant::text(closure.closed_at), "staff": closure.staff,
        "reasonCode": closure.reason_code, "reference": closure.reference,
        "service": closure.service,
    })
}

async fn close_the_old_sender<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_payment_service(&peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let closing: OldSenderClosing = match body::read(&headers, &body) {
        Ok(closing) => closing,
        Err(refused) => return refused.answer(uri.path()),
    };
    let Some(by) = closing.by() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match banking.close_the_old_sender(&by, PAYMENT_SERVICE).await {
        Ok(kept) => {
            let mut shown = old_sender_closure_shown(&kept);
            shown["decision"] = "CLOSED".into();
            Json(shown).into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn old_sender_closure<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    peer: Peer,
) -> Response {
    if !is_payment_service(&peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match banking.closure_of_the_old_sender().await {
        Ok(None) => Json(serde_json::json!({"closed": false})).into_response(),
        Ok(Some(kept)) => {
            let mut shown = old_sender_closure_shown(&kept);
            shown["closed"] = true.into();
            shown["refused"] = kept.refused.into();
            shown["lastRefusedAt"] = kept.last_refused_at.map(instant::text).into();
            shown["lastRefusedRequestId"] = kept.last_refused_request_id.clone().into();
            Json(shown).into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn inquire<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let named: Named = match body::read(&headers, &body) {
        Ok(named) => named,
        Err(BodyRefused::Unreadable) => return invalid_request(),
        Err(refused) => return refused.answer(path),
    };
    let request_id = match request_id(named.request_id) {
        Ok(request_id) => request_id,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let inquired = outliving_its_caller({
        let request_id = request_id.clone();
        async move {
            let inquired = banking.inquire(&request_id).await?;
            let amount = banking.amount_of(&request_id).await?;
            Ok((inquired, amount))
        }
    })
    .await;
    match inquired {
        Ok((inquired, amount)) => {
            Json(InquiryDetail::of(&request_id, &inquired, amount)).into_response()
        }
        Err(StoreFailed) => store_failed(path),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RechargeRequest {
    recharge_request_id: String,
    from_bank_name: String,
    from_bank_account_number: String,
    money_amount: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChargeResponse<'a> {
    recharge_request_id: &'a str,
    to_bank_name: Option<&'a str>,
    to_bank_account_number: Option<&'a str>,
    money_amount: i64,
    status: u8,
    #[serde(flatten)]
    answer: BankAnswerDetail<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackRequest {
    recharge_request_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RollbackResponse<'a> {
    recharge_request_id: &'a str,
    outcome: &'static str,
}

fn recharge_request_id(recharge_request_id: String) -> Result<String, Rejection> {
    if recharge_request_id.len() <= LONGEST_RECHARGE_REQUEST_ID
        && well_formed_request_id(&recharge_request_id)
    {
        Ok(recharge_request_id)
    } else {
        Err(Rejection::new(
            "INVALID_REQUEST_ID",
            format!(
                "Send a rechargeRequestId of 1 to {LONGEST_RECHARGE_REQUEST_ID} letters, digits, '-' or '_'."
            ),
        ))
    }
}

impl RechargeRequest {
    fn check(self) -> Result<Recharge, Rejection> {
        let recharge_request_id = recharge_request_id(self.recharge_request_id)?;
        let from_bank_name = present(Some(self.from_bank_name), "sending")?;
        let from_bank_account_number = present(Some(self.from_bank_account_number), "sending")?;
        if !(1..=crate::AMOUNT_MAX).contains(&self.money_amount) {
            return Err(invalid_amount());
        }
        Ok(Recharge {
            recharge_request_id,
            from_bank_name,
            from_bank_account_number,
            amount: self.money_amount,
        })
    }
}

async fn charge<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    JsonBody(request): JsonBody<RechargeRequest>,
) -> Response {
    let recharge = match request.check() {
        Ok(recharge) => recharge,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let recharge_request_id = recharge.recharge_request_id.clone();
    match outliving_its_caller(async move { banking.charge(&recharge).await }).await {
        Ok(charge) => Json(ChargeResponse {
            recharge_request_id: &recharge_request_id,
            to_bank_name: charge.transfer.to_bank_name.as_deref(),
            to_bank_account_number: charge.transfer.to_bank_account_number.as_deref(),
            money_amount: charge.transfer.amount,
            status: charge.status.code(),
            answer: BankAnswerDetail::from(Some(&charge.settlement)),
        })
        .into_response(),
        Err(failed) => transfer_failed(failed, "sending", uri.path()),
    }
}

async fn roll_back<B: Bank + 'static>(
    State(banking): Service<B>,
    uri: Uri,
    JsonBody(request): JsonBody<RollbackRequest>,
) -> Response {
    let recharge_request_id = match recharge_request_id(request.recharge_request_id) {
        Ok(recharge_request_id) => recharge_request_id,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let rolled_back = outliving_its_caller({
        let recharge_request_id = recharge_request_id.clone();
        async move { banking.roll_back(&recharge_request_id).await }
    })
    .await;
    match rolled_back {
        Ok(outcome) => Json(RollbackResponse {
            recharge_request_id: &recharge_request_id,
            outcome: outcome.name(),
        })
        .into_response(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

fn transfer_failed(failed: TransferFailed, side: &str, path: &str) -> Response {
    match failed {
        TransferFailed::CompanyAccountOnBothSides => {
            company_account(side).answer(StatusCode::BAD_REQUEST)
        }
        TransferFailed::RequestIdReused => Rejection::new(
            "REQUEST_ID_REUSED",
            "This requestId was already used for a different transfer.",
        )
        .answer(StatusCode::CONFLICT),
        TransferFailed::OldPayoutSenderClosed => Rejection::new(
            "OLD_PAYOUT_SENDER_CLOSED",
            "The sender of one payout for each payment is closed. Nothing was sent to the bank.",
        )
        .answer(StatusCode::FORBIDDEN),
        TransferFailed::StoreFailed => store_failed(path),
    }
}

fn store_failed(path: &str) -> Response {
    default_error(StatusCode::INTERNAL_SERVER_ERROR, path)
}

pub type Reconciliation<T> = StatementReconciliation<PgStatements, T>;

type Reconciler<T> = State<Arc<Reconciliation<T>>>;

pub fn statement_routes<T: Statements + 'static>(reconciliation: Arc<Reconciliation<T>>) -> Router {
    Router::new()
        .route(
            "/banking/statement-reconciliation/runs",
            get(statement_runs::<T>),
        )
        .route(
            "/banking/statement-reconciliation/balance",
            get(statement_balance::<T>),
        )
        .route(
            "/banking/statement-reconciliation/statements/{day}",
            get(statement_revisions::<T>),
        )
        .route(
            "/banking/statement-reconciliation/issues",
            get(statement_issues::<T>),
        )
        .route(
            "/banking/statement-reconciliation/statements/{day}/in-force",
            get(statement_in_force::<T>),
        )
        .route(
            "/banking/statement-reconciliation/statements/{day}/in-force/lines",
            get(lines_in_force::<T>),
        )
        .route(
            "/banking/statement-reconciliation/differences",
            get(statement_differences::<T>),
        )
        .route(
            "/banking/statement-reconciliation/differences/{differenceId}/changes",
            get(difference_changes::<T>),
        )
        .route(
            "/banking/statement-reconciliation/differences/{differenceId}/investigate",
            post(investigate::<T>),
        )
        .route(
            "/banking/statement-reconciliation/differences/{differenceId}/resolve",
            post(resolve::<T>),
        )
        .with_state(reconciliation)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunView {
    run_id: i64,
    day: String,
    outcome: &'static str,
    attempts: i32,
    matched: i32,
    differences: i32,
    first_tried_at: String,
    last_tried_at: String,
    reconciled_at: Option<String>,
    revision: Option<i32>,
    rechecks: i32,
    last_rechecked_at: Option<String>,
}

impl From<&StatementRun> for RunView {
    fn from(run: &StatementRun) -> Self {
        Self {
            run_id: run.id,
            day: day_text(run.day),
            outcome: run.outcome.name(),
            attempts: run.attempts,
            matched: run.matched,
            differences: run.differences,
            first_tried_at: instant::text(run.first_tried_at),
            last_tried_at: instant::text(run.last_tried_at),
            reconciled_at: run.reconciled_at.map(instant::text),
            revision: run.revision,
            rechecks: run.rechecks,
            last_rechecked_at: run.last_rechecked_at.map(instant::text),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunList {
    runs: Vec<RunView>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DifferenceView<'a> {
    difference_id: i64,
    request_id: &'a str,
    kind: &'static str,
    state: &'static str,
    day: String,
    our_status: Option<&'a str>,
    our_amount: Option<i64>,
    bank_amount: Option<i64>,
    bank_lines: i32,
    revision: i32,
    follows_difference_id: Option<i64>,
    found_at: String,
    resolution: Option<&'a str>,
    resolved_at: Option<String>,
}

impl<'a> From<&'a Difference> for DifferenceView<'a> {
    fn from(difference: &'a Difference) -> Self {
        Self {
            difference_id: difference.id,
            request_id: &difference.request_id,
            kind: difference.kind.name(),
            state: difference.state.name(),
            day: day_text(difference.day),
            our_status: difference.our_status.as_deref(),
            our_amount: difference.our_amount,
            bank_amount: difference.bank_amount,
            bank_lines: difference.bank_lines,
            revision: difference.revision,
            follows_difference_id: difference.follows,
            found_at: instant::text(difference.found_at),
            resolution: difference.resolution.as_deref(),
            resolved_at: difference.resolved_at.map(instant::text),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DifferenceList<'a> {
    differences: Vec<DifferenceView<'a>>,
    next_before: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DifferenceChangeView<'a> {
    change_id: i64,
    difference_id: i64,
    action: &'a str,
    state_before: Option<&'a str>,
    state_after: &'a str,
    changed_by: &'a str,
    staff: Option<&'a str>,
    reason_code: &'a str,
    reason: &'a str,
    reference: Option<&'a str>,
    service: Option<&'a str>,
    revision: Option<i32>,
    changed_at: String,
}

impl<'a> DifferenceChangeView<'a> {
    fn of(change: &'a DifferenceChange, names_staff: bool) -> Self {
        Self {
            change_id: change.id,
            difference_id: change.difference_id,
            action: &change.action,
            state_before: change.state_before.as_deref(),
            state_after: &change.state_after,
            changed_by: &change.changed_by,
            staff: change.staff.as_deref().filter(|_| names_staff),
            reason_code: &change.reason_code,
            reason: &change.reason,
            reference: change.reference.as_deref(),
            service: change.service.as_deref(),
            revision: change.revision,
            changed_at: instant::text(change.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DifferenceChangeList<'a> {
    changes: Vec<DifferenceChangeView<'a>>,
    next_before: Option<i64>,
}

const UNRESOLVED: &str = "unresolved";
const EVERY_STATE: &str = "all";

fn difference_not_found() -> Response {
    Rejection::new(
        "DIFFERENCE_NOT_FOUND",
        "No difference between the statement of the bank and the transfers has this id.",
    )
    .answer(StatusCode::NOT_FOUND)
}

fn difference_id(sent: &str) -> Option<i64> {
    sent.parse().ok().filter(|id| *id > 0)
}

async fn statement_runs<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match Page::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match reconciliation.runs(page.before, page.one_more()).await {
        Ok(found) => {
            let listed = page.cut(found, |run| run.id);
            Json(RunList {
                runs: listed.items.iter().map(RunView::from).collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BalanceView {
    state: &'static str,
    day: Option<String>,
    outcome: Option<&'static str>,
    revision: Option<i32>,
    cut_off: Option<String>,
    closing_balance: Option<i64>,
    statement_differences: Option<i64>,
    booked_after_the_cut_off: Option<i64>,
    before_the_first_statement: Option<i64>,
    moved_remittances: Option<i64>,
    moved_payouts: Option<i64>,
    moved_other: Option<i64>,
}

impl BalanceView {
    fn of(state: &'static str, day: Option<time::Date>) -> Self {
        Self {
            state,
            day: day.map(day_text),
            outcome: None,
            revision: None,
            cut_off: None,
            closing_balance: None,
            statement_differences: None,
            booked_after_the_cut_off: None,
            before_the_first_statement: None,
            moved_remittances: None,
            moved_payouts: None,
            moved_other: None,
        }
    }
}

impl From<BalanceOfADay> for BalanceView {
    fn from(balance: BalanceOfADay) -> Self {
        match balance {
            BalanceOfADay::NothingYet => Self::of("NOTHING_YET", None),
            BalanceOfADay::NotDueYet(day) => Self::of("NOT_DUE_YET", Some(day)),
            BalanceOfADay::NotReconciled(day, outcome) => Self {
                outcome: outcome.map(|outcome| outcome.name()),
                ..Self::of("NOT_RECONCILED", Some(day))
            },
            BalanceOfADay::Reconciled(day, balance) => Self {
                outcome: None,
                revision: Some(balance.revision),
                cut_off: Some(instant::text(balance.cut_off)),
                closing_balance: Some(balance.closing_balance),
                statement_differences: Some(balance.statement_differences),
                booked_after_the_cut_off: Some(balance.booked_after_the_cut_off),
                before_the_first_statement: Some(balance.before_the_first_statement),
                moved_remittances: Some(balance.moved_remittances),
                moved_payouts: Some(balance.moved_payouts),
                moved_other: Some(balance.moved_other),
                ..Self::of("RECONCILED", Some(day))
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineView<'a> {
    transaction_number: i64,
    request_id: &'a str,
    amount: i64,
    booked_at: String,
}

impl<'a> From<&'a StatementLine> for LineView<'a> {
    fn from(line: &'a StatementLine) -> Self {
        Self {
            transaction_number: line.transaction_number,
            request_id: &line.request_id,
            amount: line.amount,
            booked_at: instant::text(line.booked_at),
        }
    }
}

#[derive(Serialize)]
struct Moved {
    before: i64,
    after: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AmountChangeView {
    transaction_number: i64,
    request_id: String,
    before: i64,
    after: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionChangesView {
    opening_balance: Option<Moved>,
    closing_balance: Option<Moved>,
    lines_added: Vec<OwnedLineView>,
    lines_removed: Vec<OwnedLineView>,
    amounts_changed: Vec<AmountChangeView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnedLineView {
    transaction_number: i64,
    request_id: String,
    amount: i64,
    booked_at: String,
}

impl From<StatementLine> for OwnedLineView {
    fn from(line: StatementLine) -> Self {
        Self {
            transaction_number: line.transaction_number,
            request_id: line.request_id,
            amount: line.amount,
            booked_at: instant::text(line.booked_at),
        }
    }
}

impl From<RevisionChanges> for RevisionChangesView {
    fn from(changes: RevisionChanges) -> Self {
        let moved = |pair: Option<(i64, i64)>| pair.map(|(before, after)| Moved { before, after });
        Self {
            opening_balance: moved(changes.opening_balance),
            closing_balance: moved(changes.closing_balance),
            lines_added: changes
                .lines_added
                .into_iter()
                .map(OwnedLineView::from)
                .collect(),
            lines_removed: changes
                .lines_removed
                .into_iter()
                .map(OwnedLineView::from)
                .collect(),
            amounts_changed: changes
                .amounts_changed
                .into_iter()
                .map(|change| AmountChangeView {
                    transaction_number: change.transaction_number,
                    request_id: change.request_id,
                    before: change.before,
                    after: change.after,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionView<'a> {
    revision: i32,
    received_at: String,
    in_force: bool,
    opening_balance: i64,
    closing_balance: i64,
    lines: Vec<LineView<'a>>,
    changes: Option<RevisionChangesView>,
}

#[derive(Serialize)]
struct RevisionList<'a> {
    day: String,
    revisions: Vec<RevisionView<'a>>,
}

fn revision_views(revisions: &[StatementRevision]) -> Vec<RevisionView<'_>> {
    revisions
        .iter()
        .enumerate()
        .map(|(at, kept)| RevisionView {
            revision: kept.revision,
            received_at: instant::text(kept.received_at),
            in_force: kept.in_force,
            opening_balance: kept.statement.opening_balance,
            closing_balance: kept.statement.closing_balance,
            lines: kept.statement.lines.iter().map(LineView::from).collect(),
            changes: revisions
                .get(at + 1)
                .map(|previous| revision_changes(&previous.statement, &kept.statement).into()),
        })
        .collect()
}

async fn statement_revisions<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Path(sent): Path<String>,
) -> Response {
    let Some(day) = day_named(&sent) else {
        return invalid_day();
    };
    match reconciliation.revisions(day).await {
        Ok(revisions) if revisions.is_empty() => Rejection::new(
            "STATEMENT_NOT_FOUND",
            "No statement of the bank is kept for this day.",
        )
        .answer(StatusCode::NOT_FOUND),
        Ok(revisions) => Json(RevisionList {
            day: day_text(day),
            revisions: revision_views(&revisions),
        })
        .into_response(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

fn invalid_day() -> Response {
    Rejection::new("INVALID_DAY", "Send the day as YYYY-MM-DD.").answer(StatusCode::BAD_REQUEST)
}

fn sent_once<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut values = pairs.iter().filter(|(key, _)| key == name);
    match (values.next(), values.next()) {
        (Some((_, value)), None) => Some(value),
        _ => None,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IssueView {
    day: String,
    document: String,
    sequence: i32,
    digest: String,
    closing_balance: i64,
    listed_at: String,
}

impl From<ListedIssue> for IssueView {
    fn from(listed: ListedIssue) -> Self {
        let issue = listed.issue;
        Self {
            day: day_text(issue.day),
            document: issue.document,
            sequence: issue.sequence,
            digest: issue
                .digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            closing_balance: issue.closing_balance,
            listed_at: instant::text(listed.listed_at),
        }
    }
}

#[derive(Serialize)]
struct IssueList<'a> {
    account: &'a str,
    issues: Vec<IssueView>,
    disagreements: Vec<DisagreementView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DisagreementView {
    day: String,
    said_by: &'static str,
    kind: &'static str,
    first_seen_at: String,
}

impl From<OpenDisagreement> for DisagreementView {
    fn from(open: OpenDisagreement) -> Self {
        Self {
            day: day_text(open.day),
            said_by: open.said_by.name(),
            kind: open.kind.name(),
            first_seen_at: instant::text(open.first_seen_at),
        }
    }
}

async fn statement_issues<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let day = |name| sent_once(&pairs, name).and_then(day_named);
    let (Some(from), Some(to)) = (day("from"), day("to")) else {
        return Rejection::new(
            "INVALID_DAY",
            "Send from and to once each, as days, YYYY-MM-DD.",
        )
        .answer(StatusCode::BAD_REQUEST);
    };
    if from > to {
        return Rejection::new("INVALID_DAY", "Send a from that is not after to.")
            .answer(StatusCode::BAD_REQUEST);
    }
    match reconciliation.issues(from, to).await {
        Ok(IssuesInForce {
            issues,
            disagreements,
        }) => Json(IssueList {
            account: reconciliation.account(),
            issues: issues.into_iter().map(IssueView::from).collect(),
            disagreements: disagreements
                .into_iter()
                .map(DisagreementView::from)
                .collect(),
        })
        .into_response(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InForceView {
    account: String,
    day: String,
    revision: i32,
    document: String,
    sequence: i32,
    opening_balance: i64,
    closing_balance: i64,
    control_credits: String,
    control_debits: String,
    line_count: i64,
}

impl From<StatementInForce> for InForceView {
    fn from(statement: StatementInForce) -> Self {
        let controls = statement.controls;
        Self {
            account: controls.account,
            day: day_text(controls.day),
            revision: statement.revision,
            document: controls.document,
            sequence: controls.sequence,
            opening_balance: statement.opening_balance,
            closing_balance: statement.closing_balance,
            control_credits: controls.credits.to_string(),
            control_debits: controls.debits.to_string(),
            line_count: controls.line_count,
        }
    }
}

fn no_document_in_force() -> Response {
    Rejection::new(
        "STATEMENT_NOT_FOUND",
        "No statement with a document of the bank is in force for this day.",
    )
    .answer(StatusCode::NOT_FOUND)
}

async fn statement_in_force<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Path(sent): Path<String>,
) -> Response {
    let Some(day) = day_named(&sent) else {
        return invalid_day();
    };
    match reconciliation.in_force(day).await {
        Ok(Some(statement)) => Json(InForceView::from(statement)).into_response(),
        Ok(None) => no_document_in_force(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinePage<'a> {
    lines: Vec<LineView<'a>>,
    next_after: Option<String>,
}

async fn lines_in_force<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Path(sent): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let Some(day) = day_named(&sent) else {
        return invalid_day();
    };
    let Some(revision) = sent_once(&pairs, "revision")
        .and_then(|sent| sent.parse::<i32>().ok())
        .filter(|revision| *revision > 0)
    else {
        return Rejection::new(
            "INVALID_REVISION",
            "Send revision once, as the statement in force names it.",
        )
        .answer(StatusCode::BAD_REQUEST);
    };
    let page = match KeyPage::<i64>::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match reconciliation
        .lines_in_force(day, revision, page.after, page.one_more())
        .await
    {
        Ok(LinesInForce::Lines(lines)) => {
            let read = page.cut(lines, |line| line.transaction_number);
            Json(LinePage {
                lines: read.items.iter().map(LineView::from).collect(),
                next_after: read.next_after,
            })
            .into_response()
        }
        Ok(LinesInForce::Replaced) => Rejection::new(
            "STATEMENT_REPLACED",
            "Another revision of the statement is in force for this day. Read the statement in force again.",
        )
        .answer(StatusCode::CONFLICT),
        Ok(LinesInForce::NoStatement) => no_document_in_force(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn statement_balance<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let afters: Vec<&str> = pairs
        .iter()
        .filter(|(key, _)| key == "after")
        .map(|(_, value)| value.as_str())
        .collect();
    let after = match afters.as_slice() {
        [] => None,
        [sent] => match day_named(sent) {
            Some(day) => Some(day),
            None => {
                return Rejection::new("INVALID_DAY", "Send after as a day, YYYY-MM-DD.")
                    .answer(StatusCode::BAD_REQUEST);
            }
        },
        _ => {
            return Rejection::new("INVALID_DAY", "Send after once, as a day, YYYY-MM-DD.")
                .answer(StatusCode::BAD_REQUEST);
        }
    };
    match reconciliation.balance_after(after).await {
        Ok(balance) => Json(BalanceView::from(balance)).into_response(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn statement_differences<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match Page::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let states: Vec<&str> = pairs
        .iter()
        .filter(|(key, _)| key == "state")
        .map(|(_, value)| value.as_str())
        .collect();
    let unresolved_only = match states.as_slice() {
        [] | [UNRESOLVED] => true,
        [EVERY_STATE] => false,
        _ => {
            return Rejection::new(
                "INVALID_STATE",
                "Send state as unresolved, the default, or all.",
            )
            .answer(StatusCode::BAD_REQUEST);
        }
    };
    match reconciliation
        .differences(unresolved_only, page.before, page.one_more())
        .await
    {
        Ok(found) => {
            let listed = page.cut(found, |difference| difference.id);
            Json(DifferenceList {
                differences: listed.items.iter().map(DifferenceView::from).collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn difference_changes<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let Some(id) = difference_id(&sent) else {
        return difference_not_found();
    };
    let page = match Page::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let names_staff = staff::names_staff(&headers);
    match reconciliation
        .difference_changes(id, page.before, page.one_more())
        .await
    {
        Ok(Some(found)) => {
            let listed = page.cut(found, |change| change.id);
            Json(DifferenceChangeList {
                changes: listed
                    .items
                    .iter()
                    .map(|change| DifferenceChangeView::of(change, names_staff))
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Ok(None) => difference_not_found(),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

async fn investigate<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    act_on_difference(
        &reconciliation,
        DifferenceAction::Investigate,
        &uri,
        &headers,
        &sent,
        &body,
    )
    .await
}

async fn resolve<T: Statements + 'static>(
    State(reconciliation): Reconciler<T>,
    uri: Uri,
    headers: HeaderMap,
    Path(sent): Path<String>,
    body: Bytes,
) -> Response {
    act_on_difference(
        &reconciliation,
        DifferenceAction::Resolve,
        &uri,
        &headers,
        &sent,
        &body,
    )
    .await
}

async fn act_on_difference<T: Statements + 'static>(
    reconciliation: &Reconciliation<T>,
    action: DifferenceAction,
    uri: &Uri,
    headers: &HeaderMap,
    sent: &str,
    body: &Bytes,
) -> Response {
    let path = uri.path();
    let Some(id) = difference_id(sent) else {
        return difference_not_found();
    };
    let sent: ReasonSent = match body::read(headers, body) {
        Ok(sent) => sent,
        Err(BodyRefused::Unreadable) => {
            return Rejection::new(
                "INVALID_REQUEST",
                "Send a JSON body with reasonCode, reason and, to resolve, reference.",
            )
            .answer(StatusCode::BAD_REQUEST);
        }
        Err(refused) => return refused.answer(path),
    };
    let reason = match staff::staff_reason(sent, headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    if action == DifferenceAction::Resolve && reason.reference.is_none() {
        return Rejection::new(
            "EVIDENCE_REQUIRED",
            "Send in reference where the evidence of this resolution is kept, 1 to 200 characters.",
        )
        .answer(StatusCode::BAD_REQUEST);
    }
    let by = StaffReason {
        code: reason.code.to_owned(),
        note: reason.note,
        reference: reason.reference,
        staff: reason.staff,
    };
    match reconciliation.act(id, action, &by).await {
        Ok(difference) => Json(DifferenceView::from(&difference)).into_response(),
        Err(ActFailed::NotFound) => difference_not_found(),
        Err(ActFailed::NotAllowed(state)) => Rejection::new(
            "DIFFERENCE_STATE_CONFLICT",
            format!(
                "The difference is {}, and {} is not allowed from it.",
                state.name(),
                action.name()
            ),
        )
        .answer(StatusCode::CONFLICT),
        Err(ActFailed::StoreFailed) => store_failed(path),
    }
}
