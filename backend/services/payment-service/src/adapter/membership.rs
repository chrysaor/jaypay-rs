use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;
use tracing::warn;

use crate::{
    application::{Members, MembershipNotConfirmed},
    domain::{Membership, MembershipId},
};

pub struct MembershipService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MembershipAnswer {
    #[serde(default)]
    membership_id: Option<String>,
    #[serde(default)]
    valid: bool,
    #[serde(default)]
    corp: bool,
}

impl MembershipService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Members for MembershipService {
    async fn membership(
        &self,
        membership_id: &MembershipId,
    ) -> Result<Membership, MembershipNotConfirmed> {
        let reply = self
            .client
            .get::<MembershipAnswer>(&self.base, "/memberships/{membershipId}", &[membership_id.as_str()])
            .await
            .map_err(|unanswered| {
                warn!(membership_id = membership_id.as_str(), error = %unanswered, "membership-service did not answer about a member");
                MembershipNotConfirmed
            })?;
        if reply.status != StatusCode::NOT_FOUND && reply.body.is_none() {
            warn!(
                membership_id = membership_id.as_str(),
                status = reply.status.as_u16(),
                "membership-service did not confirm a member"
            );
            return Err(MembershipNotConfirmed);
        }
        let found = reply
            .body
            .filter(|answer| answer.membership_id.as_deref() == Some(membership_id.as_str()));
        Ok(Membership {
            valid: found.as_ref().is_some_and(|answer| answer.valid),
            corp: found.as_ref().is_some_and(|answer| answer.corp),
        })
    }
}
