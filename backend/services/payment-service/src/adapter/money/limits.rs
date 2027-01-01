use jaypay_common::http_client::Method;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tracing::warn;

use super::{ByStaff, MoneyService, read};
use crate::{
    application::PayoutLimits,
    domain::{
        Asked, Currency, MembershipId,
        payout_limit::{
            ChangeByOnePerson, ChangeByTwoLogins, LimitChange, LimitChanges, LimitChangesAsked,
            LimitCommand, PayoutLimit,
        },
    },
};

const LIMIT_OF_A_MERCHANT: &str = "/ledger/payout-limits/merchants/{merchantId}";
const CHANGES: &str = "/ledger/payout-limits/changes";
const REFUSES_WITH: [StatusCode; 4] = [
    StatusCode::BAD_REQUEST,
    StatusCode::FORBIDDEN,
    StatusCode::CONFLICT,
    StatusCode::SERVICE_UNAVAILABLE,
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangeSent<'a> {
    command_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    maximum: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    to_default: bool,
    expected_maximum: Option<i64>,
    #[serde(flatten)]
    by: ByStaff<'a>,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitTold {
    merchant_id: String,
    currency: String,
    applied: i64,
    own: Option<i64>,
    default: i64,
    largest_by_one_person: i64,
    smaller_total: i64,
}

#[derive(Deserialize)]
#[serde(
    tag = "by",
    rename_all = "SCREAMING_SNAKE_CASE",
    rename_all_fields = "camelCase"
)]
enum ChangeTold {
    OnePerson {
        change_number: i64,
        command_key: String,
        merchant_id: String,
        currency: String,
        own_before: Option<i64>,
        own_after: Option<i64>,
        default_then: i64,
        staff: String,
        reason_code: String,
        reason: String,
        reference: Option<String>,
        changed_at: String,
    },
    TwoLogins {
        request_key: String,
        version: i64,
        merchant_id: String,
        currency: String,
        own_before: Option<i64>,
        own_after: i64,
        requested_by: String,
        approved_by: String,
        reason: String,
        reference: String,
        changed_at: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesTold {
    changes: Vec<ChangeTold>,
    next_before: Option<String>,
}

impl LimitTold {
    fn of(self, merchant: &MembershipId) -> Option<PayoutLimit> {
        Some(PayoutLimit {
            merchant: MembershipId::parse(&self.merchant_id)
                .filter(|told| told.number() == merchant.number())?,
            currency: Currency::parse(&self.currency)?,
            applied: self.applied,
            own: self.own,
            default: self.default,
            largest_by_one_person: self.largest_by_one_person,
            smaller_total: self.smaller_total,
        })
    }
}

impl ChangeTold {
    fn read(self) -> Option<LimitChange> {
        Some(match self {
            Self::OnePerson {
                change_number,
                command_key,
                merchant_id,
                currency,
                own_before,
                own_after,
                default_then,
                staff,
                reason_code,
                reason,
                reference,
                changed_at,
            } => LimitChange::OnePerson(ChangeByOnePerson {
                number: change_number,
                key: command_key,
                merchant: MembershipId::parse(&merchant_id)?,
                currency: Currency::parse(&currency)?,
                own_before,
                own_after,
                default_then,
                staff,
                reason_code,
                reason,
                reference,
                changed_at,
            }),
            Self::TwoLogins {
                request_key,
                version,
                merchant_id,
                currency,
                own_before,
                own_after,
                requested_by,
                approved_by,
                reason,
                reference,
                changed_at,
            } => LimitChange::TwoLogins(ChangeByTwoLogins {
                key: request_key,
                version,
                merchant: MembershipId::parse(&merchant_id)?,
                currency: Currency::parse(&currency)?,
                own_before,
                own_after,
                requested_by,
                approved_by,
                reason,
                reference,
                changed_at,
            }),
        })
    }

    fn of(self, command: &LimitCommand) -> Option<ChangeByOnePerson> {
        match self.read()? {
            LimitChange::OnePerson(change) => change.is_of(command).then_some(change),
            LimitChange::TwoLogins(_) => None,
        }
    }
}

impl ChangesTold {
    fn read(self) -> Option<LimitChanges> {
        Some(LimitChanges {
            changes: self
                .changes
                .into_iter()
                .map(ChangeTold::read)
                .collect::<Option<_>>()?,
            next_before: self.next_before,
        })
    }
}

impl MoneyService {
    async fn limits_asked<T: DeserializeOwned, U>(
        &self,
        route: &'static str,
        variables: &[&str],
        query: &[(&str, &str)],
        change: Option<&ChangeSent<'_>>,
        told: impl FnOnce(T) -> Option<U>,
    ) -> Asked<U> {
        let method = match change {
            Some(_) => Method::POST,
            None => Method::GET,
        };
        let reply = self
            .direct_client
            .exchange(
                method,
                &self.base,
                route,
                variables,
                |builder| match change {
                    Some(change) => builder.json(change),
                    None => builder.query(query),
                },
            )
            .await;
        let reply = match reply {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(route, error = %unanswered, "money-service did not answer about the payout limits");
                return Asked::NotAnswered;
            }
        };
        if REFUSES_WITH.contains(&reply.status)
            && let Ok(refusal) = serde_json::from_slice::<Refusal>(&reply.body)
        {
            return Asked::Refused {
                status: reply.status.as_u16(),
                error: refusal.error,
                message: refusal.message,
            };
        }
        let answer = reply
            .status
            .is_success()
            .then(|| serde_json::from_slice::<T>(&reply.body).ok())
            .flatten()
            .and_then(told);
        if answer.is_none() {
            warn!(
                route,
                status = reply.status.as_u16(),
                "money-service answered about the payout limits in a form that is not read"
            );
        }
        read(Asked::Answered(answer))
    }
}

impl PayoutLimits for MoneyService {
    async fn limit_of(&self, merchant: &MembershipId) -> Asked<PayoutLimit> {
        self.limits_asked(
            LIMIT_OF_A_MERCHANT,
            &[&merchant.number().to_string()],
            &[],
            None,
            |told: LimitTold| told.of(merchant),
        )
        .await
    }

    async fn change_limit(&self, command: &LimitCommand) -> Asked<ChangeByOnePerson> {
        self.limits_asked(
            LIMIT_OF_A_MERCHANT,
            &[&command.merchant.number().to_string()],
            &[],
            Some(&ChangeSent {
                command_key: command.key.as_str(),
                maximum: command.own,
                to_default: command.own.is_none(),
                expected_maximum: command.seen,
                by: ByStaff::of(&command.by),
            }),
            |told: ChangeTold| told.of(command),
        )
        .await
    }

    async fn limit_changes(&self, asked: &LimitChangesAsked) -> Asked<LimitChanges> {
        let size = asked.size.to_string();
        let merchant = asked
            .merchant
            .as_ref()
            .map(|merchant| merchant.number().to_string());
        let mut query = vec![("size", size.as_str())];
        if let Some(before) = &asked.before {
            query.push(("before", before));
        }
        if let Some(merchant) = &merchant {
            query.push(("merchantId", merchant));
        }
        self.limits_asked(CHANGES, &[], &query, None, ChangesTold::read)
            .await
    }
}
