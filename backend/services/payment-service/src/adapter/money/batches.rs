use jaypay_common::{http_client::Method, instant};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use time::{Date, format_description::well_known::Iso8601};
use tracing::warn;
use uuid::Uuid;

use super::MoneyService;
use crate::domain::{
    MembershipId,
    payout_batch::{
        BatchAnswer, BatchAsked, BatchOutcome, BatchPage, BatchTold, BatchWait, MerchantDue,
        PayoutBatch,
    },
};

const CURRENCY: &str = "KRW";
const CONFIRMATION: &str = "CONFIRMATION";
const DONE: &str = "DONE";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Making<'a> {
    merchant_id: &'a str,
    payout_day: String,
    account_id: String,
    currency: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Readiness<'a> {
    #[serde(flatten)]
    making: Making<'a>,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answered {
    decision: String,
    batch: Option<BatchShown>,
    reason: Option<String>,
    since: Option<String>,
    amount: Option<i64>,
    waits_for: Option<String>,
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

impl Answered {
    fn read(self) -> Option<BatchAnswer> {
        Some(match self.decision.as_str() {
            "READY" => BatchAnswer::Ready,
            "MADE" | "BATCH_OF_THE_DAY" | "OPEN_BATCH" => BatchAnswer::Batch(self.batch?.told()?),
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
            amount: due.new_amount,
        };
        self.asks(asked, "/ledger/payout-batches/readiness", &request)
            .await
    }

    pub(super) async fn make_a_batch(&self, asked: &BatchAsked<'_>) -> BatchAnswer {
        self.asks(asked, "/ledger/payout-batches", &making(asked))
            .await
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
            .then(|| serde_json::from_slice::<Answered>(&reply.body).ok()?.read())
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
        currency: CURRENCY,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use time::macros::datetime;

    use super::*;

    fn read(answer: Value) -> Option<BatchAnswer> {
        serde_json::from_value::<Answered>(answer).unwrap().read()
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
