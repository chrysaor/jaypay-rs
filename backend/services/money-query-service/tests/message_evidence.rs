mod support;

use jaypay_common::instant::parse;
use money_query_service::{
    KEEP_HANDLED_RECHARGES, application::RegionTotalUseCases, forget_handled_recharges,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{MoneyQuery, address_of, member, with_id};
use time::OffsetDateTime;
use uuid::Uuid;

async fn evidence(query: &MoneyQuery, message_id: &str) -> (StatusCode, Value) {
    let (status, body) = query
        .answer(&format!("/money/query/messages/{message_id}"))
        .await;
    (status, serde_json::from_str(&body).unwrap())
}

async fn add_what_waits(query: &MoneyQuery) {
    sqlx::query(
        "UPDATE recharge_waiting_for_address SET tried_at = tried_at - interval '1 minute' \
         WHERE tried_at IS NOT NULL",
    )
    .execute(query.database.pool())
    .await
    .unwrap();
    query.totals.add_waiting().await.unwrap();
}

fn recharge_of(message_id: &str, payer: &str) -> String {
    with_id(message_id, payer, 3000, OffsetDateTime::now_utc())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_counted_in_the_total_is_applied_with_the_time_it_was_received() {
    let query = MoneyQuery::start().await;
    let message_id = Uuid::new_v4().to_string();
    query.send(&recharge_of(&message_id, &member())).await;

    let (status, answer) = evidence(&query, &message_id).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["messageId"], message_id.as_str());
    assert_eq!(answer["state"], "APPLIED", "{answer}");
    assert!(
        parse(answer["appliedAt"].as_str().unwrap()).is_some(),
        "{answer}"
    );
    assert_eq!(answer["parked"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_kept_for_an_address_waits_until_it_is_added_to_the_total_of_that_address() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let message_id = Uuid::new_v4().to_string();
    query.membership.unknown(&payer);
    query.send(&recharge_of(&message_id, &payer)).await;

    let waiting = evidence(&query, &message_id).await.1;
    query.membership.known(&payer);
    add_what_waits(&query).await;
    let added = evidence(&query, &message_id).await.1;

    assert_eq!(waiting["state"], "WAITING", "{waiting}");
    assert_eq!(added["state"], "WAITING_APPLIED", "{added}");
    assert_eq!(added["addedTo"], address_of(&payer).as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_a_person_closed_is_closed_with_its_code_and_reference_and_is_corroborated_only_when_the_total_holds_it()
 {
    let query = MoneyQuery::start().await;
    let payer = member();
    let closed_by_a_person = Uuid::new_v4().to_string();
    query.membership.unknown(&payer);
    query.send(&recharge_of(&closed_by_a_person, &payer)).await;
    let (status, _) = query
        .close(
            &closed_by_a_person,
            Some("kim"),
            &json!({"reason": "The member left", "reasonCode": "OTHER", "reference": "TICKET-7"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let counted = Uuid::new_v4().to_string();
    query.send(&recharge_of(&counted, &member())).await;
    sqlx::query(
        "INSERT INTO recharge_waiting_for_address (message_id, recharging_request_id, membership_id, amount, \
         recharged_at, reason, closed_at, closed_by, closed_code, closed_note) \
         VALUES ($1::uuid, 'r', 'm', 1, now(), 'MEMBER_NOT_FOUND', now(), 'money-query-service', 'ALREADY_COUNTED', 'held')",
    )
    .bind(&counted)
    .execute(query.database.pool())
    .await
    .unwrap();

    let by_a_person = evidence(&query, &closed_by_a_person).await.1;
    let already_counted = evidence(&query, &counted).await.1;
    sqlx::query("DELETE FROM outlast_inbox WHERE message_id = $1::uuid")
        .bind(&counted)
        .execute(query.database.pool())
        .await
        .unwrap();
    let counted_without_a_receipt = evidence(&query, &counted).await.1;

    assert_eq!(by_a_person["state"], "CLOSED", "{by_a_person}");
    assert_eq!(by_a_person["closedCode"], "OTHER");
    assert_eq!(by_a_person["closedReference"], "TICKET-7");
    assert_eq!(by_a_person["corroborated"], false);
    assert_eq!(already_counted["state"], "CLOSED", "{already_counted}");
    assert_eq!(already_counted["closedCode"], "ALREADY_COUNTED");
    assert_eq!(already_counted["corroborated"], true);
    assert_eq!(counted_without_a_receipt["corroborated"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_no_record_names_any_more_is_unknown_and_never_counted_as_applied() {
    let query = MoneyQuery::start().await;
    let message_id = Uuid::new_v4().to_string();
    query.send(&recharge_of(&message_id, &member())).await;
    sqlx::query("UPDATE outlast_inbox SET received_at = now() - interval '31 days'")
        .execute(query.database.pool())
        .await
        .unwrap();
    forget_handled_recharges(query.database.pool(), KEEP_HANDLED_RECHARGES)
        .await
        .unwrap();

    let forgotten = evidence(&query, &message_id).await.1;
    let never_seen = evidence(&query, &Uuid::new_v4().to_string()).await.1;
    let (not_an_id, refused) = evidence(&query, "not-an-id").await;

    assert_eq!(forgotten["state"], "UNKNOWN", "{forgotten}");
    assert_eq!(never_seen["state"], "UNKNOWN", "{never_seen}");
    assert_eq!(not_an_id, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "MESSAGE_ID_INVALID");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_an_open_parked_record_holds_is_shown_as_parked_until_the_record_ends() {
    let query = MoneyQuery::start().await;
    let message_id = Uuid::new_v4().to_string();
    query.park(7, &recharge_of(&message_id, &member())).await;

    let parked = evidence(&query, &message_id).await.1;
    sqlx::query(
        "UPDATE kafka_parked_record SET ended_at = now(), ended_how = 'CLOSED', ended_by = 'kim', \
         ended_code = 'OTHER', ended_note = 'n'",
    )
    .execute(query.database.pool())
    .await
    .unwrap();
    let ended = evidence(&query, &message_id).await.1;

    assert_eq!(parked["state"], "UNKNOWN", "{parked}");
    assert_eq!(parked["parked"], true, "{parked}");
    assert_eq!(ended["parked"], false, "{ended}");
}
