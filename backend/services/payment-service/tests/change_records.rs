mod support;

use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{MERCHANT_STAFF, Payment};

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";

type Row = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn rows(service: &Payment) -> Vec<Row> {
    sqlx::query_as(
        "SELECT key_id, action, changed_by, staff, reason_code, reason, reference \
         FROM merchant_api_key_change ORDER BY change_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn keys(service: &Payment, merchant: &str) -> String {
    format!("{}/merchants/{merchant}/api-keys", service.service)
}

fn with_reason(request: RequestBuilder, body: Value) -> RequestBuilder {
    request
        .header("content-type", "application/json")
        .body(body.to_string())
}

fn reason() -> Value {
    json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "The merchant called", "reference": "CALL-7"})
}

fn staff_row(key: i64, action: &str) -> Row {
    (
        key,
        action.to_owned(),
        "STAFF".to_owned(),
        Some(MERCHANT_STAFF.to_owned()),
        Some("CUSTOMER_REQUEST".to_owned()),
        Some("The merchant called".to_owned()),
        Some("CALL-7".to_owned()),
    )
}

fn member_row(key: i64, action: &str) -> Row {
    (
        key,
        action.to_owned(),
        "MEMBER".to_owned(),
        None,
        None,
        None,
        None,
    )
}

#[tokio::test]
async fn issuing_and_revoking_a_key_write_rows_with_who_did_it_and_never_the_key() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();

    let (status, by_staff) = service
        .send(
            with_reason(service.client().post(keys(&service, &merchant)), reason())
                .header("x-jaypay-staff", MERCHANT_STAFF),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{by_staff}");
    let (status, by_member) = service
        .send(
            service
                .client()
                .post(keys(&service, &merchant))
                .header(SITE, "true")
                .header(MEMBER, &merchant),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{by_member}");
    let staff_key = by_staff["keyId"].as_i64().unwrap();
    let member_key = by_member["keyId"].as_i64().unwrap();
    let (status, _) = service
        .send(
            with_reason(
                service
                    .client()
                    .delete(format!("{}/{member_key}", keys(&service, &merchant))),
                reason(),
            )
            .header("x-jaypay-staff", MERCHANT_STAFF),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = service
        .send(
            service
                .client()
                .delete(format!("{}/{staff_key}", keys(&service, &merchant)))
                .header(SITE, "true")
                .header(MEMBER, &merchant),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (again, _) = service
        .send(
            service
                .client()
                .delete(format!("{}/{staff_key}", keys(&service, &merchant)))
                .header(SITE, "true")
                .header(MEMBER, &merchant),
        )
        .await;

    assert_eq!(again, StatusCode::OK);
    assert_eq!(
        rows(&service).await,
        [
            staff_row(staff_key, "ISSUED"),
            member_row(member_key, "ISSUED"),
            staff_row(member_key, "REVOKED"),
            member_row(staff_key, "REVOKED"),
        ]
    );
    let everything: Vec<String> = sqlx::query_scalar(
        "SELECT row_to_json(merchant_api_key_change)::text FROM merchant_api_key_change",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    for shown in [&by_staff["key"], &by_member["key"]] {
        let shown = shown.as_str().unwrap();
        assert!(
            everything.iter().all(|row| !row.contains(shown)),
            "{everything:?}"
        );
    }
}

#[tokio::test]
async fn a_key_change_by_staff_without_a_reason_or_a_name_is_refused_and_changes_nothing() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();

    let mut answers = Vec::new();
    for (staff, body) in [
        (Some(MERCHANT_STAFF), None),
        (
            Some(MERCHANT_STAFF),
            Some(json!({"reasonCode": "BECAUSE", "reason": "Looked"})),
        ),
        (None, Some(reason())),
        (Some("  "), Some(reason())),
    ] {
        let mut request = service.client().post(keys(&service, &merchant));
        if let Some(body) = body {
            request = with_reason(request, body);
        }
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let (status, body) = service.send(request).await;
        answers.push((status.as_u16(), body["error"].as_str().unwrap().to_owned()));
    }

    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED".to_owned()),
            (400, "REVIEW_REASON_CODE_UNKNOWN".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
            (403, "STAFF_NOT_NAMED".to_owned()),
        ]
    );
    let issued: i64 = sqlx::query_scalar("SELECT count(*) FROM merchant_api_key")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(issued, 0);
    assert_eq!(rows(&service).await, []);
}

#[tokio::test]
async fn a_key_change_whose_row_cannot_be_written_changes_nothing() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let (_, issued) = service
        .send(service.by_staff(service.client().post(keys(&service, &merchant))))
        .await;
    sqlx::query(
        "ALTER TABLE merchant_api_key_change ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER') NOT VALID",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    let (issuing, _) = service
        .send(service.by_staff(service.client().post(keys(&service, &merchant))))
        .await;
    let (revoking, _) = service
        .send(service.by_staff(service.client().delete(format!(
            "{}/{}",
            keys(&service, &merchant),
            issued["keyId"]
        ))))
        .await;

    assert_eq!(issuing, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(revoking, StatusCode::INTERNAL_SERVER_ERROR);
    let stored: Vec<(i64, bool)> =
        sqlx::query_as("SELECT key_id, revoked_at IS NULL FROM merchant_api_key")
            .fetch_all(service.database.pool())
            .await
            .unwrap();
    assert_eq!(stored, [(issued["keyId"].as_i64().unwrap(), true)]);
}

#[tokio::test]
async fn a_row_names_a_service_only_when_the_system_made_the_change() {
    let service = Payment::start().await;
    let pool = service.database.pool();
    let insert =
        |changed_by: &'static str, staff: Option<&'static str>, service: Option<&'static str>| {
            sqlx::query(
                "INSERT INTO merchant_api_key_change \
             (merchant_id, key_id, action, changed_by, staff, reason_code, reason, service) \
             VALUES (9001, 1, 'ISSUED', $1, $2, 'OTHER', 'Checked', $3)",
            )
            .bind(changed_by)
            .bind(staff)
            .bind(service)
            .execute(pool)
        };

    let member_naming_a_service = insert("MEMBER", None, Some("payment-service")).await;
    let staff_naming_a_service =
        insert("STAFF", Some(MERCHANT_STAFF), Some("payment-service")).await;
    let system_naming_none = insert("SYSTEM", None, None).await;
    let system_naming_one = insert("SYSTEM", None, Some("payment-service")).await;

    assert!(member_naming_a_service.is_err());
    assert!(staff_naming_a_service.is_err());
    assert!(system_naming_none.is_err());
    assert!(system_naming_one.is_ok(), "{system_naming_one:?}");
}

#[tokio::test]
async fn a_row_of_the_key_history_is_neither_changed_nor_deleted() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    service
        .send(service.by_staff(service.client().post(keys(&service, &merchant))))
        .await;
    let pool = service.database.pool();

    let changed = sqlx::query("UPDATE merchant_api_key_change SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM merchant_api_key_change")
        .execute(pool)
        .await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(rows(&service).await.len(), 1);
}

#[tokio::test]
async fn staff_and_the_merchant_read_the_key_history_newest_first_and_only_staff_reads_who_changed_it()
 {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let other = service.jaypay.merchant();
    let (_, issued) = service
        .send(service.by_staff(service.client().post(keys(&service, &merchant))))
        .await;
    service
        .send(service.by_staff(service.client().delete(format!(
            "{}/{}",
            keys(&service, &merchant),
            issued["keyId"]
        ))))
        .await;
    let url = format!("{}/merchants/{merchant}/api-key-changes", service.service);

    let (status, by_staff) = service
        .send(
            service
                .client()
                .get(&url)
                .header("x-jaypay-staff", "operator-park"),
        )
        .await;
    let (_, by_member) = service
        .send(
            service
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, &merchant)
                .header("x-jaypay-staff", "operator-park"),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{by_staff}");
    let changes = by_staff["changes"].as_array().unwrap();
    assert_eq!(by_staff["nextBefore"], Value::Null);
    assert_eq!(
        changes
            .iter()
            .map(|change| change["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["REVOKED", "ISSUED"]
    );
    let newest = &changes[0];
    assert_eq!(newest["keyId"], issued["keyId"]);
    assert_eq!(newest["prefix"], issued["prefix"]);
    assert_eq!(newest["changedBy"], "STAFF");
    assert_eq!(newest["staff"], MERCHANT_STAFF);
    assert_eq!(newest.get("service"), Some(&Value::Null), "{newest}");
    assert_eq!(newest["reasonCode"], "CUSTOMER_REQUEST");
    assert_eq!(newest["reason"], "The merchant asked for it");
    assert!(newest["changedAt"].is_string());
    let mut without_staff = by_staff.clone();
    for change in without_staff["changes"].as_array_mut().unwrap() {
        change["staff"] = Value::Null;
    }
    assert_eq!(by_member, without_staff);

    let (_, first) = service
        .send(service.client().get(&url).query(&[("size", "1")]))
        .await;
    assert_eq!(first["nextBefore"], newest["changeId"]);
    for (request, expected, refusal) in [
        (
            service
                .client()
                .get(&url)
                .header(SITE, "true")
                .header(MEMBER, &other),
            StatusCode::FORBIDDEN,
            "NOT_YOUR_MEMBERSHIP",
        ),
        (
            service.client().get(&url).query(&[("size", "201")]),
            StatusCode::BAD_REQUEST,
            "INVALID_PAGE",
        ),
    ] {
        let (status, body) = service.send(request).await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["error"], refusal, "{body}");
    }
}

const RECORDED: &[(&str, &str)] = &[
    ("POST", "/merchants/{merchantId}/api-keys"),
    ("DELETE", "/merchants/{merchantId}/api-keys/{keyId}"),
];

#[tokio::test]
async fn every_route_that_changes_an_api_key_writes_a_row_of_its_history() {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant();
    let (_, issued) = service
        .send(service.by_staff(service.client().post(keys(&service, &merchant))))
        .await;

    for (method, path) in RECORDED {
        let before = rows(&service).await.len();
        let url = format!(
            "{}{}",
            service.service,
            path.replace("{merchantId}", &merchant)
                .replace("{keyId}", &issued["keyId"].to_string())
        );
        let request = match *method {
            "POST" => service.client().post(url),
            "DELETE" => service.client().delete(url),
            other => panic!("{other} {path} has no request in this test"),
        };
        let (status, body) = service.send(service.by_staff(request)).await;

        assert_eq!(status, StatusCode::OK, "{method} {path}: {body}");
        assert!(
            rows(&service).await.len() > before,
            "{method} {path} wrote no row"
        );
    }
}
