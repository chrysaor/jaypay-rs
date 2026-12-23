use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};

use super::{PgStore, failed, unreadable};
use crate::{
    application::{Adopted, PayoutAuthority, StoreFailed},
    domain::{
        Activation, ControlBlock, Cutover, FirstControl, FrozenStop, MoneyControl, OpenPermit,
        PayoutAuthorityNow, PayoutAuthorityState, PayoutEffect, StopCause, digest_of_no_stops,
    },
};

#[derive(Deserialize)]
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

#[derive(Clone, Copy)]
enum Held {
    Shared,
    Alone,
}

async fn awaits_its_first_control(connection: &mut PgConnection) -> Result<bool, StoreFailed> {
    Ok(authority_now(connection).await?.awaits_its_first_control())
}

async fn state_held(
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
            source_digest: digest_of_no_stops(),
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
    ) -> Result<Option<i64>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        if state_held(&mut transaction, Held::Shared).await? != PayoutAuthorityState::Money {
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
}
