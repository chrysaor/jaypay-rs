use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};

use super::{PgStore, failed, unreadable};
use crate::{
    application::{Adopted, Finalized, Pause, Paused, PayoutAuthority, PermitClosed, StoreFailed},
    domain::{
        Activation, ControlBlock, ControlReceipt, Cutover, FirstControl, FrozenStop, MoneyControl,
        OpenPermit, PayoutAuthorityNow, PayoutAuthorityState, PayoutEffect, Reason, StopCause,
        digest_of_the_stops,
    },
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptStop {
    stop_id: i64,
    cause: String,
    merchant_id: Option<i64>,
    stopped_at: String,
    stopped_by: Option<String>,
    reason_code: Option<String>,
    reason: String,
    reference: Option<String>,
}

impl KeptStop {
    fn frozen(self) -> Result<FrozenStop, StoreFailed> {
        Ok(FrozenStop {
            stop_id: self.stop_id,
            cause: StopCause::parse(&self.cause).ok_or_else(|| unreadable("cause"))?,
            merchant_id: self.merchant_id,
            stopped_at: self.stopped_at,
            stopped_by: self.stopped_by,
            reason_code: self.reason_code,
            reason: self.reason,
            reference: self.reference,
        })
    }

    fn of(stop: &FrozenStop) -> Self {
        Self {
            stop_id: stop.stop_id,
            cause: stop.cause.as_str().to_owned(),
            merchant_id: stop.merchant_id,
            stopped_at: stop.stopped_at.clone(),
            stopped_by: stop.stopped_by.clone(),
            reason_code: stop.reason_code.clone(),
            reason: stop.reason.clone(),
            reference: stop.reference.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptActivation {
    activation_key: String,
    cutover_id: String,
    source_digest: String,
    environment: String,
    incarnation: String,
    activation_revision: i64,
    run_id: i64,
    evidence_max_age_seconds: i32,
    activated_at: String,
}

impl KeptActivation {
    fn read(self) -> Result<Activation, StoreFailed> {
        Ok(Activation {
            activation_key: self.activation_key,
            cutover_id: uuid::Uuid::parse_str(&self.cutover_id)
                .map_err(|_| unreadable("activation"))?,
            source_digest: self.source_digest,
            environment: self.environment,
            incarnation: self.incarnation,
            activation_revision: self.activation_revision,
            run_id: self.run_id,
            evidence_max_age_seconds: self.evidence_max_age_seconds,
            activated_at: self.activated_at,
        })
    }

    fn of(activation: &Activation) -> Self {
        Self {
            activation_key: activation.activation_key.clone(),
            cutover_id: activation.cutover_id.to_string(),
            source_digest: activation.source_digest.clone(),
            environment: activation.environment.clone(),
            incarnation: activation.incarnation.clone(),
            activation_revision: activation.activation_revision,
            run_id: activation.run_id,
            evidence_max_age_seconds: activation.evidence_max_age_seconds,
            activated_at: activation.activated_at.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeptReceipt<'a> {
    command_key: &'a str,
    block_id: i64,
    outcome: &'a str,
    scope: &'a str,
    merchant_id: Option<&'a str>,
    cause: &'a str,
    incarnation: &'a str,
    revision: i64,
}

const AUTHORITY: &str = "SELECT state, cutover_id, source::text AS source, source_digest, environment, \
     paused_at, paused_by, held_by, activation::text AS activation, \
     EXISTS (SELECT 1 FROM payout_stop) OR EXISTS (SELECT 1 FROM payout_effect_permit) \
       OR EXISTS (SELECT 1 FROM payout_authority_change) OR EXISTS (SELECT 1 FROM payout) \
       AS decided_a_payout \
     FROM payout_authority";

const ADOPTED_BY: &str = "payment-service";
const ENVIRONMENT_OF_A_FIRST_CONTROL: &str = "new-database";
const REASON_OF_A_FIRST_CONTROL: &str =
    "The payout control that money-service enforces since its database was made is adopted";
const RUN_OF_NO_HANDOVER: i64 = 0;
const INSTANT_OF_THE_TRANSACTION: &str =
    "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')";

async fn changed(
    connection: &mut PgConnection,
    cutover_id: uuid::Uuid,
    change: &'static str,
    by: &Reason,
    detail: &str,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
         VALUES ($1, $2, $3, jsonb_build_object('reasonCode', $4, 'reason', $5, 'reference', $6) || $7::jsonb)",
    )
    .bind(cutover_id)
    .bind(change)
    .bind(&by.staff)
    .bind(by.code.as_str())
    .bind(&by.note)
    .bind(&by.reference)
    .bind(detail)
    .execute(connection)
    .await
    .map_err(failed)?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Held {
    Shared,
    Alone,
}

pub(super) async fn awaits_its_first_control(
    connection: &mut PgConnection,
) -> Result<bool, StoreFailed> {
    Ok(authority_now(connection).await?.awaits_its_first_control())
}

pub(super) async fn state_held(
    connection: &mut PgConnection,
    held: Held,
) -> Result<PayoutAuthorityState, StoreFailed> {
    let state: String = sqlx::query_scalar(match held {
        Held::Shared => "SELECT state FROM payout_authority FOR SHARE",
        Held::Alone => "SELECT state FROM payout_authority FOR UPDATE",
    })
    .fetch_one(connection)
    .await
    .map_err(failed)?;
    PayoutAuthorityState::parse(&state).ok_or_else(|| unreadable("state"))
}

async fn authority_now(connection: &mut PgConnection) -> Result<PayoutAuthorityNow, StoreFailed> {
    let row = sqlx::query(AUTHORITY)
        .fetch_one(connection)
        .await
        .map_err(failed)?;
    let state: String = row.try_get("state").map_err(failed)?;
    let state = PayoutAuthorityState::parse(&state).ok_or_else(|| unreadable("state"))?;
    let decided_a_payout = row.try_get("decided_a_payout").map_err(failed)?;
    let activation = row
        .try_get::<Option<String>, _>("activation")
        .map_err(failed)?
        .map(|kept| {
            serde_json::from_str::<KeptActivation>(&kept)
                .map_err(|_| unreadable("activation"))?
                .read()
        })
        .transpose()?;
    let Some(id) = row
        .try_get::<Option<uuid::Uuid>, _>("cutover_id")
        .map_err(failed)?
    else {
        return Ok(PayoutAuthorityNow {
            state,
            cutover: None,
            activation,
            decided_a_payout,
        });
    };
    let source: String = row.try_get("source").map_err(failed)?;
    let source = serde_json::from_str::<Vec<KeptStop>>(&source)
        .map_err(|_| unreadable("source"))?
        .into_iter()
        .map(KeptStop::frozen)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PayoutAuthorityNow {
        state,
        activation,
        decided_a_payout,
        cutover: Some(Cutover {
            id,
            source,
            source_digest: row.try_get("source_digest").map_err(failed)?,
            environment: row.try_get("environment").map_err(failed)?,
            paused_at: row.try_get("paused_at").map_err(failed)?,
            paused_by: row.try_get("paused_by").map_err(failed)?,
            held_by: row.try_get("held_by").map_err(failed)?,
        }),
    })
}

async fn stops_in_force(connection: &mut PgConnection) -> Result<Vec<FrozenStop>, StoreFailed> {
    sqlx::query(
        "SELECT stop_id, cause, merchant_id, \
           to_char(stopped_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS stopped_at, \
           stopped_by, reason_code, reason, reference \
         FROM payout_stop WHERE lifted_at IS NULL ORDER BY stop_id",
    )
    .fetch_all(connection)
    .await
    .map_err(failed)?
    .iter()
    .map(|row| {
        KeptStop {
            stop_id: row.try_get("stop_id").map_err(failed)?,
            cause: row.try_get("cause").map_err(failed)?,
            merchant_id: row.try_get("merchant_id").map_err(failed)?,
            stopped_at: row.try_get("stopped_at").map_err(failed)?,
            stopped_by: row.try_get("stopped_by").map_err(failed)?,
            reason_code: row.try_get("reason_code").map_err(failed)?,
            reason: row.try_get("reason").map_err(failed)?,
            reference: row.try_get("reference").map_err(failed)?,
        }
        .frozen()
    })
    .collect()
}

impl PayoutAuthority for PgStore {
    async fn authority(&self) -> Result<PayoutAuthorityNow, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let now = authority_now(&mut connection).await?;
        self.unpaid.report_authority(now.state);
        Ok(now)
    }

    async fn adopt(&self, control: &FirstControl) -> Result<Adopted, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        state_held(&mut transaction, Held::Alone).await?;
        if !awaits_its_first_control(&mut transaction).await? {
            return Ok(Adopted::NotAwaited);
        }
        let cutover_id = uuid::Uuid::now_v7();
        let activation = Activation {
            activation_key: format!("payment-first-control-{cutover_id}"),
            cutover_id,
            source_digest: digest_of_the_stops(&[]),
            environment: ENVIRONMENT_OF_A_FIRST_CONTROL.to_owned(),
            incarnation: control.incarnation.clone(),
            activation_revision: control.revision,
            run_id: RUN_OF_NO_HANDOVER,
            evidence_max_age_seconds: control.evidence_max_age_seconds,
            activated_at: sqlx::query_scalar(INSTANT_OF_THE_TRANSACTION)
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?,
        };
        let kept = serde_json::to_string(&KeptActivation::of(&activation))
            .map_err(|_| unreadable("activation"))?;
        sqlx::query(
            "UPDATE payout_authority SET state = 'MONEY', cutover_id = $1, source = '[]', \
               source_digest = $2, environment = $3, paused_at = now(), paused_by = $4, \
               pause_reason_code = 'OTHER', pause_reason = $5, activation = $6::jsonb, \
               finalized_at = now(), finalized_by = $4",
        )
        .bind(cutover_id)
        .bind(&activation.source_digest)
        .bind(&activation.environment)
        .bind(ADOPTED_BY)
        .bind(REASON_OF_A_FIRST_CONTROL)
        .bind(&kept)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
             VALUES ($1, 'INCARNATION_ADOPTED', $2, jsonb_build_object( \
               'from', NULL::text, 'to', $3::text, 'reason', $4::text, 'activation', $5::jsonb))",
        )
        .bind(cutover_id)
        .bind(ADOPTED_BY)
        .bind(&activation.incarnation)
        .bind(REASON_OF_A_FIRST_CONTROL)
        .bind(&kept)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        self.unpaid.report_authority(PayoutAuthorityState::Money);
        Ok(Adopted::Now(activation))
    }

    async fn permit(
        &self,
        effect: PayoutEffect,
        payment_id: i64,
        request_id: &str,
        under: PayoutAuthorityState,
    ) -> Result<Option<i64>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let now = state_held(&mut transaction, Held::Shared).await?;
        if now == PayoutAuthorityState::Cutover || now != under {
            return Ok(None);
        }
        let permit: i64 = sqlx::query_scalar(
            "INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor) \
             VALUES ($1, $2, $3, $4) RETURNING permit_id",
        )
        .bind(effect.as_str())
        .bind(payment_id)
        .bind(request_id)
        .bind(&self.executor)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(permit))
    }

    fn every_payout_stopped_by_money(&self, stopped: bool) {
        self.payouts_stopped.set(i64::from(stopped));
    }

    async fn blocks_read(&self, control: &MoneyControl) -> Result<(), StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let newer = sqlx::query(
            "UPDATE payout_control_read SET incarnation = $1, revision = $2, read_at = now() \
             WHERE incarnation IS DISTINCT FROM $1 OR revision <= $2",
        )
        .bind(&control.incarnation)
        .bind(control.revision)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?
        .rows_affected()
            == 1;
        if !newer {
            return Ok(());
        }
        let of_merchants: Vec<(&ControlBlock, i64)> = control
            .blocks
            .iter()
            .filter_map(|block| {
                let number = block.merchant_id.as_deref()?.parse::<i64>().ok()?;
                Some((block, number))
            })
            .collect();
        let ids: Vec<i64> = of_merchants
            .iter()
            .map(|(block, _)| block.block_id)
            .collect();
        sqlx::query("DELETE FROM payout_block_read")
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        sqlx::query(
            "INSERT INTO payout_block_read (block_id, merchant_number, cause, opened_at) \
             SELECT read.block_id, read.merchant_number, read.cause, read.opened_at::timestamptz \
             FROM unnest($1::bigint[], $2::bigint[], $3::text[], $4::text[]) \
                  AS read (block_id, merchant_number, cause, opened_at)",
        )
        .bind(&ids)
        .bind(
            of_merchants
                .iter()
                .map(|(_, number)| *number)
                .collect::<Vec<_>>(),
        )
        .bind(
            of_merchants
                .iter()
                .map(|(block, _)| block.cause.as_str())
                .collect::<Vec<_>>(),
        )
        .bind(
            of_merchants
                .iter()
                .map(|(block, _)| block.opened_at.as_str())
                .collect::<Vec<_>>(),
        )
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn returned(&self, permit: i64) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payout_effect_permit open SET closed_at = now(), \
                   closed_as = CASE WHEN open.permit_id = $1 THEN 'RETURNED' ELSE 'ANSWERED_LATER' END \
                 FROM payout_effect_permit answered \
                 WHERE answered.permit_id = $1 AND open.closed_at IS NULL \
                   AND open.effect = answered.effect AND open.request_id = answered.request_id \
                   AND open.permit_id <= answered.permit_id",
            )
            .bind(permit),
        )
        .await?;
        Ok(())
    }

    async fn permits_answered(
        &self,
        effect: PayoutEffect,
        request_id: &str,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payout_effect_permit SET closed_at = now(), closed_as = 'ANSWERED_LATER' \
                 WHERE effect = $1 AND request_id = $2 AND closed_at IS NULL",
            )
            .bind(effect.as_str())
            .bind(request_id),
        )
        .await?;
        Ok(())
    }

    async fn open_permits(&self) -> Result<Vec<OpenPermit>, StoreFailed> {
        self.rows(sqlx::query(
            "SELECT permit_id, effect, payment_id, request_id, executor, opened_at \
             FROM payout_effect_permit WHERE closed_at IS NULL ORDER BY permit_id",
        ))
        .await?
        .iter()
        .map(|row| {
            let effect: String = row.try_get("effect").map_err(failed)?;
            Ok(OpenPermit {
                id: row.try_get("permit_id").map_err(failed)?,
                effect: PayoutEffect::parse(&effect).ok_or_else(|| unreadable("effect"))?,
                payment_id: row.try_get("payment_id").map_err(failed)?,
                request_id: row.try_get("request_id").map_err(failed)?,
                executor: row.try_get("executor").map_err(failed)?,
                opened_at: row.try_get("opened_at").map_err(failed)?,
            })
        })
        .collect()
    }

    async fn pause(&self, pause: &Pause<'_>) -> Result<Paused, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        match state_held(&mut transaction, Held::Alone).await? {
            PayoutAuthorityState::Money => return Ok(Paused::HandedOver),
            PayoutAuthorityState::Cutover => {
                let Some(cutover) = authority_now(&mut transaction).await?.cutover else {
                    return Err(unreadable("cutover_id"));
                };
                if cutover.paused_by != pause.by.staff {
                    changed(&mut transaction, cutover.id, "RESUMED", pause.by, "{}").await?;
                    transaction.commit().await.map_err(failed)?;
                }
                return Ok(Paused::Before(cutover));
            }
            PayoutAuthorityState::Legacy => {}
        }
        let source = stops_in_force(&mut transaction).await?;
        let digest = digest_of_the_stops(&source);
        let kept = serde_json::to_string(&source.iter().map(KeptStop::of).collect::<Vec<_>>())
            .map_err(|_| unreadable("source"))?;
        sqlx::query(
            "UPDATE payout_authority SET state = 'CUTOVER', cutover_id = $1, source = $2::jsonb, \
               source_digest = $3, environment = $4, paused_at = now(), paused_by = $5, \
               pause_reason_code = $6, pause_reason = $7, pause_reference = $8, evidence = $9::jsonb",
        )
        .bind(pause.cutover_id)
        .bind(&kept)
        .bind(&digest)
        .bind(pause.environment)
        .bind(&pause.by.staff)
        .bind(pause.by.code.as_str())
        .bind(&pause.by.note)
        .bind(&pause.by.reference)
        .bind(pause.evidence)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
             VALUES ($1, 'PAUSED', $2, jsonb_build_object('sourceDigest', $3, 'stops', $4::jsonb, \
               'environment', $5, 'reasonCode', $6, 'reason', $7, 'reference', $8, 'evidence', $9::jsonb))",
        )
        .bind(pause.cutover_id)
        .bind(&pause.by.staff)
        .bind(&digest)
        .bind(&kept)
        .bind(pause.environment)
        .bind(pause.by.code.as_str())
        .bind(&pause.by.note)
        .bind(&pause.by.reference)
        .bind(pause.evidence)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(cutover) = authority_now(&mut transaction).await?.cutover else {
            return Err(unreadable("cutover_id"));
        };
        transaction.commit().await.map_err(failed)?;
        Ok(Paused::Now(cutover))
    }

    async fn hold_the_handover(
        &self,
        held: bool,
        by: &Reason,
    ) -> Result<Option<Cutover>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        if state_held(&mut transaction, Held::Alone).await? != PayoutAuthorityState::Cutover {
            return Ok(None);
        }
        let done = sqlx::query(if held {
            "UPDATE payout_authority SET held_at = now(), held_by = $1, hold_reason = $2 \
             WHERE held_at IS NULL"
        } else {
            "UPDATE payout_authority SET held_at = NULL, held_by = NULL, hold_reason = NULL \
             WHERE held_at IS NOT NULL AND $1::text IS NOT NULL AND $2::text IS NOT NULL"
        })
        .bind(&by.staff)
        .bind(&by.note)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(cutover) = authority_now(&mut transaction).await?.cutover else {
            return Err(unreadable("cutover_id"));
        };
        if done.rows_affected() > 0 {
            let change = if held { "HELD" } else { "HOLD_RELEASED" };
            changed(&mut transaction, cutover.id, change, by, "{}").await?;
            transaction.commit().await.map_err(failed)?;
        }
        Ok(Some(cutover))
    }

    async fn close_permit(
        &self,
        permit: i64,
        closed: PermitClosed<'_>,
    ) -> Result<bool, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let state = state_held(&mut transaction, Held::Shared).await?;
        let closed_as = match closed {
            PermitClosed::HeldByTheReceiver => "HELD_BY_THE_RECEIVER",
            PermitClosed::RetiredByStaff(_) => "RETIRED_BY_STAFF",
        };
        let kept: Option<String> = sqlx::query_scalar(
            "UPDATE payout_effect_permit SET closed_at = now(), closed_as = $2 \
             WHERE permit_id = $1 AND closed_at IS NULL \
             RETURNING jsonb_build_object('permitId', permit_id, 'effect', effect, 'paymentId', payment_id, \
               'requestId', request_id, 'executor', executor, 'openedAt', opened_at)::text",
        )
        .bind(permit)
        .bind(closed_as)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(kept) = kept else {
            return Ok(false);
        };
        if let PermitClosed::RetiredByStaff(by) = closed {
            let cutover = authority_now(&mut transaction).await?.cutover;
            let (PayoutAuthorityState::Cutover, Some(cutover)) = (state, cutover) else {
                return Ok(false);
            };
            changed(&mut transaction, cutover.id, "PERMITS_RETIRED", by, &kept).await?;
        }
        transaction.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn keep_receipt(
        &self,
        cutover_id: uuid::Uuid,
        receipt: &ControlReceipt,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payout_handover_receipt (cutover_id, command_key, block_id, outcome, scope, \
                   merchant_id, cause, incarnation, revision) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                 ON CONFLICT (cutover_id, command_key) DO UPDATE SET block_id = EXCLUDED.block_id, \
                   outcome = EXCLUDED.outcome, scope = EXCLUDED.scope, merchant_id = EXCLUDED.merchant_id, \
                   cause = EXCLUDED.cause, incarnation = EXCLUDED.incarnation, revision = EXCLUDED.revision, \
                   kept_at = now()",
            )
            .bind(cutover_id)
            .bind(&receipt.command_key)
            .bind(receipt.block_id)
            .bind(&receipt.outcome)
            .bind(&receipt.scope)
            .bind(&receipt.merchant_id)
            .bind(&receipt.cause)
            .bind(&receipt.incarnation)
            .bind(receipt.revision),
        )
        .await?;
        Ok(())
    }

    async fn note_refused(
        &self,
        cutover_id: uuid::Uuid,
        by: &Reason,
        refusal: &str,
    ) -> Result<(), StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let detail = serde_json::json!({ "refusal": refusal }).to_string();
        changed(
            &mut connection,
            cutover_id,
            "ACTIVATION_REFUSED",
            by,
            &detail,
        )
        .await
    }

    async fn finalize(
        &self,
        cutover_id: uuid::Uuid,
        activation: &Activation,
        receipts: &[ControlReceipt],
        by: &Reason,
    ) -> Result<Finalized, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let state = state_held(&mut transaction, Held::Alone).await?;
        let now = authority_now(&mut transaction).await?;
        let Some(cutover) = now.cutover.filter(|cutover| cutover.id == cutover_id) else {
            return Ok(Finalized::NotThisHandover);
        };
        match (state, now.activation) {
            (PayoutAuthorityState::Money, Some(kept)) => return Ok(Finalized::Before(kept)),
            (PayoutAuthorityState::Cutover, None) => {}
            _ => return Ok(Finalized::NotThisHandover),
        }
        if cutover.held_by.is_some() {
            return Ok(Finalized::Held);
        }
        let kept = serde_json::to_string(&KeptActivation::of(activation))
            .map_err(|_| unreadable("activation"))?;
        let receipts = serde_json::to_string(
            &receipts
                .iter()
                .map(|receipt| KeptReceipt {
                    command_key: &receipt.command_key,
                    block_id: receipt.block_id,
                    outcome: &receipt.outcome,
                    scope: &receipt.scope,
                    merchant_id: receipt.merchant_id.as_deref(),
                    cause: &receipt.cause,
                    incarnation: &receipt.incarnation,
                    revision: receipt.revision,
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|_| unreadable("receipts"))?;
        sqlx::query(
            "UPDATE payout_authority SET state = 'MONEY', activation = $1::jsonb, \
               finalized_at = now(), finalized_by = $2",
        )
        .bind(&kept)
        .bind(&by.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let detail = format!(
            "{{\"activation\":{kept},\"sourceDigest\":{},\"receipts\":{receipts}}}",
            serde_json::Value::String(cutover.source_digest.clone())
        );
        changed(&mut transaction, cutover_id, "FINALIZED", by, &detail).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Finalized::Now)
    }
}
