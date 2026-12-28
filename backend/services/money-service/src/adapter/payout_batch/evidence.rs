use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection};
use tracing::warn;
use uuid::Uuid;

use super::{begin, lock_merchant};
use crate::{
    adapter::{
        payout_control::Control,
        payout_records::{PayoutKept, payouts_of},
        persistence::{post_all, record_new_commands},
    },
    application::{StoreFailed, posting},
    domain::{
        CURRENCY, Entry,
        payout_batch::{BatchEvidence, BatchKnown, BatchOutcome, EvidenceVerdict, HeldBecause},
    },
    ledger::Command,
};

const CONFIRMED_BY: &str = "banking-service";
const PAYOUTS_AT_ONCE: usize = 1_000;

pub struct EvidenceTerms {
    pub batch_id: Uuid,
    pub merchant_id: i64,
    pub account_id: i64,
    pub amount: i64,
    pub reserved: Control,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceAnswer {
    Taken,
    Contradicted,
}

#[derive(FromRow)]
struct Told {
    closed: bool,
    closed_as: Option<String>,
    of_the_account: Option<bool>,
    outcome_number: Option<i64>,
    return_number: Option<i64>,
    held: bool,
    unresolved: Option<i64>,
    incarnation: Option<Uuid>,
    of_these_terms: bool,
}

impl Told {
    fn known(&self) -> BatchKnown {
        BatchKnown {
            closed: self.closed,
            outcome: self
                .closed_as
                .as_deref()
                .and_then(|closed_as| BatchOutcome::read(closed_as, self.of_the_account))
                .zip(self.outcome_number),
            return_number: self.return_number,
            held: self.held,
        }
    }
}

#[derive(FromRow)]
struct Payout {
    payment_id: String,
    merchant_id: String,
    owed: i64,
    offset_kept: i64,
}

impl Payout {
    fn is(&self, kept: &PayoutKept, confirmed: bool) -> bool {
        kept.merchant == self.merchant_id
            && kept.amount == self.owed
            && kept.offset == self.offset_kept
            && kept.confirmed == confirmed
            && !kept.returned
            && kept.paid_again.is_empty()
    }

    fn confirmation(&self) -> Option<Entry> {
        Entry::payout(
            &self.payment_id,
            &self.merchant_id,
            self.owed,
            self.offset_kept,
        )
        .confirmed_by_the_bank()
    }
}

fn store(_: StoreFailed) -> sqlx::Error {
    sqlx::Error::Protocol("The entries of a payout batch were not recorded".into())
}

pub async fn take_evidence(
    database: &Database,
    terms: &EvidenceTerms,
    told: BatchEvidence,
) -> Result<EvidenceAnswer, sqlx::Error> {
    let mut tx = begin(database).await?;
    lock_merchant(&mut tx, terms.merchant_id).await?;
    let Some(batch) = what_was_told(&mut tx, terms).await? else {
        return Ok(EvidenceAnswer::Contradicted);
    };
    if told != BatchEvidence::Hold && !batch.of_these_terms {
        return Ok(EvidenceAnswer::Contradicted);
    }
    let held_because = match batch.known().verdict(told) {
        EvidenceVerdict::Known => return Ok(EvidenceAnswer::Taken),
        EvidenceVerdict::Refuse => return Ok(EvidenceAnswer::Contradicted),
        EvidenceVerdict::Hold(because) => Some(because),
        EvidenceVerdict::Take => taken(&mut tx, terms, &batch, told).await?,
    };
    if let Some(because) = held_because {
        hold(&mut tx, terms, &batch, told, because).await?;
    }
    tx.commit().await?;
    Ok(
        if held_because.is_none_or(|because| because == HeldBecause::ToldByBanking) {
            EvidenceAnswer::Taken
        } else {
            EvidenceAnswer::Contradicted
        },
    )
}

async fn what_was_told(
    tx: &mut PgConnection,
    terms: &EvidenceTerms,
) -> Result<Option<Told>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.closed_at IS NOT NULL AS closed, b.closed_as, b.of_the_account, \
           outcome.transaction_number AS outcome_number, back.transaction_number AS return_number, \
           held.batch_id IS NOT NULL AS held, r.amount AS unresolved, r.incarnation, \
           coalesce(b.amount = $3 AND b.currency = $4 AND r.account_id = $5 AND r.incarnation = $6 \
                    AND r.control_revision = $7, false) AS of_these_terms \
         FROM payout_batch b LEFT JOIN payout_batch_reservation r USING (batch_id) \
         LEFT JOIN payout_batch_evidence outcome ON outcome.batch_id = b.batch_id \
           AND outcome.kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION') \
         LEFT JOIN payout_batch_evidence back ON back.batch_id = b.batch_id AND back.kind = 'RETURN' \
         LEFT JOIN payout_batch_evidence held ON held.batch_id = b.batch_id AND held.kind = 'HOLD' \
         WHERE b.batch_id = $1 AND b.merchant_id = $2",
    )
    .bind(terms.batch_id)
    .bind(terms.merchant_id)
    .bind(terms.amount)
    .bind(CURRENCY)
    .bind(terms.account_id)
    .bind(terms.reserved.incarnation)
    .bind(terms.reserved.revision)
    .fetch_optional(tx)
    .await
}

async fn taken(
    tx: &mut PgConnection,
    terms: &EvidenceTerms,
    batch: &Told,
    told: BatchEvidence,
) -> Result<Option<HeldBecause>, sqlx::Error> {
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_batch_evidence WHERE transaction_number = $1)",
    )
    .bind(told.number())
    .fetch_one(&mut *tx)
    .await?;
    if used {
        return Ok(Some(HeldBecause::NumberOfAnotherEvidence));
    }
    let matches = match told {
        BatchEvidence::Outcome { outcome, .. } => match outcome {
            BatchOutcome::Moved => confirm(tx, terms).await?,
            BatchOutcome::Refused { .. } | BatchOutcome::Cancelled => {
                release(tx, terms.batch_id).await?;
                true
            }
        },
        BatchEvidence::Return { .. } => take_back(tx, terms.batch_id).await?,
        BatchEvidence::Hold => true,
    };
    if !matches {
        return Ok(Some(HeldBecause::PayoutsDoNotMatch));
    }
    sqlx::query(
        "INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) VALUES ($1, $2, $3)",
    )
    .bind(terms.batch_id)
    .bind(told.kind())
    .bind(told.number())
    .execute(&mut *tx)
    .await?;
    if let BatchEvidence::Outcome { outcome, .. } = told {
        sqlx::query(
            "UPDATE payout_batch SET closed_at = now(), closed_as = $2, of_the_account = $3 WHERE batch_id = $1",
        )
        .bind(terms.batch_id)
        .bind(outcome.closed_as())
        .bind(outcome.of_the_account())
        .execute(&mut *tx)
        .await?;
        change_unresolved(tx, batch, i64::checked_neg).await?;
    }
    Ok(None)
}

async fn hold(
    tx: &mut PgConnection,
    terms: &EvidenceTerms,
    batch: &Told,
    told: BatchEvidence,
    because: HeldBecause,
) -> Result<(), sqlx::Error> {
    warn!(
        batch_id = %terms.batch_id,
        merchant_id = terms.merchant_id,
        because = because.name(),
        told = told.kind(),
        number = told.number(),
        "A payout batch is held, and its merchant gets no batch and no grant until a person looked at it"
    );
    sqlx::query(
        "INSERT INTO payout_batch_evidence (batch_id, kind, held_because, told_kind, told_number) \
         VALUES ($1, 'HOLD', $2, $3, $4)",
    )
    .bind(terms.batch_id)
    .bind(because.name())
    .bind(told.kind())
    .bind(told.number())
    .execute(&mut *tx)
    .await?;
    if batch.closed {
        change_unresolved(tx, batch, Some).await?;
    }
    Ok(())
}

async fn change_unresolved(
    tx: &mut PgConnection,
    batch: &Told,
    by: fn(i64) -> Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_usage SET unresolved_amount = unresolved_amount + $1 \
         WHERE currency = $2 AND incarnation = $3",
    )
    .bind(batch.unresolved.and_then(by))
    .bind(CURRENCY)
    .bind(batch.incarnation)
    .execute(tx)
    .await?;
    Ok(())
}

async fn release(tx: &mut PgConnection, batch_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE payout_batch_item SET released_at = now() WHERE batch_id = $1")
        .bind(batch_id)
        .execute(tx)
        .await?;
    Ok(())
}

async fn payments_of(tx: &mut PgConnection, batch_id: Uuid) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT payment_id FROM payout_batch_item WHERE batch_id = $1 ORDER BY payment_id",
    )
    .bind(batch_id)
    .fetch_all(tx)
    .await
}

async fn payouts_for(tx: &mut PgConnection, part: &[i64]) -> Result<Vec<Payout>, sqlx::Error> {
    sqlx::query_as(
        "SELECT payment_id::text AS payment_id, merchant_id::text AS merchant_id, owed, offset_kept \
         FROM payout_obligation WHERE payment_id = ANY($1) ORDER BY payout_obligation.payment_id",
    )
    .bind(part)
    .fetch_all(tx)
    .await
}

async fn all_are(
    tx: &mut PgConnection,
    payments: &[i64],
    confirmed: bool,
) -> Result<bool, sqlx::Error> {
    for part in payments.chunks(PAYOUTS_AT_ONCE) {
        let payouts = payouts_for(tx, part).await?;
        let ids: Vec<&str> = payouts
            .iter()
            .map(|payout| payout.payment_id.as_str())
            .collect();
        let kept = payouts_of(tx, &ids).await.map_err(store)?;
        let all = payouts.iter().all(|payout| {
            payout.confirmation().is_some()
                && matches!(kept.get(&payout.payment_id), Some(Ok(kept)) if payout.is(kept, confirmed))
        });
        if !all {
            return Ok(false);
        }
    }
    Ok(true)
}

fn entries_of(
    payouts: &[Payout],
    of: impl Fn(&Payout) -> Option<Entry>,
) -> Result<Vec<Entry>, sqlx::Error> {
    payouts
        .iter()
        .map(of)
        .collect::<Option<_>>()
        .ok_or_else(|| sqlx::Error::Protocol("A payout of a batch has no confirmation".into()))
}

async fn confirm(tx: &mut PgConnection, terms: &EvidenceTerms) -> Result<bool, sqlx::Error> {
    if !super::holds_its_payouts(tx, terms.batch_id, terms.reserved).await? {
        return Ok(false);
    }
    let payments = payments_of(tx, terms.batch_id).await?;
    if !all_are(tx, &payments, false).await? {
        return Ok(false);
    }
    for part in payments.chunks(PAYOUTS_AT_ONCE) {
        let payouts = payouts_for(tx, part).await?;
        let entries = entries_of(&payouts, Payout::confirmation)?;
        post(tx, &entries).await?;
        let commands: Vec<_> = payouts
            .iter()
            .zip(&entries)
            .map(|(payout, entry)| {
                let command = Command::payout_confirmation(Some(CONFIRMED_BY), &payout.payment_id);
                (command, entry.key())
            })
            .collect();
        record_new_commands(tx, &commands, "CONFIRMED")
            .await
            .map_err(store)?;
    }
    Ok(true)
}

async fn take_back(tx: &mut PgConnection, batch_id: Uuid) -> Result<bool, sqlx::Error> {
    let payments = payments_of(tx, batch_id).await?;
    if !all_are(tx, &payments, true).await? {
        return Ok(false);
    }
    for part in payments.chunks(PAYOUTS_AT_ONCE) {
        let payouts = payouts_for(tx, part).await?;
        let entries = entries_of(&payouts, |payout| {
            let returned = Entry::returned_payout_key(&payout.payment_id);
            Some(payout.confirmation()?.reversed_as(&returned))
        })?;
        post(tx, &entries).await?;
    }
    Ok(true)
}

async fn post(tx: &mut PgConnection, entries: &[Entry]) -> Result<(), sqlx::Error> {
    let postings = entries
        .iter()
        .map(posting)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| sqlx::Error::Protocol("An entry of a payout batch is not valid".into()))?;
    post_all(tx, &postings).await.map_err(store)
}
