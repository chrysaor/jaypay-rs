use jaypay_common::http_client::{HttpClient, Url};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{NotAnswered, history::Listed};

const ROUTE: &str = "/money/old-top-ups";
const REQUEST_ID_ROUTE: &str = "/ledger/request-ids/{requestId}";
pub const DRAIN_VERSION: i32 = 2;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    request_id: String,
    amount: i64,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    top_ups: Vec<Sent>,
    starts_top_ups: bool,
    drain: Option<DrainSent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DrainSent {
    #[serde(flatten)]
    left: Drain,
    #[serde(default)]
    retirement_id: Option<String>,
    #[serde(default)]
    legacy_top_ups: Option<i64>,
}

#[derive(Deserialize)]
struct UseSent {
    #[serde(rename = "use")]
    used_as: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used {
    ByNothing,
    ByATopUpOfWalletService,
    ByAnotherFlow,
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
    pub fn tells_of_this_version(self) -> bool {
        self.version == Some(DRAIN_VERSION)
    }

    pub fn has_nothing_of_an_old_top_up_left(self) -> bool {
        !self.starts_top_ups
            && [
                self.running,
                self.in_review,
                self.unsettled,
                self.held,
                self.refunds,
                self.messages,
                self.deadlines,
                self.approvals,
                self.set_aside,
                self.notices,
            ] == [0; 10]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retired {
    As {
        retirement_id: Uuid,
        left: Drain,
        old_top_ups: Option<i64>,
    },
    No,
}

struct Read {
    top_ups: Vec<OldTopUp>,
    money_service_starts_top_ups: bool,
    money_service_left: Option<Drain>,
    money_service_retired_as: Option<Option<String>>,
    money_service_retired_old_top_ups: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldTopUp {
    pub request_id: String,
    pub amount: i64,
    pub status: Listed,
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
            request_id: self.request_id,
            amount: self.amount,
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
            money_service_starts_top_ups: page.starts_top_ups,
            money_service_left: page.drain.as_ref().map(|drain| drain.left),
            money_service_retired_old_top_ups: page
                .drain
                .as_ref()
                .and_then(|drain| drain.legacy_top_ups),
            money_service_retired_as: page.drain.map(|drain| drain.retirement_id),
        })
    }

    pub async fn one(&self, request_id: &str) -> Result<Option<OldTopUp>, NotAnswered> {
        let read = self.ask(&[("requestId", request_id)]).await?;
        Ok(read
            .top_ups
            .into_iter()
            .find(|top_up| top_up.request_id == request_id))
    }

    pub async fn used(&self, request_id: &str) -> Result<Used, NotAnswered> {
        let route = REQUEST_ID_ROUTE;
        let reply = self
            .client
            .get_with_query::<UseSent>(&self.base, route, &[request_id], &[])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "money-service did not answer {route}: {unanswered}"
                ))
            })?;
        let Some(sent) = reply.body.filter(|_| reply.status.is_success()) else {
            return Err(NotAnswered(format!(
                "money-service answered {route} with the status {}",
                reply.status.as_u16()
            )));
        };
        match sent.used_as.as_str() {
            "NONE" => Ok(Used::ByNothing),
            "WALLET_TOP_UP" => Ok(Used::ByATopUpOfWalletService),
            "LEGACY_TOP_UP" | "OTHER_CHANGE" => Ok(Used::ByAnotherFlow),
            unsettled => Err(NotAnswered(format!(
                "money-service answered {route} with the use {unsettled} for {request_id}, which says neither that the id is free nor whose it is"
            ))),
        }
    }

    pub async fn retired(&self) -> Result<Retired, NotAnswered> {
        let read = self.ask(&[("size", "1")]).await?;
        let Some(left) = read
            .money_service_left
            .filter(|left| left.tells_of_this_version())
        else {
            return Err(NotAnswered(format!(
                "money-service answered {ROUTE} without what it has left of the top-ups it started as the drain version {DRAIN_VERSION} counts it"
            )));
        };
        let Some(retirement_id) = read.money_service_retired_as.flatten() else {
            return Ok(Retired::No);
        };
        if read.money_service_starts_top_ups || !left.has_nothing_of_an_old_top_up_left() {
            return Ok(Retired::No);
        }
        let retirement_id = Uuid::parse_str(&retirement_id).map_err(|_| {
            NotAnswered(format!(
                "money-service answered {ROUTE} with the retirementId {retirement_id}, which wallet-service cannot read"
            ))
        })?;
        Ok(Retired::As {
            retirement_id,
            left,
            old_top_ups: read.money_service_retired_old_top_ups,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{DRAIN_VERSION, Drain};

    fn nothing_left() -> Drain {
        Drain {
            version: Some(DRAIN_VERSION),
            running: 0,
            in_review: 0,
            unsettled: 0,
            held: 0,
            refunds: 0,
            messages: 0,
            deadlines: 0,
            approvals: 0,
            set_aside: 0,
            notices: 0,
            unknown: 0,
            starts_top_ups: false,
            drained: true,
        }
    }

    #[test]
    fn work_of_an_old_top_up_is_left_while_any_count_of_it_is_not_zero_or_money_service_starts_top_ups()
     {
        let changes: [fn(&mut Drain); 11] = [
            |left| left.running = 1,
            |left| left.in_review = 1,
            |left| left.unsettled = 1,
            |left| left.held = 1,
            |left| left.refunds = 1,
            |left| left.messages = 1,
            |left| left.deadlines = 1,
            |left| left.approvals = 1,
            |left| left.set_aside = 1,
            |left| left.notices = 1,
            |left| left.starts_top_ups = true,
        ];

        assert!(nothing_left().has_nothing_of_an_old_top_up_left());
        for change in changes {
            let mut left = nothing_left();
            change(&mut left);
            assert!(!left.has_nothing_of_an_old_top_up_left(), "{left:?}");
        }
    }

    #[test]
    fn work_that_is_not_of_an_old_top_up_does_not_count_as_left_of_one() {
        let left = Drain {
            unknown: 3,
            drained: false,
            ..nothing_left()
        };

        assert!(left.has_nothing_of_an_old_top_up_left());
    }

    #[test]
    fn only_a_drain_of_this_version_tells_what_is_left() {
        assert!(nothing_left().tells_of_this_version());
        for version in [None, Some(DRAIN_VERSION - 1), Some(DRAIN_VERSION + 1)] {
            let left = Drain {
                version,
                ..nothing_left()
            };
            assert!(!left.tells_of_this_version(), "{version:?}");
        }
    }
}
