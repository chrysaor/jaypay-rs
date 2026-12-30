use std::time::Duration;

use reqwest::StatusCode;
use tokio::time::timeout;

use super::support::{
    Banking, Reply,
    payout_sender::{
        Sender, attempts, batch, key_of, on_the_payout_day, paid_to, registered, wait_for_claims,
    },
};

async fn registers_for_top_ups(banking: &Banking, number: &str) {
    banking.members.answer("1", Reply::member(true));
    let (status, body) = banking.replace("1", number).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_batch_goes_to_the_payout_account_and_not_to_the_account_of_the_top_ups() {
    let banking = registered().await;
    registers_for_top_ups(&banking, "100-9").await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(attempts(&banking).await, [(key_of(&body), 1, 5000)]);
    assert_eq!(
        paid_to(&banking).await,
        [(key_of(&body), "1001".to_owned(), 5000)]
    );
}

#[tokio::test]
async fn no_batch_starts_for_a_merchant_without_a_payout_account() {
    let (banking, _) = on_the_payout_day().await;
    registers_for_top_ups(&banking, "100-9").await;
    let sender = Sender::start(&banking).await;

    assert_eq!(sender.prepare(&batch(5000)).await, StatusCode::CONFLICT);

    assert_eq!(attempts(&banking).await, []);
    assert_eq!(sender.asked(), 0);
}

#[tokio::test]
async fn a_change_of_account_that_overlaps_two_requests_leaves_one_attempt_for_one_account() {
    for (committed, number) in [(true, "1002"), (false, "1001")] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let mut change = banking.database.begin().await.unwrap();
        sqlx::raw_sql(
            "SELECT pg_advisory_xact_lock(hashtextextended('1', 292));
             INSERT INTO merchant_bank_account (account_id, merchant_id, bank_code, account_number)
             VALUES (2, 1, '004', '1002');
             INSERT INTO payout_designation
             SELECT merchant_id, 2, 2, holder_business_number, source, actor, designated_at, eligible_at
             FROM payout_designation",
        )
        .execute(&mut *change)
        .await
        .unwrap();
        let body = batch(5000);
        let prepared = async { tokio::join!(sender.prepare(&body), sender.prepare(&body)) };
        tokio::pin!(prepared);
        tokio::select! {
            answers = &mut prepared => panic!("a request did not wait for the change {answers:?}"),
            seen = timeout(Duration::from_secs(10), wait_for_claims(&mut change, 2)) => seen.unwrap(),
        }
        assert_eq!(attempts(&banking).await, []);
        if committed {
            change.commit().await.unwrap();
        } else {
            change.rollback().await.unwrap();
        }

        let answers = timeout(Duration::from_secs(10), prepared).await.unwrap();

        assert_eq!(answers, (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
        assert_eq!(attempts(&banking).await.len(), 1);
        assert_eq!(
            paid_to(&banking).await,
            [(key_of(&body), number.to_owned(), 5000)]
        );
    }
}

#[tokio::test]
async fn a_batch_and_a_transfer_that_race_for_one_key_leave_only_the_first() {
    for batch_first in [true, false] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let body = batch(5000);
        let key = key_of(&body);
        let mut barrier = banking.database.begin().await.unwrap();
        sqlx::query(if batch_first {
            "LOCK TABLE payout_batch_attempt IN SHARE MODE"
        } else {
            "LOCK TABLE bank_transfer IN SHARE MODE"
        })
        .execute(&mut *barrier)
        .await
        .unwrap();
        let payout = sender.prepare(&body);
        let transfer = banking.transfer(&key, "771", "5000");
        tokio::pin!(payout, transfer);
        let race = async {
            if batch_first {
                tokio::select! {
                    answer = &mut payout => panic!("the batch passed the barrier {answer}"),
                    () = wait_for_claims(&mut barrier, 1) => {}
                }
            } else {
                tokio::select! {
                    _ = &mut transfer => panic!("the transfer passed the barrier"),
                    () = wait_for_claims(&mut barrier, 1) => {}
                }
            }
            let release = async {
                wait_for_claims(&mut barrier, 2).await;
                barrier.commit().await.unwrap();
            };
            tokio::join!(payout, transfer, release)
        };
        let (payout, (transfer, _), ()) = timeout(Duration::from_secs(10), race).await.unwrap();
        if batch_first {
            assert_eq!(payout, StatusCode::ACCEPTED);
            assert_eq!(transfer, StatusCode::INTERNAL_SERVER_ERROR);
            assert!(banking.transfer_row(&key).await.is_none());
            assert_eq!(banking.bank.reached(&key), 0);
        } else {
            assert_eq!(payout, StatusCode::CONFLICT);
            assert_eq!(transfer, StatusCode::OK);
            assert_eq!(attempts(&banking).await, []);
            assert_eq!(banking.bank.sent(&key), 1);
        }
    }
}
