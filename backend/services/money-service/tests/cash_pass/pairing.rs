use money_service::domain::Entry;

use super::*;

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Item {
    named: String,
    request: Option<String>,
    amount: i64,
    state: String,
    detail: Option<String>,
    open: bool,
}

fn item(
    named: &str,
    request: Option<&str>,
    amount: i64,
    state: &str,
    detail: Option<&str>,
) -> Item {
    Item {
        named: named.to_owned(),
        request: request.map(str::to_owned),
        amount,
        state: state.to_owned(),
        detail: detail.map(str::to_owned),
        open: true,
    }
}

fn unmatched(named: &str, request: &str, amount: i64) -> Item {
    item(named, Some(request), amount, "UNMATCHED", None)
}

const WHOLE: Option<Looked> = Some(Looked::Whole { pinned: 0 });
const NOON_OF_D1: &str = "2026-01-11T03:00:00Z";
const NOON_OF_D2: &str = "2026-01-12T03:00:00Z";

impl Books {
    async fn posted(&self, entry: &Entry, at: &str) {
        self.sql(&posting(entry, at, "KRW")).await;
    }

    async fn top_up(&self, id: &str, amount: i64, at: &str) {
        self.posted(&Entry::bank_to_wallet(id, "7", amount), at)
            .await;
    }

    async fn items(&self) -> Vec<Item> {
        sqlx::query_as(
            "SELECT coalesce(entry_key, transaction_number::text) AS named, request_id AS request, amount, \
             state, detail, closed_at IS NULL AS open FROM cash_item ORDER BY side, named",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn open_items(&self) -> Vec<Item> {
        let mut items = self.items().await;
        items.retain(|item| item.open);
        items
    }

    async fn matched(&self) -> Vec<(String, i64, String)> {
        sqlx::query_as(
            "SELECT request_id, transaction_number, entry_key FROM cash_allocation_bank \
             JOIN expected_cash_movement USING (account, currency, request_id) ORDER BY transaction_number",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn written(&self) -> Option<String> {
        self.text(
            "SELECT string_agg(row, ',' ORDER BY row) FROM ( \
               SELECT 'item ' || item_id || ' ' || xmin AS row FROM cash_item \
               UNION ALL SELECT 'taken ' || statement_day || ' ' || xmin FROM cash_statement_taken \
               UNION ALL SELECT 'match ' || request_id || ' ' || xmin FROM cash_allocation \
               UNION ALL SELECT 'place ' || coalesce(walked_to, '') FROM cash_pass) written",
        )
        .await
    }
}

fn posting(entry: &Entry, at: &str, currency: &str) -> String {
    let lines: Vec<String> = entry
        .lines()
        .iter()
        .map(|line| {
            format!(
                "('{}', '{}', '{}', {}, '{currency}')",
                entry.key(),
                line.account.kind.name(),
                line.account.owner,
                line.amount
            )
        })
        .collect();
    format!(
        "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{}', '{at}'); \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES {}",
        entry.key(),
        lines.join(", ")
    )
}

pub fn posting_of_a_top_up(id: &str, amount: i64, at: &str) -> String {
    posting(&Entry::bank_to_wallet(id, "7", amount), at, "KRW")
}

fn request(id: &str) -> String {
    format!("recharge-{id}")
}

async fn turned(pass: &CashPass) -> Option<Looked> {
    tokio::time::timeout(Duration::from_secs(60), pass.turn())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_line_and_an_entry_of_one_request_are_matched_once_however_often_the_pass_looks() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books.bank.issue_lines(
        D1,
        2,
        OPENING,
        &[
            (1, "recharge-a", 300),
            (2, "recharge-b-refund", -100),
            (3, "recharge-c", 40),
        ],
    );
    books.top_up("a", 300, NOON_OF_D1).await;
    books
        .posted(&Entry::recharge_released("b", 100), NOON_OF_D2)
        .await;
    books.top_up("d", 40, NOON_OF_D1).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let matched = [
        ("recharge-a".to_owned(), 1, "a".to_owned()),
        ("recharge-b-refund".to_owned(), 2, "released:b".to_owned()),
    ];
    assert_eq!(books.matched().await, matched);
    assert_eq!(
        books.open_items().await,
        [
            unmatched("3", "recharge-c", 40),
            unmatched("d", "recharge-d", 40)
        ]
    );
    let days: Vec<(String, String)> = sqlx::query_as(
        "SELECT statement_day::text, ledger_day::text FROM cash_allocation ORDER BY request_id",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        days,
        [
            (D1.to_owned(), D1.to_owned()),
            (D1.to_owned(), D2.to_owned())
        ]
    );

    let written = books.written().await;
    books.bank.forget_what_was_asked();
    for _ in 0..2 {
        assert_eq!(turned(&pass).await, WHOLE);
        assert_eq!(books.written().await, written);
    }
    assert_eq!(books.bank.state().asked, ["issues", "issues"]);
}

#[tokio::test]
async fn an_entry_that_comes_days_after_its_line_or_before_it_is_matched_when_both_are_there() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.top_up("early", 30, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(
        books.open_items().await,
        [unmatched("early", "recharge-early", 30)]
    );

    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-late", 50)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-early", 30)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    assert_eq!(
        books.open_items().await,
        [unmatched("1", "recharge-late", 50)]
    );

    books.top_up("late", 50, "2026-01-14T03:00:00Z").await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert!(books.open_items().await.is_empty());
    assert_eq!(books.matched().await.len(), 2);
}

#[tokio::test]
async fn a_gap_of_150_is_named_on_its_own_request_and_equal_totals_hide_nothing() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (1, "recharge-one", 100),
            (2, "recharge-two", 200),
            (3, "recharge-three", 150),
            (4, "recharge-of-the-bank", 70),
            (5, "recharge-other-way", -80),
        ],
    );
    for (id, amount) in [
        ("one", 100),
        ("two", 200),
        ("three", 300),
        ("of-the-ledger", 70),
        ("other-way", 80),
    ] {
        books.top_up(id, amount, NOON_OF_D1).await;
    }

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let mismatch = |named: &str, request: &str, amount| {
        item(named, Some(request), amount, "AMOUNT_MISMATCH", None)
    };
    assert_eq!(
        books.open_items().await,
        [
            mismatch("3", "recharge-three", 150),
            unmatched("4", "recharge-of-the-bank", 70),
            mismatch("5", "recharge-other-way", -80),
            unmatched("of-the-ledger", "recharge-of-the-ledger", 70),
            mismatch("other-way", "recharge-other-way", 80),
            mismatch("three", "recharge-three", 300),
        ]
    );
    assert_eq!(books.matched().await.len(), 2);
}

#[tokio::test]
async fn an_entry_that_names_no_request_or_has_another_currency_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-dollars", 50)]);
    let payout = Entry::payout("71", "5", 3000, 0)
        .confirmed_by_the_bank()
        .unwrap();
    books.posted(&payout, NOON_OF_D1).await;
    books
        .posted(&Entry::recovered("settlement-71", 9), NOON_OF_D1)
        .await;
    let dollars = Entry::bank_to_wallet("dollars", "7", 50);
    books.sql(&posting(&dollars, NOON_OF_D1, "USD")).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let nameless = |named: &str, amount, detail: &str| {
        item(named, None, amount, "SOURCE_INCOMPLETE", Some(detail))
    };
    assert_eq!(
        books.open_items().await,
        [
            unmatched("1", "recharge-dollars", 50),
            nameless("confirmed:payout:71", -3000, "PAYOUT_WITHOUT_RESERVATION"),
            unmatched("dollars", "recharge-dollars", 50),
            nameless("recovered:settlement-71", 9, "FAMILY_NAMES_NO_REQUEST"),
        ]
    );
}

#[tokio::test]
async fn several_lines_or_entries_of_one_request_are_not_chosen_between() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-twice", 50), (2, "recharge-held", 60)],
    );
    books
        .bank
        .issue_lines(D2, 1, closing, &[(3, "recharge-twice", 50)]);
    books.top_up("twice", 50, NOON_OF_D1).await;
    books.top_up("held", 60, NOON_OF_D1).await;
    books
        .posted(&Entry::recharge_held("held", 60), NOON_OF_D1)
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    let open = books.open_items().await;
    assert_eq!(open.len(), 6);
    assert!(
        open.iter().all(|item| item.state == "AMBIGUOUS"
            && item.detail.as_deref() == Some("SEVERAL_CANDIDATES")),
        "{open:?}"
    );
    assert!(books.matched().await.is_empty());
    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn an_entry_is_left_to_the_start_only_when_its_time_and_its_transaction_are_before_it() {
    let books = Books::start().await;
    books.top_up("before", 1000, "2026-01-10T10:00:00Z").await;
    books.top_up("after", 5, "2026-01-10T16:00:00Z").await;
    let mut late = books.postgres.owner().await.pool().begin().await.unwrap();
    let entry = Entry::bank_to_wallet("late", "7", 200);
    sqlx::raw_sql(sqlx::AssertSqlSafe(posting(
        &entry,
        "2026-01-10T14:00:00Z",
        "KRW",
    )))
    .execute(&mut *late)
    .await
    .unwrap();
    books.compared(D0).await;
    late.commit().await.unwrap();
    books.bank.issue(D0, 1, 0, &[OPENING]);
    books.begun_at(D0, D3).await;

    assert_eq!(turned(&books.pass(QUICK)).await, WHOLE);

    assert_eq!(
        books.open_items().await,
        [
            unmatched("after", "recharge-after", 5),
            unmatched("late", "recharge-late", 200),
        ]
    );
}

#[tokio::test]
async fn a_correction_replaces_open_lines_and_reviews_matched_ones() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let first = [
        (1, "recharge-same", 10),
        (2, "recharge-changed", 20),
        (3, "recharge-gone", 30),
        (4, "recharge-open-same", 40),
        (5, "recharge-open-changed", 50),
        (6, "recharge-open-gone", 60),
    ];
    books.bank.issue_lines(D1, 1, OPENING, &first);
    for (id, amount) in [
        ("same", 10),
        ("changed", 20),
        ("gone", 30),
        ("open-changed", 55),
    ] {
        books.top_up(id, amount, NOON_OF_D1).await;
    }
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let matched = books.matched().await;
    assert_eq!(matched.len(), 3);

    let corrected = [
        (1, "recharge-same", 10),
        (2, "recharge-changed", 25),
        (4, "recharge-open-same", 40),
        (5, "recharge-open-changed", 55),
        (7, "recharge-new", 70),
    ];
    books.bank.issue_lines(D1, 2, OPENING, &corrected);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let review = |named: &str, request: &str, amount, detail: &str| {
        item(named, Some(request), amount, "AMBIGUOUS", Some(detail))
    };
    assert_eq!(
        books.open_items().await,
        [
            review("2", "recharge-changed", 25, "ALLOCATED_LINE_CHANGED"),
            review("3", "recharge-gone", 30, "ALLOCATED_LINE_WITHDRAWN"),
            unmatched("4", "recharge-open-same", 40),
            unmatched("7", "recharge-new", 70),
        ]
    );
    let withdrawn = books
        .items()
        .await
        .into_iter()
        .find(|item| item.named == "6")
        .unwrap();
    assert!(!withdrawn.open);
    assert_eq!(withdrawn.detail.as_deref(), Some("LINE_WITHDRAWN"));
    let mut expected = matched;
    expected.push((request("open-changed"), 5, "open-changed".to_owned()));
    assert_eq!(books.matched().await, expected);
    assert_eq!(
        books
            .counted("SELECT count(DISTINCT statement_revision) FROM cash_item WHERE side = 'BANK' AND closed_at IS NULL")
            .await,
        1
    );

    books.bank.issue_lines(D1, 3, OPENING, &first);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let open = books.open_items().await;
    let named: Vec<&str> = open.iter().map(|item| item.named.as_str()).collect();
    assert_eq!(named, ["2", "3", "4", "5", "6"]);
    assert_eq!(open[3].detail.as_deref(), Some("ALLOCATED_LINE_CHANGED"));
    assert_eq!(open[4], unmatched("6", "recharge-open-gone", 60));
    assert_eq!(books.matched().await, expected);
}

#[tokio::test]
async fn a_line_that_moves_to_another_day_is_one_open_line_of_that_day() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books.bank.issue_lines(D2, 1, closing, &[]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    books.bank.issue_lines(D1, 2, OPENING, &[]);
    books
        .bank
        .issue_lines(D2, 2, OPENING, &[(1, "recharge-a", 10)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    assert_eq!(books.open_items().await, [unmatched("1", "recharge-a", 10)]);
    assert_eq!(
        books
            .text("SELECT statement_day::text FROM cash_item")
            .await,
        Some(D2.to_owned())
    );
}

#[tokio::test]
async fn a_match_that_waits_for_a_correction_of_its_day_is_not_written_from_the_replaced_lines() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books.top_up("a", 10, NOON_OF_D1).await;
    let owner = books.postgres.owner().await;
    let mut correcting = owner.pool().begin().await.unwrap();
    let corrector: i32 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT pg_backend_pid() FROM (SELECT pg_advisory_xact_lock(hashtext('cash-statement'), \
         hashtext('{ACCOUNT}:KRW:' || (DATE '{D1}' - DATE '2000-01-01')::text))) held"
    )))
    .fetch_one(&mut *correcting)
    .await
    .unwrap();

    let looking = pass.clone();
    let looking = tokio::spawn(async move { turned(&looking).await });
    tokio::time::timeout(Duration::from_secs(20), async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE NOT granted AND $1 = ANY(pg_blocking_pids(pid)))",
        )
        .bind(corrector)
        .fetch_one(owner.pool())
        .await
        .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, document, \
           digest, opening_balance, closing_balance, line_count, listed_at, generation) \
         SELECT account, currency, statement_day, 2, source, document || '-newer', digest, \
           opening_balance, closing_balance, line_count, now(), generation FROM cash_statement_pin",
    )
    .execute(&mut *correcting)
    .await
    .unwrap();
    correcting.commit().await.unwrap();

    assert_eq!(looking.await.unwrap(), Some(Looked::Overtaken));
    assert!(books.matched().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
}

#[tokio::test]
async fn two_instances_at_once_match_each_request_once() {
    let books = Books::started_on(&[]).await;
    let ids: Vec<String> = (1..=40).map(|n| format!("t{n}")).collect();
    let requests: Vec<String> = ids.iter().map(|id| request(id)).collect();
    let lines: Vec<(i64, &str, i64)> = (1..)
        .zip(&requests)
        .map(|(number, request)| (number, request.as_str(), number))
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &lines);
    for (amount, id) in (1..).zip(&ids) {
        books.top_up(id, amount, NOON_OF_D1).await;
    }
    let passes = [books.pass(QUICK), books.pass(QUICK), books.pass(QUICK)];

    let (one, two, three) =
        tokio::join!(turned(&passes[0]), turned(&passes[1]), turned(&passes[2]));

    assert!([one, two, three].contains(&Some(Looked::Whole { pinned: 1 })));
    assert_eq!(books.matched().await.len(), 40);
    assert!(books.open_items().await.is_empty());
    assert_eq!(books.items().await.len(), 80);
}

#[tokio::test]
async fn an_instance_whose_lease_was_taken_writes_no_match_of_what_it_read() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books.top_up("a", 10, NOON_OF_D1).await;
    books.bank.forget_what_was_asked();
    books.bank.state().slow = Duration::from_millis(500);
    let looking = pass.clone();
    let looking = tokio::spawn(async move { turned(&looking).await });
    books.bank.is_asked(&format!("head {D1}")).await;
    books
        .sql(&format!(
            "UPDATE cash_pass SET lease_id = '{}', leased_by = 'another-instance'",
            Uuid::new_v4()
        ))
        .await;

    assert_eq!(looking.await.unwrap(), Some(Looked::LeaseLost));
    assert!(books.matched().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
}

#[tokio::test]
async fn the_place_of_the_walk_moves_only_together_with_the_entries_it_passed() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.top_up("a", 10, NOON_OF_D1).await;
    books
        .sql("ALTER TABLE cash_item ADD CONSTRAINT refused CHECK (amount <> 10)")
        .await;

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::StoreFailed, None))
    );
    let place = "SELECT walked_to FROM cash_pass";
    assert_eq!(books.text(place).await, None);

    books
        .sql("ALTER TABLE cash_item DROP CONSTRAINT refused")
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert!(books.text(place).await.is_some());
    assert_eq!(books.open_items().await, [unmatched("a", "recharge-a", 10)]);
}

#[tokio::test]
async fn a_ledger_behind_the_place_of_the_walk_is_named_and_nothing_is_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books.top_up("a", 10, NOON_OF_D1).await;
    books
        .sql("UPDATE cash_pass SET walked_to = '999999999999'")
        .await;

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::LedgerWentBack, None))
    );
    books.incomplete_for("LEDGER_WENT_BACK", None).await;
    assert!(books.items().await.is_empty());
    assert!(books.pins().await.is_empty());
}

const AHEAD: &str = "(pg_current_xact_id()::text::bigint + 300)::text";

async fn the_server_gives_ids_past_the_place(books: &Books) {
    books
        .sql(
            "DO $$ BEGIN FOR given IN 1..400 LOOP \
               PERFORM pg_current_xact_id(); COMMIT; END LOOP; END $$",
        )
        .await;
}

async fn posted_on_both_sides_of_the_place(books: &Books) {
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-a", 10), (2, "recharge-b", 20)],
    );
    books.top_up("a", 10, NOON_OF_D1).await;
}

#[tokio::test]
async fn entries_posted_while_the_ledger_was_behind_the_place_are_taken_once_it_passed() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .sql(&format!("UPDATE cash_pass SET walked_to = {AHEAD}"))
        .await;
    posted_on_both_sides_of_the_place(&books).await;
    let behind = Some(incomplete(0, Incomplete::LedgerWentBack, None));
    assert_eq!(turned(&pass).await, behind);

    the_server_gives_ids_past_the_place(&books).await;
    books.top_up("b", 20, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.matched().await.len(), 2);
    assert!(books.open_items().await.is_empty());
}

#[tokio::test]
async fn a_replaced_incarnation_gives_up_the_place_although_no_look_saw_the_ledger_behind_it() {
    for place in [
        format!("UPDATE cash_pass SET walked_to = {AHEAD}"),
        format!(
            "ALTER TABLE cash_genesis \
               DROP CONSTRAINT cash_genesis_walks_from_no_later_than_its_watermark; \
             UPDATE cash_genesis SET walk_from = {AHEAD}::xid8"
        ),
    ] {
        let (books, pass) = Books::pinned_on(&[]).await;
        books.sql(&place).await;
        posted_on_both_sides_of_the_place(&books).await;
        the_server_gives_ids_past_the_place(&books).await;
        books
            .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
            .await;
        books.top_up("b", 20, NOON_OF_D1).await;

        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
        assert_eq!(books.matched().await.len(), 2, "{place}");
        assert!(books.open_items().await.is_empty());
        let written = books.written().await;
        assert_eq!(turned(&pass).await, WHOLE);
        assert_eq!(books.written().await, written);
    }
}

#[tokio::test]
async fn a_long_history_is_taken_over_several_looks_and_none_of_it_twice() {
    let books = Books::started_on(&[]).await;
    let pass = books.pass(CashTiming {
        entries_of_a_page: 2,
        most_pages_of_a_look: 2,
        most_pairs_of_a_look: 3,
        ..QUICK
    });
    assert_eq!(turned(&pass).await, WHOLE);
    let requests: Vec<String> = (1..=9).map(|n| request(&format!("t{n}"))).collect();
    let lines: Vec<(i64, &str, i64)> = (1..)
        .zip(&requests)
        .map(|(number, request)| (number, request.as_str(), number))
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &lines);
    for n in 1..=9 {
        books.top_up(&format!("t{n}"), n, NOON_OF_D1).await;
    }

    let mut seen = Vec::new();
    for _ in 0..4 {
        turned(&pass).await;
        let entries = books
            .counted("SELECT count(*) FROM cash_item WHERE side = 'LEDGER'")
            .await;
        seen.push((entries, books.matched().await.len()));
    }
    assert_eq!(seen, [(4, 3), (8, 6), (9, 9), (9, 9)]);
}

#[tokio::test]
async fn a_day_whose_lines_cannot_be_read_again_is_named_and_the_other_days_are_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-b", 20)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    books.top_up("a", 10, NOON_OF_D1).await;
    books.top_up("b", 20, NOON_OF_D2).await;
    books.bank.state().not_kept.insert(D1.into());

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::StatementNotKept, Some(D1)))
    );
    assert_eq!(
        books.matched().await,
        [("recharge-b".to_owned(), 2, "b".to_owned())]
    );

    books.bank.state().not_kept.clear();
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.matched().await.len(), 2);
}

#[tokio::test]
async fn lines_that_are_not_the_pinned_ones_when_they_are_read_again_match_nothing() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books.top_up("b", 10, NOON_OF_D1).await;
    books.top_up("a", 10, NOON_OF_D1).await;
    books.bank.serve(D1, |document| {
        document.requests = vec![(1, "recharge-b".to_owned())];
    });

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D1)))
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_request_already_matched_takes_no_second_entry() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books.top_up("a", 10, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-a", 10)]);
    books
        .posted(&Entry::recharge_held("a", 10), NOON_OF_D2)
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let conflict = |named: &str| {
        item(
            named,
            Some("recharge-a"),
            10,
            "AMBIGUOUS",
            Some("ALLOCATION_CONFLICT"),
        )
    };
    assert_eq!(
        books.open_items().await,
        [conflict("2"), conflict("held:a")]
    );
    assert_eq!(books.matched().await.len(), 1);
}

#[tokio::test]
async fn an_entry_judged_against_a_line_that_is_withdrawn_is_only_unmatched_again() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 50)]);
    books.top_up("a", 55, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let mismatch =
        |named: &str, amount| item(named, Some("recharge-a"), amount, "AMOUNT_MISMATCH", None);
    assert_eq!(
        books.open_items().await,
        [mismatch("1", 50), mismatch("a", 55)]
    );

    books.bank.issue_lines(D1, 2, OPENING, &[]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.open_items().await, [unmatched("a", "recharge-a", 55)]);
}

#[tokio::test]
async fn a_review_of_a_matched_line_takes_no_other_entry_of_its_request() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books.top_up("a", 10, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 12)]);
    books
        .posted(&Entry::recharge_held("a", 12), NOON_OF_D1)
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [
            item(
                "1",
                Some("recharge-a"),
                12,
                "AMBIGUOUS",
                Some("ALLOCATED_LINE_CHANGED")
            ),
            unmatched("held:a", "recharge-a", 12),
        ]
    );
}

#[tokio::test]
async fn a_pinned_day_the_bank_disagrees_about_is_neither_taken_nor_matched_until_it_is_settled() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-b", 20)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    books.top_up("a", 10, NOON_OF_D1).await;
    books.top_up("b", 20, NOON_OF_D2).await;
    let disagrees = |day: &str| {
        books.bank.state().disagrees_about = BTreeMap::from([(day.to_owned(), "LIST_IS_OLDER")]);
    };
    let of_d1 = ("recharge-a".to_owned(), 1, "a".to_owned());

    disagrees(D1);
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D1)))
    );
    assert!(books.matched().await.is_empty());

    disagrees(D2);
    let of_d2_only = Some(incomplete(0, Incomplete::BankDisagrees, Some(D2)));
    assert_eq!(turned(&pass).await, of_d2_only);
    assert_eq!(books.matched().await, std::slice::from_ref(&of_d1));

    books
        .sql(&format!(
            "DELETE FROM cash_item WHERE statement_day = '{D2}'; \
             DELETE FROM cash_statement_taken WHERE statement_day = '{D2}'"
        ))
        .await;
    assert_eq!(turned(&pass).await, of_d2_only);
    assert_eq!(books.open_items().await, [unmatched("b", "recharge-b", 20)]);

    books.bank.state().disagrees_about.clear();
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(
        books.matched().await,
        [of_d1, ("recharge-b".to_owned(), 2, "b".to_owned())]
    );
}

#[tokio::test]
async fn the_old_pin_behind_a_corrected_day_is_neither_taken_nor_matched_until_it_is_issued_again()
{
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    let of_d2 = [(2, "recharge-b", 20), (3, "recharge-c", 30)];
    books.bank.issue_lines(D2, 1, closing, &of_d2);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    books
        .sql(&format!(
            "DELETE FROM cash_item WHERE transaction_number = 3; \
             DELETE FROM cash_statement_taken WHERE statement_day = '{D2}'"
        ))
        .await;

    let corrected = books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 15)]);
    books.top_up("a", 15, NOON_OF_D1).await;
    books.top_up("b", 20, NOON_OF_D2).await;
    for pinned in [1, 0, 0] {
        books.the_wait_is_over().await;
        assert_eq!(
            turned(&pass).await,
            Some(incomplete(pinned, Incomplete::ChainNotVerified, Some(D2)))
        );
        assert_eq!(
            books.matched().await,
            [("recharge-a".to_owned(), 1, "a".to_owned())]
        );
        assert_eq!(
            books.open_items().await,
            [
                unmatched("2", "recharge-b", 20),
                unmatched("b", "recharge-b", 20)
            ]
        );
    }

    books.bank.issue_lines(D2, 2, corrected, &of_d2);
    assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
    assert_eq!(books.matched().await.len(), 2);
    assert_eq!(books.open_items().await, [unmatched("3", "recharge-c", 30)]);
}
