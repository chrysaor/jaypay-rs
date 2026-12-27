use super::{
    PRICE, PreparedPayout, Proxy, control, limits, meet, payment_requests, prepare_status,
    recorded_usage, register, stop_every_payout,
};
use crate::lift_the_stop;
use crate::support::{concurrently, url};
use axum::http::StatusCode;
use banking_service::{
    adapter::{bank::PretendBank, movement_delivery::Delivery},
    application::Bank,
    domain::BankLookup,
};
use jaypay_common::metrics::Metrics;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Barrier;

async fn sender(
    case: &PreparedPayout,
    reply: Proxy,
) -> (reqwest::RequestBuilder, Value, Arc<AtomicUsize>) {
    let (prepare, _, body, calls) = payment_requests(case, reply, true).await;
    (prepare, body, calls)
}

async fn booked(case: &PreparedPayout) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM pretend_bank_received_transfer),
                (SELECT count(*) FROM payout_movement_delivery),
                (SELECT count(*) FROM payout_attempt)",
    )
    .fetch_one(case.bank.pool())
    .await
    .unwrap()
}

async fn answers(case: &PreparedPayout) -> Vec<String> {
    sqlx::query_scalar("SELECT answer FROM bank_evidence ORDER BY evidence_id")
        .fetch_all(case.bank.pool())
        .await
        .unwrap()
}

async fn attempted_under(case: &PreparedPayout) -> i64 {
    sqlx::query_scalar("SELECT control_revision FROM payout_attempt")
        .fetch_one(case.bank.pool())
        .await
        .unwrap()
}

async fn reserved_under(case: &PreparedPayout) -> i64 {
    sqlx::query_scalar("SELECT control_revision FROM payout_reservation")
        .fetch_one(case.money.database.pool())
        .await
        .unwrap()
}

async fn seen_now(case: &PreparedPayout, body: &mut Value) -> i64 {
    let revision = control(&case.money).await.revision;
    body["controlRevision"] = revision.into();
    revision
}

async fn the_bank_does_not_answer(case: &PreparedPayout) {
    the_account_ends_with(case, "-processing").await;
}

async fn the_account_ends_with(case: &PreparedPayout, suffix: &str) {
    sqlx::query(
        "UPDATE registered_bank_account SET bank_account_number = bank_account_number || $2
         WHERE registered_bank_account_id = $1",
    )
    .bind(case.account)
    .bind(suffix)
    .execute(case.bank.pool())
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_grant_is_booked_once_by_the_next_request_and_charged_once() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (first, body, calls) = sender(&case, Proxy::Lose).await;
    let (next, _, repeats) = sender(&case, Proxy::Deliver).await;
    assert_eq!(prepare_status(&first, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    assert!(answers(&case).await.is_empty());
    assert_eq!(prepare_status(&next, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(repeats.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        assert_eq!(prepare_status(&next, &body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(answers(&case).await, ["LANDED"]);
    assert_eq!(repeats.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    assert_eq!(attempted_under(&case).await, reserved_under(&case).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_hold_the_same_open_reservation_book_it_once() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (one, two) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    let (first, body, calls) = sender(&case, Proxy::DelayReply(one.clone())).await;
    let (second, _, repeats) = sender(&case, Proxy::DelayReply(two.clone())).await;
    let earlier = prepare_status(&first, &body);
    tokio::pin!(earlier);
    tokio::select! {
        status = &mut earlier => panic!("reply bypassed the gate: {status}"),
        _ = meet(&one) => {}
    }
    let later = prepare_status(&second, &body);
    tokio::pin!(later);
    tokio::select! {
        status = &mut later => panic!("reply bypassed the gate: {status}"),
        _ = meet(&two) => {}
    }
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    let (earlier, later, (), ()) = tokio::join!(earlier, later, meet(&one), meet(&two));
    assert_eq!(
        (earlier, later),
        (StatusCode::ACCEPTED, StatusCode::ACCEPTED)
    );
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(repeats.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn many_requests_at_once_to_two_instances_reserve_and_book_once() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (first, body, calls) = sender(&case, Proxy::Deliver).await;
    let (second, _, repeats) = sender(&case, Proxy::Deliver).await;
    let turn = AtomicUsize::new(0);
    let statuses = concurrently(24, || {
        let instance = if turn.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
            &first
        } else {
            &second
        };
        let request = instance.try_clone().unwrap().json(&body);
        async move { request.send().await.unwrap().status() }
    })
    .await;
    assert_eq!(statuses, [StatusCode::ACCEPTED; 24]);
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    assert!(calls.load(Ordering::SeqCst) + repeats.load(Ordering::SeqCst) >= 1);
    let moved: (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(amount), 0)::bigint FROM pretend_bank_received_transfer
         WHERE money_moved",
    )
    .fetch_one(case.bank.pool())
    .await
    .unwrap();
    assert_eq!(moved, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_that_wakes_after_another_call_booked_sends_nothing() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let gate = Arc::new(Barrier::new(2));
    let (late, body, calls) = sender(&case, Proxy::DelayReply(gate.clone())).await;
    let (next, _, repeats) = sender(&case, Proxy::Deliver).await;
    let held = prepare_status(&late, &body);
    tokio::pin!(held);
    tokio::select! {
        status = &mut held => panic!("reply bypassed the gate: {status}"),
        _ = meet(&gate) => {}
    }
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(prepare_status(&next, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 1, 1));
    meet(&gate).await;
    assert_eq!(held.await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(answers(&case).await, ["LANDED"]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(repeats.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_refused_under_a_stop_is_booked_once_after_the_lift() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    let (request, mut body, calls) = sender(&case, Proxy::Deliver).await;
    let stop = stop_every_payout(&case.money).await;
    let stopped = seen_now(&case, &mut body).await;
    for _ in 0..2 {
        assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(attempted_under(&case).await, stopped);
    lift_the_stop(&case.money, &stop).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (0, 0));
    let lifted = seen_now(&case, &mut body).await;
    assert_ne!(lifted, stopped);
    for _ in 0..2 {
        assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(booked(&case).await, (1, 1, 1));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    assert_eq!(reserved_under(&case).await, lifted);
    assert_eq!(attempted_under(&case).await, lifted);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_accepts_the_cancellation_of_a_reservation_made_after_a_lift() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    the_bank_does_not_answer(&case).await;
    let (request, mut body, _) = sender(&case, Proxy::Deliver).await;
    let stop = stop_every_payout(&case.money).await;
    let stopped = seen_now(&case, &mut body).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(attempted_under(&case).await, stopped);
    lift_the_stop(&case.money, &stop).await;
    let lifted = seen_now(&case, &mut body).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(answers(&case).await, ["NO_ANSWER"]);
    assert_eq!(reserved_under(&case).await, lifted);
    let key = body["attemptKey"].as_str().unwrap();
    let bank = PretendBank::new(case.bank.clone(), crate::support::business_zone());
    assert_eq!(bank.cancel(key).await, Some(BankLookup::Cancelled));
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(answers(&case).await, ["NO_ANSWER", "CANCELLED"]);
    let queued: Vec<i64> =
        sqlx::query_scalar("SELECT control_revision FROM payout_cancellation_delivery")
            .fetch_all(case.bank.pool())
            .await
            .unwrap();
    assert_eq!(queued, [lifted]);
    let (ledger, deliveries) = case.ledger_peer(Proxy::Deliver).await;
    let worker = Delivery::new(
        case.bank.clone(),
        Metrics::default(),
        url(ledger),
        crate::support::business_zone(),
    )
    .unwrap()
    .with_simulated_returns(true);
    while worker.deliver_once().await.unwrap() {}
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let delivered: Vec<String> =
        sqlx::query_scalar("SELECT state FROM payout_cancellation_delivery")
            .fetch_all(case.bank.pool())
            .await
            .unwrap();
    assert_eq!(delivered, ["ACKNOWLEDGED"]);
    let closed: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_cancellation),
                (SELECT count(*) FROM payout_reservation r WHERE NOT EXISTS
                    (SELECT FROM payout_cancellation c WHERE c.payment_id = r.payment_id))",
    )
    .fetch_one(case.money.database.pool())
    .await
    .unwrap();
    assert_eq!(closed, (1, 0));
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_the_bank_refused_is_closed_at_the_ledger_once_and_stays_closed_while_it_is_asked_about()
 {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    the_account_ends_with(&case, "-refused").await;
    let (request, body, calls) = sender(&case, Proxy::Deliver).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(answers(&case).await, ["REFUSED"]);
    let (ledger, deliveries) = case.ledger_peer(Proxy::Deliver).await;
    let worker = Delivery::new(
        case.bank.clone(),
        Metrics::default(),
        url(ledger),
        crate::support::business_zone(),
    )
    .unwrap()
    .with_simulated_returns(true);
    let delivered = || async {
        sqlx::query_as::<_, (String, String)>(
            "SELECT outcome, state FROM payout_cancellation_delivery",
        )
        .fetch_all(case.bank.pool())
        .await
        .unwrap()
    };
    let closed = || async {
        sqlx::query_as::<_, (String, i64)>(
            "SELECT c.outcome, (SELECT count(*) FROM payout_evidence_hold)
             FROM payout_cancellation c",
        )
        .fetch_all(case.money.database.pool())
        .await
        .unwrap()
    };

    while worker.deliver_once().await.unwrap() {}

    let acknowledged = [("REFUSED".to_owned(), "ACKNOWLEDGED".to_owned())];
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    assert_eq!(delivered().await, acknowledged);
    assert_eq!(closed().await, [("REFUSED".to_owned(), 0)]);
    for _ in 0..3 {
        assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
        sqlx::query("UPDATE payout_cancellation_delivery SET due_at = statement_timestamp()")
            .execute(case.bank.pool())
            .await
            .unwrap();
        while worker.deliver_once().await.unwrap() {}
    }
    assert_eq!(answers(&case).await, ["REFUSED"]);
    assert_eq!(delivered().await, acknowledged);
    assert_eq!(closed().await, [("REFUSED".to_owned(), 0)]);
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
    let moved: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pretend_bank_received_transfer WHERE money_moved")
            .fetch_one(case.bank.pool())
            .await
            .unwrap();
    assert_eq!(moved, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_the_bank_did_not_answer_is_asked_about_and_never_sent_again() {
    let case = PreparedPayout::new().await;
    limits(&case.money, &case.payout).await;
    the_bank_does_not_answer(&case).await;
    let (first, body, calls) = sender(&case, Proxy::Deliver).await;
    let (next, _, repeats) = sender(&case, Proxy::Deliver).await;
    assert_eq!(prepare_status(&first, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(answers(&case).await, ["NO_ANSWER"]);
    for instance in [&next, &first] {
        assert_eq!(prepare_status(instance, &body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(booked(&case).await, (1, 0, 1));
    assert_eq!(answers(&case).await, ["NO_ANSWER", "STILL_PROCESSING"]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(repeats.load(Ordering::SeqCst), 0);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_payout_leaves_for_the_account_of_its_attempt_after_the_merchant_registers_another()
 {
    let case = PreparedPayout::new().await;
    let (request, body, calls) = sender(&case, Proxy::Deliver).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(booked(&case).await, (0, 0, 1));
    let replacement = register(&case.bank, &case.payout.merchant_id).await;
    assert_ne!(replacement, case.account);
    limits(&case.money, &case.payout).await;
    let mut moved = body.clone();
    moved["accountId"] = replacement.to_string().into();
    assert_eq!(
        prepare_status(&request, &moved).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(recorded_usage(&case.money).await, (0, 0));
    assert_eq!(prepare_status(&request, &body).await, StatusCode::ACCEPTED);
    assert_eq!(booked(&case).await, (1, 1, 1));
    let destinations: Vec<i64> = sqlx::query_scalar(
        "SELECT b.registered_bank_account_id FROM pretend_bank_received_transfer r
         JOIN registered_bank_account b ON b.bank_account_number = r.to_account
         WHERE r.money_moved",
    )
    .fetch_all(case.bank.pool())
    .await
    .unwrap();
    assert_eq!(destinations, [case.account]);
    assert_eq!(recorded_usage(&case.money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_an_older_transfer_holds_is_never_sent_as_a_payout() {
    let case = PreparedPayout::new().await;
    let (request, body, calls) = sender(&case, Proxy::Deliver).await;
    assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, amount, requested_at, status)
         VALUES ($1, $2, now(), 'PENDING')",
    )
    .bind(body["attemptKey"].as_str().unwrap())
    .bind(PRICE / 2)
    .execute(case.bank.pool())
    .await
    .unwrap();
    limits(&case.money, &case.payout).await;
    for _ in 0..2 {
        assert_eq!(prepare_status(&request, &body).await, StatusCode::CONFLICT);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(booked(&case).await, (0, 0, 1));
    assert_eq!(recorded_usage(&case.money).await, (0, 0));
}
