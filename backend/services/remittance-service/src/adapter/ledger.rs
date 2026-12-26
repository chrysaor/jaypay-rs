use std::{collections::BTreeSet, fmt};

use jaypay_common::http_client::{HttpClient, Method, RawReply, Reply, Unanswered, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};

use crate::domain::ledger_check::{self, Claim, ClaimStatus, Entry, Line, Role};

pub const REMITTANCES_ASKED_AT_ONCE: usize = 200;
pub const ENTRIES_WALKED_AT_ONCE: usize = 1_000;
pub const LONGEST_ID_ASKED: usize = 225;

const NEW_ENTRIES: &str = "/ledger/new-remittance-entries";
const ENTRIES_BY_ID: &str = "/ledger/remittance-entries-by-id";
const OLD_ENTRIES: &str = "/ledger/remittance-entries";
const LEDGER_WENT_BACK: &str = "LEDGER_WENT_BACK";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotAnswered(pub String);

impl fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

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
                "money-service answered {NEW_ENTRIES} with {LEDGER_WENT_BACK}"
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
pub struct Walked {
    pub key: String,
    pub posting_xid: u64,
    pub remittance_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEntries {
    pub entries: Vec<Walked>,
    pub read: usize,
    pub until: String,
    pub next: Option<String>,
    pub watermark: u64,
    pub incarnation: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Journal<'a> {
    pub after: Option<&'a str>,
    pub until: Option<&'a str>,
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldEntry {
    pub key: String,
    pub remittance_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldEntries {
    pub entries: Vec<OldEntry>,
    pub until: Option<String>,
    pub next: Option<String>,
    pub read: usize,
    pub watermark: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub remittances: Vec<ledger_check::Ledger>,
    pub watermark: u64,
}

pub fn can_be_asked(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0') && id.chars().count() <= LONGEST_ID_ASKED
}

fn sent_even_when_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    field: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(field)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WalkedTold {
    key: String,
    posting_xid: String,
    remittance_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewEntriesTold {
    entries: Vec<WalkedTold>,
    #[serde(deserialize_with = "sent_even_when_null")]
    after: Option<String>,
    until: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    next: Option<String>,
    read: usize,
    counted: usize,
    counted_of_remittances: usize,
    watermark: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    incarnation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldEntryTold {
    key: String,
    remittance_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldEntriesTold {
    entries: Vec<OldEntryTold>,
    #[serde(deserialize_with = "sent_even_when_null")]
    after: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    until: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    next: Option<String>,
    read: usize,
    counted: usize,
    counted_of_remittances: usize,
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
            .map(|entry| entry.key.as_str())
            .collect();
        if self.entries.len() != self.counted_of_remittances
            || keys.len() != self.entries.len()
            || self.entries.len() > self.read
        {
            return Err(format!(
                "the page shows {} different entries of {} among {} read and the journal has {} of remittances there",
                keys.len(),
                self.entries.len(),
                self.read,
                self.counted_of_remittances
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
                .map(|told| OldEntry {
                    key: told.key,
                    remittance_id: told.remittance_id,
                })
                .collect(),
        })
    }
}

#[derive(Serialize)]
struct Asked<'a> {
    remittances: &'a [String],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineTold {
    account_type: String,
    account_owner: String,
    currency: String,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryTold {
    role: String,
    key: String,
    lines: Vec<LineTold>,
    line_count: i64,
    #[serde(default)]
    refunds: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaimTold {
    status: String,
    #[serde(deserialize_with = "sent_even_when_null")]
    refund_request_id: Option<String>,
    amount: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemittanceTold {
    id: String,
    entries: Vec<EntryTold>,
    #[serde(deserialize_with = "sent_even_when_null")]
    bank_claim: Option<ClaimTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptTold {
    remittances: Vec<RemittanceTold>,
    watermark: String,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

fn watermark(told: &str) -> Result<u64, String> {
    transaction_id(told).ok_or_else(|| format!("the watermark {told:?} is not a number"))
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
        let keys: BTreeSet<&str> = self.entries.iter().map(|told| told.key.as_str()).collect();
        if keys.len() != posted.len()
            || posted.len() != self.counted_of_remittances
            || posted.len() > self.read
            || self
                .entries
                .iter()
                .any(|told| told.remittance_id.is_empty())
        {
            return Err(format!(
                "the page shows {} entries of remittances, {} different ones, and the journal has {} of remittances among {} there",
                posted.len(),
                keys.len(),
                self.counted_of_remittances,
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
                .zip(posted)
                .map(|(told, posting_xid)| Walked {
                    key: told.key,
                    posting_xid,
                    remittance_id: told.remittance_id,
                })
                .collect(),
            read: self.read,
            until: self.until,
            next: self.next,
            watermark: mark,
            incarnation: self.incarnation,
        })
    }
}

impl RemittanceTold {
    fn kept(self) -> Result<ledger_check::Ledger, String> {
        let id = self.id;
        let keys: BTreeSet<&str> = self
            .entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect();
        if keys.len() != self.entries.len() {
            return Err(format!("the remittance {id:?} has an entry twice"));
        }
        let entries = self
            .entries
            .into_iter()
            .map(|told| {
                Ok(Entry {
                    role: Role::named(&told.role).ok_or_else(|| {
                        format!("the entry {} has the role {:?}", told.key, told.role)
                    })?,
                    key: told.key,
                    lines: told
                        .lines
                        .into_iter()
                        .map(|line| Line {
                            account: line.account_type,
                            owner: line.account_owner,
                            currency: line.currency,
                            amount: line.amount,
                        })
                        .collect(),
                    line_count: told.line_count,
                    refunds: told.refunds,
                })
            })
            .collect::<Result<_, String>>()?;
        let claim = self
            .bank_claim
            .map(|told| {
                Ok::<_, String>(Claim {
                    status: ClaimStatus::named(&told.status).ok_or_else(|| {
                        format!("the claim of {id:?} has the status {:?}", told.status)
                    })?,
                    refund_request_id: told.refund_request_id,
                    amount: told.amount,
                })
            })
            .transpose()?;
        Ok(ledger_check::Ledger { entries, claim })
    }
}

impl KeptTold {
    fn read(self, asked: &[String]) -> Result<Kept, String> {
        if !self
            .remittances
            .iter()
            .map(|told| &told.id)
            .eq(asked.iter())
        {
            return Err(
                "the answer does not name the ids that were asked, in their order".to_owned(),
            );
        }
        Ok(Kept {
            remittances: self
                .remittances
                .into_iter()
                .map(RemittanceTold::kept)
                .collect::<Result<_, _>>()?,
            watermark: watermark(&self.watermark)?,
        })
    }
}

fn told<T>(route: &str, reply: Result<Reply<T>, Unanswered>) -> Result<T, NotAnswered> {
    let reply = reply.map_err(|unanswered| {
        NotAnswered(format!(
            "money-service did not answer {route}: {unanswered}"
        ))
    })?;
    reply
        .body
        .filter(|_| reply.status.is_success())
        .ok_or_else(|| {
            NotAnswered(format!(
                "money-service answered {route} with the status {}",
                reply.status.as_u16()
            ))
        })
}

fn broken(route: &str) -> impl Fn(String) -> NotAnswered {
    move |why| NotAnswered(format!("money-service answered {route} wrongly: {why}"))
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
            "money-service answered {NEW_ENTRIES} with the status {}",
            reply.status.as_u16()
        ))));
    }
    serde_json::from_slice::<NewEntriesTold>(&reply.body)
        .map_err(|why| why.to_string())
        .and_then(|told| told.page(asked))
        .map_err(|why| NotWalked::NotAnswered(broken(NEW_ENTRIES)(why)))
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
            .exchange(Method::GET, &self.base, NEW_ENTRIES, &[], |request| {
                request.query(&query)
            })
            .await
            .map_err(|unanswered| {
                NotWalked::NotAnswered(NotAnswered(format!(
                    "money-service did not answer {NEW_ENTRIES}: {unanswered}"
                )))
            })?;
        walked(&reply, walk)
    }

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
            .get_with_query::<OldEntriesTold>(&self.base, OLD_ENTRIES, &[], &query)
            .await;
        told(OLD_ENTRIES, reply)?
            .page(journal)
            .map_err(broken(OLD_ENTRIES))
    }

    pub async fn kept_of(&self, remittances: &[String]) -> Result<Kept, NotAnswered> {
        let reply = self
            .client
            .post::<_, KeptTold>(&self.base, ENTRIES_BY_ID, &[], &Asked { remittances })
            .await;
        told(ENTRIES_BY_ID, reply)?
            .read(remittances)
            .map_err(broken(ENTRIES_BY_ID))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Journal, OldEntriesTold};

    const ASKED: Journal<'static> = Journal {
        after: Some("61"),
        until: Some("7a"),
        size: 2,
    };

    fn told() -> Value {
        json!({
            "entries": [{"key": "remittance-7-decrease", "remittanceId": "7"}],
            "after": "61",
            "until": "7a",
            "next": "62",
            "read": 2,
            "counted": 2,
            "countedOfRemittances": 1,
            "watermark": "900"
        })
    }

    fn page(told: Value, asked: &Journal<'_>) -> Result<super::OldEntries, String> {
        serde_json::from_value::<OldEntriesTold>(told)
            .map_err(|why| why.to_string())?
            .page(asked)
    }

    fn with(field: &str, value: Value) -> Value {
        let mut told = told();
        told[field] = value;
        told
    }

    #[test]
    fn a_page_of_the_old_entries_is_taken_as_the_ledger_told_it() {
        let page = page(told(), &ASKED).unwrap();

        assert_eq!((page.read, page.watermark, page.entries.len()), (2, 900, 1));
        assert_eq!(page.until.as_deref(), Some("7a"));
        assert_eq!(page.next.as_deref(), Some("62"));
        assert_eq!(page.entries[0].remittance_id, "7");
        let last = with("next", Value::Null);
        assert!(page_of_the_last(last).next.is_none());
    }

    fn page_of_the_last(mut told: Value) -> super::OldEntries {
        told["read"] = json!(1);
        told["counted"] = json!(1);
        page(told, &ASKED).unwrap()
    }

    #[test]
    fn a_page_of_the_old_entries_that_skips_goes_back_or_leaves_an_entry_out_is_refused() {
        let twice = json!([
            {"key": "remittance-7-decrease", "remittanceId": "7"},
            {"key": "remittance-7-decrease", "remittanceId": "7"}
        ]);
        let wrong = [
            with("after", json!("60")),
            with("after", Value::Null),
            with("until", json!("7b")),
            with("counted", json!(3)),
            with("next", json!("61")),
            with("next", Value::Null),
            with("read", json!(1)),
            with("countedOfRemittances", json!(2)),
            with("countedOfRemittances", json!(0)),
            with("entries", twice),
            with("watermark", json!("soon")),
        ];
        for told in wrong {
            assert!(page(told.clone(), &ASKED).is_err(), "{told}");
        }
        let mut without_a_field = told();
        without_a_field.as_object_mut().unwrap().remove("until");
        assert!(page(without_a_field, &ASKED).is_err());

        let from_the_start = Journal {
            after: None,
            until: None,
            size: 2,
        };
        let mut endless = with("after", Value::Null);
        endless["until"] = Value::Null;
        assert!(page(endless, &from_the_start).is_err());
        let mut more_named_than_read = with("read", json!(0));
        more_named_than_read["counted"] = json!(0);
        more_named_than_read["next"] = Value::Null;
        assert!(page(more_named_than_read, &ASKED).is_err());
    }
}
