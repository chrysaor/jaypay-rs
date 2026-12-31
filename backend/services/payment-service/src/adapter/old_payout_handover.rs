use std::sync::Arc;

use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    Payments,
    application::StoreFailed,
    domain::{LastPayout, PayoutAttempt, PayoutStatus, Reason, old_payout::OldPayout},
};

const TRANSFERS: &str = "/banking/old-payout-sender/transfers";
const HANDOVERS: &str = "/ledger/payout-batches/handovers";
const RECORDED: &str = "/ledger/payout-batches/recorded/{paymentId}";
const LEDGER_WAITS_AT_MOST: std::time::Duration = std::time::Duration::from_secs(15);
const MOST_ATTEMPTS: usize = 100;

pub const NOT_OF_THE_OLD_SENDER: &str = "NOT_A_PAYOUT_OF_THE_OLD_SENDER";
pub const TOO_MANY_ATTEMPTS: &str = "TOO_MANY_ATTEMPTS";
pub const OLD_TRANSFER_MOVED: &str = "OLD_TRANSFER_MOVED";
pub const OLD_SENDER_NOT_CLOSED: &str = "OLD_SENDER_NOT_CLOSED";
pub const TRANSFER_NOT_PROVED: &str = "TRANSFER_NOT_PROVED";
pub const BANKING_NOT_ANSWERED: &str = "BANKING_NOT_ANSWERED";
pub const LEDGER_NOT_ANSWERED: &str = "LEDGER_NOT_ANSWERED";
pub const LEDGER_HOLDS_THE_PAYOUT: &str = "LEDGER_HOLDS_THE_PAYOUT";
pub const LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT: &str = "LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT";
pub const SINGLE_GRANTS_NOT_CLOSED: &str = "SINGLE_GRANTS_NOT_CLOSED";
pub const PAYOUTS_NOT_STOPPED: &str = "PAYOUTS_NOT_STOPPED";

const REFUSALS_ABOUT_THE_PAYOUT: [&str; 9] = [
    "HANDED_OVER_OTHERWISE",
    "NO_PAYOUT_RECORDED",
    "PAYOUT_DIFFERS",
    "RECORDED_FOR_A_BATCH",
    "OF_ANOTHER_INCARNATION",
    "COMMAND_DIFFERS",
    "HAS_A_GRANT",
    "SETTLED",
    "CLAIMED_AS_PAID_TWICE",
];

const PAYMENT: &str = "SELECT payment.payment_status, payment.franchise_id AS merchant_id, \
       (payment.payout_owed - coalesce(payment.payout_offset, 0))::bigint AS sent, \
       payment.payout_posted_at IS NOT NULL AS posted \
     FROM payment WHERE payment.payment_id = $1 FOR UPDATE";
const OF_THE_BATCHES: &str = "SELECT EXISTS (SELECT 1 FROM payout_preparation WHERE payment_id = $1) \
       OR EXISTS (SELECT 1 FROM payout_batch_payment WHERE payment_id = $1)";
const KEPT: &str = "SELECT run_id, sent, attempts, staff, reason_code, reason, reference, \
       handed_over_at, refused_as, \
       EXISTS (SELECT 1 FROM payout_preparation raised \
               WHERE raised.payment_id = old_payout_handover.payment_id) AS raised \
     FROM old_payout_handover WHERE payment_id = $1";
const ATTEMPTS: &str = "SELECT payout.request_id, payout.payout_status, \
       (payout.closed_without_the_bank AND payout.bank_answered_after_close_at IS NULL) AS silent \
     FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
     WHERE payout_payment.payment_id = $1 ORDER BY payout_payment.attempt";
const ASK: &str = "INSERT INTO old_payout_handover \
       (payment_id, run_id, sent, attempts, staff, reason_code, reason, reference) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
     RETURNING run_id, sent, attempts, staff, reason_code, reason, reference, handed_over_at, refused_as, \
       false AS raised";
const REFUSE: &str = "UPDATE old_payout_handover SET refused_as = $2, refused_at = clock_timestamp() \
     WHERE payment_id = $1 AND handed_over_at IS NULL AND refused_as IS NULL";
const RAISED: &str = "WITH raised AS ( \
       UPDATE old_payout_handover SET handed_over_at = clock_timestamp() \
       WHERE payment_id = $1 AND handed_over_at IS NULL AND refused_as IS NULL \
         AND cardinality(attempts) = 0 RETURNING payment_id) \
     INSERT INTO payout_preparation (payment_id, batch_source) SELECT payment_id, 'RAISE' FROM raised \
     ON CONFLICT (payment_id) DO NOTHING";
const PAYMENT_LOCKED: &str = "SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE";
const SETTLED: &str = "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
     WHERE payment_id = $1 AND payment_status = 'PAID' \
       AND payout_owed = payout_offset AND payout_posted_at IS NOT NULL \
       AND NOT EXISTS (SELECT 1 FROM payout_preparation raised WHERE raised.payment_id = $1) \
       AND EXISTS (SELECT 1 FROM old_payout_handover asked \
                   WHERE asked.payment_id = $1 AND asked.handed_over_at IS NULL \
                     AND asked.refused_as IS NULL AND asked.sent = 0 \
                     AND cardinality(asked.attempts) = 0)";
const ENDED_AS_SETTLED: &str = "UPDATE old_payout_handover SET handed_over_at = clock_timestamp() \
     WHERE payment_id = $1 AND handed_over_at IS NULL AND refused_as IS NULL \
       AND sent = 0 AND cardinality(attempts) = 0 \
       AND EXISTS (SELECT 1 FROM payment settled \
                   WHERE settled.payment_id = $1 AND settled.payment_status = 'SETTLED' \
                     AND settled.payout_owed = settled.payout_offset \
                     AND settled.payout_posted_at IS NOT NULL) \
       AND NOT EXISTS (SELECT 1 FROM payout_preparation raised WHERE raised.payment_id = $1)";
const TAKEN: &str = "WITH taken AS ( \
       UPDATE old_payout_handover SET handed_over_at = $2 \
       WHERE payment_id = $1 AND handed_over_at IS NULL AND refused_as IS NULL RETURNING payment_id) \
     INSERT INTO payout_preparation (payment_id, batch_source) SELECT payment_id, 'HANDOVER' FROM taken \
     ON CONFLICT (payment_id) DO NOTHING";

#[derive(FromRow)]
struct PaymentSeen {
    payment_status: String,
    merchant_id: i64,
    sent: Option<i64>,
    posted: bool,
}

#[derive(FromRow)]
struct Kept {
    run_id: Uuid,
    sent: i64,
    attempts: Vec<String>,
    staff: String,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    handed_over_at: Option<OffsetDateTime>,
    refused_as: Option<String>,
    raised: bool,
}

struct Asked {
    merchant_id: i64,
    recorded: bool,
    kept: Kept,
}

#[derive(FromRow)]
struct Tried {
    request_id: String,
    payout_status: String,
    silent: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ToTheLedger<'a> {
    run_id: String,
    payment_id: String,
    merchant_id: String,
    sent: i64,
    currency: &'static str,
    attempts: &'a [String],
    staff: &'a str,
    reason_code: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfTheBank {
    closed: bool,
    transfers: Vec<Proof>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Proof {
    request_id: String,
    proved: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfTheLedger {
    decision: String,
    run_id: Option<String>,
    handed_over_at: Option<String>,
    reason: Option<String>,
}

enum Bank {
    NotSent,
    Moved,
    Waits(&'static str),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedAtTheLedger {
    nothing_recorded: bool,
    single_grants_closed: bool,
    payouts_stopped: bool,
}

enum Nothing {
    Confirmed,
    Held,
    Waits(&'static str),
}

impl Nothing {
    fn read(answered: Option<RecordedAtTheLedger>) -> Self {
        match answered {
            None => Nothing::Waits(LEDGER_NOT_ANSWERED),
            Some(read) if !read.nothing_recorded => Nothing::Held,
            Some(read) if !read.single_grants_closed => Nothing::Waits(SINGLE_GRANTS_NOT_CLOSED),
            Some(read) if !read.payouts_stopped => Nothing::Waits(PAYOUTS_NOT_STOPPED),
            Some(_) => Nothing::Confirmed,
        }
    }
}

enum Ledger {
    Took(OffsetDateTime),
    Refuses(String),
    Waits(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Handover {
    HandedOver { run_id: Uuid, at: OffsetDateTime },
    Raised { run_id: Uuid, at: OffsetDateTime },
    Settled { run_id: Uuid, at: OffsetDateTime },
    Refused { run_id: Uuid, reason: String },
    Asked { run_id: Uuid, waits_for: String },
    NotToHandOver(&'static str),
    OfAnotherRun(Uuid),
    NoSuchPayment,
}

#[derive(Clone)]
pub struct OldPayoutHandovers {
    payments: Arc<Payments>,
    pool: PgPool,
    ledger: HttpClient,
    bank: HttpClient,
    money: Url,
    banking: Url,
}

impl OldPayoutHandovers {
    pub fn new(
        payments: Arc<Payments>,
        pool: PgPool,
        ledger: HttpClient,
        money: Url,
        bank: HttpClient,
        banking: Url,
    ) -> Self {
        Self {
            payments,
            pool,
            ledger,
            bank,
            money,
            banking,
        }
    }

    pub async fn hand_over(
        &self,
        payment_id: i64,
        run_id: Uuid,
        reason: &Reason,
    ) -> Result<Handover, HandoverFailed> {
        let ended = self.ended_or_asked(payment_id, run_id, reason).await?;
        if matches!(ended, Handover::Settled { .. }) {
            self.payments
                .tell_the_flow_of_a_payout_the_offset_took_whole(payment_id)
                .await?;
        }
        Ok(ended)
    }

    async fn ended_or_asked(
        &self,
        payment_id: i64,
        run_id: Uuid,
        reason: &Reason,
    ) -> Result<Handover, sqlx::Error> {
        let Asked {
            merchant_id,
            recorded,
            kept,
        } = match self.asked(payment_id, run_id, reason).await? {
            Ok(asked) => asked,
            Err(ended) => return Ok(ended),
        };
        if kept.handed_over_at.is_some() || kept.refused_as.is_some() {
            return Ok(kept.ended());
        }
        let never_tried = kept.attempts.is_empty();
        if never_tried && recorded && kept.sent == 0 {
            return self.settled(payment_id, merchant_id, &kept).await;
        }
        let first_attempt = [PayoutAttempt::first_request_id(payment_id)];
        let to_prove = if never_tried {
            &first_attempt[..]
        } else {
            &kept.attempts[..]
        };
        match self.proved_by_the_bank(to_prove).await {
            Bank::NotSent => {}
            Bank::Moved => {
                return self
                    .refused(payment_id, run_id, OLD_TRANSFER_MOVED.to_owned())
                    .await;
            }
            Bank::Waits(waits_for) => {
                return Ok(Handover::Asked {
                    run_id,
                    waits_for: waits_for.to_owned(),
                });
            }
        }
        if never_tried {
            let recorded = self.recorded_at_the_ledger(payment_id, merchant_id).await;
            return match Nothing::read(recorded) {
                Nothing::Confirmed => {
                    sqlx::query(RAISED)
                        .bind(payment_id)
                        .execute(&self.pool)
                        .await?;
                    info!(
                        payment_id,
                        run = %run_id,
                        staff = kept.staff,
                        "The payout of payment {payment_id}, which the old sender never tried and the ledger does not hold, is raised for the batches"
                    );
                    self.ended(payment_id).await
                }
                Nothing::Held => {
                    self.refused(payment_id, run_id, LEDGER_HOLDS_THE_PAYOUT.to_owned())
                        .await
                }
                Nothing::Waits(waits_for) => Ok(Handover::Asked {
                    run_id,
                    waits_for: waits_for.to_owned(),
                }),
            };
        }
        match self
            .asked_of_the_ledger(payment_id, merchant_id, &kept)
            .await
        {
            Ledger::Took(at) => {
                sqlx::query(TAKEN)
                    .bind(payment_id)
                    .bind(at)
                    .execute(&self.pool)
                    .await?;
                info!(
                    payment_id,
                    run = %run_id,
                    staff = kept.staff,
                    "The ledger took the payout of payment {payment_id} over from the old sender, so it leaves in a batch"
                );
                self.ended(payment_id).await
            }
            Ledger::Refuses(reason) => self.refused(payment_id, run_id, reason).await,
            Ledger::Waits(waits_for) => Ok(Handover::Asked { run_id, waits_for }),
        }
    }

    async fn asked(
        &self,
        payment_id: i64,
        run_id: Uuid,
        reason: &Reason,
    ) -> Result<Result<Asked, Handover>, sqlx::Error> {
        let mut asking = self.pool.begin().await?;
        let Some(payment) = sqlx::query_as::<_, PaymentSeen>(PAYMENT)
            .bind(payment_id)
            .fetch_optional(&mut *asking)
            .await?
        else {
            return Ok(Err(Handover::NoSuchPayment));
        };
        if let Some(kept) = sqlx::query_as::<_, Kept>(KEPT)
            .bind(payment_id)
            .fetch_optional(&mut *asking)
            .await?
        {
            return Ok(if kept.run_id == run_id {
                Ok(Asked {
                    merchant_id: payment.merchant_id,
                    recorded: payment.posted,
                    kept,
                })
            } else {
                Err(Handover::OfAnotherRun(kept.run_id))
            });
        }
        let of_the_batches: bool = sqlx::query_scalar(OF_THE_BATCHES)
            .bind(payment_id)
            .fetch_one(&mut *asking)
            .await?;
        let sent = match payment.sent {
            Some(sent) if sent >= 0 && payment.payment_status == "PAID" && !of_the_batches => sent,
            _ => return Ok(Err(Handover::NotToHandOver(NOT_OF_THE_OLD_SENDER))),
        };
        let tried: Vec<Tried> = sqlx::query_as(ATTEMPTS)
            .bind(payment_id)
            .fetch_all(&mut *asking)
            .await?;
        let attempts: Vec<Option<LastPayout>> = tried
            .iter()
            .map(|tried| {
                PayoutStatus::parse(&tried.payout_status).map(|status| LastPayout {
                    status,
                    bank_silent_since_close: tried.silent
                        && status == PayoutStatus::ClosedAsNotPaid,
                })
            })
            .collect();
        let verdict = OldPayout::judged(&attempts);
        if verdict != OldPayout::ToHandOver && verdict != OldPayout::ToAskTheLedger {
            return Ok(Err(Handover::NotToHandOver(verdict.name())));
        }
        if sent == 0 && !tried.is_empty() {
            return Ok(Err(Handover::NotToHandOver(NOT_OF_THE_OLD_SENDER)));
        }
        if tried.len() > MOST_ATTEMPTS {
            return Ok(Err(Handover::NotToHandOver(TOO_MANY_ATTEMPTS)));
        }
        let requests: Vec<String> = if tried.is_empty() && payment.posted && sent > 0 {
            vec![PayoutAttempt::first_request_id(payment_id)]
        } else {
            tried.into_iter().map(|tried| tried.request_id).collect()
        };
        let kept: Kept = sqlx::query_as(ASK)
            .bind(payment_id)
            .bind(run_id)
            .bind(sent)
            .bind(&requests)
            .bind(&reason.staff)
            .bind(reason.code.as_str())
            .bind(&reason.note)
            .bind(&reason.reference)
            .fetch_one(&mut *asking)
            .await?;
        asking.commit().await?;
        warn!(
            payment_id,
            run = %run_id,
            staff = reason.staff,
            reason_code = reason.code.as_str(),
            "{} asked to hand the payout of payment {payment_id} over from the old sender to the batches, so no new attempt is written for it",
            reason.staff
        );
        Ok(Ok(Asked {
            merchant_id: payment.merchant_id,
            recorded: payment.posted,
            kept,
        }))
    }

    async fn settled(
        &self,
        payment_id: i64,
        merchant_id: i64,
        kept: &Kept,
    ) -> Result<Handover, sqlx::Error> {
        let run_id = kept.run_id;
        match self.recorded_at_the_ledger(payment_id, merchant_id).await {
            None => {
                return Ok(Handover::Asked {
                    run_id,
                    waits_for: LEDGER_NOT_ANSWERED.to_owned(),
                });
            }
            Some(read) if read.nothing_recorded => {
                return self
                    .refused(
                        payment_id,
                        run_id,
                        LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT.to_owned(),
                    )
                    .await;
            }
            Some(_) => {}
        }
        let mut settling = self.pool.begin().await?;
        sqlx::query(PAYMENT_LOCKED)
            .bind(payment_id)
            .execute(&mut *settling)
            .await?;
        let settled = sqlx::query(SETTLED)
            .bind(payment_id)
            .execute(&mut *settling)
            .await?
            .rows_affected()
            == 1;
        sqlx::query(ENDED_AS_SETTLED)
            .bind(payment_id)
            .execute(&mut *settling)
            .await?;
        settling.commit().await?;
        if settled {
            info!(
                payment_id,
                run = %run_id,
                staff = kept.staff,
                "The payout of payment {payment_id}, which the ledger recorded and an offset took whole, is settled without a request to the bank, because the old sender stopped before it settled it"
            );
        }
        self.ended(payment_id).await
    }

    async fn refused(
        &self,
        payment_id: i64,
        run_id: Uuid,
        reason: String,
    ) -> Result<Handover, sqlx::Error> {
        sqlx::query(REFUSE)
            .bind(payment_id)
            .bind(&reason)
            .execute(&self.pool)
            .await?;
        warn!(
            payment_id,
            run = %run_id,
            reason,
            "The handover of the payout of payment {payment_id} from the old sender ended as refused, and the payment waits for a person"
        );
        self.ended(payment_id).await
    }

    async fn ended(&self, payment_id: i64) -> Result<Handover, sqlx::Error> {
        let kept: Kept = sqlx::query_as(KEPT)
            .bind(payment_id)
            .fetch_one(&self.pool)
            .await?;
        Ok(kept.ended())
    }

    async fn recorded_at_the_ledger(
        &self,
        payment_id: i64,
        merchant_id: i64,
    ) -> Option<RecordedAtTheLedger> {
        let payment = payment_id.to_string();
        let merchant = merchant_id.to_string();
        let reply = self
            .ledger
            .exchange(Method::GET, &self.money, RECORDED, &[&payment], |builder| {
                builder
                    .timeout(LEDGER_WAITS_AT_MOST)
                    .query(&[("merchantId", merchant.as_str())])
            })
            .await;
        match reply {
            Ok(reply) if reply.status == StatusCode::OK => {
                serde_json::from_slice::<RecordedAtTheLedger>(&reply.body).ok()
            }
            Ok(reply) => {
                warn!(
                    payment_id,
                    status = reply.status.as_u16(),
                    "money-service did not say whether it holds anything for a payout the old sender never tried"
                );
                None
            }
            Err(unanswered) => {
                warn!(payment_id, error = %unanswered, "money-service did not answer whether it holds anything for a payout the old sender never tried");
                None
            }
        }
    }

    async fn proved_by_the_bank(&self, attempts: &[String]) -> Bank {
        let asked: Vec<(&str, &str)> = attempts
            .iter()
            .map(|request| ("requestId", request.as_str()))
            .collect();
        let reply = self
            .bank
            .exchange(Method::GET, &self.banking, TRANSFERS, &[], |builder| {
                builder.query(&asked)
            })
            .await;
        let answered = match reply {
            Ok(reply) if reply.status == StatusCode::OK => {
                serde_json::from_slice::<OfTheBank>(&reply.body).ok()
            }
            Ok(reply) => {
                warn!(
                    status = reply.status.as_u16(),
                    "banking-service did not say what the transfers of the old sender prove"
                );
                None
            }
            Err(unanswered) => {
                warn!(error = %unanswered, "banking-service did not answer what the transfers of the old sender prove");
                None
            }
        };
        let Some(answered) = answered.filter(|answered| {
            answered
                .transfers
                .iter()
                .map(|proof| &proof.request_id)
                .eq(attempts)
        }) else {
            return Bank::Waits(BANKING_NOT_ANSWERED);
        };
        let every = |proved: &str| {
            answered
                .transfers
                .iter()
                .all(|proof| proof.proved == proved)
        };
        if answered
            .transfers
            .iter()
            .any(|proof| proof.proved == "MOVED")
        {
            Bank::Moved
        } else if !answered.closed {
            Bank::Waits(OLD_SENDER_NOT_CLOSED)
        } else if every("NOT_SENT") {
            Bank::NotSent
        } else {
            Bank::Waits(TRANSFER_NOT_PROVED)
        }
    }

    async fn asked_of_the_ledger(&self, payment_id: i64, merchant_id: i64, kept: &Kept) -> Ledger {
        let request = ToTheLedger {
            run_id: kept.run_id.to_string(),
            payment_id: payment_id.to_string(),
            merchant_id: merchant_id.to_string(),
            sent: kept.sent,
            currency: "KRW",
            attempts: &kept.attempts,
            staff: &kept.staff,
            reason_code: &kept.reason_code,
            reason: &kept.reason,
            reference: kept.reference.as_deref(),
        };
        let reply = self
            .ledger
            .exchange(Method::POST, &self.money, HANDOVERS, &[], |builder| {
                builder.timeout(LEDGER_WAITS_AT_MOST).json(&request)
            })
            .await;
        let answered = match reply {
            Ok(reply) if reply.status == StatusCode::OK => {
                serde_json::from_slice::<OfTheLedger>(&reply.body).ok()
            }
            Ok(reply) => {
                warn!(
                    payment_id,
                    status = reply.status.as_u16(),
                    "money-service did not decide the handover of a payout of the old sender"
                );
                None
            }
            Err(unanswered) => {
                warn!(payment_id, error = %unanswered, "money-service did not answer the handover of a payout of the old sender");
                None
            }
        };
        match answered {
            Some(OfTheLedger {
                decision,
                run_id: Some(run_id),
                handed_over_at: Some(at),
                ..
            }) if decision == "HANDED_OVER" => {
                match (
                    Uuid::parse_str(&run_id),
                    OffsetDateTime::parse(&at, &Rfc3339),
                ) {
                    (Ok(run_id), Ok(at)) if run_id == kept.run_id => Ledger::Took(at),
                    _ => Ledger::Waits(LEDGER_NOT_ANSWERED.to_owned()),
                }
            }
            Some(OfTheLedger {
                decision,
                reason: Some(reason),
                ..
            }) if decision == "REFUSED" && named(&reason) => {
                if REFUSALS_ABOUT_THE_PAYOUT.contains(&reason.as_str()) {
                    Ledger::Refuses(reason)
                } else {
                    Ledger::Waits(reason)
                }
            }
            _ => Ledger::Waits(LEDGER_NOT_ANSWERED.to_owned()),
        }
    }
}

impl Kept {
    fn ended(self) -> Handover {
        let run_id = self.run_id;
        match (self.handed_over_at, self.refused_as) {
            (Some(at), _) if self.attempts.is_empty() && self.raised => {
                Handover::Raised { run_id, at }
            }
            (Some(at), _) if self.attempts.is_empty() => Handover::Settled { run_id, at },
            (Some(at), _) => Handover::HandedOver { run_id, at },
            (None, Some(reason)) => Handover::Refused { run_id, reason },
            (None, None) => Handover::Asked {
                run_id,
                waits_for: LEDGER_NOT_ANSWERED.to_owned(),
            },
        }
    }
}

#[derive(Debug)]
pub enum HandoverFailed {
    Database(sqlx::Error),
    Store,
}

impl From<sqlx::Error> for HandoverFailed {
    fn from(failure: sqlx::Error) -> Self {
        Self::Database(failure)
    }
}

impl From<StoreFailed> for HandoverFailed {
    fn from(_: StoreFailed) -> Self {
        Self::Store
    }
}

fn named(reason: &str) -> bool {
    (1..=64).contains(&reason.len())
        && reason
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}
