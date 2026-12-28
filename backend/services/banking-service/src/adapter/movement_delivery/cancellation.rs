use serde::Serialize;
use sqlx::{PgConnection, types::Uuid};

use super::{Delivery, Receipt, Terms};
use crate::{
    AMOUNT_MAX, COMPANY_BANK_ACCOUNT_NUMBER,
    adapter::{
        bank_evidence::{closing_in, hold_cancellation},
        payout_attempt::Fence,
    },
    domain::PayoutClosing,
};

#[derive(sqlx::FromRow)]
struct Claim {
    #[sqlx(flatten)]
    terms: Terms,
    transaction_number: i64,
    control_incarnation: Uuid,
    control_revision: i64,
    obligation_revision: i64,
    outcome: String,
    held: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Cancellation<'a> {
    #[serde(flatten)]
    receipt: Receipt<'a>,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
}

impl Claim {
    async fn proven(&self, db: &mut PgConnection) -> Result<bool, sqlx::Error> {
        let attempt = self.terms.attempt();
        if attempt.attempt_key != format!("settlement-{}", attempt.payment_id)
            || !(1..=AMOUNT_MAX).contains(&attempt.amount)
        {
            return Ok(false);
        }
        let fence = Fence {
            incarnation: self.control_incarnation,
            revision: self.control_revision,
            obligation_revision: self.obligation_revision,
        };
        let Some(closing) = PayoutClosing::named(&self.outcome) else {
            return Ok(false);
        };
        Ok(closing_in(
            db,
            &attempt,
            COMPANY_BANK_ACCOUNT_NUMBER,
            Some(fence),
            closing,
        )
        .await?
        .is_some_and(|proof| proof.transaction_number() == self.transaction_number))
    }

    fn receipt(&self, closing: PayoutClosing) -> Cancellation<'_> {
        Cancellation {
            receipt: Receipt {
                attempt: self.terms.hold(),
                transaction_number: self.transaction_number.to_string(),
                outcome: closing.name(),
                return_number: None,
            },
            control_incarnation: self.control_incarnation.to_string(),
            control_revision: self.control_revision,
            obligation_revision: self.obligation_revision,
        }
    }
}

impl Delivery {
    pub(super) async fn deliver_cancellation(&self) -> Result<bool, sqlx::Error> {
        let delivered = self.process_cancellation(false).await?;
        let rechecked = self.process_cancellation(true).await?;
        Ok(delivered || rechecked)
    }

    async fn process_cancellation(&self, recheck: bool) -> Result<bool, sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let claim = sqlx::query_as::<_, Claim>(
            "SELECT *, state = 'HELD' AS held FROM payout_cancellation_delivery
             WHERE (state = 'ACKNOWLEDGED') = $1
               AND due_at <= statement_timestamp() AND hold_acknowledged_at IS NULL
             ORDER BY due_at, attempt_key LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .bind(recheck)
        .fetch_optional(&mut *tx)
        .await;
        let claim = match claim {
            Ok(Some(claim)) => claim,
            Ok(None) => {
                tx.rollback().await?;
                return Ok(false);
            }
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("40001") => {
                tx.rollback().await?;
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let key = &claim.terms.attempt_key;
        if !claim.held && !claim.proven(&mut tx).await? {
            hold_cancellation(&mut tx, key).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let generation: i64 = sqlx::query_scalar(
            "UPDATE payout_cancellation_delivery
             SET generation = generation + CASE WHEN state = 'ACKNOWLEDGED' THEN 0 ELSE 1 END,
                 due_at = statement_timestamp() + interval '30 seconds'
             WHERE attempt_key = $1 RETURNING generation",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if recheck {
            return Ok(true);
        }
        if claim.held {
            if self
                .submit("/ledger/payouts/evidence-holds", &claim.terms.hold())
                .await
                == Some(true)
            {
                sqlx::query(
                    "UPDATE payout_cancellation_delivery SET hold_acknowledged_at = statement_timestamp()
                     WHERE attempt_key = $1 AND generation = $2 AND state = 'HELD'
                       AND hold_acknowledged_at IS NULL",
                )
                .bind(key)
                .bind(generation)
                .execute(self.database.pool())
                .await?;
            }
            return Ok(true);
        }
        let Some(closing) = PayoutClosing::named(&claim.outcome) else {
            return Ok(true);
        };
        let Some(acknowledged) = self
            .submit("/ledger/payouts/cancellations", &claim.receipt(closing))
            .await
        else {
            return Ok(true);
        };
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let accepted = acknowledged && claim.proven(&mut tx).await?;
        sqlx::query(
            "UPDATE payout_cancellation_delivery SET
                state = CASE WHEN $4 THEN 'ACKNOWLEDGED' ELSE 'HELD' END,
                acknowledged_at = CASE WHEN $5 THEN statement_timestamp() END,
                hold_queued_at = CASE WHEN NOT $4 THEN statement_timestamp() END,
                due_at = CASE WHEN $4 THEN due_at ELSE statement_timestamp() END
             WHERE attempt_key = $1 AND generation = $2 AND transaction_number = $3
               AND state = 'PENDING'",
        )
        .bind(key)
        .bind(generation)
        .bind(claim.transaction_number)
        .bind(accepted)
        .bind(acknowledged)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}
