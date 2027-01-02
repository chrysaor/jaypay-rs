mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jaypay_common::metrics::Metrics;
use money_service::{
    adapter::metrics::LedgerGauges,
    domain::{Clearing, Reconciliation, WalletMismatch},
};
use reqwest::StatusCode;
use support::{Money, new_request_id};
use tokio::time::{Instant, sleep};

const LEDGER_SERIES: [&str; 10] = [
    "# TYPE jaypay_ledger_mismatched_account_balances gauge",
    "# TYPE jaypay_ledger_difference gauge",
    "# TYPE jaypay_ledger_unbalanced_entries gauge",
    "# TYPE jaypay_ledger_mismatched_wallets gauge",
    "# TYPE jaypay_ledger_reconciled_timestamp_seconds gauge",
    "# TYPE jaypay_ledger_paid_ahead_of_bank gauge",
    "# TYPE jaypay_ledger_bank_claims_difference gauge",
    "jaypay_ledger_clearing_oldest_item_age_seconds{account=\"DIRECT_TOP_UP_CLEARING\"}",
    "jaypay_ledger_clearing_oldest_item_age_seconds{account=\"BANK_TRANSFER_CLEARING\"}",
    "jaypay_ledger_clearing_oldest_item_age_seconds{account=\"RECHARGE_SUSPENSE\"}",
];

const NOTHING_OPEN: Clearing = Clearing {
    balance: 0,
    items: 0,
    oldest_item_age_seconds: None,
};

fn reconciliation(
    difference: i64,
    unbalanced_entries: i64,
    mismatched_wallets: Vec<WalletMismatch>,
    direct_top_ups: Clearing,
    bank_transfers: Clearing,
) -> Reconciliation {
    Reconciliation {
        bank: 100_000,
        wallets: 90_000,
        merchant_payables: 9_000,
        merchant_receivables: 0,
        merchant_write_off_expense: 0,
        fee_revenue: 1_000,
        direct_top_up_clearing: direct_top_ups,
        bank_transfer_clearing: bank_transfers,
        recharge_suspense: NOTHING_OPEN,
        paid_ahead_of_bank: 3_000,
        adjustments: 0,
        bank_claims: 2_000,
        bank_claims_difference: 1_000,
        wallet_balances: 90_000 - difference,
        difference,
        unbalanced_entries,
        mismatched_wallet_count: i64::try_from(mismatched_wallets.len()).unwrap(),
        mismatched_wallets,
        mismatched_account_balance_count: 0,
        mismatched_account_balances: Vec::new(),
        mismatched_reserved_count: 0,
        mismatched_reserved: Vec::new(),
    }
}

fn mismatch() -> WalletMismatch {
    WalletMismatch {
        membership_id: "7".to_owned(),
        currency: "KRW".to_owned(),
        wallet_balance: 4500,
        ledger_balance: 4000,
    }
}

fn value(text: &str, series: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{series} ")))
        .map(|value| value.parse().unwrap())
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

#[test]
fn a_balance_row_that_differs_from_its_lines_is_counted() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);

    gauges.reconciled(
        reconciliation(0, 0, Vec::new(), NOTHING_OPEN, NOTHING_OPEN)
            .with_account_balances(2, Vec::new()),
        SystemTime::now(),
    );

    assert_eq!(
        value(
            &metrics.encode(),
            "jaypay_ledger_mismatched_account_balances"
        ),
        Some(2.0)
    );
}

#[test]
fn a_wallet_changed_past_the_ledger_shows_as_the_difference_and_a_mismatched_wallet() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);

    gauges.reconciled(
        reconciliation(-500, 0, vec![mismatch()], NOTHING_OPEN, NOTHING_OPEN),
        SystemTime::now(),
    );

    let text = metrics.encode();
    assert_eq!(value(&text, "jaypay_ledger_difference"), Some(-500.0));
    assert_eq!(value(&text, "jaypay_ledger_mismatched_wallets"), Some(1.0));
    assert_eq!(value(&text, "jaypay_ledger_unbalanced_entries"), Some(0.0));
    assert_eq!(
        value(&text, "jaypay_ledger_paid_ahead_of_bank"),
        Some(3_000.0)
    );
    assert_eq!(
        value(&text, "jaypay_ledger_bank_claims_difference"),
        Some(1_000.0)
    );
}

#[test]
fn an_entry_that_does_not_balance_shows_in_its_gauge() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);

    gauges.reconciled(
        reconciliation(0, 2, vec![], NOTHING_OPEN, NOTHING_OPEN),
        SystemTime::now(),
    );

    let text = metrics.encode();
    assert_eq!(value(&text, "jaypay_ledger_unbalanced_entries"), Some(2.0));
    assert_eq!(value(&text, "jaypay_ledger_difference"), Some(0.0));
    assert_eq!(value(&text, "jaypay_ledger_mismatched_wallets"), Some(0.0));
}

#[test]
fn each_clearing_account_reports_the_age_of_its_oldest_item_and_0_when_none_is_open() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);
    let open = Clearing {
        balance: 2910,
        items: 1,
        oldest_item_age_seconds: Some(7200),
    };

    gauges.reconciled(
        reconciliation(0, 0, vec![], NOTHING_OPEN, open),
        SystemTime::now(),
    );

    let text = metrics.encode();
    assert_eq!(
        value(
            &text,
            r#"jaypay_ledger_clearing_oldest_item_age_seconds{account="DIRECT_TOP_UP_CLEARING"}"#
        ),
        Some(0.0)
    );
    assert_eq!(
        value(
            &text,
            r#"jaypay_ledger_clearing_oldest_item_age_seconds{account="BANK_TRANSFER_CLEARING"}"#
        ),
        Some(7200.0)
    );
}

#[test]
fn the_gauges_follow_the_newest_reconciliation() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);
    let open = Clearing {
        balance: 10,
        items: 1,
        oldest_item_age_seconds: Some(60),
    };

    gauges.reconciled(
        reconciliation(-500, 1, vec![mismatch()], NOTHING_OPEN, open),
        SystemTime::now(),
    );
    gauges.reconciled(
        reconciliation(0, 0, vec![], NOTHING_OPEN, NOTHING_OPEN),
        SystemTime::now(),
    );

    let text = metrics.encode();
    assert_eq!(value(&text, "jaypay_ledger_difference"), Some(0.0));
    assert_eq!(value(&text, "jaypay_ledger_unbalanced_entries"), Some(0.0));
    assert_eq!(value(&text, "jaypay_ledger_mismatched_wallets"), Some(0.0));
    assert_eq!(
        value(
            &text,
            r#"jaypay_ledger_clearing_oldest_item_age_seconds{account="BANK_TRANSFER_CLEARING"}"#
        ),
        Some(0.0)
    );
}

#[test]
fn each_run_moves_the_time_of_the_last_reconciliation() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);
    let before = now();

    gauges.reconciled(
        reconciliation(0, 0, vec![], NOTHING_OPEN, NOTHING_OPEN),
        SystemTime::now(),
    );

    let reconciled_at = value(
        &metrics.encode(),
        "jaypay_ledger_reconciled_timestamp_seconds",
    )
    .unwrap();
    assert!(
        reconciled_at >= before - 0.001 && reconciled_at <= now(),
        "{reconciled_at}"
    );
}

#[test]
fn no_gauge_exists_until_a_reconciliation_succeeds() {
    let metrics = Metrics::default();
    let gauges = LedgerGauges::new(&metrics);

    assert!(!metrics.encode().contains("jaypay_ledger"));

    gauges.reconciled(
        reconciliation(0, 0, vec![], NOTHING_OPEN, NOTHING_OPEN),
        SystemTime::now(),
    );
    assert!(
        metrics
            .encode()
            .contains("# TYPE jaypay_ledger_reconciled_timestamp_seconds gauge")
    );
}

#[tokio::test]
async fn reconciles_the_ledger_on_its_own_and_serves_the_gauges_that_the_alerts_read() {
    let service = Money::start().await;
    let scrape = || async {
        service
            .client()
            .get(format!("{}/metrics", service.management))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut text = scrape().await;
    while !LEDGER_SERIES.iter().all(|series| text.contains(series)) && Instant::now() < deadline {
        sleep(Duration::from_millis(100)).await;
        text = scrape().await;
    }

    for series in LEDGER_SERIES {
        assert!(text.contains(series), "{series}\n{text}");
    }
}

#[tokio::test]
async fn a_failed_reconciliation_keeps_the_time_and_the_numbers_of_the_last_success() {
    let service = Money::start().await;
    let scrape = || async {
        service
            .client()
            .get(format!("{}/metrics", service.management))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    };
    service
        .applied("/money/increase", &new_request_id(), "7", 1000)
        .await;
    service
        .execute("UPDATE wallet SET balance = balance + 500 WHERE membership_id = 7")
        .await;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut text = scrape().await;
    while value(&text, "jaypay_ledger_difference") != Some(-500.0) && Instant::now() < deadline {
        sleep(Duration::from_millis(100)).await;
        text = scrape().await;
    }
    assert_eq!(
        value(&text, "jaypay_ledger_difference"),
        Some(-500.0),
        "{text}"
    );

    service
        .execute("ALTER TABLE ledger_line RENAME TO ledger_line_away")
        .await;
    let (status, _) = service.get("/ledger/reconciliation?freshness=strict").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let last_success = async || -> Option<f64> {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM date_trunc('milliseconds', ended_at))::float8 \
             FROM ledger_reconciliation_run \
             WHERE outcome = 'COMPLETED' AND EXISTS \
               (SELECT 1 FROM ledger_reconciliation_run WHERE outcome = 'FAILED') \
             ORDER BY read_at DESC, run_id DESC LIMIT 1",
        )
        .fetch_optional(service.owner.pool())
        .await
        .unwrap()
    };
    let shown = async || {
        value(
            &scrape().await,
            "jaypay_ledger_reconciled_timestamp_seconds",
        )
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut reconciled_at = last_success().await;
    while (reconciled_at.is_none() || shown().await != reconciled_at) && Instant::now() < deadline {
        sleep(Duration::from_millis(20)).await;
        reconciled_at = last_success().await;
    }
    assert!(reconciled_at.is_some());
    sleep(Duration::from_millis(1000)).await;
    let text = scrape().await;

    assert_eq!(
        value(&text, "jaypay_ledger_reconciled_timestamp_seconds"),
        reconciled_at
    );
    assert_eq!(value(&text, "jaypay_ledger_difference"), Some(-500.0));
}

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let service = Money::start().await;
    let health = |path: &'static str| {
        let request = service
            .client()
            .get(format!("{}{path}", service.management));
        async { service.send(request).await }
    };

    for path in ["/health", "/health/live", "/health/ready"] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    service.postgres.container.stop().await.unwrap();

    let (status, body) = health("/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
}
