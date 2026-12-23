use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jaypay_common::{
    bank_ids::LONGEST_RECHARGE_REQUEST_ID,
    body::{self, BodyRefused, Sent, Whole},
    consumer::Handler,
    customer::{NotYourMembership, may_act_for},
    database,
    error::default_error,
    instant,
    paging::{HistoryPage, Mark, sends_no_page},
    parked::{self, ParkedRecords},
};
use outlast::outbox::Wake;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tracing::{error, info, warn};

use super::{
    banking::BankingService,
    flow::Flow,
    history::{self, Known, Listed},
    old_top_ups::{OldTopUps, UsedByMoneyService},
    staff_routes::{self, Staff},
    top_up::{Begun, Failure, StartError, TopUp, TopUpOrder},
};

pub const AMOUNT_MAX: u64 = 10_000_000;
pub const TOP_UPS_SHOWN: i64 = 50;
pub const START_TOP_UP_ROUTE: &str = "/money/increase-eda";
pub const TOP_UPS_ROUTE: &str = "/money/top-ups/{membershipId}";
const INCREASE: u8 = 1;
const LOOKS_AT_MOST: usize = 3;
const LONGEST_NUMBER: usize = 18;
const LONGEST_BANK_FIELD: usize = 100;

pub struct TopUps {
    pub open: bool,
    pub pool: PgPool,
    pub saga: TopUp,
    pub flow: Flow,
    pub steps: Option<Wake>,
    pub banking: BankingService,
    pub old: OldTopUps,
}

pub fn routes(top_ups: Arc<TopUps>) -> Router {
    Router::new()
        .route("/wallet/top-ups", post(start_top_up))
        .route(
            START_TOP_UP_ROUTE,
            post(start_top_up_of_the_registered_account),
        )
        .route(TOP_UPS_ROUTE, get(top_ups_of_a_member))
        .with_state(top_ups)
}

pub fn staff(staff: Arc<Staff>) -> Router {
    Router::new()
        .route("/wallet/reviews", get(staff_routes::listed))
        .route(
            "/wallet/reviews/{requestId}",
            get(staff_routes::investigated),
        )
        .route(
            "/wallet/reviews/{requestId}/resolve",
            post(staff_routes::resolve),
        )
        .route(
            "/wallet/reviews/{requestId}/ask-again",
            post(staff_routes::ask_again),
        )
        .route(
            "/wallet/handover-comparisons",
            get(staff_routes::comparisons).post(staff_routes::compare),
        )
        .route("/wallet/ledger-findings", get(staff_routes::findings))
        .route(
            "/wallet/ledger-findings/{findingId}/actions",
            get(staff_routes::actions_on_a_finding),
        )
        .route(
            "/wallet/ledger-findings/{findingId}/accept",
            post(staff_routes::accept_a_finding),
        )
        .route(
            "/wallet/ledger-findings/{findingId}/withdraw",
            post(staff_routes::withdraw_an_acceptance),
        )
        .route("/wallet/ledger-passes", get(staff_routes::passes))
        .with_state(staff)
}

pub fn parked<H: Handler>(records: ParkedRecords, handler: Arc<H>) -> Router {
    Router::new()
        .route("/wallet/parked-records", get(parked::open::<H>))
        .route(
            "/wallet/parked-records/{topic}/{partition}/{offset}/process-again",
            post(parked::process_again::<H>),
        )
        .route(
            "/wallet/parked-records/{topic}/{partition}/{offset}/close",
            post(parked::close::<H>),
        )
        .with_state(parked::Reader::new(records, handler))
}

#[derive(Serialize)]
struct Refusal {
    error: &'static str,
    message: String,
}

enum Refused {
    Body(BodyRefused),
    Rejected(Refusal),
    Conflict(Refusal),
    NotYours(NotYourMembership),
    Page(Box<Response>),
    NotConfirmed(Refusal),
    Unavailable,
}

impl From<BodyRefused> for Refused {
    fn from(refused: BodyRefused) -> Self {
        Self::Body(refused)
    }
}

impl From<NotYourMembership> for Refused {
    fn from(refused: NotYourMembership) -> Self {
        Self::NotYours(refused)
    }
}

impl Refused {
    fn answer(self, path: &str) -> Response {
        match self {
            Self::Body(refused) => refused.answer(path),
            Self::Rejected(refusal) => (StatusCode::BAD_REQUEST, Json(refusal)).into_response(),
            Self::Conflict(refusal) => (StatusCode::CONFLICT, Json(refusal)).into_response(),
            Self::NotYours(refused) => refused.into_response(),
            Self::Page(answer) => *answer,
            Self::NotConfirmed(refusal) => {
                (StatusCode::SERVICE_UNAVAILABLE, Json(refusal)).into_response()
            }
            Self::Unavailable => default_error(StatusCode::SERVICE_UNAVAILABLE, path),
        }
    }
}

fn rejected(error: &'static str, message: impl Into<String>) -> Refused {
    Refused::Rejected(Refusal {
        error,
        message: message.into(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopUpSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    membership_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
    #[serde(default)]
    bank_name: Sent<String>,
    #[serde(default)]
    bank_account_number: Sent<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpAnswer {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: &'static str,
}

fn well_formed_request_id(value: &str) -> bool {
    (1..=LONGEST_RECHARGE_REQUEST_ID).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn well_formed_number(value: &str) -> bool {
    (1..=LONGEST_NUMBER).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn bank_field(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty() && value.chars().count() <= LONGEST_BANK_FIELD)
}

fn order_of(sent: TopUpSent) -> Result<TopUpOrder, Refused> {
    let unreadable = |_| Refused::Body(BodyRefused::Unreadable);
    let request_id = sent
        .request_id
        .read()
        .map_err(unreadable)?
        .filter(|value| well_formed_request_id(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_REQUEST_ID",
                format!("Send a requestId of 1 to {LONGEST_RECHARGE_REQUEST_ID} letters, digits, '-' or '_'."),
            )
        })?;
    let member = sent
        .membership_id
        .read()
        .map_err(unreadable)?
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_MEMBERSHIP_ID",
                "Send the membershipId as a member number.",
            )
        })?;
    let amount = sent
        .amount
        .read()
        .map_err(unreadable)?
        .and_then(|amount| amount.up_to(AMOUNT_MAX))
        .and_then(|amount| i64::try_from(amount).ok())
        .ok_or_else(|| {
            rejected(
                "INVALID_AMOUNT",
                format!("Send an amount that is a whole number from 1 to {AMOUNT_MAX}."),
            )
        })?;
    let bank = (
        bank_field(sent.bank_name.read().map_err(unreadable)?),
        bank_field(sent.bank_account_number.read().map_err(unreadable)?),
    );
    let (Some(bank_name), Some(bank_account)) = bank else {
        return Err(rejected(
            "INVALID_BANK_ACCOUNT",
            "Send the bankName and the bankAccountNumber of the account to charge.",
        ));
    };
    Ok(TopUpOrder::new(
        &request_id,
        &member,
        amount,
        &bank_name,
        &bank_account,
    ))
}

async fn start_top_up(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    match started(&top_ups, &headers, &sent).await {
        Ok(answer) => Json(answer).into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

async fn started(
    top_ups: &TopUps,
    headers: &HeaderMap,
    sent: &[u8],
) -> Result<TopUpAnswer, Refused> {
    if !top_ups.open {
        return Err(not_open());
    }
    let order = order_of(body::read(headers, sent).map_err(Refused::Body)?)?;
    let known = history::find(&top_ups.pool, &order.request_id)
        .await
        .map_err(not_read)?;
    if known.is_none()
        && used_by_money_service(top_ups, &order.request_id).await? != UsedByMoneyService::No
    {
        info!(
            request_id = order.request_id,
            "A top-up was refused, because money-service used its requestId"
        );
        return Err(reused());
    }
    let unavailable = |failure: sqlx::Error| {
        database::noted(&failure);
        error!(error = %failure, "A top-up could not be recorded");
        Refused::Unavailable
    };
    let mut transaction = top_ups.pool.begin().await.map_err(unavailable)?;
    let begun = top_ups.saga.start(&mut transaction, order.clone()).await;
    let (first, status) = match begun {
        Ok(Begun::Started) => {
            transaction.commit().await.map_err(unavailable)?;
            info!(
                request_id = order.request_id,
                membership_id = order.member,
                "A top-up started"
            );
            top_ups.flow.requested(&order);
            if let Some(steps) = &top_ups.steps {
                steps.wake();
            }
            (order, "PENDING")
        }
        Ok(Begun::Repeated(first)) => {
            transaction.rollback().await.map_err(unavailable)?;
            let status = first.stage.status();
            (first.order, status)
        }
        Err(StartError::RequestIdReused { first }) => {
            info!(
                request_id = first.request_id,
                "A top-up was refused, because its requestId names another order"
            );
            return Err(reused());
        }
        Err(StartError::RunByMoneyService) => {
            info!(
                request_id = order.request_id,
                "A top-up was refused, because its requestId names a top-up that money-service started"
            );
            return Err(reused());
        }
        Err(StartError::Saga(failure)) => {
            if let outlast::saga::Error::Database(failure) = &failure {
                database::noted(failure);
            }
            error!(error = %failure, "A top-up could not be recorded");
            return Err(Refused::Unavailable);
        }
    };
    Ok(TopUpAnswer {
        request_id: first.request_id,
        membership_id: first.member,
        amount: first.amount,
        status,
    })
}

fn not_open() -> Refused {
    Refused::Conflict(Refusal {
        error: "TOP_UPS_NOT_OPEN",
        message: "wallet-service does not start top-ups yet, and nothing changed.".to_owned(),
    })
}

fn reused() -> Refused {
    Refused::Conflict(Refusal {
        error: "REQUEST_ID_REUSED",
        message: "The requestId names a top-up of another member, amount or bank account, and nothing changed.".to_owned(),
    })
}

fn not_confirmed(error: &'static str, message: &str) -> Refused {
    Refused::NotConfirmed(Refusal {
        error,
        message: message.to_owned(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeSent {
    #[serde(default)]
    request_id: Sent<String>,
    #[serde(default)]
    target_membership_id: Sent<String>,
    #[serde(default)]
    amount: Sent<Whole>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeAnswer {
    money_changing_request_id: String,
    money_changing_type: u8,
    money_changing_result_status: u8,
    amount: i64,
}

impl ChangeAnswer {
    fn of(request_id: String, amount: i64, status: Listed) -> Self {
        Self {
            money_changing_request_id: request_id,
            money_changing_type: INCREASE,
            money_changing_result_status: status.code(),
            amount,
        }
    }
}

struct Asked {
    request_id: String,
    member: String,
    amount: i64,
}

fn asked(headers: &HeaderMap, sent: ChangeSent) -> Result<Asked, Refused> {
    let unreadable = |_| Refused::Body(BodyRefused::Unreadable);
    let member = sent.target_membership_id.read().map_err(unreadable)?;
    may_act_for(headers, member.as_deref())?;
    let request_id = sent
        .request_id
        .read()
        .map_err(unreadable)?
        .filter(|value| well_formed_request_id(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_REQUEST_ID",
                format!("Send a requestId of 1 to {LONGEST_RECHARGE_REQUEST_ID} letters, digits, '-' or '_'."),
            )
        })?;
    let member = member
        .filter(|value| well_formed_number(value))
        .ok_or_else(|| {
            rejected(
                "INVALID_MEMBERSHIP_ID",
                "Send the targetMembershipId as a member number.",
            )
        })?;
    let amount = sent
        .amount
        .read()
        .map_err(unreadable)?
        .and_then(|amount| amount.up_to(AMOUNT_MAX))
        .and_then(|amount| i64::try_from(amount).ok())
        .ok_or_else(|| {
            rejected(
                "INVALID_AMOUNT",
                format!("Send an amount that is a whole number from 1 to {AMOUNT_MAX}."),
            )
        })?;
    Ok(Asked {
        request_id,
        member,
        amount,
    })
}

async fn start_top_up_of_the_registered_account(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    sent: Bytes,
) -> Response {
    match started_from_the_registered_account(&top_ups, &headers, &sent).await {
        Ok(answer) => Json(answer).into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

fn not_read(failure: impl std::fmt::Display) -> Refused {
    error!(error = %failure, "A top-up could not be read");
    Refused::Unavailable
}

async fn started_from_the_registered_account(
    top_ups: &TopUps,
    headers: &HeaderMap,
    sent: &[u8],
) -> Result<ChangeAnswer, Refused> {
    let asked = asked(headers, body::read(headers, sent)?)?;
    if !top_ups.open {
        return Err(not_open());
    }
    let mut read_again = false;
    for _ in 0..LOOKS_AT_MOST {
        if let Some(known) = history::find(&top_ups.pool, &asked.request_id)
            .await
            .map_err(not_read)?
        {
            if known.copied && !known.status.settled() && !read_again {
                read_again = true;
                match top_ups.old.used_by_money_service(&asked.request_id).await {
                    Ok(_) => continue,
                    Err(failure) => {
                        warn!(request_id = asked.request_id, %failure, "money-service did not say how a top-up it started stands, so the repeat is answered as it was copied");
                    }
                }
            }
            return repeated(&asked, known);
        }
        match used_by_money_service(top_ups, &asked.request_id).await? {
            UsedByMoneyService::ForATopUp => continue,
            UsedByMoneyService::ForAnotherChange => {
                info!(
                    request_id = asked.request_id,
                    "A top-up was refused, because money-service used its requestId for another change"
                );
                return Err(used_for_a_different_change());
            }
            UsedByMoneyService::No => {}
        }
        if begun(top_ups, &asked).await? {
            return Ok(ChangeAnswer::of(
                asked.request_id,
                asked.amount,
                Listed::Pending,
            ));
        }
    }
    error!(
        request_id = asked.request_id,
        "A top-up was neither started nor found under its requestId"
    );
    Err(Refused::Unavailable)
}

async fn used_by_money_service(
    top_ups: &TopUps,
    request_id: &str,
) -> Result<UsedByMoneyService, Refused> {
    top_ups
        .old
        .used_by_money_service(request_id)
        .await
        .map_err(|failure| {
            warn!(request_id, %failure, "money-service did not say whether it used a requestId, so the top-up was not started");
            not_confirmed(
                "OLD_TOP_UP_NOT_CONFIRMED",
                "Whether money-service used this requestId could not be checked, so nothing changed. Send the same request again.",
            )
        })
}

fn used_for_a_different_change() -> Refused {
    Refused::Conflict(Refusal {
        error: "REQUEST_ID_REUSED",
        message: "This requestId was already used for a different change.".to_owned(),
    })
}

fn repeated(asked: &Asked, known: Known) -> Result<ChangeAnswer, Refused> {
    if (&known.member, known.amount) == (&asked.member, asked.amount) {
        Ok(ChangeAnswer::of(
            known.request_id,
            known.amount,
            known.status,
        ))
    } else {
        info!(
            request_id = known.request_id,
            "A top-up was refused, because its requestId names a top-up of another member or amount"
        );
        Err(used_for_a_different_change())
    }
}

async fn begun(top_ups: &TopUps, asked: &Asked) -> Result<bool, Refused> {
    let account = top_ups
        .banking
        .registered_account(&asked.member)
        .await
        .map_err(|failure| {
            warn!(membership_id = asked.member, %failure, "The registered bank account of a member was not confirmed, so the top-up was not started");
            not_confirmed(
                "REGISTERED_ACCOUNT_NOT_CONFIRMED",
                "The registered bank account could not be checked, so nothing changed. Send the same request again.",
            )
        })?;
    let order = match &account {
        Some(account) => TopUpOrder::new(
            &asked.request_id,
            &asked.member,
            asked.amount,
            &account.bank_name,
            &account.bank_account_number,
        ),
        None => {
            TopUpOrder::without_a_registered_account(&asked.request_id, &asked.member, asked.amount)
        }
    };
    let unavailable = |failure: sqlx::Error| {
        database::noted(&failure);
        error!(error = %failure, "A top-up could not be recorded");
        Refused::Unavailable
    };
    let mut transaction = top_ups.pool.begin().await.map_err(unavailable)?;
    match top_ups.saga.start(&mut transaction, order.clone()).await {
        Ok(Begun::Started) => {
            transaction.commit().await.map_err(unavailable)?;
            if account.is_some() {
                info!(
                    request_id = order.request_id,
                    membership_id = order.member,
                    "A top-up started"
                );
                top_ups.flow.requested(&order);
            } else {
                info!(
                    request_id = order.request_id,
                    membership_id = order.member,
                    "The member has no registered bank account, so the top-up fails"
                );
                top_ups.flow.request_failed(&order, Failure::NoBankAccount);
            }
            if let Some(steps) = &top_ups.steps {
                steps.wake();
            }
            Ok(true)
        }
        Ok(Begun::Repeated(_))
        | Err(StartError::RequestIdReused { .. } | StartError::RunByMoneyService) => {
            transaction.rollback().await.map_err(unavailable)?;
            Ok(false)
        }
        Err(StartError::Saga(failure)) => {
            if let outlast::saga::Error::Database(failure) = &failure {
                database::noted(failure);
            }
            error!(error = %failure, "A top-up could not be recorded");
            Err(Refused::Unavailable)
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpDetail {
    request_id: String,
    amount: i64,
    status: &'static str,
    requested_at: String,
}

impl From<Known> for TopUpDetail {
    fn from(known: Known) -> Self {
        Self {
            request_id: known.request_id,
            amount: known.amount,
            status: known.status.name(),
            requested_at: instant::text(known.requested_at),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TopUpHistory {
    top_ups: Vec<TopUpDetail>,
    next_before: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum TopUpsAnswer {
    Whole(Vec<TopUpDetail>),
    Paged(TopUpHistory),
}

async fn top_ups_of_a_member(
    State(top_ups): State<Arc<TopUps>>,
    uri: Uri,
    headers: HeaderMap,
    Path(member): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    match listed(&top_ups, &headers, member, &pairs).await {
        Ok(answer) => Json(answer).into_response(),
        Err(refused) => refused.answer(uri.path()),
    }
}

async fn read_from_money_service_until_copied(
    top_ups: &TopUps,
    member: &str,
) -> Result<(), Refused> {
    if top_ups.old.copied().await.map_err(not_read)? {
        return Ok(());
    }
    if let Err(failure) = top_ups.old.read_those_of(member).await {
        warn!(membership_id = member, %failure, "money-service did not list the top-ups it started for a member, so the list answers the top-ups wallet-service holds and may miss some that money-service started");
    }
    Ok(())
}

async fn listed(
    top_ups: &TopUps,
    headers: &HeaderMap,
    member: String,
    pairs: &[(String, String)],
) -> Result<TopUpsAnswer, Refused> {
    may_act_for(headers, Some(&member))?;
    if !well_formed_number(&member) {
        return Err(rejected(
            "INVALID_MEMBERSHIP_ID",
            "Send the membershipId as a member number.",
        ));
    }
    if sends_no_page(pairs) {
        read_from_money_service_until_copied(top_ups, &member).await?;
        let found = history::of_member(&top_ups.pool, &member, None, TOP_UPS_SHOWN)
            .await
            .map_err(not_read)?;
        return Ok(TopUpsAnswer::Whole(
            found.into_iter().map(TopUpDetail::from).collect(),
        ));
    }
    let page = HistoryPage::<String>::asked(pairs).map_err(Refused::Page)?;
    let before = page.before.clone().map(|mark| (mark.since, mark.id));
    if before.is_none() {
        read_from_money_service_until_copied(top_ups, &member).await?;
    }
    let found = history::of_member(&top_ups.pool, &member, before, page.one_more())
        .await
        .map_err(not_read)?;
    let listed = page.cut(found, |known: &Known| Mark {
        since: known.requested_at,
        id: known.request_id.clone(),
    });
    Ok(TopUpsAnswer::Paged(TopUpHistory {
        top_ups: listed.items.into_iter().map(TopUpDetail::from).collect(),
        next_before: listed.next_before,
    }))
}
