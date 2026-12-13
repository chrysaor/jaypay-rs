use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;
use tracing::warn;

use crate::application::{Member, Members, MembershipNotConfirmed};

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
    async fn find(&self, membership_id: &str) -> Result<Member, MembershipNotConfirmed> {
        let reply = self
            .client
            .get::<Membership>(&self.base, "/memberships/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                warn!(membership_id, error = %unanswered, "membership-service did not answer about a member");
                MembershipNotConfirmed
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(Member::NotFound);
        }
        match reply.body {
            Some(membership) if membership.valid => Ok(Member::Valid),
            Some(_) => Ok(Member::NotValid),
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
