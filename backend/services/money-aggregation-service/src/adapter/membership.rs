use jaypay_common::http_client::{HttpClient, Url};
use serde::Deserialize;
use tracing::warn;

use crate::{application::Members, domain::MoneySumNotConfirmed};

pub struct MembershipService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Membership {
    membership_id: String,
}

impl MembershipService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Members for MembershipService {
    async fn ids_at(&self, address: &str) -> Result<Vec<String>, MoneySumNotConfirmed> {
        let reply = self
            .client
            .get::<Vec<Membership>>(&self.base, "/memberships/address/{addressName}", &[address])
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, "membership-service did not answer the members at an address");
                MoneySumNotConfirmed
            })?;
        let Some(members) = reply.body else {
            warn!(
                status = reply.status.as_u16(),
                "membership-service did not answer the members at an address"
            );
            return Err(MoneySumNotConfirmed);
        };
        Ok(members
            .into_iter()
            .map(|member| member.membership_id)
            .collect())
    }
}
