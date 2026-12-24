mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, TEST_TIMEOUT, banking::Banking, change_body, new_member, new_request_id};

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
    .execute(money.owner.pool())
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
    .execute(money.owner.pool())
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
    .execute(money.owner.pool())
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
    .execute(money.owner.pool())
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
        .execute(money.owner.pool())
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

fn drain(counted: Value, starts_top_ups: bool) -> Value {
    let mut drain = json!({
        "version": 2, "running": 0, "inReview": 0, "unsettled": 0, "held": 0, "refunds": 0,
        "messages": 0, "deadlines": 0, "approvals": 0, "setAside": 0, "notices": 0, "unknown": 0,
        "startsTopUps": starts_top_ups,
    });
    for (name, count) in counted.as_object().unwrap() {
        drain[name] = count.clone();
    }
    let nothing_left = drain
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, count)| name.as_str() != "version" && count.is_i64())
        .all(|(_, count)| count == 0);
    drain["drained"] = json!(!starts_top_ups && nothing_left && drain["version"] == 2);
    drain
}

async fn drain_now(money: &Money) -> Value {
    let (status, page) = old_top_ups(money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page["drain"].clone()
}

#[tokio::test]
async fn the_page_tells_from_one_snapshot_what_money_service_has_left_of_its_top_ups() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;

    assert_eq!(drain_now(&money).await, drain(json!({}), true));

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
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES (gen_random_uuid(), 'running', 'request-firm-banking', '{}'), (gen_random_uuid(), 'running', 'ledger-entry-posted', '{}')",
        "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) VALUES (gen_random_uuid(), 'durably-saga:recharge', '\"running\"', now(), now()), (gen_random_uuid(), 'durably-saga:recharge', '\"in-review\"', now(), now())",
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) VALUES ('RESOLVE_RECHARGE_REVIEW', 'in-review', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING'), ('RESOLVE_RECHARGE_REVIEW', 'old', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'CARRIED_OUT'), ('LEDGER_ADJUSTMENT', 'x', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING')",
    ] {
        money.execute(sql).await;
    }
    assert_eq!(of_wallet_service, "of-wallet");

    let (status, page) = old_top_ups(&money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["drain"],
        drain(
            json!({"running": 1, "inReview": 1, "messages": 1, "deadlines": 2, "approvals": 1}),
            true
        )
    );
    assert_eq!(page["startsTopUps"], true);

    for sql in [
        "UPDATE outlast_saga SET ended_at = now()",
        "UPDATE wallet_change SET status = 'FAILED' WHERE request_id IN ('running', 'in-review')",
        "DELETE FROM outlast_outbox WHERE kind = 'request-firm-banking'",
        "DELETE FROM outlast_deadline",
        "UPDATE approval_request SET status = 'CARRIED_OUT' WHERE subject = 'in-review'",
        "UPDATE top_up_admission SET closed_at = now(), closed_by = 'test'",
    ] {
        money.execute(sql).await;
    }

    let (status, page) = old_top_ups(&money, Some(CALLER), "?size=1").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["drain"], drain(json!({}), false));
    assert_eq!(page["drain"]["drained"], true);
    assert_eq!(page["startsTopUps"], false);
}

struct Left {
    what: &'static str,
    counted_as: &'static str,
    made_by: &'static str,
    gone_by: &'static str,
}

#[tokio::test]
async fn each_kind_of_work_left_of_an_old_top_up_keeps_money_service_from_being_drained() {
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    change(&money, &member, "legacy-settled", "INCREASE", "SUCCEEDED").await;
    assert_eq!(drain_now(&money).await, drain(json!({}), false));
    let cases = [
        Left {
            what: "a notice set aside and not sent again",
            counted_as: "setAside",
            made_by: "INSERT INTO wallet_recharged_set_aside (message_id, request_id, membership_id, payload, attempts) \
                      VALUES (gen_random_uuid(), 'legacy-settled', '1', '{}', 3)",
            gone_by: "UPDATE wallet_recharged_set_aside SET sent_again_at = now()",
        },
        Left {
            what: "a notice of the release before waiting to be sent",
            counted_as: "notices",
            made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                      VALUES (gen_random_uuid(), 'wallet-recharged:1', 'wallet-recharged', '{}')",
            gone_by: "DELETE FROM outlast_outbox",
        },
        Left {
            what: "a notice a sender holds the lease of",
            counted_as: "notices",
            made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload, attempts, lease_token, lease_until) \
                      VALUES (gen_random_uuid(), 'wallet-recharged:1', 'wallet-recharged', '{}', 1, gen_random_uuid(), now() + interval '1 hour')",
            gone_by: "DELETE FROM outlast_outbox",
        },
        Left {
            what: "a notice that waits to be sent again later",
            counted_as: "notices",
            made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload, attempts, available_at, last_error) \
                      VALUES (gen_random_uuid(), 'wallet-recharged:1', 'wallet-recharged', '{}', 4, now() + interval '1 hour', 'kafka')",
            gone_by: "DELETE FROM outlast_outbox",
        },
        Left {
            what: "a step whose key is no top-up",
            counted_as: "messages",
            made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                      VALUES (gen_random_uuid(), 'no-such-top-up', 'rollback-firm-banking', '{}')",
            gone_by: "DELETE FROM outlast_outbox",
        },
        Left {
            what: "a deadline that failed",
            counted_as: "deadlines",
            made_by: "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at, attempts, failed_at) \
                      VALUES (gen_random_uuid(), 'durably-saga:recharge', '{\"not\": \"a request id\"}', now(), now(), 10, now())",
            gone_by: "DELETE FROM outlast_deadline",
        },
        Left {
            what: "a saga that has not ended",
            counted_as: "running",
            made_by: "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', 'no-such-top-up', '\"Recharged\"', 1)",
            gone_by: "DELETE FROM outlast_saga",
        },
        Left {
            what: "a waiting approval of the resolution of a review",
            counted_as: "approvals",
            made_by: "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
                      VALUES ('RESOLVE_RECHARGE_REVIEW', 'legacy-settled', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING')",
            gone_by: "DELETE FROM approval_request",
        },
        Left {
            what: "an approved resolution of a review not carried out",
            counted_as: "approvals",
            made_by: "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status, approved_at) \
                      VALUES ('RESOLVE_RECHARGE_REVIEW', 'legacy-settled', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'APPROVED', now())",
            gone_by: "DELETE FROM approval_request",
        },
        Left {
            what: "a pending top-up whose saga ended",
            counted_as: "unsettled",
            made_by: "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                      VALUES ('legacy-pending', 1, 'INCREASE', 1000, 'PENDING', now()); \
                      INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('recharge', 'legacy-pending', '\"Failed\"', 1, now())",
            gone_by: "UPDATE wallet_change SET status = 'FAILED' WHERE request_id = 'legacy-pending'; DELETE FROM outlast_saga",
        },
        Left {
            what: "a held top-up no review was marked for",
            counted_as: "unsettled",
            made_by: "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                      VALUES ('legacy-unmarked', 1, 'INCREASE', 1000, 'CHARGE_REFUSED_BUT_MOVED', now())",
            gone_by: "UPDATE wallet_change SET status = 'SUCCEEDED' WHERE request_id = 'legacy-unmarked'",
        },
        Left {
            what: "a settled top-up whose suspense still holds money",
            counted_as: "held",
            made_by: "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('held:legacy-settled', now()); \
                      INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                      VALUES ('held:legacy-settled', 'BANK', '', 1000), ('held:legacy-settled', 'RECHARGE_SUSPENSE', 'legacy-settled', -1000)",
            gone_by: "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('released:legacy-settled', now()); \
                      INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
                      VALUES ('released:legacy-settled', 'RECHARGE_SUSPENSE', 'legacy-settled', 1000), ('released:legacy-settled', 'BANK', '', -1000)",
        },
        Left {
            what: "a message of a kind money-service does not know",
            counted_as: "unknown",
            made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES (gen_random_uuid(), 'k', 'a-kind-of-a-later-release', '{}')",
            gone_by: "DELETE FROM outlast_outbox",
        },
        Left {
            what: "a deadline of a kind money-service does not know",
            counted_as: "unknown",
            made_by: "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) VALUES (gen_random_uuid(), 'recharge', '\"legacy-settled\"', now(), now())",
            gone_by: "DELETE FROM outlast_deadline",
        },
        Left {
            what: "a saga of a kind money-service does not know",
            counted_as: "unknown",
            made_by: "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('a-later-saga', 'x', '{}', 1)",
            gone_by: "DELETE FROM outlast_saga",
        },
    ];
    for case in cases {
        money.execute(case.made_by).await;
        assert_eq!(
            drain_now(&money).await,
            drain(json!({ case.counted_as: 1 }), false),
            "{}",
            case.what
        );
        money.execute(case.gone_by).await;
        assert_eq!(
            drain_now(&money).await,
            drain(json!({}), false),
            "{} is gone",
            case.what
        );
    }
}

#[tokio::test]
async fn a_refund_the_bank_did_not_answer_is_counted_only_while_its_review_is_open() {
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    change(&money, &member, "legacy-settled", "INCREASE", "SUCCEEDED").await;
    change(
        &money,
        &member,
        "legacy-held",
        "INCREASE",
        "ROLLBACK_UNCONFIRMED",
    )
    .await;
    let asked = |request_id: &str, observed: &str| {
        format!(
            "INSERT INTO review_action (request_id, action, outcome, reason, staff, reason_code, observed) \
             VALUES ('{request_id}', 'ASK_AGAIN', '{observed}', 'r', 'a', 'OTHER', '{observed}')"
        )
    };
    money.execute(&asked("legacy-settled", "REFUSED")).await;
    money.execute(&asked("legacy-settled", "REQUESTED")).await;
    money.execute(&asked("legacy-held", "REQUESTED")).await;

    assert_eq!(
        drain_now(&money).await,
        drain(json!({"unsettled": 1}), false),
        "a settled review whose last refund asked was not answered does not keep money-service from being drained"
    );

    money
        .execute(
            "UPDATE wallet_change SET review_needed_at = now() WHERE request_id = 'legacy-held'",
        )
        .await;
    assert_eq!(
        drain_now(&money).await,
        drain(json!({"inReview": 1, "refunds": 1}), false),
        "an open review whose last refund asked was not answered keeps it"
    );

    money.execute(&asked("legacy-held", "FINISHED")).await;
    assert_eq!(
        drain_now(&money).await,
        drain(json!({"inReview": 1}), false)
    );
}

#[tokio::test]
async fn only_the_first_and_the_last_page_of_every_old_top_up_tell_what_is_left() {
    let money = Money::start_after_the_handover().await;
    let member = new_member();
    for request_id in ["legacy-1", "legacy-2", "legacy-3"] {
        change(&money, &member, request_id, "INCREASE", "SUCCEEDED").await;
    }
    let read = async |query: &str| {
        let (status, page) = old_top_ups(&money, Some(CALLER), query).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["startsTopUps"], false, "{query}");
        page
    };

    let first = read("?size=1").await;
    assert_eq!(first["next"], "legacy-1");
    assert_eq!(first["drain"], drain(json!({}), false));
    let middle = read("?size=1&after=legacy-1").await;
    assert_eq!(middle["next"], "legacy-2");
    assert_eq!(middle["drain"], Value::Null);
    let last = read("?size=1&after=legacy-2").await;
    assert_eq!(last["next"], Value::Null);
    assert_eq!(last["drain"], drain(json!({}), false));

    let one = read("?requestId=legacy-2").await;
    assert_eq!(ids(&one), ["legacy-2"]);
    assert_eq!(one["requestIdTaken"], true);
    assert_eq!(one["drain"], Value::Null);
    let of_member = read(&format!("?membershipId={member}")).await;
    assert_eq!(of_member["drain"], Value::Null);
}

#[tokio::test]
async fn the_facts_and_notices_of_today_and_the_top_ups_wallet_service_opened_do_not_keep_money_service_from_being_drained()
 {
    let money = Money::start_after_the_handover().await;
    for sql in [
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) VALUES (gen_random_uuid(), 'entry', 'ledger-entry-posted', '{}')",
        "INSERT INTO outlast_event (event_id, stream_kind, stream_id, version, event_type, payload, metadata) \
         VALUES (gen_random_uuid(), 'wallet', '1', 1, 'wallet-charged-from-bank', '{\"requestId\": \"new\", \"amount\": 1000}', '{\"toldFrom\": \"events\"}')",
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at, review_needed_at) \
         VALUES ('of-wallet-pending', 1, 'INCREASE', 1000, 'PENDING', now(), NULL), \
                ('of-wallet-held', 1, 'INCREASE', 1000, 'CHARGE_REFUSED_BUT_MOVED', now(), now()), \
                ('of-wallet-voided', 1, 'INCREASE', 1000, 'VOIDED', now(), NULL), \
                ('remittance-1-credit', 1, 'INCREASE', 1000, 'SUCCEEDED', now(), NULL), \
                ('legacy-failed', 1, 'INCREASE', 1000, 'FAILED', now(), NULL)",
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ('of-wallet-pending', 'wallet-service'), ('of-wallet-held', 'wallet-service'), ('of-wallet-voided', 'wallet-service')",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('held:of-wallet-held', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ('held:of-wallet-held', 'BANK', '', 1000), ('held:of-wallet-held', 'RECHARGE_SUSPENSE', 'of-wallet-held', -1000)",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('held:of-wallet-voided', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ('held:of-wallet-voided', 'BANK', '', 1000), ('held:of-wallet-voided', 'RECHARGE_SUSPENSE', 'of-wallet-voided', -1000)",
        "INSERT INTO outlast_saga (kind, id, state, version, ended_at) VALUES ('recharge', 'legacy-failed', '\"Failed\"', 1, now())",
        "INSERT INTO wallet_recharged_set_aside (message_id, request_id, membership_id, payload, attempts, sent_again_at) \
         VALUES (gen_random_uuid(), 'legacy-failed', '1', '{}', 3, now())",
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
         VALUES ('RESOLVE_RECHARGE_REVIEW', 'legacy-failed', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'CARRIED_OUT')",
    ] {
        money.execute(sql).await;
    }

    let left = drain_now(&money).await;

    assert_eq!(left, drain(json!({}), false));
    assert_eq!(left["drained"], true);
}

#[tokio::test]
async fn a_top_up_money_service_starts_is_counted_by_the_kinds_its_workers_take() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
    let member = money.member_with_balance(0).await;
    let (status, body) = money
        .post_json(
            "/money/increase-eda",
            &change_body(&new_request_id(), &member, "700"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (messages, deadlines): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM outlast_outbox), (SELECT count(*) FROM outlast_deadline)",
    )
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    assert_eq!((messages, deadlines), (1, 1));

    assert_eq!(
        drain_now(&money).await,
        drain(json!({"running": 1, "messages": 1, "deadlines": 1}), true)
    );
}
