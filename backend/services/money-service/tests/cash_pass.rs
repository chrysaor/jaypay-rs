mod support;

#[path = "cash_pass/batches.rs"]
mod batches;
#[path = "cash_pass/both.rs"]
mod both;
#[path = "cash_pass/corrections.rs"]
mod corrections;
#[path = "cash_pass/days.rs"]
mod days;
#[path = "cash_pass/inside.rs"]
mod inside;
#[path = "cash_pass/measured.rs"]
mod measured;
#[path = "cash_pass/pairing.rs"]
mod pairing;
#[path = "cash_pass/parts.rs"]
mod parts;
#[path = "cash_pass/payouts.rs"]
mod payouts;
#[path = "cash_pass/seeded.rs"]
mod seeded;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use jaypay_common::{database::Database, instant, metrics::Metrics};
use money_service::{
    BALANCE_TIMING, Balances, Settings,
    adapter::{
        bank_balance::day_named,
        cash_pass::{
            A_JUDGEMENT_READS_AT_ONCE, CashPass, CashPassGauges, CashTiming, Looked,
            STATEMENT_SOURCE,
        },
        metrics::BankBalanceGauges,
    },
    bank_balances, cash_pass,
    domain::statement::{
        Controls, Issued, Line, Statement, StatementId,
        intake::{Incomplete, Watch},
    },
    watched_days,
};
use serde_json::{Value, json};
use sqlx::{Postgres as Pg, Transaction};
use support::{NOWHERE, Postgres, TEST_TIMEOUT, bank_statement::reconciled, serve, url};
use time::OffsetDateTime;
use uuid::Uuid;

const ACCOUNT: &str = "settlement";
const D0: &str = "2026-01-10";
const D1: &str = "2026-01-11";
const D2: &str = "2026-01-12";
const D3: &str = "2026-01-13";
const D4: &str = "2026-01-14";
const D5: &str = "2026-01-15";
const OPENING: i64 = 1000;

#[derive(Clone)]
struct Document {
    sequence: i32,
    opening: i64,
    amounts: Vec<i64>,
    named: Option<String>,
    requests: Vec<(i64, String)>,
}

impl Document {
    fn kept_as(&self) -> i32 {
        self.sequence + 40
    }

    fn closing(&self) -> i64 {
        self.opening + self.amounts.iter().sum::<i64>()
    }

    fn name(&self, day: &str) -> String {
        self.named
            .clone()
            .unwrap_or_else(|| format!("{STATEMENT_SOURCE}/{ACCOUNT}/{day}/{}", self.sequence))
    }

    fn lines(&self, day: &str) -> Vec<(i64, String, i64, String)> {
        if !self.requests.is_empty() {
            return self
                .requests
                .iter()
                .zip(&self.amounts)
                .map(|((number, request), amount)| {
                    (
                        *number,
                        request.clone(),
                        *amount,
                        format!("{day}T03:00:00Z"),
                    )
                })
                .collect();
        }
        let of_month: i64 = day[8..].parse().unwrap();
        self.amounts
            .iter()
            .enumerate()
            .map(|(index, amount)| {
                let number = of_month * 100_000 + i64::try_from(index).unwrap() + 1;
                (
                    number,
                    format!("recharge-{number}"),
                    *amount,
                    format!("{day}T03:00:00Z"),
                )
            })
            .collect()
    }

    fn digest(&self, day: &str) -> String {
        let id = StatementId {
            account: ACCOUNT.into(),
            currency: "KRW".into(),
            day: day_named(day).unwrap(),
            revision: self.sequence,
        };
        let credits: i64 = self.amounts.iter().filter(|amount| **amount > 0).sum();
        let debits: i64 = self.amounts.iter().filter(|amount| **amount < 0).sum();
        let issued = Issued {
            source: STATEMENT_SOURCE.into(),
            document: self.name(day),
            controls: Controls {
                id: id.clone(),
                count: self.amounts.len(),
                credits: i128::from(credits),
                debits: i128::from(-debits),
            },
            statement: Statement {
                id: id.clone(),
                opening: self.opening,
                closing: self.closing(),
                lines: self
                    .lines(day)
                    .into_iter()
                    .map(|(transaction_number, request_id, amount, booked_at)| Line {
                        source: id.clone(),
                        transaction_number,
                        request_id,
                        amount,
                        booked_at: instant::parse(&booked_at).unwrap(),
                    })
                    .collect(),
            },
        };
        issued
            .digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[derive(Default)]
struct BankState {
    balances: HashMap<String, Value>,
    in_force: BTreeMap<String, Document>,
    listed: BTreeMap<String, Document>,
    listed_long_ago: HashSet<String>,
    silent: bool,
    silent_about: HashSet<String>,
    not_kept: HashSet<String>,
    replaced: HashSet<String>,
    head_says: HashMap<String, (&'static str, Value)>,
    lines_never_end: bool,
    lists_the_account: Option<&'static str>,
    disagrees_about: BTreeMap<String, &'static str>,
    lists_as_before_disagreements: bool,
    slow: Duration,
    asked: Vec<String>,
}

#[derive(Clone, Default)]
struct Bank(Arc<Mutex<BankState>>);

impl Bank {
    fn state(&self) -> std::sync::MutexGuard<'_, BankState> {
        self.0.lock().unwrap()
    }

    fn issue(&self, day: &str, sequence: i32, opening: i64, amounts: &[i64]) -> i64 {
        self.issue_requests(day, sequence, opening, amounts, Vec::new())
    }

    fn issue_lines(
        &self,
        day: &str,
        sequence: i32,
        opening: i64,
        lines: &[(i64, &str, i64)],
    ) -> i64 {
        let amounts: Vec<i64> = lines.iter().map(|line| line.2).collect();
        let requests = lines.iter().map(|line| (line.0, line.1.to_owned()));
        self.issue_requests(day, sequence, opening, &amounts, requests.collect())
    }

    fn issue_requests(
        &self,
        day: &str,
        sequence: i32,
        opening: i64,
        amounts: &[i64],
        requests: Vec<(i64, String)>,
    ) -> i64 {
        let document = Document {
            sequence,
            opening,
            amounts: amounts.to_vec(),
            named: None,
            requests,
        };
        let closing = document.closing();
        let mut state = self.state();
        state.in_force.insert(day.to_owned(), document.clone());
        state.listed.insert(day.to_owned(), document);
        closing
    }

    fn issue_days(&self, days: &[&str]) {
        let mut opening = OPENING;
        for day in days {
            opening = self.issue(day, 1, opening, &[300, -100]);
        }
    }

    fn serve(&self, day: &str, change: impl FnOnce(&mut Document)) {
        change(self.state().in_force.get_mut(day).unwrap());
    }

    fn asked(&self, what: &str) -> usize {
        self.state()
            .asked
            .iter()
            .filter(|asked| asked.as_str() == what)
            .count()
    }

    async fn is_asked(&self, what: &str) {
        for _ in 0..500 {
            if self.asked(what) > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("banking was not asked for {what}");
    }

    fn forget_what_was_asked(&self) {
        self.state().asked.clear();
    }

    async fn start(&self) -> jaypay_common::http_client::Url {
        let router = Router::new()
            .route("/banking/statement-reconciliation/balance", get(balance))
            .route("/banking/statement-reconciliation/issues", get(issues))
            .route(
                "/banking/statement-reconciliation/statements/{day}/in-force",
                get(in_force),
            )
            .route(
                "/banking/statement-reconciliation/statements/{day}/in-force/lines",
                get(lines_in_force),
            )
            .with_state(self.clone());
        url(serve(router).await)
    }

    async fn about(&self, what: String, day: Option<&str>) -> Option<Response> {
        let (slow, silent) = {
            let mut state = self.state();
            state.asked.push(what);
            let silent = state.silent || day.is_some_and(|day| state.silent_about.contains(day));
            (state.slow, silent)
        };
        tokio::time::sleep(slow).await;
        silent.then(|| StatusCode::SERVICE_UNAVAILABLE.into_response())
    }
}

fn rejected(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error, "message": error }))).into_response()
}

fn sent(pairs: &[(String, String)], name: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

async fn balance(State(bank): State<Bank>, Query(pairs): Query<Vec<(String, String)>>) -> Response {
    let after = sent(&pairs, "after").unwrap_or_default();
    let answer = bank
        .state()
        .balances
        .get(&after)
        .cloned()
        .unwrap_or_else(|| json!({ "state": "NOT_DUE_YET", "day": null }));
    Json(answer).into_response()
}

async fn issues(State(bank): State<Bank>, Query(pairs): Query<Vec<(String, String)>>) -> Response {
    if let Some(silent) = bank.about("issues".into(), None).await {
        return silent;
    }
    let (from, to) = (sent(&pairs, "from").unwrap(), sent(&pairs, "to").unwrap());
    let state = bank.state();
    let issues: Vec<Value> = state
        .listed
        .iter()
        .filter(|(day, _)| **day >= from && **day <= to)
        .filter(|(day, _)| !state.disagrees_about.contains_key(*day))
        .map(|(day, document)| {
            let listed_at = if state.listed_long_ago.contains(day) {
                OffsetDateTime::now_utc() - time::Duration::hours(27)
            } else {
                OffsetDateTime::now_utc()
            };
            json!({
                "day": day,
                "document": document.name(day),
                "sequence": document.sequence,
                "digest": document.digest(day),
                "closingBalance": document.closing(),
                "listedAt": instant::text(listed_at),
            })
        })
        .collect();
    let account = state.lists_the_account.unwrap_or(ACCOUNT);
    if state.lists_as_before_disagreements {
        return Json(json!({ "account": account, "issues": issues })).into_response();
    }
    let disagreements: Vec<Value> = state
        .disagrees_about
        .iter()
        .filter(|(day, _)| **day >= from && **day <= to)
        .flat_map(|(day, kind)| {
            ["LIST", "STATEMENT", "STATEMENT"].map(|said_by| {
                json!({
                    "day": day,
                    "saidBy": said_by,
                    "kind": if said_by == "LIST" { kind } else { "STATEMENT_IS_OLDER" },
                    "firstSeenAt": instant::text(OffsetDateTime::now_utc()),
                })
            })
        })
        .collect();
    Json(json!({ "account": account, "issues": issues, "disagreements": disagreements }))
        .into_response()
}

async fn in_force(State(bank): State<Bank>, Path(day): Path<String>) -> Response {
    if let Some(silent) = bank.about(format!("head {day}"), Some(&day)).await {
        return silent;
    }
    let state = bank.state();
    let Some(document) = state
        .in_force
        .get(&day)
        .filter(|_| !state.not_kept.contains(&day))
    else {
        return rejected(StatusCode::NOT_FOUND, "STATEMENT_NOT_FOUND");
    };
    let credits: i64 = document.amounts.iter().filter(|amount| **amount > 0).sum();
    let debits: i64 = document.amounts.iter().filter(|amount| **amount < 0).sum();
    let mut head = json!({
        "account": ACCOUNT,
        "day": day,
        "document": document.name(&day),
        "sequence": document.sequence,
        "revision": document.kept_as(),
        "openingBalance": document.opening,
        "closingBalance": document.closing(),
        "controlCredits": credits.to_string(),
        "controlDebits": (-debits).to_string(),
        "lineCount": document.amounts.len(),
    });
    if let Some((field, value)) = state.head_says.get(&day) {
        head[*field] = value.clone();
    }
    Json(head).into_response()
}

async fn lines_in_force(
    State(bank): State<Bank>,
    Path(day): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
) -> Response {
    if let Some(silent) = bank.about(format!("lines {day}"), Some(&day)).await {
        return silent;
    }
    let state = bank.state();
    let Some(document) = state.in_force.get(&day) else {
        return rejected(StatusCode::NOT_FOUND, "STATEMENT_NOT_FOUND");
    };
    if state.replaced.contains(&day)
        || sent(&pairs, "revision") != Some(document.kept_as().to_string())
    {
        return rejected(StatusCode::CONFLICT, "STATEMENT_REPLACED");
    }
    let after: i64 = sent(&pairs, "after").map_or(0, |after| after.parse().unwrap());
    let size: usize = sent(&pairs, "size").unwrap().parse().unwrap();
    assert!((1..=200).contains(&size));
    let rest: Vec<_> = document
        .lines(&day)
        .into_iter()
        .filter(|line| line.0 > after)
        .collect();
    let page: Vec<Value> = rest
        .iter()
        .take(size)
        .map(|(number, request, amount, booked_at)| {
            json!({
                "transactionNumber": number,
                "requestId": request,
                "amount": amount,
                "bookedAt": booked_at,
            })
        })
        .collect();
    let next_after = (rest.len() > size)
        .then(|| rest[size - 1].0.to_string())
        .or_else(|| state.lines_never_end.then(|| "0".to_owned()));
    Json(json!({ "lines": page, "nextAfter": next_after })).into_response()
}

struct Books {
    database: Database,
    bank: Bank,
    balances: Arc<Balances>,
    settings: Settings,
    last_day: Mutex<String>,
    postgres: Postgres,
}

const QUICK: CashTiming = CashTiming {
    leased_for: Duration::from_secs(30),
    a_step_takes_at_most: Duration::from_secs(10),
    watch: Watch {
        days: 2,
        fresh_for: time::Duration::hours(26),
    },
    most_lines_of_a_day: 1000,
    entries_of_a_page: 1000,
    most_pages_of_a_look: 20,
    most_pairs_of_a_look: 5000,
    a_judgement_reads_at_once: A_JUDGEMENT_READS_AT_ONCE,
    reads_again_after: Duration::from_secs(60),
    reads_again_at_most_after: Duration::from_secs(3600),
};

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Pin {
    day: String,
    revision: i32,
    opening_balance: i64,
    closing_balance: i64,
    line_count: i64,
}

fn pin(day: &str, revision: i32, opening: i64, closing: i64, lines: i64) -> Pin {
    Pin {
        day: day.to_owned(),
        revision,
        opening_balance: opening,
        closing_balance: closing,
        line_count: lines,
    }
}

fn first_pin(day: &str, days_after_the_start: i64) -> Pin {
    let opening = OPENING + 200 * days_after_the_start;
    pin(day, 1, opening, opening + 200, 2)
}

fn incomplete(pinned: usize, reason: Incomplete, day: Option<&str>) -> Looked {
    Looked::Incomplete {
        pinned,
        reason,
        day: day.map(|day| day_named(day).unwrap()),
    }
}

impl Books {
    async fn start() -> Self {
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        let bank = Bank::default();
        let settings = Settings {
            business_zone: crate::support::business_zone(),
            membership: jaypay_common::http_client::Url::parse(NOWHERE).unwrap(),
            banking: bank.start().await,
            request_timeout: TEST_TIMEOUT,
            tiers: support::owner_tiers(),
            approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
            holds_open: true,
            compares_bank_balances: true,
            failpoints: Arc::default(),
        };
        let metrics = Metrics::default();
        let balances = Arc::new(
            bank_balances(
                database.clone(),
                &settings,
                BankBalanceGauges::new(&metrics),
                metrics,
                BALANCE_TIMING,
            )
            .unwrap(),
        );
        Self {
            database,
            bank,
            balances,
            settings,
            last_day: Mutex::new(String::new()),
            postgres,
        }
    }

    async fn started_on(days: &[&str]) -> Self {
        let books = Self::start().await;
        books.compared(D0).await;
        books.bank.issue(D0, 1, 0, &[OPENING]);
        let mut opening = OPENING;
        for day in days {
            opening = books.bank.issue(day, 1, opening, &[300, -100]);
        }
        books
    }

    async fn pinned_on(days: &[&str]) -> (Self, CashPass) {
        let books = Self::started_on(days).await;
        let pass = books.pass(QUICK);
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(Looked::Whole { pinned: days.len() })
        );
        books.bank.forget_what_was_asked();
        (books, pass)
    }

    fn pass(&self, timing: CashTiming) -> CashPass {
        cash_pass(
            self.database.pool().clone(),
            &self.settings,
            Metrics::default(),
            timing,
        )
        .unwrap()
    }

    async fn compared(&self, day: &str) {
        let after = std::mem::replace(&mut *self.last_day.lock().unwrap(), day.to_owned());
        self.bank
            .state()
            .balances
            .insert(after, reconciled(day, 0, [0, 0, 0], [0, 0]));
        self.balances.compare_due_days().await.unwrap();
        assert_eq!(
            self.counted(&format!(
                "SELECT count(*) FROM bank_balance_accepted_basis WHERE day = '{day}'"
            ))
            .await,
            1,
            "{day} was not compared"
        );
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(self.postgres.owner().await.pool())
            .await
            .unwrap();
    }

    async fn counted(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn text(&self, sql: &str) -> Option<String> {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn booked(&self, key: &str, at: &str, amount: i64) {
        self.sql(&entry(key, at, amount)).await;
    }

    async fn open(&self, key: &str, at: &str, amount: i64) -> Transaction<'static, Pg> {
        let mut open = self.postgres.owner().await.pool().begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(entry(key, at, amount)))
            .execute(&mut *open)
            .await
            .unwrap();
        open
    }

    async fn pins(&self) -> Vec<Pin> {
        sqlx::query_as(
            "SELECT statement_day::text AS day, revision, opening_balance, closing_balance, line_count \
             FROM cash_statement_pin ORDER BY statement_day, revision",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn state(&self) -> (Option<String>, Option<String>, bool, bool) {
        sqlx::query_as(
            "SELECT incomplete_reason, incomplete_day::text, incomplete_since IS NOT NULL, \
             lease_id IS NOT NULL FROM cash_pass",
        )
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    async fn kept_outside_the_pass(&self) -> Vec<(String, (i64, Option<String>))> {
        let owner = self.postgres.owner().await;
        let mut rows = Vec::new();
        for table in sqlx::query_scalar::<_, String>(
            "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
             AND tablename NOT LIKE 'cash\\_%' AND tablename <> 'expected_cash_movement' ORDER BY 1",
        )
        .fetch_all(owner.pool())
        .await
        .unwrap()
        {
            let rows_of: (i64, Option<String>) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT count(*), md5(string_agg(t::text, ',' ORDER BY t::text)) FROM {table} t"
            )))
            .fetch_one(owner.pool())
            .await
            .unwrap();
            rows.push((table, rows_of));
        }
        rows
    }

    async fn incomplete_for(&self, reason: &str, day: Option<&str>) {
        assert_eq!(
            self.state().await,
            (Some(reason.to_owned()), day.map(str::to_owned), true, false)
        );
    }
}

fn entry(key: &str, at: &str, amount: i64) -> String {
    format!(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', '{at}'::timestamptz); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
           VALUES ('{key}', 'BANK', '', {amount}), ('{key}', 'WALLET', '7', {opposite})",
        opposite = -amount
    )
}

#[tokio::test]
async fn the_listed_statements_are_read_verified_and_pinned_once() {
    let books = Books::started_on(&[D1]).await;
    let many: Vec<i64> = (1..=450).collect();
    let closing = books.bank.issue(D2, 1, OPENING + 200, &many);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 2 })
    );

    let pins = [first_pin(D1, 0), pin(D2, 1, OPENING + 200, closing, 450)];
    assert_eq!(books.pins().await, pins);
    assert_eq!(books.bank.asked(&format!("lines {D2}")), 2 * 3);
    assert_eq!(books.state().await, (None, None, false, false));
    let kept: (String, String, Vec<u8>, bool) = sqlx::query_as(
        "SELECT source, document, digest, listed_at > now() - interval '1 minute' \
         FROM cash_statement_pin WHERE statement_day = $1::date",
    )
    .bind(D1)
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(kept.0, STATEMENT_SOURCE);
    assert_eq!(kept.1, format!("{STATEMENT_SOURCE}/{ACCOUNT}/{D1}/1"));
    assert_eq!(kept.2.len(), 32);
    assert!(kept.3);

    books.bank.forget_what_was_asked();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
    assert_eq!(books.pins().await, pins);
    assert_eq!(books.bank.asked("issues"), 1);
    assert_eq!(books.bank.state().asked.len(), 1);
}

#[tokio::test]
async fn nothing_is_matched_before_the_bank_balance_of_a_listed_day_was_compared() {
    let books = Books::start().await;
    books.bank.issue(D0, 1, 0, &[OPENING]);
    books.bank.issue_days(&[D1]);
    let pass = books.pass(QUICK);
    books.incomplete_for("NO_ANCHOR", None).await;
    let since = books
        .text("SELECT incomplete_since::text FROM cash_pass")
        .await;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::NoAnchor, None))
    );
    assert_eq!(books.bank.state().asked.len(), 0);
    books.incomplete_for("NO_ANCHOR", None).await;
    assert_eq!(
        books
            .text("SELECT incomplete_since::text FROM cash_pass")
            .await,
        since
    );

    books.compared("2026-01-09").await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::NoAnchor, None))
    );
    assert_eq!(books.bank.asked("issues"), 1);
    assert_eq!(books.counted("SELECT count(*) FROM cash_genesis").await, 0);
    assert!(books.pins().await.is_empty());
}

#[tokio::test]
async fn two_instances_at_once_begin_at_one_close_and_pin_each_day_once() {
    let books = Books::started_on(&[D1, D2, D3]).await;
    let (one, other) = (books.pass(QUICK), books.pass(QUICK));

    let (first, second) = tokio::join!(one.turn(), other.turn());

    let looked = [first.unwrap(), second.unwrap()];
    assert!(
        looked.contains(&Some(Looked::Whole { pinned: 3 })),
        "{looked:?}"
    );
    assert!(
        looked.contains(&None) || looked.contains(&Some(Looked::Whole { pinned: 0 })),
        "{looked:?}"
    );
    assert_eq!(
        other.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
    assert_eq!(books.counted("SELECT count(*) FROM cash_genesis").await, 1);
    assert_eq!(
        books.pins().await,
        [first_pin(D1, 0), first_pin(D2, 1), first_pin(D3, 2)]
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn the_start_holds_the_close_of_the_bank_and_the_ledger_of_the_newest_compared_day_listed() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-09T10:00:00Z", 700).await;
    books.compared("2026-01-09").await;
    books.compared(D0).await;
    books.compared(D1).await;
    books.bank.issue("2026-01-09", 1, 0, &[650]);
    books.bank.issue(D0, 3, 650, &[50]);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::DayNotListed, Some(D1)))
    );

    let start: (String, String, String, i32, String, i64, i64, bool) = sqlx::query_as(
        "SELECT genesis.account, genesis.currency, genesis.statement_day::text, genesis.revision, \
                genesis.document, genesis.bank_close, genesis.ledger_balance, \
                genesis.ledger_cut_off = basis.cut_off AND genesis.ledger_watermark = basis.watermark \
                  AND basis.day = genesis.statement_day \
         FROM cash_genesis genesis JOIN bank_balance_accepted_basis basis USING (basis_id)",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        start,
        (
            ACCOUNT.to_owned(),
            "KRW".to_owned(),
            D0.to_owned(),
            3,
            format!("{STATEMENT_SOURCE}/{ACCOUNT}/{D0}/3"),
            700,
            700,
            true
        )
    );
    assert!(books.pins().await.is_empty());
}

#[tokio::test]
async fn the_start_divides_the_entries_around_its_close_so_that_none_is_left_out_or_counted_twice()
{
    let books = Books::start().await;
    books
        .booked("before-and-seen", "2026-01-10T10:00:00Z", 1000)
        .await;
    books
        .booked("after-the-close-but-early", "2026-01-10T16:00:00Z", 5)
        .await;
    let late = books
        .open("before-but-committed-late", "2026-01-10T14:00:00Z", 200)
        .await;
    books
        .booked("before-but-behind-an-open-one", "2026-01-10T14:30:00Z", 30)
        .await;
    books.compared(D0).await;
    late.commit().await.unwrap();
    books
        .booked("after-the-start", "2026-01-10T14:45:00Z", 7)
        .await;
    books.bank.issue(D0, 1, 0, &[OPENING]);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );

    assert_eq!(
        books
            .counted("SELECT ledger_balance FROM cash_genesis")
            .await,
        1000
    );
    let within: Vec<String> = sqlx::query_scalar(
        "SELECT entry.entry_key FROM ledger_entry entry, cash_genesis genesis \
         WHERE entry.recorded_at < genesis.ledger_cut_off \
           AND entry.posting_xid < genesis.ledger_watermark ORDER BY 1",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(within, ["before-and-seen"]);
    assert_eq!(
        books
            .counted(
                "SELECT sum(line.amount)::bigint FROM ledger_line line \
                 JOIN ledger_entry entry USING (entry_key), cash_genesis genesis \
                 WHERE line.account_type = 'BANK' AND entry.recorded_at < genesis.ledger_cut_off \
                   AND entry.posting_xid < genesis.ledger_watermark"
            )
            .await,
        1000
    );
    let walked: Vec<String> = sqlx::query_scalar(
        "SELECT entry.entry_key FROM ledger_entry entry, cash_genesis genesis \
         WHERE entry.posting_xid >= genesis.walk_from ORDER BY 1",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        walked,
        [
            "after-the-close-but-early",
            "after-the-start",
            "before-but-behind-an-open-one",
            "before-but-committed-late",
        ]
    );
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_genesis genesis WHERE genesis.walk_from = \
                   (SELECT posting_xid FROM ledger_entry WHERE entry_key = 'after-the-close-but-early') \
                 AND genesis.ledger_watermark = \
                   (SELECT posting_xid FROM ledger_entry WHERE entry_key = 'before-but-committed-late')"
            )
            .await,
        1
    );
}

#[tokio::test]
async fn the_start_walks_from_its_watermark_when_no_entry_after_its_close_is_older() {
    let books = Books::start().await;
    books
        .booked("before-and-seen", "2026-01-10T10:00:00Z", 1000)
        .await;
    books.compared(D0).await;
    books
        .booked("after-the-close", "2026-01-10T16:00:00Z", 5)
        .await;
    books.bank.issue(D0, 1, 0, &[OPENING]);

    books.pass(QUICK).turn().await.unwrap();

    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_genesis genesis WHERE walk_from = ledger_watermark \
                 AND walk_from <= (SELECT posting_xid FROM ledger_entry WHERE entry_key = 'after-the-close')"
            )
            .await,
        1
    );
}

#[tokio::test]
async fn an_entry_after_the_close_that_cannot_be_walked_leaves_no_start() {
    let books = Books::start().await;
    books.compared(D0).await;
    books
        .booked("without-a-number", "2026-01-10T16:00:00Z", 5)
        .await;
    books
        .sql(
            "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
             UPDATE ledger_entry SET posting_xid = NULL WHERE entry_key = 'without-a-number'; \
             ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID",
        )
        .await;
    books.bank.issue(D0, 1, 0, &[OPENING]);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::NoAnchor, Some(D0)))
    );
    assert_eq!(books.counted("SELECT count(*) FROM cash_genesis").await, 0);
    books.incomplete_for("NO_ANCHOR", Some(D0)).await;
}

#[tokio::test]
async fn a_stale_list_begins_nothing_and_pins_nothing() {
    let books = Books::started_on(&[D1]).await;
    books.bank.state().listed_long_ago.insert(D0.to_owned());
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ListIsStale, Some(D0)))
    );
    assert_eq!(books.counted("SELECT count(*) FROM cash_genesis").await, 0);

    books.bank.state().listed_long_ago.clear();
    books.bank.state().listed_long_ago.insert(D1.to_owned());
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ListIsStale, Some(D1)))
    );
    books.incomplete_for("LIST_IS_STALE", Some(D1)).await;
    assert!(books.pins().await.is_empty());
    assert_eq!(books.bank.asked(&format!("head {D1}")), 0);
}

#[tokio::test]
async fn banking_that_does_not_answer_is_named_and_the_days_before_stay_pinned() {
    let books = Books::started_on(&[D1, D2, D3]).await;
    let pass = books.pass(QUICK);
    books.bank.state().silent = true;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
    books.incomplete_for("BANKING_DID_NOT_ANSWER", None).await;
    assert_eq!(books.counted("SELECT count(*) FROM cash_genesis").await, 0);

    books.bank.state().silent = false;
    books.bank.state().silent_about.insert(D3.to_owned());
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(2, Incomplete::BankingDidNotAnswer, Some(D3)))
    );
    assert_eq!(books.pins().await, [first_pin(D1, 0), first_pin(D2, 1)]);
    books
        .incomplete_for("BANKING_DID_NOT_ANSWER", Some(D3))
        .await;

    books.bank.state().silent_about.clear();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, Some(D3)))
    );
    books.the_wait_is_over().await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(
        books.pins().await,
        [first_pin(D1, 0), first_pin(D2, 1), first_pin(D3, 2)]
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_listed_statement_that_banking_does_not_keep_is_named_and_the_other_days_are_pinned() {
    for case in [
        "not found",
        "replaced",
        "a newer one in force",
        "of another account",
        "of another day",
        "another document",
        "another sequence",
        "kept as another revision than the lines are asked of",
    ] {
        let books = Books::started_on(&[D1, D2, D3]).await;
        let says = |field, value: Value| {
            books
                .bank
                .state()
                .head_says
                .insert(D2.to_owned(), (field, value));
        };
        match case {
            "not found" => {
                books.bank.state().not_kept.insert(D2.to_owned());
            }
            "replaced" => {
                books.bank.state().replaced.insert(D2.to_owned());
            }
            "a newer one in force" => books.bank.serve(D2, |document| document.sequence = 2),
            "of another account" => says("account", json!("another-account")),
            "of another day" => says("day", json!(D1)),
            "another document" => says("document", json!("another-document")),
            "kept as another revision than the lines are asked of" => says("revision", json!(7)),
            _ => says("sequence", json!(2)),
        }
        let pass = books.pass(QUICK);

        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(2, Incomplete::StatementNotKept, Some(D2))),
            "{case}"
        );
        assert_eq!(
            books.pins().await,
            [first_pin(D1, 0), first_pin(D3, 2)],
            "{case}"
        );
        books.incomplete_for("STATEMENT_NOT_KEPT", Some(D2)).await;
        assert_eq!(books.bank.asked(&format!("head {D2}")), 1, "{case}");
    }
}

#[tokio::test]
async fn a_day_the_list_leaves_out_is_not_an_empty_day() {
    let books = Books::started_on(&[D1]).await;
    books.bank.issue(D3, 1, OPENING + 200, &[300, -100]);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(2, Incomplete::DayNotListed, Some(D2)))
    );
    assert_eq!(
        books.pins().await,
        [
            first_pin(D1, 0),
            pin(D3, 1, OPENING + 200, OPENING + 400, 2)
        ]
    );
    books.incomplete_for("DAY_NOT_LISTED", Some(D2)).await;

    books.bank.issue(D2, 1, OPENING + 200, &[300, -200]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D3)).await;

    books.bank.issue(D2, 2, OPENING + 200, &[300, -300]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_day_the_bank_disagrees_about_is_named_and_the_other_days_are_pinned() {
    for kind in ["LIST_TAKES_BACK", "A_KIND_NOT_KNOWN_YET"] {
        let books = Books::started_on(&[D1, D2, D3]).await;
        books.bank.state().disagrees_about.insert(D2.into(), kind);
        let pass = books.pass(QUICK);

        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(2, Incomplete::BankDisagrees, Some(D2))),
            "{kind}"
        );
        assert_eq!(books.pins().await, [first_pin(D1, 0), first_pin(D3, 2)]);
        books.incomplete_for("BANK_DISAGREES", Some(D2)).await;
        books.bank.forget_what_was_asked();
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(0, Incomplete::BankDisagrees, Some(D2)))
        );
        assert_eq!(books.bank.state().asked, ["issues"]);

        books.bank.state().disagrees_about.clear();
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(Looked::Whole { pinned: 1 })
        );
        assert_eq!(books.state().await, (None, None, false, false));
    }
}

#[tokio::test]
async fn the_newest_day_and_a_pinned_day_the_bank_disagrees_about_are_not_nothing_new() {
    let (books, pass) = Books::pinned_on(&[D1, D2]).await;
    books.bank.issue(D3, 1, OPENING + 400, &[300, -100]);
    books
        .bank
        .state()
        .disagrees_about
        .insert(D3.into(), "LIST_WITHOUT_OUR_STATEMENT");

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D3)))
    );
    books.incomplete_for("BANK_DISAGREES", Some(D3)).await;

    books
        .bank
        .state()
        .disagrees_about
        .insert(D1.into(), "ONE_ISSUE_TWO_CONTENTS");
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D1)))
    );
    books.incomplete_for("BANK_DISAGREES", Some(D1)).await;
    assert_eq!(books.pins().await.len(), 2);

    books.bank.state().disagrees_about.clear();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
}

#[tokio::test]
async fn a_list_without_its_disagreements_is_not_an_answer() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books.bank.state().lists_as_before_disagreements = true;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
}

#[tokio::test]
async fn a_compared_day_the_bank_says_nothing_about_is_not_nothing_new() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books.compared(D1).await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );

    books.compared(D2).await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::DayNotListed, Some(D2)))
    );
    books.incomplete_for("DAY_NOT_LISTED", Some(D2)).await;

    books.compared(D3).await;
    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::DayNotListed, Some(D3)))
    );
    books.incomplete_for("DAY_NOT_LISTED", Some(D3)).await;

    books.bank.issue(D3, 1, OPENING + 400, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn statements_that_are_not_the_listed_ones_are_not_pinned_and_the_other_days_are() {
    for case in ["a line of another amount", "a line less"] {
        let books = Books::started_on(&[D1, D2, D3]).await;
        match case {
            "a line of another amount" => {
                books
                    .bank
                    .serve(D2, |document| document.amounts = vec![301, -101]);
            }
            _ => books
                .bank
                .serve(D2, |document| document.amounts = vec![200]),
        }
        let pass = books.pass(QUICK);

        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(2, Incomplete::ChainNotVerified, Some(D2))),
            "{case}"
        );
        assert_eq!(
            books.pins().await,
            [first_pin(D1, 0), first_pin(D3, 2)],
            "{case}"
        );
        books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;
    }
}

#[tokio::test]
async fn a_statement_that_does_not_open_with_the_close_before_it_is_pinned_and_named() {
    let books = Books::started_on(&[D1, D2, D3]).await;
    books.bank.issue(D2, 1, OPENING + 201, &[300, -100]);
    let pass = books.pass(QUICK);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(3, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(
        books.pins().await,
        [
            first_pin(D1, 0),
            pin(D2, 1, OPENING + 201, OPENING + 401, 2),
            first_pin(D3, 2)
        ]
    );
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;
    assert_eq!(
        books.waits().await,
        (0, None, false),
        "a day that does not follow is not read again"
    );

    books.bank.issue(D2, 2, OPENING + 200, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
}

#[tokio::test]
async fn an_older_issue_that_comes_back_does_not_replace_the_pinned_one() {
    let (books, pass) = Books::pinned_on(&[D1, D2]).await;
    books.bank.issue(D2, 2, OPENING + 200, &[300, -50]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    let pins = [
        first_pin(D1, 0),
        first_pin(D2, 1),
        pin(D2, 2, OPENING + 200, OPENING + 450, 2),
    ];
    assert_eq!(books.pins().await, pins);

    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.pins().await, pins);
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;

    books.bank.issue(D2, 2, OPENING + 200, &[300, -51]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.pins().await, pins);
}

#[tokio::test]
async fn a_document_pinned_for_one_day_is_not_pinned_for_another_and_the_other_days_are() {
    let (books, pass) = Books::pinned_on(&[D1, D2]).await;
    let mut pins = books.pins().await;
    books.bank.issue(D3, 1, OPENING + 400, &[300, -100]);
    books.bank.issue(D4, 1, OPENING + 600, &[300, -100]);
    books.bank.issue(D5, 1, OPENING + 800, &[300, -100]);
    let pinned = format!("{STATEMENT_SOURCE}/{ACCOUNT}/{D1}/1");
    books
        .bank
        .serve(D4, |document| document.named = Some(pinned.clone()));
    books.bank.state().listed.get_mut(D4).unwrap().named = Some(pinned);

    let looked = tokio::time::timeout(Duration::from_secs(20), pass.turn())
        .await
        .unwrap();

    assert_eq!(
        looked.unwrap(),
        Some(incomplete(2, Incomplete::ChainNotVerified, Some(D4)))
    );
    pins.push(first_pin(D3, 2));
    pins.push(first_pin(D5, 4));
    assert_eq!(books.pins().await, pins);
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D4)).await;
}

#[tokio::test]
async fn lines_that_never_end_are_read_no_further_than_the_statement_counts() {
    let books = Books::started_on(&[D1]).await;
    books.bank.state().lines_never_end = true;
    let pass = books.pass(QUICK);

    let looked = tokio::time::timeout(Duration::from_secs(20), pass.turn())
        .await
        .unwrap();

    assert_eq!(
        looked.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D1)))
    );
    assert_eq!(books.bank.asked(&format!("lines {D1}")), 2);
    assert!(books.pins().await.is_empty());
}

#[tokio::test]
async fn a_list_of_another_account_than_the_one_of_the_start_is_not_verified() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);
    books.bank.state().lists_the_account = Some("another-account");

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, None))
    );
    assert_eq!(books.pins().await, [first_pin(D1, 0)]);
    assert_eq!(books.bank.state().asked.len(), 1);
}

#[tokio::test]
async fn a_corrected_day_and_the_days_issued_again_after_it_are_read_and_no_other() {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4]).await;
    let corrected = books.bank.issue(D3, 2, OPENING + 400, &[300, -150]);
    books.bank.issue(D4, 2, corrected, &[300, -100]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 2 })
    );

    assert_eq!(
        books.pins().await,
        [
            first_pin(D1, 0),
            first_pin(D2, 1),
            first_pin(D3, 2),
            pin(D3, 2, OPENING + 400, OPENING + 550, 2),
            first_pin(D4, 3),
            pin(D4, 2, OPENING + 550, OPENING + 750, 2),
        ]
    );
    for (day, times) in [(D1, 0), (D2, 0), (D3, 2), (D4, 2)] {
        assert_eq!(books.bank.asked(&format!("head {day}")), times, "{day}");
    }
}

#[tokio::test]
async fn a_correction_whose_later_days_do_not_follow_is_pinned_and_they_are_named_until_they_are_issued_again()
 {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4]).await;
    books.bank.issue(D3, 2, OPENING + 400, &[300, -150]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D4)))
    );
    assert_eq!(books.pins().await.len(), 5);
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D4)).await;

    books.bank.forget_what_was_asked();
    for _ in 0..2 {
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(0, Incomplete::ChainNotVerified, Some(D4)))
        );
        books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D4)).await;
    }
    assert_eq!(books.bank.state().asked, ["issues", "issues"]);

    books.bank.issue(D4, 2, OPENING + 550, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(
        books.pins().await.last(),
        Some(&pin(D4, 2, OPENING + 550, OPENING + 750, 2))
    );
}

#[tokio::test]
async fn a_correction_of_a_day_that_is_not_watched_any_longer_is_pinned_and_the_sums_wait_from_the_day_that_does_not_follow()
 {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4]).await;
    let corrected = books.bank.issue(D1, 2, OPENING, &[300, -150]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.pins().await[1], pin(D1, 2, OPENING, OPENING + 150, 2));
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)))
    );

    let mut closing = corrected;
    for day in [D2, D3, D4] {
        closing = books.bank.issue(day, 2, closing, &[300, -100]);
    }
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 3 })
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_correction_of_the_day_of_the_start_is_pinned_and_the_start_and_its_lines_stay() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    let start = books
        .text("SELECT cash_genesis::text FROM cash_genesis")
        .await;
    books.bank.issue(D0, 2, 0, &[OPENING - 5, 5]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.pins().await[0], pin(D0, 2, 0, OPENING, 2));
    assert_eq!(books.bank.asked(&format!("lines {D0}")), 1);

    books.bank.issue(D0, 3, 0, &[OPENING + 50]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D1)))
    );
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D1)).await;

    books.bank.issue(D1, 2, OPENING + 50, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(
        books
            .text("SELECT cash_genesis::text FROM cash_genesis")
            .await,
        start
    );
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM cash_item WHERE statement_day = '{D0}'"
            ))
            .await,
        0
    );
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM cash_statement_taken WHERE statement_day = '{D0}'"
            ))
            .await,
        0
    );
    assert_eq!(
        books
            .counted(
                "SELECT (SELECT closing_balance FROM cash_statement_pin \
                 WHERE statement_day = genesis.statement_day ORDER BY revision DESC LIMIT 1) \
                 - bank_close FROM cash_genesis genesis"
            )
            .await,
        50
    );
}

#[tokio::test]
async fn a_correction_that_left_the_watched_days_while_the_pass_stood_still_is_pinned() {
    let (books, pass) = Books::pinned_on(&[D1, D2]).await;
    let mut closing = books.bank.issue(D2, 2, OPENING + 200, &[500, -100]);
    for day in [D3, D4, D5] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 4 })
    );
    assert_eq!(
        books.pins().await[2],
        pin(D2, 2, OPENING + 200, OPENING + 600, 2)
    );
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_pinned_day_before_the_watched_days_that_the_list_no_longer_names_is_named() {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4]).await;
    let gone = books.bank.state().listed.remove(D1).unwrap();

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::DayNotListed, Some(D1)))
    );
    books.incomplete_for("DAY_NOT_LISTED", Some(D1)).await;

    books.bank.state().listed.insert(D1.into(), gone);
    let start = books.bank.state().listed.remove(D0).unwrap();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::DayNotListed, Some(D0)))
    );

    books.bank.state().listed.insert(D0.into(), start);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
}

fn days_after_the_start(days: i64) -> Vec<String> {
    let start = day_named(D0).unwrap();
    (1..=days)
        .map(|after| (start + time::Duration::days(after)).to_string())
        .collect()
}

#[tokio::test]
async fn a_history_longer_than_the_days_read_at_once_goes_on_being_pinned() {
    let days = days_after_the_start(45);
    let days: Vec<&str> = days.iter().map(String::as_str).collect();
    let (books, pass) = Books::pinned_on(&days[..44]).await;
    assert_eq!(books.pins().await.len(), 44);

    books
        .bank
        .issue(days[44], 1, OPENING + 200 * 44, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.state().await, (None, None, false, false));
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );

    books
        .bank
        .issue(days[44], 2, OPENING + 200 * 44, &[500, -300]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    let read: Vec<String> = books
        .bank
        .state()
        .asked
        .iter()
        .filter(|asked| asked.starts_with("head"))
        .cloned()
        .collect();
    assert_eq!(read, vec![format!("head {}", days[44]); 4]);
}

#[tokio::test]
async fn a_statement_with_more_lines_than_are_read_is_named_and_not_read() {
    let books = Books::started_on(&[D1]).await;
    let many: Vec<i64> = (1..=11).collect();
    books.bank.issue(D2, 1, OPENING + 200, &many);
    let pass = books.pass(CashTiming {
        most_lines_of_a_day: 10,
        ..QUICK
    });

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::StatementTooLarge, Some(D2)))
    );
    assert_eq!(books.pins().await, [first_pin(D1, 0)]);
    books.incomplete_for("STATEMENT_TOO_LARGE", Some(D2)).await;
    assert_eq!(books.bank.asked(&format!("lines {D2}")), 0);

    let ten: Vec<i64> = (1..=10).collect();
    books.bank.issue(D2, 2, OPENING + 200, &ten);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
}

impl Books {
    async fn waits(&self) -> (i32, Option<f64>, bool) {
        sqlx::query_as(
            "SELECT stopped_times, EXTRACT(EPOCH FROM read_again_at - now())::double precision, \
             stopped_on IS NOT NULL FROM cash_pass",
        )
        .fetch_one(self.database.pool())
        .await
        .unwrap()
    }

    async fn the_wait_is_over(&self) {
        self.sql("UPDATE cash_pass SET read_again_at = now() WHERE read_again_at IS NOT NULL")
            .await;
    }

    fn read_statements(&self) -> usize {
        self.bank
            .state()
            .asked
            .iter()
            .filter(|asked| asked.starts_with("head"))
            .count()
    }
}

#[tokio::test]
async fn statements_that_keep_failing_are_read_again_ever_later_and_at_once_when_the_bank_says_other()
 {
    let books = Books::started_on(&[D1, D2, D3]).await;
    books.bank.state().not_kept.insert(D2.into());
    let pass = books.pass(CashTiming {
        reads_again_after: Duration::from_secs(60),
        reads_again_at_most_after: Duration::from_secs(200),
        ..QUICK
    });
    let stopped = Some(incomplete(0, Incomplete::StatementNotKept, Some(D2)));

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(2, Incomplete::StatementNotKept, Some(D2)))
    );
    let (times, wait, stopped_on) = books.waits().await;
    assert_eq!((times, stopped_on), (1, true));
    assert!((55.0..=60.0).contains(&wait.unwrap()), "{wait:?}");

    books.bank.forget_what_was_asked();
    let looked_at = books.text("SELECT looked_at::text FROM cash_pass").await;
    assert_eq!(pass.turn().await.unwrap(), stopped);
    assert_eq!(books.bank.state().asked, ["issues"]);
    books.incomplete_for("STATEMENT_NOT_KEPT", Some(D2)).await;
    assert_ne!(
        books.text("SELECT looked_at::text FROM cash_pass").await,
        looked_at
    );
    assert_eq!(books.waits().await.0, 1);

    for (times, seconds) in [(2, 120.0), (3, 200.0), (4, 200.0)] {
        books.the_wait_is_over().await;
        books.bank.forget_what_was_asked();
        assert_eq!(pass.turn().await.unwrap(), stopped);
        assert_eq!(books.read_statements(), 1, "{times}");
        let (counted, wait, _) = books.waits().await;
        assert_eq!(counted, times);
        assert!(
            (seconds - 5.0..=seconds).contains(&wait.unwrap()),
            "{times}: {wait:?}"
        );
    }

    books.bank.forget_what_was_asked();
    books
        .bank
        .state()
        .disagrees_about
        .insert(D3.into(), "LIST_TAKES_BACK");
    assert_eq!(pass.turn().await.unwrap(), stopped);
    assert_eq!(books.read_statements(), 1);
    assert_eq!(books.waits().await.0, 1);

    books.bank.forget_what_was_asked();
    books.bank.state().silent = true;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
    assert_eq!(books.waits().await, (0, None, false));
    books
        .incomplete_for("BANKING_DID_NOT_ANSWER", Some(D2))
        .await;

    books.bank.state().silent = false;
    books.bank.state().disagrees_about.clear();
    books.bank.state().not_kept.clear();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.waits().await, (0, None, false));
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_start_that_a_later_recount_of_its_day_contradicts_is_named_and_the_statements_go_on() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    let another_basis = |source: &str, proof: &str, total: i64, tail: i64| {
        format!(
            "SET session_replication_role = replica; \
             INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, \
               tail, cut_off, watermark, generation_id, algorithm_version, source, original_basis, \
               read_xmin, {proof}) \
             SELECT day, number + 1, original_observation_id, \
               total[1:3] || (total[4] + {total}) || total[5:7], \
               tail[1:3] || (tail[4] + {tail}) || tail[5:7], cut_off, watermark, generation_id, \
               algorithm_version, '{source}', original_basis, read_xmin, 1 \
             FROM bank_balance_accepted_basis WHERE day = '{D0}' ORDER BY number DESC LIMIT 1; \
             SET session_replication_role = origin"
        )
    };

    books
        .sql(&another_basis("LATE_ENTRY", "revision_id", 40, 40))
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );

    books
        .sql(&another_basis("RECOUNT", "recount_work_id", 7, 0))
        .await;
    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::StartNotTheLedger, Some(D0)))
    );
    books.incomplete_for("START_NOT_THE_LEDGER", Some(D0)).await;
    assert_eq!(books.pins().await, [first_pin(D1, 0), first_pin(D2, 1)]);

    books
        .bank
        .state()
        .disagrees_about
        .insert(D2.into(), "LIST_IS_OLDER");
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D2)))
    );
    books.bank.state().disagrees_about.clear();
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );

    books.bank.state().silent = true;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
    books.incomplete_for("BANKING_DID_NOT_ANSWER", None).await;
}

#[tokio::test]
async fn an_entry_before_the_close_without_a_transaction_id_is_in_the_ledger_of_the_start() {
    let books = Books::start().await;
    books.booked("of-old", "2026-01-10T10:00:00Z", 700).await;
    books
        .sql(
            "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
             UPDATE ledger_entry SET posting_xid = NULL WHERE entry_key = 'of-old'; \
             ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
               CHECK (posting_xid IS NOT NULL) NOT VALID",
        )
        .await;
    books.compared(D0).await;
    books.bank.issue(D0, 1, 0, &[700]);

    assert_eq!(
        books.pass(QUICK).turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
    assert_eq!(
        books
            .counted("SELECT ledger_balance FROM cash_genesis")
            .await,
        700
    );
}

#[tokio::test]
async fn a_store_that_refuses_the_pins_is_named() {
    let books = Books::started_on(&[D1]).await;
    let pass = books.pass(QUICK);
    books
        .sql("REVOKE INSERT ON cash_statement_pin FROM money_service")
        .await;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StoreFailed, None))
    );
    books.incomplete_for("STORE_FAILED", None).await;
    assert!(books.pins().await.is_empty());
}

#[tokio::test]
async fn the_time_since_the_statements_were_last_whole_is_kept_over_reasons_and_shown() {
    let books = Books::started_on(&[D1]).await;
    let metrics = Metrics::default();
    let gauges = CashPassGauges::register(&metrics);
    let shown = |name: &str| {
        metrics
            .encode()
            .lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.rsplit(' ').next()?.parse::<f64>().ok())
    };
    let since = |books: &Books| {
        let pool = books.database.pool().clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>("SELECT incomplete_since::text FROM cash_pass")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    books
        .sql("UPDATE cash_pass SET incomplete_since = now() - interval '2 hours'")
        .await;
    let seeded = since(&books).await;
    gauges.read(books.database.pool()).await.unwrap();
    assert!(
        shown("jaypay_cash_source_incomplete_seconds{reason=\"NO_ANCHOR\"}").unwrap() >= 7200.0
    );
    assert_eq!(
        shown("jaypay_cash_source_incomplete_seconds{reason=\"LIST_IS_STALE\"}"),
        Some(0.0)
    );
    assert_eq!(shown("jaypay_cash_pass_looked_timestamp_seconds"), None);

    let pass = books.pass(QUICK);
    books.bank.state().not_kept.insert(D1.to_owned());
    pass.turn().await.unwrap();
    books.incomplete_for("STATEMENT_NOT_KEPT", Some(D1)).await;
    assert_eq!(since(&books).await, seeded);
    gauges.read(books.database.pool()).await.unwrap();
    assert_eq!(
        shown("jaypay_cash_source_incomplete_seconds{reason=\"NO_ANCHOR\"}"),
        Some(0.0)
    );
    assert!(
        shown("jaypay_cash_source_incomplete_seconds{reason=\"STATEMENT_NOT_KEPT\"}").unwrap()
            >= 7200.0
    );
    let looked = shown("jaypay_cash_pass_looked_timestamp_seconds").unwrap();
    assert!(
        (OffsetDateTime::now_utc().unix_timestamp() as f64 - looked).abs() < 60.0,
        "{looked}"
    );

    books.bank.state().not_kept.clear();
    books.the_wait_is_over().await;
    pass.turn().await.unwrap();
    assert_eq!(since(&books).await, None);
    gauges.read(books.database.pool()).await.unwrap();
    for reason in Incomplete::ALL {
        assert_eq!(
            shown(&format!(
                "jaypay_cash_source_incomplete_seconds{{reason=\"{}\"}}",
                reason.name()
            )),
            Some(0.0)
        );
    }
}

#[tokio::test]
async fn the_store_takes_the_reasons_the_pass_names_and_not_the_one_it_no_longer_names() {
    let books = Books::start().await;
    let named = |reason: &'static str| {
        sqlx::query("UPDATE cash_pass SET incomplete_reason = $1, incomplete_since = now()")
            .bind(reason)
            .execute(books.database.pool())
    };
    for reason in Incomplete::ALL {
        named(reason.name()).await.unwrap();
    }
    assert!(named("FINAL_DAY_CORRECTED").await.is_err());
}

#[tokio::test]
async fn an_instance_waits_while_another_holds_the_lease_and_takes_over_once_it_ran_out() {
    let books = Books::started_on(&[D1]).await;
    let pass = books.pass(QUICK);
    books
        .sql(&format!(
            "UPDATE cash_pass SET lease_id = '{}', leased_by = 'an-instance-that-died', \
             leased_until = now() + interval '1 hour'",
            Uuid::new_v4()
        ))
        .await;

    assert_eq!(pass.turn().await.unwrap(), None);
    assert_eq!(books.bank.state().asked.len(), 0);
    assert!(books.pins().await.is_empty());

    books
        .sql("UPDATE cash_pass SET leased_until = now() - interval '1 second'")
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.pins().await, [first_pin(D1, 0)]);
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn a_look_longer_than_the_lease_keeps_the_lease_by_renewing_it_before_every_question() {
    let books = Books::started_on(&[D1, D2, D3]).await;
    books.bank.state().slow = Duration::from_millis(400);
    let timing = CashTiming {
        leased_for: Duration::from_millis(1200),
        ..QUICK
    };
    let (one, other) = (books.pass(timing), books.pass(timing));

    let looking = tokio::spawn(async move { one.turn().await.unwrap() });
    let started = std::time::Instant::now();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (mut refused, mut looks_after_it) = (0, 0);
    while !looking.is_finished() {
        match other.turn().await.unwrap() {
            None => refused += 1,
            Some(looked) => {
                assert_eq!(looked, Looked::Whole { pinned: 0 });
                looks_after_it += 1;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert_eq!(looking.await.unwrap(), Some(Looked::Whole { pinned: 3 }));
    assert!(started.elapsed() > 2 * timing.leased_for);
    assert!(refused >= 10, "{refused}");
    assert!(looks_after_it <= 1, "{looks_after_it}");
    assert_eq!(books.bank.asked("issues"), 3 + looks_after_it);
    assert_eq!(
        books.pins().await,
        [first_pin(D1, 0), first_pin(D2, 1), first_pin(D3, 2)]
    );
}

#[tokio::test]
async fn a_question_to_banking_ends_within_the_time_of_a_step() {
    let longer_than_a_step = Duration::from_secs(30);
    let mut books = Books::started_on(&[D1]).await;
    books.settings.request_timeout = longer_than_a_step;
    books.bank.state().slow = longer_than_a_step;
    let pass = books.pass(CashTiming {
        a_step_takes_at_most: Duration::from_secs(2),
        ..QUICK
    });
    let started = std::time::Instant::now();

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
    assert!(started.elapsed() < longer_than_a_step);
    books.incomplete_for("BANKING_DID_NOT_ANSWER", None).await;
}

#[tokio::test]
async fn an_instance_that_lost_its_lease_stops_and_writes_nothing() {
    let books = Books::started_on(&[D1]).await;
    books.bank.state().slow = Duration::from_millis(800);
    let pass = books.pass(QUICK);
    let looking = tokio::spawn(async move { pass.turn().await.unwrap() });
    books.bank.is_asked("issues").await;
    books
        .sql(&format!(
            "UPDATE cash_pass SET lease_id = '{}', leased_by = 'another-instance'",
            Uuid::new_v4()
        ))
        .await;

    assert_eq!(looking.await.unwrap(), Some(Looked::LeaseLost));
    assert!(books.pins().await.is_empty());
    assert_eq!(
        books.state().await,
        (Some("NO_ANCHOR".to_owned()), None, true, true)
    );
    assert_eq!(
        books.text("SELECT leased_by FROM cash_pass").await,
        Some("another-instance".to_owned())
    );
}

#[tokio::test]
async fn an_instance_that_read_an_older_list_gives_way_to_the_newer_pin() {
    let books = Books::started_on(&[D1]).await;
    let pass = books.pass(QUICK);
    pass.turn().await.unwrap();
    books.bank.issue(D1, 2, OPENING, &[300, -50]);
    books.bank.forget_what_was_asked();
    books.bank.state().slow = Duration::from_millis(400);
    let looking = tokio::spawn(async move { pass.turn().await.unwrap() });
    books.bank.is_asked("issues").await;
    books
        .sql(
            "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
               document, digest, opening_balance, closing_balance, line_count, listed_at) \
             SELECT account, currency, statement_day, 3, source, document || '-newer', digest, \
               opening_balance, closing_balance, line_count, now() FROM cash_statement_pin",
        )
        .await;

    assert_eq!(looking.await.unwrap(), Some(Looked::Overtaken));
    assert_eq!(books.pins().await.len(), 2);
    assert_eq!(books.state().await, (None, None, false, false));
}

#[tokio::test]
async fn the_pass_writes_to_its_own_tables_only() {
    let books = Books::start().await;
    books.booked("top-up-1", "2026-01-10T10:00:00Z", 1000).await;
    books.compared(D0).await;
    books.bank.issue(D0, 1, 0, &[OPENING]);
    books.bank.issue_days(&[D1, D2]);
    books.booked("1100001", "2026-01-11T03:00:00Z", 300).await;
    let before = books.kept_outside_the_pass().await;

    assert_eq!(
        books.pass(QUICK).turn().await.unwrap(),
        Some(Looked::Whole { pinned: 2 })
    );

    assert_eq!(books.kept_outside_the_pass().await, before);
    assert_eq!(
        books
            .counted("SELECT count(*) FROM expected_cash_movement")
            .await,
        1
    );
    assert!(
        before
            .iter()
            .any(|(table, _)| table == "bank_balance_comparison")
    );
}

#[test]
fn the_watched_days_are_five_unless_set_and_at_most_thirty_one() {
    assert_eq!(watched_days(None), Ok(5));
    assert_eq!(watched_days(Some(" ")), Ok(5));
    assert_eq!(watched_days(Some("0")), Ok(0));
    assert_eq!(watched_days(Some("31")), Ok(31));
    for refused in ["32", "-1", "five"] {
        assert_eq!(
            watched_days(Some(refused)),
            Err(format!(
                "CASH_STATEMENT_WATCHED_DAYS is {refused}, not a whole number of days from 0 to 31"
            ))
        );
    }
}
