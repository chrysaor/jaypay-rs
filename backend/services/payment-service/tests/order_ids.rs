mod support;

use payment_service::adapter::persistence::migrations;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;
use support::{CONCURRENT_REQUESTS, Payment, Postgres, error, payment, request_id};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Barrier;
use uuid::Uuid;

const RETURN_URL: &str = "https://shop.example/orders/done";
const ADDS_THE_ORDER_OF_A_PAYMENT: i64 = 28;

async fn credential(service: &Payment, merchant: &str) -> String {
    let (status, issued) = service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    issued["key"].as_str().unwrap().to_owned()
}

fn order_id() -> String {
    format!("order-{}", Uuid::new_v4().simple())
}

async fn open(service: &Payment, credential: &str, order_id: &str, amount: i64) -> Value {
    let (status, session) = service
        .send(
            service
                .client()
                .post(format!("{}/checkout/sessions", service.service))
                .bearer_auth(credential)
                .header("content-type", "application/json")
                .body(
                    json!({
                        "orderId": order_id,
                        "amount": amount,
                        "orderName": "Two cups of coffee",
                        "returnUrl": RETURN_URL,
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    session
}

fn session_id(session: &Value) -> &str {
    session["sessionId"].as_str().unwrap()
}

async fn approve(service: &Payment, session: &Value, payer: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payment/checkout/{}/approve",
                    service.service,
                    session_id(session)
                ))
                .header("content-type", "application/json")
                .body(json!({"membershipId": payer}).to_string()),
        )
        .await
}

async fn paid_for(
    service: &Payment,
    credential: &str,
    payer: &str,
    order_id: &str,
    amount: i64,
) -> i64 {
    let session = open(service, credential, order_id, amount).await;
    let (status, paid) = approve(service, &session, payer).await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    paid["paymentId"].as_i64().unwrap()
}

async fn read_by_key(service: &Payment, credential: &str, path: &str) -> Value {
    let (status, answer) = service
        .send(
            service
                .client()
                .get(format!("{}{path}", service.service))
                .bearer_auth(credential),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn stored_order(service: &Payment, payment_id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT order_id FROM payment WHERE payment_id = $1")
        .bind(payment_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn stored_the_way_of_the_release_before(
    service: &Payment,
    request_id: &str,
    merchant: &str,
    price: i64,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at) \
         VALUES ($1, 7, $2, $3, 250, 0, $3, 'REQUESTED', now()) RETURNING payment_id",
    )
    .bind(request_id)
    .bind(merchant.parse::<i64>().unwrap())
    .bind(price)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_payment_stores_the_order_of_its_session_and_the_merchant_finds_it_by_the_order_alone() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account("jaybank", "290-1");
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;
    let order = order_id();

    let ordered = paid_for(&service, &own, &payer, &order, 3000).await;
    let direct = service
        .pay(&payment(&request_id(), &payer, &merchant, "500"))
        .await;

    assert_eq!(
        stored_order(&service, ordered).await.as_deref(),
        Some(order.as_str())
    );
    assert_eq!(
        stored_order(&service, direct["paymentId"].as_i64().unwrap()).await,
        None
    );
    sqlx::query("DELETE FROM checkout_session")
        .execute(service.database.pool())
        .await
        .unwrap();
    let found = read_by_key(
        &service,
        &own,
        &format!("/merchants/{merchant}/payments?orderId={order}"),
    )
    .await;
    let payments = found["payments"].as_array().unwrap();
    assert_eq!(payments.len(), 1, "{found}");
    assert_eq!(payments[0]["paymentId"], ordered);
    assert_eq!(payments[0]["orderId"], order.as_str());
    let all = read_by_key(&service, &own, &format!("/merchants/{merchant}/payments")).await;
    assert_eq!(all["payments"][0]["orderId"], Value::Null, "{all}");
    assert_eq!(all["payments"][1]["orderId"], order.as_str(), "{all}");
}

#[tokio::test]
async fn a_payment_the_release_before_stores_takes_the_order_of_its_session() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let other = service.jaypay.merchant();
    let own = credential(&service, &merchant).await;
    let (taken, cheaper, elsewhere) = (order_id(), order_id(), order_id());
    let of_the_order = open(&service, &own, &taken, 3000).await;
    let of_another_amount = open(&service, &own, &cheaper, 3000).await;
    let of_another_merchant = open(&service, &own, &elsewhere, 3000).await;

    let ordered =
        stored_the_way_of_the_release_before(&service, session_id(&of_the_order), &merchant, 3000)
            .await;
    let underpaid = stored_the_way_of_the_release_before(
        &service,
        session_id(&of_another_amount),
        &merchant,
        1,
    )
    .await;
    let misdirected = stored_the_way_of_the_release_before(
        &service,
        session_id(&of_another_merchant),
        &other,
        3000,
    )
    .await;
    let without_a_session =
        stored_the_way_of_the_release_before(&service, &request_id(), &merchant, 3000).await;

    assert_eq!(stored_order(&service, ordered).await, Some(taken));
    assert_eq!(stored_order(&service, underpaid).await, None);
    assert_eq!(stored_order(&service, misdirected).await, None);
    assert_eq!(stored_order(&service, without_a_session).await, None);
}

async fn without_the_trigger() -> Payment {
    let service = Payment::start().await;
    sqlx::query("DROP TRIGGER payment_takes_the_order_of_its_session ON payment")
        .execute(service.database.pool())
        .await
        .unwrap();
    service
}

async fn answers_to_more_payments_of_an_order(service: &Payment) -> Vec<(StatusCode, String)> {
    let merchant = service.jaypay.merchant();
    let payer = service.jaypay.member_with_balance(100_000);
    let other = service.jaypay.member_with_balance(100_000);
    let own = credential(service, &merchant).await;
    let order = order_id();
    let session = open(service, &own, &order, 3000).await;
    let (status, first) = approve(service, &session, &payer).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        stored_order(service, first["paymentId"].as_i64().unwrap())
            .await
            .as_deref(),
        Some(order.as_str())
    );

    let (again, same) = approve(service, &session, &payer).await;
    assert_eq!(same, first);
    let by_another_member = approve(service, &session, &other).await;
    sqlx::query("DELETE FROM checkout_session WHERE session_id = $1")
        .bind(session_id(&session))
        .execute(service.database.pool())
        .await
        .unwrap();
    let opened_again = open(service, &own, &order, 3000).await;
    assert_ne!(session_id(&opened_again), session_id(&session));
    let of_the_session_opened_again = approve(service, &opened_again, &other).await;

    assert_eq!(service.jaypay.balance(&payer), 100_000 - 3000);
    assert_eq!(service.jaypay.balance(&other), 100_000);
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 1);
    [
        (again, same),
        by_another_member,
        of_the_session_opened_again,
    ]
    .into_iter()
    .map(|(status, answer)| (status, error(&answer).to_owned()))
    .collect()
}

#[tokio::test]
async fn the_service_names_the_order_of_a_payment_without_the_trigger() {
    let service = without_the_trigger().await;
    let merchant = service.jaypay.merchant();
    let other = service.jaypay.merchant();
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;
    let (approved, requested, cheaper, elsewhere) =
        (order_id(), order_id(), order_id(), order_id());
    let of_the_approval = open(&service, &own, &approved, 3000).await;
    let of_the_request = open(&service, &own, &requested, 3000).await;
    let of_another_amount = open(&service, &own, &cheaper, 3000).await;
    let of_another_merchant = open(&service, &own, &elsewhere, 3000).await;
    let paid = async |request_id: &str, merchant: &str, price: &str| {
        service
            .pay(&payment(request_id, &payer, merchant, price))
            .await["paymentId"]
            .as_i64()
            .unwrap()
    };

    let (status, by_approval) = approve(&service, &of_the_approval, &payer).await;
    assert_eq!(status, StatusCode::OK, "{by_approval}");
    let by_request = paid(session_id(&of_the_request), &merchant, "3000").await;
    let underpaid = paid(session_id(&of_another_amount), &merchant, "2999").await;
    let misdirected = paid(session_id(&of_another_merchant), &other, "3000").await;
    let without_a_session = paid(&request_id(), &merchant, "3000").await;

    assert_eq!(
        stored_order(&service, by_approval["paymentId"].as_i64().unwrap()).await,
        Some(approved)
    );
    assert_eq!(stored_order(&service, by_request).await, Some(requested));
    assert_eq!(stored_order(&service, underpaid).await, None);
    assert_eq!(stored_order(&service, misdirected).await, None);
    assert_eq!(stored_order(&service, without_a_session).await, None);
}

#[tokio::test]
async fn more_payments_of_an_order_are_answered_the_same_with_and_without_the_trigger() {
    let with_the_trigger = answers_to_more_payments_of_an_order(&Payment::start().await).await;
    let without = answers_to_more_payments_of_an_order(&without_the_trigger().await).await;

    assert_eq!(
        with_the_trigger,
        [
            (StatusCode::OK, String::new()),
            (StatusCode::CONFLICT, "SESSION_ALREADY_APPROVED".to_owned()),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal Server Error".to_owned()
            ),
        ]
    );
    assert_eq!(without, with_the_trigger);
}

#[tokio::test(flavor = "multi_thread")]
async fn members_who_approve_an_order_at_the_same_moment_leave_one_payment_with_its_order() {
    let service = Arc::new(without_the_trigger().await);
    let merchant = service.jaypay.merchant();
    let own = credential(&service, &merchant).await;
    let order = order_id();
    let session = Arc::new(open(&service, &own, &order, 3000).await);
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));

    let mut pending = Vec::new();
    for _ in 0..CONCURRENT_REQUESTS {
        let payer = service.jaypay.member_with_balance(3000);
        let (service, start, session) = (service.clone(), start.clone(), session.clone());
        pending.push(tokio::spawn(async move {
            start.wait().await;
            let (status, answer) = approve(&service, &session, &payer).await;
            (payer, status, answer)
        }));
    }
    let mut paid = Vec::new();
    for answer in pending {
        let (payer, status, answer) = answer.await.unwrap();
        if status == StatusCode::OK {
            assert_eq!(service.jaypay.balance(&payer), 0, "{answer}");
            paid.push(answer["paymentId"].as_i64().unwrap());
        } else {
            assert_eq!(status, StatusCode::CONFLICT, "{answer}");
            assert_eq!(error(&answer), "SESSION_ALREADY_APPROVED");
            assert_eq!(service.jaypay.balance(&payer), 3000, "{answer}");
        }
    }

    assert_eq!(paid.len(), 1, "{paid:?}");
    assert_eq!(stored_order(&service, paid[0]).await, Some(order));
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 1);
}

#[tokio::test]
async fn an_order_of_a_merchant_holds_one_payment_and_two_merchants_use_the_same_order() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let other = service.jaypay.merchant();
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;
    let theirs = credential(&service, &other).await;
    let order = order_id();

    let first = paid_for(&service, &own, &payer, &order, 3000).await;
    let again = paid_for(&service, &own, &payer, &order, 3000).await;
    let of_the_other = paid_for(&service, &theirs, &payer, &order, 3000).await;

    assert_eq!(again, first);
    assert_ne!(of_the_other, first);
    assert_eq!(service.jaypay.balance(&payer), 100_000 - 2 * 3000);
    assert_eq!(
        stored_order(&service, of_the_other).await.as_deref(),
        Some(order.as_str())
    );
    let direct = service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;
    let second = sqlx::query("UPDATE payment SET order_id = $2 WHERE payment_id = $1")
        .bind(direct["paymentId"].as_i64().unwrap())
        .bind(&order)
        .execute(service.database.pool())
        .await;
    let refused = second.unwrap_err();
    assert_eq!(
        refused.as_database_error().unwrap().constraint(),
        Some("payment_of_order"),
        "{refused}"
    );
}

#[tokio::test]
async fn the_migration_gives_a_stored_payment_the_order_of_its_session() {
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    let mut before = migrations();
    before.migrations = before
        .migrations
        .iter()
        .filter(|migration| migration.version < ADDS_THE_ORDER_OF_A_PAYMENT)
        .cloned()
        .collect();
    database.migrate(before).await.unwrap();
    let session = |session_id: &'static str, order_id: &'static str| {
        sqlx::query(
            "INSERT INTO checkout_session (session_id, merchant_id, order_id, order_name, amount, \
             return_url, created_at, expires_at) \
             VALUES ($1, 9, $2, 'Two cups of coffee', 3000, $3, now(), now())",
        )
        .bind(session_id)
        .bind(order_id)
        .bind(RETURN_URL)
        .execute(database.pool())
    };
    let stored = |request_id: &'static str, merchant: i64, price: i64| {
        sqlx::query(
            "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
             fee_rate_basis_points, fee, payout, payment_status, requested_at) \
             VALUES ($1, 7, $2, $3, 250, 0, $3, 'PAID', now())",
        )
        .bind(request_id)
        .bind(merchant)
        .bind(price)
        .execute(database.pool())
    };
    session("cs_paid", "order-paid").await.unwrap();
    session("cs_underpaid", "order-underpaid").await.unwrap();
    session("cs_misdirected", "order-misdirected")
        .await
        .unwrap();
    session("cs_open", "order-open").await.unwrap();
    stored("cs_paid", 9, 3000).await.unwrap();
    stored("cs_underpaid", 9, 1).await.unwrap();
    stored("cs_misdirected", 8, 3000).await.unwrap();
    stored("direct", 9, 3000).await.unwrap();

    database.migrate(migrations()).await.unwrap();

    let orders: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT request_id::text, order_id::text FROM payment ORDER BY request_id")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(
        orders,
        [
            ("cs_misdirected".to_owned(), None),
            ("cs_paid".to_owned(), Some("order-paid".to_owned())),
            ("cs_underpaid".to_owned(), None),
            ("direct".to_owned(), None),
        ]
    );
}

#[tokio::test]
async fn a_session_tells_a_settled_payment_from_a_paid_one_and_keeps_its_status() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account("jaybank", "290-2");
    let payer = service.jaypay.member_with_balance(3000);
    let own = credential(&service, &merchant).await;
    let session = open(&service, &own, &order_id(), 3000).await;
    let path = format!("/checkout/sessions/{}", session_id(&session));

    assert_eq!(session["status"], "OPEN");
    assert_eq!(session["paymentStatus"], Value::Null, "{session}");
    assert_eq!(
        session.as_object().unwrap().keys().collect::<Vec<_>>(),
        [
            "amount",
            "createdAt",
            "expiresAt",
            "merchantId",
            "orderId",
            "orderName",
            "paymentId",
            "paymentPublicId",
            "paymentStatus",
            "returnUrl",
            "sessionId",
            "status"
        ]
    );

    let (_, paid) = approve(&service, &session, &payer).await;
    assert_eq!(
        (&paid["status"], &paid["paymentStatus"]),
        (&json!("PAID"), &json!("PAID"))
    );
    assert_eq!(read_by_key(&service, &own, &path).await, paid);

    service.settle().await;
    let settled = read_by_key(&service, &own, &path).await;
    assert_eq!(
        (&settled["status"], &settled["paymentStatus"]),
        (&json!("PAID"), &json!("SETTLED"))
    );
    let (_, for_the_customer) = service
        .get(&format!("/payment/checkout/{}", session_id(&session)))
        .await;
    assert_eq!(for_the_customer, settled);

    let unaffordable = open(&service, &own, &order_id(), 3000).await;
    let (_, failed) = approve(&service, &unaffordable, &payer).await;
    assert_eq!(
        (&failed["status"], &failed["paymentStatus"]),
        (&json!("FAILED"), &json!("FAILED"))
    );

    let of_something_else = open(&service, &own, &order_id(), 3000).await;
    let rich = service.jaypay.member_with_balance(10);
    service
        .pay(&payment(
            session_id(&of_something_else),
            &rich,
            &merchant,
            "1",
        ))
        .await;
    let taken = read_by_key(
        &service,
        &own,
        &format!("/checkout/sessions/{}", session_id(&of_something_else)),
    )
    .await;
    assert_eq!(
        (
            &taken["status"],
            &taken["paymentId"],
            &taken["paymentStatus"]
        ),
        (&json!("FAILED"), &Value::Null, &Value::Null)
    );
}

#[tokio::test]
async fn a_refund_its_event_and_the_statement_name_the_order_of_the_payment() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account("jaybank", "290-3");
    let payer = service.jaypay.member_with_balance(100_000);
    let own = credential(&service, &merchant).await;
    let order = order_id();
    let ordered = paid_for(&service, &own, &payer, &order, 4000).await;
    let direct = service
        .pay(&payment(&request_id(), &payer, &merchant, "500"))
        .await["paymentId"]
        .as_i64()
        .unwrap();

    let refund_of = async |payment_id: i64| {
        let (status, refund) = service
            .send(
                service
                    .client()
                    .post(format!("{}/payments/{payment_id}/refunds", service.service))
                    .header("content-type", "application/json")
                    .header("Idempotency-Key", Uuid::new_v4().to_string())
                    .bearer_auth(&own)
                    .body(json!({"amount": 100, "reason": "DUPLICATE"}).to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{refund}");
        refund
    };
    let of_the_order = refund_of(ordered).await;
    let of_no_order = refund_of(direct).await;

    assert_eq!(of_the_order["orderId"], order.as_str(), "{of_the_order}");
    assert_eq!(of_no_order["orderId"], Value::Null, "{of_no_order}");
    let listed = read_by_key(&service, &own, &format!("/merchants/{merchant}/refunds")).await;
    assert_eq!(
        listed["refunds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|refund| (
                refund["paymentId"].as_i64().unwrap(),
                refund["orderId"].clone()
            ))
            .collect::<Vec<_>>(),
        [(direct, Value::Null), (ordered, json!(order))]
    );
    let of_the_payment = read_by_key(&service, &own, &format!("/payments/{ordered}/refunds")).await;
    assert_eq!(of_the_payment["refunds"][0]["orderId"], order.as_str());

    service.dispatch_webhooks().await;
    let bodies: Vec<String> = sqlx::query_scalar("SELECT body FROM webhook_event")
        .fetch_all(service.database.pool())
        .await
        .unwrap();
    assert_eq!(bodies.len(), 4, "{bodies:?}");
    for body in bodies {
        let event: Value = serde_json::from_str(&body).unwrap();
        let told = &event["data"]["payment"];
        let expected = if told["paymentId"] == ordered {
            json!(order)
        } else {
            Value::Null
        };
        assert!(told.as_object().unwrap().contains_key("orderId"), "{event}");
        assert_eq!(told["orderId"], expected, "{event}");
    }

    let now = OffsetDateTime::now_utc();
    let at = |shift: time::Duration| (now + shift).format(&Rfc3339).unwrap().replace('+', "%2B");
    let statement = read_by_key(
        &service,
        &own,
        &format!(
            "/merchants/{merchant}/statement?from={}&to={}",
            at(-time::Duration::hours(1)),
            at(time::Duration::hours(1))
        ),
    )
    .await;
    let mut lines = statement["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            assert!(line.as_object().unwrap().contains_key("orderId"), "{line}");
            (
                line["paymentId"].as_i64().unwrap(),
                line["kind"].as_str().unwrap().to_owned(),
                line["orderId"].as_str().map(str::to_owned),
            )
        })
        .collect::<Vec<_>>();
    lines.sort();
    assert_eq!(
        lines,
        [
            (ordered, "REFUND".to_owned(), Some(order.clone())),
            (ordered, "SALE".to_owned(), Some(order.clone())),
            (direct, "REFUND".to_owned(), None),
            (direct, "SALE".to_owned(), None),
        ]
    );
}
