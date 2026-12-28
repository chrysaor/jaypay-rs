use jaypay_common::{
    event::{Envelope, FIRST_VERSION},
    instant::text,
    metrics::Metrics,
    producer::Producer,
    trace_context::carried,
};
use outlast::outbox::{BoxError, Message, Transport};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain::{CURRENCY, Entry};

pub const TOPIC: &str = "jaypay.ledger.entries";
pub const ENTRY_POSTED: &str = "ledger.entry-posted";
pub const ENTRY_POSTED_KIND: &str = "ledger-entry-posted";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryPosted {
    pub entry_key: String,
    pub posted_at: String,
    pub lines: Vec<PostedLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostedLine {
    pub account_type: String,
    pub account_owner: String,
    pub currency: String,
    pub amount: i64,
}

impl EntryPosted {
    pub fn of(entry: &Entry, posted_at: OffsetDateTime) -> Self {
        Self {
            entry_key: entry.key().to_owned(),
            posted_at: text(posted_at),
            lines: entry
                .lines()
                .iter()
                .map(|line| PostedLine {
                    account_type: line.account.kind.name().to_owned(),
                    account_owner: line.account.owner.clone(),
                    currency: CURRENCY.to_owned(),
                    amount: line.amount,
                })
                .collect(),
        }
    }

    pub fn envelope(&self, event_id: &str) -> Result<Envelope, serde_json::Error> {
        Ok(Envelope {
            id: event_id.to_owned(),
            kind: ENTRY_POSTED.to_owned(),
            version: FIRST_VERSION,
            occurred_at: self.posted_at.clone(),
            flow_id: None,
            subject: self.entry_key.clone(),
            payload: serde_json::to_value(self)?,
        })
    }
}

pub async fn publish(
    connection: &mut PgConnection,
    entry: &Entry,
    posted_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let fact = EntryPosted::of(entry, posted_at);
    let event_id = outlast::outbox::publish(
        &mut *connection,
        &format!("{ENTRY_POSTED_KIND}:{}", entry.key()),
        ENTRY_POSTED_KIND,
        &fact,
    )
    .await?;
    sqlx::query("INSERT INTO ledger_fact (event_id, entry_key, published_at) VALUES ($1, $2, $3)")
        .bind(event_id)
        .bind(entry.key())
        .bind(posted_at)
        .execute(&mut *connection)
        .await?;
    Ok(())
}

pub async fn publish_all(
    connection: &mut PgConnection,
    entries: &[&Entry],
    posted_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let events: Vec<Uuid> = entries.iter().map(|_| Uuid::new_v4()).collect();
    let keys: Vec<&str> = entries.iter().map(|entry| entry.key()).collect();
    let facts: Vec<Json<EntryPosted>> = entries
        .iter()
        .map(|entry| Json(EntryPosted::of(entry, posted_at)))
        .collect();
    sqlx::query(
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
         SELECT event_id, $1 || ':' || entry_key, $1, fact \
         FROM unnest($2::uuid[], $3::text[], $4::jsonb[]) WITH ORDINALITY AS told (event_id, entry_key, fact, nth) \
         ORDER BY nth",
    )
    .bind(ENTRY_POSTED_KIND)
    .bind(&events)
    .bind(&keys)
    .bind(&facts)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "INSERT INTO ledger_fact (event_id, entry_key, published_at) \
         SELECT event_id, entry_key, $3 FROM unnest($1::uuid[], $2::text[]) AS told (event_id, entry_key)",
    )
    .bind(&events)
    .bind(&keys)
    .bind(posted_at)
    .execute(connection)
    .await?;
    Ok(())
}

pub struct LedgerFacts {
    producer: Producer,
}

impl LedgerFacts {
    pub fn new(bootstrap_servers: &str, metrics: &Metrics) -> Self {
        Self {
            producer: Producer::new(bootstrap_servers, TOPIC, metrics),
        }
    }
}

impl Transport for LedgerFacts {
    fn kinds(&self) -> Vec<String> {
        vec![ENTRY_POSTED_KIND.to_owned()]
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        let fact: EntryPosted = message.payload()?;
        let envelope = fact.envelope(&message.id.to_string())?;
        self.producer
            .send(
                fact.entry_key.as_bytes(),
                serde_json::to_vec(&envelope)?,
                OffsetDateTime::now_utc(),
                &carried(),
            )
            .await?;
        Ok(())
    }
}
