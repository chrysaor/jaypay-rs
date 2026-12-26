use sqlx::{FromRow, Postgres, Transaction};
use tracing::warn;

use super::{LedgerPass, Looked, Pass, Stepped};
use crate::adapter::{
    ledger::{PAYMENTS_ASKED_AT_ONCE, REFUNDS_ASKED_AT_ONCE},
    payment_reads::read_after,
    refund_reads::read_refunds_after,
};

pub(super) const PAYOUTS_NOT_TOLD: &str = "the ledger did not tell the payouts of the payments";

const READING: &str = "SELECT lap.lap_id, lap.payments_until, lap.payments_read_to, lap.refunds_until, lap.refunds_read_to, \
         (lap.ended_at IS NOT NULL OR now() >= pass.lap_read_since + make_interval(secs => $2) \
             OR now() >= pass.started_at + make_interval(secs => $3)) AS reads_no_more \
     FROM payment_ledger_pass pass JOIN payment_ledger_lap lap USING (lap_id) WHERE pass.pass_id = $1";

const TO_BEGIN: &str = "SELECT (SELECT lap_id FROM payment_ledger_lap WHERE ended_at IS NULL) AS open, \
         now() >= started_at + make_interval(secs => $2) AS too_old \
     FROM payment_ledger_pass WHERE pass_id = $1";

const BEGIN: &str = "INSERT INTO payment_ledger_lap (payments_until, refunds_until) VALUES ($1, $2) RETURNING lap_id";

const READ_BY_THE_PASS: &str = concat!(
    "UPDATE payment_ledger_pass SET lap_id = $2, lap_read_since = now() WHERE pass_id = $1 RETURNING ",
    leased!()
);

const MOVE_THE_LAP: &str = "UPDATE payment_ledger_lap SET payments_read_to = $4, refunds_read_to = $5, \
         payments_read = payments_read + $6, refunds_read = refunds_read + $7, held_by = $8, \
         moved_at = CASE WHEN $8::text IS NULL THEN now() ELSE moved_at END, \
         ended_at = CASE WHEN $4 = payments_until AND $5 = refunds_until THEN now() END \
     WHERE lap_id = $1 AND payments_read_to = $2 AND refunds_read_to = $3 AND ended_at IS NULL";

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub(super) struct Lap {
    lap_id: i64,
    payments_until: i64,
    payments_read_to: i64,
    refunds_until: i64,
    refunds_read_to: i64,
}

#[derive(FromRow)]
struct Reading {
    #[sqlx(flatten)]
    lap: Lap,
    reads_no_more: bool,
}

#[derive(Debug)]
pub(super) struct LapMoved {
    from: Lap,
    to: Lap,
    held_by: Option<&'static str>,
}

impl Lap {
    fn moved_to(self, to: Self) -> LapMoved {
        LapMoved {
            from: self,
            to,
            held_by: None,
        }
    }

    pub(super) fn past_payment(self, last: i64) -> LapMoved {
        self.moved_to(Self {
            payments_read_to: last,
            ..self
        })
    }

    pub(super) fn past_refund(self, last: i64) -> LapMoved {
        self.moved_to(Self {
            refunds_read_to: last,
            ..self
        })
    }

    fn held_by(self, why: &'static str) -> LapMoved {
        LapMoved {
            from: self,
            to: self,
            held_by: Some(why),
        }
    }
}

impl LapMoved {
    pub(super) async fn write(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        payments_read: i64,
        refunds_read: i64,
    ) -> Result<bool, sqlx::Error> {
        let moved = sqlx::query(MOVE_THE_LAP)
            .bind(self.from.lap_id)
            .bind(self.from.payments_read_to)
            .bind(self.from.refunds_read_to)
            .bind(self.to.payments_read_to)
            .bind(self.to.refunds_read_to)
            .bind(payments_read)
            .bind(refunds_read)
            .bind(self.held_by)
            .execute(&mut **transaction)
            .await?;
        Ok(moved.rows_affected() == 1)
    }
}

impl LedgerPass {
    pub(super) async fn begin_to_read_again(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if self.timing.reads_again_for.is_zero() {
            return self.end(pass, false).await;
        }
        let (open, too_old): (Option<i64>, bool) = sqlx::query_as(TO_BEGIN)
            .bind(pass.pass_id)
            .bind(self.timing.reads_again_until_it_is.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        let nothing_is_old = pass.compare_from == 0 && pass.refund_compare_from == 0;
        if too_old || (open.is_none() && nothing_is_old) {
            return self.end(pass, false).await;
        }
        let mut transaction = self.pool.begin().await?;
        let still_leased = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        if self
            .moved(&mut transaction, &still_leased, &Looked::default())
            .await?
            .is_none()
        {
            return Ok(Stepped::Lost);
        }
        let lap_id = match open {
            Some(lap_id) => lap_id,
            None => {
                sqlx::query_scalar(BEGIN)
                    .bind(pass.compare_from)
                    .bind(pass.refund_compare_from)
                    .fetch_one(&mut *transaction)
                    .await?
            }
        };
        let reading: Pass = sqlx::query_as(READ_BY_THE_PASS)
            .bind(pass.pass_id)
            .bind(lap_id)
            .fetch_one(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Stepped::Moved(Box::new(reading)))
    }

    pub(super) async fn read_again(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let reading: Reading = sqlx::query_as(READING)
            .bind(pass.pass_id)
            .bind(self.timing.reads_again_for.as_secs_f64())
            .bind(self.timing.reads_again_until_it_is.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        if reading.reads_no_more {
            return self.end(pass, false).await;
        }
        let lap = reading.lap;
        if lap.payments_read_to < lap.payments_until {
            let first = read_after(
                &self.pool,
                lap.payments_read_to,
                lap.payments_until,
                pass.asks_at_once(PAYMENTS_ASKED_AT_ONCE),
            )
            .await?;
            if first.is_empty() {
                return self
                    .lap_moves(pass, lap.past_payment(lap.payments_until))
                    .await;
            }
            let first = first
                .into_iter()
                .map(|(id, look)| (id, Some(look)))
                .collect();
            return self.look(pass, first, Some(lap)).await;
        }
        let first = read_refunds_after(
            &self.pool,
            lap.refunds_read_to,
            lap.refunds_until,
            pass.asks_at_once(REFUNDS_ASKED_AT_ONCE),
        )
        .await?;
        if first.is_empty() {
            return self
                .lap_moves(pass, lap.past_refund(lap.refunds_until))
                .await;
        }
        let first = first
            .into_iter()
            .map(|(named, look)| (named, Some(look)))
            .collect();
        self.look_at_refunds(pass, first, Some(lap)).await
    }

    async fn lap_moves(&self, pass: &Pass, lap: LapMoved) -> Result<Stepped, sqlx::Error> {
        let next = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let moved = Looked {
            lap: Some(lap),
            ..Looked::default()
        };
        self.commit(&next, &moved).await
    }

    pub(super) async fn hold_the_lap(
        &self,
        pass: &Pass,
        lap: Lap,
        why: &'static str,
    ) -> Result<Stepped, sqlx::Error> {
        let held = match self.lap_moves(pass, lap.held_by(why)).await? {
            Stepped::Moved(held) => held,
            other => return Ok(other),
        };
        warn!(
            pass_id = pass.pass_id,
            lap_id = lap.lap_id,
            payments_read_to = lap.payments_read_to,
            why,
            "The lap over the old payments stays where it is, and the next pass reads from the same place"
        );
        self.end(&held, false).await
    }
}
