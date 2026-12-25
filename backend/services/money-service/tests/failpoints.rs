mod support;

use money_service::failpoints::{MONEY_AFTER_COMMIT, MONEY_BEFORE_COMMIT, OF_A_REQUEST};
use reqwest::StatusCode;
use support::{Money, change_body, new_member, new_request_id, payment_body};

#[tokio::test(flavor = "multi_thread")]
async fn a_deposit_whose_process_dies_around_its_commit_is_answered_by_its_repeat_and_credits_once()
{
    let money = Money::start().await;
    let failpoints = money.settings.failpoints.clone();
    for (point, stored) in [(MONEY_BEFORE_COMMIT, false), (MONEY_AFTER_COMMIT, true)] {
        assert!(OF_A_REQUEST.contains(&point));
        let member = money.member_with_balance(0).await;
        let id = new_request_id();
        let body = change_body(&id, &member, "700");
        let entries = || {
            money.count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &id,
            )
        };

        fail_parallel::cfg(failpoints.clone(), point, "panic").unwrap();
        let answer = money
            .client()
            .post(format!("{}/money/increase", money.service))
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .ok()
            .map(|answer| answer.status());
        fail_parallel::remove(failpoints.clone(), point);
        let left_by_the_dead = (entries().await, money.balance_of(&member).await);
        let (repeat, credited) = money.post_json("/money/increase", &body).await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(
            left_by_the_dead,
            if stored { (1, 700) } else { (0, 0) },
            "{point}"
        );
        assert_eq!(repeat, StatusCode::OK, "{point}: {credited}");
        assert_eq!(entries().await, 1, "{point}");
        assert_eq!(money.balance_of(&member).await, 700, "{point}");
        assert_eq!(
            money
                .count(
                    "SELECT count(*) FROM wallet_change WHERE request_id = $1",
                    &id
                )
                .await,
            1,
            "{point}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_whose_process_dies_around_its_commit_is_not_answered_as_paid_and_its_repeat_debits_once()
 {
    let money = Money::start().await;
    let failpoints = money.settings.failpoints.clone();
    for (point, stored) in [(MONEY_BEFORE_COMMIT, false), (MONEY_AFTER_COMMIT, true)] {
        let payer = money.member_with_balance(5000).await;
        let id = new_request_id();
        let body = payment_body(&id, &payer, &new_member(), 3000, "90");
        let entries = || {
            money.count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &id,
            )
        };

        fail_parallel::cfg(failpoints.clone(), point, "panic").unwrap();
        let answer = money
            .client()
            .post(format!("{}/money/decrease", money.service))
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .ok()
            .map(|answer| answer.status());
        fail_parallel::remove(failpoints.clone(), point);
        let left_by_the_dead = (entries().await, money.balance_of(&payer).await);
        let (repeat, paid) = money.post_json("/money/decrease", &body).await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(
            left_by_the_dead,
            if stored { (1, 2000) } else { (0, 5000) },
            "{point}"
        );
        assert_eq!(repeat, StatusCode::OK, "{point}: {paid}");
        assert_eq!(entries().await, 1, "{point}");
        assert_eq!(money.balance_of(&payer).await, 2000, "{point}");
        assert_eq!(
            money
                .count(
                    "SELECT count(*) FROM ledger_command WHERE business_id = $1",
                    &id
                )
                .await,
            1,
            "{point}"
        );
    }
}
