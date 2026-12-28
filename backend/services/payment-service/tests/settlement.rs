mod support;

use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use serde_json::Value;
use support::{Captured, Payment, error, jaypay::BALANCED, logged};

const CONCURRENT_RUNS: usize = 4;
const FIRST: (&str, &str) = ("jaybank", "100-1");
const SECOND: (&str, &str) = ("otherbank", "200-2");
const NEW: (&str, &str) = ("jaybank", "300-1");

fn ledger_off(fields: &str) -> String {
    format!(
        r#"{{"bank":1000,"wallets":700,"merchantPayables":200,"feeRevenue":100,"walletBalances":700,{fields},"mismatchedWallets":[]}}"#
    )
}

async fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.merchant_with_account(account.0, account.1).await
}

fn register(service: &Payment, merchant: &str, account: (&str, &str)) {
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.to_owned(),
            (account.0.to_owned(), account.1.to_owned()),
        )
    });
}

fn silence(service: &Payment, account: (&str, &str)) {
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.1.to_owned()));
}

fn answer_again(service: &Payment) {
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
}

fn refuse(service: &Payment, account: (&str, &str)) {
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.1.to_owned()));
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

async fn statuses(service: &Payment, payments: &[i64]) -> Vec<String> {
    let mut statuses = Vec::new();
    for payment in payments {
        statuses.push(service.status_of(*payment).await);
    }
    statuses
}

async fn payouts_of(service: &Payment, payment: i64) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT to_jsonb(payout) || jsonb_build_object('attempt', payout_payment.attempt) FROM payout \
         JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
         WHERE payout_payment.payment_id = $1 ORDER BY payout_payment.attempt",
    )
    .bind(payment)
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn hold_of(service: &Payment, payment: i64) -> Option<String> {
    sqlx::query_scalar("SELECT settlement_hold FROM payment WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn runs(service: &Payment) -> Vec<String> {
    let mut runs: Vec<String> = service
        .metrics()
        .await
        .lines()
        .filter(|line| line.starts_with("jaypay_settlement_runs_total{"))
        .map(str::to_owned)
        .collect();
    runs.sort();
    runs
}

async fn open_stops(service: &Payment) -> usize {
    let kept_here = service.count("SELECT count(*) FROM payout_stop").await;
    assert_eq!(kept_here, 0, "a stop was written outside money-service");
    service.money().open_blocks().await.len()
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

fn ids(payments: &[i64]) -> Vec<String> {
    payments.iter().map(i64::to_string).collect()
}

#[tokio::test]
async fn reports_the_start_the_payout_and_the_settlement_of_each_payment() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;

    service.settle().await;

    assert_eq!(
        reports(&service),
        [
            format!("started {one}"),
            format!("paid out {one} PAID"),
            format!("settled {one}")
        ]
    );
}

#[tokio::test]
async fn reports_a_payment_waiting_for_its_merchants_account_and_a_refused_payout_without_settling_them()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&service.merchant_whose_account_banking_lost().await, 9700)
        .await;
    let two = service
        .paid(&merchant_with(&service, FIRST).await, 4825)
        .await;
    refuse(&service, FIRST);

    service.settle().await;

    assert_eq!(
        reports(&service),
        [
            format!("waiting for an account {one}"),
            format!("started {two}"),
            format!("paid out {two} REFUSED")
        ]
    );
    assert_eq!(statuses(&service, &[one, two]).await, ["PAID", "PAID"]);
}

#[tokio::test]
async fn logs_a_payout_nobody_is_told_about_as_error_and_a_payout_without_an_answer_as_warn() {
    let service = Payment::start().await;
    let without_account = service.merchant_whose_account_banking_lost().await;
    let first = merchant_with(&service, FIRST).await;
    let one = service.paid(&without_account, 9700).await;
    let two = service.paid(&first, 4825).await;
    let three = service
        .paid(&merchant_with(&service, SECOND).await, 194)
        .await;
    refuse(&service, FIRST);
    silence(&service, SECOND);

    let ((), output) = logged(service.settle()).await;

    assert_logged(
        &output,
        &[
            (
                "ERROR",
                &format!(
                    "Merchant {without_account} has no bank account, so payment {one} stays paid"
                ),
            ),
            (
                "ERROR",
                &format!(
                    "The bank refused the payout of payment {two} to merchant {first}, so it stays paid until the merchant registers another account"
                ),
            ),
            (
                "WARN",
                &format!(
                    "The bank did not confirm the payout of payment {three}, so the next run asks again"
                ),
            ),
        ],
    );
}

#[tokio::test]
async fn reports_a_payout_without_an_answer_only_once_the_bank_answers() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    silence(&service, FIRST);

    service.settle().await;
    answer_again(&service);
    service.settle().await;

    assert_eq!(
        reports(&service),
        [
            format!("started {one}"),
            format!("paid out {one} PAID"),
            format!("settled {one}")
        ]
    );
}

#[tokio::test]
async fn does_not_report_a_settlement_that_another_run_finished() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.settled_elsewhere.insert(one.to_string()));

    service.settle().await;

    assert_eq!(reports(&service), [format!("started {one}")]);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[one]));
}

#[tokio::test]
async fn pays_each_paid_payment_its_payout_once_records_it_in_the_ledger_and_settles_it() {
    let service = Payment::start().await;
    let first = merchant_with(&service, FIRST).await;
    let second = merchant_with(&service, SECOND).await;
    let one = service.paid(&first, 9700).await;
    let two = service.paid(&second, 4825).await;
    let three = service.paid(&first, 194).await;

    service.settle().await;

    assert_eq!(
        service.jaypay.sent(),
        [
            "100-1:9700 SUCCEEDED",
            "200-2:4825 SUCCEEDED",
            "100-1:194 SUCCEEDED"
        ]
    );
    assert_eq!(service.jaypay.recorded(), ids(&[one, two, three]));
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[one, two, three]));
    assert_eq!(
        statuses(&service, &[one, two, three]).await,
        ["SETTLED", "SETTLED", "SETTLED"]
    );
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.len()),
        2
    );
    let recorded = service
        .jaypay
        .with(|ledger| ledger.recorded_payouts.clone());
    assert_eq!(recorded[&two.to_string()]["merchantId"], second.as_str());
    assert_eq!(recorded[&two.to_string()]["amount"], 4825);
    assert_eq!(
        recorded[&two.to_string()]["debitRequestId"],
        format!("payment-{two}-decrease")
    );
}

#[tokio::test]
async fn keeps_one_payout_for_each_transfer_with_the_banks_answer() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    let two = service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;
    service
        .paid(&service.merchant_whose_account_banking_lost().await, 194)
        .await;
    silence(&service, SECOND);

    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 PAID"),
            format!("settlement-{two} 1 200-2 UNCONFIRMED")
        ]
    );
}

#[tokio::test]
async fn a_second_run_pays_nothing_again() {
    let service = Payment::start().await;
    service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;

    service.settle().await;
    service.settle().await;

    assert_eq!(service.jaypay.sent().len(), 2);
    assert_eq!(service.jaypay.asked_ids().len(), 2);
}

#[tokio::test]
async fn pays_a_payment_that_another_run_already_paid_under_the_same_id_only_once() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    let two = service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;
    service
        .jaypay
        .already_paid(&format!("settlement-{one}"), FIRST.0, FIRST.1, 9700);

    service.settle().await;

    assert_eq!(
        service.jaypay.sent(),
        ["100-1:9700 SUCCEEDED", "200-2:4825 SUCCEEDED"]
    );
    assert_eq!(
        statuses(&service, &[one, two]).await,
        ["SETTLED", "SETTLED"]
    );
}

#[tokio::test]
async fn leaves_a_payment_unsettled_while_its_merchant_has_no_account() {
    let service = Payment::start().await;
    let one = service
        .paid(&service.merchant_whose_account_banking_lost().await, 9700)
        .await;
    service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;

    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
    assert_eq!(service.payable_ids().await, [one]);
}

#[tokio::test]
async fn a_payout_without_an_answer_stays_paid_and_the_next_run_asks_the_bank_and_finishes_it_without_sending_again()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    let two = service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;
    silence(&service, FIRST);

    service.settle().await;
    assert_eq!(service.payable_ids().await, [one]);
    assert_eq!(service.status_of(two).await, "SETTLED");
    assert_eq!(service.jaypay.recorded(), ids(&[one, two]));
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[two]));

    answer_again(&service);
    service.settle().await;

    assert_eq!(
        service.jaypay.sent(),
        ["100-1:9700 SUCCEEDED", "200-2:4825 SUCCEEDED"]
    );
    assert_eq!(
        service.jaypay.asked_ids(),
        [format!("settlement-{one}"), format!("settlement-{two}")]
    );
    assert_eq!(service.jaypay.inquired(), [format!("settlement-{one}")]);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[two, one]));
}

#[tokio::test]
async fn a_payout_the_ledger_did_not_confirm_stays_paid_and_the_next_run_confirms_it_without_paying_again()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.confirmations_lost.insert(one.to_string()));

    service.settle().await;
    assert_eq!(service.payable_ids().await, [one]);
    assert!(service.jaypay.confirmed_payouts().is_empty());
    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 PAID")]
    );

    service.settle().await;
    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    assert_eq!(service.jaypay.recorded(), ids(&[one]));
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[one]));
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        reports(&service),
        [
            format!("started {one}"),
            format!("paid out {one} PAID"),
            format!("settled {one}")
        ]
    );
}

#[tokio::test]
async fn a_payout_the_ledger_did_not_record_is_not_sent_and_the_next_run_sends_it_once() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service.jaypay.with(|ledger| ledger.records_lost = 1);

    let ((), output) = logged(service.settle()).await;

    assert_logged(
        &output,
        &[(
            "WARN",
            &format!(
                "The ledger did not record the payout of payment {one} as sent, so nothing is sent and the next run asks again"
            ),
        )],
    );
    assert!(service.jaypay.asked_ids().is_empty());
    assert!(reports(&service).is_empty());
    assert!(service.payouts().await.is_empty());

    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[one]));
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_refused_payout_is_neither_settled_nor_paid_again() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    let two = service
        .paid(&merchant_with(&service, SECOND).await, 4825)
        .await;
    refuse(&service, FIRST);

    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.jaypay.sent(),
        ["100-1:9700 FAILED", "200-2:4825 SUCCEEDED"]
    );
    assert_eq!(service.payable_ids().await, [one]);
    assert_eq!(service.status_of(two).await, "SETTLED");
    assert_eq!(service.jaypay.recorded(), ids(&[one, two]));
    assert_eq!(service.jaypay.confirmed_payouts(), ids(&[two]));
    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 REFUSED"),
            format!("settlement-{two} 1 200-2 PAID")
        ]
    );
}

#[tokio::test]
async fn a_refused_payout_lands_once_on_the_account_the_merchant_registers_next() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    refuse(&service, FIRST);

    service.settle().await;
    register(&service, &merchant, NEW);
    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.jaypay.landed_on(NEW.1),
        [format!("settlement-{one}-2")]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        reports(&service),
        [
            format!("started {one}"),
            format!("paid out {one} REFUSED"),
            format!("paid out {one} PAID"),
            format!("settled {one}")
        ]
    );
    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 REFUSED"),
            format!("settlement-{one}-2 2 300-1 PAID")
        ]
    );
}

#[tokio::test]
async fn a_payout_refused_on_the_second_account_lands_on_the_third() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    refuse(&service, FIRST);
    refuse(&service, NEW);

    service.settle().await;
    register(&service, &merchant, NEW);
    service.settle().await;
    register(&service, &merchant, SECOND);
    service.settle().await;

    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(
        service.jaypay.landed_on(SECOND.1),
        [format!("settlement-{one}-3")]
    );
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_payout_that_landed_is_not_sent_to_the_account_the_merchant_registers_next() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.confirmations_lost.insert(one.to_string()));

    service.settle().await;
    register(&service, &merchant, NEW);
    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_payout_without_an_answer_is_not_sent_to_the_account_the_merchant_registers_next() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    silence(&service, FIRST);

    service.settle().await;
    register(&service, &merchant, NEW);
    service.settle().await;
    answer_again(&service);
    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert!(
        service
            .jaypay
            .asked_ids()
            .iter()
            .all(|id| *id == format!("settlement-{one}"))
    );
}

#[tokio::test]
async fn does_nothing_when_no_payment_waits_for_settlement() {
    let service = Payment::start().await;

    service.settle().await;

    assert!(service.jaypay.asked_ids().is_empty());
    assert!(service.jaypay.recorded().is_empty());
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
        let service = Payment::start().await;
        let one = service
            .paid(&merchant_with(&service, FIRST).await, 9700)
            .await;
        service
            .paid(&merchant_with(&service, SECOND).await, 4825)
            .await;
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
                    "This run pays nothing out, because {reason}. money-service opens its own block"
                ),
            )],
        );
        let stop = service.payout_stop().await;
        assert_eq!(stop.get("authority"), None);
        assert_eq!(stop["stopped"], true);
        assert_eq!(stop["cause"], "LEDGER_DOES_NOT_RECONCILE");
        assert!(stop["blockId"].is_i64(), "{stop}");
        assert_eq!(stop["stopId"], Value::Null);
        assert_eq!(stop["reason"], Value::Null);
        assert_eq!(stop["merchantId"], Value::Null);
        assert!(stop["stoppedAt"].is_string(), "{stop}");
        assert_eq!(stop["liftedBy"], Value::Null);
        assert_eq!(stop["liftReason"], Value::Null);
        assert_eq!(stop["liftedAt"], Value::Null);
        assert_eq!(open_stops(&service).await, 1);
        assert_eq!(
            service.payouts_stopped_gauge().await,
            "jaypay_settlement_payouts_stopped 1"
        );
    }
}

#[tokio::test]
async fn a_run_that_cannot_read_the_reconciliation_sends_no_payout_and_the_next_run_that_reads_it_pays_without_a_lift()
 {
    for (status, body, delay) in [
        (500, r#"{"status":500}"#.to_owned(), Duration::ZERO),
        (200, String::new(), Duration::ZERO),
        (200, "{}".to_owned(), Duration::ZERO),
        (
            200,
            ledger_off(r#""difference":null,"unbalancedEntries":0,"mismatchedWalletCount":0"#),
            Duration::ZERO,
        ),
        (200, "not json".to_owned(), Duration::ZERO),
        (200, BALANCED.to_owned(), Duration::from_secs(3)),
    ] {
        let service = Payment::start().await;
        let one = service
            .paid(&merchant_with(&service, FIRST).await, 9700)
            .await;
        service.jaypay.with(|ledger| {
            ledger.reconciliation = Some((status, body.clone()));
            ledger.reconciliation_delay = delay;
        });

        let ((), output) = logged(service.settle()).await;

        assert!(service.jaypay.asked_ids().is_empty(), "{body}");
        assert!(service.payouts().await.is_empty());
        assert_eq!(service.status_of(one).await, "PAID");
        assert_eq!(open_stops(&service).await, 0);
        assert_eq!(service.payout_stop().await["stopped"], false);
        assert_eq!(
            service.payouts_stopped_gauge().await,
            "jaypay_settlement_payouts_stopped 0"
        );
        assert_logged(
            &output,
            &[(
                "WARN",
                "Settlement pays nothing out in this run, because money-service did not answer the reconciliation of the ledger",
            )],
        );

        service.jaypay.with(|ledger| {
            ledger.reconciliation = None;
            ledger.reconciliation_delay = Duration::ZERO;
        });
        service.settle().await;

        assert_eq!(service.status_of(one).await, "SETTLED", "{body}");
        assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    }
}

#[tokio::test]
async fn a_run_with_nothing_to_pay_leaves_the_ledger_unread_and_stops_nothing() {
    let service = Payment::start().await;
    service.jaypay.reconciliation_answers(500, "{}");

    service.settle().await;

    assert_eq!(service.jaypay.with(|ledger| ledger.reconciliation_reads), 0);
    assert_eq!(open_stops(&service).await, 0);
}

#[tokio::test]
async fn nobody_lifts_payouts_that_are_not_stopped() {
    let service = Payment::start().await;

    let stop = service.payout_stop().await;
    let (refused, answer) = service
        .lift(
            Some("ops-admin"),
            r#"{"reasonCode":"OTHER","reason":"nothing to lift"}"#,
        )
        .await;

    assert_eq!(stop.get("authority"), None);
    assert_eq!(stop["stopped"], false);
    for field in [
        "blockId",
        "cause",
        "merchantId",
        "reason",
        "reasonCode",
        "reference",
        "stopId",
        "stoppedAt",
        "stoppedBy",
    ] {
        assert_eq!(stop[field], Value::Null, "{field}: {stop}");
    }
    assert_eq!(refused, StatusCode::CONFLICT);
    assert_eq!(error(&answer), "PAYOUTS_NOT_STOPPED");
    assert_eq!(open_stops(&service).await, 0);
}

#[tokio::test]
async fn a_stop_holds_the_payouts_after_the_ledger_reconciles_until_an_admin_lifts_it_with_a_reason_and_the_lift_is_kept()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    assert_eq!(
        service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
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
    assert_eq!(open_stops(&service).await, 1);

    let ((lifted, answer), output) = logged(service.lift(
        Some("ops-admin"),
        r#"{"reasonCode":"SYSTEM_FAULT","reason":"wallet 7 was corrected to the ledger","reference":"CASE-7"}"#,
    ))
    .await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "LIFTED");
    assert_eq!(answer["stopped"], false);
    assert_eq!(answer.get("authority"), None);
    assert_eq!(answer["cause"], "LEDGER");
    assert_eq!(service.payout_stop().await["stopped"], false);
    assert_logged(&output, &[("INFO", "ops-admin lifted block ")]);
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
    let kept: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT staff, reason_code, reason, reference FROM payout_control_command \
         WHERE operation = 'LEDGER_LIFT' AND reason = 'wallet 7 was corrected to the ledger'",
    )
    .fetch_all(service.money().database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        [(
            "ops-admin".to_owned(),
            "SYSTEM_FAULT".to_owned(),
            "wallet 7 was corrected to the ledger".to_owned(),
            "CASE-7".to_owned()
        )]
    );
    let stop = service.payout_stop().await;
    assert_eq!(stop["stopped"], true);
    assert_eq!(stop["cause"], "LEDGER_DOES_NOT_RECONCILE");
    assert_eq!(open_stops(&service).await, 1);
}

#[tokio::test]
async fn a_lift_reason_of_a_thousand_characters_is_kept_whole() {
    let service = Payment::start().await;
    service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service.jaypay.reconciliation_answers(
        200,
        &ledger_off(r#""difference":0,"unbalancedEntries":1,"mismatchedWalletCount":0"#),
    );
    service.settle().await;
    service.jaypay.reconciliation_answers(200, BALANCED);
    let reason = "\u{AC00}".repeat(1000);

    let (lifted, answer) = service
        .lift(
            Some("  ops-admin  "),
            &format!(r#"{{"reasonCode":"OTHER","reason":"  {reason}  "}}"#),
        )
        .await;

    assert_eq!(lifted, StatusCode::OK, "{answer}");
    let kept: Vec<(String, String)> = sqlx::query_as(
        "SELECT staff, reason FROM payout_control_command WHERE operation = 'LEDGER_LIFT'",
    )
    .fetch_all(service.money().database.pool())
    .await
    .unwrap();
    assert_eq!(kept, [("ops-admin".to_owned(), reason)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_runs_on_a_ledger_that_is_off_keep_one_stop() {
    for _ in 0..3 {
        let service = Arc::new(Payment::start().await);
        service
            .paid(&merchant_with(&service, FIRST).await, 9700)
            .await;
        service.jaypay.reconciliation_answers(
            200,
            &ledger_off(r#""difference":0,"unbalancedEntries":0,"mismatchedWalletCount":1"#),
        );

        run_concurrently(&service).await;
        service.settle().await;

        assert!(service.jaypay.sent().is_empty());
        assert_eq!(open_stops(&service).await, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_and_repeated_runs_pay_each_payment_once_after_the_bank_answers_again() {
    for _ in 0..3 {
        let service = Arc::new(Payment::start().await);
        let first = merchant_with(&service, FIRST).await;
        let second = merchant_with(&service, SECOND).await;
        let one = service.paid(&first, 9700).await;
        let two = service.paid(&second, 4825).await;
        let three = service.paid(&first, 194).await;
        silence(&service, FIRST);
        silence(&service, SECOND);

        service.settle().await;
        assert_eq!(
            statuses(&service, &[one, two, three]).await,
            ["PAID", "PAID", "PAID"]
        );
        answer_again(&service);
        run_concurrently(&service).await;
        service.settle().await;
        service.settle().await;

        assert_eq!(
            statuses(&service, &[one, two, three]).await,
            ["SETTLED", "SETTLED", "SETTLED"]
        );
        let mut sent = service.jaypay.sent();
        sent.sort();
        assert_eq!(
            sent,
            [
                "100-1:194 SUCCEEDED",
                "100-1:9700 SUCCEEDED",
                "200-2:4825 SUCCEEDED"
            ]
        );
        let mut recorded = service.jaypay.recorded();
        recorded.sort();
        let mut expected = ids(&[one, two, three]);
        expected.sort();
        assert_eq!(recorded, expected);
        let mut confirmed = service.jaypay.confirmed_payouts();
        confirmed.sort();
        assert_eq!(confirmed, expected);
        for payment in [one, two, three] {
            let steps = service.flow_steps(&format!("settlement-{payment}"));
            let mut names: Vec<&str> = Vec::new();
            for step in &steps {
                let name = step["step"].as_str().unwrap();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            assert_eq!(
                names,
                ["SETTLEMENT_STARTED", "MERCHANT_PAID_OUT", "PAYMENT_SETTLED"],
                "settlement-{payment}"
            );
            assert_eq!(
                steps
                    .iter()
                    .filter(|step| step["step"] == "PAYMENT_SETTLED")
                    .count(),
                1
            );
            for step in &steps {
                assert_eq!(step["flowType"], "SETTLEMENT");
                assert_eq!(step["service"], "payment-service");
                assert_eq!(step["outcome"], "SUCCEEDED");
                let text = step.to_string();
                assert!(
                    !text.contains("100-1") && !text.contains("200-2") && !text.contains("bank"),
                    "{text}"
                );
            }
        }
        let settled = service
            .flow_steps(&format!("settlement-{two}"))
            .pop()
            .unwrap();
        assert_eq!(settled["membershipId"], second.as_str());
        assert_eq!(settled["amount"], 4825);
    }
}

#[tokio::test]
async fn keeps_one_payout_for_each_transfer_with_the_payment_it_covers_its_amount_its_account_and_the_banks_answer()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, FIRST).await;
    let payment = service.paid(&merchant, 9700).await;
    silence(&service, FIRST);

    service.settle().await;

    let payouts = payouts_of(&service, payment).await;
    assert_eq!(payouts.len(), 1);
    let payout = &payouts[0];
    assert_eq!(payout["request_id"], format!("settlement-{payment}"));
    assert_eq!(payout["attempt"], 1);
    assert_eq!(payout["merchant_id"], merchant.parse::<i64>().unwrap());
    assert_eq!(payout["amount"], 9700);
    assert_eq!(payout["bank_name"], "jaybank");
    assert_eq!(payout["bank_account_number"], "100-1");
    assert_eq!(payout["payout_status"], "UNCONFIRMED");
    assert_eq!(payout["answered_at"], Value::Null);
    assert!(payout["requested_at"].is_string());

    answer_again(&service);
    service.settle().await;

    let payouts = payouts_of(&service, payment).await;
    assert_eq!(payouts.len(), 1);
    assert_eq!(payouts[0]["payout_status"], "PAID");
    assert!(payouts[0]["answered_at"].is_string());
}

#[tokio::test]
async fn an_account_lookup_that_banking_service_fails_is_no_answer_and_holds_nothing_as_without_an_account()
 {
    for status in [500, 502, 503, 401, 403, 429] {
        let service = Payment::start().await;
        let merchant = merchant_with(&service, FIRST).await;
        let payment = service.paid(&merchant, 9700).await;
        service
            .jaypay
            .with(|ledger| ledger.account_failing.insert(merchant.clone(), status));

        let ((), output) = logged(service.settle()).await;

        assert_eq!(service.status_of(payment).await, "PAID", "{status}");
        assert_eq!(hold_of(&service, payment).await, None, "{status}");
        assert!(service.jaypay.sent().is_empty());
        assert!(reports(&service).is_empty(), "{status}");
        assert_logged(
            &output,
            &[(
                "WARN",
                &format!(
                    "banking-service did not answer about the account of merchant {merchant}, so no payment of it is paid out in this run"
                ),
            )],
        );

        service
            .jaypay
            .with(|ledger| ledger.account_failing.remove(&merchant));
        service.settle().await;
        service.settle().await;

        assert_eq!(service.status_of(payment).await, "SETTLED", "{status}");
        assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
    }
}

#[tokio::test]
async fn a_payout_banking_service_fails_with_5xx_sends_nothing_stays_paid_and_the_next_run_pays_once()
 {
    let service = Payment::start().await;
    let payment = service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.failing_accounts.insert(FIRST.1.to_owned()));

    service.settle().await;

    assert_eq!(service.status_of(payment).await, "PAID");
    assert!(service.jaypay.sent().is_empty());

    service
        .jaypay
        .with(|ledger| ledger.failing_accounts.clear());
    service.settle().await;
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:9700 SUCCEEDED"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_payout_lands_on_the_new_account_once_and_a_payout_already_sent_is_never_sent_to_the_new_account()
 {
    for _ in 0..3 {
        let service = Arc::new(Payment::start().await);
        let refused = merchant_with(&service, ("jaybank", "100-refused")).await;
        let unconfirmed = merchant_with(&service, ("jaybank", "100-unconfirmed")).await;
        let silent = merchant_with(&service, ("jaybank", "100-silent")).await;
        let refused_payment = service.paid(&refused, 9700).await;
        let unconfirmed_payment = service.paid(&unconfirmed, 4825).await;
        let silent_payment = service.paid(&silent, 194).await;
        service.jaypay.with(|ledger| {
            ledger.refused_accounts.insert("100-refused".to_owned());
            ledger
                .confirmations_lost
                .insert(unconfirmed_payment.to_string());
            ledger.silent_accounts.insert("100-silent".to_owned());
        });
        let all = [refused_payment, unconfirmed_payment, silent_payment];

        service.settle().await;
        assert_eq!(statuses(&service, &all).await, ["PAID", "PAID", "PAID"]);
        let mut sent = service.jaypay.sent();
        sent.sort();
        assert_eq!(
            sent,
            [
                "100-refused:9700 FAILED",
                "100-silent:194 SUCCEEDED",
                "100-unconfirmed:4825 SUCCEEDED"
            ]
        );

        for (merchant, account) in [
            (&refused, "200-refused"),
            (&unconfirmed, "200-unconfirmed"),
            (&silent, "200-silent"),
        ] {
            register(&service, merchant, ("jaybank", account));
        }
        service.settle().await;
        service
            .jaypay
            .with(|ledger| ledger.silent_accounts.remove("100-silent"));
        run_concurrently(&service).await;
        service.settle().await;
        service.settle().await;

        assert_eq!(
            statuses(&service, &all).await,
            ["SETTLED", "SETTLED", "SETTLED"]
        );
        let mut sent = service.jaypay.sent();
        sent.sort();
        assert_eq!(
            sent,
            [
                "100-refused:9700 FAILED",
                "100-silent:194 SUCCEEDED",
                "100-unconfirmed:4825 SUCCEEDED",
                "200-refused:9700 SUCCEEDED"
            ]
        );
        let payouts: Vec<String> = payouts_of(&service, refused_payment)
            .await
            .iter()
            .map(|payout| {
                format!(
                    "{} {} {} {}",
                    payout["request_id"].as_str().unwrap(),
                    payout["attempt"],
                    payout["bank_account_number"].as_str().unwrap(),
                    payout["payout_status"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            payouts,
            [
                format!("settlement-{refused_payment} 1 100-refused REFUSED"),
                format!("settlement-{refused_payment}-2 2 200-refused PAID")
            ]
        );
    }
}

#[tokio::test]
async fn a_merchant_whose_account_is_not_answered_waits_and_the_merchants_after_it_are_paid_in_the_same_run()
 {
    let service = Payment::start().await;
    let without_account = service.merchant_whose_account_banking_lost().await;
    let unreadable = merchant_with(&service, FIRST).await;
    let failing = merchant_with(&service, NEW).await;
    let after = merchant_with(&service, SECOND).await;
    let mut waiting = Vec::new();
    for _ in 0..30 {
        waiting.push(service.paid(&without_account, 100).await);
    }
    let first = service.paid(&unreadable, 9700).await;
    let again = service.paid(&unreadable, 50).await;
    let third = service.paid(&failing, 300).await;
    let second = service.paid(&after, 4825).await;
    service.jaypay.with(|ledger| {
        ledger.account_unreadable.insert(unreadable.clone());
        ledger.account_failing.insert(failing.clone(), 503);
    });

    service.settle().await;

    assert_eq!(
        statuses(&service, &[first, again, third, second]).await,
        ["PAID", "PAID", "PAID", "SETTLED"]
    );
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
    assert_eq!(hold_of(&service, first).await, None);
    assert_eq!(
        hold_of(&service, waiting[0]).await.as_deref(),
        Some("NO_BANK_ACCOUNT")
    );
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.clone()),
        [without_account, unreadable.clone(), failing.clone(), after]
    );

    service.jaypay.with(|ledger| {
        ledger.account_unreadable.remove(&unreadable);
        ledger.account_failing.remove(&failing);
    });
    service.settle().await;

    assert_eq!(
        statuses(&service, &[first, again, third, second]).await,
        ["SETTLED", "SETTLED", "SETTLED", "SETTLED"]
    );
    assert_eq!(
        service.jaypay.sent(),
        [
            "200-2:4825 SUCCEEDED",
            "100-1:9700 SUCCEEDED",
            "100-1:50 SUCCEEDED",
            "300-1:300 SUCCEEDED"
        ]
    );
}

#[tokio::test]
async fn a_run_asks_about_no_other_account_once_its_lookups_took_their_time() {
    let service = Payment::start().await;
    let mut hanging = Vec::new();
    for _ in 0..3 {
        hanging.push(merchant_with(&service, FIRST).await);
    }
    let after = merchant_with(&service, SECOND).await;
    let mut paid = Vec::new();
    for merchant in &hanging {
        paid.push(service.paid(merchant, 100).await);
    }
    let last = service.paid(&after, 4825).await;
    service
        .jaypay
        .with(|ledger| ledger.account_hanging.extend(hanging.iter().cloned()));
    let ((), output) = logged(service.settle()).await;

    assert_eq!(statuses(&service, &[last]).await, ["PAID"]);
    assert_eq!(hold_of(&service, last).await, None);
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.clone()),
        hanging[..2]
    );
    assert!(output.lines().iter().any(|line| line.contains(&format!(
        "did not ask about the account of merchant {after}"
    ))));

    service.jaypay.with(|ledger| ledger.account_hanging.clear());
    service.settle().await;

    assert_eq!(statuses(&service, &[last]).await, ["SETTLED"]);
    assert_eq!(statuses(&service, &paid).await, vec!["SETTLED"; paid.len()]);
}

#[tokio::test]
async fn lookups_banking_service_answers_slowly_do_not_stop_the_lookups_of_the_merchants_after_them()
 {
    let service = Payment::start().await;
    let mut slow = Vec::new();
    for _ in 0..3 {
        slow.push(merchant_with(&service, FIRST).await);
    }
    let after = merchant_with(&service, SECOND).await;
    let mut paid = Vec::new();
    for merchant in &slow {
        paid.push(service.paid(merchant, 100).await);
    }
    paid.push(service.paid(&after, 4825).await);
    service
        .jaypay
        .with(|ledger| ledger.account_slow.extend(slow.iter().cloned()));

    service.settle().await;

    assert_eq!(statuses(&service, &paid).await, vec!["SETTLED"; paid.len()]);
}

#[tokio::test]
async fn merchants_whose_accounts_banking_service_refuses_do_not_stop_the_lookups_of_the_merchants_after_them()
 {
    let service = Payment::start().await;
    let mut failing = Vec::new();
    for _ in 0..4 {
        failing.push(merchant_with(&service, FIRST).await);
    }
    let after = merchant_with(&service, SECOND).await;
    for merchant in &failing {
        service.paid(merchant, 100).await;
    }
    let last = service.paid(&after, 4825).await;
    service.jaypay.with(|ledger| {
        for (index, merchant) in failing.iter().enumerate() {
            if index % 2 == 0 {
                ledger.account_failing.insert(merchant.clone(), 500);
            } else {
                ledger.account_unreadable.insert(merchant.clone());
            }
        }
    });

    service.settle().await;

    assert_eq!(statuses(&service, &[last]).await, ["SETTLED"]);
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);
}

#[tokio::test]
async fn a_payment_whose_merchant_another_run_is_starting_a_payout_for_waits_and_the_run_goes_on() {
    let service = Payment::start().await;
    let busy = merchant_with(&service, FIRST).await;
    let after = merchant_with(&service, SECOND).await;
    let first = service.paid(&busy, 9700).await;
    let second = service.paid(&after, 4825).await;
    let mut other_run = service.database.pool().begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('merchant-payouts:' || $1, 0))")
        .bind(busy.parse::<i64>().unwrap())
        .execute(&mut *other_run)
        .await
        .unwrap();

    let run = service.payments.settle_paid_payments().await;

    assert!(run.is_ok());
    assert_eq!(
        statuses(&service, &[first, second]).await,
        ["PAID", "SETTLED"]
    );
    assert_eq!(service.jaypay.sent(), ["200-2:4825 SUCCEEDED"]);

    other_run.rollback().await.unwrap();
    service.settle().await;

    assert_eq!(
        statuses(&service, &[first, second]).await,
        ["SETTLED", "SETTLED"]
    );
}

#[tokio::test]
async fn a_payout_whose_attempt_is_open_does_not_keep_the_payments_after_it_from_being_paid() {
    let service = Payment::start().await;
    let processing = merchant_with(&service, FIRST).await;
    let after = merchant_with(&service, SECOND).await;
    let first = service.paid(&processing, 9700).await;
    let second = service.paid(&after, 4825).await;
    service
        .jaypay
        .with(|ledger| ledger.processing_accounts.insert(FIRST.1.to_owned()));

    service.settle().await;
    let third = service.paid(&after, 194).await;
    service.settle().await;

    assert_eq!(
        statuses(&service, &[first, second, third]).await,
        ["PAID", "SETTLED", "SETTLED"]
    );
    assert_eq!(service.jaypay.inquired().len(), 1);
}

#[tokio::test]
async fn each_settlement_run_counts_its_outcome_and_a_run_the_store_stops_says_so() {
    let service = Payment::start().await;
    let settle_once = || payment_service::settle_once(&service.payments, &service.gauges);

    settle_once().await;
    let merchant = merchant_with(&service, FIRST).await;
    let one = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .reconciliation_answers(503, r#"{"error":"LEDGER_RECONCILIATION_TIMED_OUT"}"#);
    settle_once().await;
    service.jaypay.with(|ledger| {
        ledger.reconciliation = None;
        ledger.merchant_ledgers_unanswered = true;
    });
    settle_once().await;
    service.jaypay.with(|ledger| {
        ledger.merchant_ledgers_unanswered = false;
        ledger.account_failing.insert(merchant.clone(), 503);
    });
    settle_once().await;
    service
        .jaypay
        .with(|ledger| ledger.account_failing.remove(&merchant));
    service.the_store_fails_the_next_status_change().await;
    let ((), output) = logged(settle_once()).await;
    settle_once().await;
    assert_eq!(service.status_of(one).await, "SETTLED");
    let two = service.paid(&merchant, 9700).await;
    settle_once().await;

    assert_eq!(service.status_of(two).await, "SETTLED");
    assert!(
        output.lines().iter().any(|line| line.contains("ERROR")
            && line.contains("Settlement stopped this run, because the payment store failed")),
        "{:?}",
        output.lines()
    );
    assert_eq!(
        runs(&service).await,
        [
            r#"jaypay_settlement_runs_total{outcome="ACCOUNTS_UNANSWERED"} 1"#,
            r#"jaypay_settlement_runs_total{outcome="LEDGER_UNREAD"} 1"#,
            r#"jaypay_settlement_runs_total{outcome="MERCHANT_LEDGERS_UNREAD"} 1"#,
            r#"jaypay_settlement_runs_total{outcome="NOTHING_TO_PAY"} 2"#,
            r#"jaypay_settlement_runs_total{outcome="PAID_OUT"} 1"#,
            r#"jaypay_settlement_runs_total{outcome="STORE_FAILED"} 1"#,
        ]
    );
}

#[tokio::test]
async fn a_lift_reason_sent_as_a_number_is_refused() {
    let service = Payment::start().await;
    service
        .paid(&merchant_with(&service, FIRST).await, 9700)
        .await;
    service.jaypay.reconciliation_answers(
        200,
        &ledger_off(r#""difference":0,"unbalancedEntries":1,"mismatchedWalletCount":0"#),
    );
    service.settle().await;

    let (lifted, answer) = service
        .lift(Some("ops-admin"), r#"{"reasonCode":"OTHER","reason":7}"#)
        .await;

    assert_eq!(lifted, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"], "REVIEW_REASON_REQUIRED");
}

fn report() {
    tracing::error!("reported by payment_service::application");
}

#[tokio::test]
async fn logged_holds_a_line_that_a_thread_without_a_capture_reached_first() {
    let ((), output) = logged(async {
        std::thread::spawn(report).join().unwrap();
        report();
    })
    .await;

    assert_eq!(settlement_lines(&output).len(), 1);
}
