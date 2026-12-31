use reqwest::StatusCode;
use serde_json::{Value, json};
use support::new_member;

use super::{Batches, Caller, PRICE, Paid, support};

impl Batches {
    async fn recorded_of(
        &self,
        caller: &Caller,
        payment: &str,
        merchant: &str,
    ) -> (StatusCode, Value) {
        self.money
            .send_once(
                self.money
                    .client()
                    .get(format!(
                        "{}/ledger/payout-batches/recorded/{payment}?merchantId={merchant}",
                        caller.address
                    ))
                    .headers(caller.headers.clone()),
            )
            .await
    }

    async fn what_is_recorded(&self, paid: &Paid) -> Value {
        let (status, answer) = self
            .recorded_of(&self.payment, &paid.payment_id, &paid.merchant)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_says_that_nothing_is_recorded_for_a_payout_and_whether_that_can_still_change() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let paid = batches.paid(&new_member(), PRICE).await;

    assert_eq!(
        batches.what_is_recorded(&paid).await,
        json!({
            "paymentId": paid.payment_id, "nothingRecorded": true,
            "singleGrantsClosed": false, "payoutsStopped": false,
        })
    );
    batches.stopped_after_the_closure().await;
    assert_eq!(
        batches.what_is_recorded(&paid).await,
        json!({
            "paymentId": paid.payment_id, "nothingRecorded": true,
            "singleGrantsClosed": true, "payoutsStopped": true,
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_the_old_sender_recorded_is_not_nothing() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let paid = batches.recorded_the_old_way(&new_member()).await;
    batches.stopped_after_the_closure().await;

    assert_eq!(
        batches.what_is_recorded(&paid).await["nothingRecorded"],
        false
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_of_a_payout_without_its_obligation_is_not_nothing() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let paid = batches.paid(&new_member(), PRICE).await;
    let other = batches.recorded_the_old_way(&new_member()).await;
    sqlx::query(
        "UPDATE ledger_command SET business_id = $1 WHERE scope = 'PAYOUT' AND business_id = $2",
    )
    .bind(&paid.payment_id)
    .bind(&other.payment_id)
    .execute(batches.money.database.pool())
    .await
    .unwrap();

    assert_eq!(
        batches.what_is_recorded(&paid).await["nothingRecorded"],
        false
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_payment_service_reads_what_is_recorded_and_only_for_a_payment_and_a_merchant_with_numbers()
 {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let paid = batches.paid(&new_member(), PRICE).await;

    let (status, _) = batches
        .recorded_of(&batches.banking, &paid.payment_id, &paid.merchant)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (payment, merchant) in [
        ("0", paid.merchant.as_str()),
        ("one", &paid.merchant),
        (&paid.payment_id, "none"),
    ] {
        let (status, _) = batches
            .recorded_of(&batches.payment, payment, merchant)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payment} {merchant}");
    }
}
