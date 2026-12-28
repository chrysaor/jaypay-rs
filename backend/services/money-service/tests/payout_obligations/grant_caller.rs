use jaypay_common::http_client::Url;
use money_service::adapter::payout_reservation::Prepared;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
pub(super) struct Fence {
    pub incarnation: Uuid,
    pub revision: i64,
    pub obligation_revision: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Granted { reservation_revision: i64 },
    InquireOnly,
    Refused,
}

pub(super) struct Caller {
    client: reqwest::Client,
    route: Url,
}

impl Caller {
    pub fn new(ledger: &Url) -> Self {
        Self {
            client: reqwest::Client::new(),
            route: ledger.join("/ledger/payouts/dispatch-grants").unwrap(),
        }
    }

    pub async fn ask(
        &self,
        request: &Prepared<'_>,
        seen: Fence,
    ) -> Result<Decision, reqwest::Error> {
        let call = Uuid::new_v4().to_string();
        let response = self
            .client
            .post(self.route.clone())
            .json(&json!({
                "paymentId": request.payment_id.to_string(),
                "merchantId": request.merchant_id.to_string(),
                "accountId": request.account_id.to_string(),
                "amount": request.amount,
                "currency": request.currency,
                "attemptKey": request.attempt_key,
                "controlIncarnation": seen.incarnation.to_string(),
                "controlRevision": seen.revision,
                "obligationRevision": seen.obligation_revision,
                "callId": call,
            }))
            .send()
            .await?;
        match response.status() {
            StatusCode::CONFLICT => return Ok(Decision::Refused),
            StatusCode::OK => {}
            _ => return Ok(Decision::InquireOnly),
        }
        let answer: Value = response.json().await?;
        assert_eq!(answer["callId"], call);
        assert_eq!(answer["attemptKey"], request.attempt_key);
        Ok(match answer["decision"].as_str() {
            Some("GRANTED_NOW") => Decision::Granted {
                reservation_revision: answer["controlRevision"].as_i64().unwrap(),
            },
            _ => Decision::InquireOnly,
        })
    }
}
