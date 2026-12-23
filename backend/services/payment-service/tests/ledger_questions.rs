mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{Json, Router, http::StatusCode, response::IntoResponse};
use jaypay_common::{
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
};
use money_service::adapter::web::{PAYMENTS_ASKED_AT_ONCE as ANSWERED, payment_record_routes};
use payment_service::{
    NAME,
    adapter::ledger::{Ledger, PAYMENTS_ASKED_AT_ONCE, RecordsRead},
    domain::{
        Price,
        ledger_check::{Debit, Disagreement, Kept, NotDebited},
    },
};
use serde_json::{Value, json};
use support::{
    Postgres,
    money::{EMPTY, Money},
    serve, url,
};

const DEBIT: &str = "payment-1-decrease";
const OTHER: &str = "payment-2-decrease";
const THIRD: &str = "payment-3-decrease";
const FOURTH: &str = "payment-4-decrease";
const FIFTH: &str = "payment-5-decrease";

fn asking(base: Url, timeout: Duration) -> Ledger {
    Ledger::new(
        HttpClient::new(NAME, Metrics::default(), timeout).unwrap(),
        base,
    )
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

async fn answering(status: StatusCode, body: Value) -> (Ledger, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let router = Router::new().fallback(move || {
        let body = body.clone();
        counted.fetch_add(1, Ordering::SeqCst);
        async move { (status, Json(body)).into_response() }
    });
    (asking(url(serve(router).await), REQUEST_TIMEOUT), asked)
}

async fn told(body: Value, asked: &[&str]) -> Result<RecordsRead, String> {
    answering(StatusCode::OK, body)
        .await
        .0
        .records(&ids(asked))
        .await
        .map_err(|failure| failure.to_string())
}

fn answer(payments: &[Value]) -> Value {
    json!({"payments": payments, "readAt": "2026-12-23T01:02:03Z", "watermark": "812"})
}

fn nothing(id: &str) -> Value {
    json!({
        "debitRequestId": id, "records": "NOTHING", "payerId": null, "merchantId": null,
        "price": null, "fee": null, "currency": null, "evidence": null,
    })
}

fn debited(id: &str) -> Value {
    json!({
        "debitRequestId": id, "records": "DEBITED", "payerId": "7", "merchantId": "8",
        "price": 100, "fee": 3, "currency": "KRW", "evidence": null,
    })
}

fn not_debited(id: &str, records: &str) -> Value {
    json!({
        "debitRequestId": id, "records": records, "payerId": "7", "merchantId": null,
        "price": 100, "fee": null, "currency": "KRW", "evidence": null,
    })
}

fn disagrees(id: &str) -> Value {
    let mut payment = nothing(id);
    payment["records"] = json!("DISAGREES");
    payment["evidence"] = json!({
        "reason": "NO_ENTRY",
        "walletChange": {
            "changeType": "DECREASE", "status": "SUCCEEDED", "membershipId": "7", "amount": 100,
            "requestedAt": "2026-12-23T01:02:03Z",
        },
        "commands": [], "entry": null, "event": null,
    });
    payment
}

fn with(mut value: Value, field: &str, new: Value) -> Value {
    *value.pointer_mut(field).unwrap() = new;
    value
}

fn without(mut value: Value, holder: &str, field: &str) -> Value {
    value
        .pointer_mut(holder)
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove(field)
        .unwrap();
    value
}

#[tokio::test]
async fn each_debit_asked_for_is_read_with_what_the_ledger_keeps_of_it() {
    let payments = [
        debited(DEBIT),
        nothing(OTHER),
        not_debited(THIRD, "FAILED"),
        not_debited(FOURTH, "VOIDED"),
        disagrees(FIFTH),
    ];
    let read = told(answer(&payments), &[FIFTH, DEBIT, FOURTH, THIRD, OTHER])
        .await
        .unwrap();

    let price = Price::new(100).unwrap();
    let asked = NotDebited {
        payer: "7".to_owned(),
        price,
        currency: "KRW".to_owned(),
    };
    assert_eq!(read.watermark, 812);
    assert_eq!(read.payments.len(), 5);
    assert_eq!(
        read.payments[DEBIT],
        Kept::Debited(
            Debit::new("7".to_owned(), "8".to_owned(), price, 3, "KRW".to_owned()).unwrap()
        )
    );
    assert_eq!(read.payments[OTHER], Kept::Nothing);
    assert_eq!(read.payments[THIRD], Kept::Failed(asked.clone()));
    assert_eq!(read.payments[FOURTH], Kept::Voided(asked));
    let Kept::Disagrees(evidence) = &read.payments[FIFTH] else {
        panic!("{read:?}");
    };
    assert_eq!(evidence.reason, Disagreement::NoEntry);
    let mut sent = disagrees(FIFTH)["evidence"].take();
    sent.as_object_mut().unwrap().remove("reason");
    assert_eq!(
        serde_json::from_str::<Value>(&evidence.shown).unwrap(),
        sent
    );
}

#[tokio::test]
async fn every_reason_of_the_contract_is_known() {
    for reason in [
        "ANOTHER_FLOW",
        "NO_WALLET_CHANGE",
        "WALLET_CHANGE_NOT_OF_A_DEBIT",
        "NO_COMMAND",
        "COMMAND_OF_ANOTHER_RESULT",
        "COMMAND_OF_OTHER_CONTENT",
        "NO_ENTRY",
        "ENTRY_NOT_EXPECTED",
        "ENTRY_NOT_OF_THE_PAYMENT",
        "NO_EVENT",
        "EVENT_NOT_OF_THE_PAYMENT",
    ] {
        let payment = with(disagrees(DEBIT), "/evidence/reason", json!(reason));
        let read = told(answer(&[payment]), &[DEBIT]).await.unwrap();
        assert!(
            matches!(&read.payments[DEBIT], Kept::Disagrees(evidence) if evidence.reason.name() == reason),
            "{reason}: {read:?}"
        );
    }
}

#[tokio::test]
async fn an_answer_about_other_debits_than_were_asked_for_is_no_answer() {
    for (why, payments) in [
        ("one is left out", vec![nothing(DEBIT)]),
        (
            "one came twice",
            vec![nothing(DEBIT), nothing(DEBIT), nothing(OTHER)],
        ),
        (
            "one came instead of another",
            vec![nothing(DEBIT), nothing(THIRD)],
        ),
        (
            "one was not asked for",
            vec![nothing(DEBIT), nothing(OTHER), nothing(THIRD)],
        ),
    ] {
        let read = told(answer(&payments), &[DEBIT, OTHER]).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
}

#[tokio::test]
async fn records_that_break_the_contract_are_no_answer_and_not_a_finding() {
    let mut broken = vec![
        ("no payer", with(debited(DEBIT), "/payerId", Value::Null)),
        (
            "an empty payer",
            with(debited(DEBIT), "/payerId", json!("")),
        ),
        (
            "no merchant",
            with(debited(DEBIT), "/merchantId", Value::Null),
        ),
        (
            "an empty merchant",
            with(debited(DEBIT), "/merchantId", json!("")),
        ),
        ("no price", with(debited(DEBIT), "/price", Value::Null)),
        ("a price of zero", with(debited(DEBIT), "/price", json!(0))),
        ("no fee", with(debited(DEBIT), "/fee", Value::Null)),
        ("a fee below zero", with(debited(DEBIT), "/fee", json!(-1))),
        (
            "a fee over the price",
            with(debited(DEBIT), "/fee", json!(101)),
        ),
        (
            "no currency",
            with(debited(DEBIT), "/currency", Value::Null),
        ),
        (
            "a debit with evidence",
            with(
                debited(DEBIT),
                "/evidence",
                disagrees(DEBIT)["evidence"].clone(),
            ),
        ),
        (
            "records nobody knows",
            with(nothing(DEBIT), "/records", json!("UNSURE")),
        ),
        (
            "a disagreement without evidence",
            with(disagrees(DEBIT), "/evidence", Value::Null),
        ),
        (
            "a reason nobody knows",
            with(disagrees(DEBIT), "/evidence/reason", json!("BAD_LUCK")),
        ),
    ];
    for records in ["FAILED", "VOIDED"] {
        let payment = not_debited(DEBIT, records);
        broken.extend([
            (
                "not debited, with a merchant",
                with(payment.clone(), "/merchantId", json!("8")),
            ),
            (
                "not debited, with a fee",
                with(payment.clone(), "/fee", json!(0)),
            ),
            (
                "not debited, without a payer",
                with(payment.clone(), "/payerId", Value::Null),
            ),
            (
                "not debited, without a price",
                with(payment, "/price", Value::Null),
            ),
        ]);
    }
    for payment in [nothing(DEBIT), disagrees(DEBIT)] {
        for (field, value) in [
            ("/payerId", json!("7")),
            ("/merchantId", json!("8")),
            ("/price", json!(100)),
            ("/fee", json!(3)),
            ("/currency", json!("KRW")),
        ] {
            broken.push((field, with(payment.clone(), field, value)));
        }
    }
    for (why, payment) in broken {
        let read = told(answer(std::slice::from_ref(&payment)), &[DEBIT]).await;
        assert!(read.is_err(), "{why} of {payment}: {read:?}");
    }
    let unmarked = with(answer(&[nothing(DEBIT)]), "/watermark", json!("soon"));
    assert!(told(unmarked, &[DEBIT]).await.is_err());
}

#[tokio::test]
async fn an_answer_that_leaves_out_a_field_is_no_answer() {
    for payment in [
        nothing(DEBIT),
        debited(DEBIT),
        not_debited(DEBIT, "FAILED"),
        disagrees(DEBIT),
    ] {
        for field in [
            "payerId",
            "merchantId",
            "price",
            "fee",
            "currency",
            "evidence",
        ] {
            let read = told(answer(&[without(payment.clone(), "", field)]), &[DEBIT]).await;
            assert!(
                read.as_ref().is_err_and(|failure| failure.contains(field)),
                "{field} of {payment}: {read:?}"
            );
        }
    }
    for field in ["walletChange", "commands", "entry", "event"] {
        let payment = without(disagrees(DEBIT), "/evidence", field);
        let read = told(answer(&[payment]), &[DEBIT]).await;
        assert!(
            read.as_ref().is_err_and(|failure| failure.contains(field)),
            "{field}: {read:?}"
        );
    }
}

#[tokio::test]
async fn a_money_service_that_does_not_answer_the_question_is_asked_once_and_gives_no_answer() {
    for status in [
        StatusCode::NOT_FOUND,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::FORBIDDEN,
        StatusCode::BAD_REQUEST,
    ] {
        let (ledger, asked) = answering(status, answer(&[nothing(DEBIT)])).await;
        let failure = ledger.records(&ids(&[DEBIT])).await.unwrap_err();
        assert!(failure.to_string().contains(status.as_str()), "{failure}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn a_money_service_that_is_silent_is_given_up_after_the_timeout() {
    let silent = Router::new().fallback(std::future::pending::<StatusCode>);
    let ledger = asking(url(serve(silent).await), Duration::from_millis(200));
    let asked = ids(&[DEBIT]);
    let answer = tokio::time::timeout(Duration::from_secs(10), ledger.records(&asked)).await;
    assert!(answer.unwrap().is_err());
}

#[tokio::test]
async fn as_many_debits_are_asked_at_once_as_money_service_answers_and_no_more() {
    assert_eq!(PAYMENTS_ASKED_AT_ONCE, ANSWERED);
    let postgres = Postgres::start().await;
    let money = Money::beside(&postgres, EMPTY).await;
    let routes = payment_record_routes(money.database.pool().clone());
    let ledger = asking(url(serve(routes).await), REQUEST_TIMEOUT);
    let mut asked: Vec<String> = (1..=PAYMENTS_ASKED_AT_ONCE)
        .map(|id| format!("payment-{id}-decrease"))
        .collect();

    let read = ledger.records(&asked).await.unwrap();
    assert_eq!(read.payments.len(), PAYMENTS_ASKED_AT_ONCE);
    assert!(read.payments.values().all(|kept| *kept == Kept::Nothing));
    assert!(read.watermark > 0);

    asked.push("payment-0-decrease".to_owned());
    assert!(ledger.records(&asked).await.is_err());
    let (ledger, sent) = answering(StatusCode::OK, answer(&[])).await;
    assert!(ledger.records(&asked).await.is_err());
    assert_eq!(sent.load(Ordering::SeqCst), 0);
}
