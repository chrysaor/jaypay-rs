mod support;

use std::sync::Arc;

use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::Refunds,
    domain::{RefundAttempt, RefundLineActivation, RefundLineMode, RefundLineWaits},
    failpoints::OF_A_PAYOUT_STOP,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Captured, Payment, error, jaypay::BALANCED, logged, payment, request_id};
use uuid::Uuid;

const CONCURRENT_RUNS: usize = 4;
const FIRST: (&str, &str) = ("jaybank", "100-1");
const SECOND: (&str, &str) = ("otherbank", "200-2");
const ACCOUNT: (&str, &str) = FIRST;
const MANAGER: &str = "manager-kim";
const LIFTED: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"The review ended","reference":"CASE-36"}"#;
const EVIDENCE: &str = r#"{"reasonCode":"CONFIRMED_WITH_THE_OTHER_SIDE","reason":"The merchant is under review","reference":"CASE-35"}"#;
const PRICE: i64 = 10_000;
const FEE: i64 = 250;
const AS_ASKED: &str = "/ledger/refunds";
const DECIDED: &str = "/ledger/refund-decisions";

fn ledger_off(fields: &str) -> String {
    format!(
        r#"{{"bank":1000,"wallets":700,"merchantPayables":200,"feeRevenue":100,"walletBalances":700,{fields},"mismatchedWallets":[]}}"#
    )
}

fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.jaypay.merchant_with_account(account.0, account.1)
}

fn reports(service: &Payment) -> Vec<String> {
    service
        .all_flow_steps()
        .iter()
        .filter(|step| step["flowType"] == "SETTLEMENT")
        .map(|step| {
            let id = step["flowId"]
                .as_str()
                .unwrap()
                .strip_prefix("settlement-")
                .unwrap();
            match (
                step["step"].as_str().unwrap(),
                step["outcome"].as_str().unwrap(),
            ) {
                ("SETTLEMENT_STARTED", "IN_PROGRESS") => format!("waiting for an account {id}"),
                ("SETTLEMENT_STARTED", "SUCCEEDED") => format!("started {id}"),
                ("MERCHANT_PAID_OUT", "SUCCEEDED") => format!("paid out {id} PAID"),
                ("MERCHANT_PAID_OUT", "FAILED") => format!("paid out {id} REFUSED"),
                ("PAYMENT_SETTLED", "SUCCEEDED") => format!("settled {id}"),
                other => panic!("unexpected settlement step {other:?}"),
            }
        })
        .collect()
}

fn settlement_lines(output: &Captured) -> Vec<String> {
    output
        .lines()
        .into_iter()
        .filter(|line| line.contains("payment_service::application"))
        .collect()
}

fn assert_logged(output: &Captured, expected: &[(&str, &str)]) {
    let lines = settlement_lines(output);
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, (level, message)) in lines.iter().zip(expected) {
        assert!(
            line.contains(level) && line.contains(message),
            "{line} lacks {level} {message}"
        );
    }
}

async fn unlifted_stops(service: &Payment) -> i64 {
    service
        .count("SELECT count(*) FROM payout_stop WHERE lifted_at IS NULL")
        .await
}

async fn run_concurrently(service: &Arc<Payment>) {
    let mut runs = Vec::new();
    for _ in 0..CONCURRENT_RUNS {
        let service = service.clone();
        runs.push(tokio::spawn(async move {
            service.payments.settle_paid_payments().await
        }));
    }
    let mut finished = Vec::new();
    for run in runs {
        finished.push(run.await);
    }
    for run in finished {
        if run.unwrap().is_err() {
            service.payments.settle_paid_payments().await.unwrap();
        }
    }
}

async fn asked_by_a_manager(service: &Payment, path: &str, body: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", MANAGER)
                .header("content-type", "application/json")
                .body(body.to_owned()),
        )
        .await
}

async fn stop(service: &Payment, body: &str) -> (StatusCode, Value) {
    asked_by_a_manager(service, "/settlement/payout-stop", body).await
}

async fn lift(service: &Payment, body: &str) -> (StatusCode, Value) {
    asked_by_a_manager(service, "/settlement/payout-stop/lift", body).await
}

fn with_merchant(body: &str, merchant: &str) -> String {
    let mut value: Value = serde_json::from_str(body).unwrap();
    value["merchantId"] = json!(merchant);
    value.to_string()
}

async fn execute(service: &Payment, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn listed(service: &Payment, path: &str) -> Value {
    let (status, body) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn ids(rows: &Value, field: &str) -> Vec<i64> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row[field].as_i64().unwrap())
        .collect()
}

async fn pages_newest_first_by(service: &Payment, list: &str, rows_under: &str, id: &str) {
    let all = listed(service, &format!("{list}?size=50")).await;
    let every = ids(&all[rows_under], id);
    assert_eq!(every.len(), 3, "{all}");
    assert!(every.is_sorted_by(|newer, older| newer > older), "{all}");
    assert_eq!(all["nextBefore"], Value::Null, "{all}");
    let first = listed(service, &format!("{list}?size=2")).await;
    assert_eq!(ids(&first[rows_under], id), every[..2]);
    assert_eq!(first["nextBefore"], every[1]);
    let rest = listed(service, &format!("{list}?size=2&before={}", every[1])).await;
    assert_eq!(ids(&rest[rows_under], id), every[2..]);
    assert_eq!(rest["nextBefore"], Value::Null);
    for wrong in ["size=0", "size=201", "before=0", "before=x"] {
        let (status, body) = service.get(&format!("{list}?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_PAGE", "{wrong}: {body}");
    }
}

struct Paid {
    merchant: String,
    credential: String,
    payment_id: i64,
}

async fn paid(service: &Payment) -> Paid {
    let payer = service.jaypay.member_with_balance(100_000);
    let merchant = service
        .jaypay
        .merchant_with_account("KB", &account_number());
    let answer = service
        .pay(&payment(
            &request_id(),
            &payer,
            &merchant,
            &PRICE.to_string(),
        ))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    assert_eq!(answer["fee"], FEE, "{answer}");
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
    Paid {
        merchant,
        credential: issued["key"].as_str().unwrap().to_owned(),
        payment_id: answer["paymentId"].as_i64().unwrap(),
    }
}

fn account_number() -> String {
    format!("acct-{}", Uuid::new_v4().simple())
}

fn idempotency() -> String {
    Uuid::new_v4().to_string()
}

async fn refunded(paid: &Paid, service: &Payment, body: Value) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!(
                    "{}/payments/{}/refunds",
                    service.service, paid.payment_id
                ))
                .bearer_auth(&paid.credential)
                .header("Idempotency-Key", idempotency())
                .json(&body),
        )
        .await
}

async fn status_of_refund(service: &Payment, refund_id: i64) -> String {
    sqlx::query_scalar("SELECT refund_status FROM refund WHERE refund_id = $1")
        .bind(refund_id)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn quote_of(service: &Payment, payment_id: i64) -> (Option<i64>, i64, bool) {
    sqlx::query_as(
        "SELECT payout_owed, payout_quote, payout_posted_at IS NOT NULL FROM payment WHERE payment_id = $1",
    )
    .bind(payment_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn the_ledger_decides(service: &Payment) {
    assert_eq!(
        service.payments.activate_refund_line().await,
        Ok(RefundLineActivation::Activated)
    );
}

async fn line_of(service: &Payment, refund_id: i64) -> (Option<String>, Option<bool>, bool, i32) {
    sqlx::query_as(
        "SELECT line_mode, asked_after_payout, after_payout, ledger_attempts FROM refund WHERE refund_id = $1",
    )
    .bind(refund_id)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

fn refunds_asked(service: &Payment) -> Vec<(String, bool)> {
    service.jaypay.with(|ledger| {
        ledger
            .refund_routes
            .iter()
            .cloned()
            .zip(ledger.refund_hints.iter().copied())
            .collect()
    })
}

async fn a_payout_that_only_started(service: &Payment) -> Paid {
    let paid = paid(service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    assert_eq!(
        quote_of(service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    paid
}

#[tokio::test]
async fn a_ledger_that_does_not_reconcile_pays_nothing_and_stops_the_payouts() {
    for (fields, reason) in [
        (
            r#""difference":-500,"unbalancedEntries":0,"mismatchedWalletCount":0"#,
            "the ledger does not reconcile: difference -500, unbalancedEntries 0, mismatchedWalletCount 0",
        ),
        (
            r#""difference":0,"unbalancedEntries":1,"mismatchedWalletCount":0"#,
            "the ledger does not reconcile: difference 0, unbalancedEntries 1, mismatchedWalletCount 0",
        ),
        (
            r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":2"#,
            "the ledger does not reconcile: difference 0, unbalancedEntries 0, mismatchedWalletCount 2",
        ),
        (
            r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":0,"result":"MISMATCH""#,
            "the ledger does not reconcile: difference 0, unbalancedEntries 0, mismatchedWalletCount 0, result MISMATCH",
        ),
    ] {
        let service = Payment::before_the_handover().await;
        let one = service.paid(&merchant_with(&service, FIRST), 9700).await;
        service.paid(&merchant_with(&service, SECOND), 4825).await;
        service
            .jaypay
            .reconciliation_answers(200, &ledger_off(fields));

        let ((), output) = logged(service.settle()).await;

        assert!(service.jaypay.asked_ids().is_empty(), "{reason}");
        assert!(service.jaypay.recorded().is_empty());
        assert!(service.payouts().await.is_empty());
        assert_eq!(service.status_of(one).await, "PAID");
        assert!(reports(&service).is_empty());
        assert_logged(
            &output,
            &[(
                "ERROR",
                &format!(
                    "Settlement pays nothing out until a settlement manager lifts the payout stop, because {reason}"
                ),
            )],
        );
        let stop = service.payout_stop().await;
        assert_eq!(stop["stopped"], true);
        assert_eq!(stop["reason"], reason);
        assert!(stop["stoppedAt"].is_string(), "{stop}");
        assert_eq!(stop["liftedBy"], Value::Null);
        assert_eq!(stop["liftReason"], Value::Null);
        assert_eq!(stop["liftedAt"], Value::Null);
        assert_eq!(
            service.payouts_stopped_gauge().await,
            "jaypay_settlement_payouts_stopped 1"
        );
    }
}

#[tokio::test]
async fn nobody_lifts_payouts_that_are_not_stopped() {
    let service = Payment::before_the_handover().await;

    let stop = service.payout_stop().await;
    let (refused, answer) = service
        .lift(
            Some("ops-admin"),
            r#"{"reasonCode":"OTHER","reason":"nothing to lift"}"#,
        )
        .await;

    assert_eq!(
        stop,
        serde_json::json!({"authority": "LEGACY", "stopId": null, "stopped": false, "reason": null, "stoppedAt": null, "liftedBy": null, "liftReason": null, "liftedAt": null, "cause": null, "merchantId": null, "stoppedBy": null, "reasonCode": null, "reference": null, "liftReasonCode": null, "liftReference": null})
    );
    assert_eq!(refused, StatusCode::CONFLICT);
    assert_eq!(error(&answer), "PAYOUTS_NOT_STOPPED");
    assert_eq!(service.count("SELECT count(*) FROM payout_stop").await, 0);
}

#[tokio::test]
async fn a_stop_holds_the_payouts_after_the_ledger_reconciles_until_an_admin_lifts_it_with_a_reason_and_the_lift_is_kept()
 {
    let service = Payment::before_the_handover().await;
    let merchant = merchant_with(&service, FIRST);
    let one = service.paid(&merchant, 9700).await;
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    let reason =
        "the ledger does not reconcile: difference 0, unbalancedEntries 0, mismatchedWalletCount 1";
    service.jaypay.reconciliation_answers(
        200,
        &ledger_off(r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":1"#),
    );
    service.settle().await;
    service.jaypay.reconciliation_answers(200, BALANCED);

    service.settle().await;

    assert!(service.jaypay.sent().is_empty());
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );

    let long_reason = format!(
        r#"{{"reasonCode":"OTHER","reason":"{}"}}"#,
        "x".repeat(1001)
    );
    for body in [
        r#"{"reasonCode":"OTHER","reason":" "}"#,
        "{}",
        r#"{"reasonCode":"OTHER","reason":null}"#,
        long_reason.as_str(),
    ] {
        let (refused, answer) = service.lift(Some("ops-admin"), body).await;
        assert_eq!(refused, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error(&answer), "REVIEW_REASON_REQUIRED", "{body}");
    }
    for staff in [None, Some(" ")] {
        let (refused, answer) = service
            .lift(
                staff,
                r#"{"reasonCode":"OTHER","reason":"wallet corrected"}"#,
            )
            .await;
        assert_eq!(refused, StatusCode::FORBIDDEN, "{staff:?}");
        assert_eq!(error(&answer), "STAFF_NOT_NAMED");
    }
    service.settle().await;
    assert!(service.jaypay.sent().is_empty());
    assert_eq!(unlifted_stops(&service).await, 1);

    let ((lifted, answer), output) = logged(service.lift(
        Some("ops-admin"),
        r#"{"reasonCode":"SYSTEM_FAULT","reason":"wallet 7 was corrected to the ledger","reference":"CASE-7"}"#,
    ))
    .await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    assert_eq!(answer["stopped"], false);
    assert_eq!(answer["reason"], reason);
    assert_eq!(answer["liftedBy"], "ops-admin");
    assert_eq!(answer["liftReason"], "wallet 7 was corrected to the ledger");
    assert_eq!(answer["liftReasonCode"], "SYSTEM_FAULT");
    assert_eq!(answer["liftReference"], "CASE-7");
    assert!(answer["liftedAt"].is_string(), "{answer}");
    assert!(answer["stoppedAt"].is_string(), "{answer}");
    assert_eq!(service.payout_stop().await, answer);
    assert_logged(&output, &[("INFO", "ops-admin lifted the payout stop of ")]);
    assert!(settlement_lines(&output)[0].contains("so the next settlement run pays out"));
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    service.settle().await;

    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    let (again, answer) = service
        .lift(
            Some("ops-admin"),
            r#"{"reasonCode":"OTHER","reason":"again"}"#,
        )
        .await;
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(error(&answer), "PAYOUTS_NOT_STOPPED");

    let next = service.paid(&merchant, 1200).await;
    service.jaypay.reconciliation_answers(
        200,
        &ledger_off(r#""difference":-1,"unbalancedEntries":0,"mismatchedWalletCount":0"#),
    );
    service.settle().await;

    assert_eq!(service.status_of(next).await, "PAID");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    let kept: Vec<(String, String)> = sqlx::query_as(
        "SELECT lifted_by, lift_reason FROM payout_stop WHERE lift_reason = 'wallet 7 was corrected to the ledger'",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        [(
            "ops-admin".to_owned(),
            "wallet 7 was corrected to the ledger".to_owned()
        )]
    );
    let stop = service.payout_stop().await;
    assert_eq!(stop["stopped"], true);
    assert_eq!(
        stop["reason"],
        "the ledger does not reconcile: difference -1, unbalancedEntries 0, mismatchedWalletCount 0"
    );
    assert_eq!(stop["liftedBy"], Value::Null);
}

#[tokio::test]
async fn a_lift_reason_of_a_thousand_characters_is_kept_whole() {
    let service = Payment::before_the_handover().await;
    service.paid(&merchant_with(&service, FIRST), 9700).await;
    service.jaypay.reconciliation_answers(
        200,
        &ledger_off(r#""difference":0,"unbalancedEntries":1,"mismatchedWalletCount":0"#),
    );
    service.settle().await;
    let reason = "\u{AC00}".repeat(1000);

    let (lifted, answer) = service
        .lift(
            Some("  ops-admin  "),
            &format!(r#"{{"reasonCode":"OTHER","reason":"  {reason}  "}}"#),
        )
        .await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    assert_eq!(answer["liftedBy"], "ops-admin");
    assert_eq!(answer["liftReason"], reason.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_runs_on_a_ledger_that_is_off_keep_one_stop() {
    for _ in 0..3 {
        let service = Arc::new(Payment::before_the_handover().await);
        service.paid(&merchant_with(&service, FIRST), 9700).await;
        service.jaypay.reconciliation_answers(
            200,
            &ledger_off(r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":1"#),
        );

        run_concurrently(&service).await;
        service.settle().await;

        assert!(service.jaypay.sent().is_empty());
        assert_eq!(unlifted_stops(&service).await, 1);
    }
}

#[tokio::test]
async fn a_settlement_manager_stops_every_payout_with_evidence_and_only_a_lift_ends_it() {
    let service = Payment::before_the_handover().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let one = service.paid(&merchant, 9700).await;

    let (status, stopped) = stop(&service, EVIDENCE).await;

    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["cause"], "STAFF");
    assert_eq!(stopped["stoppedBy"], MANAGER);
    assert_eq!(stopped["reasonCode"], "CONFIRMED_WITH_THE_OTHER_SIDE");
    assert_eq!(stopped["reason"], "The merchant is under review");
    assert_eq!(stopped["reference"], "CASE-35");
    assert_eq!(stopped["merchantId"], Value::Null);
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );

    let (status, again) = stop(&service, EVIDENCE).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(error(&again), "PAYOUTS_ALREADY_STOPPED");

    service.jaypay.reconciliation_answers(200, BALANCED);
    service.settle().await;
    service.settle().await;
    assert_eq!(service.status_of(one).await, "PAID");
    assert!(service.jaypay.sent().is_empty());
    assert_eq!(service.payout_stop().await["cause"], "STAFF");

    for (body, refusal) in [
        (
            r#"{"reason":"The review ended"}"#,
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        (r#"{"reasonCode":"OTHER"}"#, "REVIEW_REASON_REQUIRED"),
    ] {
        let (status, refused) = lift(&service, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {refused}");
        assert_eq!(error(&refused), refusal, "{body}");
    }
    let (status, lifted) = lift(&service, LIFTED).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["liftedBy"], MANAGER);
    assert_eq!(lifted["liftReason"], "The review ended");
    assert_eq!(lifted["liftReasonCode"], "CONFIRMED_WITH_THE_OTHER_SIDE");
    assert_eq!(lifted["liftReference"], "CASE-36");
    assert_eq!(lifted["stoppedBy"], MANAGER);
    assert_eq!(service.payout_stop().await, lifted);
    service.settle().await;
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_stop_of_one_merchant_holds_only_its_payouts_names_its_cause_and_outlives_its_reconciliation()
 {
    let service = Payment::before_the_handover().await;
    let stopped_merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let other = service.jaypay.merchant_with_account("otherbank", "200-2");
    let held = service.paid(&stopped_merchant, 9700).await;
    let paid = service.paid(&other, 4825).await;

    let (status, stopped) = stop(&service, &with_merchant(EVIDENCE, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["merchantId"], stopped_merchant.as_str());
    assert_eq!(service.payout_stop().await["stopped"], false);
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    let (status, again) = stop(&service, &with_merchant(EVIDENCE, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(error(&again), "PAYOUTS_ALREADY_STOPPED");

    service.settle().await;
    service.payments.reconcile_merchants().await.unwrap();
    service.settle().await;

    assert_eq!(service.status_of(paid).await, "SETTLED");
    assert_eq!(service.status_of(held).await, "PAID");
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
    let (_, unpaid) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(unpaid[0]["paymentId"], held);
    assert_eq!(unpaid[0]["reason"], "MERCHANT_PAYOUTS_STOPPED");

    let (status, not_stopped) = lift(&service, &with_merchant(LIFTED, &other)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{not_stopped}");
    assert_eq!(error(&not_stopped), "PAYOUTS_NOT_STOPPED");
    let (status, lifted) = lift(&service, &with_merchant(LIFTED, &stopped_merchant)).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["merchantId"], stopped_merchant.as_str());
    service.settle().await;
    assert_eq!(service.status_of(held).await, "SETTLED");
}

#[tokio::test]
async fn a_stop_is_kept_as_it_was_written_and_gets_its_lift_once() {
    let service = Payment::before_the_handover().await;
    stop(&service, EVIDENCE).await;
    lift(&service, LIFTED).await;

    for change in [
        "UPDATE payout_stop SET reason = 'other'",
        "UPDATE payout_stop SET stopped_by = 'someone-else'",
        "UPDATE payout_stop SET lift_reason = 'again'",
        "DELETE FROM payout_stop",
    ] {
        let refused = sqlx::raw_sql(change)
            .execute(service.database.pool())
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("payout_stop"),
            "{change}: {refused}"
        );
    }
    let refused = sqlx::raw_sql(
        "INSERT INTO payout_stop (reason, stopped_at, cause) VALUES ('by nobody', now(), 'STAFF')",
    )
    .execute(service.database.pool())
    .await
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("payout_stop_by_staff_names_who_and_why"),
        "{refused}"
    );
}

#[tokio::test]
async fn the_payout_stops_of_merchants_page_newest_first_and_without_a_page_are_the_list_before_paging()
 {
    let service = Payment::before_the_handover().await;
    execute(
        &service,
        "INSERT INTO payout_stop (stopped_at, reason, cause, merchant_id, stopped_by, reason_code) \
         SELECT now(), 'Asked by the bank', 'STAFF', merchant, 'operator-kim', 'OTHER' \
         FROM unnest(ARRAY[30, 10, 20]::bigint[]) AS merchant",
    )
    .await;

    pages_newest_first_by(
        &service,
        "/settlement/payout-stop/merchants",
        "stops",
        "stopId",
    )
    .await;
    let before_paging = listed(&service, "/settlement/payout-stop/merchants").await;
    let merchants: Vec<&str> = before_paging
        .as_array()
        .unwrap()
        .iter()
        .map(|stop| stop["merchantId"].as_str().unwrap())
        .collect();
    assert_eq!(merchants, ["10", "20", "30"], "{before_paging}");
}

#[tokio::test]
async fn while_the_ledger_does_not_decide_a_refund_is_sent_with_the_side_this_service_chose_and_its_row_keeps_that()
 {
    let service = Payment::before_the_handover().await;
    let paid = a_payout_that_only_started(&service).await;

    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(
        (&refund["refundStatus"], &refund["afterPayout"]),
        (&json!("SUCCEEDED"), &json!(true)),
        "{refund}"
    );
    assert_eq!(refunds_asked(&service), [(AS_ASKED.to_owned(), true)]);
    assert_eq!(
        line_of(&service, refund["refundId"].as_i64().unwrap()).await,
        (Some("LEGACY".to_owned()), Some(true), true, 1)
    );
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    assert_eq!(
        service.payments.refund_line_mode().await,
        Ok(RefundLineMode::Legacy)
    );
}

#[tokio::test]
async fn a_stale_quote_is_kept_and_the_payment_held_while_a_refund_counts_on_it() {
    let service = Payment::before_the_handover().await;
    let paid = paid(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(paid.merchant.clone()));
    service.settle().await;
    let (status, refund) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    assert_eq!(refund["afterPayout"], true, "{refund}");
    service.jaypay.with(|ledger| {
        ledger.ledger_silent.remove(&paid.merchant);
        ledger
            .ledger_refusing_with
            .insert(paid.merchant.clone(), "PAYOUT_QUOTE_STALE".to_owned())
    });

    service.settle().await;

    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
    let hold: Option<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
            .bind(paid.payment_id)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert_eq!(hold.as_deref(), Some("LEDGER_REFUSED"));
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
}

#[tokio::test]
async fn the_ledger_does_not_take_over_while_a_refund_sent_with_the_side_this_service_chose_is_open_or_counts_on_a_payout_the_ledger_did_not_answer()
 {
    let service = Payment::before_the_handover().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, lost) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = lost["refundId"].as_i64().unwrap();
    assert_eq!(lost["refundStatus"], "REQUESTED", "{lost}");

    let while_open = service.payments.activate_refund_line().await;
    service.sweep_refunds().await;
    let while_the_payout_is_not_answered = service.payments.activate_refund_line().await;
    let still = service.payments.refund_line_mode().await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_silent.remove(&paid.merchant));
    service.settle().await;
    let once_recorded = service.payments.activate_refund_line().await;
    let again = service.payments.activate_refund_line().await;

    assert_eq!(
        while_open,
        Ok(RefundLineActivation::Waits(RefundLineWaits {
            refunds: vec![refund_id],
            payments: vec![paid.payment_id],
        }))
    );
    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(
        while_the_payout_is_not_answered,
        Ok(RefundLineActivation::Waits(RefundLineWaits {
            refunds: vec![],
            payments: vec![paid.payment_id],
        }))
    );
    assert_eq!(still, Ok(RefundLineMode::Legacy));
    assert_eq!(once_recorded, Ok(RefundLineActivation::Activated));
    assert_eq!(again, Ok(RefundLineActivation::Active));
    assert_eq!(
        refunds_asked(&service),
        [(AS_ASKED.to_owned(), true), (AS_ASKED.to_owned(), true)]
    );
}

#[tokio::test]
async fn a_refund_taken_before_the_ledger_decides_and_never_sent_is_asked_of_the_ledger_at_its_first_attempt()
 {
    let service = Payment::before_the_handover().await;
    let paid = paid(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, waiting) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = waiting["refundId"].as_i64().unwrap();
    sqlx::query(
        "UPDATE refund SET ledger_attempts = 0, line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
    )
    .bind(refund_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    service.jaypay.with(|ledger| {
        ledger.refund_routes.clear();
        ledger.refund_hints.clear()
    });
    the_ledger_decides(&service).await;

    service.sweep_refunds().await;

    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(refunds_asked(&service), [(DECIDED.to_owned(), false)]);
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEDGER".to_owned()), Some(false), false, 1)
    );
}

#[tokio::test]
async fn a_refund_an_earlier_release_sent_without_an_answer_is_sent_again_with_the_side_it_was_sent_with()
 {
    let service = Payment::before_the_handover().await;
    let paid = a_payout_that_only_started(&service).await;
    service.jaypay.with(|ledger| ledger.refunds_lost = 1);
    let (_, lost) = refunded(
        &paid,
        &service,
        json!({"amount": 2000, "reason": "DUPLICATE"}),
    )
    .await;
    let refund_id = lost["refundId"].as_i64().unwrap();
    sqlx::query(
        "UPDATE refund SET line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
    )
    .bind(refund_id)
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE refund_line_authority SET mode = 'LEDGER', activated_at = now()")
        .execute(service.database.pool())
        .await
        .unwrap();

    service.sweep_refunds().await;

    assert_eq!(status_of_refund(&service, refund_id).await, "SUCCEEDED");
    assert_eq!(
        refunds_asked(&service),
        [(AS_ASKED.to_owned(), true), (AS_ASKED.to_owned(), true)]
    );
    assert_eq!(
        line_of(&service, refund_id).await,
        (Some("LEGACY".to_owned()), Some(true), true, 2)
    );
    assert_eq!(
        quote_of(&service, paid.payment_id).await,
        (Some(PRICE - FEE), 1, false)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_that_begin_the_first_attempt_of_a_refund_while_the_ledger_takes_over_send_it_with_one_mode_and_one_hint()
 {
    let service = Payment::before_the_handover().await;
    let store = || {
        PgStore::new(
            service.database.clone(),
            jaypay_common::metrics::Gauge::default(),
            UnpaidGauges::default(),
            MerchantReconciliationGauges::default(),
        )
    };
    let (one, other) = (store(), store());
    let mut modes = Vec::new();
    for round in 0..12 {
        let paid = paid(&service).await;
        service.jaypay.with(|ledger| {
            ledger.refunds_lost = 1;
            ledger.refunds_decided_by_ledger = false
        });
        let (_, waiting) = refunded(
            &paid,
            &service,
            json!({"amount": 2000, "reason": "DUPLICATE"}),
        )
        .await;
        let refund_id = waiting["refundId"].as_i64().unwrap();
        sqlx::query(
            "UPDATE refund SET ledger_attempts = 0, line_mode = NULL, asked_after_payout = NULL WHERE refund_id = $1",
        )
        .bind(refund_id)
        .execute(service.database.pool())
        .await
        .unwrap();
        sqlx::query("UPDATE refund_line_authority SET mode = 'LEGACY', activated_at = NULL")
            .execute(service.database.pool())
            .await
            .unwrap();

        let (first, activation, second) = match round % 3 {
            0 => tokio::join!(
                one.begin_refund_attempt(refund_id),
                service.payments.activate_refund_line(),
                other.begin_refund_attempt(refund_id)
            ),
            1 => {
                let (activation, first, second) = tokio::join!(
                    service.payments.activate_refund_line(),
                    one.begin_refund_attempt(refund_id),
                    other.begin_refund_attempt(refund_id)
                );
                (first, activation, second)
            }
            _ => {
                let (first, second, activation) = tokio::join!(
                    one.begin_refund_attempt(refund_id),
                    other.begin_refund_attempt(refund_id),
                    service.payments.activate_refund_line()
                );
                (first, activation, second)
            }
        };

        let (Ok(RefundAttempt::Begun(first)), Ok(RefundAttempt::Begun(second))) = (first, second)
        else {
            panic!("round {round}: an attempt of a requested refund did not begin");
        };
        assert_eq!(
            (first.mode, first.asked_after_payout),
            (second.mode, second.asked_after_payout),
            "round {round}"
        );
        let mut attempts = [first.attempt, second.attempt];
        attempts.sort_unstable();
        assert_eq!(attempts, [1, 2], "round {round}");
        assert_eq!(
            activation == Ok(RefundLineActivation::Activated),
            first.mode == RefundLineMode::Ledger,
            "round {round}: {activation:?}"
        );
        modes.push(first.mode);
        service.sweep_refunds().await;
        assert_eq!(
            status_of_refund(&service, refund_id).await,
            "SUCCEEDED",
            "round {round}"
        );
    }
    assert_eq!(modes.len(), 12);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_while_it_stops_the_payouts_sends_nothing_and_the_next_run_keeps_one_stop()
{
    let service = Payment::before_the_handover().await;
    let one = service.paid(&merchant_with(&service, FIRST), 700).await;
    service.jaypay.reconciliation_answers(
        200,
        r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#,
    );
    for point in OF_A_PAYOUT_STOP {
        let failpoints = service.payments.failpoints();
        fail_parallel::cfg(failpoints.clone(), *point, "panic").unwrap();
        let payments = service.payments.clone();
        let died = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
        fail_parallel::remove(failpoints, *point);
        assert!(died.is_err_and(|death| death.is_panic()), "{point}");
        let asked_by_the_dead = service.jaypay.asked_ids().len();
        service.settle().await;
        service.settle().await;

        assert_eq!(asked_by_the_dead, 0, "{point}");
        assert_eq!(service.status_of(one).await, "PAID", "{point}");
        assert!(service.jaypay.asked_ids().is_empty(), "{point}");
        assert!(service.jaypay.recorded().is_empty(), "{point}");
        assert_eq!(unlifted_stops(&service).await, 1, "{point}");
        assert_eq!(service.payout_stop().await["stopped"], true, "{point}");
        let (status, _) = service
            .lift(
                Some(MANAGER),
                r#"{"reasonCode":"OTHER","reason":"The next point stops again"}"#,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{point}");
    }
}
