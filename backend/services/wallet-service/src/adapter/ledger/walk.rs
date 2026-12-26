use std::{collections::BTreeSet, fmt};

use jaypay_common::http_client::{Method, RawReply};
use reqwest::StatusCode;
use serde::Deserialize;

use super::{
    EntryTold, Ledger, NEW_TOP_UP_ENTRIES, NotAnswered, RecordsAsked, TOP_UP_ENTRIES_NAMED, broken,
    sent_even_when_null, told, watermark,
};
use crate::domain::top_up_check::Entry;

pub const ENTRIES_WALKED_AT_ONCE: usize = 1_000;

const LEDGER_WENT_BACK: &str = "LEDGER_WENT_BACK";

#[derive(Debug)]
pub enum NotWalked {
    WentBack,
    NotAnswered(NotAnswered),
}

impl fmt::Display for NotWalked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WentBack => write!(
                f,
                "money-service answered {NEW_TOP_UP_ENTRIES} with {LEDGER_WENT_BACK}"
            ),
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
pub struct NewEntries {
    pub entries: Vec<Entry>,
    pub read: usize,
    pub until: String,
    pub next: Option<String>,
    pub watermark: u64,
    pub incarnation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesNamed {
    pub top_ups: Vec<Vec<Entry>>,
    pub watermark: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewEntryTold {
    #[serde(flatten)]
    entry: EntryTold,
    posting_xid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewEntriesTold {
    entries: Vec<NewEntryTold>,
    of_another_flow: usize,
    #[serde(deserialize_with = "sent_even_when_null")]
    after: Option<String>,
    until: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    next: Option<String>,
    read: usize,
    counted: usize,
    counted_of_top_ups: usize,
    watermark: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    incarnation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfARequestTold {
    request_id: String,
    entries: Vec<EntryTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamedTold {
    top_ups: Vec<OfARequestTold>,
    watermark: String,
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

impl NewEntriesTold {
    fn page(self, asked: &Walk<'_>) -> Result<NewEntries, String> {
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
        let mark = watermark(&self.watermark)?;
        let until = transaction_id(&self.until)
            .filter(|until| from <= *until && *until <= mark)
            .ok_or_else(|| {
                format!(
                    "the page ends before {:?}, which does not fit the watermark {mark}",
                    self.until
                )
            })?;
        if self.read != self.counted {
            return Err(format!(
                "the page read {} entries and the journal has {} there",
                self.read, self.counted
            ));
        }
        let posted: Vec<u64> = self
            .entries
            .iter()
            .map(|told| transaction_id(&told.posting_xid))
            .collect::<Option<_>>()
            .ok_or_else(|| "an entry has no transaction id".to_owned())?;
        let keys: BTreeSet<&str> = self
            .entries
            .iter()
            .map(|told| told.entry.entry_key.as_str())
            .collect();
        if keys.len() != posted.len()
            || posted.len() != self.counted_of_top_ups
            || posted.len() + self.of_another_flow > self.read
        {
            return Err(format!(
                "the page shows {} entries of top-ups, {} different ones and {} of another flow, and the journal has {} of top-ups among {} there",
                posted.len(),
                keys.len(),
                self.of_another_flow,
                self.counted_of_top_ups,
                self.counted
            ));
        }
        let within = |transaction: u64| (from..until).contains(&transaction);
        if !posted.iter().all(|posted| within(*posted)) || !posted.is_sorted() {
            return Err("the page shows entries out of its order or its range".to_owned());
        }
        let last = posted.last().copied().unwrap_or(from);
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
        Ok(NewEntries {
            entries: self
                .entries
                .into_iter()
                .map(|told| told.entry.entry())
                .collect::<Result<_, _>>()?,
            read: self.read,
            until: self.until,
            next: self.next,
            watermark: mark,
            incarnation: self.incarnation,
        })
    }
}

impl NamedTold {
    fn read(self, asked: &[String]) -> Result<EntriesNamed, String> {
        if !self
            .top_ups
            .iter()
            .map(|told| &told.request_id)
            .eq(asked.iter())
        {
            return Err(
                "the answer does not name the ids that were asked, in their order".to_owned(),
            );
        }
        let top_ups = self
            .top_ups
            .into_iter()
            .map(|told| {
                let keys: BTreeSet<&str> = told
                    .entries
                    .iter()
                    .map(|entry| entry.entry_key.as_str())
                    .collect();
                if keys.len() != told.entries.len()
                    || told
                        .entries
                        .iter()
                        .any(|entry| entry.request_id != told.request_id)
                {
                    return Err(format!(
                        "the entries told for {:?} are not different entries of that id",
                        told.request_id
                    ));
                }
                told.entries.into_iter().map(EntryTold::entry).collect()
            })
            .collect::<Result<_, _>>()?;
        Ok(EntriesNamed {
            top_ups,
            watermark: watermark(&self.watermark)?,
        })
    }
}

fn walked(reply: &RawReply, asked: &Walk<'_>) -> Result<NewEntries, NotWalked> {
    if reply.status == StatusCode::CONFLICT
        && serde_json::from_slice::<Refused>(&reply.body)
            .is_ok_and(|refused| refused.error == LEDGER_WENT_BACK)
    {
        return Err(NotWalked::WentBack);
    }
    if !reply.status.is_success() {
        return Err(NotWalked::NotAnswered(NotAnswered(format!(
            "money-service answered {NEW_TOP_UP_ENTRIES} with the status {}",
            reply.status.as_u16()
        ))));
    }
    serde_json::from_slice::<NewEntriesTold>(&reply.body)
        .map_err(|why| why.to_string())
        .and_then(|told| told.page(asked))
        .map_err(|why| NotWalked::NotAnswered(broken(NEW_TOP_UP_ENTRIES)(why)))
}

impl Ledger {
    pub async fn new_entries(&self, walk: &Walk<'_>) -> Result<NewEntries, NotWalked> {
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
            .exchange(
                Method::GET,
                &self.base,
                NEW_TOP_UP_ENTRIES,
                &[],
                |request| request.query(&query),
            )
            .await
            .map_err(|unanswered| {
                NotWalked::NotAnswered(NotAnswered(format!(
                    "money-service did not answer {NEW_TOP_UP_ENTRIES}: {unanswered}"
                )))
            })?;
        walked(&reply, walk)
    }

    pub async fn entries_named(&self, request_ids: &[String]) -> Result<EntriesNamed, NotAnswered> {
        let reply = self
            .client
            .post::<_, NamedTold>(
                &self.base,
                TOP_UP_ENTRIES_NAMED,
                &[],
                &RecordsAsked { request_ids },
            )
            .await;
        told(TOP_UP_ENTRIES_NAMED, reply)?
            .read(request_ids)
            .map_err(broken(TOP_UP_ENTRIES_NAMED))
    }
}
