use money_service::{adapter::payout_reservation::confirmed_movement, domain::Entry};

use super::{
    days::{Judged, KEPT_AS_THE_FIRST, balanced, judged},
    pairing::{Item, NOON_OF_D1, WHOLE, item, turned, unmatched},
    *,
};

const SENT: i64 = 3000;
const ATTEMPT: &str = "settlement-71-2";
const RECEIPT: i64 = 100;
const CONFIRMED: &str = "confirmed:payout:71";

pub(super) fn attempt_of(payment: i64) -> String {
    format!("settlement-{payment}-2")
}

fn confirmation_of(payment: i64) -> String {
    format!("confirmed:{}", Entry::payout_key(&payment.to_string()))
}

fn refused(named: &str, request: &str) -> Item {
    item(
        named,
        Some(request),
        -SENT,
        "AMBIGUOUS",
        Some("ALLOCATION_CONFLICT"),
    )
}

fn not_chosen(named: &str) -> Item {
    item(
        named,
        Some(ATTEMPT),
        -SENT,
        "AMBIGUOUS",
        Some("SEVERAL_CANDIDATES"),
    )
}

fn open_with_the_same_money(exceptions: i32, payouts: i32) -> Judged {
    judged(
        D1,
        1,
        "DIFFERENCE",
        0,
        [-SENT, -SENT],
        [0, exceptions, 0, payouts],
        "STRICTER",
    )
}

pub(super) struct Sent<'a> {
    pub(super) payment: i64,
    pub(super) attempt: &'a str,
    pub(super) amount: i64,
    pub(super) at: &'a str,
}

impl Sent<'_> {
    fn owed(&self) -> Entry {
        Entry::payout(&self.payment.to_string(), "5", self.amount, 0)
    }
}

impl Books {
    async fn reserved_as(&self, sent: &Sent<'_>) {
        let owed = sent.owed();
        let incarnation = Uuid::from_u128(u128::from(sent.payment.unsigned_abs()));
        let (payment, amount) = (sent.payment, sent.amount);
        self.sql(&format!(
            "{}; \
             INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
               offset_kept, sent, provenance, control_incarnation, control_revision) \
               VALUES ({payment}, '{}', '{}', 5, {amount}, 0, {amount}, 'LIVE', '{incarnation}', 1); \
             INSERT INTO payout_reservation (payment_id, attempt_key, sent, currency, merchant_id, \
               incarnation, control_revision, round_id, account_id) \
               VALUES ({payment}, '{}', {amount}, 'KRW', 5, '{incarnation}', 1, 1, 9)",
            pairing::posting(&owed, sent.at, "KRW"),
            Entry::debit_of_the_payment(&payment.to_string()),
            owed.key(),
            sent.attempt,
        ))
        .await;
    }

    async fn reserved(&self, payment: i64, attempt: &str) {
        self.reserved_as(&Sent {
            payment,
            attempt,
            amount: SENT,
            at: NOON_OF_D1,
        })
        .await;
    }

    async fn receipt(&self, payment: i64) -> Option<(String, i64, i64)> {
        let mut reader = self.database.pool().acquire().await.unwrap();
        confirmed_movement(&mut reader, &confirmation_of(payment))
            .await
            .unwrap()
            .map(|linked| (linked.attempt_key, linked.amount, linked.transaction_number))
    }

    async fn posted_with_its_receipt_as(&self, sent: &Sent<'_>, receipt: i64) {
        self.reserved_as(sent).await;
        let confirmed = sent.owed().confirmed_by_the_bank().unwrap();
        self.sql(&format!(
            "INSERT INTO payout_movement (payment_id, transaction_number) VALUES ({}, {receipt}); \
             {}",
            sent.payment,
            pairing::posting(&confirmed, sent.at, "KRW"),
        ))
        .await;
    }

    async fn posted_with_its_receipt(&self, payment: i64, attempt: &str, receipt: i64) {
        let sent = Sent {
            payment,
            attempt,
            amount: SENT,
            at: NOON_OF_D1,
        };
        self.posted_with_its_receipt_as(&sent, receipt).await;
    }

    pub(super) async fn paid_out_as(&self, sent: &Sent<'_>, receipt: i64) {
        self.posted_with_its_receipt_as(sent, receipt).await;
        let payment = sent.payment;
        self.sql(&format!(
            "INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, \
               fingerprint_version, result, entry_keys) \
               VALUES ('PAYOUT_CONFIRMATION', '{payment}', 'PAYOUT_CONFIRMATION', 'banking-service', \
                 'of-the-test', 1, 'CONFIRMED', ARRAY['{}'])",
            confirmation_of(payment),
        ))
        .await;
        assert_eq!(
            self.receipt(payment).await,
            Some((sent.attempt.to_owned(), sent.amount, receipt))
        );
    }

    async fn paid_out(&self, payment: i64, attempt: &str, receipt: i64) {
        let sent = Sent {
            payment,
            attempt,
            amount: SENT,
            at: NOON_OF_D1,
        };
        self.paid_out_as(&sent, receipt).await;
    }

    pub(super) async fn held(&self, payment: i64, attempt: &str) {
        self.sql(&format!(
            "INSERT INTO payout_evidence_hold (payment_id, attempt_key, account_id, prior_grant) \
             VALUES ({payment}, '{attempt}', 9, true)"
        ))
        .await;
        assert_eq!(self.receipt(payment).await, None);
    }

    async fn one_payout_and_its_line(number: i64, amount: i64) -> (Self, CashPass) {
        let (books, pass) = Self::pinned_on(&[]).await;
        books
            .bank
            .issue_lines(D1, 1, OPENING, &[(number, ATTEMPT, amount)]);
        books.paid_out(71, ATTEMPT, RECEIPT).await;
        (books, pass)
    }

    async fn one_matched_payout() -> (Self, CashPass) {
        let (books, pass) = Self::one_payout_and_its_line(RECEIPT, -SENT).await;
        books.compared_as(D1, -SENT, KEPT_AS_THE_FIRST).await;
        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
        assert_eq!(books.matched().await, [the_match()]);
        assert!(books.open_items().await.is_empty());
        (books, pass)
    }
}

fn the_match() -> (String, i64, String) {
    (ATTEMPT.to_owned(), RECEIPT, CONFIRMED.to_owned())
}

#[tokio::test]
async fn a_reserved_payout_closes_with_the_line_its_receipt_names_and_its_day_is_balanced() {
    let (books, pass) = Books::one_matched_payout().await;

    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn a_line_under_another_number_than_the_receipt_stays_open_until_the_bank_lists_that_number()
{
    let (books, pass) = Books::pinned_on(&[]).await;
    let wrong = [(1, "recharge-a", 300), (101, ATTEMPT, -SENT)];
    books.bank.issue_lines(D1, 1, OPENING, &wrong);
    books.top_up("a", 300, NOON_OF_D1).await;
    books.paid_out(71, ATTEMPT, RECEIPT).await;
    books.compared_as(D1, 300 - SENT, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let open = [refused("101", ATTEMPT), refused(CONFIRMED, ATTEMPT)];
    let top_up = ("recharge-a".to_owned(), 1, "a".to_owned());
    assert_eq!(books.open_items().await, open);
    assert_eq!(books.matched().await, std::slice::from_ref(&top_up));
    assert_eq!(books.results().await, [open_with_the_same_money(2, 1)]);
    assert_eq!(
        books
            .counted(
                "SELECT (SELECT count(*) FROM cash_allocation_bank WHERE transaction_number = 101) \
                 + (SELECT count(*) FROM expected_cash_movement WHERE entry_key LIKE 'confirmed:%')"
            )
            .await,
        0
    );
    let written = books.written().await;
    for _ in 0..2 {
        assert_eq!(turned(&pass).await, WHOLE);
        assert_eq!(turned(&books.pass(QUICK)).await, WHOLE);
    }
    assert_eq!(books.written().await, written);
    assert_eq!(books.state().await, (None, None, false, false));

    let right = [(1, "recharge-a", 300), (RECEIPT, ATTEMPT, -SENT)];
    books.bank.issue_lines(D1, 2, OPENING, &right);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.matched().await, [top_up, the_match()]);
    let results = books.results().await;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0], open_with_the_same_money(2, 1));
    assert_eq!(
        results[1],
        judged(D1, 2, "BALANCED", 0, [0, 0], [0, 0, 0, 0], "NOT_COMPARABLE")
    );
}

#[tokio::test]
async fn a_line_of_another_amount_than_the_receipt_stays_open() {
    let (books, pass) = Books::one_payout_and_its_line(RECEIPT, 100 - SENT).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let mismatch =
        |named: &str, amount| item(named, Some(ATTEMPT), amount, "AMOUNT_MISMATCH", None);
    assert_eq!(
        books.open_items().await,
        [mismatch("100", 100 - SENT), mismatch(CONFIRMED, -SENT)]
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_payout_held_before_it_is_matched_stays_open_whatever_the_bank_lists() {
    let (books, pass) = Books::one_payout_and_its_line(RECEIPT, -SENT).await;
    books.held(71, ATTEMPT).await;
    books.compared_as(D1, -SENT, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let open = [refused("100", ATTEMPT), refused(CONFIRMED, ATTEMPT)];
    assert_eq!(books.open_items().await, open);
    assert_eq!(books.results().await, [open_with_the_same_money(2, 1)]);
    let written = books.written().await;
    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(books.written().await, written);

    let closing = books
        .bank
        .issue_lines(D1, 2, OPENING, &[(RECEIPT, ATTEMPT, -SENT)]);
    books
        .bank
        .issue_lines(D2, 1, closing, &[(2, "recharge-b", 40)]);
    books.top_up("b", 40, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 2 }));
    assert_eq!(books.open_items().await, open);
    assert_eq!(
        books.matched().await,
        [("recharge-b".to_owned(), 2, "b".to_owned())]
    );
}

#[tokio::test]
async fn a_payout_returned_or_cancelled_before_it_is_matched_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let (returned, cancelled) = (attempt_of(72), attempt_of(73));
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (200, &returned, -SENT),
            (201, "return-of-200", SENT),
            (300, &cancelled, -SENT),
        ],
    );
    books.paid_out(72, &returned, 200).await;
    books.paid_out(73, &cancelled, 300).await;
    let sent_back = Entry::payout("72", "5", SENT, 0)
        .confirmed_by_the_bank()
        .unwrap()
        .reversed_as("returned:payout:72");
    books
        .sql(&format!(
            "INSERT INTO payout_return (payment_id, return_number) VALUES (72, 201); {}; \
             INSERT INTO payout_cancellation (payment_id, transaction_number, outcome) VALUES (73, 301, 'CANCELLED')",
            pairing::posting(&sent_back, NOON_OF_D1, "KRW")
        ))
        .await;
    assert_eq!(books.receipt(72).await, None);
    assert_eq!(books.receipt(73).await, None);

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [
            refused("200", &returned),
            unmatched("201", "return-of-200", SENT),
            refused("300", &cancelled),
            refused(&confirmation_of(72), &returned),
            refused(&confirmation_of(73), &cancelled),
            item(
                "returned:payout:72",
                None,
                SENT,
                "SOURCE_INCOMPLETE",
                Some("FAMILY_NAMES_NO_REQUEST")
            ),
        ]
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_line_that_carries_the_number_of_the_receipt_of_another_payout_closes_neither() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let (one, other) = (attempt_of(72), attempt_of(73));
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (200, &other, -SENT),
            (300, &one, -SENT),
            (400, "settlement-74", -SENT),
        ],
    );
    books.paid_out(72, &one, 200).await;
    books.paid_out(73, &other, 300).await;
    let without_a_reservation = Entry::payout("74", "5", SENT, 0)
        .confirmed_by_the_bank()
        .unwrap();
    books.posted(&without_a_reservation, NOON_OF_D1).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [
            refused("200", &other),
            refused("300", &one),
            unmatched("400", "settlement-74", -SENT),
            refused(&confirmation_of(72), &one),
            refused(&confirmation_of(73), &other),
            item(
                &confirmation_of(74),
                None,
                -SENT,
                "SOURCE_INCOMPLETE",
                Some("PAYOUT_WITHOUT_RESERVATION")
            ),
        ]
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_reserved_payout_without_the_command_that_confirmed_it_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(RECEIPT, ATTEMPT, -SENT)]);
    books.posted_with_its_receipt(71, ATTEMPT, RECEIPT).await;
    assert_eq!(books.receipt(71).await, None);

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [refused("100", ATTEMPT), refused(CONFIRMED, ATTEMPT)]
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn a_held_payout_kept_under_a_request_no_reservation_has_stays_open() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let kept_under = "settlement-71-1";
    books.paid_out(71, ATTEMPT, RECEIPT).await;
    books.held(71, ATTEMPT).await;
    assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
    books
        .sql(&format!(
            "UPDATE cash_item SET request_id = '{kept_under}' WHERE entry_key = '{CONFIRMED}'"
        ))
        .await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(RECEIPT, kept_under, -SENT)]);

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert_eq!(
        books.open_items().await,
        [refused("100", kept_under), refused(CONFIRMED, kept_under)]
    );
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn an_entry_of_another_kind_under_the_request_of_a_reserved_payout_is_not_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    books.reserved(71, "recharge-a").await;
    books.top_up("a", 300, NOON_OF_D1).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    let conflict = |named: &str| {
        item(
            named,
            Some("recharge-a"),
            300,
            "AMBIGUOUS",
            Some("ALLOCATION_CONFLICT"),
        )
    };
    assert_eq!(books.open_items().await, [conflict("1"), conflict("a")]);
    assert!(books.matched().await.is_empty());
}

#[tokio::test]
async fn of_two_lines_of_one_request_on_two_days_the_one_the_receipt_does_not_name_is_never_matched()
 {
    let (books, pass) = Books::one_payout_and_its_line(101, -SENT).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(
        books.open_items().await,
        [refused("101", ATTEMPT), refused(CONFIRMED, ATTEMPT)]
    );

    books
        .bank
        .issue_lines(D2, 1, OPENING - SENT, &[(RECEIPT, ATTEMPT, -SENT)]);
    for _ in 0..2 {
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(
            books.open_items().await,
            [not_chosen("100"), not_chosen("101"), not_chosen(CONFIRMED)]
        );
        assert!(books.matched().await.is_empty());
    }

    let (books, pass) = Books::one_matched_payout().await;
    books
        .bank
        .issue_lines(D2, 1, OPENING - SENT, &[(101, ATTEMPT, -SENT)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.open_items().await, [unmatched("101", ATTEMPT, -SENT)]);
    assert_eq!(books.matched().await, [the_match()]);
}

#[tokio::test]
async fn a_hold_that_comes_after_the_match_changes_neither_the_match_nor_the_result() {
    let (books, pass) = Books::one_matched_payout().await;
    let written = books.written().await;

    books.held(71, ATTEMPT).await;

    assert_eq!(turned(&pass).await, WHOLE);
    assert_eq!(turned(&books.pass(QUICK)).await, WHOLE);
    assert_eq!(books.written().await, written);
    assert_eq!(books.matched().await, [the_match()]);
    assert!(books.open_items().await.is_empty());
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_matched_payout_whose_line_the_bank_lists_again_under_another_number_is_reviewed() {
    let (books, pass) = Books::one_matched_payout().await;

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

#[tokio::test]
async fn a_hold_committed_after_the_pass_chose_the_pair_and_before_it_wrote_the_match_refuses_it() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(RECEIPT, ATTEMPT, -SENT)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    books.paid_out(71, ATTEMPT, RECEIPT).await;
    books.bank.forget_what_was_asked();
    let paused = books
        .paused_after_its_last_renewal(&format!("lines {D1}"), 1)
        .await;
    let looking = paused.looking().await;

    books.held(71, ATTEMPT).await;
    paused.go_on();

    assert_eq!(looking.await.unwrap(), WHOLE);
    assert_eq!(
        books.open_items().await,
        [refused("100", ATTEMPT), refused(CONFIRMED, ATTEMPT)]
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
async fn several_instances_at_once_close_each_payout_with_its_receipt_once_and_no_other() {
    let books = Books::started_on(&[]).await;
    let payments: Vec<i64> = (101..=124).collect();
    let attempts: Vec<String> = payments
        .iter()
        .map(|payment| attempt_of(*payment))
        .collect();
    let listed_under = |payment: i64| payment + if payment % 2 == 0 { 5000 } else { 1000 };
    let lines: Vec<(i64, &str, i64)> = payments
        .iter()
        .zip(&attempts)
        .map(|(payment, attempt)| (listed_under(*payment), attempt.as_str(), -SENT))
        .collect();
    books.bank.issue_lines(D1, 1, OPENING, &lines);
    for (payment, attempt) in payments.iter().zip(&attempts) {
        books.paid_out(*payment, attempt, payment + 1000).await;
    }
    let passes = [books.pass(QUICK), books.pass(QUICK), books.pass(QUICK)];

    let (one, two, three) =
        tokio::join!(turned(&passes[0]), turned(&passes[1]), turned(&passes[2]));

    assert!([one, two, three].contains(&Some(Looked::Whole { pinned: 1 })));
    let right: Vec<(String, i64, String)> = payments
        .iter()
        .filter(|payment| *payment % 2 == 1)
        .map(|payment| {
            (
                attempt_of(*payment),
                payment + 1000,
                confirmation_of(*payment),
            )
        })
        .collect();
    assert_eq!(books.matched().await, right);
    let open = books.open_items().await;
    assert_eq!(open.len(), 24);
    assert!(
        open.iter()
            .all(|item| item.detail.as_deref() == Some("ALLOCATION_CONFLICT")),
        "{open:?}"
    );
    assert_eq!(turned(&passes[1]).await, WHOLE);
    assert_eq!(books.matched().await, right);
    assert_eq!(books.open_items().await.len(), 24);
}
