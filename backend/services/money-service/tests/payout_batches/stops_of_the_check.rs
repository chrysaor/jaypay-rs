use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use super::{
    Batches, PRICE, Paid, RequestBuilder, StatusCode, Value, json, new_member, sent,
    until_waits_for,
};

const MANY: i64 = 1_000 * PRICE;
const LONGEST_WAIT_OF_A_COMMAND: Duration = Duration::from_secs(5);
const GATE_OF_0_23_0: &str = "SELECT control.enforced_since IS NOT NULL, \
     control.deciding_run_id IS NOT NULL OR EXISTS (SELECT 1 FROM payout_block \
       WHERE closed_at IS NULL AND (scope = 'GLOBAL' OR merchant_id = $1)) \
     FROM payout_control control";
const STOP_OF_0_23_0: &str = "INSERT INTO payout_block (scope, merchant_id, cause, \
       opened_incarnation, opened_at, opened_revision, last_observed_incarnation, last_observed_revision) \
     SELECT 'MERCHANT', $1, 'STAFF', incarnation, now(), revision, incarnation, revision \
     FROM payout_control RETURNING block_id";

fn by_the_check(batches: &Batches, path: &str, body: &Value) -> RequestBuilder {
    batches
        .money
        .client()
        .post(format!("{}{path}", batches.money.service))
        .header("x-jaypay-service", "payment-service")
        .json(body)
}

fn stopping(batches: &Batches, merchant: &str, key: &str) -> RequestBuilder {
    stopping_by(batches, "/by-payment-check", merchant, key)
}

fn stopping_by(batches: &Batches, by: &str, merchant: &str, key: &str) -> RequestBuilder {
    by_the_check(
        batches,
        &format!("/ledger/payout-blocks{by}"),
        &json!({
            "commandKey": key, "merchantId": merchant, "staff": "payment-service",
            "reasonCode": "OTHER", "reason": "Finding 7 is open.",
        }),
    )
}

async fn lifting(batches: &Batches, stopped: &Value, key: &str) -> RequestBuilder {
    lifting_by(batches, "lift-by-payment-check", stopped, key).await
}

async fn lifting_by(batches: &Batches, by: &str, stopped: &Value, key: &str) -> RequestBuilder {
    let (incarnation, revision) = batches.control().await;
    by_the_check(
        batches,
        &format!("/ledger/payout-blocks/{}/{by}", stopped["blockId"]),
        &json!({
            "commandKey": key, "revision": revision, "incarnation": incarnation.to_string(),
            "staff": "payment-service", "reasonCode": "OTHER", "reason": "No finding is open.",
        }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_by_the_check_waits_for_a_grant_before_it_and_refuses_every_grant_after_it() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (one, other) = (new_member(), new_member());
    batches.recorded(&one, PRICE).await;
    batches.recorded(&other, PRICE).await;
    let (of_one, of_the_other) = (batches.made(&one).await, batches.made(&other).await);
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let body = batches.dispatch_body(&of_one).await;
    let granting = sent(batches.post(
        &batches.banking,
        "/ledger/payout-batches/dispatch-grants",
        &body,
    ));
    until_waits_for(&batches.money, "FROM payout_usage").await;
    let stop = sent(stopping(&batches, &one, "stop-1"));
    until_waits_for(
        &batches.money,
        "pg_advisory_xact_lock(hashtext('payout_control'))",
    )
    .await;

    holder.commit().await.unwrap();

    let (granted, stopped) = (granting.await.unwrap(), stop.await.unwrap());
    assert_eq!(granted.0, StatusCode::OK, "{}", granted.1);
    assert_eq!(stopped.0, StatusCode::OK, "{}", stopped.1);
    assert_eq!(batches.dispatch(&of_one).await.0, StatusCode::CONFLICT);
    batches.granted(&of_the_other).await;
    let (status, lifted) = batches
        .money
        .send_once(lifting(&batches, &stopped.1, "lift-1").await)
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(batches.dispatch(&of_one).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_0_23_0_reads_refuses_the_merchant_the_check_stopped_and_its_own_stops_still_open() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (one, other) = (new_member(), new_member());
    let (status, stopped) = batches
        .money
        .send_once(stopping(&batches, &one, "stop-1"))
        .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");

    for (merchant, expected) in [(&one, true), (&other, false)] {
        let gate: (bool, bool) = sqlx::query_as(GATE_OF_0_23_0)
            .bind(merchant)
            .fetch_one(batches.money.database.pool())
            .await
            .unwrap();
        assert_eq!(gate, (true, expected), "{merchant}");
    }
    let of_staff: i64 = sqlx::query_scalar(STOP_OF_0_23_0)
        .bind(&one)
        .fetch_one(batches.money.database.pool())
        .await
        .unwrap();
    assert_ne!(json!(of_staff), stopped["blockId"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_and_lifts_by_the_check_beside_staff_grants_evidence_refunds_and_payouts_never_deadlock()
 {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let mut granted: Vec<(Vec<Paid>, Value)> = Vec::new();
    for _ in 0..4 {
        granted.push(batches.granted_batch(&new_member(), &[PRICE; 2]).await);
    }
    let merchant = |nth: usize| granted[nth].1["merchantId"].as_str().unwrap();
    let lifted = AtomicUsize::new(0);
    let commands = async |nth: usize, stop: &str, lift: &str| {
        for turn in 0..10 {
            let asked = Instant::now();
            let request = stopping_by(
                &batches,
                stop,
                merchant(nth),
                &format!("stop{stop}-{nth}-{turn}").replace('/', "-"),
            );
            let (status, stopped) = sent(request).await.unwrap();
            assert!(asked.elapsed() < LONGEST_WAIT_OF_A_COMMAND, "{stopped}");
            assert_eq!(status, StatusCode::OK, "{stopped}");
            for again in 0..50 {
                let key = format!("{lift}-{nth}-{turn}-{again}");
                let (status, answer) = sent(lifting_by(&batches, lift, &stopped, &key).await)
                    .await
                    .unwrap();
                if status == StatusCode::OK {
                    lifted.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                assert_eq!(answer["error"], "STALE_EVIDENCE", "{status} {answer}");
            }
        }
    };
    let money = async |nth: usize| {
        let (paid, batch) = &granted[nth];
        let number = 71 + i64::try_from(nth).unwrap();
        for payment in paid {
            let refund = json!({
                "paymentId": payment.payment_id, "refundId": new_member(),
                "debitRequestId": payment.debit, "payerId": payment.payer,
                "merchantId": payment.merchant, "amount": 1, "fee": 0, "afterPayout": true,
            });
            batches.dispatch(batch).await;
            let (status, answer) = batches
                .money
                .post_json("/ledger/refund-decisions", &refund.to_string())
                .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
        while batches.tell(batch, "MOVEMENT", number).await != StatusCode::OK {}
        let coming = batches.paid(merchant(nth), PRICE).await;
        batches.record(&coming, PRICE, 0).await;
        batches.post_the_payments().await;
    };

    tokio::join!(
        commands(0, "/by-payment-check", "lift-by-payment-check"),
        commands(1, "/by-payment-check", "lift-by-payment-check"),
        commands(1, "", "lift"),
        money(0),
        money(1),
        money(2),
        money(3)
    );

    let deadlocks: i64 = sqlx::query_scalar(
        "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()",
    )
    .fetch_one(batches.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(deadlocks, 0);
    assert!(lifted.load(Ordering::SeqCst) > 0);
    let twice = "SELECT count(*) FROM (SELECT 1 FROM payout_block WHERE closed_at IS NULL \
                 GROUP BY merchant_id, cause HAVING count(*) > 1) double";
    assert_eq!(batches.total(twice).await, 0);
}
