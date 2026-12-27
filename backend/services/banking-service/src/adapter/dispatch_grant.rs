use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;

pub use super::payout_attempt::Fence;
use super::payout_attempt::{Attempt, Outcome, record_fenced, recover_fenced};
use crate::NAME;

pub struct Client {
    pub(super) database: Database,
    pub(super) simulate_payouts: bool,
    pub(super) zone: BusinessZone,
    client: HttpClient,
    money: Url,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    GrantedNow,
    InquireOnly,
    Refused,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    payment_id: String,
    merchant_id: String,
    account_id: String,
    amount: i64,
    currency: &'a str,
    attempt_key: &'a str,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
    call_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reply {
    call_id: String,
    attempt_key: String,
    decision: String,
    control_revision: Option<i64>,
}

fn decision(status: StatusCode, body: &[u8], call: &str, attempt: &str) -> Decision {
    if status == StatusCode::CONFLICT {
        return Decision::Refused;
    }
    if status == StatusCode::OK
        && body.trim_ascii_start().starts_with(b"{")
        && let Ok(reply) = serde_json::from_slice::<Reply>(body)
        && reply.call_id == call
        && reply.attempt_key == attempt
        && reply.decision == "GRANTED_NOW"
        && reply.control_revision.is_none_or(|revision| revision > 0)
    {
        return Decision::GrantedNow;
    }
    Decision::InquireOnly
}

impl Client {
    pub fn new(
        database: Database,
        metrics: Metrics,
        money: Url,
        zone: BusinessZone,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            database,
            simulate_payouts: false,
            zone,
            client: HttpClient::direct(NAME, metrics, REQUEST_TIMEOUT)?,
            money,
        })
    }

    pub fn with_simulated_payouts(mut self) -> Self {
        self.simulate_payouts = true;
        self
    }

    pub async fn prepare(
        &self,
        attempt: &Attempt<'_>,
        fence: Fence,
    ) -> Result<Decision, sqlx::Error> {
        Ok(
            match record_fenced(&self.database, attempt, Some(fence)).await? {
                Outcome::Recorded => self.request(attempt, fence).await?,
                Outcome::InquireOnly => Decision::InquireOnly,
                Outcome::Refused => Decision::Refused,
            },
        )
    }

    pub async fn recover(
        &self,
        attempt: &Attempt<'_>,
        fence: Fence,
    ) -> Result<Decision, sqlx::Error> {
        let result = recover_fenced(
            &self.database,
            attempt,
            Some(fence),
            async |stored: Attempt<'_>| self.request(&stored, fence).await,
        )
        .await?;
        Ok(result.unwrap_or(Decision::Refused))
    }

    async fn clear_to_request(&self, key: &str) -> Result<bool, sqlx::Error> {
        Self::clear(&mut *self.database.acquire().await?, key).await
    }

    pub(super) async fn clear(db: &mut sqlx::PgConnection, key: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM payout_evidence_case WHERE attempt_key = $1)
                AND NOT EXISTS (SELECT 1 FROM payout_movement_delivery WHERE attempt_key = $1)
                AND NOT EXISTS (SELECT 1 FROM bank_evidence WHERE attempt_key = $1
                                AND answer NOT IN ('NO_ANSWER', 'NEVER_RECEIVED'))
                AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $1)
                AND NOT EXISTS (SELECT 1 FROM pretend_bank_received_transfer WHERE request_id = $1)
                AND NOT EXISTS (SELECT 1 FROM bank_statement_line WHERE request_id = $1)",
        )
        .bind(key)
        .fetch_one(db)
        .await
    }

    async fn request(&self, attempt: &Attempt<'_>, fence: Fence) -> Result<Decision, sqlx::Error> {
        if !self.clear_to_request(attempt.attempt_key).await? {
            return Ok(Decision::InquireOnly);
        }
        let body = Request {
            payment_id: attempt.payment_id.to_string(),
            merchant_id: attempt.merchant_id.to_string(),
            account_id: attempt.account_id.to_string(),
            amount: attempt.amount,
            currency: attempt.currency,
            attempt_key: attempt.attempt_key,
            control_incarnation: fence.incarnation.to_string(),
            control_revision: fence.revision,
            obligation_revision: fence.obligation_revision,
            call_id: Uuid::new_v4().to_string(),
        };
        let reply = match self
            .client
            .exchange(
                Method::POST,
                &self.money,
                "/ledger/payouts/dispatch-grants",
                &[],
                |request| request.json(&body),
            )
            .await
        {
            Ok(reply) => decision(
                reply.status,
                &reply.body,
                &body.call_id,
                attempt.attempt_key,
            ),
            Err(_) => Decision::InquireOnly,
        };
        if reply == Decision::GrantedNow {
            match self.clear_to_request(attempt.attempt_key).await {
                Ok(true) => (),
                Ok(false) => return Ok(Decision::InquireOnly),
                Err(_) => {
                    tracing::warn!("Could not recheck bank evidence after a payout grant");
                    return Ok(Decision::InquireOnly);
                }
            }
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_grant_for_this_call_and_attempt_can_be_used() {
        let call = Uuid::new_v4().to_string();
        let attempt = Uuid::new_v4().to_string();
        let body = json!({"callId": call, "attemptKey": attempt, "decision": "GRANTED_NOW"});
        let answer = |status, body: &str| decision(status, body.as_bytes(), &call, &attempt);
        assert_eq!(
            answer(StatusCode::OK, &body.to_string()),
            Decision::GrantedNow
        );
        let mut reserved = body.clone();
        reserved["controlRevision"] = 7.into();
        assert_eq!(
            answer(StatusCode::OK, &reserved.to_string()),
            Decision::GrantedNow
        );
        for revision in [json!(0), json!(-1), json!("7"), json!(7.5)] {
            reserved["controlRevision"] = revision;
            assert_eq!(
                answer(StatusCode::OK, &reserved.to_string()),
                Decision::InquireOnly
            );
        }
        for (field, value) in [
            ("callId", Uuid::new_v4().to_string()),
            ("attemptKey", Uuid::new_v4().to_string()),
            ("decision", "INQUIRE_ONLY".into()),
            ("decision", "UNKNOWN".into()),
            ("other", "extra".into()),
        ] {
            let mut changed = body.clone();
            changed[field] = value.into();
            assert_eq!(
                answer(StatusCode::OK, &changed.to_string()),
                Decision::InquireOnly
            );
        }
        let array = json!([call, attempt, "GRANTED_NOW"]);
        let duplicate = format!(
            r#"{{"callId":"{call}","callId":"{call}","attemptKey":"{attempt}","decision":"GRANTED_NOW"}}"#
        );
        for malformed in ["", "{}", &array.to_string(), &duplicate] {
            assert_eq!(answer(StatusCode::OK, malformed), Decision::InquireOnly);
        }
        for status in [
            StatusCode::ACCEPTED,
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::BAD_GATEWAY,
        ] {
            assert_eq!(answer(status, &body.to_string()), Decision::InquireOnly);
        }
        assert_eq!(answer(StatusCode::CONFLICT, ""), Decision::Refused);
    }
}
