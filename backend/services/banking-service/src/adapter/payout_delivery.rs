use std::time::Duration;

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use jaypay_id::PayoutPublicId;
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use tokio::time::sleep;
use tracing::warn;

use super::{
    bank_evidence::{hold, proven, queue, still_not_sent},
    ledger_contract::{Evidence, Ledger, Told},
    payout_attempt::Attempt,
};
use crate::domain::{HoldCause, PayoutEvidence, SentBack};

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
    hold_number: i64,
    sent_back: Option<String>,
    cancelled_number: Option<i64>,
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
            PayoutEvidence::NotSent => Evidence::NotSent,
            PayoutEvidence::Return => Evidence::Return {
                transaction_number: self.movement_number?,
                return_number: self.transaction_number?,
                return_request_id: self.return_request_id.clone()?,
            },
            PayoutEvidence::Hold => Evidence::Hold {
                hold_number: self.hold_number,
                sent_back: SentBack::named(self.sent_back.as_deref()?)?,
                cancelled_number: self.cancelled_number,
            },
        };
        Some((kind, evidence))
    }
}

macro_rules! due {
    ($of:literal) => {
        concat!(
            "SELECT d.batch_id, d.kind, d.hold_number, d.sent_back, d.cancelled_number, d.transaction_number, \
               d.of_the_account, \
               (SELECT m.transaction_number FROM payout_batch_delivery m \
                WHERE m.batch_id = d.batch_id AND m.kind = 'MOVEMENT') AS movement_number, \
               (SELECT back.request_id FROM pretend_bank_received_transfer back \
                WHERE d.kind = 'RETURN' AND back.transaction_number = d.transaction_number) AS return_request_id \
             FROM payout_batch_delivery d JOIN payout_batch_attempt a USING (batch_id) \
             WHERE d.due_at <= statement_timestamp() AND ",
            $of,
            " ORDER BY d.due_at, d.batch_id, d.hold_number LIMIT 1 FOR UPDATE OF a, d SKIP LOCKED"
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
        let asked = self.check_a_cancel_again().await?;
        Ok(returned || delivered || checked || asked)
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
                queue(
                    &mut tx,
                    batch_id,
                    PayoutEvidence::Return,
                    Some(number),
                    None,
                )
                .await?;
            }
            None => {
                hold(
                    &mut tx,
                    &attempt_key,
                    HoldCause::ReturnNotProven,
                    &self.zone,
                )
                .await?;
                look_again(&mut tx, batch_id, PayoutEvidence::Hold, LOOK_AGAIN).await?;
            }
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn deliver(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let due: Option<Due> = sqlx::query_as(due!(
            "d.acknowledged_at IS NULL \
             AND (d.kind IN ('HOLD', 'MOVEMENT', 'RETURN') OR NOT EXISTS (SELECT FROM payout_batch_delivery h \
                  WHERE h.batch_id = d.batch_id AND h.kind = 'HOLD'))"
        ))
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
            hold(
                &mut tx,
                &attempt.attempt_key,
                HoldCause::NoLongerProven,
                &self.zone,
            )
            .await?;
            look_again(&mut tx, due.batch_id, kind, LOOK_AGAIN).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let generation: i64 = sqlx::query_scalar(
            "UPDATE payout_batch_delivery SET generation = generation + 1,
                due_at = statement_timestamp() + interval '30 seconds'
             WHERE batch_id = $1 AND kind = $2 AND hold_number = $3 RETURNING generation",
        )
        .bind(due.batch_id)
        .bind(&due.kind)
        .bind(due.hold_number)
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
             WHERE batch_id = $1 AND kind = $2 AND generation = $3 AND acknowledged_at IS NULL
               AND hold_number = $5",
        )
        .bind(due.batch_id)
        .bind(&due.kind)
        .bind(generation)
        .bind(taken)
        .bind(due.hold_number)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if current && !taken {
            hold(
                &mut tx,
                &attempt.attempt_key,
                HoldCause::RefusedByTheLedger,
                &self.zone,
            )
            .await?;
        } else if current && !self.still_proven(&mut tx, due, kind).await? {
            hold(
                &mut tx,
                &attempt.attempt_key,
                HoldCause::NoLongerProven,
                &self.zone,
            )
            .await?;
        }
        if current && !taken {
            look_again(&mut tx, due.batch_id, kind, TELL_WHAT_WAS_REFUSED_AGAIN).await?;
        }
        tx.commit().await
    }

    async fn check_a_closed_batch_again(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let closed: Option<Due> = sqlx::query_as(due!(
            "d.acknowledged_at IS NOT NULL AND d.kind IN ('REFUSAL', 'CANCELLATION', 'NOT_SENT')"
        ))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(closed) = closed else {
            return Ok(false);
        };
        let Some((kind, _)) = closed.evidence() else {
            return Ok(false);
        };
        if !self.still_proven(&mut tx, &closed, kind).await?
            && let Some(attempt) = Attempt::lock(&mut tx, closed.batch_id).await?
        {
            hold(
                &mut tx,
                &attempt.attempt_key,
                HoldCause::NoLongerProven,
                &self.zone,
            )
            .await?;
        }
        look_again(&mut tx, closed.batch_id, kind, LOOK_AGAIN).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn check_a_cancel_again(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.begin().await?;
        let asked: Option<(PayoutPublicId, String)> = sqlx::query_as(
            "SELECT a.batch_id, a.attempt_key
             FROM payout_batch_attempt a JOIN payout_batch_delivery d USING (batch_id)
             WHERE d.kind = 'HOLD' AND d.acknowledged_at IS NOT NULL AND d.due_at <= statement_timestamp()
               AND d.hold_number = (SELECT max(last.hold_number) FROM payout_batch_delivery last
                                    WHERE last.batch_id = a.batch_id AND last.kind = 'HOLD')
               AND EXISTS (SELECT FROM payout_batch_cancel_request c WHERE c.batch_id = a.batch_id)
               AND NOT EXISTS (SELECT FROM payout_batch_delivery m
                               WHERE m.batch_id = a.batch_id AND m.kind = 'MOVEMENT')
             ORDER BY d.due_at, a.batch_id LIMIT 1 FOR UPDATE OF a, d SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((batch_id, attempt_key)) = asked else {
            return Ok(false);
        };
        hold(&mut tx, &attempt_key, HoldCause::NoLongerProven, &self.zone).await?;
        look_again(&mut tx, batch_id, PayoutEvidence::Hold, LOOK_AGAIN).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn still_proven(
        &self,
        db: &mut PgConnection,
        due: &Due,
        kind: PayoutEvidence,
    ) -> Result<bool, sqlx::Error> {
        match kind {
            PayoutEvidence::Hold => Ok(true),
            PayoutEvidence::NotSent => still_not_sent(db, due.batch_id).await,
            _ => Ok(proven(db, due.batch_id, kind, &self.zone).await? == due.transaction_number),
        }
    }
}
