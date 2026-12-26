use std::collections::BTreeSet;

use serde::Deserialize;

use super::{
    EntryTold, Ledger, NotAnswered, TOP_UP_ENTRIES, broken, sent_even_when_null, told, watermark,
};
use crate::domain::top_up_check::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Journal<'a> {
    pub after: Option<&'a str>,
    pub until: Option<&'a str>,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldEntries {
    pub entries: Vec<Entry>,
    pub until: Option<String>,
    pub next: Option<String>,
    pub read: usize,
    pub watermark: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldEntriesTold {
    entries: Vec<EntryTold>,
    #[serde(deserialize_with = "sent_even_when_null")]
    after: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    until: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    next: Option<String>,
    read: usize,
    counted: usize,
    counted_of_top_ups: usize,
    watermark: String,
}

impl OldEntriesTold {
    fn page(self, asked: &Journal<'_>) -> Result<OldEntries, String> {
        if self.after.as_deref() != asked.after
            || asked
                .until
                .is_some_and(|until| self.until.as_deref() != Some(until))
        {
            return Err("the page starts or ends at another entry than was asked".to_owned());
        }
        if self.until.is_none() && self.read > 0 {
            return Err(format!(
                "the page read {} entries of a walk without an end",
                self.read
            ));
        }
        if self.read != self.counted {
            return Err(format!(
                "the page read {} entries and the journal has {} there",
                self.read, self.counted
            ));
        }
        let goes_on = match self.next.as_deref() {
            Some(next) => self.read == asked.size && Some(next) != asked.after,
            None => self.read < asked.size,
        };
        if !goes_on {
            return Err(format!(
                "the page read {} of {} entries and does not go on as that says",
                self.read, asked.size
            ));
        }
        let keys: BTreeSet<&str> = self
            .entries
            .iter()
            .map(|entry| entry.entry_key.as_str())
            .collect();
        if self.entries.len() != self.counted_of_top_ups || keys.len() != self.entries.len() {
            return Err(format!(
                "the page shows {} different entries of {} and the journal has {} of top-ups there",
                keys.len(),
                self.entries.len(),
                self.counted_of_top_ups
            ));
        }
        Ok(OldEntries {
            watermark: watermark(&self.watermark)?,
            until: self.until,
            next: self.next,
            read: self.read,
            entries: self
                .entries
                .into_iter()
                .map(EntryTold::entry)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }
}

impl Ledger {
    pub async fn old_entries(&self, journal: &Journal<'_>) -> Result<OldEntries, NotAnswered> {
        let size = journal.size.to_string();
        let query: Vec<(&str, &str)> = [
            ("size", Some(size.as_str())),
            ("after", journal.after),
            ("until", journal.until),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect();
        let reply = self
            .client
            .get_with_query::<OldEntriesTold>(&self.base, TOP_UP_ENTRIES, &[], &query)
            .await;
        told(TOP_UP_ENTRIES, reply)?
            .page(journal)
            .map_err(broken(TOP_UP_ENTRIES))
    }
}
