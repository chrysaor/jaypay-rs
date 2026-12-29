use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Row};

use super::{PgStore, failed, unreadable};
use crate::{
    application::{Adopted, AdoptedAgain, Adoptions, PayoutAuthority, StoreFailed},
    domain::{
        Activation, ControlBlock, Cutover, FirstControl, FrozenStop, LeftBeforeTheHandover,
        MoneyControl, OpenPermit, Payment, PayoutAuthorityNow, PayoutAuthorityState, PayoutEffect,
        Reason, StopCause,
        adoption::{AdoptionRecord, BlockReadBefore},
        digest_of_no_stops,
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
     EXISTS (SELECT 1 FROM payout_effect_permit) \
       OR EXISTS (SELECT 1 FROM payout_authority_change) OR EXISTS (SELECT 1 FROM payout) \
       AS decided_a_payout \
     FROM payout_authority";

const LEFT_FOR_THE_RELEASE_BEFORE: &str = "\
SELECT EXISTS (SELECT 1 FROM refund_line_authority WHERE mode <> 'LEDGER') AS refund_line_not_turned, \
  EXISTS (SELECT 1 FROM payout_authority WHERE state = 'CUTOVER') AS handover_not_ended, \
  EXISTS (SELECT 1 FROM payout_authority WHERE state = 'LEGACY') \
    AND (EXISTS (SELECT 1 FROM payout_stop) OR EXISTS (SELECT 1 FROM payout_effect_permit) \
      OR EXISTS (SELECT 1 FROM payout_authority_change) OR EXISTS (SELECT 1 FROM payout)) \
    AS not_handed_over";

pub async fn left_for_the_release_before(
    pool: &PgPool,
) -> Result<Option<LeftBeforeTheHandover>, StoreFailed> {
    let (refund_line_not_turned, handover_not_ended, not_handed_over): (bool, bool, bool) =
        sqlx::query_as(LEFT_FOR_THE_RELEASE_BEFORE)
            .fetch_one(pool)
            .await
            .map_err(failed)?;
    Ok(if refund_line_not_turned {
        Some(LeftBeforeTheHandover::RefundLineNotTurned)
    } else if handover_not_ended {
        Some(LeftBeforeTheHandover::HandoverNotEnded)
    } else if not_handed_over {
        Some(LeftBeforeTheHandover::NotHandedOver)
    } else {
        None
    })
}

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

const BLOCKS_READ_BEFORE: &str = "SELECT block_id, merchant_number, cause, \
     to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS opened_at \
     FROM payout_block_read ORDER BY merchant_number, block_id";

const ADOPTION_OF: &str = "SELECT detail ->> 'from' AS adopted_from, staff, changed_at \
     FROM payout_authority_change \
     WHERE change = 'INCARNATION_ADOPTED' AND detail ->> 'to' = $1 \
     ORDER BY change_id DESC LIMIT 1";

async fn adoption_of(
    connection: &mut PgConnection,
    incarnation: &str,
) -> Result<Option<AdoptionRecord>, StoreFailed> {
    sqlx::query(ADOPTION_OF)
        .bind(incarnation)
        .fetch_optional(connection)
        .await
        .map_err(failed)?
        .map(|row| {
            Ok(AdoptionRecord {
                from: row.try_get("adopted_from").map_err(failed)?,
                staff: row.try_get("staff").map_err(failed)?,
                adopted_at: row.try_get("changed_at").map_err(failed)?,
            })
        })
        .transpose()
}

fn detail_of_an_adoption(
    from: &str,
    control: &MoneyControl,
    by: &Reason,
    read_before: &[BlockReadBefore],
) -> serde_json::Value {
    serde_json::json!({
        "from": from,
        "to": control.incarnation,
        "reasonCode": by.code.as_str(),
        "reason": by.note,
        "reference": by.reference,
        "revision": control.revision,
        "evidenceReadAt": control.evidence_read_at,
        "blocks": control.blocks.iter().map(|block| serde_json::json!({
            "blockId": block.block_id,
            "scope": block.scope,
            "merchantId": block.merchant_id,
            "cause": block.cause,
            "openedAt": block.opened_at,
            "staff": block.staff,
            "reasonCode": block.reason_code,
            "reason": block.reason,
            "reference": block.reference,
        })).collect::<Vec<_>>(),
        "blocksReadBefore": read_before.iter().map(|block| serde_json::json!({
            "blockId": block.block_id,
            "merchantId": block.merchant_number.to_string(),
            "cause": block.cause,
            "openedAt": block.opened_at,
        })).collect::<Vec<_>>(),
    })
}

impl Adoptions for PgStore {
    async fn adoption_of(&self, incarnation: &str) -> Result<Option<AdoptionRecord>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        adoption_of(&mut connection, incarnation).await
    }

    async fn adopt_again(
        &self,
        from: &str,
        control: &MoneyControl,
        by: &Reason,
    ) -> Result<AdoptedAgain, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        if state_held(&mut transaction, Held::Alone).await? != PayoutAuthorityState::Money {
            return Ok(AdoptedAgain::NothingAdopted);
        }
        let kept: Option<String> =
            sqlx::query_scalar("SELECT activation ->> 'incarnation' FROM payout_authority")
                .fetch_one(&mut *transaction)
                .await
                .map_err(failed)?;
        let Some(kept) = kept else {
            return Ok(AdoptedAgain::NothingAdopted);
        };
        if kept == control.incarnation {
            return Ok(AdoptedAgain::Before(
                adoption_of(&mut transaction, &kept).await?,
            ));
        }
        if kept != from {
            return Ok(AdoptedAgain::AnotherKept(kept));
        }
        let read_before = sqlx::query(BLOCKS_READ_BEFORE)
            .fetch_all(&mut *transaction)
            .await
            .map_err(failed)?
            .iter()
            .map(|row| {
                Ok(BlockReadBefore {
                    block_id: row.try_get("block_id").map_err(failed)?,
                    merchant_number: row.try_get("merchant_number").map_err(failed)?,
                    cause: row.try_get("cause").map_err(failed)?,
                    opened_at: row.try_get("opened_at").map_err(failed)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        let not_put_back = control.merchants_not_stopped_again(&read_before);
        if !not_put_back.is_empty() {
            return Ok(AdoptedAgain::StopsNotPutBack(not_put_back));
        }
        let cutover_id: uuid::Uuid = sqlx::query_scalar(
            "UPDATE payout_authority \
             SET activation = jsonb_set(activation, '{incarnation}', to_jsonb($1::text)) \
             RETURNING cutover_id",
        )
        .bind(&control.incarnation)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
             VALUES ($1, 'INCARNATION_ADOPTED', $2, $3::jsonb)",
        )
        .bind(cutover_id)
        .bind(&by.staff)
        .bind(detail_of_an_adoption(from, control, by, &read_before).to_string())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(AdoptedAgain::Now)
    }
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

    async fn permits_to_record(
        &self,
        payouts: &[Payment],
    ) -> Result<Option<Vec<i64>>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        if state_held(&mut transaction, Held::Shared).await? != PayoutAuthorityState::Money {
            return Ok(None);
        }
        let ids: Vec<i64> = payouts.iter().map(|payout| payout.id).collect();
        let request_ids: Vec<String> = payouts
            .iter()
            .map(Payment::payout_entry_request_id)
            .collect();
        let opened: HashMap<i64, i64> = sqlx::query_as(
            "INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor) \
             SELECT $1, payment_id, request_id, $4 FROM unnest($2::bigint[], $3::text[]) AS asked (payment_id, request_id) \
             RETURNING payment_id, permit_id",
        )
        .bind(PayoutEffect::LedgerEntry.as_str())
        .bind(&ids)
        .bind(&request_ids)
        .bind(&self.executor)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?
        .into_iter()
        .collect();
        transaction.commit().await.map_err(failed)?;
        ids.iter()
            .map(|id| opened.get(id).copied())
            .collect::<Option<_>>()
            .map(Some)
            .ok_or_else(|| unreadable("permit_id"))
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
