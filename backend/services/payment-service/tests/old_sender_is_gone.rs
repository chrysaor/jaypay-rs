mod support;

use std::{fs, path::Path};

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{Payment, payment, request_id};
use uuid::Uuid;

const MANAGER: &str = "manager-kim";
const SECOND: &str = "manager-lee";
const TABLES_OF_THE_OLD_SENDER: [&str; 4] = [
    "payout",
    "payout_payment",
    "old_payout_handover",
    "old_payout",
];
const TABLES_THAT_GO_IN_0_25_0: [&str; 5] = [
    "payout",
    "payout_payment",
    "payout_stop",
    "refund_line_authority",
    "old_payout_handover",
];
const ROUTES_OF_THE_OLD_SENDER: [&str; 11] = [
    "/payment/finish-settlement",
    "/payment/old-payouts/closure",
    "/payment/old-payouts/forecast",
    "/payment/old-payouts/preview",
    "/payment/old-payouts/1/handover",
    "/settlement/payouts/1/acknowledge",
    "/settlement/payouts/1/acknowledge-closed-but-paid",
    "/settlement/payouts/1/ask-again",
    "/settlement/payouts/1/close-as-not-paid",
    "/settlement/payouts/1/close-as-paid",
    "/settlement/payouts/1/new-attempt",
];

async fn rows_of(service: &Payment, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

async fn rows_of_the_old_sender(service: &Payment) -> Vec<(&'static str, i64)> {
    let mut rows = Vec::new();
    for table in TABLES_OF_THE_OLD_SENDER {
        rows.push((table, rows_of(service, table).await));
    }
    rows
}

const NOTHING: [(&str, i64); 4] = [
    ("payout", 0),
    ("payout_payment", 0),
    ("old_payout_handover", 0),
    ("old_payout", 0),
];

async fn pays(service: &Payment, merchant: &str) -> i64 {
    let payer = service.jaypay.member_with_balance(100_000);
    let answer = service
        .pay(&payment(&request_id(), &payer, merchant, "10000"))
        .await;
    assert_eq!(answer["paymentStatus"], "PAID", "{answer}");
    answer["paymentId"].as_i64().unwrap()
}

async fn refunds(service: &Payment, payment_id: i64, amount: i64) -> Value {
    let (status, refund) = service
        .send(
            service
                .client()
                .post(format!("{}/payments/{payment_id}/refunds", service.service))
                .header("x-jaypay-staff", "operator-1")
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&json!({"amount": amount, "reason": "DUPLICATE", "memo": "paid twice"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    refund
}

#[tokio::test]
async fn the_routes_of_the_old_sender_answer_404() {
    let service = Payment::start().await;
    let body = json!({
        "reasonCode": "OTHER", "reason": "The bank confirmed it", "reference": "BANK-1073",
    });

    for path in ROUTES_OF_THE_OLD_SENDER {
        for method in [Method::GET, Method::POST] {
            let (status, answer) = service
                .send(
                    service
                        .client()
                        .request(method.clone(), format!("{}{path}", service.service))
                        .header("x-jaypay-staff", MANAGER)
                        .json(&body),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {answer}");
        }
    }
    assert_eq!(rows_of_the_old_sender(&service).await, NOTHING);
}

#[tokio::test]
async fn nothing_writes_the_tables_of_the_old_sender() {
    let service = Payment::start().await;
    let paying = service.merchant_with_account("KB", "100-1").await;
    let refused = service.merchant_with_account("KB", "200-2").await;
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert("200-2".to_owned()));
    let settled = pays(&service, &paying).await;
    let refunded_before = pays(&service, &paying).await;
    let not_paid = pays(&service, &refused).await;
    refunds(&service, refunded_before, 1000).await;

    service.settle().await;
    let after = refunds(&service, settled, 1000).await;
    service.settle().await;

    assert_eq!(after["afterPayout"], true, "{after}");
    assert_eq!(service.status_of(settled).await, "SETTLED");
    assert_eq!(service.status_of(refunded_before).await, "SETTLED");
    assert_eq!(service.status_of(not_paid).await, "PAID");
    assert_eq!(
        service.jaypay.sent().len(),
        3,
        "{:?}",
        service.jaypay.sent()
    );
    assert_eq!(rows_of_the_old_sender(&service).await, NOTHING);
}

fn sources(folder: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push((
                path.display().to_string(),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

#[test]
fn no_statement_of_the_service_writes_a_table_of_the_old_sender() {
    let mut read = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut read,
    );
    assert!(read.len() > 40, "{}", read.len());

    let mut writes = Vec::new();
    for (file, source) in &read {
        let words: Vec<&str> = source
            .split(|letter: char| !(letter.is_alphanumeric() || letter == '_'))
            .filter(|word| !word.is_empty())
            .collect();
        for at in 0..words.len() {
            let table = match words[at].to_uppercase().as_str() {
                "UPDATE" => words.get(at + 1),
                "INTO" | "FROM" if at > 0 => match words[at - 1].to_uppercase().as_str() {
                    "INSERT" | "DELETE" => words.get(at + 1),
                    _ => None,
                },
                _ => None,
            };
            if let Some(table) = table.filter(|table| TABLES_OF_THE_OLD_SENDER.contains(table)) {
                writes.push(format!("{file}: {} {table}", words[at]));
            }
        }
    }
    assert_eq!(writes, Vec::<String>::new());
}

#[test]
fn no_statement_of_the_service_reads_a_table_that_goes_in_0_25_0() {
    let mut read = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut read,
    );
    assert!(read.len() > 40, "{}", read.len());

    let mut reads = Vec::new();
    for (file, source) in &read {
        let words: Vec<&str> = source
            .split(|letter: char| !(letter.is_alphanumeric() || letter == '_'))
            .filter(|word| !word.is_empty())
            .collect();
        for at in 1..words.len() {
            let after_a_read = matches!(
                words[at - 1],
                "FROM" | "JOIN" | "UPDATE" | "INTO" | "USING" | "TABLE"
            );
            if after_a_read && TABLES_THAT_GO_IN_0_25_0.contains(&words[at]) {
                reads.push(format!("{file}: {} {}", words[at - 1], words[at]));
            }
        }
    }
    assert_eq!(reads, Vec::<String>::new());
}

#[tokio::test]
async fn a_close_of_a_payout_that_the_release_before_left_waiting_is_overtaken_and_closes_nothing()
{
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("KB", "100-1").await;
    let payment_id = service.paid(&merchant, 9700).await;
    let mut approvals = Vec::new();
    for (payout, action) in [(1_i64, "CLOSE_AS_PAID"), (2, "CLOSE_AS_NOT_PAID")] {
        sqlx::query(
            "INSERT INTO old_payout (payout_id, public_id, request_id, payment_id, attempt, merchant_id, \
                 amount, bank_name, bank_account_number, payout_status, requested_at, answered_at, \
                 closed_without_the_bank) \
             VALUES ($3, uuidv7(), 'settlement-' || $3, $1, $3, $2, 9700, 'KB', '100-1', 'REFUSED', now(), now(), false)",
        )
        .bind(payment_id)
        .bind(merchant.parse::<i64>().unwrap())
        .bind(payout)
        .execute(service.database.pool())
        .await
        .unwrap();
        let approval: i64 = sqlx::query_scalar(
            "INSERT INTO approval_request \
                 (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
             VALUES ($1, 'payment:payout:' || $4, 9700, 'SECOND_PERSON', 'AMOUNT', $2, 'OTHER', \
                     'The bank confirmed it', 'BANK-37', jsonb_build_object('merchantId', $3, 'payoutId', $4), \
                     'WAITING') RETURNING approval_id",
        )
        .bind(action)
        .bind(MANAGER)
        .bind(&merchant)
        .bind(payout)
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO approval_decision (approval_id, decision, staff, reason_code, reason) \
             VALUES ($1, 'REQUESTED', $2, 'OTHER', 'The bank confirmed it')",
        )
        .bind(approval)
        .bind(MANAGER)
        .execute(service.database.pool())
        .await
        .unwrap();
        approvals.push(approval);
    }
    let decide = async |approval: i64| {
        service
            .send(
                service
                    .client()
                    .post(format!(
                        "{}/settlement/approvals/{approval}/approve",
                        service.service
                    ))
                    .header("x-jaypay-staff", SECOND)
                    .json(&json!({"reasonCode": "OTHER", "reason": "Checked the statement"})),
            )
            .await
    };
    let statuses = async || -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT status, outcome FROM approval_request ORDER BY approval_id")
            .fetch_all(service.database.pool())
            .await
            .unwrap()
    };

    let (approved_before_a_sweep, answer) = decide(approvals[0]).await;
    assert_eq!(approved_before_a_sweep, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], "OVERTAKEN", "{answer}");
    assert_eq!(answer["outcome"], "NOT_IN_REVIEW", "{answer}");

    service.approvals.sweep().await.unwrap();

    assert_eq!(
        statuses().await,
        [
            ("OVERTAKEN".to_owned(), Some("NOT_IN_REVIEW".to_owned())),
            (
                "OVERTAKEN".to_owned(),
                Some("SUBJECT_LEFT_REVIEW".to_owned())
            ),
        ]
    );
    let (approved_after_the_sweep, answer) = decide(approvals[1]).await;
    assert_eq!(approved_after_the_sweep, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        sqlx::query_as::<_, (String, Option<time::OffsetDateTime>)>(
            "SELECT payout_status, acknowledged_at FROM old_payout ORDER BY payout_id"
        )
        .fetch_all(service.database.pool())
        .await
        .unwrap(),
        [("REFUSED".to_owned(), None), ("REFUSED".to_owned(), None)]
    );
    assert_eq!(service.status_of(payment_id).await, "PAID");
    assert!(service.jaypay.sent().is_empty());
    assert_eq!(rows_of(&service, "payout").await, 0);
}

#[tokio::test]
async fn a_new_database_beside_services_that_take_no_batch_takes_payments_and_pays_nothing_out() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("KB", "100-1").await;
    service
        .jaypay
        .with(|ledger| ledger.batches_switched_off = true);

    let paid = pays(&service, &merchant).await;
    service.the_next_payout_day_begins().await;
    let mut runs = Vec::new();
    for _ in 0..3 {
        runs.push(format!("{:?}", service.run_the_batches().await));
    }
    let later = pays(&service, &merchant).await;

    assert_eq!(runs, ["AccountsUnanswered"; 3]);
    assert_eq!(service.status_of(paid).await, "PAID");
    assert_eq!(service.status_of(later).await, "PAID");
    assert!(service.jaypay.sent().is_empty());
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.batches_prepared.is_empty())
    );
    assert_eq!(service.batches().await, Vec::<String>::new());
    assert_eq!(rows_of_the_old_sender(&service).await, NOTHING);

    service
        .jaypay
        .with(|ledger| ledger.batches_switched_off = false);
    service.settle().await;

    assert_eq!(service.status_of(paid).await, "SETTLED");
    assert_eq!(service.status_of(later).await, "SETTLED");
    assert_eq!(service.jaypay.sent(), ["100-1:19500 SUCCEEDED"]);
}
