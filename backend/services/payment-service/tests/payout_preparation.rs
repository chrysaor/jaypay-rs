mod support;

use jaypay_common::{http_client::HttpClient, metrics::Metrics};
use payment_service::{
    Policy,
    adapter::{money::MoneyService, persistence::PgStore},
    application::{Payouts, Wallet},
    failpoints::{
        SETTLEMENT_AFTER_ATTEMPT, SETTLEMENT_AFTER_RECORD, SETTLEMENT_AFTER_SETTLE,
        SETTLEMENT_BEFORE_SETTLE,
    },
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
    no_legacy_transfer(service).await;
}

async fn no_legacy_transfer(service: &Payment) {
    assert!(service.payouts().await.is_empty());
    service.jaypay.with(|ledger| {
        assert!(ledger.asked.is_empty());
        assert!(ledger.inquired.is_empty());
        assert!(ledger.voids.is_empty());
        assert!(ledger.closings.is_empty());
        assert!(ledger.confirmed_payouts.is_empty());
    });
}

async fn prepared() -> (Payment, i64, Value) {
    let (service, _, payment, _, _) = fixture().await;
    service.settle().await;
    let mut proof = service.jaypay.with(|ledger| ledger.preparations[0].clone());
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["transactionNumber"] = json!("101");
    proof["outcome"] = json!("CONFIRMED");
    (service, payment, proof)
}

#[tokio::test]
async fn a_confirmed_preparation_settles_once_even_with_two_instances_and_the_switch_off() {
    let (service, payment, mut proof) = prepared().await;
    service.jaypay.with(|ledger| {
        ledger.prepared_outcome = Some((StatusCode::OK, proof.clone()));
        ledger.accounts.clear();
    });
    let other = service.instance(test_policy());
    let ((), second) = tokio::join!(service.settle(), other.settle_paid_payments());
    second.unwrap();
    assert_eq!(service.status_of(payment).await, "SETTLED");
    let original = saved(&service).await;
    assert_eq!((original.0, original.1), (101, None));
    service.settle().await;
    assert_eq!(saved(&service).await, original);
    assert_eq!(service.status_of(payment).await, "SETTLED");
    service.jaypay.with(|ledger| {
        let query = json!({"paymentId": payment.to_string()});
        assert_eq!(
            ledger.outcome_queries,
            [query.clone(), query.clone(), query]
        );
        assert!(ledger.preparation_inquiries.is_empty());
        assert_eq!(ledger.preparations.len(), 1);
    });
    proof["outcome"] = json!("RETURNED");
    proof["returnNumber"] = json!("102");
    proof["transactionNumber"] = json!("103");
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof.clone())));
    service.settle().await;
    assert_eq!(saved(&service).await, original);
    proof["transactionNumber"] = json!("101");
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof)));
    let mut returns_only = test_policy();
    returns_only.payouts.unanswered_inquiries = std::time::Duration::ZERO;
    service
        .instance(returns_only)
        .settle_paid_payments()
        .await
        .unwrap();
    assert_eq!(saved(&service).await, (101, Some(102), original.2));
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.preparation_inquiries.is_empty())
    );
    no_legacy_transfer(&service).await;
}

#[tokio::test]
async fn silence_a_hold_a_redirect_and_mismatched_evidence_cannot_settle_a_preparation() {
    let (service, payment, proof) = prepared().await;
    service.jaypay.with(|ledger| {
        ledger.outcome_silent = true;
        ledger.prepared_outcome = Some((StatusCode::OK, proof.clone()));
    });
    service.settle().await;
    unresolved(&service, payment).await;
    service.jaypay.with(|ledger| ledger.outcome_silent = false);
    for status in [
        StatusCode::CONFLICT,
        StatusCode::TEMPORARY_REDIRECT,
        StatusCode::ACCEPTED,
    ] {
        service
            .jaypay
            .with(|ledger| ledger.prepared_outcome = Some((status, proof.clone())));
        service.settle().await;
        unresolved(&service, payment).await;
    }
    for (field, wrong) in [
        ("paymentId", json!((payment + 1).to_string())),
        ("merchantId", json!("99999")),
        ("accountId", json!("2")),
        ("accountId", json!("01")),
        ("attemptKey", json!(format!("settlement-{payment}-2"))),
        ("amount", json!(9701)),
        ("currency", json!("USD")),
        (
            "controlIncarnation",
            json!(uuid::Uuid::new_v4().to_string()),
        ),
        (
            "obligationRevision",
            json!(proof["obligationRevision"].as_i64().unwrap() + 1),
        ),
        ("transactionNumber", json!("0")),
        ("transactionNumber", json!("0101")),
        ("transactionNumber", json!("9223372036854775808")),
        ("outcome", json!("LANDED")),
        ("outcome", json!("RETURNED")),
        ("returnNumber", json!("102")),
        ("returnNumber", Value::Null),
    ] {
        let mut mismatch = proof.clone();
        mismatch[field] = wrong;
        service
            .jaypay
            .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, mismatch)));
        service.settle().await;
        unresolved(&service, payment).await;
    }
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.preparations.len(), 1);
        assert!(!ledger.preparation_inquiries.is_empty());
        ledger.prepared_outcome = Some((StatusCode::OK, proof));
    });
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    assert_eq!(service.status_of(payment).await, "SETTLED");
}

async fn saved(service: &Payment) -> (i64, Option<i64>, time::OffsetDateTime) {
    sqlx::query_as(
        "SELECT transaction_number, return_number, settled_at FROM payout_preparation JOIN payment USING (payment_id)"
    ).fetch_one(service.database.pool()).await.unwrap()
}

#[tokio::test]
async fn a_return_can_arrive_first_and_replays_and_crashes_never_erase_or_replace_it() {
    for point in [SETTLEMENT_BEFORE_SETTLE, SETTLEMENT_AFTER_SETTLE] {
        let (service, payment, confirmed) = prepared().await;
        let mut returned = confirmed.clone();
        returned["outcome"] = json!("RETURNED");
        for number in ["101", "0102", "0"] {
            returned["returnNumber"] = json!(number);
            service
                .jaypay
                .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, returned.clone())));
            service.settle().await;
            unresolved(&service, payment).await;
        }
        returned["returnNumber"] = json!("102");
        service
            .jaypay
            .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, returned.clone())));
        let payments = service.payments.clone();
        fail_parallel::cfg(payments.failpoints(), point, "1*panic").unwrap();
        let interrupted = tokio::spawn(async move { payments.settle_paid_payments().await }).await;
        assert!(interrupted.unwrap_err().is_panic());
        if point == SETTLEMENT_BEFORE_SETTLE {
            unresolved(&service, payment).await;
        } else {
            assert_eq!(service.status_of(payment).await, "SETTLED");
        }
        service
            .instance(test_policy())
            .settle_paid_payments()
            .await
            .unwrap();
        let original = saved(&service).await;
        assert_eq!((original.0, original.1), (101, Some(102)));
        let mut conflicting = returned.clone();
        conflicting["returnNumber"] = json!("103");
        let mut other = returned.clone();
        other["transactionNumber"] = json!("104");
        let wallet = MoneyService::new(
            HttpClient::direct(
                "payment-service",
                Metrics::default(),
                test_policy().request_timeout,
            )
            .unwrap(),
            service.jaypay.start().await,
        );
        let store = PgStore::new(
            service.database.clone(),
            Default::default(),
            Default::default(),
            Default::default(),
        );
        for reply in [confirmed, returned, conflicting, other] {
            service
                .jaypay
                .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, reply)));
            let replay = wallet.prepared_outcome(payment).await.unwrap();
            assert!(!store.record_prepared_outcome(&replay).await.unwrap());
            assert_eq!(service.status_of(payment).await, "SETTLED");
            assert_eq!(saved(&service).await, original);
        }
        assert!(store.claimed_preparations().await.unwrap().is_empty());
        no_legacy_transfer(&service).await;
    }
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
