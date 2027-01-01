use std::time::Instant;

use money_service::domain::Entry;
use support::{THE_OLD_PAYOUT_TABLES_ARE_DROPPED, asked, sealed_draft};

use super::{
    days::{KEPT_AS_THE_FIRST, balanced},
    pairing::{Item, NOON_OF_D1, NOON_OF_D2, WHOLE, item, turned},
    *,
};

const SENT: i64 = 9000;
const NUMBER: i64 = 100;
const RETURN_NUMBER: i64 = 201;
const RETURN_REQUEST: &str = "return-of-100";
const BATCH: &str = "0198a000-0000-7000-8000-000000000001";
const HOLD: &str = "INSERT INTO payout_batch_evidence (batch_id, kind, held_because, told_kind, hold_number, told_hold, told_sent_back) \
     SELECT batch_id, 'HOLD', 'TOLD_BY_BANKING', 'HOLD', 1, 1, 'NOTHING' FROM payout_batch";

fn request() -> String {
    request_of_the_batch(BATCH)
}

fn moved() -> String {
    Entry::batch_moved(BATCH, SENT).key().to_owned()
}

fn returned() -> String {
    Entry::batch_returned(BATCH, SENT).key().to_owned()
}

fn the_movement() -> (String, i64, String) {
    (request(), NUMBER, moved())
}

fn the_return() -> (String, i64, String) {
    (RETURN_REQUEST.to_owned(), RETURN_NUMBER, returned())
}

pub(super) fn batch_of(payment: i64) -> String {
    format!("0198a000-0000-7000-8000-{payment:012}")
}

pub(super) fn request_of_the_batch(batch: &str) -> String {
    format!("payout-batch-{batch}")
}

pub(super) struct Moved<'a> {
    pub(super) batch: &'a str,
    pub(super) merchant: i64,
    pub(super) sent: i64,
    pub(super) number: i64,
    pub(super) at: &'a str,
}

impl Books {
    pub(super) async fn batch_moved_as(&self, moved: &Moved<'_>) {
        let Moved {
            batch,
            merchant,
            sent,
            number,
            at,
        } = *moved;
        self.sql(&format!(
            "{}; \
             INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments, \
               closed_at, closed_as) VALUES ('{batch}', {merchant}, 'KRW', '2026-01-01', {sent}, 3, now(), 'MOVED'); \
             INSERT INTO payout_batch_reservation (batch_id, attempt_key, account_id, amount, incarnation, \
               control_revision, round_id) VALUES ('{batch}', '{}', 9, {sent}, '{batch}', 1, 1); \
             INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
               VALUES ('{batch}', 'MOVEMENT', {number}); {}",
            sealed_draft(batch, merchant, "2026-01-01", sent, 3),
            request_of_the_batch(batch),
            pairing::posting(&Entry::batch_moved(batch, sent), at, "KRW"),
        ))
        .await;
    }

    async fn batch_moved(&self, at: &str) {
        self.batch_moved_as(&Moved {
            batch: BATCH,
            merchant: 5,
            sent: SENT,
            number: NUMBER,
            at,
        })
        .await;
    }

    async fn batch_returned(&self, at: &str) {
        self.sql(&format!(
            "INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number, return_request_id) \
               VALUES ('{BATCH}', 'RETURN', {RETURN_NUMBER}, '{RETURN_REQUEST}'); {}",
            pairing::posting(&Entry::batch_returned(BATCH, SENT), at, "KRW"),
        ))
        .await;
    }

    async fn listed(number: i64, amount: i64) -> (Self, CashPass) {
        let (books, pass) = Self::pinned_on(&[]).await;
        books
            .bank
            .issue_lines(D1, 1, OPENING, &[(number, &request(), amount)]);
        books.batch_moved(NOON_OF_D1).await;
        (books, pass)
    }
}

fn both_open(line: i64, request: &str, entry: &str, amounts: [i64; 2], state: &str) -> [Item; 2] {
    let detail = (state == "AMBIGUOUS").then_some("ALLOCATION_CONFLICT");
    [
        item(&line.to_string(), Some(request), amounts[0], state, detail),
        item(entry, Some(request), amounts[1], state, detail),
    ]
}

async fn looked(pass: &CashPass) {
    assert!(matches!(turned(pass).await, Some(Looked::Whole { .. })));
}

#[tokio::test]
async fn the_entry_of_a_batch_closes_with_the_one_line_that_sent_it_also_when_it_is_held() {
    for held in [false, true] {
        let (books, pass) = Books::listed(NUMBER, -SENT).await;
        if held {
            books.sql(HOLD).await;
        }
        books
            .compared_with(D1, -SENT, [0, -SENT, 0], KEPT_AS_THE_FIRST)
            .await;

        looked(&pass).await;

        assert_eq!(books.open_items().await, [], "held: {held}");
        assert_eq!(books.matched().await, [the_movement()]);
        assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
        let written = books.written().await;
        assert_eq!(turned(&pass).await, WHOLE);
        assert_eq!(books.written().await, written);
    }
}

#[tokio::test]
async fn a_top_up_and_a_batch_are_matched_once_the_tables_of_the_payouts_sent_alone_are_dropped() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.sql(THE_OLD_PAYOUT_TABLES_ARE_DROPPED).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(NUMBER, &request(), -SENT), (NUMBER + 1, "recharge-a", 300)],
    );
    books.batch_moved(NOON_OF_D1).await;
    books.top_up("a", 300, NOON_OF_D1).await;
    books
        .compared_with(D1, 300 - SENT, [0, -SENT, 300], KEPT_AS_THE_FIRST)
        .await;

    looked(&pass).await;

    assert_eq!(books.open_items().await, []);
    assert_eq!(
        books.matched().await,
        [
            the_movement(),
            ("recharge-a".to_owned(), NUMBER + 1, "a".to_owned())
        ]
    );
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_return_closes_with_its_own_line_whichever_comes_first() {
    for line_first in [true, false] {
        let (books, pass) = Books::listed(NUMBER, -SENT).await;
        let list = || {
            books.bank.issue_lines(
                D2,
                1,
                OPENING - SENT,
                &[(RETURN_NUMBER, RETURN_REQUEST, SENT)],
            );
        };
        if line_first {
            list();
            looked(&pass).await;
            books.batch_returned(NOON_OF_D2).await;
        } else {
            books.batch_returned(NOON_OF_D2).await;
            looked(&pass).await;
            list();
        }
        assert_eq!(books.matched().await, [the_movement()]);

        looked(&pass).await;

        assert_eq!(books.open_items().await, [], "line first: {line_first}");
        assert_eq!(books.matched().await, [the_movement(), the_return()]);
    }
}

#[tokio::test]
async fn a_batch_that_came_back_on_its_day_leaves_two_lines_that_are_each_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.batch_moved(NOON_OF_D1).await;
    books.batch_returned(NOON_OF_D1).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (NUMBER, &request(), -SENT),
            (RETURN_NUMBER, RETURN_REQUEST, SENT),
        ],
    );
    books.compared_as(D1, 0, KEPT_AS_THE_FIRST).await;

    looked(&pass).await;

    assert_eq!(books.open_items().await, []);
    assert_eq!(books.matched().await, [the_movement(), the_return()]);
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_line_of_another_number_or_amount_closes_nothing_until_the_bank_corrects_it() {
    for (number, amount, state) in [
        (NUMBER + 1, -SENT, "AMBIGUOUS"),
        (NUMBER, 1 - SENT, "AMOUNT_MISMATCH"),
    ] {
        let (books, pass) = Books::listed(number, amount).await;

        looked(&pass).await;

        assert_eq!(
            books.open_items().await,
            both_open(number, &request(), &moved(), [amount, -SENT], state)
        );
        assert!(books.matched().await.is_empty());

        books
            .bank
            .issue_lines(D1, 2, OPENING, &[(NUMBER, &request(), -SENT)]);
        looked(&pass).await;
        assert_eq!(books.matched().await, [the_movement()]);
    }
}

#[tokio::test]
async fn a_returned_line_of_another_number_amount_or_request_closes_nothing() {
    for (number, named, amount, state) in [
        (RETURN_NUMBER + 1, RETURN_REQUEST, SENT, "AMBIGUOUS"),
        (RETURN_NUMBER, RETURN_REQUEST, SENT - 1, "AMOUNT_MISMATCH"),
        (RETURN_NUMBER, "another", SENT, "UNMATCHED"),
    ] {
        let (books, pass) = Books::listed(NUMBER, -SENT).await;
        books.batch_returned(NOON_OF_D2).await;
        books
            .bank
            .issue_lines(D2, 1, OPENING - SENT, &[(number, named, amount)]);

        looked(&pass).await;

        assert_eq!(books.matched().await, [the_movement()]);
        let mut open = both_open(number, RETURN_REQUEST, &returned(), [amount, SENT], state);
        if named != RETURN_REQUEST {
            open[0] = item(&number.to_string(), Some(named), amount, state, None);
        }
        assert_eq!(books.open_items().await, open);
    }
}

#[tokio::test]
async fn an_entry_of_another_kind_under_the_request_of_a_batch_takes_no_line() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.batch_moved(NOON_OF_D1).await;
    looked(&pass).await;
    books
        .sql("DELETE FROM cash_item WHERE side = 'LEDGER'")
        .await;
    books
        .posted(&Entry::paid_twice("90", &request(), SENT), NOON_OF_D1)
        .await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(NUMBER, &request(), -SENT)]);

    looked(&pass).await;

    assert!(books.matched().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
}

#[tokio::test]
async fn two_instances_match_a_batch_once_and_its_line_that_changes_later_is_reviewed() {
    let (books, pass) = Books::listed(NUMBER, -SENT).await;
    let other = books.pass(QUICK);
    let _ = tokio::join!(turned(&pass), turned(&other));
    turned(&pass).await;
    assert_eq!(books.matched().await, [the_movement()]);

    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(NUMBER, &request(), 1 - SENT)]);
    turned(&pass).await;

    assert_eq!(books.matched().await, [the_movement()]);
    assert_eq!(
        books.open_items().await,
        [item(
            &NUMBER.to_string(),
            Some(&request()),
            1 - SENT,
            "AMBIGUOUS",
            Some("ALLOCATED_LINE_CHANGED")
        )]
    );
}

fn paid_in_the_batch(payments: i64) -> [String; 3] {
    let day = "SELECT 'payout:' || nth AS key, nth FROM generate_series(1, ".to_owned()
        + &payments.to_string()
        + ") nth";
    [
        format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) SELECT key, '{NOON_OF_D1}' FROM ({day}) paid"
        ),
        format!(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
               SELECT key, side.kind, side.owner, side.amount, 'KRW' FROM ({day}) paid CROSS JOIN LATERAL \
                 (VALUES ('MERCHANT_PAYABLES', '5', 1), ('BANK_TRANSFER_CLEARING', key, -1)) \
                 side (kind, owner, amount)"
        ),
        format!(
            "INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
                 offset_kept, sent, provenance, control_incarnation, control_revision) \
               SELECT nth, 'payment-' || nth || '-decrease', key, 5, 1, 0, 1, 'LIVE', incarnation, revision \
               FROM ({day}) paid CROSS JOIN payout_control; \
             INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) \
               SELECT nth, 5, nth FROM ({day}) paid; \
             INSERT INTO payout_batch_item (batch_id, payment_id, sent) \
               SELECT '{BATCH}', nth, 1 FROM ({day}) paid; \
             ANALYZE"
        ),
    ]
}

#[tokio::test]
async fn a_large_batch_is_compared_and_matched_and_both_are_timed() {
    let payments: i64 = asked("BATCH_PAYMENTS", 1_100);
    let (books, pass) = Books::listed(NUMBER, -SENT).await;
    for statement in paid_in_the_batch(payments) {
        books.sql(&statement).await;
    }

    let began = Instant::now();
    books
        .compared_with(D1, -SENT, [0, -SENT, 0], KEPT_AS_THE_FIRST)
        .await;
    println!(
        "measured {payments} payments: compare the balances {:?}",
        began.elapsed()
    );
    let began = Instant::now();
    looked(&pass).await;
    println!(
        "measured {payments} payments: match the statement {:?}",
        began.elapsed()
    );

    assert_eq!(books.matched().await, [the_movement()]);
    assert_eq!(books.open_items().await, []);
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    assert_eq!(
        books
            .counted(
                "SELECT payouts_in_flight FROM bank_balance_comparison ORDER BY day DESC LIMIT 1"
            )
            .await,
        0
    );
}
