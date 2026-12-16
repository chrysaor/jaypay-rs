mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, change_body, new_member, new_request_id};

const CALLER: &str = "wallet-service";

async fn change(
    money: &Money,
    member: &str,
    request_id: &str,
    change_type: &str,
    status: &str,
) -> String {
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ($1, $2::bigint, $3, 1000, $4, timestamptz '2026-11-30 10:00:00.123+00')",
    )
    .bind(request_id)
    .bind(member)
    .bind(change_type)
    .bind(status)
    .execute(money.database.pool())
    .await
    .unwrap();
    request_id.to_owned()
}

async fn saga(money: &Money, request_id: &str, ended: bool) {
    sqlx::query(
        "INSERT INTO outlast_saga (kind, id, state, version, ended_at) \
         VALUES ('recharge', $1, '\"Recharged\"', 1, CASE WHEN $2 THEN now() END)",
    )
    .bind(request_id)
    .bind(ended)
    .execute(money.database.pool())
    .await
    .unwrap();
}

async fn old_top_ups(money: &Money, caller: Option<&str>, query: &str) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .get(format!("{}/money/old-top-ups{query}", money.service));
    if let Some(caller) = caller {
        request = request.header("x-jaypay-service", caller);
    }
    money.send(request).await
}

fn ids(page: &Value) -> Vec<&str> {
    page["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| top_up["requestId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn after_the_handover_a_new_top_up_is_refused_and_a_repeat_answers_the_one_that_was_started()
{
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    let started = change(
        &money,
        &member,
        &format!("started-{}", new_request_id()),
        "INCREASE",
        "PENDING",
    )
    .await;

    let new = new_request_id();
    let (status, refused) = money
        .post_json("/money/increase-eda", &change_body(&new, &member, "1000"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UPS_MOVED", "{refused}");
    let recorded: i64 =
        sqlx::query_scalar("SELECT count(*) FROM wallet_change WHERE request_id = $1")
            .bind(&new)
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(recorded, 0);
    let sagas: i64 = sqlx::query_scalar("SELECT count(*) FROM outlast_saga WHERE id = $1")
        .bind(&new)
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(sagas, 0);

    let (status, repeated) = money
        .post_json(
            "/money/increase-eda",
            &change_body(&started, &member, "1000"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    assert_eq!(repeated["moneyChangingRequestId"], started.as_str());
    assert_eq!(repeated["moneyChangingResultStatus"], 0);

    let (status, reused) = money
        .post_json(
            "/money/increase-eda",
            &change_body(&started, &member, "1001"),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{reused}");
    assert_eq!(reused["error"], "REQUEST_ID_REUSED", "{reused}");
}

#[tokio::test]
async fn the_old_top_ups_are_the_listed_top_ups_that_wallet_service_did_not_open_in_the_order_of_their_ids()
 {
    let money = Money::start_after_the_handover().await;
    let (member, other) = (new_member(), new_member());
    let run = new_request_id();
    let done = change(
        &money,
        &member,
        &format!("a-{run}"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    let running = change(&money, &other, &format!("b-{run}"), "INCREASE", "PENDING").await;
    let in_review = change(
        &money,
        &member,
        &format!("c-{run}"),
        "INCREASE",
        "ROLLBACK_UNCONFIRMED",
    )
    .await;
    saga(&money, &done, true).await;
    saga(&money, &running, false).await;
    saga(&money, &in_review, true).await;
    change(
        &money,
        &member,
        &format!("d-{run}"),
        "DECREASE",
        "SUCCEEDED",
    )
    .await;
    change(&money, &member, &format!("e-{run}"), "INCREASE", "VOIDED").await;
    change(
        &money,
        &member,
        &format!("remittance-{run}-increase"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    let opened = change(
        &money,
        &member,
        &format!("f-{run}"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    sqlx::query(
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
    )
    .bind(&opened)
    .execute(money.database.pool())
    .await
    .unwrap();

    let (status, first) = old_top_ups(&money, Some(CALLER), "?size=2").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(ids(&first), [done.as_str(), running.as_str()]);
    assert_eq!(
        first["topUps"][0],
        json!({
            "requestId": done,
            "membershipId": member,
            "amount": 1000,
            "status": "SUCCEEDED",
            "requestedAt": "2026-11-30T10:00:00.123Z",
            "running": false,
            "inReview": false,
        })
    );
    assert_eq!(first["topUps"][1]["membershipId"], other.as_str());
    assert_eq!(first["topUps"][1]["running"], true);
    assert_eq!(first["next"], running.as_str());
    assert_eq!(first["startsTopUps"], false);

    let (status, second) =
        old_top_ups(&money, Some(CALLER), &format!("?size=2&after={running}")).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(ids(&second), [in_review.as_str()]);
    assert_eq!(second["topUps"][0]["status"], "ROLLBACK_UNCONFIRMED");
    assert_eq!(second["topUps"][0]["running"], false);
    assert_eq!(second["next"], Value::Null);

    let (status, one) = old_top_ups(&money, Some(CALLER), &format!("?requestId={running}")).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(ids(&one), [running.as_str()]);
    let (status, none) = old_top_ups(&money, Some(CALLER), &format!("?requestId={opened}")).await;
    assert_eq!(status, StatusCode::OK, "{none}");
    assert!(ids(&none).is_empty(), "{none}");
}

#[tokio::test]
async fn only_wallet_service_reads_the_old_top_ups_and_a_page_it_cannot_read_is_refused() {
    let money = Money::start_after_the_handover().await;

    let (status, unnamed) = old_top_ups(&money, None, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{unnamed}");
    let (status, other) = old_top_ups(&money, Some("payment-service"), "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{other}");
    assert_eq!(other["error"], "TOP_UPS_NOT_FOR_THIS_SERVICE", "{other}");

    for query in ["?size=0", "?size=1001", "?size=x", "?after=", "?requestId="] {
        let (status, refused) = old_top_ups(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query} {refused}");
    }
}

#[tokio::test]
async fn before_the_handover_the_old_top_ups_say_that_money_service_still_starts_top_ups() {
    let money = Money::start().await;

    let (status, page) = old_top_ups(&money, Some(CALLER), "").await;

    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["startsTopUps"], true);
}

#[tokio::test]
async fn a_request_id_any_change_of_money_service_used_is_taken_and_one_wallet_service_opened_is_not()
 {
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    let run = new_request_id();
    let top_up = change(&money, &member, &format!("a-{run}"), "INCREASE", "FAILED").await;
    let spent = change(
        &money,
        &member,
        &format!("b-{run}"),
        "DECREASE",
        "SUCCEEDED",
    )
    .await;
    let voided = change(&money, &member, &format!("c-{run}"), "INCREASE", "VOIDED").await;
    let received = change(
        &money,
        &member,
        &format!("remittance-{run}-increase"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    let opened = change(
        &money,
        &member,
        &format!("d-{run}"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    sqlx::query(
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
    )
    .bind(&opened)
    .execute(money.database.pool())
    .await
    .unwrap();
    let only_a_saga = format!("e-{run}");
    saga(&money, &only_a_saga, true).await;

    for (request_id, listed, taken) in [
        (&top_up, true, true),
        (&spent, false, true),
        (&voided, false, true),
        (&received, false, true),
        (&only_a_saga, false, true),
        (&opened, false, false),
        (&format!("f-{run}"), false, false),
    ] {
        let (status, one) =
            old_top_ups(&money, Some(CALLER), &format!("?requestId={request_id}")).await;
        assert_eq!(status, StatusCode::OK, "{one}");
        assert_eq!(ids(&one).len(), usize::from(listed), "{one}");
        assert_eq!(one["requestIdTaken"], taken, "{request_id} {one}");
    }
    let (_, page) = old_top_ups(&money, Some(CALLER), "").await;
    assert_eq!(page["requestIdTaken"], false, "{page}");
}

#[tokio::test]
async fn the_old_top_ups_of_one_member_are_read_by_themselves_a_page_at_a_time() {
    let money = Money::start_after_the_handover().await;
    let (member, other) = (new_member(), new_member());
    let run = new_request_id();
    let first = change(
        &money,
        &member,
        &format!("a-{run}"),
        "INCREASE",
        "SUCCEEDED",
    )
    .await;
    change(&money, &other, &format!("b-{run}"), "INCREASE", "PENDING").await;
    let second = change(
        &money,
        &member,
        &format!("c-{run}"),
        "INCREASE",
        "ROLLBACK_UNCONFIRMED",
    )
    .await;

    let (status, page) = old_top_ups(
        &money,
        Some(CALLER),
        &format!("?membershipId={member}&size=1"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), [first.as_str()]);
    assert_eq!(page["next"], first.as_str());
    let (status, rest) = old_top_ups(
        &money,
        Some(CALLER),
        &format!("?membershipId={member}&size=1&after={first}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_eq!(ids(&rest), [second.as_str()]);
    assert_eq!(rest["next"], Value::Null);

    for query in [
        "?membershipId=".to_owned(),
        "?membershipId=x".to_owned(),
        format!("?membershipId={member}&membershipId={member}"),
        format!("?membershipId={member}&requestId={first}"),
    ] {
        let (status, refused) = old_top_ups(&money, Some(CALLER), &query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query} {refused}");
        assert_eq!(refused["error"], "INVALID_PAGE", "{query} {refused}");
    }
}

#[tokio::test]
async fn an_old_top_up_is_in_review_only_while_a_review_of_money_service_can_settle_it() {
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    let run = new_request_id();
    let in_review = change(
        &money,
        &member,
        &format!("a-{run}"),
        "INCREASE",
        "ROLLBACK_UNCONFIRMED",
    )
    .await;
    let never_marked = change(
        &money,
        &member,
        &format!("b-{run}"),
        "INCREASE",
        "CHARGE_REFUSED_BUT_MOVED",
    )
    .await;
    let settled = change(&money, &member, &format!("c-{run}"), "INCREASE", "FAILED").await;
    sqlx::query("UPDATE wallet_change SET review_needed_at = now() WHERE request_id IN ($1, $2)")
        .bind(&in_review)
        .bind(&settled)
        .execute(money.database.pool())
        .await
        .unwrap();

    let (status, page) =
        old_top_ups(&money, Some(CALLER), &format!("?membershipId={member}")).await;

    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        ids(&page),
        [in_review.as_str(), never_marked.as_str(), settled.as_str()]
    );
    let marked: Vec<&Value> = page["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| &top_up["inReview"])
        .collect();
    assert_eq!(marked, [&json!(true), &json!(false), &json!(false)]);
}

#[tokio::test]
async fn the_page_tells_from_one_snapshot_what_money_service_has_left_of_its_top_ups() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;

    let (status, page) = old_top_ups(&money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["drain"],
        json!({
            "running": 0, "inReview": 0, "messages": 0, "deadlines": 0, "approvals": 0,
            "startsTopUps": true, "drained": false
        })
    );

    let running = change(&money, &member, "running", "INCREASE", "PENDING").await;
    saga(&money, &running, false).await;
    let in_review = change(
        &money,
        &member,
        "in-review",
        "INCREASE",
        "ROLLBACK_UNCONFIRMED",
    )
    .await;
    saga(&money, &in_review, true).await;
    let of_wallet_service = change(
        &money,
        &member,
        "of-wallet",
        "INCREASE",
        "CHARGE_REFUSED_BUT_MOVED",
    )
    .await;
    for sql in [
        "UPDATE wallet_change SET review_needed_at = now() WHERE request_id IN ('in-review', 'of-wallet')",
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ('of-wallet', 'wallet-service')",
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES (gen_random_uuid(), 'running', 'charge', '{}'), (gen_random_uuid(), 'of-wallet', 'charge', '{}'), (gen_random_uuid(), 'running', 'ledger-entry-posted', '{}')",
        "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) VALUES (gen_random_uuid(), 'recharge', '\"running\"', now(), now()), (gen_random_uuid(), 'recharge', '\"in-review\"', now(), now()), (gen_random_uuid(), 'other', '\"of-wallet\"', now(), now())",
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) VALUES ('RESOLVE_RECHARGE_REVIEW', 'in-review', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING'), ('RESOLVE_RECHARGE_REVIEW', 'old', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'CARRIED_OUT'), ('LEDGER_ADJUSTMENT', 'x', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING')",
    ] {
        money.execute(sql).await;
    }
    assert_eq!(of_wallet_service, "of-wallet");

    let (status, page) = old_top_ups(&money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["drain"],
        json!({
            "running": 1, "inReview": 1, "messages": 1, "deadlines": 2, "approvals": 1,
            "startsTopUps": true, "drained": false
        })
    );
    assert_eq!(page["startsTopUps"], true);

    for sql in [
        "UPDATE outlast_saga SET ended_at = now()",
        "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'in-review'",
        "DELETE FROM outlast_outbox WHERE kind = 'charge' AND key = 'running'",
        "DELETE FROM outlast_deadline WHERE kind = 'recharge'",
        "UPDATE approval_request SET status = 'CARRIED_OUT' WHERE subject = 'in-review'",
        "UPDATE top_up_admission SET closed_at = now(), closed_by = 'test'",
    ] {
        money.execute(sql).await;
    }

    let (status, page) = old_top_ups(&money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["drain"],
        json!({
            "running": 0, "inReview": 0, "messages": 0, "deadlines": 0, "approvals": 0,
            "startsTopUps": false, "drained": true
        })
    );
    assert_eq!(page["startsTopUps"], false);
}
