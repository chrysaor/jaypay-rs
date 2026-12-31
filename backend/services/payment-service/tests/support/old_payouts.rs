use serde_json::Value;
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use uuid::Uuid;

use super::Postgres;

const HANDED_OVER_BY_0_21_0: &str = include_str!("../fixtures/handed_over_by_0_21_0.json");

pub async fn migrated_to(postgres: &Postgres, version: i64) -> PgConnection {
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(version, &mut connection)
        .await
        .unwrap();
    let handed_over: Value = serde_json::from_str(HANDED_OVER_BY_0_21_0).unwrap();
    sqlx::raw_sql("DELETE FROM payout_authority")
        .execute(&mut connection)
        .await
        .unwrap();
    for table in ["payout_authority", "payout_authority_change", "payout_stop"] {
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {table} OVERRIDING SYSTEM VALUE \
             SELECT * FROM jsonb_populate_recordset(NULL::{table}, $1)"
        )))
        .bind(&handed_over[table])
        .execute(&mut connection)
        .await
        .unwrap();
    }
    connection
}

const PRICE: i64 = 10_000;
const FEE: i64 = 300;
const PAYOUT: i64 = PRICE - FEE;

#[derive(Clone, Copy)]
pub enum Payout {
    NotStarted,
    Started,
    Quoted { owed: i64, kept: i64, posted: bool },
}

impl Payout {
    pub const WHOLE: Payout = Payout::Quoted {
        owed: PAYOUT,
        kept: 0,
        posted: true,
    };
}

pub async fn payment(
    connection: &mut PgConnection,
    merchant: i64,
    status: &str,
    payout: Payout,
) -> i64 {
    let (owed, kept, started, posted) = match payout {
        Payout::NotStarted => (None, None, false, false),
        Payout::Started => (None, None, true, false),
        Payout::Quoted { owed, kept, posted } => (Some(owed), Some(kept), true, posted),
    };
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, public_id, \
           payout_owed, payout_offset, payout_fee, payout_started_at, payout_posted_at, settled_at) \
         VALUES (gen_random_uuid()::text, 1, $1, $2, 300, $3, $4, $5, now() - interval '3 days', \
           CASE WHEN $5 IN ('PAID', 'SETTLED') THEN now() - interval '3 days' END, gen_random_uuid(), \
           $6, $7, CASE WHEN $6 IS NOT NULL THEN $3 END, \
           CASE WHEN $8 THEN now() - interval '2 days' END, \
           CASE WHEN $9 THEN now() - interval '2 days' END, \
           CASE WHEN $5 = 'SETTLED' THEN now() - interval '1 day' END) RETURNING payment_id",
    )
    .bind(merchant)
    .bind(PRICE)
    .bind(FEE)
    .bind(PAYOUT)
    .bind(status)
    .bind(owed)
    .bind(kept)
    .bind(started)
    .bind(posted)
    .fetch_one(connection)
    .await
    .unwrap()
}

pub async fn attempt(
    connection: &mut PgConnection,
    payment: i64,
    attempt: i32,
    status: &str,
) -> i64 {
    let payout: i64 = sqlx::query_scalar(
        "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, \
           payout_status, requested_at, answered_at, public_id, refusal_code, refusal_message, \
           acknowledged_at) \
         SELECT 'settlement-' || $1 || '-' || $2, franchise_id, \
           coalesce(payout_owed - payout_offset, payout), 'Mizuho Bank', '100-' || $1, $3, \
           now() - interval '2 days' + make_interval(mins => $2), \
           CASE WHEN $3 NOT IN ('UNCONFIRMED', 'PROCESSING') \
                THEN now() - interval '2 days' + make_interval(mins => $2 + 1) END, \
           gen_random_uuid(), \
           CASE WHEN $3 IN ('REFUSED', 'PAID_DESPITE_REFUSAL') THEN 'ACCOUNT_CLOSED' END, \
           CASE WHEN $3 IN ('REFUSED', 'PAID_DESPITE_REFUSAL') THEN 'The account is closed' END, \
           CASE WHEN $3 IN ('CLOSED_BUT_PAID', 'PAID_DESPITE_REFUSAL') THEN now() - interval '1 day' END \
         FROM payment WHERE payment_id = $1 RETURNING payout_id",
    )
    .bind(payment)
    .bind(attempt)
    .bind(status)
    .fetch_one(&mut *connection)
    .await
    .unwrap();
    sqlx::query("INSERT INTO payout_payment (payout_id, payment_id, attempt) VALUES ($1, $2, $3)")
        .bind(payout)
        .bind(payment)
        .bind(attempt)
        .execute(connection)
        .await
        .unwrap();
    payout
}

async fn changed(connection: &mut PgConnection, payout: i64, change: &'static str) {
    let done = sqlx::query(AssertSqlSafe(format!(
        "UPDATE payout SET {change} WHERE payout_id = $1"
    )))
    .bind(payout)
    .execute(connection)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1);
}

async fn acted(connection: &mut PgConnection, payout: i64, action: &str, before: &str) {
    sqlx::query(
        "INSERT INTO review_action (payment_id, payout_id, action, status_before, reason_code, reason, staff) \
         SELECT payment_id, payout_id, $2, $3, 'OTHER', 'Seen in the statement of the bank', 'operator-lee' \
         FROM payout_payment WHERE payout_id = $1",
    )
    .bind(payout)
    .bind(action)
    .bind(before)
    .execute(connection)
    .await
    .unwrap();
}

async fn refunded(
    connection: &mut PgConnection,
    payment: i64,
    amount: i64,
    status: &str,
    after_payout: bool,
) {
    let fee_back = amount * FEE / PRICE;
    sqlx::query(
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
           merchant_share, reason, requester_kind, requester, refund_status, requested_at, \
           ledger_attempts, line_mode, asked_after_payout, after_payout) \
         SELECT payment_id, franchise_id, 1, gen_random_uuid()::text, $2, $3, $2 - $3, 'DUPLICATE', \
           'STAFF', 'kim', $4, now() - interval '1 day', 1, 'LEDGER', $5, $5 \
         FROM payment WHERE payment_id = $1",
    )
    .bind(payment)
    .bind(amount)
    .bind(fee_back)
    .bind(status)
    .bind(after_payout)
    .execute(&mut *connection)
    .await
    .unwrap();
    if status == "SUCCEEDED" {
        sqlx::query(
            "UPDATE payment SET refunded_amount = refunded_amount + $2, refunded_fee = refunded_fee + $3 \
             WHERE payment_id = $1",
        )
        .bind(payment)
        .bind(amount)
        .bind(fee_back)
        .execute(connection)
        .await
        .unwrap();
    }
}

pub struct Ended {
    pub payouts: i64,
    pub actions: i64,
}

pub async fn ended(connection: &mut PgConnection) -> Ended {
    let paid_at_once = payment(connection, 11, "SETTLED", Payout::WHOLE).await;
    attempt(connection, paid_at_once, 1, "PAID").await;

    let paid_at_last = payment(connection, 11, "SETTLED", Payout::WHOLE).await;
    attempt(connection, paid_at_last, 1, "REFUSED").await;
    attempt(connection, paid_at_last, 2, "NOT_SENT").await;
    let closed = attempt(connection, paid_at_last, 3, "CLOSED_AS_NOT_PAID").await;
    changed(
        connection,
        closed,
        "closed_without_the_bank = true, bank_answered_after_close_at = now() - interval '1 day'",
    )
    .await;
    acted(connection, closed, "CLOSE", "NEEDS_REVIEW").await;
    attempt(connection, paid_at_last, 4, "PAID").await;

    let despite = payment(connection, 11, "SETTLED", Payout::WHOLE).await;
    let refused_and_paid = attempt(connection, despite, 1, "PAID_DESPITE_REFUSAL").await;
    acted(
        connection,
        refused_and_paid,
        "ACKNOWLEDGE",
        "PAID_DESPITE_REFUSAL",
    )
    .await;

    let by_a_person = payment(connection, 12, "SETTLED", Payout::WHOLE).await;
    let closed_as_paid = attempt(connection, by_a_person, 1, "CLOSED_AS_PAID").await;
    acted(connection, closed_as_paid, "CLOSE", "NEEDS_REVIEW").await;

    let twice = payment(connection, 12, "SETTLED", Payout::WHOLE).await;
    let landed_late = attempt(connection, twice, 1, "CLOSED_BUT_PAID").await;
    changed(
        connection,
        landed_late,
        "closed_without_the_bank = true, bank_answered_after_close_at = now() - interval '1 day', \
         claim_booked_at = now() - interval '1 day'",
    )
    .await;
    acted(
        connection,
        landed_late,
        "ACKNOWLEDGE_CLOSED_BUT_PAID",
        "CLOSED_BUT_PAID",
    )
    .await;
    attempt(connection, twice, 2, "PAID").await;

    let twice_and_not_claimed = payment(connection, 12, "SETTLED", Payout::WHOLE).await;
    attempt(connection, twice_and_not_claimed, 1, "CLOSED_BUT_PAID").await;

    let refunded_in_part = payment(connection, 12, "SETTLED", Payout::WHOLE).await;
    attempt(connection, refunded_in_part, 1, "PAID").await;
    refunded(connection, refunded_in_part, 2_000, "SUCCEEDED", true).await;
    refunded(connection, refunded_in_part, 1_000, "REQUESTED", true).await;

    let refunded_whole = payment(connection, 13, "SETTLED", Payout::WHOLE).await;
    attempt(connection, refunded_whole, 1, "REFUSED").await;
    attempt(connection, refunded_whole, 2, "PAID").await;
    refunded(connection, refunded_whole, PRICE, "SUCCEEDED", true).await;

    let refunded_before = payment(
        connection,
        13,
        "SETTLED",
        Payout::Quoted {
            owed: PAYOUT - 2_910,
            kept: 0,
            posted: true,
        },
    )
    .await;
    refunded(connection, refunded_before, 3_000, "SUCCEEDED", false).await;
    attempt(connection, refunded_before, 1, "PAID").await;

    let set_off = payment(
        connection,
        13,
        "SETTLED",
        Payout::Quoted {
            owed: PAYOUT,
            kept: 4_000,
            posted: true,
        },
    )
    .await;
    attempt(connection, set_off, 1, "NOT_SENT").await;
    attempt(connection, set_off, 2, "PAID").await;

    payment(
        connection,
        13,
        "SETTLED",
        Payout::Quoted {
            owed: PAYOUT,
            kept: PAYOUT,
            posted: true,
        },
    )
    .await;

    let settled_and_never_paid = payment(connection, 14, "SETTLED", Payout::WHOLE).await;
    attempt(connection, settled_and_never_paid, 1, "NOT_SENT").await;
    let failed_and_paid = payment(connection, 14, "FAILED", Payout::NotStarted).await;
    attempt(connection, failed_and_paid, 1, "PAID").await;
    payment(connection, 14, "REQUESTED", Payout::NotStarted).await;
    payment(connection, 14, "FAILED", Payout::NotStarted).await;

    let of_nothing = payment(connection, 15, "PAID", Payout::NotStarted).await;
    refunded(connection, of_nothing, PRICE, "SUCCEEDED", false).await;

    Ended {
        payouts: 18,
        actions: 4,
    }
}

#[derive(Clone, Copy)]
pub enum Left {
    Open(&'static str),
    ClosedWithoutTheBank,
    NotAcknowledged(&'static str),
    ClaimNotBooked,
    PayoutOfNoPayment,
    PayoutOfTwoPayments,
    WithoutAPublicId,
    PaidOutNotSettled,
    RefusedAndStillPaid,
    QuotedAndNeverTried,
    StartedAndNeverQuoted,
    PreparedBy0_22_0,
}

impl Left {
    pub async fn left(self, connection: &mut PgConnection) -> i64 {
        match self {
            Left::Open(status) => {
                let paid = payment(connection, 21, "PAID", Payout::WHOLE).await;
                attempt(connection, paid, 1, status).await;
                paid
            }
            Left::ClosedWithoutTheBank => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                let closed = attempt(connection, settled, 1, "CLOSED_AS_NOT_PAID").await;
                changed(connection, closed, "closed_without_the_bank = true").await;
                attempt(connection, settled, 2, "PAID").await;
                settled
            }
            Left::NotAcknowledged(status) => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                let landed = attempt(connection, settled, 1, status).await;
                changed(connection, landed, "acknowledged_at = NULL").await;
                settled
            }
            Left::ClaimNotBooked => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                attempt(connection, settled, 1, "CLOSED_BUT_PAID").await;
                attempt(connection, settled, 2, "PAID").await;
                settled
            }
            Left::PayoutOfNoPayment => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                let paid = attempt(connection, settled, 1, "PAID").await;
                sqlx::query("DELETE FROM payout_payment WHERE payout_id = $1")
                    .bind(paid)
                    .execute(connection)
                    .await
                    .unwrap();
                settled
            }
            Left::PayoutOfTwoPayments => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                let other = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                attempt(connection, other, 1, "PAID").await;
                let paid = attempt(connection, settled, 1, "PAID").await;
                sqlx::query(
                    "INSERT INTO payout_payment (payout_id, payment_id, attempt) VALUES ($1, $2, 2)",
                )
                .bind(paid)
                .bind(other)
                .execute(connection)
                .await
                .unwrap();
                settled
            }
            Left::WithoutAPublicId => {
                let settled = payment(connection, 21, "SETTLED", Payout::WHOLE).await;
                let paid = attempt(connection, settled, 1, "PAID").await;
                changed(connection, paid, "public_id = NULL").await;
                settled
            }
            Left::PaidOutNotSettled => {
                let paid = payment(connection, 21, "PAID", Payout::WHOLE).await;
                attempt(connection, paid, 1, "PAID").await;
                paid
            }
            Left::RefusedAndStillPaid => {
                let paid = payment(connection, 21, "PAID", Payout::WHOLE).await;
                attempt(connection, paid, 1, "REFUSED").await;
                paid
            }
            Left::QuotedAndNeverTried => payment(connection, 21, "PAID", Payout::WHOLE).await,
            Left::StartedAndNeverQuoted => payment(connection, 21, "PAID", Payout::Started).await,
            Left::PreparedBy0_22_0 => {
                let paid = payment(connection, 21, "PAID", Payout::NotStarted).await;
                sqlx::query("INSERT INTO payout_preparation (payment_id) VALUES ($1)")
                    .bind(paid)
                    .execute(connection)
                    .await
                    .unwrap();
                paid
            }
        }
    }
}

async fn prepared(connection: &mut PgConnection, payment: i64, source: &str) {
    sqlx::query("INSERT INTO payout_preparation (payment_id, batch_source) VALUES ($1, $2)")
        .bind(payment)
        .bind(source)
        .execute(connection)
        .await
        .unwrap();
}

async fn handed_over(connection: &mut PgConnection, payment: i64, taken: bool, refused: bool) {
    sqlx::query(
        "INSERT INTO old_payout_handover (payment_id, run_id, sent, attempts, staff, reason_code, reason, \
           handed_over_at, refused_as, refused_at) \
         SELECT payment.payment_id, gen_random_uuid(), payment.payout_owed - payment.payout_offset, \
           ARRAY(SELECT payout.request_id::text FROM payout_payment JOIN payout USING (payout_id) \
                 WHERE payout_payment.payment_id = payment.payment_id ORDER BY payout_payment.attempt), \
           'admin-kim', 'OTHER', 'Cutover to the batches', \
           CASE WHEN $2 THEN now() - interval '1 day' END, \
           CASE WHEN $3 THEN 'TRANSFER_NOT_PROVED' END, CASE WHEN $3 THEN now() - interval '1 day' END \
         FROM payment WHERE payment.payment_id = $1",
    )
    .bind(payment)
    .bind(taken)
    .bind(refused)
    .execute(connection)
    .await
    .unwrap();
}

pub async fn in_a_batch(
    connection: &mut PgConnection,
    payment: i64,
    day: &str,
    outcome: Option<&str>,
    returned: bool,
) -> Uuid {
    let batch = Uuid::now_v7();
    let number = i64::from(batch.as_fields().0) + payment;
    let moved = outcome == Some("MOVED");
    sqlx::query(
        "INSERT INTO payout_batch (batch_id, merchant_id, payout_day, amount, payments, made_at, \
           linked_to, linked_payments, linked_amount, linked_at, outcome, concluded_at, \
           transaction_number, settled_to, settled_payments, settled_at, return_told_at, return_number) \
         SELECT $1, franchise_id, $2::date, greatest(payout_owed - payout_offset, 1), 1, now() - interval '1 day', \
           payment_id, 1, greatest(payout_owed - payout_offset, 1), now() - interval '1 day', \
           $3, CASE WHEN $3 IS NOT NULL THEN now() - interval '20 hours' END, \
           CASE WHEN $4 THEN $6 END, CASE WHEN $4 THEN payment_id END, CASE WHEN $4 THEN 1 ELSE 0 END, \
           CASE WHEN $4 THEN now() - interval '19 hours' END, \
           CASE WHEN $5 THEN now() - interval '10 hours' END, CASE WHEN $5 THEN $6 + 1 END \
         FROM payment WHERE payment_id = $7",
    )
    .bind(batch)
    .bind(day)
    .bind(outcome)
    .bind(moved)
    .bind(returned)
    .bind(number)
    .bind(payment)
    .execute(&mut *connection)
    .await
    .unwrap();
    sqlx::query("INSERT INTO payout_batch_payment (batch_id, payment_id) VALUES ($1, $2)")
        .bind(batch)
        .bind(payment)
        .execute(connection)
        .await
        .unwrap();
    batch
}

pub struct OfTheBatches {
    pub payouts: i64,
}

pub async fn of_the_batches(connection: &mut PgConnection) -> OfTheBatches {
    let handed = payment(connection, 31, "PAID", Payout::WHOLE).await;
    attempt(connection, handed, 1, "REFUSED").await;
    attempt(connection, handed, 2, "NOT_SENT").await;
    handed_over(connection, handed, true, false).await;
    prepared(connection, handed, "HANDOVER").await;

    let raised = payment(connection, 31, "PAID", Payout::WHOLE).await;
    handed_over(connection, raised, true, false).await;
    prepared(connection, raised, "RAISE").await;

    let quoted = payment(connection, 31, "PAID", Payout::WHOLE).await;
    prepared(connection, quoted, "QUOTE").await;

    let handed_and_leaving = payment(connection, 32, "PAID", Payout::WHOLE).await;
    let closed = attempt(connection, handed_and_leaving, 1, "CLOSED_AS_NOT_PAID").await;
    changed(
        connection,
        closed,
        "closed_without_the_bank = true, bank_answered_after_close_at = now() - interval '2 days'",
    )
    .await;
    handed_over(connection, handed_and_leaving, true, false).await;
    prepared(connection, handed_and_leaving, "HANDOVER").await;
    in_a_batch(connection, handed_and_leaving, "2027-01-18", None, false).await;

    let handed_and_paid = payment(connection, 32, "SETTLED", Payout::WHOLE).await;
    attempt(connection, handed_and_paid, 1, "REFUSED").await;
    handed_over(connection, handed_and_paid, true, false).await;
    prepared(connection, handed_and_paid, "HANDOVER").await;
    in_a_batch(
        connection,
        handed_and_paid,
        "2027-01-15",
        Some("MOVED"),
        false,
    )
    .await;

    let moved = payment(connection, 33, "SETTLED", Payout::WHOLE).await;
    prepared(connection, moved, "QUOTE").await;
    in_a_batch(connection, moved, "2027-01-15", Some("MOVED"), false).await;

    let returned = payment(connection, 33, "SETTLED", Payout::WHOLE).await;
    prepared(connection, returned, "QUOTE").await;
    in_a_batch(connection, returned, "2027-01-14", Some("MOVED"), true).await;

    let returned_and_leaving = payment(connection, 34, "SETTLED", Payout::WHOLE).await;
    prepared(connection, returned_and_leaving, "QUOTE").await;
    in_a_batch(
        connection,
        returned_and_leaving,
        "2027-01-14",
        Some("MOVED"),
        true,
    )
    .await;
    in_a_batch(connection, returned_and_leaving, "2027-01-18", None, false).await;

    let refused = payment(connection, 34, "PAID", Payout::WHOLE).await;
    prepared(connection, refused, "QUOTE").await;
    in_a_batch(connection, refused, "2027-01-15", Some("REFUSED"), false).await;

    let of_nothing = payment(
        connection,
        35,
        "SETTLED",
        Payout::Quoted {
            owed: PAYOUT,
            kept: PAYOUT,
            posted: true,
        },
    )
    .await;
    handed_over(connection, of_nothing, true, false).await;

    OfTheBatches { payouts: 4 }
}

#[derive(Clone, Copy)]
pub enum Handover {
    Asked,
    Refused,
}

pub async fn handover(connection: &mut PgConnection, handover: Handover) -> i64 {
    let paid = payment(connection, 36, "PAID", Payout::WHOLE).await;
    attempt(connection, paid, 1, "REFUSED").await;
    handed_over(
        connection,
        paid,
        false,
        matches!(handover, Handover::Refused),
    )
    .await;
    paid
}

const ATTEMPT_OF_0_22_0: &str = "\
WITH previous AS ( \
    SELECT payout_payment.attempt, payout.payout_status, \
           coalesce(payout.payout_status = 'CLOSED_AS_NOT_PAID' AND payout.closed_without_the_bank \
                    AND payout.bank_answered_after_close_at IS NULL, false) AS bank_silent_since_close \
    FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
    WHERE payout_payment.payment_id = $6 \
    ORDER BY payout_payment.attempt DESC LIMIT 1), \
claimed AS ( \
    INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, public_id) \
    SELECT $1, $2, $3, $4, $5, 'UNCONFIRMED', now(), $9 \
    WHERE coalesce((SELECT attempt FROM previous), 0) = $7 - 1 \
      AND EXISTS (SELECT 1 FROM payment posted WHERE posted.payment_id = $6 \
                  AND posted.payout_owed IS NOT NULL AND posted.payout_posted_at IS NOT NULL) \
      AND coalesce((SELECT payout_status = ANY($8) AND NOT bank_silent_since_close FROM previous), true) \
      AND NOT EXISTS (SELECT 1 FROM payout_payment earlier \
                      JOIN payout closed ON closed.payout_id = earlier.payout_id \
                      WHERE earlier.payment_id = $6 AND closed.payout_status = 'CLOSED_BUT_PAID') \
    ON CONFLICT (request_id) DO NOTHING \
    RETURNING payout_id) \
INSERT INTO payout_payment (payout_id, payment_id, attempt) \
SELECT payout_id, $6, $7 FROM claimed";
const QUOTE_OF_0_22_0: &str = "\
UPDATE payment SET payout_started_at = coalesce(payout_started_at, now()), \
                   payout_owed = $2, payout_offset = $3, payout_fee = $4, \
                   payout_quote = payout_quote + 1, payout_posted_at = NULL \
WHERE payment_id = $1 RETURNING payout_quote";
const POSTED_OF_0_22_0: &str = "\
UPDATE payment SET payout_posted_at = coalesce(payout_posted_at, now()) \
WHERE payment_id = $1 AND payout_owed IS NOT NULL AND payout_quote = $2 \
RETURNING payment_id";
const ANSWER_OF_0_22_0: &str = "\
WITH changed AS (UPDATE payout SET payout_status = $3, answered_at = now(), unanswered_since = NULL \
                 WHERE request_id = $1 AND payout_status = ANY($2) RETURNING payout_status) \
SELECT payout_status, true AS changed FROM changed UNION ALL \
SELECT payout_status, false AS changed FROM payout WHERE request_id = $1 AND NOT EXISTS (SELECT 1 FROM changed)";
const NEW_ATTEMPT_OF_0_22_0: &str = "\
INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, public_id) \
VALUES ($1, $2, $3, $4, $5, 'UNCONFIRMED', now(), $6) \
ON CONFLICT (request_id) DO NOTHING RETURNING payout_id";
const LINK_OF_0_22_0: &str =
    "INSERT INTO payout_payment (payout_id, payment_id, attempt) VALUES ($1, $2, $3)";
const CLOSE_OF_0_22_0: &str = "\
UPDATE payout SET payout_status = $2, answered_at = now(), unanswered_since = NULL, \
       closed_without_the_bank = $3 \
FROM payout_payment \
WHERE payout.payout_id = $1 AND payout.payout_status = 'NEEDS_REVIEW' \
  AND payout_payment.payout_id = payout.payout_id \
  AND NOT EXISTS (SELECT 1 FROM payout_payment later \
                  WHERE later.payment_id = payout_payment.payment_id \
                    AND later.attempt > payout_payment.attempt) \
RETURNING payout_payment.payment_id";
const ANSWER_AFTER_CLOSE_OF_0_22_0: &str = "\
UPDATE payout SET payout_status = $2, bank_answered_after_close_at = now(), \
       refusal_code = coalesce($3, refusal_code), refusal_message = coalesce($4, refusal_message) \
WHERE request_id = $1 AND payout_status = 'CLOSED_AS_NOT_PAID' \
  AND closed_without_the_bank AND bank_answered_after_close_at IS NULL";
const ACKNOWLEDGE_OF_0_22_0: &str = "\
WITH acknowledged AS ( \
    UPDATE payout SET acknowledged_at = now() \
    WHERE payout_id = $1 AND payout_status = $6 AND acknowledged_at IS NULL \
    RETURNING payout_id) \
INSERT INTO review_action \
(payment_id, payout_id, action, status_before, reason_code, reason, reference, staff) \
SELECT payout_payment.payment_id, $1, $7, $6, $2, $3, $4, $5 \
FROM acknowledged JOIN payout_payment ON payout_payment.payout_id = acknowledged.payout_id";
const CLAIM_BOOKED_OF_0_22_0: &str =
    "UPDATE payout SET claim_booked_at = now() WHERE payout_id = $1 AND claim_booked_at IS NULL";
const SETTLE_OF_0_22_0: &str = "\
UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
WHERE payment_id = $1 AND payment_status = 'PAID' \
  AND ((payout_owed = payout_offset AND payout_posted_at IS NOT NULL) \
       OR EXISTS (SELECT 1 FROM payout_payment \
                  JOIN payout ON payout.payout_id = payout_payment.payout_id \
                  WHERE payout_payment.payment_id = $1 \
                    AND payout.payout_status = ANY($2)))";
const PREPARE_OF_0_22_0: &str = "INSERT INTO payout_preparation (payment_id) VALUES ($1)";
const CLAIM_OF_0_22_0: &str = "\
UPDATE payout_preparation p SET claimed_at = now(), account_id = $2, \
       control_incarnation = $3, obligation_revision = $4 \
FROM payment \
WHERE p.payment_id = $1 AND p.claimed_at IS NULL \
  AND payment.payment_id = p.payment_id AND payment.payment_status = 'PAID' \
  AND payment.payout_posted_at IS NOT NULL AND payment.payout_quote = $5 \
  AND payment.franchise_id = $6 AND payment.payout_owed - payment.payout_offset = $7 \
  AND NOT EXISTS (SELECT 1 FROM payout_payment WHERE payment_id = p.payment_id)";
const BEFORE_A_NEW_ATTEMPT: [&str; 3] = ["NOT_SENT", "REFUSED", "CLOSED_AS_NOT_PAID"];
const MOVED_MONEY: [&str; 4] = [
    "PAID",
    "PAID_DESPITE_REFUSAL",
    "CLOSED_AS_PAID",
    "CLOSED_BUT_PAID",
];

async fn attempt_of_0_22_0(connection: &mut PgConnection, payment: i64, attempt: i32) -> String {
    let request = format!("settlement-{payment}-{attempt}");
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(&mut *connection)
            .await
            .unwrap();
    let written = sqlx::query(ATTEMPT_OF_0_22_0)
        .bind(&request)
        .bind(merchant)
        .bind(PAYOUT)
        .bind("Mizuho Bank")
        .bind("100-1")
        .bind(payment)
        .bind(attempt)
        .bind(&BEFORE_A_NEW_ATTEMPT[..])
        .bind(Uuid::now_v7())
        .execute(connection)
        .await
        .unwrap();
    assert_eq!(written.rows_affected(), 1);
    request
}

async fn quoted_by_0_22_0(connection: &mut PgConnection, payment: i64) -> i64 {
    let quote: i64 = sqlx::query_scalar(QUOTE_OF_0_22_0)
        .bind(payment)
        .bind(PAYOUT)
        .bind(0_i64)
        .bind(FEE)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let posted: i64 = sqlx::query_scalar(POSTED_OF_0_22_0)
        .bind(payment)
        .bind(quote)
        .fetch_one(connection)
        .await
        .unwrap();
    assert_eq!(posted, payment);
    quote
}

async fn answered_by_0_22_0(connection: &mut PgConnection, request: &str, from: &[&str], to: &str) {
    let (status, changed): (String, bool) = sqlx::query_as(ANSWER_OF_0_22_0)
        .bind(request)
        .bind(from)
        .bind(to)
        .fetch_one(connection)
        .await
        .unwrap();
    assert_eq!((status.as_str(), changed), (to, true));
}

#[derive(Clone, Copy)]
pub enum WrittenBy0_22_0 {
    ANewAttempt,
    AnAnswerOfTheBank,
}

impl WrittenBy0_22_0 {
    pub async fn written(self, connection: &mut PgConnection, paid: i64) {
        match self {
            WrittenBy0_22_0::ANewAttempt => {
                quoted_by_0_22_0(connection, paid).await;
                attempt_of_0_22_0(connection, paid, 1).await;
            }
            WrittenBy0_22_0::AnAnswerOfTheBank => {
                let changed = sqlx::query(
                    "UPDATE payout SET refusal_code = 'ANSWERED_LATER', refusal_message = 'Late' \
                     WHERE payout_id = (SELECT min(payout_id) FROM payout WHERE payout_status = 'REFUSED')",
                )
                .execute(connection)
                .await
                .unwrap();
                assert_eq!(changed.rows_affected(), 1);
            }
        }
    }
}

pub async fn every_statement_of_0_22_0(connection: &mut PgConnection, paid: i64) {
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(paid)
            .fetch_one(&mut *connection)
            .await
            .unwrap();
    quoted_by_0_22_0(connection, paid).await;
    let first = attempt_of_0_22_0(connection, paid, 1).await;
    answered_by_0_22_0(connection, &first, &["UNCONFIRMED"], "PROCESSING").await;
    answered_by_0_22_0(connection, &first, &["PROCESSING"], "NEEDS_REVIEW").await;
    let first_id: i64 = sqlx::query_scalar("SELECT payout_id FROM payout WHERE request_id = $1")
        .bind(&first)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let closed: i64 = sqlx::query_scalar(CLOSE_OF_0_22_0)
        .bind(first_id)
        .bind("CLOSED_AS_NOT_PAID")
        .bind(true)
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    assert_eq!(closed, paid);
    let answered = sqlx::query(ANSWER_AFTER_CLOSE_OF_0_22_0)
        .bind(&first)
        .bind("CLOSED_BUT_PAID")
        .bind(None::<&str>)
        .bind(None::<&str>)
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(answered.rows_affected(), 1);
    let acknowledged = sqlx::query(ACKNOWLEDGE_OF_0_22_0)
        .bind(first_id)
        .bind("OTHER")
        .bind("Seen in the statement of the bank")
        .bind(None::<&str>)
        .bind("operator-lee")
        .bind("CLOSED_BUT_PAID")
        .bind("ACKNOWLEDGE_CLOSED_BUT_PAID")
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(acknowledged.rows_affected(), 1);
    let booked = sqlx::query(CLAIM_BOOKED_OF_0_22_0)
        .bind(first_id)
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(booked.rows_affected(), 1);
    let second: i64 = sqlx::query_scalar(NEW_ATTEMPT_OF_0_22_0)
        .bind(format!("settlement-{paid}-2"))
        .bind(merchant)
        .bind(PAYOUT)
        .bind("Mizuho Bank")
        .bind("100-1")
        .bind(Uuid::now_v7())
        .fetch_one(&mut *connection)
        .await
        .unwrap();
    let linked = sqlx::query(LINK_OF_0_22_0)
        .bind(second)
        .bind(paid)
        .bind(2_i32)
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(linked.rows_affected(), 1);
    answered_by_0_22_0(
        connection,
        &format!("settlement-{paid}-2"),
        &["UNCONFIRMED"],
        "PAID",
    )
    .await;
    let settled = sqlx::query(SETTLE_OF_0_22_0)
        .bind(paid)
        .bind(&MOVED_MONEY[..])
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(settled.rows_affected(), 1);

    let prepared = payment(connection, merchant, "PAID", Payout::NotStarted).await;
    let quote = quoted_by_0_22_0(connection, prepared).await;
    let started = sqlx::query(PREPARE_OF_0_22_0)
        .bind(prepared)
        .execute(&mut *connection)
        .await
        .unwrap();
    assert_eq!(started.rows_affected(), 1);
    let claimed = sqlx::query(CLAIM_OF_0_22_0)
        .bind(prepared)
        .bind(7_i64)
        .bind(Uuid::now_v7())
        .bind(1_i64)
        .bind(quote)
        .bind(merchant)
        .bind(PAYOUT)
        .execute(connection)
        .await
        .unwrap();
    assert_eq!(claimed.rows_affected(), 1);
}
