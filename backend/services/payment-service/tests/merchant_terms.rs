mod support;

use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{Payment, admission_of, error, payment, request_id};
use uuid::Uuid;

const STAFF: &str = "operator-kim";
const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";
const ENROLLED_REASON: &str = "Admitted as a merchant at the default fee rate of payment-service";

type Row = (
    String,
    Option<String>,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

fn row(
    term: &str,
    before: Option<&str>,
    after: &str,
    code: &str,
    reason: &str,
    reference: Option<&str>,
    staff: Option<&str>,
) -> Row {
    (
        term.to_owned(),
        before.map(str::to_owned),
        after.to_owned(),
        code.to_owned(),
        reason.to_owned(),
        reference.map(str::to_owned),
        staff.map(str::to_owned),
    )
}

fn enrolled(fee_rate: &str) -> [Row; 2] {
    [
        row(
            "FEE_RATE",
            None,
            fee_rate,
            "ENROLLED",
            ENROLLED_REASON,
            None,
            None,
        ),
        row(
            "STATUS",
            None,
            "ACTIVE",
            "ENROLLED",
            ENROLLED_REASON,
            None,
            None,
        ),
    ]
}

async fn rows(service: &Payment, merchant: &str) -> Vec<Row> {
    sqlx::query_as(
        "SELECT term, value_before, value_after, reason_code, reason, reference, staff \
         FROM merchant_term_change WHERE merchant_id = $1 ORDER BY change_id",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn change(
    service: &Payment,
    merchant: &str,
    staff: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .put(format!("{}/merchants/{merchant}", service.service))
        .json(&body);
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    service.send(request).await
}

async fn changed(service: &Payment, merchant: &str, body: Value) -> Value {
    let (status, answer) = change(service, merchant, Some(STAFF), body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn first_payment(service: &Payment, merchant: &str) {
    let payer = service.jaypay.member_with_balance(10000);
    service
        .pay(&payment(&request_id(), &payer, merchant, "3000"))
        .await;
}

fn get(service: &Payment, path: &str) -> RequestBuilder {
    service.client().get(format!("{}{path}", service.service))
}

async fn read(service: &Payment, request: RequestBuilder) -> Value {
    let (status, body) = service.send(request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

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

#[tokio::test]
async fn every_change_of_the_fee_rate_or_the_status_writes_a_row_with_both_values_the_staff_member_and_the_reason()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    first_payment(&service, &merchant).await;
    first_payment(&service, &merchant).await;
    assert_eq!(rows(&service, &merchant).await, enrolled("250"));

    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 300, "merchantStatus": "ACTIVE", "reasonCode": "CUSTOMER_REQUEST", "reason": " The new contract ", "reference": " CONTRACT-7 "}),
    )
    .await;
    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 300, "merchantStatus": "ACTIVE", "reasonCode": "OTHER", "reason": "Saved twice"}),
    )
    .await;
    let suspended = changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 300, "merchantStatus": "SUSPENDED", "reasonCode": "OTHER", "reason": "Chargebacks under review"}),
    )
    .await;

    assert_eq!(suspended["merchantStatus"], "SUSPENDED");
    assert_eq!(suspended["feeRateBasisPoints"], 300);
    let [fee_rate, status] = enrolled("250");
    assert_eq!(
        rows(&service, &merchant).await,
        [
            fee_rate,
            status,
            row(
                "FEE_RATE",
                Some("250"),
                "300",
                "CUSTOMER_REQUEST",
                "The new contract",
                Some("CONTRACT-7"),
                Some(STAFF)
            ),
            row(
                "STATUS",
                Some("ACTIVE"),
                "SUSPENDED",
                "OTHER",
                "Chargebacks under review",
                None,
                Some(STAFF)
            ),
        ]
    );
    let stamped = service
        .count("SELECT count(*) FROM merchant_term_change WHERE changed_at > now() - interval '1 minute'")
        .await;
    assert_eq!(stamped, 4);
}

#[tokio::test]
async fn a_change_by_staff_before_the_first_payment_follows_the_rows_of_the_admission() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;

    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 120, "merchantStatus": "SUSPENDED", "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "Signed up with a reduced rate"}),
    )
    .await;
    service
        .post(&payment(
            &request_id(),
            &service.jaypay.member_with_balance(10000),
            &merchant,
            "3000",
        ))
        .await;

    assert_eq!(
        rows(&service, &merchant).await,
        [
            row(
                "FEE_RATE",
                None,
                "250",
                "ENROLLED",
                ENROLLED_REASON,
                None,
                None
            ),
            row(
                "STATUS",
                None,
                "ACTIVE",
                "ENROLLED",
                ENROLLED_REASON,
                None,
                None
            ),
            row(
                "FEE_RATE",
                Some("250"),
                "120",
                "CONFIRMED_WITH_THE_OTHER_SIDE",
                "Signed up with a reduced rate",
                None,
                Some(STAFF)
            ),
            row(
                "STATUS",
                Some("ACTIVE"),
                "SUSPENDED",
                "CONFIRMED_WITH_THE_OTHER_SIDE",
                "Signed up with a reduced rate",
                None,
                Some(STAFF)
            ),
        ]
    );
}

#[tokio::test]
async fn a_change_without_a_reason_a_known_reason_code_or_a_named_staff_member_is_refused_and_changes_nothing()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    first_payment(&service, &merchant).await;
    let terms = json!({"feeRateBasisPoints": 0, "merchantStatus": "SUSPENDED"});
    let with = |extra: Value| {
        let mut body = terms.clone();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };

    let refused = [
        change(
            &service,
            &merchant,
            Some(STAFF),
            with(json!({"reasonCode": "OTHER"})),
        )
        .await,
        change(
            &service,
            &merchant,
            Some(STAFF),
            with(json!({"reasonCode": "OTHER", "reason": "   "})),
        )
        .await,
        change(
            &service,
            &merchant,
            Some(STAFF),
            with(json!({"reason": "Looked at it"})),
        )
        .await,
        change(
            &service,
            &merchant,
            Some(STAFF),
            with(json!({"reasonCode": "BECAUSE", "reason": "Looked at it"})),
        )
        .await,
        change(
            &service,
            &merchant,
            None,
            with(json!({"reasonCode": "OTHER", "reason": "Looked at it"})),
        )
        .await,
        change(
            &service,
            &merchant,
            Some("  "),
            with(json!({"reasonCode": "OTHER", "reason": "Looked at it"})),
        )
        .await,
    ];

    let answers: Vec<_> = refused
        .iter()
        .map(|(status, body)| (status.as_u16(), error(body).to_owned()))
        .collect();
    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
        ]
    );
    let (_, merchant_now) = service.get(&format!("/merchants/{merchant}")).await;
    assert_eq!(merchant_now["feeRateBasisPoints"], 250);
    assert_eq!(merchant_now["merchantStatus"], "ACTIVE");
    assert_eq!(rows(&service, &merchant).await, enrolled("250"));
}

#[tokio::test]
async fn a_row_of_the_history_is_neither_changed_nor_deleted() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    first_payment(&service, &merchant).await;
    let pool = service.database.pool();

    let changed = sqlx::query("UPDATE merchant_term_change SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM merchant_term_change")
        .execute(pool)
        .await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(rows(&service, &merchant).await, enrolled("250"));
}

#[tokio::test]
async fn a_change_or_an_admission_whose_row_cannot_be_written_changes_nothing() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    first_payment(&service, &merchant).await;
    let newcomer = service.jaypay.corporate_member();
    service
        .jaypay
        .registers_account(&newcomer, "Shinhan", "110-333-444444");
    sqlx::query(
        "ALTER TABLE merchant_term_change ADD CONSTRAINT refuses_every_row CHECK (term = 'NEVER') NOT VALID",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    let (status, _) = change(
        &service,
        &merchant,
        Some(STAFF),
        json!({"feeRateBasisPoints": 0, "merchantStatus": "SUSPENDED", "reasonCode": "OTHER", "reason": "Looked at it"}),
    )
    .await;
    let (first, _) = service.admit(&newcomer, admission_of(&newcomer)).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (_, merchant_now) = service.get(&format!("/merchants/{merchant}")).await;
    assert_eq!(merchant_now["feeRateBasisPoints"], 250);
    assert_eq!(merchant_now["merchantStatus"], "ACTIVE");
    assert_eq!(first, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        service.get(&format!("/merchants/{newcomer}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM merchant_admission")
            .await,
        1
    );
    assert_eq!(service.count("SELECT count(*) FROM merchant").await, 1);
    assert_eq!(rows(&service, &newcomer).await, []);
    assert_eq!(rows(&service, &merchant).await, enrolled("250"));
}

#[tokio::test]
async fn the_merchant_reads_when_and_why_it_was_switched_off_until_it_is_switched_on_again() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    first_payment(&service, &merchant).await;
    let own = credential(&service, &merchant).await;
    let url = format!("/merchants/{merchant}");

    let on = read(&service, get(&service, &url).bearer_auth(&own)).await;
    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 250, "merchantStatus": "SUSPENDED", "reasonCode": "OTHER", "reason": "Chargebacks under review", "reference": "RISK-3"}),
    )
    .await;
    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 200, "merchantStatus": "SUSPENDED", "reasonCode": "CUSTOMER_REQUEST", "reason": "A lower rate"}),
    )
    .await;
    let off = read(&service, get(&service, &url).bearer_auth(&own)).await;
    let off_by_member = read(
        &service,
        get(&service, &url)
            .header(SITE, "true")
            .header(MEMBER, &merchant),
    )
    .await;
    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 200, "merchantStatus": "ACTIVE", "reasonCode": "OTHER", "reason": "Cleared"}),
    )
    .await;
    let on_again = read(&service, get(&service, &url)).await;

    for unsuspended in [&on, &on_again] {
        assert_eq!(unsuspended["merchantStatus"], "ACTIVE", "{unsuspended}");
        assert_eq!(unsuspended["suspendedAt"], Value::Null, "{unsuspended}");
        assert_eq!(
            unsuspended["suspensionReasonCode"],
            Value::Null,
            "{unsuspended}"
        );
        assert_eq!(
            unsuspended["suspensionReason"],
            Value::Null,
            "{unsuspended}"
        );
    }
    assert_eq!(off["merchantStatus"], "SUSPENDED");
    assert_eq!(off["feeRateBasisPoints"], 200);
    assert!(off["suspendedAt"].is_string(), "{off}");
    assert_eq!(off["suspensionReasonCode"], "OTHER");
    assert_eq!(off["suspensionReason"], "Chargebacks under review");
    assert!(!off.to_string().contains(STAFF), "{off}");
    assert_eq!(off_by_member["representativeName"], "Kim Representative");
    assert_eq!(off["representativeName"], Value::Null, "{off}");
    let mut without_the_representative = off_by_member.clone();
    without_the_representative
        .as_object_mut()
        .unwrap()
        .remove("representativeName");
    assert_eq!(without_the_representative, off);
}

#[tokio::test]
async fn the_merchant_and_staff_read_its_history_newest_first_and_only_staff_reads_who_changed_it()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let other = service.merchant().await;
    first_payment(&service, &merchant).await;
    first_payment(&service, &other).await;
    changed(
        &service,
        &merchant,
        json!({"feeRateBasisPoints": 300, "merchantStatus": "ACTIVE", "reasonCode": "CUSTOMER_REQUEST", "reason": "The new contract", "reference": "CONTRACT-7"}),
    )
    .await;
    let own = credential(&service, &merchant).await;
    let of_other = credential(&service, &other).await;
    let url = format!("/merchants/{merchant}/changes");

    let by_console = read(
        &service,
        get(&service, &url)
            .header("x-jaypay-staff", "operator-park")
            .bearer_auth(Uuid::new_v4().to_string()),
    )
    .await;
    let by_key = read(&service, get(&service, &url).bearer_auth(&own)).await;
    let by_member = read(
        &service,
        get(&service, &url)
            .header(SITE, "true")
            .header(MEMBER, &merchant),
    )
    .await;
    let by_member_naming_staff = read(
        &service,
        get(&service, &url)
            .header(SITE, "true")
            .header(MEMBER, &merchant)
            .header("x-jaypay-staff", "operator-park"),
    )
    .await;
    let unmarked = read(&service, get(&service, &url)).await;

    let changes = by_console["changes"].as_array().unwrap();
    assert_eq!(by_console["nextBefore"], Value::Null);
    let summary: Vec<_> = changes
        .iter()
        .map(|change| {
            format!(
                "{} {} {} {} {} {}",
                change["term"].as_str().unwrap(),
                change["valueBefore"].as_str().unwrap_or("-"),
                change["valueAfter"].as_str().unwrap(),
                change["reasonCode"].as_str().unwrap(),
                change["changedBy"].as_str().unwrap(),
                change["staff"].as_str().unwrap_or("-"),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            format!("FEE_RATE 250 300 CUSTOMER_REQUEST STAFF {STAFF}"),
            "STATUS - ACTIVE ENROLLED SYSTEM -".to_owned(),
            "FEE_RATE - 250 ENROLLED SYSTEM -".to_owned(),
        ]
    );
    assert_eq!(changes[0]["reason"], "The new contract");
    assert_eq!(changes[0]["reference"], "CONTRACT-7");
    assert_eq!(changes[2]["reason"], ENROLLED_REASON);
    assert!(changes[0]["changedAt"].is_string());
    assert!(changes[0]["changeId"].as_i64().unwrap() > changes[1]["changeId"].as_i64().unwrap());
    let mut without_staff = by_console.clone();
    without_staff["changes"][0]["staff"] = Value::Null;
    for merchant_read in [&by_key, &by_member, &by_member_naming_staff, &unmarked] {
        assert_eq!(merchant_read, &without_staff);
    }

    let first = read(&service, get(&service, &url).query(&[("size", "1")])).await;
    assert_eq!(first["changes"].as_array().unwrap().len(), 1);
    assert_eq!(first["nextBefore"], changes[0]["changeId"]);

    for (request, expected, refusal) in [
        (
            get(&service, &url).bearer_auth(&of_other),
            StatusCode::FORBIDDEN,
            "NOT_YOUR_MERCHANT",
        ),
        (
            get(&service, &url)
                .header(SITE, "true")
                .header(MEMBER, &other),
            StatusCode::FORBIDDEN,
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            get(
                &service,
                &format!("/merchants/{}/changes", service.jaypay.corporate_member()),
            ),
            StatusCode::NOT_FOUND,
            "MERCHANT_NOT_FOUND",
        ),
        (
            get(&service, &url).query(&[("size", "0")]),
            StatusCode::BAD_REQUEST,
            "INVALID_PAGE",
        ),
    ] {
        let (status, body) = service.send(request).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(error(&body), refusal, "{body}");
    }
}
