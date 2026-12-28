use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use super::{ACCOUNT, Batches, PRICE, Paid, StatusCode, Value, json, new_member};
use crate::support::asked;

const ENOUGH: i64 = 2_000_000_000;
const PROBES: usize = 60;

impl Batches {
    pub(super) async fn many_recorded(&self, merchant: &str, first: i64, payments: i64) {
        self.money
            .execute(&format!(
                "SET statement_timeout = 0; \
                 CREATE TEMP TABLE many AS SELECT {first} + nth AS id, 'payout:' || {first} + nth AS key \
                   FROM generate_series(0, {payments} - 1) nth; \
                 INSERT INTO ledger_entry (entry_key, recorded_at) SELECT 'payment-' || id || '-decrease', now() FROM many; \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   SELECT 'payment-' || id || '-decrease', side.kind, side.owner, side.amount, 'KRW' \
                   FROM many CROSS JOIN LATERAL (VALUES ('BANK', '', {PRICE}), \
                     ('MERCHANT_PAYABLES', '{merchant}', -{PRICE})) side (kind, owner, amount); \
                 INSERT INTO ledger_entry (entry_key, recorded_at) SELECT key, now() FROM many; \
                 INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
                   SELECT key, side.kind, side.owner, side.amount, 'KRW' FROM many CROSS JOIN LATERAL \
                     (VALUES ('MERCHANT_PAYABLES', '{merchant}', {PRICE}), \
                             ('BANK_TRANSFER_CLEARING', key, -{PRICE})) side (kind, owner, amount); \
                 INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
                     offset_kept, sent, provenance, control_incarnation, control_revision, for_batch) \
                   SELECT id, 'payment-' || id || '-decrease', key, {merchant}, {PRICE}, 0, {PRICE}, 'LIVE', \
                     incarnation, revision, true FROM many CROSS JOIN payout_control; \
                 DROP TABLE many; RESET statement_timeout; \
                 ANALYZE ledger_entry; ANALYZE ledger_line; ANALYZE payout_obligation"
            ))
            .await;
    }

    async fn answered(&self, body: &Value, evidence: bool) -> StatusCode {
        let path = if evidence {
            "/ledger/payout-batches/evidence"
        } else {
            "/ledger/payout-batches/dispatch-grants"
        };
        self.post(&self.banking, path, body)
            .timeout(Duration::from_mins(5))
            .send()
            .await
            .unwrap()
            .status()
    }
}

struct Beside {
    refunds: Vec<Paid>,
    payouts: Vec<Paid>,
    others: Vec<Value>,
}

impl Beside {
    async fn prepared(batches: &Batches, merchant: &str) -> Self {
        let mut beside = Self {
            refunds: Vec::new(),
            payouts: Vec::new(),
            others: Vec::new(),
        };
        for _ in 0..PROBES {
            beside.refunds.push(batches.paid(merchant, PRICE).await);
            beside.payouts.push(batches.paid(merchant, PRICE).await);
            let other = new_member();
            batches.recorded(&other, PRICE).await;
            beside.others.push(batches.made(&other).await);
        }
        beside
    }

    async fn while_it_runs<T>(
        &mut self,
        batches: &Batches,
        step: impl Future<Output = T>,
    ) -> (Duration, T, [Duration; 3]) {
        let done = AtomicBool::new(false);
        let share = |all: usize| (all / 4).max(1);
        let refunds: Vec<_> = self
            .refunds
            .drain(..share(PROBES).min(self.refunds.len()))
            .collect();
        let payouts: Vec<_> = self
            .payouts
            .drain(..share(PROBES).min(self.payouts.len()))
            .collect();
        let others: Vec<_> = self
            .others
            .drain(..share(PROBES).min(self.others.len()))
            .collect();
        let gap = Duration::from_millis(20);
        let refund = async {
            let mut slowest = Duration::ZERO;
            for paid in &refunds {
                if done.load(Ordering::SeqCst) {
                    break;
                }
                let body = json!({
                    "paymentId": paid.payment_id, "refundId": new_member(),
                    "debitRequestId": paid.debit, "payerId": paid.payer, "merchantId": paid.merchant,
                    "amount": 1, "fee": 0, "afterPayout": false,
                });
                let began = Instant::now();
                let (status, answer) = batches
                    .money
                    .post_json("/ledger/refund-decisions", &body.to_string())
                    .await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                slowest = slowest.max(began.elapsed());
                tokio::time::sleep(gap).await;
            }
            slowest
        };
        let payout = async {
            let mut slowest = Duration::ZERO;
            for paid in &payouts {
                if done.load(Ordering::SeqCst) {
                    break;
                }
                let began = Instant::now();
                let (status, answer) = batches.record(paid, PRICE, 0).await;
                assert_eq!(status, StatusCode::OK, "{answer}");
                slowest = slowest.max(began.elapsed());
                tokio::time::sleep(gap).await;
            }
            slowest
        };
        let grant = async {
            let mut slowest = Duration::ZERO;
            for batch in &others {
                if done.load(Ordering::SeqCst) {
                    break;
                }
                let began = Instant::now();
                batches.granted(batch).await;
                slowest = slowest.max(began.elapsed());
                tokio::time::sleep(gap).await;
            }
            slowest
        };
        let timed = async {
            let began = Instant::now();
            let answer = step.await;
            let took = began.elapsed();
            done.store(true, Ordering::SeqCst);
            (took, answer)
        };
        let ((took, answer), refund, payout, grant) = tokio::join!(timed, refund, payout, grant);
        (took, answer, [refund, payout, grant])
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_steps_of_a_large_batch_are_timed_beside_refunds_payouts_and_other_merchants() {
    let payments: i64 = asked("BATCH_PAYMENTS", 1_100);
    let batches = Batches::with_limits(ENOUGH, ENOUGH, ENOUGH).await;
    let merchant = new_member();
    batches
        .many_recorded(&merchant, 9_000_000_000, payments)
        .await;
    let mut beside = Beside::prepared(&batches, &new_member()).await;
    let told = |step: &str, took: Duration, slowest: [Duration; 3]| {
        println!(
            "measured {payments} payments: {step} {took:?}, slowest refund, payout and other grant {slowest:?}"
        );
    };

    let body = batches.make_body(&merchant, ACCOUNT).await;
    let make = async {
        let made = batches
            .post(&batches.payment, "/ledger/payout-batches", &body)
            .timeout(Duration::from_mins(5))
            .send()
            .await
            .unwrap();
        made.json::<Value>().await.unwrap()
    };
    let (took, made, slowest) = beside.while_it_runs(&batches, make).await;
    assert_eq!(made["decision"], "MADE", "{made}");
    let batch = made["batch"].clone();
    told("make", took, slowest);

    let body = batches.dispatch_body(&batch).await;
    let (took, status, slowest) = beside
        .while_it_runs(&batches, batches.answered(&body, false))
        .await;
    assert_eq!(status, StatusCode::OK);
    told("grant", took, slowest);

    for (kind, step) in [("MOVEMENT", "confirm"), ("RETURN", "return")] {
        let body = batches.evidence_body(&batch, kind, 71).await;
        let (took, status, slowest) = beside
            .while_it_runs(&batches, batches.answered(&body, true))
            .await;
        assert_eq!(status, StatusCode::OK);
        told(step, took, slowest);
    }

    assert_eq!(batches.confirmed().await, payments);
    assert_eq!(batches.returned().await, payments);

    let mut singly = Duration::ZERO;
    let one_at_a_time = 20;
    for nth in 0..one_at_a_time {
        let merchant = new_member();
        batches.recorded(&merchant, PRICE).await;
        let batch = batches.made(&merchant).await;
        batches.granted(&batch).await;
        let body = batches.evidence_body(&batch, "MOVEMENT", 5_000 + nth).await;
        let began = Instant::now();
        assert_eq!(batches.answered(&body, true).await, StatusCode::OK);
        singly += began.elapsed();
    }
    println!(
        "measured one payment at a time: confirm {:?} each",
        singly / u32::try_from(one_at_a_time).unwrap()
    );
}
