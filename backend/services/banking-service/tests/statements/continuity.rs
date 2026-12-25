use super::{Books, COMPANY_BANK_ACCOUNT_NUMBER, PretendBank};
use time::Date;

type ResultRow = (Option<i32>, Option<i32>, String);

async fn read(books: &Books, day: Date, account: &str, currency: &str) -> ResultRow {
    let mut tx = books.database.begin().await.unwrap();
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await
        .unwrap();
    let rows =
        sqlx::query_as::<_, ResultRow>(include_str!("../../queries/statement-continuity.sql"))
            .bind(day)
            .bind(account)
            .bind(currency)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(rows.len(), 1);
    rows.into_iter().next().unwrap()
}

async fn check(books: &Books, day: Date) -> ResultRow {
    read(books, day, COMPANY_BANK_ACCOUNT_NUMBER, "KRW").await
}

#[tokio::test]
async fn two_empty_days_are_continuous_only_with_evidence_for_both() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let prior = day.previous_day().unwrap();
    assert_eq!(check(&books, day).await.2, "INCOMPLETE");
    books.reconcile(day).await;
    assert_eq!(check(&books, day).await.2, "INCOMPLETE");
    assert_eq!(check(&books, day.next_day().unwrap()).await.2, "INCOMPLETE");
    books.reconcile(prior).await;
    assert_eq!(
        check(&books, day).await,
        (Some(1), Some(1), "CONTINUOUS".into())
    );
    assert_eq!(
        read(&books, day, "other", "KRW").await,
        (None, None, "INCOMPLETE".into())
    );
    assert_eq!(
        read(&books, day, COMPANY_BANK_ACCOUNT_NUMBER, "USD")
            .await
            .2,
        "INCOMPLETE"
    );
}

#[tokio::test]
async fn both_runs_must_point_to_the_revisions_in_force() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let prior = day.previous_day().unwrap();
    books.reconcile(prior).await;
    books.reconcile(day).await;
    for changed in [prior, day] {
        books
            .sql(&format!(
                "UPDATE bank_statement_run SET revision = 2 WHERE day = '{changed}'"
            ))
            .await;
        assert_eq!(check(&books, day).await.2, "INCOMPLETE");
        books
            .sql(&format!(
                "UPDATE bank_statement_run SET revision = 1 WHERE day = '{changed}'"
            ))
            .await;
    }
    books
        .sql(&format!(
            "DELETE FROM bank_statement_run WHERE day = '{prior}'"
        ))
        .await;
    assert_eq!(check(&books, day).await.2, "INCOMPLETE");
}

#[tokio::test]
async fn a_corrected_close_breaks_continuity_until_the_opening_is_corrected_too() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let prior = day.previous_day().unwrap();
    let paid = books.paid_on(prior, 300).await;
    books.reconcile(prior).await;
    books.reconcile(day).await;
    assert_eq!(
        check(&books, day).await,
        (Some(1), Some(1), "CONTINUOUS".into())
    );

    PretendBank::new(books.database.clone(), crate::support::business_zone())
        .correct_booking(&paid, Some(310))
        .await;
    books.sql(&format!(
        "UPDATE bank_statement_run SET reconciled_at = now() + interval '1 day' WHERE day = '{day}'"
    )).await;
    books.reconciled_a_day_ago(prior).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    assert_eq!(
        check(&books, day).await,
        (Some(2), Some(1), "MISMATCH".into())
    );

    books.sql(&format!(
        "UPDATE bank_statement_run SET reconciled_at = now() - interval '1 day' WHERE day = '{day}'"
    )).await;
    books.reconciliation.reconcile_due_days().await.unwrap();
    assert_eq!(
        check(&books, day).await,
        (Some(2), Some(2), "CONTINUOUS".into())
    );
}

#[tokio::test]
async fn a_new_revision_for_another_account_cannot_reveal_or_revive_the_old_one() {
    let books = Books::start().await;
    let day = books.day(2).await;
    let prior = day.previous_day().unwrap();
    books.reconcile(prior).await;
    books.reconcile(day).await;
    sqlx::query(
        "INSERT INTO bank_statement (day, revision, account, opening_balance, closing_balance, line_count) \
         VALUES ($1, 2, 'other', 0, 0, 0)",
    )
    .bind(prior)
    .execute(books.database.pool())
    .await
    .unwrap();
    let incomplete = (None, Some(1), "INCOMPLETE".into());
    assert_eq!(check(&books, day).await, incomplete);
    books
        .sql(&format!(
            "UPDATE bank_statement_run SET revision = 2 WHERE day = '{prior}'"
        ))
        .await;
    assert_eq!(check(&books, day).await, incomplete);
}
