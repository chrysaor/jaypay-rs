mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member, new_request_id};

const CALLER: &str = "payment-service";

fn hold_body(key: &str, member: &str, amount: i64, merchant: &str) -> Value {
    json!({
        "holdKey": key,
        "accountType": "WALLET",
        "accountOwner": member,
        "amount": amount,
        "expiresInSeconds": 600,
        "counterLines": [
            {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": amount - 30},
            {"accountType": "FEE_REVENUE", "amount": 30}
        ]
    })
}

async fn sent_as(
    money: &Money,
    caller: Option<&str>,
    path: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = money.client().post(format!("{}{path}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body.to_string());
    }
    money.send(request).await
}

async fn held(money: &Money, body: &Value) -> (StatusCode, Value) {
    sent_as(money, Some(CALLER), "/ledger/holds", Some(body)).await
}

async fn released(money: &Money, key: &str) -> (StatusCode, Value) {
    sent_as(
        money,
        Some(CALLER),
        &format!("/ledger/holds/{key}/release"),
        None,
    )
    .await
}

async fn reserved_of(money: &Money, member: &str) -> i64 {
    sqlx::query_scalar("SELECT reserved FROM wallet WHERE membership_id = $1")
        .bind(member.parse::<i64>().unwrap())
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn paid(money: &Money, payer: &str, price: i64) -> i64 {
    let (status, answer) = money
        .post_json(
            "/money/decrease",
            &support::payment_body(&new_request_id(), payer, &new_member(), price, "0"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["moneyChangingResultStatus"].as_i64().unwrap()
}

const SUCCEEDED: i64 = 1;

#[tokio::test]
async fn a_hold_sets_money_aside_without_moving_it_and_a_payment_takes_only_what_is_not_held() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();

    let (status, hold) = held(&money, &hold_body(&key, &member, 3000, &new_member())).await;

    assert_eq!(status, StatusCode::OK, "{hold}");
    assert_eq!(
        (
            hold["holdKey"].as_str(),
            hold["status"].as_str(),
            hold["authorized"].as_i64(),
            hold["captured"].as_i64(),
            hold["released"].as_i64(),
            hold["remaining"].as_i64(),
        ),
        (
            Some(key.as_str()),
            Some("OPEN"),
            Some(3000),
            Some(0),
            Some(0),
            Some(3000)
        )
    );
    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(reserved_of(&money, &member).await, 3000);
    assert_ne!(paid(&money, &member, 2001).await, SUCCEEDED);
    assert_eq!(paid(&money, &member, 2000).await, SUCCEEDED);
    assert_eq!(money.balance_of(&member).await, 3000);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE '%' || $1 || '%'",
                &key
            )
            .await,
        0
    );
}

#[tokio::test]
async fn a_hold_above_what_is_available_is_refused_and_reserves_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (status, _) = held(
        &money,
        &hold_body(&new_request_id(), &member, 3000, &new_member()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let key = new_request_id();
    let (status, refused) = held(&money, &hold_body(&key, &member, 2001, &new_member())).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "NOT_ENOUGH_AVAILABLE");
    assert_eq!(reserved_of(&money, &member).await, 3000);
    let (status, _) = money.get(&format!("/ledger/holds/{key}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, refused) = held(
        &money,
        &hold_body(&new_request_id(), &new_member(), 1000, &new_member()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    assert_eq!(refused["error"], "WALLET_NOT_FOUND");
}

#[tokio::test]
async fn a_repeated_hold_answers_the_first_and_reserves_once_and_its_key_with_another_amount_is_refused()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (key, merchant) = (new_request_id(), new_member());
    let body = hold_body(&key, &member, 3000, &merchant);

    let (_, first) = held(&money, &body).await;
    let (status, again) = held(&money, &body).await;
    let mut in_another_order = body.clone();
    in_another_order["counterLines"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let (reordered, same) = held(&money, &in_another_order).await;
    assert_eq!((reordered, &same), (StatusCode::OK, &first));
    let (other, refused) = held(&money, &hold_body(&key, &member, 2999, &merchant)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(again, first);
    assert_eq!(other, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_KEY_REUSED");
    assert_eq!(reserved_of(&money, &member).await, 3000);
    let commands: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT operation, caller, result FROM ledger_command WHERE business_id = $1",
    )
    .bind(&key)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        commands,
        [(
            "HOLD_OPEN".to_owned(),
            Some(CALLER.to_owned()),
            "OPEN".to_owned()
        )]
    );
}

#[tokio::test]
async fn a_released_hold_gives_the_money_back_to_what_is_available_and_its_repeat_changes_nothing()
{
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &hold_body(&key, &member, 3000, &new_member())).await;

    let (status, hold) = released(&money, &key).await;
    let (again_status, again) = released(&money, &key).await;

    assert_eq!(status, StatusCode::OK, "{hold}");
    assert_eq!(
        (
            hold["status"].as_str(),
            hold["released"].as_i64(),
            hold["remaining"].as_i64(),
            hold["endedBy"].as_str(),
            hold["endedReason"].as_str(),
        ),
        (
            Some("RELEASED"),
            Some(3000),
            Some(0),
            Some(CALLER),
            Some("RELEASED_BY_THE_CALLER")
        )
    );
    assert!(hold["endedAt"].is_string());
    assert_eq!((again_status, &again), (StatusCode::OK, &hold));
    assert_eq!(reserved_of(&money, &member).await, 0);
    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(paid(&money, &member, 5000).await, SUCCEEDED);
    let (status, found) = money.get(&format!("/ledger/holds/{key}")).await;
    assert_eq!((status, &found), (StatusCode::OK, &hold));
    let (status, refused) = released(&money, &new_request_id()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["error"], "HOLD_NOT_FOUND");
}

#[tokio::test]
async fn a_hold_is_opened_and_released_only_by_a_named_service_that_may() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    let body = hold_body(&key, &member, 3000, &new_member());

    let (unnamed, refused) = sent_as(&money, None, "/ledger/holds", Some(&body)).await;
    assert_eq!(unnamed, StatusCode::FORBIDDEN);
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED");
    let (other, refused) = sent_as(
        &money,
        Some("banking-service"),
        "/ledger/holds",
        Some(&body),
    )
    .await;
    assert_eq!(other, StatusCode::FORBIDDEN);
    assert_eq!(refused["error"], "HOLDS_NOT_FOR_THIS_SERVICE");
    assert_eq!(reserved_of(&money, &member).await, 0);

    held(&money, &body).await;
    let path = format!("/ledger/holds/{key}/release");
    let (unnamed, _) = sent_as(&money, None, &path, None).await;
    let (other, _) = sent_as(&money, Some("banking-service"), &path, None).await;
    assert_eq!(
        (unnamed, other),
        (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN)
    );
    assert_eq!(reserved_of(&money, &member).await, 3000);
}

#[tokio::test]
async fn a_hold_that_is_not_well_formed_is_refused() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let merchant = new_member();
    let good = hold_body(&new_request_id(), &member, 3000, &merchant);
    let with = |field: &str, value: Value| {
        let mut body = good.clone();
        body[field] = value;
        body
    };
    for (what, body) in [
        ("no key", with("holdKey", Value::Null)),
        (
            "a key with a space",
            with(
                "holdKey",
                json!(format!("{} {}", new_request_id(), new_request_id())),
            ),
        ),
        (
            "an account that holds nothing",
            with("accountType", json!("BANK")),
        ),
        ("no owner", with("accountOwner", json!(""))),
        ("an amount of 0", with("amount", json!(0))),
        ("no expiry", with("expiresInSeconds", Value::Null)),
        ("an expiry of 0", with("expiresInSeconds", json!(0))),
        (
            "an expiry beyond 30 days",
            with("expiresInSeconds", json!(2_592_001)),
        ),
        ("no counter lines", with("counterLines", json!([]))),
        (
            "counter lines of another sum",
            with(
                "counterLines",
                json!([{"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 2999}]),
            ),
        ),
        (
            "a counter line of 0",
            with(
                "counterLines",
                json!([
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 3000},
                    {"accountType": "FEE_REVENUE", "amount": 0}
                ]),
            ),
        ),
        (
            "a counter line on a wallet",
            with(
                "counterLines",
                json!([{"accountType": "WALLET", "accountOwner": merchant, "amount": 3000}]),
            ),
        ),
        (
            "a counter line on the bank",
            with(
                "counterLines",
                json!([{"accountType": "BANK", "amount": 3000}]),
            ),
        ),
        (
            "a counter line whose owner is not a number",
            with(
                "counterLines",
                json!([{"accountType": "MERCHANT_PAYABLES", "accountOwner": " 9 ", "amount": 3000}]),
            ),
        ),
        (
            "a counter line of the fees with an owner",
            with(
                "counterLines",
                json!([
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 2970},
                    {"accountType": "FEE_REVENUE", "accountOwner": merchant, "amount": 30}
                ]),
            ),
        ),
        (
            "two counter lines on one account",
            with(
                "counterLines",
                json!([
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 1500},
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 1500}
                ]),
            ),
        ),
        (
            "a counter line without its owner",
            with(
                "counterLines",
                json!([{"accountType": "MERCHANT_PAYABLES", "amount": 3000}]),
            ),
        ),
    ] {
        let (status, refused) = held(&money, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {refused}");
        assert_eq!(refused["error"], "INVALID_HOLD", "{what}");
    }
    let (status, refused) = held(&money, &with("amount", json!("3000"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], "INVALID_REQUEST");
    assert_eq!(reserved_of(&money, &member).await, 0);
}

#[tokio::test]
async fn while_holds_are_not_open_a_hold_is_refused_and_a_release_and_a_lookup_still_answer() {
    let money = Money::start_without_holds().await;
    let member = money.member_with_balance(5000).await;

    let (status, refused) = held(
        &money,
        &hold_body(&new_request_id(), &member, 3000, &new_member()),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLDS_NOT_OPEN");
    assert_eq!(reserved_of(&money, &member).await, 0);
    let (status, _) = released(&money, &new_request_id()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

fn hold_request(money: &Money, body: &Value) -> reqwest::RequestBuilder {
    money
        .client()
        .post(format!("{}/ledger/holds", money.service))
        .header("x-jaypay-service", CALLER)
        .header("content-type", "application/json")
        .body(body.to_string())
}

async fn all_at_once(requests: Vec<reqwest::RequestBuilder>) -> Vec<(StatusCode, Value)> {
    let sent: Vec<_> = requests
        .into_iter()
        .map(|request| {
            tokio::spawn(async move {
                let answer = request.send().await.unwrap();
                let status = answer.status();
                (status, answer.json::<Value>().await.unwrap_or(Value::Null))
            })
        })
        .collect();
    let mut answers = Vec::new();
    for answer in sent {
        answers.push(answer.await.unwrap());
    }
    answers
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_and_payments_at_the_same_time_never_take_more_than_the_wallet_has() {
    let money = Money::start().await;
    for _ in 0..5 {
        let member = money.member_with_balance(5000).await;
        let merchant = new_member();
        let mut requests = Vec::new();
        for _ in 0..6 {
            requests.push(hold_request(
                &money,
                &hold_body(&new_request_id(), &member, 1000, &merchant),
            ));
            requests.push(
                money
                    .client()
                    .post(format!("{}/money/decrease", money.service))
                    .header("content-type", "application/json")
                    .body(support::payment_body(
                        &new_request_id(),
                        &member,
                        &merchant,
                        1000,
                        "0",
                    )),
            );
        }

        let answers = all_at_once(requests).await;

        let count = |taken: fn(&(StatusCode, Value)) -> bool| {
            i64::try_from(answers.iter().filter(|answer| taken(answer)).count()).unwrap()
        };
        let held_now =
            count(|(status, answer)| *status == StatusCode::OK && answer["holdKey"].is_string());
        let paid_now = count(|(_, answer)| answer["moneyChangingResultStatus"] == SUCCEEDED);
        assert_eq!(
            held_now + paid_now,
            5,
            "{held_now} holds, {paid_now} payments"
        );
        assert_eq!(reserved_of(&money, &member).await, held_now * 1000);
        assert_eq!(money.balance_of(&member).await, 5000 - paid_now * 1000);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_sent_many_times_at_once_reserves_once_and_released_many_times_at_once_frees_once() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    let body = hold_body(&key, &member, 3000, &new_member());

    let opened = all_at_once((0..8).map(|_| hold_request(&money, &body)).collect()).await;
    assert!(
        opened.iter().all(|(status, _)| *status == StatusCode::OK),
        "{opened:?}"
    );
    assert_eq!(reserved_of(&money, &member).await, 3000);

    let freed = all_at_once(
        (0..8)
            .map(|_| {
                money
                    .client()
                    .post(format!("{}/ledger/holds/{key}/release", money.service))
                    .header("x-jaypay-service", CALLER)
            })
            .collect(),
    )
    .await;
    assert!(
        freed.iter().all(|(status, _)| *status == StatusCode::OK),
        "{freed:?}"
    );
    assert_eq!(reserved_of(&money, &member).await, 0);
}
