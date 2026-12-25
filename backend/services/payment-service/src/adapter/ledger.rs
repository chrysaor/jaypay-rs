use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use jaypay_common::http_client::{HttpClient, Url};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::domain::{
    Price,
    ledger_check::{Debit, Evidence, Kept, NotDebited},
};

mod entries;
mod refunds;
pub use entries::{ENTRIES_READ_AT_ONCE, EntriesRead, EntryAskedFor, EntryRead, NotWalked, Walk};
pub use refunds::{REFUNDS_ASKED_AT_ONCE, RefundsRead};

pub const PAYMENTS_ASKED_AT_ONCE: usize = 200;

const PAYMENT_RECORDS: &str = "/ledger/payment-records";
const REFUND_RECORDS: &str = "/ledger/refund-records";

#[derive(Debug)]
pub struct NotAnswered(String);

impl fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAnswered {}

impl NotAnswered {
    fn wrongly(path: &str, why: &str) -> Self {
        Self(format!("money-service answered {path} wrongly: {why}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordsRead {
    pub payments: BTreeMap<String, Kept>,
    pub watermark: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordsAsked<'a> {
    debit_request_ids: &'a [String],
}

fn sent_even_when_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    field: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(field)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordsTold {
    payments: Vec<PaymentTold>,
    watermark: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaymentTold {
    debit_request_id: String,
    records: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    payer_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    merchant_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    price: Option<i64>,
    #[serde(deserialize_with = "sent_even_when_null")]
    fee: Option<i64>,
    #[serde(deserialize_with = "sent_even_when_null")]
    currency: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    evidence: Option<EvidenceTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceTold {
    reason: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    wallet_change: Option<Value>,
    commands: Vec<Value>,
    #[serde(deserialize_with = "sent_even_when_null")]
    entry: Option<Value>,
    #[serde(deserialize_with = "sent_even_when_null")]
    event: Option<Value>,
}

impl EvidenceTold {
    fn evidence(self) -> Option<Evidence> {
        (!self.reason.is_empty()).then(|| Evidence {
            reason: self.reason,
            shown: json!({
                "walletChange": self.wallet_change,
                "commands": self.commands,
                "entry": self.entry,
                "event": self.event,
            })
            .to_string(),
        })
    }
}

impl PaymentTold {
    fn kept(self) -> Option<Kept> {
        match (
            self.records.as_str(),
            self.payer_id,
            self.merchant_id,
            self.price,
            self.fee,
            self.currency,
            self.evidence,
        ) {
            ("NOTHING", None, None, None, None, None, None) => Some(Kept::Nothing),
            (
                "DEBITED",
                Some(payer),
                Some(merchant),
                Some(price),
                Some(fee),
                Some(currency),
                None,
            ) => Debit::new(payer, merchant, Price::new(price)?, fee, currency).map(Kept::Debited),
            (
                records @ ("FAILED" | "VOIDED"),
                Some(payer),
                None,
                Some(price),
                None,
                Some(currency),
                None,
            ) => {
                let asked = NotDebited {
                    payer,
                    price: Price::new(price)?,
                    currency,
                };
                Some(match records {
                    "FAILED" => Kept::Failed(asked),
                    _ => Kept::Voided(asked),
                })
            }
            ("DISAGREES", None, None, None, None, None, Some(evidence)) => {
                evidence.evidence().map(Kept::Disagrees)
            }
            _ => None,
        }
    }
}

impl RecordsTold {
    fn read(self, asked: &[String]) -> Result<RecordsRead, String> {
        let mut missing: BTreeSet<&str> = asked.iter().map(String::as_str).collect();
        let mut payments = BTreeMap::new();
        for told in self.payments {
            let id = told.debit_request_id.clone();
            if !missing.remove(id.as_str()) {
                return Err(format!("the debit {id} was not asked for or came twice"));
            }
            let records = told.records.clone();
            let kept = told.kept().ok_or_else(|| {
                format!(
                    "the records of the debit {id} are {records:?} and the rest of the answer does not fit that"
                )
            })?;
            payments.insert(id, kept);
        }
        if let Some(id) = missing.first() {
            return Err(format!("the debit {id} was left out"));
        }
        Ok(RecordsRead {
            payments,
            watermark: self
                .watermark
                .parse()
                .map_err(|_| format!("the watermark {:?} is not a number", self.watermark))?,
        })
    }
}

#[derive(Clone)]
pub struct Ledger {
    client: HttpClient,
    base: Url,
}

impl Ledger {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub async fn records(&self, debit_request_ids: &[String]) -> Result<RecordsRead, NotAnswered> {
        if debit_request_ids.len() > PAYMENTS_ASKED_AT_ONCE {
            return Err(NotAnswered(format!(
                "money-service answers {PAYMENT_RECORDS} for {PAYMENTS_ASKED_AT_ONCE} debits at once and not for {}",
                debit_request_ids.len()
            )));
        }
        self.asks::<_, RecordsTold>(PAYMENT_RECORDS, &RecordsAsked { debit_request_ids })
            .await?
            .read(debit_request_ids)
            .map_err(|why| NotAnswered::wrongly(PAYMENT_RECORDS, &why))
    }

    async fn asks<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &'static str,
        body: &B,
    ) -> Result<T, NotAnswered> {
        let reply = self
            .client
            .post::<_, T>(&self.base, path, &[], body)
            .await
            .map_err(|unanswered| {
                NotAnswered(format!("money-service did not answer {path}: {unanswered}"))
            })?;
        reply.body.ok_or_else(|| {
            NotAnswered(format!(
                "money-service answered {path} with the status {}",
                reply.status.as_u16()
            ))
        })
    }
}
