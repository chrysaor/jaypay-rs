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

async fn captured(money: &Money, key: &str) -> (StatusCode, Value) {
    sent_as(
        money,
        Some(CALLER),
        &format!("/ledger/holds/{key}/capture"),
        None,
    )
    .await
}

async fn lines_of(money: &Money, entry_key: &str) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT account_type, account_owner, amount FROM ledger_line \
         WHERE entry_key = $1 ORDER BY account_type, account_owner",
    )
    .bind(entry_key)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn nothing_differs(money: &Money) {
    let found = money.reconciliation().await;
    for count in [
        "difference",
        "unbalancedEntries",
        "mismatchedWalletCount",
        "mismatchedAccountBalanceCount",
        "mismatchedReservedCount",
    ] {
        assert_eq!(found[count], 0, "{count} of {found}");
    }
    let (status, events) = money.get("/ledger/wallet-events/mismatches").await;
    assert_eq!(status, StatusCode::OK, "{events}");
    assert_eq!(events["mismatchedWalletCount"], 0, "{events}");
    assert_eq!(events["walletsNotMatchingTheJournalCount"], 0, "{events}");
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

#[tokio::test]
async fn a_captured_hold_moves_what_it_held_to_where_it_named_in_one_entry_and_its_repeat_moves_nothing()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (key, merchant) = (new_request_id(), new_member());
    held(&money, &hold_body(&key, &member, 3000, &merchant)).await;

    let (status, hold) = captured(&money, &key).await;
    let (again_status, again) = captured(&money, &key).await;

    assert_eq!(status, StatusCode::OK, "{hold}");
    let entry_key = format!("hold:{key}");
    assert_eq!(
        (
            hold["status"].as_str(),
            hold["captured"].as_i64(),
            hold["released"].as_i64(),
            hold["remaining"].as_i64(),
            hold["endedBy"].as_str(),
            hold["endedReason"].as_str(),
            hold["entryKey"].as_str(),
        ),
        (
            Some("CAPTURED"),
            Some(3000),
            Some(0),
            Some(0),
            Some(CALLER),
            Some("CAPTURED_BY_THE_CALLER"),
            Some(entry_key.as_str())
        )
    );
    assert_eq!((again_status, &again), (StatusCode::OK, &hold));
    assert_eq!(money.balance_of(&member).await, 2000);
    assert_eq!(reserved_of(&money, &member).await, 0);
    assert_eq!(
        lines_of(&money, &entry_key).await,
        [
            ("FEE_REVENUE".to_owned(), String::new(), -30),
            ("MERCHANT_PAYABLES".to_owned(), merchant.clone(), -2970),
            ("WALLET".to_owned(), member.clone(), 3000),
        ]
    );
    assert_eq!(
        money
            .count(
                "SELECT booked FROM account_balance \
                 WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
                &merchant
            )
            .await,
        2970
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM outlast_event WHERE stream_kind = 'wallet' \
                 AND event_type = 'wallet-hold-captured' AND payload->>'holdKey' = $1",
                &key
            )
            .await,
        1
    );
    let commands: Vec<(String, String, Vec<String>)> = sqlx::query_as(
        "SELECT operation, result, entry_keys FROM ledger_command \
         WHERE business_id = $1 ORDER BY operation",
    )
    .bind(&key)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        commands,
        [
            (
                "HOLD_CAPTURE".to_owned(),
                "CAPTURED".to_owned(),
                vec![entry_key]
            ),
            ("HOLD_OPEN".to_owned(), "OPEN".to_owned(), vec![]),
        ]
    );
    assert_eq!(paid(&money, &member, 2000).await, SUCCEEDED);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_hold_that_ended_one_way_does_not_end_the_other_way() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let merchant = new_member();
    let (to_release, to_capture) = (new_request_id(), new_request_id());
    held(&money, &hold_body(&to_release, &member, 1000, &merchant)).await;
    held(&money, &hold_body(&to_capture, &member, 1000, &merchant)).await;
    released(&money, &to_release).await;
    captured(&money, &to_capture).await;

    let (status, refused) = captured(&money, &to_release).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_NOT_OPEN");
    let (status, refused) = released(&money, &to_capture).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_NOT_OPEN");
    let (status, refused) = captured(&money, &new_request_id()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["error"], "HOLD_NOT_FOUND");
    assert_eq!(money.balance_of(&member).await, 4000);
    assert_eq!(reserved_of(&money, &member).await, 0);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_hold_past_its_time_is_not_captured_and_is_still_released() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &hold_body(&key, &member, 3000, &new_member())).await;
    sqlx::query(
        "UPDATE ledger_hold SET expires_at = opened_at - interval '1 day' WHERE hold_key = $1",
    )
    .bind(&key)
    .execute(money.database.pool())
    .await
    .unwrap();

    let (status, refused) = captured(&money, &key).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HOLD_PAST_ITS_TIME");
    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(reserved_of(&money, &member).await, 3000);
    let (status, hold) = released(&money, &key).await;
    assert_eq!(
        (status, hold["status"].as_str()),
        (StatusCode::OK, Some("RELEASED"))
    );
    assert_eq!(reserved_of(&money, &member).await, 0);
}

#[tokio::test]
async fn a_hold_is_captured_only_by_a_named_service_that_may() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &hold_body(&key, &member, 3000, &new_member())).await;
    let path = format!("/ledger/holds/{key}/capture");

    let (unnamed, _) = sent_as(&money, None, &path, None).await;
    let (other, refused) = sent_as(&money, Some("banking-service"), &path, None).await;

    assert_eq!(
        (unnamed, other),
        (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN)
    );
    assert_eq!(refused["error"], "HOLDS_NOT_FOR_THIS_SERVICE");
    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(reserved_of(&money, &member).await, 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_and_a_release_of_one_hold_at_the_same_time_end_it_once() {
    let money = Money::start().await;
    for _ in 0..8 {
        let member = money.member_with_balance(5000).await;
        let key = new_request_id();
        held(&money, &hold_body(&key, &member, 3000, &new_member())).await;
        let to = |end: &str| {
            money
                .client()
                .post(format!("{}/ledger/holds/{key}/{end}", money.service))
                .header("x-jaypay-service", CALLER)
        };

        let answers = all_at_once(vec![
            to("capture"),
            to("release"),
            to("capture"),
            to("release"),
        ])
        .await;

        let (_, hold) = money.get(&format!("/ledger/holds/{key}")).await;
        let ended = hold["status"].as_str().unwrap().to_owned();
        let taken = if ended == "CAPTURED" { 3000 } else { 0 };
        assert!(ended == "CAPTURED" || ended == "RELEASED", "{hold}");
        assert_eq!(
            answers
                .iter()
                .filter(|(status, _)| *status == StatusCode::OK)
                .count(),
            2,
            "{answers:?}"
        );
        assert!(
            answers
                .iter()
                .all(|(status, answer)| *status == StatusCode::CONFLICT
                    || answer["status"] == ended.as_str()),
            "{answers:?}"
        );
        assert_eq!(money.balance_of(&member).await, 5000 - taken);
        assert_eq!(reserved_of(&money, &member).await, 0);
    }
    nothing_differs(&money).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn captures_holds_and_payments_at_the_same_time_never_take_more_than_the_wallet_has() {
    let money = Money::start().await;
    for _ in 0..5 {
        let member = money.member_with_balance(5000).await;
        let merchant = new_member();
        let mut keys = Vec::new();
        for _ in 0..3 {
            let key = new_request_id();
            held(&money, &hold_body(&key, &member, 1000, &merchant)).await;
            keys.push(key);
        }
        let mut requests = Vec::new();
        for key in &keys {
            requests.push(
                money
                    .client()
                    .post(format!("{}/ledger/holds/{key}/capture", money.service))
                    .header("x-jaypay-service", CALLER),
            );
        }
        for _ in 0..4 {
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

        let paid_now = i64::try_from(
            answers
                .iter()
                .filter(|(_, answer)| answer["moneyChangingResultStatus"] == SUCCEEDED)
                .count(),
        )
        .unwrap();
        assert_eq!(paid_now, 2, "{answers:?}");
        assert_eq!(money.balance_of(&member).await, 0);
        assert_eq!(reserved_of(&money, &member).await, 0);
    }
    nothing_differs(&money).await;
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

async fn expired(money: &Money) -> u64 {
    let round = money_service::expire_holds_past_their_time(money.database.pool())
        .await
        .unwrap();
    assert_eq!(round.not_expired, 0);
    round.expired
}

#[tokio::test]
async fn a_hold_past_its_time_is_expired_once_and_what_it_held_is_available_again() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let (due, open) = (new_request_id(), new_request_id());
    held(&money, &hold_body(&due, &member, 3000, &new_member())).await;
    held(&money, &hold_body(&open, &member, 1500, &new_member())).await;
    past_its_time(&money, &due).await;

    let first = expired(&money).await;
    let again = expired(&money).await;

    assert_eq!((first, again), (1, 0));
    let (_, hold) = money.get(&format!("/ledger/holds/{due}")).await;
    assert_eq!(hold["status"], "EXPIRED", "{hold}");
    assert_eq!(hold["released"], 3000);
    assert_eq!(hold["captured"], 0);
    assert_eq!(hold["remaining"], 0);
    assert_eq!(hold["endedBy"], "money-service");
    assert_eq!(hold["endedReason"], "EXPIRED_PAST_ITS_TIME");
    assert!(hold["endedAt"].is_string(), "{hold}");
    let (_, other) = money.get(&format!("/ledger/holds/{open}")).await;
    assert_eq!(other["status"], "OPEN", "{other}");
    assert_eq!(reserved_of(&money, &member).await, 1500);
    assert_eq!(money.balance_of(&member).await, 5000);
    let commands: Vec<(String, Option<String>, String)> = sqlx::query_as(
        "SELECT operation, caller, result FROM ledger_command \
         WHERE business_id = $1 ORDER BY operation",
    )
    .bind(&due)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        commands,
        [
            (
                "HOLD_EXPIRE".to_owned(),
                Some("money-service".to_owned()),
                "EXPIRED".to_owned()
            ),
            (
                "HOLD_OPEN".to_owned(),
                Some(CALLER.to_owned()),
                "OPEN".to_owned()
            ),
        ]
    );
    assert_eq!(paid(&money, &member, 3500).await, SUCCEEDED);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn an_expired_hold_is_neither_captured_nor_released() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let key = new_request_id();
    held(&money, &hold_body(&key, &member, 3000, &new_member())).await;
    past_its_time(&money, &key).await;
    expired(&money).await;

    let (capture, not_captured) = captured(&money, &key).await;
    let (release, not_released) = released(&money, &key).await;

    assert_eq!(
        (capture, release),
        (StatusCode::CONFLICT, StatusCode::CONFLICT)
    );
    assert_eq!(not_captured["error"], "HOLD_NOT_OPEN");
    assert_eq!(not_released["error"], "HOLD_NOT_OPEN");
    assert_eq!(money.balance_of(&member).await, 5000);
    assert_eq!(reserved_of(&money, &member).await, 0);
    nothing_differs(&money).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn expiries_captures_and_releases_of_the_same_holds_at_the_same_time_end_each_once() {
    let money = Money::start().await;
    let member = money.member_with_balance(40_000).await;
    let mut keys = Vec::new();
    for _ in 0..12 {
        let key = new_request_id();
        held(&money, &hold_body(&key, &member, 3000, &new_member())).await;
        past_its_time(&money, &key).await;
        keys.push(key);
    }
    let to = |key: &str, end: &str| {
        money
            .client()
            .post(format!("{}/ledger/holds/{key}/{end}", money.service))
            .header("x-jaypay-service", CALLER)
    };
    let requests = keys
        .iter()
        .enumerate()
        .flat_map(|(index, key)| {
            let end = if index % 2 == 0 { "capture" } else { "release" };
            [to(key, end), to(key, end)]
        })
        .collect();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let pool = money.database.pool().clone();
            tokio::spawn(async move { money_service::expire_holds_past_their_time(&pool).await })
        })
        .collect();

    let answers = all_at_once(requests).await;
    let mut by_workers = 0;
    for worker in workers {
        let round = worker.await.unwrap().unwrap();
        assert_eq!(round.not_expired, 0);
        by_workers += round.expired;
    }
    by_workers += expired(&money).await;

    let ends: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT status, captured, released FROM ledger_hold WHERE hold_key = ANY($1)",
    )
    .bind(&keys)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(ends.len(), 12);
    assert!(
        ends.iter().all(|(status, captured, released)| {
            (status == "EXPIRED" || status == "RELEASED") && (*captured, *released) == (0, 3000)
        }),
        "{ends:?}"
    );
    let expired_holds = ends
        .iter()
        .filter(|(status, ..)| status == "EXPIRED")
        .count();
    assert_eq!(by_workers, expired_holds as u64, "{ends:?}");
    assert!(
        answers
            .iter()
            .all(|(status, answer)| *status == StatusCode::CONFLICT
                || answer["status"] == "RELEASED"),
        "{answers:?}"
    );
    let ended: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ledger_command \
         WHERE business_id = ANY($1) AND operation IN ('HOLD_EXPIRE', 'HOLD_RELEASE', 'HOLD_CAPTURE')",
    )
    .bind(&keys)
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    assert_eq!(ended, 12);
    assert_eq!(money.balance_of(&member).await, 40_000);
    assert_eq!(reserved_of(&money, &member).await, 0);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_hold_that_cannot_be_expired_stays_open_is_counted_and_does_not_stop_the_holds_after_it()
{
    let money = Money::start().await;
    let (stuck_member, member) = (
        money.member_with_balance(5000).await,
        money.member_with_balance(5000).await,
    );
    let (stuck, due) = (new_request_id(), new_request_id());
    held(
        &money,
        &hold_body(&stuck, &stuck_member, 3000, &new_member()),
    )
    .await;
    held(&money, &hold_body(&due, &member, 2000, &new_member())).await;
    sqlx::query(
        "UPDATE ledger_hold SET expires_at = opened_at - interval '2 days' WHERE hold_key = $1",
    )
    .bind(&stuck)
    .execute(money.database.pool())
    .await
    .unwrap();
    past_its_time(&money, &due).await;
    sqlx::query("UPDATE wallet SET reserved = 0 WHERE membership_id = $1")
        .bind(stuck_member.parse::<i64>().unwrap())
        .execute(money.database.pool())
        .await
        .unwrap();
    let metrics = jaypay_common::metrics::Metrics::default();
    let gauges = money_service::adapter::metrics::GaveUpGauges::new(&metrics);

    let first = money_service::expire_holds_past_their_time(money.database.pool())
        .await
        .unwrap();
    let again = money_service::expire_holds_past_their_time(money.database.pool())
        .await
        .unwrap();
    gauges.read(money.database.pool()).await.unwrap();

    assert_eq!((first.expired, first.not_expired), (1, 1));
    assert_eq!((again.expired, again.not_expired), (0, 1));
    let (_, hold) = money.get(&format!("/ledger/holds/{stuck}")).await;
    assert_eq!(hold["status"], "OPEN", "{hold}");
    let (_, hold) = money.get(&format!("/ledger/holds/{due}")).await;
    assert_eq!(hold["status"], "EXPIRED", "{hold}");
    assert_eq!(reserved_of(&money, &member).await, 0);
    let text = metrics.encode();
    assert!(
        text.lines()
            .any(|line| line == "jaypay_holds_past_their_time 1.0"),
        "{text}"
    );
    let oldest: f64 = text
        .lines()
        .find_map(|line| line.strip_prefix("jaypay_hold_oldest_past_its_time_seconds "))
        .unwrap()
        .parse()
        .unwrap();
    assert!(oldest > 86_400.0, "{oldest}");
}

#[tokio::test]
async fn a_wallet_that_reserves_other_than_its_open_holds_is_reported_by_the_reconciliation() {
    let money = Money::start().await;
    let (more, less, fine) = (
        money.member_with_balance(5000).await,
        money.member_with_balance(5000).await,
        money.member_with_balance(5000).await,
    );
    for member in [&more, &less, &fine] {
        held(
            &money,
            &hold_body(&new_request_id(), member, 3000, &new_member()),
        )
        .await;
    }
    let ended = new_request_id();
    held(&money, &hold_body(&ended, &fine, 1000, &new_member())).await;
    released(&money, &ended).await;
    let before = money.reconciliation().await;
    for (member, reserved) in [(&more, 3500), (&less, 0)] {
        sqlx::query("UPDATE wallet SET reserved = $2 WHERE membership_id = $1")
            .bind(member.parse::<i64>().unwrap())
            .bind(reserved)
            .execute(money.database.pool())
            .await
            .unwrap();
    }

    let found = money.reconciliation().await;

    assert_eq!(before["mismatchedReservedCount"], 0, "{before}");
    assert_eq!(before["mismatchedReserved"], json!([]));
    assert_eq!(found["mismatchedReservedCount"], 2, "{found}");
    let mut expected = vec![
        json!({"membershipId": more, "currency": "KRW", "reserved": 3500, "openHolds": 3000}),
        json!({"membershipId": less, "currency": "KRW", "reserved": 0, "openHolds": 3000}),
    ];
    expected.sort_by_key(|wallet| wallet["membershipId"].as_str().unwrap().to_owned());
    assert_eq!(found["mismatchedReserved"], Value::Array(expected));
    assert_eq!(found["mismatchedWalletCount"], 0);
    assert_eq!(found["difference"], 0);
}

#[tokio::test]
async fn the_open_holds_are_listed_for_staff_with_the_ones_past_their_time_first() {
    let money = Money::start().await;
    let member = money.member_with_balance(9000).await;
    let (open, due, ended) = (new_request_id(), new_request_id(), new_request_id());
    for key in [&open, &due, &ended] {
        held(&money, &hold_body(key, &member, 2000, &new_member())).await;
    }
    past_its_time(&money, &due).await;
    released(&money, &ended).await;

    let (status, listed) = money.get("/ledger/open-holds").await;

    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["more"], false);
    let listed: Vec<(&str, bool, i64, &str)> = listed["holds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hold| {
            (
                hold["holdKey"].as_str().unwrap(),
                hold["pastItsTime"].as_bool().unwrap(),
                hold["remaining"].as_i64().unwrap(),
                hold["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (due.as_str(), true, 2000, "OPEN"),
            (open.as_str(), false, 2000, "OPEN")
        ]
    );
}

#[tokio::test]
async fn the_open_holds_of_one_member_are_listed_and_a_list_that_was_cut_says_so() {
    let money = Money::start().await;
    let (member, other) = (
        money.member_with_balance(9000).await,
        money.member_with_balance(9000).await,
    );
    let own = new_request_id();
    held(&money, &hold_body(&own, &member, 2000, &new_member())).await;
    held(
        &money,
        &hold_body(&new_request_id(), &other, 2000, &new_member()),
    )
    .await;
    sqlx::query(
        "INSERT INTO ledger_hold \
         (hold_key, account_type, account_owner, authorized, counter_lines, expires_at, opened_by) \
         SELECT 'filler-' || n, 'WALLET', '999999', 1, '[]'::jsonb, now() + interval '1 day', 'test' \
         FROM generate_series(1, 201) n",
    )
    .execute(money.database.pool())
    .await
    .unwrap();

    let (status, of_member) = money
        .get(&format!("/ledger/open-holds?accountOwner={member}"))
        .await;
    let (_, cut) = money.get("/ledger/open-holds?accountOwner=999999").await;
    let (malformed, refused) = money.get("/ledger/open-holds?accountOwner=x").await;

    assert_eq!(status, StatusCode::OK, "{of_member}");
    assert_eq!(of_member["more"], false);
    let keys: Vec<&str> = of_member["holds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hold| hold["holdKey"].as_str().unwrap())
        .collect();
    assert_eq!(keys, [own.as_str()]);
    assert_eq!(cut["holds"].as_array().unwrap().len(), 200);
    assert_eq!(cut["more"], true);
    assert_eq!(malformed, StatusCode::BAD_REQUEST);
    assert_eq!(refused["error"], "INVALID_OWNER_OF_HOLDS");
}

#[tokio::test]
async fn a_hold_whose_owner_is_not_written_as_the_wallet_stores_it_is_refused() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let written = format!("0{member}");

    let (status, refused) = held(
        &money,
        &hold_body(&new_request_id(), &written, 3000, &new_member()),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_HOLD");
    assert_eq!(reserved_of(&money, &member).await, 0);
}
