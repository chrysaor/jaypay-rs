use money_service::{
    adapter::cash_pass::{A_STEP_TAKES_AT_MOST, CASH_PASS_LEASED_FOR, MOST_PAGES_OF_A_LOOK},
    domain::Entry,
};

use super::{
    days::{KEPT_AS_THE_FIRST, balanced},
    pairing::{Item, NOON_OF_D1, NOON_OF_D2, WHOLE, item, turned, unmatched},
    support::asked,
    *,
};

const SENT: i64 = 3000;
const NUMBER: i64 = 100;
const RETURN_NUMBER: i64 = 201;
const RETURN_REQUEST: &str = "return-of-100";

pub(super) struct Batch {
    pub(super) first: i64,
    pub(super) payments: i64,
    pub(super) number: i64,
}

const OF_THREE: Batch = Batch {
    first: 71,
    payments: 3,
    number: NUMBER,
};
const OF_ONE: Batch = Batch {
    payments: 1,
    ..OF_THREE
};

impl Batch {
    fn id(&self) -> Uuid {
        Uuid::from_u128(u128::from(self.first.unsigned_abs()))
    }

    pub(super) fn request(&self) -> String {
        format!("payout-batch-{}", self.id())
    }

    pub(super) fn amount(&self) -> i64 {
        self.payments * SENT + self.payments * (self.payments - 1) / 2
    }

    fn numbered(&self) -> String {
        format!(
            "(SELECT {} + nth AS payment_id, {SENT} + nth AS sent, 'payout:' || {} + nth AS entry_key \
              FROM generate_series(0, {} - 1) nth) paid",
            self.first, self.first, self.payments
        )
    }

    fn posted(&self, step: &str, sign: i64, at: &str) -> String {
        let paid = self.numbered();
        let owner = if step.is_empty() {
            "('MERCHANT_PAYABLES', '5', sent), ('BANK_TRANSFER_CLEARING', entry_key, -sent)"
                .to_owned()
        } else {
            format!(
                "('BANK_TRANSFER_CLEARING', entry_key, {sign} * sent), ('BANK', '', {} * sent)",
                -sign
            )
        };
        format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) SELECT '{step}' || entry_key, '{at}' FROM {paid}; \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
               SELECT '{step}' || entry_key, side.kind, side.owner, side.amount, 'KRW' FROM {paid} \
               CROSS JOIN LATERAL (VALUES {owner}) side (kind, owner, amount)"
        )
    }

    fn entry(&self, step: &str, nth: i64) -> String {
        format!(
            "{step}:{}",
            Entry::payout_key(&(self.first + nth).to_string())
        )
    }
}

impl Books {
    pub(super) async fn at_once(&self, sql: &str) {
        self.sql(&format!(
            "SET statement_timeout = 0; SET lock_timeout = 0; {sql}; \
             RESET lock_timeout; RESET statement_timeout"
        ))
        .await;
    }

    pub(super) async fn moved(&self, batch: &Batch, at: &str) {
        let (id, paid, amount) = (batch.id(), batch.numbered(), batch.amount());
        self.at_once(&format!(
            "{owed}; \
             INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
               offset_kept, sent, provenance, control_incarnation, control_revision, for_batch) \
               SELECT payment_id, 'payment-' || payment_id || '-decrease', entry_key, 5, sent, 0, sent, \
                 'LIVE', '{id}', 1, true FROM {paid}; \
             INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments, \
               closed_at, closed_as) \
               VALUES ('{id}', 5, 'KRW', date '2026-01-01' + {day}, {amount}, {payments}, now(), 'MOVED'); \
             INSERT INTO payout_batch_item (batch_id, payment_id, sent) SELECT '{id}', payment_id, sent FROM {paid}; \
             INSERT INTO payout_batch_reservation (batch_id, attempt_key, account_id, amount, incarnation, \
               control_revision, round_id) VALUES ('{id}', '{request}', 9, {amount}, '{id}', 1, 1); \
             {confirmed}; \
             INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, \
               fingerprint_version, result, entry_keys) \
               SELECT 'PAYOUT_CONFIRMATION', payment_id, 'PAYOUT_CONFIRMATION', 'banking-service', \
                 'of-the-test', 1, 'CONFIRMED', ARRAY['confirmed:' || entry_key] FROM {paid}; \
             INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
               VALUES ('{id}', 'MOVEMENT', {number})",
            owed = batch.posted("", 1, at),
            confirmed = batch.posted("confirmed:", 1, at),
            day = batch.first,
            payments = batch.payments,
            request = batch.request(),
            number = batch.number,
        ))
        .await;
    }

    pub(super) async fn returned(&self, batch: &Batch, number: i64, at: &str) {
        self.at_once(&format!(
            "{}; INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
             VALUES ('{}', 'RETURN', {number})",
            batch.posted("returned:", -1, at),
            batch.id()
        ))
        .await;
    }

    async fn held_batch(&self, batch: &Batch) {
        self.sql(&format!(
            "INSERT INTO payout_batch_evidence (batch_id, kind, held_because, told_kind) \
             VALUES ('{}', 'HOLD', 'TOLD_BY_BANKING', 'HOLD')",
            batch.id()
        ))
        .await;
    }

    async fn batches_matched(&self) -> Vec<(String, i64, i64, i64)> {
        sqlx::query_as(
            "SELECT line.batch_id, bank.amount, count(*), sum(entry.amount)::bigint \
             FROM cash_allocation line JOIN cash_allocation_bank bank USING (account, currency, request_id) \
             JOIN expected_cash_movement entry USING (account, currency, request_id) \
             WHERE line.batch_id IS NOT NULL GROUP BY 1, 2 ORDER BY 1",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }
}

fn matched(batch: &Batch, of: &str, sign: i64) -> (String, i64, i64, i64) {
    let amount = sign * batch.amount();
    (
        format!("{}{of}", batch.id()),
        amount,
        batch.payments,
        amount,
    )
}

fn open_as(
    batch: &Batch,
    line: i64,
    amount: i64,
    state: &str,
    detail: Option<&'static str>,
) -> Vec<Item> {
    let request = batch.request();
    let mut open = vec![item(
        &line.to_string(),
        Some(&request),
        amount,
        state,
        detail,
    )];
    open.extend((0..batch.payments).map(|nth| {
        item(
            &batch.entry("confirmed", nth),
            Some(&request),
            -(SENT + nth),
            state,
            detail,
        )
    }));
    open
}

async fn listed(batch: &Batch, number: i64, amount: i64) -> (Books, CashPass) {
    let (books, pass) = Books::pinned_on(&[]).await;
    let request = batch.request();
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(number, &request, amount)]);
    books.moved(batch, NOON_OF_D1).await;
    (books, pass)
}

async fn stays_open(books: &Books, pass: &CashPass, open: &[Item]) {
    assert!(matches!(turned(pass).await, Some(Looked::Whole { .. })));
    assert_eq!(books.open_items().await, open);
    assert!(books.batches_matched().await.is_empty());
    let written = books.written().await;
    assert_eq!(turned(pass).await, WHOLE);
    assert_eq!(books.written().await, written);
}

#[tokio::test]
async fn one_line_closes_every_entry_of_its_batch_and_its_day_is_balanced() {
    for batch in [OF_ONE, OF_THREE] {
        let (books, pass) = listed(&batch, NUMBER, -batch.amount()).await;
        books
            .compared_as(D1, -batch.amount(), KEPT_AS_THE_FIRST)
            .await;

        assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

        assert!(books.open_items().await.is_empty());
        assert_eq!(books.batches_matched().await, [matched(&batch, "", -1)]);
        assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
        let written = books.written().await;
        assert_eq!(turned(&pass).await, WHOLE);
        assert_eq!(books.written().await, written);
    }
}

#[tokio::test]
async fn a_return_closes_with_every_entry_that_took_the_batch_back_whichever_comes_first() {
    for line_first in [true, false] {
        let batch = OF_THREE;
        let (books, pass) = listed(&batch, NUMBER, -batch.amount()).await;
        let back = [(RETURN_NUMBER, RETURN_REQUEST, batch.amount())];
        let closing = OPENING - batch.amount();
        if line_first {
            books.bank.issue_lines(D2, 1, closing, &back);
        } else {
            books.returned(&batch, RETURN_NUMBER, NOON_OF_D2).await;
        }
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(books.batches_matched().await, [matched(&batch, "", -1)]);
        if line_first {
            books.returned(&batch, RETURN_NUMBER, NOON_OF_D2).await;
        } else {
            books.bank.issue_lines(D2, 1, closing, &back);
        }

        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));

        assert!(books.open_items().await.is_empty());
        assert_eq!(
            books.batches_matched().await,
            [matched(&batch, "", -1), matched(&batch, ":returned", 1)]
        );
    }
}

#[tokio::test]
async fn a_batch_returned_before_the_bank_listed_it_is_matched_in_both_directions() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let request = OF_THREE.request();
    books.moved(&OF_THREE, NOON_OF_D1).await;
    books.returned(&OF_THREE, RETURN_NUMBER, NOON_OF_D1).await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (NUMBER, &request, -OF_THREE.amount()),
            (RETURN_NUMBER, RETURN_REQUEST, OF_THREE.amount()),
        ],
    );
    books.compared_as(D1, 0, KEPT_AS_THE_FIRST).await;

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.batches_matched().await.len(), 2);
    assert_eq!(books.results().await, [balanced(D1, 1, "SAME")]);
}

#[tokio::test]
async fn a_return_whose_line_has_another_number_or_amount_closes_nothing() {
    for (number, amount) in [
        (RETURN_NUMBER + 1, OF_THREE.amount()),
        (RETURN_NUMBER, OF_THREE.amount() - 1),
    ] {
        let (books, pass) = listed(&OF_THREE, NUMBER, -OF_THREE.amount()).await;
        books.returned(&OF_THREE, RETURN_NUMBER, NOON_OF_D2).await;
        books.bank.issue_lines(
            D2,
            1,
            OPENING - OF_THREE.amount(),
            &[(number, RETURN_REQUEST, amount)],
        );

        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));

        assert_eq!(books.open_items().await.len(), 4);
        assert_eq!(books.batches_matched().await, [matched(&OF_THREE, "", -1)]);
    }
}

#[tokio::test]
async fn a_return_the_bank_lists_again_under_another_request_takes_its_entries_along() {
    let (books, pass) = listed(&OF_THREE, NUMBER, -OF_THREE.amount()).await;
    books.returned(&OF_THREE, RETURN_NUMBER, NOON_OF_D2).await;
    let closing = OPENING - OF_THREE.amount();
    let back = OF_THREE.amount();
    books
        .bank
        .issue_lines(D2, 1, closing, &[(RETURN_NUMBER, "first", back - 1)]);
    turned(&pass).await;
    assert_eq!(books.open_items().await.len(), 4);

    books
        .bank
        .issue_lines(D2, 2, closing, &[(RETURN_NUMBER, "second", back)]);
    turned(&pass).await;

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.batches_matched().await.len(), 2);
}

#[tokio::test]
async fn a_line_of_another_amount_or_number_leaves_every_entry_open() {
    for batch in [OF_ONE, OF_THREE] {
        let (books, pass) = listed(&batch, NUMBER, 1 - batch.amount()).await;
        let open = open_as(&batch, NUMBER, 1 - batch.amount(), "AMOUNT_MISMATCH", None);
        stays_open(&books, &pass, &open).await;

        let (books, pass) = listed(&batch, NUMBER + 1, -batch.amount()).await;
        let conflict = Some("SEVERAL_CANDIDATES");
        let open = open_as(&batch, NUMBER + 1, -batch.amount(), "AMBIGUOUS", conflict);
        stays_open(&books, &pass, &open).await;
        books.bank.issue_lines(
            D1,
            2,
            OPENING,
            &[(NUMBER, &batch.request(), -batch.amount())],
        );
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(books.batches_matched().await, [matched(&batch, "", -1)]);
    }
}

#[tokio::test]
async fn a_held_batch_closes_with_no_line() {
    for batch in [OF_ONE, OF_THREE] {
        let (books, pass) = listed(&batch, NUMBER, -batch.amount()).await;
        books.held_batch(&batch).await;
        let conflict = Some("ALLOCATION_CONFLICT");
        let open = open_as(&batch, NUMBER, -batch.amount(), "AMBIGUOUS", conflict);
        stays_open(&books, &pass, &open).await;

        let (books, pass) = listed(&batch, NUMBER, -batch.amount()).await;
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        books.returned(&batch, RETURN_NUMBER, NOON_OF_D2).await;
        books.held_batch(&batch).await;
        books.bank.issue_lines(
            D2,
            1,
            OPENING - batch.amount(),
            &[(RETURN_NUMBER, RETURN_REQUEST, batch.amount())],
        );
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(books.batches_matched().await, [matched(&batch, "", -1)]);
        assert_eq!(
            books.open_items().await.len(),
            usize::try_from(batch.payments).unwrap() + 1
        );
    }
}

#[tokio::test]
async fn a_batch_with_a_missing_or_a_foreign_entry_is_not_matched_by_its_sum() {
    let other = Batch {
        first: 81,
        payments: 1,
        number: 300,
    };
    let looked = async |change: &str| {
        let (books, pass) = Books::pinned_on(&[]).await;
        books.moved(&OF_THREE, NOON_OF_D1).await;
        books.moved(&other, NOON_OF_D1).await;
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        books.sql(change).await;
        books.bank.issue_lines(
            D1,
            1,
            OPENING,
            &[(NUMBER, &OF_THREE.request(), -OF_THREE.amount())],
        );
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert!(books.batches_matched().await.is_empty(), "{change}");
        books
    };
    let last = OF_THREE.entry("confirmed", 0);
    for change in [
        format!("DELETE FROM cash_item WHERE entry_key = '{last}'"),
        format!(
            "UPDATE cash_item SET request_id = '{}' WHERE entry_key = '{}'",
            OF_THREE.request(),
            other.entry("confirmed", 0)
        ),
        format!(
            "DELETE FROM cash_item WHERE entry_key = '{last}'; \
             UPDATE cash_item SET request_id = '{}' WHERE entry_key = '{}'",
            OF_THREE.request(),
            other.entry("confirmed", 0)
        ),
        format!(
            "DELETE FROM ledger_command WHERE business_id = '{}'",
            OF_THREE.first
        ),
        format!("UPDATE ledger_line SET amount = amount * 2 WHERE entry_key = '{last}'"),
        format!(
            "UPDATE ledger_line SET account_owner = 'payout:999' \
             WHERE entry_key = '{last}' AND account_type = 'BANK_TRANSFER_CLEARING'"
        ),
        format!(
            "UPDATE payout_batch_item SET released_at = now() WHERE payment_id = {}",
            OF_THREE.first
        ),
    ] {
        looked(&change).await;
    }
}

#[tokio::test]
async fn a_batch_cut_by_the_pages_of_the_walk_is_matched_only_after_its_last_entry() {
    let (books, _) = listed(&OF_THREE, NUMBER, -OF_THREE.amount()).await;
    let short = books.pass(CashTiming {
        entries_of_a_page: 2,
        most_pages_of_a_look: 1,
        ..QUICK
    });
    let mut looks = 0;
    while books.batches_matched().await.is_empty() {
        let read = books
            .counted("SELECT count(*) FROM cash_item WHERE side = 'LEDGER'")
            .await;
        assert!(read <= 3);
        assert!(
            books
                .counted("SELECT count(*) FROM cash_item WHERE judged_at IS NOT NULL")
                .await
                == 0
        );
        looks += 1;
        assert!(looks < 10, "the batch was never matched");
        turned(&short).await;
    }
    assert!(looks > 1);
    assert_eq!(books.batches_matched().await, [matched(&OF_THREE, "", -1)]);
    assert!(books.open_items().await.is_empty());
}

#[tokio::test]
async fn entries_an_earlier_release_left_without_a_request_are_named_and_matched() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.moved(&OF_THREE, NOON_OF_D1).await;
    books.returned(&OF_THREE, RETURN_NUMBER, NOON_OF_D1).await;
    assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
    books
        .sql(
            "UPDATE cash_item SET request_id = NULL, state = 'SOURCE_INCOMPLETE', judged_at = NULL, \
               detail = CASE WHEN entry_key LIKE 'returned:%' THEN 'FAMILY_NAMES_NO_REQUEST' \
                 ELSE 'PAYOUT_WITHOUT_RESERVATION' END WHERE side = 'LEDGER'",
        )
        .await;
    books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[
            (NUMBER, &OF_THREE.request(), -OF_THREE.amount()),
            (RETURN_NUMBER, RETURN_REQUEST, OF_THREE.amount()),
        ],
    );

    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    assert!(books.open_items().await.is_empty());
    assert_eq!(books.batches_matched().await.len(), 2);
}

#[tokio::test]
async fn two_instances_match_a_batch_once_and_its_line_that_changes_later_is_reviewed() {
    let (books, pass) = listed(&OF_THREE, NUMBER, -OF_THREE.amount()).await;
    let other = books.pass(QUICK);
    let _ = tokio::join!(turned(&pass), turned(&other));
    turned(&pass).await;
    assert_eq!(books.batches_matched().await, [matched(&OF_THREE, "", -1)]);

    books.bank.issue_lines(
        D1,
        2,
        OPENING,
        &[(NUMBER, &OF_THREE.request(), 1 - OF_THREE.amount())],
    );
    turned(&pass).await;

    assert_eq!(books.batches_matched().await, [matched(&OF_THREE, "", -1)]);
    let open = books.open_items().await;
    assert_eq!(
        open,
        [item(
            &NUMBER.to_string(),
            Some(&OF_THREE.request()),
            1 - OF_THREE.amount(),
            "AMBIGUOUS",
            Some("ALLOCATED_LINE_CHANGED")
        )]
    );
}

#[tokio::test]
async fn an_entry_of_another_kind_under_the_request_of_a_batch_takes_no_line() {
    let (books, pass) = Books::pinned_on(&[]).await;
    books.moved(&OF_ONE, NOON_OF_D1).await;
    turned(&pass).await;
    let request = OF_ONE.request();
    books
        .sql("DELETE FROM cash_item WHERE side = 'LEDGER'")
        .await;
    books
        .posted(&Entry::paid_twice("90", &request, SENT), NOON_OF_D1)
        .await;
    books
        .bank
        .issue_lines(D1, 1, OPENING, &[(NUMBER, &request, -SENT)]);

    turned(&pass).await;

    assert!(books.matched().await.is_empty());
    assert_eq!(books.open_items().await.len(), 2);
    assert_ne!(
        books.open_items().await,
        [unmatched(&NUMBER.to_string(), &request, -SENT)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_batch_and_its_return_are_matched_within_a_step_and_are_timed() {
    let batch = Batch {
        payments: asked("BATCH_PAYMENTS", 1_100),
        ..OF_THREE
    };
    let (books, _) = listed(&batch, NUMBER, -batch.amount()).await;
    let pass = books.pass(CashTiming {
        leased_for: CASH_PASS_LEASED_FOR,
        a_step_takes_at_most: A_STEP_TAKES_AT_MOST,
        most_pages_of_a_look: MOST_PAGES_OF_A_LOOK,
        ..QUICK
    });
    let mut took = Vec::new();
    for (matches, step) in [(1, "movement"), (2, "return")] {
        if step == "return" {
            books.returned(&batch, RETURN_NUMBER, NOON_OF_D2).await;
            books.bank.issue_lines(
                D2,
                1,
                OPENING - batch.amount(),
                &[(RETURN_NUMBER, RETURN_REQUEST, batch.amount())],
            );
        }
        while books.batches_matched().await.len() < matches {
            assert!(took.len() < 12, "{took:?}");
            let began = std::time::Instant::now();
            turned(&pass).await;
            took.push((step, began.elapsed()));
        }
    }
    println!("measured {} payments: looks {took:?}", batch.payments);
    assert!(books.open_items().await.is_empty());
}
