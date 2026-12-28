mod support;

use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::MerchantReconciliations,
    domain::{LedgerBooks, MerchantLedger, mismatches},
};
use reqwest::StatusCode;
use serde_json::json;
use support::{Payment, Postgres, test_policy};

#[tokio::test]
async fn one_prepared_settlement_matches_the_books_even_after_a_return() {
    let mut policy = test_policy();
    policy.payouts.prepare_only = true;
    let service = Payment::start_with(Postgres::start().await, policy).await;
    let merchant = service.merchant_with_account("bank", "500-1").await;
    let id = service.paid(&merchant, 9700).await;
    let (incarnation, revision): (String, i64) =
        sqlx::query_as("SELECT incarnation::text, revision FROM payout_control")
            .fetch_one(service.money().database.pool())
            .await
            .unwrap();
    service.jaypay.with(|ledger| {
        ledger.payout_control = Some((incarnation.clone(), revision));
        ledger.preparation_status = Some(StatusCode::ACCEPTED);
    });
    service.payments.settle_paid_payments().await.unwrap();
    let store = PgStore::new(
        service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
    );
    let mut receipt = json!({
        "paymentId":id.to_string(), "merchantId":merchant, "accountId":"1",
        "amount":9700, "currency":"KRW", "attemptKey":format!("settlement-{id}"),
        "controlIncarnation":incarnation, "obligationRevision":revision,
        "transactionNumber":"711", "outcome":"CONFIRMED"
    });
    for (state, returned) in [("PAID", false), ("SETTLED", false), ("SETTLED", true)] {
        if state == "SETTLED" {
            if returned {
                receipt["outcome"] = json!("RETURNED");
                receipt["returnNumber"] = json!("712");
            }
            service.jaypay.with(|ledger| {
                ledger.prepared_outcome = Some((StatusCode::OK, receipt.clone()));
                if returned {
                    ledger.journals_the_return_of(id);
                }
            });
            if !returned {
                let pool = service.database.pool();
                sqlx::query("ALTER TABLE payment ADD CONSTRAINT interrupt_settlement CHECK (payment_status <> 'SETTLED')")
                    .execute(pool).await.unwrap();
                assert!(service.payments.settle_paid_payments().await.is_err());
                let unchanged: bool = sqlx::query_scalar(
                    "SELECT payment_status = 'PAID' AND settled_at IS NULL
                         AND transaction_number IS NULL AND return_number IS NULL
                     FROM payment JOIN payout_preparation USING (payment_id) WHERE payment_id = $1",
                )
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap();
                assert!(unchanged);
                sqlx::query("ALTER TABLE payment DROP CONSTRAINT interrupt_settlement")
                    .execute(pool)
                    .await
                    .unwrap();
            }
            service.payments.settle_paid_payments().await.unwrap();
        }
        let response = service
            .send(
                service
                    .client()
                    .get(format!("{}/merchants/{merchant}/payments", service.service)),
            )
            .await;
        assert_eq!(response.0, StatusCode::OK);
        let row = &response.1["payments"][0];
        assert_eq!(row["paymentStatus"], state);
        if state == "PAID" {
            assert_eq!(row["unpaidReason"], "PAYOUT_UNCONFIRMED");
        }
        assert_eq!(row["payoutReturned"].as_bool().unwrap_or(false), returned);
        let held = if state == "PAID" || returned { 9700 } else { 0 };
        let mut ledger = LedgerBooks {
            fee_revenue: 300,
            ..Default::default()
        };
        ledger.merchants.insert(
            merchant.parse().unwrap(),
            MerchantLedger {
                open_payouts: held,
                confirmed_payouts: 9700 - held,
                ..Default::default()
            },
        );
        let books = store.payment_books(3).await.unwrap();
        assert_eq!(mismatches(&books, &ledger), vec![]);
        assert!(service.payouts().await.is_empty());
    }
}
