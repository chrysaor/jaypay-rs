mod support;
use jaypay_common::instant::parse;
use jaypay_common::instant::text;
use reqwest::StatusCode;
use serde_json::Value;
use support::{Payment, error, id, payment, request_id};
use time::Duration;
use time::OffsetDateTime;
use uuid::Uuid;

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";

async fn insert(
    service: &Payment,
    payer: &str,
    merchant: &str,
    status: &str,
    requested_at: OffsetDateTime,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, fee, payout, \
         payment_status, requested_at, approved_at) \
         VALUES ($1, $2, $3, 1000, 300, 30, 970, $4, $5, CASE WHEN $4 = 'FAILED' THEN NULL ELSE $5 END) RETURNING payment_id",
    )
    .bind(format!("history-{}", Uuid::new_v4()))
    .bind(payer.parse::<i64>().unwrap())
    .bind(merchant.parse::<i64>().unwrap())
    .bind(status)
    .bind(requested_at)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn history_as(service: &Payment, member: &str, signed_in_as: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .get(format!("{}/payment/history/{member}", service.service))
                .header(SITE, "true")
                .header(MEMBER, signed_in_as),
        )
        .await
}

fn ids_of(page: &Value) -> Vec<i64> {
    page["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(id)
        .collect()
}

fn now() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    now.replace_millisecond(now.millisecond()).unwrap()
}

#[tokio::test]
async fn a_member_reads_their_payments_newest_first() {
    let service = Payment::start().await;
    let (member, merchant) = (
        service.jaypay.member_with_balance(0),
        service.jaypay.merchant(),
    );
    let now = now();
    let ago = |seconds| now - Duration::seconds(seconds);
    let paid = insert(&service, &member, &merchant, "PAID", ago(3)).await;
    let failed = insert(&service, &member, &merchant, "FAILED", ago(2)).await;
    let settled = insert(&service, &member, &merchant, "SETTLED", ago(1)).await;
    insert(&service, &merchant, &member, "PAID", ago(0)).await;

    let (status, history) = history_as(&service, &member, &member).await;

    assert_eq!(status, StatusCode::OK, "{history}");
    let ids = ids_of(&history);
    assert_eq!(ids, [settled, failed, paid]);
    assert_eq!(
        history["payments"][2]["requestMembershipId"],
        member.as_str()
    );
    assert_eq!(history["payments"][2]["franchiseId"], merchant.as_str());
    assert_eq!(history["payments"][2]["requestPrice"], 1000);
    assert_eq!(history["payments"][2]["paymentStatus"], "PAID");
    assert_eq!(history["payments"][2]["requestedAt"], text(ago(3)));
    assert_eq!(history["payments"][1]["approvedAt"], Value::Null);
}

#[tokio::test]
async fn answers_the_history_with_every_field_in_its_order() {
    let service = Payment::start().await;
    let (member, merchant) = (
        service.jaypay.member_with_balance(0),
        service.jaypay.merchant(),
    );
    let requested_at = parse("2026-05-28T20:26:40.120Z").unwrap();
    let stored = insert(&service, &member, &merchant, "PAID", requested_at).await;
    let request_id: String =
        sqlx::query_scalar("SELECT request_id FROM payment WHERE payment_id = $1")
            .bind(stored)
            .fetch_one(service.database.pool())
            .await
            .unwrap();

    let history = service
        .client()
        .get(format!("{}/payment/history/{member}", service.service))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert_eq!(
        history,
        format!(
            r#"{{"payments":[{{"paymentId":{stored},"publicId":null,"requestId":"{request_id}","requestMembershipId":"{member}","franchiseId":"{merchant}","requestPrice":1000,"feeRateBasisPoints":300,"fee":30,"payout":970,"paymentStatus":"PAID","confirmation":null,"sweepAttempts":0,"requestedAt":"2026-05-28T20:26:40.120Z","approvedAt":"2026-05-28T20:26:40.120Z"}}],"nextBefore":null}}"#
        )
    );
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_payments_and_the_mark_of_the_next_page() {
    let service = Payment::start().await;
    let (member, merchant) = (
        service.jaypay.member_with_balance(0),
        service.jaypay.merchant(),
    );
    let now = now();
    let mut stored = Vec::new();
    for seconds_ago in (1..=51).rev() {
        stored.push(
            insert(
                &service,
                &member,
                &merchant,
                "PAID",
                now - Duration::seconds(seconds_ago),
            )
            .await,
        );
    }

    let (_, history) = history_as(&service, &member, &member).await;

    let ids = ids_of(&history);
    assert_eq!(ids.len(), 50);
    assert_eq!(ids[0], stored[50]);
    let mark = history["nextBefore"].as_str().unwrap();
    let (_, rest) = page_as(&service, &member, &format!("before={mark}")).await;
    assert_eq!(ids_of(&rest), stored[..1]);
    assert_eq!(rest["nextBefore"], Value::Null);
}

#[tokio::test]
async fn a_member_does_not_read_the_payments_of_another_member() {
    let service = Payment::start().await;
    let (member, merchant) = (
        service.jaypay.member_with_balance(0),
        service.jaypay.merchant(),
    );
    insert(&service, &member, &merchant, "PAID", now()).await;

    let (status, refused) =
        history_as(&service, &member, &service.jaypay.member_with_balance(0)).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&refused), "NOT_YOUR_MEMBERSHIP");
}

#[tokio::test]
async fn refuses_a_history_for_what_is_not_a_member_number() {
    let service = Payment::start().await;

    let (status, refused) = service.get("/payment/history/not-a-number").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error(&refused), "INVALID_MEMBERSHIP_ID");
}

#[tokio::test]
async fn a_customer_does_not_pay_as_another_member() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let signed_in = service.jaypay.member_with_balance(0);
    let merchant = service.jaypay.merchant();

    let (status, refused) = service
        .send(
            service
                .client()
                .post(format!("{}/payment/request", service.service))
                .header("content-type", "application/json")
                .header(SITE, "true")
                .header(MEMBER, signed_in.as_str())
                .body(payment(&request_id(), &payer, &merchant, "1000")),
        )
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(error(&refused), "NOT_YOUR_MEMBERSHIP");
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.membership_calls.is_empty())
    );
    assert!(service.jaypay.money_calls().is_empty());
    assert_eq!(service.jaypay.balance(&payer), 5000);
}

#[tokio::test]
async fn a_customer_pays_with_their_own_money() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let merchant = service.jaypay.merchant();

    let (status, paid) = service
        .send(
            service
                .client()
                .post(format!("{}/payment/request", service.service))
                .header("content-type", "application/json")
                .header(SITE, "true")
                .header(MEMBER, payer.as_str())
                .body(payment(&request_id(), &payer, &merchant, "1000")),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(service.jaypay.balance(&payer), 4000);
}

#[tokio::test]
async fn tells_a_caller_to_come_again_when_the_database_gives_no_connection() {
    let service = Payment::start().await;
    let member = service.jaypay.member_with_balance(0);
    service.postgres.container.stop().await.unwrap();

    let (status, failed) = service.get(&format!("/payment/history/{member}")).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed["error"], "DATABASE_UNAVAILABLE");
    let (status, failed) = service.get("/payment/normal-status").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed["error"], "DATABASE_UNAVAILABLE");
}

async fn page_as(service: &Payment, member: &str, query: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .get(format!(
                    "{}/payment/history/{member}?{query}",
                    service.service
                ))
                .header(SITE, "true")
                .header(MEMBER, member),
        )
        .await
}

#[tokio::test]
async fn a_member_pages_their_payments_newest_first_before_a_mark_that_tells_payments_of_the_same_time()
 {
    let service = Payment::start().await;
    let (member, merchant) = (
        service.jaypay.member_with_balance(0),
        service.jaypay.merchant(),
    );
    let now = now();
    let oldest = insert(
        &service,
        &member,
        &merchant,
        "PAID",
        now - Duration::seconds(1),
    )
    .await;
    let first = insert(&service, &member, &merchant, "PAID", now).await;
    let second = insert(&service, &member, &merchant, "SETTLED", now).await;

    let (status, page) = page_as(&service, &member, "size=2").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let ids = ids_of(&page);
    assert_eq!(ids, [second, first]);
    let mark = page["nextBefore"].as_str().unwrap().to_owned();

    let (status, rest) = page_as(&service, &member, &format!("size=2&before={mark}")).await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    let ids = ids_of(&rest);
    assert_eq!(ids, [oldest]);
    assert_eq!(rest["nextBefore"], Value::Null);

    for refused in ["size=0", "before=7", "after=1.1", "before=x.1"] {
        let (status, body) = page_as(&service, &member, refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(error(&body), "INVALID_PAGE", "{refused}");
    }
}
