use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;
use tracing::warn;

use crate::application::{Members, MembershipNotConfirmed};

pub struct MembershipService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
struct Membership {
    #[serde(default)]
    valid: bool,
}

impl MembershipService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Members for MembershipService {
    async fn is_valid(&self, membership_id: Option<&str>) -> Result<bool, MembershipNotConfirmed> {
        let membership_id = membership_id.unwrap_or("null");
        let reply = self
            .client
            .get::<Membership>(&self.base, "/memberships/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                warn!(membership_id, error = %unanswered, "membership-service did not answer about a member");
                MembershipNotConfirmed
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        match reply.body {
            Some(membership) => Ok(membership.valid),
            None => {
                warn!(
                    membership_id,
                    status = reply.status.as_u16(),
                    "membership-service did not confirm a member"
                );
                Err(MembershipNotConfirmed)
            }
        }
    }
}
