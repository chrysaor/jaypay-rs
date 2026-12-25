mod cancellation;

use std::time::Duration;

use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use tokio::time::sleep;
use tracing::warn;

use super::{
    bank_evidence::{MovementEvidence, hold_delivery, inspect_in, return_in},
    payout_attempt::Attempt,
};
use crate::{COMPANY_BANK_ACCOUNT_NUMBER, NAME};

#[derive(Clone)]
pub struct Delivery {
    database: Database,
    client: HttpClient,
    money: Url,
    zone: BusinessZone,
    simulated_returns: bool,
}

#[derive(sqlx::FromRow)]
struct Terms {
    payment_id: i64,
    merchant_id: i64,
    account_id: i64,
    amount: i64,
    currency: String,
    attempt_key: String,
}

#[derive(sqlx::FromRow)]
struct Claim {
    #[sqlx(flatten)]
    terms: Terms,
    transaction_number: Option<i64>,
    held: bool,
    is_return: bool,
    return_number: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceHold<'a> {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: &'a str,
    amount: i64,
    currency: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Receipt<'a> {
    #[serde(flatten)]
    attempt: EvidenceHold<'a>,
    transaction_number: String,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_number: Option<String>,
}

impl Terms {
    fn attempt(&self) -> Attempt<'_> {
        Attempt {
            payment_id: self.payment_id,
            merchant_id: self.merchant_id,
            account_id: self.account_id,
            attempt_key: &self.attempt_key,
            amount: self.amount,
            currency: &self.currency,
        }
    }

    fn hold(&self) -> EvidenceHold<'_> {
        EvidenceHold {
            payment_id: self.payment_id.to_string(),
            merchant_id: self.merchant_id.to_string(),
            account_id: self.account_id.to_string(),
            amount: self.amount,
            currency: &self.currency,
            attempt_key: &self.attempt_key,
        }
    }
}

impl Claim {
    async fn proven_number(
        &self,
        db: &mut sqlx::PgConnection,
        zone: &BusinessZone,
    ) -> Result<Option<i64>, sqlx::Error> {
        let attempt = self.terms.attempt();
        if self.is_return {
            let proof = return_in(db, &attempt, COMPANY_BANK_ACCOUNT_NUMBER, zone).await?;
            return Ok(proof
                .filter(|p| {
                    self.transaction_number == Some(p.original().transaction_number())
                        && self.return_number.is_none_or(|n| n == p.return_number())
                })
                .map(|p| p.return_number()));
        }
        match inspect_in(db, &attempt, COMPANY_BANK_ACCOUNT_NUMBER, zone).await? {
            MovementEvidence::Proven(proof)
                if self
                    .transaction_number
                    .is_none_or(|n| n == proof.transaction_number()) =>
            {
                Ok(Some(proof.transaction_number()))
            }
            _ => Ok(None),
        }
    }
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
            client: HttpClient::direct(NAME, metrics, REQUEST_TIMEOUT)?,
            money,
            zone,
            simulated_returns: false,
        })
    }

    #[must_use]
    pub fn with_simulated_returns(mut self, enabled: bool) -> Self {
        self.simulated_returns = enabled;
        self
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
        let moved = self.deliver_movement().await?;
        let cancelled = self.simulated_returns && self.deliver_cancellation().await?;
        Ok(moved || cancelled)
    }

    async fn deliver_movement(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let claim: Option<Claim> = match sqlx::query_as(
            "SELECT a.payment_id, a.merchant_id, a.account_id, a.amount, a.currency,
                    a.attempt_key, d.transaction_number, d.state = 'HELD' AS held,
                    d.state = 'ACKNOWLEDGED' AS is_return, d.return_number
             FROM payout_movement_delivery d JOIN payout_attempt a USING (attempt_key)
             WHERE d.due_at <= statement_timestamp()
               AND (d.state = 'PENDING' OR
                    ($1 AND d.state = 'ACKNOWLEDGED' AND EXISTS (
                       SELECT FROM pretend_bank_return r WHERE r.original_number = d.transaction_number
                       AND (d.return_acknowledged_at IS NULL OR r.return_number <> d.return_number)))
                    OR (d.state = 'HELD' AND d.hold_queued_at IS NOT NULL
                                            AND d.hold_acknowledged_at IS NULL))
             ORDER BY d.due_at, d.attempt_key LIMIT 1 FOR UPDATE OF d SKIP LOCKED",
        )
        .bind(self.simulated_returns)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(row) => row,
            Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("40001") => {
                tx.rollback().await?;
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let Some(claim) = claim else {
            tx.rollback().await?;
            return Ok(false);
        };
        let number = if claim.held {
            None
        } else if let Some(number) = claim.proven_number(&mut tx, &self.zone).await? {
            Some(number)
        } else {
            hold_delivery(&mut tx, &claim.terms.attempt_key).await?;
            tx.commit().await?;
            warn!("The payout movement has no consistent bank evidence for delivery");
            return Ok(true);
        };
        let generation: i64 = sqlx::query_scalar(
            "UPDATE payout_movement_delivery SET
                transaction_number = coalesce(transaction_number, $2),
                return_number = CASE WHEN $3 THEN $2 ELSE return_number END,
                generation = generation + 1, due_at = statement_timestamp() + interval '30 seconds'
             WHERE attempt_key = $1 RETURNING generation",
        )
        .bind(&claim.terms.attempt_key)
        .bind(number)
        .bind(claim.is_return)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some(number) = number else {
            self.deliver_hold(&claim, generation).await?;
            return Ok(true);
        };
        let (path, outcome) = if claim.is_return {
            ("/ledger/payouts/returns", "RETURNED")
        } else {
            ("/ledger/payouts/movements", "LANDED")
        };
        let receipt = Receipt {
            attempt: claim.terms.hold(),
            transaction_number: claim.transaction_number.unwrap_or(number).to_string(),
            outcome,
            return_number: claim.is_return.then(|| number.to_string()),
        };
        let Some(acknowledged) = self.submit(path, &receipt).await else {
            return Ok(true);
        };
        let mut tx = self.database.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let accepted =
            acknowledged && claim.proven_number(&mut tx, &self.zone).await? == Some(number);
        let changed = sqlx::query(
            "UPDATE payout_movement_delivery SET
                state = CASE WHEN $4 THEN 'ACKNOWLEDGED' ELSE 'HELD' END,
                acknowledged_at = CASE WHEN $5 AND NOT $6 THEN statement_timestamp() ELSE acknowledged_at END,
                return_acknowledged_at = CASE WHEN $5 AND $6 THEN statement_timestamp() ELSE return_acknowledged_at END,
                hold_queued_at = CASE WHEN NOT $4 THEN statement_timestamp() END,
                due_at = CASE WHEN $4 THEN due_at ELSE statement_timestamp() END
             WHERE attempt_key = $1 AND generation = $2
               AND (($6 AND state = 'ACKNOWLEDGED' AND return_number = $3 AND return_acknowledged_at IS NULL)
                 OR (NOT $6 AND state = 'PENDING' AND transaction_number = $3))",
        )
        .bind(&claim.terms.attempt_key)
        .bind(generation)
        .bind(number)
        .bind(accepted)
        .bind(acknowledged)
        .bind(claim.is_return)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if !accepted && changed.rows_affected() == 1 {
            warn!("The payout evidence needs review and will not be delivered again");
        }
        Ok(true)
    }

    async fn submit(&self, path: &'static str, body: &impl Serialize) -> Option<bool> {
        let reply = self
            .client
            .exchange(Method::POST, &self.money, path, &[], |request| {
                request.json(body)
            })
            .await;
        match reply {
            Ok(reply) if reply.status == StatusCode::OK && reply.body.is_empty() => Some(true),
            Ok(reply) if reply.status == StatusCode::CONFLICT => Some(false),
            _ => {
                warn!(
                    "The ledger did not acknowledge the payout evidence, the same evidence is due again"
                );
                None
            }
        }
    }

    async fn deliver_hold(&self, claim: &Claim, generation: i64) -> Result<(), sqlx::Error> {
        if self
            .submit("/ledger/payouts/evidence-holds", &claim.terms.hold())
            .await
            == Some(true)
        {
            sqlx::query(
                "UPDATE payout_movement_delivery SET hold_acknowledged_at = statement_timestamp()
                 WHERE attempt_key = $1 AND generation = $2 AND state = 'HELD'
                   AND hold_queued_at IS NOT NULL AND hold_acknowledged_at IS NULL",
            )
            .bind(&claim.terms.attempt_key)
            .bind(generation)
            .execute(self.database.pool())
            .await?;
        }
        Ok(())
    }
}
