use jaypay_common::instant::text;
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;

use crate::ledger::Scope;

pub const LONGEST_BUSINESS_ID: usize = 200;

pub fn a_business_id_the_ledger_can_hold(value: &str) -> bool {
    (1..=LONGEST_BUSINESS_ID).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandAnswer {
    pub scope: &'static str,
    pub business_id: String,
    pub known: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub record: Option<CommandRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRecord {
    pub operation: String,
    pub caller: Option<String>,
    pub result: String,
    pub entry_keys: Vec<String>,
    pub checked: Option<Value>,
    pub recorded_at: String,
    pub result_at: String,
}

impl CommandAnswer {
    pub fn sent_by_another(&self, asking: &str) -> bool {
        self.record
            .as_ref()
            .and_then(|record| record.caller.as_deref())
            .is_some_and(|caller| caller != asking)
    }
}

pub async fn of(
    pool: &PgPool,
    scope: Scope,
    business_id: &str,
) -> Result<CommandAnswer, sqlx::Error> {
    let record = sqlx::query(
        "SELECT operation, caller, result, entry_keys, checked, recorded_at, result_at \
         FROM ledger_command WHERE scope = $1 AND business_id = $2",
    )
    .bind(scope.name())
    .bind(business_id)
    .fetch_optional(pool)
    .await?
    .map(|row| CommandRecord {
        operation: row.get("operation"),
        caller: row.get("caller"),
        result: row.get("result"),
        entry_keys: row.get("entry_keys"),
        checked: row.get("checked"),
        recorded_at: text(row.get::<OffsetDateTime, _>("recorded_at")),
        result_at: text(row.get::<OffsetDateTime, _>("result_at")),
    });
    Ok(CommandAnswer {
        scope: scope.name(),
        business_id: business_id.to_owned(),
        known: record.is_some(),
        record,
    })
}
