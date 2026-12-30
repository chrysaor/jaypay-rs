mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;

const PREVIEW: &str = "/payment/old-payouts/preview";
const SENT: i64 = 970;

async fn read(service: &Payment, query: &str) -> (StatusCode, Value) {
    service
        .send(
            service.by_staff(
                service
                    .client()
                    .get(format!("{}{PREVIEW}{query}", service.service)),
            ),
        )
        .await
}

async fn started_the_old_way(service: &Payment, merchant: &str, attempts: &[&str]) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    sqlx::query(
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
           payout_fee = fee, payout_quote = 1, payout_posted_at = now() WHERE payment_id = $1",
    )
    .bind(payment)
    .execute(service.database.pool())
    .await
    .unwrap();
    for (number, attempt) in attempts.iter().enumerate() {
        let (status, silent) = match attempt.strip_suffix(" and the bank never answered") {
            Some(status) => (status, true),
            None => (*attempt, false),
        };
        sqlx::query(
            "WITH sent AS ( \
               INSERT INTO payout (amount, merchant_id, requested_at, request_id, bank_account_number, \
                 bank_name, payout_status, closed_without_the_bank) \
               VALUES ($1, $2, now(), 'settlement-' || $3 || '-' || $4, '100-1', 'jaybank', $5, $6) \
               RETURNING payout_id) \
             INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $3, $4 FROM sent",
        )
        .bind(SENT)
        .bind(merchant.parse::<i64>().unwrap())
        .bind(payment)
        .bind(i32::try_from(number).unwrap() + 1)
        .bind(status)
        .bind(silent)
        .execute(service.database.pool())
        .await
        .unwrap();
    }
    payment
}

fn of(payments: i64) -> Value {
    json!({ "payments": payments, "amount": payments * SENT })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_judges_every_payout_of_the_old_sender_by_all_its_attempts_merchant_by_merchant()
 {
    let service = Payment::start().await;
    let ready = service.merchant().await;
    let stopped = service.merchant().await;
    let without = service.merchant().await;
    started_the_old_way(&service, &ready, &["NOT_SENT", "REFUSED"]).await;
    started_the_old_way(&service, &ready, &["CLOSED_AS_NOT_PAID"]).await;
    started_the_old_way(&service, &ready, &[]).await;
    started_the_old_way(&service, &ready, &["REFUSED", "PAID"]).await;
    started_the_old_way(&service, &stopped, &["PAID", "UNCONFIRMED"]).await;
    started_the_old_way(&service, &stopped, &["PAID", "CLOSED_BUT_PAID"]).await;
    started_the_old_way(
        &service,
        &stopped,
        &["CLOSED_AS_NOT_PAID and the bank never answered"],
    )
    .await;
    started_the_old_way(&service, &stopped, &["A_STATE_OF_A_LATER_VERSION"]).await;
    service.paid(&without, SENT).await;
    let for_a_batch = service.paid(&without, SENT).await;
    service.in_a_batch(for_a_batch, None).await;

    let (status, first) = read(&service, "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first["merchants"],
        json!([{
            "merchantId": ready,
            "stopsTheCutover": false,
            "payments": {
                "TO_HAND_OVER": of(2), "TO_ASK_THE_LEDGER": of(1), "ENDS_THE_OLD_WAY": of(1),
            },
        }])
    );
    assert_eq!(
        first["counts"],
        json!({ "TO_HAND_OVER": 2, "TO_ASK_THE_LEDGER": 1, "ENDS_THE_OLD_WAY": 1 })
    );
    let next = first["nextAfter"].as_str().unwrap();
    let (_, rest) = read(&service, &format!("?size=1&after={next}")).await;

    assert_eq!(
        rest["merchants"],
        json!([{
            "merchantId": stopped,
            "stopsTheCutover": true,
            "payments": { "ATTEMPT_NOT_PROVED": of(3), "MOVED_MORE_THAN_ONCE": of(1) },
        }])
    );
    assert_eq!(rest["nextAfter"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_is_not_proved_is_counted_also_when_its_payment_is_no_longer_paid() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let refunded = started_the_old_way(&service, &merchant, &["NEEDS_REVIEW"]).await;
    let settled = started_the_old_way(&service, &merchant, &["PAID"]).await;
    sqlx::query(
        "UPDATE payment SET payment_status = CASE payment_id WHEN $1 THEN 'REFUNDED' ELSE 'SETTLED' END, \
           settled_at = CASE payment_id WHEN $2 THEN now() END WHERE payment_id IN ($1, $2)",
    )
    .bind(refunded)
    .bind(settled)
    .execute(service.database.pool())
    .await
    .unwrap();

    let (status, read) = read(&service, "").await;

    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["merchants"],
        json!([{
            "merchantId": merchant,
            "stopsTheCutover": true,
            "payments": { "ATTEMPT_NOT_PROVED": of(1) },
        }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_staff_read_the_preview() {
    let service = Payment::start().await;

    let (status, refused) = service
        .send(
            service
                .client()
                .get(format!("{}{PREVIEW}", service.service)),
        )
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "OLD_PAYOUT_PREVIEW_ONLY_FOR_STAFF");
}
