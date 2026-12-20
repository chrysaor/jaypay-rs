mod support;

use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::time::{Duration, Instant};
use support::{Money, Postgres, concurrently, new_member, new_request_id, payment_body};
use tokio::task::JoinHandle;

const LOCK_WAIT: Duration = Duration::from_secs(30);
const SEEN_WITHIN: Duration = Duration::from_secs(10);
const STAFF: &str = "operator-kim";
const CALLER: &str = "payment-service";
const LOCK_NOT_GIVEN: &str = "55P03";
const ROUNDS: usize = 5;
const PAIRS_A_ROUND: usize = 4;
const WALLET_ROW: &str = "SELECT 1 FROM wallet WHERE membership_id = $1::bigint FOR UPDATE";
const BALANCE_ROW: &str = "SELECT 1 FROM account_balance \
     WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1 AND currency = 'KRW' FOR UPDATE";
const BALANCE_ROW_NOW: &str = "SELECT 1 FROM account_balance \
     WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1 AND currency = 'KRW' FOR UPDATE NOWAIT";

async fn waiting_money() -> Money {
    Money::start_waiting_for_locks_on(Postgres::start().await, LOCK_WAIT).await
}

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

async fn paid_to(money: &Money, merchant: &str, price: i64) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(price).await;
    money.pay(&debit, &payer, merchant, price, "300").await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant: merchant.to_owned(),
    }
}

fn two_merchants() -> (String, String) {
    loop {
        let (one, other) = (new_member(), new_member());
        if one < other {
            return (one, other);
        }
        if other < one {
            return (other, one);
        }
    }
}

struct Holder {
    connection: PgConnection,
    pid: i32,
}

impl Holder {
    async fn of(money: &Money, sql: &'static str, bound: &str) -> Self {
        let mut connection = PgConnection::connect(&money.postgres.owner_url)
            .await
            .unwrap();
        sqlx::query("BEGIN").execute(&mut connection).await.unwrap();
        let rows = sqlx::query(sql)
            .bind(bound)
            .fetch_all(&mut connection)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "{sql} for {bound}");
        let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        Self { connection, pid }
    }

    async fn release(mut self) {
        sqlx::query("COMMIT")
            .execute(&mut self.connection)
            .await
            .unwrap();
    }
}

async fn waiting(money: &Money) -> Vec<(i32, Vec<i32>)> {
    sqlx::query_as(
        "SELECT pid, pg_blocking_pids(pid) FROM pg_stat_activity \
         WHERE cardinality(pg_blocking_pids(pid)) > 0 ORDER BY pid",
    )
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn until_waiting(money: &Money, count: usize, on: i32) -> Vec<(i32, Vec<i32>)> {
    let deadline = Instant::now() + SEEN_WITHIN;
    loop {
        let waiting = waiting(money).await;
        if waiting.len() >= count && waiting.iter().any(|(_, blockers)| blockers.contains(&on)) {
            return waiting;
        }
        assert!(
            Instant::now() < deadline,
            "{count} transactions, one behind {on}, were not seen waiting: {waiting:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn free_now(money: &Money, merchant: &str) -> bool {
    let mut connection = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut connection).await.unwrap();
    let taken = sqlx::query(BALANCE_ROW_NOW)
        .bind(merchant)
        .fetch_all(&mut connection)
        .await;
    sqlx::query("ROLLBACK")
        .execute(&mut connection)
        .await
        .unwrap();
    match taken {
        Ok(rows) => {
            assert_eq!(rows.len(), 1, "the balance row of {merchant}");
            true
        }
        Err(sqlx::Error::Database(refused))
            if refused.code().as_deref() == Some(LOCK_NOT_GIVEN) =>
        {
            false
        }
        Err(failed) => panic!("{failed}"),
    }
}

async fn creating_waits(money: &Money, merchant: &str) -> bool {
    let mut connection = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut connection).await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '300ms'")
        .execute(&mut connection)
        .await
        .unwrap();
    let created = sqlx::query(
        "INSERT INTO account_balance (account_type, account_owner, booked) \
         VALUES ('MERCHANT_PAYABLES', $1, 0) ON CONFLICT DO NOTHING",
    )
    .bind(merchant)
    .execute(&mut connection)
    .await;
    sqlx::query("ROLLBACK")
        .execute(&mut connection)
        .await
        .unwrap();
    match created {
        Ok(_) => false,
        Err(sqlx::Error::Database(refused))
            if refused.code().as_deref() == Some(LOCK_NOT_GIVEN) =>
        {
            true
        }
        Err(failed) => panic!("{failed}"),
    }
}

fn sent(request: RequestBuilder) -> JoinHandle<(StatusCode, Value)> {
    tokio::spawn(async move {
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    })
}

fn json_post(money: &Money, path: &str, body: &Value) -> RequestBuilder {
    money
        .client()
        .post(format!("{}{path}", money.service))
        .header("content-type", "application/json")
        .body(body.to_string())
}

fn refund_of(money: &Money, paid: &Paid, refund_id: usize) -> RequestBuilder {
    json_post(
        money,
        "/ledger/refunds",
        &json!({
            "paymentId": paid.payment_id,
            "refundId": refund_id.to_string(),
            "debitRequestId": paid.debit,
            "payerId": paid.payer,
            "merchantId": paid.merchant,
            "amount": 10000,
            "fee": 300,
        }),
    )
}

fn payment_of(money: &Money, payer: &str, merchant: &str) -> RequestBuilder {
    let payment_id = new_member();
    money
        .client()
        .post(format!("{}/money/decrease", money.service))
        .header("content-type", "application/json")
        .body(payment_body(
            &format!("payment-{payment_id}-decrease"),
            payer,
            merchant,
            10000,
            "300",
        ))
}

fn adjustment_of(money: &Money, from: &str, to: &str, amount: i64) -> RequestBuilder {
    json_post(
        money,
        "/ledger/adjustment-requests",
        &json!({
            "requestId": uuid::Uuid::now_v7().to_string(),
            "lines": [
                {"accountType": "MERCHANT_PAYABLES", "accountOwner": from, "amount": amount},
                {"accountType": "MERCHANT_PAYABLES", "accountOwner": to, "amount": -amount},
            ],
            "incident": "INC-680",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "A payment was credited to the wrong merchant",
            "reference": "ticket 680",
        }),
    )
    .header("x-jaypay-staff", STAFF)
}

async fn wallet_hold_over(money: &Money, payer: &str, merchants: [&str; 2]) -> String {
    let key = new_request_id();
    let (status, hold) = money
        .send(
            json_post(
                money,
                "/ledger/holds",
                &json!({
                    "holdKey": key,
                    "accountType": "WALLET",
                    "accountOwner": payer,
                    "amount": 1000,
                    "expiresInSeconds": 600,
                    "counterLines": [
                        {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchants[0], "amount": 500},
                        {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchants[1], "amount": 500},
                    ],
                }),
            )
            .header("x-jaypay-service", CALLER),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    key
}

fn capture_of(money: &Money, key: &str) -> RequestBuilder {
    money
        .client()
        .post(format!("{}/ledger/holds/{key}/capture", money.service))
        .header("x-jaypay-service", CALLER)
}

async fn rows_of(money: &Money, merchant: &str) -> Vec<(i64, i64)> {
    sqlx::query_as(
        "SELECT booked, reserved FROM account_balance \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn nothing_differs(money: &Money) {
    let found = money.reconciliation().await;
    for count in [
        "difference",
        "unbalancedEntries",
        "mismatchedWalletCount",
        "mismatchedAccountBalanceCount",
        "mismatchedReservedCount",
    ] {
        assert_eq!(found[count], 0, "{count} of {found}");
    }
}

#[tokio::test]
async fn a_refund_of_a_payment_waits_for_the_wallet_of_the_payer_before_it_takes_the_balance_row_of_the_merchant()
 {
    let money = waiting_money().await;
    let paid = paid_to(&money, &new_member(), 10000).await;
    let wallet = Holder::of(&money, WALLET_ROW, &paid.payer).await;

    let refund = sent(refund_of(&money, &paid, 1));
    until_waiting(&money, 1, wallet.pid).await;
    let row_free = free_now(&money, &paid.merchant).await;
    wallet.release().await;
    let (status, body) = refund.await.unwrap();

    assert!(
        row_free,
        "the refund held the balance row of the merchant while it waited for the wallet"
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(money.balance_of(&paid.payer).await, 10000);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn an_adjustment_takes_the_balance_rows_of_its_merchants_in_their_order_before_it_checks_the_holds()
 {
    let money = waiting_money().await;
    let (first, second) = two_merchants();
    paid_to(&money, &first, 10000).await;
    paid_to(&money, &second, 10000).await;
    let first_row = Holder::of(&money, BALANCE_ROW, &first).await;

    let adjustment = sent(adjustment_of(&money, &second, &first, 1000));
    until_waiting(&money, 1, first_row.pid).await;
    let second_free = free_now(&money, &second).await;
    first_row.release().await;
    let (status, body) = adjustment.await.unwrap();

    assert!(
        second_free,
        "the adjustment held the row of {second} while it waited for the row of {first}"
    );
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(rows_of(&money, &first).await, vec![(10700, 0)]);
    assert_eq!(rows_of(&money, &second).await, vec![(8700, 0)]);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn an_adjustment_creates_a_missing_balance_row_before_it_takes_the_rows_after_it() {
    let money = waiting_money().await;
    let (first, second) = two_merchants();
    paid_to(&money, &second, 10000).await;
    let second_row = Holder::of(&money, BALANCE_ROW, &second).await;

    let adjustment = sent(adjustment_of(&money, &second, &first, 1000));
    until_waiting(&money, 1, second_row.pid).await;
    let first_claimed = creating_waits(&money, &first).await;
    second_row.release().await;
    let (status, body) = adjustment.await.unwrap();

    assert!(
        first_claimed,
        "the row of {first} could be created while the adjustment waited for the row of {second}"
    );
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(rows_of(&money, &first).await, vec![(1000, 0)]);
    nothing_differs(&money).await;
}

async fn an_adjustment_and_a_capture_over_the_same_two_merchants_both_recorded(
    first_has_a_row: bool,
) {
    let money = waiting_money().await;
    let (first, second) = two_merchants();
    if first_has_a_row {
        paid_to(&money, &first, 10000).await;
    }
    paid_to(&money, &second, 10000).await;
    let payer = money.member_with_balance(1000).await;
    let key = wallet_hold_over(&money, &payer, [&first, &second]).await;
    let second_row = Holder::of(&money, BALANCE_ROW, &second).await;

    let adjustment = sent(adjustment_of(&money, &second, &first, 1000));
    until_waiting(&money, 1, second_row.pid).await;
    let capture = sent(capture_of(&money, &key));
    until_waiting(&money, 2, second_row.pid).await;
    second_row.release().await;
    let (adjusted, adjustment_body) = adjustment.await.unwrap();
    let (captured, capture_body) = capture.await.unwrap();

    assert_eq!(adjusted, StatusCode::CREATED, "{adjustment_body}");
    assert_eq!(captured, StatusCode::OK, "{capture_body}");
    let before = if first_has_a_row { 9700 } else { 0 };
    assert_eq!(rows_of(&money, &first).await, vec![(before + 1500, 0)]);
    assert_eq!(rows_of(&money, &second).await, vec![(9700 - 500, 0)]);
    assert_eq!(money.balance_of(&payer).await, 0);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn an_adjustment_and_a_capture_over_the_same_two_merchants_do_not_wait_for_each_other() {
    an_adjustment_and_a_capture_over_the_same_two_merchants_both_recorded(true).await;
}

#[tokio::test]
async fn an_adjustment_and_a_capture_that_creates_the_first_row_do_not_wait_for_each_other() {
    an_adjustment_and_a_capture_over_the_same_two_merchants_both_recorded(false).await;
}

#[tokio::test]
async fn an_adjustment_refused_for_held_money_leaves_no_row_it_created() {
    let money = waiting_money().await;
    let (first, second) = two_merchants();
    paid_to(&money, &second, 10000).await;
    let (status, hold) = money
        .send(
            json_post(
                &money,
                "/ledger/holds",
                &json!({
                    "holdKey": new_request_id(),
                    "accountType": "MERCHANT_PAYABLES",
                    "accountOwner": second,
                    "amount": 5000,
                    "expiresInSeconds": 600,
                }),
            )
            .header("x-jaypay-service", CALLER),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{hold}");

    let (refused, body) = sent(adjustment_of(&money, &second, &first, 4701))
        .await
        .unwrap();

    assert_eq!(refused, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(rows_of(&money, &first).await, vec![]);
    assert_eq!(rows_of(&money, &second).await, vec![(9700, 5000)]);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn a_refund_of_a_payment_refused_for_held_money_changes_neither_the_wallet_nor_the_ledger() {
    let money = waiting_money().await;
    let paid = paid_to(&money, &new_member(), 10000).await;
    let (status, hold) = money
        .send(
            json_post(
                &money,
                "/ledger/holds",
                &json!({
                    "holdKey": new_request_id(),
                    "accountType": "MERCHANT_PAYABLES",
                    "accountOwner": paid.merchant,
                    "amount": 5000,
                    "expiresInSeconds": 600,
                }),
            )
            .header("x-jaypay-service", CALLER),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{hold}");
    let wallet =
        "SELECT balance, recorded_balance, reserved FROM wallet WHERE membership_id = $1::bigint";
    let wallet_of = || async {
        sqlx::query_as::<_, (i64, i64, i64)>(wallet)
            .bind(&paid.payer)
            .fetch_one(money.database.pool())
            .await
            .unwrap()
    };
    let entries = "SELECT count(*) FROM ledger_entry WHERE $1 = $1";
    let (wallet_before, entries_before) = (wallet_of().await, money.count(entries, "").await);

    let (refused, body) = sent(refund_of(&money, &paid, 1)).await.unwrap();

    assert_eq!(refused, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "MERCHANT_MONEY_HELD");
    assert_eq!(wallet_of().await, wallet_before);
    assert_eq!(money.count(entries, "").await, entries_before);
    assert_eq!(rows_of(&money, &paid.merchant).await, vec![(9700, 5000)]);
    nothing_differs(&money).await;
}

#[tokio::test]
async fn payments_and_refunds_of_one_payer_and_one_merchant_at_once_on_two_instances_all_succeed() {
    let one = waiting_money().await;
    let other = Money::start_waiting_for_locks_on(one.postgres.clone(), LOCK_WAIT).await;
    for round in 0..ROUNDS {
        let merchant = new_member();
        let payer = one
            .member_with_balance(10000 * 2 * PAIRS_A_ROUND as i64)
            .await;
        let mut earlier = Vec::new();
        for _ in 0..PAIRS_A_ROUND {
            let payment_id = new_member();
            let debit = format!("payment-{payment_id}-decrease");
            one.pay(&debit, &payer, &merchant, 10000, "300").await;
            earlier.push(Paid {
                payment_id,
                debit,
                payer: payer.clone(),
                merchant: merchant.clone(),
            });
        }
        let mut requests = Vec::new();
        for (at, paid) in earlier.iter().enumerate() {
            let (on, next) = if at % 2 == 0 {
                (&one, &other)
            } else {
                (&other, &one)
            };
            requests.push(refund_of(on, paid, 1));
            requests.push(payment_of(next, &payer, &merchant));
        }
        let requests = std::sync::Mutex::new(requests);
        let answers = concurrently(PAIRS_A_ROUND * 2, || {
            let request = requests.lock().unwrap().pop().unwrap();
            async move {
                let response = request.send().await.unwrap();
                (response.status(), response.text().await.unwrap())
            }
        })
        .await;

        assert!(
            answers.iter().all(|(status, _)| *status == StatusCode::OK),
            "round {round}: {answers:?}"
        );
        assert_eq!(one.balance_of(&payer).await, 10000 * PAIRS_A_ROUND as i64);
    }
    nothing_differs(&one).await;
}
