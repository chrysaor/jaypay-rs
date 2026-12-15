mod support;

use std::{sync::Arc, time::Duration};

use money_service::domain::{Account, Entry, Line};
use reqwest::StatusCode;
use sqlx::PgPool;
use support::{Money, Postgres, concurrently, new_member, new_request_id, payment_body};
use tokio::time::{Instant, sleep};

const PAYERS: usize = 8;
const PAYMENTS_OF_A_PAYER: usize = 5;
const COPIES: usize = 10;
const LOGGED_WITHIN: Duration = Duration::from_secs(20);
const CHANGE_OF_THE_ROW: &str = "INSERT INTO account_balance";

async fn row_and_lines(pool: &PgPool, merchant: &str) -> (Option<i64>, i64) {
    let booked = sqlx::query_scalar(
        "SELECT booked FROM account_balance \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_optional(pool)
    .await
    .unwrap();
    let lines = sqlx::query_scalar(
        "SELECT coalesce(-sum(amount), 0)::bigint FROM ledger_line \
         WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(merchant)
    .fetch_one(pool)
    .await
    .unwrap();
    (booked, lines)
}

async fn asked(money: &Money, request_id: &str, payer: &str, merchant: &str, price: i64) -> i64 {
    let (status, body) = money
        .post_json(
            "/money/decrease",
            &payment_body(request_id, payer, merchant, price, "10"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["moneyChangingResultStatus"].as_i64().unwrap()
}

async fn nothing_differs(money: &Money) {
    let reconciliation = money.reconciliation().await;
    assert_eq!(
        reconciliation["mismatchedAccountBalanceCount"], 0,
        "{reconciliation}"
    );
}

async fn statements_after_the_change_of_the_row(postgres: &Postgres) -> Vec<String> {
    let until = Instant::now() + LOGGED_WITHIN;
    loop {
        let statements = postgres.statements().await;
        let changes: Vec<usize> = statements
            .iter()
            .enumerate()
            .filter(|(_, (_, statement))| statement.starts_with(CHANGE_OF_THE_ROW))
            .map(|(at, _)| at)
            .collect();
        assert!(changes.len() <= 1, "{statements:?}");
        if let Some(&at) = changes.first() {
            let backend = &statements[at].0;
            let after: Vec<String> = statements[at + 1..]
                .iter()
                .filter(|(other, _)| other == backend)
                .map(|(_, statement)| statement.clone())
                .collect();
            if let Some(end) = after.iter().position(|statement| statement == "COMMIT") {
                return after[..=end].to_vec();
            }
        }
        assert!(
            Instant::now() < until,
            "The log does not hold the change of the row and its commit: {statements:?}"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_payment_changes_the_row_of_its_merchant_as_its_last_statement_before_the_commit() {
    let money = Money::start_on(Postgres::start_logging_every_statement().await).await;
    let payer = money.member_with_balance(5000).await;
    let merchant = new_member();

    money
        .pay(&new_request_id(), &payer, &merchant, 3000, "90")
        .await;

    assert_eq!(
        statements_after_the_change_of_the_row(&money.postgres).await,
        ["COMMIT"]
    );
    assert_eq!(
        row_and_lines(money.database.pool(), &merchant).await,
        (Some(2910), 2910)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_payments_to_one_merchant_leave_its_row_equal_to_its_lines() {
    let money = Arc::new(Money::start().await);
    let merchant = Arc::new(new_member());
    let mut payers = Vec::new();
    for _ in 0..PAYERS {
        payers.push(Arc::new(money.member_with_balance(3000).await));
    }
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let results = concurrently(PAYERS * PAYMENTS_OF_A_PAYER, || {
        let (money, merchant) = (money.clone(), merchant.clone());
        let payer = payers[next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) % PAYERS].clone();
        async move { asked(&money, &new_request_id(), &payer, &merchant, 1000).await }
    })
    .await;

    let paid = i64::try_from(results.iter().filter(|status| **status == 1).count()).unwrap();
    assert_eq!(paid, i64::try_from(PAYERS).unwrap() * 3);
    assert_eq!(
        row_and_lines(money.database.pool(), &merchant).await,
        (Some(paid * 990), paid * 990)
    );
    for payer in &payers {
        assert_eq!(money.balance_of(payer).await, 0);
    }
    nothing_differs(&money).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_payment_change_the_row_of_the_merchant_once() {
    let money = Arc::new(Money::start().await);
    let payer = Arc::new(money.member_with_balance(5000).await);
    let merchant = Arc::new(new_member());
    let request_id = Arc::new(new_request_id());

    let results = concurrently(COPIES, || {
        let (money, payer, merchant, request_id) = (
            money.clone(),
            payer.clone(),
            merchant.clone(),
            request_id.clone(),
        );
        async move { asked(&money, &request_id, &payer, &merchant, 1000).await }
    })
    .await;

    assert_eq!(results, [1; COPIES]);
    assert_eq!(asked(&money, &request_id, &payer, &merchant, 1000).await, 1);
    assert_eq!(
        row_and_lines(money.database.pool(), &merchant).await,
        (Some(990), 990)
    );
    assert_eq!(money.balance_of(&payer).await, 4000);
    nothing_differs(&money).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_over_the_balance_of_the_wallet_leaves_the_row_of_the_merchant_alone() {
    let money = Arc::new(Money::start().await);
    let payer = Arc::new(money.member_with_balance(1500).await);
    let merchant = Arc::new(new_member());

    let results = concurrently(COPIES, || {
        let (money, payer, merchant) = (money.clone(), payer.clone(), merchant.clone());
        async move { asked(&money, &new_request_id(), &payer, &merchant, 1000).await }
    })
    .await;

    assert_eq!(results.iter().filter(|status| **status == 1).count(), 1);
    assert_eq!(
        results.iter().filter(|status| **status == 2).count(),
        COPIES - 1
    );
    assert_eq!(
        row_and_lines(money.database.pool(), &merchant).await,
        (Some(990), 990)
    );
    assert_eq!(money.balance_of(&payer).await, 500);
    let refused = new_member();
    assert_eq!(
        asked(&money, &new_request_id(), &payer, &refused, 1000).await,
        2
    );
    assert_eq!(
        row_and_lines(money.database.pool(), &refused).await,
        (None, 0)
    );
    nothing_differs(&money).await;
}

#[test]
fn an_entry_changes_its_rows_in_the_order_of_their_accounts() {
    let line = |account, amount| Line { account, amount };
    let entry = Entry::found(
        "entry-of-two-merchants",
        vec![
            line(Account::wallet("7"), 300),
            line(Account::merchant_payables("merchant-b"), -100),
            line(Account::merchant_payables("merchant-a"), -200),
        ],
    )
    .unwrap();

    assert_eq!(
        entry.changes_of_the_balance_rows(),
        [
            (Account::merchant_payables("merchant-a"), 200),
            (Account::merchant_payables("merchant-b"), 100),
        ]
    );
}
