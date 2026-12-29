use std::time::{Duration, Instant};

use money_service::adapter::payout_batch::posting::Pace;

use super::{ACCOUNT, Batches, Caller, PRICE, StatusCode, json, new_member, posting::pace};
use crate::support::asked;

impl Batches {
    async fn posted_in(&self) -> (usize, Duration) {
        let began = Instant::now();
        for looks in 1..=50 {
            if !self.look(pace(Pace::default().payments_at_once)).await {
                return (looks, began.elapsed());
            }
        }
        panic!("the payments were not posted in fifty runs");
    }

    async fn many_paid(&self, merchant: &str, first: i64, payments: i64) {
        self.money
            .execute(&format!(
                "CREATE TEMP TABLE many AS SELECT 'payment-' || {first} + nth || '-decrease' AS debit \
                   FROM generate_series(0, {payments} - 1) nth; \
                 INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                   SELECT debit, 1, 'DECREASE', {PRICE}, 'SUCCEEDED', now() FROM many; \
                 INSERT INTO ledger_entry (entry_key, recorded_at) SELECT debit, now() FROM many; \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   SELECT debit, side.kind, side.owner, side.amount, 'KRW' FROM many CROSS JOIN LATERAL \
                     (VALUES ('WALLET', '1', {PRICE}), ('MERCHANT_PAYABLES', '{merchant}', -{PRICE})) \
                     side (kind, owner, amount); \
                 INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('top-up-{first}', now()); \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   VALUES ('top-up-{first}', 'BANK', '', {payments} * {PRICE}::bigint, 'KRW'), \
                          ('top-up-{first}', 'WALLET', '1', -{payments} * {PRICE}::bigint, 'KRW'); \
                 INSERT INTO account_balance (account_type, account_owner, booked) \
                   VALUES ('MERCHANT_PAYABLES', '{merchant}', {payments} * {PRICE}::bigint); \
                 DROP TABLE many; ANALYZE wallet_change; ANALYZE ledger_entry; ANALYZE ledger_line"
            ))
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_payouts_are_recorded_in_requests_of_every_size_and_each_size_is_timed() {
    let payments: i64 = asked("BATCH_PAYMENTS", 200);
    let room = payments * PRICE;
    let batches = Batches::with_limits(room, room, room).await;
    for (nth, at_once) in [(1, 1), (2, 10), (3, 100)] {
        let merchant = new_member();
        let first = nth * 1_000_000_000;
        batches.many_paid(&merchant, first, payments).await;
        let ids: Vec<i64> = (first..first + payments).collect();
        for recorded in ["NOW", "BEFORE"] {
            let caller = Caller::of(&batches.money, "payment-service").await;
            let began = Instant::now();
            let mut longest = Duration::ZERO;
            for part in ids.chunks(at_once) {
                let each: Vec<_> = part
                    .iter()
                    .map(|id| {
                        json!({
                            "paymentId": id.to_string(), "amount": PRICE,
                            "debitRequestId": format!("payment-{id}-decrease"),
                        })
                    })
                    .collect();
                let body = json!({"merchantId": merchant, "payments": each});
                let sent = Instant::now();
                let (status, answer) = batches
                    .money
                    .send_once(batches.post(&caller, "/ledger/payout-batches/payouts", &body))
                    .await;
                longest = longest.max(sent.elapsed());
                assert_eq!(status, StatusCode::OK, "{answer}");
                let answers = answer["payments"].as_array().unwrap();
                assert_eq!(answers.len(), part.len());
                assert!(
                    answers.iter().all(|answer| answer["recorded"] == recorded),
                    "{}",
                    answers[0]
                );
            }
            println!(
                "measured {payments} payouts, {at_once} at once, {recorded}: {:?}, the longest request {longest:?}",
                began.elapsed()
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_batch_is_made_told_and_posted_and_every_step_is_timed() {
    let payments: i64 = asked("BATCH_PAYMENTS", 1_100);
    let room = payments * PRICE;
    let batches = Batches::with_limits(room, room, room).await;
    let merchant = new_member();
    batches
        .many_recorded(&merchant, 9_000_000_000, payments)
        .await;

    let began = Instant::now();
    batches.closed(&merchant).await;
    println!("measured {payments} payments: close {:?}", began.elapsed());
    let (looks, filled) = batches.posted_in().await;
    println!("measured {payments} payments: fill and seal {filled:?} in {looks} looks");
    let made = batches.make(&merchant, ACCOUNT).await;
    assert_eq!(made["decision"], "BATCH_OF_THE_DAY", "{made}");
    let batch = &made["batch"];
    let began = Instant::now();
    batches.granted(batch).await;
    println!("measured {payments} payments: grant {:?}", began.elapsed());

    for (kind, step) in [("MOVEMENT", "confirm"), ("RETURN", "take back")] {
        let began = Instant::now();
        assert_eq!(batches.tell(batch, kind, 71).await, StatusCode::OK);
        let told = began.elapsed();
        let (looks, posted) = batches.posted_in().await;
        println!(
            "measured {payments} payments: {kind} told {told:?}, {step} {posted:?} in {looks} looks"
        );
    }

    assert_eq!(batches.confirmed().await, payments);
    assert_eq!(batches.returned().await, payments);
}
