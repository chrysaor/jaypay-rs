use money_service::application::{Held, TopUpAnswer, TopUpCommand, TopUpStep, carry_top_up};

use super::{Money, Postgres, new_request_id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Running,
    Credited,
    FailedWithoutAnAccount,
    FailedBeforeTheBank,
    Refused,
    RolledBack,
    RefundUnconfirmed,
    ChargeRefusedButMoved,
}

impl Left {
    pub const ENDED: [Self; 7] = [
        Self::Credited,
        Self::FailedWithoutAnAccount,
        Self::FailedBeforeTheBank,
        Self::Refused,
        Self::RolledBack,
        Self::RefundUnconfirmed,
        Self::ChargeRefusedButMoved,
    ];

    pub fn status(self) -> &'static str {
        match self {
            Self::Running => "PENDING",
            Self::Credited => "SUCCEEDED",
            Self::FailedWithoutAnAccount
            | Self::FailedBeforeTheBank
            | Self::Refused
            | Self::RolledBack => "FAILED",
            Self::RefundUnconfirmed => "ROLLBACK_UNCONFIRMED",
            Self::ChargeRefusedButMoved => "CHARGE_REFUSED_BUT_MOVED",
        }
    }

    pub fn in_review(self) -> bool {
        self.review().is_some()
    }

    fn steps(self) -> &'static [TopUpStep] {
        match self {
            Self::Running => &[],
            Self::Credited => &[TopUpStep::Credit],
            Self::FailedWithoutAnAccount
            | Self::FailedBeforeTheBank
            | Self::Refused
            | Self::RolledBack => &[TopUpStep::Void],
            Self::RefundUnconfirmed => &[TopUpStep::Void, TopUpStep::Hold(Held::RefundUnconfirmed)],
            Self::ChargeRefusedButMoved => &[TopUpStep::Hold(Held::RefusedCharge)],
        }
    }

    fn saga(self) -> Option<(&'static str, i32)> {
        match self {
            Self::Running | Self::FailedWithoutAnAccount => None,
            Self::Credited => Some(("Recharged", 4)),
            Self::FailedBeforeTheBank => Some(("Failed", 2)),
            Self::Refused => Some(("Failed", 4)),
            Self::RolledBack => Some(("RolledBack", 7)),
            Self::RefundUnconfirmed => Some(("ReviewNeeded", 7)),
            Self::ChargeRefusedButMoved => Some(("ReviewNeeded", 4)),
        }
    }

    fn review(self) -> Option<(i32, &'static str)> {
        match self {
            Self::RefundUnconfirmed => Some((1, "The bank refused the refund")),
            Self::ChargeRefusedButMoved => Some((0, "CHARGE_REFUSED_BUT_MOVED")),
            _ => None,
        }
    }
}

pub async fn left(money: &Money, member: &str, amount: i64, left: Left) -> String {
    let request_id = new_request_id();
    left_as(money, &request_id, member, amount, left).await;
    request_id
}

pub async fn forgotten(money: &Money, member: &str, amount: i64, ended: Left) -> String {
    let request_id = left(money, member, amount, ended).await;
    sqlx::query("DELETE FROM outlast_saga WHERE kind = 'recharge' AND id = $1")
        .bind(&request_id)
        .execute(money.owner.pool())
        .await
        .unwrap();
    request_id
}

pub async fn left_as(money: &Money, request_id: &str, member: &str, amount: i64, left: Left) {
    if left == Left::Running {
        running(money, request_id, member, amount).await;
    }
    for step in left.steps() {
        let mut transaction = money.database.begin().await.unwrap();
        let carried = carry_top_up(
            &mut *transaction,
            &TopUpCommand::new(*step, request_id, member, amount),
        )
        .await
        .unwrap();
        assert!(
            matches!(carried, TopUpAnswer::Now(_)),
            "{step:?} {carried:?}"
        );
        transaction.commit().await.unwrap();
    }
    if let Some((attempts, error)) = left.review() {
        let marked = sqlx::query(
            "UPDATE wallet_change SET review_needed_at = now(), review_attempts = $2, review_error = $3 \
             WHERE request_id = $1 AND review_needed_at IS NULL",
        )
        .bind(request_id)
        .bind(attempts)
        .bind(error)
        .execute(money.owner.pool())
        .await
        .unwrap();
        assert_eq!(marked.rows_affected(), 1, "{request_id}");
    }
    if let Some((state, version)) = left.saga() {
        sqlx::query(
            "INSERT INTO outlast_saga (kind, id, state, version, ended_at) \
             VALUES ('recharge', $1, to_jsonb($2::text), $3, now())",
        )
        .bind(request_id)
        .bind(state)
        .bind(version)
        .execute(money.owner.pool())
        .await
        .unwrap();
    }
    let status: String =
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(request_id)
            .fetch_one(money.owner.pool())
            .await
            .unwrap();
    assert_eq!(status, left.status(), "{request_id}");
}

async fn running(money: &Money, request_id: &str, member: &str, amount: i64) {
    sqlx::query(
        "WITH started AS (\
           INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
           VALUES ($1, $2::bigint, 'INCREASE', $3, 'PENDING', now())) \
         INSERT INTO outlast_saga (kind, id, state, version) \
         VALUES ('recharge', $1, jsonb_build_object('CheckingMembership', jsonb_build_object(\
           'recharge_id', $1, 'member', $2, 'amount', $3, 'bank_name', 'jay-bank', \
           'bank_account', '1002-' || $2, 'trace', jsonb_build_object())), 1)",
    )
    .bind(request_id)
    .bind(member)
    .bind(amount)
    .execute(money.owner.pool())
    .await
    .unwrap();
}

const NEVER_RETIRED: &str = "\
WITH born AS (DELETE FROM top_up_retirement WHERE method = 'FRESH_INSTALL' RETURNING 1) \
UPDATE top_up_admission SET closed_at = NULL, closed_by = NULL WHERE EXISTS (SELECT 1 FROM born)";
const CLOSED: &str = "\
UPDATE top_up_admission SET closed_at = now(), closed_by = 'money-service' WHERE closed_at IS NULL";

pub async fn never_retired_in(postgres: &Postgres) {
    sqlx::query(NEVER_RETIRED)
        .execute(postgres.owner().await.pool())
        .await
        .unwrap();
}

pub async fn never_retired() -> Money {
    let postgres = Postgres::start().await;
    never_retired_in(&postgres).await;
    Money::start_on(postgres).await
}

pub async fn closed_and_not_retired() -> Money {
    let money = never_retired().await;
    money.execute(CLOSED).await;
    money
}
