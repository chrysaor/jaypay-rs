use std::time::Duration;

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use jaypay_id::PayoutPublicId;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use tokio::time::sleep;
use tracing::warn;

use super::{
    bank_evidence::{hold, proven, queue},
    ledger_contract::{Evidence, Ledger, Told},
    payout_attempt::Attempt,
};
use crate::domain::PayoutEvidence;

const LOOK_AGAIN: Duration = Duration::from_secs(30);
const TELL_WHAT_WAS_REFUSED_AGAIN: Duration = Duration::from_secs(60 * 60);

async fn look_again(
    db: &mut PgConnection,
    batch_id: PayoutPublicId,
    kind: PayoutEvidence,
    after: Duration,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_batch_delivery SET due_at = statement_timestamp() + make_interval(secs => $3)
         WHERE batch_id = $1 AND kind = $2 AND (kind <> 'HOLD' OR acknowledged_at IS NOT NULL)",
    )
    .bind(batch_id)
    .bind(kind.name())
    .bind(after.as_secs_f64())
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Clone)]
pub struct Delivery {
    database: Database,
    ledger: Ledger,
    zone: BusinessZone,
}

#[derive(FromRow)]
struct Due {
    batch_id: PayoutPublicId,
    kind: String,
    transaction_number: Option<i64>,
    of_the_account: Option<bool>,
    movement_number: Option<i64>,
    return_request_id: Option<String>,
}

impl Due {
    fn evidence(&self) -> Option<(PayoutEvidence, Evidence)> {
        let kind = PayoutEvidence::named(&self.kind)?;
        let evidence = match kind {
            PayoutEvidence::Movement => Evidence::Movement {
                transaction_number: self.transaction_number?,
            },
            PayoutEvidence::Refusal => Evidence::Refusal {
                transaction_number: self.transaction_number?,
                of_the_account: self.of_the_account?,
            },
            PayoutEvidence::Cancellation => Evidence::Cancellation {
                transaction_number: self.transaction_number?,
            },
            PayoutEvidence::Return => Evidence::Return {
                transaction_number: self.movement_number?,
                return_number: self.transaction_number?,
                return_request_id: self.return_request_id.clone()?,
            },
            PayoutEvidence::Hold => Evidence::Hold,
        };
        Some((kind, evidence))
    }
}

macro_rules! due {
    ($of:literal) => {
        concat!(
            "SELECT d.batch_id, d.kind, d.transaction_number, d.of_the_account, \
               (SELECT m.transaction_number FROM payout_batch_delivery m \
                WHERE m.batch_id = d.batch_id AND m.kind = 'MOVEMENT') AS movement_number, \
               (SELECT back.request_id FROM pretend_bank_received_transfer back \
                WHERE d.kind = 'RETURN' AND back.transaction_number = d.transaction_number) AS return_request_id \
             FROM payout_batch_delivery d JOIN payout_batch_attempt a USING (batch_id) \
             WHERE d.due_at <= statement_timestamp() AND ",
            $of,
            " AND (d.kind IN ('HOLD', 'MOVEMENT', 'RETURN') OR NOT EXISTS (SELECT FROM payout_batch_delivery h \
                   WHERE h.batch_id = d.batch_id AND h.kind = 'HOLD')) \
             ORDER BY d.due_at, d.batch_id LIMIT 1 FOR UPDATE OF a, d SKIP LOCKED"
        )
    };
}

impl Delivery {
    pub fn new(
        database: Database,
        metrics: Metrics,
        money: Url,
        zone: BusinessZone,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            database,
            ledger: Ledger::new(money, metrics)?,
            zone,
        })
    }

    pub async fn run(self) {
        loop {
            match self.deliver_once().await {
                Ok(true) => continue,
                Ok(false) => (),
                Err(_) => warn!("The payout evidence store was unavailable"),
            }
            sleep(Duration::from_secs(1)).await;
        }
    }

    pub async fn deliver_once(&self) -> Result<bool, sqlx::Error> {
        let returned = self.find_a_return().await?;
        let delivered = self.deliver().await?;
        let checked = self.check_a_closed_batch_again().await?;
        Ok(returned || delivered || checked)
    }

    async fn begin(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    async fn find_a_return(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let found: Option<(PayoutPublicId, String)> = sqlx::query_as(
            "SELECT a.batch_id, a.attempt_key
             FROM pretend_bank_return r
             JOIN payout_batch_delivery d ON d.transaction_number = r.original_number AND d.kind = 'MOVEMENT'
             JOIN payout_batch_attempt a USING (batch_id)
             WHERE d.acknowledged_at IS NOT NULL
               AND NOT EXISTS (SELECT FROM payout_batch_delivery k WHERE k.batch_id = a.batch_id
                               AND ((k.kind = 'HOLD' AND (k.acknowledged_at IS NULL
                                                          OR k.due_at > statement_timestamp()))
                                    OR (k.kind = 'RETURN' AND k.transaction_number = r.return_number)))
             ORDER BY r.return_number LIMIT 1 FOR UPDATE OF a SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((batch_id, attempt_key)) = found else {
            return Ok(false);
        };
        match proven(&mut tx, batch_id, PayoutEvidence::Return, &self.zone).await? {
            Some(number) => {
                queue(&mut tx, batch_id, PayoutEvidence::Return, number, None).await?;
            }
            None => {
                self.hold(&mut tx, &attempt_key).await?;
                look_again(&mut tx, batch_id, PayoutEvidence::Hold, LOOK_AGAIN).await?;
            }
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn deliver(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let due: Option<Due> = sqlx::query_as(due!("d.acknowledged_at IS NULL"))
            .fetch_optional(&mut *tx)
            .await?;
        let Some(due) = due else {
            return Ok(false);
        };
        let Some(attempt) = Attempt::lock(&mut tx, due.batch_id).await? else {
            return Ok(false);
        };
        let Some((kind, evidence)) = due.evidence() else {
            return Ok(false);
        };
        if !self.still_proven(&mut tx, &due, kind).await? {
            self.hold(&mut tx, &attempt.attempt_key).await?;
            look_again(&mut tx, due.batch_id, kind, LOOK_AGAIN).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let generation: i64 = sqlx::query_scalar(
            "UPDATE payout_batch_delivery SET generation = generation + 1,
                due_at = statement_timestamp() + interval '30 seconds'
             WHERE batch_id = $1 AND kind = $2 RETURNING generation",
        )
        .bind(due.batch_id)
        .bind(&due.kind)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        match self.ledger.tell(&attempt, evidence).await {
            Told::Taken => self.finish(&due, kind, generation, true).await?,
            Told::Contradicted if kind != PayoutEvidence::Hold => {
                self.finish(&due, kind, generation, false).await?;
            }
            Told::Contradicted | Told::Unanswered => warn!(
                kind = kind.name(),
                "The ledger did not acknowledge the payout evidence, the same evidence is due again"
            ),
        }
        Ok(true)
    }

    async fn finish(
        &self,
        due: &Due,
        kind: PayoutEvidence,
        generation: i64,
        taken: bool,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.begin().await?;
        let Some(attempt) = Attempt::lock(&mut tx, due.batch_id).await? else {
            return Ok(());
        };
        let current = sqlx::query(
            "UPDATE payout_batch_delivery
             SET acknowledged_at = CASE WHEN $4 THEN statement_timestamp() END
             WHERE batch_id = $1 AND kind = $2 AND generation = $3 AND acknowledged_at IS NULL",
        )
        .bind(due.batch_id)
        .bind(&due.kind)
        .bind(generation)
        .bind(taken)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if current && !(taken && self.still_proven(&mut tx, due, kind).await?) {
            self.hold(&mut tx, &attempt.attempt_key).await?;
        }
        if current && !taken {
            look_again(&mut tx, due.batch_id, kind, TELL_WHAT_WAS_REFUSED_AGAIN).await?;
        }
        tx.commit().await
    }

    async fn check_a_closed_batch_again(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let closed: Option<Due> = sqlx::query_as(due!(
            "d.acknowledged_at IS NOT NULL AND d.kind IN ('REFUSAL', 'CANCELLATION')"
        ))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(closed) = closed else {
            return Ok(false);
        };
        let Some((kind, _)) = closed.evidence() else {
            return Ok(false);
        };
        if self.still_proven(&mut tx, &closed, kind).await? {
            look_again(&mut tx, closed.batch_id, kind, LOOK_AGAIN).await?;
        } else if let Some(attempt) = Attempt::lock(&mut tx, closed.batch_id).await? {
            self.hold(&mut tx, &attempt.attempt_key).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn still_proven(
        &self,
        db: &mut PgConnection,
        due: &Due,
        kind: PayoutEvidence,
    ) -> Result<bool, sqlx::Error> {
        Ok(kind == PayoutEvidence::Hold
            || proven(db, due.batch_id, kind, &self.zone).await? == due.transaction_number)
    }

    async fn hold(&self, db: &mut PgConnection, attempt_key: &str) -> Result<(), sqlx::Error> {
        warn!(
            attempt_key,
            "The bank evidence of a payout batch contradicts itself or the ledger, so the batch is held"
        );
        hold(db, attempt_key).await
    }
}
