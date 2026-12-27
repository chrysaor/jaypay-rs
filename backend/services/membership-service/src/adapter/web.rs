use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use jaypay_common::{
    body,
    customer::{NotYourMembership, SITE_HEADER, may_act_for},
    error::{Refusal, default_error},
    instant, java,
    paging::{LARGEST_PAGE, Mark, Page, QueuePage},
    service_identity,
    staff::{self, ReasonSent, Requester},
};
use serde::{Deserialize, Serialize};

use crate::{
    Memberships,
    application::{AccountsFailed, Failed, StoreFailed, signed_up_inside},
    domain::{
        AccountCheck, ChangedBy, Edit, LONGEST_TEXT, Membership, MembershipId, PageRequest,
        PendingAccount, RecordedChange, SIGNED_UP_INSIDE, Search, SignUp, StaffReason,
        well_formed_email,
    },
};

const CORPORATE_BY_STAFF: Refusal = Refusal {
    error: "CORPORATE_BY_STAFF",
    message: "Sign up without the corporate flag. The staff makes a member corporate.",
};

const PENDING_ACCOUNT_NOT_FOUND: Refusal = Refusal {
    error: "PENDING_ACCOUNT_NOT_FOUND",
    message: "No member with this id waits for its account. Its sign-up finished or was undone.",
};

const SIGN_UP_IN_PROGRESS: Refusal = Refusal {
    error: "SIGN_UP_IN_PROGRESS",
    message: "Another sign-up with this email address went on at the same moment. Sign in, or send the request again.",
};

const CONFIRMED_BANK_ACCOUNT: &str = "PUT /memberships/{id}/confirmed-bank-account";

const CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER: Refusal = Refusal {
    error: "CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER",
    message: "Only banking-service tells that the bank confirmed an account of a member.",
};

const DEFAULT_PAGE: i32 = 0;
const DEFAULT_SIZE: i32 = 20;

type Service = State<Arc<Memberships>>;

pub fn routes(memberships: Arc<Memberships>) -> Router {
    Router::new()
        .route("/memberships", get(list).post(register))
        .route(
            "/memberships/merchants",
            get(merchants).put(modify_named_in_the_body),
        )
        .route("/memberships/pending-accounts", get(pending_accounts))
        .route(
            "/memberships/pending-accounts/{id}/check-again",
            post(check_account_again),
        )
        .route("/memberships/address/{address}", get(at_address))
        .route("/memberships/{id}", get(find).put(modify))
        .route("/memberships/{id}/name", get(public))
        .route("/memberships/{id}/changes", get(changes))
        .route(
            "/memberships/{id}/confirmed-bank-account",
            put(bank_account_confirmed),
        )
        .with_state(memberships)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MembershipResponse<'a> {
    membership_id: String,
    name: Option<&'a str>,
    email: Option<&'a str>,
    address: Option<&'a str>,
    valid: bool,
    corp: bool,
}

impl<'a> From<&'a Membership> for MembershipResponse<'a> {
    fn from(member: &'a Membership) -> Self {
        Self {
            membership_id: member.id.to_string(),
            name: member.name.as_deref(),
            email: member.email.as_deref(),
            address: member.address.as_deref(),
            valid: member.valid,
            corp: member.corp,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicMembership<'a> {
    membership_id: String,
    name: Option<&'a str>,
    corp: bool,
}

impl<'a> From<&'a Membership> for PublicMembership<'a> {
    fn from(member: &'a Membership) -> Self {
        Self {
            membership_id: member.id.to_string(),
            name: member.name.as_deref(),
            corp: member.corp,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberRow<'a> {
    membership_id: String,
    name: Option<&'a str>,
    corp: bool,
    valid: bool,
}

#[derive(Serialize)]
struct MemberList<'a> {
    members: Vec<MemberRow<'a>>,
    page: i32,
    size: i32,
    total: i64,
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

async fn register(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let mut request: SignUpRequest = match body::read(&headers, &body) {
        Ok(request) => request,
        Err(refused) => return refused.answer(path),
    };
    let reason = std::mem::take(&mut request.reason);
    if request.corp == Some(true) && headers.contains_key(SITE_HEADER) {
        return CORPORATE_BY_STAFF.answer(StatusCode::FORBIDDEN);
    }
    let sign_up = match request.check() {
        Ok(sign_up) => sign_up,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let by = match staff::requester(&headers) {
        Requester::CustomerSite => ChangedBy::Member,
        Requester::AdminConsole => match staff_changed(reason, &headers) {
            Ok(by) => by,
            Err(refused) => return *refused,
        },
        Requester::Network => match staff::service_named(&headers) {
            Some(service) => signed_up_inside(
                SIGNED_UP_INSIDE,
                service,
                service_identity::proof(&headers).as_str(),
            ),
            None => return staff::SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        },
    };
    match memberships.register(sign_up, by).await {
        Ok(member) => Json(MembershipResponse::from(&member)).into_response(),
        Err(failed) => failed_answer(failed, path),
    }
}

async fn modify(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let Some(member) = MembershipId::parse(&id) else {
        return no_membership(&id);
    };
    let request: EditRequest = match body::read(&headers, &body) {
        Ok(request) => request,
        Err(refused) => return refused.answer(uri.path()),
    };
    let named = request.membership_id.as_deref();
    if named.is_some_and(|named| MembershipId::parse(named) != Some(member)) {
        return Rejection::new(
            "MEMBERSHIP_ID_MISMATCH",
            "The body names another membership than the path. Send the id of the path, or none.",
        )
        .answer(StatusCode::BAD_REQUEST);
    }
    change(memberships, uri.path(), &headers, request, member).await
}

async fn modify_named_in_the_body(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request: EditRequest = match body::read(&headers, &body) {
        Ok(request) => request,
        Err(refused) => return refused.answer(uri.path()),
    };
    let named = request.membership_id.as_deref();
    let Some(member) = named.and_then(MembershipId::parse) else {
        return Rejection::new(
            "MEMBERSHIP_ID_REQUIRED",
            "Send the id of the membership to change.",
        )
        .answer(StatusCode::BAD_REQUEST);
    };
    change(memberships, uri.path(), &headers, request, member).await
}

async fn change(
    memberships: Arc<Memberships>,
    path: &str,
    headers: &HeaderMap,
    mut request: EditRequest,
    member: MembershipId,
) -> Response {
    let reason = std::mem::take(&mut request.reason);
    let edit = match request.check(member) {
        Ok(edit) => edit,
        Err(rejected) => return rejected.answer(StatusCode::BAD_REQUEST),
    };
    let by = if staff::requester(headers) == Requester::CustomerSite {
        if let Err(refused) = may_act_for(headers, Some(&member.to_string())) {
            return refused.into_response();
        }
        ChangedBy::Member
    } else {
        match staff_changed(reason, headers) {
            Ok(by) => by,
            Err(refused) => return *refused,
        }
    };
    match memberships.modify(edit, by).await {
        Ok((edit, valid)) => Json(MembershipResponse {
            membership_id: edit.membership_id.to_string(),
            name: Some(&edit.name),
            email: Some(&edit.email),
            address: Some(&edit.address),
            valid,
            corp: edit.corp,
        })
        .into_response(),
        Err(failed) => failed_answer(failed, path),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ValidMember {
    membership_id: String,
    valid: bool,
}

async fn bank_account_confirmed(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if staff::requester(&headers) != Requester::Network {
        return CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER.answer(StatusCode::FORBIDDEN);
    }
    let Some(service) = staff::service_named(&headers) else {
        return staff::SERVICE_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    };
    if !service_identity::may_call(crate::NAME, CONFIRMED_BANK_ACCOUNT, service) {
        return CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER.answer(StatusCode::FORBIDDEN);
    }
    let Some(member) = MembershipId::parse(&id) else {
        return no_membership(&id);
    };
    let proof = service_identity::proof(&headers).as_str();
    match memberships
        .bank_account_confirmed(member, service, proof)
        .await
    {
        Ok(()) => Json(ValidMember {
            membership_id: member.to_string(),
            valid: true,
        })
        .into_response(),
        Err(failed) => failed_answer(failed, uri.path()),
    }
}

fn no_membership(id: &str) -> Response {
    Rejection::new(
        "MEMBERSHIP_NOT_FOUND",
        format!("No membership has the id {id}."),
    )
    .answer(StatusCode::NOT_FOUND)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingAccountView {
    membership_id: String,
    name: Option<String>,
    pending_since: String,
    checks: i32,
    given_up: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingAccountQueue {
    pending_accounts: Vec<PendingAccountView>,
    next_after: Option<String>,
    total: i64,
}

impl From<PendingAccount> for PendingAccountView {
    fn from(pending: PendingAccount) -> Self {
        Self {
            membership_id: pending.id.to_string(),
            given_up: pending.given_up(),
            name: pending.name,
            pending_since: instant::text(pending.pending_since),
            checks: pending.checks,
        }
    }
}

async fn pending_accounts(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if !staff::names_staff(&headers) {
        return staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN);
    }
    let page = match QueuePage::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let after = page
        .after
        .map(|mark| (mark.since, MembershipId::new(mark.id)));
    match memberships
        .pending_accounts_after(after, page.one_more())
        .await
    {
        Ok((found, total)) => {
            let queued = page.cut(found, |pending| Mark {
                since: pending.pending_since,
                id: pending.id.number(),
            });
            Json(PendingAccountQueue {
                pending_accounts: queued
                    .items
                    .into_iter()
                    .map(PendingAccountView::from)
                    .collect(),
                next_after: queued.next_after,
                total,
            })
            .into_response()
        }
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountChecked {
    membership_id: String,
    outcome: &'static str,
}

async fn check_account_again(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let reason: ReasonSent = match body::read(&headers, &body) {
        Ok(reason) => reason,
        Err(refused) => return refused.answer(path),
    };
    let by = match staff_changed(reason, &headers) {
        Ok(by) => by,
        Err(refused) => return *refused,
    };
    let Some(member) = MembershipId::parse(&id) else {
        return failed_answer(Failed::NotPending, path);
    };
    match memberships.check_account_again(member, by).await {
        Ok(check) => Json(AccountChecked {
            membership_id: member.to_string(),
            outcome: match check {
                AccountCheck::Missing => "SIGN_UP_UNDONE",
                AccountCheck::Created
                | AccountCheck::NotAnswered
                | AccountCheck::Resumed
                | AccountCheck::Existed => check.as_str(),
            },
        })
        .into_response(),
        Err(failed) => failed_answer(failed, path),
    }
}

fn staff_changed(sent: ReasonSent, headers: &HeaderMap) -> Result<ChangedBy, Box<Response>> {
    let reason = staff::staff_reason(sent, headers)?;
    Ok(ChangedBy::Staff(StaffReason {
        code: reason.code.to_owned(),
        note: reason.note,
        reference: reason.reference,
        staff: reason.staff,
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeView {
    change_id: i64,
    field: &'static str,
    value_before: Option<String>,
    value_after: Option<String>,
    changed_by: String,
    staff: Option<String>,
    reason_code: Option<String>,
    reason: Option<String>,
    reference: Option<String>,
    service: Option<String>,
    service_proof: Option<String>,
    changed_at: String,
}

impl ChangeView {
    fn of(recorded: RecordedChange, names_staff: bool) -> Self {
        Self {
            change_id: recorded.id,
            field: recorded.change.field.as_str(),
            value_before: recorded.change.before,
            value_after: recorded.change.after,
            changed_by: recorded.changed_by,
            staff: recorded.staff.filter(|_| names_staff),
            reason_code: recorded.reason_code,
            reason: recorded.reason,
            reference: recorded.reference,
            service: recorded.service,
            service_proof: recorded.service_proof,
            changed_at: instant::text(recorded.changed_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeList {
    changes: Vec<ChangeView>,
    next_before: Option<i64>,
}

async fn changes(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if let Err(refused) = may_act_for(&headers, Some(&id)) {
        return refused.into_response();
    }
    let page = match Page::asked(&pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let not_found = || no_membership(&id);
    let Some(member) = MembershipId::parse(&id) else {
        return not_found();
    };
    let names_staff = staff::names_staff(&headers);
    match memberships
        .changes(member, page.before, page.one_more())
        .await
    {
        Ok(Some(found)) => {
            let listed = page.cut(found, |recorded| recorded.id);
            Json(ChangeList {
                changes: listed
                    .items
                    .into_iter()
                    .map(|recorded| ChangeView::of(recorded, names_staff))
                    .collect(),
                next_before: listed.next_before,
            })
            .into_response()
        }
        Ok(None) => not_found(),
        Err(failed) => failed_answer(failed, uri.path()),
    }
}

async fn find(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(refused) = may_act_for(&headers, Some(&id)) {
        return refused.into_response();
    }
    let Some(member) = MembershipId::parse(&id) else {
        return no_membership(&id);
    };
    match memberships.find(member).await {
        Ok(Some(member)) => Json(MembershipResponse::from(&member)).into_response(),
        Ok(None) => no_membership(&id),
        Err(failed) => failed_answer(failed, uri.path()),
    }
}

async fn public(State(memberships): Service, uri: Uri, Path(id): Path<String>) -> Response {
    let found = match MembershipId::parse(&id) {
        Some(parsed) => memberships.public(parsed).await,
        None => Ok(None),
    };
    match found {
        Ok(Some(member)) => Json(PublicMembership::from(&member)).into_response(),
        Ok(None) => no_membership(&id),
        Err(StoreFailed) => store_failed(uri.path()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MerchantList<'a> {
    merchants: Vec<PublicMembership<'a>>,
    next_before: Option<i64>,
}

enum MerchantsAsked {
    Named(Option<String>, Page),
    With(Vec<MembershipId>),
}

const INVALID_MERCHANT_IDS: Refusal = Refusal {
    error: "INVALID_MERCHANT_IDS",
    message: "Send ids as 1 to 200 membership ids separated by commas, without name, size or before.",
};

impl MerchantsAsked {
    fn of(pairs: &[(String, String)]) -> Result<Self, Box<Response>> {
        if pairs.iter().any(|(key, _)| key == "ids") {
            return Self::with_ids(pairs)
                .ok_or_else(|| Box::new(INVALID_MERCHANT_IDS.answer(StatusCode::BAD_REQUEST)));
        }
        let name = pairs
            .iter()
            .find(|(key, _)| key == "name")
            .map(|(_, value)| value.clone());
        Ok(Self::Named(name, Page::asked(pairs)?))
    }

    fn with_ids(pairs: &[(String, String)]) -> Option<Self> {
        let [(key, ids)] = pairs else {
            return None;
        };
        let ids: Option<Vec<MembershipId>> = (key == "ids")
            .then(|| ids.split(',').map(MembershipId::parse).collect())
            .flatten();
        ids.filter(|ids| (1..=LARGEST_PAGE).contains(&i64::try_from(ids.len()).unwrap_or(i64::MAX)))
            .map(Self::With)
    }
}

async fn merchants(
    State(memberships): Service,
    uri: Uri,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let asked = match MerchantsAsked::of(&pairs) {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    let found = match asked {
        MerchantsAsked::Named(name, page) => memberships
            .merchants_named(name.as_deref(), page.before, page.one_more())
            .await
            .map(|found| {
                let listed = page.cut(found, |member| member.id.number());
                (listed.items, listed.next_before)
            }),
        MerchantsAsked::With(ids) => memberships
            .merchants_with(&ids)
            .await
            .map(|members| (members, None)),
    };
    let Ok((members, next_before)) = found else {
        return store_failed(uri.path());
    };
    Json(MerchantList {
        merchants: members.iter().map(PublicMembership::from).collect(),
        next_before,
    })
    .into_response()
}

async fn at_address(
    State(memberships): Service,
    uri: Uri,
    Path(address): Path<String>,
) -> Response {
    match memberships.at_address(&address).await {
        Ok(members) => Json(
            members
                .iter()
                .map(MembershipResponse::from)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(failed) => failed_answer(failed, uri.path()),
    }
}

async fn list(
    State(memberships): Service,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let path = uri.path();
    if headers.contains_key(SITE_HEADER) {
        return NotYourMembership.into_response();
    }
    let values = |name: &str| -> Vec<&str> {
        pairs
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    };
    let (Some(page), Some(size)) = (
        spring_int(&values("page"), DEFAULT_PAGE),
        spring_int(&values("size"), DEFAULT_SIZE),
    ) else {
        return default_error(StatusCode::BAD_REQUEST, path);
    };
    let search = Search::parse(java::strip(&values("search").join(",")));
    match memberships.list(search, PageRequest::new(page, size)).await {
        Ok(found) => Json(MemberList {
            members: found
                .members
                .iter()
                .map(|member| MemberRow {
                    membership_id: member.id.to_string(),
                    name: member.name.as_deref(),
                    corp: member.corp,
                    valid: member.valid,
                })
                .collect(),
            page: found.page,
            size: found.size,
            total: found.total,
        })
        .into_response(),
        Err(StoreFailed) => store_failed(path),
    }
}

fn spring_int(values: &[&str], default: i32) -> Option<i32> {
    let Some(first) = values.first() else {
        return Some(default);
    };
    let trimmed: String = first
        .chars()
        .filter(|character| !java::is_whitespace(*character))
        .collect();
    if trimmed.is_empty() {
        return Some(default);
    }
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.as_str()),
    };
    let hex = ["0x", "0X", "#"]
        .iter()
        .find_map(|prefix| unsigned.strip_prefix(prefix));
    let magnitude = match hex {
        Some(digits) if !digits.starts_with(['-', '+']) => i64::from_str_radix(digits, 16).ok()?,
        Some(_) => return None,
        None => return trimmed.parse().ok(),
    };
    i32::try_from(if negative { -magnitude } else { magnitude }).ok()
}

fn failed_answer(failed: Failed, path: &str) -> Response {
    match failed {
        Failed::Accounts(failed) => accounts_failed(failed),
        Failed::CorporateByStaff => CORPORATE_BY_STAFF.answer(StatusCode::FORBIDDEN),
        Failed::NotPending => PENDING_ACCOUNT_NOT_FOUND.answer(StatusCode::NOT_FOUND),
        Failed::SignUpInProgress => SIGN_UP_IN_PROGRESS.answer(StatusCode::CONFLICT),
        Failed::NoMember(id) => no_membership(&id.to_string()),
        Failed::StoreFailed | Failed::EmailUnreadable => store_failed(path),
    }
}

fn store_failed(path: &str) -> Response {
    default_error(StatusCode::INTERNAL_SERVER_ERROR, path)
}

fn accounts_failed(failed: AccountsFailed) -> Response {
    match failed {
        AccountsFailed::Refused { error, message } => {
            let status = if error == "EMAIL_TAKEN" {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            Rejection::new(error, message).answer(status)
        }
        AccountsFailed::NotAvailable => Rejection::new(
            "ACCOUNTS_NOT_AVAILABLE",
            "The sign-in service could not be reached, so nothing changed. Send the same request again.",
        )
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        AccountsFailed::OutcomeUnknown => Rejection::new(
            "ACCOUNT_NOT_CONFIRMED",
            "The sign-in service did not answer in time, so it is not known whether it took the request. Send the same request again.",
        )
        .answer(StatusCode::SERVICE_UNAVAILABLE),
        AccountsFailed::RefuseTheService => Rejection::new(
            "ACCOUNTS_REFUSE_THE_SERVICE",
            "The sign-in service refused membership-service, so nothing changed. An operator has to fix the client of membership-service in Keycloak first.",
        )
        .answer(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[derive(Deserialize)]
struct SignUpRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    corp: Option<bool>,
    #[serde(flatten)]
    reason: ReasonSent,
}

impl SignUpRequest {
    fn check(self) -> Result<SignUp, Rejection> {
        Ok(SignUp {
            name: name(self.name)?,
            email: email(self.email)?,
            password: required(self.password, "PASSWORD_REQUIRED", "Send a password.")?,
            address: address(self.address)?,
            corp: self.corp.unwrap_or(false),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditRequest {
    #[serde(default)]
    membership_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    corp: Option<bool>,
    #[serde(flatten)]
    reason: ReasonSent,
}

impl EditRequest {
    fn check(self, membership_id: MembershipId) -> Result<Edit, Rejection> {
        Ok(Edit {
            membership_id,
            name: name(self.name)?,
            email: email(self.email)?,
            address: address(self.address)?,
            corp: self.corp.unwrap_or(false),
        })
    }
}

fn required(
    value: Option<String>,
    error: &'static str,
    message: &str,
) -> Result<String, Rejection> {
    value
        .filter(|value| {
            !value
                .chars()
                .all(|character| character.is_whitespace() || character.is_control())
        })
        .ok_or_else(|| Rejection::new(error, message))
}

fn fitting(value: String, error: &'static str, field: &str) -> Result<String, Rejection> {
    if java::length(&value) > LONGEST_TEXT {
        return Err(Rejection::new(
            error,
            format!("Send {field} of at most {LONGEST_TEXT} characters."),
        ));
    }
    Ok(value)
}

fn name(value: Option<String>) -> Result<String, Rejection> {
    let name = required(value, "NAME_REQUIRED", "Send a name that is not blank.")?;
    fitting(name, "NAME_TOO_LONG", "a name")
}

fn email(value: Option<String>) -> Result<String, Rejection> {
    let email = required(
        value,
        "EMAIL_REQUIRED",
        "Send an email address that is not blank.",
    )?;
    if !well_formed_email(&email) {
        return Err(Rejection::new(
            "EMAIL_MALFORMED",
            "Send an email address of the form name@example.com.",
        ));
    }
    Ok(email)
}

fn address(value: Option<String>) -> Result<String, Rejection> {
    let address = required(
        value,
        "ADDRESS_REQUIRED",
        "Send an address that is not blank.",
    )?;
    fitting(address, "ADDRESS_TOO_LONG", "an address")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_int_query_parameter_the_way_spring_reads_it() {
        assert_eq!(spring_int(&[], 20), Some(20));
        assert_eq!(spring_int(&[""], 20), Some(20));
        assert_eq!(spring_int(&[" 3 "], 20), Some(3));
        assert_eq!(spring_int(&["+3"], 20), Some(3));
        assert_eq!(spring_int(&["-3", "7"], 20), Some(-3));
        assert_eq!(spring_int(&["0x1F"], 20), Some(31));
        assert_eq!(spring_int(&["-#10"], 20), Some(-16));
        assert_eq!(spring_int(&["1 0"], 20), Some(10));
        assert_eq!(spring_int(&["one"], 20), None);
        assert_eq!(spring_int(&["2147483648"], 20), None);
        assert_eq!(spring_int(&["+0x10"], 20), None);
        assert_eq!(spring_int(&["1.5"], 20), None);
    }
}
