use super::*;

#[derive(Debug, FromRow, PartialEq, Eq, Clone)]
struct Seal {
    root_kept_sum_id: i64,
    from_kept_sum_id: i64,
    to_kept_sum_id: i64,
    agrees: bool,
    lines_recounted: i64,
    entries_recounted: i64,
}

fn seal(root: &Kept, from: &Kept, to: &Kept, agrees: bool, lines: i64, entries: i64) -> Seal {
    Seal {
        root_kept_sum_id: root.kept_sum_id,
        from_kept_sum_id: from.kept_sum_id,
        to_kept_sum_id: to.kept_sum_id,
        agrees,
        lines_recounted: lines,
        entries_recounted: entries,
    }
}

impl Books {
    async fn sealed_by(&self, reader: &Reconciliations, within: Duration) {
        reader
            .store()
            .seal_the_day(self.newest_run().await, within)
            .await;
    }

    async fn sealed(&self) {
        self.sealed_by(&self.reader(), BUDGET).await;
    }

    async fn newest_run(&self) -> i64 {
        self.scalar("SELECT coalesce(max(run_id), 0) FROM ledger_reconciliation_run")
            .await
    }

    async fn reconciled_and_sealed(&self) -> Run {
        let run = self.reconciled().await;
        self.sealed().await;
        run
    }

    async fn seals(&self) -> Vec<Seal> {
        sqlx::query_as(
            "SELECT root_kept_sum_id, from_kept_sum_id, to_kept_sum_id, agrees, lines_recounted, entries_recounted \
             FROM ledger_seal WHERE checked_by = 'DAY_RECOUNT' ORDER BY seal_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn a_day_passes(&self) {
        self.days_pass(1).await;
    }

    async fn days_pass(&self, days: i64) {
        self.sql(format!(
            "UPDATE ledger_seal SET business_date = business_date - {days}"
        ))
        .await;
    }

    async fn hours_pass(&self, hours: i64) {
        self.sql(format!(
            "UPDATE ledger_seal SET sealed_at = sealed_at - interval '{hours} hours'; \
             UPDATE ledger_kept_sum SET written_at = written_at - interval '{hours} hours'"
        ))
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_is_sealed_once_over_what_came_in_since_the_last_seal() {
    let books = Books::start().await;
    books.posted("before", PAID).await;

    books.reconciled_and_sealed().await;

    let root = books.newest().await;
    let first = seal(&root, &root, &root, true, 0, 0);
    assert_eq!(books.seals().await, std::slice::from_ref(&first));
    books.posted("one", TOP_UP).await;
    books.reconciled_and_sealed().await;
    books.posted("two", TOP_UP).await;
    books.reconciled_and_sealed().await;
    assert_eq!(books.seals().await, std::slice::from_ref(&first));

    books.a_day_passes().await;
    books.posted("three", TOP_UP).await;
    books.reconciled_and_sealed().await;
    let second_day = books.newest().await;
    let second = seal(&root, &root, &second_day, true, 6, 3);
    assert_eq!(books.seals().await, [first.clone(), second.clone()]);

    books.a_day_passes().await;
    books.posted("four", PAID).await;
    books.reconciled_and_sealed().await;
    let third = seal(&root, &second_day, &books.newest().await, true, 5, 1);
    assert_eq!(books.seals().await, [first, second, third]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slot_seals_the_day_and_a_reading_that_was_asked_for_does_not() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books
        .reader()
        .read_now(Freshness::Strict, Instant::now() + BUDGET * 3)
        .await
        .unwrap();
    books
        .until(
            "the answered request writes a root",
            "SELECT EXISTS (SELECT 1 FROM ledger_kept_sum)",
        )
        .await;
    books.posted("moved", TOP_UP).await;
    assert_eq!(books.seals().await, []);

    books.reader().run_slot().await.unwrap();

    let kept = books.kept().await;
    assert_eq!(
        books.seals().await,
        [seal(&kept[0], &kept[0], &kept[1], true, 2, 1)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_dated_on_another_day_is_in_the_seal_of_the_day_it_came_in() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled_and_sealed().await;
    for recorded_at in ["now() - interval '1 day'", "now() + interval '1 day'"] {
        let before = books.seals().await;
        books.a_day_passes().await;
        books
            .sql(format!(
                "BEGIN; {} COMMIT",
                dated(
                    &format!("at {recorded_at}").replace('\'', ""),
                    recorded_at,
                    TOP_UP
                )
            ))
            .await;

        books.reconciled_and_sealed().await;

        let after = books.seals().await;
        assert_eq!(after[..before.len()], before);
        let last = after.last().unwrap();
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(
            (last.agrees, last.lines_recounted, last.entries_recounted),
            (true, 2, 1)
        );
    }
    books.a_day_passes().await;
    books.reconciled_and_sealed().await;
    assert_eq!(books.seals().await.last().unwrap().lines_recounted, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_added_to_an_old_entry_are_counted_once_and_the_seal_does_not_agree() {
    let books = Books::start().await;
    books.posted("before", TOP_UP).await;
    books.reconciled_and_sealed().await;
    let root = books.newest().await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('before', 'BANK', '', 9), ('before', 'ADJUSTMENTS', '', -9)",
        )
        .await;
    assert_eq!(books.reconciled().await, agreed(2, 0, root.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
    books.a_day_passes().await;

    let ((), log) = logged(books.sealed()).await;

    let moved = books.newest().await;
    assert_eq!(
        books.seals().await.last(),
        Some(&seal(&root, &root, &moved, false, 0, 0))
    );
    assert!(log.text().contains("totals of the day"), "{}", log.text());
    assert_eq!(books.reconciled_and_sealed().await, read_whole());
    let rebuilt = books.newest().await;
    assert_eq!(
        books.seals().await.last(),
        Some(&seal(&rebuilt, &rebuilt, &rebuilt, true, 0, 0))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wallets_that_change_without_an_entry_are_found_by_the_seal_and_named_by_the_next_reading()
{
    for changed in [
        "UPDATE wallet SET balance = balance + CASE membership_id WHEN 7 THEN 5 ELSE -5 END",
        "UPDATE wallet SET balance = balance + 5 WHERE membership_id = 7",
    ] {
        let books = Books::start().await;
        books.posted("before", PAID).await;
        books.reconciled().await;
        let root = books.newest().await;
        books.sql(changed).await;

        let ((), log) = logged(books.sealed()).await;

        assert_eq!(
            books.seals().await,
            [seal(&root, &root, &root, false, 0, 0)],
            "{changed}"
        );
        assert!(log.text().contains("[\"wallets\"]"), "{}", log.text());
        let named = books.reconciled().await;
        assert_eq!(
            (
                named.result.as_deref(),
                named.scope.as_deref(),
                named.sums_agree
            ),
            (Some("MISMATCH"), Some("GLOBAL"), None)
        );
        assert!(
            books
                .scalar::<bool>(
                    "SELECT EXISTS (SELECT 1 FROM ledger_reconciliation_finding WHERE invariant = 'WALLET_DIFFERS' \
                     AND run_id = (SELECT max(run_id) FROM ledger_reconciliation_run))",
                )
                .await
        );
        books
            .sql(
                "UPDATE wallet SET balance = 1000; \
                 UPDATE ledger_seal SET business_date = business_date - 1",
            )
            .await;
        books.reconciled_and_sealed().await;
        assert!(books.seals().await.last().unwrap().agrees);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wallet_that_changed_without_an_entry_is_found_by_both_ways_once_it_has_one() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books
        .sql("UPDATE wallet SET balance = balance + CASE membership_id WHEN 7 THEN 5 ELSE -5 END")
        .await;
    books.posted("touched", TOP_UP).await;

    let run = books.reconciled().await;

    assert_eq!(
        (run.result.as_deref(), run.sums_agree),
        (Some("MISMATCH"), Some(true))
    );
}

const WHOLE_SUM_TAMPERED: &[(&str, &str)] = &[
    (
        "totals of the day",
        "UPDATE ledger_reconciliation_total SET kept_total = kept_total + CASE account_type WHEN 'BANK' THEN 1 ELSE -1 END \
         WHERE run_id = (SELECT max(run_id) FROM ledger_kept_sum) AND account_type IN ('BANK', 'FEE_REVENUE')",
    ),
    (
        "totals of the day",
        "UPDATE ledger_reconciliation_total SET kept_lines = kept_lines - 1 \
         WHERE run_id = (SELECT max(run_id) FROM ledger_kept_sum) AND account_type = 'BANK'",
    ),
    (
        "entries of the day",
        "UPDATE ledger_kept_sum SET entries = entries + 1 WHERE kept_sum_id = (SELECT max(kept_sum_id) FROM ledger_kept_sum)",
    ),
    (
        "accounts",
        "UPDATE ledger_account_sum SET total = total - 1 WHERE account_owner = '42'",
    ),
    (
        "accounts",
        "INSERT INTO ledger_account_sum (account_type, account_owner, currency, total, opened_at) \
         VALUES ('RECHARGE_SUSPENSE', 'none', 'KRW', 5, now())",
    ),
    (
        "wallets",
        "UPDATE ledger_account_sum SET total = total + CASE account_owner WHEN '7' THEN 5 ELSE -5 END \
         WHERE account_type = 'WALLET'",
    ),
    (
        "accounts",
        "UPDATE ledger_account_sum SET total = total - 1000 WHERE account_type = 'WALLET' AND account_owner = '7'",
    ),
    (
        "totals of the day",
        "UPDATE ledger_account_sum SET total = total - 1000 WHERE account_type = 'WALLET' AND account_owner = '7'; \
         UPDATE ledger_reconciliation_total SET kept_total = kept_total - 1000 \
         WHERE run_id = (SELECT max(run_id) FROM ledger_kept_sum) AND account_type = 'WALLET'",
    ),
    (
        "totals of the day",
        "UPDATE ledger_account_sum SET total = total + 1000 WHERE account_type = 'WALLET' AND account_owner = '7'; \
         UPDATE ledger_reconciliation_total head SET kept_total = before.kept_total, kept_lines = before.kept_lines \
         FROM ledger_reconciliation_total before \
         WHERE head.run_id = (SELECT max(run_id) FROM ledger_kept_sum) \
           AND before.run_id = (SELECT min(run_id) FROM ledger_kept_sum) \
           AND before.account_type = head.account_type AND before.currency = head.currency",
    ),
];

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_is_wrong_is_thrown_away_by_its_seal_and_built_again() {
    for (part, tampered) in WHOLE_SUM_TAMPERED {
        let books = Books::start().await;
        books
            .posted(
                "before",
                &[
                    ("BANK", "", 3010),
                    ("WALLET", "7", -1000),
                    ("WALLET", "9", -1000),
                    ("MERCHANT_PAYABLES", "42", -1000),
                    ("FEE_REVENUE", "", -10),
                ],
            )
            .await;
        books.reconciled().await;
        let root = books.newest().await;
        books.posted("moved", TOP_UP).await;
        books.reconciled().await;
        let before = books.kept().await;
        books.sql(*tampered).await;

        let ((), log) = logged(books.sealed()).await;

        assert_eq!(
            books.seals().await,
            [seal(&root, &root, &before[1], false, 2, 1)],
            "{tampered}"
        );
        assert!(
            log.text().contains(&format!("\"{part}\"")),
            "{}",
            log.text()
        );
        books.sealed().await;
        assert_eq!(books.seals().await.len(), 1, "{tampered}");

        let run = books.reconciled_and_sealed().await;

        assert_eq!(run, read_whole(), "{tampered}");
        let after = books.kept().await;
        assert_eq!(after[..2], before);
        assert_eq!((after.len(), after[2].root_kept_sum_id), (3, None));
        books.assert_kept_is_the_ledger().await;
        assert_eq!(
            books.seals().await.last(),
            Some(&seal(&after[2], &after[2], &after[2], true, 0, 0))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_serves_for_48_hours_after_its_root_or_its_last_seal_that_agreed() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books.hours_pass(47).await;
    assert_eq!(books.reconciled().await, agreed(0, 0, root.kept_sum_id));
    books.sealed().await;
    books.hours_pass(47).await;
    assert_eq!(
        books.reconciled().await.sums_agree,
        Some(true),
        "the seal and not the root of 94 hours ago decides"
    );
    books.hours_pass(1).await;
    let before = books.kept().await.len();

    assert_eq!(books.reconciled().await, read_whole());

    assert_eq!(books.kept().await.len(), before + 1);
    assert_eq!(books.newest().await.root_kept_sum_id, None);
    books.assert_kept_is_the_ledger().await;
    books.hours_pass(48).await;
    assert_eq!(books.asked().await, read_whole());
    assert_eq!(books.kept().await.len(), before + 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_is_sealed_each_day_and_does_not_move_is_given_up_after_48_hours() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled_and_sealed().await;
    books.posted("moved", TOP_UP).await;
    books.reconciled().await;
    let moved = books.newest().await;
    books.posted("waits", TOP_UP).await;
    for _ in 0..2 {
        books.days_pass(1).await;
        books.hours_pass(23).await;
        books.sealed().await;
    }
    assert_eq!(
        books.seals().await.len(),
        3,
        "a sum of 46 hours ago is sealed"
    );
    books.days_pass(1).await;
    books.hours_pass(2).await;
    books.sealed().await;
    assert_eq!(
        books.seals().await.len(),
        3,
        "a sum of 48 hours ago is not sealed"
    );

    assert_eq!(books.reconciled().await, read_whole());

    let rebuilt = books.newest().await;
    assert_ne!(rebuilt.kept_sum_id, moved.kept_sum_id);
    assert_eq!(rebuilt.root_kept_sum_id, None);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_does_not_serve_is_not_sealed() {
    let books = Books::start().await;
    books.sealed_by(&books.reader(), BUDGET).await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let kept = books.kept().await;
    books
        .sql("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('hollow', now())")
        .await;
    for (unusable, usable) in [
        (
            "UPDATE ledger_kept_sum SET written_at = written_at - interval '48 hours'",
            "UPDATE ledger_kept_sum SET written_at = written_at + interval '48 hours'",
        ),
        (
            "UPDATE payout_control SET incarnation = gen_random_uuid()",
            "UPDATE ledger_kept_sum SET incarnation = (SELECT incarnation FROM payout_control)",
        ),
    ] {
        books.sql(unusable).await;
        books.reconciled_and_sealed().await;
        assert_eq!(
            (books.seals().await, books.kept().await),
            (vec![], kept.clone())
        );
        books.sql(usable).await;
    }
    books.sealed().await;
    assert_eq!(books.seals().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn days_without_a_seal_are_in_the_next_one_and_after_48_hours_in_a_new_root() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled_and_sealed().await;
    let root = books.newest().await;
    for key in ["one", "two"] {
        books.posted(key, TOP_UP).await;
        books.reconciled().await;
    }
    books.days_pass(2).await;
    books.hours_pass(47).await;

    books.reconciled_and_sealed().await;

    let head = books.newest().await;
    assert_eq!(
        books.seals().await[1..],
        [seal(&root, &root, &head, true, 4, 2)]
    );
    books.posted("three", TOP_UP).await;
    books.days_pass(3).await;
    books.hours_pass(72).await;

    assert_eq!(books.reconciled_and_sealed().await, read_whole());

    let rebuilt = books.newest().await;
    assert_eq!(
        books.seals().await[2..],
        [seal(&rebuilt, &rebuilt, &rebuilt, true, 0, 0)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_day_of_a_seal_changes_with_the_date_of_the_business_zone() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let [west, east] = ["Etc/GMT+12", "Pacific/Kiritimati"].map(|zone| {
        reader_in(
            BusinessZone::named(zone).unwrap(),
            &books.database,
            Arc::default(),
        )
    });
    for (reader, seals) in [(&west, 1), (&west, 1), (&east, 2), (&east, 2), (&west, 2)] {
        books.sealed_by(reader, BUDGET).await;
        assert_eq!(books.seals().await.len(), seals);
    }
    assert!(
        books
            .scalar::<bool>(
                "SELECT bool_and(business_date BETWEEN (sealed_at AT TIME ZONE zone)::date - 1 \
                   AND (sealed_at AT TIME ZONE zone)::date) AND count(DISTINCT business_date) = 2 \
                   AND bool_or(business_date = (sealed_at AT TIME ZONE zone)::date) \
                 FROM (SELECT *, CASE row_number() OVER (ORDER BY seal_id) WHEN 1 THEN 'Etc/GMT+12' \
                   ELSE 'Pacific/Kiritimati' END AS zone FROM ledger_seal) seals",
            )
            .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_seal_at_once_write_one_row_whether_it_agrees_or_not() {
    for tampered in [
        None,
        Some("UPDATE ledger_account_sum SET total = total - 1"),
    ] {
        let books = Books::start().await;
        books.posted("before", PAID).await;
        books.reconciled().await;
        if let Some(tampered) = tampered {
            books.sql(tampered).await;
        }
        let run_id = books.newest_run().await;
        let (one, other) = (books.reader(), books.reader());
        let mut holder = books.holding_the_accounts().await;
        let seals = tokio::spawn({
            let one = one.clone();
            async move { one.store().seal_the_day(run_id, BUDGET).await }
        });
        books.a_sum_waits_for_its_accounts().await;

        other.store().seal_the_day(run_id, BUDGET).await;
        books
            .sql(
                "BEGIN; SELECT 1 FROM payout_control FOR UPDATE NOWAIT; \
                 SELECT 1 FROM payout_usage FOR UPDATE NOWAIT; COMMIT",
            )
            .await;

        assert!(!seals.is_finished());
        said(&mut holder, "COMMIT").await;
        seals.await.unwrap();
        other.store().seal_the_day(run_id, BUDGET).await;
        let seals = books.seals().await;
        assert_eq!((seals.len(), seals[0].agrees), (1, tampered.is_none()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seal_that_runs_out_of_time_leaves_nothing_and_the_next_reading_seals() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    let mut holder = books.holding_the_accounts().await;

    let ((), log) = logged(books.sealed_by(&books.reader(), Duration::from_millis(500))).await;

    assert!(log.text().contains("was not sealed"), "{}", log.text());
    assert_eq!(books.seals().await, []);
    said(&mut holder, "COMMIT").await;
    assert_eq!(
        books.reconciled_and_sealed().await,
        agreed(0, 0, root.kept_sum_id)
    );
    assert_eq!(
        books
            .seals()
            .await
            .iter()
            .map(|seal| seal.agrees)
            .collect::<Vec<_>>(),
        [true]
    );
}

const SEALING_PROCESS: &str = "seals::a_process_that_seals_a_day_until_a_test_ends_it";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started and ended by the test of a process that ends while it seals a day"]
async fn a_process_that_seals_a_day_until_a_test_ends_it() {
    let database = Database::connect(
        &asked(DATABASE_OF_THE_PROCESS, String::new()),
        None,
        &Metrics::default(),
    )
    .await
    .unwrap();
    let run_id: i64 = sqlx::query_scalar("SELECT max(run_id) FROM ledger_reconciliation_run")
        .fetch_one(database.pool())
        .await
        .unwrap();
    let reader = reader_of(&database, Arc::default());
    tokio::spawn(async move { reader.store().seal_the_day(run_id, BUDGET).await });
    serves_until_it_is_killed(&[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_is_killed_while_it_seals_a_day_leaves_one_seal_or_none() {
    for boundary in [Boundary::Before, Boundary::InCommit] {
        let books = Books::start().await;
        books.posted("before", PAID).await;
        books.reconciled().await;
        let owner = books.postgres.owner().await;
        let paused = Paused::on(
            &owner,
            &books.postgres.owner_url,
            "ledger_seal",
            "INSERT",
            boundary,
        )
        .await
        .unwrap();
        let process = Process::started(SEALING_PROCESS, &books.postgres.url, boundary).await;
        let session = paused.reached().await;
        process.killed().await;
        paused.lifted_until_the_session_is_gone(session).await;

        let left = books.seals().await.len();
        match boundary {
            Boundary::InCommit => assert!(left <= 1),
            Boundary::Before | Boundary::Committed => assert_eq!(left, 0),
        }
        assert_eq!(books.reconciled_and_sealed().await.sums_agree, Some(true));
        let seals = books.seals().await;
        assert_eq!((seals.len(), seals[0].agrees), (1, true));
    }
}
