use std::time::Duration;

use banking_service::COMPANY_BANK_ACCOUNT_NUMBER;
use reqwest::StatusCode;
use tokio::time::timeout;

use super::support::{
    Banking,
    payout_sender::{Sender, attempts, batch, key_of, paid_to, registered, wait_for_claims},
};

async fn registered_elsewhere(db: &mut sqlx::PgConnection, id: i64, number: &str, valid: bool) {
    sqlx::query(
        "INSERT INTO registered_bank_account \
         (registered_bank_account_id, membership_id, bank_name, bank_account_number, linked_status_is_valid) \
         VALUES ($1, '1', 'KB bank', $2, $3)",
    )
    .bind(id)
    .bind(number)
    .bind(valid)
    .execute(&mut *db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bank_account_change (membership_id, account_before, account_after, changed_by) \
         VALUES ('1', NULL, $1, 'MEMBER')",
    )
    .bind(id)
    .execute(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_batch_goes_to_the_account_registered_last_when_the_ids_of_two_instances_cross() {
    let banking = registered().await;
    let chosen = 40;
    for (id, number) in [(60, "100-abandoned"), (chosen, "100-chosen")] {
        registered_elsewhere(
            &mut banking.database.acquire().await.unwrap(),
            id,
            number,
            true,
        )
        .await;
    }
    let sender = Sender::start(&banking).await;
    let body = batch(5000);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(attempts(&banking).await, [(key_of(&body), chosen, 5000)]);
    assert_eq!(
        paid_to(&banking).await,
        [(key_of(&body), "100-chosen".to_owned(), 5000)]
    );
}

#[tokio::test]
async fn no_batch_starts_without_a_current_account_that_can_be_paid() {
    let nobody = Banking::start().await;
    let sender = Sender::start(&nobody).await;
    assert_eq!(sender.prepare(&batch(5000)).await, StatusCode::CONFLICT);
    sqlx::query(
        "INSERT INTO registered_bank_account
             (registered_bank_account_id, membership_id, bank_name, bank_account_number, linked_status_is_valid)
         VALUES (1, '1', 'KB bank', '100-1', true)",
    )
    .execute(nobody.database.pool())
    .await
    .unwrap();
    assert_eq!(sender.prepare(&batch(5000)).await, StatusCode::CONFLICT);
    assert_eq!(attempts(&nobody).await, []);

    for (number, valid) in [("100-2", false), (COMPANY_BANK_ACCOUNT_NUMBER, true)] {
        let banking = registered().await;
        registered_elsewhere(
            &mut banking.database.acquire().await.unwrap(),
            60,
            number,
            valid,
        )
        .await;
        let sender = Sender::start(&banking).await;

        assert_eq!(sender.prepare(&batch(5000)).await, StatusCode::CONFLICT);

        assert_eq!(attempts(&banking).await, []);
        assert_eq!(paid_to(&banking).await, []);
        assert_eq!(sender.asked(), 0);
    }
}

#[tokio::test]
async fn a_change_of_account_that_overlaps_two_requests_leaves_one_attempt_for_one_account() {
    for (committed, account, number) in [(true, 60, "100-2"), (false, 1, "100-1")] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let mut change = banking.database.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(coalesce($1, ''), 292))")
            .bind("1")
            .execute(&mut *change)
            .await
            .unwrap();
        registered_elsewhere(&mut change, 60, "100-2", true).await;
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
        assert_eq!(attempts(&banking).await, [(key_of(&body), account, 5000)]);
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
