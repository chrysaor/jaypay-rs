mod support;

use std::collections::BTreeMap;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT, banking::Banking, change_body, new_member, new_request_id,
};

const CALLER: &str = "wallet-service";

async fn used_as(money: &Money, caller: Option<&str>, request_id: &str) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}/ledger/request-ids/{request_id}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

async fn used(money: &Money, request_id: &str) -> Value {
    let (status, body) = used_as(money, Some(CALLER), request_id).await;
    assert_eq!(status, StatusCode::OK, "{request_id}: {body}");
    assert_eq!(body["requestId"], request_id, "{body}");
    body
}

async fn legacy_as(money: &Money, caller: Option<&str>, query: &str) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}/ledger/legacy-top-ups{query}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

async fn every_legacy_top_up(money: &Money, size: usize) -> BTreeMap<String, Value> {
    let mut found = BTreeMap::new();
    let mut after: Option<String> = None;
    loop {
        let query = match &after {
            Some(after) => format!("?size={size}&after={after}"),
            None => format!("?size={size}"),
        };
        let (status, page) = legacy_as(money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let items = page["topUps"].as_array().unwrap();
        assert!(items.len() <= size, "{page}");
        for item in items {
            let id = item["requestId"].as_str().unwrap().to_owned();
            assert!(found.insert(id, item.clone()).is_none(), "{page}");
        }
        match page["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => return found,
        }
    }
}

async fn every_old_top_up(money: &Money) -> Vec<String> {
    let mut found = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let query = match &after {
            Some(after) => format!("?size=2&after={after}"),
            None => "?size=2".to_owned(),
        };
        let request = money
            .client()
            .get(format!("{}/money/old-top-ups{query}", money.service))
            .header("x-jaypay-service", CALLER);
        let (status, page) = money.send(request).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        for item in page["topUps"].as_array().unwrap() {
            found.push(item["requestId"].as_str().unwrap().to_owned());
        }
        match page["next"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => return found,
        }
    }
}

async fn wallet_step(money: &Money, request_id: &str, step: &str, body: &Value) -> Value {
    let request = money
        .client()
        .post(format!(
            "{}/ledger/top-ups/{request_id}/{step}",
            money.service
        ))
        .header("x-jaypay-service", CALLER)
        .header("content-type", "application/json")
        .body(body.to_string());
    let (status, answer) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{step} {request_id}: {answer}");
    answer
}

async fn credited_by_wallet_service(money: &Money, member: &str, amount: i64) -> String {
    let request_id = new_request_id();
    wallet_step(
        money,
        &request_id,
        "credit",
        &json!({"membershipId": member, "amount": amount}),
    )
    .await;
    request_id
}

async fn recharged_by_the_saga(money: &Money, process: &Process, member: &str) -> String {
    let request_id = new_request_id();
    let (status, body) = money
        .post_json(
            "/money/increase-eda",
            &change_body(&request_id, member, "700"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    money.settle(process).await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&request_id)
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(status, "SUCCEEDED");
    request_id
}

async fn recharging() -> (Money, Process, Banking) {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
    let process = money.process().await;
    (money, process, banking)
}

async fn sql(money: &Money, statement: &'static str, request_id: &str) {
    let done = sqlx::query(statement)
        .bind(request_id)
        .execute(money.database.pool())
        .await
        .unwrap();
    assert!(done.rows_affected() > 0, "{statement} {request_id}");
}

async fn forget_the_command(money: &Money, request_id: &str) {
    sql(
        money,
        "DELETE FROM ledger_command WHERE scope = 'CHANGE' AND business_id = $1",
        request_id,
    )
    .await;
}

async fn forget_the_saga(money: &Money, request_id: &str) {
    sql(
        money,
        "DELETE FROM outlast_saga WHERE kind = 'recharge' AND id = $1",
        request_id,
    )
    .await;
}

async fn kept_before_the_ledger(
    money: &Money,
    member: &str,
    status: &str,
    in_review: bool,
) -> String {
    let request_id = new_request_id();
    kept_before_the_ledger_as(money, &request_id, member, status, in_review).await;
    request_id
}

async fn kept_before_the_ledger_as(
    money: &Money,
    request_id: &str,
    member: &str,
    status: &str,
    in_review: bool,
) {
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at, review_needed_at) \
         VALUES ($1, $2::bigint, 'INCREASE', 400, $3, timestamptz '2026-11-20 10:00:00+00', CASE WHEN $4 THEN now() END)",
    )
    .bind(request_id)
    .bind(member)
    .bind(status)
    .bind(in_review)
    .execute(money.database.pool())
    .await
    .unwrap();
}

async fn posted_by_hand(money: &Money, entry_key: &str, lines: &[(&str, &str, i64)]) {
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(entry_key)
        .execute(money.database.pool())
        .await
        .unwrap();
    for (account_type, account_owner, amount) in lines {
        sqlx::query(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ($1, $2, $3, $4)",
        )
        .bind(entry_key)
        .bind(account_type)
        .bind(account_owner)
        .bind(amount)
        .execute(money.database.pool())
        .await
        .unwrap();
    }
}

fn shown(body: &Value) -> (&str, Option<&str>, Option<&str>) {
    (
        body["use"].as_str().unwrap(),
        body["registeredIn"].as_str(),
        body["operation"].as_str(),
    )
}

fn problems(body: &Value) -> Vec<&str> {
    body["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|problem| problem.as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_top_up_wallet_service_steps_on_the_ledger_is_its_own_and_one_the_saga_ran_is_legacy() {
    let (money, process, _banking) = recharging().await;
    let member = money.member_with_balance(0).await;

    let credited = credited_by_wallet_service(&money, &member, 3000).await;
    let voided = new_request_id();
    wallet_step(
        &money,
        &voided,
        "void",
        &json!({"membershipId": member, "amount": 500}),
    )
    .await;
    let held = new_request_id();
    let refused = json!({"membershipId": member, "amount": 800, "held": "REFUSED_CHARGE"});
    wallet_step(&money, &held, "hold", &refused).await;
    let credited_from_the_hold = new_request_id();
    wallet_step(&money, &credited_from_the_hold, "hold", &refused).await;
    wallet_step(&money, &credited_from_the_hold, "credit", &refused).await;
    let recharged = recharged_by_the_saga(&money, &process, &member).await;

    let callers: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT caller FROM ledger_command WHERE scope = 'CHANGE' AND business_id = ANY($1) ORDER BY business_id",
    )
    .bind([credited.clone(), recharged.clone()])
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        callers,
        [
            Some("money-service".to_owned()),
            Some("money-service".to_owned())
        ]
    );

    for (request_id, amount, status) in [
        (&credited, 3000, "SUCCEEDED"),
        (&voided, 500, "FAILED"),
        (&held, 800, "CHARGE_REFUSED_BUT_MOVED"),
        (&credited_from_the_hold, 800, "SUCCEEDED"),
    ] {
        let body = used(&money, request_id).await;
        assert_eq!(
            shown(&body),
            ("WALLET_TOP_UP", None, Some("TOP_UP")),
            "{body}"
        );
        assert_eq!(body["openedBy"], CALLER, "{body}");
        assert_eq!(body["membershipId"], member.as_str(), "{body}");
        assert_eq!(body["amount"], amount, "{body}");
        assert_eq!(body["status"], status, "{body}");
        assert_eq!(body["changeType"], "INCREASE", "{body}");
        assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");
    }

    let body = used(&money, &recharged).await;
    assert_eq!(
        shown(&body),
        ("LEGACY_TOP_UP", Some("LEDGER_COMMAND"), Some("TOP_UP")),
        "{body}"
    );
    assert_eq!(body["openedBy"], Value::Null, "{body}");
    assert_eq!(body["membershipId"], member.as_str(), "{body}");
    assert_eq!(body["amount"], 700, "{body}");
    assert_eq!(body["status"], "SUCCEEDED", "{body}");
    assert_eq!(body["running"], false, "{body}");
    assert_eq!(body["inReview"], false, "{body}");
    assert!(body["requestedAt"].as_str().is_some(), "{body}");
    assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");

    let listed = every_legacy_top_up(&money, 1).await;
    assert_eq!(
        listed.keys().cloned().collect::<Vec<_>>(),
        std::slice::from_ref(&recharged)
    );
    assert_eq!(listed[&recharged], body);
    let old = every_old_top_up(&money).await;
    assert!(old.contains(&recharged), "{old:?}");
    for wallet in [&credited, &voided, &held, &credited_from_the_hold] {
        assert!(!old.contains(wallet), "{old:?}");
    }
}

#[tokio::test]
async fn an_id_of_another_change_answers_its_operation_alone_and_an_id_nobody_used_answers_none() {
    let money = Money::start().await;
    let member = money.member_with_balance(5000).await;
    let direct = new_request_id();
    money
        .applied("/money/increase", &direct, &member, 100)
        .await;
    let debit = new_request_id();
    money.applied("/money/decrease", &debit, &member, 200).await;
    let remittance = new_request_id();
    let (remittance_debit, remittance_credit) = (
        format!("remittance-{remittance}-decrease"),
        format!("remittance-{remittance}-increase"),
    );
    money
        .applied("/money/decrease", &remittance_debit, &member, 300)
        .await;
    let receiver = money.member_with_balance(0).await;
    money
        .applied("/money/increase", &remittance_credit, &receiver, 300)
        .await;
    let hold = new_request_id();
    let request = money
        .client()
        .post(format!("{}/ledger/holds", money.service))
        .header("x-jaypay-service", "payment-service")
        .header("content-type", "application/json")
        .body(
            json!({
                "holdKey": hold,
                "accountType": "WALLET",
                "accountOwner": member,
                "amount": 1000,
                "expiresInSeconds": 600,
                "counterLines": [
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": new_member(), "amount": 970},
                    {"accountType": "FEE_REVENUE", "amount": 30}
                ]
            })
            .to_string(),
        );
    let (status, opened) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let voided_first = new_request_id();
    let (status, body) = money
        .post_json(
            "/money/increase/void",
            &change_body(&voided_first, &member, "100"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for (request_id, operation, change_type) in [
        (&direct, Some("CREDIT"), Some("INCREASE")),
        (&debit, Some("DEBIT_TO_BANK"), Some("DECREASE")),
        (&remittance_debit, Some("DEBIT_TO_BANK"), Some("DECREASE")),
        (&remittance_credit, Some("CREDIT"), Some("INCREASE")),
        (&hold, Some("HOLD_OPEN"), None),
        (&voided_first, Some("REVERSAL"), Some("INCREASE")),
    ] {
        let body = used(&money, request_id).await;
        assert_eq!(shown(&body), ("OTHER_CHANGE", None, operation), "{body}");
        assert_eq!(body["changeType"].as_str(), change_type, "{body}");
        assert_eq!(body["membershipId"], Value::Null, "{body}");
        assert_eq!(body["amount"], Value::Null, "{body}");
        assert_eq!(body["status"], Value::Null, "{body}");
    }

    let nobody = new_request_id();
    let body = used(&money, &nobody).await;
    assert_eq!(shown(&body), ("NONE", None, None), "{body}");
    assert_eq!(body["commands"], json!([]), "{body}");

    let (status, body) = used_as(&money, Some(CALLER), "not!well-formed").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "INVALID_REQUEST_ID", "{body}");

    let shared = credited_by_wallet_service(&money, &member, 900).await;
    let (status, body) = money
        .post_json(
            "/money/increase/void",
            &change_body(&shared, &member, "900"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let body = used(&money, &shared).await;
    assert_eq!(
        shown(&body),
        ("WALLET_TOP_UP", None, Some("TOP_UP")),
        "{body}"
    );
    assert_eq!(
        body["commands"],
        json!([
            {"scope": "CHANGE", "operation": "TOP_UP"},
            {"scope": "REVERSAL", "operation": "REVERSAL"}
        ]),
        "{body}"
    );

    assert!(every_legacy_top_up(&money, 3).await.is_empty());
}

#[tokio::test]
async fn a_top_up_from_before_the_ledger_kept_commands_is_told_by_what_is_left_of_it() {
    let (money, process, _banking) = recharging().await;
    let member = money.member_with_balance(0).await;

    let without_saga = recharged_by_the_saga(&money, &process, &member).await;
    forget_the_command(&money, &without_saga).await;
    forget_the_saga(&money, &without_saga).await;
    let with_saga = recharged_by_the_saga(&money, &process, &member).await;
    forget_the_command(&money, &with_saga).await;
    let before_the_journal = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;
    let in_review = kept_before_the_ledger(&money, &member, "ROLLBACK_UNCONFIRMED", true).await;
    let direct = new_request_id();
    money
        .applied("/money/increase", &direct, &member, 100)
        .await;
    forget_the_command(&money, &direct).await;
    let debit = new_request_id();
    money.applied("/money/decrease", &debit, &member, 50).await;
    forget_the_command(&money, &debit).await;
    let remittance = new_request_id();
    let (remittance_debit, remittance_credit) = (
        format!("remittance-{remittance}-decrease"),
        format!("remittance-{remittance}-increase"),
    );
    money
        .applied("/money/decrease", &remittance_debit, &member, 30)
        .await;
    money
        .applied("/money/increase", &remittance_credit, &member, 30)
        .await;
    forget_the_command(&money, &remittance_credit).await;

    for (request_id, registered, amount) in [
        (&without_saga, "WALLET_CHANGE_ONLY", 700),
        (&with_saga, "SAGA", 700),
    ] {
        let body = used(&money, request_id).await;
        assert_eq!(
            shown(&body),
            ("LEGACY_TOP_UP", Some(registered), Some("TOP_UP")),
            "{body}"
        );
        assert_eq!(body["amount"], amount, "{body}");
        assert_eq!(body["membershipId"], member.as_str(), "{body}");
        assert_eq!(body["inReview"], false, "{body}");
        assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");
    }
    for (request_id, review) in [(&before_the_journal, false), (&in_review, true)] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "UNKNOWN", "{body}");
        assert_eq!(body["registeredIn"], Value::Null, "{body}");
        assert_eq!(body["amount"], 400, "{body}");
        assert_eq!(body["membershipId"], member.as_str(), "{body}");
        assert_eq!(body["inReview"], review, "{body}");
        assert_eq!(problems(&body), ["KIND_NOT_PROVABLE"], "{body}");
    }
    for (request_id, change_type) in [
        (&direct, "INCREASE"),
        (&debit, "DECREASE"),
        (&remittance_credit, "INCREASE"),
    ] {
        let body = used(&money, request_id).await;
        assert_eq!(shown(&body), ("OTHER_CHANGE", None, None), "{body}");
        assert_eq!(body["changeType"], change_type, "{body}");
    }

    let legacy = every_legacy_top_up(&money, 2).await;
    let mut expected = vec![
        without_saga.clone(),
        with_saga.clone(),
        before_the_journal.clone(),
        in_review.clone(),
    ];
    expected.sort();
    assert_eq!(legacy.keys().cloned().collect::<Vec<_>>(), expected);
    let mut old = every_old_top_up(&money).await;
    old.retain(|id| id != &direct);
    assert_eq!(old, expected);
}

#[tokio::test]
async fn records_that_disagree_or_are_missing_answer_neither_a_top_up_nor_none() {
    let (money, process, _banking) = recharging().await;
    let member = money.member_with_balance(0).await;
    let other = money.member_with_balance(0).await;

    let other_amount = credited_by_wallet_service(&money, &member, 3000).await;
    sql(
        &money,
        "UPDATE wallet_change SET amount = amount + 1 WHERE request_id = $1",
        &other_amount,
    )
    .await;
    let other_member = credited_by_wallet_service(&money, &member, 3000).await;
    sqlx::query("UPDATE wallet_change SET membership_id = $2::bigint WHERE request_id = $1")
        .bind(&other_member)
        .bind(&other)
        .execute(money.database.pool())
        .await
        .unwrap();
    let without_command = credited_by_wallet_service(&money, &member, 3000).await;
    forget_the_command(&money, &without_command).await;
    let without_change = new_request_id();
    sql(
        &money,
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
        &without_change,
    )
    .await;
    let opened_twice = recharged_by_the_saga(&money, &process, &member).await;
    sql(
        &money,
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
        &opened_twice,
    )
    .await;
    let unknown_version = recharged_by_the_saga(&money, &process, &member).await;
    sql(
        &money,
        "UPDATE ledger_command SET fingerprint_version = 2 WHERE scope = 'CHANGE' AND business_id = $1",
        &unknown_version,
    )
    .await;
    let journal_of_another = recharged_by_the_saga(&money, &process, &member).await;
    forget_the_command(&money, &journal_of_another).await;
    forget_the_saga(&money, &journal_of_another).await;
    sqlx::query("UPDATE wallet_change SET membership_id = $2::bigint WHERE request_id = $1")
        .bind(&journal_of_another)
        .bind(&other)
        .execute(money.database.pool())
        .await
        .unwrap();
    let unknown_status = kept_before_the_ledger(&money, &member, "SOMEWHERE", false).await;
    let failed_but_credited = recharged_by_the_saga(&money, &process, &member).await;
    sql(
        &money,
        "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = $1",
        &failed_but_credited,
    )
    .await;

    let debit_opened = new_request_id();
    money
        .applied("/money/decrease", &debit_opened, &member, 100)
        .await;
    sql(
        &money,
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
        &debit_opened,
    )
    .await;

    let cases = [
        (
            &other_amount,
            "CONTRADICTORY",
            vec!["COMMAND_CONTENT_DIFFERS", "JOURNAL_DIFFERS"],
        ),
        (
            &other_member,
            "CONTRADICTORY",
            vec!["COMMAND_CONTENT_DIFFERS", "JOURNAL_DIFFERS"],
        ),
        (&without_command, "UNKNOWN", vec!["COMMAND_MISSING"]),
        (&without_change, "UNKNOWN", vec!["CHANGE_MISSING"]),
        (
            &opened_twice,
            "CONTRADICTORY",
            vec!["OPENED_AND_RUN_BY_THE_SAGA"],
        ),
        (
            &unknown_version,
            "UNKNOWN",
            vec!["FINGERPRINT_VERSION_UNKNOWN"],
        ),
        (
            &journal_of_another,
            "CONTRADICTORY",
            vec!["JOURNAL_DIFFERS"],
        ),
        (&unknown_status, "UNKNOWN", vec!["STATUS_UNKNOWN"]),
        (
            &failed_but_credited,
            "CONTRADICTORY",
            vec!["RESULT_DIFFERS", "JOURNAL_DIFFERS"],
        ),
        (
            &debit_opened,
            "CONTRADICTORY",
            vec!["NOT_AN_INCREASE", "COMMAND_OF_ANOTHER_OPERATION"],
        ),
    ];
    for (request_id, answered, expected) in &cases {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], *answered, "{body}");
        assert_eq!(problems(&body), *expected, "{body}");
    }
    let body = used(&money, &unknown_status).await;
    assert_eq!(body["status"], "SOMEWHERE", "{body}");
    assert_eq!(body["amount"], 400, "{body}");
    let body = used(&money, &other_member).await;
    assert_eq!(body["membershipId"], other.as_str(), "{body}");
    assert_eq!(body["openedBy"], CALLER, "{body}");

    let legacy = every_legacy_top_up(&money, 2).await;
    let mut expected: Vec<String> = cases.iter().map(|(id, _, _)| (*id).clone()).collect();
    expected.sort();
    assert_eq!(legacy.keys().cloned().collect::<Vec<_>>(), expected);
    for (request_id, answered, _) in &cases {
        assert_eq!(legacy[*request_id]["use"], *answered);
    }
}

#[tokio::test]
async fn only_wallet_service_reads_the_uses_of_request_ids_and_reading_one_writes_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let credited = credited_by_wallet_service(&money, &member, 3000).await;
    let nobody = new_request_id();
    const ROWS: &str = "SELECT (SELECT count(*) FROM wallet_change) + (SELECT count(*) FROM ledger_command) \
         + (SELECT count(*) FROM ledger_top_up_opened) + (SELECT count(*) FROM ledger_entry) \
         + (SELECT count(*) FROM outlast_saga) + (SELECT count(*) FROM outlast_outbox) \
         + (SELECT count(*) FROM outlast_event) + (SELECT count(*) FROM wallet)";
    let rows = || async {
        sqlx::query_scalar::<_, i64>(ROWS)
            .fetch_one(money.database.pool())
            .await
            .unwrap()
    };
    let before = rows().await;

    for id in [&credited, &nobody] {
        let (status, refused) = used_as(&money, None, id).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "SERVICE_NOT_NAMED", "{refused}");
        let (status, refused) = used_as(&money, Some("payment-service"), id).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(
            refused["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE",
            "{refused}"
        );
    }
    let (status, refused) = legacy_as(&money, None, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "SERVICE_NOT_NAMED", "{refused}");
    let (status, refused) = legacy_as(&money, Some("payment-service"), "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE",
        "{refused}"
    );

    assert_eq!(used(&money, &nobody).await["use"], "NONE");
    assert_eq!(used(&money, &credited).await["use"], "WALLET_TOP_UP");
    let (status, page) = legacy_as(&money, Some(CALLER), "").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page, json!({"topUps": [], "next": null}));
    for query in [
        "?size=0",
        "?size=1001",
        "?size=x",
        "?after=",
        "?requestId=x",
        "?membershipId=1",
        "?after=a&after=b",
    ] {
        let (status, refused) = legacy_as(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}: {refused}");
    }

    assert_eq!(rows().await, before);
}

#[tokio::test]
async fn a_cursor_the_list_gave_is_taken_back_whatever_id_the_page_ends_on() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let from_java = format!("java top-up/{}:\u{fc}", new_request_id());
    kept_before_the_ledger_as(&money, &from_java, &member, "FAILED", false).await;
    let before = kept_before_the_ledger(&money, &member, "FAILED", false).await;
    let after = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;

    let listed = every_legacy_top_up(&money, 1).await;
    let mut expected = vec![from_java.clone(), before, after];
    expected.sort();
    let mut found: Vec<String> = listed.keys().cloned().collect();
    found.sort();
    assert_eq!(found, expected);
    assert_eq!(listed[&from_java]["use"], "UNKNOWN");

    for query in ["?after=zz", "?after=abc", "?after=ff"] {
        let (status, refused) = legacy_as(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query}: {refused}");
    }
}

#[tokio::test]
async fn a_change_alone_is_called_a_top_up_only_when_its_journal_shows_one() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let failed_credit = kept_before_the_ledger(&money, &member, "FAILED", false).await;
    let shown_by_the_journal = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;
    posted_by_hand(
        &money,
        &shown_by_the_journal,
        &[("BANK", "", 400), ("WALLET", &member, -400)],
    )
    .await;
    let shown_by_the_hold = kept_before_the_ledger(&money, &member, "FAILED", false).await;
    for key in [
        format!("held:{shown_by_the_hold}"),
        format!("released:{shown_by_the_hold}"),
    ] {
        let sign = if key.starts_with("held:") { 1 } else { -1 };
        posted_by_hand(
            &money,
            &key,
            &[
                ("BANK", "", 400 * sign),
                ("RECHARGE_SUSPENSE", &shown_by_the_hold, -400 * sign),
            ],
        )
        .await;
    }

    let body = used(&money, &failed_credit).await;
    assert_eq!(body["use"], "UNKNOWN", "{body}");
    assert_eq!(problems(&body), ["KIND_NOT_PROVABLE"], "{body}");
    assert_eq!(body["registeredIn"], Value::Null, "{body}");
    for request_id in [&shown_by_the_journal, &shown_by_the_hold] {
        let body = used(&money, request_id).await;
        assert_eq!(
            shown(&body),
            ("LEGACY_TOP_UP", Some("WALLET_CHANGE_ONLY"), Some("TOP_UP")),
            "{body}"
        );
        assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");
    }
}

#[tokio::test]
async fn only_the_entries_of_its_own_hold_are_compared_with_what_a_top_up_asked() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let refused = json!({"membershipId": member, "amount": 800, "held": "REFUSED_CHARGE"});
    let adjusted = new_request_id();
    wallet_step(&money, &adjusted, "hold", &refused).await;
    wallet_step(&money, &adjusted, "credit", &refused).await;
    posted_by_hand(
        &money,
        &format!("adjustment:{}", new_request_id()),
        &[("BANK", "", -123), ("RECHARGE_SUSPENSE", &adjusted, 123)],
    )
    .await;
    let held_otherwise = new_request_id();
    wallet_step(&money, &held_otherwise, "hold", &refused).await;
    sql(
        &money,
        "UPDATE ledger_line SET amount = amount / 2 WHERE entry_key = 'held:' || $1",
        &held_otherwise,
    )
    .await;

    let body = used(&money, &adjusted).await;
    assert_eq!(
        shown(&body),
        ("WALLET_TOP_UP", None, Some("TOP_UP")),
        "{body}"
    );
    assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");
    let body = used(&money, &held_otherwise).await;
    assert_eq!(body["use"], "CONTRADICTORY", "{body}");
    assert_eq!(problems(&body), ["JOURNAL_DIFFERS"], "{body}");
}

#[tokio::test]
async fn an_id_only_the_journal_knows_is_unknown_and_listed() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let journal_only = new_request_id();
    posted_by_hand(
        &money,
        &journal_only,
        &[("BANK", "", 500), ("WALLET", &member, -500)],
    )
    .await;
    let suspense_only = new_request_id();
    posted_by_hand(
        &money,
        &format!("held:{suspense_only}"),
        &[
            ("BANK", "", 500),
            ("RECHARGE_SUSPENSE", &suspense_only, -500),
        ],
    )
    .await;

    for request_id in [&journal_only, &suspense_only] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "UNKNOWN", "{body}");
        assert_eq!(problems(&body), ["CHANGE_MISSING"], "{body}");
    }
    let listed = every_legacy_top_up(&money, 1).await;
    let mut expected = vec![journal_only, suspense_only];
    expected.sort();
    assert_eq!(listed.keys().cloned().collect::<Vec<_>>(), expected);
}

#[tokio::test]
async fn a_recharge_failed_for_want_of_a_bank_account_is_told_by_its_ledger_command() {
    let (money, _process, banking) = recharging().await;
    let member = money.member_with_balance(0).await;
    banking.without_account(&member);
    let request_id = new_request_id();

    let mut answers = Vec::new();
    for _ in 0..2 {
        let (status, body) = money
            .post_json(
                "/money/increase-eda",
                &change_body(&request_id, &member, "700"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        answers.push(body["moneyChangingResultStatus"].as_u64());
    }
    assert_eq!(answers, [Some(2), Some(2)]);

    let body = used(&money, &request_id).await;
    assert_eq!(
        shown(&body),
        ("LEGACY_TOP_UP", Some("LEDGER_COMMAND"), Some("TOP_UP")),
        "{body}"
    );
    assert_eq!(body["status"], "FAILED", "{body}");
    assert_eq!(body["amount"], 700, "{body}");
    assert_eq!(problems(&body), Vec::<&str>::new(), "{body}");
    let entry_keys: Vec<String> = sqlx::query_scalar(
        "SELECT unnest(entry_keys) FROM ledger_command WHERE scope = 'CHANGE' AND business_id = $1",
    )
    .bind(&request_id)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    assert_eq!(entry_keys, Vec::<String>::new());
}

#[tokio::test]
async fn a_succeeded_top_up_without_its_wallet_credit_is_unknown_whatever_record_claims_it() {
    let (money, process, _banking) = recharging().await;
    let member = money.member_with_balance(0).await;
    let saga_alone = recharged_by_the_saga(&money, &process, &member).await;
    forget_the_command(&money, &saga_alone).await;
    sql(
        &money,
        "DELETE FROM ledger_line WHERE entry_key = $1",
        &saga_alone,
    )
    .await;
    sqlx::query("DELETE FROM ledger_fact WHERE entry_key = $1")
        .bind(&saga_alone)
        .execute(money.database.pool())
        .await
        .unwrap();
    sql(
        &money,
        "DELETE FROM ledger_entry WHERE entry_key = $1",
        &saga_alone,
    )
    .await;
    let held_alone = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;
    posted_by_hand(
        &money,
        &format!("held:{held_alone}"),
        &[("BANK", "", 400), ("RECHARGE_SUSPENSE", &held_alone, -400)],
    )
    .await;

    for request_id in [&held_alone, &saga_alone] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "UNKNOWN", "{body}");
        assert_eq!(body["registeredIn"], Value::Null, "{body}");
        assert_eq!(problems(&body), ["JOURNAL_MISSING"], "{body}");
    }
}

#[tokio::test]
async fn a_command_in_a_scope_this_release_does_not_know_is_unknown_and_listed() {
    let money = Money::start().await;
    let request_id = new_request_id();
    sql(
        &money,
        "INSERT INTO ledger_command (scope, business_id, operation, fingerprint, fingerprint_version, result) \
         VALUES ('A_LATER_SCOPE', $1, 'A_LATER_OPERATION', 'later', 1, 'SUCCEEDED')",
        &request_id,
    )
    .await;

    let body = used(&money, &request_id).await;
    assert_eq!(body["use"], "UNKNOWN", "{body}");
    assert_eq!(problems(&body), ["SCOPE_UNKNOWN"], "{body}");
    let listed = every_legacy_top_up(&money, 10).await;
    assert!(listed.contains_key(&request_id), "{listed:?}");
}

#[tokio::test]
async fn an_entry_the_ledger_keyed_itself_is_not_listed_and_any_other_key_is() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    for entry_key in [
        format!("adjustment:{}", new_request_id()),
        format!("opening:wallet:{}", new_request_id()),
    ] {
        posted_by_hand(
            &money,
            &entry_key,
            &[("BANK", "", 500), ("WALLET", &member, -500)],
        )
        .await;
    }
    let from_java = format!("java top-up/{}:x", new_request_id());
    posted_by_hand(
        &money,
        &from_java,
        &[("BANK", "", 500), ("WALLET", &member, -500)],
    )
    .await;

    let listed = every_legacy_top_up(&money, 10).await;
    assert_eq!(listed.keys().collect::<Vec<_>>(), vec![&from_java]);
    assert_eq!(listed[&from_java]["use"], "UNKNOWN");
}

#[tokio::test]
async fn the_hold_of_another_top_up_is_no_record_of_the_id_its_key_reads_as() {
    let money = Money::start().await;
    let held = new_request_id();
    let key_of_the_hold = format!("{held}-held");
    posted_by_hand(
        &money,
        &key_of_the_hold,
        &[("BANK", "", 500), ("RECHARGE_SUSPENSE", &held, -500)],
    )
    .await;

    assert_eq!(used(&money, &key_of_the_hold).await["use"], "NONE");
}

#[tokio::test]
async fn a_command_of_another_scope_does_not_explain_away_a_top_up_only_the_journal_shows() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let credited = new_request_id();
    posted_by_hand(
        &money,
        &credited,
        &[("BANK", "", 500), ("WALLET", &member, -500)],
    )
    .await;
    let held = new_request_id();
    posted_by_hand(
        &money,
        &format!("held:{held}"),
        &[("BANK", "", 500), ("RECHARGE_SUSPENSE", &held, -500)],
    )
    .await;
    for request_id in [&credited, &held] {
        sql(
            &money,
            "INSERT INTO ledger_command (scope, business_id, operation, fingerprint, fingerprint_version, result) \
             VALUES ('HOLD', $1, 'HOLD', 'hold', 1, 'SUCCEEDED')",
            request_id,
        )
        .await;
    }

    let listed = every_legacy_top_up(&money, 10).await;
    for request_id in [&credited, &held] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "UNKNOWN", "{body}");
        assert_eq!(problems(&body), ["CHANGE_MISSING"], "{body}");
        assert!(listed.contains_key(request_id), "{listed:?}");
    }
}

#[tokio::test]
async fn a_journal_whose_sums_leave_the_range_of_an_amount_contradicts_the_top_up() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let wrapped = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;
    sql(
        &money,
        "UPDATE wallet_change SET amount = 400 WHERE request_id = $1",
        &wrapped,
    )
    .await;
    posted_by_hand(
        &money,
        &wrapped,
        &[
            ("BANK", "", i64::MAX),
            ("BANK", "", i64::MAX),
            ("BANK", "", 402),
            ("WALLET", &member, -i64::MAX),
            ("WALLET", &member, -i64::MAX),
            ("WALLET", &member, -402),
        ],
    )
    .await;
    let held = kept_before_the_ledger(&money, &member, "SUCCEEDED", false).await;
    posted_by_hand(
        &money,
        &held,
        &[("BANK", "", 400), ("WALLET", &member, -400)],
    )
    .await;
    posted_by_hand(
        &money,
        &format!("held:{held}"),
        &[
            ("BANK", "", i64::MIN),
            ("RECHARGE_SUSPENSE", &held, i64::MIN),
        ],
    )
    .await;

    for request_id in [&wrapped, &held] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "CONTRADICTORY", "{body}");
        assert!(problems(&body).contains(&"JOURNAL_DIFFERS"), "{body}");
    }
}

#[tokio::test]
async fn an_id_without_a_change_is_unknown_only_where_the_list_names_it() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let not_from_the_bank = new_request_id();
    posted_by_hand(
        &money,
        &not_from_the_bank,
        &[("ADJUSTMENTS", "", 500), ("WALLET", &member, -500)],
    )
    .await;
    let named_by_a_hold = new_request_id();
    posted_by_hand(
        &money,
        &named_by_a_hold,
        &[("ADJUSTMENTS", "", 500), ("WALLET", &member, -500)],
    )
    .await;
    sql(
        &money,
        "INSERT INTO ledger_command (scope, business_id, operation, fingerprint, fingerprint_version, result) \
         VALUES ('HOLD', $1, 'HOLD', 'hold', 1, 'SUCCEEDED')",
        &named_by_a_hold,
    )
    .await;

    let listed = every_legacy_top_up(&money, 10).await;
    for request_id in [&not_from_the_bank, &named_by_a_hold] {
        let body = used(&money, request_id).await;
        assert_eq!(body["use"], "OTHER_CHANGE", "{body}");
        assert!(!listed.contains_key(request_id), "{listed:?}");
    }
}
