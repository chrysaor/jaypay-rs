use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection};
use tracing::{info, warn};
use uuid::Uuid;

use super::{
    begin, lock_merchant,
    work::{post, put_on_the_list},
};
use crate::{
    adapter::payout_control::Control,
    domain::{
        CURRENCY, Entry,
        payout_batch::{
            BatchEvidence, BatchKnown, BatchOutcome, BatchWork, EvidenceVerdict, HeldBecause,
            NOT_SENT, Returned, SentBack,
        },
    },
};

const TAKEN_OVER_BY_THE_BANK: &str = "UPDATE payout_batch_evidence \
     SET ended_at = clock_timestamp(), ended_because = 'TAKEN_OVER_BY_THE_BANK' \
     WHERE batch_id = $1 AND kind = 'HOLD' AND held_because = $2 AND ended_at IS NULL";

const CHECKED_AGAIN: &str = "UPDATE payout_batch_evidence \
     SET ended_at = clock_timestamp(), ended_because = 'CHECKED_AGAIN', ended_by_recheck = ( \
       SELECT max(recheck_id) FROM payout_batch_recheck WHERE batch_id = $1 AND kind = $4) \
     WHERE batch_id = $1 AND kind = 'HOLD' AND held_because = $2 AND told_kind = $3 AND ended_at IS NULL";

pub(super) const OPEN_HOLDS: &str = "SELECT count(*) FROM payout_batch_evidence \
     WHERE batch_id = $1 AND kind = 'HOLD' AND ended_at IS NULL";

const TOLD_BEFORE: &str = "SELECT EXISTS (SELECT 1 FROM payout_batch_evidence \
     WHERE batch_id = $1 AND kind = 'HOLD' AND held_because = $2 AND told_kind = $3 \
       AND told_number IS NOT DISTINCT FROM $4 AND told_hold IS NOT DISTINCT FROM $5)";

const HOLD: &str = "INSERT INTO payout_batch_evidence \
       (batch_id, kind, held_because, told_kind, told_number, told_hold, told_sent_back, \
        told_cancelled_number, hold_number, recorded_at) \
     SELECT $1, 'HOLD', $2, $3, $4, $5, $6, $7, coalesce(max(hold_number), 0) + 1, clock_timestamp() \
     FROM payout_batch_evidence WHERE batch_id = $1 AND kind = 'HOLD' \
     RETURNING (SELECT closed_at IS NOT NULL FROM payout_batch b WHERE b.batch_id = $1), hold_number";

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
    return_request_id: Option<String>,
    held_because: Option<String>,
    of_these_terms: bool,
    of_this_payout: bool,
}

impl Told {
    fn is_described_by(&self, told: &BatchEvidence) -> bool {
        match told {
            BatchEvidence::Hold { .. } => true,
            BatchEvidence::NotSent => self.of_this_payout,
            BatchEvidence::Outcome { .. } | BatchEvidence::Return { .. } => self.of_these_terms,
        }
    }

    fn known(&self) -> BatchKnown {
        BatchKnown {
            closed: self.closed,
            outcome: self
                .closed_as
                .as_deref()
                .and_then(|closed_as| BatchOutcome::read(closed_as, self.of_the_account))
                .zip(self.outcome_number),
            not_sent: self.closed_as.as_deref() == Some(NOT_SENT),
            returned: self
                .return_number
                .zip(self.return_request_id.clone())
                .map(|(number, request_id)| Returned { number, request_id }),
            held: self.held_because.as_deref().and_then(HeldBecause::named),
        }
    }
}

pub async fn take_evidence(
    database: &Database,
    terms: &EvidenceTerms,
    told: &BatchEvidence,
) -> Result<EvidenceAnswer, sqlx::Error> {
    let mut tx = begin(database).await?;
    lock_merchant(&mut tx, terms.merchant_id).await?;
    let Some(batch) = what_was_told(&mut tx, terms).await? else {
        return Ok(EvidenceAnswer::Contradicted);
    };
    if !batch.is_described_by(told) {
        return Ok(EvidenceAnswer::Contradicted);
    }
    let known = batch.known();
    let held_because = match known.verdict(told) {
        EvidenceVerdict::Known => return Ok(EvidenceAnswer::Taken),
        EvidenceVerdict::Hold(because) => Some(because),
        EvidenceVerdict::Take => {
            let held = known.held.is_some();
            taken(&mut tx, terms.batch_id, terms.amount, held, told).await?
        }
    };
    if let Some(because) = held_because {
        let contradiction = Contradiction {
            because,
            told_kind: told.kind(),
            told_number: told.number(),
            told_hold: told.hold_number(),
            told_sent_back: told.sent_back(),
            told_cancelled_number: told.cancelled_number(),
        };
        hold(&mut tx, terms.batch_id, contradiction).await?;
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
           back.return_request_id, \
           (SELECT hold.held_because FROM payout_batch_evidence hold \
            WHERE hold.batch_id = b.batch_id AND hold.kind = 'HOLD' AND hold.ended_at IS NULL \
            ORDER BY hold.held_because = 'TOLD_BY_BANKING', hold.hold_number LIMIT 1) AS held_because, \
           coalesce(b.amount = $3 AND b.currency = $4 AND r.account_id = $5 AND r.incarnation = $6 \
                    AND r.control_revision = $7, false) AS of_these_terms, \
           b.amount = $3 AND b.currency = $4 AND coalesce(r.account_id = $5, true) AS of_this_payout \
         FROM payout_batch b LEFT JOIN payout_batch_reservation r USING (batch_id) \
         LEFT JOIN payout_batch_evidence outcome ON outcome.batch_id = b.batch_id \
           AND outcome.kind IN ('MOVEMENT', 'REFUSAL', 'CANCELLATION') \
         LEFT JOIN payout_batch_evidence back ON back.batch_id = b.batch_id AND back.kind = 'RETURN' \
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

pub(super) async fn taken(
    tx: &mut PgConnection,
    batch_id: Uuid,
    amount: i64,
    held: bool,
    told: &BatchEvidence,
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
    sqlx::query(
        "INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number, return_request_id) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(batch_id)
    .bind(told.kind())
    .bind(told.number())
    .bind(told.return_request_id())
    .execute(&mut *tx)
    .await?;
    if let Some(entry) = moved_at_the_bank(batch_id, amount, told) {
        post(tx, &[entry]).await?;
    }
    if let Some(work) = BatchWork::after(told) {
        put_on_the_list(tx, batch_id, work).await?;
    }
    if let Some(closes_as) = told.closes_as() {
        sqlx::query(
            "UPDATE payout_batch SET closed_at = now(), closed_as = $2, of_the_account = $3 WHERE batch_id = $1",
        )
        .bind(batch_id)
        .bind(closes_as)
        .bind(told.of_the_account())
        .execute(&mut *tx)
        .await?;
        if !held {
            change_unresolved(tx, batch_id, -1).await?;
        }
    }
    Ok(None)
}

fn moved_at_the_bank(batch_id: Uuid, amount: i64, told: &BatchEvidence) -> Option<Entry> {
    let batch_id = batch_id.to_string();
    match told {
        BatchEvidence::Outcome {
            outcome: BatchOutcome::Moved,
            ..
        } => Some(Entry::batch_moved(&batch_id, amount)),
        BatchEvidence::Return { .. } => Some(Entry::batch_returned(&batch_id, amount)),
        BatchEvidence::Outcome { .. } | BatchEvidence::NotSent | BatchEvidence::Hold { .. } => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Contradiction<'a> {
    pub because: HeldBecause,
    pub told_kind: &'a str,
    pub told_number: Option<i64>,
    pub told_hold: Option<i64>,
    pub told_sent_back: Option<SentBack>,
    pub told_cancelled_number: Option<i64>,
}

pub(super) async fn hold(
    tx: &mut PgConnection,
    batch_id: Uuid,
    told: Contradiction<'_>,
) -> Result<(), sqlx::Error> {
    let open_before: i64 = sqlx::query_scalar(OPEN_HOLDS)
        .bind(batch_id)
        .fetch_one(&mut *tx)
        .await?;
    if told.because.is_of_the_bank() {
        let told_before: bool = sqlx::query_scalar(TOLD_BEFORE)
            .bind(batch_id)
            .bind(told.because.name())
            .bind(told.told_kind)
            .bind(told.told_number)
            .bind(told.told_hold)
            .fetch_one(&mut *tx)
            .await?;
        if told_before {
            return Ok(());
        }
        taken_over_by_the_bank(tx, batch_id).await?;
    } else if open_before > 0 {
        return Ok(());
    }
    let (closed, hold_number): (bool, i64) = sqlx::query_as(HOLD)
        .bind(batch_id)
        .bind(told.because.name())
        .bind(told.told_kind)
        .bind(told.told_number)
        .bind(told.told_hold)
        .bind(told.told_sent_back.map(SentBack::name))
        .bind(told.told_cancelled_number)
        .fetch_one(&mut *tx)
        .await?;
    warn!(
        %batch_id,
        hold_number,
        because = told.because.name(),
        told = told.told_kind,
        number = told.told_number,
        "A payout batch is held, and its merchant gets no batch and no grant until a person looked at it"
    );
    if closed && open_before == 0 {
        change_unresolved(tx, batch_id, 1).await?;
    }
    Ok(())
}

async fn taken_over_by_the_bank(tx: &mut PgConnection, batch_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(TAKEN_OVER_BY_THE_BANK)
        .bind(batch_id)
        .bind(HeldBecause::PayoutsDoNotMatch.name())
        .execute(tx)
        .await?;
    Ok(())
}

pub(super) async fn end_the_hold_of_the_work(
    tx: &mut PgConnection,
    batch_id: Uuid,
    work: BatchWork,
    told_kind: &str,
) -> Result<(), sqlx::Error> {
    let ended = sqlx::query(CHECKED_AGAIN)
        .bind(batch_id)
        .bind(HeldBecause::PayoutsDoNotMatch.name())
        .bind(told_kind)
        .bind(work.name())
        .execute(&mut *tx)
        .await?;
    if ended.rows_affected() > 0 {
        change_unresolved(tx, batch_id, -1).await?;
        info!(
            %batch_id,
            work = work.name(),
            "Every payment of a payout batch is as expected after a recheck, and the hold of the stop is over"
        );
    }
    Ok(())
}

pub(super) async fn change_unresolved(
    tx: &mut PgConnection,
    batch_id: Uuid,
    times: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_usage AS used SET unresolved_amount = unresolved_amount + $2 * granted.amount \
         FROM payout_batch_reservation granted \
         WHERE granted.batch_id = $1 AND used.currency = $3 AND used.incarnation = granted.incarnation",
    )
    .bind(batch_id)
    .bind(times)
    .bind(CURRENCY)
    .execute(tx)
    .await?;
    Ok(())
}
