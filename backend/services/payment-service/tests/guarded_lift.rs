mod support;

use std::time::Duration;

use payment_service::{LiftPolicy, Policy, failpoints::LIFT_AFTER_PROOF};
use reqwest::StatusCode;
use serde_json::Value;
use support::{
    Payment, error,
    jaypay::{BALANCED, differing, reconciled},
    test_policy,
};

const ACCOUNT: (&str, &str) = ("jay-bank", "100-1");
const MANAGER: &str = "manager-kim";
const LIFT: &str =
    r#"{"reasonCode":"SYSTEM_FAULT","reason":"the ledger was repaired","reference":"CASE-686"}"#;
const LEDGER_OFF: &str = r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#;
const LEDGER_OFF_WITH_ITS_RUN: &str = r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0,"result":"MISMATCH","runId":20}"#;
const STOP_OF_0_20_0: &str =
    "INSERT INTO payout_stop (reason, stopped_at) VALUES ('the ledger does not reconcile', now())";
const STOP_BY_STAFF: &str = "INSERT INTO payout_stop (reason, stopped_at, cause, stopped_by, reason_code) \
     VALUES ('a bank holiday', now(), 'STAFF', 'manager-lee', 'OTHER')";

type Kept = (i64, String, Option<i64>, Option<i64>, bool);

async fn stops(service: &Payment) -> Vec<Kept> {
    sqlx::query_as(
        "SELECT stop_id, cause, run_id, lift_run_id, lifted_at IS NULL FROM payout_stop ORDER BY stop_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn stopped_by_the_ledger(answer: &str) -> (Payment, i64) {
    let service = Payment::start().await;
    let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let payment = service.paid(&merchant, 9700).await;
    service.jaypay.reconciliation_answers(200, answer);
    service.settle().await;
    assert_eq!(service.payout_stop().await["stopped"], true);
    (service, payment)
}

async fn unread(service: &Payment, reason: &str) -> bool {
    service.metrics().await.lines().any(|line| {
        line.starts_with(&format!(
            r#"jaypay_ledger_gate_unread_total{{reason="{reason}"}}"#
        ))
    })
}

#[test]
fn a_strict_read_is_asked_with_twelve_seconds_waited_for_thirteen_and_its_proof_holds_for_fifteen()
{
    let lift = Policy::default().lift;

    assert_eq!(
        lift,
        LiftPolicy {
            read_deadline: Duration::from_secs(12),
            read_timeout: Duration::from_secs(13),
            proof_holds_for: Duration::from_secs(15),
        }
    );
    assert!(lift.read_deadline >= Duration::from_secs(10));
    assert!(lift.read_timeout >= lift.read_deadline + Duration::from_secs(1));
    assert!(lift.proof_holds_for >= lift.read_timeout + Duration::from_secs(2));
    let of_tests = test_policy().lift;
    assert!(of_tests.read_deadline < of_tests.read_timeout);
    assert!(of_tests.read_timeout < of_tests.proof_holds_for);
}

#[tokio::test]
async fn a_strict_clean_read_lifts_a_ledger_stop_and_the_stop_keeps_its_run_and_the_run_of_its_lift()
 {
    let (service, payment) = stopped_by_the_ledger(&differing(31, "SHARED", "GLOBAL", &[])).await;
    let stop = service.payout_stop().await;
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(77, "STRICT"));

    let (status, lifted) = service.lift(Some(MANAGER), LIFT).await;

    assert_eq!(stop["cause"], "LEDGER_DOES_NOT_RECONCILE");
    assert_eq!(stop["runId"], 31);
    assert_eq!(stop["liftRunId"], Value::Null);
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["stopId"], stop["stopId"]);
    assert_eq!(lifted["stopped"], false);
    assert_eq!(lifted["runId"], 31);
    assert_eq!(lifted["liftRunId"], 77);
    assert_eq!(service.payout_stop().await, lifted);
    assert_eq!(
        service.jaypay.strict_reads(),
        [Some(
            test_policy().lift.read_deadline.as_millis().to_string()
        )]
    );
    let id = stop["stopId"].as_i64().unwrap();
    assert_eq!(
        stops(&service).await,
        [(
            id,
            "LEDGER_DOES_NOT_RECONCILE".to_owned(),
            Some(31),
            Some(77),
            false
        )]
    );
    service.jaypay.with(|ledger| ledger.reconciliation = None);
    service.settle().await;
    assert_eq!(service.status_of(payment).await, "SETTLED");
}

#[tokio::test]
async fn a_mismatch_of_the_payables_of_one_merchant_still_stops_the_payouts_of_every_merchant() {
    let service = Payment::start().await;
    let differs = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
    let other = service.jaypay.merchant_with_account(ACCOUNT.0, "200-2");
    let of_the_one = service.paid(&differs, 9700).await;
    let of_the_other = service.paid(&other, 4825).await;
    service.jaypay.reconciliation_answers(
        200,
        &differing(44, "SHARED", "MERCHANT_ONLY", &[differs.as_str()]),
    );

    service.settle().await;

    assert!(service.jaypay.sent().is_empty());
    assert!(service.jaypay.recorded().is_empty());
    assert_eq!(service.status_of(of_the_one).await, "PAID");
    assert_eq!(service.status_of(of_the_other).await, "PAID");
    let stop = service.payout_stop().await;
    assert_eq!(stop["stopped"], true);
    assert_eq!(stop["merchantId"], Value::Null);
    assert_eq!(stop["runId"], 44);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_stop WHERE merchant_id IS NOT NULL")
            .await,
        0
    );
}

#[tokio::test]
async fn no_answer_but_a_strict_clean_one_lifts_a_ledger_stop() {
    let (service, payment) = stopped_by_the_ledger(LEDGER_OFF_WITH_ITS_RUN).await;
    let in_force = stops(&service).await;
    let busy = r#"{"error":"RECONCILIATION_BUSY","message":"Ask again."}"#;
    let not_read = [
        (200, reconciled(60, "SHARED"), "not_strict"),
        (200, BALANCED.to_owned(), "not_strict"),
        (429, busy.to_owned(), "busy"),
        (
            503,
            r#"{"error":"LEDGER_RECONCILIATION_TIMED_OUT"}"#.to_owned(),
            "unread",
        ),
        (500, "{}".to_owned(), "unread"),
        (200, "not json".to_owned(), "invalid_contract"),
        (
            200,
            reconciled(61, "STRICT").replace(r#""scope":"CLEAN""#, r#""scope":"GLOBAL""#),
            "invalid_contract",
        ),
        (200, reconciled(20, "STRICT"), "the run of the stop"),
    ];
    let not_reconciled = [
        (differing(62, "STRICT", "GLOBAL", &[]), Some(62)),
        (differing(63, "STRICT", "MERCHANT_ONLY", &["7"]), Some(63)),
        (LEDGER_OFF_WITH_ITS_RUN.to_owned(), Some(20)),
        (LEDGER_OFF.to_owned(), None),
    ];

    for (status, body, reason) in &not_read {
        service.jaypay.strict_reconciliation_answers(*status, body);
        let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;

        assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(error(&answer), "LEDGER_NOT_READ", "{body}");
        assert_eq!(stops(&service).await, in_force, "{body}");
        assert!(
            *reason == "the run of the stop" || unread(&service, reason).await,
            "{reason}"
        );
    }
    for (body, run_id) in &not_reconciled {
        service.jaypay.strict_reconciliation_answers(200, body);
        let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;

        assert_eq!(refused, StatusCode::CONFLICT, "{body}");
        assert_eq!(error(&answer), "LEDGER_NOT_RECONCILED", "{body}");
        assert_eq!(answer["runId"].as_i64(), *run_id, "{body}");
        assert_eq!(stops(&service).await, in_force, "{body}");
    }
    service.jaypay.with(|ledger| ledger.reconciliation = None);
    service.settle().await;
    assert!(service.jaypay.sent().is_empty());
    assert_eq!(service.status_of(payment).await, "PAID");
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );
}

#[tokio::test]
async fn a_strict_read_that_answers_after_its_deadline_lifts_nothing() {
    let (service, _) = stopped_by_the_ledger(LEDGER_OFF).await;
    let in_force = stops(&service).await;
    let late = test_policy().lift.read_timeout + Duration::from_secs(1);
    service
        .jaypay
        .with(|ledger| ledger.reconciliation_delay = late);

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;

    assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_READ");
    assert_eq!(stops(&service).await, in_force);
    assert!(unread(&service, "unread").await);
}

#[tokio::test]
async fn a_ledger_stop_of_the_release_before_without_a_run_is_lifted_only_on_a_strict_clean_read() {
    let service = Payment::start().await;
    sqlx::query(STOP_OF_0_20_0)
        .execute(service.database.pool())
        .await
        .unwrap();
    service.jaypay.strict_reconciliation_answers(200, BALANCED);

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(81, "STRICT"));
    let (status, lifted) = service.lift(Some(MANAGER), LIFT).await;

    assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_READ");
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["runId"], Value::Null);
    assert_eq!(lifted["liftRunId"], 81);
    assert_eq!(service.jaypay.strict_reads().len(), 2);
}

#[tokio::test]
async fn against_a_money_service_of_the_release_before_a_mismatch_stops_every_payout_and_nothing_lifts_it()
 {
    let (service, payment) = stopped_by_the_ledger(LEDGER_OFF_WITH_ITS_RUN).await;
    service.jaypay.reconciliation_answers(200, BALANCED);
    service.jaypay.strict_reconciliation_answers(200, BALANCED);

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;
    service.settle().await;

    assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_READ");
    assert!(service.jaypay.sent().is_empty());
    assert_eq!(service.status_of(payment).await, "PAID");
    let stop = service.payout_stop().await;
    assert_eq!(stop["stopped"], true);
    assert_eq!(stop["runId"], 20);
}

#[tokio::test]
async fn a_stop_by_staff_is_lifted_without_a_read_of_the_ledger() {
    let service = Payment::start().await;
    sqlx::query(STOP_BY_STAFF)
        .execute(service.database.pool())
        .await
        .unwrap();
    service.jaypay.strict_reconciliation_answers(500, "{}");

    let (status, lifted) = service.lift(Some(MANAGER), LIFT).await;

    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["cause"], "STAFF");
    assert_eq!(lifted["liftRunId"], Value::Null);
    assert!(service.jaypay.strict_reads().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_whose_stop_was_lifted_and_replaced_while_it_waited_for_its_proof_lifts_nothing() {
    let (service, _) = stopped_by_the_ledger(&differing(31, "SHARED", "GLOBAL", &[])).await;
    let first = service.payout_stop().await["stopId"].as_i64().unwrap();
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(77, "STRICT"));
    let pool = service.database.pool().clone();
    let runtime = tokio::runtime::Handle::current();
    let failpoints = service.payments.failpoints();
    fail_parallel::cfg_callback(failpoints.clone(), LIFT_AFTER_PROOF, move || {
        tokio::task::block_in_place(|| {
            runtime.block_on(async {
                sqlx::query(
                    "UPDATE payout_stop SET lifted_by = 'manager-lee', lift_reason = 'repaired', \
                     lifted_at = now(), lift_run_id = 500 WHERE lifted_at IS NULL",
                )
                .execute(&pool)
                .await
                .unwrap();
                sqlx::query(STOP_BY_STAFF).execute(&pool).await.unwrap();
            })
        });
    })
    .unwrap();

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;
    fail_parallel::remove(failpoints, LIFT_AFTER_PROOF);

    assert_eq!(refused, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUTS_NOT_STOPPED");
    let kept = stops(&service).await;
    assert_eq!(
        kept[0],
        (
            first,
            "LEDGER_DOES_NOT_RECONCILE".to_owned(),
            Some(31),
            Some(500),
            false
        )
    );
    assert_eq!(
        (kept[1].1.as_str(), kept[1].3, kept[1].4),
        ("STAFF", None, true)
    );
    assert_eq!(kept.len(), 2);
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_whose_proof_is_older_than_its_time_when_it_is_written_lifts_nothing() {
    let (service, _) = stopped_by_the_ledger(&differing(31, "SHARED", "GLOBAL", &[])).await;
    let in_force = stops(&service).await;
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(77, "STRICT"));
    let failpoints = service.payments.failpoints();
    let too_long = test_policy().lift.proof_holds_for + Duration::from_millis(200);
    fail_parallel::cfg(
        failpoints.clone(),
        LIFT_AFTER_PROOF,
        &format!("sleep({})", too_long.as_millis()),
    )
    .unwrap();

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;
    fail_parallel::remove(failpoints, LIFT_AFTER_PROOF);

    assert_eq!(refused, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_READ");
    assert_eq!(stops(&service).await, in_force);
    assert_eq!(service.jaypay.strict_reads().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_whose_read_started_before_a_mismatch_another_run_noted_on_the_stop_lifts_nothing() {
    let (service, _) = stopped_by_the_ledger(&differing(31, "SHARED", "GLOBAL", &[])).await;
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(77, "STRICT"));
    let pool = service.database.pool().clone();
    let runtime = tokio::runtime::Handle::current();
    let failpoints = service.payments.failpoints();
    fail_parallel::cfg_callback(failpoints.clone(), LIFT_AFTER_PROOF, move || {
        tokio::task::block_in_place(|| {
            runtime.block_on(async {
                sqlx::query("UPDATE payout_stop SET latest_run_id = 78 WHERE lifted_at IS NULL")
                    .execute(&pool)
                    .await
                    .unwrap();
            })
        });
    })
    .unwrap();

    let (refused, answer) = service.lift(Some(MANAGER), LIFT).await;
    fail_parallel::remove(failpoints, LIFT_AFTER_PROOF);

    assert_eq!(refused, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_RECONCILED");
    assert_eq!(answer["runId"], 78);
    assert_eq!(service.payout_stop().await["stopped"], true);

    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(78, "STRICT"));
    let (same_run, answer) = service.lift(Some(MANAGER), LIFT).await;
    service
        .jaypay
        .strict_reconciliation_answers(200, &reconciled(79, "STRICT"));
    let (status, lifted) = service.lift(Some(MANAGER), LIFT).await;

    assert_eq!(same_run, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "LEDGER_NOT_READ");
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["liftRunId"], 79);
}
