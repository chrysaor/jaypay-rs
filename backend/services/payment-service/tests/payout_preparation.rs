mod support;

use payment_service::{
    Policy,
    failpoints::{SETTLEMENT_AFTER_ATTEMPT, SETTLEMENT_AFTER_RECORD},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, test_policy};

fn preparing() -> Policy {
    let mut policy = test_policy();
    policy.payouts.prepare_only = true;
    policy
}

async fn fixture() -> (Payment, String, i64, String, i64) {
    let service = Payment::start_with(Postgres::start().await, preparing()).await;
    let merchant = service.jaypay.merchant_with_account("bank", "500-1");
    let payment = service.paid(&merchant, 9700).await;
    let (incarnation, revision): (String, i64) =
        sqlx::query_as("SELECT incarnation::text, revision FROM payout_control")
            .fetch_one(service.money().database.pool())
            .await
            .unwrap();
    service.jaypay.with(|ledger| {
        ledger.payout_control = Some((incarnation.clone(), revision));
        ledger.preparation_status = Some(StatusCode::ACCEPTED);
    });
    (service, merchant, payment, incarnation, revision)
}

async fn unresolved(service: &Payment, payment: i64) {
    assert_eq!(service.status_of(payment).await, "PAID");
    assert!(service.payouts().await.is_empty());
    service.jaypay.with(|ledger| {
        assert!(ledger.asked.is_empty());
        assert!(ledger.inquired.is_empty());
        assert!(ledger.voids.is_empty());
        assert!(ledger.closings.is_empty());
        assert!(ledger.confirmed_payouts.is_empty());
    });
}

#[tokio::test]
async fn only_one_instance_prepares_the_posted_obligation_then_even_rollback_only_inquires() {
    let (service, merchant, payment, incarnation, revision) = fixture().await;
    let other = service.instance(preparing());
    let ((first, second), output) = support::logged(async {
        tokio::join!(
            service.payments.settle_paid_payments(),
            other.settle_paid_payments()
        )
    })
    .await;
    assert!(first.is_ok() && second.is_ok(), "{:?}", output.lines());
    let attempt = format!("settlement-{payment}");
    let expected = json!({
        "paymentId": payment.to_string(), "merchantId": merchant,
        "accountId": "1", "amount": 9700, "currency": "KRW", "attemptKey": attempt,
        "controlIncarnation": incarnation, "controlRevision": revision, "obligationRevision": revision
    });
    assert_eq!(service.jaypay.with(|l| l.preparations.clone()), [expected]);
    service.jaypay.with(|l| {
        l.preparation_inquiries.clear();
        l.accounts.clear();
        l.inquiry_status = Some(StatusCode::NOT_FOUND);
    });
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    service
        .jaypay
        .with(|l| l.inquiry_status = Some(StatusCode::CONFLICT));
    service
        .instance(preparing())
        .settle_paid_payments()
        .await
        .unwrap();
    let inquiry = json!({"attemptKey": attempt});
    service.jaypay.with(|l| {
        assert_eq!(l.preparations.len(), 1);
        assert_eq!(l.preparation_inquiries, [inquiry.clone(), inquiry]);
    });
    unresolved(&service, payment).await;
}

#[tokio::test]
async fn never_follows_a_redirect_with_the_preparation_body() {
    let (service, merchant, payment, _, _) = fixture().await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::TEMPORARY_REDIRECT));
    service.settle().await;
    assert!(service.jaypay.with(|l| l.preparation_inquiries.is_empty()));
    let another = service.paid(&merchant, 5000).await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::PERMANENT_REDIRECT));
    service.settle().await;
    service.jaypay.with(|l| {
        assert_eq!(l.preparations.len(), 2);
        assert_eq!(
            l.preparation_inquiries,
            [json!({"attemptKey": format!("settlement-{payment}")})]
        );
    });
    unresolved(&service, another).await;
}

#[tokio::test]
async fn refusal_or_uncertainty_never_restores_permission_even_after_the_switch_is_off() {
    for status in [
        Some(StatusCode::CONFLICT),
        Some(StatusCode::SERVICE_UNAVAILABLE),
        None,
    ] {
        let (service, _, payment, _, _) = fixture().await;
        service.jaypay.with(|l| l.preparation_status = status);
        service.settle().await;
        service
            .instance(test_policy())
            .settle_paid_payments()
            .await
            .unwrap();
        service.settle().await;
        assert_eq!(service.jaypay.with(|l| l.preparations.len()), 1);
        assert_eq!(service.jaypay.with(|l| l.preparation_inquiries.len()), 2);
        assert_eq!(service.jaypay.payout_records().len(), 1);
        unresolved(&service, payment).await;
    }
}

#[tokio::test]
async fn no_preparation_without_the_original_fence_debit_and_matching_registration() {
    let (service, _, payment, incarnation, revision) = fixture().await;
    for fence in [
        None,
        Some((uuid::Uuid::nil().to_string(), revision)),
        Some((uuid::Uuid::new_v4().to_string(), revision)),
        Some((incarnation.clone(), 0)),
        Some((incarnation.clone(), revision + 1)),
        Some((incarnation.clone(), revision - 1)),
    ] {
        service.jaypay.with(|l| l.payout_control = fence);
        service.settle().await;
    }
    service.jaypay.with(|l| {
        l.payout_control = Some((incarnation, revision));
        l.change_payout_reply = Some(|reply| reply["debitRequestId"] = Value::Null);
    });
    service.settle().await;
    service.jaypay.with(|l| {
        l.change_payout_reply = None;
        l.change_registration = Some(|account| account["membershipId"] = json!("999"));
    });
    service.settle().await;
    service.jaypay.with(|l| {
        l.change_registration = Some(|account| account["registeredBankAccountId"] = json!("01"))
    });
    service.settle().await;
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    assert!(service.jaypay.with(|l| l.preparations.is_empty()));
    unresolved(&service, payment).await;
    service.jaypay.with(|l| l.change_registration = None);
    service.settle().await;
    assert_eq!(service.jaypay.with(|l| l.preparations.len()), 1);
}

#[tokio::test]
async fn a_crash_after_posting_or_after_claim_does_not_reopen_the_legacy_sender() {
    for point in [SETTLEMENT_AFTER_RECORD, SETTLEMENT_AFTER_ATTEMPT] {
        let (service, _, payment, _, _) = fixture().await;
        let payments = service.payments.clone();
        fail_parallel::cfg(payments.failpoints(), point, "1*panic").unwrap();
        let interrupted = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
        assert!(interrupted.unwrap_err().is_panic());
        service
            .instance(test_policy())
            .settle_paid_payments()
            .await
            .unwrap();
        unresolved(&service, payment).await;
        assert_eq!(service.jaypay.with(|l| l.preparations.len()), 0);
        service
            .instance(preparing())
            .settle_paid_payments()
            .await
            .unwrap();
        if point == SETTLEMENT_AFTER_ATTEMPT {
            assert_eq!(service.jaypay.with(|l| l.preparations.len()), 0);
            assert_eq!(service.jaypay.with(|l| l.preparation_inquiries.len()), 2);
        } else {
            assert_eq!(service.jaypay.with(|l| l.preparations.len()), 1);
        }
        unresolved(&service, payment).await;
    }
}
