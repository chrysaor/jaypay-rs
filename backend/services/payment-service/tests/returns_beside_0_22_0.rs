mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, test_policy};

const CLAIM_OF_0_22_0: &str = "\
UPDATE payout_preparation p SET claimed_at = now(), account_id = $2, \
       control_incarnation = $3, obligation_revision = $4 \
FROM payment \
WHERE p.payment_id = $1 AND p.claimed_at IS NULL \
  AND payment.payment_id = p.payment_id AND payment.payment_status = 'PAID' \
  AND payment.payout_posted_at IS NOT NULL AND payment.payout_quote = $5 \
  AND payment.franchise_id = $6 AND payment.payout_owed - payment.payout_offset = $7 \
  AND NOT EXISTS (SELECT 1 FROM payout_payment WHERE payment_id = p.payment_id)";
const FOLLOWED_BY_0_22_0: &str =
    "SELECT payment_id FROM payout_preparation WHERE claimed_at IS NOT NULL ORDER BY random()";

async fn claimed_by_0_22_0(service: &Payment) -> (i64, Value) {
    let merchant = service.merchant_with_account("bank", "500-1").await;
    let payment = service.paid(&merchant, 9700).await;
    let (incarnation, revision): (uuid::Uuid, i64) =
        sqlx::query_as("SELECT incarnation, revision FROM payout_control")
            .fetch_one(service.money().database.pool())
            .await
            .unwrap();
    service.jaypay.with(|ledger| {
        ledger.payout_control = Some((incarnation.to_string(), revision));
        ledger.preparation_status = Some(StatusCode::ACCEPTED);
    });
    service.settle().await;
    let mut proof = service.jaypay.with(|ledger| ledger.preparations[0].clone());
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["accountId"] = json!("1");
    proof["transactionNumber"] = json!("101");
    proof["outcome"] = json!("CONFIRMED");

    sqlx::query(
        "UPDATE payout_preparation SET claimed_at = NULL, account_id = NULL, \
             control_incarnation = NULL, obligation_revision = NULL",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    let quote: i64 = service
        .count("SELECT payout_quote::bigint FROM payment")
        .await;
    let claimed = sqlx::query(CLAIM_OF_0_22_0)
        .bind(payment)
        .bind(1_i64)
        .bind(incarnation)
        .bind(revision)
        .bind(quote)
        .bind(merchant.parse::<i64>().unwrap())
        .bind(9700_i64)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(claimed.rows_affected(), 1);
    (payment, proof)
}

async fn followed_by_0_22_0(service: &Payment) -> Vec<i64> {
    sqlx::query_scalar(FOLLOWED_BY_0_22_0)
        .fetch_all(service.database.pool())
        .await
        .unwrap()
}

async fn saved(service: &Payment) -> (Option<i64>, Option<i64>) {
    sqlx::query_as("SELECT transaction_number, return_number FROM payout_preparation")
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_return_of_a_payout_0_22_0_claimed_is_recorded_once_while_0_22_0_follows_every_claim() {
    for returned_before_the_first_run in [false, true] {
        let mut preparing = test_policy();
        preparing.payouts.prepare_only = true;
        let service = Payment::start_with(Postgres::start().await, preparing).await;
        let (payment, mut proof) = claimed_by_0_22_0(&service).await;
        if !returned_before_the_first_run {
            service
                .jaypay
                .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof.clone())));
            service.settle().await;
            assert_eq!(saved(&service).await, (Some(101), None));
            assert_eq!(followed_by_0_22_0(&service).await, [payment]);
        }
        proof["outcome"] = json!("RETURNED");
        proof["returnNumber"] = json!("102");
        service.jaypay.with(|ledger| {
            ledger.prepared_outcome = Some((StatusCode::OK, proof));
            ledger.journals_the_return_of(payment);
        });
        for _ in 0..3 {
            assert_eq!(followed_by_0_22_0(&service).await, [payment]);
            service.settle().await;
            assert_eq!(saved(&service).await, (Some(101), Some(102)));
        }
        assert_eq!(service.status_of(payment).await, "SETTLED");
        assert!(service.payouts().await.is_empty());
    }
}
