mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, handovers::RUN};

const CLOSURE: &str = "/payment/old-payouts/closure";
const MERCHANT: &str = "9001";

fn as_staff(request: reqwest::RequestBuilder, staff: &str, role: &str) -> reqwest::RequestBuilder {
    request
        .header("x-jaypay-staff", staff)
        .header("x-jaypay-staff-roles", role)
}

fn closing(reference: &str) -> Value {
    json!({
        "runId": RUN, "irreversible": true, "reasonCode": "SYSTEM_FAULT",
        "reason": "The old sender is replaced by the batches", "reference": reference,
    })
}

async fn closes_as(
    service: &Payment,
    staff: &str,
    role: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let request = reqwest::Client::new().post(format!("{}{CLOSURE}", service.service));
    service
        .send_once(as_staff(request, staff, role).json(body))
        .await
}

async fn closes(service: &Payment) -> (StatusCode, Value) {
    closes_as(
        service,
        "admin-kim",
        "admin,settlement-admin,default-roles-staff",
        &closing("CUTOVER-1073"),
    )
    .await
}

async fn reads(service: &Payment) -> (StatusCode, Value) {
    let request = reqwest::Client::new().get(format!("{}{CLOSURE}", service.service));
    service
        .send_once(as_staff(request, "viewer-lee", "settlement-viewer"))
        .await
}

fn stopped(service: &Payment) {
    service
        .jaypay
        .with(|ledger| ledger.payouts_stopped_by_the_staff = true);
}

fn asked(service: &Payment) -> Vec<&'static str> {
    service.jaypay.with(|ledger| {
        ledger
            .closures_asked
            .iter()
            .map(|(side, _)| *side)
            .collect()
    })
}

fn kept(staff: &str, reference: &str) -> Value {
    json!({
        "closedAt": "2027-01-18T01:02:03Z", "staff": staff, "reasonCode": "SYSTEM_FAULT",
        "reference": reference, "service": "payment-service",
    })
}

async fn waiting(service: &Payment, merchant: &str, payments: i64) {
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
           fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at) \
         SELECT gen_random_uuid()::text, 7, $1, 1270, 300, 300, 970, 'PAID', now(), now() \
         FROM generate_series(1, $2)",
    )
    .bind(merchant.parse::<i64>().unwrap())
    .bind(payments)
    .execute(service.database.pool())
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_closed_and_the_bank_is_not_asked_while_the_staff_did_not_stop_every_payout() {
    let service = Payment::start().await;

    let (status, answer) = closes(&service).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        answer["error"], "OLD_PAYOUT_CLOSURE_NEEDS_THE_STOP",
        "{answer}"
    );
    assert_eq!(asked(&service), ["LEDGER"]);
    let (status, read) = reads(&service).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read,
        json!({
            "closed": false, "remaining": ["LEDGER", "BANKING"],
            "payoutsStoppedByTheStaff": false,
            "ledger": {"state": "OPEN"}, "banking": {"state": "OPEN"},
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_is_closed_before_the_bank_and_a_later_request_of_another_person_is_told_the_first_closure()
 {
    let service = Payment::start().await;
    stopped(&service);

    let (status, first) = closes(&service).await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first,
        json!({
            "decision": "CLOSED", "runId": RUN,
            "ledger": kept("admin-kim", "CUTOVER-1073"),
            "banking": kept("admin-kim", "CUTOVER-1073"),
        })
    );
    assert_eq!(asked(&service), ["LEDGER", "BANKING"]);
    let sent = service
        .jaypay
        .with(|ledger| ledger.closures_asked[0].1.clone());
    assert_eq!(
        sent,
        json!({
            "runId": RUN, "staff": "admin-kim", "reasonCode": "SYSTEM_FAULT",
            "reason": "The old sender is replaced by the batches", "reference": "CUTOVER-1073",
        })
    );

    service
        .jaypay
        .with(|ledger| ledger.payouts_stopped_by_the_staff = false);
    let (status, other) = closes_as(
        &service,
        "admin-lee",
        "settlement-admin",
        &closing("ANOTHER"),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{other}");
    assert_eq!(other, first);
    let (_, read) = reads(&service).await;
    assert_eq!(read["closed"], true, "{read}");
    assert_eq!(read["remaining"], json!([]));
    assert_eq!(read["ledger"]["state"], "CLOSED");
    assert_eq!(read["ledger"]["staff"], "admin-kim");
    assert_eq!(read["ledger"]["closedAt"], "2027-01-18T01:02:03Z");
    assert_eq!(read["ledger"]["refused"], 0);
    assert_eq!(read["banking"]["state"], "CLOSED");
    assert_eq!(read["banking"]["staff"], "admin-kim");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closure_whose_answer_of_the_ledger_was_lost_does_not_ask_the_bank_and_the_same_request_ends_it()
 {
    let service = Payment::start().await;
    stopped(&service);
    service
        .jaypay
        .with(|ledger| ledger.closure_answers_lost.push("LEDGER"));

    let (status, lost) = closes(&service).await;

    assert_eq!(status, StatusCode::OK, "{lost}");
    assert_eq!(
        lost,
        json!({"decision": "ASKED", "runId": RUN, "waitsFor": "LEDGER_NOT_ANSWERED"})
    );
    assert_eq!(asked(&service), ["LEDGER"]);
    let (_, read) = reads(&service).await;
    assert_eq!(read["remaining"], json!(["BANKING"]), "{read}");
    assert_eq!(read["closed"], false);

    let (status, again) = closes(&service).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["decision"], "CLOSED", "{again}");
    assert_eq!(asked(&service), ["LEDGER", "LEDGER", "BANKING"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closure_the_bank_did_not_answer_leaves_the_ledger_closed_and_the_same_request_ends_it_after_the_stop_was_lifted()
 {
    let service = Payment::start().await;
    stopped(&service);
    service
        .jaypay
        .with(|ledger| ledger.closures_unanswered.push("BANKING"));

    let (status, half) = closes(&service).await;

    assert_eq!(status, StatusCode::OK, "{half}");
    assert_eq!(
        half,
        json!({
            "decision": "ASKED", "runId": RUN, "waitsFor": "BANKING_NOT_ANSWERED",
            "ledger": kept("admin-kim", "CUTOVER-1073"),
        })
    );
    let (_, read) = reads(&service).await;
    assert_eq!(read["ledger"]["state"], "CLOSED", "{read}");
    assert_eq!(read["banking"], json!({"state": "OPEN"}));
    assert_eq!(read["remaining"], json!(["BANKING"]));

    service
        .jaypay
        .with(|ledger| ledger.payouts_stopped_by_the_staff = false);
    waiting(&service, MERCHANT, 10_001).await;
    let (status, again) = closes_as(
        &service,
        "admin-lee",
        "settlement-admin",
        &closing("ANOTHER"),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["decision"], "CLOSED", "{again}");
    assert_eq!(again["ledger"]["staff"], "admin-kim");
    assert_eq!(again["banking"]["staff"], "admin-lee");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closure_the_ledger_did_not_answer_closes_nothing() {
    let service = Payment::start().await;
    stopped(&service);
    service
        .jaypay
        .with(|ledger| ledger.closures_unanswered.push("LEDGER"));

    let (status, answer) = closes(&service).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["waitsFor"], "LEDGER_NOT_ANSWERED", "{answer}");
    assert_eq!(asked(&service), ["LEDGER"]);
    service
        .jaypay
        .with(|ledger| ledger.closure_reads_unanswered.push("LEDGER"));
    let (status, read) = reads(&service).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["ledger"], json!({"state": "NOT_READ"}));
    assert_eq!(read["payoutsStoppedByTheStaff"], Value::Null);
    assert_eq!(read["remaining"], json!(["LEDGER", "BANKING"]));
    let (_, refused) = closes(&service).await;
    assert_eq!(refused["waitsFor"], "LEDGER_NOT_ANSWERED", "{refused}");
    assert_eq!(asked(&service), ["LEDGER"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_settlement_admin_of_the_staff_who_confirms_that_it_cannot_be_undone_closes() {
    let service = Payment::start().await;
    stopped(&service);
    let body = closing("CUTOVER-1073");

    for role in ["settlement-operator", "settlement-viewer", "admin", ""] {
        let (status, answer) = closes_as(&service, "operator-kim", role, &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}: {answer}");
        assert_eq!(answer["error"], "OLD_PAYOUT_CLOSURE_NEEDS_AN_ADMIN");
    }
    let unsigned = reqwest::Client::new()
        .post(format!("{}{CLOSURE}", service.service))
        .header("x-jaypay-staff-roles", "settlement-admin");
    let (status, _) = service.send_once(unsigned.json(&body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let member = reqwest::Client::new()
        .post(format!("{}{CLOSURE}", service.service))
        .header("x-jaypay-customer-site", "true")
        .header("x-jaypay-member-id", "7")
        .header("x-jaypay-staff-roles", "settlement-admin");
    let (status, _) = service.send_once(member.json(&body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unread = reqwest::Client::new().get(format!("{}{CLOSURE}", service.service));
    let (status, answer) = service.send_once(unread).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"], "OLD_PAYOUT_CLOSURE_ONLY_FOR_STAFF");

    for (unconfirmed, error) in [
        (
            json!({"runId": RUN, "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "OLD_PAYOUT_CLOSURE_NOT_CONFIRMED",
        ),
        (
            json!({"runId": RUN, "irreversible": false, "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "OLD_PAYOUT_CLOSURE_NOT_CONFIRMED",
        ),
        (
            json!({"runId": RUN, "irreversible": "true", "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "OLD_PAYOUT_CLOSURE_NOT_CONFIRMED",
        ),
        (
            json!({"runId": "not-a-run", "irreversible": true, "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "INVALID_REQUEST",
        ),
        (
            json!({"runId": "00000000-0000-0000-0000-000000000000", "irreversible": true, "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "INVALID_REQUEST",
        ),
        (
            json!({"irreversible": true, "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
            "INVALID_REQUEST",
        ),
    ] {
        let (status, answer) =
            closes_as(&service, "admin-kim", "settlement-admin", &unconfirmed).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unconfirmed}: {answer}");
        assert_eq!(answer["error"], error, "{unconfirmed}");
    }
    let (status, answer) = closes_as(
        &service,
        "admin-kim",
        "settlement-admin",
        &json!({"runId": RUN, "irreversible": true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(asked(&service), Vec::<&str>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_closed_while_a_merchant_waits_for_more_payments_than_one_batch_carries() {
    let service = Payment::start().await;
    stopped(&service);
    waiting(&service, MERCHANT, 10_001).await;
    waiting(&service, "9002", 10_000).await;

    let (status, answer) = closes(&service).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        answer["error"], "OLD_PAYOUT_CLOSURE_OVER_A_BATCH",
        "{answer}"
    );
    assert_eq!(answer["merchantIds"], json!([MERCHANT]));
    assert_eq!(asked(&service), Vec::<&str>::new());
    let (_, read) = reads(&service).await;
    assert_eq!(read["closed"], false, "{read}");
}
