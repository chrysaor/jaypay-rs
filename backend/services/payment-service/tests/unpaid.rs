mod support;

use reqwest::StatusCode;
use serde_json::Value;
use support::{Payment, error};

const OLDEST_AGE: &str = "jaypay_settlement_oldest_unpaid_payment_age_seconds";
const MOST_OVERDUE: &str = "jaypay_settlement_most_overdue_payout_seconds";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const OTHER: (&str, &str) = ("otherbank", "200-2");

async fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.merchant_with_account(account.0, account.1).await
}

fn silence(service: &Payment, account: (&str, &str)) {
    service
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.1.to_owned()));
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

fn gauge(metrics: &str, name: &str, reason: &str) -> Option<String> {
    let series = format!("{name}{{reason=\"{reason}\"}} ");
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(&series))
        .map(str::to_owned)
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
            (no_account, "NOT_TRIED".to_owned()),
            (ledger_refused, "LEDGER_REFUSED".to_owned()),
            (unconfirmed, "PAYOUT_UNCONFIRMED".to_owned()),
            (refused, "NOT_TRIED".to_owned()),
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

    service.settle_once().await;
    service.settle_once().await;

    assert_eq!(reasons(&service).await, held);
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(payouts(&service, "UNCONFIRMED").await, Vec::<Value>::new());
    let asked = service.jaypay.payout_records().len();
    service.run_the_batches().await;
    assert_eq!(service.jaypay.payout_records().len(), asked + held.len());
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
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
    service.settle_once().await;

    assert_eq!(reasons(&service).await, []);
}

#[tokio::test]
async fn an_unpaid_payment_says_its_merchant_its_amount_and_how_long_it_waits_and_names_no_payout()
{
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let waiting = service.paid(&merchant, 1000).await;
    sqlx::query("UPDATE payment SET approved_at = now() - interval '2 hours'")
        .execute(service.database.pool())
        .await
        .unwrap();
    let approved_two_hours_ago = std::time::Instant::now();

    service.settle().await;

    let listed = unpaid(&service).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["paymentId"], waiting);
    assert_eq!(listed[0]["franchiseId"], merchant.as_str());
    assert_eq!(listed[0]["amount"], 1000);
    assert_eq!(listed[0]["reason"], "NOT_TRIED");
    assert!(listed[0]["paidAt"].is_string());
    let waited_at_most = 7210 + approved_two_hours_ago.elapsed().as_secs() as i64;
    assert!((7190..waited_at_most).contains(&listed[0]["waitingSeconds"].as_i64().unwrap()));
    assert_eq!(listed[0].get("payoutId"), None);
    assert_eq!(listed[0].get("payoutStatus"), None);
}

#[tokio::test]
async fn a_payment_leaves_the_list_once_what_held_it_is_gone() {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let payment = service.paid(&merchant, 1000).await;
    service.settle().await;
    assert_eq!(reasons(&service).await, [(payment, "NOT_TRIED".to_owned())]);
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
        gauge(&before, "jaypay_settlement_unpaid_payments", "NOT_TRIED"),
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

    service.settle_once().await;

    let metrics = service.metrics().await;
    assert_eq!(
        gauge(&metrics, "jaypay_settlement_unpaid_payments", "NOT_TRIED").as_deref(),
        Some("2")
    );
    let oldest: i64 = gauge(
        &metrics,
        "jaypay_settlement_oldest_unpaid_payment_age_seconds",
        "NOT_TRIED",
    )
    .unwrap()
    .parse()
    .unwrap();
    let waited_at_most = 7210 + approved_two_hours_ago.elapsed().as_secs() as i64;
    assert!((7190..waited_at_most).contains(&oldest), "{oldest}");
    assert_eq!(
        gauge(&metrics, MOST_OVERDUE, "NOT_TRIED"),
        Some("0".to_owned()),
        "a payout is due on the payout day of its payment"
    );
    for reason in [
        "MERCHANT_SWITCHED_OFF",
        "LEDGER_REFUSED",
        "PAYMENT_DEBIT_NOT_IN_LEDGER",
        "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
        "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT",
        "PAYMENT_DEBIT_OF_ANOTHER_FEE",
        "PAYOUT_UNCONFIRMED",
        "PAYOUT_REFUSED",
        "PAYOUT_NOT_SENT",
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
        assert_eq!(
            gauge(&metrics, MOST_OVERDUE, reason).as_deref(),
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
    service.settle_once().await;
    assert_eq!(
        gauge(
            &service.metrics().await,
            "jaypay_settlement_unpaid_payments",
            "NOT_TRIED"
        )
        .as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_payment_that_waits_for_its_payout_day_ages_without_being_past_due() {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let seconds = async |service: &Payment, name: &str| -> i64 {
        gauge(&service.metrics().await, name, "NOT_TRIED")
            .unwrap()
            .parse()
            .unwrap()
    };
    let paid = async |hours_ago: i64| {
        let payment = service.paid(&merchant, 1000).await;
        sqlx::query(
            "UPDATE payment SET approved_at = now() - $2 * interval '1 hour' WHERE payment_id = $1",
        )
        .bind(payment)
        .bind(hours_ago)
        .execute(service.database.pool())
        .await
        .unwrap();
    };

    paid(2).await;
    service.settle_once().await;
    assert!(seconds(&service, OLDEST_AGE).await >= 7200);
    assert_eq!(seconds(&service, MOST_OVERDUE).await, 0);

    paid(480).await;
    service.settle_once().await;
    let (age, overdue) = (
        seconds(&service, OLDEST_AGE).await,
        seconds(&service, MOST_OVERDUE).await,
    );
    assert!(overdue > 3600, "{overdue}");
    assert!(overdue < age, "{overdue} {age}");
}

#[tokio::test]
async fn a_payment_whose_merchant_has_no_payout_account_records_and_sends_nothing_and_waits_without_a_hold()
 {
    let service = Payment::start().await;
    let merchant = service.merchant_whose_account_banking_lost().await;
    let payment = service.paid(&merchant, 1000).await;
    let without_account = service.merchant_whose_account_banking_lost().await;
    let no_account = service.paid(&without_account, 2000).await;

    service.settle_once().await;

    assert_eq!(service.status_of(payment).await, "PAID");
    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
    assert_eq!(service.jaypay.sent(), Vec::<String>::new());
    assert_eq!(service.count("SELECT count(*) FROM payout_batch").await, 0);
    assert_eq!(
        reasons(&service).await,
        [
            (payment, "NOT_TRIED".to_owned()),
            (no_account, "NOT_TRIED".to_owned()),
        ]
    );
    let (status, listed) = service
        .get(&format!("/merchants/{merchant}/payments"))
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["payments"][0]["unpaidReason"], "NOT_TRIED");
    let metrics = service.metrics().await;
    assert_eq!(
        gauge(&metrics, "jaypay_settlement_unpaid_payments", "NOT_TRIED").as_deref(),
        Some("2")
    );
    assert!(!metrics.contains("BANK_ACCOUNT"), "{metrics}");
    let holds: Vec<Option<String>> =
        sqlx::query_scalar("SELECT settlement_hold FROM payment ORDER BY payment_id")
            .fetch_all(service.database.pool())
            .await
            .unwrap();
    assert_eq!(holds, [None, None]);

    service.jaypay.with(|ledger| {
        ledger.accounts.insert(
            merchant.clone(),
            (ACCOUNT.0.to_owned(), ACCOUNT.1.to_owned()),
        )
    });
    service.settle().await;

    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(
        reasons(&service).await,
        [(no_account, "NOT_TRIED".to_owned())]
    );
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
        "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, merchant_id, amount, \
         bank_name, bank_account_number, payout_status, requested_at, answered_at, closed_without_the_bank) \
         SELECT payment_id, uuidv7(), 'settlement-' || payment_id, payment_id, 1, 8, 970, 'jaybank', '100-1', \
         'PAID', now(), now(), false FROM payment",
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
            "SELECT payout_id FROM old_payout WHERE payout_status = 'REFUSED' ORDER BY payout_id DESC LIMIT 200",
            "old_payout_status_and_id",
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

async fn quoted_as_the_release_before_left_it(service: &Payment, payment: i64, prepared: &str) {
    sqlx::query(
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
         payout_fee = fee, payout_quote = 1, payout_posted_at = now(), \
         approved_at = now() - interval '20 days' WHERE payment_id = $1",
    )
    .bind(payment)
    .execute(service.database.pool())
    .await
    .unwrap();
    if !prepared.is_empty() {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO payout_preparation {prepared}"
        )))
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn a_payment_another_release_quoted_that_no_batch_takes_is_listed_with_its_own_reason_and_counted_past_due()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let quoted = service.paid(&merchant, 1000).await;
    quoted_as_the_release_before_left_it(&service, quoted, "").await;
    let prepared = service.paid(&merchant, 2000).await;
    quoted_as_the_release_before_left_it(&service, prepared, "(payment_id) VALUES ($1)").await;
    let claimed = service.paid(&merchant, 3000).await;
    quoted_as_the_release_before_left_it(
        &service,
        claimed,
        "(payment_id, batch_source, claimed_at, account_id, control_incarnation, obligation_revision) \
         VALUES ($1, 'QUOTE', now(), 1, gen_random_uuid(), 1)",
    )
    .await;
    let of_the_batches = service.paid(&merchant, 4000).await;
    refuse(&service, ACCOUNT);

    service.settle().await;

    assert_eq!(service.jaypay.sent(), ["100-1:4000 FAILED"]);
    assert_eq!(
        reasons(&service).await,
        [
            (quoted, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
            (prepared, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
            (claimed, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
            (of_the_batches, "NOT_TRIED".to_owned()),
        ]
    );
    let metrics = service.metrics().await;
    assert_eq!(
        gauge(
            &metrics,
            "jaypay_settlement_unpaid_payments",
            "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES"
        )
        .as_deref(),
        Some("3")
    );
    let overdue: i64 = gauge(&metrics, MOST_OVERDUE, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES")
        .unwrap()
        .parse()
        .unwrap();
    assert!(overdue > 3600, "{overdue}");

    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.clear());
    service.settle().await;

    assert_eq!(
        service.jaypay.sent(),
        ["100-1:4000 FAILED", "100-1:4000 SUCCEEDED"]
    );
    assert_eq!(
        reasons(&service).await,
        [
            (quoted, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
            (prepared, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
            (claimed, "PAYOUT_QUOTED_OUTSIDE_THE_BATCHES".to_owned()),
        ]
    );
}
