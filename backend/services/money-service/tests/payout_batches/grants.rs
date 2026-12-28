use std::time::Duration;

use super::{ACCOUNT, Batches, NOT_OF_THE_ACCOUNT, PRICE, StatusCode, Value, json, new_member};
use crate::support::concurrently;
use money_service::{
    RECONCILIATION_TIMING, Reconciliations,
    adapter::{
        payout_control::Control,
        payout_reservation::{Reservation, reserve},
    },
    application::{ReconciliationTiming, SlotRun},
    domain::PayoutObligation,
};

const MANY: i64 = 1_000 * PRICE;
const SLOT: Duration = Duration::from_secs(100 * 365 * 24 * 60 * 60);

async fn batch_of(batches: &Batches, amount: i64) -> Value {
    let merchant = new_member();
    batches.recorded(&merchant, amount).await;
    batches.made(&merchant).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_won_of_a_round_goes_to_one_of_two_merchants() {
    for (round, unresolved) in [(3 * PRICE, MANY), (MANY, 3 * PRICE)] {
        let batches = Batches::with_limits(round, unresolved, 3 * PRICE).await;
        let before = batch_of(&batches, PRICE).await;
        batches.granted(&before).await;
        let (one, other) = (
            batch_of(&batches, 2 * PRICE).await,
            batch_of(&batches, 2 * PRICE).await,
        );
        let (one, other) = tokio::join!(batches.dispatch(&one), batches.dispatch(&other));
        let statuses = [one.0, other.0];
        assert!(statuses.contains(&StatusCode::OK), "{one:?} {other:?}");
        assert!(
            statuses.contains(&StatusCode::CONFLICT),
            "{one:?} {other:?}"
        );
        assert_eq!(batches.usage().await, (1, 3 * PRICE, 3 * PRICE));
        assert_eq!(
            batches
                .total("SELECT sum(amount)::bigint FROM payout_batch_reservation")
                .await,
            3 * PRICE
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_granted_again_by_anyone_adds_no_usage() {
    let batches = Batches::with_limits(PRICE, PRICE, PRICE).await;
    let batch = batch_of(&batches, PRICE).await;
    let body = batches.dispatch_body(&batch).await;
    let answers = concurrently(6, || {
        let request = batches.post(
            &batches.banking,
            "/ledger/payout-batches/dispatch-grants",
            &body,
        );
        async move { request.send().await.unwrap().status() }
    })
    .await;
    assert_eq!(answers, [StatusCode::OK; 6]);
    let (_, answer) = batches.dispatched(&body).await;
    assert_eq!(
        answer,
        json!({
            "callId": body["callId"], "attemptKey": body["attemptKey"],
            "decision": "GRANTED_NOW", "controlRevision": body["controlRevision"],
        })
    );
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_batch_reservation")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_refuses_a_first_and_an_open_grant_and_its_end_lets_both_go_on() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (open, fresh) = (
        batch_of(&batches, PRICE).await,
        batch_of(&batches, PRICE).await,
    );
    batches.granted(&open).await;
    let (_, granted_at) = batches.control().await;
    let before = batches.dispatch_body(&fresh).await;
    batches.stop().await;
    assert_eq!(batches.dispatch(&open).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.dispatch(&fresh).await.0, StatusCode::CONFLICT);
    batches.lift().await;
    assert_eq!(batches.dispatched(&before).await.0, StatusCode::CONFLICT);
    let (status, again) = batches.dispatch(&open).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["controlRevision"], granted_at);
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
    batches.granted(&fresh).await;
    assert_eq!(batches.usage().await, (1, 2 * PRICE, 2 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_ledger_grants_nothing_of_before() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (open, fresh) = (
        batch_of(&batches, PRICE).await,
        batch_of(&batches, PRICE).await,
    );
    batches.granted(&open).await;
    let before = batches.dispatch_body(&fresh).await;
    batches
        .money
        .execute(
            "WITH restored AS (
                 UPDATE payout_control SET incarnation = gen_random_uuid() RETURNING incarnation)
             UPDATE ledger_reconciliation_run SET observed_incarnation = restored.incarnation
             FROM restored WHERE observed_incarnation IS NOT NULL",
        )
        .await;
    assert_eq!(batches.dispatched(&before).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.dispatch(&open).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.dispatch(&fresh).await.0, StatusCode::CONFLICT);
    batches
        .money
        .execute("UPDATE payout_usage SET incarnation = (SELECT incarnation FROM payout_control)")
        .await;
    assert_eq!(batches.dispatch(&open).await.0, StatusCode::CONFLICT);
    assert_eq!(
        batches.dispatch(&fresh).await.0,
        StatusCode::CONFLICT,
        "its payouts are of the ledger before"
    );
    batches
        .money
        .execute(
            "UPDATE payout_obligation SET control_incarnation = (SELECT incarnation FROM payout_control);
             UPDATE payout_usage SET incarnation = gen_random_uuid()",
        )
        .await;
    assert_eq!(
        batches.dispatch(&fresh).await.0,
        StatusCode::CONFLICT,
        "the usage is of the ledger before"
    );
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_is_of_the_batch_as_it_was_made() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let batch = batch_of(&batches, PRICE).await;
    let other = batch_of(&batches, PRICE).await;
    let asked = batches.dispatch_body(&batch).await;
    for wrong in [
        json!({"amount": PRICE + 1}),
        json!({"merchantId": other["merchantId"]}),
    ] {
        let mut body = asked.clone();
        body.as_object_mut()
            .unwrap()
            .extend(wrong.as_object().unwrap().clone());
        assert_eq!(
            batches.dispatched(&body).await.0,
            StatusCode::CONFLICT,
            "{body}"
        );
    }
    for wrong in [
        json!({"attemptKey": format!("payout-batch-{}", other["batchId"].as_str().unwrap())}),
        json!({"batchId": uuid::Uuid::new_v4().to_string()}),
        json!({"accountId": "0"}),
        json!({"amount": 0}),
        json!({"currency": "USD"}),
        json!({"callId": uuid::Uuid::now_v7().to_string()}),
        json!({"controlRevision": 0}),
        json!({"extra": 1}),
    ] {
        let mut body = asked.clone();
        body.as_object_mut()
            .unwrap()
            .extend(wrong.as_object().unwrap().clone());
        assert_eq!(
            batches.dispatched(&body).await.0,
            StatusCode::BAD_REQUEST,
            "{body}"
        );
    }
    assert_eq!(batches.usage().await, (1, 0, 0));
    batches.granted(&batch).await;
    let mut elsewhere = batches.dispatch_body(&batch).await;
    elsewhere["accountId"] = json!((ACCOUNT + 1).to_string());
    assert_eq!(batches.dispatched(&elsewhere).await.0, StatusCode::CONFLICT);
    batches.close(&batch, NOT_OF_THE_ACCOUNT).await;
    let (status, closed) = batches.dispatch(&batch).await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["decision"], "INQUIRE_ONLY");
    batches.close(&other, "closed_as = 'CANCELLED'").await;
    assert_eq!(batches.dispatch(&other).await.0, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_maximum_lowered_after_the_batch_was_made_refuses_its_first_grant_only() {
    let batches = Batches::with_limits(MANY, MANY, PRICE).await;
    let (open, fresh) = (
        batch_of(&batches, PRICE).await,
        batch_of(&batches, PRICE).await,
    );
    batches.granted(&open).await;
    batches.limits(MANY, MANY, PRICE - 1).await;
    batches.granted(&open).await;
    assert_eq!(batches.dispatch(&fresh).await.0, StatusCode::CONFLICT);
    assert_eq!(batches.usage().await, (1, PRICE, PRICE));
}

pub(super) fn scheduler(batches: &Batches) -> Reconciliations {
    use money_service::adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::PgReconciliations,
    };
    let metrics = jaypay_common::metrics::Metrics::default();
    let pool = batches.money.database.pool();
    Reconciliations::new(
        PgReconciliations::new(
            pool.clone(),
            pool.clone(),
            &new_member(),
            LedgerGauges::new(&metrics),
            ReconciliationMetrics::new(&metrics),
        ),
        ReconciliationTiming {
            every: SLOT,
            abandoned_after: Duration::ZERO,
            ..RECONCILIATION_TIMING
        },
    )
    .with_deciding_rounds(true)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_round_empties_the_round_and_keeps_what_is_unresolved() {
    let batches = Batches::with_limits(PRICE, 2 * PRICE, PRICE).await;
    let (first, second, third) = (
        batch_of(&batches, PRICE).await,
        batch_of(&batches, PRICE).await,
        batch_of(&batches, PRICE).await,
    );
    batches.granted(&first).await;
    assert_eq!(batches.dispatch(&second).await.0, StatusCode::CONFLICT);
    let (one, two) = (scheduler(&batches), scheduler(&batches));
    let (one, two) = tokio::join!(one.run_slot(), two.run_slot());
    let published = [one.unwrap(), two.unwrap()]
        .into_iter()
        .filter(|run| matches!(run, SlotRun::Published(_)))
        .count();
    assert_eq!(published, 1);
    assert_eq!(batches.usage().await, (2, 0, PRICE));
    assert_eq!(
        batches
            .total("SELECT max(payout_round_id) FROM ledger_reconciliation_run")
            .await,
        2
    );
    batches.granted(&first).await;
    batches.granted(&second).await;
    assert_eq!(batches.usage().await, (2, PRICE, 2 * PRICE));
    assert_eq!(batches.dispatch(&third).await.0, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_round_moves_the_limits_of_both_ways_together() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    batch_of(&batches, PRICE).await;
    batches
        .money
        .execute(
            "INSERT INTO payout_budget_limit
             SELECT incarnation, 1, 'KRW', merchant, 0, 0, 0, 0
             FROM payout_control, (VALUES (NULL::bigint), (42)) AS scope(merchant)",
        )
        .await;
    let run = scheduler(&batches).run_slot().await.unwrap();
    assert!(matches!(run, SlotRun::Published(_)));
    assert_eq!(batches.usage().await, (2, 0, 0));
    assert_eq!(
        batches
            .total("SELECT count(*) FROM payout_budget_limit WHERE round_id = 2")
            .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_payout_is_granted_alone_once_batches_have_a_total_limit_or_when_it_is_for_a_batch() {
    let batches = Batches::start().await;
    let merchant = new_member();
    let alone = batches.paid(&merchant, PRICE).await;
    let (status, answer) = batches
        .money
        .post_json("/ledger/payouts", &alone.body(PRICE, 0).to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let batched = batches.recorded(&merchant, PRICE).await;
    batches
        .money
        .execute(&format!(
            "INSERT INTO payout_budget_limit
             SELECT incarnation, 1, 'KRW', merchant, 9, {MANY}, 9, {MANY}
             FROM payout_control, (VALUES (NULL::bigint), ({merchant})) AS scope(merchant)"
        ))
        .await;
    let (incarnation, revision) = batches.control().await;
    let seen = Control {
        incarnation,
        revision,
    };
    let reserved = |paid: &super::Paid| {
        let binding =
            PayoutObligation::asked(&paid.payment_id, &paid.debit, &paid.merchant, PRICE, 0);
        let database = batches.money.database.clone();
        async move {
            reserve(&database, seen, &binding, &new_member())
                .await
                .unwrap()
        }
    };
    assert_eq!(reserved(&batched).await, Reservation::Refused);
    batches.limits(0, 0, 0).await;
    assert_eq!(reserved(&alone).await, Reservation::Refused);
    batches
        .money
        .execute("DELETE FROM payout_total_limit")
        .await;
    assert_eq!(reserved(&alone).await, Reservation::Recorded);
}
