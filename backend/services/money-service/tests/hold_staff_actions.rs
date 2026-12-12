mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const KIM: &str = "operator-kim";
const RECOUNT: &str = "/ledger/wallets/reserved/recount";

type RecountRow = (i64, i64, i64, String, String, String, Option<String>);

async fn held(money: &Money, key: &str, member: &str, amount: i64) {
    let body = json!({
        "holdKey": key,
        "accountType": "WALLET",
        "accountOwner": member,
        "amount": amount,
        "expiresInSeconds": 600,
        "counterLines": [
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": new_member(), "amount": amount}
        ]
    });
    let request = money
        .client()
        .post(format!("{}/ledger/holds", money.service))
        .header("x-jaypay-service", "payment-service")
        .header("content-type", "application/json")
        .body(body.to_string());
    let (status, answer) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn by(money: &Money, staff: Option<&str>, path: &str, body: Value) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .post(format!("{}{path}", money.service))
        .header("content-type", "application/json");
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    money.send(request.body(body.to_string())).await
}

fn why() -> Value {
    json!({
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The service that opened the hold is gone",
        "reference": "INC-41",
    })
}

fn recount_of(member: &str) -> Value {
    let mut body = why();
    body["membershipId"] = json!(member);
    body
}

async fn past_its_time(money: &Money, key: &str) {
    sqlx::query(
        "UPDATE ledger_hold SET expires_at = opened_at - interval '1 day' WHERE hold_key = $1",
    )
    .bind(key)
    .execute(money.database.pool())
    .await
    .unwrap();
}

async fn reserved_of(money: &Money, member: &str) -> i64 {
    sqlx::query_scalar("SELECT reserved FROM wallet WHERE membership_id = $1")
        .bind(member.parse::<i64>().unwrap())
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn reserve(money: &Money, member: &str, reserved: i64) {
    sqlx::query("UPDATE wallet SET reserved = $2 WHERE membership_id = $1")
        .bind(member.parse::<i64>().unwrap())
        .bind(reserved)
        .execute(money.database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_staff_member_releases_an_open_hold_once_with_who_and_why() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &key, &member, 3000).await;
    past_its_time(&money, &key).await;
    let path = format!("/ledger/open-holds/{key}/release");

    let (status, released) = by(&money, Some(KIM), &path, why()).await;
    let (again, refused) = by(&money, Some(KIM), &path, why()).await;

    assert_eq!(status, StatusCode::OK, "{released}");
    assert_eq!(released["status"], "RELEASED");
    assert_eq!(released["released"], 3000);
    assert_eq!(released["endedBy"], format!("staff:{KIM}"));
    assert_eq!(released["endedReason"], "RELEASED_BY_STAFF");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_NOT_OPEN");
    assert_eq!(reserved_of(&money, &member).await, 0);
    assert_eq!(money.balance_of(&member).await, 5000);
    let recorded: (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT ended_by, ended_staff_reason_code, ended_staff_reason, ended_reference \
         FROM ledger_hold WHERE hold_key = $1",
    )
    .bind(&key)
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        recorded,
        (
            format!("staff:{KIM}"),
            "SYSTEM_FAULT".to_owned(),
            "The service that opened the hold is gone".to_owned(),
            Some("INC-41".to_owned())
        )
    );
    let commands: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT operation, caller, result FROM ledger_command \
         WHERE business_id = $1 AND operation = 'HOLD_RELEASE'",
    )
    .bind(&key)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        commands,
        [(
            "HOLD_RELEASE".to_owned(),
            Some(format!("staff:{KIM}")),
            "RELEASED".to_owned()
        )]
    );
    assert_eq!(money.reconciliation().await["mismatchedReservedCount"], 0);
}

#[tokio::test]
async fn a_release_by_staff_needs_a_name_a_reason_and_an_open_hold() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &key, &member, 3000).await;
    let path = format!("/ledger/open-holds/{key}/release");

    let (unnamed, _) = by(&money, None, &path, why()).await;
    let (no_reason, refused) = by(&money, Some(KIM), &path, json!({})).await;
    let (unknown, not_found) = by(
        &money,
        Some(KIM),
        &format!("/ledger/open-holds/{}/release", new_request_id()),
        why(),
    )
    .await;

    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(no_reason, StatusCode::BAD_REQUEST, "{refused}");
    let (no_key, no_hold) = by(&money, Some(KIM), "/ledger/open-holds/a%00b/release", why()).await;
    let (live, in_time) = by(&money, Some(KIM), &path, why()).await;

    assert_eq!(unknown, StatusCode::NOT_FOUND);
    assert_eq!(not_found["error"], "HOLD_NOT_FOUND");
    assert_eq!(no_key, StatusCode::NOT_FOUND, "{no_hold}");
    assert_eq!(live, StatusCode::CONFLICT, "{in_time}");
    assert_eq!(in_time["error"], "HOLD_NOT_PAST_ITS_TIME");
    assert_eq!(reserved_of(&money, &member).await, 3000);
}

#[tokio::test]
async fn a_hold_of_a_wallet_that_reserves_less_is_released_after_the_wallet_is_counted_again() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &key, &member, 3000).await;
    past_its_time(&money, &key).await;
    reserve(&money, &member, 1000).await;
    let path = format!("/ledger/open-holds/{key}/release");

    let (first, refused) = by(&money, Some(KIM), &path, why()).await;
    let (recount, _) = by(&money, Some(KIM), RECOUNT, recount_of(&member)).await;
    let (second, released) = by(&money, Some(KIM), &path, why()).await;

    assert_eq!(first, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "RESERVED_LESS_THAN_THE_HOLD");
    assert_eq!(recount, StatusCode::OK);
    assert_eq!(second, StatusCode::OK, "{released}");
    assert_eq!(reserved_of(&money, &member).await, 0);
}

#[tokio::test]
async fn what_a_wallet_reserves_is_counted_again_from_its_open_holds_once_with_who_and_why() {
    let money = Money::start().await;
    let member = money.member_with_balance(9000).await;
    held(&money, &new_request_id(), &member, 3000).await;
    held(&money, &new_request_id(), &member, 1000).await;
    reserve(&money, &member, 4700).await;

    let (status, recounted) = by(&money, Some(KIM), RECOUNT, recount_of(&member)).await;
    let (again, refused) = by(&money, Some(KIM), RECOUNT, recount_of(&member)).await;

    assert_eq!(status, StatusCode::OK, "{recounted}");
    assert_eq!(recounted["membershipId"], member.as_str());
    assert_eq!(recounted["reservedBefore"], 4700);
    assert_eq!(recounted["reservedAfter"], 4000);
    assert!(recounted["recountId"].is_i64(), "{recounted}");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "RESERVED_NOT_DIFFERENT");
    assert_eq!(reserved_of(&money, &member).await, 4000);
    let recounts: Vec<RecountRow> = sqlx::query_as(
        "SELECT membership_id, reserved_before, reserved_after, staff, reason_code, reason, reference \
         FROM wallet_reserved_recount ORDER BY recount_id",
    )
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        recounts,
        [(
            member.parse::<i64>().unwrap(),
            4700,
            4000,
            KIM.to_owned(),
            "SYSTEM_FAULT".to_owned(),
            "The service that opened the hold is gone".to_owned(),
            Some("INC-41".to_owned())
        )]
    );
    assert_eq!(money.reconciliation().await["mismatchedReservedCount"], 0);
}

#[tokio::test]
async fn a_recount_of_what_a_wallet_reserves_needs_a_name_a_reason_and_a_wallet() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    reserve(&money, &member, 700).await;

    let (unnamed, _) = by(&money, None, RECOUNT, recount_of(&member)).await;
    let (no_reason, _) = by(&money, Some(KIM), RECOUNT, json!({"membershipId": member})).await;
    let (malformed, refused) = by(&money, Some(KIM), RECOUNT, recount_of("x")).await;
    let (zeros, _) = by(
        &money,
        Some(KIM),
        RECOUNT,
        recount_of(&format!("0{member}")),
    )
    .await;
    let (unknown, not_found) = by(&money, Some(KIM), RECOUNT, recount_of(&new_member())).await;

    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(no_reason, StatusCode::BAD_REQUEST);
    assert_eq!(malformed, StatusCode::BAD_REQUEST);
    assert_eq!(zeros, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], "INVALID_WALLET_TO_RECOUNT");
    assert_eq!(unknown, StatusCode::NOT_FOUND);
    assert_eq!(not_found["error"], "WALLET_NOT_FOUND");
    assert_eq!(reserved_of(&money, &member).await, 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recount_at_the_same_time_as_holds_and_releases_leaves_the_wallet_reserving_its_open_holds()
 {
    let money = Money::start().await;
    for _ in 0..6 {
        let member = money.member_with_balance(50_000).await;
        let ending = new_request_id();
        held(&money, &ending, &member, 2000).await;
        reserve(&money, &member, 2500).await;
        let opening = |key: String| {
            let body = json!({
                "holdKey": key,
                "accountType": "WALLET",
                "accountOwner": member,
                "amount": 1000,
                "expiresInSeconds": 600,
                "counterLines": [
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": new_member(), "amount": 1000}
                ]
            });
            money
                .client()
                .post(format!("{}/ledger/holds", money.service))
                .header("x-jaypay-service", "payment-service")
                .header("content-type", "application/json")
                .body(body.to_string())
        };
        let requests = vec![
            opening(new_request_id()),
            money
                .client()
                .post(format!("{}{RECOUNT}", money.service))
                .header("x-jaypay-staff", KIM)
                .header("content-type", "application/json")
                .body(recount_of(&member).to_string()),
            money
                .client()
                .post(format!("{}/ledger/holds/{ending}/release", money.service))
                .header("x-jaypay-service", "payment-service"),
            opening(new_request_id()),
        ];
        let sent: Vec<_> = requests
            .into_iter()
            .map(|request| tokio::spawn(async move { request.send().await.unwrap().status() }))
            .collect();
        for answer in sent {
            answer.await.unwrap();
        }
        let open: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(authorized - captured - released), 0)::bigint FROM ledger_hold \
             WHERE status = 'OPEN' AND account_owner = $1",
        )
        .bind(&member)
        .fetch_one(money.database.pool())
        .await
        .unwrap();
        assert_eq!(reserved_of(&money, &member).await, open);
    }
    assert_eq!(money.reconciliation().await["mismatchedReservedCount"], 0);
}
