use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{
    body,
    database::Database,
    error::default_error,
    paging::KeyPage,
    staff::{self, ReasonSent},
};
use serde::Serialize;
use tracing::info;

use super::{
    banking::BankingService,
    persistence::{failed, record},
};
use crate::{
    application::{
        StoreFailed,
        members_of_before::{Checked, Finding, MembersOfBefore, Page, Turned, ValidMembers},
    },
    domain::{ChangedBy, FieldChange, MembershipId, StaffReason},
};

pub const ROUTE: &str = "/memberships/members-of-before/bank-account-checks";

pub struct PgValidMembers {
    database: Database,
}

impl PgValidMembers {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

impl ValidMembers for PgValidMembers {
    async fn after(
        &self,
        after: Option<MembershipId>,
        limit: i64,
    ) -> Result<Vec<MembershipId>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT membership_id FROM membership WHERE is_valid \
             AND ($1::bigint IS NULL OR membership_id > $1) ORDER BY membership_id LIMIT $2",
        )
        .bind(after.map(MembershipId::number))
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(ids.into_iter().map(MembershipId::new).collect())
    }

    async fn turn(
        &self,
        id: MembershipId,
        change: &FieldChange,
        by: &ChangedBy,
    ) -> Result<bool, StoreFailed> {
        let valid = change.after.as_deref() == Some("true");
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let turned = sqlx::query(
            "UPDATE membership SET is_valid = $2 WHERE membership_id = $1 AND is_valid <> $2",
        )
        .bind(id.number())
        .bind(valid)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?
        .rows_affected()
            == 1;
        if turned {
            record(&mut transaction, id, std::slice::from_ref(change), by).await?;
            transaction.commit().await.map_err(failed)?;
        }
        Ok(turned)
    }
}

type Checks = MembersOfBefore<PgValidMembers, BankingService>;

pub fn routes(checks: Arc<Checks>) -> Router {
    Router::new()
        .route(ROUTE, get(count).post(bring_in_line))
        .with_state(checks)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    membership_id: String,
    finding: &'static str,
    valid: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    checked: usize,
    confirmed: usize,
    without_a_bank_account: usize,
    refused_by_the_bank: usize,
    not_answered: usize,
    turned_off: usize,
    valid_again: usize,
    members: Vec<Found>,
    next_after: Option<String>,
}

impl From<Page> for Answer {
    fn from(page: Page) -> Self {
        let count = |counted: fn(&Checked) -> bool| {
            page.members.iter().filter(|member| counted(member)).count()
        };
        Self {
            checked: page.members.len(),
            confirmed: count(|member| member.finding == Finding::Confirmed),
            without_a_bank_account: count(|member| member.finding == Finding::NoBankAccount),
            refused_by_the_bank: count(|member| matches!(member.finding, Finding::Refused(_))),
            not_answered: count(|member| member.finding == Finding::NotAnswered),
            turned_off: count(|member| member.turned != Turned::Not),
            valid_again: count(|member| member.turned == Turned::OffAndValidAgain),
            members: page
                .members
                .iter()
                .filter(|member| member.finding != Finding::Confirmed)
                .map(|member| Found {
                    membership_id: member.id.to_string(),
                    finding: member.finding.name(),
                    valid: member.valid,
                })
                .collect(),
            next_after: page.next_after.map(|id| id.to_string()),
        }
    }
}

fn page_asked(headers: &HeaderMap, pairs: &[(String, String)]) -> Result<KeyPage, Box<Response>> {
    if !staff::names_staff(headers) {
        return Err(Box::new(
            staff::STAFF_NOT_NAMED.answer(StatusCode::FORBIDDEN),
        ));
    }
    KeyPage::asked(pairs)
}

async fn count(
    State(checks): State<Arc<Checks>>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    let page = match page_asked(&headers, &pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    match checks
        .count(page.after.map(MembershipId::new), page.size)
        .await
    {
        Ok(counted) => Json(Answer::from(counted)).into_response(),
        Err(StoreFailed) => default_error(StatusCode::INTERNAL_SERVER_ERROR, uri.path()),
    }
}

async fn bring_in_line(
    State(checks): State<Arc<Checks>>,
    uri: Uri,
    headers: HeaderMap,
    Query(pairs): Query<Vec<(String, String)>>,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let page = match page_asked(&headers, &pairs) {
        Ok(page) => page,
        Err(refused) => return *refused,
    };
    let sent: ReasonSent = match body::read(&headers, &body) {
        Ok(sent) => sent,
        Err(refused) => return refused.answer(path),
    };
    let reason = match staff::staff_reason(sent, &headers) {
        Ok(reason) => reason,
        Err(refused) => return *refused,
    };
    let staff = StaffReason {
        code: reason.code.to_owned(),
        note: reason.note,
        reference: reason.reference,
        staff: reason.staff,
    };
    match checks
        .bring_in_line(page.after.map(MembershipId::new), page.size, &staff)
        .await
    {
        Ok(checked) => {
            let answer = Answer::from(checked);
            info!(
                staff = staff.staff,
                after = page.after,
                checked = answer.checked,
                turned_off = answer.turned_off,
                valid_again = answer.valid_again,
                not_answered = answer.not_answered,
                "A page of the members of before was checked against their bank accounts"
            );
            Json(answer).into_response()
        }
        Err(StoreFailed) => default_error(StatusCode::INTERNAL_SERVER_ERROR, path),
    }
}
