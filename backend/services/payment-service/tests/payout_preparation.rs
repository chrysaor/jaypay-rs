mod support;

use jaypay_common::{http_client::HttpClient, metrics::Metrics};
use payment_service::{
    Policy,
    adapter::{money::MoneyService, persistence::PgStore},
    application::{Payouts, Wallet},
    domain::LedgerOutcome,
    failpoints::{
        SETTLEMENT_AFTER_ATTEMPT, SETTLEMENT_AFTER_RECORD, SETTLEMENT_AFTER_SETTLE,
        SETTLEMENT_BEFORE_SETTLE,
    },
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use support::{Payment, Postgres, test_policy};

fn preparing() -> Policy {
    let mut policy = test_policy();
    policy.payouts.prepare_only = true;
    policy
}

async fn fixture() -> (Payment, String, i64, String, i64) {
    let service = Payment::start_with(Postgres::start().await, preparing()).await;
    let merchant = service.merchant_with_account("bank", "500-1").await;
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

fn terms(payment: i64, merchant: &str, incarnation: &str, seen: i64, recorded: i64) -> Value {
    json!({
        "paymentId": payment.to_string(), "merchantId": merchant,
        "amount": 9700, "currency": "KRW",
        "attemptKey": format!("settlement-{payment}"),
        "controlIncarnation": incarnation, "controlRevision": seen, "obligationRevision": recorded
    })
}

fn asked(service: &Payment) -> (Vec<Value>, usize) {
    service
        .jaypay
        .with(|l| (l.preparations.clone(), l.preparation_inquiries.len()))
}

fn asked_of(service: &Payment, payment: i64) -> usize {
    let id = payment.to_string();
    service.jaypay.with(|l| {
        l.preparations
            .iter()
            .filter(|asked| asked["paymentId"] == id.as_str())
            .count()
    })
}

async fn revision_now(service: &Payment) -> i64 {
    service
        .money()
        .scalar("SELECT revision FROM payout_control")
        .await
}

async fn stop_every_payout(service: &Payment) {
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/settlement/payout-stop", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .json(&service.naming_the_stop(json!({
                    "reasonCode": "OTHER",
                    "reason": "The payouts are looked at before more leave",
                    "reference": "CASE-1073",
                }))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn lift_the_stop(service: &Payment) {
    let (status, answer) = service
        .lift(
            Some("manager-kim"),
            r#"{"reasonCode":"OTHER","reason":"The payouts were looked at"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn switch(service: &Payment, merchant: &str, status: &str) {
    let (answered, body) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            &format!(r#"{{"feeRateBasisPoints":300,"merchantStatus":"{status}"}}"#),
        )
        .await;
    assert_eq!(answered, StatusCode::OK, "{body}");
}

async fn unpaid_reasons(service: &Payment) -> Vec<(i64, String)> {
    let (status, body) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|waiting| {
            (
                waiting["paymentId"].as_i64().unwrap(),
                waiting["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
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
    proof["accountId"] = json!("1");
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
    let asked = service.jaypay.with(|ledger| ledger.outcome_queries.clone());
    assert!((1..=2).contains(&asked.len()), "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|query| *query == json!({"paymentId": payment.to_string()}))
    );
    service.settle().await;
    assert_eq!(saved(&service).await, original);
    assert_eq!(service.status_of(payment).await, "SETTLED");
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.outcome_queries, asked);
        assert!(ledger.preparation_inquiries.is_empty());
        assert_eq!(ledger.preparations.len(), 1);
    });
    proof["outcome"] = json!("RETURNED");
    proof["returnNumber"] = json!("102");
    proof["transactionNumber"] = json!("103");
    service.jaypay.with(|ledger| {
        ledger.prepared_outcome = Some((StatusCode::OK, proof.clone()));
        ledger.journals_the_return_of(payment);
    });
    service.settle().await;
    assert_eq!(saved(&service).await, original);
    assert_eq!(
        service.jaypay.with(|ledger| ledger.outcome_queries.len()),
        asked.len() + 1
    );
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
        ("accountId", json!("01")),
        ("accountId", json!("0")),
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
        assert_eq!(ledger.preparations.len(), 21);
        assert!(
            ledger
                .preparations
                .iter()
                .all(|asked| *asked == ledger.preparations[0])
        );
        assert!(ledger.preparation_inquiries.is_empty());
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
            let Some(LedgerOutcome::Moved(replay)) = wallet.prepared_outcome(payment).await else {
                panic!("The ledger answered no movement");
            };
            assert!(!store.record_prepared_outcome(&replay).await.unwrap());
            assert_eq!(service.status_of(payment).await, "SETTLED");
            assert_eq!(saved(&service).await, original);
        }
        assert!(store.claimed_preparations().await.unwrap().is_empty());
        no_legacy_transfer(&service).await;
    }
}

#[tokio::test]
async fn one_instance_claims_the_posted_obligation_and_only_one_with_the_switch_on_prepares_it_again()
 {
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
    let expected = terms(payment, &merchant, &incarnation, revision, revision);
    assert_eq!(asked(&service), (vec![expected.clone()], 0));
    service.jaypay.with(|l| {
        l.accounts.clear();
        l.inquiry_status = Some(StatusCode::NOT_FOUND);
    });
    service
        .instance(test_policy())
        .settle_paid_payments()
        .await
        .unwrap();
    assert_eq!(asked(&service), (vec![expected.clone()], 1));
    let inquiry = json!({"attemptKey": format!("settlement-{payment}")});
    assert_eq!(
        service.jaypay.with(|l| l.preparation_inquiries.clone()),
        [inquiry]
    );
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::CONFLICT));
    service
        .instance(preparing())
        .settle_paid_payments()
        .await
        .unwrap();
    assert_eq!(asked(&service), (vec![expected.clone(), expected], 1));
    unresolved(&service, payment).await;
}

#[tokio::test]
async fn two_instances_that_run_at_once_prepare_a_claimed_payout_again_with_the_same_terms() {
    let (service, merchant, payment, incarnation, revision) = fixture().await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::CONFLICT));
    service.settle().await;
    let other = service.instance(preparing());
    for round in 1..=3 {
        let (first, second) = tokio::join!(
            service.payments.settle_paid_payments(),
            other.settle_paid_payments()
        );
        assert!(first.is_ok() && second.is_ok());
        let expected = terms(payment, &merchant, &incarnation, revision, revision);
        assert_eq!(asked(&service), (vec![expected; 1 + 2 * round], 0));
    }
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation WHERE claimed_at IS NOT NULL")
            .await,
        1
    );
    unresolved(&service, payment).await;
}

#[tokio::test]
async fn never_follows_a_redirect_with_the_preparation_body() {
    let (service, merchant, payment, _, _) = fixture().await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::TEMPORARY_REDIRECT));
    service.settle().await;
    assert_eq!(asked(&service).0.len(), 1);
    let another = service.paid(&merchant, 5000).await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::PERMANENT_REDIRECT));
    service.settle().await;
    assert_eq!(asked_of(&service, payment), 2);
    assert_eq!(asked_of(&service, another), 1);
    assert_eq!(asked(&service).1, 0);
    unresolved(&service, payment).await;
    unresolved(&service, another).await;
}

#[tokio::test]
async fn a_refused_or_unanswered_preparation_is_sent_again_by_a_run_with_the_switch_on_only() {
    for status in [
        Some(StatusCode::CONFLICT),
        Some(StatusCode::SERVICE_UNAVAILABLE),
        None,
    ] {
        let (service, merchant, payment, incarnation, revision) = fixture().await;
        service.jaypay.with(|l| l.preparation_status = status);
        service.settle().await;
        let expected = terms(payment, &merchant, &incarnation, revision, revision);
        assert_eq!(asked(&service), (vec![expected.clone()], 0));
        service
            .instance(test_policy())
            .settle_paid_payments()
            .await
            .unwrap();
        assert_eq!(asked(&service), (vec![expected.clone()], 1));
        service.settle().await;
        assert_eq!(asked(&service), (vec![expected.clone(), expected], 1));
        assert_eq!(service.jaypay.payout_records().len(), 1);
        unresolved(&service, payment).await;
    }
}

#[tokio::test]
async fn a_payout_recorded_before_the_control_changed_is_prepared_under_the_revision_read_now() {
    let (service, merchant, payment, incarnation, recorded) = fixture().await;
    stop_every_payout(&service).await;
    service.settle().await;
    assert_eq!(asked(&service), (vec![], 0));
    lift_the_stop(&service).await;
    let now = revision_now(&service).await;
    assert!(now > recorded, "{now} {recorded}");
    service.settle().await;
    assert_eq!(
        asked(&service),
        (
            vec![terms(payment, &merchant, &incarnation, now, recorded)],
            0
        )
    );
    unresolved(&service, payment).await;
}

#[tokio::test]
async fn a_claimed_payout_waits_while_the_control_holds_it_and_is_prepared_again_once_it_does_not()
{
    let (service, merchant, payment, incarnation, recorded) = fixture().await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::CONFLICT));
    service.settle().await;
    let first = terms(payment, &merchant, &incarnation, recorded, recorded);
    assert_eq!(asked(&service), (vec![first.clone()], 0));
    stop_every_payout(&service).await;
    for run in 1..=2 {
        service.settle().await;
        assert_eq!(asked(&service), (vec![first.clone()], run));
    }
    lift_the_stop(&service).await;
    let lifted = revision_now(&service).await;
    assert!(lifted > recorded, "{lifted} {recorded}");
    let again = terms(payment, &merchant, &incarnation, lifted, recorded);
    service.settle().await;
    assert_eq!(asked(&service), (vec![first.clone(), again.clone()], 2));
    service.jaypay.with(|l| l.payout_control_unread = true);
    service.settle().await;
    assert_eq!(asked(&service), (vec![first.clone(), again.clone()], 3));
    service.jaypay.with(|l| l.payout_control_unread = false);
    switch(&service, &merchant, "SUSPENDED").await;
    service.settle().await;
    assert_eq!(asked(&service), (vec![first.clone(), again.clone()], 4));
    assert_eq!(
        unpaid_reasons(&service).await,
        [(payment, "PAYOUT_UNCONFIRMED".to_owned())]
    );
    switch(&service, &merchant, "ACTIVE").await;
    service.settle().await;
    let asked_before_the_outcome = (vec![first, again.clone(), again], 4);
    assert_eq!(asked(&service), asked_before_the_outcome);
    unresolved(&service, payment).await;
    let mut proof = asked_before_the_outcome.0[0].clone();
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["accountId"] = json!("1");
    proof["transactionNumber"] = json!("101");
    proof["outcome"] = json!("CONFIRMED");
    service
        .jaypay
        .with(|l| l.prepared_outcome = Some((StatusCode::OK, proof.clone())));
    for _ in 0..2 {
        service.settle().await;
        assert_eq!(service.status_of(payment).await, "SETTLED");
        assert_eq!(asked(&service), asked_before_the_outcome);
    }
    proof["outcome"] = json!("RETURNED");
    proof["returnNumber"] = json!("102");
    service.jaypay.with(|l| {
        l.prepared_outcome = Some((StatusCode::OK, proof));
        l.journals_the_return_of(payment);
    });
    for _ in 0..2 {
        service.settle().await;
        assert_eq!(asked(&service), asked_before_the_outcome);
    }
    assert_eq!(saved(&service).await.1, Some(102));
    no_legacy_transfer(&service).await;
}

#[tokio::test]
async fn the_outcome_of_a_payout_settles_it_whichever_account_banking_bound_it_to() {
    let (service, payment, mut proof) = prepared().await;
    assert_eq!(
        service
            .count("SELECT account_id FROM payout_preparation")
            .await,
        1
    );
    proof["accountId"] = json!("2");
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof)));
    service.settle().await;
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(saved(&service).await.0, 101);
    no_legacy_transfer(&service).await;
}

#[tokio::test]
async fn a_payout_is_prepared_again_on_its_terms_and_names_no_account_after_the_merchant_changed_it()
 {
    let (service, merchant, payment, incarnation, revision) = fixture().await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::CONFLICT));
    service.settle().await;
    let claimed = terms(payment, &merchant, &incarnation, revision, revision);
    assert_eq!(claimed.get("accountId"), None);
    service.jaypay.with(|l| {
        l.change_registration = Some(|account| account["registeredBankAccountId"] = json!("2"))
    });
    service.settle().await;
    assert_eq!(asked(&service), (vec![claimed.clone(); 2], 0));
    service
        .jaypay
        .with(|l| l.invalid_accounts.insert(merchant.clone()));
    service.settle().await;
    assert_eq!(asked(&service), (vec![claimed; 3], 0));
    assert_eq!(
        unpaid_reasons(&service).await,
        [(payment, "PAYOUT_UNCONFIRMED".to_owned())]
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE settlement_hold IS NOT NULL")
            .await,
        0
    );
    unresolved(&service, payment).await;
}

#[tokio::test]
async fn a_payout_banking_refuses_or_does_not_answer_keeps_no_other_from_being_prepared_again() {
    let (service, _, refused, _, _) = fixture().await;
    let unanswered = service
        .paid(&service.merchant_with_account("bank", "500-2").await, 9700)
        .await;
    let accepted = service
        .paid(&service.merchant_with_account("bank", "500-3").await, 9700)
        .await;
    service.settle().await;
    service.jaypay.with(|l| {
        l.preparations_refused.insert(refused.to_string());
        l.preparations_unanswered.insert(unanswered.to_string());
    });
    for run in 2..=3 {
        service.settle().await;
        for payment in [refused, unanswered, accepted] {
            assert_eq!(asked_of(&service, payment), run, "{payment}");
        }
    }
    for payment in [refused, unanswered, accepted] {
        unresolved(&service, payment).await;
    }
}

#[tokio::test]
async fn a_run_stops_preparing_again_once_its_time_is_spent_and_later_runs_reach_every_payout() {
    let (service, _, first, _, _) = fixture().await;
    let mut payments = vec![first];
    for number in ["500-2", "500-3"] {
        let merchant = service.merchant_with_account("bank", number).await;
        payments.push(service.paid(&merchant, 9700).await);
    }
    service.settle().await;
    assert_eq!(asked(&service).0.len(), 3);
    service
        .jaypay
        .with(|l| l.preparations_unanswered = payments.iter().map(i64::to_string).collect());
    let mut short = preparing();
    short.request_timeout = Duration::from_secs(1);
    short.payouts.unanswered_inquiries = Duration::from_millis(500);
    let hurried = service.instance(short);
    let mut runs = 0;
    while payments
        .iter()
        .any(|payment| asked_of(&service, *payment) < 2)
    {
        runs += 1;
        assert!(runs <= 60, "{:?}", asked(&service).0);
        hurried.settle_paid_payments().await.unwrap();
        assert_eq!(asked(&service).0.len(), 3 + runs);
    }
    for payment in payments {
        unresolved(&service, payment).await;
    }
}

#[tokio::test]
async fn a_payout_of_the_old_sender_is_never_prepared_and_a_prepared_one_never_sent_by_the_old() {
    let (service, _, legacy, _, _) = fixture().await;
    service
        .jaypay
        .with(|l| l.silent_accounts.insert("500-1".to_owned()));
    let old = service.instance(test_policy());
    old.settle_paid_payments().await.unwrap();
    assert_eq!(service.payouts().await.len(), 1);
    let sent = service.jaypay.with(|l| l.asked.clone());
    assert_eq!(sent.len(), 1);
    let merchant = service.merchant_with_account("bank", "500-2").await;
    let prepared = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|l| l.preparation_status = Some(StatusCode::CONFLICT));
    for run in 1..=3 {
        service.settle().await;
        old.settle_paid_payments().await.unwrap();
        assert_eq!(asked_of(&service, legacy), 0);
        assert_eq!(asked_of(&service, prepared), run);
        assert_eq!(asked(&service).1, run);
        assert_eq!(service.jaypay.with(|l| l.asked.clone()), sent);
    }
    assert_eq!(service.payouts().await.len(), 1);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        1
    );
    assert_eq!(service.status_of(legacy).await, "PAID");
    assert_eq!(service.status_of(prepared).await, "PAID");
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
async fn a_crash_after_posting_or_after_claim_leaves_the_payout_to_the_next_run_of_the_new_sender()
{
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
        let inquired = usize::from(point == SETTLEMENT_AFTER_ATTEMPT);
        assert_eq!(asked(&service).1, inquired);
        assert_eq!(asked_of(&service, payment), 1);
        service.settle().await;
        assert_eq!(asked_of(&service, payment), 2);
        assert_eq!(asked(&service).1, inquired);
        let (first, again) = service
            .jaypay
            .with(|l| (l.preparations[0].clone(), l.preparations[1].clone()));
        assert_eq!(first, again);
        assert_eq!(
            service
                .count("SELECT count(*) FROM payout_preparation WHERE claimed_at IS NOT NULL")
                .await,
            1
        );
        unresolved(&service, payment).await;
    }
}

#[tokio::test]
async fn a_payout_claimed_under_another_control_than_the_one_read_now_is_only_asked_about() {
    for claim in [
        "UPDATE payout_preparation SET control_incarnation = gen_random_uuid()",
        "UPDATE payout_preparation SET obligation_revision = obligation_revision + 1000",
    ] {
        let (service, merchant, payment, incarnation, revision) = fixture().await;
        service.settle().await;
        let claimed = vec![terms(payment, &merchant, &incarnation, revision, revision)];
        assert_eq!(asked(&service), (claimed.clone(), 0));
        sqlx::query(claim)
            .execute(service.database.pool())
            .await
            .unwrap();
        for run in 1..=2 {
            service.settle().await;
            assert_eq!(asked(&service), (claimed.clone(), run), "{claim}");
        }
        unresolved(&service, payment).await;
    }
}

fn closed_as(proof: &Value, outcome: &str) -> Value {
    let mut closed = proof.clone();
    closed["outcome"] = json!(outcome);
    closed
}

async fn open_claims(service: &Payment) -> i64 {
    service
        .count(
            "SELECT count(*) FROM payout_preparation WHERE claimed_at IS NOT NULL
             AND transaction_number IS NULL AND return_number IS NULL",
        )
        .await
}

#[tokio::test]
async fn a_payout_the_ledger_closed_is_asked_about_at_the_ledger_only_and_no_sender_sends_it() {
    for outcome in ["REFUSED", "CANCELLED"] {
        let (service, payment, proof) = prepared().await;
        let before = asked(&service);
        assert_eq!((before.0.len(), before.1), (1, 0));
        service.jaypay.with(|ledger| {
            ledger.prepared_outcome = Some((StatusCode::OK, closed_as(&proof, outcome)));
        });
        let old = service.instance(test_policy());
        for run in 1..=5 {
            service.settle().await;
            old.settle_paid_payments().await.unwrap();
            let (new, other) = (
                service.instance(preparing()),
                service.instance(test_policy()),
            );
            let (first, second) =
                tokio::join!(new.settle_paid_payments(), other.settle_paid_payments());
            first.unwrap();
            second.unwrap();
            assert_eq!(asked(&service), before, "{outcome} {run}");
            unresolved(&service, payment).await;
            assert_eq!(
                service.jaypay.with(|ledger| ledger.outcome_queries.len()),
                run * 4,
                "{outcome}"
            );
        }
        assert_eq!(open_claims(&service).await, 1);
        assert_eq!(
            unpaid_reasons(&service).await,
            [(payment, "PAYOUT_UNCONFIRMED".to_owned())]
        );
    }
}

#[tokio::test]
async fn a_closed_payout_of_a_merchant_that_is_no_longer_paid_is_not_asked_about_at_banking() {
    let (service, merchant, payment, _, _) = fixture().await;
    service.settle().await;
    let mut proof = service.jaypay.with(|ledger| ledger.preparations[0].clone());
    proof.as_object_mut().unwrap().remove("controlRevision");
    proof["accountId"] = json!("1");
    proof["transactionNumber"] = json!("101");
    switch(&service, &merchant, "SUSPENDED").await;
    service.settle().await;
    let before = asked(&service);
    assert_eq!((before.0.len(), before.1), (1, 1));
    service.jaypay.with(|ledger| {
        ledger.prepared_outcome = Some((StatusCode::OK, closed_as(&proof, "REFUSED")));
    });
    let old = service.instance(test_policy());
    for _ in 0..3 {
        service.settle().await;
        old.settle_paid_payments().await.unwrap();
        assert_eq!(asked(&service), before);
        unresolved(&service, payment).await;
    }
    switch(&service, &merchant, "ACTIVE").await;
    for _ in 0..3 {
        service.settle().await;
        old.settle_paid_payments().await.unwrap();
        assert_eq!(asked(&service), before);
        unresolved(&service, payment).await;
    }
    assert_eq!(open_claims(&service).await, 1);
}

#[tokio::test]
async fn a_closing_the_ledger_no_longer_answers_or_that_disagrees_is_taken_to_banking_again() {
    let (service, payment, proof) = prepared().await;
    let refused = closed_as(&proof, "REFUSED");
    let closes = |service: &Payment| {
        service
            .jaypay
            .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, refused.clone())));
    };
    let with = |field: &str, wrong: Value| {
        let mut answer = refused.clone();
        answer[field] = wrong;
        (StatusCode::OK, answer)
    };
    let mut sent = 1;
    for (status, answer) in [
        (StatusCode::CONFLICT, Value::Null),
        (StatusCode::ACCEPTED, refused.clone()),
        (StatusCode::TEMPORARY_REDIRECT, refused.clone()),
        with("outcome", json!("EXPIRED")),
        with("outcome", json!("refused")),
        with("outcome", json!("")),
        with("returnNumber", json!("102")),
        with("returnNumber", Value::Null),
        with("paymentId", json!((payment + 1).to_string())),
        with("merchantId", json!("99999")),
        with("amount", json!(9701)),
        with("currency", json!("USD")),
        with("attemptKey", json!(format!("settlement-{payment}-2"))),
        with(
            "controlIncarnation",
            json!(uuid::Uuid::new_v4().to_string()),
        ),
        with(
            "obligationRevision",
            json!(proof["obligationRevision"].as_i64().unwrap() + 1),
        ),
        with("transactionNumber", json!("0")),
        with("closedBy", json!("staff")),
    ] {
        closes(&service);
        service.settle().await;
        assert_eq!(asked(&service).0.len(), sent, "{answer}");
        service
            .jaypay
            .with(|ledger| ledger.prepared_outcome = Some((status, answer.clone())));
        service.settle().await;
        sent += 1;
        assert_eq!(asked(&service).0.len(), sent, "{status} {answer}");
        unresolved(&service, payment).await;
    }
    closes(&service);
    service.jaypay.with(|ledger| ledger.outcome_silent = true);
    service.settle().await;
    sent += 1;
    assert_eq!(asked(&service).0.len(), sent);
    service.jaypay.with(|ledger| ledger.outcome_silent = false);
    service.settle().await;
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.preparations.len(), sent);
        assert!(
            ledger
                .preparations
                .iter()
                .all(|asked| *asked == ledger.preparations[0])
        );
        assert!(ledger.preparation_inquiries.is_empty());
    });
    unresolved(&service, payment).await;
    assert_eq!(open_claims(&service).await, 1);
    service
        .jaypay
        .with(|ledger| ledger.prepared_outcome = Some((StatusCode::OK, proof)));
    service.settle().await;
    assert_eq!(service.status_of(payment).await, "SETTLED");
    assert_eq!(asked(&service).0.len(), sent);
}
