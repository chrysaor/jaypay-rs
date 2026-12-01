use jaypay_common::http_client::{HttpClient, Url};
use reqwest::StatusCode;
use serde::Deserialize;
use tracing::warn;

use crate::application::{AddressNotConfirmed, Members};

pub struct MembershipService {
    client: HttpClient,
    base: Url,
}

#[derive(Deserialize)]
struct Membership {
    address: Option<String>,
}

impl MembershipService {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }
}

impl Members for MembershipService {
    async fn address_of(&self, membership_id: &str) -> Result<Option<String>, AddressNotConfirmed> {
        let reply = self
            .client
            .get::<Membership>(&self.base, "/memberships/{membershipId}", &[membership_id])
            .await
            .map_err(|unanswered| {
                warn!(membership_id, error = %unanswered, "membership-service did not give the address of a member");
                AddressNotConfirmed
            })?;
        if reply.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        match reply.body {
            Some(membership) => Ok(membership.address),
            None => {
                warn!(
                    membership_id,
                    status = reply.status.as_u16(),
                    "membership-service did not give the address of a member"
                );
                Err(AddressNotConfirmed)
            }
        }
    }
}
