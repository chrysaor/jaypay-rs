use money_service::domain::Entry;

use super::{
    days::{KEPT_AS_THE_FIRST, balanced, judged},
    pairing::{Item, NOON_OF_D1, WHOLE, item, turned, unmatched},
    *,
};

const SENT: i64 = 3000;
const ATTEMPT: &str = "settlement-71-2";
const RECEIPT: i64 = 100;
const CONFIRMED: &str = "confirmed:payout:71";
const WALKED_BY_0_23_0: &str = "\
    INSERT INTO cash_item (account, currency, side, line_id, entry_key, request_id, amount, occurred_at, \
      first_day, state, ledger_xid) \
    SELECT 'settlement', line.currency, 'LEDGER', line.line_id, line.entry_key, 'settlement-71-2', \
      line.amount, entry.recorded_at, '2026-01-11', 'UNMATCHED', entry.posting_xid \
    FROM ledger_line line JOIN ledger_entry entry USING (entry_key) \
    WHERE line.entry_key = 'confirmed:payout:71' AND line.account_type = 'BANK'";
const MATCHED_BY_0_23_0: &str = "\
    UPDATE cash_item SET judged_at = now(), closed_at = now(), state = 'UNMATCHED', detail = NULL \
      WHERE entry_key = 'confirmed:payout:71' OR transaction_number = 100; \
    INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
      VALUES ('settlement', 'KRW', 'settlement-71-2', '2026-01-11', 1, '2026-01-11'); \
    INSERT INTO cash_allocation_bank (account, currency, request_id, transaction_number, amount, \
      booked_second, booked_nanosecond) \
      SELECT account, currency, request_id, transaction_number, amount, \
        floor(extract(epoch FROM occurred_at))::bigint, 0 \
      FROM cash_item WHERE transaction_number = 100; \
    INSERT INTO expected_cash_movement (account, currency, request_id, movement, line_id, entry_key, amount) \
      SELECT account, currency, request_id, entry_key, line_id, entry_key, amount \
      FROM cash_item WHERE entry_key = 'confirmed:payout:71'";

fn refused(named: &str) -> Item {
    item(
        named,
        Some(ATTEMPT),
        -SENT,
        "AMBIGUOUS",
        Some("ALLOCATION_CONFLICT"),
    )
}

impl Books {
    async fn paid_out_by_0_22_0(&self) {
        let owed = Entry::payout("71", "5", SENT, 0);
        let confirmed = owed.confirmed_by_the_bank().unwrap();
        self.sql(&format!(
            "{}; {}; \
             INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
               offset_kept, sent, provenance, control_incarnation, control_revision) \
               SELECT 71, '{}', '{}', 5, {SENT}, 0, {SENT}, 'LIVE', incarnation, 1 FROM payout_control; \
             INSERT INTO payout_reservation (payment_id, attempt_key, sent, currency, merchant_id, \
               incarnation, control_revision, round_id, account_id) \
               SELECT 71, '{ATTEMPT}', {SENT}, 'KRW', 5, incarnation, 1, 1, 9 FROM payout_control; \
             INSERT INTO payout_movement (payment_id, transaction_number) VALUES (71, {RECEIPT}); \
             INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, \
               fingerprint_version, result, entry_keys) \
               VALUES ('PAYOUT_CONFIRMATION', '71', 'PAYOUT_CONFIRMATION', 'banking-service', \
                 'of-the-test', 1, 'CONFIRMED', ARRAY['{CONFIRMED}'])",
            pairing::posting(&owed, NOON_OF_D1, "KRW"),
            pairing::posting(&confirmed, NOON_OF_D1, "KRW"),
            Entry::debit_of_the_payment("71"),
            owed.key(),
        ))
        .await;
    }

    async fn one_payout_of_0_22_0_and_its_line() -> (Self, CashPass) {
        let (books, pass) = Self::pinned_on(&[]).await;
        books
            .bank
            .issue_lines(D1, 1, OPENING, &[(RECEIPT, ATTEMPT, -SENT)]);
        books.paid_out_by_0_22_0().await;
        (books, pass)
    }

    async fn one_payout_that_0_23_0_matched() -> (Self, CashPass) {
        let (books, pass) = Self::one_payout_of_0_22_0_and_its_line().await;
        books.sql(WALKED_BY_0_23_0).await;
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(
            books.open_items().await,
            [refused("100"), refused(CONFIRMED)]
        );
        books.sql(MATCHED_BY_0_23_0).await;
        books.compared_as(D1, -SENT, KEPT_AS_THE_FIRST).await;
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        (books, pass)
    }
}

fn the_match() -> (String, i64, String) {
    (ATTEMPT.to_owned(), RECEIPT, CONFIRMED.to_owned())
}

#[tokio::test]
async fn a_payout_of_one_payment_that_this_release_walks_names_no_request_and_takes_no_line() {
    let (books, pass) = Books::one_payout_of_0_22_0_and_its_line().await;
    books.compared_as(D1, -SENT, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [
            unmatched("100", ATTEMPT, -SENT),
            item(
                CONFIRMED,
                None,
                -SENT,
                "SOURCE_INCOMPLETE",
                Some("PAYOUT_WITHOUT_RESERVATION")
            ),
        ]
    );
    assert!(books.matched().await.is_empty());
    assert_eq!(
        books.results().await,
        [judged(
            D1,
            1,
            "DIFFERENCE",
            0,
            [-SENT, -SENT],
            [0, 2, 0, 1],
            "STRICTER"
        )]
    );
}

#[tokio::test]
async fn an_entry_that_0_23_0_walked_and_did_not_match_is_matched_by_no_line_of_its_request() {
    let (books, pass) = Books::one_payout_of_0_22_0_and_its_line().await;
    books.sql(WALKED_BY_0_23_0).await;
    books.compared_as(D1, -SENT, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [refused("100"), refused(CONFIRMED)]
    );
    assert!(books.matched().await.is_empty());
    assert_eq!(
        books
            .counted(
                "SELECT (SELECT count(*) FROM cash_allocation) \
                 + (SELECT count(*) FROM cash_allocation_bank) \
                 + (SELECT count(*) FROM expected_cash_movement)"
            )
            .await,
        0
    );
}

#[tokio::test]
async fn a_payout_that_0_23_0_matched_stays_matched_and_its_day_is_balanced() {
    let (books, pass) = Books::one_payout_that_0_23_0_matched().await;

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.matched().await, [the_match()]);
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(turned(&books.pass(QUICK)).await, WHOLE);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn a_payout_that_0_23_0_matched_and_the_bank_lists_again_under_another_number_is_reviewed() {
    let (books, pass) = Books::one_payout_that_0_23_0_matched().await;

    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(101, ATTEMPT, -SENT)]);

    for _ in 0..2 {
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(
            books.open_items().await,
            [
                item(
                    "100",
                    Some(ATTEMPT),
                    -SENT,
                    "AMBIGUOUS",
                    Some("ALLOCATED_LINE_WITHDRAWN")
                ),
                unmatched("101", ATTEMPT, -SENT),
            ]
        );
        assert_eq!(books.matched().await, [the_match()]);
    }
    let results = books.results().await;
    assert_eq!(results[0], balanced(D1, 1, "SAME"));
    assert_eq!(
        results[1..],
        [judged(
            D1,
            2,
            "DIFFERENCE",
            0,
            [0, 0],
            [0, 2, 1, 0],
            "NOT_COMPARABLE"
        )]
    );
}
