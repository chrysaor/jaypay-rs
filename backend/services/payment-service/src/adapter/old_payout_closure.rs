use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;

use super::old_payout_forecast::MOST_PAYMENTS_OF_A_BATCH;
use crate::domain::Reason;

const SINGLE_GRANT_CLOSURE: &str = "/ledger/payouts/single-grant-closure";
const OLD_SENDER_CLOSURE: &str = "/banking/old-payout-sender/closure";
const PEER_WAITS_AT_MOST: std::time::Duration = std::time::Duration::from_secs(15);
const MOST_MERCHANTS_NAMED: i64 = 20;

pub const LEDGER_NOT_ANSWERED: &str = "LEDGER_NOT_ANSWERED";
pub const BANKING_NOT_ANSWERED: &str = "BANKING_NOT_ANSWERED";
const PAYOUTS_NOT_STOPPED: &str = "PAYOUTS_NOT_STOPPED";

const OVER_A_BATCH: &str = "SELECT payment.franchise_id FROM payment \
     WHERE payment.payment_status = 'PAID' GROUP BY payment.franchise_id \
     HAVING count(*) > $1 ORDER BY payment.franchise_id LIMIT $2";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub closed_at: String,
    pub staff: String,
    pub reason_code: String,
    pub reference: Option<String>,
    pub service: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Closing<'a> {
    run_id: String,
    staff: &'a str,
    reason_code: &'static str,
    reason: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<&'a str>,
}

#[derive(Deserialize)]
struct Answered {
    decision: String,
    reason: Option<String>,
    #[serde(flatten)]
    kept: Option<Kept>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Read {
    closed: bool,
    #[serde(flatten)]
    kept: Option<Kept>,
    refused: Option<i64>,
    last_refused_at: Option<String>,
    payouts_stopped_by_the_staff: Option<bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Side {
    Closed {
        kept: Kept,
        refused: i64,
        last_refused_at: Option<String>,
    },
    Open,
    NotRead,
}

impl Side {
    fn of(read: Option<Read>) -> Self {
        match read {
            Some(Read {
                closed: true,
                kept: Some(kept),
                refused,
                last_refused_at,
                ..
            }) => Side::Closed {
                kept,
                refused: refused.unwrap_or(0),
                last_refused_at,
            },
            Some(Read { closed: false, .. }) => Side::Open,
            _ => Side::NotRead,
        }
    }

    pub fn is_closed(&self) -> bool {
        matches!(self, Side::Closed { .. })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Seen {
    pub ledger: Side,
    pub banking: Side,
    pub payouts_stopped_by_the_staff: Option<bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Closure {
    Closed {
        ledger: Kept,
        banking: Kept,
    },
    Asked {
        waits_for: &'static str,
        ledger: Option<Kept>,
    },
    NeedsTheStop,
    OverABatch(Vec<i64>),
}

enum Ledger {
    Closed(Kept),
    NeedsTheStop,
    NotAnswered,
}

#[derive(Clone)]
pub struct OldPayoutClosures {
    pool: PgPool,
    ledger: HttpClient,
    bank: HttpClient,
    money: Url,
    banking: Url,
}

impl OldPayoutClosures {
    pub fn new(
        pool: PgPool,
        ledger: HttpClient,
        money: Url,
        bank: HttpClient,
        banking: Url,
    ) -> Self {
        Self {
            pool,
            ledger,
            bank,
            money,
            banking,
        }
    }

    pub async fn close(&self, run_id: Uuid, reason: &Reason) -> Result<Closure, sqlx::Error> {
        let Some(before) = self
            .read_of(&self.ledger, &self.money, SINGLE_GRANT_CLOSURE)
            .await
        else {
            return Ok(Closure::Asked {
                waits_for: LEDGER_NOT_ANSWERED,
                ledger: None,
            });
        };
        if !before.closed {
            let over: Vec<i64> = sqlx::query_scalar(OVER_A_BATCH)
                .bind(MOST_PAYMENTS_OF_A_BATCH)
                .bind(MOST_MERCHANTS_NAMED)
                .fetch_all(&self.pool)
                .await?;
            if !over.is_empty() {
                return Ok(Closure::OverABatch(over));
            }
        }
        let closing = Closing {
            run_id: run_id.to_string(),
            staff: &reason.staff,
            reason_code: reason.code.as_str(),
            reason: &reason.note,
            reference: reason.reference.as_deref(),
        };
        let ledger = match self.ledger_closed(&closing).await {
            Ledger::Closed(kept) => kept,
            Ledger::NeedsTheStop => return Ok(Closure::NeedsTheStop),
            Ledger::NotAnswered => {
                return Ok(Closure::Asked {
                    waits_for: LEDGER_NOT_ANSWERED,
                    ledger: None,
                });
            }
        };
        let banking = self
            .answered_of::<Answered>(
                &self.bank,
                Method::POST,
                &self.banking,
                OLD_SENDER_CLOSURE,
                Some(&closing),
            )
            .await
            .filter(|answered| answered.decision == "CLOSED")
            .and_then(|answered| answered.kept);
        Ok(match banking {
            Some(banking) => Closure::Closed { ledger, banking },
            None => Closure::Asked {
                waits_for: BANKING_NOT_ANSWERED,
                ledger: Some(ledger),
            },
        })
    }

    pub async fn seen(&self) -> Seen {
        let ledger = self
            .read_of(&self.ledger, &self.money, SINGLE_GRANT_CLOSURE)
            .await;
        let banking = self
            .read_of(&self.bank, &self.banking, OLD_SENDER_CLOSURE)
            .await;
        let payouts_stopped_by_the_staff = ledger
            .as_ref()
            .and_then(|read| read.payouts_stopped_by_the_staff);
        Seen {
            ledger: Side::of(ledger),
            banking: Side::of(banking),
            payouts_stopped_by_the_staff,
        }
    }

    async fn ledger_closed(&self, closing: &Closing<'_>) -> Ledger {
        let answered = self
            .answered_of::<Answered>(
                &self.ledger,
                Method::POST,
                &self.money,
                SINGLE_GRANT_CLOSURE,
                Some(closing),
            )
            .await;
        match answered {
            Some(Answered {
                decision,
                kept: Some(kept),
                ..
            }) if decision == "CLOSED" => Ledger::Closed(kept),
            Some(Answered {
                decision, reason, ..
            }) if decision == "REFUSED" && reason.as_deref() == Some(PAYOUTS_NOT_STOPPED) => {
                Ledger::NeedsTheStop
            }
            _ => Ledger::NotAnswered,
        }
    }

    async fn read_of(&self, client: &HttpClient, base: &Url, route: &'static str) -> Option<Read> {
        self.answered_of(client, Method::GET, base, route, None)
            .await
    }

    async fn answered_of<T: DeserializeOwned>(
        &self,
        client: &HttpClient,
        method: Method,
        base: &Url,
        route: &'static str,
        closing: Option<&Closing<'_>>,
    ) -> Option<T> {
        let reply = client
            .exchange(method, base, route, &[], |builder| {
                let builder = builder.timeout(PEER_WAITS_AT_MOST);
                match closing {
                    Some(closing) => builder.json(closing),
                    None => builder,
                }
            })
            .await;
        match reply {
            Ok(reply) if reply.status == StatusCode::OK => serde_json::from_slice(&reply.body).ok(),
            Ok(reply) => {
                warn!(
                    route,
                    status = reply.status.as_u16(),
                    "The closure of the old payouts was not answered, and the same request can be sent again"
                );
                None
            }
            Err(unanswered) => {
                warn!(route, error = %unanswered, "The closure of the old payouts was not answered, and the same request can be sent again");
                None
            }
        }
    }
}
