use super::{
    pairing::{NOON_OF_D1, NOON_OF_D2, item, turned},
    *,
};

const D6: &str = "2026-01-16";
const NOON_OF_D6: &str = "2026-01-16T03:00:00Z";

impl Books {
    pub(super) async fn counts_every_line_of_the_bank_once(&self) {
        assert_eq!(
            self.counted(
                "SELECT count(*) FROM ( \
                   SELECT DISTINCT ON (statement_day) statement_day, revision, \
                     closing_balance - opening_balance AS net \
                   FROM cash_statement_pin ORDER BY statement_day, revision DESC) pin \
                 JOIN cash_statement_taken taken USING (statement_day, revision) \
                 WHERE net <> coalesce((SELECT sum(amount) FROM cash_item item \
                   WHERE item.side = 'BANK' AND item.statement_day = pin.statement_day \
                     AND coalesce(item.detail, '') \
                       NOT IN ('LINE_WITHDRAWN', 'ALLOCATED_LINE_WITHDRAWN')), 0)"
            )
            .await,
            0,
            "the items of a day are not the lines of its newest pin"
        );
        assert_eq!(
            self.counted(
                "SELECT count(*) FROM cash_item item WHERE side = 'BANK' AND closed_at IS NOT NULL \
                 AND (EXISTS (SELECT 1 FROM cash_allocation_bank bank \
                        WHERE bank.transaction_number = item.transaction_number))::int \
                   + (EXISTS (SELECT 1 FROM cash_internal_pair pair \
                        WHERE item.item_id IN (pair.first_item, pair.second_item)))::int \
                   + coalesce(detail = 'LINE_WITHDRAWN', false)::int <> 1"
            )
            .await,
            0,
            "a line is closed by a match, by a pair or by being withdrawn, and by one of them"
        );
        assert_eq!(
            self.counted(
                "SELECT count(*) FROM cash_item item WHERE side = 'BANK' AND closed_at IS NULL \
                 AND coalesce(detail, '') NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN') \
                 AND (EXISTS (SELECT 1 FROM cash_allocation_bank bank \
                        WHERE bank.transaction_number = item.transaction_number) \
                   OR EXISTS (SELECT 1 FROM cash_internal_pair pair \
                        WHERE item.item_id IN (pair.first_item, pair.second_item)))"
            )
            .await,
            0,
            "a line that is matched or paired is open only to be reviewed"
        );
        assert_eq!(
            self.counted(
                "SELECT count(*) FROM (SELECT request_id FROM cash_allocation_bank \
                 GROUP BY request_id HAVING count(*) > 1) twice"
            )
            .await,
            0,
            "a request is matched to one line"
        );
    }

    async fn newest_pins(&self) -> Vec<(String, i32)> {
        sqlx::query_as(
            "SELECT DISTINCT ON (statement_day) statement_day::text, revision \
             FROM cash_statement_pin ORDER BY statement_day, revision DESC",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }
}

fn reviewed(named: &str, request: &str, amount: i64, detail: &str) -> pairing::Item {
    item(named, Some(request), amount, "AMBIGUOUS", Some(detail))
}

#[tokio::test]
async fn a_matched_line_corrected_long_after_its_day_is_reviewed_and_every_other_day_goes_on() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 300)]);
    for day in [D2, D3, D4, D5] {
        closing = books.bank.issue_lines(day, 1, closing, &[]);
    }
    books.top_up("a", 300, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 5 }));
    let of_d1 = ("recharge-a".to_owned(), 1, "a".to_owned());
    assert_eq!(books.matched().await, std::slice::from_ref(&of_d1));
    books.counts_every_line_of_the_bank_once().await;

    let corrected = books
        .bank
        .issue_lines(D1, 2, OPENING, &[(1, "recharge-a", 250)]);
    books
        .bank
        .issue_lines(D6, 1, closing, &[(61, "recharge-f", 70)]);
    books.top_up("f", 70, NOON_OF_D6).await;
    let another_instance = books.pass(QUICK);

    assert_eq!(
        turned(&another_instance).await,
        Some(incomplete(2, Incomplete::ChainNotVerified, Some(D2)))
    );
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;
    let review = [reviewed("1", "recharge-a", 250, "ALLOCATED_LINE_CHANGED")];
    assert_eq!(books.open_items().await, review);
    let matched = [of_d1, ("recharge-f".to_owned(), 61, "f".to_owned())];
    assert_eq!(books.matched().await, matched);
    books.counts_every_line_of_the_bank_once().await;

    let written = books.written().await;
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.written().await, written);

    let mut closing = corrected;
    for day in [D2, D3, D4, D5] {
        closing = books.bank.issue_lines(day, 2, closing, &[]);
    }
    books
        .bank
        .issue_lines(D6, 2, closing, &[(61, "recharge-f", 70)]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 5 }));
    assert_eq!(books.state().await, (None, None, false, false));
    assert_eq!(books.open_items().await, review);
    assert_eq!(books.matched().await, matched);
    books.counts_every_line_of_the_bank_once().await;
}

#[tokio::test]
async fn a_matched_line_that_comes_back_under_another_number_is_not_matched_a_second_time() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    for day in [D2, D3, D4] {
        books.bank.issue_lines(day, 1, closing, &[]);
    }
    books.top_up("a", 10, NOON_OF_D1).await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 4 }));
    let matched = books.matched().await;
    assert_eq!(matched.len(), 1);

    books
        .bank
        .issue_lines(D1, 2, OPENING, &[(7, "recharge-a", 10)]);
    for _ in 0..2 {
        assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
        assert_eq!(books.matched().await, matched);
        let open = books.open_items().await;
        assert_eq!(
            open.iter()
                .map(|item| (item.named.as_str(), item.detail.as_deref()))
                .collect::<Vec<_>>(),
            [("1", Some("ALLOCATED_LINE_WITHDRAWN")), ("7", None)]
        );
        assert_eq!(
            books.counted("SELECT count(*) FROM cash_allocation").await,
            1
        );
        books.counts_every_line_of_the_bank_once().await;
    }
}

#[tokio::test]
async fn issues_of_one_day_that_arrive_out_of_order_hold_that_day_and_no_other() {
    let (books, pass) = Books::pinned_on(&[D1, D2]).await;
    let newest = books.bank.issue(D2, 3, OPENING + 200, &[300, -50]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));

    books.bank.issue(D2, 2, OPENING + 200, &[300, -60]);
    books.bank.issue(D3, 1, newest, &[300, -100]);
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D2)))
    );
    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);
    books.bank.issue(D4, 1, newest + 200, &[300, -100]);
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(
        books.newest_pins().await,
        [D1, D2, D3, D4].map(|day| (day.to_owned(), if day == D2 { 3 } else { 1 }))
    );
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM cash_statement_taken WHERE statement_day IN ('{D3}', '{D4}')"
            ))
            .await,
        2
    );

    books.bank.issue(D2, 3, OPENING + 200, &[300, -50]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 0 }));
    books.counts_every_line_of_the_bank_once().await;
}

#[tokio::test]
async fn the_later_of_two_held_days_is_still_held_long_after_the_earlier_one_was_settled() {
    let days = days_after_the_start(46);
    let days: Vec<&str> = days.iter().map(String::as_str).collect();
    let books = Books::started_on(&days[..5]).await;
    let disagrees_about = |held: &[&str]| {
        books.bank.state().disagrees_about = held
            .iter()
            .map(|day| ((*day).to_owned(), "LIST_IS_OLDER"))
            .collect();
    };
    disagrees_about(&[D2, D4]);
    let pass = books.pass(QUICK);
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(3, Incomplete::BankDisagrees, Some(D2)))
    );

    let mut closing = OPENING + 200 * 5;
    for day in &days[5..45] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(40, Incomplete::BankDisagrees, Some(D2)))
    );

    disagrees_about(&[D4]);
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(1, Incomplete::BankDisagrees, Some(D4)))
    );
    books.incomplete_for("BANK_DISAGREES", Some(D4)).await;

    books.bank.state().silent = true;
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::BankingDidNotAnswer, None))
    );
    books
        .incomplete_for("BANKING_DID_NOT_ANSWER", Some(D4))
        .await;
    books.bank.state().silent = false;

    books.bank.issue(days[45], 1, closing, &[300, -100]);
    let another_instance = books.pass(QUICK);
    for pinned in [1, 0] {
        assert_eq!(
            turned(&another_instance).await,
            Some(incomplete(pinned, Incomplete::BankDisagrees, Some(D4)))
        );
        books.incomplete_for("BANK_DISAGREES", Some(D4)).await;
    }
    assert_eq!(
        books
            .counted(&format!(
                "SELECT count(*) FROM cash_statement_pin WHERE statement_day = '{D4}'"
            ))
            .await,
        0
    );

    disagrees_about(&[]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
    assert_eq!(books.state().await, (None, None, false, false));
    assert_eq!(books.pins().await.len(), 46);
}

#[tokio::test]
async fn a_day_that_does_not_follow_is_still_named_long_after_it_was_pinned() {
    let days = days_after_the_start(45);
    let days: Vec<&str> = days.iter().map(String::as_str).collect();
    let books = Books::started_on(&[D1, D2]).await;
    let mut closing = OPENING + 400 + 1;
    for day in &days[2..] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }
    let pass = books.pass(QUICK);

    for pinned in [45, 0, 0] {
        assert_eq!(
            turned(&pass).await,
            Some(incomplete(pinned, Incomplete::ChainNotVerified, Some(D3)))
        );
        books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D3)).await;
    }
    assert_eq!(
        books
            .counted("SELECT count(*) FROM cash_statement_taken")
            .await,
        45
    );

    books.bank.issue(D2, 2, OPENING + 200, &[300, -99]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
}

#[tokio::test]
async fn a_matching_the_store_refuses_is_named_before_a_day_that_does_not_follow_and_the_day_is_kept()
 {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books
        .bank
        .issue_lines(D2, 1, closing + 1, &[(2, "recharge-b", 20)]);
    let does_not_follow = Some(incomplete(0, Incomplete::ChainNotVerified, Some(D2)));
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(2, Incomplete::ChainNotVerified, Some(D2)))
    );
    books.top_up("b", 20, NOON_OF_D2).await;
    books
        .sql("REVOKE INSERT ON cash_allocation FROM money_service")
        .await;

    for _ in 0..2 {
        assert_eq!(
            turned(&pass).await,
            Some(incomplete(0, Incomplete::StoreFailed, None))
        );
        books.incomplete_for("STORE_FAILED", Some(D2)).await;
        assert!(books.matched().await.is_empty());
    }

    books
        .sql("GRANT INSERT ON cash_allocation TO money_service")
        .await;
    assert_eq!(turned(&pass).await, does_not_follow);
    books.incomplete_for("CHAIN_NOT_VERIFIED", Some(D2)).await;
    assert_eq!(
        books.matched().await,
        [("recharge-b".to_owned(), 2, "b".to_owned())]
    );
}

#[tokio::test]
async fn a_day_that_cannot_be_read_waits_also_behind_an_earlier_day_whose_lines_cannot_be_read_again()
 {
    let books = Books::started_on(&[D1, D2, D3]).await;
    let pass = books.pass(QUICK);
    books.bank.state().not_kept.insert(D3.into());
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(2, Incomplete::StatementNotKept, Some(D3)))
    );
    books
        .sql(&format!(
            "DELETE FROM cash_item WHERE statement_day = '{D1}'; \
             DELETE FROM cash_statement_taken WHERE statement_day = '{D1}'"
        ))
        .await;
    books.bank.state().not_kept.insert(D1.into());
    books.the_wait_is_over().await;
    let earlier = Some(incomplete(0, Incomplete::StatementNotKept, Some(D1)));
    assert_eq!(turned(&pass).await, earlier);
    assert_eq!(books.bank.asked(&format!("head {D3}")), 2);

    for _ in 0..2 {
        assert_eq!(turned(&pass).await, earlier);
        books.incomplete_for("STATEMENT_NOT_KEPT", Some(D1)).await;
        assert_eq!(books.bank.asked(&format!("head {D3}")), 2);
    }

    books.bank.state().not_kept.clear();
    books.the_wait_is_over().await;
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
}

#[tokio::test]
async fn the_first_day_read_that_no_longer_follows_the_day_before_it_is_named() {
    let days = days_after_the_start(45);
    let days: Vec<&str> = days.iter().map(String::as_str).collect();
    let (books, pass) = Books::pinned_on(&days).await;
    let first_read = days[10];
    let opened_with = OPENING + 200 * 10;

    books
        .bank
        .issue(first_read, 2, opened_with + 1, &[300, -101]);
    for pinned in [1, 0] {
        assert_eq!(
            turned(&pass).await,
            Some(incomplete(
                pinned,
                Incomplete::ChainNotVerified,
                Some(first_read)
            ))
        );
        books
            .incomplete_for("CHAIN_NOT_VERIFIED", Some(first_read))
            .await;
    }

    books.bank.issue(first_read, 3, opened_with, &[300, -100]);
    assert_eq!(turned(&pass).await, Some(Looked::Whole { pinned: 1 }));
}

#[tokio::test]
async fn a_day_that_waits_to_be_read_again_is_read_at_once_after_a_matching_the_store_refused() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-a", 10)]);
    books.bank.issue(D2, 1, closing, &[300, -100]);
    books.bank.state().not_kept.insert(D2.into());
    let not_kept = Some(incomplete(0, Incomplete::StatementNotKept, Some(D2)));
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(1, Incomplete::StatementNotKept, Some(D2)))
    );
    assert_eq!(turned(&pass).await, not_kept);
    assert_eq!(books.bank.asked(&format!("head {D2}")), 1);

    books.top_up("a", 10, NOON_OF_D1).await;
    books
        .sql("REVOKE INSERT ON cash_allocation FROM money_service")
        .await;
    assert_eq!(
        turned(&pass).await,
        Some(incomplete(0, Incomplete::StoreFailed, None))
    );
    books.incomplete_for("STORE_FAILED", Some(D2)).await;

    books
        .sql("GRANT INSERT ON cash_allocation TO money_service")
        .await;
    assert_eq!(turned(&pass).await, not_kept);
    books.incomplete_for("STATEMENT_NOT_KEPT", Some(D2)).await;
}
