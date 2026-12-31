use money_service::{
    application::{Books, Store, Work},
    domain::Entry,
    ledger::Command,
};

pub async fn not_listed_for_a_batch(owner: &sqlx::PgPool, payment_id: &str) {
    let listed = sqlx::query("DELETE FROM payout_batch_input WHERE payment_id = $1::bigint")
        .bind(payment_id)
        .execute(owner)
        .await
        .unwrap();
    assert_eq!(listed.rows_affected(), 1);
}

pub async fn confirmed_by_the_bank(ledger: &money_service::Money, payment_id: &str) {
    let mut work = ledger.store().begin().await.unwrap();
    let books = work.books();
    let payout = books
        .find_entry(&Entry::payout_key(payment_id))
        .await
        .unwrap()
        .expect("the payout is recorded before it is confirmed");
    let confirmed = payout
        .confirmed_by_the_bank()
        .expect("the payout sends money to the bank");
    books.record(confirmed.posting().unwrap()).await.unwrap();
    books
        .record_command(
            &Command::payout_confirmation(Some("payment-service"), payment_id),
            "CONFIRMED",
            &[confirmed.key()],
        )
        .await
        .unwrap();
    work.commit().await.unwrap();
}
