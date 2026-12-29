use std::time::{Duration, Instant};

use money_service::adapter::payout_batch::posting::Pace;

use super::{ACCOUNT, Batches, PRICE, StatusCode, new_member, posting::pace};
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
