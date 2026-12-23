use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ledger, NotAnswered, REFUND_RECORDS, sent_even_when_null};
use crate::domain::{
    debit_request_id,
    ledger_check::Evidence,
    refund_check::{RefundKept, RefundNamed, RefundPosted, RefundTerms, RefundTotal},
};

pub const REFUNDS_ASKED_AT_ONCE: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefundsRead {
    pub refunds: BTreeMap<RefundNamed, RefundKept>,
    pub payments: BTreeMap<i64, RefundTotal>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefundAsked {
    payment_id: String,
    refund_id: String,
}

#[derive(Serialize)]
struct RefundsAsked {
    refunds: Vec<RefundAsked>,
}

#[derive(Deserialize)]
struct RefundsTold {
    refunds: Vec<RefundTold>,
    payments: Vec<TotalTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefundTold {
    payment_id: String,
    refund_id: String,
    entry_key: String,
    records: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    debit_request_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    payer_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    merchant_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    amount: Option<i64>,
    #[serde(deserialize_with = "sent_even_when_null")]
    fee: Option<i64>,
    #[serde(deserialize_with = "sent_even_when_null")]
    currency: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    after_payout: Option<bool>,
    #[serde(deserialize_with = "sent_even_when_null")]
    asked_after_payout: Option<bool>,
    #[serde(deserialize_with = "sent_even_when_null")]
    evidence: Option<EvidenceTold>,
}

#[derive(Deserialize)]
struct EvidenceTold {
    reason: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    refund: Option<Value>,
    #[serde(deserialize_with = "sent_even_when_null")]
    command: Option<Value>,
    #[serde(deserialize_with = "sent_even_when_null")]
    entry: Option<Value>,
    #[serde(deserialize_with = "sent_even_when_null")]
    event: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TotalTold {
    payment_id: String,
    debit_request_id: String,
    refund_count: i64,
    amount: i64,
    fee: i64,
    reversed_whole: bool,
}

impl EvidenceTold {
    fn evidence(self) -> Option<Evidence> {
        (!self.reason.is_empty()).then(|| Evidence {
            reason: self.reason,
            shown: json!({
                "refund": self.refund,
                "command": self.command,
                "entry": self.entry,
                "event": self.event,
            })
            .to_string(),
        })
    }
}

impl RefundTold {
    fn kept(self) -> Option<RefundKept> {
        match (
            self.records.as_str(),
            self.debit_request_id,
            self.payer_id,
            self.merchant_id,
            self.amount,
            self.fee,
            self.currency,
            self.after_payout,
            self.asked_after_payout,
            self.evidence,
        ) {
            ("NOTHING", None, None, None, None, None, None, None, None, None) => {
                Some(RefundKept::Nothing)
            }
            (
                "REFUNDED",
                Some(debit),
                Some(payer),
                Some(merchant),
                Some(amount),
                Some(fee),
                Some(currency),
                Some(after_payout),
                asked_after_payout,
                None,
            ) => RefundTerms::new(payer, merchant, amount, fee, currency).map(|terms| {
                RefundKept::Refunded(RefundPosted {
                    debit,
                    terms,
                    after_payout,
                    asked_after_payout,
                })
            }),
            ("DISAGREES", None, None, None, None, None, None, None, None, Some(evidence)) => {
                evidence.evidence().map(RefundKept::Disagrees)
            }
            _ => None,
        }
    }
}

impl TotalTold {
    fn total(&self, payment_id: i64) -> Option<RefundTotal> {
        let counts = self.refund_count >= 0 && self.amount >= 0 && self.fee >= 0;
        (counts && self.debit_request_id == debit_request_id(payment_id)).then_some(RefundTotal {
            refunds: self.refund_count,
            amount: self.amount,
            fee: self.fee,
            reversed_whole: self.reversed_whole,
        })
    }
}

impl RefundsTold {
    fn read(self, asked: &[RefundNamed]) -> Result<RefundsRead, String> {
        let mut missing: BTreeMap<String, RefundNamed> = asked
            .iter()
            .map(|named| (named.entry_key(), *named))
            .collect();
        let mut without_a_total: BTreeSet<i64> =
            asked.iter().map(|named| named.payment_id).collect();
        let mut refunds = BTreeMap::new();
        for told in self.refunds {
            let key = format!("refund:{}:{}", told.payment_id, told.refund_id);
            let named = missing
                .remove(&key)
                .ok_or_else(|| format!("the refund {key} was not asked for or came twice"))?;
            if told.entry_key != key {
                return Err(format!(
                    "the refund {key} came with the key {:?}",
                    told.entry_key
                ));
            }
            let records = told.records.clone();
            let kept = told.kept().ok_or_else(|| {
                format!(
                    "the records of the refund {key} are {records:?} and the rest of the answer does not fit that"
                )
            })?;
            refunds.insert(named, kept);
        }
        if let Some(key) = missing.keys().next() {
            return Err(format!("the refund {key} was left out"));
        }
        let mut payments = BTreeMap::new();
        for told in self.payments {
            let payment_id = told
                .payment_id
                .parse()
                .ok()
                .filter(|id| without_a_total.remove(id))
                .ok_or_else(|| {
                    format!(
                        "the payment {:?} was not asked for or came twice",
                        told.payment_id
                    )
                })?;
            let total = told
                .total(payment_id)
                .ok_or_else(|| format!("the sums of the payment {payment_id} cannot be"))?;
            payments.insert(payment_id, total);
        }
        if let Some(payment_id) = without_a_total.first() {
            return Err(format!("the payment {payment_id} was left out"));
        }
        Ok(RefundsRead { refunds, payments })
    }
}

impl Ledger {
    pub async fn refund_records(&self, asked: &[RefundNamed]) -> Result<RefundsRead, NotAnswered> {
        if asked.len() > REFUNDS_ASKED_AT_ONCE {
            return Err(NotAnswered(format!(
                "money-service answers {REFUND_RECORDS} for {REFUNDS_ASKED_AT_ONCE} refunds at once and not for {}",
                asked.len()
            )));
        }
        let refunds = asked
            .iter()
            .map(|named| RefundAsked {
                payment_id: named.payment_id.to_string(),
                refund_id: named.refund_id.to_string(),
            })
            .collect();
        self.asks::<_, RefundsTold>(REFUND_RECORDS, &RefundsAsked { refunds })
            .await?
            .read(asked)
            .map_err(|why| NotAnswered::wrongly(REFUND_RECORDS, &why))
    }
}
