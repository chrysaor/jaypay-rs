#[path = "transfer_boundary/remittance_caller.rs"]
mod remittance_caller;
mod support;

use support::{
    Banking, new_request_id,
    payout_sender::{Ledger, Sender, attempts, batch, key_of, registered, wait_for_claims},
};

async fn held_by_a_batch(banking: &Banking) -> String {
    let sender = Sender::start(banking).await;
    sender.ledger(Ledger::Refuses);
    let body = batch(5000);
    assert_eq!(sender.prepare(&body).await, reqwest::StatusCode::CONFLICT);
    assert_eq!(attempts(banking).await.len(), 1);
    key_of(&body)
}

async fn never_admitted(banking: &Banking, key: &str) {
    for delete in [
        "DELETE FROM admitted_remittance WHERE request_id = $1",
        "DELETE FROM approved_remittance WHERE request_id = $1",
    ] {
        sqlx::query(delete)
            .bind(key)
            .execute(banking.database.pool())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn transfer_boundary_rejects_another_key_even_for_a_known_destination() {
    let banking = registered().await;
    let key = held_by_a_batch(&banking).await;
    banking.remittance.approve_nothing_more();
    let alias = format!("remittance-{}-transfer", new_request_id());
    for other in ["settlement-10", "settlement-10-2", &alias, &key] {
        let (status, _) = banking.transfer(other, "100-1", "5000").await;
        assert_eq!(banking.bank.reached(other), 0, "{other}: {status}");
        assert!(banking.transfer_row(other).await.is_none());
        assert_eq!(status, reqwest::StatusCode::INTERNAL_SERVER_ERROR);
    }
    assert_eq!(attempts(&banking).await.len(), 1);
}

async fn approve_remittance(banking: &Banking, id: &str) {
    sqlx::query(
        "INSERT INTO approved_remittance (remittance_id, source_bank, source_account, destination_bank, destination_account, amount) \
         VALUES ($1::text::uuid, $2, $3, 'KB bank', '100-1', 5000)",
    )
    .bind(id)
    .bind(support::COMPANY_BANK_NAME)
    .bind(support::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
    banking.remittance.approve(
        &format!("remittance-{id}-transfer"),
        "KB bank",
        "100-1",
        5000,
    );
}

#[tokio::test]
async fn transfer_boundary_keeps_a_separate_remittance_to_the_same_account() {
    let banking = registered().await;
    let payout = held_by_a_batch(&banking).await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    for (account, amount) in [("100-2", "5000"), ("100-1", "5001")] {
        assert_eq!(
            banking.transfer(&key, account, amount).await.0,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        );
        assert!(banking.transfer_row(&key).await.is_none());
        assert_eq!(banking.bank.reached(&key), 0);
    }
    let mut barrier = banking.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE bank_transfer IN SHARE MODE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let release = async {
        wait_for_claims(&mut barrier, 2).await;
        barrier.commit().await.unwrap();
    };
    let (first, second, released) = tokio::join!(
        banking.transfer(&key, "100-1", "5000"),
        banking.transfer(&key, "100-1", "5000"),
        tokio::time::timeout(std::time::Duration::from_secs(10), release)
    );
    released.unwrap();
    for (status, _) in [first, second] {
        assert_eq!(status, reqwest::StatusCode::OK);
    }
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);
    assert_eq!(banking.bank.reached(&payout), 0);
    assert_eq!(attempts(&banking).await.len(), 1);
}

#[tokio::test]
async fn transfer_boundary_never_adopts_an_old_pending_request() {
    let banking = registered().await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, from_bank_name, from_bank_account_number, \
         to_bank_name, to_bank_account_number, amount, requested_at, status) \
         VALUES ($1, $2, $3, 'KB bank', '100-1', 5000, now(), 'PENDING')",
    )
    .bind(&key)
    .bind(support::COMPANY_BANK_NAME)
    .bind(support::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
    approve_remittance(&banking, &id).await;
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(&key).await, Some((0, false)));
    assert_eq!(banking.bank.reached(&key), 0);
}

#[tokio::test]
async fn transfer_boundary_rechecks_the_terms_of_an_admitted_remittance_before_retry() {
    let banking = registered().await;
    let id = new_request_id();
    let key = format!("remittance-{id}-transfer");
    approve_remittance(&banking, &id).await;
    banking.bank.lose_answers("100-1");
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        banking
            .rows("SELECT request_id FROM admitted_remittance")
            .await,
        [key.as_str()]
    );
    assert_eq!(banking.asks_of(&key).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);

    sqlx::query("UPDATE approved_remittance SET amount = amount + 1 WHERE request_id = $1")
        .bind(&key)
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        banking.transfer(&key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(&key).await, Some((1, true)));
    assert_eq!(banking.bank.reached(&key), 1);
    let (status, answer) = banking.inquire(&key).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "APPLIED");
    assert_eq!(banking.bank.inquired(&key), 1);
    assert_eq!(banking.bank.reached(&key), 1);
    assert_eq!(banking.bank.sent(&key), 1);
}

#[tokio::test]
async fn transfer_boundary_allows_inquiry_after_a_lost_answer_but_no_second_send() {
    let banking = registered().await;
    let key = &support::new_transfer_id();
    banking.bank.lose_answers("100-1");
    assert_eq!(
        banking.transfer(key, "100-1", "5000").await.0,
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(banking.bank.sent(key), 1);
    never_admitted(&banking, key).await;
    assert_eq!(
        banking.transfer(key, "100-1", "5000").await.0,
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(banking.asks_of(key).await, Some((1, true)));
    let (status, answer) = banking.inquire(key).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "APPLIED");
    assert_eq!(banking.bank.inquired(key), 1);
    assert_eq!(banking.bank.reached(key), 1);
    assert_eq!(banking.bank.sent(key), 1);
}
