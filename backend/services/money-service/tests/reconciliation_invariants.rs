mod support;

use std::{sync::Arc, time::Duration};

use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    Reconciliations,
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::{PgReconciliations, reconciliation_pool},
    },
    application::{Freshness, MISMATCHES_SHOWN, OnDemand, ReconciliationTiming},
    domain::{ControlResult, Finding, Invariant},
};
use reqwest::StatusCode;
use support::{ASKED_AT_ONCE, Money, Postgres, WarningsOnFailure, new_request_id};

fn in_a_while() -> std::time::Instant {
    std::time::Instant::now() + Duration::from_secs(15)
}

const BALANCED_IN_WON: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('opening', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('opening', 'BANK', '', 1000, 'KRW'), ('opening', 'FEE_REVENUE', '', -1000, 'KRW')";

struct Books {
    _warnings: WarningsOnFailure,
    _postgres: Postgres,
    database: Database,
    metrics: Metrics,
}

impl Books {
    async fn holding(sql: &'static str) -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        sqlx::raw_sql(sql)
            .execute(postgres.owner().await.pool())
            .await
            .unwrap();
        Self {
            _warnings: warnings,
            _postgres: postgres,
            database,
            metrics: Metrics::default(),
        }
    }

    async fn also(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self._postgres.owner().await.pool())
            .await
            .unwrap();
    }

    fn showing(&self, shown: i64) -> Arc<Reconciliations> {
        Arc::new(Reconciliations::new(
            PgReconciliations::new(
                self.database.pool().clone(),
                reconciliation_pool(&self.database, 2),
                "reader",
                LedgerGauges::new(&self.metrics),
                ReconciliationMetrics::new(&self.metrics),
                crate::support::business_zone(),
            )
            .showing(shown),
            ReconciliationTiming {
                every: Duration::from_secs(60 * 60),
                scheduled_budget: Duration::from_secs(5),
                on_demand_budget: Duration::from_secs(5),
                abandoned_after: Duration::from_millis(200),
                asked: ASKED_AT_ONCE,
            },
        ))
    }

    async fn read(&self) -> OnDemand {
        self.showing(MISMATCHES_SHOWN)
            .read_now(Freshness::Strict, in_a_while())
            .await
            .unwrap()
    }
}

fn found<'a>(read: &'a OnDemand, invariant: Invariant, currency: &str) -> Option<&'a Finding> {
    read.findings
        .iter()
        .find(|finding| finding.invariant == invariant && finding.currency == currency)
}

fn counted(read: &OnDemand, invariant: Invariant, currency: &str) -> i64 {
    found(read, invariant, currency).map_or(0, |finding| finding.counted)
}

fn invariants(read: &OnDemand) -> Vec<(Invariant, &str)> {
    read.findings
        .iter()
        .map(|finding| (finding.invariant, finding.currency.as_str()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_whose_entries_balance_in_each_currency_passes() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('dollars', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
               ('dollars', 'BANK', '', 30, 'USD'), ('dollars', 'FEE_REVENUE', '', -30, 'USD')",
        )
        .await;

    let read = books.read().await;

    assert_eq!(read.result, ControlResult::Pass, "{:?}", read.findings);
    assert_eq!(read.findings, Vec::<Finding>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cross_check_and_the_raw_sum_of_the_journal_are_each_found() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also(
            "INSERT INTO wallet (balance, membership_id, aggregate_identifier) VALUES (500, 7, 'wallet-7')",
        )
        .await;

    let crossed = books.read().await;

    assert_eq!(crossed.result, ControlResult::Mismatch);
    assert_eq!(crossed.reconciliation.difference, -500);
    assert_eq!(
        found(&crossed, Invariant::DifferenceNotZero, "").and_then(|finding| finding.amount),
        Some(-500)
    );
    assert_eq!(found(&crossed, Invariant::JournalNotZero, "KRW"), None);

    books
        .also(
            "DELETE FROM wallet; \
             INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('one-sided', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
               ('one-sided', 'BANK', '', 700, 'KRW')",
        )
        .await;

    let raw = books.read().await;

    assert_eq!(raw.result, ControlResult::Mismatch);
    let journal = found(&raw, Invariant::JournalNotZero, "KRW").unwrap();
    assert_eq!((journal.counted, journal.amount), (1, Some(700)));
    let unbalanced = found(&raw, Invariant::UnbalancedEntry, "KRW").unwrap();
    assert_eq!(unbalanced.counted, 1);
    assert_eq!(unbalanced.sample, vec!["one-sided".to_owned()]);
    assert_eq!(raw.reconciliation.unbalanced_entries, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_currencies_do_not_cancel_each_other() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('crossed', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
               ('crossed', 'BANK', '', 100, 'KRW'), ('crossed', 'BANK', '', -100, 'USD')",
        )
        .await;

    let read = books.read().await;

    assert_eq!(read.reconciliation.difference, 0);
    assert_eq!(read.result, ControlResult::Mismatch);
    assert_eq!(
        invariants(&read),
        vec![
            (Invariant::JournalNotZero, "KRW"),
            (Invariant::JournalNotZero, "USD"),
            (Invariant::UnbalancedEntry, "KRW"),
            (Invariant::UnbalancedEntry, "USD"),
        ]
    );
    assert_eq!(
        found(&read, Invariant::JournalNotZero, "KRW").and_then(|finding| finding.amount),
        Some(100)
    );
    assert_eq!(
        found(&read, Invariant::JournalNotZero, "USD").and_then(|finding| finding.amount),
        Some(-100)
    );
    assert_eq!(read.reconciliation.unbalanced_entries, 2);
    let kept = books
        .showing(MISMATCHES_SHOWN)
        .kept_run(read.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.result, Some(ControlResult::Mismatch));
    assert_eq!(kept.findings, read.findings);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_of_an_account_type_nobody_knows_is_found_and_the_run_completes() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('odd', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
               ('odd', 'MYSTERY', '', 40, 'KRW'), ('odd', 'MYSTERY', '', 2, 'KRW'), ('odd', 'RIDDLE', '9', -42, 'KRW')",
        )
        .await;

    let read = books.read().await;

    assert_eq!(read.result, ControlResult::Mismatch);
    let unknown = found(&read, Invariant::UnknownAccountType, "KRW").unwrap();
    assert_eq!(unknown.counted, 3);
    assert_eq!(
        unknown.sample,
        vec!["MYSTERY".to_owned(), "RIDDLE".to_owned()]
    );
    assert_eq!(found(&read, Invariant::JournalNotZero, "KRW"), None);
    assert_eq!(found(&read, Invariant::UnbalancedEntry, "KRW"), None);
    let reader = books.showing(MISMATCHES_SHOWN);
    reader.recount().await.unwrap();
    let text = books.metrics.encode();
    assert!(
        text.contains(
            "jaypay_ledger_reconciliation_findings{invariant=\"UNKNOWN_ACCOUNT_TYPE\",currency=\"KRW\"} 3"
        ),
        "{text}"
    );
    let kept = reader.kept_run(read.run_id).await.unwrap().unwrap();
    assert_eq!(kept.lines_counted, Some(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_without_lines_is_found() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('hollow', now())")
        .await;

    let read = books.read().await;

    assert_eq!(read.result, ControlResult::Mismatch);
    assert_eq!(invariants(&read), vec![(Invariant::EmptyEntry, "")]);
    let empty = found(&read, Invariant::EmptyEntry, "").unwrap();
    assert_eq!(empty.counted, 1);
    assert_eq!(empty.sample, vec!["hollow".to_owned()]);
}

const SIX_KINDS_OF_MISMATCH: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES \
  ('hollow-1', now()), ('hollow-2', now()), ('lopsided-1', now()), ('lopsided-2', now()), ('lopsided-3', now()), \
  ('dollars-1', now()), ('dollars-2', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided-1', 'BANK', '', 1, 'KRW'), ('lopsided-2', 'BANK', '', 2, 'KRW'), ('lopsided-3', 'BANK', '', 3, 'KRW'), \
  ('dollars-1', 'BANK', '', 4, 'USD'), ('dollars-2', 'BANK', '', 5, 'USD'); \
INSERT INTO wallet (balance, membership_id, aggregate_identifier, reserved) VALUES \
  (10, 1, 'wallet-1', 0), (20, 2, 'wallet-2', 5), (30, 3, 'wallet-3', 0), (40, 4, 'wallet-4', 6); \
INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) VALUES \
  ('MERCHANT_PAYABLES', '11', 'KRW', 70, 0), ('MERCHANT_PAYABLES', '12', 'KRW', 80, 0)";

#[tokio::test(flavor = "multi_thread")]
async fn every_count_is_right_when_nothing_is_shown() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books.also(SIX_KINDS_OF_MISMATCH).await;

    let read = books
        .showing(0)
        .read_now(Freshness::Strict, in_a_while())
        .await
        .unwrap();

    assert_eq!(counted(&read, Invariant::UnbalancedEntry, "KRW"), 3);
    assert_eq!(counted(&read, Invariant::UnbalancedEntry, "USD"), 2);
    assert_eq!(counted(&read, Invariant::EmptyEntry, ""), 2);
    assert_eq!(counted(&read, Invariant::WalletDiffers, "KRW"), 4);
    assert_eq!(counted(&read, Invariant::ReservedDiffers, "KRW"), 2);
    assert_eq!(counted(&read, Invariant::AccountBalanceDiffers, "KRW"), 2);
    assert!(
        read.findings
            .iter()
            .all(|finding| finding.sample.is_empty()),
        "{:?}",
        read.findings
    );
    assert_eq!(read.reconciliation.unbalanced_entries, 5);
    assert_eq!(read.reconciliation.mismatched_wallet_count, 4);
    assert_eq!(read.reconciliation.mismatched_wallets, Vec::new());
    assert_eq!(read.reconciliation.mismatched_reserved_count, 2);
    assert_eq!(read.reconciliation.mismatched_reserved, Vec::new());
    assert_eq!(read.reconciliation.mismatched_account_balance_count, 2);
    assert_eq!(read.reconciliation.mismatched_account_balances, Vec::new());

    let shown = books
        .showing(1)
        .read_now(Freshness::Strict, in_a_while())
        .await
        .unwrap();

    assert_eq!(counted(&shown, Invariant::WalletDiffers, "KRW"), 4);
    assert_eq!(shown.reconciliation.mismatched_wallets.len(), 1);
    assert_eq!(
        found(&shown, Invariant::UnbalancedEntry, "KRW")
            .unwrap()
            .sample,
        vec!["lopsided-1".to_owned()]
    );
    assert_eq!(counted(&shown, Invariant::UnbalancedEntry, "USD"), 2);
    assert_eq!(
        found(&shown, Invariant::UnbalancedEntry, "USD")
            .unwrap()
            .sample,
        vec!["dollars-1".to_owned()]
    );
    assert_eq!(
        found(&shown, Invariant::EmptyEntry, "").unwrap().sample,
        vec!["hollow-1".to_owned()]
    );
}

const BALANCES_AND_HOLDS_IN_ANOTHER_CURRENCY: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('sale', now()), ('dollars', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('sale', 'BANK', '', 300, 'KRW'), ('sale', 'MERCHANT_PAYABLES', '9', -300, 'KRW'), \
  ('dollars', 'BANK', '', 25, 'USD'), ('dollars', 'WALLET', '7', -25, 'USD'); \
INSERT INTO wallet (balance, membership_id, aggregate_identifier, reserved, currency) VALUES \
  (0, 7, 'wallet-7', 40, 'KRW'); \
INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) VALUES \
  ('MERCHANT_PAYABLES', '9', 'KRW', 300, 50); \
INSERT INTO ledger_hold (hold_key, account_type, account_owner, currency, authorized, counter_lines, expires_at, opened_by) VALUES \
  ('hold-of-the-wallet', 'WALLET', '7', 'USD', 40, '[]', now() + interval '1 hour', 'test'), \
  ('hold-of-the-merchant', 'MERCHANT_PAYABLES', '9', 'USD', 50, '[]', now() + interval '1 hour', 'test')";

#[tokio::test(flavor = "multi_thread")]
async fn a_balance_or_a_hold_in_another_currency_does_not_match() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books.also(BALANCES_AND_HOLDS_IN_ANOTHER_CURRENCY).await;

    let read = books.read().await;

    assert_eq!(
        invariants(&read),
        vec![
            (Invariant::AccountBalanceDiffers, "KRW"),
            (Invariant::AccountBalanceDiffers, "USD"),
            (Invariant::DifferenceNotZero, ""),
            (Invariant::ReservedDiffers, "KRW"),
            (Invariant::ReservedDiffers, "USD"),
            (Invariant::WalletDiffers, "USD"),
        ]
    );
    assert_eq!(
        found(&read, Invariant::WalletDiffers, "USD")
            .unwrap()
            .sample,
        vec!["7".to_owned()]
    );
    assert_eq!(
        found(&read, Invariant::AccountBalanceDiffers, "USD")
            .unwrap()
            .sample,
        vec!["MERCHANT_PAYABLES:9:USD".to_owned()]
    );
    let wallet = &read.reconciliation.mismatched_wallets[0];
    assert_eq!(
        (
            wallet.currency.as_str(),
            wallet.wallet_balance,
            wallet.ledger_balance
        ),
        ("USD", 0, 25)
    );
    let reserved: Vec<(&str, i64, i64)> = read
        .reconciliation
        .mismatched_reserved
        .iter()
        .map(|wallet| (wallet.currency.as_str(), wallet.reserved, wallet.open_holds))
        .collect();
    assert_eq!(reserved, vec![("KRW", 40, 0), ("USD", 0, 40)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_on_an_account_that_reserves_nothing_is_found() {
    let books = Books::holding(BALANCED_IN_WON).await;
    books
        .also(
            "INSERT INTO ledger_hold (hold_key, account_type, account_owner, currency, authorized, counter_lines, expires_at, opened_by) VALUES \
               ('hold-of-the-bank', 'BANK', '', 'KRW', 40, '[]', now() + interval '1 hour', 'test'), \
               ('hold-of-nobody', 'MYSTERY', '3', 'KRW', 50, '[]', now() + interval '1 hour', 'test')",
        )
        .await;

    let read = books.read().await;

    let accounts = found(&read, Invariant::AccountBalanceDiffers, "KRW").unwrap();
    assert_eq!(accounts.counted, 2);
    assert_eq!(
        accounts.sample,
        vec!["BANK::KRW".to_owned(), "MYSTERY:3:KRW".to_owned()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_read_answers_its_findings_and_the_currency_of_each_mismatch() {
    let service = Money::start().await;
    service
        .applied("/money/increase", &new_request_id(), "7", 1000)
        .await;
    service
        .execute(
            "UPDATE wallet SET balance = balance + 500 WHERE membership_id = 7; \
             INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('hollow', now())",
        )
        .await;

    let (status, read) = service.get("/ledger/reconciliation?freshness=strict").await;

    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["result"], "MISMATCH");
    assert_eq!(read["mismatchedWallets"][0]["currency"], "KRW");
    let findings = read["findings"].as_array().unwrap();
    let named: Vec<(&str, Option<&str>, bool)> = findings
        .iter()
        .map(|finding| {
            (
                finding["invariant"].as_str().unwrap(),
                finding["currency"].as_str(),
                finding["gating"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        named,
        vec![
            ("DIFFERENCE_NOT_ZERO", None, true),
            ("EMPTY_ENTRY", None, true),
            ("WALLET_DIFFERS", Some("KRW"), true),
        ]
    );
    let run_id = read["runId"].as_i64().unwrap();
    let (_, shown) = service
        .get(&format!("/ledger/reconciliation/runs/{run_id}"))
        .await;
    assert_eq!(shown["algorithmVersion"], 3);
    assert_eq!(shown["findings"], read["findings"]);
    assert_eq!(read["contract"], 2);
    assert_eq!(read["freshness"], "STRICT");
    assert_eq!(read["scope"], "GLOBAL");
    assert_eq!(read["merchantOverflow"], false);
    assert_eq!(read["merchantsDiffering"], serde_json::json!([]));
    assert_eq!(shown["scope"], "GLOBAL");
}
