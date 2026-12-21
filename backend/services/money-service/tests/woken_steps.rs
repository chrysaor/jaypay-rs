mod support;

use std::future::poll_fn;
use std::task::Poll;
use std::time::Duration;

use reqwest::StatusCode;
use support::{Money, banking::Banking, change_body, new_request_id};
use tokio::time::{sleep, timeout};

const LONGER_THAN_THE_TEST_WAITS: Duration = Duration::from_secs(120);
const A_RECHARGE_TAKES_AT_MOST: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_wakes_the_steps_without_waiting_for_their_poll_interval() {
    let banking = Banking::default();
    let (money, steps) =
        Money::start_recharging_with_steps_that_poll_every(&banking, LONGER_THAN_THE_TEST_WAITS)
            .await;
    let member = money.member_with_balance(0).await;
    let id = new_request_id();
    let (idle, first_round) = tokio::sync::oneshot::channel();
    let running = tokio::spawn(async move {
        let mut before_first_round = true;
        let mut idle = Some(idle);
        let shutdown = poll_fn(move |_| {
            if before_first_round {
                before_first_round = false;
            } else if let Some(idle) = idle.take() {
                let _ = idle.send(());
            }
            Poll::Pending
        });
        steps.run(shutdown).await
    });
    timeout(A_RECHARGE_TAKES_AT_MOST, first_round)
        .await
        .expect("the dispatcher did not finish its first round")
        .unwrap();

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
