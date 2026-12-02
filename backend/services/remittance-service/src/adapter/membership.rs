use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;
use tracing::warn;

use crate::{
    application::{Members, MembershipNotConfirmed},
    domain::MembershipId,
};

pub struct MembershipService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Membership {
    #[serde(default)]
    membership_id: Option<String>,
    #[serde(default)]
    valid: bool,
}

impl MembershipService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Members for MembershipService {
    async fn is_valid(&self, membership_id: &MembershipId) -> Result<bool, MembershipNotConfirmed> {
        let reply = self
            .client
            .get::<Membership>(&self.base, "/memberships/{membershipId}", &[membership_id.as_str()])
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
        Ok(reply.body.is_some_and(|membership| {
            membership.valid && membership.membership_id.as_deref() == Some(membership_id.as_str())
        }))
    }
}
