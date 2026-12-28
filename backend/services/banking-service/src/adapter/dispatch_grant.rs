use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, http_client::Url, metrics::Metrics};
use jaypay_id::PayoutPublicId;
use sqlx::{PgConnection, Postgres, Transaction};

use super::{
    bank::PretendBank,
    bank_evidence::observe_in,
    ledger_contract::{Decision, Ledger},
    payout_attempt::{Attempt, Batch, attempt_key, record},
    persistence::lock_request,
};
use crate::{
    application::BankAnswer,
    domain::{BankDecision, BankLookup},
};

pub struct Client {
    database: Database,
    ledger: Ledger,
    simulate_payouts: bool,
    zone: BusinessZone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prepared {
    Accepted,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Inquired {
    Answered,
    Unknown,
    OfAnotherTransfer,
}

impl Client {
    pub fn new(
        database: Database,
        metrics: Metrics,
        money: Url,
        zone: BusinessZone,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            database,
            ledger: Ledger::new(money, metrics)?,
            simulate_payouts: false,
            zone,
        })
    }

    #[must_use]
    pub fn with_simulated_payouts(mut self) -> Self {
        self.simulate_payouts = true;
        self
    }

    pub(super) async fn prepare(&self, batch: &Batch) -> Result<Prepared, sqlx::Error> {
        let Some(attempt) = record(&self.database, batch).await? else {
            return Ok(Prepared::Refused);
        };
        let unsent = never_sent(&mut *self.database.acquire().await?, &attempt).await?;
        let decision = if unsent {
            self.ledger.grant(&attempt, batch.control).await
        } else {
            Decision::InquireOnly
        };
        match decision {
            Decision::Refused => {
                if !self.inquired_about_a_record(batch.batch_id).await? {
                    return Ok(Prepared::Refused);
                }
            }
            Decision::Granted {
                reservation_revision,
            } => {
                if self.simulate_payouts {
                    self.book(batch.batch_id, reservation_revision).await?;
                }
            }
            Decision::InquireOnly => {
                self.inquired_about_a_record(batch.batch_id).await?;
            }
        }
        Ok(Prepared::Accepted)
    }

    pub(super) async fn inquire(&self, batch_id: PayoutPublicId) -> Result<Inquired, sqlx::Error> {
        let Some((tx, attempt)) = self.lock(batch_id).await? else {
            return Ok(Inquired::Unknown);
        };
        self.inquire_in(tx, &attempt).await
    }

    async fn lock(
        &self,
        batch_id: PayoutPublicId,
    ) -> Result<Option<(Transaction<'static, Postgres>, Attempt)>, sqlx::Error> {
        let mut tx = lock_request(&self.database, &attempt_key(batch_id)).await?;
        let attempt = Attempt::lock(&mut tx, batch_id).await?;
        Ok(attempt.map(|attempt| (tx, attempt)))
    }

    async fn book(
        &self,
        batch_id: PayoutPublicId,
        reservation_revision: i64,
    ) -> Result<(), sqlx::Error> {
        let Some((mut tx, attempt)) = self.lock(batch_id).await? else {
            return Ok(());
        };
        if !never_sent(&mut tx, &attempt).await? {
            return Ok(());
        }
        let Some(answer) = PretendBank::book_payout(&mut tx, &attempt.transfer()).await? else {
            return Ok(());
        };
        sqlx::query("UPDATE payout_batch_attempt SET control_revision = $2 WHERE batch_id = $1")
            .bind(batch_id)
            .bind(reservation_revision)
            .execute(&mut *tx)
            .await?;
        observe_in(&mut tx, &attempt, heard(answer).as_ref(), &self.zone).await?;
        tx.commit().await
    }

    async fn inquired_about_a_record(&self, batch_id: PayoutPublicId) -> Result<bool, sqlx::Error> {
        let Some((mut tx, attempt)) = self.lock(batch_id).await? else {
            return Ok(false);
        };
        if never_sent(&mut tx, &attempt).await? {
            return Ok(false);
        }
        self.inquire_in(tx, &attempt).await?;
        Ok(true)
    }

    async fn inquire_in(
        &self,
        mut tx: Transaction<'static, Postgres>,
        attempt: &Attempt,
    ) -> Result<Inquired, sqlx::Error> {
        let (of_a_transfer, confirmed): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT FROM bank_transfer WHERE request_id = $2),
                    EXISTS (SELECT FROM payout_batch_delivery
                            WHERE batch_id = $1 AND kind = 'MOVEMENT' AND acknowledged_at IS NOT NULL)",
        )
        .bind(attempt.batch_id)
        .bind(&attempt.attempt_key)
        .fetch_one(&mut *tx)
        .await?;
        if of_a_transfer {
            return Ok(Inquired::OfAnotherTransfer);
        }
        if confirmed {
            return Ok(Inquired::Answered);
        }
        let Some(answer) = PretendBank::inquire_payout(&mut tx, &attempt.transfer()).await? else {
            return Ok(Inquired::OfAnotherTransfer);
        };
        observe_in(&mut tx, attempt, Some(&answer), &self.zone).await?;
        tx.commit().await?;
        Ok(Inquired::Answered)
    }
}

fn heard(answer: BankAnswer) -> Option<BankLookup> {
    match answer {
        BankAnswer::NoAnswer => None,
        BankAnswer::Accepted => Some(BankLookup::Received {
            decision: BankDecision::Accepted,
            money_moved: true,
        }),
        BankAnswer::Refused(refusal) => Some(BankLookup::Received {
            decision: BankDecision::Refused(refusal),
            money_moved: false,
        }),
    }
}

async fn never_sent(db: &mut PgConnection, attempt: &Attempt) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM payout_batch_delivery WHERE batch_id = $1)
            AND NOT EXISTS (SELECT FROM payout_batch_bank_evidence
                            WHERE batch_id = $1 AND answer <> 'NEVER_RECEIVED')
            AND NOT EXISTS (SELECT FROM bank_transfer WHERE request_id = $2)
            AND NOT EXISTS (SELECT FROM pretend_bank_received_transfer WHERE request_id = $2)
            AND NOT EXISTS (SELECT FROM bank_statement_line WHERE request_id = $2)",
    )
    .bind(attempt.batch_id)
    .bind(&attempt.attempt_key)
    .fetch_one(db)
    .await
}
