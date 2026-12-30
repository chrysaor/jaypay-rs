use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;

use super::payout_attempt::{Attempt, Control};
use crate::{
    NAME,
    domain::{PayoutEvidence, SentBack},
};

const GRANTS: &str = "/ledger/payout-batches/dispatch-grants";
const EVIDENCE: &str = "/ledger/payout-batches/evidence";

#[derive(Clone)]
pub(super) struct Ledger {
    client: HttpClient,
    base: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Terms<'a> {
    batch_id: String,
    merchant_id: String,
    account_id: String,
    attempt_key: &'a str,
    amount: i64,
    currency: &'a str,
    control_incarnation: String,
    control_revision: i64,
}

impl<'a> Terms<'a> {
    fn of(attempt: &'a Attempt, control: Control) -> Self {
        Self {
            batch_id: attempt.batch_id.as_uuid().to_string(),
            merchant_id: attempt.merchant_id.to_string(),
            account_id: attempt.account_id.to_string(),
            attempt_key: &attempt.attempt_key,
            amount: attempt.amount,
            currency: &attempt.currency,
            control_incarnation: control.incarnation.to_string(),
            control_revision: control.revision,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrantAsked<'a> {
    #[serde(flatten)]
    terms: Terms<'a>,
    payout_day: String,
    call_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GrantAnswer {
    call_id: String,
    attempt_key: String,
    decision: String,
    control_revision: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Granted { reservation_revision: i64 },
    InquireOnly,
    Refused,
}

fn decision(status: StatusCode, body: &[u8], call: &str, attempt: &str, seen: i64) -> Decision {
    if status == StatusCode::CONFLICT {
        return Decision::Refused;
    }
    if status == StatusCode::OK
        && body.trim_ascii_start().starts_with(b"{")
        && let Ok(answer) = serde_json::from_slice::<GrantAnswer>(body)
        && answer.call_id == call
        && answer.attempt_key == attempt
        && answer.decision == "GRANTED_NOW"
        && (1..=seen).contains(&answer.control_revision)
    {
        return Decision::Granted {
            reservation_revision: answer.control_revision,
        };
    }
    Decision::InquireOnly
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    Movement {
        transaction_number: i64,
    },
    Refusal {
        transaction_number: i64,
        of_the_account: bool,
    },
    Cancellation {
        transaction_number: i64,
    },
    NotSent,
    Return {
        transaction_number: i64,
        return_number: i64,
        return_request_id: String,
    },
    Hold {
        hold_number: i64,
        sent_back: SentBack,
        cancelled_number: Option<i64>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceTold<'a> {
    #[serde(flatten)]
    terms: Terms<'a>,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    transaction_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    of_the_account: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hold_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sent_back: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancelled_number: Option<String>,
}

impl<'a> EvidenceTold<'a> {
    fn of(attempt: &'a Attempt, evidence: Evidence) -> Self {
        let (hold_number, sent_back, cancelled_number) = match evidence {
            Evidence::Hold {
                hold_number,
                sent_back,
                cancelled_number,
            } => (Some(hold_number), Some(sent_back.name()), cancelled_number),
            _ => (None, None, None),
        };
        let (kind, transaction, returned, of_the_account) = match evidence {
            Evidence::Movement { transaction_number } => (
                PayoutEvidence::Movement,
                Some(transaction_number),
                None,
                None,
            ),
            Evidence::Refusal {
                transaction_number,
                of_the_account,
            } => (
                PayoutEvidence::Refusal,
                Some(transaction_number),
                None,
                Some(of_the_account),
            ),
            Evidence::Cancellation { transaction_number } => (
                PayoutEvidence::Cancellation,
                Some(transaction_number),
                None,
                None,
            ),
            Evidence::Return {
                transaction_number,
                return_number,
                return_request_id,
            } => (
                PayoutEvidence::Return,
                Some(transaction_number),
                Some((return_number, return_request_id)),
                None,
            ),
            Evidence::NotSent => (PayoutEvidence::NotSent, None, None, None),
            Evidence::Hold { .. } => (PayoutEvidence::Hold, None, None, None),
        };
        let reserved = Control {
            incarnation: attempt.control_incarnation,
            revision: attempt.control_revision,
        };
        Self {
            terms: Terms::of(attempt, reserved),
            kind: kind.name(),
            transaction_number: transaction.map(|number| number.to_string()),
            return_number: returned.as_ref().map(|(number, _)| number.to_string()),
            return_request_id: returned.map(|(_, request_id)| request_id),
            of_the_account,
            hold_number,
            sent_back,
            cancelled_number: cancelled_number.map(|number| number.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Told {
    Taken,
    Contradicted,
    Unanswered,
}

impl Ledger {
    pub fn new(base: Url, metrics: Metrics) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: HttpClient::direct(NAME, metrics, REQUEST_TIMEOUT)?,
            base,
        })
    }

    pub async fn grant(&self, attempt: &Attempt, seen: Control) -> Decision {
        let asked = GrantAsked {
            terms: Terms::of(attempt, seen),
            payout_day: attempt.payout_day.to_string(),
            call_id: Uuid::new_v4().to_string(),
        };
        let reply = self
            .client
            .exchange(Method::POST, &self.base, GRANTS, &[], |request| {
                request.json(&asked)
            })
            .await;
        reply.map_or(Decision::InquireOnly, |reply| {
            decision(
                reply.status,
                &reply.body,
                &asked.call_id,
                &attempt.attempt_key,
                seen.revision,
            )
        })
    }

    pub async fn tell(&self, attempt: &Attempt, evidence: Evidence) -> Told {
        let body = EvidenceTold::of(attempt, evidence);
        let reply = self
            .client
            .exchange(Method::POST, &self.base, EVIDENCE, &[], |request| {
                request.json(&body)
            })
            .await;
        match reply {
            Ok(reply) if reply.status == StatusCode::OK && reply.body.is_empty() => Told::Taken,
            Ok(reply) if reply.status == StatusCode::CONFLICT => Told::Contradicted,
            _ => Told::Unanswered,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_grant_for_this_call_and_attempt_that_names_its_reservation_can_be_used() {
        let call = Uuid::new_v4().to_string();
        let attempt = Uuid::new_v4().to_string();
        let body = json!({
            "callId": call, "attemptKey": attempt, "decision": "GRANTED_NOW", "controlRevision": 8
        });
        let answer = |status, body: &str| decision(status, body.as_bytes(), &call, &attempt, 9);
        for reserved in [1, 8, 9] {
            let mut granted = body.clone();
            granted["controlRevision"] = reserved.into();
            assert_eq!(
                answer(StatusCode::OK, &granted.to_string()),
                Decision::Granted {
                    reservation_revision: reserved
                }
            );
        }
        for revision in [
            json!(null),
            json!(0),
            json!(-1),
            json!(10),
            json!("8"),
            json!(8.5),
        ] {
            let mut unknown = body.clone();
            unknown["controlRevision"] = revision;
            assert_eq!(
                answer(StatusCode::OK, &unknown.to_string()),
                Decision::InquireOnly
            );
        }
        let mut unnamed = body.clone();
        unnamed.as_object_mut().unwrap().remove("controlRevision");
        assert_eq!(
            answer(StatusCode::OK, &unnamed.to_string()),
            Decision::InquireOnly
        );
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
        let array = json!([call, attempt, "GRANTED_NOW", 8]);
        let duplicate = format!(
            r#"{{"callId":"{call}","callId":"{call}","attemptKey":"{attempt}","decision":"GRANTED_NOW","controlRevision":8}}"#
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
