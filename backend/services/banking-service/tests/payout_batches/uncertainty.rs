use std::{sync::Arc, time::Duration};

use reqwest::StatusCode;
use tokio::{sync::Barrier, time::timeout};

use super::support::{
    Banking,
    payout_sender::{
        Ledger, Sender, attempts, batch, evidence, key_of, paid_to, queued, register, registered,
        wait_for_claims,
    },
};

async fn sql(banking: &Banking, statement: &'static str) {
    sqlx::raw_sql(statement)
        .execute(banking.database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_uncertain_send_stays_open_and_an_inquiry_only_reads_its_booking() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let mut late = None;
    for (suffix, sent, then, told) in [
        ("-processing", "NO_ANSWER", "STILL_PROCESSING", None),
        (
            "-refused-moved",
            "NO_ANSWER",
            "REFUSED_BUT_MOVED",
            Some("HOLD"),
        ),
        ("-uncancellable", "NO_ANSWER", "STILL_PROCESSING", None),
        ("-refused", "REFUSED", "REFUSED", Some("REFUSAL")),
        ("-pays-late", "NO_ANSWER", "STILL_PROCESSING", None),
    ] {
        register(&banking, &format!("100-1{suffix}")).await;
        let body = batch(5000);
        assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
        assert_eq!(evidence(&banking, &body).await, [sent]);
        for _ in 0..2 {
            assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
            assert_eq!(sender.inquire(&body).await, StatusCode::ACCEPTED);
        }
        let mut kept = vec![sent, then];
        kept.dedup();
        assert_eq!(evidence(&banking, &body).await, kept);
        let queued: Vec<_> = queued(&banking)
            .await
            .into_iter()
            .filter(|(key, ..)| *key == key_of(&body))
            .map(|(_, kind, _)| kind)
            .collect();
        assert_eq!(queued.first().map(String::as_str), told, "{suffix}");
        late = Some(body);
    }
    assert_eq!(sender.asked(), 5);
    assert_eq!(paid_to(&banking).await.len(), 5);

    sql(
        &banking,
        "UPDATE pretend_bank_received_transfer SET money_moved = true WHERE pays_late",
    )
    .await;
    let late = late.unwrap();
    for _ in 0..2 {
        assert_eq!(sender.inquire(&late).await, StatusCode::ACCEPTED);
    }
    assert_eq!(
        evidence(&banking, &late).await,
        ["NO_ANSWER", "STILL_PROCESSING", "LANDED"]
    );
    assert!(
        queued(&banking)
            .await
            .contains(&(key_of(&late), "MOVEMENT".to_owned(), None))
    );
}

#[tokio::test]
async fn a_send_that_the_bank_does_not_know_after_all_is_asked_about_and_not_sent() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);
    sender.ledger(Ledger::Refuses);
    assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
    sql(
        &banking,
        "INSERT INTO payout_batch_bank_evidence (batch_id, answer) SELECT batch_id, 'NO_ANSWER' FROM payout_batch_attempt",
    )
    .await;
    sender.ledger(Ledger::Grants);

    for _ in 0..2 {
        assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    }

    assert_eq!(sender.asked(), 1);
    assert_eq!(paid_to(&banking).await, []);
    assert_eq!(
        evidence(&banking, &body).await,
        ["NO_ANSWER", "NEVER_RECEIVED"]
    );
}

#[tokio::test]
async fn a_granted_batch_keeps_its_account_when_the_merchant_registers_another_meanwhile() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(2));
    let sender = Sender::gated(&banking, gate.clone()).await;
    let body = batch(5000);
    let change = async {
        gate.wait().await;
        register(&banking, "100-2").await;
        gate.wait().await;
    };

    let (status, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(sender.prepare(&body), change)
    })
    .await
    .unwrap();

    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        paid_to(&banking).await,
        [(key_of(&body), "100-1".to_owned(), 5000)]
    );
}

#[tokio::test]
async fn a_grant_that_waited_for_the_attempt_looks_again_before_it_sends() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(2));
    let sender = Sender::gated(&banking, gate.clone()).await;
    let body = batch(5000);
    let contrary = async {
        gate.wait().await;
        let mut tx = banking.database.begin().await.unwrap();
        sqlx::query("SELECT batch_id FROM payout_batch_attempt FOR UPDATE")
            .execute(&mut *tx)
            .await
            .unwrap();
        gate.wait().await;
        wait_for_claims(&mut tx, 1).await;
        sqlx::query("INSERT INTO payout_batch_bank_evidence (batch_id, answer) SELECT batch_id, 'CANCELLED' FROM payout_batch_attempt")
            .execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };

    let (status, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(sender.prepare(&body), contrary)
    })
    .await
    .unwrap();

    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(paid_to(&banking).await, []);
    assert_eq!(evidence(&banking, &body).await, ["CANCELLED"]);
}

#[tokio::test]
async fn a_send_whose_result_is_not_kept_leaves_nothing_at_the_bank_and_is_sent_once_later() {
    for (breaks, repairs) in [
        (
            "ALTER TABLE payout_batch_delivery ADD CONSTRAINT fails CHECK (false)",
            "ALTER TABLE payout_batch_delivery DROP CONSTRAINT fails",
        ),
        (
            "ALTER TABLE payout_batch_bank_evidence ADD CONSTRAINT fails CHECK (false)",
            "ALTER TABLE payout_batch_bank_evidence DROP CONSTRAINT fails",
        ),
    ] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let body = batch(5000);
        sql(&banking, breaks).await;
        assert_eq!(sender.prepare(&body).await, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(attempts(&banking).await.len(), 1);
        assert_eq!(paid_to(&banking).await, []);
        assert_eq!(evidence(&banking, &body).await, [""; 0]);
        sql(&banking, repairs).await;
        assert_eq!(sender.inquire(&body).await, StatusCode::ACCEPTED);
        assert_eq!(evidence(&banking, &body).await, ["NEVER_RECEIVED"]);

        for _ in 0..3 {
            assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
        }

        assert_eq!(sender.asked(), 2);
        assert_eq!(paid_to(&banking).await.len(), 1);
        assert_eq!(
            evidence(&banking, &body).await,
            ["NEVER_RECEIVED", "LANDED"]
        );
    }
}

#[tokio::test]
async fn a_booking_of_another_transfer_under_the_key_is_not_taken_for_the_batch() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(5000);
    sqlx::query(
        "INSERT INTO pretend_bank_received_transfer
           (request_id, bank_decision, money_moved, from_account, to_account, amount)
         VALUES ($1, 'ACCEPTED', true, $2, 'another-account', 5000)",
    )
    .bind(key_of(&body))
    .bind(banking_service::COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(sender.inquire(&body).await, StatusCode::CONFLICT);

    assert_eq!(sender.asked(), 0);
    assert_eq!(paid_to(&banking).await.len(), 1);
    assert_eq!(evidence(&banking, &body).await, [""; 0]);
    assert_eq!(queued(&banking).await, []);
}

#[tokio::test]
async fn an_attempt_or_a_look_that_fails_is_answered_so_before_the_ledger_is_asked() {
    for (breaks, repairs, kept) in [
        (
            "ALTER TABLE payout_batch_attempt ADD CONSTRAINT fails CHECK (false)",
            "ALTER TABLE payout_batch_attempt DROP CONSTRAINT fails",
            0,
        ),
        (
            "ALTER TABLE payout_batch_delivery RENAME COLUMN queued_at TO away",
            "ALTER TABLE payout_batch_delivery RENAME COLUMN away TO queued_at",
            0,
        ),
        (
            "ALTER TABLE payout_batch_bank_evidence RENAME COLUMN answer TO away",
            "ALTER TABLE payout_batch_bank_evidence RENAME COLUMN away TO answer",
            1,
        ),
        (
            "ALTER TABLE bank_statement_line RENAME TO away",
            "ALTER TABLE away RENAME TO bank_statement_line",
            1,
        ),
    ] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let body = batch(5000);
        sql(&banking, breaks).await;
        assert_eq!(sender.prepare(&body).await, StatusCode::SERVICE_UNAVAILABLE);
        sql(&banking, repairs).await;
        assert_eq!(attempts(&banking).await.len(), kept, "{breaks}");
        assert_eq!(sender.asked(), 0);
        assert_eq!(paid_to(&banking).await, []);

        assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

        assert_eq!(sender.asked(), 1);
        assert_eq!(paid_to(&banking).await.len(), 1);
    }
}
