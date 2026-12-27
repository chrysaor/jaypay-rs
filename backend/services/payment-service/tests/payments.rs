mod support;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use jaypay_common::metrics::Metrics;
use payment_service::{SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP, sweep_once};
use reqwest::StatusCode;
use serde_json::Value;
use support::{
    CONCURRENT_REQUESTS, Payment, TEST_SWEEP, admission_of, assert_default_error, business_number,
    error, id, logged, payment, request_id, status,
};
use tokio::sync::Barrier;

async fn concurrently<F, T>(payment: &Arc<Payment>, work: F) -> Vec<Option<Value>>
where
    F: Fn(Arc<Payment>, usize) -> T + Send + Sync + 'static,
    T: Future<Output = Option<Value>> + Send + 'static,
{
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));
    let turn = Arc::new(AtomicUsize::new(0));
    let work = Arc::new(work);
    let mut pending = Vec::new();
    for _ in 0..CONCURRENT_REQUESTS {
        let (payment, start, turn, work) =
            (payment.clone(), start.clone(), turn.clone(), work.clone());
        pending.push(tokio::spawn(async move {
            start.wait().await;
            let turn = turn.fetch_add(1, Ordering::SeqCst);
            work(payment, turn).await
        }));
    }
    let mut answers = Vec::new();
    for answer in pending {
        answers.push(answer.await);
    }
    answers.into_iter().map(Result::unwrap).collect()
}

async fn stored_status(payment: &Payment, request_id: &str) -> String {
    sqlx::query_scalar("SELECT payment_status FROM payment WHERE request_id = $1")
        .bind(request_id)
        .fetch_one(payment.database.pool())
        .await
        .unwrap()
}

async fn stored_id(payment: &Payment, request_id: &str) -> i64 {
    sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
        .bind(request_id)
        .fetch_one(payment.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn debits_the_payer_exactly_the_amount_and_charges_the_server_fee_rate() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;

    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;

    assert_eq!(status(&paid), "PAID");
    assert_eq!(paid["requestPrice"], 3000);
    assert_eq!(paid["feeRateBasisPoints"], 250);
    assert_eq!(paid["fee"], 75);
    assert_eq!(paid["payout"], 2925);
    assert_eq!(paid["requestMembershipId"], payer.as_str());
    assert_eq!(paid["franchiseId"], merchant.as_str());
    assert!(paid["approvedAt"].is_string(), "{paid}");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert!(
        service
            .jaypay
            .money_calls()
            .contains(&format!("payment-{}-decrease", id(&paid)))
    );
}

#[tokio::test]
async fn the_debit_names_the_merchant_and_the_fee_so_that_the_ledger_splits_the_price() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);

    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;

    let debits = service.jaypay.with(|ledger| ledger.debits.clone());
    assert_eq!(debits.len(), 1);
    assert_eq!(
        debits[0]["requestId"],
        format!("payment-{}-decrease", id(&paid))
    );
    assert_eq!(debits[0]["targetMembershipId"], payer.as_str());
    assert_eq!(debits[0]["merchantId"], merchant.as_str());
    assert_eq!(debits[0]["fee"], 75);
    assert_eq!(debits[0]["amount"], 3000);
}

async fn paid_out_and_not_confirmed(service: &Payment) -> i64 {
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let payer = service.jaypay.member_with_balance(10000);
    let payment_id = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await);
    service
        .jaypay
        .with(|ledger| ledger.confirmations_lost.insert(payment_id.to_string()));
    service.settle().await;
    assert_eq!(service.status_of(payment_id).await, "PAID");
    assert_eq!(
        service.payouts().await,
        [format!("settlement-{payment_id} 1 100-1 PAID")]
    );
    payment_id
}

#[tokio::test]
async fn finishing_a_payment_the_bank_paid_out_settles_it_once_without_recording_its_payout_again()
{
    let service = Payment::start().await;
    let payment_id = paid_out_and_not_confirmed(&service).await;

    let first = service.finish(payment_id).await;
    let second = service.finish(payment_id).await;

    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first.1["paymentId"], payment_id);
    assert_eq!(first.1["paymentStatus"], "SETTLED");
    assert_eq!(first.1["alreadySettled"], false);
    assert_eq!(second.0, StatusCode::OK, "{}", second.1);
    assert_eq!(second.1["paymentStatus"], "SETTLED");
    assert_eq!(second.1["alreadySettled"], true);
    assert_eq!(
        service.jaypay.payout_records(),
        vec![payment_id.to_string()]
    );
    assert_eq!(
        service.jaypay.confirmed_payouts(),
        vec![payment_id.to_string()]
    );
    assert_eq!(service.jaypay.sent(), ["100-1:2925 SUCCEEDED"]);
}

#[tokio::test]
async fn finishing_a_paid_payment_the_bank_has_not_paid_out_is_refused_and_changes_nothing() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payer = service.jaypay.member_with_balance(10000);
    let payment_id = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await);

    let (refused, answer) = service.finish(payment_id).await;

    assert_eq!(refused, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "PAYOUT_NOT_PAID");
    assert_eq!(
        answer["message"],
        "The bank has not paid this payment out, so only the settlement run settles it."
    );
    assert_eq!(service.status_of(payment_id).await, "PAID");
    assert!(service.payable_ids().await.contains(&payment_id));
    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
    assert_eq!(service.jaypay.confirmed_payouts(), Vec::<String>::new());
    assert_eq!(service.payouts().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_payout_the_ledger_did_not_confirm_leaves_the_payment_paid_until_the_settlement_comes_again()
 {
    let service = Payment::start().await;
    let payment_id = paid_out_and_not_confirmed(&service).await;
    service
        .jaypay
        .with(|ledger| ledger.confirmations_lost.insert(payment_id.to_string()));

    let (unconfirmed, answer) = service.finish(payment_id).await;

    assert_eq!(unconfirmed, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&answer), "PAYOUT_NOT_RECORDED");
    assert_eq!(
        answer["message"],
        "The ledger did not record the payout, so the payment stays paid. Send the same request again."
    );
    assert!(service.payable_ids().await.contains(&payment_id));
    assert_eq!(service.finish(payment_id).await.1["alreadySettled"], false);
    assert!(!service.payable_ids().await.contains(&payment_id));
    assert_eq!(
        service.jaypay.confirmed_payouts(),
        vec![payment_id.to_string()]
    );
}

#[tokio::test]
async fn a_payment_above_the_balance_fails_keeps_the_balance_and_is_recorded_as_failed() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(1000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");

    let failed = service.pay(&body).await;

    assert_eq!(status(&failed), "FAILED");
    assert_eq!(failed["approvedAt"], Value::Null);
    assert_eq!(service.jaypay.balance(&payer), 1000);
    assert_eq!(service.pay(&body).await, failed);
    assert!(!service.payable_ids().await.contains(&id(&failed)));
}

#[tokio::test]
async fn ignores_a_fee_rate_in_the_body() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;

    let paid = service
        .pay(&format!(
            r#"{{"requestId":"{}","requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":4000,"franchiseFeeRate":"-50","feeRateBasisPoints":0,"fee":0}}"#,
            request_id()
        ))
        .await;

    assert_eq!(paid["feeRateBasisPoints"], 250);
    assert_eq!(paid["fee"], 100);
    assert_eq!(paid["payout"], 3900);
}

#[tokio::test]
async fn refuses_a_merchant_that_is_not_a_valid_corporate_member() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let personal = service.jaypay.member_with_balance(0);
    let closed_corporate = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(closed_corporate.clone()));

    for merchant in [personal.as_str(), &closed_corporate, "not-a-number"] {
        let (refused, answer) = service
            .post(&payment(&request_id(), &payer, merchant, "1000"))
            .await;

        assert_eq!(refused, StatusCode::BAD_REQUEST, "{merchant}");
        assert_eq!(error(&answer), "INVALID_MERCHANT", "{merchant}");
        if merchant != "not-a-number" {
            assert_eq!(
                answer["message"],
                "The merchant is not a valid corporate member that was admitted as a merchant. A member is valid once it has registered a bank account.",
                "{merchant}"
            );
        }
    }
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
    assert_eq!(
        service
            .count(
                "SELECT count(*) FROM merchant \
                 WHERE merchant_id NOT IN (SELECT merchant_id FROM merchant_admission)"
            )
            .await,
        0
    );

    service
        .jaypay
        .with(|ledger| ledger.invalid.remove(&closed_corporate));
    let paid = service
        .pay(&payment(&request_id(), &payer, &closed_corporate, "1000"))
        .await;
    assert_eq!(status(&paid), "PAID");
}

#[tokio::test]
async fn a_payment_membership_service_fails_with_5xx_takes_nothing_and_the_repeat_pays_once() {
    for unconfirmed in ["payer", "merchant"] {
        let service = Payment::start().await;
        let payer = service.jaypay.member_with_balance(10000);
        let merchant = service.merchant().await;
        let request_id = request_id();
        let body = payment(&request_id, &payer, &merchant, "3000");
        let failing = if unconfirmed == "payer" {
            payer.clone()
        } else {
            merchant.clone()
        };
        service
            .jaypay
            .with(|ledger| ledger.membership_failing.insert(failing.clone()));

        let (during_the_outage, answer) = service.post(&body).await;

        assert_eq!(
            during_the_outage,
            StatusCode::SERVICE_UNAVAILABLE,
            "{unconfirmed}"
        );
        assert_eq!(error(&answer), "MEMBERSHIP_NOT_CONFIRMED");
        assert_eq!(service.jaypay.balance(&payer), 10000);

        service
            .jaypay
            .with(|ledger| ledger.membership_failing.remove(&failing));
        service.pay(&body).await;

        assert_eq!(service.jaypay.balance(&payer), 7000);
        assert_eq!(
            service.steps_and_outcomes(&request_id),
            ["PAYMENT_REQUESTED SUCCEEDED", "PAYER_DEBITED SUCCEEDED"]
        );
    }
}

#[tokio::test]
async fn refuses_a_payer_that_is_not_a_valid_member() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(payer.clone()));
    let merchant = service.merchant().await;
    let request_id = request_id();

    let (refused, answer) = service
        .post(&payment(&request_id, &payer, &merchant, "1000"))
        .await;

    assert_eq!(refused, StatusCode::BAD_REQUEST);
    assert_eq!(error(&answer), "INVALID_PAYER");
    assert_eq!(
        answer["message"],
        "The paying member does not exist or is not valid. A member is valid once it has registered a bank account."
    );
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
    assert_eq!(service.count("SELECT count(*) FROM merchant").await, 0);
    assert_eq!(service.jaypay.balance(&payer), 10000);
    let steps = service.flow_steps(&request_id);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["outcome"], "FAILED");
    assert_eq!(
        steps[0]["reason"],
        "The payer does not exist or is not valid"
    );

    service.jaypay.with(|ledger| ledger.invalid.remove(&payer));
    let paid = service
        .pay(&payment(&request_id, &payer, &merchant, "1000"))
        .await;
    assert_eq!(status(&paid), "PAID");
    assert_eq!(service.jaypay.balance(&payer), 9000);
}

#[tokio::test]
async fn refuses_an_amount_that_is_not_a_positive_whole_number_within_the_limit() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(20_000_000);
    let merchant = service.merchant().await;

    for (amount, expected) in [
        ("-1000", "INVALID_AMOUNT"),
        ("0", "INVALID_AMOUNT"),
        ("10000001", "INVALID_AMOUNT"),
        ("1.5", "INVALID_AMOUNT"),
        ("3000.0", "INVALID_AMOUNT"),
        ("1e3", "INVALID_AMOUNT"),
        ("\"1000\"", "INVALID_REQUEST"),
        ("\"ten\"", "INVALID_REQUEST"),
        ("null", "INVALID_AMOUNT"),
        ("9223372036854775808", "INVALID_AMOUNT"),
        ("true", "INVALID_REQUEST"),
    ] {
        let (refused, answer) = service
            .post(&payment(&request_id(), &payer, &merchant, amount))
            .await;

        assert_eq!(refused, StatusCode::BAD_REQUEST, "{amount}");
        assert_eq!(error(&answer), expected, "{amount}");
    }
    assert_eq!(service.jaypay.balance(&payer), 20_000_000);
    let (_, answer) = service
        .post(&payment(&request_id(), &payer, &merchant, "0"))
        .await;
    assert_eq!(
        answer["message"],
        "Send a requestPrice that is a whole number from 1 to 10000000."
    );
}

#[tokio::test]
async fn accepts_the_limit_itself() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000_000);
    let merchant = service.merchant().await;

    let paid = service
        .pay(&payment(&request_id(), &payer, &merchant, "10000000"))
        .await;

    assert_eq!(status(&paid), "PAID");
    assert_eq!(paid["fee"], 250_000);
    assert_eq!(service.jaypay.balance(&payer), 0);
}

#[tokio::test]
async fn refuses_a_payment_without_a_usable_request_id() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let merchant = service.merchant().await;

    for request_id in ["", r#""requestId":"","#, r#""requestId":"has spaces","#] {
        let (refused, answer) = service
            .post(&format!(
                r#"{{{request_id}"requestMembershipId":"{payer}","franchiseId":"{merchant}","requestPrice":1000}}"#
            ))
            .await;

        assert_eq!(refused, StatusCode::BAD_REQUEST, "{request_id}");
        assert_eq!(error(&answer), "INVALID_REQUEST_ID");
    }
    assert_eq!(service.jaypay.balance(&payer), 5000);
}

#[tokio::test]
async fn refuses_form_fields_so_another_site_cannot_submit_a_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let merchant = service.merchant().await;

    let (refused, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/payment/request", service.service))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(format!(
                    "requestId={}&requestMembershipId={payer}&franchiseId={merchant}&requestPrice=1000",
                    request_id()
                )),
        )
        .await;

    assert_eq!(refused, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_default_error(&answer, 415, "Unsupported Media Type", "/payment/request");
    assert_eq!(service.jaypay.balance(&payer), 5000);
}

#[tokio::test]
async fn refuses_a_body_that_is_not_the_json_it_documents() {
    let service = Payment::start().await;

    for body in ["", "not json", "[]", "null", r#"{"requestId":{}}"#] {
        let (refused, answer) = service.post(body).await;

        assert_eq!(refused, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error(&answer), "INVALID_REQUEST", "{body}");
        assert_eq!(
            answer["message"],
            "Send a JSON body with the fields this endpoint documents."
        );
    }
}

#[tokio::test]
async fn a_repeated_payment_debits_once_and_answers_with_the_first_result() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");

    let first = service.pay(&body).await;
    let second = service.pay(&body).await;
    let third = service.pay(&body).await;

    assert_eq!(second, first);
    assert_eq!(third, first);
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn concurrent_copies_of_one_payment_debit_once() {
    for _ in 0..3 {
        let service = Arc::new(Payment::start().await);
        let payer = service.jaypay.member_with_balance(10000);
        let merchant = service.merchant().await;
        let body = payment(&request_id(), &payer, &merchant, "3000");

        let results = concurrently(&service, move |service, _| {
            let body = body.clone();
            async move { Some(service.pay(&body).await) }
        })
        .await;

        let results: Vec<Value> = results.into_iter().flatten().collect();
        assert_eq!(results.len(), CONCURRENT_REQUESTS);
        assert!(results.iter().all(|result| *result == results[0]));
        assert_eq!(status(&results[0]), "PAID");
        assert_eq!(service.jaypay.balance(&payer), 7000);
        assert_eq!(service.count("SELECT count(*) FROM payment").await, 1);
    }
}

#[tokio::test]
async fn a_payment_whose_debit_answer_was_lost_finishes_on_the_repeat_after_the_parties_change() {
    for change in [
        "payer becomes invalid",
        "merchant becomes invalid",
        "merchant loses corp",
    ] {
        let service = Payment::start().await;
        let payer = service.jaypay.member_with_balance(10000);
        let merchant = service.merchant().await;
        let body = payment(&request_id(), &payer, &merchant, "3000");
        service
            .jaypay
            .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));

        let (lost, answer) = service.post(&body).await;
        service.jaypay.with(|ledger| match change {
            "payer becomes invalid" => ledger.invalid.insert(payer.clone()),
            "merchant becomes invalid" => ledger.invalid.insert(merchant.clone()),
            _ => ledger.corporate.remove(&merchant),
        });
        let repeat = service.pay(&body).await;

        assert_eq!(lost, StatusCode::SERVICE_UNAVAILABLE, "{change}");
        assert_eq!(error(&answer), "PAYMENT_NOT_CONFIRMED");
        assert_eq!(
            answer["message"],
            "The wallet did not confirm the payment. Send the same request again."
        );
        assert_eq!(status(&repeat), "PAID", "{change}");
        assert_eq!(service.pay(&body).await, repeat);
        assert_eq!(service.jaypay.balance(&payer), 7000);
        assert!(service.payable_ids().await.contains(&id(&repeat)));
    }
}

#[tokio::test]
async fn a_payment_whose_refused_debit_answer_was_lost_fails_on_the_repeat_and_keeps_the_balance() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(1000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");
    service
        .jaypay
        .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));

    assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(payer.clone()));
    let repeat = service.pay(&body).await;

    assert_eq!(status(&repeat), "FAILED");
    assert_eq!(service.jaypay.balance(&payer), 1000);
    assert!(!service.payable_ids().await.contains(&id(&repeat)));
}

#[tokio::test]
async fn a_debit_money_service_fails_with_5xx_takes_nothing_and_the_repeat_debits_once() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");
    service
        .jaypay
        .with(|ledger| ledger.fail_next_debit.insert(payer.clone()));

    let (failed, answer) = service.post(&body).await;

    assert_eq!(failed, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&answer), "PAYMENT_NOT_CONFIRMED");
    assert_eq!(service.jaypay.balance(&payer), 10000);

    let repeat = service.pay(&body).await;

    assert_eq!(status(&repeat), "PAID");
    assert_eq!(service.pay(&body).await, repeat);
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert!(service.payable_ids().await.contains(&id(&repeat)));
}

#[tokio::test]
async fn a_debit_that_meets_an_entry_the_ledger_cannot_post_is_voided_and_the_payment_fails_for_good()
 {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    let body = payment(&request_id, &payer, &merchant, "3000");
    service
        .jaypay
        .with(|ledger| ledger.debits_not_postable.insert(payer.clone()));

    let failed = service.pay(&body).await;
    service
        .jaypay
        .with(|ledger| ledger.debits_not_postable.remove(&payer));
    let repeat = service.pay(&body).await;
    service.sweep().await;

    assert_eq!(status(&failed), "FAILED", "{failed}");
    assert_eq!(status(&repeat), "FAILED", "{repeat}");
    assert_eq!(service.jaypay.balance(&payer), 10000);
    let (debits, voids) = service
        .jaypay
        .with(|ledger| (ledger.money_calls.len(), ledger.void_calls.len()));
    assert_eq!((debits, voids), (1, 1));
    assert_eq!(stored_status(&service, &request_id).await, "FAILED");
}

#[tokio::test]
async fn a_debit_the_ledger_applied_although_it_answered_the_defect_is_paid_once_its_void_says_so()
{
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");
    service.jaypay.with(|ledger| {
        ledger
            .debits_applied_then_not_postable
            .insert(payer.clone())
    });

    let paid = service.pay(&body).await;

    assert_eq!(status(&paid), "PAID", "{paid}");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert!(service.payable_ids().await.contains(&id(&paid)));
}

#[tokio::test]
async fn a_payment_requested_before_the_clock_of_the_database_stepped_back_is_paid_by_the_sweep() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .jaypay
        .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));
    assert_eq!(
        service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    service.clock_steps_back().await;

    service.sweep().await;

    assert_eq!(stored_status(&service, &request_id).await, "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
}

#[tokio::test]
async fn a_payment_whose_debit_answer_was_lost_is_paid_by_the_sweep_without_a_repeat() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .jaypay
        .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));
    assert_eq!(
        service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let ((), output) = logged(service.sweep()).await;

    assert_eq!(stored_status(&service, &request_id).await, "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    let payment_id = stored_id(&service, &request_id).await;
    assert!(service.payable_ids().await.contains(&payment_id));
    assert_eq!(
        service.steps_and_outcomes(&request_id),
        ["PAYMENT_REQUESTED SUCCEEDED", "PAYER_DEBITED SUCCEEDED"]
    );
    assert!(
        output.lines().iter().any(|line| line.contains("INFO")
            && line.contains(&format!("The sweep finished payment {payment_id} as PAID"))),
        "{:?}",
        output.lines()
    );
}

#[tokio::test]
async fn a_payment_whose_refused_debit_answer_was_lost_is_failed_by_the_sweep_and_keeps_the_balance()
 {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(1000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .jaypay
        .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));
    assert_eq!(
        service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );

    service.sweep().await;

    assert_eq!(stored_status(&service, &request_id).await, "FAILED");
    assert_eq!(service.jaypay.balance(&payer), 1000);
    assert!(
        !service
            .payable_ids()
            .await
            .contains(&stored_id(&service, &request_id).await)
    );
}

#[tokio::test]
async fn the_sweep_gives_up_after_its_attempts_with_an_error_and_a_repeat_still_finishes_the_payment()
 {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    let body = payment(&request_id, &payer, &merchant, "3000");
    service
        .jaypay
        .with(|ledger| ledger.money_silent.insert(payer.clone()));
    assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);
    let debit_id = format!(
        "payment-{}-decrease",
        stored_id(&service, &request_id).await
    );

    let ((), output) = logged(async {
        for _ in 0..5 {
            service.sweep().await;
        }
    })
    .await;

    let calls = service.jaypay.money_calls();
    assert_eq!(
        calls.iter().filter(|call| **call == debit_id).count(),
        1 + 3
    );
    assert_eq!(stored_status(&service, &request_id).await, "REQUESTED");
    assert_eq!(
        output
            .lines()
            .iter()
            .filter(|line| line.contains("ERROR") && line.contains(&debit_id))
            .count(),
        1,
        "{:?}",
        output.lines()
    );

    let metrics = Metrics::default();
    let given_up = metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP);
    sweep_once(&service.payments, &given_up).await;
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_payment_sweeps_given_up 1"),
        "{}",
        metrics.encode()
    );

    service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&payer));
    assert_eq!(status(&service.pay(&body).await), "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    sweep_once(&service.payments, &given_up).await;
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_payment_sweeps_given_up 0"),
        "{}",
        metrics.encode()
    );
}

#[tokio::test]
async fn a_last_sweep_whose_store_fails_logs_an_error_that_the_payment_may_stay_requested() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .jaypay
        .with(|ledger| ledger.money_silent.insert(payer.clone()));
    assert_eq!(
        service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    for _ in 1..TEST_SWEEP.attempts {
        service.sweep().await;
    }
    service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&payer));
    service.the_store_fails_the_next_status_change().await;
    let payment_id = stored_id(&service, &request_id).await;

    let (swept, output) = logged(service.payments.sweep()).await;

    assert!(swept.is_err());
    assert_eq!(stored_status(&service, &request_id).await, "REQUESTED");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    assert!(
        output.lines().iter().any(|line| line.contains("ERROR")
            && line.contains(&format!("Payment {payment_id} may stay REQUESTED"))
            && line.contains(&format!("payment-{payment_id}-decrease"))),
        "{:?}",
        output.lines()
    );
    assert_eq!(service.payments.given_up().await.ok(), Some(1));
}

#[tokio::test]
async fn sweeps_and_repeats_of_a_lost_payment_at_once_debit_it_once() {
    for _ in 0..5 {
        let service = Arc::new(Payment::start().await);
        let payer = service.jaypay.member_with_balance(10000);
        let merchant = service.merchant().await;
        let request_id = request_id();
        let body = payment(&request_id, &payer, &merchant, "3000");
        service
            .jaypay
            .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));
        assert_eq!(service.post(&body).await.0, StatusCode::SERVICE_UNAVAILABLE);

        let results = concurrently(&service, move |service, turn| {
            let body = body.clone();
            async move {
                if turn % 2 == 0 {
                    service.sweep().await;
                    return None;
                }
                Some(service.pay(&body).await)
            }
        })
        .await;

        let results: Vec<Value> = results.into_iter().flatten().collect();
        assert_eq!(results.len(), CONCURRENT_REQUESTS / 2);
        assert!(results.iter().all(|result| status(result) == "PAID"));
        assert_eq!(stored_status(&service, &request_id).await, "PAID");
        assert_eq!(service.jaypay.balance(&payer), 7000);
        assert_eq!(
            service.steps_and_outcomes(&request_id),
            ["PAYMENT_REQUESTED SUCCEEDED", "PAYER_DEBITED SUCCEEDED"]
        );
    }
}

#[tokio::test]
async fn refuses_a_request_id_reused_for_a_different_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .pay(&payment(&request_id, &payer, &merchant, "3000"))
        .await;

    let (reused, answer) = service
        .post(&payment(&request_id, &payer, &merchant, "4000"))
        .await;

    assert_eq!(reused, StatusCode::CONFLICT);
    assert_eq!(error(&answer), "REQUEST_ID_REUSED");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    let metrics = service.metrics().await;
    assert!(
        metrics.contains(
            "\njaypay_repeated_requests_total{request=\"PAYMENT\",answer=\"OTHER_CONTENT\"} 1\n"
        ),
        "{metrics}"
    );
    assert!(!metrics.contains("answer=\"SAME_REQUEST\""), "{metrics}");
}

#[tokio::test]
async fn counts_a_payment_sent_again_as_the_same_request() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let body = payment(&request_id(), &payer, &merchant, "3000");
    service.pay(&body).await;

    let again = service.pay(&body).await;

    assert_eq!(status(&again), "PAID");
    assert_eq!(service.jaypay.balance(&payer), 7000);
    let metrics = service.metrics().await;
    assert!(
        metrics.contains(
            "\njaypay_repeated_requests_total{request=\"PAYMENT\",answer=\"SAME_REQUEST\"} 1\n"
        ),
        "{metrics}"
    );
    assert!(!metrics.contains("answer=\"OTHER_CONTENT\""), "{metrics}");
}

#[tokio::test]
async fn lists_only_paid_payments_for_settlement() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(5000);
    let merchant = service.merchant_whose_account_banking_lost().await;
    let paid = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await);
    let failed = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await);
    let paid_out = service.merchant_with_account("jaybank", "100-1").await;
    let settled = id(&service
        .pay(&payment(&request_id(), &payer, &paid_out, "1000"))
        .await);
    service.settle().await;

    assert_eq!(service.status_of(settled).await, "SETTLED");
    assert_eq!(service.payable_ids().await, [paid]);
    assert_eq!(service.status_of(failed).await, "FAILED");
}

#[tokio::test]
async fn concurrent_settlements_of_one_payment_settle_it_once() {
    for _ in 0..3 {
        let service = Arc::new(Payment::start().await);
        let payment_id = paid_out_and_not_confirmed(&service).await;

        let results = concurrently(&service, move |service, _| async move {
            Some(service.finish(payment_id).await.1)
        })
        .await;

        let results: Vec<Value> = results.into_iter().flatten().collect();
        assert!(
            results
                .iter()
                .all(|result| result["paymentStatus"] == "SETTLED"),
            "{results:?}"
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| result["alreadySettled"] == false)
                .count(),
            1
        );
        assert_eq!(service.finish(payment_id).await.1["alreadySettled"], true);
        assert!(!service.payable_ids().await.contains(&payment_id));
    }
}

#[tokio::test]
async fn refuses_to_settle_a_failed_or_unknown_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(0);
    let merchant = service.merchant().await;
    let failed = id(&service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await);

    let (not_paid, not_paid_answer) = service.finish(failed).await;
    let (unknown, unknown_answer) = service.finish(999_999_999).await;
    let (unreadable, unreadable_answer) = service
        .post_json("/payment/finish-settlement", r#"{"paymentId":"one"}"#)
        .await;

    assert_eq!(not_paid, StatusCode::CONFLICT);
    assert_eq!(error(&not_paid_answer), "PAYMENT_NOT_PAID");
    assert_eq!(unknown, StatusCode::NOT_FOUND);
    assert_eq!(error(&unknown_answer), "PAYMENT_NOT_FOUND");
    assert_eq!(unreadable, StatusCode::BAD_REQUEST);
    assert_eq!(error(&unreadable_answer), "INVALID_PAYMENT_ID");
    assert_eq!(service.jaypay.payout_records(), Vec::<String>::new());
}

#[tokio::test]
async fn a_paid_payment_reports_its_request_and_its_debit_to_its_flow_under_its_request_id() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    let body = payment(&request_id, &payer, &merchant, "3000");

    service.pay(&body).await;
    service.pay(&body).await;

    let steps = service.flow_steps(&request_id);
    assert_eq!(
        service.steps_and_outcomes(&request_id),
        ["PAYMENT_REQUESTED SUCCEEDED", "PAYER_DEBITED SUCCEEDED"]
    );
    for step in steps {
        assert_eq!(step["flowType"], "PAYMENT");
        assert_eq!(step["service"], "payment-service");
        assert_eq!(step["membershipId"], payer.as_str());
        assert_eq!(step["amount"], 3000);
        assert_eq!(step["reason"], Value::Null);
    }
}

#[tokio::test]
async fn a_payment_above_the_balance_reports_the_refused_debit() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(1000);
    let merchant = service.merchant().await;
    let request_id = request_id();

    service
        .pay(&payment(&request_id, &payer, &merchant, "3000"))
        .await;

    let steps = service.flow_steps(&request_id);
    assert_eq!(
        service.steps_and_outcomes(&request_id),
        ["PAYMENT_REQUESTED SUCCEEDED", "PAYER_DEBITED FAILED"]
    );
    assert_eq!(
        steps[1]["reason"],
        "money-service refused to take the price from the payer's wallet"
    );
}

#[tokio::test]
async fn a_refused_merchant_reports_the_request_as_failed_with_the_reason() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let personal = service.jaypay.member_with_balance(0);
    let request_id = request_id();

    assert_eq!(
        service
            .post(&payment(&request_id, &payer, &personal, "1000"))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let steps = service.flow_steps(&request_id);
    assert_eq!(
        service.steps_and_outcomes(&request_id),
        ["PAYMENT_REQUESTED FAILED"]
    );
    assert_eq!(
        steps[0]["reason"],
        "The merchant does not exist, is not valid or is not a corporate member"
    );
    assert_eq!(steps[0]["membershipId"], payer.as_str());
    assert_eq!(steps[0]["amount"], 1000);
}

#[tokio::test]
async fn a_merchant_is_recorded_at_its_admission_with_the_server_fee_rate_and_switched_on() {
    let service = Payment::start().await;
    let merchant = service.jaypay.corporate_member();
    service
        .jaypay
        .registers_account(&merchant, "Shinhan", "110-222-333333");
    let (before, answer) = service.get(&format!("/merchants/{merchant}")).await;
    assert_eq!(before, StatusCode::NOT_FOUND);
    assert_eq!(error(&answer), "MERCHANT_NOT_FOUND");

    let (admitted, answer) = service.admit(&merchant, admission_of(&merchant)).await;
    assert_eq!(admitted, StatusCode::OK, "{answer}");

    let (found, mut recorded) = service.get(&format!("/merchants/{merchant}")).await;
    assert_eq!(found, StatusCode::OK);
    assert!(
        recorded
            .as_object_mut()
            .unwrap()
            .remove("admittedAt")
            .is_some_and(|at| at.is_string()),
        "{recorded}"
    );
    assert_eq!(
        recorded,
        serde_json::json!({
            "merchantId": merchant,
            "businessNumber": business_number(merchant.parse().unwrap()),
            "feeRateBasisPoints": 250,
            "merchantStatus": "ACTIVE",
            "suspendedAt": null,
            "suspensionReasonCode": null,
            "suspensionReason": null
        })
    );
}

#[tokio::test]
async fn a_payment_charges_the_fee_rate_of_its_merchant_and_keeps_the_rate_it_was_taken_at() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;

    let (changed, _) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":100,"merchantStatus":"ACTIVE"}"#,
        )
        .await;
    assert_eq!(changed, StatusCode::OK);
    let after = service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;

    assert_eq!(after["feeRateBasisPoints"], 100);
    assert_eq!(after["fee"], 30);
    assert_eq!(after["payout"], 2970);
    let (_, history) = service.get(&format!("/payment/history/{payer}")).await;
    let fees: Vec<i64> = history["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|payment| payment["fee"].as_i64().unwrap())
        .collect();
    assert_eq!(fees, [30, 75]);
}

#[tokio::test]
async fn a_switched_off_merchant_gets_no_payout_until_it_is_switched_on_again() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let other_merchant = service.merchant().await;
    let payment_id = id(&service
        .pay(&payment(
            &request_id(),
            &service.jaypay.member_with_balance(10000),
            &merchant,
            "3000",
        ))
        .await);
    let other_merchants_payment = id(&service
        .pay(&payment(
            &request_id(),
            &service.jaypay.member_with_balance(10000),
            &other_merchant,
            "3000",
        ))
        .await);

    let (switched_off, answer) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":250,"merchantStatus":"SUSPENDED"}"#,
        )
        .await;

    assert_eq!(switched_off, StatusCode::OK, "{answer}");
    assert_eq!(answer["merchantStatus"], "SUSPENDED");
    assert_eq!(service.payable_ids().await, [other_merchants_payment]);
    assert_eq!(service.status_of(payment_id).await, "PAID");

    service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":250,"merchantStatus":"ACTIVE"}"#,
        )
        .await;

    assert_eq!(
        service.payable_ids().await,
        [payment_id, other_merchants_payment]
    );
}

#[tokio::test]
async fn refuses_a_payment_to_a_switched_off_merchant_and_takes_nothing() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    assert_eq!(
        service
            .change_merchant(
                &format!("/merchants/{merchant}"),
                r#"{"feeRateBasisPoints":250,"merchantStatus":"SUSPENDED"}"#,
            )
            .await
            .0,
        StatusCode::OK
    );
    let request_id = request_id();

    let (refused, answer) = service
        .post(&payment(&request_id, &payer, &merchant, "1000"))
        .await;

    assert_eq!(refused, StatusCode::BAD_REQUEST);
    assert_eq!(error(&answer), "MERCHANT_SUSPENDED");
    assert_eq!(
        answer["message"],
        "The merchant is switched off and takes no payments."
    );
    assert_eq!(service.jaypay.balance(&payer), 10000);
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
    let steps = service.flow_steps(&request_id);
    assert_eq!(
        service.steps_and_outcomes(&request_id),
        ["PAYMENT_REQUESTED FAILED"]
    );
    assert_eq!(steps[0]["reason"], "The merchant is switched off");
}

#[tokio::test]
async fn changes_the_terms_only_of_an_admitted_merchant() {
    let service = Payment::start().await;
    let personal = service.jaypay.member_with_balance(0);
    let not_admitted = service.jaypay.corporate_member();
    let closed_corporate = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(closed_corporate.clone()));

    for member in [&personal, &not_admitted] {
        let (refused, answer) = service
            .change_merchant(
                &format!("/merchants/{member}"),
                r#"{"feeRateBasisPoints":250,"merchantStatus":"ACTIVE"}"#,
            )
            .await;

        assert_eq!(refused, StatusCode::NOT_FOUND);
        assert_eq!(error(&answer), "MERCHANT_NOT_FOUND");
        assert_eq!(answer["message"], "The merchantId names no merchant.");
        assert_eq!(
            service.get(&format!("/merchants/{member}")).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(service.count("SELECT count(*) FROM merchant").await, 1);
    assert_eq!(
        service
            .change_merchant(
                &format!("/merchants/{closed_corporate}"),
                r#"{"feeRateBasisPoints":250,"merchantStatus":"SUSPENDED"}"#,
            )
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn takes_a_fee_rate_of_ten_percent_as_the_highest() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;

    let (status, answer) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":1000,"merchantStatus":"ACTIVE"}"#,
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["feeRateBasisPoints"], 1000);
}

#[tokio::test]
async fn refuses_a_fee_rate_or_a_status_that_a_merchant_cannot_have() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;

    for (body, expected) in [
        (
            r#"{"feeRateBasisPoints":-1,"merchantStatus":"ACTIVE"}"#,
            "INVALID_FEE_RATE",
        ),
        (
            r#"{"feeRateBasisPoints":1001,"merchantStatus":"ACTIVE"}"#,
            "INVALID_FEE_RATE",
        ),
        (
            r#"{"feeRateBasisPoints":10000,"merchantStatus":"ACTIVE"}"#,
            "INVALID_FEE_RATE",
        ),
        (
            r#"{"feeRateBasisPoints":1.5,"merchantStatus":"ACTIVE"}"#,
            "INVALID_FEE_RATE",
        ),
        (r#"{"merchantStatus":"ACTIVE"}"#, "INVALID_FEE_RATE"),
        (
            r#"{"feeRateBasisPoints":250,"merchantStatus":"CLOSED"}"#,
            "INVALID_MERCHANT_STATUS",
        ),
        (r#"{"feeRateBasisPoints":250}"#, "INVALID_MERCHANT_STATUS"),
        (
            r#"{"feeRateBasisPoints":"ten","merchantStatus":"ACTIVE"}"#,
            "INVALID_REQUEST",
        ),
    ] {
        let (refused, answer) = service
            .change_merchant(&format!("/merchants/{merchant}"), body)
            .await;

        assert_eq!(refused, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error(&answer), expected, "{body}");
    }
    let (_, unchanged) = service.get(&format!("/merchants/{merchant}")).await;
    assert_eq!(unchanged["feeRateBasisPoints"], 250, "{unchanged}");
    assert_eq!(unchanged["merchantStatus"], "ACTIVE", "{unchanged}");
    assert_eq!(
        service
            .count("SELECT count(*) FROM merchant_term_change WHERE reason_code <> 'ENROLLED'")
            .await,
        0
    );
    let (refused, answer) = service
        .change_merchant(
            "/merchants/not-a-number",
            r#"{"feeRateBasisPoints":250,"merchantStatus":"ACTIVE"}"#,
        )
        .await;
    assert_eq!(refused, StatusCode::BAD_REQUEST);
    assert_eq!(error(&answer), "INVALID_MERCHANT_ID");
    assert_eq!(
        error(&service.get("/merchants/not-a-number").await.1),
        "INVALID_MERCHANT_ID"
    );
}

#[tokio::test]
async fn a_change_of_the_terms_of_a_merchant_asks_membership_service_nothing() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.membership_failing.insert(merchant.clone()));

    let (changed, answer) = service
        .change_merchant(
            &format!("/merchants/{merchant}"),
            r#"{"feeRateBasisPoints":120,"merchantStatus":"ACTIVE"}"#,
        )
        .await;

    assert_eq!(changed, StatusCode::OK, "{answer}");
    assert_eq!(answer["feeRateBasisPoints"], 120);
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.membership_calls.clone()),
        Vec::<String>::new()
    );
}
