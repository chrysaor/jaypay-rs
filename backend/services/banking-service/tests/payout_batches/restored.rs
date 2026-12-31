use reqwest::StatusCode;

use super::support::{
    backup::{Backup, Bank},
    payout_sender::{
        Ledger, PAYOUT_DAY, Sender, TEN, attempts, batch, key_of, on_the_payout_day, paid_to,
        queued, register,
    },
};

const PRICE: i64 = 5000;

#[tokio::test]
async fn a_batch_that_moved_is_only_asked_about_after_a_restore_while_the_bank_keeps_what_it_received()
 {
    let (banking, clock) = on_the_payout_day().await;
    let before_the_closure = Backup::of(&banking.postgres).await;
    banking.closes_the_old_payout_sender().await;
    register(&banking, "1001").await;
    let sender = Sender::start(&banking).await;
    let moved = batch(PRICE);
    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    let paid = [(key_of(&moved), "1001".to_owned(), PRICE)];
    assert_eq!(
        (sender.asked(), paid_to(&banking).await),
        (1, paid.to_vec())
    );

    before_the_closure
        .restore(&banking.postgres, Bank::KeepsWhatItReceived)
        .await;
    clock.shows(PAYOUT_DAY, TEN).await;

    assert_eq!(sender.prepare(&moved).await, StatusCode::CONFLICT);
    assert_eq!(sender.inquire(&moved).await, StatusCode::NOT_FOUND);
    assert_eq!(attempts(&banking).await, []);
    assert_eq!(sender.asked(), 1);

    banking.closes_the_old_payout_sender().await;
    register(&banking, "1001").await;

    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    assert_eq!(
        (sender.asked(), paid_to(&banking).await),
        (1, paid.to_vec())
    );
    assert_eq!(
        queued(&banking).await,
        [(key_of(&moved), "MOVEMENT".to_owned(), None)]
    );
}

#[tokio::test]
async fn a_batch_of_a_bank_that_went_back_with_the_database_leaves_again_only_by_a_grant_of_the_ledger()
 {
    let (banking, clock) = on_the_payout_day().await;
    let before_the_closure = Backup::of(&banking.postgres).await;
    banking.closes_the_old_payout_sender().await;
    register(&banking, "1001").await;
    let sender = Sender::start(&banking).await;
    let moved = batch(PRICE);
    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    assert_eq!(paid_to(&banking).await.len(), 1);

    before_the_closure
        .restore(&banking.postgres, Bank::GoesBackWithTheDatabase)
        .await;
    clock.shows(PAYOUT_DAY, TEN).await;

    assert_eq!(paid_to(&banking).await, []);
    assert_eq!(sender.prepare(&moved).await, StatusCode::CONFLICT);
    assert_eq!((sender.asked(), attempts(&banking).await), (1, vec![]));

    banking.closes_the_old_payout_sender().await;
    register(&banking, "1001").await;
    sender.ledger(Ledger::Refuses);

    assert_eq!(sender.prepare(&moved).await, StatusCode::CONFLICT);
    assert_eq!((sender.asked(), paid_to(&banking).await), (2, vec![]));

    sender.ledger(Ledger::Grants);

    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    assert_eq!(sender.prepare(&moved).await, StatusCode::ACCEPTED);
    assert_eq!(
        (sender.asked(), paid_to(&banking).await),
        (3, vec![(key_of(&moved), "1001".to_owned(), PRICE)])
    );
}
