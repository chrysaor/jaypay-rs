mod support;

use std::collections::BTreeSet;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const VIEWER: &str = "settlement-viewer";
const OPERATOR: &str = "settlement-operator";
const MANAGER: &str = "settlement-manager";
const EVERY_GROUP: &str = "finance,merchant-operations,risk";
const ACCOUNT: (&str, &str) = ("jaybank", "110-234-567890");
const ROW_LIMIT: i64 = 50_000;
const NEVER_THE_SAME_TWICE: [&str; 1] = ["waitingSeconds"];

struct Listing {
    list: &'static str,
    export: &'static str,
    rows_under: Option<&'static str>,
    role: &'static str,
}

const LISTINGS: [Listing; 10] = [
    Listing {
        list: "/settlement/payouts?status=UNCONFIRMED",
        export: "/settlement/payouts/export?status=UNCONFIRMED",
        rows_under: Some("payouts"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/unpaid-payments",
        export: "/settlement/unpaid-payments/export",
        rows_under: Some("payments"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/merchant-reconciliation",
        export: "/settlement/merchant-reconciliation/export",
        rows_under: Some("mismatches"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/merchant-reconciliation/schedule/changes",
        export: "/settlement/merchant-reconciliation/schedule/changes/export",
        rows_under: Some("changes"),
        role: VIEWER,
    },
    Listing {
        list: "/settlement/payout-stop/merchants",
        export: "/settlement/payout-stop/merchants/export",
        rows_under: Some("stops"),
        role: VIEWER,
    },
    Listing {
        list: "/settlement/approvals",
        export: "/settlement/approvals/export",
        rows_under: Some("approvals"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/refunds?status=SUCCEEDED",
        export: "/settlement/refunds/export?status=SUCCEEDED",
        rows_under: Some("refunds"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/negative-balances",
        export: "/settlement/negative-balances/export",
        rows_under: Some("merchants"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/webhook-deliveries",
        export: "/settlement/webhook-deliveries/export",
        rows_under: Some("deliveries"),
        role: OPERATOR,
    },
    Listing {
        list: "/settlement/exports",
        export: "/settlement/exports/export",
        rows_under: Some("exports"),
        role: MANAGER,
    },
];

struct Answer {
    status: StatusCode,
    content_type: String,
    disposition: String,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    fn table(&self) -> Vec<Vec<String>> {
        cells(
            self.text
                .strip_prefix('\u{feff}')
                .expect("the file starts with a byte order mark"),
        )
    }

    fn file_name(&self) -> &str {
        self.disposition
            .strip_prefix("attachment; filename=\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_default()
    }
}

fn cells(text: &str) -> Vec<Vec<String>> {
    let mut table = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match (quoted, character) {
            (true, '"') if characters.peek() == Some(&'"') => {
                characters.next();
                cell.push('"');
            }
            (true, '"') => quoted = false,
            (true, other) => cell.push(other),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut cell)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut cell));
                table.push(std::mem::take(&mut row));
            }
            (false, other) => cell.push(other),
        }
    }
    assert!(!quoted && cell.is_empty() && row.is_empty(), "{text}");
    table
}

async fn read_as(
    service: &Payment,
    path: &str,
    staff: Option<&str>,
    role: &str,
    groups: &str,
) -> Answer {
    let mut request = reqwest::Client::new().get(format!("{}{path}", service.service));
    request = match staff {
        Some(staff) => request
            .header("x-jaypay-staff", staff)
            .header("x-jaypay-staff-roles", role)
            .header("x-jaypay-staff-groups", groups),
        None => request.header("x-jaypay-service", "smoke"),
    };
    let response = request.send().await.unwrap();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    Answer {
        status: response.status(),
        content_type: header("content-type"),
        disposition: header("content-disposition"),
        text: response.text().await.unwrap(),
    }
}

async fn read(service: &Payment, path: &str, staff: &str, role: &str) -> Answer {
    read_as(service, path, Some(staff), role, EVERY_GROUP).await
}

fn shown(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn rows_of(listing: &Listing, answer: &Value) -> Vec<Value> {
    listing
        .rows_under
        .map_or(answer, |field| &answer[field])
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn execute(service: &Payment, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn execute_without_time_limit(service: &Payment, sql: &str) {
    execute(
        service,
        &format!("BEGIN; SET LOCAL statement_timeout = 0; {sql}; COMMIT"),
    )
    .await;
}

async fn change_schedule(service: &Payment, seconds: i64, reason: &str) {
    let (status, answer) = service
        .send(
            service
                .client()
                .put(format!(
                    "{}/settlement/merchant-reconciliation/schedule",
                    service.service
                ))
                .header("x-jaypay-staff", "manager-kim")
                .json(&json!({"everySeconds": seconds, "reasonCode": "OTHER", "reason": reason})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn stop_payouts_of(service: &Payment, merchant: &str) {
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/settlement/payout-stop", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .json(&service.naming_the_stop(json!({
                    "merchantId": merchant,
                    "reasonCode": "OTHER",
                    "reason": "The merchant is under review",
                    "reference": "CASE-37",
                }))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn every_list_has_a_row(service: &Payment) -> String {
    service.jaypay.with(|ledger| ledger.next_member = 1_000_000);
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    assert_eq!(merchant, "1009001");
    let payment = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    change_schedule(service, 600, "The month end needs it sooner").await;
    stop_payouts_of(service, &merchant).await;
    execute(
        service,
        &format!(
            "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                 VALUES ({merchant}, 300, 'ACTIVE') ON CONFLICT (merchant_id) DO NOTHING; \
             INSERT INTO merchant_reconciliation_mismatch \
                 (merchant_id, equation, expected, in_flight, found, first_seen_at, last_checked_at) \
                 VALUES ({merchant}, 'SALES', 10000, 0, 9700, now(), now()); \
             INSERT INTO approval_request \
                 (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
                 VALUES ('CLOSE_AS_PAID', 'payment:payout:1', 250000, 'SECOND_PERSON', 'AMOUNT', 'manager-kim', \
                         'OTHER', 'The bank confirmed it', 'BANK-37', \
                         '{{\"merchantId\": \"{merchant}\", \"payoutId\": 1}}', 'WAITING'); \
             INSERT INTO approval_decision (approval_id, decision, staff, reason_code, reason) \
                 SELECT approval_id, 'REQUESTED', 'manager-kim', 'OTHER', 'The bank confirmed it' \
                 FROM approval_request; \
             INSERT INTO refund \
                 (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, merchant_share, reason, \
                  memo, requester_kind, requester, refund_status, requested_at, concluded_at, after_payout) \
                 VALUES ({payment}, {merchant}, 1000007, 'refund-37', 20000, 600, 19400, 'DUPLICATE', \
                         'Paid twice', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now(), true); \
             INSERT INTO webhook_endpoint (merchant_id, url, endpoint_status, sealed_signing_secret) \
                 VALUES ({merchant}, 'https://merchant.example/hooks', 'ENABLED', md5(random()::text)); \
             INSERT INTO webhook_event (event_id, merchant_id, event_type, refund_id, body, created_at) \
                 SELECT gen_random_uuid(), {merchant}, 'refund.succeeded', refund_id, '{{}}', now() FROM refund; \
             INSERT INTO webhook_delivery \
                 (event_id, endpoint_id, merchant_id, delivery_status, attempts, last_status_code, last_tried_at, failed_at) \
                 SELECT event_id, endpoint_id, {merchant}, 'FAILED', 8, 500, now(), now() \
                 FROM webhook_event, webhook_endpoint;"
        ),
    )
    .await;
    let seeded = read(
        service,
        "/settlement/unpaid-payments/export",
        "operator-lee",
        OPERATOR,
    )
    .await;
    assert_eq!(seeded.status, StatusCode::OK, "{}", seeded.text);
    merchant
}

fn compared(listing: &Listing, role: &str, listed: &Value, exported: &Answer) -> usize {
    let rows = rows_of(listing, listed);
    assert!(
        !rows.is_empty(),
        "{} holds no row to compare: {listed}",
        listing.list
    );
    assert_eq!(exported.status, StatusCode::OK, "{}", exported.text);
    assert_eq!(exported.content_type, "text/csv; charset=utf-8");
    let table = exported.table();
    let header = &table[0];
    assert_eq!(table.len(), rows.len() + 1, "{} {role}", listing.export);
    for (row, line) in rows.iter().zip(&table[1..]) {
        let on_screen: BTreeSet<String> = row
            .as_object()
            .unwrap()
            .keys()
            .map(|field| {
                if field == "bankAccountNumber" {
                    "bankAccountLast4".to_owned()
                } else {
                    field.clone()
                }
            })
            .collect();
        assert_eq!(
            header.iter().cloned().collect::<BTreeSet<_>>(),
            on_screen,
            "{} {role}",
            listing.export
        );
        assert_eq!(header.len(), on_screen.len(), "{}", listing.export);
        for (column, cell) in header.iter().zip(line) {
            if NEVER_THE_SAME_TWICE.contains(&column.as_str()) {
                continue;
            }
            let expected = if column == "bankAccountLast4" {
                let number = row["bankAccountNumber"].as_str().unwrap();
                number[number.len() - 4..].to_owned()
            } else {
                shown(&row[column.as_str()])
            };
            assert_eq!(cell, &expected, "{} {role} {column}", listing.export);
        }
    }
    rows.len()
}

#[tokio::test]
async fn each_role_exports_the_columns_and_the_values_it_reads_on_the_site() {
    let service = Payment::start().await;
    let merchant = every_list_has_a_row(&service).await;

    for (role, opens) in [(VIEWER, 2), (OPERATOR, 9), (MANAGER, 10)] {
        let mut opened = 0;
        for listing in &LISTINGS {
            let listed = read(&service, listing.list, "staff-of-the-test", role).await;
            let exported = read(&service, listing.export, "staff-of-the-test", role).await;
            let role_opens = [VIEWER, OPERATOR, MANAGER]
                .iter()
                .position(|each| *each == role)
                >= [VIEWER, OPERATOR, MANAGER]
                    .iter()
                    .position(|each| *each == listing.role);
            if !role_opens {
                assert_eq!(listed.status, StatusCode::FORBIDDEN, "{}", listing.list);
                assert_eq!(exported.status, StatusCode::FORBIDDEN, "{}", listing.export);
                assert_eq!(error(&exported.json()), "VIEW_NOT_OPEN");
                continue;
            }
            assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
            compared(listing, role, &listed.json(), &exported);
            opened += 1;
        }
        assert_eq!(opened, opens, "{role}");
    }

    let payouts = &LISTINGS[0];
    let as_operator = read(&service, payouts.export, "operator-lee", OPERATOR).await;
    let table = as_operator.table();
    let column = |name: &str| table[0].iter().position(|each| each == name).unwrap();
    assert_eq!(table[1][column("merchantId")], "10••••01");
    assert_eq!(table[1][column("bankAccountLast4")], "7890");
    assert_eq!(table[1][column("amount")], "9700");
    assert!(
        !as_operator.text.contains(ACCOUNT.1) && !as_operator.text.contains(&merchant),
        "{}",
        as_operator.text
    );
    let as_manager = read(&service, payouts.export, "manager-kim", MANAGER).await;
    let table = as_manager.table();
    assert_eq!(table[1][column("merchantId")], merchant);
    assert_eq!(table[1][column("bankAccountLast4")], "7890");
    assert!(!as_manager.text.contains(ACCOUNT.1), "{}", as_manager.text);

    let approvals = read(&service, LISTINGS[5].export, "operator-lee", OPERATOR).await;
    assert!(
        !approvals.text.contains(&merchant) && approvals.text.contains("10••••01"),
        "{}",
        approvals.text
    );
}

#[tokio::test]
async fn an_export_is_refused_outside_the_groups_of_its_view_and_without_a_staff_member() {
    let service = Payment::start().await;

    let outside = read_as(
        &service,
        "/settlement/payouts/export?status=PAID",
        Some("manager-kim"),
        MANAGER,
        "risk",
    )
    .await;
    assert_eq!(outside.status, StatusCode::FORBIDDEN, "{}", outside.text);
    assert_eq!(error(&outside.json()), "VIEW_NOT_OPEN");

    let unnamed = read_as(
        &service,
        "/settlement/payouts/export?status=PAID",
        None,
        "",
        "",
    )
    .await;
    assert_eq!(unnamed.status, StatusCode::FORBIDDEN, "{}", unnamed.text);
    assert_eq!(error(&unnamed.json()), "STAFF_NOT_NAMED");

    let unknown = read(
        &service,
        "/settlement/payouts/export?status=LOST",
        "manager-kim",
        MANAGER,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.text);
    assert_eq!(error(&unknown.json()), "PAYOUT_STATUS_UNKNOWN");

    assert_eq!(
        service
            .count("SELECT count(*) FROM settlement_export")
            .await,
        0
    );
}

#[tokio::test]
async fn an_export_holds_every_row_the_filter_selects_and_not_only_the_page_of_the_site() {
    let service = Payment::start().await;
    execute(
        &service,
        "INSERT INTO merchant_reconciliation_schedule_change \
             (every_seconds_before, every_seconds_after, reason_code, reason, staff) \
         SELECT 3600, 600 + number, 'OTHER', 'Change ' || number, 'manager-kim' \
         FROM generate_series(1, 450) AS number",
    )
    .await;
    let listing = &LISTINGS[3];

    let page = read(&service, listing.list, "viewer-han", VIEWER).await;
    assert_eq!(page.json()["changes"].as_array().unwrap().len(), 50);

    let exported = read(&service, listing.export, "viewer-han", VIEWER).await;
    assert_eq!(exported.status, StatusCode::OK, "{}", exported.text);
    let table = exported.table();
    assert_eq!(table.len(), 451);
    let reason = table[0].iter().position(|each| each == "reason").unwrap();
    let reasons: BTreeSet<&str> = table[1..].iter().map(|row| row[reason].as_str()).collect();
    for number in 1..=450 {
        assert!(reasons.contains(format!("Change {number}").as_str()));
    }

    let name = exported.file_name();
    let stamp = name
        .strip_prefix("reconciliation-schedule-changes-all-")
        .and_then(|rest| rest.strip_suffix(".csv"))
        .unwrap_or_else(|| panic!("{name}"));
    assert_eq!(stamp.len(), "20261207T101500Z".len(), "{name}");
    assert!(
        stamp.ends_with('Z') && stamp.as_bytes()[8] == b'T',
        "{name}"
    );

    let filtered = read(
        &service,
        "/settlement/payouts/export?status=NEEDS_REVIEW",
        "manager-kim",
        MANAGER,
    )
    .await;
    assert!(
        filtered
            .file_name()
            .starts_with("payouts-status-NEEDS_REVIEW-"),
        "{}",
        filtered.file_name()
    );
    assert_eq!(filtered.table().len(), 1);
}

#[tokio::test]
async fn a_cell_that_starts_like_a_formula_is_exported_as_text() {
    let service = Payment::start().await;
    let planted = "=HYPERLINK(\"https://evil.example\",\"Pay, here\")";
    let merchant = service.jaypay.merchant_with_account(planted, ACCOUNT.1);
    service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(ACCOUNT.1.to_owned()));
    service.settle().await;
    for (seconds, reason) in [
        (600, "+1+1"),
        (700, "-2+3"),
        (800, "@SUM(A1)"),
        (900, "Plain, with a comma and a \"quote\""),
    ] {
        change_schedule(&service, seconds, reason).await;
    }

    let payouts = read(
        &service,
        "/settlement/payouts/export?status=UNCONFIRMED",
        "manager-kim",
        MANAGER,
    )
    .await;
    let table = payouts.table();
    let bank = table[0].iter().position(|each| each == "bankName").unwrap();
    assert_eq!(table[1][bank], format!("'{planted}"));

    let changes = read(
        &service,
        "/settlement/merchant-reconciliation/schedule/changes/export",
        "viewer-han",
        VIEWER,
    )
    .await;
    let table = changes.table();
    let reason = table[0].iter().position(|each| each == "reason").unwrap();
    let before = table[0]
        .iter()
        .position(|each| each == "everySecondsBefore")
        .unwrap();
    let reasons: Vec<&str> = table[1..].iter().map(|row| row[reason].as_str()).collect();
    assert_eq!(
        reasons,
        [
            "Plain, with a comma and a \"quote\"",
            "'@SUM(A1)",
            "'-2+3",
            "'+1+1"
        ]
    );
    assert_eq!(table[1][before], "800");
}

type Recorded = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
);

async fn recorded(service: &Payment) -> Vec<Recorded> {
    sqlx::query_as(
        "SELECT staff, staff_role, staff_groups, view, list, filter, member_ids, outcome, row_count \
         FROM settlement_export ORDER BY export_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn every_export_is_recorded_for_good_and_a_settlement_manager_reads_the_record() {
    let service = Payment::start().await;
    every_list_has_a_row(&service).await;
    let before = time::OffsetDateTime::now_utc();

    let exported = read_as(
        &service,
        "/settlement/payouts/export?status=UNCONFIRMED",
        Some("operator-lee"),
        OPERATOR,
        "/merchant-operations",
    )
    .await;
    assert_eq!(exported.status, StatusCode::OK, "{}", exported.text);

    let rows = recorded(&service).await;
    assert_eq!(
        rows.last().unwrap(),
        &(
            "operator-lee".to_owned(),
            OPERATOR.to_owned(),
            "merchant-operations".to_owned(),
            "payouts".to_owned(),
            "payouts".to_owned(),
            "status=UNCONFIRMED".to_owned(),
            "MASKED".to_owned(),
            "EXPORTED".to_owned(),
            1
        )
    );

    for role in [VIEWER, OPERATOR] {
        let closed = read(&service, "/settlement/exports", "operator-lee", role).await;
        assert_eq!(closed.status, StatusCode::FORBIDDEN, "{}", closed.text);
    }
    let record = read(&service, "/settlement/exports", "manager-kim", MANAGER).await;
    assert_eq!(record.status, StatusCode::OK, "{}", record.text);
    let record = record.json();
    assert_eq!(record["nextBefore"], Value::Null);
    let newest = &record["exports"][0];
    let at = newest["exportedAt"].as_str().unwrap();
    let at = time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| panic!("{at}"));
    assert!(at >= before - time::Duration::seconds(1), "{newest}");
    let mut shown = newest.clone();
    let fields = shown.as_object_mut().unwrap();
    assert!(fields.remove("exportId").unwrap().as_i64().unwrap() > 0);
    fields.remove("exportedAt");
    assert_eq!(
        shown,
        json!({
            "staff": "operator-lee",
            "role": OPERATOR,
            "groups": "merchant-operations",
            "view": "payouts",
            "list": "payouts",
            "filter": "status=UNCONFIRMED",
            "format": "CSV",
            "memberIds": "MASKED",
            "outcome": "EXPORTED",
            "rows": 1,
            "fileName": exported.file_name(),
        })
    );
    let page = read(
        &service,
        "/settlement/exports?size=1",
        "manager-kim",
        MANAGER,
    )
    .await
    .json();
    assert_eq!(page["exports"].as_array().unwrap().len(), 1);
    let older = read(
        &service,
        &format!("/settlement/exports?size=1&before={}", page["nextBefore"]),
        "manager-kim",
        MANAGER,
    )
    .await
    .json();
    assert_eq!(older["exports"][0]["list"], "unpaid-payments", "{older}");

    for statement in [
        "UPDATE settlement_export SET row_count = 0",
        "DELETE FROM settlement_export",
        "TRUNCATE settlement_export",
    ] {
        let refused = sqlx::raw_sql(statement)
            .execute(service.database.pool())
            .await;
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("A row of settlement_export is neither changed nor deleted"),
            "{statement}"
        );
    }
    assert_eq!(recorded(&service).await, rows);
}

#[tokio::test]
async fn an_export_above_the_row_limit_is_refused_with_the_count_and_the_refusal_is_recorded() {
    let service = Payment::start().await;
    execute_without_time_limit(
        &service,
        &format!(
            "INSERT INTO merchant_reconciliation_schedule_change \
                 (every_seconds_before, every_seconds_after, reason_code, reason, staff) \
             SELECT 3600, 600, 'OTHER', 'Change ' || number, 'manager-kim' \
             FROM generate_series(1, {ROW_LIMIT}) AS number"
        ),
    )
    .await;
    let export = LISTINGS[3].export;

    let at_the_limit = read(&service, export, "viewer-han", VIEWER).await;
    assert_eq!(
        at_the_limit.status,
        StatusCode::OK,
        "{}",
        at_the_limit.text.chars().take(300).collect::<String>()
    );
    assert_eq!(
        i64::try_from(at_the_limit.table().len()).unwrap(),
        ROW_LIMIT + 1
    );

    change_schedule(&service, 900, "One row more").await;
    change_schedule(&service, 1200, "And another").await;
    let above = read(&service, export, "viewer-han", VIEWER).await;
    assert_eq!(above.status, StatusCode::BAD_REQUEST, "{}", above.text);
    let answer = above.json();
    assert_eq!(error(&answer), "EXPORT_TOO_LARGE");
    assert_eq!(answer["rows"], ROW_LIMIT + 2);
    assert_eq!(answer["limit"], ROW_LIMIT);
    let message = answer["message"].as_str().unwrap();
    assert!(
        message.contains("50002") && message.contains("50000") && message.contains("Narrow"),
        "{message}"
    );

    let rows = recorded(&service).await;
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].7.as_str(), rows[0].8), ("EXPORTED", ROW_LIMIT));
    assert_eq!(
        (rows[1].7.as_str(), rows[1].8),
        ("TOO_MANY_ROWS", ROW_LIMIT + 2)
    );
    assert_eq!(rows[1].0, "viewer-han");
}

#[tokio::test]
async fn the_store_reads_no_more_rows_of_a_list_than_an_export_asks_for() {
    use std::time::Duration;

    use jaypay_common::metrics::Metrics;
    use payment_service::{
        adapter::{
            metrics::{MerchantReconciliationGauges, UnpaidGauges},
            persistence::{PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP, PgStore},
        },
        application::Exports,
        domain::export::Selected,
    };

    let service = Payment::start().await;
    let mut payments = Vec::new();
    for _ in 0..3 {
        let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
        let payment = service.paid(&merchant, 9700).await;
        execute(
            &service,
            &format!(
                "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                     VALUES ({merchant}, 300, 'ACTIVE') ON CONFLICT (merchant_id) DO NOTHING; \
                 INSERT INTO merchant_reconciliation_mismatch \
                     (merchant_id, equation, expected, in_flight, found, first_seen_at, last_checked_at) \
                     VALUES ({merchant}, 'SALES', 10000, 0, 9700, now(), now()); \
                 INSERT INTO refund \
                     (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, merchant_share, reason, \
                      memo, requester_kind, requester, refund_status, requested_at, concluded_at, after_payout) \
                     VALUES ({payment}, {merchant}, 1000007, 'refund-{payment}', 20000, 600, 19400, 'DUPLICATE', \
                             'Paid twice', 'STAFF', 'manager-kim', 'SUCCEEDED', now(), now(), true);"
            ),
        )
        .await;
        stop_payouts_of(&service, &merchant).await;
        payments.push(payment);
    }
    let metrics = Metrics::default();
    let store = PgStore::new(
        service.database.clone(),
        metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP),
        UnpaidGauges::new(&metrics),
        MerchantReconciliationGauges::new(&metrics),
    );
    let a_day = Duration::from_secs(86_400);

    let first = store.unpaid_after(None, 2).await.unwrap();
    assert_eq!(
        first
            .iter()
            .map(|unpaid| unpaid.payment.id)
            .collect::<Vec<_>>(),
        payments[..2]
    );
    let rest = store.unpaid_after(Some(payments[1]), 2).await.unwrap();
    assert_eq!(
        rest.iter()
            .map(|unpaid| unpaid.payment.id)
            .collect::<Vec<_>>(),
        payments[2..]
    );
    assert_eq!(store.mismatches_up_to(2).await.unwrap().len(), 2);
    assert_eq!(store.mismatches_up_to(5).await.unwrap().len(), 3);
    assert_eq!(
        store.negative_balances_up_to(a_day, 2).await.unwrap().len(),
        2
    );
    assert_eq!(
        store.negative_balances_up_to(a_day, 5).await.unwrap().len(),
        3
    );
    for selected in [Selected::Mismatches, Selected::NegativeBalances] {
        assert_eq!(
            store.rows_selected(selected).await.unwrap(),
            3,
            "{selected:?}"
        );
    }

    for listing in [&LISTINGS[1], &LISTINGS[2], &LISTINGS[4], &LISTINGS[7]] {
        let exported = read(&service, listing.export, "manager-kim", MANAGER).await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.text);
        assert_eq!(exported.table().len(), 4, "{}", listing.export);
    }
}

#[tokio::test]
async fn the_count_of_stopped_merchants_follows_the_blocks_of_money_service() {
    let service = Payment::start().await;
    execute(
        &service,
        "INSERT INTO payout_stop (reason, stopped_at, cause, merchant_id, stopped_by, reason_code) \
         SELECT 'Under review before the handover', now(), 'STAFF', merchant, 'manager-kim', 'OTHER' \
         FROM unnest(ARRAY[1009101, 1009102, 1009103]::bigint[]) AS merchant",
    )
    .await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    stop_payouts_of(&service, &merchant).await;
    let stops = &LISTINGS[4];

    let listed = read(&service, stops.list, "manager-kim", MANAGER).await;
    let exported = read(&service, stops.export, "manager-kim", MANAGER).await;

    assert_eq!(
        compared(stops, MANAGER, &listed.json(), &exported),
        1,
        "{}",
        listed.text
    );
    assert_eq!(listed.json()["stops"][0]["merchantId"], merchant.as_str());
    let kept = recorded(&service).await;
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].7.as_str(), kept[0].8), ("EXPORTED", 1));
}

const LEAKED: [&str; 4] = ["1009001", "manager-kim", "7890", "\u{feff}"];

fn leaked_by_an_error(body: &str, path: &str) -> Vec<String> {
    let error: Value = serde_json::from_str(body).unwrap_or_else(|_| panic!("{body}"));
    let fields = error.as_object().unwrap_or_else(|| panic!("{body}"));
    assert_eq!(
        fields.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from(["error", "path", "status", "timestamp"]),
        "{body}"
    );
    assert_eq!(error["status"], 500, "{body}");
    assert_eq!(error["path"], path.split('?').next().unwrap(), "{body}");
    fields
        .iter()
        .filter(|(name, _)| *name != "timestamp")
        .flat_map(|(_, value)| {
            let value = value.to_string();
            LEAKED
                .iter()
                .filter(move |leaked| value.contains(*leaked))
                .map(|leaked| (*leaked).to_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn a_time_that_holds_the_digits_of_a_value_is_not_a_leak_and_a_value_in_another_field_is() {
    let path = "/settlement/payouts/export?status=UNCONFIRMED";
    let at_a_time_with_7890 = r#"{"timestamp":"2026-12-12T08:03:21.178905Z","status":500,"error":"Internal Server Error","path":"/settlement/payouts/export"}"#;
    let with_a_member = r#"{"timestamp":"2026-12-12T08:03:21.1Z","status":500,"error":"member 1009001","path":"/settlement/payouts/export"}"#;

    assert!(leaked_by_an_error(at_a_time_with_7890, path).is_empty());
    assert_eq!(leaked_by_an_error(with_a_member, path), ["1009001"]);
}

#[tokio::test]
async fn an_export_that_cannot_be_recorded_sends_no_row() {
    let service = Payment::start().await;
    every_list_has_a_row(&service).await;
    let recorded_before = recorded(&service).await.len();
    execute(
        &service,
        "ALTER TABLE settlement_export ADD CONSTRAINT nothing_is_written CHECK (false) NOT VALID",
    )
    .await;

    for listing in &LISTINGS {
        let refused = read(&service, listing.export, "manager-kim", MANAGER).await;
        assert_eq!(
            refused.status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{}",
            listing.export
        );
        assert!(
            !refused.content_type.starts_with("text/csv"),
            "{}",
            listing.export
        );
        assert_eq!(refused.disposition, "", "{}", listing.export);
        assert_eq!(
            leaked_by_an_error(&refused.text, listing.export),
            Vec::<String>::new(),
            "{} {}",
            listing.export,
            refused.text
        );
    }

    execute(
        &service,
        "ALTER TABLE settlement_export DROP CONSTRAINT nothing_is_written",
    )
    .await;
    assert_eq!(recorded(&service).await.len(), recorded_before);
    let sent = read(&service, LISTINGS[0].export, "manager-kim", MANAGER).await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.text);
    assert!(sent.text.contains("1009001"));
}
