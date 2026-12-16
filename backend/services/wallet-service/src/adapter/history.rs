use outlast::outbox::BoxError;
use outlast::saga::Saga;
use serde_json::Value;
use sqlx::{FromRow, PgPool, PgTransaction};
use time::OffsetDateTime;

use super::top_up::{Review, Stage, TopUp, TopUpOrder, TopUpState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    Pending,
    Succeeded,
    Failed,
    RollbackUnconfirmed,
    ChargeRefusedButMoved,
}

impl Listed {
    const ALL: [Self; 5] = [
        Self::Pending,
        Self::Succeeded,
        Self::Failed,
        Self::RollbackUnconfirmed,
        Self::ChargeRefusedButMoved,
    ];

    pub fn code(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Succeeded => 1,
            Self::Failed => 2,
            Self::RollbackUnconfirmed => 3,
            Self::ChargeRefusedButMoved => 5,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
            Self::ChargeRefusedButMoved => "CHARGE_REFUSED_BUT_MOVED",
        }
    }

    pub fn settled(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name() == name)
    }

    pub fn of(stage: &Stage) -> Self {
        use Stage as S;
        match stage {
            S::CheckingMembership
            | S::CheckingAccount
            | S::Charging
            | S::AskingAboutCharge
            | S::Crediting
            | S::Voiding(_)
            | S::VoidingBeforeRollback
            | S::LedgerRefused { .. }
            | S::HoldingForReview {
                reason: Review::ChargeRefusedButMoved,
                ..
            } => Self::Pending,
            S::Recharged => Self::Succeeded,
            S::RollingBack { .. } | S::HoldingToAsk | S::Failed(_) | S::RolledBack => Self::Failed,
            S::ReviewNeeded {
                reason: Review::ChargeRefusedButMoved,
                ..
            } => Self::ChargeRefusedButMoved,
            S::Asking { .. }
            | S::Releasing
            | S::HoldingForReview { .. }
            | S::ReviewNeeded { .. } => Self::RollbackUnconfirmed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub request_id: String,
    pub member: String,
    pub amount: i64,
    pub status: Listed,
    pub requested_at: OffsetDateTime,
    pub copied: bool,
}

impl Known {
    pub fn asks_the_same_as(&self, order: &TopUpOrder) -> bool {
        (&self.request_id, &self.member, self.amount)
            == (&order.request_id, &order.member, order.amount)
    }
}

#[derive(FromRow)]
struct Row {
    request_id: String,
    membership_id: String,
    amount: i64,
    requested_at: OffsetDateTime,
    copied_status: Option<String>,
    state: Option<Value>,
}

impl Row {
    fn known(self) -> Result<Known, BoxError> {
        let (status, copied) = match (self.state, self.copied_status) {
            (Some(state), _) => (
                Listed::of(&serde_json::from_value::<TopUpState>(state)?.stage),
                false,
            ),
            (None, Some(copied)) => (
                Listed::named(&copied).ok_or_else(|| {
                    format!(
                        "the copied top-up {} has the status {copied}, which nobody knows",
                        self.request_id
                    )
                })?,
                true,
            ),
            (None, None) => {
                return Err(format!(
                    "the top-up {} has neither a saga nor a copied status",
                    self.request_id
                )
                .into());
            }
        };
        Ok(Known {
            request_id: self.request_id,
            member: self.membership_id,
            amount: self.amount,
            status,
            requested_at: self.requested_at,
            copied,
        })
    }
}

pub async fn opened(
    transaction: &mut PgTransaction<'_>,
    order: &TopUpOrder,
) -> Result<bool, sqlx::Error> {
    let opened = sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount) VALUES ($1, $2, $3) ON CONFLICT (request_id) DO NOTHING",
    )
    .bind(&order.request_id)
    .bind(&order.member)
    .bind(order.amount)
    .execute(&mut **transaction)
    .await?;
    Ok(opened.rows_affected() == 1)
}

pub async fn keep_those_started_without_a_row(
    pool: &PgPool,
    only: Option<&str>,
) -> Result<u64, sqlx::Error> {
    let kept = sqlx::query(
        "INSERT INTO top_up (request_id, membership_id, amount, requested_at) \
         SELECT saga.id, saga.state -> 'order' ->> 'member', (saga.state -> 'order' ->> 'amount')::bigint, saga.started_at \
         FROM outlast_saga saga \
         WHERE saga.kind = $1 AND ($2::text IS NULL OR saga.id = $2) \
         AND NOT EXISTS (SELECT 1 FROM top_up WHERE top_up.request_id = saga.id) \
         ON CONFLICT (request_id) DO NOTHING",
    )
    .bind(TopUp::KIND)
    .bind(only)
    .execute(pool)
    .await?;
    Ok(kept.rows_affected())
}

pub async fn find(pool: &PgPool, request_id: &str) -> Result<Option<Known>, BoxError> {
    if let Some(known) = stored(pool, request_id).await? {
        return Ok(Some(known));
    }
    if keep_those_started_without_a_row(pool, Some(request_id)).await? == 0 {
        return Ok(None);
    }
    stored(pool, request_id).await
}

async fn stored(pool: &PgPool, request_id: &str) -> Result<Option<Known>, BoxError> {
    sqlx::query_as::<_, Row>(
        "SELECT top_up.request_id, top_up.membership_id, top_up.amount, top_up.requested_at, top_up.copied_status, saga.state \
         FROM top_up LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = top_up.request_id \
         WHERE top_up.request_id = $2",
    )
    .bind(TopUp::KIND)
    .bind(request_id)
    .fetch_optional(pool)
    .await?
    .map(Row::known)
    .transpose()
}

pub async fn of_member(
    pool: &PgPool,
    member: &str,
    before: Option<(OffsetDateTime, String)>,
    shown: i64,
) -> Result<Vec<Known>, BoxError> {
    let (since, id) = before.unzip();
    sqlx::query_as::<_, Row>(
        "SELECT top_up.request_id, top_up.membership_id, top_up.amount, top_up.requested_at, top_up.copied_status, saga.state \
         FROM top_up LEFT JOIN outlast_saga saga ON saga.kind = $1 AND saga.id = top_up.request_id \
         WHERE top_up.membership_id = $2 \
         AND ($3::timestamptz IS NULL OR top_up.requested_at < $3 OR (top_up.requested_at = $3 AND top_up.request_id > $4)) \
         ORDER BY top_up.requested_at DESC, top_up.request_id LIMIT $5",
    )
    .bind(TopUp::KIND)
    .bind(member)
    .bind(since)
    .bind(id)
    .bind(shown)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(Row::known)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::super::ledger::LedgerStep;
    use super::super::top_up::Failure;
    use super::*;

    #[test]
    fn a_stage_is_listed_as_the_status_money_service_showed_for_it() {
        use Stage as S;
        let review = |reason| S::ReviewNeeded {
            attempts: 3,
            reason,
        };
        let holding = |reason| S::HoldingForReview {
            attempts: 3,
            reason,
        };
        let listed = [
            (S::CheckingMembership, Listed::Pending),
            (S::CheckingAccount, Listed::Pending),
            (S::Charging, Listed::Pending),
            (S::AskingAboutCharge, Listed::Pending),
            (S::Crediting, Listed::Pending),
            (S::Voiding(Failure::ChargeRefused), Listed::Pending),
            (S::VoidingBeforeRollback, Listed::Pending),
            (holding(Review::ChargeRefusedButMoved), Listed::Pending),
            (
                S::LedgerRefused {
                    step: LedgerStep::Credit,
                    error: "TOP_UP_STEP_REFUSED".to_owned(),
                },
                Listed::Pending,
            ),
            (S::Recharged, Listed::Succeeded),
            (S::RollingBack { sent: 1 }, Listed::Failed),
            (S::HoldingToAsk, Listed::Failed),
            (S::Failed(Failure::NoBankAccount), Listed::Failed),
            (S::RolledBack, Listed::Failed),
            (S::Asking { asked: 1 }, Listed::RollbackUnconfirmed),
            (S::Releasing, Listed::RollbackUnconfirmed),
            (holding(Review::RefundRefused), Listed::RollbackUnconfirmed),
            (review(Review::RefundRefused), Listed::RollbackUnconfirmed),
            (
                review(Review::RefundUnconfirmed),
                Listed::RollbackUnconfirmed,
            ),
            (
                review(Review::ChargeRefusedButMoved),
                Listed::ChargeRefusedButMoved,
            ),
        ];
        for (stage, status) in listed {
            assert_eq!(Listed::of(&stage), status, "{stage:?}");
        }
    }

    #[test]
    fn every_listed_status_is_read_back_by_its_name_and_has_the_code_of_money_service() {
        for status in Listed::ALL {
            assert_eq!(Listed::named(status.name()), Some(status));
        }
        assert_eq!(
            Listed::ALL.map(Listed::code),
            [0, 1, 2, 3, 5],
            "4 is VOIDED, which no list shows"
        );
        assert_eq!(Listed::named("VOIDED"), None);
    }
}
