use std::time::Duration;

use outlast::outbox::{BoxError, Message, Transport};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgPool, Row, postgres::PgRow};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::{PgStore, Transaction, failed, member, order_id, unreadable};
use crate::{
    application::{
        AttemptResult, ClaimedDelivery, EndpointActed, ResendActed, StoreFailed, WebhookBacklog,
        WebhookStore,
    },
    domain::{
        MembershipId, ReasonCode, Refund, RefundStatus, Requester,
        webhook::{
            Actor, ChangeReason, DeliveryStatus, EndpointChange, EndpointChangeRecord,
            EndpointStatus, StatementLine, StatementLineKind, WebhookDelivery, WebhookEndpoint,
            WebhookEventType, event_of,
        },
    },
};

const LONGEST_ERROR: usize = 500;
const FAILED_RECENTLY: &str = "24 hours";

macro_rules! endpoint_columns {
    () => {
        "endpoint_id, merchant_id, url, endpoint_status, created_at, disabled_at, \
         CASE WHEN previous_signing_secret_until > now() THEN previous_signing_secret_until END \
         AS previous_signing_secret_until"
    };
}

macro_rules! delivery_columns {
    () => {
        "d.delivery_id, d.event_id::text AS event_id, ev.event_type, ev.refund_id, d.endpoint_id, \
         d.merchant_id, e.url, d.delivery_status, d.attempts, d.last_status_code, d.last_error, \
         d.last_tried_at, CASE WHEN d.delivery_status = 'PENDING' THEN d.next_attempt_at END \
         AS next_attempt_at, d.delivered_at, d.failed_at, d.created_at"
    };
}

macro_rules! from_deliveries {
    () => {
        " FROM webhook_delivery d JOIN webhook_endpoint e ON e.endpoint_id = d.endpoint_id \
         JOIN webhook_event ev ON ev.event_id = d.event_id"
    };
}

pub fn merchant_webhook_key(merchant: &MembershipId) -> String {
    format!("merchant-webhook:{}", merchant.as_str())
}

pub(super) async fn publish_refund_event(
    transaction: &mut Transaction<'_>,
    before: Option<RefundStatus>,
    refund: &Refund,
) -> Result<(), StoreFailed> {
    let Some(kind) = event_of(before, refund) else {
        return Ok(());
    };
    let row = sqlx::query(
        "SELECT request_id, order_id, request_price, fee, refunded_amount, refunded_fee, \
         payment_status, now() AS created_at FROM payment WHERE payment_id = $1",
    )
    .bind(refund.payment_id)
    .fetch_one(&mut **transaction)
    .await
    .map_err(failed)?;
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let created_at: OffsetDateTime = row.try_get("created_at").map_err(failed)?;
    let memo = match refund.requester {
        Requester::MerchantKey(_) | Requester::Member(_) => refund.memo.as_deref(),
        Requester::Staff(_) => None,
    };
    let payload = json!({
        "merchantId": refund.merchant.number(),
        "refundId": refund.id,
        "createdAt": instant(created_at),
        "data": {
            "refund": {
                "refundId": refund.id,
                "paymentId": refund.payment_id,
                "merchantId": refund.merchant.as_str(),
                "amount": refund.split.amount,
                "feeBack": refund.split.fee_back,
                "merchantShare": refund.split.merchant_share,
                "reason": refund.reason.as_str(),
                "memo": memo,
                "requesterKind": refund.requester.kind(),
                "refundStatus": refund.status.as_str(),
                "refusalReason": refund.refusal.map(|refusal| refusal.as_str()),
                "approvalReason": refund.approval_reason.map(|reason| reason.as_str()),
                "afterPayout": refund.after_payout,
                "requestedAt": instant(refund.requested_at),
                "concludedAt": refund.concluded_at.map(instant),
            },
            "payment": {
                "paymentId": refund.payment_id,
                "requestId": text("request_id")?,
                "orderId": row.try_get::<Option<String>, _>("order_id").map_err(failed)?,
                "amount": whole("request_price")?,
                "fee": whole("fee")?,
                "refundedAmount": whole("refunded_amount")?,
                "refundedFee": whole("refunded_fee")?,
                "paymentStatus": text("payment_status")?,
            },
        },
    });
    outlast::outbox::publish(
        &mut **transaction,
        &merchant_webhook_key(&refund.merchant),
        kind.as_str(),
        &payload,
    )
    .await
    .map_err(failed)?;
    Ok(())
}

fn instant(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap_or_default()
}

pub struct WebhookFanOut {
    pool: PgPool,
}

impl WebhookFanOut {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EventBody<'a> {
    id: String,
    #[serde(rename = "type")]
    event_type: &'a str,
    created_at: &'a str,
    data: &'a Value,
}

impl Transport for WebhookFanOut {
    fn kinds(&self) -> Vec<String> {
        WebhookEventType::ALL
            .into_iter()
            .map(|kind| kind.as_str().to_owned())
            .collect()
    }

    async fn send(&self, message: &Message) -> Result<(), BoxError> {
        let merchant = message.payload["merchantId"]
            .as_i64()
            .ok_or("the event names no merchant")?;
        let refund_id = message.payload["refundId"]
            .as_i64()
            .ok_or("the event names no refund")?;
        let created_at = message.payload["createdAt"]
            .as_str()
            .ok_or("the event has no time")?;
        let body = serde_json::to_string(&EventBody {
            id: message.id.to_string(),
            event_type: &message.kind,
            created_at,
            data: &message.payload["data"],
        })?;
        let mut transaction = self.pool.begin().await?;
        let added = sqlx::query(
            "INSERT INTO webhook_event (event_id, merchant_id, event_type, refund_id, body, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6::timestamptz) ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(message.id)
        .bind(merchant)
        .bind(&message.kind)
        .bind(refund_id)
        .bind(&body)
        .bind(created_at)
        .execute(&mut *transaction)
        .await?;
        if added.rows_affected() > 0 {
            sqlx::query(
                "INSERT INTO webhook_delivery (event_id, endpoint_id, merchant_id, delivery_status) \
                 SELECT $1, endpoint_id, merchant_id, 'PENDING' FROM webhook_endpoint \
                 WHERE merchant_id = $2 AND endpoint_status = 'ENABLED' \
                 ON CONFLICT (event_id, endpoint_id) DO NOTHING",
            )
            .bind(message.id)
            .bind(merchant)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(())
    }
}

fn endpoint(row: &PgRow) -> Result<WebhookEndpoint, StoreFailed> {
    let status: String = row.try_get("endpoint_status").map_err(failed)?;
    Ok(WebhookEndpoint {
        id: row.try_get("endpoint_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        url: row.try_get("url").map_err(failed)?,
        status: EndpointStatus::parse(&status).ok_or_else(|| unreadable("endpoint_status"))?,
        created_at: row.try_get("created_at").map_err(failed)?,
        disabled_at: row.try_get("disabled_at").map_err(failed)?,
        previous_signing_secret_until: row
            .try_get("previous_signing_secret_until")
            .map_err(failed)?,
    })
}

fn actor(row: &PgRow) -> Result<Actor, StoreFailed> {
    let changed_by: String = row.try_get("changed_by").map_err(failed)?;
    let named = |column: &str| {
        row.try_get::<Option<String>, _>(column)
            .map_err(failed)?
            .ok_or_else(|| unreadable(column))
    };
    match changed_by.as_str() {
        "STAFF" => Ok(Actor::Staff(named("staff")?)),
        "MEMBER" => Ok(Actor::Member(named("member")?)),
        _ => Err(unreadable("changed_by")),
    }
}

fn change_reason(row: &PgRow) -> Result<ChangeReason, StoreFailed> {
    let code: String = row.try_get("reason_code").map_err(failed)?;
    Ok(ChangeReason {
        code: ReasonCode::parse(&code).ok_or_else(|| unreadable("reason_code"))?,
        note: row.try_get("reason").map_err(failed)?,
        reference: row.try_get("reference").map_err(failed)?,
        actor: actor(row)?,
    })
}

fn endpoint_change(row: &PgRow) -> Result<EndpointChangeRecord, StoreFailed> {
    let change: String = row.try_get("change").map_err(failed)?;
    Ok(EndpointChangeRecord {
        id: row.try_get("change_id").map_err(failed)?,
        endpoint_id: row.try_get("endpoint_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        change: EndpointChange::parse(&change).ok_or_else(|| unreadable("change"))?,
        url: row.try_get("url").map_err(failed)?,
        reason: change_reason(row)?,
        changed_at: row.try_get("changed_at").map_err(failed)?,
    })
}

fn delivery(row: &PgRow) -> Result<WebhookDelivery, StoreFailed> {
    let status: String = row.try_get("delivery_status").map_err(failed)?;
    Ok(WebhookDelivery {
        id: row.try_get("delivery_id").map_err(failed)?,
        event_id: row.try_get("event_id").map_err(failed)?,
        event_type: row.try_get("event_type").map_err(failed)?,
        refund_id: row.try_get("refund_id").map_err(failed)?,
        endpoint_id: row.try_get("endpoint_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        url: row.try_get("url").map_err(failed)?,
        status: DeliveryStatus::parse(&status).ok_or_else(|| unreadable("delivery_status"))?,
        attempts: row.try_get("attempts").map_err(failed)?,
        last_status_code: row.try_get("last_status_code").map_err(failed)?,
        last_error: row.try_get("last_error").map_err(failed)?,
        last_tried_at: row.try_get("last_tried_at").map_err(failed)?,
        next_attempt_at: row.try_get("next_attempt_at").map_err(failed)?,
        delivered_at: row.try_get("delivered_at").map_err(failed)?,
        failed_at: row.try_get("failed_at").map_err(failed)?,
        created_at: row.try_get("created_at").map_err(failed)?,
    })
}

async fn note_endpoint_change(
    transaction: &mut Transaction<'_>,
    endpoint: &WebhookEndpoint,
    change: EndpointChange,
    reason: &ChangeReason,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO webhook_endpoint_change \
         (endpoint_id, merchant_id, change, url, changed_by, staff, member, reason_code, reason, reference) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(endpoint.id)
    .bind(endpoint.merchant.number())
    .bind(change.as_str())
    .bind(&endpoint.url)
    .bind(reason.actor.changed_by())
    .bind(reason.actor.staff())
    .bind(reason.actor.member())
    .bind(reason.code.as_str())
    .bind(&reason.note)
    .bind(&reason.reference)
    .execute(&mut **transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

async fn locked_endpoint(
    transaction: &mut Transaction<'_>,
    merchant: &MembershipId,
    id: i64,
) -> Result<Option<WebhookEndpoint>, StoreFailed> {
    sqlx::query(concat!(
        "SELECT ",
        endpoint_columns!(),
        " FROM webhook_endpoint WHERE endpoint_id = $1 AND merchant_id = $2 FOR UPDATE"
    ))
    .bind(id)
    .bind(merchant.number())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(failed)?
    .as_ref()
    .map(endpoint)
    .transpose()
}

fn short(error: &str) -> String {
    error.chars().take(LONGEST_ERROR).collect()
}

const EXHAUSTED_PER_CLAIM: i64 = 100;

fn seconds(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

impl WebhookStore for PgStore {
    async fn add_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        url: &str,
        sealed_signing_secret: &str,
        most: i64,
        reason: &ChangeReason,
    ) -> Result<Option<WebhookEndpoint>, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('webhook_endpoint:' || $1, 0))")
            .bind(merchant.as_str())
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        let enabled: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM webhook_endpoint WHERE merchant_id = $1 AND endpoint_status = 'ENABLED'",
        )
        .bind(merchant.number())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        if enabled >= most {
            return Ok(None);
        }
        let added = sqlx::query(concat!(
            "INSERT INTO webhook_endpoint (merchant_id, url, endpoint_status, sealed_signing_secret) \
             VALUES ($1, $2, 'ENABLED', $3) RETURNING ",
            endpoint_columns!()
        ))
        .bind(merchant.number())
        .bind(url)
        .bind(sealed_signing_secret)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let added = endpoint(&added)?;
        note_endpoint_change(&mut transaction, &added, EndpointChange::Created, reason).await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(added))
    }

    async fn webhook_endpoints(
        &self,
        merchant: &MembershipId,
    ) -> Result<Vec<WebhookEndpoint>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                endpoint_columns!(),
                " FROM webhook_endpoint WHERE merchant_id = $1 ORDER BY endpoint_id"
            ))
            .bind(merchant.number()),
        )
        .await?
        .iter()
        .map(endpoint)
        .collect()
    }

    async fn disable_webhook_endpoint(
        &self,
        merchant: &MembershipId,
        id: i64,
        reason: &ChangeReason,
    ) -> Result<EndpointActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = locked_endpoint(&mut transaction, merchant, id).await? else {
            return Ok(EndpointActed::NotFound);
        };
        if held.status != EndpointStatus::Enabled {
            return Ok(EndpointActed::NotEnabled);
        }
        let disabled = sqlx::query(concat!(
            "UPDATE webhook_endpoint SET endpoint_status = 'DISABLED', disabled_at = now(), \
             sealed_previous_signing_secret = NULL, previous_signing_secret_until = NULL \
             WHERE endpoint_id = $1 RETURNING ",
            endpoint_columns!()
        ))
        .bind(id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let disabled = endpoint(&disabled)?;
        sqlx::query(
            "UPDATE webhook_delivery SET delivery_status = 'FAILED', failed_at = now(), \
             lease_token = NULL, lease_until = NULL, \
             last_error = 'The endpoint was disabled before this delivery succeeded' \
             WHERE endpoint_id = $1 AND delivery_status = 'PENDING'",
        )
        .bind(id)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        note_endpoint_change(
            &mut transaction,
            &disabled,
            EndpointChange::Disabled,
            reason,
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(EndpointActed::Acted(disabled))
    }

    async fn rotate_signing_secret(
        &self,
        merchant: &MembershipId,
        id: i64,
        sealed_signing_secret: &str,
        previous_lasts: Duration,
        reason: &ChangeReason,
    ) -> Result<EndpointActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let Some(held) = locked_endpoint(&mut transaction, merchant, id).await? else {
            return Ok(EndpointActed::NotFound);
        };
        if held.status != EndpointStatus::Enabled {
            return Ok(EndpointActed::NotEnabled);
        }
        let rotated = sqlx::query(concat!(
            "UPDATE webhook_endpoint SET sealed_previous_signing_secret = sealed_signing_secret, \
             previous_signing_secret_until = now() + make_interval(secs => $3), \
             sealed_signing_secret = $2 WHERE endpoint_id = $1 RETURNING ",
            endpoint_columns!()
        ))
        .bind(id)
        .bind(sealed_signing_secret)
        .bind(seconds(previous_lasts))
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let rotated = endpoint(&rotated)?;
        note_endpoint_change(
            &mut transaction,
            &rotated,
            EndpointChange::SigningSecretRotated,
            reason,
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(EndpointActed::Acted(rotated))
    }

    async fn webhook_endpoint_changes(
        &self,
        merchant: &MembershipId,
        id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<EndpointChangeRecord>>, StoreFailed> {
        let known = self
            .row(
                sqlx::query(
                    "SELECT endpoint_id FROM webhook_endpoint WHERE endpoint_id = $1 AND merchant_id = $2",
                )
                .bind(id)
                .bind(merchant.number()),
            )
            .await?;
        if known.is_none() {
            return Ok(None);
        }
        self.rows(
            sqlx::query(
                "SELECT change_id, endpoint_id, merchant_id, change, url, changed_by, staff, member, \
                 reason_code, reason, reference, changed_at FROM webhook_endpoint_change \
                 WHERE endpoint_id = $1 AND ($2::bigint IS NULL OR change_id < $2) \
                 ORDER BY change_id DESC LIMIT $3",
            )
            .bind(id)
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(endpoint_change)
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
    }

    async fn webhook_deliveries(
        &self,
        merchant: Option<&MembershipId>,
        status: Option<DeliveryStatus>,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<WebhookDelivery>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                delivery_columns!(),
                from_deliveries!(),
                " WHERE ($1::bigint IS NULL OR d.merchant_id = $1) \
                 AND ($2::text IS NULL OR d.delivery_status = $2) \
                 AND ($3::bigint IS NULL OR d.delivery_id < $3) \
                 ORDER BY d.delivery_id DESC LIMIT $4"
            ))
            .bind(merchant.map(MembershipId::number))
            .bind(status.map(DeliveryStatus::as_str))
            .bind(before)
            .bind(limit),
        )
        .await?
        .iter()
        .map(delivery)
        .collect()
    }

    async fn resend_webhook_delivery(
        &self,
        merchant: Option<&MembershipId>,
        id: i64,
        reason: &ChangeReason,
    ) -> Result<ResendActed, StoreFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let held = sqlx::query(
            "SELECT d.delivery_status, d.attempts, e.endpoint_status FROM webhook_delivery d \
             JOIN webhook_endpoint e ON e.endpoint_id = d.endpoint_id \
             WHERE d.delivery_id = $1 AND ($2::bigint IS NULL OR d.merchant_id = $2) \
             FOR UPDATE OF d",
        )
        .bind(id)
        .bind(merchant.map(MembershipId::number))
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(held) = held else {
            return Ok(ResendActed::NotFound);
        };
        let status_before: String = held.try_get("delivery_status").map_err(failed)?;
        let attempts_before: i32 = held.try_get("attempts").map_err(failed)?;
        let endpoint_status: String = held.try_get("endpoint_status").map_err(failed)?;
        if status_before == DeliveryStatus::Pending.as_str() {
            return Ok(ResendActed::StillPending);
        }
        if endpoint_status != EndpointStatus::Enabled.as_str() {
            return Ok(ResendActed::EndpointDisabled);
        }
        sqlx::query(
            "UPDATE webhook_delivery SET delivery_status = 'PENDING', attempts = 0, \
             next_attempt_at = now(), delivered_at = NULL, failed_at = NULL, \
             lease_token = NULL, lease_until = NULL WHERE delivery_id = $1",
        )
        .bind(id)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO webhook_delivery_action \
             (delivery_id, action, attempts_before, status_before, changed_by, staff, member, \
              reason_code, reason, reference) \
             VALUES ($1, 'RESENT', $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(id)
        .bind(attempts_before)
        .bind(&status_before)
        .bind(reason.actor.changed_by())
        .bind(reason.actor.staff())
        .bind(reason.actor.member())
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        let resent = sqlx::query(concat!(
            "SELECT ",
            delivery_columns!(),
            from_deliveries!(),
            " WHERE d.delivery_id = $1"
        ))
        .bind(id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        let resent = delivery(&resent)?;
        transaction.commit().await.map_err(failed)?;
        Ok(ResendActed::Resent(Box::new(resent)))
    }

    async fn claim_webhook_deliveries(
        &self,
        limit: i64,
        lease: Duration,
        attempts: i32,
    ) -> Result<Vec<ClaimedDelivery>, StoreFailed> {
        let pool = self.database.pool();
        sqlx::query(
            "WITH exhausted AS MATERIALIZED ( \
                 SELECT delivery_id FROM webhook_delivery \
                 WHERE delivery_status = 'PENDING' AND attempts >= $1 AND lease_until < now() \
                 ORDER BY lease_until, delivery_id LIMIT $2 \
                 FOR NO KEY UPDATE SKIP LOCKED \
             ) \
             UPDATE webhook_delivery d SET delivery_status = 'FAILED', failed_at = now(), \
             lease_token = NULL, lease_until = NULL, \
             last_error = 'The last attempt ended without a recorded answer' \
             FROM exhausted x WHERE d.delivery_id = x.delivery_id",
        )
        .bind(attempts)
        .bind(EXHAUSTED_PER_CLAIM)
        .execute(pool)
        .await
        .map_err(failed)?;
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let heads: Vec<i64> = sqlx::query_scalar(
            "WITH head AS ( \
                 SELECT DISTINCT ON (d.endpoint_id) d.endpoint_id, d.delivery_id, d.next_attempt_at \
                 FROM webhook_delivery d \
                 WHERE d.delivery_status = 'PENDING' AND d.next_attempt_at <= now() \
                   AND d.attempts < $2 \
                   AND (d.lease_until IS NULL OR d.lease_until < now()) \
                 ORDER BY d.endpoint_id, d.next_attempt_at, d.delivery_id \
             ) \
             SELECT h.delivery_id FROM head h \
             JOIN webhook_endpoint e ON e.endpoint_id = h.endpoint_id \
             WHERE e.endpoint_status = 'ENABLED' \
               AND NOT EXISTS (SELECT 1 FROM webhook_delivery busy \
                               WHERE busy.endpoint_id = e.endpoint_id \
                                 AND busy.delivery_status = 'PENDING' \
                                 AND busy.lease_until >= now()) \
             ORDER BY h.next_attempt_at, h.delivery_id \
             LIMIT $1 \
             FOR NO KEY UPDATE OF e SKIP LOCKED",
        )
        .bind(limit)
        .bind(attempts)
        .fetch_all(&mut *transaction)
        .await
        .map_err(failed)?;
        let lease_token = Uuid::new_v4();
        let claimed: Vec<i64> = if heads.is_empty() {
            Vec::new()
        } else {
            sqlx::query_scalar(
                "WITH locked AS MATERIALIZED ( \
                     SELECT d.delivery_id FROM webhook_delivery d \
                     WHERE d.delivery_id = ANY($1) \
                       AND d.delivery_status = 'PENDING' AND d.next_attempt_at <= now() \
                       AND d.attempts < $4 \
                       AND (d.lease_until IS NULL OR d.lease_until < now()) \
                       AND NOT EXISTS (SELECT 1 FROM webhook_delivery busy \
                                       WHERE busy.endpoint_id = d.endpoint_id \
                                         AND busy.delivery_status = 'PENDING' \
                                         AND busy.lease_until >= now()) \
                     FOR NO KEY UPDATE OF d SKIP LOCKED \
                 ) \
                 UPDATE webhook_delivery d SET lease_token = $2, \
                 lease_until = now() + make_interval(secs => $3), \
                 attempts = d.attempts + 1, last_tried_at = now() \
                 FROM locked l \
                 WHERE d.delivery_id = l.delivery_id \
                   AND d.delivery_status = 'PENDING' AND d.next_attempt_at <= now() \
                   AND d.attempts < $4 \
                   AND (d.lease_until IS NULL OR d.lease_until < now()) \
                 RETURNING d.delivery_id",
            )
            .bind(&heads)
            .bind(lease_token)
            .bind(seconds(lease))
            .bind(attempts)
            .fetch_all(&mut *transaction)
            .await
            .map_err(failed)?
        };
        transaction.commit().await.map_err(failed)?;
        if claimed.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(concat!(
            "SELECT ",
            delivery_columns!(),
            ", ev.body, e.sealed_signing_secret, \
             CASE WHEN e.previous_signing_secret_until > now() \
                  THEN e.sealed_previous_signing_secret END AS sealed_previous_signing_secret",
            from_deliveries!(),
            " WHERE d.delivery_id = ANY($1) AND d.lease_token = $2 ORDER BY d.delivery_id"
        ))
        .bind(&claimed)
        .bind(lease_token)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
        rows.iter()
            .map(|row| {
                let mut sealed_signing_secrets = vec![
                    row.try_get::<String, _>("sealed_signing_secret")
                        .map_err(failed)?,
                ];
                if let Some(previous) = row
                    .try_get::<Option<String>, _>("sealed_previous_signing_secret")
                    .map_err(failed)?
                {
                    sealed_signing_secrets.push(previous);
                }
                Ok(ClaimedDelivery {
                    delivery: delivery(row)?,
                    lease: lease_token.to_string(),
                    body: row.try_get("body").map_err(failed)?,
                    sealed_signing_secrets,
                })
            })
            .collect()
    }

    async fn record_webhook_attempt(
        &self,
        id: i64,
        lease: &str,
        result: &AttemptResult,
    ) -> Result<bool, StoreFailed> {
        let Ok(lease) = Uuid::parse_str(lease) else {
            return Ok(false);
        };
        let code = |status_code: &Option<u16>| status_code.map(i32::from);
        let query = match result {
            AttemptResult::Succeeded(status_code) => sqlx::query(
                "UPDATE webhook_delivery SET delivery_status = 'SUCCEEDED', delivered_at = now(), \
                 last_status_code = $3, last_error = NULL, lease_token = NULL, lease_until = NULL \
                 WHERE delivery_id = $1 AND lease_token = $2 AND delivery_status = 'PENDING'",
            )
            .bind(id)
            .bind(lease)
            .bind(i32::from(*status_code)),
            AttemptResult::Retried {
                status_code,
                error,
                retry_in,
            } => sqlx::query(
                "UPDATE webhook_delivery SET last_status_code = $3, last_error = $4, \
                 next_attempt_at = now() + make_interval(secs => $5), \
                 lease_token = NULL, lease_until = NULL \
                 WHERE delivery_id = $1 AND lease_token = $2 AND delivery_status = 'PENDING'",
            )
            .bind(id)
            .bind(lease)
            .bind(code(status_code))
            .bind(short(error))
            .bind(seconds(*retry_in)),
            AttemptResult::Failed { status_code, error } => sqlx::query(
                "UPDATE webhook_delivery SET delivery_status = 'FAILED', failed_at = now(), \
                 last_status_code = $3, last_error = $4, lease_token = NULL, lease_until = NULL \
                 WHERE delivery_id = $1 AND lease_token = $2 AND delivery_status = 'PENDING'",
            )
            .bind(id)
            .bind(lease)
            .bind(code(status_code))
            .bind(short(error)),
        };
        self.changed(query).await
    }

    async fn webhook_backlog(&self) -> Result<WebhookBacklog, StoreFailed> {
        let row = self
            .row(sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FILTER (WHERE delivery_status = 'FAILED' \
                                           AND failed_at > now() - interval '{FAILED_RECENTLY}') AS failed, \
                        count(*) FILTER (WHERE delivery_status = 'PENDING') AS pending, \
                        coalesce(extract(epoch FROM now() - min(created_at) \
                                 FILTER (WHERE delivery_status = 'PENDING')), 0)::bigint AS oldest, \
                        (SELECT count(*) FROM outlast_outbox) AS outbox, \
                        (SELECT coalesce(extract(epoch FROM now() - min(published_at)), 0)::bigint \
                         FROM outlast_outbox) AS outbox_oldest \
                 FROM webhook_delivery WHERE delivery_status <> 'SUCCEEDED'"
            ))))
            .await?
            .ok_or_else(|| unreadable("count"))?;
        let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
        Ok(WebhookBacklog {
            failed: whole("failed")?,
            pending: whole("pending")?,
            oldest_pending_age_seconds: whole("oldest")?,
            outbox_messages: whole("outbox")?,
            outbox_oldest_age_seconds: whole("outbox_oldest")?,
        })
    }

    async fn statement_lines(
        &self,
        merchant: &MembershipId,
        from: OffsetDateTime,
        to: OffsetDateTime,
        limit: i64,
    ) -> Result<Vec<StatementLine>, StoreFailed> {
        self.rows(
            sqlx::query(
                "SELECT kind, payment_id, refund_id, at, amount, fee, order_id FROM ( \
                     SELECT 'SALE' AS kind, payment_id, NULL::bigint AS refund_id, requested_at AS at, \
                            request_price AS amount, fee, order_id FROM payment \
                     WHERE franchise_id = $1 AND payment_status IN ('PAID', 'SETTLED') \
                       AND requested_at >= $2 AND requested_at < $3 \
                     UNION ALL \
                     SELECT 'REFUND', refund.payment_id, refund_id, concluded_at, amount, fee_back, \
                            payment.order_id \
                     FROM refund JOIN payment ON payment.payment_id = refund.payment_id \
                     WHERE merchant_id = $1 AND refund_status = 'SUCCEEDED' \
                       AND concluded_at >= $2 AND concluded_at < $3 \
                 ) lines ORDER BY at, payment_id, refund_id NULLS FIRST LIMIT $4",
            )
            .bind(merchant.number())
            .bind(from)
            .bind(to)
            .bind(limit),
        )
        .await?
        .iter()
        .map(|row| {
            let kind: String = row.try_get("kind").map_err(failed)?;
            Ok(StatementLine {
                kind: StatementLineKind::parse(&kind).ok_or_else(|| unreadable("kind"))?,
                payment_id: row.try_get("payment_id").map_err(failed)?,
                refund_id: row.try_get("refund_id").map_err(failed)?,
                at: row.try_get("at").map_err(failed)?,
                amount: row.try_get("amount").map_err(failed)?,
                fee: row.try_get("fee").map_err(failed)?,
                order_id: order_id(row)?,
            })
        })
        .collect()
    }
}
