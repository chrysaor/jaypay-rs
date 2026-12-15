use jaypay_common::{
    http_client::{HttpClient, Url},
    instant,
};
use serde::Deserialize;
use time::OffsetDateTime;

use super::{NotAnswered, history::Listed};

const ROUTE: &str = "/money/old-top-ups";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    request_id: String,
    membership_id: String,
    amount: i64,
    status: String,
    requested_at: String,
    running: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    top_ups: Vec<Sent>,
    next: Option<String>,
    starts_top_ups: bool,
}

pub struct Read {
    pub top_ups: Vec<OldTopUp>,
    pub next: Option<String>,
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
        })
    }

    pub async fn after(&self, after: Option<&str>) -> Result<Read, NotAnswered> {
        match after {
            Some(after) => self.ask(&[("after", after)]).await,
            None => self.ask(&[]).await,
        }
    }

    pub async fn one(&self, request_id: &str) -> Result<Option<OldTopUp>, NotAnswered> {
        let read = self.ask(&[("requestId", request_id)]).await?;
        Ok(read
            .top_ups
            .into_iter()
            .find(|top_up| top_up.request_id == request_id))
    }
}
