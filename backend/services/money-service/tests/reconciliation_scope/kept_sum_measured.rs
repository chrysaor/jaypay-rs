use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use money_service::{
    SCHEDULED_RECONCILIATION_BUDGET,
    application::{A_DAY_IS_SEALED_WITHIN, Claim, Ended, Read, ReconciliationBooks},
    domain::RunOutcome,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use super::*;

const OF_THE_WHOLE_LEDGER: &str = "whole";
const OF_THE_SUM: &str = "sum";
const OF_THE_MOVE: &str = "move";
const OF_A_WRITTEN_SUM: &str = "written";
const OF_A_SEAL: &str = "seal";
const OF_NEITHER: &str = "other";

const STATEMENTS: [(&str, &str, [&str; 2]); 27] = [
    (
        OF_A_WRITTEN_SUM,
        "accounts_filled",
        ["INSERT INTO ledger_account_sum", ""],
    ),
    (
        OF_A_WRITTEN_SUM,
        "accounts_moved",
        ["MERGE INTO ledger_account_sum", ""],
    ),
    (
        OF_A_WRITTEN_SUM,
        "accounts_emptied",
        ["DELETE FROM ledger_account_sum", ""],
    ),
    (
        OF_A_WRITTEN_SUM,
        "sum_row",
        ["INSERT INTO ledger_kept_sum", ""],
    ),
    (
        OF_A_SEAL,
        "day_recounted",
        [
            "FROM ledger_entry entry JOIN ledger_line line",
            "line.posting_xid <",
        ],
    ),
    (
        OF_A_SEAL,
        "day_entries",
        [
            "SELECT count(*) FROM ledger_entry WHERE posting_xid >=",
            "AND posting_xid <",
        ],
    ),
    (
        OF_A_SEAL,
        "accounts_add_up",
        ["kept_total AS total", "FULL JOIN"],
    ),
    (
        OF_A_SEAL,
        "every_wallet",
        ["AS ledger_balance FROM wallets", "ledger_account_sum"],
    ),
    (OF_THE_SUM, "newest_sum", ["AS confirmed_lately", ""]),
    (
        OF_THE_SUM,
        "totals_of_the_sum",
        ["kept_total::bigint AS total", ""],
    ),
    (OF_THE_SUM, "lines_since", ["AS tail_total", ""]),
    (OF_THE_SUM, "entries_since", ["FROM came) AS entries", ""]),
    (
        OF_THE_SUM,
        "open_items_from_the_sum",
        ["AS oldest FROM", "ledger_account_sum"],
    ),
    (
        OF_THE_SUM,
        "wallets_that_changed",
        ["SELECT EXISTS (SELECT", "FROM came"],
    ),
    (
        OF_THE_SUM,
        "unbalanced_since",
        ["WITH unbalanced AS", "posting_xid"],
    ),
    (
        OF_THE_SUM,
        "balances_from_the_sum",
        ["AS of_a_merchant", "ledger_account_sum"],
    ),
    (
        OF_THE_MOVE,
        "entries_in_the_tail",
        ["SELECT count(*) FROM ledger_entry WHERE posting_xid >=", ""],
    ),
    (
        OF_THE_MOVE,
        "no_half_entry",
        ["AS half", "GROUP BY entry_key"],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        "debits",
        ["sum(amount)::bigint AS total", ""],
    ),
    (OF_THE_WHOLE_LEDGER, "open_items", ["AS oldest FROM", ""]),
    (
        OF_THE_WHOLE_LEDGER,
        "wallets_differing",
        ["AS ledger_balance FROM wallets", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        WALLET_BALANCES,
        ["coalesce(sum(balance)", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        BANK_CLAIMS,
        ["FROM bank_claim WHERE status IN", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        "unbalanced_entries",
        ["WITH unbalanced AS", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        "entries",
        ["WITH empty AS MATERIALIZED", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        "account_balances_differing",
        ["AS of_a_merchant", ""],
    ),
    (
        OF_THE_WHOLE_LEDGER,
        RESERVED_DIFFERING,
        ["AS open_holds FROM wallets", ""],
    ),
];

const WALLET_BALANCES: &str = "wallet_balances";
const BANK_CLAIMS: &str = "bank_claims";
const RESERVED_DIFFERING: &str = "reserved_differing";
const ASKED_BESIDE_THE_SUM: [&str; 3] = [WALLET_BALANCES, BANK_CLAIMS, RESERVED_DIFFERING];

const ONE_TRANSACTION_FOR_EACH_ENTRY: &str = "\
CREATE FUNCTION posted_by_its_own_transaction() RETURNS trigger LANGUAGE plpgsql AS $$ \
BEGIN \
  NEW.posting_xid := (current_setting('measured.before_the_first')::bigint \
    + substr(NEW.entry_key, 6)::bigint)::text::xid8; \
  RETURN NEW; \
END $$";

const FILLED_AS_POSTED: &str = "\
CREATE TRIGGER posted_by_its_own_transaction BEFORE INSERT ON ledger_entry \
  FOR EACH ROW EXECUTE FUNCTION posted_by_its_own_transaction(); \
CREATE TRIGGER posted_by_its_own_transaction BEFORE INSERT ON ledger_line \
  FOR EACH ROW EXECUTE FUNCTION posted_by_its_own_transaction()";

const POSTED_AS_THE_PRODUCT_DOES: &str = "\
DROP TRIGGER posted_by_its_own_transaction ON ledger_entry; \
DROP TRIGGER posted_by_its_own_transaction ON ledger_line";

const BOOKED_SINCE: &str = "\
WITH came AS MATERIALIZED ( \
  SELECT account_type, account_owner, sum(amount) AS total FROM ledger_line \
  WHERE posting_xid >= $1::text::xid8 AND account_type IN ('WALLET', 'MERCHANT_PAYABLES') \
  GROUP BY account_type, account_owner \
), members AS ( \
  UPDATE wallet SET balance = balance - came.total FROM came \
  WHERE came.account_type = 'WALLET' AND membership_id = came.account_owner::bigint \
) \
UPDATE account_balance SET booked = booked - came.total FROM came \
WHERE came.account_type = 'MERCHANT_PAYABLES' AND account_balance.account_type = came.account_type \
  AND account_balance.account_owner = came.account_owner";

const PART_OF_A_PAYMENT: &str = "UPDATE wallet SET balance = balance - ";

const INDEX_MADE: &str =
    "CREATE INDEX CONCURRENTLY ledger_line_posting_xid ON ledger_line (posting_xid)";

type Seconds = BTreeMap<(&'static str, &'static str), f64>;

#[derive(Default)]
struct Timed {
    of: BTreeMap<String, Vec<f64>>,
}

impl Timed {
    fn add(&mut self, what: impl Into<String>, seconds: f64) {
        self.of.entry(what.into()).or_default().push(seconds);
    }

    fn statements(&mut self, seconds: &Seconds) {
        for ((group, name), seconds) in seconds {
            self.add(format!("statement {group} {name}"), *seconds);
        }
    }

    fn print(self, stage: &str) {
        for (what, seconds) in self.of {
            println!("measured {stage}: {what}: {}", spread(seconds));
        }
    }
}

fn together(seconds: &Seconds, part: impl Fn(&str, &str) -> bool) -> f64 {
    seconds
        .iter()
        .filter(|((group, name), _)| part(group, name))
        .map(|(_, seconds)| seconds)
        .sum()
}

struct Measured {
    _warnings: WarningsOnFailure,
    _postgres: Postgres,
    owner: Database,
    connection: PgConnection,
    store: PgReconciliations,
    slots: AtomicU64,
    entries: u64,
    wallets: u64,
    merchants: u64,
    writes: usize,
    budget: Duration,
}

impl Measured {
    async fn start() -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = Postgres::start_with_statements_timed().await;
        let database = postgres.database().await;
        let owner = postgres.owner().await;
        let mut connection =
            PgConnection::connect_with(&owner.pool().connect_options().as_ref().clone())
                .await
                .unwrap();
        sqlx::raw_sql(
            "SET statement_timeout = 0; SET transaction_timeout = 0; SET lock_timeout = 0",
        )
        .execute(&mut connection)
        .await
        .unwrap();
        let metrics = Metrics::default();
        let store = PgReconciliations::new(
            database.pool().clone(),
            reconciliation_pool(&database, 3),
            "measurer",
            LedgerGauges::new(&metrics),
            ReconciliationMetrics::new(&metrics),
            crate::support::business_zone(),
        );
        Self {
            _warnings: warnings,
            _postgres: postgres,
            owner,
            connection,
            store,
            slots: AtomicU64::new(3600),
            entries: 0,
            wallets: asked("RECONCILED_WALLETS", 100),
            merchants: asked("RECONCILED_MERCHANTS", 100),
            writes: asked("KEPT_SUM_WRITES", 1),
            budget: Duration::from_secs(asked("RECONCILIATION_BUDGET_SECONDS", 270)),
        }
    }

    async fn sql(&mut self, sql: impl Into<String>) {
        sqlx::raw_sql(AssertSqlSafe(sql.into()))
            .execute(&mut self.connection)
            .await
            .unwrap();
    }

    async fn number(&mut self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&mut self.connection)
            .await
            .unwrap()
    }

    async fn came(&mut self, entries: u64) {
        let began = Instant::now();
        let before = self
            .number("SELECT pg_current_xact_id()::text::bigint")
            .await;
        self.sql("SET synchronous_commit = off").await;
        self.sql(format!(
            "DO $$ BEGIN FOR posted IN 1..{entries} LOOP \
               PERFORM pg_current_xact_id(); COMMIT; END LOOP; END $$"
        ))
        .await;
        self.sql("RESET synchronous_commit").await;
        self.sql(format!(
            "SET measured.before_the_first = '{}'",
            before + 1 - self.entries as i64
        ))
        .await;
        self.sql(FILLED_AS_POSTED).await;
        let until = self.entries + entries;
        used(
            &mut self.connection,
            self.entries..until,
            self.wallets,
            self.merchants,
        )
        .await;
        self.sql(POSTED_AS_THE_PRODUCT_DOES).await;
        if self.entries > 0 {
            sqlx::query(BOOKED_SINCE)
                .bind((before + 1).to_string())
                .execute(&mut self.connection)
                .await
                .unwrap();
        }
        self.entries = until;
        self.sql("CHECKPOINT").await;
        println!(
            "measured filling: entries_added={entries} entries={until} filled_in={:.1}s",
            began.elapsed().as_secs_f64()
        );
    }

    async fn slot(&self, budget: Duration) -> Claim {
        loop {
            let every = Duration::from_secs(self.slots.fetch_add(1, Ordering::Relaxed));
            if let Some(claim) = self.store.claim_slot(every, budget).await.unwrap() {
                return claim;
            }
        }
    }

    async fn statements_forgotten(&self) {
        sqlx::query("SELECT pg_stat_statements_reset()")
            .execute(self.owner.pool())
            .await
            .unwrap();
    }

    async fn statements(&self) -> Seconds {
        let rows: Vec<(String, f64)> = sqlx::query_as(
            "SELECT query, total_exec_time / 1000 FROM pg_stat_statements \
             WHERE position('pg_stat_statements' in query) = 0 AND position($1 in query) = 0 AND calls > 0",
        )
        .bind(PART_OF_A_PAYMENT)
        .fetch_all(self.owner.pool())
        .await
        .unwrap();
        let mut seconds = Seconds::new();
        for (query, took) in rows {
            let statement = STATEMENTS
                .iter()
                .find(|(_, _, parts)| parts.iter().all(|part| query.contains(part)))
                .map_or((OF_NEITHER, OF_NEITHER), |(group, name, _)| (*group, *name));
            *seconds.entry(statement).or_default() += took;
        }
        seconds
    }

    async fn read(&self) -> (Claim, Read, f64, Seconds) {
        let claim = self.slot(self.budget).await;
        self.statements_forgotten().await;
        let began = Instant::now();
        let read = self.store.read(&claim).await.unwrap();
        let took = began.elapsed().as_secs_f64();
        let statements = self.statements().await;
        assert_eq!(read.ledger.findings(), []);
        (claim, read, took, statements)
    }

    async fn finished(&self, claim: &Claim, read: &Read) {
        let ended = self.store.finish(claim, read).await.unwrap();
        assert!(matches!(ended, Ended::Kept(RunOutcome::Completed, _)));
    }

    async fn compared(&self, stage: &str, reads: usize) -> Read {
        let mut timed = Timed::default();
        let mut last = None;
        for _ in 0..reads {
            let (claim, read, took, statements) = self.read().await;
            let compared = read.sum.as_ref().and_then(|sum| sum.used.as_ref());
            let compared = compared.expect("the reading was compared with the kept sum");
            assert_eq!(compared.agrees(), Some(true));
            let whole = together(&statements, |group, _| group == OF_THE_WHOLE_LEDGER);
            let sum = together(&statements, |group, _| group == OF_THE_SUM);
            let moving = together(&statements, |group, _| group == OF_THE_MOVE);
            let beside = together(&statements, |_, name| ASKED_BESIDE_THE_SUM.contains(&name));
            timed.add("reading both ways", took);
            timed.add("the whole ledger", whole);
            timed.add("the comparison", sum + moving);
            timed.add("estimated from the sum alone", sum + beside);
            timed.add(
                "estimated from the sum with its move",
                sum + beside + moving,
            );
            timed.statements(&statements);
            self.finished(&claim, &read).await;
            println!(
                "measured {stage}: increment_lines={} tail_lines={} moves={}",
                compared.increment_lines,
                compared.tail_lines,
                read.sum.as_ref().is_some_and(|sum| sum.next.is_some())
            );
            last = Some(read);
        }
        timed.print(stage);
        last.unwrap()
    }

    async fn asked(&self, stage: &str, reads: usize) {
        let mut timed = Timed::default();
        for _ in 0..reads {
            let claim = self.store.start(self.budget).await.unwrap();
            self.statements_forgotten().await;
            let began = Instant::now();
            let read = self.store.read(&claim).await.unwrap();
            let took = began.elapsed().as_secs_f64();
            let statements = self.statements().await;
            let used = read.sum.as_ref().and_then(|sum| sum.used.as_ref());
            let used = used.expect("the reading that was asked for read the kept sum");
            assert_eq!(used.agrees(), None);
            assert_eq!(read.ledger.findings(), []);
            let whole = together(&statements, |group, name| {
                group == OF_THE_WHOLE_LEDGER && !ASKED_BESIDE_THE_SUM.contains(&name)
            });
            assert!(whole == 0.0, "{whole}s over the whole ledger");
            timed.add("asked for, from the sum", took);
            timed.statements(&statements);
            self.finished(&claim, &read).await;
        }
        timed.print(&format!("{stage}, asked for"));
    }

    async fn within_the_limits_of_the_product(&self, stage: &str) {
        let budget = SCHEDULED_RECONCILIATION_BUDGET;
        let claim = self.slot(budget).await;
        let began = Instant::now();
        let read = self.store.read(&claim).await;
        let took = began.elapsed().as_secs_f64();
        let said = match &read {
            Ok(read) => match &read.sum {
                Some(sum) => format!("read, compared={}", sum.used.is_some()),
                None => "read, not compared".to_owned(),
            },
            Err(unread) => format!("{unread:?}"),
        };
        println!("measured {stage}: limit={budget:?} took={took:.3}s {said}");
        match read {
            Ok(read) => self.finished(&claim, &read).await,
            Err(unread) => {
                self.store.not_read(&claim, &unread).await.unwrap();
            }
        }
    }

    async fn sums(&mut self) -> i64 {
        self.number("SELECT count(*) FROM ledger_kept_sum").await
    }

    async fn written(&mut self, stage: &str, timed: &mut Timed, read: &Read) -> bool {
        let before = self.sums().await;
        self.statements_forgotten().await;
        let began = Instant::now();
        self.store.keep_the_sum(read.clone()).await;
        let took = began.elapsed().as_secs_f64();
        timed.statements(&self.statements().await);
        let written = self.sums().await == before + 1;
        timed.add(if written { "written" } else { "not written" }, took);
        if !written {
            println!("measured {stage}: the sum was not written and gave up after {took:.3}s");
        }
        written
    }

    async fn accounts_as_after_the_root(&mut self) {
        self.sql(
            "DELETE FROM ledger_seal WHERE to_kept_sum_id > (SELECT min(kept_sum_id) FROM ledger_kept_sum); \
             DELETE FROM ledger_kept_sum WHERE built_on_kept_sum_id IS NOT NULL; \
             TRUNCATE ledger_account_sum; \
             INSERT INTO ledger_account_sum SELECT * FROM measured_accounts",
        )
        .await;
        self.sql("VACUUM ANALYZE ledger_account_sum").await;
        self.sql("CHECKPOINT").await;
    }

    async fn size_of_the_accounts(&mut self, stage: &str) {
        let (rows, table, index): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM ledger_account_sum), pg_table_size('ledger_account_sum'), \
               pg_indexes_size('ledger_account_sum')",
        )
        .fetch_one(&mut self.connection)
        .await
        .unwrap();
        println!(
            "measured {stage}: ledger_account_sum rows={rows} table_bytes={table} index_bytes={index}"
        );
    }

    async fn root(&mut self) {
        let mut timed = Timed::default();
        let (claim, read, took, statements) = self.read().await;
        timed.add("reading", took);
        timed.statements(&statements);
        self.finished(&claim, &read).await;
        for again in 0..self.writes {
            if again > 0 {
                self.sql("DELETE FROM ledger_kept_sum; TRUNCATE ledger_account_sum; CHECKPOINT")
                    .await;
            }
            assert!(self.written("root", &mut timed, &read).await);
        }
        timed.print("root");
        self.size_of_the_accounts("root").await;
        let mut again = Timed::default();
        for _ in 0..self.writes {
            self.sql("DELETE FROM ledger_kept_sum; CHECKPOINT").await;
            assert!(
                self.written("root over old accounts", &mut again, &read)
                    .await
            );
        }
        again.print("root over old accounts");
        self.size_of_the_accounts("root over old accounts").await;
        self.sql("VACUUM FULL ledger_account_sum").await;
        self.sql("VACUUM ANALYZE ledger_account_sum").await;
        self.sql("CREATE UNLOGGED TABLE measured_accounts AS TABLE ledger_account_sum")
            .await;
        self.store
            .seal_the_day(claim.run_id, A_DAY_IS_SEALED_WITHIN)
            .await;
        assert_eq!(self.seals().await, 1);
        self.sql("UPDATE ledger_seal SET business_date = business_date - 2")
            .await;
    }

    async fn seals(&mut self) -> i64 {
        self.number("SELECT count(*) FROM ledger_seal WHERE agrees")
            .await
    }

    async fn moved_and_sealed(&mut self, stage: &str, read: &Read) {
        let mut timed = Timed::default();
        let mut written = false;
        for again in 0..self.writes {
            if again > 0 {
                self.accounts_as_after_the_root().await;
            }
            written = self.written(stage, &mut timed, read).await;
        }
        timed.print(&format!("{stage}, moved"));
        if !written {
            return;
        }
        self.size_of_the_accounts(&format!("{stage}, moved")).await;
        let run_id = self
            .number("SELECT max(run_id) FROM ledger_reconciliation_run")
            .await;
        let mut timed = Timed::default();
        for _ in 0..self.writes {
            self.sql(
                "DELETE FROM ledger_seal WHERE seal_id > (SELECT min(seal_id) FROM ledger_seal)",
            )
            .await;
            self.statements_forgotten().await;
            let began = Instant::now();
            self.store
                .seal_the_day(run_id, A_DAY_IS_SEALED_WITHIN)
                .await;
            timed.add("sealed", began.elapsed().as_secs_f64());
            timed.statements(&self.statements().await);
            assert_eq!(self.seals().await, 2);
        }
        timed.print(&format!("{stage}, sealed"));
        let recounted = self
            .number("SELECT entries_recounted FROM ledger_seal ORDER BY seal_id DESC LIMIT 1")
            .await;
        println!("measured {stage}, sealed: entries_recounted={recounted}");
    }

    async fn index(&mut self, stage: &str) {
        let (lines, index, table, others): (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM ledger_line), \
               coalesce(pg_relation_size(to_regclass('ledger_line_posting_xid')), 0), \
               pg_table_size('ledger_line'), pg_indexes_size('ledger_line')",
        )
        .fetch_one(&mut self.connection)
        .await
        .unwrap();
        println!(
            "measured index, {stage}: lines={lines} posting_xid_bytes={index} table_bytes={table} all_indexes_bytes={others}"
        );
    }

    async fn paid(&self, round: usize, payments: u64, at_once: u64) -> (f64, f64) {
        self.statements_forgotten().await;
        let began = Instant::now();
        let mut payers = tokio::task::JoinSet::new();
        for payer in 0..at_once {
            let (pool, wallets, merchants) =
                (self.owner.pool().clone(), self.wallets, self.merchants);
            payers.spawn(async move {
                let mut connection = pool.acquire().await.unwrap();
                for paid in (payer..payments).step_by(at_once as usize) {
                    sqlx::query(PAID_FROM_A_WALLET)
                        .bind(format!("{round}-{at_once}-{paid}"))
                        .bind((1 + paid % wallets).to_string())
                        .bind((1 + paid % merchants).to_string())
                        .execute(&mut *connection)
                        .await
                        .unwrap();
                }
            });
        }
        while let Some(paid) = payers.join_next().await {
            paid.unwrap();
        }
        let a_second = payments as f64 / began.elapsed().as_secs_f64();
        let statement: f64 = sqlx::query_scalar(
            "SELECT sum(total_exec_time) / sum(calls) FROM pg_stat_statements \
             WHERE position($1 in query) > 0 AND position('pg_stat_statements' in query) = 0",
        )
        .bind(PART_OF_A_PAYMENT)
        .fetch_one(self.owner.pool())
        .await
        .unwrap();
        (a_second, statement)
    }

    async fn paid_with_and_without_the_index(&mut self) {
        self.index("as it grew").await;
        let rounds: usize = asked("KEPT_SUM_INDEX_ROUNDS", 1);
        let payments: u64 = asked("KEPT_SUM_PAYMENTS", 100);
        self.sql("UPDATE wallet SET balance = balance + 1000000")
            .await;
        self.sql("VACUUM ANALYZE wallet").await;
        let mut is_there = true;
        for round in 0..rounds {
            for indexed in if round % 2 == 0 {
                [true, false]
            } else {
                [false, true]
            } {
                if indexed && !is_there {
                    let began = Instant::now();
                    self.sql(INDEX_MADE).await;
                    println!(
                        "measured index, made: round={round} took={:.3}s",
                        began.elapsed().as_secs_f64()
                    );
                    self.index("made over the lines").await;
                } else if !indexed && is_there {
                    self.sql("DROP INDEX ledger_line_posting_xid").await;
                }
                is_there = indexed;
                self.sql("CHECKPOINT").await;
                for at_once in [1, 8] {
                    let (a_second, statement) = self
                        .paid(2 * round + usize::from(indexed), payments, at_once)
                        .await;
                    println!(
                        "measured payments: round={round} indexed={indexed} at_once={at_once} \
                         payments={payments} a_second={a_second:.0} statement={statement:.4}ms"
                    );
                }
            }
        }
    }
}

fn entries_asked(name: &str) -> Vec<u64> {
    asked(name, "400,2000".to_owned())
        .split(',')
        .map(|entries| entries.parse().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes to an hour and is run by hand on a quiet machine"]
async fn a_kept_sum_of_a_large_ledger_is_read_moved_and_sealed_in_measured_time() {
    let entries: u64 = asked("RECONCILED_ENTRIES", 10_000);
    let reads: usize = asked("RECONCILED_READS", 2);
    let payments_a_second: u64 = asked("RECONCILED_PAYMENTS_A_SECOND", 50);
    let increments = entries_asked("KEPT_SUM_INCREMENTS");
    let mut measured = Measured::start().await;
    measured.sql(ONE_TRANSACTION_FOR_EACH_ENTRY).await;
    measured.came(entries).await;
    measured.sql(BOOKED_AS_THE_LEDGER_SAYS).await;
    measured
        .sql("SET statement_timeout = 0; SET transaction_timeout = 0")
        .await;
    measured.sql("VACUUM ANALYZE").await;
    measured.sql("CHECKPOINT").await;
    measured.index("before the root").await;
    measured.root().await;
    let mut since_the_root = 0;
    for increment in &increments {
        measured.came(increment - since_the_root).await;
        since_the_root = *increment;
        let stage = format!("entries={entries} increment={increment}");
        let read = measured.compared(&stage, reads).await;
        measured.asked(&stage, reads).await;
        measured.within_the_limits_of_the_product(&stage).await;
        measured.moved_and_sealed(&stage, &read).await;
        measured.accounts_as_after_the_root().await;
    }
    let (claim, read, _, _) = measured.read().await;
    measured.finished(&claim, &read).await;
    let mut timed = Timed::default();
    assert!(measured.written("before the tail", &mut timed, &read).await);
    measured.sql("VACUUM ANALYZE ledger_account_sum").await;
    measured.came(increments[0]).await;
    let payer = tokio::spawn(paying(
        measured.owner.pool().clone(),
        payments_a_second,
        measured.wallets,
        measured.merchants,
    ));
    let stage = format!(
        "entries={entries} increment={} payments_a_second={payments_a_second}",
        increments[0]
    );
    let read = measured.compared(&stage, reads).await;
    stopped_while_it_paid(payer).await;
    assert!(measured.written(&stage, &mut timed, &read).await);
    let (claim, read, _, _) = measured.read().await;
    measured.finished(&claim, &read).await;
    assert!(measured.written(&stage, &mut timed, &read).await);
    let mut held = measured.owner.pool().begin().await.unwrap();
    sqlx::raw_sql(
        "SET LOCAL transaction_timeout = 0; SET LOCAL idle_in_transaction_session_timeout = 0; \
         SELECT pg_current_xact_id()",
    )
    .execute(&mut *held)
    .await
    .unwrap();
    let mut in_the_tail = 0;
    for tail in &entries_asked("KEPT_SUM_TAILS") {
        measured.came(tail - in_the_tail).await;
        in_the_tail = *tail;
        measured
            .compared(&format!("entries={entries} tail={tail}"), reads)
            .await;
    }
    held.rollback().await.unwrap();
    measured.paid_with_and_without_the_index().await;
}
