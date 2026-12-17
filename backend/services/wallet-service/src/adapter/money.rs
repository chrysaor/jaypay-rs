use jaypay_common::{
    http_client::{HttpClient, Url},
    instant,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{NotAnswered, history::Listed};

const ROUTE: &str = "/money/old-top-ups";
const LEGACY_ROUTE: &str = "/ledger/legacy-top-ups";
const REQUEST_ID_ROUTE: &str = "/ledger/request-ids/{requestId}";
pub const LEGACY_TOP_UP: &str = "LEGACY_TOP_UP";
pub const OTHER_CHANGE: &str = "OTHER_CHANGE";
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
    drain: Option<DrainSent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DrainSent {
    #[serde(flatten)]
    left: Drain,
    #[serde(default)]
    retirement_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyListed {
    pub request_id: String,
    #[serde(rename = "use")]
    pub used_as: String,
    #[serde(default)]
    pub problems: Vec<String>,
}

impl LegacyListed {
    pub fn proven(&self, used_as: &str) -> bool {
        self.used_as == used_as && self.problems.is_empty()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyPage {
    top_ups: Vec<LegacyListed>,
    next: Option<String>,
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
        let first = (*pages.first()?)?;
        (*pages.last()?)?;
        match pages
            .iter()
            .flatten()
            .copied()
            .find(|page| !page.is_drained())
        {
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
    pub money_service_retired_as: Option<Option<String>>,
    request_id_taken: bool,
}

pub fn retired_on_every_page(pages: &[Option<Option<String>>]) -> Option<String> {
    let Some(Some(Some(first))) = pages.first() else {
        return None;
    };
    let Some(Some(Some(_))) = pages.last() else {
        return None;
    };
    pages
        .iter()
        .flatten()
        .all(|retired_as| retired_as.as_ref() == Some(first))
        .then(|| first.clone())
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
            money_service_left: page.drain.as_ref().map(|drain| drain.left),
            money_service_retired_as: page.drain.map(|drain| drain.retirement_id),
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

    pub async fn legacy_after(
        &self,
        after: Option<&str>,
    ) -> Result<(Vec<LegacyListed>, Option<String>), NotAnswered> {
        let query: Vec<(&str, &str)> = after.map(|after| ("after", after)).into_iter().collect();
        let reply = self
            .client
            .get_with_query::<LegacyPage>(&self.base, LEGACY_ROUTE, &[], &query)
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {LEGACY_ROUTE}: {unanswered}"
                ))
            })?;
        let Some(page) = reply.body.filter(|_| reply.status.is_success()) else {
            return Err(NotAnswered(format!(
                "money-service answered {LEGACY_ROUTE} with the status {}",
                reply.status.as_u16()
            )));
        };
        Ok((page.top_ups, page.next))
    }

    pub async fn used_as(&self, request_id: &str) -> Result<LegacyListed, NotAnswered> {
        let route = REQUEST_ID_ROUTE;
        let reply = self
            .client
            .get_with_query::<LegacyListed>(&self.base, route, &[request_id], &[])
            .await
            .map_err(|unanswered| {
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

    pub async fn retired_as(&self) -> Result<Option<String>, NotAnswered> {
        let read = self.ask(&[("size", "1")]).await?;
        Ok(read
            .money_service_left
            .filter(|left| left.is_drained())
            .and(read.money_service_retired_as.flatten()))
    }

    pub async fn starts_top_ups(&self) -> Result<bool, NotAnswered> {
        Ok(self
            .ask(&[("size", "1")])
            .await?
            .money_service_starts_top_ups)
    }
}

#[cfg(test)]
mod tests {
    use super::{DRAIN_VERSION, Drain};

    fn left(messages: i64) -> Option<Drain> {
        Some(Drain {
            version: Some(DRAIN_VERSION),
            running: 0,
            in_review: 0,
            unsettled: 0,
            held: 0,
            refunds: 0,
            messages,
            deadlines: 0,
            approvals: 0,
            set_aside: 0,
            notices: 0,
            unknown: 0,
            starts_top_ups: false,
            drained: messages == 0,
        })
    }

    #[test]
    fn a_walk_is_drained_when_its_first_and_last_page_and_every_page_between_that_tells_say_so() {
        let drained =
            |pages: &[Option<Drain>]| Drain::of_every_page(pages).map(|left| left.drained);

        assert_eq!(drained(&[left(0)]), Some(true));
        assert_eq!(drained(&[left(0), None, None, left(0)]), Some(true));
        assert_eq!(drained(&[left(0), left(1), None, left(0)]), Some(false));
        assert_eq!(drained(&[left(0), None, left(1)]), Some(false));
        assert_eq!(drained(&[None, left(0)]), None);
        assert_eq!(drained(&[left(0), None]), None);
        assert_eq!(drained(&[]), None);
    }

    #[test]
    fn a_walk_names_a_retirement_only_when_its_first_and_last_page_and_every_page_between_that_tells_name_the_same()
     {
        let id = |text: &str| Some(Some(text.to_owned()));
        let retired = |pages: &[Option<Option<String>>]| super::retired_on_every_page(pages);

        assert_eq!(retired(&[id("a")]), Some("a".to_owned()));
        assert_eq!(retired(&[id("a"), None, id("a")]), Some("a".to_owned()));
        assert_eq!(retired(&[Some(None), id("a")]), None);
        assert_eq!(retired(&[id("a"), Some(None)]), None);
        assert_eq!(retired(&[id("a"), id("b"), id("a")]), None);
        assert_eq!(retired(&[id("a"), None]), None);
        assert_eq!(retired(&[None, id("a")]), None);
        assert_eq!(retired(&[]), None);
    }
}
