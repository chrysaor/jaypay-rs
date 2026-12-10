mod support;

use std::future::pending;
use std::time::Duration;

use reqwest::StatusCode;
use support::{Money, banking::Banking, change_body, new_request_id};
use tokio::time::{sleep, timeout};

const LONGER_THAN_THE_TEST_WAITS: Duration = Duration::from_secs(120);
const UNTIL_THE_STEPS_WAIT: Duration = Duration::from_millis(500);
const A_RECHARGE_TAKES_AT_MOST: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_wakes_the_steps_without_waiting_for_their_poll_interval() {
    let banking = Banking::default();
    let (money, steps) =
        Money::start_recharging_with_steps_that_poll_every(&banking, LONGER_THAN_THE_TEST_WAITS)
            .await;
    let member = money.member_with_balance(0).await;
    let id = new_request_id();
    let running = tokio::spawn(async move { steps.run(pending()).await });
    sleep(UNTIL_THE_STEPS_WAIT).await;

    let (status, body) = money
        .post_json("/money/increase-eda", &change_body(&id, &member, "700"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let succeeded = timeout(A_RECHARGE_TAKES_AT_MOST, async {
        loop {
            let status: Option<String> =
                sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
                    .bind(&id)
                    .fetch_optional(money.database.pool())
                    .await
                    .unwrap();
            if status.as_deref() == Some("SUCCEEDED") {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    running.abort();

    assert!(
        succeeded.is_ok(),
        "the recharge did not succeed within {A_RECHARGE_TAKES_AT_MOST:?}"
    );
    assert_eq!(money.balance_of(&member).await, 700);
}
