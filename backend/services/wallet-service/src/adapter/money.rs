use jaypay_common::{
    http_client::{HttpClient, Url},
    instant,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{NotAnswered, history::Listed};

const ROUTE: &str = "/money/old-top-ups";
pub const DRAIN_VERSION: i32 = 2;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: String,
    requested_at: String,
    running: bool,
    in_review: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    top_ups: Vec<Sent>,
    next: Option<String>,
    starts_top_ups: bool,
    request_id_taken: bool,
    drain: Option<Drain>,
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Drain {
    #[serde(default)]
    pub version: Option<i32>,
    pub running: i64,
    pub in_review: i64,
    #[serde(default)]
    pub unsettled: i64,
    #[serde(default)]
    pub held: i64,
    #[serde(default)]
    pub refunds: i64,
    pub messages: i64,
    pub deadlines: i64,
    pub approvals: i64,
    #[serde(default)]
    pub set_aside: i64,
    #[serde(default)]
    pub notices: i64,
    #[serde(default)]
    pub unknown: i64,
    pub starts_top_ups: bool,
    pub drained: bool,
}

impl Drain {
    pub fn is_drained(self) -> bool {
        self.drained && self.version == Some(DRAIN_VERSION)
    }

    pub fn of_every_page(pages: &[Option<Self>]) -> Option<Self> {
        let pages = pages.iter().copied().collect::<Option<Vec<Self>>>()?;
        let first = *pages.first()?;
        match pages.into_iter().find(|page| !page.is_drained()) {
            Some(left) => Some(Self {
                drained: false,
                ..left
            }),
            None => Some(first),
        }
    }
}

pub struct Read {
    pub top_ups: Vec<OldTopUp>,
    pub next: Option<String>,
    pub money_service_starts_top_ups: bool,
    pub money_service_left: Option<Drain>,
    request_id_taken: bool,
}

pub struct Asked {
    pub top_up: Option<OldTopUp>,
    pub used_for_another_change: bool,
    pub money_service_starts_top_ups: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldTopUp {
    pub request_id: String,
    pub member: String,
    pub amount: i64,
    pub status: Listed,
    pub requested_at: OffsetDateTime,
    pub running: bool,
    pub in_review: bool,
}

impl Sent {
    fn read(self) -> Result<OldTopUp, NotAnswered> {
        let unreadable = |field: &str, value: &str| {
            NotAnswered(format!(
                "money-service sent the old top-up {} with the {field} {value}, which wallet-service cannot read",
                self.request_id
            ))
        };
        Ok(OldTopUp {
            status: Listed::named(&self.status)
                .ok_or_else(|| unreadable("status", &self.status))?,
            requested_at: instant::parse(&self.requested_at)
                .ok_or_else(|| unreadable("requestedAt", &self.requested_at))?,
            request_id: self.request_id,
            member: self.membership_id,
            amount: self.amount,
            running: self.running,
            in_review: self.in_review,
        })
    }
}

#[derive(Clone)]
pub struct MoneyService {
    client: HttpClient,
    base: Url,
}

impl MoneyService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn ask(&self, query: &[(&str, &str)]) -> Result<Read, NotAnswered> {
        let reply = self
            .client
            .get_with_query::<Page>(&self.base, ROUTE, &[], query)
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {ROUTE}: {unanswered}"
                ))
            })?;
        let Some(page) = reply.body.filter(|_| reply.status.is_success()) else {
            return Err(NotAnswered(format!(
                "money-service answered {ROUTE} with the status {}",
                reply.status.as_u16()
            )));
        };
        let top_ups = page
            .top_ups
            .into_iter()
            .map(Sent::read)
            .collect::<Result<_, _>>()?;
        Ok(Read {
            top_ups,
            next: page.next,
            money_service_starts_top_ups: page.starts_top_ups,
            money_service_left: page.drain,
            request_id_taken: page.request_id_taken,
        })
    }

    pub async fn after(
        &self,
        member: Option<&str>,
        after: Option<&str>,
    ) -> Result<Read, NotAnswered> {
        let query: Vec<(&str, &str)> = [("membershipId", member), ("after", after)]
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?)))
            .collect();
        self.ask(&query).await
    }

    pub async fn one(&self, request_id: &str) -> Result<Asked, NotAnswered> {
        let read = self.ask(&[("requestId", request_id)]).await?;
        let top_up = read
            .top_ups
            .into_iter()
            .find(|top_up| top_up.request_id == request_id);
        Ok(Asked {
            used_for_another_change: read.request_id_taken && top_up.is_none(),
            top_up,
            money_service_starts_top_ups: read.money_service_starts_top_ups,
        })
    }

    pub async fn starts_top_ups(&self) -> Result<bool, NotAnswered> {
        Ok(self
            .ask(&[("size", "1")])
            .await?
            .money_service_starts_top_ups)
    }
}
