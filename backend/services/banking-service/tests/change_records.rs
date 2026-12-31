mod support;

use banking_service::{NAME, payout_account_routes};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{
    Banking, CALLER, Reply,
    identity::{GATEWAY_SUBJECT, PAYMENT, proven, subject},
    registration,
};

const STAFF: &str = "operator-kim";
const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";

type Row = (
    String,
    Option<i64>,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn rows(banking: &Banking) -> Vec<Row> {
    sqlx::query_as(
        "SELECT membership_id, account_before, account_after, changed_by, staff, reason_code, reason, service, \
         service_proof FROM bank_account_change ORDER BY change_id",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

fn row(
    member: &str,
    before: Option<i64>,
    after: i64,
    by: &str,
    staff: Option<&str>,
    code: Option<&str>,
    reason: Option<&str>,
) -> Row {
    (
        member.to_owned(),
        before,
        after,
        by.to_owned(),
        staff.map(str::to_owned),
        code.map(str::to_owned),
        reason.map(str::to_owned),
        (by == "SYSTEM").then(|| CALLER.to_owned()),
        (by == "SYSTEM").then(|| "DECLARED".to_owned()),
    )
}

fn register(banking: &Banking, body: Value) -> RequestBuilder {
    banking
        .client()
        .post(format!("{}/banking/account/register", banking.service))
        .json(&body)
}

fn account(member: &str, number: &str) -> Value {
    serde_json::from_str(&registration(member, number)).unwrap()
}

async fn after_the_last(banking: &Banking, mut body: Value) -> Value {
    let member = body["membershipId"].as_str().unwrap().to_owned();
    body["expectedChangeId"] = banking.seen_change(&member).await;
    body
}

fn with_reason(member: &str, number: &str) -> Value {
    let mut body = account(member, number);
    body.as_object_mut().unwrap().extend(
        json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "The member called", "reference": "CALL-7"})
            .as_object()
            .unwrap()
            .clone(),
    );
    body
}

const INSIDE: &str = "Registered by a request from inside the network, which names no person";

#[tokio::test]
async fn a_registration_writes_a_row_that_names_the_account_before_and_after_and_who_registered_it()
{
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let (by_member, _) = banking
        .send(
            register(&banking, account("1", "100-1"))
                .header(SITE, "true")
                .header(MEMBER, "1"),
        )
        .await;
    let (by_staff, answer) = banking
        .send(
            register(
                &banking,
                after_the_last(&banking, with_reason("1", "100-2")).await,
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    let (by_the_network, _) = banking
        .send(register(
            &banking,
            after_the_last(&banking, account("1", "100-3")).await,
        ))
        .await;

    assert_eq!(
        [by_member, by_staff, by_the_network],
        [StatusCode::OK; 3],
        "{answer}"
    );
    assert_eq!(
        rows(&banking).await,
        [
            row("1", None, 1, "MEMBER", None, None, None),
            row(
                "1",
                Some(1),
                2,
                "STAFF",
                Some(STAFF),
                Some("CUSTOMER_REQUEST"),
                Some("The member called"),
            ),
            row(
                "1",
                Some(2),
                3,
                "SYSTEM",
                None,
                Some("INSIDE_THE_NETWORK"),
                Some(INSIDE),
            ),
        ]
    );
    let numbers: Vec<String> = sqlx::query_scalar(
        "SELECT row_to_json(bank_account_change)::text FROM bank_account_change",
    )
    .fetch_all(banking.database.pool())
    .await
    .unwrap();
    assert!(
        numbers.iter().all(|row| !row.contains("100-")),
        "{numbers:?}"
    );
}

#[tokio::test]
async fn a_registration_by_staff_without_a_reason_or_a_name_is_refused_and_registers_nothing() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let mut answers = Vec::new();
    for (staff, body) in [
        (Some(STAFF), account("1", "100-1")),
        (
            Some(STAFF),
            json!({"membershipId": "1", "bankName": "KB bank", "bankAccountNumber": "100-1", "valid": true, "reason": "Looked"}),
        ),
        (Some("  "), with_reason("1", "100-1")),
    ] {
        let mut request = register(&banking, body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let (status, body) = banking.send(request).await;
        answers.push((status.as_u16(), body["error"].as_str().unwrap().to_owned()));
    }

    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
        ]
    );
    assert_eq!(rows(&banking).await, []);
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM registered_bank_account")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(accounts, 0);
    assert!(banking.members.asked().is_empty());
}

#[tokio::test]
async fn a_registration_from_inside_the_network_that_names_no_service_is_refused_and_registers_nothing()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    let unnamed = reqwest::Client::new();

    let mut answers = Vec::new();
    for caller in [None, Some("  ")] {
        let mut request = unnamed
            .post(format!("{}/banking/account/register", banking.service))
            .json(&account("1", "100-1"));
        if let Some(caller) = caller {
            request = request.header("x-jaypay-service", caller);
        }
        let (status, body) = banking.send(request).await;
        answers.push((status.as_u16(), body["error"].clone()));
    }

    assert_eq!(answers, vec![(403, json!("SERVICE_NOT_NAMED")); 2]);
    assert_eq!(rows(&banking).await, []);
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM registered_bank_account")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(accounts, 0);
}

#[tokio::test]
async fn a_registration_whose_row_cannot_be_written_registers_nothing() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    sqlx::query(
        "ALTER TABLE bank_account_change ADD CONSTRAINT refuses_every_row CHECK (changed_by = 'NEVER') NOT VALID",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();

    let (checked, _) = banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;

    assert_eq!(checked, StatusCode::INTERNAL_SERVER_ERROR);
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM registered_bank_account")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(accounts, 0);
}

#[tokio::test]
async fn a_row_of_the_account_history_is_neither_changed_nor_deleted() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    let pool = banking.database.pool();

    let changed = sqlx::query("UPDATE bank_account_change SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM bank_account_change")
        .execute(pool)
        .await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(rows(&banking).await.len(), 1);
}

#[tokio::test]
async fn staff_and_the_member_read_the_account_history_newest_first_and_only_staff_reads_who_changed_it()
 {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    let (status, _) = banking
        .send(
            register(
                &banking,
                after_the_last(&banking, with_reason("1", "100-2")).await,
            )
            .header("x-jaypay-staff", STAFF),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let url = format!("{}/banking/account/1/changes", banking.service);

    let (_, by_staff) = banking
        .send(
            banking
                .client()
                .get(&url)
                .header("x-jaypay-staff", "operator-park"),
        )
        .await;
    let (_, by_member) = banking
        .send(
            banking
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, "1")
                .header("x-jaypay-staff", "operator-park"),
        )
        .await;

    let changes = by_staff["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{by_staff}");
    assert_eq!(by_staff["nextBefore"], Value::Null);
    let newest = &changes[0];
    assert_eq!(newest["changedBy"], "STAFF");
    assert_eq!(newest["staff"], STAFF);
    assert_eq!(newest["reasonCode"], "CUSTOMER_REQUEST");
    assert_eq!(newest["reason"], "The member called");
    assert_eq!(newest["reference"], "CALL-7");
    assert!(newest["changedAt"].is_string());
    assert_eq!(
        newest["accountBefore"],
        json!({"registeredBankAccountId": "1", "bankName": "KB bank", "bankAccountNumber": "****00-1", "linkedStatusIsValid": true})
    );
    assert_eq!(newest["accountAfter"]["registeredBankAccountId"], "2");
    assert_eq!(newest["accountAfter"]["bankAccountNumber"], "****00-2");
    assert_eq!(changes[1]["accountBefore"], Value::Null);
    assert_eq!(changes[1]["changedBy"], "SYSTEM");
    assert_eq!(changes[1]["service"], CALLER);
    assert_eq!(changes[1]["serviceProof"], "DECLARED");
    assert_eq!(newest["service"], Value::Null);
    assert_eq!(newest["serviceProof"], Value::Null);
    let mut without_staff = by_staff.clone();
    without_staff["changes"][0]["staff"] = Value::Null;
    assert_eq!(by_member, without_staff);

    let (_, first) = banking
        .send(banking.client().get(&url).query(&[("size", "1")]))
        .await;
    assert_eq!(first["nextBefore"], newest["changeId"]);
    for (request, expected, refusal) in [
        (
            banking
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, "2"),
            StatusCode::FORBIDDEN,
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            banking.client().get(&url).query(&[("before", "0")]),
            StatusCode::BAD_REQUEST,
            "INVALID_PAGE",
        ),
    ] {
        let (status, body) = banking.send(request).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["error"], refusal, "{body}");
    }
}

#[tokio::test]
async fn the_account_history_shows_only_the_last_four_characters_of_an_account_number() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    for number in ["1002-12345678", "123"] {
        let (status, _) = banking.replace("1", number).await;
        assert_eq!(status, StatusCode::OK);
    }
    let url = format!("{}/banking/account/1/changes", banking.service);

    let (_, by_staff) = banking
        .send(banking.client().get(&url).header("x-jaypay-staff", STAFF))
        .await;
    let (_, by_member) = banking
        .send(
            banking
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, "1"),
        )
        .await;

    for answer in [&by_staff, &by_member] {
        let changes = &answer["changes"];
        assert_eq!(
            changes[0]["accountAfter"]["bankAccountNumber"], "****",
            "{answer}"
        );
        assert_eq!(
            changes[0]["accountBefore"]["bankAccountNumber"], "****5678",
            "{answer}"
        );
        assert_eq!(
            changes[1]["accountAfter"]["bankAccountNumber"], "****5678",
            "{answer}"
        );
    }
    let (_, account) = banking
        .send(
            banking
                .client()
                .get(format!("{}/banking/account/1", banking.service)),
        )
        .await;
    assert_eq!(account["bankAccountNumber"], "123");
}

async fn on_a_payout_account(banking: &Banking, method: &str, path: &str) -> RequestBuilder {
    let (verifier, [gateway, payment]) = proven(NAME, [GATEWAY_SUBJECT, &subject(PAYMENT)]).await;
    let routes = payout_account_routes(
        banking.database.clone(),
        support::business_zone(),
        banking.bank.clone(),
    );
    let guarded = Guard::proven(NAME, &Metrics::default(), verifier);
    let address = support::serve(guard(routes, guarded)).await;
    let url = format!("http://{address}{path}");
    if method == "PUT" {
        reqwest::Client::new()
            .put(url)
            .header(TOKEN_HEADER, gateway)
            .header(SITE, "true")
            .header(MEMBER, "1")
            .json(&json!({
                "bankCode": "004", "bankAccountNumber": "300-2", "expectedRevision": 1,
            }))
    } else {
        reqwest::Client::new()
            .post(url)
            .header(TOKEN_HEADER, payment)
            .json(&json!({
                "bankCode": "004", "bankAccountNumber": "300-1",
                "holderBusinessNumber": "0000000017", "source": "ADMISSION",
            }))
    }
}

const RECORDED: &[(&str, &str)] = &[
    ("POST", "/banking/payout-accounts/{merchantId}/designation"),
    ("PUT", "/banking/payout-accounts/{merchantId}"),
    ("POST", "/banking/account/register"),
    ("POST", "/banking/firmbanking/void"),
    ("POST", "/banking/firmbanking/close-as-not-paid"),
    (
        "POST",
        "/banking/statement-reconciliation/differences/{differenceId}/investigate",
    ),
    (
        "POST",
        "/banking/statement-reconciliation/differences/{differenceId}/resolve",
    ),
];

async fn a_difference(banking: &Banking) -> i64 {
    let day: time::Date = sqlx::query_scalar(
        "INSERT INTO pretend_bank_received_transfer \
         (request_id, bank_decision, money_moved, amount, from_account, to_account, received_at) \
         SELECT $1, 'ACCEPTED', true, 400, '300-1', $2, now() - interval '1 day' * (2 + kept.days) \
         FROM (SELECT count(*)::int AS days FROM bank_statement) kept \
         RETURNING (received_at AT TIME ZONE $3)::date",
    )
    .bind(support::new_request_id())
    .bind(support::COMPANY_BANK_ACCOUNT_NUMBER)
    .bind(crate::support::business_zone().name().to_owned())
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    banking.statements.reconcile(day).await.unwrap();
    sqlx::query_scalar(
        "SELECT max(difference_id) FROM bank_statement_difference WHERE state = 'OPEN'",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap()
}

async fn recorded(banking: &Banking) -> usize {
    banking
        .rows(
            "SELECT ((SELECT count(*) FROM bank_account_change) \
             + (SELECT count(*) FROM payout_designation) \
             + (SELECT count(*) FROM bank_transfer_closing) \
             + (SELECT count(*) FROM bank_statement_difference_change WHERE changed_by = 'STAFF'))::text",
        )
        .await[0]
        .parse()
        .unwrap()
}

#[tokio::test]
async fn every_route_that_changes_a_bank_account_writes_a_row_of_its_history() {
    let banking = Banking::start().await;
    banking.closes_the_old_payout_sender().await;
    banking.members.answer("1", Reply::member(true));

    for (method, path) in RECORDED {
        let path = if path.contains("{differenceId}") {
            path.replace("{differenceId}", &a_difference(&banking).await.to_string())
        } else {
            path.replace("{merchantId}", "1")
        };
        let before = recorded(&banking).await;
        let request = banking.client().post(format!("{}{path}", banking.service));
        let request = if path.starts_with("/banking/payout-accounts/") {
            on_a_payout_account(&banking, method, &path).await
        } else if path.starts_with("/banking/statement-reconciliation/") {
            request.header("x-jaypay-staff", STAFF).json(&json!({
                "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                "reason": "The bank confirmed the line",
                "reference": "BANK-CASE-1",
            }))
        } else if path.starts_with("/banking/firmbanking/") {
            request.json(&json!({
                "requestId": support::new_request_id(),
                "reasonCode": "OTHER",
                "reason": "The bank cannot find the transfer",
                "staff": STAFF,
            }))
        } else {
            request
                .header("content-type", "application/json")
                .body(registration("1", "100-1"))
        };
        let (status, body) = match *method {
            "POST" | "PUT" => banking.send(request).await,
            other => panic!("{other} {path} has no request in this test"),
        };

        assert_eq!(status, StatusCode::OK, "{method} {path}: {body}");
        assert!(
            recorded(&banking).await > before,
            "{method} {path} wrote no row"
        );
    }
}

#[tokio::test]
async fn a_registration_from_a_service_the_cluster_proved_records_that_the_name_is_proven() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));

    let (status, _) = banking
        .send(register(&banking, account("1", "100-1")).header("x-jaypay-service-proof", "PROVEN"))
        .await;

    assert_eq!(status, StatusCode::OK);
    let (_, history) = banking
        .send(
            banking
                .client()
                .get(format!("{}/banking/account/1/changes", banking.service))
                .header("x-jaypay-staff", STAFF),
        )
        .await;
    assert_eq!(history["changes"][0]["service"], CALLER);
    assert_eq!(history["changes"][0]["serviceProof"], "PROVEN");
}

#[tokio::test]
async fn only_a_change_by_a_service_says_how_its_name_was_known() {
    let banking = Banking::start().await;
    banking.members.answer("1", Reply::member(true));
    banking
        .post_json("/banking/account/register", &registration("1", "100-1"))
        .await;
    let insert = |by: &'static str, service: Option<&'static str>, proof: &'static str| {
        sqlx::query(
            "INSERT INTO bank_account_change \
             (membership_id, account_after, changed_by, staff, reason_code, reason, service, service_proof) \
             SELECT '1', max(registered_bank_account_id), $1, $2, 'OTHER', 'Looked', $3, $4 \
             FROM registered_bank_account",
        )
        .bind(by)
        .bind((by == "STAFF").then_some(STAFF))
        .bind(service)
        .bind(proof)
        .execute(banking.database.pool())
    };

    assert!(insert("SYSTEM", Some(CALLER), "PROVEN").await.is_ok());
    assert!(insert("SYSTEM", Some(CALLER), "TRUSTED").await.is_err());
    assert!(insert("STAFF", None, "DECLARED").await.is_err());
}
