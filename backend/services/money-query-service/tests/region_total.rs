mod support;

use jaypay_common::consumer::{Handler, Refused};
use jaypay_common::instant::parse;
use jaypay_common::metrics::Metrics;
use money_query_service::{
    KEEP_HANDLED_RECHARGES, RECHARGES_WAITING, RECHARGES_WAITING_HELP, add_waiting_recharges_every,
    application::RegionTotalUseCases, application::Round, forget_handled_recharges,
};
use reqwest::StatusCode;
use std::{sync::Arc, time::Duration};
use support::{MoneyQuery, address_of, member, recharged, recharged_at, with_id, without};
use time::OffsetDateTime;
use tokio::{
    sync::Barrier,
    time::{sleep, timeout},
};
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
            .rows("SELECT count(*) FROM outlast_inbox WHERE consumer = 'money-query-service'")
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
async fn a_recharge_membership_service_does_not_answer_for_in_time_is_kept_and_added_once_it_answers_again()
 {
    let query = MoneyQuery::start().await;
    let (payer, next) = (member(), member());
    let message_id = Uuid::new_v4().to_string();
    let kept = with_id(&message_id, &payer, 3000, OffsetDateTime::now_utc());
    query.membership.failing(&payer, usize::MAX);

    query.send(&kept).await;
    query.send(&recharged(&next, 700)).await;

    let asked = query.membership.asked(&payer);
    assert!((3..40).contains(&asked), "{asked}");
    assert_eq!(query.total_of(&payer).await, 0);
    assert_eq!(query.total_of(&next).await, 700);
    let waiting = query.waiting().await;
    assert_eq!(waiting["total"], 1, "{waiting}");
    let first = &waiting["recharges"][0];
    assert_eq!(first["messageId"], message_id.as_str(), "{waiting}");
    assert_eq!(first["membershipId"], payer.as_str(), "{waiting}");
    assert_eq!(first["amount"], 3000, "{waiting}");
    assert_eq!(first["reason"], "MEMBERSHIP_NOT_ANSWERING", "{waiting}");
    assert_eq!(first["tries"], 0, "{waiting}");
    assert!(first["waitingSince"].is_string(), "{waiting}");
    assert!(first["triedAt"].is_null(), "{waiting}");

    let while_down = add_what_waits(&query).await;
    query.membership.known(&payer);
    let after = add_what_waits(&query).await;
    query.send(&kept).await;
    let again = add_what_waits(&query).await;

    assert_eq!((while_down.added, while_down.still_waiting), (0, 1));
    assert_eq!((after.added, after.still_waiting), (1, 0));
    assert_eq!((again.added, again.still_waiting), (0, 0));
    assert_eq!(query.total_of(&payer).await, 3000);
    assert_eq!(query.daily(&payer).await.len(), 1);
    assert_eq!(query.waiting().await["total"], 0);
    assert_eq!(
        query
            .text("SELECT added_to FROM recharge_waiting_for_address")
            .await,
        Some(address_of(&payer))
    );
    assert_eq!(
        query
            .rows("SELECT tries::bigint FROM recharge_waiting_for_address")
            .await,
        1
    );
}

async fn add_what_waits(query: &MoneyQuery) -> Round {
    sqlx::query(
        "UPDATE recharge_waiting_for_address SET tried_at = tried_at - interval '1 minute' \
         WHERE tried_at IS NOT NULL",
    )
    .execute(query.database.pool())
    .await
    .unwrap();
    query.totals.add_waiting().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_round_of_these_tests_takes_a_recharge_that_was_tried_after_the_clock_of_the_database()
{
    let query = MoneyQuery::start().await;
    let payer = member();
    query.membership.unknown(&payer);
    query.send(&recharged(&payer, 3000)).await;
    add_what_waits(&query).await;
    sqlx::query("UPDATE recharge_waiting_for_address SET tried_at = now() + interval '2 seconds'")
        .execute(query.database.pool())
        .await
        .unwrap();
    query.membership.known(&payer);

    let round = add_what_waits(&query).await;

    assert_eq!((round.added, round.still_waiting), (1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_that_does_not_exist_or_has_no_address_is_kept_with_its_reason_and_added_once_the_member_has_one()
 {
    let query = MoneyQuery::start().await;
    let (unknown, homeless) = (member(), member());
    query.membership.unknown(&unknown);
    query.membership.without_address(&homeless);

    query.send(&recharged(&unknown, 3000)).await;
    query.send(&recharged(&homeless, 500)).await;

    assert_eq!(query.membership.asked(&unknown), 1);
    assert_eq!(query.membership.asked(&homeless), 1);
    assert_eq!(query.rows("SELECT count(*) FROM region_total").await, 0);
    let waiting = query.waiting().await;
    let reasons: Vec<&str> = waiting["recharges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|recharge| recharge["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, ["MEMBER_NOT_FOUND", "MEMBER_WITHOUT_ADDRESS"]);

    query.membership.known(&homeless);
    let round = add_what_waits(&query).await;

    assert_eq!((round.added, round.still_waiting), (1, 1));
    assert_eq!(query.total_of(&homeless).await, 500);
    assert_eq!(query.total_of(&unknown).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_recharge_is_not_tried_again_before_its_wait_is_over() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.membership.unknown(&payer);
    query.send(&recharged(&payer, 3000)).await;
    let patient = query
        .totals_trying_again_after(Duration::from_secs(600))
        .await;

    patient.add_waiting().await.unwrap();
    let after_first = query.membership.asked(&payer);
    patient.add_waiting().await.unwrap();
    let before_the_wait_is_over = query.membership.asked(&payer);
    sqlx::query("UPDATE recharge_waiting_for_address SET tried_at = now() - interval '21 minutes'")
        .execute(query.database.pool())
        .await
        .unwrap();
    patient.add_waiting().await.unwrap();

    assert_eq!(after_first, 2);
    assert_eq!(before_the_wait_is_over, 2);
    assert_eq!(query.membership.asked(&payer), 3);
    assert_eq!(
        query
            .rows("SELECT tries::bigint FROM recharge_waiting_for_address")
            .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_already_in_the_total_is_not_kept_when_it_arrives_again_while_membership_service_fails()
 {
    let query = MoneyQuery::start().await;
    let payer = member();
    let message_id = Uuid::new_v4().to_string();
    let record = with_id(&message_id, &payer, 3000, OffsetDateTime::now_utc());
    query.send(&record).await;
    query.membership.failing(&payer, usize::MAX);

    query.send(&record).await;

    assert_eq!(query.waiting().await["total"], 0);
    assert_eq!(query.total_of(&payer).await, 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_closes_a_kept_recharge_with_a_reason_and_it_is_never_added() {
    let query = MoneyQuery::start().await;
    let payer = member();
    let message_id = Uuid::new_v4().to_string();
    let record = with_id(&message_id, &payer, 3000, OffsetDateTime::now_utc());
    query.membership.unknown(&payer);
    query.send(&record).await;
    let reason = serde_json::json!({
        "reason": "The member left before the top-up was counted",
        "reasonCode": "OTHER",
        "reference": "TICKET-7",
    });

    let unnamed = query.close(&message_id, None, &reason).await;
    let without_reason = query
        .close(&message_id, Some("kim"), &serde_json::json!({}))
        .await;
    let unknown = query
        .close(&Uuid::new_v4().to_string(), Some("kim"), &reason)
        .await;
    let closed = query.close(&message_id, Some("kim"), &reason).await;
    let twice = query.close(&message_id, Some("kim"), &reason).await;
    query.membership.known(&payer);
    query.send(&record).await;
    let round = add_what_waits(&query).await;

    assert_eq!(unnamed.0, StatusCode::FORBIDDEN, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "STAFF_NOT_NAMED");
    assert_eq!(without_reason.0, StatusCode::BAD_REQUEST);
    assert_eq!(without_reason.1["error"], "REVIEW_REASON_REQUIRED");
    assert_eq!(unknown.0, StatusCode::NOT_FOUND);
    assert_eq!(unknown.1["error"], "RECHARGE_NOT_KEPT");
    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["messageId"], message_id.as_str());
    assert_eq!(closed.1["closedBy"], "kim");
    assert_eq!(twice.0, StatusCode::CONFLICT);
    assert_eq!(twice.1["error"], "RECHARGE_NOT_WAITING");
    assert_eq!((round.added, round.still_waiting), (0, 0));
    assert_eq!(query.total_of(&payer).await, 0);
    assert_eq!(
        query
            .text(
                "SELECT closed_by || ' ' || closed_code || ' ' || closed_note || ' ' || closed_reference \
                 FROM recharge_waiting_for_address"
            )
            .await
            .as_deref(),
        Some("kim OTHER The member left before the top-up was counted TICKET-7")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_worker_shows_how_many_recharges_wait_and_adds_them_when_the_address_is_there() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.membership.unknown(&payer);
    query.send(&recharged(&payer, 3000)).await;
    let gauge = Metrics::default().gauge(RECHARGES_WAITING, RECHARGES_WAITING_HELP);
    let worker = tokio::spawn(add_waiting_recharges_every(
        query.totals.clone(),
        gauge.clone(),
        Duration::from_millis(50),
    ));

    timeout(HANDLED_WITHIN, async {
        while gauge.get() != 1 {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    query.membership.known(&payer);
    timeout(HANDLED_WITHIN, async {
        while gauge.get() != 0 {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();

    assert_eq!(query.total_of(&payer).await, 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_for_good_a_record_that_is_not_a_whole_recharge_without_asking_membership_service()
{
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
        assert!(
            matches!(query.deliver(&broken).await, Err(Refused::Never(_))),
            "{broken}"
        );
    }
    assert!(matches!(
        query.deliver_no_value().await,
        Err(Refused::Never(_))
    ));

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

    assert_eq!(first, Err(Refused::Later));
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["status"], 500, "{body}");
    assert_eq!(body["error"], "Internal Server Error", "{body}");
    assert_eq!(body["path"], path, "{body}");
    assert!(body["timestamp"].is_string(), "{body}");
    assert_eq!(body.as_object().unwrap().len(), 4, "{body}");
    assert_eq!(query.rows("SELECT count(*) FROM outlast_inbox").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_records_of_recharges_handled_long_ago_are_deleted_and_the_totals_stay() {
    let query = MoneyQuery::start().await;
    let payer = member();
    query.send(&recharged(&payer, 3000)).await;
    sqlx::query("UPDATE outlast_inbox SET received_at = now() - interval '31 days'")
        .execute(query.database.pool())
        .await
        .unwrap();
    query.send(&recharged(&payer, 500)).await;

    let forgotten = forget_handled_recharges(query.database.pool(), KEEP_HANDLED_RECHARGES)
        .await
        .unwrap();

    assert_eq!(forgotten, 1);
    assert_eq!(query.rows("SELECT count(*) FROM outlast_inbox").await, 1);
    assert_eq!(query.total_of(&payer).await, 3500);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_that_comes_again_within_the_kept_period_is_refused_and_one_that_comes_after_it_is_counted_again()
 {
    let query = MoneyQuery::start().await;
    let payer = member();
    let record = recharged(&payer, 3000);
    query.send(&record).await;
    sqlx::query("UPDATE outlast_inbox SET received_at = now() - interval '29 days'")
        .execute(query.database.pool())
        .await
        .unwrap();
    forget_handled_recharges(query.database.pool(), KEEP_HANDLED_RECHARGES)
        .await
        .unwrap();
    query.send(&record).await;
    let within = query.total_of(&payer).await;

    sqlx::query("UPDATE outlast_inbox SET received_at = now() - interval '31 days'")
        .execute(query.database.pool())
        .await
        .unwrap();
    forget_handled_recharges(query.database.pool(), KEEP_HANDLED_RECHARGES)
        .await
        .unwrap();
    query.send(&record).await;

    assert_eq!(within, 3000);
    assert_eq!(query.total_of(&payer).await, 6000);
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_the_recharges_waiting_for_an_address_oldest_first_after_a_mark_that_tells_recharges_of_the_same_time_apart()
 {
    let query = MoneyQuery::start().await;
    let ids: Vec<String> = (0..3).map(|_| Uuid::new_v4().to_string()).collect();
    for id in &ids {
        let unknown = member();
        query.membership.unknown(&unknown);
        query
            .send(&with_id(id, &unknown, 1000, OffsetDateTime::now_utc()))
            .await;
    }
    sqlx::query(
        "UPDATE recharge_waiting_for_address \
         SET waiting_since = date_trunc('second', now()) - make_interval(secs => ago.seconds) \
         FROM unnest($1::uuid[], $2::float8[]) AS ago(message_id, seconds) \
         WHERE recharge_waiting_for_address.message_id = ago.message_id",
    )
    .bind(
        ids.iter()
            .map(|id| Uuid::parse_str(id).unwrap())
            .collect::<Vec<_>>(),
    )
    .bind(vec![300.0_f64, 100.0, 100.0])
    .execute(query.database.pool())
    .await
    .unwrap();
    let mut same_time = [ids[1].clone(), ids[2].clone()];
    same_time.sort();
    let listed = |body: &serde_json::Value| {
        body["recharges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|recharge| recharge["messageId"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let path = "/money/query/recharges-waiting-for-address";

    let (code, first) = query.answer(&format!("{path}?size=2")).await;
    let first: serde_json::Value = serde_json::from_str(&first).unwrap();
    let mark = first["nextAfter"].as_str().unwrap().to_owned();
    let (_, second) = query.answer(&format!("{path}?size=2&after={mark}")).await;
    let second: serde_json::Value = serde_json::from_str(&second).unwrap();

    assert_eq!(code, StatusCode::OK, "{first}");
    assert_eq!(
        listed(&first),
        [ids[0].clone(), same_time[0].clone()],
        "{first}"
    );
    assert_eq!(first["total"], 3, "{first}");
    assert_eq!(listed(&second), [same_time[1].clone()], "{second}");
    assert_eq!(second["nextAfter"], serde_json::Value::Null, "{second}");
    assert_eq!(query.waiting().await["total"], 3);
    for refused in ["?size=0", "?after=x", "?size=2&size=3", "?before=1"] {
        let (code, body) = query.answer(&format!("{path}{refused}")).await;
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(code, StatusCode::BAD_REQUEST, "{refused} {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{refused} {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_a_page_gets_the_first_fifty_waiting_recharges_and_the_mark_of_the_next_page()
 {
    let query = MoneyQuery::start().await;
    let unknown = member();
    query.membership.unknown(&unknown);
    for _ in 0..51 {
        query
            .send(&with_id(
                &Uuid::new_v4().to_string(),
                &unknown,
                1000,
                OffsetDateTime::now_utc(),
            ))
            .await;
    }

    let first = query.waiting().await;
    let mark = first["nextAfter"].as_str().unwrap();
    let (_, second) = query
        .answer(&format!(
            "/money/query/recharges-waiting-for-address?after={mark}"
        ))
        .await;
    let second: serde_json::Value = serde_json::from_str(&second).unwrap();

    assert_eq!(first["recharges"].as_array().unwrap().len(), 50);
    assert_eq!(first["total"], 51, "{first}");
    assert!(first.get("count").is_none(), "{first}");
    assert_eq!(second["recharges"].as_array().unwrap().len(), 1);
    assert_eq!(second["nextAfter"], serde_json::Value::Null, "{second}");
}
