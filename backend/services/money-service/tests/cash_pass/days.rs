use std::sync::Arc;

use money_service::{
    adapter::{cash_days::CashDays, web::cash_reconciliation_routes},
    domain::Entry,
};

use super::{
    inside::given_up,
    pairing::{NOON_OF_D1, NOON_OF_D2, WHOLE, posting, turned},
    *,
};

const KEPT_AS_THE_FIRST: i32 = 41;
const KEPT_AS_ANOTHER: i32 = 2;

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Judged {
    day: String,
    number: i32,
    outcome: String,
    gap: i64,
    ledger_only: i64,
    bank_only: i64,
    timing_items: i32,
    exceptions: i32,
    reviews: i32,
    payouts: i32,
    agreement: String,
}

fn judged(
    day: &str,
    number: i32,
    outcome: &str,
    gap: i64,
    [ledger_only, bank_only]: [i64; 2],
    [timing_items, exceptions, reviews, payouts]: [i32; 4],
    agreement: &str,
) -> Judged {
    Judged {
        day: day.to_owned(),
        number,
        outcome: outcome.to_owned(),
        gap,
        ledger_only,
        bank_only,
        timing_items,
        exceptions,
        reviews,
        payouts,
        agreement: agreement.to_owned(),
    }
}

fn balanced(day: &str, number: i32, agreement: &str) -> Judged {
    judged(day, number, "BALANCED", 0, [0, 0], [0, 0, 0, 0], agreement)
}

impl Books {
    async fn compared_as(&self, day: &str, topped_up: i64, revision: i32) {
        let after = std::mem::replace(&mut *self.last_day.lock().unwrap(), day.to_owned());
        let mut said = reconciled(day, topped_up, [0, 0, topped_up], [0, 0]);
        said["revision"] = json!(revision);
        self.bank.state().balances.insert(after, said);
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

    async fn results(&self) -> Vec<Judged> {
        sqlx::query_as(
            "SELECT statement_day::text AS day, number, outcome, gap, ledger_only, bank_only, \
               timing_items, exceptions, reviews, payouts, agreement \
             FROM cash_bridge_result ORDER BY statement_day, number",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn shows(&self) -> Shown {
        let days = Arc::new(CashDays::new(self.database.pool().clone(), QUICK.watch));
        Shown(format!(
            "http://{}",
            serve(cash_reconciliation_routes(days)).await
        ))
    }
}

struct Shown(String);

impl Shown {
    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let answer = reqwest::get(format!("{}/ledger/cash-reconciliation/{path}", self.0))
            .await
            .unwrap();
        (answer.status(), answer.json().await.unwrap_or(Value::Null))
    }

    async fn days(&self, from: &str, to: &str) -> Vec<Value> {
        let (status, body) = self.get(&format!("days?from={from}&to={to}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["days"].as_array().unwrap().clone()
    }

    async fn waits(&self, from: &str, to: &str) -> Vec<(String, Value, Value)> {
        self.days(from, to)
            .await
            .into_iter()
            .map(|day| {
                (
                    day["day"].as_str().unwrap().to_owned(),
                    day["result"].clone(),
                    day["waitsFor"].clone(),
                )
            })
            .collect()
    }
}

fn waiting(day: &str, reason: &str, since: Option<&str>) -> (String, Value, Value) {
    (
        day.to_owned(),
        Value::Null,
        json!({ "reason": reason, "day": since }),
    )
}

fn shown_as(day: &str, result: &str) -> (String, Value, Value) {
    (day.to_owned(), json!(result), Value::Null)
}

async fn one_matched_day() -> (Books, CashPass) {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    (books, pass)
}

#[tokio::test]
async fn a_day_whose_lines_and_entries_are_all_matched_is_balanced_and_is_written_once() {
    let (books, pass) = one_matched_day().await;

    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    let kept: (i64, i64, i64, i64, i32, String) = sqlx::query_as(
        "SELECT result.ledger_balance, result.bank_close, result.ledger_at_start, result.bank_at_start, \
           result.statement_revision, result.walked_through::text \
         FROM cash_bridge_result result",
    )
    .fetch_one(books.database.pool())
    .await
    .unwrap();
    assert_eq!(&kept.0, &300);
    assert_eq!(
        (kept.1, kept.2, kept.3, kept.4),
        (OPENING + 300, 0, OPENING, 1)
    );
    assert!(kept.5.parse::<u64>().unwrap() > 0);

    let written = books
        .text("SELECT string_agg(xmin::text, ',') FROM cash_bridge_result")
        .await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(turned(&books.pass(QUICK)).await, WHOLE);
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    assert_eq!(
        books
            .text("SELECT string_agg(xmin::text, ',') FROM cash_bridge_result")
            .await,
        written
    );
}

#[tokio::test]
async fn an_entry_without_its_line_alone_makes_a_day_a_difference() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.top_up("b", 70, NOON_OF_D1).await;
    books.compared_as(D1, 370, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.results().await,
        [judged(
            D1,
            1,
            "DIFFERENCE",
            0,
            [70, 0],
            [0, 1, 0, 0],
            "STRICTER"
        )]
    );
}

#[tokio::test]
async fn a_line_without_its_entry_alone_makes_a_day_a_difference() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-a", 300), (2, "recharge-z", 40)],
    );
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.results().await,
        [judged(
            D1,
            1,
            "DIFFERENCE",
            0,
            [0, 40],
            [0, 1, 0, 0],
            "STRICTER"
        )]
    );
}

#[tokio::test]
async fn an_entry_and_a_line_that_cancel_but_are_not_matched_are_a_difference_the_sums_missed() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(2, "recharge-z", 70)]);
    books.top_up("b", 70, NOON_OF_D1).await;
    books.compared_as(D1, 70, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.results().await,
        [judged(
            D1,
            1,
            "DIFFERENCE",
            0,
            [70, 70],
            [0, 2, 0, 0],
            "STRICTER"
        )]
    );
    assert_eq!(
        books
            .text("SELECT outcome FROM bank_balance_comparison WHERE day = '2026-01-11'")
            .await
            .as_deref(),
        Some("AGREES")
    );
}

#[tokio::test]
async fn a_matched_entry_that_is_no_longer_an_item_leaves_a_gap_without_any_open_item() {
    let (books, pass) = one_matched_day().await;
    books
        .sql(
            "SET session_replication_role = replica; \
             DELETE FROM cash_item WHERE side = 'LEDGER'; \
             SET session_replication_role = origin",
        )
        .await;

    assert_eq!(turned(&pass).await, WHOLE);

    assert_eq!(
        books.results().await,
        [
            balanced(D1, 1, "SAME"),
            judged(D1, 2, "DIFFERENCE", 300, [0, 300], [1, 0, 0, 0], "STRICTER")
        ]
    );
}

#[tokio::test]
async fn a_line_of_the_next_day_explains_an_entry_and_the_first_result_stays_as_it_was_given() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books.bank.issue_lines(D1, 1, OPENING, &[]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let first = judged(D1, 1, "DIFFERENCE", 0, [300, 0], [0, 1, 0, 0], "STRICTER");
    assert_eq!(books.results().await, std::slice::from_ref(&first));
    let first_as_written = books
        .text("SELECT result::text FROM cash_bridge_result result")
        .await;

    books
        .bank
        .issue_lines(D2, 1, closing, &[(1, "recharge-a", 300)]);
    books.compared_as(D2, 300, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.results().await,
        [
            first,
            judged(D1, 2, "BALANCED", 0, [300, 0], [1, 0, 0, 0], "SAME"),
            balanced(D2, 1, "SAME"),
        ]
    );
    assert_eq!(
        books
            .text("SELECT result::text FROM cash_bridge_result result WHERE number = 1 AND statement_day = '2026-01-11'")
            .await,
        first_as_written
    );
    let shown = books.shows().await;
    let day = &shown.days(D1, D1).await[0];
    assert_eq!(day["result"], "BALANCED");
    assert_eq!(day["corrected"], false);
    assert_eq!(day["results"], 2);
    assert_eq!(day["first"]["result"], "DIFFERENCE");
    assert_eq!(day["first"]["exceptions"], 1);
    assert_eq!(day["judged"]["timingItems"], 1);
    let (status, history) = shown.get(&format!("days?day={D1}&history=true")).await;
    assert_eq!(status, StatusCode::OK);
    let history = history["days"][0]["history"].as_array().unwrap().clone();
    assert_eq!(history.len(), 2);
    assert_eq!(
        (
            &history[0]["number"],
            &history[0]["result"],
            &history[1]["result"]
        ),
        (&json!(1), &json!("DIFFERENCE"), &json!("BALANCED"))
    );
}

#[tokio::test]
async fn an_entry_committed_after_the_ledger_of_a_day_was_accepted_counts_from_the_day_that_has_it()
{
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    let late = books.open("late", NOON_OF_D1, 50).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    late.commit().await.unwrap();

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);

    books.bank.issue_lines(D2, 1, closing, &[]);
    books.compared_as(D2, 350, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    let results = books.results().await;
    assert_eq!(results[0], balanced(D1, 1, "SAME"));
    assert_eq!(
        results.last().unwrap(),
        &judged(D2, 1, "DIFFERENCE", 0, [50, 0], [0, 1, 0, 0], "STRICTER")
    );
}

#[tokio::test]
async fn the_days_from_the_one_that_stopped_the_pass_are_not_judged_and_the_ones_before_are() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    for day in [D2, D3] {
        closing = books.bank.issue_lines(day, 1, closing, &[]);
    }
    for day in [D1, D2, D3] {
        books.compared_as(day, 300, KEPT_AS_THE_FIRST).await;
    }
    books
        .bank
        .state()
        .disagrees_about
        .insert(D2.into(), "LIST_IS_OLDER");

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(2, Incomplete::BankDisagrees, Some(D2)))
    );

    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    let shown = books.shows().await;
    assert_eq!(
        shown.waits(D0, D4).await,
        [
            waiting(D0, "BEFORE_THE_START", Some(D0)),
            shown_as(D1, "BALANCED"),
            waiting(D2, "BANK_DISAGREES", Some(D2)),
            waiting(D3, "BANK_DISAGREES", Some(D2)),
            waiting(D4, "BANK_DISAGREES", Some(D2)),
        ]
    );
    let (status, items) = shown.get("items?open=true").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(items["items"], json!([]));

    books.bank.state().disagrees_about.clear();
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(
        shown.waits(D1, D4).await,
        [
            shown_as(D1, "BALANCED"),
            shown_as(D2, "BALANCED"),
            shown_as(D3, "BALANCED"),
            waiting(D4, "STATEMENT_NOT_PINNED", Some(D4)),
        ]
    );
}

#[tokio::test]
async fn a_start_that_is_not_the_ledger_leaves_every_day_unjudged_whatever_else_stops_the_pass() {
    let (books, pass) = one_matched_day().await;
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    books
        .sql(&format!(
            "SET session_replication_role = replica; \
             INSERT INTO bank_balance_accepted_basis (day, number, original_observation_id, total, \
               tail, cut_off, watermark, generation_id, algorithm_version, source, original_basis, \
               read_xmin, recount_work_id) \
             SELECT day, number + 1, original_observation_id, \
               total[1:3] || (total[4] + 7) || total[5:7], tail, cut_off, watermark, generation_id, \
               algorithm_version, 'RECOUNT', original_basis, read_xmin, 1 \
             FROM bank_balance_accepted_basis WHERE day = '{D0}' ORDER BY number DESC LIMIT 1; \
             SET session_replication_role = origin"
        ))
        .await;
    let closing = OPENING + 300;
    books.bank.issue_lines(D2, 1, closing, &[]);
    books.compared_as(D2, 300, KEPT_AS_THE_FIRST).await;

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(1, Incomplete::StartNotTheLedger, Some(D0)))
    );

    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    let shown = books.shows().await;
    let not_the_ledger = [
        waiting(D1, "START_NOT_THE_LEDGER", Some(D0)),
        waiting(D2, "START_NOT_THE_LEDGER", Some(D0)),
        waiting(D3, "START_NOT_THE_LEDGER", Some(D0)),
    ];
    assert_eq!(shown.waits(D1, D3).await, not_the_ledger);

    books
        .bank
        .state()
        .disagrees_about
        .insert(D2.into(), "LIST_IS_OLDER");
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::BankDisagrees, Some(D2)))
    );
    books.incomplete_for("BANK_DISAGREES", Some(D2)).await;
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    assert_eq!(shown.waits(D1, D3).await, not_the_ledger);
    let (_, body) = shown.get(&format!("days?from={D1}&to={D1}")).await;
    assert_eq!(body["start"]["isTheLedger"], false);
}

#[tokio::test]
async fn a_day_waits_for_what_is_not_known_of_it_and_shows_no_result_of_other_inputs() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let shown = books.shows().await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    assert_eq!(
        shown.waits(D1, D1).await,
        [waiting(D1, "STATEMENT_NOT_PINNED", Some(D1))]
    );

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert!(books.results().await.is_empty());
    assert_eq!(
        shown.waits(D1, D1).await,
        [waiting(D1, "LEDGER_NOT_ACCEPTED", Some(D1))]
    );

    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    assert_eq!(
        shown.waits(D1, D1).await,
        [waiting(D1, "NOT_JUDGED_YET", Some(D1))]
    );

    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(shown.waits(D1, D1).await, [shown_as(D1, "BALANCED")]);

    books.sql("DELETE FROM cash_statement_taken").await;
    assert_eq!(
        shown.waits(D1, D2).await,
        [
            waiting(D1, "LINES_NOT_TAKEN", Some(D1)),
            waiting(D2, "LINES_NOT_TAKEN", Some(D1))
        ]
    );
    assert_eq!(turned(&pass).await, WHOLE);

    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 300)]);
    books
        .sql(
            "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
               document, digest, opening_balance, closing_balance, line_count, listed_at) \
             SELECT account, currency, statement_day, 2, source, document || '-again', digest, \
               opening_balance, closing_balance, line_count, now() FROM cash_statement_pin; \
             INSERT INTO cash_statement_taken (account, currency, statement_day, revision) \
             SELECT account, currency, statement_day, revision FROM cash_statement_pin \
             ON CONFLICT DO NOTHING",
        )
        .await;
    assert_eq!(
        shown.waits(D1, D1).await,
        [waiting(D1, "NOT_JUDGED_YET", Some(D1))]
    );
}

#[tokio::test]
async fn a_corrected_line_that_was_matched_is_reviewed_and_explains_its_change_but_the_day_is_no_longer_balanced()
 {
    let (books, pass) = one_matched_day().await;
    let closing = books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 290)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let changed = judged(
        D1,
        2,
        "DIFFERENCE",
        0,
        [0, -10],
        [0, 1, 1, 0],
        "NOT_COMPARABLE",
    );
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME"), changed]);
    let shown = books.shows().await;
    let (_, items) = shown.get(&format!("items?day={D1}&open=true")).await;
    assert_eq!(items["items"].as_array().unwrap().len(), 1);
    let review = &items["items"][0];
    assert_eq!(
        (&review["detail"], &review["amount"], &review["review"]),
        (
            &json!("ALLOCATED_LINE_CHANGED"),
            &json!("290"),
            &json!({
                "matchedAmount": "300",
                "matchedDay": D1,
                "matchedBy": "ALLOCATION",
                "addsToBankOnly": "-10",
            })
        )
    );

    books.bank.issue_lines(D1, 3, OPENING, &[]);
    assert_eq!(closing, OPENING + 290);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(
        books.results().await.last().unwrap(),
        &judged(
            D1,
            3,
            "DIFFERENCE",
            0,
            [0, -300],
            [0, 1, 1, 0],
            "NOT_COMPARABLE"
        )
    );
    let day = &shown.days(D1, D1).await[0];
    assert_eq!(day["statement"]["revision"], 3);
    assert_eq!(day["statement"]["pins"], 3);
    assert_eq!(day["judged"]["reviews"], 1);
    assert_eq!(day["corrected"], true);
}

#[tokio::test]
async fn a_corrected_line_of_a_pair_inside_the_bank_is_reviewed_in_the_same_way() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-x", 300)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-x-refund", -300)]);
    books.sql(&given_up("x", 300).sql()).await;
    books.compared_as(D1, 0, KEPT_AS_THE_FIRST).await;
    books.compared_as(D2, 0, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    assert_eq!(
        books.results().await,
        [
            judged(D1, 1, "BALANCED", 0, [0, 300], [1, 0, 0, 0], "SAME"),
            balanced(D2, 1, "SAME"),
        ]
    );

    books
        .bank
        .issue_lines(D2, 2, closing, &[(2, "recharge-x-refund", -280)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let results = books.results().await;
    assert_eq!(results.len(), 3, "{results:?}");
    assert_eq!(
        results[2],
        judged(
            D2,
            2,
            "DIFFERENCE",
            0,
            [0, 20],
            [0, 1, 1, 0],
            "NOT_COMPARABLE"
        )
    );
    let (_, items) = books.shows().await.get("items").await;
    assert_eq!(items["items"][0]["review"]["matchedBy"], "PAIR");
    assert_eq!(items["items"][0]["review"]["addsToBankOnly"], "20");
}

#[tokio::test]
async fn a_corrected_close_of_the_start_keeps_the_start_and_stays_a_gap_of_every_day() {
    let (books, pass) = one_matched_day().await;
    books.bank.issue(D0, 2, 0, &[OPENING - 10]);
    books
        .bank
        .issue_lines(D1, 2, OPENING - 10, &[(1, "recharge-a", 300)]);

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    assert_eq!(
        books.results().await,
        [
            balanced(D1, 1, "SAME"),
            judged(
                D1,
                2,
                "DIFFERENCE",
                10,
                [0, 0],
                [0, 0, 0, 0],
                "NOT_COMPARABLE"
            )
        ]
    );
    let (_, body) = books
        .shows()
        .await
        .get(&format!("days?from={D1}&to={D1}"))
        .await;
    assert_eq!(body["start"]["bankAtStart"], "1000");
    assert_eq!(body["start"]["bankCloseListedNow"], "990");
    assert_eq!(body["days"][0]["judged"]["bankAtStart"], "1000");
    assert_eq!(body["days"][0]["judged"]["gap"], "10");
}

#[tokio::test]
async fn a_payout_stays_an_open_item_and_its_day_is_not_balanced() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(9, "payout-71", -3000)]);
    let payout = Entry::payout("71", "5", 3000, 0)
        .confirmed_by_the_bank()
        .unwrap();
    books.posted(&payout, NOON_OF_D1).await;
    let dollars = Entry::bank_to_wallet("dollars", "7", 50);
    books.sql(&posting(&dollars, NOON_OF_D1, "USD")).await;
    books.compared_as(D1, -2950, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.results().await,
        [judged(
            D1,
            1,
            "DIFFERENCE",
            0,
            [-2950, -3000],
            [0, 3, 0, 1],
            "STRICTER"
        )]
    );
    let (_, items) = books.shows().await.get(&format!("items?day={D1}")).await;
    let payouts: Vec<&Value> = items["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["payout"] == true)
        .collect();
    assert_eq!(payouts.len(), 1);
    assert_eq!(payouts[0]["entryKey"], "confirmed:payout:71");
}

#[tokio::test]
async fn the_sums_that_found_a_difference_where_the_items_found_none_are_named() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 299, KEPT_AS_THE_FIRST).await;
    books.bank.issue_lines(D2, 1, closing, &[]);
    books.compared_as(D2, 300, KEPT_AS_ANOTHER).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    assert_eq!(
        books.results().await,
        [balanced(D1, 1, "MISSED"), balanced(D2, 1, "NOT_COMPARABLE")]
    );
    let day = &books.shows().await.days(D1, D1).await[0];
    assert_eq!(
        day["judged"]["aggregate"],
        json!({ "outcome": "DIFFERENCE_FOUND", "unexplained": "1", "statementRevision": 41 })
    );
    assert_eq!(day["judged"]["agreement"], "MISSED");
}

#[tokio::test]
async fn an_instance_that_lost_its_lease_while_it_looked_writes_no_result_over_the_newer_one() {
    let (books, _) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    books.bank.state().slow = Duration::from_millis(800);
    let older = books.pass(QUICK);
    let looking = tokio::spawn(async move { older.turn().await.unwrap() });
    books.bank.is_asked("issues").await;
    books
        .sql("UPDATE cash_pass SET lease_id = NULL, leased_by = NULL, leased_until = NULL")
        .await;
    books.bank.state().slow = Duration::ZERO;
    assert_eq!(
        turned(&books.pass(QUICK)).await,
        Some(Looked::Whole { pinned: 1 })
    );
    let newer = books
        .text("SELECT string_agg(result::text, ',') FROM cash_bridge_result result")
        .await;
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);

    assert!(matches!(
        looking.await.unwrap(),
        Some(Looked::LeaseLost | Looked::Overtaken)
    ));

    assert_eq!(
        books
            .text("SELECT string_agg(result::text, ',') FROM cash_bridge_result result")
            .await,
        newer
    );
}

#[tokio::test]
async fn a_result_names_the_statement_and_the_ledger_it_was_counted_from_also_after_a_correction() {
    let (books, pass) = one_matched_day().await;
    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 290)]);
    books.top_up("c", 5, NOON_OF_D2).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.results().await.len(), 2);

    let counted_again: Vec<(i32, bool, bool, bool)> = sqlx::query_as(
        "SELECT result.number, \
           result.ledger_balance = (SELECT coalesce(sum(line.amount), 0) FROM ledger_line line \
             JOIN ledger_entry entry USING (entry_key) \
             WHERE line.account_type = 'BANK' AND entry.recorded_at < basis.cut_off \
               AND entry.posting_xid < basis.watermark), \
           result.bank_close = pin.closing_balance, \
           pin.document = 'pretend-bank/settlement/2026-01-11/' || result.statement_revision \
             AND length(pin.digest) = 32 AND pin.kept_revision = result.statement_revision + 40 \
         FROM cash_bridge_result result \
         JOIN bank_balance_accepted_basis basis USING (basis_id) \
         JOIN cash_statement_pin pin ON pin.statement_day = result.statement_day \
           AND pin.revision = result.statement_revision \
         ORDER BY result.number",
    )
    .fetch_all(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        counted_again,
        [(1, true, true, true), (2, true, true, true)]
    );
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_bridge_result result \
                 JOIN bank_balance_accepted_basis basis USING (basis_id) \
                 WHERE result.walked_through < basis.watermark"
            )
            .await,
        0
    );
}

#[tokio::test]
async fn the_days_and_the_items_are_asked_for_in_one_way_and_are_not_empty_when_they_were_not_read()
{
    let (books, pass) = Books::pinned_on(&[]).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (1, "recharge-p", 10),
            (2, "recharge-q", 20),
            (3, "recharge-r", 30),
        ],
    );
    books.compared_as(D1, 0, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books.top_up("later", 5, NOON_OF_D2).await;
    assert_eq!(turned(&pass).await, WHOLE);
    let shown = books.shows().await;

    for refused in [
        "days",
        "days?from=2026-01-11",
        "days?from=2026-01-12&to=2026-01-11",
        "days?from=2026-01-11&to=2026-04-21",
        "days?from=2026-01-11&to=2026-01-12&history=true",
        "days?from=2026-01-11&to=2026-01-12&day=2026-01-11",
        "days?day=2026-01-11&day=2026-01-12",
        "days?day=11-01-2026",
        "days?day=2026-01-11&history=yes",
    ] {
        let (status, body) = shown.get(refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(body["error"], "INVALID_DAYS", "{refused}");
    }
    for refused in [
        "items?open=false",
        "items?day=today",
        "items?day=2026-01-11&day=2026-01-12",
    ] {
        let (status, body) = shown.get(refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(body["error"], "INVALID_ITEMS_ASKED", "{refused}");
    }
    assert_eq!(shown.get("items?size=0").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(shown.days(D1, "2026-04-20").await.len(), 100);

    let (_, first) = shown.get("items?size=2").await;
    let numbers = |page: &Value| -> Vec<String> {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                item["transactionNumber"]
                    .as_str()
                    .or(item["entryKey"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(numbers(&first), ["1", "2"]);
    let after = first["nextAfter"].as_str().unwrap();
    let (_, second) = shown.get(&format!("items?size=2&after={after}")).await;
    assert_eq!(numbers(&second), ["3", "later"]);
    assert_eq!(second["nextAfter"], Value::Null);
    let (_, of_d1) = shown.get(&format!("items?day={D1}")).await;
    assert_eq!(numbers(&of_d1), ["1", "2", "3"]);
    assert_eq!(of_d1["ledgerOfTheDay"]["cutOff"], "2026-01-11T15:00:00Z");
    let (_, of_d0) = shown.get(&format!("items?day={D0}")).await;
    assert_eq!(numbers(&of_d0), Vec::<String>::new());

    books.database.pool().close().await;
    for path in ["days?day=2026-01-11", "items"] {
        let (status, body) = shown.get(path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(body["error"], "CASH_RECONCILIATION_NOT_READ", "{path}");
    }
}

#[tokio::test]
async fn nothing_is_shown_as_a_result_before_there_is_a_start() {
    let books = Books::start().await;
    let shown = books.shows().await;

    assert_eq!(
        shown.waits(D1, D2).await,
        [
            waiting(D1, "NO_ANCHOR", None),
            waiting(D2, "NO_ANCHOR", None)
        ]
    );
    let (status, items) = shown.get("items").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(items["started"], false);
}

#[tokio::test]
async fn a_day_that_stops_the_pass_is_not_judged_although_it_is_pinned_and_its_lines_are_taken() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.bank.issue_lines(D2, 1, closing + 5, &[]);
    books.top_up("a", 300, NOON_OF_D1).await;
    for day in [D1, D2] {
        books.compared_as(day, 300, KEPT_AS_THE_FIRST).await;
    }

    assert_eq!(
        turned(&pass).await,
        Some(incomplete(2, Incomplete::ChainNotVerified, Some(D2)))
    );

    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM cash_statement_taken WHERE statement_day = '{D2}'"
            ))
            .await,
        1
    );
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_day_is_not_judged_before_the_walk_passed_the_watermark_of_its_ledger() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.compared_as(D1, 300, KEPT_AS_THE_FIRST).await;
    books
        .sql(&format!(
            "UPDATE bank_balance_accepted_basis SET watermark = '900000000'::xid8 WHERE day = '{D1}'"
        ))
        .await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.results().await.is_empty());
    assert_eq!(
        books.shows().await.waits(D1, D1).await,
        [waiting(D1, "NOT_JUDGED_YET", Some(D1))]
    );
}

#[tokio::test]
async fn a_look_that_left_requests_for_the_next_one_judges_no_day() {
    let books = Books::started_on(&[]).await;
    let pass = books.pass(CashTiming {
        most_pairs_of_a_look: 1,
        ..QUICK
    });
    assert_eq!(turned(&pass).await, WHOLE);
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-a", 300), (2, "recharge-b", 200)],
    );
    books.top_up("a", 300, NOON_OF_D1).await;
    books.top_up("b", 200, NOON_OF_D1).await;
    books.compared_as(D1, 500, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.open_items().await.len(), 2);
    assert!(books.results().await.is_empty());

    for _ in 0..3 {
        assert_eq!(turned(&pass).await, WHOLE);
    }
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_line_of_a_later_day_does_not_count_for_the_day_before_it() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-z", 40)]);
    books.top_up("a", 300, NOON_OF_D1).await;
    for day in [D1, D2] {
        books.compared_as(day, 300, KEPT_AS_THE_FIRST).await;
    }

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));

    assert_eq!(
        books.results().await,
        [
            balanced(D1, 1, "SAME"),
            judged(D2, 1, "DIFFERENCE", 0, [0, 40], [0, 1, 0, 0], "STRICTER")
        ]
    );
}

async fn the_only_open_item(shown: &Shown) -> Value {
    let (_, items) = shown.get("items").await;
    let items = items["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{items:?}");
    items[0].clone()
}

#[tokio::test]
async fn a_matched_line_that_moved_to_another_day_and_then_went_stays_under_review() {
    let (books, pass) = one_matched_day().await;
    books.bank.issue_lines(D1, 2, OPENING, &[]);
    books
        .bank
        .issue_lines(D2, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.compared_as(D2, 300, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    let shown = books.shows().await;
    assert_eq!(
        the_only_open_item(&shown).await["detail"],
        "ALLOCATED_LINE_CHANGED"
    );

    books.bank.issue_lines(D2, 2, OPENING, &[]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let review = the_only_open_item(&shown).await;
    assert_eq!(review["detail"], "ALLOCATED_LINE_WITHDRAWN");
    assert_eq!(review["review"]["addsToBankOnly"], "-300");
    let results = books.results().await;
    let last_of = |day: &str| results.iter().rfind(|result| result.day == day).unwrap();
    for day in [D1, D2] {
        let result = last_of(day);
        assert_eq!(
            (
                result.outcome.as_str(),
                result.gap,
                result.bank_only,
                result.exceptions,
                result.reviews
            ),
            ("DIFFERENCE", 0, -300, 1, 1),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn a_line_of_a_pair_that_moved_to_another_day_and_then_went_stays_under_review() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-x", 300)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-x-refund", -300)]);
    books.sql(&given_up("x", 300).sql()).await;
    for day in [D1, D2] {
        books.compared_as(day, 0, KEPT_AS_THE_FIRST).await;
    }
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    books.bank.issue_lines(D2, 2, closing, &[]);
    books
        .bank
        .issue_lines(D3, 1, closing, &[(2, "recharge-x-refund", -300)]);
    books.compared_as(D3, 0, KEPT_AS_THE_FIRST).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    let shown = books.shows().await;
    assert_eq!(
        the_only_open_item(&shown).await["detail"],
        "ALLOCATED_LINE_CHANGED"
    );

    books.bank.issue_lines(D3, 2, closing, &[]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let review = the_only_open_item(&shown).await;
    assert_eq!(review["detail"], "ALLOCATED_LINE_WITHDRAWN");
    assert_eq!(review["review"]["matchedBy"], "PAIR");
    let results = books.results().await;
    let last = results.iter().rfind(|result| result.day == D3).unwrap();
    assert_eq!(
        (
            last.outcome.as_str(),
            last.gap,
            last.bank_only,
            last.exceptions,
            last.reviews
        ),
        ("DIFFERENCE", 0, 300, 1, 1),
        "{last:?}"
    );
}

#[tokio::test]
async fn a_reviewed_line_the_bank_lists_again_as_it_was_matched_adds_nothing_and_stays_under_review()
 {
    for changed_to in [&[(1, "recharge-a", 290)][..], &[][..]] {
        let (books, pass) = one_matched_day().await;
        books.bank.issue_lines(D1, 2, OPENING, changed_to);
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
        books
            .bank
            .issue_lines(D1, 3, OPENING, &[(1, "recharge-a", 300)]);
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

        let review = the_only_open_item(&books.shows().await).await;
        assert_eq!(
            (
                &review["detail"],
                &review["amount"],
                &review["review"]["addsToBankOnly"]
            ),
            (&json!("ALLOCATED_LINE_CHANGED"), &json!("300"), &json!("0"))
        );
        assert_eq!(
            books.results().await.last().unwrap(),
            &judged(
                D1,
                3,
                "DIFFERENCE",
                0,
                [0, 0],
                [0, 1, 1, 0],
                "NOT_COMPARABLE"
            )
        );
    }
}

#[tokio::test]
async fn days_far_from_the_pinned_ones_are_answered_without_counting_the_days_between() {
    let (books, _pass) = one_matched_day().await;
    let shown = books.shows().await;

    let began = std::time::Instant::now();
    let asked = shown.waits("9999-09-01", "9999-12-01").await;
    let took = began.elapsed();
    assert!(
        took < std::time::Duration::from_secs(1),
        "the days up to the year 9999 were counted in {took:?}"
    );

    assert_eq!(asked.len(), 92);
    assert_eq!(
        asked[0],
        waiting("9999-09-01", "STATEMENT_NOT_PINNED", Some(D2))
    );
}
