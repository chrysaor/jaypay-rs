use money_service::{
    application::{Books, Store, Work},
    domain::{BankClaim, ClaimOf, ClaimStatus, Entry},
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

pub async fn paid_twice(
    ledger: &money_service::Money,
    owner: &sqlx::PgPool,
    payment_id: &str,
    merchant_id: &str,
    transfer: &str,
    amount: i64,
) {
    let again = Entry::paid_twice(payment_id, transfer, amount);
    let mut work = ledger.store().begin().await.unwrap();
    let books = work.books();
    books.record(again.posting().unwrap()).await.unwrap();
    books
        .open_bank_claim(&BankClaim {
            debit_request_id: transfer.to_owned(),
            of: ClaimOf::PayoutPaidTwice {
                payment_id: payment_id.to_owned(),
                merchant_id: merchant_id.to_owned(),
            },
            amount,
            status: ClaimStatus::Recoverable,
        })
        .await
        .unwrap();
    work.commit().await.unwrap();
    sqlx::query(
        "INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, \
           fingerprint_version, result, entry_keys) \
         VALUES ('BANK_CLAIM_PAID_TWICE', $1, 'BANK_CLAIM_PAID_TWICE', 'settlement-service', \
                 encode(sha256(convert_to($1, 'UTF8')), 'hex'), 1, 'RECOVERABLE', ARRAY[$2])",
    )
    .bind(transfer)
    .bind(again.key())
    .execute(owner)
    .await
    .unwrap();
}
