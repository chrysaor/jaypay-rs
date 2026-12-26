use jaypay_common::{approval_book::carried_out_in, database::Database};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::error;
use uuid::Uuid;

use crate::{
    application::{Claimed, Remittances, Review, StoreFailed, SweepPolicy, Swept, Watched},
    domain::{
        BankAccount, BankAnswer, BankRefusal, BankState, MembershipId, NewRemittance, Receiver,
        RefundAnswer, RefundRefusal, RefundState, Remittance, RequestId, ReviewAction,
        ReviewActionKind, ReviewOutcome, ReviewReason, Settles, Status,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

const MEMBER: &str = "MEMBER";
const LONGEST_REFUSAL_MESSAGE: usize = 255;
const BANK_ACCOUNT: &str = "BANK_ACCOUNT";
macro_rules! columns {
    () => {
        "remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
         to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, sweep_attempts, \
         bank_answer, bank_answered_at, bank_processing_since, bank_refusal_code, bank_refusal_message, \
         bank_answer_mismatch, bank_unreached_since, paid_after_refund, refund_refusal, \
         refund_refused_at, refunded_by_request_id"
    };
}

macro_rules! did_not_reach_the_bank {
    () => {
        "('BEING_SENT', 'BANK_DID_NOT_ANSWER', 'BANKING_DID_NOT_ANSWER')"
    };
}

macro_rules! waits_for_the_bank {
    () => {
        concat!(
            "(remittance_status = 'TRANSFERRING' AND (bank_answer = 'STILL_PROCESSING' OR bank_answer IN ",
            did_not_reach_the_bank!(),
            ") IS TRUE)"
        )
    };
}

macro_rules! refund_refused {
    () => {
        "(remittance_status = 'REFUNDING' AND refund_refusal IS NOT NULL)"
    };
}

macro_rules! given_up {
    () => {
        concat!(
            "(remittance_status = ANY($1) AND sweep_attempts >= $2 AND NOT ",
            waits_for_the_bank!(),
            " AND NOT ",
            refund_refused!(),
            ")"
        )
    };
}

macro_rules! processing_too_long {
    () => {
        "(remittance_status = 'TRANSFERRING' AND bank_answer = 'STILL_PROCESSING' \
          AND bank_processing_since < now() - make_interval(secs => $3))"
    };
}

macro_rules! unreached_too_long {
    () => {
        concat!(
            "(remittance_status = 'TRANSFERRING' AND bank_answer IN ",
            did_not_reach_the_bank!(),
            " AND bank_unreached_since < now() - make_interval(secs => $3))"
        )
    };
}

macro_rules! mismatch_unconfirmed {
    () => {
        "(remittance_status = 'COMPLETED' AND bank_answer_mismatch \
          AND NOT EXISTS (SELECT 1 FROM review_action \
                          WHERE review_action.remittance_id = remittance.remittance_id \
                            AND review_action.action = $4))"
    };
}

macro_rules! refunded_but_paid {
    () => {
        "(remittance_status IN ('REFUNDING', 'REFUNDED', 'REFUND_CLOSED') AND paid_after_refund \
          AND NOT EXISTS (SELECT 1 FROM review_action \
                          WHERE review_action.remittance_id = remittance.remittance_id \
                            AND review_action.action = $5))"
    };
}

macro_rules! to_review {
    () => {
        concat!(
            given_up!(),
            " OR ",
            processing_too_long!(),
            " OR ",
            unreached_too_long!(),
            " OR ",
            mismatch_unconfirmed!(),
            " OR ",
            refunded_but_paid!(),
            " OR ",
            refund_refused!()
        )
    };
}

fn unfinished() -> Vec<&'static str> {
    Status::UNFINISHED
        .iter()
        .map(|status| status.as_str())
        .collect()
}

macro_rules! select_where {
    ($condition:literal) => {
        concat!("SELECT ", columns!(), " FROM remittance WHERE ", $condition)
    };
}

pub struct PgRemittances {
    database: Database,
}

impl PgRemittances {
    pub fn new(database: Database) -> Self {
        Self { database }
    }

    async fn one(&self, query: SqlQuery<'_>) -> Result<Option<Remittance>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let row = query
            .fetch_optional(&mut *connection)
            .await
            .map_err(failed)?;
        row.as_ref().map(remittance).transpose()
    }
}

type SqlQuery<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    error!(error = %failure, "The remittance store failed");
    StoreFailed
}

fn unreadable(column: &str) -> StoreFailed {
    error!(
        column,
        "A stored remittance holds a value this version does not read"
    );
    StoreFailed
}

fn remittance(row: &PgRow) -> Result<Remittance, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let receiver = match text("remittance_type")?.as_str() {
        MEMBER => Receiver::Member(member(
            row.try_get("to_membership_id").map_err(failed)?,
            "to_membership_id",
        )?),
        BANK_ACCOUNT => Receiver::BankAccount(BankAccount {
            bank_name: text("to_bank_name")?,
            account_number: text("to_bank_account_number")?,
        }),
        _ => return Err(unreadable("remittance_type")),
    };
    let request = NewRemittance {
        request_id: RequestId::parse(&text("request_id")?)
            .ok_or_else(|| unreadable("request_id"))?,
        from: member(
            row.try_get("from_membership_id").map_err(failed)?,
            "from_membership_id",
        )?,
        receiver,
        amount: row.try_get("amount").map_err(failed)?,
    };
    let refusal_code: Option<String> = row.try_get("bank_refusal_code").map_err(failed)?;
    let refusal_message: Option<String> = row.try_get("bank_refusal_message").map_err(failed)?;
    let refund_refusal: Option<String> = row.try_get("refund_refusal").map_err(failed)?;
    Ok(Remittance {
        id: row.try_get("remittance_id").map_err(failed)?,
        request,
        status: Status::parse(&text("remittance_status")?)
            .ok_or_else(|| unreadable("remittance_status"))?,
        requested_at: row
            .try_get::<OffsetDateTime, _>("requested_at")
            .map_err(failed)?,
        bank: BankState {
            answer: row.try_get("bank_answer").map_err(failed)?,
            answered_at: row.try_get("bank_answered_at").map_err(failed)?,
            processing_since: row.try_get("bank_processing_since").map_err(failed)?,
            refusal: refusal_code.map(|code| BankRefusal {
                code,
                message: refusal_message.unwrap_or_default(),
            }),
            answer_mismatch: row.try_get("bank_answer_mismatch").map_err(failed)?,
            unreached_since: row.try_get("bank_unreached_since").map_err(failed)?,
            paid_after_refund: row.try_get("paid_after_refund").map_err(failed)?,
        },
        refund: RefundState {
            refusal: refund_refusal.map(|refusal| RefundRefusal::named(Some(&refusal))),
            refused_at: row.try_get("refund_refused_at").map_err(failed)?,
            refunded_by: row.try_get("refunded_by_request_id").map_err(failed)?,
        },
    })
}

fn member(number: i64, column: &str) -> Result<MembershipId, StoreFailed> {
    MembershipId::parse(&number.to_string()).ok_or_else(|| unreadable(column))
}

impl Remittances for PgRemittances {
    async fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> Result<Option<Remittance>, StoreFailed> {
        self.one(sqlx::query(select_where!("request_id = $1")).bind(request_id.as_str()))
            .await
    }

    async fn claim(&self, request: &NewRemittance) -> Result<Claimed, StoreFailed> {
        let (kind, to_member, bank_name, account_number) = match &request.receiver {
            Receiver::Member(member) => (MEMBER, Some(member.number()), None, None),
            Receiver::BankAccount(account) => (
                BANK_ACCOUNT,
                None,
                Some(account.bank_name.clone()),
                Some(account.account_number.clone()),
            ),
        };
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let stored = sqlx::query(
            "WITH stored AS (\
             INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
             to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'REQUESTED', now(), now()) \
             ON CONFLICT (request_id) DO NOTHING RETURNING remittance_id) \
             INSERT INTO remittance_ledger_to_compare (remittance_id) SELECT remittance_id FROM stored",
        )
        .bind(Uuid::now_v7())
        .bind(request.request_id.as_str())
        .bind(request.from.number())
        .bind(kind)
        .bind(to_member)
        .bind(bank_name)
        .bind(account_number)
        .bind(request.amount)
        .execute(&mut *connection)
        .await
        .map_err(failed)?
        .rows_affected();
        drop(connection);
        let remittance = self
            .find_by_request_id(&request.request_id)
            .await?
            .ok_or_else(|| unreadable("request_id"))?;
        Ok(Claimed {
            remittance,
            stored_by_this_claim: stored == 1,
        })
    }

    async fn advance(&self, id: Uuid, from: Status, to: Status) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let updated = sqlx::query(
            "UPDATE remittance SET remittance_status = $3, updated_at = now() \
             WHERE remittance_id = $1 AND remittance_status = $2",
        )
        .bind(id)
        .bind(from.as_str())
        .bind(to.as_str())
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(updated.rows_affected() == 1)
    }

    async fn note_bank(
        &self,
        id: Uuid,
        from: Status,
        answer: &BankAnswer,
        to: Option<Status>,
    ) -> Result<bool, StoreFailed> {
        let refusal = answer.refusal();
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let updated = sqlx::query(
            "UPDATE remittance SET remittance_status = $3, bank_answer = $4, bank_answered_at = now(), \
             bank_processing_since = CASE WHEN $4 = 'STILL_PROCESSING' \
                 THEN coalesce(bank_processing_since, now()) ELSE bank_processing_since END, \
             bank_refusal_code = coalesce($5, bank_refusal_code), \
             bank_refusal_message = coalesce($6, bank_refusal_message), \
             bank_answer_mismatch = bank_answer_mismatch OR $7, \
             bank_unreached_since = CASE WHEN $8 THEN coalesce(bank_unreached_since, now()) END, \
             paid_after_refund = paid_after_refund \
                 OR ($9 AND remittance_status IN ('REFUNDING', 'REFUNDED', 'REFUND_CLOSED')), \
             updated_at = now() \
             WHERE remittance_id = $1 AND remittance_status = $2",
        )
        .bind(id)
        .bind(from.as_str())
        .bind(to.unwrap_or(from).as_str())
        .bind(answer.as_str())
        .bind(refusal.map(|refusal| refusal.code.as_str()))
        .bind(refusal.map(|refusal| shortened(&refusal.message)))
        .bind(answer.contradicts_the_money())
        .bind(answer.did_not_reach_the_bank())
        .bind(answer.settles() == Settles::Arrived)
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(updated.rows_affected() == 1)
    }

    async fn note_refund(&self, id: Uuid, answer: &RefundAnswer) -> Result<bool, StoreFailed> {
        let refused = answer.refusal();
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let updated = sqlx::query(
            "UPDATE remittance SET remittance_status = $2, refund_refusal = $3, \
             refund_refused_at = CASE WHEN $3::text IS NOT NULL \
                 THEN coalesce(refund_refused_at, now()) END, \
             refunded_by_request_id = $4, updated_at = now() \
             WHERE remittance_id = $1 AND remittance_status = 'REFUNDING'",
        )
        .bind(id)
        .bind(answer.ends_as().unwrap_or(Status::Refunding).as_str())
        .bind(refused.map(|refused| refused.why.as_str()))
        .bind(refused.and_then(|refused| refused.refunded_by.as_deref()))
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(updated.rows_affected() == 1)
    }

    async fn find(&self, id: Uuid) -> Result<Remittance, StoreFailed> {
        self.lookup(id)
            .await?
            .ok_or_else(|| unreadable("remittance_id"))
    }

    async fn lookup(&self, id: Uuid) -> Result<Option<Remittance>, StoreFailed> {
        self.one(sqlx::query(select_where!("remittance_id = $1")).bind(id))
            .await
    }

    async fn sent_or_received_by(
        &self,
        membership_id: &MembershipId,
        before: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Remittance>, StoreFailed> {
        let (since, id) = before.unzip();
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = sqlx::query(select_where!(
            "(from_membership_id = $1 OR (to_membership_id = $1 AND remittance_status = 'COMPLETED')) \
             AND ($2::timestamptz IS NULL OR (requested_at, remittance_id) < ($2, $3)) \
             ORDER BY requested_at DESC, remittance_id DESC LIMIT $4"
        ))
            .bind(membership_id.number())
            .bind(since)
            .bind(id)
            .bind(limit)
            .fetch_all(&mut *connection)
            .await
            .map_err(failed)?;
        rows.iter().map(remittance).collect()
    }

    async fn watched(&self, sweep: SweepPolicy) -> Result<Watched, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let (
            given_up,
            bank_still_processing,
            bank_not_reached,
            bank_answer_mismatches,
            refunded_but_paid,
            refunds_refused,
        ) = sqlx::query_as(concat!(
            "SELECT count(*) FILTER (WHERE ",
            given_up!(),
            "), count(*) FILTER (WHERE ",
            processing_too_long!(),
            "), count(*) FILTER (WHERE ",
            unreached_too_long!(),
            "), count(*) FILTER (WHERE ",
            mismatch_unconfirmed!(),
            "), count(*) FILTER (WHERE ",
            refunded_but_paid!(),
            "), count(*) FILTER (WHERE ",
            refund_refused!(),
            ") FROM remittance"
        ))
        .bind(unfinished())
        .bind(sweep.attempts)
        .bind(sweep.bank_processing_review_after.as_secs_f64())
        .bind(ReviewActionKind::ConfirmBankMismatch.as_str())
        .bind(ReviewActionKind::AcknowledgeRefundedButPaid.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(Watched {
            given_up,
            bank_still_processing,
            bank_not_reached,
            bank_answer_mismatches,
            refunded_but_paid,
            refunds_refused,
        })
    }

    async fn reviews(&self, sweep: SweepPolicy) -> Result<Vec<Review>, StoreFailed> {
        self.reviews_after(sweep, None, None).await
    }

    async fn reviews_count(&self, sweep: SweepPolicy) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(concat!(
            "SELECT count(*) FROM remittance WHERE ",
            to_review!()
        ))
        .bind(unfinished())
        .bind(sweep.attempts)
        .bind(sweep.bank_processing_review_after.as_secs_f64())
        .bind(ReviewActionKind::ConfirmBankMismatch.as_str())
        .bind(ReviewActionKind::AcknowledgeRefundedButPaid.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn reviews_after(
        &self,
        sweep: SweepPolicy,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: Option<i64>,
    ) -> Result<Vec<Review>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            ", (SELECT outcome FROM review_action \
                WHERE review_action.remittance_id = remittance.remittance_id \
                ORDER BY action_id DESC LIMIT 1) AS last_outcome, \
             CASE WHEN ",
            refunded_but_paid!(),
            " THEN 'REFUNDED_BUT_PAID' WHEN ",
            refund_refused!(),
            " THEN 'REFUND_REFUSED' WHEN ",
            mismatch_unconfirmed!(),
            " THEN 'BANK_ANSWER_MISMATCH' WHEN ",
            processing_too_long!(),
            " THEN 'BANK_STILL_PROCESSING' WHEN ",
            unreached_too_long!(),
            " THEN 'BANK_NOT_REACHED' ELSE 'SWEEP_GAVE_UP' END AS review_reason \
             FROM remittance WHERE (",
            to_review!(),
            ") AND ($6::timestamptz IS NULL OR (requested_at, remittance_id) > ($6, $7)) \
             ORDER BY requested_at, remittance_id LIMIT $8"
        ))
        .bind(unfinished())
        .bind(sweep.attempts)
        .bind(sweep.bank_processing_review_after.as_secs_f64())
        .bind(ReviewActionKind::ConfirmBankMismatch.as_str())
        .bind(ReviewActionKind::AcknowledgeRefundedButPaid.as_str())
        .bind(after.map(|(since, _)| since))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        rows.iter()
            .map(|row| {
                let last_outcome: Option<String> = row.try_get("last_outcome").map_err(failed)?;
                let reason: String = row.try_get("review_reason").map_err(failed)?;
                Ok(Review {
                    remittance: remittance(row)?,
                    attempt: row.try_get("sweep_attempts").map_err(failed)?,
                    last_outcome: last_outcome
                        .map(|outcome| {
                            ReviewOutcome::parse(&outcome).ok_or_else(|| unreadable("outcome"))
                        })
                        .transpose()?,
                    reason: ReviewReason::parse(&reason)
                        .ok_or_else(|| unreadable("review_reason"))?,
                })
            })
            .collect()
    }

    async fn act(&self, action: &ReviewAction) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let moves_to = action.moves_to();
        let refund = action.refund.as_ref().filter(|_| moves_to.is_some());
        let refused = refund.and_then(RefundAnswer::refusal);
        let found = sqlx::query(
            "UPDATE remittance SET remittance_status = $3, \
             refund_refusal = CASE WHEN $4 THEN $5 ELSE refund_refusal END, \
             refund_refused_at = CASE WHEN $4 AND $5::text IS NULL THEN NULL \
                 ELSE refund_refused_at END, \
             refunded_by_request_id = CASE WHEN $4 THEN $6 ELSE refunded_by_request_id END, \
             updated_at = now() \
             WHERE remittance_id = $1 AND remittance_status = $2",
        )
        .bind(action.remittance_id)
        .bind(action.status_before.as_str())
        .bind(moves_to.unwrap_or(action.status_before).as_str())
        .bind(refund.is_some())
        .bind(refused.map(|refused| refused.why.as_str()))
        .bind(refused.and_then(|refused| refused.refunded_by.as_deref()))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        if found.rows_affected() != 1 {
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO review_action \
             (remittance_id, action, status_before, reason_code, reason, reference, staff, \
              outcome, voided_request_id, approval_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(action.remittance_id)
        .bind(action.kind.as_str())
        .bind(action.status_before.as_str())
        .bind(action.reason.code.as_str())
        .bind(&action.reason.note)
        .bind(&action.reason.reference)
        .bind(&action.reason.staff)
        .bind(action.outcome.as_str())
        .bind(&action.voided_request_id)
        .bind(action.approval)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        if let Some(approval) = action.approval
            && action.outcome.took_effect()
        {
            carried_out_in(&mut transaction, approval, action.outcome.as_str())
                .await
                .map_err(failed)?;
        }
        transaction.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn closed_without_the_bank(&self) -> Result<Vec<Remittance>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM remittance WHERE remittance_status IN ('REFUNDING', 'REFUNDED', 'REFUND_CLOSED') \
             AND NOT paid_after_refund \
             AND (bank_answer IS NULL OR bank_answer = 'STILL_PROCESSING' OR bank_answer IN ",
            did_not_reach_the_bank!(),
            ") AND EXISTS (SELECT 1 FROM review_action \
                         WHERE review_action.remittance_id = remittance.remittance_id \
                           AND review_action.action = $1 AND review_action.outcome = $2) \
             ORDER BY requested_at, remittance_id"
        ))
        .bind(ReviewActionKind::CloseAsNotPaid.as_str())
        .bind(ReviewOutcome::ClosedWithoutTheBank.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        rows.iter().map(remittance).collect()
    }

    async fn was_closed_without_the_bank(&self, id: Uuid) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM review_action \
             WHERE remittance_id = $1 AND action = $2 AND outcome = $3)",
        )
        .bind(id)
        .bind(ReviewActionKind::CloseAsNotPaid.as_str())
        .bind(ReviewOutcome::ClosedWithoutTheBank.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn claims_the_bank_answered(&self) -> Result<Vec<Remittance>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let rows = sqlx::query(concat!(
            "SELECT ",
            columns!(),
            " FROM remittance WHERE remittance_status = 'REFUNDED' \
             AND bank_claim_answered_at IS NULL \
             AND bank_answer IN ('APPLIED', 'REFUSED_BUT_MOVED', 'REFUSED', 'NEVER_RECEIVED', 'VOIDED') \
             AND EXISTS (SELECT 1 FROM review_action \
                         WHERE review_action.remittance_id = remittance.remittance_id \
                           AND review_action.action = $1 AND review_action.outcome = $2) \
             ORDER BY requested_at, remittance_id"
        ))
        .bind(ReviewActionKind::CloseAsNotPaid.as_str())
        .bind(ReviewOutcome::ClosedWithoutTheBank.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        rows.iter().map(remittance).collect()
    }

    async fn claim_answered(&self, id: Uuid) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query(
            "UPDATE remittance SET bank_claim_answered_at = now() \
             WHERE remittance_id = $1 AND bank_claim_answered_at IS NULL",
        )
        .bind(id)
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn sweep_next(
        &self,
        sweep: SweepPolicy,
        swept: &[Uuid],
    ) -> Result<Option<Swept>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let row = sqlx::query(concat!(
            "UPDATE remittance SET sweep_attempts = sweep_attempts + 1 \
             WHERE remittance_id = (SELECT remittance_id FROM remittance \
                                    WHERE remittance_status = ANY($1) \
                                      AND (sweep_attempts < $2 OR ",
            waits_for_the_bank!(),
            ") AND NOT ",
            refund_refused!(),
            " AND requested_at < now() - make_interval(secs => $3 * (sweep_attempts + 1)) \
                                      AND remittance_id <> ALL($4) \
                                    LIMIT 1 FOR UPDATE SKIP LOCKED) \
             RETURNING ",
            columns!()
        ))
        .bind(unfinished())
        .bind(sweep.attempts)
        .bind(sweep.retry_after.as_secs_f64())
        .bind(swept)
        .fetch_optional(&mut *connection)
        .await
        .map_err(failed)?;
        drop(connection);
        row.map(|row| {
            Ok(Swept {
                remittance: remittance(&row)?,
                attempt: row.try_get("sweep_attempts").map_err(failed)?,
            })
        })
        .transpose()
    }
}

fn shortened(message: &str) -> String {
    message.chars().take(LONGEST_REFUSAL_MESSAGE).collect()
}
