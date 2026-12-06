mod support;

use std::time::Duration;

use axum::http::StatusCode;
use jaypay_common::database::POOL_SIZE;
use support::{Money, banking::Banking, change_body, new_member, new_request_id};
use tokio::time::timeout;

const BANKING_MAY_TAKE: Duration = Duration::from_secs(60);
const ANOTHER_REQUEST_ANSWERS_WITHIN: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread")]
async fn recharges_that_wait_for_banking_service_leave_the_connections_to_other_requests() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, BANKING_MAY_TAKE).await;
    let member = money.member_with_balance(500).await;
    let recharges = usize::try_from(POOL_SIZE).unwrap();
    banking.hold_account_lookups();

    let waiting: Vec<_> = (0..recharges)
        .map(|_| {
            let request = money
                .client()
                .post(format!("{}/money/increase-eda", money.service))
                .header("content-type", "application/json")
                .body(change_body(&new_request_id(), &new_member(), "700"));
            tokio::spawn(async move { request.send().await.unwrap().status() })
        })
        .collect();
    banking.account_lookups_wait(recharges).await;
    let balance = timeout(ANOTHER_REQUEST_ANSWERS_WITHIN, money.balance_of(&member)).await;
    let in_use = money.database.usage().active;
    banking.release_account_lookups();
    let mut answers = Vec::new();
    for recharge in waiting {
        answers.push(recharge.await.unwrap());
    }

    assert_eq!(
        balance.ok(),
        Some(500),
        "another request got no connection while {recharges} recharges waited, {in_use} of {POOL_SIZE} in use"
    );
    assert_eq!(answers, vec![StatusCode::OK; recharges]);
}
