use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use time::OffsetDateTime;

use super::payout_attempt::{Attempt, Fence};
use crate::domain::{BankLookup, PayoutClosing, well_formed_request_id};

pub async fn observe(
    database: &Database,
    attempt: &Attempt<'_>,
    answer: Option<&BankLookup>,
    zone: &BusinessZone,
) -> Result<bool, sqlx::Error> {
    let mut tx = database.begin().await?;
    let recorded = observe_in(&mut tx, attempt, answer, zone).await?;
    if recorded {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(recorded)
}

pub(super) async fn observe_in(
    db: &mut sqlx::PgConnection,
    attempt: &Attempt<'_>,
    answer: Option<&BankLookup>,
    zone: &BusinessZone,
) -> Result<bool, sqlx::Error> {
    let refusal_code = match answer {
        Some(BankLookup::Received { decision, .. }) => {
            decision.refusal().map(|refusal| refusal.code.name())
        }
        _ => None,
    };
    let answer = answer.map_or("NO_ANSWER", BankLookup::name);
    let original: Option<String> = sqlx::query_scalar(
        "SELECT attempt_key FROM payout_attempt
         WHERE payment_id = $1 AND attempt_key = $2 AND merchant_id = $3
           AND account_id = $4 AND amount = $5 AND currency = $6
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2) FOR UPDATE",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .fetch_optional(&mut *db)
    .await?;
    if original.is_none() {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO bank_evidence (attempt_key, answer, refusal_code)
         SELECT $1, $2, $3
         WHERE NOT EXISTS (
             SELECT FROM (SELECT answer, refusal_code FROM bank_evidence
                          WHERE attempt_key = $1 ORDER BY evidence_id DESC LIMIT 1) last
             WHERE last.answer = $2::text AND last.refusal_code IS NOT DISTINCT FROM $3::text)",
    )
    .bind(attempt.attempt_key)
    .bind(answer)
    .bind(refusal_code)
    .execute(&mut *db)
    .await?;
    if answer == "LANDED" {
        sqlx::query(
            "INSERT INTO payout_movement_delivery (attempt_key)
             SELECT $1 WHERE NOT EXISTS (SELECT FROM payout_cancellation_delivery WHERE attempt_key = $1)
             ON CONFLICT (attempt_key) DO NOTHING",
        )
        .bind(attempt.attempt_key)
        .execute(&mut *db)
        .await?;
        let pinned: Option<i64> = sqlx::query_scalar(
            "SELECT transaction_number FROM payout_movement_delivery
             WHERE attempt_key = $1 AND state <> 'HELD' AND transaction_number IS NOT NULL
             FOR UPDATE",
        )
        .bind(attempt.attempt_key)
        .fetch_optional(&mut *db)
        .await?;
        if let Some(number) = pinned
            && !matches!(
                movement_in(db, attempt, crate::COMPANY_BANK_ACCOUNT_NUMBER, zone).await?,
                Some(proof) if proof.transaction_number() == number
            )
        {
            hold_delivery(db, attempt.attempt_key).await?;
        }
    } else if matches!(answer, "CANCELLED" | "REFUSED" | "REFUSED_BUT_MOVED") {
        hold_movement(db, attempt.attempt_key).await?;
        if let Some(closing) = PayoutClosing::named(answer) {
            queue_closing(db, attempt, closing).await?;
        }
    }
    if answer != "NO_ANSWER" {
        sqlx::query(
            "UPDATE payout_cancellation_delivery SET state = 'HELD',
                hold_queued_at = statement_timestamp(), due_at = statement_timestamp()
             WHERE attempt_key = $1 AND state <> 'HELD' AND outcome <> $2",
        )
        .bind(attempt.attempt_key)
        .bind(answer)
        .execute(&mut *db)
        .await?;
    }
    Ok(true)
}

pub(super) async fn hold_delivery(
    db: &mut sqlx::PgConnection,
    key: &str,
) -> Result<(), sqlx::Error> {
    hold_movement(db, key).await?;
    hold_cancellation(db, key).await
}

async fn hold_movement(db: &mut sqlx::PgConnection, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_movement_delivery SET state = 'HELD',
            hold_queued_at = statement_timestamp(), due_at = statement_timestamp()
         WHERE attempt_key = $1 AND state <> 'HELD'",
    )
    .bind(key)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn hold_cancellation(
    db: &mut sqlx::PgConnection,
    key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE payout_cancellation_delivery SET state = 'HELD',
            hold_queued_at = statement_timestamp(), due_at = statement_timestamp()
         WHERE attempt_key = $1 AND state <> 'HELD'",
    )
    .bind(key)
    .execute(db)
    .await?;
    Ok(())
}

async fn queue_closing(
    db: &mut sqlx::PgConnection,
    attempt: &Attempt<'_>,
    closing: PayoutClosing,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_cancellation_delivery
             (attempt_key, payment_id, merchant_id, account_id, amount, currency,
              control_incarnation, control_revision, obligation_revision, transaction_number,
              outcome)
         SELECT a.attempt_key, a.payment_id, a.merchant_id, a.account_id, a.amount, a.currency,
                a.control_incarnation, a.control_revision, a.obligation_revision, r.transaction_number,
                $2
         FROM payout_attempt a JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.attempt_key = $1 AND r.transaction_number > 0
           AND a.control_incarnation IS NOT NULL AND a.control_revision IS NOT NULL
           AND a.obligation_revision IS NOT NULL
           AND NOT EXISTS (SELECT FROM payout_movement_delivery WHERE attempt_key = $1)
         ON CONFLICT (attempt_key) DO NOTHING",
    )
    .bind(attempt.attempt_key)
    .bind(closing.name())
    .execute(&mut *db)
    .await?;
    Ok(())
}

pub struct Cancellation<'a> {
    attempt: &'a Attempt<'a>,
    transaction_number: i64,
}

impl Cancellation<'_> {
    pub fn transaction_number(&self) -> i64 {
        self.transaction_number
    }

    pub fn attempt(&self) -> &Attempt<'_> {
        self.attempt
    }
}

pub async fn prove_cancellation<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<Option<Cancellation<'a>>, sqlx::Error> {
    closing_in(
        database.pool(),
        attempt,
        company_account,
        None,
        PayoutClosing::Cancelled,
    )
    .await
}

pub(super) async fn closing_in<'a, 'db>(
    db: impl sqlx::PgExecutor<'db>,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    fence: Option<Fence>,
    closing: PayoutClosing,
) -> Result<Option<Cancellation<'a>>, sqlx::Error> {
    if company_account.trim().is_empty() || fence.is_some_and(Fence::invalid) {
        return Ok(None);
    }
    let number = sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.payment_id = $1 AND a.attempt_key = $2 AND a.merchant_id = $3
           AND a.account_id = $4 AND a.amount = $5 AND a.currency = $6
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_case WHERE attempt_key = a.attempt_key)
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account <> r.to_account
           AND r.from_account = $7 AND r.amount = a.amount AND r.transaction_number > 0
           AND ($8::uuid IS NULL OR (a.control_incarnation = $8 AND a.control_revision = $9
                                     AND a.obligation_revision = $10))
           AND NOT r.money_moved AND NOT r.pays_late
           AND (($11 = 'CANCELLED' AND r.bank_decision = 'ACCEPTED' AND r.cancelled
                 AND r.answers_cancel AND r.refusal_code IS NULL AND r.refusal_message IS NULL)
             OR ($11 = 'REFUSED' AND r.bank_decision = 'REFUSED' AND NOT r.cancelled
                 AND r.refusal_code IS NOT NULL))
           AND EXISTS (SELECT 1 FROM bank_evidence
                       WHERE attempt_key = a.attempt_key AND answer = $11)
           AND NOT EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = a.attempt_key
                           AND answer IN ('LANDED', 'CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED')
                           AND answer <> $11)
           AND NOT EXISTS (SELECT FROM bank_evidence e WHERE e.attempt_key = a.attempt_key
                           AND e.answer IN ('NEVER_RECEIVED', 'STILL_PROCESSING')
                           AND EXISTS (SELECT FROM bank_evidence c WHERE c.attempt_key = e.attempt_key
                                       AND c.answer = $11 AND c.evidence_id < e.evidence_id))
           AND NOT EXISTS (SELECT FROM payout_cancellation_delivery
                           WHERE attempt_key = a.attempt_key AND outcome <> $11)
           AND NOT EXISTS (SELECT FROM payout_movement_delivery WHERE attempt_key = a.attempt_key)
           AND NOT EXISTS (SELECT FROM payout_cancellation_delivery
                           WHERE attempt_key = a.attempt_key AND state = 'HELD')
           AND NOT EXISTS (SELECT FROM pretend_bank_return
                           WHERE r.transaction_number IN (original_number, return_number))
           AND NOT EXISTS (SELECT FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM bank_statement_line
                           WHERE request_id = a.attempt_key OR transaction_number = r.transaction_number)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(company_account)
    .bind(fence.map(|f| f.incarnation))
    .bind(fence.map(|f| f.revision))
    .bind(fence.map(|f| f.obligation_revision))
    .bind(closing.name())
    .fetch_optional(db)
    .await?;
    Ok(number.map(|transaction_number| Cancellation {
        attempt,
        transaction_number,
    }))
}

pub struct Movement<'a> {
    attempt: &'a Attempt<'a>,
    transaction_number: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovementHold {
    Contradictory,
    Multiple,
}

pub enum MovementEvidence<'a> {
    Absent,
    Held(MovementHold),
    Proven(Movement<'a>),
}

impl Movement<'_> {
    pub fn transaction_number(&self) -> i64 {
        self.transaction_number
    }

    pub fn attempt(&self) -> &Attempt<'_> {
        self.attempt
    }
}

pub async fn prove_movement<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<Option<Movement<'a>>, sqlx::Error> {
    Ok(
        match inspect_movement(database, attempt, company_account, zone).await? {
            MovementEvidence::Proven(movement) => Some(movement),
            MovementEvidence::Absent | MovementEvidence::Held(_) => None,
        },
    )
}

pub async fn inspect_movement<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<MovementEvidence<'a>, sqlx::Error> {
    if company_account.trim().is_empty() {
        return Ok(MovementEvidence::Absent);
    }
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let evidence = inspect_in(&mut tx, attempt, company_account, zone).await?;
    tx.commit().await?;
    Ok(evidence)
}

pub struct EvidenceCase<'a> {
    attempt: &'a Attempt<'a>,
}

impl EvidenceCase<'_> {
    pub fn attempt(&self) -> &Attempt<'_> {
        self.attempt
    }
}

pub async fn evidence_case<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
) -> Result<Option<EvidenceCase<'a>>, sqlx::Error> {
    let recorded: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payout_attempt a
         JOIN payout_evidence_case c USING (attempt_key)
         WHERE a.payment_id = $1 AND a.attempt_key = $2 AND a.merchant_id = $3
           AND a.account_id = $4 AND a.amount = $5 AND a.currency = $6)",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .fetch_one(database.pool())
    .await?;
    Ok(recorded.then_some(EvidenceCase { attempt }))
}

pub async fn open_evidence_case(
    database: &Database,
    attempt: &Attempt<'_>,
    company_account: &str,
    zone: &BusinessZone,
    assignee: &str,
    review_at: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    if company_account.trim().is_empty() || !well_formed_request_id(assignee) {
        return Ok(false);
    }
    let open = || {
        open_case_once(
            database,
            attempt,
            company_account,
            zone,
            assignee,
            review_at,
        )
    };
    match open().await {
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("40001") => {
            open().await
        }
        result => result,
    }
}

async fn open_case_once(
    database: &Database,
    attempt: &Attempt<'_>,
    company_account: &str,
    zone: &BusinessZone,
    assignee: &str,
    review_at: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let reason = match inspect_in(&mut tx, attempt, company_account, zone).await? {
        MovementEvidence::Held(MovementHold::Multiple) => "MULTIPLE",
        MovementEvidence::Held(MovementHold::Contradictory) => "CONTRADICTORY",
        MovementEvidence::Absent | MovementEvidence::Proven(_) => return Ok(false),
    };
    let inserted = sqlx::query(
        "INSERT INTO payout_evidence_case (attempt_key, initial_reason, assignee, review_at)
         SELECT $1, $2, $3, $4::timestamptz WHERE $4 > statement_timestamp()
         ON CONFLICT (attempt_key) DO NOTHING",
    )
    .bind(attempt.attempt_key)
    .bind(reason)
    .bind(assignee)
    .bind(review_at)
    .execute(&mut *tx)
    .await?;
    hold_delivery(&mut tx, attempt.attempt_key).await?;
    tx.commit().await?;
    Ok(inserted.rows_affected() == 1)
}

pub(super) async fn inspect_in<'a>(
    db: &mut sqlx::PgConnection,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<MovementEvidence<'a>, sqlx::Error> {
    let movement = movement_in(db, attempt, company_account, zone).await?;
    if let Some(movement) = movement {
        return Ok(MovementEvidence::Proven(movement));
    }
    let held: Option<String> = sqlx::query_scalar(
            "SELECT coalesce((SELECT initial_reason FROM payout_evidence_case WHERE attempt_key = $2), CASE
               WHEN (SELECT count(DISTINCT transaction_number)
                     FROM bank_statement_line_in_force WHERE request_id = $2) > 1
                 THEN 'MULTIPLE'
               WHEN (EXISTS (SELECT 1 FROM bank_evidence
                             WHERE attempt_key = $2 AND answer = 'LANDED')
                     AND EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = $2
                                 AND answer IN ('CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED')))
                 OR EXISTS (SELECT 1 FROM bank_evidence
                            WHERE attempt_key = $2 AND answer = 'REFUSED_BUT_MOVED')
                 OR (EXISTS (SELECT 1 FROM pretend_bank_received_transfer
                             WHERE request_id = $2 AND money_moved)
                     AND EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = $2
                                 AND answer IN ('CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED')))
                 OR (EXISTS (SELECT 1 FROM bank_evidence
                             WHERE attempt_key = $2 AND answer = 'LANDED')
                     AND EXISTS (SELECT 1 FROM pretend_bank_received_transfer
                                 WHERE request_id = $2 AND money_moved))
                 OR EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $2)
                 THEN 'CONTRADICTORY'
             END)
             FROM payout_attempt
             WHERE payment_id = $1 AND attempt_key = $2 AND merchant_id = $3
               AND account_id = $4 AND amount = $5 AND currency = $6
               AND NOT EXISTS (SELECT 1 FROM pretend_bank_received_transfer
                               WHERE request_id = $2 AND from_account <> $7)",
        )
        .bind(attempt.payment_id)
        .bind(attempt.attempt_key)
        .bind(attempt.merchant_id)
        .bind(attempt.account_id)
        .bind(attempt.amount)
        .bind(attempt.currency)
        .bind(company_account)
        .fetch_optional(db)
        .await?
        .flatten();
    Ok(match held.as_deref() {
        Some("MULTIPLE") => MovementEvidence::Held(MovementHold::Multiple),
        Some(_) => MovementEvidence::Held(MovementHold::Contradictory),
        None => MovementEvidence::Absent,
    })
}

async fn movement_in<'a>(
    db: &mut sqlx::PgConnection,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<Option<Movement<'a>>, sqlx::Error> {
    let number = sqlx::query_scalar(
        "SELECT r.transaction_number FROM payout_attempt a
         JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
         JOIN pretend_bank_received_transfer r ON r.request_id = a.attempt_key
         WHERE a.payment_id = $1 AND a.attempt_key = $2 AND a.merchant_id = $3
           AND a.account_id = $4 AND a.amount = $5 AND a.currency = $6
           AND NOT EXISTS (SELECT 1 FROM payout_evidence_case WHERE attempt_key = a.attempt_key)
           AND b.membership_id = a.merchant_id::text AND b.bank_account_number = r.to_account
           AND r.from_account = $7 AND r.from_account <> r.to_account
           AND r.amount = a.amount AND r.transaction_number > 0
           AND r.bank_decision = 'ACCEPTED' AND NOT r.cancelled AND r.money_moved
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND EXISTS (SELECT 1 FROM bank_evidence
                       WHERE attempt_key = a.attempt_key AND answer = 'LANDED')
           AND NOT EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = a.attempt_key
                           AND answer IN ('CANCELLED', 'REFUSED', 'REFUSED_BUT_MOVED'))
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = a.attempt_key)
           AND NOT EXISTS (SELECT 1 FROM pretend_bank_return WHERE return_number = r.transaction_number)
           AND NOT EXISTS (SELECT 1 FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_line l JOIN bank_statement s USING (day, revision)
               WHERE (l.request_id = a.attempt_key OR l.transaction_number = r.transaction_number)
                 AND (l.request_id <> a.attempt_key OR l.transaction_number <> r.transaction_number
                      OR s.account <> r.from_account OR l.amount <> -r.amount
                      OR l.booked_at <> r.received_at OR l.day <> (r.received_at AT TIME ZONE $8)::date))
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_in_force s
               WHERE s.day = (r.received_at AT TIME ZONE $8)::date
                 AND NOT EXISTS (SELECT 1 FROM bank_statement_line l
                                 WHERE l.day = s.day AND l.revision = s.revision
                                   AND l.transaction_number = r.transaction_number))",
    )
    .bind(attempt.payment_id)
    .bind(attempt.attempt_key)
    .bind(attempt.merchant_id)
    .bind(attempt.account_id)
    .bind(attempt.amount)
    .bind(attempt.currency)
    .bind(company_account)
    .bind(zone.name())
    .fetch_optional(db)
    .await?;
    Ok(number.map(|transaction_number| Movement {
        attempt,
        transaction_number,
    }))
}

pub struct Return<'a> {
    original: Movement<'a>,
    return_number: i64,
}

impl Return<'_> {
    pub fn original(&self) -> &Movement<'_> {
        &self.original
    }

    pub fn return_number(&self) -> i64 {
        self.return_number
    }
}

pub async fn prove_return<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<Option<Return<'a>>, sqlx::Error> {
    if company_account.trim().is_empty() {
        return Ok(None);
    }
    let mut tx = database.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let proof = return_in(&mut tx, attempt, company_account, zone).await?;
    tx.commit().await?;
    Ok(proof)
}

pub(super) async fn return_in<'a>(
    db: &mut sqlx::PgConnection,
    attempt: &'a Attempt<'a>,
    company_account: &str,
    zone: &BusinessZone,
) -> Result<Option<Return<'a>>, sqlx::Error> {
    let Some(original) = movement_in(db, attempt, company_account, zone).await? else {
        return Ok(None);
    };
    let number = sqlx::query_scalar(
        "SELECT r.transaction_number FROM pretend_bank_return link
         JOIN pretend_bank_received_transfer o ON o.transaction_number = link.original_number
         JOIN pretend_bank_received_transfer r ON r.transaction_number = link.return_number
         WHERE o.transaction_number = $1 AND r.request_id <> o.request_id
           AND r.from_account = o.to_account AND r.to_account = o.from_account
           AND r.amount = o.amount AND r.received_at >= o.received_at
           AND r.bank_decision = 'ACCEPTED' AND r.money_moved AND NOT r.cancelled
           AND r.refusal_code IS NULL AND r.refusal_message IS NULL
           AND NOT EXISTS (SELECT 1 FROM pretend_bank_return other
                           WHERE (other.original_number = $1 AND other.return_number <> link.return_number)
                              OR other.original_number = link.return_number)
           AND NOT EXISTS (SELECT 1 FROM payout_attempt WHERE attempt_key = r.request_id)
           AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = r.request_id)
           AND NOT EXISTS (SELECT 1 FROM pretend_bank_booking_correction
                           WHERE transaction_number = r.transaction_number)
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_line l JOIN bank_statement s USING (day, revision)
               WHERE (l.request_id = r.request_id OR l.transaction_number = r.transaction_number)
                 AND (l.request_id <> r.request_id OR l.transaction_number <> r.transaction_number
                      OR s.account <> r.to_account OR l.amount <> r.amount
                      OR l.booked_at <> r.received_at OR l.day <> (r.received_at AT TIME ZONE $2)::date))
           AND NOT EXISTS (
               SELECT 1 FROM bank_statement_in_force s
               WHERE s.day = (r.received_at AT TIME ZONE $2)::date
                 AND NOT EXISTS (SELECT 1 FROM bank_statement_line l
                                 WHERE l.day = s.day AND l.revision = s.revision
                                   AND l.transaction_number = r.transaction_number))",
    )
    .bind(original.transaction_number)
    .bind(zone.name())
    .fetch_optional(db)
    .await?;
    Ok(number.map(|return_number| Return {
        original,
        return_number,
    }))
}
