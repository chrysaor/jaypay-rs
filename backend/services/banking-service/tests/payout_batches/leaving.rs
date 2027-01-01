use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::Value;
use time::Time;
use tokio::{sync::Barrier, time::timeout};

use super::support::{
    Banking,
    clock::Clock,
    payout_sender::{
        Ledger, PAYOUT_DAY, Sender, TEN, attempts, batch, designated, evidence, key_of,
        on_the_payout_day, paid_to, queued, register,
    },
};

pub(super) fn not_sent(body: &Value) -> [(String, String, Option<bool>); 1] {
    [(key_of(body), "NOT_SENT".to_owned(), None)]
}

pub(super) fn one_to(body: &Value, number: &str) -> [(String, String, i64); 1] {
    [(key_of(body), number.to_owned(), 5000)]
}

async fn day_with(eligible_in: &str) -> (Banking, Clock, Sender) {
    let (banking, clock) = on_the_payout_day().await;
    designated(&banking, "1001", eligible_in).await;
    let sender = Sender::start(&banking).await;
    (banking, clock, sender)
}

#[tokio::test]
async fn a_batch_waits_for_nine_and_for_its_account_without_asking_the_ledger() {
    let (banking, clock, sender) = day_with("1 hour").await;
    let body = batch(5000);
    for at in [Time::from_hms(8, 59, 0).unwrap(), TEN] {
        clock.shows(PAYOUT_DAY, at).await;
        assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
        assert_eq!(sender.inquire(&body).await, StatusCode::ACCEPTED);
        assert_eq!((sender.asked(), queued(&banking).await), (0, vec![]));
    }

    clock
        .shows(PAYOUT_DAY, Time::from_hms(11, 1, 0).unwrap())
        .await;
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(sender.asked(), 1);
    assert_eq!(paid_to(&banking).await, one_to(&body, "1001"));
}

#[tokio::test]
async fn a_batch_whose_day_is_over_is_closed_while_its_account_still_waits() {
    for inquired in [false, true] {
        let (banking, clock, sender) = day_with("3 days").await;
        let body = batch(5000);
        assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
        clock
            .shows(PAYOUT_DAY.next_day().unwrap(), Time::MIDNIGHT)
            .await;

        for _ in 0..2 {
            let answer = if inquired {
                sender.inquire(&body).await
            } else {
                sender.prepare(&body).await
            };
            assert_eq!(answer, StatusCode::ACCEPTED);
        }

        assert_eq!(queued(&banking).await, not_sent(&body));
        assert_eq!((sender.asked(), paid_to(&banking).await), (0, vec![]));
    }
}

#[tokio::test]
async fn a_batch_first_heard_of_after_its_day_is_closed_and_not_sent_today() {
    let (banking, clock, sender) = day_with("-1 day").await;
    clock.shows(PAYOUT_DAY.next_day().unwrap(), TEN).await;
    let body = batch(5000);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(queued(&banking).await, not_sent(&body));
    assert_eq!((sender.asked(), paid_to(&banking).await), (0, vec![]));
}

#[tokio::test]
async fn a_change_and_a_change_back_close_the_batch_of_the_first_revision() {
    let (banking, _, sender) = day_with("-1 day").await;
    let body = batch(5000);
    sender.ledger(Ledger::Refuses);
    assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
    sender.ledger(Ledger::Grants);
    register(&banking, "1002").await;
    assert_eq!(register(&banking, "1001").await, 1);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(queued(&banking).await, not_sent(&body));
    assert_eq!(paid_to(&banking).await, []);

    let next = batch(5000);
    assert_eq!(sender.prepare(&next).await, StatusCode::ACCEPTED);
    assert_eq!(paid_to(&banking).await, one_to(&next, "1001"));
}

#[tokio::test]
async fn a_grant_that_arrives_after_the_day_or_the_account_changed_sends_nothing() {
    for changed in [true, false] {
        let (banking, clock) = on_the_payout_day().await;
        register(&banking, "1001").await;
        let gate = Arc::new(Barrier::new(2));
        let late = Sender::gated(&banking, gate.clone()).await;
        let other = Sender::start(&banking).await;
        let body = batch(5000);
        let meanwhile = async {
            gate.wait().await;
            if changed {
                register(&banking, "1002").await;
            } else {
                clock.shows(PAYOUT_DAY.next_day().unwrap(), TEN).await;
            }
            assert_eq!(other.prepare(&body).await, StatusCode::ACCEPTED);
            assert_eq!(queued(&banking).await, not_sent(&body));
            gate.wait().await;
        };

        let (status, ()) = timeout(Duration::from_secs(10), async {
            tokio::join!(late.prepare(&body), meanwhile)
        })
        .await
        .unwrap();

        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!((late.asked(), other.asked()), (1, 0));
        assert_eq!(paid_to(&banking).await, []);
        assert_eq!(queued(&banking).await, not_sent(&body));
    }
}

#[tokio::test]
async fn a_batch_the_bank_may_have_received_is_followed_after_a_change_and_after_its_day() {
    let (banking, clock) = on_the_payout_day().await;
    register(&banking, "100-1-processing").await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    register(&banking, "1002").await;
    clock.shows(PAYOUT_DAY.next_day().unwrap(), TEN).await;

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(queued(&banking).await, []);
    assert_eq!(attempts(&banking).await.len(), 1);
    assert_eq!(
        evidence(&banking, &body).await,
        ["NO_ANSWER", "STILL_PROCESSING"]
    );
    assert_eq!(paid_to(&banking).await, one_to(&body, "100-1-processing"));
}
