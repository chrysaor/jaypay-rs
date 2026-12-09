use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;

use crate::instant::text;

pub const FIRST_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub version: u32,
    pub occurred_at: String,
    pub flow_id: Option<String>,
    pub subject: String,
    pub payload: Value,
}

impl Envelope {
    pub fn new<P: Serialize>(
        id: &str,
        kind: &str,
        version: u32,
        occurred_at: OffsetDateTime,
        flow_id: Option<&str>,
        subject: &str,
        payload: &P,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self {
            id: id.to_owned(),
            kind: kind.to_owned(),
            version,
            occurred_at: text(occurred_at),
            flow_id: flow_id.map(str::to_owned),
            subject: subject.to_owned(),
            payload: serde_json::to_value(payload)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: Option<String>,
    pub version: Option<u32>,
    pub payload: Value,
}

impl Event {
    pub fn payload<P: for<'de> Deserialize<'de>>(self) -> Result<P, String> {
        serde_json::from_value(self.payload).map_err(|failure| {
            format!("The payload does not have the shape of its type: {failure}")
        })
    }
}

fn enveloped(fields: &Map<String, Value>) -> bool {
    fields.contains_key("type") && fields.contains_key("version") && fields.contains_key("payload")
}

pub fn read(value: Option<&[u8]>, kind: &str, newest: u32) -> Result<Event, String> {
    let fields = match serde_json::from_slice::<Value>(value.unwrap_or_default()) {
        Ok(Value::Object(fields)) => fields,
        Ok(_) => return Err("The record is JSON, but not an object".to_owned()),
        Err(failure) => return Err(format!("The record is not JSON: {failure}")),
    };
    if !enveloped(&fields) {
        return Ok(Event {
            id: None,
            version: None,
            payload: Value::Object(fields),
        });
    }
    let envelope: Envelope = serde_json::from_value(Value::Object(fields))
        .map_err(|failure| format!("The envelope of the record is not whole: {failure}"))?;
    if envelope.kind != kind {
        return Err(format!(
            "The record has the type {}, and this reader takes {kind}",
            envelope.kind
        ));
    }
    if envelope.version < FIRST_VERSION || envelope.version > newest {
        return Err(format!(
            "The record has version {} of {kind}, and this reader knows 1 to {newest}",
            envelope.version
        ));
    }
    Ok(Event {
        id: Some(envelope.id),
        version: Some(envelope.version),
        payload: envelope.payload,
    })
}
