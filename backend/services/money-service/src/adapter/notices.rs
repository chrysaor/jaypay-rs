use std::collections::HashMap;

use jaypay_common::{
    instant::text_in_millis,
    metrics::Metrics,
    producer::{Keyed, Producer},
};
use outlast::{
    events::Recorded,
    relay::{BoxError, Relay, Undelivered},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

pub const TOPIC: &str = "jaypay.wallet.recharged";
pub const NOTICES: &str = "wallet-recharged-notices";
pub const WORKERS_OF_THE_NOTICES: [&str; 4] = [
    "recharge-notices-0",
    "recharge-notices-1",
    "recharge-notices-2",
    "recharge-notices-3",
];
pub const NOTICES_OF_A_READ: u32 = 100;
pub const TOLD_FROM: &str = "toldFrom";
pub const THE_EVENTS: &str = "events";
const CHARGED_FROM_BANK: &str = "wallet-charged-from-bank";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WalletRecharged {
    pub recharging_request_id: String,
    pub membership_id: String,
    pub amount: i64,
    pub recharged_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

pub struct RechargeNotices {
    producer: Producer,
}

impl RechargeNotices {
    pub fn new(bootstrap_servers: &str, metrics: &Metrics) -> Self {
        Self {
            producer: Producer::new(bootstrap_servers, TOPIC, metrics),
        }
    }
}

pub fn notice_of(event: &Recorded) -> Result<Option<Keyed>, BoxError> {
    if event.event_type != CHARGED_FROM_BANK
        || event.metadata.get(TOLD_FROM).and_then(Value::as_str) != Some(THE_EVENTS)
    {
        return Ok(None);
    }
    let recorded_at = OffsetDateTime::from(event.recorded_at);
    let recharged = WalletRecharged {
        recharging_request_id: event.payload["requestId"]
            .as_str()
            .ok_or("a charge from the bank without the id of its request")?
            .to_owned(),
        membership_id: event.stream.id.clone(),
        amount: event.payload["amount"]
            .as_i64()
            .ok_or("a charge from the bank without an amount")?,
        recharged_at: text_in_millis(recorded_at),
        message_id: Some(event.id.to_string()),
    };
    let trace: HashMap<String, String> = event
        .metadata
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.as_str() != TOLD_FROM)
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect();
    Ok(Some(Keyed {
        key: event.stream.id.clone().into_bytes(),
        value: serde_json::to_vec(&recharged)?,
        at: recorded_at,
        trace,
    }))
}

impl Relay for RechargeNotices {
    async fn deliver(&self, events: &[Recorded]) -> Result<(), Undelivered> {
        let mut notices = Vec::new();
        for event in events {
            notices.extend(notice_of(event).map_err(Undelivered::all)?);
        }
        self.producer
            .send_all(notices)
            .await
            .map_err(Undelivered::all)
    }
}
