use jaypay_common::http_client::{HttpClient, Url};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use tracing::warn;

use crate::application::{Member, Members, MembershipNotConfirmed, Told};

#[derive(Clone)]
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

    async fn tell_of_a_confirmed_account(&self, membership_id: &str) -> Told {
        let reply = self
            .client
            .exchange(
                Method::PUT,
                &self.base,
                "/memberships/{membershipId}/confirmed-bank-account",
                &[membership_id],
                |request| request,
            )
            .await;
        match reply.map(|reply| reply.status) {
            Ok(StatusCode::OK) => Told::Taken,
            Ok(StatusCode::NOT_FOUND) => {
                warn!(
                    membership_id,
                    "membership-service knows no member or no notice of a confirmed bank account, as its release 0.22.0 does not"
                );
                Told::Unknown
            }
            Ok(status) => {
                warn!(
                    membership_id,
                    status = status.as_u16(),
                    "membership-service did not take the notice of a confirmed bank account"
                );
                Told::NotTaken
            }
            Err(unanswered) => {
                warn!(membership_id, error = %unanswered, "membership-service did not take the notice of a confirmed bank account, because it did not answer");
                Told::NotAnswered
            }
        }
    }
}
