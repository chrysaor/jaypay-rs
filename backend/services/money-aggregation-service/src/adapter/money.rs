use jaypay_common::http_client::{HttpClient, Url};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{application::Balances, domain::MoneySumNotConfirmed};

pub struct MoneyService {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FindMemberMoney<'a> {
    target_membership_ids: &'a [String],
}

#[derive(Deserialize)]
struct MemberMoney {
    #[serde(default)]
    balance: i64,
}

impl MoneyService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Balances for MoneyService {
    async fn of(&self, membership_ids: &[String]) -> Result<Vec<i64>, MoneySumNotConfirmed> {
        let request = FindMemberMoney {
            target_membership_ids: membership_ids,
        };
        let reply = self
            .client
            .post::<_, Vec<MemberMoney>>(&self.base, "/money/member-money", &[], &request)
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, "money-service did not answer the balances of members");
                MoneySumNotConfirmed
            })?;
        let Some(money) = reply.body else {
            warn!(
                status = reply.status.as_u16(),
                "money-service did not answer the balances of members"
            );
            return Err(MoneySumNotConfirmed);
        };
        Ok(money.into_iter().map(|member| member.balance).collect())
    }
}
