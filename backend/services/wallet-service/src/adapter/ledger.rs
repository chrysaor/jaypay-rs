use std::collections::{BTreeMap, BTreeSet};

use jaypay_common::{
    http_client::{HttpClient, Method, Reply, Unanswered, Url},
    instant,
};
use reqwest::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::NotAnswered;
use crate::domain::top_up_check::{Answer, Entry, Line, Records, TopUpResult};

pub const ENTRY_NOT_POSTABLE: &str = "ENTRY_NOT_POSTABLE";

pub const TOP_UPS_ASKED_AT_ONCE: usize = 200;
pub const ENTRIES_WALKED_AT_ONCE: usize = 1_000;

const CLAIM: &str = "/ledger/top-ups/{requestId}/claim";
const TOP_UPS: &str = "/ledger/top-ups";
const TOP_UP_RECORDS: &str = "/ledger/top-up-records";
const TOP_UP_ENTRIES: &str = "/ledger/top-up-entries";

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OnTheLedger {
    pub request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub status: String,
    pub credited: i64,
    pub held: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    top_ups: Vec<OnTheLedger>,
    next: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    RefusedCharge,
    RefundUnconfirmed,
}

impl Held {
    pub fn name(self) -> &'static str {
        match self {
            Self::RefusedCharge => "REFUSED_CHARGE",
            Self::RefundUnconfirmed => "REFUND_UNCONFIRMED",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerStep {
    Credit,
    Void,
    Hold(Held),
    Release(Held),
}

impl LedgerStep {
    fn route(self) -> &'static str {
        match self {
            Self::Credit => "/ledger/top-ups/{requestId}/credit",
            Self::Void => "/ledger/top-ups/{requestId}/void",
            Self::Hold(_) => "/ledger/top-ups/{requestId}/hold",
            Self::Release(_) => "/ledger/top-ups/{requestId}/release",
        }
    }

    fn held(self) -> Option<Held> {
        match self {
            Self::Credit | Self::Void => None,
            Self::Hold(held) | Self::Release(held) => Some(held),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerAnswer {
    Carried,
    Refused(String),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StepSent<'a> {
    membership_id: &'a str,
    amount: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<&'static str>,
}

#[derive(Deserialize)]
struct Carried {
    answer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerTopUp {
    pub amount: i64,
    pub status: String,
}

pub fn keeps_money(status: &str) -> bool {
    matches!(
        status,
        "SUCCEEDED" | "CHARGE_REFUSED_BUT_MOVED" | "ROLLBACK_UNCONFIRMED"
    )
}

impl LedgerTopUp {
    pub fn keeps_money(&self) -> bool {
        keeps_money(&self.status)
    }
}

#[derive(Deserialize)]
struct TopUpRead {
    amount: i64,
    status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordsRead {
    pub top_ups: BTreeMap<String, Records>,
    pub watermark: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesPage {
    pub entries: Vec<Entry>,
    pub until: Option<String>,
    pub next: Option<String>,
    pub read: usize,
    pub watermark: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordsAsked<'a> {
    request_ids: &'a [String],
}

fn sent_even_when_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    field: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(field)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordsTold {
    top_ups: Vec<TopUpTold>,
    watermark: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopUpTold {
    request_id: String,
    records: String,
    #[serde(default)]
    opened_elsewhere: bool,
    #[serde(deserialize_with = "sent_even_when_null")]
    membership_id: Option<String>,
    #[serde(deserialize_with = "sent_even_when_null")]
    amount: Option<i64>,
    #[serde(deserialize_with = "sent_even_when_null")]
    result: Option<String>,
    entries: Vec<EntryTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntriesTold {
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryTold {
    entry_key: String,
    request_id: String,
    recorded_at: String,
    lines: Vec<LineTold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineTold {
    account_type: String,
    account_owner: String,
    currency: String,
    amount: i64,
}

impl EntryTold {
    fn entry(self) -> Result<Entry, String> {
        Ok(Entry {
            recorded_at: instant::parse(&self.recorded_at)
                .ok_or_else(|| format!("the entry {} has no time", self.entry_key))?,
            key: self.entry_key,
            request_id: self.request_id,
            lines: self
                .lines
                .into_iter()
                .map(|line| Line {
                    account: line.account_type,
                    owner: line.account_owner,
                    currency: line.currency,
                    amount: line.amount,
                })
                .collect(),
        })
    }
}

fn watermark(told: &str) -> Result<u64, String> {
    told.parse()
        .map_err(|_| format!("the watermark {told:?} is not a number"))
}

impl TopUpTold {
    fn records(self) -> Result<Records, String> {
        let id = self.request_id;
        let entries = self
            .entries
            .into_iter()
            .map(EntryTold::entry)
            .collect::<Result<Vec<_>, _>>()?;
        if entries.iter().any(|entry| entry.request_id != id) {
            return Err(format!("the top-up {id} has an entry of another one"));
        }
        if self.opened_elsewhere && (self.records != "DISAGREES" || !entries.is_empty()) {
            return Err(format!(
                "the top-up {id} claims another owner but also shows its own records"
            ));
        }
        match (
            self.records.as_str(),
            self.membership_id,
            self.amount,
            self.result,
        ) {
            ("NOTHING", None, None, None) if entries.is_empty() => Ok(Records::Nothing),
            ("DISAGREES", None, None, None) => Ok(Records::Disagrees {
                entries,
                opened_elsewhere: self.opened_elsewhere,
            }),
            ("AGREES", Some(member), Some(amount), Some(result)) => Ok(Records::Agrees(Answer {
                member,
                amount,
                result: TopUpResult::named(&result)
                    .ok_or_else(|| format!("the top-up {id} has the result {result:?}"))?,
                entries,
            })),
            (records, ..) => Err(format!(
                "the records of the top-up {id} are {records:?} and the rest of the answer does not fit that"
            )),
        }
    }
}

impl RecordsTold {
    fn read(self, asked: &[String]) -> Result<RecordsRead, String> {
        let mut missing: BTreeSet<&str> = asked.iter().map(String::as_str).collect();
        let mut top_ups = BTreeMap::new();
        for told in self.top_ups {
            let id = told.request_id.clone();
            if !missing.remove(id.as_str()) {
                return Err(format!("the top-up {id} was not asked for or came twice"));
            }
            top_ups.insert(id, told.records()?);
        }
        if let Some(id) = missing.first() {
            return Err(format!("the top-up {id} was left out"));
        }
        Ok(RecordsRead {
            top_ups,
            watermark: watermark(&self.watermark)?,
        })
    }
}

impl EntriesTold {
    fn page(
        self,
        after: Option<&str>,
        until: Option<&str>,
        size: usize,
    ) -> Result<EntriesPage, String> {
        if self.after.as_deref() != after
            || until.is_some_and(|until| self.until.as_deref() != Some(until))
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
            Some(next) => self.read == size && Some(next) != after,
            None => self.read < size,
        };
        if !goes_on {
            return Err(format!(
                "the page read {} of {size} entries and does not go on as that says",
                self.read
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
        Ok(EntriesPage {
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

const TOP_UP: &str = "/ledger/top-ups/{requestId}";
const CREDIT: &str = "/ledger/top-ups/{requestId}/credit";

#[derive(Clone)]
pub struct Ledger {
    client: HttpClient,
    base: Url,
}

impl Ledger {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    pub async fn top_up(&self, request_id: &str) -> Result<Option<LedgerTopUp>, NotAnswered> {
        let reply = self
            .client
            .get::<TopUpRead>(&self.base, TOP_UP, &[request_id])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {TOP_UP}: {unanswered}"
                ))
            })?;
        match (reply.status, reply.body) {
            (StatusCode::NOT_FOUND, _) => Ok(None),
            (status, Some(read)) if status.is_success() => Ok(Some(LedgerTopUp {
                amount: read.amount,
                status: read.status,
            })),
            (status, _) => Err(NotAnswered(format!(
                "money-service answered {TOP_UP} with the status {}",
                status.as_u16()
            ))),
        }
    }

    async fn page(&self, query: &[(&str, &str)]) -> Result<Page, NotAnswered> {
        told(
            TOP_UPS,
            self.client
                .get_with_query::<Page>(&self.base, TOP_UPS, &[], query)
                .await,
        )
    }

    pub async fn records(&self, request_ids: &[String]) -> Result<RecordsRead, NotAnswered> {
        let reply = self
            .client
            .post::<_, RecordsTold>(
                &self.base,
                TOP_UP_RECORDS,
                &[],
                &RecordsAsked { request_ids },
            )
            .await;
        told(TOP_UP_RECORDS, reply)?
            .read(request_ids)
            .map_err(broken(TOP_UP_RECORDS))
    }

    pub async fn entries_after(
        &self,
        after: Option<&str>,
        until: Option<&str>,
        size: usize,
    ) -> Result<EntriesPage, NotAnswered> {
        let counted = size.to_string();
        let query: Vec<(&str, &str)> = [
            ("size", Some(counted.as_str())),
            ("after", after),
            ("until", until),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect();
        let reply = self
            .client
            .get_with_query::<EntriesTold>(&self.base, TOP_UP_ENTRIES, &[], &query)
            .await;
        told(TOP_UP_ENTRIES, reply)?
            .page(after, until, size)
            .map_err(broken(TOP_UP_ENTRIES))
    }

    pub async fn top_ups(&self) -> Result<Vec<OnTheLedger>, NotAnswered> {
        let mut found = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = match &after {
                Some(after) => self.page(&[("after", after.as_str())]).await?,
                None => self.page(&[]).await?,
            };
            found.extend(page.top_ups);
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(found),
            }
        }
    }

    pub async fn listed(&self, request_id: &str) -> Result<Option<OnTheLedger>, NotAnswered> {
        Ok(self
            .page(&[("requestId", request_id)])
            .await?
            .top_ups
            .into_iter()
            .find(|top_up| top_up.request_id == request_id))
    }

    pub async fn claim(
        &self,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        self.send(CLAIM, None, request_id, membership_id, amount)
            .await
    }

    pub async fn credit_held(
        &self,
        held: Held,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        self.send(CREDIT, Some(held), request_id, membership_id, amount)
            .await
    }

    pub async fn carry(
        &self,
        step: LedgerStep,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        self.send(step.route(), step.held(), request_id, membership_id, amount)
            .await
    }

    async fn send(
        &self,
        route: &'static str,
        held: Option<Held>,
        request_id: &str,
        membership_id: &str,
        amount: i64,
    ) -> Result<LedgerAnswer, NotAnswered> {
        let sent = StepSent {
            membership_id,
            amount,
            held: held.map(Held::name),
        };
        let reply = self
            .client
            .exchange(Method::POST, &self.base, route, &[request_id], |request| {
                request.json(&sent)
            })
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {route}: {unanswered}"
                ))
            })?;
        if route == CLAIM {
            let body = serde_json::from_slice::<Value>(&reply.body).unwrap_or_default();
            if reply.status == StatusCode::OK
                && matches!(body["answer"].as_str(), Some("NOW" | "BEFORE"))
                && body["requestId"] == request_id
                && body["membershipId"] == membership_id
                && body["amount"] == amount
                && body["status"] == "PENDING"
            {
                return Ok(LedgerAnswer::Carried);
            }
            if reply.status == StatusCode::CONFLICT
                && let Some(
                    error @ ("TOP_UP_OPENED_ELSEWHERE"
                    | "REQUEST_ID_REUSED"
                    | "TOP_UP_STEP_REFUSED"),
                ) = body["error"].as_str()
            {
                return Ok(LedgerAnswer::Refused(error.to_owned()));
            }
            return Err(NotAnswered(
                "The ledger did not confirm a live top-up claim".to_owned(),
            ));
        }
        if reply.status.is_success() {
            return match serde_json::from_slice::<Carried>(&reply.body) {
                Ok(Carried {
                    answer: Some(answer),
                }) if answer == "NOW" || answer == "BEFORE" => Ok(LedgerAnswer::Carried),
                _ => Err(NotAnswered(format!(
                    "money-service answered {route} with a body that says neither NOW nor BEFORE"
                ))),
            };
        }
        let error = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|body| body["error"].as_str().map(str::to_owned));
        let status = reply.status;
        match (status, error) {
            (StatusCode::INTERNAL_SERVER_ERROR, Some(error)) if error == ENTRY_NOT_POSTABLE => {
                Ok(LedgerAnswer::Refused(error))
            }
            (
                StatusCode::BAD_REQUEST
                | StatusCode::NOT_FOUND
                | StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY,
                error,
            ) => Ok(LedgerAnswer::Refused(
                error.unwrap_or_else(|| format!("STATUS_{}", status.as_u16())),
            )),
            _ => Err(NotAnswered(format!(
                "money-service answered {route} with the status {}",
                status.as_u16()
            ))),
        }
    }
}
