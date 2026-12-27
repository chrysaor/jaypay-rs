mod support;

use std::{
    cell::RefCell,
    collections::HashMap,
    io::Write,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicUsize, Ordering},
    },
};

use jaypay_common::metrics::Metrics;
use remittance_service::{Gauges, sweep_once};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{CONCURRENT_REQUESTS, Remittance, error, id, request_id, status, to_bank, to_member};
use tokio::sync::Barrier;

const FLOW_OF_A_MEMBER_REMITTANCE: [&str; 3] = [
    "REMITTANCE_REQUESTED SUCCEEDED",
    "SENDER_DEBITED SUCCEEDED",
    "RECEIVER_CREDITED SUCCEEDED",
];

async fn concurrently(remittance: &Arc<Remittance>, body: &str, sweeps_too: bool) -> Vec<Value> {
    let start = Arc::new(Barrier::new(CONCURRENT_REQUESTS));
    let turn = Arc::new(AtomicUsize::new(0));
    let mut pending = Vec::new();
    for _ in 0..CONCURRENT_REQUESTS {
        let (remittance, start, turn, body) = (
            remittance.clone(),
            start.clone(),
            turn.clone(),
            body.to_owned(),
        );
        pending.push(tokio::spawn(async move {
            start.wait().await;
            if sweeps_too && turn.fetch_add(1, Ordering::SeqCst) % 2 == 0 {
                remittance.sweep().await;
                return None;
            }
            Some(remittance.remit(&body).await)
        }));
    }
    let mut answers = Vec::new();
    for answer in pending {
        answers.push(answer.await);
    }
    answers.into_iter().flat_map(Result::unwrap).collect()
}

#[tokio::test]
async fn lists_a_remittance_for_its_sender_and_its_receiver_and_for_nobody_else() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let remitted = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "5000"))
        .await;

    for member in [&sender, &receiver] {
        let history = remittance.history(member).await;
        let ids: Vec<&str> = history.as_array().unwrap().iter().map(id).collect();
        assert_eq!(ids, [id(&remitted)]);
    }
    let nobody = remittance.jaypay.member_with_balance(0);
    assert_eq!(remittance.history(&nobody).await, Value::Array(vec![]));
}

#[tokio::test]
async fn moves_the_same_amount_out_of_the_sender_and_into_the_receiver() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let receiver = remittance.jaypay.member_with_balance(1000);

    let remitted = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "5000"))
        .await;

    assert_eq!(status(&remitted), "COMPLETED");
    assert_eq!(remitted["fromMembershipId"], sender.as_str());
    assert_eq!(remitted["toMembershipId"], receiver.as_str());
    assert_eq!(remitted["remittanceType"], 0);
    assert_eq!(remitted["amount"], 5000);
    assert_eq!(remittance.jaypay.balance(&sender), 15000);
    assert_eq!(remittance.jaypay.balance(&receiver), 6000);
    let calls = remittance.jaypay.money_calls();
    let id = id(&remitted);
    assert!(
        calls.contains(&format!("remittance-{id}-decrease")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&format!("remittance-{id}-increase")),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_remittance_above_the_balance_fails_and_keeps_both_balances() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(3000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "5000");

    let remitted = remittance.remit(&body).await;

    assert_eq!(status(&remitted), "FAILED");
    assert_eq!(remittance.jaypay.balance(&sender), 3000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);
    assert!(
        !remittance
            .jaypay
            .money_calls()
            .contains(&format!("remittance-{}-increase", id(&remitted)))
    );
    assert_eq!(remittance.remit(&body).await, remitted);
}

#[tokio::test]
async fn refuses_an_amount_that_is_not_a_positive_whole_number_within_the_limit() {
    let remittance = Remittance::start().await;
    for (amount, refusal) in [
        ("-1000", "INVALID_AMOUNT"),
        ("0", "INVALID_AMOUNT"),
        ("10000001", "INVALID_AMOUNT"),
        ("1.5", "INVALID_AMOUNT"),
        ("\"ten\"", "INVALID_REQUEST"),
        ("null", "INVALID_AMOUNT"),
        ("9223372036854775808", "INVALID_AMOUNT"),
    ] {
        let sender = remittance.jaypay.member_with_balance(20_000_000);
        let receiver = remittance.jaypay.member_with_balance(0);

        let (code, refused) = remittance
            .post(&to_member(&request_id(), &sender, &receiver, amount))
            .await;

        assert_eq!(code, StatusCode::BAD_REQUEST, "{amount}: {refused}");
        assert_eq!(error(&refused), refusal, "{amount}");
        assert_eq!(remittance.jaypay.balance(&sender), 20_000_000);
        assert_eq!(remittance.jaypay.balance(&receiver), 0);
    }
}

#[tokio::test]
async fn accepts_the_limit_itself() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10_000_000);
    let receiver = remittance.jaypay.member_with_balance(0);

    let remitted = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "10000000"))
        .await;

    assert_eq!(status(&remitted), "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 0);
    assert_eq!(remittance.jaypay.balance(&receiver), 10_000_000);
}

#[tokio::test]
async fn a_remittance_membership_service_fails_with_5xx_takes_nothing_and_the_repeat_moves_the_money_once()
 {
    let remittance = Remittance::start().await;
    for unconfirmed_sender in [true, false] {
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        let request_id = request_id();
        let failing = if unconfirmed_sender {
            &sender
        } else {
            &receiver
        }
        .clone();
        remittance
            .jaypay
            .with(|ledger| ledger.membership_failing.insert(failing.clone()));

        let (code, during_the_outage) = remittance
            .post(&to_member(&request_id, &sender, &receiver, "4000"))
            .await;

        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{during_the_outage}");
        assert_eq!(error(&during_the_outage), "MEMBERSHIP_NOT_CONFIRMED");
        assert_eq!(remittance.jaypay.balance(&sender), 10000);

        remittance
            .jaypay
            .with(|ledger| ledger.membership_failing.remove(&failing));
        remittance
            .remit(&to_member(&request_id, &sender, &receiver, "4000"))
            .await;

        assert_eq!(remittance.jaypay.balance(&sender), 6000);
        assert_eq!(remittance.jaypay.balance(&receiver), 4000);
        assert_eq!(
            remittance.steps_and_outcomes(&request_id),
            FLOW_OF_A_MEMBER_REMITTANCE
        );
    }
}

#[tokio::test]
async fn refuses_a_remittance_to_the_sender_itself() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let calls = remittance.jaypay.money_calls().len();

    let (code, refused) = remittance
        .post(&to_member(&request_id(), &sender, &sender, "1000"))
        .await;

    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(error(&refused), "INVALID_RECEIVER");
    assert_eq!(remittance.jaypay.balance(&sender), 5000);
    assert_eq!(remittance.jaypay.money_calls().len(), calls);
}

#[tokio::test]
async fn refuses_a_receiver_that_is_not_a_valid_member() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let closed = remittance.jaypay.member_with_balance(0);
    let missing = remittance.jaypay.new_member_id();
    remittance.jaypay.with(|ledger| {
        ledger.invalid.insert(closed.clone());
        ledger.unknown.insert(missing.clone());
    });

    for receiver in [closed.as_str(), missing.as_str(), "not-a-number"] {
        let (code, refused) = remittance
            .post(&to_member(&request_id(), &sender, receiver, "1000"))
            .await;

        assert_eq!(code, StatusCode::BAD_REQUEST, "{receiver}");
        assert_eq!(error(&refused), "INVALID_RECEIVER", "{receiver}");
    }
    assert_eq!(remittance.jaypay.balance(&sender), 5000);
    assert_eq!(remittance.jaypay.balance(&closed), 0);
}

#[tokio::test]
async fn refuses_a_sender_that_is_not_a_valid_member() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(sender.clone()));
    let receiver = remittance.jaypay.member_with_balance(0);

    let (code, refused) = remittance
        .post(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;

    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(error(&refused), "INVALID_SENDER");
    assert_eq!(remittance.jaypay.balance(&sender), 5000);
}

#[tokio::test]
async fn refuses_a_remittance_without_a_usable_request_id() {
    let remittance = Remittance::start().await;
    for request_id in ["", r#""requestId":"","#, r#""requestId":"has spaces","#] {
        let sender = remittance.jaypay.member_with_balance(5000);
        let receiver = remittance.jaypay.member_with_balance(0);

        let (code, refused) = remittance
            .post(&format!(
                r#"{{{request_id}"fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":0,"amount":1000}}"#
            ))
            .await;

        assert_eq!(code, StatusCode::BAD_REQUEST, "{request_id}");
        assert_eq!(error(&refused), "INVALID_REQUEST_ID", "{request_id}");
        assert_eq!(remittance.jaypay.balance(&sender), 5000);
    }
}

#[tokio::test]
async fn refuses_an_unknown_remittance_type() {
    let remittance = Remittance::start().await;
    for (remittance_type, refusal) in [
        ("2", "INVALID_REMITTANCE_TYPE"),
        ("-1", "INVALID_REMITTANCE_TYPE"),
        ("null", "INVALID_REMITTANCE_TYPE"),
        ("\"bank\"", "INVALID_REQUEST"),
    ] {
        let sender = remittance.jaypay.member_with_balance(5000);
        let receiver = remittance.jaypay.member_with_balance(0);

        let (code, refused) = remittance
            .post(&format!(
                r#"{{"requestId":"{}","fromMembershipId":"{sender}","toMembershipId":"{receiver}","remittanceType":{remittance_type},"amount":1000}}"#,
                request_id()
            ))
            .await;

        assert_eq!(code, StatusCode::BAD_REQUEST, "{remittance_type}");
        assert_eq!(error(&refused), refusal, "{remittance_type}");
        assert_eq!(remittance.jaypay.balance(&sender), 5000);
    }
}

#[tokio::test]
async fn refuses_form_fields_so_another_site_cannot_submit_a_remittance() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);

    let (code, _) = remittance
        .send(
            remittance
                .client()
                .post(format!("{}/remittance/request", remittance.service))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(format!(
                    "requestId={}&fromMembershipId={sender}&toMembershipId={receiver}&remittanceType=0&amount=1000",
                    request_id()
                )),
        )
        .await;

    assert_eq!(code, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(remittance.jaypay.balance(&sender), 5000);
}

#[tokio::test]
async fn a_repeated_remittance_moves_the_money_once_and_answers_with_the_first_result() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "3000");

    let first = remittance.remit(&body).await;
    let second = remittance.remit(&body).await;
    let third = remittance.remit(&body).await;

    assert_eq!(second, first);
    assert_eq!(third, first);
    assert_eq!(remittance.jaypay.balance(&sender), 7000);
    assert_eq!(remittance.jaypay.balance(&receiver), 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_copies_of_one_remittance_move_the_money_once() {
    let remittance = Arc::new(Remittance::start().await);
    for _ in 0..3 {
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        let body = to_member(&request_id(), &sender, &receiver, "3000");

        let results = concurrently(&remittance, &body, false).await;

        assert!(
            results.iter().all(|result| *result == results[0]),
            "{results:?}"
        );
        assert_eq!(status(&results[0]), "COMPLETED");
        assert_eq!(remittance.jaypay.balance(&sender), 7000);
        assert_eq!(remittance.jaypay.balance(&receiver), 3000);
    }
}

#[tokio::test]
async fn refuses_a_request_id_reused_for_a_different_remittance() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    remittance
        .remit(&to_member(&request_id, &sender, &receiver, "3000"))
        .await;
    let other = remittance.jaypay.member_with_balance(0);

    for reused in [
        to_member(&request_id, &sender, &receiver, "4000"),
        to_member(&request_id, &sender, &other, "3000"),
        to_bank(
            &request_id,
            &sender,
            "Jay Bank",
            &format!("1002-{sender}"),
            "3000",
        ),
    ] {
        let (code, refused) = remittance.post(&reused).await;

        assert_eq!(code, StatusCode::CONFLICT, "{reused}");
        assert_eq!(error(&refused), "REQUEST_ID_REUSED");
    }
    assert_eq!(remittance.jaypay.balance(&sender), 7000);
    assert_eq!(remittance.jaypay.balance(&receiver), 3000);
    let metrics = remittance.metrics().await;
    assert!(
        metrics.contains(
            "\njaypay_repeated_requests_total{request=\"REMITTANCE\",answer=\"OTHER_CONTENT\"} 3\n"
        ),
        "{metrics}"
    );
    assert!(!metrics.contains("answer=\"SAME_REQUEST\""), "{metrics}");
}

#[tokio::test]
async fn a_credit_the_wallet_refuses_is_refunded_to_the_sender() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(500);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));

    let remitted = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "4000"))
        .await;

    assert_eq!(status(&remitted), "REFUNDED");
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 500);
    assert!(
        remittance
            .jaypay
            .money_calls()
            .contains(&format!("remittance-{}-refund", id(&remitted)))
    );
}

#[tokio::test]
async fn a_debit_without_an_answer_is_finished_by_the_same_request_again() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-decrease", 1);

    let (code, unconfirmed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{unconfirmed}");
    assert_eq!(error(&unconfirmed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);

    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
    let metrics = remittance.metrics().await;
    assert!(
        metrics.contains(
            "\njaypay_repeated_requests_total{request=\"REMITTANCE\",answer=\"SAME_REQUEST\"} 1\n"
        ),
        "{metrics}"
    );
}

#[tokio::test]
async fn a_credit_without_an_answer_is_finished_by_the_same_request_again() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-increase", 2);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_refund_without_an_answer_is_finished_by_the_same_request_again() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-refund", 1);

    let (code, unconfirmed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&unconfirmed), "REMITTANCE_NOT_CONFIRMED");
    let finished = remittance.remit(&body).await;
    assert_eq!(status(&finished), "REFUNDED");
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);
}

#[tokio::test]
async fn a_debit_money_service_fails_with_5xx_takes_nothing_and_the_repeat_moves_the_money_once() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.failing("-decrease", 1);

    let (code, failed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&failed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);

    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_debit_whose_answer_was_lost_completes_on_the_repeat_after_the_sender_spent_the_rest() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-decrease", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance
        .jaypay
        .with(|ledger| ledger.balances.insert(sender.clone(), 0));
    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 0);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_debit_whose_answer_was_lost_completes_on_the_repeat_after_the_sender_becomes_invalid() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-decrease", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(sender.clone()));
    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_debit_whose_answer_was_lost_is_refunded_on_the_repeat_after_the_receiver_becomes_invalid()
 {
    let remittance = Remittance::start().await;
    for sender_too in [false, true] {
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        let body = to_member(&request_id(), &sender, &receiver, "2500");
        remittance.jaypay.unanswered("-decrease", 1);

        assert_eq!(
            remittance.post(&body).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        remittance.jaypay.with(|ledger| {
            ledger.invalid.insert(receiver.clone());
            if sender_too {
                ledger.invalid.insert(sender.clone());
            }
        });
        let finished = remittance.remit(&body).await;

        assert_eq!(status(&finished), "REFUNDED", "sender too: {sender_too}");
        assert_eq!(remittance.remit(&body).await, finished);
        assert_eq!(remittance.jaypay.balance(&sender), 10000);
        assert_eq!(remittance.jaypay.balance(&receiver), 0);
    }
}

#[tokio::test]
async fn a_credit_money_service_fails_with_5xx_is_finished_by_the_same_request_again() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.failing("-increase", 1);

    let (code, failed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&failed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);

    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_credit_whose_answer_was_lost_completes_on_the_repeat_after_the_receiver_becomes_invalid()
{
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-increase", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(receiver.clone()));
    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_refund_money_service_fails_with_5xx_is_finished_by_the_same_request_again() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.failing("-refund", 1);

    let (code, failed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&failed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);

    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "REFUNDED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);
}

#[tokio::test]
async fn a_refund_money_service_failed_with_5xx_is_still_refunded_after_the_sender_becomes_invalid()
{
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.failing("-refund", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(sender.clone()));
    let (repeated, repeated_answer) = remittance.post(&body).await;
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.remove(&sender));
    let (after_valid_again, after_valid_again_answer) = remittance.post(&body).await;

    assert_eq!(repeated, StatusCode::OK, "{repeated_answer}");
    assert_eq!(
        after_valid_again,
        StatusCode::OK,
        "{after_valid_again_answer}"
    );
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
}

#[tokio::test]
async fn a_refund_whose_answer_was_lost_is_refunded_once_on_the_repeat_after_the_sender_becomes_invalid()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));
    let body = to_member(&request_id(), &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-refund", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(sender.clone()));
    let finished = remittance.remit(&body).await;

    assert_eq!(status(&finished), "REFUNDED");
    assert_eq!(remittance.remit(&body).await, finished);
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);
}

#[tokio::test]
async fn a_bank_remittance_debits_the_sender_and_sends_one_transfer() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");

    let remitted = remittance
        .remit(&to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &account,
            "7000",
        ))
        .await;

    assert_eq!(status(&remitted), "COMPLETED");
    assert_eq!(remitted["remittanceType"], 1);
    assert_eq!(remitted["toBankName"], "Jay Bank");
    assert_eq!(remitted["toBankAccountNumber"], account.as_str());
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    let transfers = remittance.jaypay.transfers_to(&account);
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["toBankName"], "Jay Bank");
    assert_eq!(transfers[0]["moneyAmount"], 7000);
}

#[tokio::test]
async fn a_bank_remittance_debits_the_sender_as_a_transfer_and_confirms_it_in_the_ledger_once_the_bank_confirms_it()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let receiver = remittance.jaypay.member_with_balance(0);

    let to_bank = remittance
        .remit(&to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &format!("1004-{sender}"),
            "7000",
        ))
        .await;
    let to_member = remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;

    let bank_debit = format!("remittance-{}-decrease", id(&to_bank));
    let member_debit = format!("remittance-{}-decrease", id(&to_member));
    remittance.jaypay.with(|ledger| {
        assert!(ledger.bank_transfer_debits.contains(&bank_debit));
        assert!(!ledger.bank_transfer_debits.contains(&member_debit));
    });
    let confirmed = remittance.jaypay.confirmed_transfers();
    assert_eq!(
        confirmed
            .iter()
            .filter(|debit| **debit == bank_debit)
            .count(),
        1
    );
    assert!(!confirmed.contains(&member_debit));
}

#[tokio::test]
async fn a_transfer_the_ledger_did_not_confirm_stays_transferring_and_the_repeat_confirms_it_without_sending_it_again()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1005-{sender}");
    let request_id = request_id();
    let body = to_bank(&request_id, &sender, "Jay Bank", &account, "7000");
    remittance
        .jaypay
        .with(|ledger| ledger.ledger_silent.insert(sender.clone()));

    let (code, unconfirmed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&unconfirmed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.stored_status(&request_id).await, "TRANSFERRING");
    let debit = format!(
        "remittance-{}-decrease",
        remittance.stored_remittance_id(&request_id).await
    );
    assert!(!remittance.jaypay.confirmed_transfers().contains(&debit));

    remittance
        .jaypay
        .with(|ledger| ledger.ledger_silent.remove(&sender));
    let retried = remittance.remit(&body).await;

    assert_eq!(status(&retried), "COMPLETED");
    assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
    let confirmed = remittance.jaypay.confirmed_transfers();
    assert_eq!(
        confirmed
            .iter()
            .filter(|confirmed| **confirmed == debit)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_transfer_the_bank_refuses_is_never_confirmed_in_the_ledger() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1006-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.clone()));

    let refused = remittance
        .remit(&to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &account,
            "7000",
        ))
        .await;

    assert!(
        !remittance
            .jaypay
            .confirmed_transfers()
            .contains(&format!("remittance-{}-decrease", id(&refused)))
    );
}

#[tokio::test]
async fn a_bank_remittance_leaves_the_source_account_to_the_banking_service() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1003-{sender}");

    remittance
        .remit(&to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &account,
            "7000",
        ))
        .await;

    let transfers = remittance.jaypay.transfers_to(&account);
    assert_eq!(transfers.len(), 1);
    assert!(transfers[0].get("fromBankName").is_none());
    assert!(transfers[0].get("fromBankAccountNumber").is_none());
}

#[tokio::test]
async fn a_bank_remittance_without_enough_money_sends_no_transfer() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(1000);
    let account = format!("1002-{sender}");

    let remitted = remittance
        .remit(&to_bank(
            &request_id(),
            &sender,
            "Jay Bank",
            &account,
            "7000",
        ))
        .await;

    assert_eq!(status(&remitted), "FAILED");
    assert_eq!(remittance.jaypay.balance(&sender), 1000);
    assert!(remittance.jaypay.transfers_to(&account).is_empty());
}

#[tokio::test]
async fn a_transfer_the_bank_refuses_is_refunded_to_the_sender() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.clone()));
    let body = to_bank(&request_id(), &sender, "Jay Bank", &account, "7000");

    let remitted = remittance.remit(&body).await;

    assert_eq!(status(&remitted), "REFUNDED");
    assert_eq!(remittance.jaypay.balance(&sender), 20000);
    assert_eq!(remittance.remit(&body).await, remitted);
    assert!(remittance.jaypay.transfers_to(&account).is_empty());
    assert_eq!(remittance.jaypay.asked_ids(&account).len(), 1);
}

#[tokio::test]
async fn a_transfer_whose_answer_was_lost_is_asked_about_on_the_repeat_and_lands_once_without_being_sent_again()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.clone()));
    let body = to_bank(&request_id(), &sender, "Jay Bank", &account, "7000");

    let (code, unanswered) = remittance.post(&body).await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&unanswered), "REMITTANCE_NOT_CONFIRMED");
    let retried = remittance.remit(&body).await;

    assert_eq!(status(&retried), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, retried);
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    let transfers = remittance.jaypay.transfers_to(&account);
    assert_eq!(transfers.len(), 1);
    assert_eq!(
        transfers[0]["requestId"],
        format!("remittance-{}-transfer", id(&retried))
    );
    assert_eq!(remittance.jaypay.asked_ids(&account).len(), 1);
}

#[tokio::test]
async fn a_transfer_banking_service_fails_with_5xx_sends_nothing_and_the_repeat_sends_it_once() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.failing_accounts.insert(account.clone()));
    let body = to_bank(&request_id(), &sender, "Jay Bank", &account, "7000");

    let (code, failed) = remittance.post(&body).await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error(&failed), "REMITTANCE_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    assert!(remittance.jaypay.transfers_to(&account).is_empty());

    remittance
        .jaypay
        .with(|ledger| ledger.failing_accounts.remove(&account));
    let retried = remittance.remit(&body).await;

    assert_eq!(status(&retried), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, retried);
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
}

#[tokio::test]
async fn a_transfer_whose_answer_was_lost_completes_on_the_repeat_after_the_bank_starts_refusing_the_account()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.clone()));
    let body = to_bank(&request_id(), &sender, "Jay Bank", &account, "7000");

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance.jaypay.with(|ledger| {
        ledger.silent_accounts.remove(&account);
        ledger.refused_accounts.insert(account.clone());
    });
    let retried = remittance.remit(&body).await;

    assert_eq!(status(&retried), "COMPLETED");
    assert_eq!(remittance.remit(&body).await, retried);
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_copies_of_one_bank_remittance_send_one_transfer() {
    let remittance = Arc::new(Remittance::start().await);
    for _ in 0..3 {
        let sender = remittance.jaypay.member_with_balance(20000);
        let account = format!("1002-{sender}");
        let body = to_bank(&request_id(), &sender, "Jay Bank", &account, "7000");

        let results = concurrently(&remittance, &body, false).await;

        assert_eq!(results.len(), CONCURRENT_REQUESTS);
        assert!(
            results.iter().all(|result| status(result) == "COMPLETED"),
            "{results:?}"
        );
        assert_eq!(status(&remittance.remit(&body).await), "COMPLETED");
        assert_eq!(remittance.jaypay.balance(&sender), 13000);
        assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
    }
}

#[tokio::test]
async fn a_remittance_whose_bank_account_banking_service_fails_to_check_takes_nothing_and_the_repeat_sends_the_money_once()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1003-{sender}");
    let request_id = request_id();
    remittance
        .jaypay
        .with(|ledger| ledger.unchecked_accounts.insert(account.clone()));

    let (code, during_the_outage) = remittance
        .post(&to_bank(&request_id, &sender, "Jay Bank", &account, "7000"))
        .await;

    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{during_the_outage}");
    assert_eq!(error(&during_the_outage), "BANK_ACCOUNT_NOT_CONFIRMED");
    assert_eq!(remittance.jaypay.balance(&sender), 20000);
    assert!(remittance.jaypay.transfers_to(&account).is_empty());

    remittance
        .jaypay
        .with(|ledger| ledger.unchecked_accounts.remove(&account));
    remittance
        .remit(&to_bank(&request_id, &sender, "Jay Bank", &account, "7000"))
        .await;

    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
}

#[tokio::test]
async fn refuses_a_bank_account_the_bank_does_not_know() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.invalid_accounts.insert(account.clone()));

    for body in [
        to_bank(&request_id(), &sender, "Jay Bank", &account, "7000"),
        to_bank(&request_id(), &sender, "", &account, "7000"),
        format!(
            r#"{{"requestId":"{}","fromMembershipId":"{sender}","remittanceType":1,"amount":7000}}"#,
            request_id()
        ),
    ] {
        let (code, refused) = remittance.post(&body).await;

        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error(&refused), "INVALID_BANK_ACCOUNT", "{body}");
    }
    assert_eq!(remittance.jaypay.balance(&sender), 20000);
    assert!(remittance.jaypay.transfers_to(&account).is_empty());
}

#[tokio::test]
async fn lists_the_remittances_a_member_sent_and_received_with_their_status() {
    let remittance = Remittance::start().await;
    let member = remittance.jaypay.member_with_balance(10000);
    let other = remittance.jaypay.member_with_balance(10000);
    let sent = remittance
        .remit(&to_member(&request_id(), &member, &other, "1000"))
        .await;
    let failed = remittance
        .remit(&to_member(&request_id(), &member, &other, "50000"))
        .await;
    let received = remittance
        .remit(&to_member(&request_id(), &other, &member, "2000"))
        .await;
    let somebody = remittance.jaypay.member_with_balance(0);
    remittance
        .remit(&to_member(&request_id(), &other, &somebody, "500"))
        .await;

    let history = remittance.history(&member).await;

    let statuses: HashMap<&str, &str> = history
        .as_array()
        .unwrap()
        .iter()
        .map(|remitted| (id(remitted), status(remitted)))
        .collect();
    assert_eq!(
        statuses,
        HashMap::from([
            (id(&sent), "COMPLETED"),
            (id(&failed), "FAILED"),
            (id(&received), "COMPLETED"),
        ])
    );
}

#[tokio::test]
async fn a_remittance_to_a_member_reports_each_step_to_its_flow_under_its_request_id() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();

    remittance
        .remit(&to_member(&request_id, &sender, &receiver, "4000"))
        .await;

    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        FLOW_OF_A_MEMBER_REMITTANCE
    );
    for step in remittance.flow_steps(&request_id) {
        assert_eq!(step["flowType"], "REMITTANCE");
        assert_eq!(step["service"], "remittance-service");
        assert_eq!(step["membershipId"], sender.as_str());
        assert_eq!(step["amount"], 4000);
    }
}

#[tokio::test]
async fn a_transfer_the_bank_refuses_reports_the_failure_and_the_refund_without_the_account() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    remittance
        .jaypay
        .with(|ledger| ledger.refused_accounts.insert(account.clone()));
    let request_id = request_id();

    remittance
        .remit(&to_bank(&request_id, &sender, "Jay Bank", &account, "7000"))
        .await;

    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        [
            "REMITTANCE_REQUESTED SUCCEEDED",
            "SENDER_DEBITED SUCCEEDED",
            "BANK_TRANSFERRED FAILED",
            "SENDER_REFUNDED SUCCEEDED"
        ]
    );
    let steps = remittance.flow_steps(&request_id);
    assert_eq!(steps[2]["reason"], "The bank refused the transfer");
    for step in steps {
        let text = step.to_string();
        assert!(
            !text.contains(&account) && !text.contains("Jay Bank"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_remittance_above_the_balance_reports_the_refused_debit() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(1000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();

    remittance
        .remit(&to_member(&request_id, &sender, &receiver, "5000"))
        .await;

    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        ["REMITTANCE_REQUESTED SUCCEEDED", "SENDER_DEBITED FAILED"]
    );
    assert_eq!(
        remittance.flow_steps(&request_id)[1]["reason"],
        "money-service refused to take the amount from the sender's wallet"
    );
}

#[tokio::test]
async fn a_refused_receiver_reports_the_request_as_failed_with_the_reason() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let closed = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(closed.clone()));
    let request_id = request_id();

    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &closed, "1000"))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let steps = remittance.flow_steps(&request_id);
    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        ["REMITTANCE_REQUESTED FAILED"]
    );
    assert_eq!(
        steps[0]["reason"],
        "The receiver does not exist or is not valid"
    );
    assert_eq!(steps[0]["membershipId"], sender.as_str());
}

#[tokio::test]
async fn a_debit_without_an_answer_reports_each_step_once_after_the_retry_finishes_it() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    let body = to_member(&request_id, &sender, &receiver, "2500");
    remittance.jaypay.unanswered("-decrease", 1);

    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance.remit(&body).await;
    remittance.remit(&body).await;

    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        FLOW_OF_A_MEMBER_REMITTANCE
    );
}

#[tokio::test]
async fn a_debit_requested_before_the_clock_of_the_database_stepped_back_is_completed_by_the_sweep()
{
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    remittance.jaypay.unanswered("-decrease", 1);
    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    remittance.clock_steps_back().await;

    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn a_debit_whose_answer_was_lost_is_completed_by_the_sweep_without_a_repeat() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    remittance.jaypay.unanswered("-decrease", 1);
    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(remittance.stored_status(&request_id).await, "REQUESTED");

    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
    assert_eq!(
        remittance.steps_and_outcomes(&request_id),
        FLOW_OF_A_MEMBER_REMITTANCE
    );
}

#[tokio::test]
async fn a_credit_without_an_answer_is_completed_by_the_sweep_without_a_repeat() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    remittance.jaypay.unanswered("-increase", 1);
    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(remittance.stored_status(&request_id).await, "DEBITED");

    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
}

#[tokio::test]
async fn the_money_that_went_out_twice_is_exactly_the_sum_of_the_remittances_named_refunded_but_paid()
 {
    let remittance = Remittance::start().await;
    let mut accounts = Vec::new();
    let mut senders = Vec::new();
    for (amount, the_bank_pays) in [(7000, true), (3000, false), (1500, true)] {
        let sender = remittance.jaypay.member_with_balance(20000);
        let account = format!("1002-{}", request_id());
        let asked = request_id();
        remittance.jaypay.with(|ledger| {
            ledger
                .accounts_the_bank_is_silent_about
                .insert(account.clone());
            ledger.cancels_unanswered = true;
        });
        remittance
            .jaypay
            .answers_inquiries_about(&account, "STILL_PROCESSING");
        remittance
            .post(&to_bank(
                &asked,
                &sender,
                "Jay Bank",
                &account,
                &amount.to_string(),
            ))
            .await;
        let id = remittance.stored_remittance_id(&asked).await;
        remittance.sweep().await;
        sqlx::query(
            "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours' \
             WHERE request_id = $1",
        )
        .bind(&asked)
        .execute(remittance.database.pool())
        .await
        .unwrap();
        let (closed, body) = remittance
            .send(
                remittance
                    .client()
                    .post(format!(
                        "{}/remittance/reviews/{id}/close-as-not-paid",
                        remittance.service
                    ))
                    .header("x-jaypay-staff", "operator-kim")
                    .json(&json!({ "reasonCode": "OTHER", "reason": "The bank does not answer", "reference": "CALL-1" })),
            )
            .await;
        assert_eq!(closed, StatusCode::OK, "{body}");
        if the_bank_pays {
            remittance
                .jaypay
                .answers_inquiries_about(&account, "APPLIED");
        }
        accounts.push((account, amount));
        senders.push(sender);
    }

    remittance.sweep().await;

    let landed: i64 = accounts
        .iter()
        .map(|(account, amount)| {
            amount * i64::try_from(remittance.jaypay.transfers_to(account).len()).unwrap()
        })
        .sum();
    let refunded_to_the_senders = senders
        .iter()
        .all(|sender| remittance.jaypay.balance(sender) == 20000);
    let named: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(amount), 0)::bigint FROM remittance \
         WHERE remittance_status = 'REFUNDED' AND paid_after_refund",
    )
    .fetch_one(remittance.database.pool())
    .await
    .unwrap();
    assert!(refunded_to_the_senders);
    assert_eq!(landed, 8500);
    assert_eq!(named, landed);
}

#[tokio::test]
async fn a_transfer_the_bank_did_not_confirm_is_completed_by_the_sweep_after_an_inquiry_and_lands_once()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(20000);
    let account = format!("1002-{sender}");
    let request_id = request_id();
    remittance
        .jaypay
        .with(|ledger| ledger.silent_accounts.insert(account.clone()));
    assert_eq!(
        remittance
            .post(&to_bank(&request_id, &sender, "Jay Bank", &account, "7000"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );

    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 13000);
    let transfer_id = format!(
        "remittance-{}-transfer",
        remittance.stored_remittance_id(&request_id).await
    );
    let transfers = remittance.jaypay.transfers_to(&account);
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["requestId"], transfer_id.as_str());
    assert_eq!(
        remittance.jaypay.asked_ids(&account),
        std::slice::from_ref(&transfer_id)
    );
    assert_eq!(remittance.jaypay.inquired(&transfer_id), 1);
}

#[tokio::test]
async fn a_refund_money_service_failed_with_5xx_is_refunded_by_the_sweep_without_a_repeat() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(receiver.clone()));
    let request_id = request_id();
    remittance.jaypay.failing("-refund", 1);
    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(remittance.stored_status(&request_id).await, "REFUNDING");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);

    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "REFUNDED");
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
    assert_eq!(remittance.jaypay.balance(&receiver), 0);
}

#[tokio::test]
async fn a_refund_that_a_money_service_without_the_refund_endpoint_did_not_take_is_refunded_by_the_sweep_after_the_upgrade()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance.jaypay.with(|ledger| {
        ledger.credit_refused.insert(receiver.clone());
        ledger.refund_unknown.insert(sender.clone());
    });
    let request_id = request_id();
    assert_eq!(
        remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );

    remittance.sweep().await;
    assert_eq!(remittance.stored_status(&request_id).await, "REFUNDING");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    remittance
        .jaypay
        .with(|ledger| ledger.refund_unknown.remove(&sender));
    remittance.sweep().await;

    assert_eq!(remittance.stored_status(&request_id).await, "REFUNDED");
    assert_eq!(remittance.jaypay.balance(&sender), 10000);
}

thread_local! {
    static CAPTURING: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

static ONE_SUBSCRIBER: Once = Once::new();

struct WriterOfThisThread;

impl Write for WriterOfThisThread {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        CAPTURING.with(|capturing| {
            if let Some(output) = capturing.borrow_mut().as_mut() {
                output.write_all(bytes)?;
            }
            Ok(bytes.len())
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_sweep_gives_up_after_its_attempts_with_one_error_and_a_repeat_still_finishes_the_remittance()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    let request_id = request_id();
    let body = to_member(&request_id, &sender, &receiver, "2500");
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.insert(sender.clone()));
    assert_eq!(
        remittance.post(&body).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let remittance_id = remittance.stored_remittance_id(&request_id).await;
    let debit_id = format!("remittance-{remittance_id}-decrease");
    let output = Captured::default();
    ONE_SUBSCRIBER.call_once(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_writer(|| WriterOfThisThread)
                .finish(),
        )
        .unwrap();
    });
    CAPTURING.with(|capturing| capturing.replace(Some(output.clone())));
    for _ in 0..5 {
        remittance.sweep().await;
    }
    CAPTURING.with(|capturing| capturing.take());

    let calls = remittance.jaypay.money_calls();
    assert_eq!(
        calls.iter().filter(|call| **call == debit_id).count(),
        1 + 3
    );
    assert_eq!(remittance.stored_status(&request_id).await, "REQUESTED");
    let logged = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert_eq!(
        logged
            .lines()
            .filter(|line| line.contains("ERROR") && line.contains(&remittance_id))
            .count(),
        1,
        "{logged}"
    );

    let metrics = Metrics::default();
    let gauges = Gauges::of(&metrics);
    sweep_once(&remittance.remittances, &gauges).await;
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_remittance_sweeps_given_up 1"),
        "{}",
        metrics.encode()
    );

    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&sender));
    assert_eq!(status(&remittance.remit(&body).await), "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&sender), 7500);
    assert_eq!(remittance.jaypay.balance(&receiver), 2500);
    sweep_once(&remittance.remittances, &gauges).await;
    assert!(
        metrics
            .encode()
            .lines()
            .any(|line| line == "jaypay_remittance_sweeps_given_up 0"),
        "{}",
        metrics.encode()
    );
}

#[tokio::test]
async fn the_sweep_leaves_finished_remittances_alone() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let refusing = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.credit_refused.insert(refusing.clone()));
    let mut finished = Vec::new();
    for (receiver, amount) in [
        (remittance.jaypay.member_with_balance(0), "1000"),
        (remittance.jaypay.member_with_balance(0), "50000"),
        (refusing.clone(), "1000"),
    ] {
        let remitted = remittance
            .remit(&to_member(&request_id(), &sender, &receiver, amount))
            .await;
        finished.push(id(&remitted).to_owned());
    }
    let calls = remittance.jaypay.money_calls().len();

    remittance.sweep().await;

    let after = remittance.jaypay.money_calls();
    assert!(
        after[calls..]
            .iter()
            .all(|call| finished.iter().all(|id| !call.contains(id.as_str()))),
        "{after:?}"
    );
    assert_eq!(remittance.jaypay.balance(&sender), 9000);
}

#[tokio::test(flavor = "multi_thread")]
async fn sweeps_and_repeats_of_a_lost_debit_at_once_move_the_money_once() {
    let remittance = Arc::new(Remittance::start().await);
    for _ in 0..5 {
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        let request_id = request_id();
        let body = to_member(&request_id, &sender, &receiver, "2500");
        remittance.jaypay.unanswered("-decrease", 1);
        assert_eq!(
            remittance.post(&body).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );

        let repeats = concurrently(&remittance, &body, true).await;

        assert_eq!(repeats.len(), CONCURRENT_REQUESTS / 2);
        assert!(repeats.iter().all(|result| status(result) == "COMPLETED"));
        assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
        assert_eq!(remittance.jaypay.balance(&sender), 7500);
        assert_eq!(remittance.jaypay.balance(&receiver), 2500);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sweeps_and_repeats_of_an_unconfirmed_transfer_at_once_land_it_once() {
    let remittance = Arc::new(Remittance::start().await);
    for _ in 0..5 {
        let sender = remittance.jaypay.member_with_balance(20000);
        let account = format!("1002-{sender}");
        let request_id = request_id();
        let body = to_bank(&request_id, &sender, "Jay Bank", &account, "7000");
        remittance
            .jaypay
            .with(|ledger| ledger.silent_accounts.insert(account.clone()));
        assert_eq!(
            remittance.post(&body).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        remittance
            .jaypay
            .with(|ledger| ledger.silent_accounts.remove(&account));

        let repeats = concurrently(&remittance, &body, true).await;

        assert_eq!(repeats.len(), CONCURRENT_REQUESTS / 2);
        assert!(repeats.iter().all(|result| status(result) == "COMPLETED"));
        assert_eq!(remittance.stored_status(&request_id).await, "COMPLETED");
        assert_eq!(remittance.jaypay.balance(&sender), 13000);
        assert_eq!(remittance.jaypay.transfers_to(&account).len(), 1);
        let mut asked = remittance.jaypay.asked_ids(&account);
        asked.sort();
        asked.dedup();
        assert_eq!(asked.len(), 1);
    }
}

#[tokio::test]
async fn a_member_who_registered_no_bank_account_neither_sends_nor_receives_until_one_is_registered()
 {
    let remittance = Remittance::start().await;
    let member = remittance.jaypay.member_with_balance(5000);
    let new = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.invalid.insert(new.clone()));
    let calls = remittance.jaypay.money_calls().len();
    let asked = [
        (
            to_member(&request_id(), &member, &new, "1000"),
            "INVALID_RECEIVER",
            "The receiving member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
        (
            to_member(&request_id(), &new, &member, "1000"),
            "INVALID_SENDER",
            "The sending member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
        (
            to_bank(&request_id(), &new, "Jay Bank", "4002-1", "1000"),
            "INVALID_SENDER",
            "The sending member does not exist or is not valid. A member is valid once it has registered a bank account.",
        ),
    ];

    for (body, code, message) in &asked {
        let (status, refused) = remittance.post(body).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error(&refused), *code, "{body}");
        assert_eq!(refused["message"], *message, "{body}");
    }
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM remittance")
        .fetch_one(remittance.database.pool())
        .await
        .unwrap();
    assert_eq!(stored, 0);
    assert_eq!(remittance.jaypay.money_calls().len(), calls);
    assert_eq!(remittance.jaypay.balance(&member), 5000);
    assert_eq!(remittance.jaypay.balance(&new), 0);

    remittance.jaypay.with(|ledger| ledger.invalid.remove(&new));
    let received = remittance.remit(&asked[0].0).await;
    let sent = remittance.remit(&asked[1].0).await;

    assert_eq!(status(&received), "COMPLETED");
    assert_eq!(status(&sent), "COMPLETED");
    assert_eq!(remittance.jaypay.balance(&member), 5000);
    assert_eq!(remittance.jaypay.balance(&new), 0);
}
