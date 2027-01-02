#[path = "kept_sum_moves/asked_for.rs"]
mod asked_for;
#[path = "kept_sum_moves/seals.rs"]
mod seals;
mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use jaypay_business_zone::BusinessZone;
use jaypay_common::{database::Database, metrics::Metrics};
use money_service::{
    Reconciliations,
    adapter::{
        metrics::{LedgerGauges, ReconciliationMetrics},
        reconciliation::{PgReconciliations, reconciliation_pool},
    },
    application::{Claim, Ended, Freshness, Read, ReconciliationBooks, ReconciliationTiming},
    domain::{ControlResult, RunOutcome, RunReason, kept_sum::time_beside},
    failpoints::{
        FailPointRegistry, SUM_AFTER_ITS_ACCOUNTS_ARE_EMPTIED, SUM_AFTER_ITS_ROW, SUM_BEFORE_COMMIT,
    },
};
use sqlx::{AssertSqlSafe, Connection, FromRow, PgConnection};
use support::{
    ASKED_AT_ONCE, Postgres, SERVICE, WarningsOnFailure, asked,
    ended_process::{
        Boundary, DATABASE_OF_THE_PROCESS, Paused, Process, serves_until_it_is_killed,
    },
    logged,
};
use tokio::time::sleep;

const BUDGET: Duration = Duration::from_secs(30);
const SEEN_WITHIN: Duration = Duration::from_secs(30);

const DIFFERS_FROM_THE_LEDGER: &str = "\
WITH newest AS ( \
  SELECT kept.kept_sum_id, kept.run_id, kept.entries, run.snapshot_xmin::text::xid8 AS boundary \
  FROM ledger_kept_sum kept JOIN ledger_reconciliation_run run USING (run_id) \
  ORDER BY kept_sum_id DESC LIMIT 1 \
), lines AS ( \
  SELECT line.*, entry.recorded_at FROM newest, ledger_line line JOIN ledger_entry entry USING (entry_key) \
  WHERE line.posting_xid IS NULL OR line.posting_xid < newest.boundary \
), whole AS ( \
  SELECT account_type::text, currency::text, sum(amount) AS total, count(*) AS lines FROM lines GROUP BY 1, 2 \
), kept AS ( \
  SELECT account_type, currency, kept_total, kept_lines FROM ledger_reconciliation_total JOIN newest USING (run_id) \
  WHERE kept_lines > 0 \
), accounts AS ( \
  SELECT account_type::text, account_owner::text, currency::text, sum(amount) AS total FROM lines \
  WHERE account_type IN ('WALLET', 'MERCHANT_PAYABLES', 'DIRECT_TOP_UP_CLEARING', 'BANK_TRANSFER_CLEARING', \
    'RECHARGE_SUSPENSE') \
  GROUP BY 1, 2, 3 HAVING sum(amount) <> 0 \
) \
SELECT (SELECT count(*) FROM whole FULL JOIN kept USING (account_type, currency) \
    WHERE total IS DISTINCT FROM kept_total OR lines IS DISTINCT FROM kept_lines) \
  + (SELECT count(*) FROM accounts FULL JOIN ledger_account_sum sums USING (account_type, account_owner, currency) \
    WHERE accounts.total IS DISTINCT FROM sums.total) \
  + (SELECT count(*) FROM newest WHERE entries <> (SELECT count(*) FROM ledger_entry entry \
    WHERE entry.posting_xid IS NULL OR entry.posting_xid < newest.boundary))";

const LINES_MANY: i64 = 100_000;

fn many_entries(name: &str, entries: i64) -> String {
    format!(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
           SELECT '{name}-' || number, now() FROM generate_series(1, {entries}) number; \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           SELECT '{name}-' || number, 'BANK', '', side.amount \
           FROM generate_series(1, {entries}) number, (VALUES (1), (-1)) side (amount); \
         ANALYZE ledger_line; ANALYZE ledger_entry"
    )
}

#[derive(Debug, FromRow, PartialEq, Eq)]
struct Run {
    outcome: String,
    result: Option<String>,
    scope: Option<String>,
    built_on_kept_sum_id: Option<i64>,
    increment_lines: Option<i64>,
    tail_lines: Option<i64>,
    sums_agree: Option<bool>,
}

#[derive(Debug, FromRow, PartialEq, Eq, Clone)]
struct Kept {
    kept_sum_id: i64,
    built_on_kept_sum_id: Option<i64>,
    root_kept_sum_id: Option<i64>,
    run_id: i64,
}

type Line<'a> = (&'a str, &'a str, i64);

struct Books {
    _warnings: WarningsOnFailure,
    postgres: Postgres,
    database: Database,
    slots: AtomicU64,
}

fn reader_of(database: &Database, failpoints: Arc<FailPointRegistry>) -> Arc<Reconciliations> {
    reader_in(support::business_zone(), database, failpoints)
}

fn reader_in(
    zone: BusinessZone,
    database: &Database,
    failpoints: Arc<FailPointRegistry>,
) -> Arc<Reconciliations> {
    reader_over(zone, database, reconciliation_pool(database, 3), failpoints)
}

fn reader_over(
    zone: BusinessZone,
    database: &Database,
    reads: sqlx::PgPool,
    failpoints: Arc<FailPointRegistry>,
) -> Arc<Reconciliations> {
    let metrics = Metrics::default();
    Arc::new(Reconciliations::new(
        PgReconciliations::new(
            database.pool().clone(),
            reads,
            "reader",
            LedgerGauges::new(&metrics),
            ReconciliationMetrics::new(&metrics),
            zone,
        )
        .with_failpoints(failpoints),
        ReconciliationTiming {
            every: Duration::from_secs(60 * 60),
            scheduled_budget: BUDGET,
            on_demand_budget: BUDGET,
            abandoned_after: Duration::from_secs(5),
            asked: ASKED_AT_ONCE,
        },
    ))
}

async fn a_slot(reader: &Reconciliations, slots: &AtomicU64, budget: Duration) -> Claim {
    loop {
        let every = Duration::from_secs(slots.fetch_add(1, Ordering::Relaxed));
        if let Some(claim) = reader.store().claim_slot(every, budget).await.unwrap() {
            return claim;
        }
    }
}

impl Books {
    async fn start() -> Self {
        Self::on(Postgres::start().await).await
    }

    async fn on(postgres: Postgres) -> Self {
        let warnings = WarningsOnFailure::default();
        let database = postgres.database().await;
        Self {
            _warnings: warnings,
            postgres,
            database,
            slots: AtomicU64::new(3600),
        }
    }

    fn reader(&self) -> Arc<Reconciliations> {
        self.reader_with(Arc::default())
    }

    fn reader_with(&self, failpoints: Arc<FailPointRegistry>) -> Arc<Reconciliations> {
        reader_of(&self.database, failpoints)
    }

    async fn slot(&self, reader: &Reconciliations, budget: Duration) -> Claim {
        a_slot(reader, &self.slots, budget).await
    }

    async fn read(&self, reader: &Reconciliations) -> (Claim, Read) {
        let claim = self.slot(reader, BUDGET).await;
        let read = reader.store().read(&claim).await.unwrap();
        (claim, read)
    }

    async fn finished(&self, reader: &Reconciliations, (claim, read): &(Claim, Read)) -> Run {
        let ended = reader.store().finish(claim, read).await.unwrap();
        assert!(
            matches!(ended, Ended::Kept(RunOutcome::Completed, _)),
            "{ended:?}"
        );
        self.run(claim.run_id).await
    }

    async fn reconciled(&self) -> Run {
        let reader = self.reader();
        let read = self.read(&reader).await;
        let run = self.finished(&reader, &read).await;
        reader.store().keep_the_sum(read.1).await;
        run
    }

    async fn asked(&self) -> Run {
        let reader = self.reader();
        let claim = reader.store().start(BUDGET).await.unwrap();
        let read = reader.store().read(&claim).await.unwrap();
        let read = (claim, read);
        let run = self.finished(&reader, &read).await;
        reader.store().keep_the_sum(read.1).await;
        run
    }

    async fn run(&self, run_id: i64) -> Run {
        sqlx::query_as(
            "SELECT outcome, result, scope, built_on_kept_sum_id, increment_lines, tail_lines, sums_agree \
             FROM ledger_reconciliation_run WHERE run_id = $1",
        )
        .bind(run_id)
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    async fn newest_run(&self) -> i64 {
        self.scalar("SELECT coalesce(max(run_id), 0) FROM ledger_reconciliation_run")
            .await
    }

    async fn kept(&self) -> Vec<Kept> {
        sqlx::query_as(
            "SELECT kept_sum_id, built_on_kept_sum_id, root_kept_sum_id, run_id FROM ledger_kept_sum \
             ORDER BY kept_sum_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn newest(&self) -> Kept {
        self.kept().await.last().cloned().expect("a kept sum")
    }

    async fn sql(&self, sql: impl Into<String>) {
        let mut owner = self.connected().await;
        sqlx::raw_sql(AssertSqlSafe(sql.into()))
            .execute(&mut owner)
            .await
            .unwrap();
    }

    async fn scalar<T>(&self, sql: &'static str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut owner = self.connected().await;
        sqlx::query_scalar(sql).fetch_one(&mut owner).await.unwrap()
    }

    async fn connected(&self) -> PgConnection {
        PgConnection::connect(&self.postgres.owner_url)
            .await
            .unwrap()
    }

    async fn posted(&self, key: &str, lines: &[Line<'_>]) {
        let mut connection = self.connected().await;
        post(&mut connection, key, lines).await;
    }

    async fn assert_kept_is_the_ledger(&self) {
        assert_eq!(self.scalar::<i64>(DIFFERS_FROM_THE_LEDGER).await, 0);
    }

    async fn does_not_agree(&self) -> Vec<(i64, i64)> {
        sqlx::query_as(
            "SELECT root_kept_sum_id, to_kept_sum_id FROM ledger_seal \
             WHERE checked_by = 'FULL_READING' AND NOT agrees ORDER BY seal_id",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn written_while_the_other_waits(
        &self,
        waits: &Reconciliations,
        first: Read,
        other: &Reconciliations,
        second: Read,
    ) {
        let mut holder = self.holding_the_accounts().await;
        let writes = tokio::spawn(waits.store().keep_the_sum(first));
        self.a_sum_waits_for_its_accounts().await;
        other.store().keep_the_sum(second).await;
        assert!(!writes.is_finished());
        said(&mut holder, "COMMIT").await;
        writes.await.unwrap();
    }

    async fn holding_the_accounts(&self) -> PgConnection {
        let mut holder = self.connected().await;
        said(
            &mut holder,
            "BEGIN; LOCK TABLE ledger_account_sum IN ACCESS EXCLUSIVE MODE",
        )
        .await;
        holder
    }

    async fn a_sum_waits_for_its_accounts(&self) {
        self.until(
            "the sum waits for its accounts",
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND relation = 'ledger_account_sum'::regclass)",
        )
        .await;
    }

    async fn until(&self, what: &str, sql: &'static str) {
        let seen_until = Instant::now() + SEEN_WITHIN;
        while !self.scalar::<bool>(sql).await {
            assert!(Instant::now() < seen_until, "{what}");
            sleep(Duration::from_millis(20)).await;
        }
    }
}

fn posting(key: &str, lines: &[Line<'_>]) -> String {
    dated(key, "now()", lines)
}

fn dated(key: &str, recorded_at: &str, lines: &[Line<'_>]) -> String {
    let mut sql = format!(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', {recorded_at}); "
    );
    for (kind, owner, amount) in lines {
        sql += &format!(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('{key}', '{kind}', '{owner}', {amount}); "
        );
        let credit = -amount;
        match *kind {
            "WALLET" => {
                sql += &format!(
                    "INSERT INTO wallet (balance, membership_id, aggregate_identifier) \
                     VALUES (greatest({credit}, 0), {owner}, 'wallet-{owner}') \
                     ON CONFLICT (membership_id) DO UPDATE SET balance = wallet.balance + {credit}; "
                );
            }
            "MERCHANT_PAYABLES" => {
                sql += &format!(
                    "INSERT INTO account_balance (account_type, account_owner, currency, booked, reserved) \
                     VALUES ('MERCHANT_PAYABLES', '{owner}', 'KRW', {credit}, 0) \
                     ON CONFLICT (account_type, account_owner, currency) \
                     DO UPDATE SET booked = account_balance.booked + {credit}; "
                );
            }
            _ => {}
        }
    }
    sql
}

async fn post(connection: &mut PgConnection, key: &str, lines: &[Line<'_>]) {
    said(connection, format!("BEGIN; {} COMMIT", posting(key, lines))).await;
}

async fn said(connection: &mut PgConnection, sql: impl Into<String>) {
    sqlx::raw_sql(AssertSqlSafe(sql.into()))
        .execute(connection)
        .await
        .unwrap();
}

fn agreed(increment_lines: i64, tail_lines: i64, built_on: i64) -> Run {
    Run {
        outcome: "COMPLETED".to_owned(),
        result: Some("PASS".to_owned()),
        scope: Some("CLEAN".to_owned()),
        built_on_kept_sum_id: Some(built_on),
        increment_lines: Some(increment_lines),
        tail_lines: Some(tail_lines),
        sums_agree: Some(true),
    }
}

fn read_whole() -> Run {
    Run {
        built_on_kept_sum_id: None,
        increment_lines: None,
        tail_lines: None,
        sums_agree: None,
        ..agreed(0, 0, 0)
    }
}

const TOP_UP: &[Line<'static>] = &[("BANK", "", 1000), ("WALLET", "7", -1000)];

struct Chance(u64);

impl Chance {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

fn some_entries(chance: &mut Chance, step: u64, base: u64, open: &mut Vec<String>) -> String {
    let amount = i64::try_from(chance.below(900) + 100).unwrap();
    let member = (base + chance.below(5)).to_string();
    let merchant = (base + 500 + chance.below(3)).to_string();
    let key = format!("entry-{base}-{step}");
    match chance.below(6) {
        0 => posting(&key, &[("BANK", "", amount), ("WALLET", &member, -amount)]),
        1 => {
            posting(
                &format!("{key}-top-up"),
                &[("BANK", "", amount), ("WALLET", &member, -amount)],
            ) + &posting(
                &key,
                &[
                    ("WALLET", &member, amount),
                    ("MERCHANT_PAYABLES", &merchant, 10 - amount),
                    ("FEE_REVENUE", "", -10),
                ],
            )
        }
        2 => {
            open.push(format!("{key}:{amount}:{member}"));
            posting(
                &key,
                &[
                    ("DIRECT_TOP_UP_CLEARING", &key, amount),
                    ("WALLET", &member, -amount),
                ],
            )
        }
        3 if !open.is_empty() => {
            let item = open.swap_remove(usize::try_from(chance.below(open.len() as u64)).unwrap());
            let (owner, rest) = item.split_once(':').unwrap();
            let amount: i64 = rest.split(':').next().unwrap().parse().unwrap();
            posting(
                &key,
                &[
                    ("BANK", "", amount),
                    ("DIRECT_TOP_UP_CLEARING", owner, -amount),
                ],
            )
        }
        4 => format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', now() - interval '1 day'); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
               ('{key}', 'BANK', '', {amount}, 'USD'), ('{key}', 'FEE_REVENUE', '', -{amount}, 'USD'); "
        ),
        _ => {
            posting(&key, &[("ADJUSTMENTS", "", amount), ("BANK", "", -amount)])
                + "SAVEPOINT inside; "
                + &posting(
                    &format!("{key}-inside"),
                    &[("BANK", "", amount), ("WALLET", &member, -amount)],
                )
                + "RELEASE SAVEPOINT inside; "
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_sum_with_what_came_since_is_the_whole_reading_at_any_moment_of_a_random_ledger() {
    let seed: u64 = asked("KEPT_SUM_SEED", 689);
    let mut chance = Chance(seed);
    let books = Books::start().await;
    let mut alone = books.connected().await;
    let mut slow = [books.connected().await, books.connected().await];
    let mut busy = [false, false];
    let mut open = Vec::new();
    assert_eq!(
        books.reconciled().await.result.as_deref(),
        Some("NOT_APPLICABLE")
    );
    let (mut read, mut moved) = (0, 0);
    let mut step = 0;
    while step < 220 || ((read <= 20 || moved <= 5) && step < 2000) {
        step += 1;
        match chance.below(10) {
            0..=4 => {
                let entries = some_entries(&mut chance, step, 1000, &mut open);
                said(&mut alone, format!("BEGIN; {entries} COMMIT")).await;
            }
            kind @ 5..=7 => {
                let place = usize::try_from(chance.below(2)).unwrap();
                if busy[place] && kind == 7 {
                    let ends = if chance.below(3) == 0 {
                        "ROLLBACK"
                    } else {
                        "COMMIT"
                    };
                    said(&mut slow[place], ends).await;
                    busy[place] = false;
                } else {
                    let base = 2000 + 1000 * place as u64;
                    let entries = some_entries(&mut chance, step, base, &mut Vec::new());
                    let begins = if busy[place] { "" } else { "BEGIN; " };
                    said(&mut slow[place], format!("{begins}{entries}")).await;
                    busy[place] = true;
                }
            }
            kind => {
                let before = books.kept().await.len();
                let reader = books.reader();
                let reading = books.read(&reader).await;
                let run = books.finished(&reader, &reading).await;
                assert_eq!(
                    (run.sums_agree, run.result.as_deref() == Some("MISMATCH")),
                    (Some(true), false),
                    "seed {seed} step {step} {run:?}"
                );
                if kind == 8 {
                    reader.store().keep_the_sum(reading.1).await;
                    moved += books.kept().await.len() - before;
                }
                books.assert_kept_is_the_ledger().await;
                read += 1;
            }
        }
    }
    assert!(read > 20 && moved > 5, "{read} readings, {moved} moves");
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_commit_is_counted_once_and_a_rolled_back_one_never() {
    let books = Books::start().await;
    books.posted("before", TOP_UP).await;
    assert_eq!(books.reconciled().await, read_whole());
    let root = books.newest().await;
    let mut late = books.connected().await;
    said(
        &mut late,
        format!(
            "BEGIN; {}",
            posting("late", &[("BANK", "", 30), ("WALLET", "8", -30)])
        ),
    )
    .await;
    books.posted("early", TOP_UP).await;

    assert_eq!(books.reconciled().await, agreed(0, 2, root.kept_sum_id));
    let held = books.newest().await;
    assert_eq!(held.built_on_kept_sum_id, Some(root.kept_sum_id));
    assert_eq!(books.reconciled().await, agreed(0, 2, held.kept_sum_id));
    assert_eq!(books.newest().await, held);

    said(&mut late, "COMMIT").await;
    assert_eq!(books.reconciled().await, agreed(4, 0, held.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
    let after = books.newest().await;
    said(
        &mut late,
        format!("BEGIN; {} ROLLBACK", posting("never", TOP_UP)),
    )
    .await;

    assert_eq!(books.reconciled().await, agreed(0, 0, after.kept_sum_id));
    assert_ne!(books.newest().await, after);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_from_before_the_transaction_ids_are_in_the_root_and_in_no_increment() {
    let postgres = Postgres::start_unmigrated().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres.migrations().run_to(55, &mut owner).await.unwrap();
    said(
        &mut owner,
        posting("old", &[("BANK", "", 70), ("WALLET", "7", -70)]),
    )
    .await;
    postgres.migrations().run(&mut owner).await.unwrap();
    postgres.handed_to_the_owner().await;
    let books = Books::on(postgres).await;
    assert!(
        books
            .scalar::<bool>("SELECT bool_and(posting_xid IS NULL) FROM ledger_line")
            .await
    );

    assert_eq!(books.reconciled().await, read_whole());

    let root = books.newest().await;
    books.assert_kept_is_the_ledger().await;
    books.posted("new", TOP_UP).await;
    assert_eq!(books.reconciled().await, agreed(2, 0, root.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prepared_transaction_or_one_of_another_database_holds_the_boundary_and_not_the_answer() {
    let books = Books::on(Postgres::start_with_prepared_transactions().await).await;
    books.posted("before", TOP_UP).await;
    books.reconciled().await;
    let mut connection = books.connected().await;
    said(
        &mut connection,
        format!(
            "BEGIN; {} PREPARE TRANSACTION 'pinned'",
            posting("prepared", &[("BANK", "", 5), ("WALLET", "8", -5)])
        ),
    )
    .await;
    books.reconciled().await;
    let held = books.newest().await;
    books.posted("meanwhile", TOP_UP).await;

    assert_eq!(books.reconciled().await, agreed(0, 2, held.kept_sum_id));
    assert_eq!(books.newest().await, held);
    said(&mut connection, "COMMIT PREPARED 'pinned'").await;
    assert_eq!(books.reconciled().await, agreed(4, 0, held.kept_sum_id));
    books.assert_kept_is_the_ledger().await;

    let (server, _) = books.postgres.owner_url.rsplit_once('/').unwrap();
    let mut elsewhere = PgConnection::connect(&format!("{server}/banking"))
        .await
        .unwrap();
    said(&mut elsewhere, "BEGIN; SELECT pg_current_xact_id()").await;
    books.reconciled().await;
    let held = books.newest().await;
    books.posted("beside-another", TOP_UP).await;
    assert_eq!(books.reconciled().await, agreed(0, 2, held.kept_sum_id));
    assert_eq!(books.newest().await, held);
    said(&mut elsewhere, "COMMIT").await;
    assert_eq!(books.reconciled().await, agreed(2, 0, held.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_of_one_transaction_and_of_its_savepoints_move_together() {
    let books = Books::start().await;
    books.posted("before", TOP_UP).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql(format!(
            "BEGIN; {} SAVEPOINT kept; {} RELEASE kept; SAVEPOINT gone; {} ROLLBACK TO gone; {} COMMIT",
            posting("one", TOP_UP),
            posting("two", TOP_UP),
            posting("three", TOP_UP),
            posting("four", TOP_UP),
        ))
        .await;

    assert_eq!(books.reconciled().await, agreed(6, 0, root.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
}

const PLANTED: &[(&str, &str, &str, &str)] = &[
    (
        "JOURNAL_NOT_ZERO",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES ('planted', 'BANK', '', 9)",
        "DELETE FROM ledger_line WHERE entry_key = 'planted'; DELETE FROM ledger_entry WHERE entry_key = 'planted'",
        "GLOBAL",
    ),
    (
        "UNBALANCED_ENTRY",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()), ('planted-2', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
           ('planted', 'BANK', '', 9), ('planted-2', 'BANK', '', -9)",
        "DELETE FROM ledger_line WHERE entry_key LIKE 'planted%'; \
         DELETE FROM ledger_entry WHERE entry_key LIKE 'planted%'",
        "GLOBAL",
    ),
    (
        "EMPTY_ENTRY",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now())",
        "DELETE FROM ledger_entry WHERE entry_key = 'planted'",
        "GLOBAL",
    ),
    (
        "UNKNOWN_ACCOUNT_TYPE",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
           ('planted', 'MYSTERY', '', 9), ('planted', 'MYSTERY', '', -9)",
        "DELETE FROM ledger_line WHERE entry_key = 'planted'; DELETE FROM ledger_entry WHERE entry_key = 'planted'",
        "GLOBAL",
    ),
    (
        "DIFFERENCE_NOT_ZERO",
        "UPDATE wallet SET balance = balance + 9 WHERE membership_id = 9",
        "UPDATE wallet SET balance = balance - 9 WHERE membership_id = 9",
        "GLOBAL",
    ),
    (
        "WALLET_DIFFERS",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
           ('planted', 'BANK', '', 9), ('planted', 'WALLET', '7', -9); \
         UPDATE wallet SET balance = balance + 9 WHERE membership_id = 9",
        "DELETE FROM ledger_line WHERE entry_key = 'planted'; DELETE FROM ledger_entry WHERE entry_key = 'planted'; \
         UPDATE wallet SET balance = balance - 9 WHERE membership_id = 9",
        "GLOBAL",
    ),
    (
        "ACCOUNT_BALANCE_DIFFERS",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
           ('planted', 'BANK', '', 9), ('planted', 'MERCHANT_PAYABLES', '42', -9); \
         UPDATE account_balance SET booked = booked + 9 WHERE account_owner = '43'",
        "DELETE FROM ledger_line WHERE entry_key = 'planted'; DELETE FROM ledger_entry WHERE entry_key = 'planted'; \
         UPDATE account_balance SET booked = booked - 9 WHERE account_owner = '43'",
        "MERCHANT_ONLY",
    ),
    (
        "RESERVED_DIFFERS",
        "UPDATE wallet SET reserved = reserved + 9 WHERE membership_id = 9",
        "UPDATE wallet SET reserved = reserved - 9 WHERE membership_id = 9",
        "CLEAN",
    ),
    (
        "BANK_CLAIMS_DIFFER",
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('planted', now()); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
           ('planted', 'PAID_AHEAD_OF_BANK', 'asked', 9), ('planted', 'BANK', '', -9)",
        "DELETE FROM ledger_line WHERE entry_key = 'planted'; DELETE FROM ledger_entry WHERE entry_key = 'planted'",
        "CLEAN",
    ),
];

const PAID: &[Line<'static>] = &[
    ("BANK", "", 3000),
    ("WALLET", "7", -1000),
    ("WALLET", "9", -1000),
    ("MERCHANT_PAYABLES", "42", -500),
    ("MERCHANT_PAYABLES", "43", -500),
];

#[tokio::test(flavor = "multi_thread")]
async fn each_finding_planted_after_the_kept_sum_is_found_by_both_ways() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    for in_the_tail in [false, true] {
        for (invariant, planted, undone, scope) in PLANTED {
            let mut holder = books.connected().await;
            if in_the_tail {
                said(&mut holder, "BEGIN; SELECT pg_current_xact_id()").await;
            }
            let before = books.newest().await;
            books.sql(format!("BEGIN; {planted}; COMMIT")).await;

            let run = books.reconciled().await;

            assert_eq!(
                (run.sums_agree, run.scope.as_deref()),
                (Some(true), Some(*scope)),
                "{invariant} in the tail {in_the_tail} {run:?}"
            );
            let found: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM ledger_reconciliation_finding \
                 WHERE run_id = (SELECT max(run_id) FROM ledger_reconciliation_run) AND invariant = $1)",
            )
            .bind(invariant)
            .fetch_one(books.database.pool())
            .await
            .unwrap();
            assert!(found, "{invariant}");
            let in_the_journal = [
                "JOURNAL_NOT_ZERO",
                "UNBALANCED_ENTRY",
                "EMPTY_ENTRY",
                "UNKNOWN_ACCOUNT_TYPE",
            ];
            if in_the_journal.contains(invariant) {
                assert_eq!(books.newest().await, before, "{invariant}");
            } else {
                assert_ne!(books.newest().await, before, "{invariant}");
            }
            if in_the_tail {
                said(&mut holder, "COMMIT").await;
            }
            if books.newest().await != before && !in_the_tail && undone.contains("ledger_line") {
                books
                    .sql(
                        "DELETE FROM ledger_account_sum; UPDATE payout_control SET incarnation = gen_random_uuid()",
                    )
                    .await;
            }
            books.sql(format!("BEGIN; {undone}; COMMIT")).await;
            books.reconciled().await;
            books.assert_kept_is_the_ledger().await;
        }
    }
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_below_the_boundary_that_is_changed_is_found_by_the_whole_reading_alone() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql(
            "UPDATE ledger_line SET amount = amount + 9 WHERE entry_key = 'before' AND account_type = 'BANK'",
        )
        .await;

    let (run, log) = logged(books.reconciled()).await;

    assert_eq!(
        (run.result.as_deref(), run.sums_agree),
        (Some("MISMATCH"), Some(false))
    );
    for named in ["totals", "unbalanced entries", "findings"] {
        assert!(log.text().contains(named), "{named}: {}", log.text());
    }
    assert_eq!(
        books.does_not_agree().await,
        [(root.kept_sum_id, root.kept_sum_id)]
    );
    assert_eq!(books.kept().await, [root]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_entry_holds_the_sum_until_the_line_that_mends_it_is_below_the_boundary() {
    let books = Books::start().await;
    books.posted("before", TOP_UP).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql(
            "BEGIN; INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('before', 'BANK', '', 9); COMMIT",
        )
        .await;
    for _ in 0..2 {
        let broken = books.reconciled().await;
        assert_eq!(
            (
                broken.result.as_deref(),
                broken.sums_agree,
                broken.increment_lines
            ),
            (Some("MISMATCH"), Some(true), Some(1))
        );
        assert_eq!(books.newest().await, root);
    }
    let mut holder = books.connected().await;
    said(&mut holder, "BEGIN; SELECT pg_current_xact_id()").await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('before', 'ADJUSTMENTS', '', -9)",
        )
        .await;

    assert_eq!(books.reconciled().await, agreed(1, 1, root.kept_sum_id));
    assert_eq!(books.newest().await, root);

    said(&mut holder, "COMMIT").await;
    assert_eq!(books.reconciled().await, agreed(2, 0, root.kept_sum_id));
    assert_ne!(books.newest().await, root);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_root_is_written_over_a_broken_journal_or_half_an_entry() {
    let books = Books::start().await;
    books.posted("before", TOP_UP).await;
    books
        .sql("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('hollow', now())")
        .await;
    assert_eq!(books.reconciled().await.result.as_deref(), Some("MISMATCH"));
    assert_eq!(books.kept().await, []);
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('hollow', 'BANK', '', 9)",
        )
        .await;
    let mut holder = books.connected().await;
    said(&mut holder, "BEGIN; SELECT pg_current_xact_id()").await;
    books
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
             VALUES ('hollow', 'ADJUSTMENTS', '', -9)",
        )
        .await;
    assert_eq!(books.reconciled().await, read_whole());
    assert_eq!(books.kept().await, []);
    said(&mut holder, "COMMIT").await;

    assert_eq!(books.reconciled().await, read_whole());

    assert_eq!(books.kept().await.len(), 1);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merchants_that_differ_set_one_scope_both_ways_and_do_not_hold_the_sum() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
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
        for _ in 0..2 {
            let before = books.newest().await;
            books
                .posted(&format!("day-{}", before.kept_sum_id), TOP_UP)
                .await;

            let run = books.reconciled().await;

            assert_eq!(
                (run.scope.as_deref(), run.sums_agree, run.increment_lines),
                (Some(scope), Some(true), Some(2)),
                "{merchants}"
            );
            assert_eq!(
                books.newest().await.built_on_kept_sum_id,
                Some(before.kept_sum_id)
            );
        }
    }
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_opens_again_is_as_old_as_its_last_opening_in_the_kept_sum() {
    let books = Books::start().await;
    let opened = |key: &str, days: i64, amount: i64| {
        format!(
            "BEGIN; {} COMMIT",
            dated(
                key,
                &format!("date_trunc('day', now()) - interval '{days} days'"),
                &[
                    ("DIRECT_TOP_UP_CLEARING", "item", amount),
                    ("BANK", "", -amount)
                ]
            )
        )
    };
    let in_the_sum = "SELECT coalesce((SELECT (extract(epoch FROM date_trunc('day', now()) - opened_at) / 86400)::bigint \
         FROM ledger_account_sum), -1)";
    let counted = "SELECT open_items FROM ledger_reconciliation_total \
         WHERE account_type = 'DIRECT_TOP_UP_CLEARING' ORDER BY run_id DESC LIMIT 1";
    books.reconciled().await;
    for (key, days, amount, age, items) in [
        ("opens", 9, 50, 9, 1),
        ("grows", 8, 20, 9, 1),
        ("closes", 7, -70, -1, 0),
        ("opens-again", 3, 50, 3, 1),
    ] {
        books.sql(opened(key, days, amount)).await;

        let run = books.reconciled().await;

        assert_eq!(run.sums_agree, Some(true), "{key} {run:?}");
        assert_eq!(books.scalar::<i64>(in_the_sum).await, age, "{key}");
        assert_eq!(books.scalar::<i64>(counted).await, items, "{key}");
    }
    assert!(
        books
            .scalar::<bool>(
                "SELECT oldest_item_age_seconds >= 9 * 86400 FROM ledger_reconciliation_total \
                 WHERE account_type = 'DIRECT_TOP_UP_CLEARING' ORDER BY run_id DESC LIMIT 1",
            )
            .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_wallets_that_change_by_amounts_that_cancel_throw_the_sum_away() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books
        .sql("UPDATE wallet SET balance = balance + CASE membership_id WHEN 7 THEN 5 ELSE -5 END")
        .await;

    let run = books.reconciled().await;

    assert_eq!(
        (run.result.as_deref(), run.sums_agree),
        (Some("MISMATCH"), Some(false))
    );
    assert_eq!(
        books.does_not_agree().await,
        [(root.kept_sum_id, root.kept_sum_id)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_is_wrong_changes_no_answer_is_thrown_away_and_is_built_again() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.posted("moved", TOP_UP).await;
    books.reconciled().await;
    for tampered in [
        "UPDATE ledger_reconciliation_total SET kept_total = kept_total + CASE account_type WHEN 'BANK' THEN 1 ELSE -1 END \
         WHERE run_id = (SELECT max(run_id) FROM ledger_kept_sum) AND account_type IN ('BANK', 'WALLET')",
        "UPDATE ledger_account_sum SET total = total - 1 WHERE account_owner = '42'",
        "UPDATE ledger_kept_sum SET entries = entries + 1",
    ] {
        let before = books.kept().await;
        let root = before.last().unwrap();
        books.sql(tampered).await;

        let run = books.reconciled().await;

        assert_eq!(
            (run.result.as_deref(), run.scope.as_deref(), run.sums_agree),
            (Some("PASS"), Some("CLEAN"), Some(false)),
            "{tampered}"
        );
        assert_eq!(books.kept().await, before);
        assert_eq!(
            books.does_not_agree().await.last(),
            Some(&(
                root.root_kept_sum_id.unwrap_or(root.kept_sum_id),
                root.kept_sum_id
            ))
        );

        assert_eq!(books.reconciled().await, read_whole());

        let after = books.kept().await;
        assert_eq!(after[..before.len()], before);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after.last().unwrap().root_kept_sum_id, None);
        books.assert_kept_is_the_ledger().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_did_not_agree_is_not_used_when_its_seal_was_not_written() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.sql("UPDATE ledger_kept_sum SET entries = 77").await;
    let reader = books.reader();
    let read = books.read(&reader).await;
    assert_eq!(books.finished(&reader, &read).await.sums_agree, Some(false));
    assert_eq!(books.does_not_agree().await, []);

    assert_eq!(books.reconciled().await, read_whole());

    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_an_earlier_claimed_run_found_wrong_is_not_used_when_its_seal_was_not_written() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    let reader = books.reader();
    let claimed_first = books.slot(&reader, BUDGET).await;
    books.asked().await;
    let root = books.newest().await;
    assert!(claimed_first.run_id < root.run_id);
    books.sql("UPDATE ledger_kept_sum SET entries = 77").await;
    let read = reader.store().read(&claimed_first).await.unwrap();
    let run = books.finished(&reader, &(claimed_first, read)).await;
    assert_eq!(
        (run.built_on_kept_sum_id, run.sums_agree),
        (Some(root.kept_sum_id), Some(false))
    );
    assert_eq!(books.does_not_agree().await, []);

    assert_eq!(books.reconciled().await, read_whole());

    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wallets_whose_currencies_together_leave_the_range_of_one_amount_are_compared() {
    let books = Books::start().await;
    books
        .sql(
            "BEGIN; INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('large-KRW', now()), ('large-USD', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
             SELECT 'large-' || currency, account_type, account_owner, amount, currency \
             FROM (VALUES ('KRW'), ('USD')) currencies (currency), \
               (VALUES ('BANK', '', 6000000000000000000), ('WALLET', '7', -6000000000000000000)) \
                 lines (account_type, account_owner, amount); COMMIT",
        )
        .await;
    assert_eq!(books.reconciled().await.sums_agree, None);

    let run = books.reconciled().await;

    assert_eq!(
        (run.result.as_deref(), run.sums_agree),
        (Some("MISMATCH"), Some(true))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn readings_that_saw_one_sum_move_it_once_and_a_late_one_moves_nothing() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.posted("moved", TOP_UP).await;
    let (one, other) = (books.reader(), books.reader());
    let first = books.read(&one).await;
    books.posted("between", TOP_UP).await;
    let second = books.read(&other).await;
    let late = books.read(&other).await;
    for read in [&first, &second, &late] {
        assert_eq!(books.finished(&one, read).await.sums_agree, Some(true));
    }

    books
        .written_while_the_other_waits(&one, first.1.clone(), &other, second.1.clone())
        .await;

    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
    for again in [first.1, second.1] {
        one.store().keep_the_sum(again).await;
    }
    assert_eq!(books.kept().await.len(), 2);
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books.reconciled().await;
    let rebuilt = books.kept().await;
    assert_eq!(rebuilt.len(), 3);
    other.store().keep_the_sum(late.1).await;
    assert_eq!(books.kept().await, rebuilt);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn readings_that_saw_no_sum_write_one_root() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    let (one, other) = (books.reader(), books.reader());
    let first = books.read(&one).await;
    books.posted("between", TOP_UP).await;
    let second = books.read(&other).await;
    for read in [&first, &second] {
        assert_eq!(books.finished(&one, read).await, read_whole());
    }

    books
        .written_while_the_other_waits(&one, first.1.clone(), &other, second.1.clone())
        .await;
    one.store().keep_the_sum(first.1).await;
    other.store().keep_the_sum(second.1).await;

    assert_eq!(books.kept().await.len(), 1);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_dies_while_it_writes_a_sum_leaves_the_sum_and_its_accounts_as_they_were()
{
    let books = Books::start().await;
    books.posted("before", PAID).await;
    for (failpoint, root) in [
        (SUM_AFTER_ITS_ROW, true),
        (SUM_AFTER_ITS_ACCOUNTS_ARE_EMPTIED, true),
        (SUM_BEFORE_COMMIT, true),
        (SUM_AFTER_ITS_ROW, false),
        (SUM_BEFORE_COMMIT, false),
    ] {
        if root {
            books
                .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
                .await;
        }
        books.posted(&format!("{failpoint}-{root}"), TOP_UP).await;
        let accounts = "SELECT coalesce(sum(total), 0)::bigint FROM ledger_account_sum";
        let before = (books.kept().await, books.scalar::<i64>(accounts).await);
        let failpoints = Arc::new(FailPointRegistry::default());
        fail_parallel::cfg(failpoints.clone(), failpoint, "panic").unwrap();
        let dying = books.reader_with(failpoints);
        let read = books.read(&dying).await;
        books.finished(&dying, &read).await;

        let died = tokio::spawn(dying.store().keep_the_sum(read.1)).await;

        assert!(died.unwrap_err().is_panic(), "{failpoint} {root}");
        assert_eq!(
            (books.kept().await, books.scalar::<i64>(accounts).await),
            before,
            "{failpoint} {root}"
        );
        let run = books.reconciled().await;
        assert_eq!(run.sums_agree, (!root).then_some(true));
        assert_eq!(books.kept().await.len(), before.0.len() + 1);
        books.assert_kept_is_the_ledger().await;
    }
}

const PROCESS: &str = "a_process_that_writes_a_sum_until_a_test_ends_it";
const SLOTS_OF_THE_PROCESS: u64 = 7200;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started and ended by the test of a process that ends while it writes a sum"]
async fn a_process_that_writes_a_sum_until_a_test_ends_it() {
    let database = Database::connect(
        &asked(DATABASE_OF_THE_PROCESS, String::new()),
        None,
        &Metrics::default(),
    )
    .await
    .unwrap();
    let reader = reader_of(&database, Arc::default());
    let claim = a_slot(&reader, &AtomicU64::new(SLOTS_OF_THE_PROCESS), BUDGET).await;
    let read = reader.store().read(&claim).await.unwrap();
    reader.store().finish(&claim, &read).await.unwrap();
    tokio::spawn(reader.store().keep_the_sum(read));
    serves_until_it_is_killed(&[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_is_killed_while_it_writes_a_sum_leaves_the_sum_with_its_accounts() {
    for (root, table, change, boundary) in [
        (true, "ledger_kept_sum", "INSERT", Boundary::Before),
        (true, "ledger_account_sum", "INSERT", Boundary::Before),
        (true, "ledger_kept_sum", "INSERT", Boundary::InCommit),
        (false, "ledger_kept_sum", "INSERT", Boundary::Before),
        (false, "ledger_account_sum", "UPDATE", Boundary::Before),
        (false, "ledger_kept_sum", "INSERT", Boundary::InCommit),
    ] {
        let case = format!("{root} {table} {boundary:?}");
        let books = Books::start().await;
        books.posted("before", PAID).await;
        if !root {
            books.reconciled().await;
            books.posted("moved", TOP_UP).await;
        }
        let before = books.kept().await.len();
        let owner = books.postgres.owner().await;
        let paused = Paused::on(&owner, &books.postgres.owner_url, table, change, boundary)
            .await
            .unwrap();
        let process = Process::started(PROCESS, &books.postgres.url, boundary).await;
        let session = paused.reached().await;
        process.killed().await;
        paused.lifted_until_the_session_is_gone(session).await;

        let written = books.kept().await.len() - before;
        match boundary {
            Boundary::InCommit => assert!(written <= 1, "{case}"),
            Boundary::Before | Boundary::Committed => assert_eq!(written, 0, "{case}"),
        }
        if before + written > 0 {
            books.assert_kept_is_the_ledger().await;
        }
        assert_ne!(books.reconciled().await.sums_agree, Some(false), "{case}");
        books.assert_kept_is_the_ledger().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sum_that_is_written_holds_neither_the_control_nor_the_usage_of_the_payouts() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.posted("moved", TOP_UP).await;
    let reader = books.reader();
    let read = books.read(&reader).await;
    books.finished(&reader, &read).await;
    let mut holder = books.holding_the_accounts().await;
    let writes = tokio::spawn(reader.store().keep_the_sum(read.1));
    books.a_sum_waits_for_its_accounts().await;

    books
        .sql(
            "BEGIN; SELECT 1 FROM payout_control FOR UPDATE NOWAIT; SELECT 1 FROM payout_usage FOR UPDATE NOWAIT; COMMIT",
        )
        .await;

    said(&mut holder, "COMMIT").await;
    writes.await.unwrap();
    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_comparison_that_fails_or_takes_too_long_leaves_the_whole_reading_as_it_is() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let root = books.newest().await;
    books.posted("moved", TOP_UP).await;
    books
        .sql(format!(
            "REVOKE SELECT ON ledger_account_sum FROM {SERVICE}"
        ))
        .await;

    let (run, log) = logged(books.reconciled()).await;

    assert_eq!(run, read_whole());
    assert!(
        log.text()
            .contains("permission denied for table ledger_account_sum"),
        "{}",
        log.text()
    );
    books
        .sql(format!("GRANT SELECT ON ledger_account_sum TO {SERVICE}"))
        .await;
    for table in ["ledger_account_sum", "ledger_kept_sum"] {
        let reader = books.reader();
        let claim = books.slot(&reader, Duration::from_secs(16)).await;
        let mut holder = books.connected().await;
        said(
            &mut holder,
            format!("BEGIN; LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"),
        )
        .await;

        let read = reader.store().read(&claim).await.unwrap();

        said(&mut holder, "COMMIT").await;
        assert_eq!(
            books.finished(&reader, &(claim, read)).await,
            read_whole(),
            "{table}"
        );
    }
    assert_eq!(books.kept().await, std::slice::from_ref(&root));
    assert_eq!(books.reconciled().await, agreed(2, 0, root.kept_sum_id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_looks_for_half_an_entry_in_what_came_in_and_not_in_the_whole_ledger() {
    let books = Books::on(Postgres::start_with_statements_timed().await).await;
    books.sql(many_entries("before", LINES_MANY / 2)).await;
    books.reconciled().await;
    books.sql(many_entries("moved", LINES_MANY / 20)).await;
    books.sql("SELECT pg_stat_statements_reset()").await;

    assert_eq!(books.reconciled().await.sums_agree, Some(true));

    let pages: i64 = books
        .scalar(
            "SELECT sum(shared_blks_hit + shared_blks_read)::bigint FROM pg_stat_statements \
             WHERE query LIKE '%GROUP BY entry_key, currency HAVING sum(amount) <> $%' \
               AND query NOT LIKE 'WITH %' AND query NOT LIKE '%pg_stat_statements%'",
        )
        .await;
    assert!(pages < LINES_MANY / 100, "{pages} pages");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_statement_over_the_kept_sum_keeps_one_plan_for_every_increment() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    let reads = reconciliation_pool(&books.database, 1);
    let reader = reader_over(
        support::business_zone(),
        &books.database,
        reads.clone(),
        Arc::default(),
    );
    for number in 0..12 {
        books.posted(&format!("moved-{number}"), TOP_UP).await;
        let read = books.read(&reader).await;
        books.finished(&reader, &read).await;
        reader.store().keep_the_sum(read.1).await;
    }

    let (planned_each_time, planned_once): (i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(custom_plans), 0)::bigint, coalesce(sum(generic_plans), 0)::bigint \
         FROM pg_prepared_statements \
         WHERE statement LIKE '%posting_xid >= %' AND statement NOT LIKE '%pg_prepared_statements%'",
    )
    .fetch_one(&reads)
    .await
    .unwrap();

    assert!(
        planned_each_time >= 12 && planned_once == 0,
        "{planned_each_time} and {planned_once}"
    );
}

#[test]
fn a_whole_reading_that_ends_late_keeps_the_time_to_be_kept_and_reads_no_sum() {
    for reason in [RunReason::Scheduled, RunReason::OnDemand] {
        for left in [0, 1, 1999, 2000] {
            assert_eq!(time_beside(reason, Duration::from_millis(left)), None);
        }
    }
    let left = Duration::from_secs(10);
    assert_eq!(
        time_beside(RunReason::Scheduled, left),
        Some(Duration::from_secs(4))
    );
    assert_eq!(
        time_beside(RunReason::OnDemand, left),
        Some(Duration::from_secs(2))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reading_that_was_asked_for_moves_nothing_and_writes_a_root_when_no_sum_serves() {
    let books = Books::start().await;
    books.posted("before", PAID).await;

    assert_eq!(books.asked().await, read_whole());

    let root = books.newest().await;
    books.assert_kept_is_the_ledger().await;
    books.posted("moved", TOP_UP).await;
    assert_eq!(
        books.asked().await,
        Run {
            sums_agree: None,
            ..agreed(2, 0, root.kept_sum_id)
        }
    );
    assert_eq!(books.kept().await, std::slice::from_ref(&root));
    assert_eq!(books.reconciled().await, agreed(2, 0, root.kept_sum_id));
    assert_eq!(books.kept().await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slot_and_the_answer_of_a_request_keep_the_sum_by_themselves() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    let read = books
        .reader()
        .read_now(Freshness::Strict, Instant::now() + BUDGET * 3)
        .await
        .unwrap();
    assert_eq!(read.result, ControlResult::Pass);
    books
        .until(
            "the answered request writes a root",
            "SELECT EXISTS (SELECT 1 FROM ledger_kept_sum)",
        )
        .await;
    books.posted("moved", TOP_UP).await;

    let ended = books.reader().run_slot().await.unwrap();

    assert_eq!(
        ended,
        Some(Ended::Kept(RunOutcome::Completed, ControlResult::Pass))
    );
    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_incarnation_or_version_of_the_algorithm_builds_the_sum_again() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    for changed in [
        "UPDATE payout_control SET incarnation = gen_random_uuid()",
        "UPDATE ledger_kept_sum SET algorithm_version = 2 WHERE root_kept_sum_id IS NULL",
        "UPDATE ledger_kept_sum SET system_identifier = '1' WHERE root_kept_sum_id IS NULL",
        "UPDATE ledger_kept_sum SET timeline = 77 WHERE root_kept_sum_id IS NULL",
    ] {
        let before = books.kept().await.len();
        books.sql(changed).await;
        assert_eq!(books.reconciled().await, read_whole(), "{changed}");
        assert_eq!(books.kept().await.len(), before + 1, "{changed}");
        books.assert_kept_is_the_ledger().await;
    }
    assert_eq!(books.does_not_agree().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_on_another_timeline_builds_the_sum_again() {
    let books = Books::start().await;
    books.posted("before", PAID).await;
    books.reconciled().await;
    books.posted("moved", TOP_UP).await;
    books
        .sql("ALTER SYSTEM SET restore_command = 'false'")
        .await;
    let timeline = "SELECT timeline_id::bigint FROM pg_control_checkpoint()";
    let before: i64 = books.scalar(timeline).await;
    let Books { postgres, .. } = books;
    let mut signalled = postgres
        .container
        .exec(testcontainers::core::ExecCommand::new([
            "sh",
            "-c",
            "touch \"$PGDATA/recovery.signal\" && chown postgres \"$PGDATA/recovery.signal\"",
        ]))
        .await
        .unwrap();
    assert_eq!(signalled.stderr_to_vec().await.unwrap(), b"");
    assert_eq!(signalled.exit_code().await.unwrap(), Some(0));
    postgres.container.stop().await.unwrap();
    postgres.container.start().await.unwrap();
    let up_until = Instant::now() + SEEN_WITHIN;
    while PgConnection::connect(&postgres.owner_url).await.is_err() {
        assert!(Instant::now() < up_until, "the server did not come back");
        sleep(Duration::from_millis(50)).await;
    }
    let books = Books::on(postgres).await;
    books.sql("CHECKPOINT").await;
    books
        .until(
            "the server is on another timeline",
            "SELECT NOT pg_is_in_recovery() AND timeline_id > 1 FROM pg_control_checkpoint()",
        )
        .await;
    assert!(books.scalar::<i64>(timeline).await > before);

    assert_eq!(books.reconciled().await, read_whole());

    assert_eq!(books.newest().await.root_kept_sum_id, None);
    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;
}

const IDS_ARE_USED_UP: &str = "DO $$ BEGIN FOR spent IN 1..$COUNT LOOP \
     PERFORM pg_current_xact_id(); COMMIT; END LOOP; END $$";

async fn moved_to_another_server(reads_the_system: bool) -> (Books, i64) {
    let from = Books::start().await;
    if !reads_the_system {
        from.sql(
            "REVOKE EXECUTE ON FUNCTION pg_control_system() FROM PUBLIC; \
             REVOKE EXECUTE ON FUNCTION pg_control_checkpoint() FROM PUBLIC",
        )
        .await;
    }
    from.sql(IDS_ARE_USED_UP.replace("$COUNT", "6000")).await;
    from.posted("before", PAID).await;
    from.reconciled().await;
    let boundary = from
        .scalar("SELECT max(snapshot_xmin) FROM ledger_reconciliation_run")
        .await;
    let to = Postgres::start_unmigrated().await;
    let address = from
        .postgres
        .container
        .get_bridge_ip_address()
        .await
        .unwrap();
    let copies = format!(
        "pg_dump -h {address} -U jaypay -d money | psql -q -v ON_ERROR_STOP=1 -U jaypay -d money"
    );
    let mut copied = to
        .container
        .exec(testcontainers::core::ExecCommand::new([
            "sh", "-c", &copies,
        ]))
        .await
        .unwrap();
    let complaint = String::from_utf8(copied.stderr_to_vec().await.unwrap()).unwrap();
    assert_eq!(copied.exit_code().await.unwrap(), Some(0), "{complaint}");
    assert_eq!(complaint, "");
    let to = Books::on(to).await;
    if !reads_the_system {
        to.sql(
            "REVOKE EXECUTE ON FUNCTION pg_control_system() FROM PUBLIC; \
             REVOKE EXECUTE ON FUNCTION pg_control_checkpoint() FROM PUBLIC",
        )
        .await;
    }
    (to, boundary)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_loaded_into_another_server_is_summed_again_and_each_line_of_it_moves_once() {
    let (books, boundary) = moved_to_another_server(true).await;
    let here: i64 = books
        .scalar("SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint")
        .await;
    assert!(here < boundary, "{here} {boundary}");
    books.posted("new", TOP_UP).await;

    assert_eq!(books.reconciled().await, read_whole());

    let root = books.newest().await;
    assert_eq!((root.root_kept_sum_id, books.kept().await.len()), (None, 2));
    books.assert_kept_is_the_ledger().await;
    books.posted("newer", TOP_UP).await;
    assert_eq!(books.reconciled().await, agreed(2, 5, root.kept_sum_id));
    let before = books.newest().await;
    books.sql(IDS_ARE_USED_UP.replace("$COUNT", "9000")).await;
    assert_eq!(books.reconciled().await, agreed(5, 0, before.kept_sum_id));
    let after = books.newest().await;
    assert_eq!(books.reconciled().await, agreed(0, 0, after.kept_sum_id));
    books.assert_kept_is_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cannot_be_told_apart_is_known_by_its_ids_only_until_they_pass_the_boundary()
{
    let (books, _) = moved_to_another_server(false).await;
    books.posted("new", TOP_UP).await;
    books.sql(IDS_ARE_USED_UP.replace("$COUNT", "9000")).await;
    let missed = books.reconciled().await;
    assert_eq!(
        (missed.result.as_deref(), missed.sums_agree),
        (Some("PASS"), Some(false))
    );

    let (books, _) = moved_to_another_server(false).await;
    books.posted("new", TOP_UP).await;
    assert_eq!(books.reconciled().await, read_whole());
    assert_eq!(books.kept().await.len(), 2);
    books.assert_kept_is_the_ledger().await;

    let (books, _) = moved_to_another_server(false).await;
    books.posted("new", TOP_UP).await;
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    books.sql(IDS_ARE_USED_UP.replace("$COUNT", "9000")).await;
    assert_eq!(books.reconciled().await, read_whole());
    books.assert_kept_is_the_ledger().await;
}
