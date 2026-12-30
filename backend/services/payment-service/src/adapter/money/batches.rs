use jaypay_common::{http_client::Method, instant};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use time::{Date, format_description::well_known::Iso8601};
use tracing::warn;
use uuid::Uuid;

use super::{MoneyService, PayoutAnswer, PayoutTerms};
use crate::domain::{
    LedgerAnswer, MembershipId, Payment,
    payout_batch::{
        BATCH_BEING_MADE, BatchAnswer, BatchAsked, BatchOutcome, BatchPage, BatchTold, BatchWait,
        MerchantDue, PayoutBatch,
    },
};

const CURRENCY: &str = "KRW";
const CONFIRMATION: &str = "CONFIRMATION";
const DONE: &str = "DONE";
const PAYOUTS: &str = "/ledger/payout-batches/payouts";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayoutsSent<'a> {
    merchant_id: &'a str,
    payments: Vec<PayoutTerms>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayoutsTold {
    merchant_id: String,
    payments: Vec<PayoutAnswer>,
}

impl PayoutsTold {
    fn of(self, asked: &PayoutsSent<'_>) -> Option<Vec<LedgerAnswer>> {
        let each_is_answered = self.merchant_id == asked.merchant_id
            && self.payments.len() == asked.payments.len()
            && self
                .payments
                .iter()
                .zip(&asked.payments)
                .all(|(told, asked)| told.of_payment(&asked.payment_id));
        each_is_answered.then(|| {
            self.payments
                .iter()
                .zip(&asked.payments)
                .map(|(told, terms)| match told.error.as_deref() {
                    Some(error) => PayoutAnswer::refused_for(Some(error)),
                    None => told.recorded_as_asked(
                        &terms.payment_id,
                        PAYOUTS,
                        told.of_the_payout(asked.merchant_id, terms),
                    ),
                })
                .collect()
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Making<'a> {
    merchant_id: &'a str,
    payout_day: String,
    account_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_current_since: Option<String>,
    currency: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Readiness<'a> {
    #[serde(flatten)]
    making: Making<'a>,
    payments: i64,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answered {
    decision: String,
    batch: Option<BatchShown>,
    draft: Option<DraftShown>,
    reason: Option<String>,
    since: Option<String>,
    amount: Option<i64>,
    waits_for: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftShown {
    batch_id: String,
    merchant_id: String,
    of_amount: i64,
    queued_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchShown {
    batch_id: String,
    merchant_id: String,
    currency: String,
    payout_day: String,
    amount: i64,
    payments: i64,
    made_at: String,
    state: String,
    transaction_number: Option<String>,
    return_number: Option<String>,
    held: Option<HeldShown>,
    work: Vec<WorkShown>,
}

#[derive(Deserialize)]
struct WorkShown {
    kind: String,
    state: String,
}

#[derive(Deserialize)]
struct HeldShown {
    reason: String,
}

#[derive(Deserialize)]
struct PageShown {
    batch: BatchShown,
    payments: Vec<PaymentShown>,
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentShown {
    payment_id: String,
}

fn positive(value: &str) -> Option<i64> {
    let number = value.parse::<i64>().ok()?;
    (number > 0 && number.to_string() == value).then_some(number)
}

fn number(value: Option<String>) -> Option<Option<i64>> {
    match value {
        None => Some(None),
        Some(value) => positive(&value).map(Some),
    }
}

fn day_named(value: &str) -> Option<Date> {
    Date::parse(value, &Iso8601::DATE)
        .ok()
        .filter(|day| day.to_string() == value)
}

impl BatchShown {
    fn told(self) -> Option<BatchTold> {
        let outcome = BatchOutcome::named(
            &self.state,
            number(self.transaction_number)?,
            number(self.return_number)?,
        )?;
        if self.currency != CURRENCY || self.amount <= 0 || self.payments <= 0 {
            return None;
        }
        Some(BatchTold {
            batch: PayoutBatch {
                batch_id: Uuid::parse_str(&self.batch_id).ok()?,
                merchant: MembershipId::parse(&self.merchant_id)?,
                payout_day: day_named(&self.payout_day)?,
                amount: self.amount,
                payments: self.payments,
                made_at: instant::parse(&self.made_at)?,
            },
            outcome,
            every_payment_confirmed: self
                .work
                .iter()
                .any(|work| work.kind == CONFIRMATION && work.state == DONE),
            held_for: self.held.map(|held| held.reason),
        })
    }
}

impl DraftShown {
    fn being_made_for(self, merchant: &str) -> Option<BatchWait> {
        (self.merchant_id == merchant && self.of_amount > 0).then_some(BatchWait {
            reason: BATCH_BEING_MADE.into(),
            since: Some(instant::parse(&self.queued_at)?),
            amount: self.of_amount,
            waits_for: Some(Uuid::parse_str(&self.batch_id).ok()?),
        })
    }
}

impl Answered {
    fn read(self, merchant: &str) -> Option<BatchAnswer> {
        Some(match self.decision.as_str() {
            "READY" => BatchAnswer::Ready,
            "MAKING" => BatchAnswer::Making(self.draft?.being_made_for(merchant)?),
            "BATCH_OF_THE_DAY" | "OPEN_BATCH" => BatchAnswer::Batch(self.batch?.told()?),
            "NOTHING_TO_SEND" => BatchAnswer::NothingToSend,
            "WAITS" => BatchAnswer::Waits(BatchWait {
                reason: self
                    .reason
                    .filter(|reason| (1..=100).contains(&reason.len()))?
                    .into(),
                since: Some(instant::parse(&self.since?)?),
                amount: self.amount.filter(|amount| *amount >= 0)?,
                waits_for: match self.waits_for {
                    None => None,
                    Some(batch) => Some(Uuid::parse_str(&batch).ok()?),
                },
            }),
            "BLOCKED" => BatchAnswer::Blocked,
            _ => return None,
        })
    }
}

impl PageShown {
    fn page(self) -> Option<BatchPage> {
        Some(BatchPage {
            told: self.batch.told()?,
            payments: self
                .payments
                .iter()
                .map(|payment| positive(&payment.payment_id))
                .collect::<Option<_>>()?,
            next: number(self.next)?,
        })
    }
}

impl MoneyService {
    pub(super) async fn readiness_of_a_batch(
        &self,
        asked: &BatchAsked<'_>,
        due: &MerchantDue,
    ) -> BatchAnswer {
        let request = Readiness {
            making: making(asked),
            payments: due.new_payments,
            amount: due.new_amount,
        };
        self.asks(asked, "/ledger/payout-batches/readiness", &request)
            .await
    }

    pub(super) async fn make_a_batch(&self, asked: &BatchAsked<'_>) -> BatchAnswer {
        self.asks(asked, "/ledger/payout-batches", &making(asked))
            .await
    }

    pub(super) async fn payouts_recorded(
        &self,
        merchant_id: &str,
        payouts: &[Payment],
    ) -> Option<Vec<LedgerAnswer>> {
        let request = PayoutsSent {
            merchant_id,
            payments: payouts.iter().map(PayoutTerms::of).collect(),
        };
        let reply = match self
            .direct_client
            .exchange(Method::POST, &self.base, PAYOUTS, &[], |builder| {
                builder.json(&request)
            })
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(merchant_id, payouts = payouts.len(), error = %unanswered, "money-service did not answer about the payouts of a merchant");
                return None;
            }
        };
        let told = (reply.status == StatusCode::OK)
            .then(|| {
                serde_json::from_slice::<PayoutsTold>(&reply.body)
                    .ok()?
                    .of(&request)
            })
            .flatten();
        if told.is_none() {
            warn!(
                merchant_id,
                payouts = payouts.len(),
                status = reply.status.as_u16(),
                "money-service did not answer each payout of a merchant that was asked, so none of the answers is used"
            );
        }
        told
    }

    async fn asks(
        &self,
        asked: &BatchAsked<'_>,
        route: &'static str,
        request: &impl Serialize,
    ) -> BatchAnswer {
        let merchant_id = asked.merchant.as_str();
        let reply = match self
            .direct_client
            .exchange(Method::POST, &self.base, route, &[], |builder| {
                builder.json(request)
            })
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(merchant_id, route, error = %unanswered, "money-service did not answer about the batch of a merchant");
                return BatchAnswer::NotAnswered;
            }
        };
        let answer = (reply.status == StatusCode::OK)
            .then(|| {
                serde_json::from_slice::<Answered>(&reply.body)
                    .ok()?
                    .read(merchant_id)
            })
            .flatten();
        answer.unwrap_or_else(|| {
            warn!(
                merchant_id,
                route,
                status = reply.status.as_u16(),
                "money-service answered about the batch of a merchant in no form that is read"
            );
            BatchAnswer::NotAnswered
        })
    }

    pub(super) async fn batch_told(
        &self,
        batch_id: Uuid,
        after: Option<i64>,
        limit: u16,
    ) -> Option<BatchPage> {
        let limit = limit.to_string();
        let after = after.map(|after| after.to_string());
        let mut query = vec![("limit", limit.as_str())];
        query.extend(after.as_deref().map(|after| ("after", after)));
        let reply = self
            .direct_client
            .exchange(
                Method::GET,
                &self.base,
                "/ledger/payout-batches/{batchId}",
                &[&batch_id.to_string()],
                |builder| builder.query(&query),
            )
            .await;
        match reply {
            Ok(reply) => {
                let page = (reply.status == StatusCode::OK)
                    .then(|| {
                        serde_json::from_slice::<PageShown>(&reply.body)
                            .ok()?
                            .page()
                    })
                    .flatten()
                    .filter(|page| page.told.batch.batch_id == batch_id);
                if page.is_none() {
                    warn!(
                        %batch_id,
                        status = reply.status.as_u16(),
                        "money-service answered a batch in no form that is read"
                    );
                }
                page
            }
            Err(unanswered) => {
                warn!(%batch_id, error = %unanswered, "money-service did not answer a batch");
                None
            }
        }
    }
}

fn making<'a>(asked: &BatchAsked<'a>) -> Making<'a> {
    Making {
        merchant_id: asked.merchant.as_str(),
        payout_day: asked.payout_day.to_string(),
        account_id: asked.account_registration.to_string(),
        account_current_since: Some(instant::text(asked.account_current_since)),
        currency: CURRENCY,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use time::macros::datetime;

    use super::*;

    fn read(answer: Value) -> Option<BatchAnswer> {
        serde_json::from_value::<Answered>(answer)
            .unwrap()
            .read("1042")
    }

    #[test]
    fn a_batch_that_is_being_made_is_read_only_for_the_merchant_that_was_asked_about() {
        let batch = Uuid::from_u128(7);
        let making = |merchant: &str| {
            json!({
                "decision": "MAKING",
                "draft": {
                    "batchId": batch.to_string(), "merchantId": merchant, "currency": "KRW",
                    "payoutDay": "2027-01-15", "state": "FILLING", "payments": 0, "amount": 0,
                    "ofPayments": 1, "ofAmount": 9_700, "queuedAt": "2027-01-15T01:00:00Z",
                    "servedAt": "2027-01-15T01:00:00Z", "droppedBecause": null,
                },
            })
        };
        assert_eq!(
            read(making("1042")),
            Some(BatchAnswer::Making(BatchWait {
                reason: BATCH_BEING_MADE.into(),
                since: Some(datetime!(2027-01-15 1:00 UTC)),
                amount: 9_700,
                waits_for: Some(batch),
            }))
        );
        assert_eq!(read(making("1043")), None);
        assert_eq!(read(json!({"decision": "MAKING"})), None);
    }

    #[test]
    fn a_wait_is_read_with_the_batch_it_waits_for() {
        let batch = Uuid::from_u128(7);
        for (reason, waits_for) in [
            ("LAST_BATCH_UNFINISHED", Some(batch)),
            ("TOO_MANY_PAYMENTS", None),
        ] {
            let wait = |waits_for: Value| {
                json!({
                    "decision": "WAITS", "reason": reason, "since": "2027-01-15T01:00:00Z",
                    "amount": 9_700, "waitsFor": waits_for,
                })
            };
            assert_eq!(
                read(wait(json!(waits_for.map(|batch| batch.to_string())))),
                Some(BatchAnswer::Waits(BatchWait {
                    reason: reason.into(),
                    since: Some(datetime!(2027-01-15 1:00 UTC)),
                    amount: 9_700,
                    waits_for,
                }))
            );
            assert_eq!(read(wait(json!("seven"))), None);
        }
    }
}
