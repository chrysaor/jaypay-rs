mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

async fn change(
    money: &Money,
    member: &str,
    request_id: &str,
    change_type: &str,
    status: &str,
    refunded_request_id: Option<&str>,
    seconds_ago: i64,
) -> String {
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at, refunded_request_id) \
         VALUES ($1, $2::bigint, $3, 1000, $4, timestamptz '2026-11-30 10:00:00.123+00' - make_interval(secs => $5), $6)",
    )
    .bind(request_id)
    .bind(member)
    .bind(change_type)
    .bind(status)
    .bind(seconds_ago as f64)
    .bind(refunded_request_id)
    .execute(money.owner.pool())
    .await
    .unwrap();
    request_id.to_owned()
}

fn ids(top_ups: &Value) -> Vec<&str> {
    top_ups["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| top_up["requestId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_member_reads_their_top_ups_newest_first_and_no_other_change() {
    let money = Money::start().await;
    let member = new_member();
    let added = change(
        &money,
        &member,
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        6,
    )
    .await;
    change(
        &money,
        &member,
        &format!("payment-{}-decrease", new_request_id()),
        "DECREASE",
        "SUCCEEDED",
        None,
        5,
    )
    .await;
    change(
        &money,
        &member,
        &format!("remittance-{}-increase", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        4,
    )
    .await;
    let refunded = format!("decrease-{}", new_request_id());
    change(
        &money,
        &member,
        &format!("remittance-{}-refund", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        Some(&refunded),
        3,
    )
    .await;
    let failed = change(
        &money,
        &member,
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "FAILED",
        None,
        2,
    )
    .await;
    change(
        &money,
        &new_member(),
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        1,
    )
    .await;

    let (status, top_ups) = money
        .get_as(&format!("/money/top-ups/{member}"), &member)
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        top_ups["topUps"],
        json!([
            { "requestId": failed, "amount": 1000, "status": "FAILED", "requestedAt": "2026-11-30T09:59:58.123Z" },
            { "requestId": added, "amount": 1000, "status": "SUCCEEDED", "requestedAt": "2026-11-30T09:59:54.123Z" },
        ])
    );
}

#[tokio::test]
async fn writes_the_time_of_a_top_up_with_the_shortest_fraction_that_loses_nothing() {
    let money = Money::start().await;
    let member = new_member();
    for (request_id, at) in [
        ("whole", "2026-11-30 10:00:00+00"),
        ("micros", "2026-11-30 10:00:01.000123+00"),
        ("tenths", "2026-11-30 10:00:02.5+00"),
    ] {
        sqlx::query(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             VALUES ($1, $2::bigint, 'INCREASE', 1000, 'PENDING', $3::timestamptz)",
        )
        .bind(request_id)
        .bind(&member)
        .bind(at)
        .execute(money.owner.pool())
        .await
        .unwrap();
    }

    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;

    let times: Vec<_> = top_ups["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| {
            (
                top_up["requestId"].as_str().unwrap(),
                top_up["requestedAt"].as_str().unwrap(),
                top_up["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        times,
        [
            ("tenths", "2026-11-30T10:00:02.500Z", "PENDING"),
            ("micros", "2026-11-30T10:00:01.000123Z", "PENDING"),
            ("whole", "2026-11-30T10:00:00Z", "PENDING"),
        ]
    );
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_top_ups_and_the_mark_of_the_next_page() {
    let money = Money::start().await;
    let member = new_member();
    let oldest = change(
        &money,
        &member,
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        51,
    )
    .await;
    for seconds_ago in (2..=50).rev() {
        change(
            &money,
            &member,
            &format!("top-up-{}", new_request_id()),
            "INCREASE",
            "SUCCEEDED",
            None,
            seconds_ago,
        )
        .await;
    }
    let newest = change(
        &money,
        &member,
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        1,
    )
    .await;

    let (status, top_ups) = money
        .get_as(&format!("/money/top-ups/{member}"), &member)
        .await;

    assert_eq!(status, StatusCode::OK);
    let listed = ids(&top_ups);
    assert_eq!(listed.len(), 50);
    assert_eq!(listed[0], newest);
    let mark = top_ups["nextBefore"].as_str().unwrap();
    let (_, rest) = money
        .get_as(&format!("/money/top-ups/{member}?before={mark}"), &member)
        .await;
    assert_eq!(ids(&rest), [oldest]);
    assert_eq!(rest["nextBefore"], Value::Null);
}

#[tokio::test]
async fn top_ups_of_one_moment_are_listed_by_request_id() {
    let money = Money::start().await;
    let member = new_member();
    for request_id in ["c", "a", "b"] {
        change(
            &money,
            &member,
            request_id,
            "INCREASE",
            "SUCCEEDED",
            None,
            1,
        )
        .await;
    }

    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;

    assert_eq!(ids(&top_ups), ["a", "b", "c"]);
}

#[tokio::test]
async fn a_member_does_not_read_the_top_ups_of_another_member() {
    let money = Money::start().await;
    let member = new_member();
    change(
        &money,
        &member,
        &format!("top-up-{}", new_request_id()),
        "INCREASE",
        "SUCCEEDED",
        None,
        1,
    )
    .await;

    let (status, body) = money
        .get_as(&format!("/money/top-ups/{member}"), &new_member())
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "NOT_YOUR_MEMBERSHIP");
}

#[tokio::test]
async fn refuses_a_member_id_that_is_not_a_member_number() {
    let money = Money::start().await;

    for id in ["seven", "1234567890123456789", "-1"] {
        let (status, body) = money.get(&format!("/money/top-ups/{id}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}");
        assert_eq!(
            body,
            json!({ "error": "INVALID_MEMBERSHIP_ID", "message": "Send the membershipId as a member number." })
        );
    }

    let (status, body) = money.get("/money/top-ups/007").await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({ "topUps": [], "nextBefore": null }))
    );
}

#[tokio::test]
async fn a_member_pages_their_top_ups_newest_first_before_a_mark_that_keeps_top_ups_of_one_moment_by_request_id()
 {
    let money = Money::start().await;
    let member = new_member();
    let key = new_request_id();
    let named = |name: &str| format!("{name}-{key}");
    for (name, seconds_ago) in [("c", 1), ("a", 1), ("b", 1), ("d", 2)] {
        change(
            &money,
            &member,
            &named(name),
            "INCREASE",
            "SUCCEEDED",
            None,
            seconds_ago,
        )
        .await;
    }

    let (status, page) = money
        .get_as(&format!("/money/top-ups/{member}?size=2"), &member)
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), [named("a"), named("b")]);
    let mark = page["nextBefore"].as_str().unwrap().to_owned();

    let (status, rest) = money
        .get_as(
            &format!("/money/top-ups/{member}?size=2&before={}", mark),
            &member,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_eq!(ids(&rest), [named("c"), named("d")]);
    assert_eq!(rest["nextBefore"], Value::Null);

    for refused in ["size=0", "before=7", "after=1.a"] {
        let (status, body) = money
            .get_as(&format!("/money/top-ups/{member}?{refused}"), &member)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(body["error"], "INVALID_PAGE", "{refused}");
    }
}
