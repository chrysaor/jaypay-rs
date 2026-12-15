use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;

use super::NotAnswered;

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

    pub async fn is_valid(&self, membership_id: &str) -> Result<bool, NotAnswered> {
        let reply = self
            .client
            .get::<Membership>(&self.base, "/memberships/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                NotAnswered(format!(
                    "membership-service did not answer about a member: {unanswered}"
                ))
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        reply
            .body
            .map(|membership| membership.valid)
            .ok_or_else(|| {
                NotAnswered(format!(
                    "membership-service answered about a member with the status {}",
                    reply.status.as_u16()
                ))
            })
    }
}
