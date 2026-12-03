mod support;

use jaypay_common::consumer::{Handler, Retry};
use jaypay_common::instant::parse;
use money_query_service::{KEEP_HANDLED_RECHARGES, forget_handled_recharges};
use reqwest::StatusCode;
use std::{sync::Arc, time::Duration};
use support::{MoneyQuery, address_of, member, recharged, recharged_at, with_id, without};
use time::OffsetDateTime;
use tokio::{sync::Barrier, time::timeout};
use uuid::Uuid;

const HANDLED_WITHIN: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread")]
async fn adds_every_recharge_to_the_total_of_the_address_of_its_member_and_answers_zero_for_an_address_without_one()
 {
    let query = MoneyQuery::start().await;
    let (seocho, mapo) = (member(), member());

    query.send(&recharged(&seocho, 3000)).await;
    query.send(&recharged(&seocho, 3000)).await;
    query.send(&recharged(&mapo, 700)).await;

    assert_eq!(query.total_of(&seocho).await, 6000);
    assert_eq!(query.total_of(&mapo).await, 700);
    assert_eq!(query.total_at("Jongno").await, 0);
    let (status, body) = query
        .answer(&format!(
            "/money/query/get-money-sum-by-address/{}",
            address_of(&seocho)
        ))
        .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "6000"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_message_arrives_twice_is_counted_once() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let message_id = Uuid::new_v4().to_string();
    let twice = with_id(&message_id, &payer, 3000, OffsetDateTime::now_utc());

    query.send(&twice).await;
    query.send(&twice).await;
    query.send(&recharged(&payer, 500)).await;

    assert_eq!(query.total_of(&payer).await, 3500);
    assert_eq!(
        query
            .rows("SELECT count(*) FROM durably_inbox WHERE consumer = 'money-query-service'")
            .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_message_that_two_instances_handle_at_the_same_time_is_counted_once() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let message_id = Uuid::new_v4().to_string();
    let record = Arc::new(with_id(
        &message_id,
        &payer,
        3000,
        OffsetDateTime::now_utc(),
    ));
    let both = Arc::new(Barrier::new(2));

    let mut handled = Vec::new();
    for _ in 0..2 {
        let instance = query.instance().await;
        let (record, both) = (record.clone(), both.clone());
        handled.push(tokio::spawn(async move {
            both.wait().await;
            instance.handle(Some(record.as_bytes())).await
        }));
    }
    let mut results = Vec::new();
    for task in handled {
        results.push(timeout(HANDLED_WITHIN, task).await);
    }

    for result in results {
        assert_eq!(result.unwrap().unwrap(), Ok(()));
    }
    assert_eq!(query.total_of(&payer).await, 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_a_total_for_each_day_a_recharge_was_credited_in_utc() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let late = parse("2026-11-30T23:59:59Z").unwrap();
    let next = parse("2026-12-01T00:00:00Z").unwrap();

    query.send(&recharged_at(&payer, 3000, late)).await;
    query.send(&recharged_at(&payer, 500, late)).await;
    query.send(&recharged_at(&payer, 700, next)).await;

    assert_eq!(
        query.daily(&payer).await,
        [
            ("2026-11-30".to_owned(), 3500),
            ("2026-12-01".to_owned(), 700)
        ]
    );
    assert_eq!(query.total_of(&payer).await, 4200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_handled_while_membership_service_fails_is_counted_once_it_answers_again() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.membership.failing(&payer, 2);

    query.send(&recharged(&payer, 3000)).await;

    assert_eq!(query.total_of(&payer).await, 3000);
    assert_eq!(query.membership.asked(&payer), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_membership_service_does_not_answer_for_in_time_is_left_out_and_the_next_recharges_are_counted()
 {
    let query = MoneyQuery::start().await;
    let (payer, next) = (member(), member());
    query.membership.failing(&payer, usize::MAX);

    query.send(&recharged(&payer, 3000)).await;
    query.send(&recharged(&next, 700)).await;

    let asked = query.membership.asked(&payer);
    assert!((3..40).contains(&asked), "{asked}");
    assert_eq!(query.total_of(&payer).await, 0);
    assert_eq!(query.total_of(&next).await, 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_that_does_not_exist_or_has_no_address_is_left_out_without_asking_again()
 {
    let query = MoneyQuery::start().await;
    let (unknown, homeless) = (member(), member());
    query.membership.unknown(&unknown);
    query.membership.without_address(&homeless);

    query.send(&recharged(&unknown, 3000)).await;
    query.send(&recharged(&homeless, 3000)).await;

    assert_eq!(query.membership.asked(&unknown), 1);
    assert_eq!(query.membership.asked(&homeless), 1);
    assert_eq!(query.total_of(&unknown).await, 0);
    assert_eq!(query.rows("SELECT count(*) FROM region_total").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn skips_a_record_that_is_not_a_whole_recharge_without_asking_membership_service() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let whole = recharged(&payer, 3000);

    for broken in [
        "not json".to_owned(),
        without(&whole, "messageId"),
        without(&whole, "rechargingRequestId"),
        without(&whole, "membershipId"),
        without(&whole, "amount"),
        without(&whole, "rechargedAt"),
        whole.replace("\"messageId\":\"", "\"messageId\":\"x"),
    ] {
        assert_eq!(query.deliver(&broken).await, Ok(()), "{broken}");
    }
    assert_eq!(query.deliver_no_value().await, Ok(()));

    assert_eq!(query.membership.asked(&payer), 0);
    assert_eq!(query.total_of(&payer).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_store_cannot_take_is_handed_again_and_a_total_it_cannot_read_answers_500() {
    let query = MoneyQuery::start().await;
    let payer = member();
    sqlx::query("ALTER TABLE region_total RENAME TO region_total_away")
        .execute(query.database.pool())
        .await
        .unwrap();

    let first = query.deliver(&recharged(&payer, 3000)).await;
    let path = format!(
        "/money/query/get-money-sum-by-address/{}",
        address_of(&payer)
    );
    let (status, body) = query.answer(&path).await;

    assert_eq!(first, Err(Retry));
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["status"], 500, "{body}");
    assert_eq!(body["error"], "Internal Server Error", "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
    assert_eq!(query.rows("SELECT count(*) FROM durably_inbox").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_records_of_recharges_handled_long_ago_are_deleted_and_the_totals_stay() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.send(&recharged(&payer, 3000)).await;
    sqlx::query("UPDATE durably_inbox SET received_at = now() - interval '31 days'")
        .execute(query.database.pool())
        .await
        .unwrap();
    query.send(&recharged(&payer, 500)).await;

    let forgotten = forget_handled_recharges(query.database.pool(), KEEP_HANDLED_RECHARGES)
        .await
        .unwrap();

    assert_eq!(forgotten, 1);
    assert_eq!(query.rows("SELECT count(*) FROM durably_inbox").await, 1);
    assert_eq!(query.total_of(&payer).await, 3500);
}
