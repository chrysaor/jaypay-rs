use std::collections::BTreeMap;

use jaypay_common::database::Database;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, Transaction, types::Json};
use time::OffsetDateTime;

use super::{facts::PostedLine, persistence::wallet_event};
use crate::{
    application::StoreFailed,
    domain::{CURRENCY, Entry, Payee, WalletEvent, well_formed_number, well_formed_request_id},
    ledger::{Command, FINGERPRINT_VERSION, Recorded},
};

pub struct Snapshot {
    pub generation: u64,
    pub watermark: u64,
    pub cutoff: OffsetDateTime,
    pub controls: Controls,
    pub debits: Vec<Debit>,
}

pub struct Reader {
    transaction: Transaction<'static, Postgres>,
    controls: Controls,
    page_size: i64,
}

#[derive(PartialEq, Eq)]
pub struct Controls {
    pub generation: u64,
    pub watermark: u64,
    pub cutoff: OffsetDateTime,
    pub digests: BTreeMap<String, [u8; 32]>,
    pub gross: i128,
    pub net: i128,
}

impl Controls {
    fn new(generation: u64, watermark: u64, cutoff: OffsetDateTime) -> Self {
        Self {
            generation,
            watermark,
            cutoff,
            digests: BTreeMap::new(),
            gross: 0,
            net: 0,
        }
    }

    fn record(&mut self, debit: &Debit) -> Result<(), StoreFailed> {
        if self
            .digests
            .insert(debit.key.clone(), debit.digest())
            .is_some()
        {
            return Err(StoreFailed);
        }
        for line in debit.lines.iter().filter(|line| line.currency == CURRENCY) {
            let amount = i128::from(line.amount);
            match line.account_type.as_str() {
                "WALLET" => self.gross = self.gross.checked_add(amount).ok_or(StoreFailed)?,
                "MERCHANT_PAYABLES" => {
                    self.net = self.net.checked_sub(amount).ok_or(StoreFailed)?
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub struct Debit {
    pub key: String,
    pub merchant: String,
    pub lines: Vec<PostedLine>,
}

impl Debit {
    fn digest(&self) -> [u8; 32] {
        fn text(hash: &mut Sha256, value: &str) {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }

        let mut hash = Sha256::new();
        hash.update(b"jaypay.ledger-debit.v1\0");
        text(&mut hash, &self.key);
        text(&mut hash, &self.merchant);
        let mut lines: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                (
                    &line.account_type,
                    &line.account_owner,
                    &line.currency,
                    line.amount,
                )
            })
            .collect();
        lines.sort_unstable();
        for (account, owner, currency, amount) in lines {
            text(&mut hash, account);
            text(&mut hash, owner);
            text(&mut hash, currency);
            hash.update(amount.to_be_bytes());
        }
        hash.finalize().into()
    }
}

const EVIDENCE: &str = r#"
WITH paid AS (
    SELECT payload->>'requestId' AS id, stream_id, payload, recorded_at
    FROM outlast_event WHERE stream_kind = 'wallet' AND event_type = 'wallet-paid'
), journal AS (
    SELECT entry_key FROM ledger_line
    GROUP BY entry_key
    HAVING bool_or(account_type = 'WALLET' AND amount > 0)
       AND bool_or(account_type IN ('MERCHANT_PAYABLES', 'FEE_REVENUE') AND amount < 0)
    EXCEPT
    SELECT h.entry_key FROM ledger_hold h JOIN ledger_command cmd
      ON cmd.scope = 'HOLD_END' AND cmd.business_id = h.hold_key
    WHERE h.status = 'CAPTURED' AND h.entry_key = 'hold:' || h.hold_key
      AND cmd.operation = 'HOLD_CAPTURE' AND cmd.result = 'CAPTURED'
      AND cmd.entry_keys = ARRAY[h.entry_key]
    EXCEPT
    SELECT a.entry_key FROM ledger_adjustment a JOIN ledger_command cmd
      ON cmd.scope = 'ADJUSTMENT' AND cmd.business_id = a.entry_key
    WHERE cmd.operation = 'ADJUSTMENT' AND cmd.result = 'RECORDED'
      AND cmd.entry_keys = ARRAY[a.entry_key]::text[]
), candidates AS (
    SELECT business_id AS id FROM ledger_command WHERE operation = 'PAYMENT'
    UNION SELECT id FROM paid
    UNION SELECT entry_key FROM journal
    ORDER BY id LIMIT $1
)
SELECT c.id, cmd.fingerprint, cmd.fingerprint_version, cmd.result,
       w.membership_id, w.amount, paid.stream_id, paid.payload,
       cmd.scope = 'CHANGE' AND cmd.recorded_at < $2 AND cmd.result_at < $2
       AND w.change_type = 'DECREASE' AND w.status = cmd.result AND w.requested_at < $2
       AND CASE cmd.result
           WHEN 'SUCCEEDED' THEN cmd.entry_keys = ARRAY[c.id]::text[]
             AND e.recorded_at < $2 AND paid.recorded_at < $2
           WHEN 'FAILED' THEN cardinality(cmd.entry_keys) = 0
             AND e.entry_key IS NULL AND paid.id IS NULL
           ELSE false END AS linked,
       (SELECT coalesce(jsonb_agg(line), '[]'::jsonb)
        FROM (SELECT account_type AS "accountType", account_owner AS "accountOwner", currency, amount
              FROM ledger_line WHERE entry_key = c.id ORDER BY line_id LIMIT 4) line) AS lines
FROM candidates c
LEFT JOIN ledger_command cmd ON cmd.business_id = c.id AND cmd.operation = 'PAYMENT'
LEFT JOIN wallet_change w ON w.request_id = c.id
LEFT JOIN ledger_entry e ON e.entry_key = c.id
LEFT JOIN paid ON paid.id = c.id
ORDER BY c.id LIMIT $1
"#;

#[derive(FromRow)]
struct Evidence {
    id: String,
    fingerprint: String,
    fingerprint_version: i16,
    result: String,
    membership_id: i64,
    amount: i64,
    stream_id: Option<String>,
    payload: Option<Value>,
    linked: bool,
    lines: Json<Vec<PostedLine>>,
}

impl Evidence {
    fn verify(self) -> Result<Option<Debit>, StoreFailed> {
        if !self.linked
            || !well_formed_request_id(&self.id)
            || self.amount <= 0
            || self.fingerprint_version != FINGERPRINT_VERSION
        {
            return Err(StoreFailed);
        }
        let Json(lines) = self.lines;
        if self.result == "FAILED" && lines.is_empty() {
            return Ok(None);
        }
        let payer = self.stream_id.ok_or(StoreFailed)?;
        let Some(WalletEvent::Paid {
            request_id,
            merchant_id,
            amount,
        }) = wallet_event("wallet-paid", &self.payload.ok_or(StoreFailed)?)
        else {
            return Err(StoreFailed);
        };
        if request_id != self.id
            || amount != self.amount
            || !well_formed_number(&merchant_id)
            || !well_formed_number(&payer)
            || payer.parse::<i64>().map_err(|_| StoreFailed)? != self.membership_id
        {
            return Err(StoreFailed);
        }
        let fee = match lines.iter().find(|line| line.account_type == "FEE_REVENUE") {
            Some(line) => line.amount.checked_neg().ok_or(StoreFailed)?,
            None => 0,
        };
        if !(0..=amount).contains(&fee) {
            return Err(StoreFailed);
        }
        let payee = Payee { merchant_id, fee };
        let recorded = Recorded {
            fingerprint: self.fingerprint,
            fingerprint_version: self.fingerprint_version,
            result: self.result,
        };
        let command = Command::payment(None, &self.id, &payer, amount, &payee);
        let expected = Entry::payment(&self.id, &payer, amount, &payee);
        if command.is(&recorded) != Some(true)
            || expected.lines().len() != lines.len()
            || !expected.lines().iter().all(|item| {
                lines.iter().any(|line| {
                    line.account_type == item.account.kind.name()
                        && line.account_owner == item.account.owner
                        && line.currency == CURRENCY
                        && line.amount == item.amount
                })
            })
        {
            return Err(StoreFailed);
        }
        Ok(Some(Debit {
            key: self.id,
            merchant: payee.merchant_id,
            lines,
        }))
    }
}

fn failed(error: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&error);
    StoreFailed
}

pub async fn capture(
    database: &Database,
    generation: u64,
    limit: u32,
) -> Result<Snapshot, StoreFailed> {
    begin(database, generation, limit, limit)
        .await?
        .finish()
        .await
}

pub async fn begin(
    database: &Database,
    generation: u64,
    limit: u32,
    page_size: u32,
) -> Result<Reader, StoreFailed> {
    if generation == 0 || limit == 0 || page_size == 0 {
        return Err(StoreFailed);
    }
    let mut tx = database.begin().await.map_err(failed)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
    let (cutoff, horizon): (OffsetDateTime, String) = sqlx::query_as(
        "SELECT statement_timestamp(), pg_snapshot_xmin(pg_current_snapshot())::text",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(failed)?;
    let watermark = horizon.parse::<u64>().map_err(|_| StoreFailed)?;
    let rows = sqlx::query_as::<_, Evidence>(EVIDENCE)
        .bind(i64::from(limit) + 1)
        .bind(cutoff)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
    if watermark == 0 || rows.len() > usize::try_from(limit).map_err(|_| StoreFailed)? {
        return Err(StoreFailed);
    }
    let mut controls = Controls::new(generation, watermark, cutoff);
    for row in rows {
        if let Some(debit) = row.verify()? {
            controls.record(&debit)?;
        }
    }
    Ok(Reader {
        transaction: tx,
        controls,
        page_size: i64::from(page_size.min(limit)),
    })
}

const PAGE: &str = r#"
SELECT event.position, event.payload->>'requestId' AS key, event.payload->>'merchantId' AS merchant,
       (SELECT coalesce(jsonb_agg(line), '[]'::jsonb)
        FROM (SELECT account_type AS "accountType", account_owner AS "accountOwner", currency, amount
              FROM ledger_line WHERE entry_key = event.payload->>'requestId'
              ORDER BY line_id LIMIT 4) line) AS lines
FROM outlast_event event
WHERE event.stream_kind = 'wallet' AND event.event_type = 'wallet-paid' AND event.position > $1
ORDER BY event.position LIMIT $2
"#;

#[derive(FromRow)]
struct Paid {
    position: i64,
    key: String,
    merchant: String,
    lines: Json<Vec<PostedLine>>,
}

impl Reader {
    pub async fn finish(mut self) -> Result<Snapshot, StoreFailed> {
        let controls = self.controls;
        let mut actual = Controls::new(controls.generation, controls.watermark, controls.cutoff);
        let mut debits = Vec::with_capacity(controls.digests.len());
        let mut after = 0_i64;
        loop {
            let rows = sqlx::query_as::<_, Paid>(PAGE)
                .bind(after)
                .bind(self.page_size)
                .fetch_all(&mut *self.transaction)
                .await
                .map_err(failed)?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                if row.position <= after || debits.len() >= controls.digests.len() {
                    return Err(StoreFailed);
                }
                after = row.position;
                let debit = Debit {
                    key: row.key,
                    merchant: row.merchant,
                    lines: row.lines.0,
                };
                actual.record(&debit)?;
                debits.push(debit);
            }
        }
        if actual != controls {
            return Err(StoreFailed);
        }
        self.transaction.commit().await.map_err(failed)?;
        debits.sort_unstable_by(|left, right| left.key.cmp(&right.key));
        Ok(Snapshot {
            generation: controls.generation,
            watermark: controls.watermark,
            cutoff: controls.cutoff,
            controls,
            debits,
        })
    }
}
