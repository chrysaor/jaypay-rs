use money_service::application::{ReadRefused, Unread};

use super::*;

const JUDGED: &str = "\
SELECT jsonb_build_object( \
  'run', (SELECT jsonb_build_array(result, scope, merchant_overflow, merchant_differences, entries_counted, \
      lines_counted, wallet_balances, bank_claims) FROM ledger_reconciliation_run WHERE run_id = $1), \
  'findings', (SELECT coalesce(jsonb_agg(jsonb_build_array(invariant, currency, gating, counted, amount, sample) \
      ORDER BY invariant, currency), '[]') FROM ledger_reconciliation_finding WHERE run_id = $1), \
  'totals', (SELECT coalesce(jsonb_agg(jsonb_build_array(account_type, currency, total, lines, open_items) \
      ORDER BY account_type, currency), '[]') FROM ledger_reconciliation_total WHERE run_id = $1), \
  'merchants', (SELECT coalesce(jsonb_agg(jsonb_build_array(merchant_id, currency, booked, ledger_balance, \
      reserved, open_holds) ORDER BY currency, merchant_id), '[]') \
    FROM ledger_reconciliation_merchant_difference WHERE run_id = $1))::text";

const STATEMENTS_OVER_THE_LEDGER: &str = "\
SELECT coalesce(sum(calls) FILTER (WHERE query NOT LIKE '%posting_xid%'), 0)::bigint, \
  coalesce(sum(shared_blks_hit + shared_blks_read), 0)::bigint \
FROM pg_stat_statements \
WHERE (query LIKE '%ledger_line%' OR query LIKE '%ledger_entry%') AND query NOT LIKE '%pg_stat_statements%'";

const FINDINGS_OF_THE_NEWEST: &str = "\
SELECT coalesce(array_agg(invariant ORDER BY invariant), '{}') FROM ledger_reconciliation_finding \
WHERE run_id = (SELECT max(run_id) FROM ledger_reconciliation_run)";

fn on_a_sum(increment_lines: i64, tail_lines: i64, built_on: i64) -> Run {
    Run {
        sums_agree: None,
        ..agreed(increment_lines, tail_lines, built_on)
    }
}

fn found_wrong(increment_lines: i64, built_on: i64) -> Run {
    Run {
        sums_agree: Some(false),
        ..agreed(increment_lines, 0, built_on)
    }
}

impl Books {
    async fn judged(&self, run_id: i64) -> String {
        sqlx::query_scalar(JUDGED)
            .bind(run_id)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn found(&self) -> Vec<String> {
        self.scalar(FINDINGS_OF_THE_NEWEST).await
    }

    async fn statements_over_the_ledger(&self) -> (i64, i64) {
        let mut owner = self.connected().await;
        sqlx::query_as(STATEMENTS_OVER_THE_LEDGER)
            .fetch_one(&mut owner)
            .await
            .unwrap()
    }

    async fn asked_and_read_whole(&self, case: &str) -> Run {
        let kept = self.kept().await;
        let head = kept.last().expect("a kept sum").kept_sum_id;
        let asked = self.asked().await;
        let asked_run = self.newest_run().await;
        let reader = self.reader();
        let whole = self.read(&reader).await;
        let whole_run = self.finished(&reader, &whole).await;

        assert_eq!(
            (asked.built_on_kept_sum_id, asked.sums_agree),
            (Some(head), None),
            "{case} {asked:?}"
        );
        assert_eq!(whole_run.sums_agree, Some(true), "{case} {whole_run:?}");
        assert_eq!(
            (asked.increment_lines, asked.tail_lines),
            (whole_run.increment_lines, whole_run.tail_lines),
            "{case}"
        );
        assert_eq!(
            self.judged(asked_run).await,
            self.judged(whole.0.run_id).await,
            "{case}"
        );
        assert_eq!(self.kept().await, kept, "{case}");
        asked
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_was_asked_for_runs_no_statement_over_the_whole_ledger() {
    let books = Books::on(Postgres::start_with_statements_timed().await).await;
    books.posted("before", PAID).await;
    books.sql(many_entries("many", LINES_MANY / 2)).await;
    books.reconciled().await;
    let root = books.newest().await;
    books.sql(many_entries("moved", 20)).await;
    books.sql("SELECT pg_stat_statements_reset()").await;

    assert_eq!(books.asked().await, on_a_sum(40, 0, root.kept_sum_id));

    let (over_the_whole, pages) = books.statements_over_the_ledger().await;
    assert_eq!(over_the_whole, 0);
    assert_eq!(books.kept().await, std::slice::from_ref(&root));

    books
        .sql("UPDATE account_balance SET booked = booked + 5 WHERE account_owner = '42'")
        .await;
    books.sql("SELECT pg_stat_statements_reset()").await;
    let of_one_merchant = books.asked().await;
    assert_eq!(
        of_one_merchant,
        Run {
            result: Some("MISMATCH".to_owned()),
            scope: Some("MERCHANT_ONLY".to_owned()),
            ..on_a_sum(40, 0, root.kept_sum_id)
        }
    );
    assert_eq!(books.statements_over_the_ledger().await.0, 0);
    assert_eq!(books.does_not_agree().await, []);

    books.sql("SELECT pg_stat_statements_reset()").await;
    let reader = books.reader();
    let whole = books.read(&reader).await;
    assert_eq!(books.finished(&reader, &whole).await.sums_agree, Some(true));
    let (over_the_whole, pages_of_the_whole) = books.statements_over_the_ledger().await;
    assert!(over_the_whole > 0);
    assert!(
        pages * 20 < pages_of_the_whole,
        "{pages} pages from the sum, {pages_of_the_whole} of the whole ledger"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_was_asked_for_is_the_whole_reading_at_any_moment_of_a_random_ledger() {
    let seed: u64 = asked("KEPT_SUM_SEED", 690);
    let mut chance = Chance(seed);
    let books = Books::start().await;
    let mut alone = books.connected().await;
    let mut slow = books.connected().await;
    let mut busy = false;
    let mut open = Vec::new();
    books.reconciled().await;
    let (mut compared, mut moved) = (0, 0);
    let mut step = 0;
    while step < 160 || ((compared <= 15 || moved <= 4) && step < 2000) {
        step += 1;
        match chance.below(10) {
            0..=4 => {
                let entries = some_entries(&mut chance, step, 1000, &mut open);
                said(&mut alone, format!("BEGIN; {entries} COMMIT")).await;
            }
            kind @ 5..=6 => {
                if busy && kind == 6 {
                    let ends = if chance.below(3) == 0 {
                        "ROLLBACK"
                    } else {
                        "COMMIT"
                    };
                    said(&mut slow, ends).await;
                    busy = false;
                } else {
                    let entries = some_entries(&mut chance, step, 2000, &mut Vec::new());
                    let begins = if busy { "" } else { "BEGIN; " };
                    said(&mut slow, format!("{begins}{entries}")).await;
                    busy = true;
                }
            }
            7..=8 => {
                let run = books
                    .asked_and_read_whole(&format!("seed {seed} step {step}"))
                    .await;
                assert_ne!(
                    run.result.as_deref(),
                    Some("MISMATCH"),
                    "seed {seed} {step}"
                );
                compared += 1;
            }
            _ => {
                let before = books.kept().await.len();
                assert_eq!(books.reconciled().await.sums_agree, Some(true));
                moved += books.kept().await.len() - before;
            }
        }
    }
    assert!(
        compared > 15 && moved > 4,
        "{compared} compared, {moved} moves"
    );
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_finding_planted_after_the_kept_sum_is_found_by_a_reading_that_was_asked_for() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    for in_the_tail in [false, true] {
        for (invariant, planted, undone, scope) in PLANTED {
            let case = format!("{invariant} in the tail {in_the_tail}");
            let mut holder = books.connected().await;
            if in_the_tail {
                said(&mut holder, "BEGIN; SELECT pg_current_xact_id()").await;
            }
            books.sql(format!("BEGIN; {planted}; COMMIT")).await;

            let run = books.asked_and_read_whole(&case).await;

            assert_eq!(run.scope.as_deref(), Some(*scope), "{case}");
            assert!(
                books.found().await.contains(&(*invariant).to_owned()),
                "{case}"
            );
            if planted.contains("ledger_line") {
                let lines = if in_the_tail {
                    run.tail_lines
                } else {
                    run.increment_lines
                };
                assert!(lines > Some(0), "{case} {run:?}");
            }
            if in_the_tail {
                said(&mut holder, "COMMIT").await;
            }
            books.sql(format!("BEGIN; {undone}; COMMIT")).await;
            assert_eq!(
                books.asked_and_read_whole(&case).await,
                on_a_sum(0, 0, books.newest().await.kept_sum_id),
                "{case}"
            );
        }
    }
    assert_eq!(books.does_not_agree().await, []);
    assert_eq!(books.kept().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merchants_that_differ_set_the_scope_of_a_reading_that_was_asked_for() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.posted("since", TOP_UP).await;
    for (merchants, scope) in [
        (0, "CLEAN"),
        (1, "MERCHANT_ONLY"),
        (100, "MERCHANT_ONLY"),
        (101, "GLOBAL"),
    ] {
        books
            .sql(format!(
                "DELETE FROM account_balance WHERE account_owner::bigint > 1000; \
                 INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) \
                 SELECT 'MERCHANT_PAYABLES', (1000 + place)::text, 'KRW', 5, 0 \
                 FROM generate_series(1, {merchants}) place"
            ))
            .await;

        let run = books
            .asked_and_read_whole(&format!("{merchants} merchants"))
            .await;

        assert_eq!(run.scope.as_deref(), Some(scope), "{merchants}");
        assert_eq!(run.increment_lines, Some(2), "{merchants}");
    }
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_below_the_boundary_that_is_changed_is_not_found_by_a_reading_that_was_asked_for() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql(
            "UPDATE ledger_line SET amount = amount + 9 WHERE entry_key = 'before' AND account_type = 'BANK'",
        )
        .await;

    assert_eq!(books.asked().await, on_a_sum(0, 0, root.kept_sum_id));

    assert_eq!(books.found().await, Vec::<String>::new());
    let whole = books.reconciled().await;
    assert_eq!(
        (whole.result.as_deref(), whole.sums_agree),
        (Some("MISMATCH"), Some(false))
    );
    let after = books.asked().await;
    assert_eq!(
        (after.result.as_deref(), after.built_on_kept_sum_id),
        (Some("MISMATCH"), None)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_is_not_read_after_a_whole_reading_found_a_mismatch_without_comparing_it() {
    for changed in [
        "UPDATE ledger_line SET amount = amount + 9 WHERE entry_key = 'before' AND account_type = 'BANK'",
        "UPDATE ledger_line SET amount = amount + CASE account_owner WHEN '42' THEN 9 ELSE -9 END \
         WHERE entry_key = 'before' AND account_type = 'MERCHANT_PAYABLES'",
    ] {
        let books = Books::start().await;
        books.posted("before", PAID).await;
        books.reconciled().await;
        books.sql(changed).await;
        books
            .sql(format!(
                "REVOKE SELECT ON ledger_account_sum FROM {SERVICE}"
            ))
            .await;
        let whole = books.reconciled().await;
        assert_eq!(
            (whole.result.as_deref(), whole.sums_agree),
            (Some("MISMATCH"), None),
            "{changed}"
        );
        books
            .sql(format!("GRANT SELECT ON ledger_account_sum TO {SERVICE}"))
            .await;

        let asked = books.asked().await;

        assert_eq!(
            (asked.result.as_deref(), asked.built_on_kept_sum_id),
            (Some("MISMATCH"), None),
            "{changed}"
        );
        assert_eq!(asked.scope, whole.scope);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_wallets_changed_by_amounts_that_cancel_are_found_when_one_of_them_moves() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql("UPDATE wallet SET balance = balance + CASE membership_id WHEN 7 THEN 5 ELSE -5 END")
        .await;

    assert_eq!(books.asked().await, on_a_sum(0, 0, root.kept_sum_id));

    books.posted("moves", TOP_UP).await;
    assert_eq!(
        books.asked().await,
        Run {
            result: Some("MISMATCH".to_owned()),
            scope: Some("GLOBAL".to_owned()),
            ..on_a_sum(2, 0, root.kept_sum_id)
        }
    );
    assert_eq!(books.found().await, ["WALLET_DIFFERS"]);
    assert_eq!(books.does_not_agree().await, []);
    assert_eq!(books.kept().await, [root]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_is_wrong_is_thrown_away_by_a_reading_that_was_asked_for_and_blames_no_account()
{
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    for (tampered, touched) in [
        (
            "UPDATE ledger_account_sum SET total = total - 1 WHERE account_owner = '42'",
            None,
        ),
        (
            "UPDATE ledger_account_sum SET total = total - 1 \
             WHERE account_type = 'WALLET' AND account_owner = '7'",
            Some(TOP_UP),
        ),
        (
            "UPDATE ledger_reconciliation_total \
             SET kept_total = kept_total + CASE account_type WHEN 'BANK' THEN 1 ELSE -1 END \
             WHERE run_id = (SELECT max(run_id) FROM ledger_kept_sum) AND account_type IN ('BANK', 'WALLET')",
            None,
        ),
    ] {
        let before = books.kept().await;
        let head = before.last().unwrap();
        books.sql(tampered).await;
        let mut came = 0;
        if let Some(lines) = touched {
            assert_eq!(
                books.asked().await,
                on_a_sum(0, 0, head.kept_sum_id),
                "{tampered}"
            );
            books
                .posted(&format!("touched-{}", head.kept_sum_id), lines)
                .await;
            came = 2;
        }

        let (run, log) = logged(books.asked()).await;

        assert_eq!(run, found_wrong(came, head.kept_sum_id), "{tampered}");
        assert_eq!(books.found().await, Vec::<String>::new(), "{tampered}");
        assert!(
            log.text().contains("so the whole ledger is read"),
            "{tampered} {}",
            log.text()
        );
        assert_eq!(books.kept().await, before, "{tampered}");
        assert_eq!(
            books.does_not_agree().await.last(),
            Some(&(
                head.root_kept_sum_id.unwrap_or(head.kept_sum_id),
                head.kept_sum_id
            )),
            "{tampered}"
        );

        assert_eq!(books.asked().await, read_whole(), "{tampered}");

        let after = books.kept().await;
        assert_eq!(after[..before.len()], before, "{tampered}");
        assert_eq!(after.len(), before.len() + 1, "{tampered}");
        assert_eq!(after.last().unwrap().root_kept_sum_id, None, "{tampered}");
        books.assert_kept_is_the_ledger().await;
        assert_eq!(
            books.asked().await,
            on_a_sum(0, 0, after.last().unwrap().kept_sum_id),
            "{tampered}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_does_not_serve_is_not_read_by_a_reading_that_was_asked_for() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    for changed in [
        "UPDATE ledger_kept_sum SET written_at = written_at - interval '48 hours'",
        "UPDATE payout_control SET incarnation = gen_random_uuid()",
        "UPDATE ledger_kept_sum SET algorithm_version = 2 WHERE root_kept_sum_id IS NULL",
    ] {
        let before = books.kept().await.len();
        books.posted(&format!("since-{before}"), TOP_UP).await;
        assert_eq!(
            books.asked().await,
            on_a_sum(2, 0, books.newest().await.kept_sum_id),
            "{changed}"
        );
        books.sql(changed).await;

        assert_eq!(books.asked().await, read_whole(), "{changed}");

        assert_eq!(books.kept().await.len(), before + 1, "{changed}");
        assert_eq!(books.newest().await.root_kept_sum_id, None, "{changed}");
        books.assert_kept_is_the_ledger().await;
    }
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_sum_that_cannot_be_read_fails_the_reading_that_was_asked_for() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql(format!(
            "REVOKE SELECT ON ledger_account_sum FROM {SERVICE}"
        ))
        .await;

    let refused = books
        .reader()
        .read_now(Freshness::Strict, Instant::now() + BUDGET * 3)
        .await;

    assert_eq!(refused.unwrap_err(), ReadRefused::Failed);
    let failed = books.run(books.newest_run().await).await;
    assert_eq!(
        (failed.outcome.as_str(), failed.result.as_deref()),
        ("FAILED", Some("INCOMPLETE"))
    );
    books
        .sql(format!("GRANT SELECT ON ledger_account_sum TO {SERVICE}"))
        .await;

    for table in ["ledger_account_sum", "ledger_kept_sum"] {
        let reader = books.reader();
        let claim = reader.store().start(Duration::from_secs(3)).await.unwrap();
        let mut holder = books.connected().await;
        said(
            &mut holder,
            format!("BEGIN; LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"),
        )
        .await;

        let read = reader.store().read(&claim).await;

        said(&mut holder, "COMMIT").await;
        assert!(matches!(read, Err(Unread::TimedOut(_))), "{table} {read:?}");
    }
    assert_eq!(books.asked().await, on_a_sum(0, 0, root.kept_sum_id));
    assert_eq!(books.kept().await, [root]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_was_asked_for_is_answered_from_the_sum_while_a_scheduled_one_runs() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books.posted("since", TOP_UP).await;
    let scheduled = books.reader();
    let running = books.slot(&scheduled, BUDGET).await;

    let answered = books
        .reader()
        .read_now(Freshness::Strict, Instant::now() + BUDGET * 3)
        .await
        .unwrap();

    assert_eq!(answered.result, ControlResult::Pass);
    assert_eq!(books.run(running.run_id).await.outcome, "RUNNING");
    assert_eq!(
        books.run(answered.run_id).await,
        on_a_sum(2, 0, root.kept_sum_id)
    );
}
