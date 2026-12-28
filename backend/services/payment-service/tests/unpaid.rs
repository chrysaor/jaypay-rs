mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const STAFF: &str = "operator-kim";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const OTHER: (&str, &str) = ("otherbank", "200-2");
const BALANCED_NO_LONGER: &str =
    r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#;

async fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.merchant_with_account(account.0, account.1).await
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

async fn switch(service: &Payment, merchant: &str, status: &str) {
    let (answered, body) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            &format!(r#"{{"feeRateBasisPoints":300,"merchantStatus":"{status}"}}"#),
        )
        .await;
    assert_eq!(answered, StatusCode::OK, "{body}");
}

async fn unpaid(service: &Payment) -> Vec<Value> {
    let (status, body) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["payments"].as_array().unwrap().clone()
}

async fn reasons(service: &Payment) -> Vec<(i64, String)> {
    unpaid(service)
        .await
        .iter()
        .map(|waiting| {
            (
                waiting["paymentId"].as_i64().unwrap(),
                waiting["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

async fn payouts(service: &Payment, status: &str) -> Vec<Value> {
    let (answered, body) = service
        .get(&format!("/settlement/payouts?status={status}"))
        .await;
    assert_eq!(answered, StatusCode::OK, "{body}");
    body["payouts"].as_array().unwrap().clone()
}

async fn payout_id_of(service: &Payment, payment: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1",
    )
    .bind(payment)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn ask_as(
    service: &Payment,
    payout: &str,
    staff: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = service
        .client()
        .post(format!(
            "{}/settlement/payouts/{payout}/ask-again",
            service.service
        ))
        .json(&body);
    if let Some(staff) = staff {
        request = request.header("x-jaypay-staff", staff);
    }
    service.send(request).await
}

async fn ask(service: &Payment, payout: i64) -> (StatusCode, Value) {
    ask_as(
        service,
        &payout.to_string(),
        Some(STAFF),
        json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank said by phone that it answers again", "reference": "TICKET-266"}),
    )
    .await
}

async fn actions(service: &Payment) -> Vec<(String, String, Option<String>, String)> {
    sqlx::query_as(
        "SELECT payment_id || ' ' || payout_id || ' ' || action || ' ' || status_before || ' ' || reason_code, \
         reason, reference, staff FROM review_action ORDER BY action_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn gauge(metrics: &str, name: &str, reason: &str) -> Option<String> {
    let series = format!("{name}{{reason=\"{reason}\"}} ");
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&series))
        .map(str::to_owned)
}

struct Waiting {
    service: Payment,
    payment: i64,
    payout: i64,
}

impl Waiting {
    async fn for_the_answer_of_the_bank() -> Self {
        let service = Payment::start().await;
        let merchant = merchant_with(&service, ACCOUNT).await;
        let payment = service.paid(&merchant, 9700).await;
        silence(&service, ACCOUNT);
        service.settle().await;
        let payout = payout_id_of(&service, payment).await;
        Self {
            service,
            payment,
            payout,
        }
    }
}

#[tokio::test]
async fn every_paid_payment_no_run_paid_out_is_listed_with_its_reason() {
    let service = Payment::start().await;
    let without_account = service.merchant_whose_account_banking_lost().await;
    let no_account = service.paid(&without_account, 1000).await;
    let refusing_ledger = merchant_with(&service, ("jaybank", "300-3")).await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing.insert(refusing_ledger.clone()));
    let ledger_refused = service.paid(&refusing_ledger, 2000).await;
    let silent_bank = merchant_with(&service, ACCOUNT).await;
    silence(&service, ACCOUNT);
    let unconfirmed = service.paid(&silent_bank, 3000).await;
    let refusing_bank = merchant_with(&service, OTHER).await;
    refuse(&service, OTHER);
    let refused = service.paid(&refusing_bank, 4000).await;
    let unconfirming_ledger = merchant_with(&service, ("jaybank", "400-4")).await;
    let not_settled = service.paid(&unconfirming_ledger, 5000).await;
    service
        .jaypay
        .with(|ledger| ledger.confirmations_lost.insert(not_settled.to_string()));
    let paying = merchant_with(&service, ("jaybank", "500-5")).await;
    let settled = service.paid(&paying, 6000).await;
    let switched_off = merchant_with(&service, ("jaybank", "600-6")).await;
    let behind_the_switch = service.paid(&switched_off, 7000).await;
    switch(&service, &switched_off, "SUSPENDED").await;

    service.settle().await;
    let not_tried = service.paid(&paying, 8000).await;

    assert_eq!(service.status_of(settled).await, "SETTLED");
    assert_eq!(
        reasons(&service).await,
        [
            (no_account, "NO_BANK_ACCOUNT".to_owned()),
            (ledger_refused, "LEDGER_REFUSED".to_owned()),
            (unconfirmed, "PAYOUT_UNCONFIRMED".to_owned()),
            (refused, "PAYOUT_REFUSED".to_owned()),
            (not_settled, "PAYOUT_NOT_SETTLED".to_owned()),
            (behind_the_switch, "MERCHANT_SWITCHED_OFF".to_owned()),
            (not_tried, "NOT_TRIED".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_payment_whose_payout_the_ledger_refuses_for_its_debit_is_listed_with_what_differs_and_nothing_is_sent()
 {
    let service = Payment::start().await;
    let mut held = Vec::new();
    for (account, error) in [
        ("700-7", "PAYMENT_DEBIT_NOT_IN_LEDGER"),
        ("800-8", "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT"),
        ("900-9", "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT"),
        ("110-1", "PAYMENT_DEBIT_OF_ANOTHER_FEE"),
    ] {
        let merchant = merchant_with(&service, ("jaybank", account)).await;
        service.jaypay.with(|ledger| {
            ledger
                .ledger_refusing_with
                .insert(merchant.clone(), error.to_owned())
        });
        held.push((service.paid(&merchant, 1000).await, error.to_owned()));
    }

    payment_service::settle_once(&service.payments, &service.gauges).await;
    payment_service::settle_once(&service.payments, &service.gauges).await;

    assert_eq!(reasons(&service).await, held);
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(payouts(&service, "UNCONFIRMED").await, Vec::<Value>::new());
    assert_eq!(service.jaypay.payout_records().len(), 8);
    let metrics = service.metrics().await;
    for (_, reason) in &held {
        assert_eq!(
            gauge(&metrics, "jaypay_settlement_unpaid_payments", reason).as_deref(),
            Some("1"),
            "{reason}"
        );
    }
    assert_eq!(
        gauge(
            &metrics,
            "jaypay_settlement_unpaid_payments",
            "LEDGER_REFUSED"
        )
        .as_deref(),
        Some("0")
    );

    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    payment_service::settle_once(&service.payments, &service.gauges).await;

    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn an_unpaid_payment_says_its_merchant_its_amount_how_long_it_waits_and_its_last_payout() {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let waiting = service.paid(&merchant, 1000).await;
    sqlx::query("UPDATE payment SET approved_at = now() - interval '2 hours'")
        .execute(service.database.pool())
        .await
        .unwrap();
    let approved_two_hours_ago = std::time::Instant::now();
    let silent = Waiting::for_the_answer_of_the_bank().await;

    service.settle().await;

    let listed = unpaid(&service).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["paymentId"], waiting);
    assert_eq!(listed[0]["franchiseId"], merchant.as_str());
    assert_eq!(listed[0]["amount"], 1000);
    assert_eq!(listed[0]["reason"], "NO_BANK_ACCOUNT");
    assert!(listed[0]["paidAt"].is_string());
    let waited_at_most = 7210 + approved_two_hours_ago.elapsed().as_secs() as i64;
    assert!((7190..waited_at_most).contains(&listed[0]["waitingSeconds"].as_i64().unwrap()));
    assert_eq!(listed[0]["payoutId"], Value::Null);
    assert_eq!(listed[0]["payoutStatus"], Value::Null);
    let with_a_payout = unpaid(&silent.service).await;
    assert_eq!(with_a_payout[0]["payoutId"], silent.payout);
    assert_eq!(with_a_payout[0]["payoutStatus"], "UNCONFIRMED");
}

#[tokio::test]
async fn a_payment_leaves_the_list_once_what_held_it_is_gone() {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let payment = service.paid(&merchant, 1000).await;
    service.settle().await;
    assert_eq!(
        reasons(&service).await,
        [(payment, "NO_BANK_ACCOUNT".to_owned())]
    );
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        );
        ledger.ledger_silent.insert(merchant.clone());
    });

    service.settle().await;
    assert_eq!(reasons(&service).await, [(payment, "NOT_TRIED".to_owned())]);
    service.jaypay.with(|ledger| ledger.ledger_silent.clear());
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn a_payout_the_ledger_refuses_for_held_money_is_tried_again_and_paid_once_the_hold_is_gone()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        );
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "MERCHANT_MONEY_HELD".to_owned());
    });
    let payment = service.paid(&merchant, 1000).await;

    service.settle().await;
    assert_eq!(reasons(&service).await, [(payment, "NOT_TRIED".to_owned())]);
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn a_payout_the_ledger_refuses_while_payouts_are_blocked_is_tried_again_and_paid_once_the_block_is_gone()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        );
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "PAYOUTS_BLOCKED".to_owned());
    });
    let payment = service.paid(&merchant, 1000).await;

    service.settle().await;
    assert_eq!(reasons(&service).await, [(payment, "NOT_TRIED".to_owned())]);
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn the_gauges_count_the_unpaid_payments_of_each_reason_and_the_age_of_the_oldest() {
    let service = Payment::start().await;
    let before = service.metrics().await;
    assert_eq!(
        gauge(
            &before,
            "jaypay_settlement_unpaid_payments",
            "NO_BANK_ACCOUNT"
        ),
        None
    );
    let merchant = service.merchant_whose_account_banking_lost().await;
    service.paid(&merchant, 1000).await;
    service.paid(&merchant, 2000).await;
    sqlx::query(
        "UPDATE payment SET approved_at = now() - interval '2 hours' \
         WHERE payment_id = (SELECT min(payment_id) FROM payment)",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    let approved_two_hours_ago = std::time::Instant::now();

    payment_service::settle_once(&service.payments, &service.gauges).await;

    let metrics = service.metrics().await;
    assert_eq!(
        gauge(
            &metrics,
            "jaypay_settlement_unpaid_payments",
            "NO_BANK_ACCOUNT"
        )
        .as_deref(),
        Some("2")
    );
    let oldest: i64 = gauge(
        &metrics,
        "jaypay_settlement_oldest_unpaid_payment_age_seconds",
        "NO_BANK_ACCOUNT",
    )
    .unwrap()
    .parse()
    .unwrap();
    let waited_at_most = 7210 + approved_two_hours_ago.elapsed().as_secs() as i64;
    assert!((7190..waited_at_most).contains(&oldest), "{oldest}");
    for reason in [
        "MERCHANT_SWITCHED_OFF",
        "LEDGER_REFUSED",
        "PAYMENT_DEBIT_NOT_IN_LEDGER",
        "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
        "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
        "PAYMENT_DEBIT_OF_ANOTHER_FEE",
        "PAYOUT_UNCONFIRMED",
        "PAYOUT_REFUSED",
        "PAYOUT_NOT_SETTLED",
        "NOT_TRIED",
    ] {
        assert_eq!(
            gauge(&metrics, "jaypay_settlement_unpaid_payments", reason).as_deref(),
            Some("0"),
            "{reason}"
        );
        assert_eq!(
            gauge(
                &metrics,
                "jaypay_settlement_oldest_unpaid_payment_age_seconds",
                reason
            )
            .as_deref(),
            Some("0"),
            "{reason}"
        );
    }
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        )
    });
    payment_service::settle_once(&service.payments, &service.gauges).await;
    assert_eq!(
        gauge(
            &service.metrics().await,
            "jaypay_settlement_unpaid_payments",
            "NO_BANK_ACCOUNT"
        )
        .as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_payment_whose_merchant_account_is_not_valid_records_and_sends_nothing_and_waits_as_one_without_an_account()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    service
        .jaypay
        .with(|ledger| ledger.invalid_accounts.insert(merchant.clone()));
    let payment = service.paid(&merchant, 1000).await;
    let without_account = service.merchant_whose_account_banking_lost().await;
    let no_account = service.paid(&without_account, 2000).await;

    payment_service::settle_once(&service.payments, &service.gauges).await;

    assert_eq!(service.status_of(payment).await, "PAID");
    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        0
    );
    assert_eq!(
        reasons(&service).await,
        [
            (payment, "NO_BANK_ACCOUNT".to_owned()),
            (no_account, "NO_BANK_ACCOUNT".to_owned()),
        ]
    );
    let (status, listed) = service
        .get(&format!("/merchants/{merchant}/payments"))
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["payments"][0]["unpaidReason"], "NO_BANK_ACCOUNT");
    let metrics = service.metrics().await;
    assert_eq!(
        gauge(
            &metrics,
            "jaypay_settlement_unpaid_payments",
            "NO_BANK_ACCOUNT"
        )
        .as_deref(),
        Some("2")
    );
    assert!(!metrics.contains("BANK_ACCOUNT_NOT_VALID"), "{metrics}");
    let holds: Vec<String> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment ORDER BY payment_id")
            .fetch_all(service.database.pool())
            .await
            .unwrap();
    assert_eq!(holds, ["NO_BANK_ACCOUNT", "NO_BANK_ACCOUNT"]);

    service
        .jaypay
        .with(|ledger| ledger.invalid_accounts.clear());
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(
        reasons(&service).await,
        [(no_account, "NO_BANK_ACCOUNT".to_owned())]
    );
}

#[tokio::test]
async fn the_hold_0_22_0_names_for_an_account_that_is_not_valid_is_moved_and_still_read_when_it_writes_it_again()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let payment = service.paid(&merchant, 1000).await;
    let pool = service.database.pool();
    let written_by_0_22_0 =
        "UPDATE payment SET settlement_hold = 'BANK_ACCOUNT_NOT_VALID', settlement_held_at = now()";
    sqlx::query(written_by_0_22_0).execute(pool).await.unwrap();
    let moved = include_str!("../migrations/0063_no_hold_for_an_account_that_is_not_valid.sql");
    sqlx::raw_sql(moved).execute(pool).await.unwrap();
    let hold: String = sqlx::query_scalar("SELECT settlement_hold FROM payment")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(hold, "NO_BANK_ACCOUNT");

    sqlx::query(written_by_0_22_0).execute(pool).await.unwrap();
    assert_eq!(
        reasons(&service).await,
        [(payment, "NO_BANK_ACCOUNT".to_owned())]
    );
    let (status, listed) = service
        .get(&format!("/merchants/{merchant}/payments"))
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["payments"][0]["unpaidReason"], "NO_BANK_ACCOUNT");

    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    let left: Option<String> = sqlx::query_scalar("SELECT settlement_hold FROM payment")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(left, None);
}

#[tokio::test]
async fn the_payouts_of_a_status_are_listed_newest_first_with_the_payment_they_cover() {
    let service = Payment::start().await;
    let silent = merchant_with(&service, ACCOUNT).await;
    silence(&service, ACCOUNT);
    let first = service.paid(&silent, 3000).await;
    let second = service.paid(&silent, 3100).await;
    let refusing = merchant_with(&service, OTHER).await;
    refuse(&service, OTHER);
    let refused = service.paid(&refusing, 4000).await;
    let paying = merchant_with(&service, ("jaybank", "500-5")).await;
    let settled = service.paid(&paying, 6000).await;
    service.settle().await;

    let unconfirmed = payouts(&service, "UNCONFIRMED").await;

    assert_eq!(
        unconfirmed
            .iter()
            .map(|payout| payout["paymentId"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [second, first]
    );
    let payout = &unconfirmed[1];
    assert_eq!(payout["payoutId"], payout_id_of(&service, first).await);
    assert_eq!(payout["requestId"], format!("settlement-{first}"));
    assert_eq!(payout["attempt"], 1);
    assert_eq!(payout["merchantId"], silent.as_str());
    assert_eq!(payout["amount"], 3000);
    assert_eq!(payout["bankName"], ACCOUNT.0);
    assert_eq!(payout["bankAccountNumber"], ACCOUNT.1);
    assert_eq!(payout["payoutStatus"], "UNCONFIRMED");
    assert_eq!(payout["paymentStatus"], "PAID");
    assert_eq!(payout["lastAttempt"], true);
    assert!(payout["requestedAt"].is_string());
    assert_eq!(payout["answeredAt"], Value::Null);
    assert!(payout["waitingSeconds"].as_i64().unwrap() >= 0);
    let refused_payouts = payouts(&service, "REFUSED").await;
    assert_eq!(refused_payouts.len(), 1);
    assert_eq!(refused_payouts[0]["paymentId"], refused);
    assert!(refused_payouts[0]["answeredAt"].is_string());
    let paid = payouts(&service, "PAID").await;
    assert_eq!(paid.len(), 1);
    assert_eq!(paid[0]["paymentId"], settled);
    assert_eq!(paid[0]["paymentStatus"], "SETTLED");
}

#[tokio::test]
async fn a_refused_payout_that_a_later_attempt_replaced_says_that_it_is_not_the_last() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, OTHER).await;
    refuse(&service, OTHER);
    let payment = service.paid(&merchant, 4000).await;
    service.settle().await;
    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        )
    });
    service.settle().await;

    let refused = payouts(&service, "REFUSED").await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["lastAttempt"], false);
    assert_eq!(refused[0]["paymentStatus"], "SETTLED");
}

#[tokio::test]
async fn the_list_of_payouts_takes_one_of_the_payout_statuses() {
    let service = Payment::start().await;

    for path in [
        "/settlement/payouts",
        "/settlement/payouts?status=",
        "/settlement/payouts?status=paid",
        "/settlement/payouts?status=SETTLED",
    ] {
        let (status, body) = service.get(path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(error(&body), "PAYOUT_STATUS_UNKNOWN", "{path}");
    }
    assert_eq!(payouts(&service, "PAID").await, Vec::<Value>::new());
}

#[tokio::test]
async fn asking_the_bank_again_asks_about_the_same_request_id_without_sending_it_and_settles_the_payment_it_paid()
 {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    answer_again(service);

    let (status, payout) = ask(service, waiting.payout).await;

    assert_eq!(status, StatusCode::OK, "{payout}");
    assert_eq!(payout["payoutId"], waiting.payout);
    assert_eq!(payout["payoutStatus"], "PAID");
    assert_eq!(payout["paymentStatus"], "SETTLED");
    let request_id = format!("settlement-{}", waiting.payment);
    assert_eq!(
        service.jaypay.asked_ids(),
        std::slice::from_ref(&request_id)
    );
    assert_eq!(service.jaypay.inquired(), [request_id]);
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(
        service.jaypay.confirmed_payouts(),
        [waiting.payment.to_string()]
    );
    assert_eq!(reasons(service).await, []);
    assert_eq!(
        actions(service).await,
        [(
            format!(
                "{} {} ASK_BANK_AGAIN UNCONFIRMED CONFIRMED_WITH_THE_OTHER_SIDE",
                waiting.payment, waiting.payout
            ),
            "The bank said by phone that it answers again".to_owned(),
            Some("TICKET-266".to_owned()),
            STAFF.to_owned(),
        )]
    );
}

#[tokio::test]
async fn asking_a_bank_that_stays_silent_keeps_the_payout_unconfirmed_and_the_action() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;

    let (status, payout) = ask(service, waiting.payout).await;

    assert_eq!(status, StatusCode::OK, "{payout}");
    assert_eq!(payout["payoutStatus"], "UNCONFIRMED");
    assert_eq!(payout["paymentStatus"], "PAID");
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(actions(service).await.len(), 1);
    assert_eq!(
        reasons(service).await,
        [(waiting.payment, "PAYOUT_UNCONFIRMED".to_owned())]
    );
}

#[tokio::test]
async fn asking_again_about_a_payout_the_bank_refuses_keeps_the_payment_paid_and_listed() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger
            .refusal_codes
            .insert(ACCOUNT.1.to_owned(), "LIMIT_EXCEEDED".to_owned());
    });
    service
        .jaypay
        .transfer_becomes(&format!("settlement-{}", waiting.payment), "FAILED");

    let (status, payout) = ask(service, waiting.payout).await;

    assert_eq!(status, StatusCode::OK, "{payout}");
    assert_eq!(payout["payoutStatus"], "REFUSED");
    assert_eq!(payout["refusalCode"], "LIMIT_EXCEEDED");
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(payout["paymentStatus"], "PAID");
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(
        reasons(service).await,
        [(waiting.payment, "PAYOUT_REFUSED".to_owned())]
    );
}

#[tokio::test]
async fn nobody_asks_again_without_a_reason_a_known_code_and_a_name() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    answer_again(service);
    let id = waiting.payout.to_string();

    let no_reason = ask_as(
        service,
        &id,
        Some(STAFF),
        json!({"reasonCode": "OTHER", "reason": "  "}),
    )
    .await;
    let unknown_code = ask_as(
        service,
        &id,
        Some(STAFF),
        json!({"reasonCode": "BECAUSE", "reason": "The bank answers again"}),
    )
    .await;
    let nobody = ask_as(
        service,
        &id,
        None,
        json!({"reasonCode": "OTHER", "reason": "The bank answers again"}),
    )
    .await;

    assert_eq!(no_reason.0, StatusCode::BAD_REQUEST);
    assert_eq!(error(&no_reason.1), "REVIEW_REASON_REQUIRED");
    assert_eq!(unknown_code.0, StatusCode::BAD_REQUEST);
    assert_eq!(error(&unknown_code.1), "REVIEW_REASON_CODE_UNKNOWN");
    assert_eq!(nobody.0, StatusCode::FORBIDDEN);
    assert_eq!(error(&nobody.1), "STAFF_NOT_NAMED");
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(actions(service).await, []);
    assert_eq!(service.status_of(waiting.payment).await, "PAID");
}

#[tokio::test]
async fn only_the_unconfirmed_last_payout_of_a_paid_payment_is_asked_again() {
    let service = Payment::start().await;
    let refusing = merchant_with(&service, OTHER).await;
    refuse(&service, OTHER);
    let refused = service.paid(&refusing, 4000).await;
    let paying = merchant_with(&service, ACCOUNT).await;
    let settled = service.paid(&paying, 6000).await;
    service.settle().await;
    let asked_before = service.jaypay.asked_ids().len();

    for payout in [
        payout_id_of(&service, refused).await.to_string(),
        payout_id_of(&service, settled).await.to_string(),
        "999999".to_owned(),
        "not-a-number".to_owned(),
    ] {
        let (status, body) = ask_as(
            &service,
            &payout,
            Some(STAFF),
            json!({"reasonCode": "OTHER", "reason": "Looked at it"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{payout}");
        assert_eq!(error(&body), "PAYOUT_NOT_WAITING", "{payout}");
    }

    assert_eq!(service.jaypay.asked_ids().len(), asked_before);
    assert_eq!(actions(&service).await, []);
}

#[tokio::test]
async fn the_bank_is_asked_while_the_payouts_are_stopped_or_the_ledger_is_off_or_unread_because_an_ask_sends_nothing()
 {
    for (status, reconciliation, stopped_by_staff) in [
        (503, "{}", false),
        (200, BALANCED_NO_LONGER, false),
        (200, support::jaypay::BALANCED, true),
    ] {
        let waiting = Waiting::for_the_answer_of_the_bank().await;
        let service = &waiting.service;
        answer_again(service);
        if stopped_by_staff {
            let (stopped, body) = service
                .send(
                    service
                        .client()
                        .post(format!("{}/settlement/payout-stop", service.service))
                        .header("x-jaypay-staff", "manager-kim")
                        .json(&service.naming_the_stop(
                            json!({"reasonCode": "OTHER", "reason": "The payouts are looked at"}),
                        )),
                )
                .await;
            assert_eq!(stopped, StatusCode::OK, "{body}");
        }
        service
            .jaypay
            .reconciliation_answers(status, reconciliation);

        let (asked, payout) = ask(service, waiting.payout).await;

        assert_eq!(asked, StatusCode::OK, "{reconciliation} {payout}");
        assert_eq!(payout["paymentStatus"], "SETTLED", "{reconciliation}");
        assert_eq!(service.jaypay.asked_ids().len(), 1, "{reconciliation}");
        assert_eq!(service.jaypay.landed(), 1, "{reconciliation}");
    }
}

#[tokio::test]
async fn nothing_is_asked_while_the_merchant_is_switched_off() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    answer_again(service);
    let merchant: i64 = sqlx::query_scalar("SELECT franchise_id FROM payment")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    switch(service, &merchant.to_string(), "SUSPENDED").await;

    let switched_off = ask(service, waiting.payout).await;

    assert_eq!(switched_off.0, StatusCode::CONFLICT);
    assert_eq!(error(&switched_off.1), "PAYOUT_NOT_WAITING");
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(actions(service).await, []);
    assert_eq!(service.status_of(waiting.payment).await, "PAID");

    switch(service, &merchant.to_string(), "ACTIVE").await;
    let (status, payout) = ask(service, waiting.payout).await;
    assert_eq!(status, StatusCode::OK, "{payout}");
    assert_eq!(payout["paymentStatus"], "SETTLED");
    assert_eq!(service.jaypay.landed(), 1);
}

#[tokio::test]
async fn a_run_and_an_ask_at_once_pay_the_merchant_once() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    answer_again(service);

    let (asked, run) = tokio::join!(ask(service, waiting.payout), service.settle());

    let _: () = run;
    assert!(
        matches!(asked.0, StatusCode::OK | StatusCode::CONFLICT),
        "{asked:?}"
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(waiting.payment).await, "SETTLED");
    assert_eq!(
        service.jaypay.confirmed_payouts(),
        [waiting.payment.to_string()]
    );
}

#[tokio::test]
async fn the_row_of_an_ask_is_neither_changed_nor_deleted() {
    let waiting = Waiting::for_the_answer_of_the_bank().await;
    let service = &waiting.service;
    ask(service, waiting.payout).await;

    for statement in [
        "UPDATE review_action SET reason = 'another'",
        "DELETE FROM review_action",
    ] {
        let refused = sqlx::query(statement)
            .execute(service.database.pool())
            .await;
        assert!(refused.is_err(), "{statement}");
    }
    assert_eq!(actions(service).await.len(), 1);
}

#[tokio::test]
async fn the_lists_read_the_indexes_of_the_waiting_rows() {
    let service = Payment::start().await;
    sqlx::query(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at, approved_at, settled_at) \
         SELECT 'settled-' || number, 7, 8, 1000, 300, 30, 970, 'SETTLED', now(), now(), now() \
         FROM generate_series(1, 5000) AS number",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at, answered_at) \
         SELECT 'settlement-' || payment_id, 8, 970, 'jaybank', '100-1', 'PAID', now(), now() FROM payment",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    sqlx::query("ANALYZE")
        .execute(service.database.pool())
        .await
        .unwrap();

    for (query, index) in [
        (
            "SELECT payment_id FROM payment WHERE payment_status = 'PAID'",
            "payment_paid",
        ),
        (
            "SELECT payout_id FROM payout WHERE payout_status = 'UNCONFIRMED' ORDER BY payout_id DESC LIMIT 200",
            "payout_status_and_id",
        ),
    ] {
        let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("EXPLAIN {query}")))
            .fetch_all(service.database.pool())
            .await
            .unwrap();
        let plan = plan.join("\n");
        assert!(plan.contains(index), "{plan}");
        assert!(!plan.contains("Seq Scan"), "{plan}");
    }
}
