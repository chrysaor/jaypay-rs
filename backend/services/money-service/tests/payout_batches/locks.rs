use std::time::Duration;

use super::{ACCOUNT, Batches, PRICE, StatusCode, Value, json, new_member, until_waits_for};
use crate::support::ledger::backend_pid;

const MANY: i64 = 1_000 * PRICE;
const CHANGE_OF_THE_CONTROL: &str = "SELECT pg_advisory_xact_lock(hashtext('payout_control'))";

async fn until_held_up_by(batches: &Batches, grant: i32) -> Vec<String> {
    loop {
        let held_up: Vec<String> = sqlx::query_scalar(
            "SELECT query FROM pg_stat_activity
             WHERE datname = current_database() AND $1 = ANY(pg_blocking_pids(pid)) AND query <> $2
               AND EXISTS (SELECT 1 FROM pg_stat_activity
                           WHERE pid = $1 AND wait_event_type = 'Lock' AND strpos(query, 'FROM payout_usage') > 0)",
        )
        .bind(grant)
        .bind(CHANGE_OF_THE_CONTROL)
        .fetch_all(batches.money.owner.pool())
        .await
        .unwrap();
        if !held_up.is_empty() {
            return held_up;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn given(ask: impl AsyncFn() -> (StatusCode, Value)) -> (StatusCode, Value) {
    loop {
        let answer = ask().await;
        if answer.0 != StatusCode::SERVICE_UNAVAILABLE {
            return answer;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_that_waits_for_the_usage_keeps_no_refund_no_payout_and_no_other_batch_waiting() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (merchant, other) = (new_member(), new_member());
    let recorded = batches.recorded(&merchant, PRICE).await;
    batches.recorded(&other, PRICE).await;
    let waiting = batches.paid(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let pid = backend_pid(&mut holder).await;
    let body = batches.dispatch_body(&batch).await;
    let request = batches.post(
        &batches.banking,
        "/ledger/payout-batches/dispatch-grants",
        &body,
    );
    let grant = tokio::spawn(async move { request.send().await.unwrap().status() });
    let grant_pid = until_waits_for(&batches.money, "FROM payout_usage").await;
    assert_ne!(grant_pid, pid);
    let refund = json!({
        "paymentId": recorded.payment_id, "refundId": new_member(),
        "debitRequestId": recorded.debit, "payerId": recorded.payer,
        "merchantId": merchant, "amount": 1, "fee": 0, "afterPayout": true,
    })
    .to_string();
    let making = batches.make_body(&other, ACCOUNT).await;
    let beside = async {
        let (refund, payout, made) = tokio::join!(
            batches.money.post_json("/ledger/refund-decisions", &refund),
            given(async || batches.record(&waiting, PRICE, 0).await),
            given(async || batches.asked("/ledger/payout-batches", &making).await),
        );
        assert_eq!(refund.0, StatusCode::OK, "{}", refund.1);
        assert_eq!(payout.0, StatusCode::OK, "{}", payout.1);
        assert_eq!(made.0, StatusCode::OK, "{}", made.1);
        assert_eq!(made.1["decision"], "MAKING", "{}", made.1);
    };
    tokio::select! {
        () = beside => {}
        held_up = until_held_up_by(&batches, grant_pid) => {
            panic!("a waiting grant held up {held_up:?}")
        }
    }
    holder.commit().await.unwrap();
    grant.await.unwrap();
    batches.granted(&batch).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_reads_the_limit_that_was_approved_while_it_waited() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let batch = batches.made(&merchant).await;
    let mut approval = batches.money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_usage FOR UPDATE")
        .execute(&mut *approval)
        .await
        .unwrap();
    let body = batches.dispatch_body(&batch).await;
    let request = batches.post(
        &batches.banking,
        "/ledger/payout-batches/dispatch-grants",
        &body,
    );
    let grant = tokio::spawn(async move { request.send().await.unwrap().status() });
    until_waits_for(&batches.money, "FROM payout_usage").await;
    sqlx::query("UPDATE payout_total_limit SET round_amount = 1")
        .execute(&mut *approval)
        .await
        .unwrap();
    approval.commit().await.unwrap();
    assert_eq!(grant.await.unwrap(), StatusCode::CONFLICT);
    assert_eq!(batches.usage().await, (1, 0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn refunds_payouts_batches_grants_and_rounds_at_once_never_deadlock() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchants = [new_member(), new_member()];
    let mut recorded = Vec::new();
    let mut coming = Vec::new();
    for merchant in &merchants {
        for _ in 0..4 {
            recorded.push(batches.recorded(merchant, PRICE).await);
            coming.push(batches.paid(merchant, PRICE).await);
        }
    }
    let refunds = async {
        for paid in &recorded {
            let body = json!({
                "paymentId": paid.payment_id, "refundId": new_member(),
                "debitRequestId": paid.debit, "payerId": paid.payer,
                "merchantId": paid.merchant, "amount": 1, "fee": 0, "afterPayout": true,
            });
            let (status, answer) = batches
                .money
                .post_json("/ledger/refund-decisions", &body.to_string())
                .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    };
    let payouts = async {
        for paid in &coming {
            let (status, answer) = batches.record(paid, PRICE, 0).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    };
    let sending = async |merchant: &str| {
        let mut answer = batches.make(merchant, ACCOUNT).await;
        while answer["decision"] == "MAKING" {
            batches.post_the_payments().await;
            answer = batches.make(merchant, ACCOUNT).await;
        }
        assert_eq!(answer["decision"], "BATCH_OF_THE_DAY", "{answer}");
        for _ in 0..8 {
            let (status, answer) = batches.dispatch(&answer["batch"]).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
    };
    let rounds = async {
        for _ in 0..20 {
            let mut round = batches.money.owner.begin().await.unwrap();
            sqlx::raw_sql(
                "SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'));
                 SELECT pg_advisory_xact_lock(hashtext('payout_control'));
                 SELECT revision FROM payout_control FOR UPDATE;
                 UPDATE payout_usage SET round_id = round_id + 1, round_amount = 0",
            )
            .execute(&mut *round)
            .await
            .unwrap();
            round.commit().await.unwrap();
        }
    };
    tokio::join!(
        refunds,
        payouts,
        sending(&merchants[0]),
        sending(&merchants[1]),
        rounds
    );
    let deadlocks: i64 = sqlx::query_scalar(
        "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()",
    )
    .fetch_one(batches.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(deadlocks, 0);
    let (_, _, unresolved) = batches.usage().await;
    assert_eq!(
        batches
            .total("SELECT sum(amount)::bigint FROM payout_batch_reservation")
            .await,
        unresolved
    );
}
