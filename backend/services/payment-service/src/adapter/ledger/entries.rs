use std::{collections::BTreeSet, fmt};

use jaypay_common::http_client::RawReply;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::Value;

use super::{Ledger, NotAnswered, sent_even_when_null};
use crate::domain::ledger_check::cut;

pub const ENTRIES_READ_AT_ONCE: usize = 1_000;

const PAYMENT_ENTRIES: &str = "/ledger/payment-entries";
const LEDGER_WENT_BACK: &str = "LEDGER_WENT_BACK";

#[derive(Debug)]
pub enum NotWalked {
    WentBack,
    Wrong(String),
    NotAnswered(NotAnswered),
}

impl fmt::Display for NotWalked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WentBack => write!(
                f,
                "money-service answered {PAYMENT_ENTRIES} with {LEDGER_WENT_BACK}"
            ),
            Self::Wrong(why) => {
                write!(f, "money-service answered {PAYMENT_ENTRIES} wrongly: {why}")
            }
            Self::NotAnswered(why) => why.fmt(f),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Walk<'a> {
    pub after: Option<&'a str>,
    pub until: Option<&'a str>,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryRead {
    pub key: String,
    pub posting_xid: u64,
    pub shown: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesRead {
    pub entries: Vec<EntryRead>,
    pub read: usize,
    pub until: String,
    pub next: Option<String>,
    pub incarnation: Option<String>,
    pub some_have_no_transaction_id: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryAskedFor {
    pub entry: Option<EntryRead>,
    pub incarnation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntriesTold {
    entries: Vec<EntryTold>,
    of_another_flow: usize,
    #[serde(deserialize_with = "sent_even_when_null")]
    after: Option<String>,
    until: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    next: Option<String>,
    read: usize,
    counted: usize,
    counted_of_payments: usize,
    watermark: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    incarnation: Option<String>,
    entries_without_a_transaction_id: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryTold {
    entry_key: String,
    posting_xid: String,
    recorded_at: String,
    lines: Vec<Value>,
    line_count: usize,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

fn transaction_id(text: &str) -> Option<u64> {
    text.parse().ok().filter(|id: &u64| id.to_string() == text)
}

fn transaction_of(place: &str) -> Option<u64> {
    transaction_id(place.split_once('.').map_or(place, |(id, _)| id))
}

impl EntryTold {
    fn entry(self) -> Option<EntryRead> {
        let posting_xid = transaction_id(&self.posting_xid)?;
        (self.lines.len() <= self.line_count).then(|| EntryRead {
            shown: cut(format!(
                "entry {}, transaction {posting_xid}, recorded {}, {} lines, {}",
                self.entry_key,
                self.recorded_at,
                self.line_count,
                Value::Array(self.lines)
            )),
            key: self.entry_key,
            posting_xid,
        })
    }
}

impl EntriesTold {
    fn page(self, asked: &Walk<'_>) -> Result<EntriesRead, String> {
        if self.after.as_deref() != asked.after
            || asked.until.is_some_and(|until| until != self.until)
        {
            return Err(format!(
                "the page goes from {:?} until {} and was asked for from {:?} until {:?}",
                self.after, self.until, asked.after, asked.until
            ));
        }
        let from = match asked.after {
            Some(after) => transaction_of(after)
                .ok_or_else(|| format!("the place {after:?} names no transaction"))?,
            None => 0,
        };
        let until = transaction_id(&self.until)
            .filter(|until| {
                from <= *until && transaction_id(&self.watermark).is_some_and(|mark| *until <= mark)
            })
            .ok_or_else(|| {
                format!(
                    "the page ends before {:?}, which does not fit the watermark {:?}",
                    self.until, self.watermark
                )
            })?;
        if self.read != self.counted {
            return Err(format!(
                "the page read {} entries and the journal has {} there",
                self.read, self.counted
            ));
        }
        let entries = self
            .entries
            .into_iter()
            .map(EntryTold::entry)
            .collect::<Option<Vec<_>>>()
            .ok_or("an entry has no transaction id or shows more lines than it has")?;
        let keys: BTreeSet<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        if keys.len() != entries.len()
            || entries.len() != self.counted_of_payments
            || entries.len() + self.of_another_flow > self.read
        {
            return Err(format!(
                "the page shows {} different entries of {} and {} of another flow, and the journal has {} of payments among {} there",
                keys.len(),
                entries.len(),
                self.of_another_flow,
                self.counted_of_payments,
                self.counted
            ));
        }
        let within = |transaction: u64| (from..until).contains(&transaction);
        if !entries.iter().all(|entry| within(entry.posting_xid))
            || !entries.is_sorted_by_key(|entry| entry.posting_xid)
        {
            return Err("the page shows entries out of its order or its range".to_owned());
        }
        let last = entries.last().map_or(from, |entry| entry.posting_xid);
        let goes_on = match self.next.as_deref() {
            Some(next) => {
                self.read == asked.size
                    && Some(next) != asked.after
                    && next.contains('.')
                    && transaction_of(next).is_some_and(|next| within(next) && last <= next)
            }
            None => self.read < asked.size,
        };
        if !goes_on {
            return Err(format!(
                "the page read {} of {} entries and does not go on as that says, at {:?}",
                self.read, asked.size, self.next
            ));
        }
        Ok(EntriesRead {
            entries,
            read: self.read,
            until: self.until,
            next: self.next,
            incarnation: self.incarnation,
            some_have_no_transaction_id: self.entries_without_a_transaction_id,
        })
    }
}

fn told(reply: &RawReply, asked: &Walk<'_>) -> Result<EntriesRead, NotWalked> {
    if reply.status == StatusCode::CONFLICT
        && serde_json::from_slice::<Refused>(&reply.body)
            .is_ok_and(|refused| refused.error == LEDGER_WENT_BACK)
    {
        return Err(NotWalked::WentBack);
    }
    if !reply.status.is_success() {
        return Err(NotWalked::NotAnswered(NotAnswered(format!(
            "money-service answered {PAYMENT_ENTRIES} with the status {}",
            reply.status.as_u16()
        ))));
    }
    serde_json::from_slice::<EntriesTold>(&reply.body)
        .map_err(|why| {
            NotWalked::NotAnswered(NotAnswered(format!(
                "money-service did not answer {PAYMENT_ENTRIES} in a form that is read: {why}"
            )))
        })?
        .page(asked)
        .map_err(NotWalked::Wrong)
}

impl Ledger {
    pub async fn entries_after(&self, walk: &Walk<'_>) -> Result<EntriesRead, NotWalked> {
        let size = walk.size.to_string();
        let query: Vec<(&str, &str)> = [
            ("size", Some(size.as_str())),
            ("after", walk.after),
            ("until", walk.until),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect();
        let reply = self
            .client
            .exchange(Method::GET, &self.base, PAYMENT_ENTRIES, &[], |request| {
                request.query(&query)
            })
            .await
            .map_err(|unanswered| {
                NotWalked::NotAnswered(NotAnswered(format!(
                    "money-service did not answer {PAYMENT_ENTRIES}: {unanswered}"
                )))
            })?;
        told(&reply, walk)
    }

    pub async fn entry(&self, key: &str, posting_xid: u64) -> Result<EntryAskedFor, NotWalked> {
        let behind = posting_xid
            .checked_add(1)
            .ok_or_else(|| NotWalked::Wrong(format!("no transaction follows {posting_xid}")))?;
        let page = self
            .entries_after(&Walk {
                after: Some(&posting_xid.to_string()),
                until: Some(&behind.to_string()),
                size: ENTRIES_READ_AT_ONCE,
            })
            .await?;
        let entry = page.entries.into_iter().find(|entry| entry.key == key);
        if entry.is_none() && page.next.is_some() {
            return Err(NotWalked::Wrong(format!(
                "the transaction {posting_xid} posted more entries than a page reads, and {key} is not among the first"
            )));
        }
        Ok(EntryAskedFor {
            entry,
            incarnation: page.incarnation,
        })
    }
}

#[cfg(test)]
mod tests;
