mod support;

use reqwest::StatusCode;
use serde_json::Value;
use sqlx::{Connection, PgConnection};
use support::{Money, banking::Banking, change_body, new_request_id};
use tokio::task::yield_now;

async fn recorded(money: &Money, request_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM wallet_change WHERE request_id = $1) \
         + (SELECT count(*) FROM outlast_saga WHERE id = $1)",
    )
    .bind(request_id)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

async fn closed(money: &Money) -> (bool, Option<String>) {
    sqlx::query_as("SELECT closed_at IS NOT NULL, closed_by FROM top_up_admission")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn starts_top_ups(money: &Money) -> Value {
    let request = money
        .client()
        .get(format!("{}/money/old-top-ups", money.service))
        .header("x-jaypay-service", "wallet-service");
    let (status, page) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page["startsTopUps"].clone()
}

async fn waits_for_the_admission(connection: &mut PgConnection) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
             AND query LIKE '%top_up_admission%' AND pid <> pg_backend_pid()",
        )
        .fetch_one(&mut *connection)
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn top_ups_that_were_closed_for_good_stay_closed_for_an_instance_that_is_told_to_start_them()
{
    let closed_instance = Money::start_after_the_handover().await;
    assert_eq!(
        closed(&closed_instance).await,
        (true, Some("money-service".to_owned()))
    );
    let Money { postgres, .. } = closed_instance;

    let told_to_start = Money::start_on(postgres).await;
    let member = told_to_start.member_with_balance(0).await;
    let new = new_request_id();
    let (status, refused) = told_to_start
        .post_json("/money/increase-eda", &change_body(&new, &member, "1000"))
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UPS_MOVED", "{refused}");
    assert_eq!(recorded(&told_to_start, &new).await, 0);
    assert_eq!(starts_top_ups(&told_to_start).await, false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_that_races_with_the_closing_is_not_started_once_the_closing_commits() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, support::TEST_TIMEOUT).await;
    let member = money.member_with_balance(0).await;
    let new = new_request_id();
    assert_eq!(starts_top_ups(&money).await, true);
    let mut closing = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut closing).await.unwrap();
    sqlx::query(
        "UPDATE top_up_admission SET closed_at = now(), closed_by = 'money-service' WHERE closed_at IS NULL",
    )
    .execute(&mut closing)
    .await
    .unwrap();

    let racing = tokio::spawn({
        let request = money
            .client()
            .post(format!("{}/money/increase-eda", money.service))
            .header("content-type", "application/json")
            .body(change_body(&new, &member, "1000"));
        async move { request.send().await.unwrap() }
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    waits_for_the_admission(&mut watching).await;
    sqlx::query("COMMIT").execute(&mut closing).await.unwrap();
    let answered = racing.await.unwrap();

    assert_eq!(answered.status(), StatusCode::CONFLICT);
    let refused: Value = answered.json().await.unwrap();
    assert_eq!(refused["error"], "TOP_UPS_MOVED", "{refused}");
    assert_eq!(recorded(&money, &new).await, 0);
    assert_eq!(banking.charges(), 0);
    assert_eq!(starts_top_ups(&money).await, false);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_closing_waits_for_a_top_up_that_is_being_started_and_that_top_up_keeps_its_owner() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, support::TEST_TIMEOUT).await;
    let mut starting = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut starting).await.unwrap();
    let admitted: bool =
        sqlx::query_scalar("SELECT closed_at IS NULL FROM top_up_admission FOR SHARE")
            .fetch_one(&mut starting)
            .await
            .unwrap();
    assert!(admitted);

    let closing = tokio::spawn({
        let url = money.postgres.owner_url.clone();
        async move {
            let mut closing = PgConnection::connect(&url).await.unwrap();
            sqlx::query(
                "UPDATE top_up_admission SET closed_at = now(), closed_by = 'money-service' WHERE closed_at IS NULL",
            )
            .execute(&mut closing)
            .await
            .unwrap()
            .rows_affected()
        }
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    waits_for_the_admission(&mut watching).await;
    assert_eq!(starts_top_ups(&money).await, true);
    sqlx::query("COMMIT").execute(&mut starting).await.unwrap();

    assert_eq!(closing.await.unwrap(), 1);
    assert_eq!(starts_top_ups(&money).await, false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_database_holds_one_admission_row_that_is_closed_and_takes_no_second_row() {
    let money = Money::start_as_the_database_was_born().await;

    assert_eq!(
        closed(&money).await,
        (true, Some("money-service".to_owned()))
    );
    let second = sqlx::query("INSERT INTO top_up_admission (the_only_row) VALUES (false)")
        .execute(money.owner.pool())
        .await;
    let again = sqlx::query("INSERT INTO top_up_admission DEFAULT VALUES")
        .execute(money.owner.pool())
        .await;
    assert!(second.is_err());
    assert!(again.is_err());
}
