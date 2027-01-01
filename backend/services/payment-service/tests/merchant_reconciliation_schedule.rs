mod support;

use payment_service::{application::ScheduledReconciliation, domain::ReconcileEvery};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, test_policy};

const STAFF: &str = "operator-kim";
const SCHEDULE: &str = "/settlement/merchant-reconciliation/schedule";

async fn change(service: &Payment, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .put(format!("{}{SCHEDULE}", service.service))
        .json(&body);
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    service.send(request).await
}

fn every(seconds: Value) -> Value {
    json!({
        "everySeconds": seconds,
        "reasonCode": "OTHER",
        "reason": "The owner wants the payments of each merchant reconciled more often",
        "reference": "TICKET-283",
    })
}

fn series(metrics: &str, name: &str) -> Option<String> {
    let prefix = format!("{name} ");
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::to_owned)
}

#[tokio::test]
async fn the_schedule_starts_at_the_value_of_the_environment_until_an_operator_changes_it() {
    let service = Payment::start().await;

    let (status, body) = service.get(SCHEDULE).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["everySeconds"], 3600, "{body}");
    assert_eq!(body["changedAt"], Value::Null, "{body}");
    assert_eq!(body["checkedAt"], Value::Null, "{body}");
    assert_eq!(body["dueAt"], Value::Null, "{body}");
    let (status, body) = service.get(&format!("{SCHEDULE}/changes")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "changes": [], "nextBefore": null }));
}

#[tokio::test]
async fn an_operator_changes_the_schedule_and_the_change_is_recorded_with_its_reason() {
    let service = Payment::start().await;

    let (status, body) = change(&service, Some(STAFF), every(json!(600))).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["everySeconds"], 600, "{body}");
    assert!(body["changedAt"].is_string(), "{body}");
    let (_, read) = service.get(SCHEDULE).await;
    assert_eq!(read["everySeconds"], 600, "{read}");
    let (status, changes) = service.get(&format!("{SCHEDULE}/changes")).await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let changes = changes["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0]["everySecondsBefore"], 3600);
    assert_eq!(changes[0]["everySecondsAfter"], 600);
    assert_eq!(changes[0]["reasonCode"], "OTHER");
    assert_eq!(
        changes[0]["reason"],
        "The owner wants the payments of each merchant reconciled more often"
    );
    assert_eq!(changes[0]["reference"], "TICKET-283");
    assert_eq!(changes[0]["staff"], STAFF);
    assert_eq!(changes[0]["changedAt"], body["changedAt"]);
    assert_eq!(
        series(
            &service.metrics().await,
            "jaypay_merchant_reconciliation_every_seconds"
        )
        .as_deref(),
        Some("600")
    );

    let (status, body) = change(&service, Some(STAFF), every(json!(86400))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, changes) = service.get(&format!("{SCHEDULE}/changes")).await;
    assert_eq!(
        changes["changes"][0]["everySecondsBefore"], 600,
        "{changes}"
    );
    assert_eq!(
        changes["changes"][0]["everySecondsAfter"], 86400,
        "{changes}"
    );
    assert_eq!(changes["changes"].as_array().unwrap().len(), 2, "{changes}");
}

#[tokio::test]
async fn a_change_without_a_staff_member_a_reason_or_a_schedule_in_range_changes_nothing() {
    let service = Payment::start().await;

    let (status, body) = change(&service, None, every(json!(600))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "STAFF_NOT_NAMED", "{body}");
    for seconds in [
        json!(59),
        json!(86401),
        json!(600.5),
        json!("ten"),
        Value::Null,
    ] {
        let (status, body) = change(&service, Some(STAFF), every(seconds.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{seconds}: {body}");
        assert_eq!(body["error"], "RECONCILE_EVERY_OUT_OF_RANGE", "{body}");
    }
    let (status, body) = change(
        &service,
        Some(STAFF),
        json!({"everySeconds": 600, "reasonCode": "OTHER", "reason": " "}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "REVIEW_REASON_REQUIRED", "{body}");
    let (status, body) = change(
        &service,
        Some(STAFF),
        json!({"everySeconds": 600, "reasonCode": "WHIM", "reason": "Faster"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "REVIEW_REASON_CODE_UNKNOWN", "{body}");
    let (status, body) = change(&service, Some(STAFF), every(json!(3600))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "RECONCILE_EVERY_UNCHANGED", "{body}");

    let (_, read) = service.get(SCHEDULE).await;
    assert_eq!(read["everySeconds"], 3600, "{read}");
    assert_eq!(read["changedAt"], Value::Null, "{read}");
    let (_, changes) = service.get(&format!("{SCHEDULE}/changes")).await;
    assert_eq!(changes, json!({ "changes": [], "nextBefore": null }));
}

#[tokio::test]
async fn a_recorded_change_of_the_schedule_is_neither_changed_nor_deleted() {
    let service = Payment::start().await;
    let (status, body) = change(&service, Some(STAFF), every(json!(600))).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for statement in [
        "UPDATE merchant_reconciliation_schedule_change SET staff = 'someone-else'",
        "DELETE FROM merchant_reconciliation_schedule_change",
    ] {
        let refused = sqlx::query(statement)
            .execute(service.database.pool())
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains(
                "A row of merchant_reconciliation_schedule_change is neither changed nor deleted"
            ),
            "{statement}: {refused}"
        );
    }
}

async fn reconciled_seconds_ago(service: &Payment, seconds: i32) {
    sqlx::query(
        "UPDATE merchant_reconciliation_run SET checked_at = now() - make_interval(secs => $1)",
    )
    .bind(f64::from(seconds))
    .execute(service.database.pool())
    .await
    .unwrap();
}

async fn when_due(service: &Payment) -> ScheduledReconciliation {
    service
        .settlement
        .reconcile_merchants_when_due()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_reconciliation_runs_once_the_stored_schedule_is_due_so_a_shorter_one_runs_sooner_and_a_longer_one_later()
 {
    let service = Payment::start().await;

    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);
    let (_, read) = service.get(SCHEDULE).await;
    assert!(read["checkedAt"].is_string(), "{read}");
    assert!(read["dueAt"].is_string(), "{read}");
    assert_ne!(read["checkedAt"], read["dueAt"], "{read}");

    reconciled_seconds_ago(&service, 120).await;
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);
    let (status, body) = change(&service, Some(STAFF), every(json!(60))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);

    reconciled_seconds_ago(&service, 120).await;
    let (status, body) = change(&service, Some(STAFF), every(json!(600))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);
    reconciled_seconds_ago(&service, 601).await;
    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );
}

#[tokio::test]
async fn every_instance_follows_the_stored_schedule_whatever_its_environment_says() {
    let service = Payment::start().await;
    let other = service.settlement_of_another_instance(payment_service::Policy {
        merchant_reconcile_every: ReconcileEvery::of_seconds(86_400).unwrap(),
        ..test_policy()
    });
    let (status, body) = change(&service, Some(STAFF), every(json!(600))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );

    reconciled_seconds_ago(&service, 601).await;

    assert_eq!(
        other.reconcile_merchants_when_due().await.unwrap(),
        ScheduledReconciliation::Reconciled
    );
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);
}

#[tokio::test]
async fn a_reconciliation_that_could_not_read_the_ledger_stays_due() {
    let service = Payment::start().await;
    service
        .jaypay
        .with(|ledger| ledger.merchant_ledgers_unanswered = true);

    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::LedgerNotRead
    );
    service
        .jaypay
        .with(|ledger| ledger.merchant_ledgers_unanswered = false);
    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );
}

#[tokio::test]
async fn an_operator_reconciles_again_while_the_schedule_is_not_due() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    service.paid(&merchant, 9700).await;
    let (status, body) = change(&service, Some(STAFF), every(json!(86400))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        when_due(&service).await,
        ScheduledReconciliation::Reconciled
    );
    reconciled_seconds_ago(&service, 60).await;
    assert_eq!(when_due(&service).await, ScheduledReconciliation::NotDue);
    let (_, before) = service.get(SCHEDULE).await;

    let (status, body) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/merchant-reconciliation/{merchant}/reconcile-again",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "OTHER", "reason": "Check it now"})),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "RECONCILED", "{body}");
    let (_, after) = service.get(SCHEDULE).await;
    assert_ne!(after["checkedAt"], before["checkedAt"], "{after}");
}

fn reasons(page: &Value) -> Vec<&str> {
    page["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["reason"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn the_changes_of_the_schedule_page_newest_first_before_a_mark_that_tells_changes_of_the_same_time_apart()
 {
    let service = Payment::start().await;
    sqlx::raw_sql(
        "INSERT INTO merchant_reconciliation_schedule_change \
             (every_seconds_before, every_seconds_after, reason_code, reason, staff, changed_at) VALUES \
         (3600, 600, 'OTHER', 'first', 'manager-kim', '2026-12-01T00:00:00Z'), \
         (600, 900, 'OTHER', 'second', 'manager-kim', '2026-12-02T00:00:00Z'), \
         (900, 1200, 'OTHER', 'third', 'manager-kim', '2026-12-02T00:00:00Z')",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    let changes = format!("{SCHEDULE}/changes");

    let (status, first) = service.get(&format!("{changes}?size=2")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(reasons(&first), ["third", "second"]);
    let mark = first["nextBefore"].as_str().unwrap().to_owned();
    let (_, second) = service
        .get(&format!(
            "{changes}?size=2&before={}",
            mark.replace('+', "%2B")
        ))
        .await;
    assert_eq!(reasons(&second), ["first"]);
    assert_eq!(second["nextBefore"], Value::Null);

    for refused in ["size=0", "before=x", "size=1&size=2", "after=1"] {
        let (status, answer) = service.get(&format!("{changes}?{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(answer["error"], "INVALID_PAGE", "{refused}");
    }
    let (_, whole) = service.get(&changes).await;
    assert_eq!(reasons(&whole), ["third", "second", "first"], "{whole}");
    assert_eq!(whole["nextBefore"], Value::Null, "{whole}");
}
