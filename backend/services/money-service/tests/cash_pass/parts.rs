use super::{
    both::{Day, topped_up},
    days::KEPT_AS_THE_FIRST,
    inside::given_up,
    pairing::{turned, until},
    seeded::{Flows, days, made, seeds},
    *,
};

const PARTS: [i64; 3] = [1, 2, 3];

fn reading(at_once: i64) -> CashTiming {
    CashTiming {
        a_judgement_reads_at_once: at_once,
        ..QUICK
    }
}

impl Books {
    async fn every_result(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT (to_jsonb(result) - 'judged_at' - 'walked_through' - 'ledger_incarnation' \
               - 'basis_id')::text \
             FROM cash_bridge_result result ORDER BY statement_day, number",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn last_of(&self, day: &str, column: &str) -> i64 {
        self.counted(&format!(
            "SELECT {column}::bigint FROM cash_bridge_result WHERE statement_day = '{day}' \
             ORDER BY number DESC LIMIT 1"
        ))
        .await
    }

    async fn results_counted(&self) -> i64 {
        self.counted("SELECT count(*) FROM cash_bridge_result")
            .await
    }

    async fn reading_another_number_at_once_adds_no_result(&self, told: &str) {
        let before = self.results_counted().await;
        for at_once in PARTS {
            let looked = turned(&self.pass(reading(at_once))).await;
            assert!(
                matches!(looked, Some(Looked::Whole { .. })),
                "{looked:?} {at_once} {told}"
            );
            assert_eq!(self.results_counted().await, before, "{at_once} {told}");
        }
    }
}

fn days_with_all_that_a_judgement_adds() -> [Day; 3] {
    [
        Day::on(D1)
            .lists(&[
                (1, "recharge-a", 300),
                (2, "recharge-x", 300),
                (7, "recharge-zz", 70),
                (8, "recharge-yy", 80),
                (9, "recharge-g", 40),
            ])
            .has(&[
                topped_up("a", 300),
                topped_up("b", 200),
                topped_up("c", 50),
                topped_up("e", 60),
                topped_up("f", 90),
            ]),
        Day::on(D2)
            .lists(&[
                (3, "recharge-b", 200),
                (4, "recharge-x-refund", -300),
                (5, "recharge-f", 90),
            ])
            .has(&[topped_up("g", 40)]),
        Day::on(D3)
            .lists(&[(6, "recharge-d", 120)])
            .has(&[topped_up("d", 120)]),
    ]
}

async fn played(at_once: i64) -> (Books, i64) {
    let (books, _) = Books::pinned_on(&[]).await;
    let pass = books.pass(reading(at_once));
    books.sql(&given_up("x", 300).sql()).await;
    let (mut opening, mut closing) = (OPENING, OPENING);
    let days = days_with_all_that_a_judgement_adds();
    for day in &days {
        opening = closing;
        closing = books.lists(day, opening);
        books.has(day).await;
        books
            .compared_with(&day.day, 0, [0, 0, 0], KEPT_AS_THE_FIRST)
            .await;
        let looked = turned(&pass).await;
        assert!(matches!(looked, Some(Looked::Whole { .. })), "{looked:?}");
    }
    let closing = books
        .bank
        .issue_lines(D3, 2, opening, &[(6, "recharge-d", 110)]);
    let looked = turned(&pass).await;
    assert!(matches!(looked, Some(Looked::Whole { .. })), "{looked:?}");
    (books, closing)
}

#[tokio::test]
async fn days_judged_one_two_or_three_items_at_once_get_the_results_of_days_judged_at_once() {
    let (at_once, _) = played(QUICK.a_judgement_reads_at_once).await;
    let expected = at_once.every_result().await;
    assert_eq!(
        (
            at_once.last_of(D1, "timing_items").await,
            at_once.last_of(D1, "exceptions").await,
            at_once.last_of(D2, "exceptions").await,
            at_once.last_of(D3, "reviews").await,
            at_once
                .counted("SELECT count(*) FROM cash_internal_pair WHERE first_day <> second_day")
                .await
        ),
        (4, 4, 4, 1, 1),
        "{expected:#?}"
    );
    at_once
        .reading_another_number_at_once_adds_no_result("at once")
        .await;

    for part in PARTS {
        let (in_parts, _) = played(part).await;
        assert_eq!(in_parts.every_result().await, expected, "{part}");
    }
}

#[tokio::test]
async fn seeded_days_judged_one_item_at_once_get_the_results_of_days_judged_at_once() {
    for seed in seeds(2) {
        for flows in [Flows::ThatSettle, Flows::WithPayoutsSentBackOrHeld] {
            let played = made(seed, days(7), flows, None);
            let told = format!("seed {seed} {flows:?}");
            let ((at_once, _), (one_by_one, _)) =
                tokio::join!(played.played_out(QUICK), played.played_out(reading(1)));
            let expected = at_once.every_result().await;
            assert!(!expected.is_empty(), "{told}");
            assert_eq!(one_by_one.every_result().await, expected, "{told}");
            at_once
                .reading_another_number_at_once_adds_no_result(&told)
                .await;
        }
    }
}

const A_PART_OF_THE_MATCHES_WAITS: &str = "SELECT count(*) FROM pg_stat_activity \
     WHERE wait_event_type = 'Lock' AND query LIKE 'WITH day AS (%' \
       AND query LIKE '%FROM cash_allocation%'";

#[tokio::test]
async fn a_judgement_that_fails_after_some_of_its_parts_held_the_pass_until_then_and_adds_no_result()
 {
    let (books, closing) = played(1).await;
    let pass = books.pass(reading(1));
    books.bank.issue_lines(D4, 1, closing, &[]);
    books
        .compared_with(D4, 0, [0, 0, 0], KEPT_AS_THE_FIRST)
        .await;
    let before = books.results_counted().await;
    let owner = books.postgres.owner().await;
    let mut kept_from_the_matches = owner.pool().begin().await.unwrap();
    sqlx::query("LOCK TABLE expected_cash_movement IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *kept_from_the_matches)
        .await
        .unwrap();

    let looking = tokio::spawn({
        let pass = pass.clone();
        async move { turned(&pass).await }
    });
    until("the judgement waits in a part of the matches", async || {
        books.counted(A_PART_OF_THE_MATCHES_WAITS).await == 1
    })
    .await;
    let another_writer = sqlx::query("SELECT 1 FROM cash_pass FOR UPDATE NOWAIT")
        .execute(owner.pool())
        .await
        .unwrap_err();
    assert_eq!(
        another_writer
            .as_database_error()
            .and_then(|refused| refused.code())
            .as_deref(),
        Some("55P03"),
        "{another_writer}"
    );

    assert_eq!(
        looking.await.unwrap(),
        Some(incomplete(1, Incomplete::StoreFailed, None))
    );
    assert_eq!(books.results_counted().await, before);

    kept_from_the_matches.rollback().await.unwrap();
    books.the_wait_is_over().await;
    let looked = turned(&pass).await;
    assert!(matches!(looked, Some(Looked::Whole { .. })), "{looked:?}");
    assert_eq!(books.last_of(D4, "number").await, 1);
    assert!(books.results_counted().await > before);
}
