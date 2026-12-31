use reqwest::StatusCode;
use serde_json::{Value, json};

use super::Payment;

pub const RUN: &str = "0198f6a0-0000-7000-8000-000000000001";

pub fn asking(service: &Payment, payment: i64, staff: &str, role: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!(
            "{}/payment/old-payouts/{payment}/handover",
            service.service
        ))
        .header("x-jaypay-staff", staff)
        .header("x-jaypay-staff-roles", role)
        .header("x-jaypay-staff-groups", "finance")
}

pub async fn hand_over_in(service: &Payment, payment: i64, run: &str) -> (StatusCode, Value) {
    service
        .send_once(
            asking(service, payment, "admin-kim", "settlement-admin").json(&json!({
                "runId": run,
                "reasonCode": "SYSTEM_FAULT",
                "reason": "The old sender is replaced by the batches",
                "reference": "CUTOVER-1073",
            })),
        )
        .await
}

pub async fn hand_over(service: &Payment, payment: i64) -> (StatusCode, Value) {
    hand_over_in(service, payment, RUN).await
}

pub async fn kept(service: &Payment, payment: i64) -> Option<String> {
    sqlx::query_scalar(
        "SELECT CASE WHEN handed_over_at IS NOT NULL THEN 'HANDED_OVER' \
                     WHEN refused_as IS NOT NULL THEN refused_as ELSE 'ASKED' END \
         FROM old_payout_handover WHERE payment_id = $1",
    )
    .bind(payment)
    .fetch_optional(service.database.pool())
    .await
    .unwrap()
}

pub fn closed(service: &Payment) {
    service
        .jaypay
        .with(|ledger| ledger.old_payout_sender_closed = true);
}
