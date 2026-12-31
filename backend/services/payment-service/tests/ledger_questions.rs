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
use money_service::adapter::{
    refund_records::REFUNDS_ASKED_AT_ONCE as REFUNDS_ANSWERED,
    web::{PAYMENTS_ASKED_AT_ONCE as ANSWERED, payment_routes},
};
use payment_service::{
    NAME,
    adapter::ledger::{
        Ledger, PAYMENTS_ASKED_AT_ONCE, REFUNDS_ASKED_AT_ONCE, RecordsRead, RefundsRead,
    },
    domain::{
        Price,
        ledger_check::{Debit, Kept, NotDebited},
        payout_check::{PayoutKept, PayoutTold},
        refund_check::{RefundKept, RefundNamed, RefundPosted, RefundTerms, RefundTotal},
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
    assert_eq!(evidence.reason, "NO_ENTRY");
    let mut sent = disagrees(FIFTH)["evidence"].take();
    sent.as_object_mut().unwrap().remove("reason");
    assert_eq!(
        serde_json::from_str::<Value>(&evidence.shown).unwrap(),
        sent
    );
}

fn paid_out() -> Value {
    json!({
        "records": "KEPT", "merchantId": "8", "amount": 97, "offset": 7, "sent": 90,
        "confirmed": true, "returned": false, "paidAgain": [], "evidence": null,
    })
}

fn payout_disagrees() -> Value {
    json!({
        "records": "DISAGREES", "merchantId": null, "amount": null, "offset": null, "sent": null,
        "confirmed": null, "returned": null, "paidAgain": [],
        "evidence": {"reason": "ENTRY_DIFFERS", "entryKey": "payout-record:1", "entry": {"lines": 3}},
    })
}

fn with_payout(id: &str, payout: Value) -> Value {
    let mut payment = debited(id);
    payment["payout"] = payout;
    payment
}

#[tokio::test]
async fn the_payout_of_each_debit_is_read_and_a_money_service_that_tells_none_is_told_apart_from_no_payout()
 {
    let again = with(
        with(paid_out(), "/returned", json!(true)),
        "/paidAgain",
        json!([{"requestId": "a", "recovered": true}, {"requestId": "b", "recovered": false}]),
    );
    let payments = [
        debited(DEBIT),
        with_payout(OTHER, Value::Null),
        with_payout(THIRD, paid_out()),
        with_payout(FOURTH, again),
        with_payout(FIFTH, payout_disagrees()),
    ];

    let read = told(answer(&payments), &[DEBIT, OTHER, THIRD, FOURTH, FIFTH])
        .await
        .unwrap();

    let kept = PayoutKept {
        merchant: "8".to_owned(),
        amount: 97,
        offset: 7,
        fee: None,
        confirmed: true,
        returned: false,
        sent_before: 0,
        paid_again: 0,
    };
    assert_eq!(read.payouts.len(), 5);
    assert_eq!(read.payouts[DEBIT], PayoutTold::NotTold);
    assert_eq!(read.payouts[OTHER], PayoutTold::Nothing);
    assert_eq!(read.payouts[THIRD], PayoutTold::Kept(kept.clone()));
    assert_eq!(
        read.payouts[FOURTH],
        PayoutTold::Kept(PayoutKept {
            returned: true,
            paid_again: 2,
            ..kept
        })
    );
    let PayoutTold::Disagrees(evidence) = &read.payouts[FIFTH] else {
        panic!("{read:?}");
    };
    assert_eq!(evidence.reason, "ENTRY_DIFFERS");
    assert_eq!(
        serde_json::from_str::<Value>(&evidence.shown).unwrap(),
        json!({"entryKey": "payout-record:1", "entry": {"lines": 3}})
    );
}

fn with_the_fee(mut payout: Value, fee: Value) -> Value {
    payout["fee"] = fee;
    payout
}

#[tokio::test]
async fn the_fee_of_a_payout_is_read_when_the_ledger_tells_it_and_is_none_when_it_tells_none() {
    let payments = [
        with_payout(DEBIT, paid_out()),
        with_payout(OTHER, with_the_fee(paid_out(), Value::Null)),
        with_payout(THIRD, with_the_fee(paid_out(), json!(3))),
        with_payout(FOURTH, with_the_fee(paid_out(), json!(0))),
        with_payout(FIFTH, with_the_fee(payout_disagrees(), Value::Null)),
    ];

    let read = told(answer(&payments), &[DEBIT, OTHER, THIRD, FOURTH, FIFTH])
        .await
        .unwrap();

    let fee_of = |id: &str| match &read.payouts[id] {
        PayoutTold::Kept(kept) => kept.fee,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        [DEBIT, OTHER, THIRD, FOURTH].map(fee_of),
        [None, None, Some(3), Some(0)]
    );
    assert!(matches!(read.payouts[FIFTH], PayoutTold::Disagrees(_)));
}

#[tokio::test]
async fn a_payout_that_breaks_the_contract_is_no_answer_and_not_a_finding() {
    let broken = [
        ("no merchant", with(paid_out(), "/merchantId", Value::Null)),
        (
            "an empty merchant",
            with(paid_out(), "/merchantId", json!("")),
        ),
        ("no amount", with(paid_out(), "/amount", Value::Null)),
        ("nothing owed", with(paid_out(), "/amount", json!(0))),
        (
            "an offset below zero",
            with(paid_out(), "/offset", json!(-1)),
        ),
        (
            "an offset over what is owed",
            with(paid_out(), "/offset", json!(98)),
        ),
        (
            "a sum that is not what is left",
            with(paid_out(), "/sent", json!(97)),
        ),
        (
            "no word of the confirmation",
            with(paid_out(), "/confirmed", Value::Null),
        ),
        (
            "no word of the return",
            with(paid_out(), "/returned", Value::Null),
        ),
        (
            "a payout with evidence",
            with(
                paid_out(),
                "/evidence",
                payout_disagrees()["evidence"].clone(),
            ),
        ),
        (
            "records nobody knows",
            with(paid_out(), "/records", json!("LOST")),
        ),
        ("a field left out", without(paid_out(), "", "confirmed")),
        ("a fee below zero", with_the_fee(paid_out(), json!(-1))),
        (
            "a disagreement with a fee",
            with_the_fee(payout_disagrees(), json!(3)),
        ),
        (
            "no evidence",
            with(payout_disagrees(), "/evidence", Value::Null),
        ),
        (
            "no reason",
            with(payout_disagrees(), "/evidence/reason", json!("")),
        ),
        (
            "a disagreement with values",
            with(payout_disagrees(), "/amount", json!(97)),
        ),
    ];
    for (what, payout) in broken {
        let answered = told(answer(&[with_payout(DEBIT, payout)]), &[DEBIT]).await;
        assert!(answered.is_err(), "{what}: {answered:?}");
    }
}

#[tokio::test]
async fn a_reason_that_a_later_money_service_added_is_still_a_disagreement() {
    let payment = with(disagrees(DEBIT), "/evidence/reason", json!("ADDED_LATER"));
    let read = told(answer(&[payment, nothing(OTHER)]), &[DEBIT, OTHER])
        .await
        .unwrap();
    assert!(
        matches!(&read.payments[DEBIT], Kept::Disagrees(evidence) if evidence.reason == "ADDED_LATER"),
        "{read:?}"
    );
    assert_eq!(read.payments[OTHER], Kept::Nothing);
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
            "an empty reason",
            with(disagrees(DEBIT), "/evidence/reason", json!("")),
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
    let routes = payment_routes(money.database.pool().clone());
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

const REFUND: RefundNamed = RefundNamed {
    payment_id: 1,
    refund_id: 3,
};
const NEXT_REFUND: RefundNamed = RefundNamed {
    payment_id: 1,
    refund_id: 4,
};
const REFUND_OF_ANOTHER: RefundNamed = RefundNamed {
    payment_id: 2,
    refund_id: 5,
};

async fn refunds_told(body: Value, asked: &[RefundNamed]) -> Result<RefundsRead, String> {
    answering(StatusCode::OK, body)
        .await
        .0
        .refund_records(asked)
        .await
        .map_err(|failure| failure.to_string())
}

fn refunds_answer(refunds: &[Value], payments: &[Value]) -> Value {
    json!({
        "refunds": refunds, "payments": payments,
        "readAt": "2026-12-23T01:02:03Z", "watermark": "812",
    })
}

fn no_refund(of: RefundNamed) -> Value {
    json!({
        "paymentId": of.payment_id.to_string(), "refundId": of.refund_id.to_string(),
        "entryKey": of.entry_key(), "records": "NOTHING", "debitRequestId": null, "payerId": null,
        "merchantId": null, "amount": null, "fee": null, "currency": null, "afterPayout": null,
        "askedAfterPayout": null, "evidence": null,
    })
}

fn refunded(of: RefundNamed) -> Value {
    let mut refund = no_refund(of);
    for (field, value) in [
        ("records", json!("REFUNDED")),
        ("debitRequestId", json!(DEBIT)),
        ("payerId", json!("7")),
        ("merchantId", json!("8")),
        ("amount", json!(100)),
        ("fee", json!(3)),
        ("currency", json!("KRW")),
        ("afterPayout", json!(true)),
        ("askedAfterPayout", json!(false)),
    ] {
        refund[field] = value;
    }
    refund
}

fn refund_disagrees(of: RefundNamed) -> Value {
    let mut refund = no_refund(of);
    refund["records"] = json!("DISAGREES");
    refund["evidence"] = json!({
        "reason": "NO_COMMAND", "refund": {"amount": 100}, "command": null, "entry": null, "event": null,
    });
    refund
}

fn sums(payment_id: i64) -> Value {
    json!({
        "paymentId": payment_id.to_string(), "debitRequestId": format!("payment-{payment_id}-decrease"),
        "refundCount": 2, "amount": 200, "fee": 6, "reversedWhole": false,
    })
}

#[tokio::test]
async fn each_refund_asked_for_is_read_with_what_the_ledger_recorded_and_the_sums_of_its_payment() {
    let answer = refunds_answer(
        &[
            refunded(REFUND),
            refund_disagrees(NEXT_REFUND),
            no_refund(REFUND_OF_ANOTHER),
        ],
        &[sums(1), with(sums(2), "/reversedWhole", json!(true))],
    );
    let read = refunds_told(answer, &[REFUND_OF_ANOTHER, REFUND, NEXT_REFUND])
        .await
        .unwrap();

    let terms = RefundTerms::new("7".to_owned(), "8".to_owned(), 100, 3, "KRW".to_owned());
    assert_eq!(
        read.refunds[&REFUND],
        RefundKept::Refunded(RefundPosted {
            debit: DEBIT.to_owned(),
            terms: terms.unwrap(),
            after_payout: true,
            asked_after_payout: Some(false),
        })
    );
    let RefundKept::Disagrees(evidence) = &read.refunds[&NEXT_REFUND] else {
        panic!("{read:?}");
    };
    assert_eq!(evidence.reason, "NO_COMMAND");
    assert!(evidence.shown.contains("100"), "{evidence:?}");
    assert_eq!(read.refunds[&REFUND_OF_ANOTHER], RefundKept::Nothing);
    let total = RefundTotal {
        refunds: 2,
        amount: 200,
        fee: 6,
        reversed_whole: false,
    };
    assert_eq!(read.payments[&1], total);
    assert_eq!(
        read.payments[&2],
        RefundTotal {
            reversed_whole: true,
            ..total
        }
    );

    let old = with(refunded(REFUND), "/askedAfterPayout", Value::Null);
    let read = refunds_told(refunds_answer(&[old], &[sums(1)]), &[REFUND])
        .await
        .unwrap();
    assert!(
        matches!(&read.refunds[&REFUND], RefundKept::Refunded(posted) if posted.asked_after_payout.is_none()),
        "{read:?}"
    );
}

#[tokio::test]
async fn an_answer_about_other_refunds_or_payments_than_were_asked_for_is_no_answer() {
    let (one, next, other) = (
        no_refund(REFUND),
        no_refund(NEXT_REFUND),
        no_refund(REFUND_OF_ANOTHER),
    );
    for (why, refunds, payments) in [
        ("a refund is left out", vec![one.clone()], vec![sums(1)]),
        (
            "a refund came twice",
            vec![one.clone(), one.clone(), next.clone()],
            vec![sums(1)],
        ),
        (
            "a refund was not asked for",
            vec![one.clone(), next.clone(), other],
            vec![sums(1)],
        ),
        (
            "the sums are left out",
            vec![one.clone(), next.clone()],
            vec![],
        ),
        (
            "the sums came twice",
            vec![one.clone(), next.clone()],
            vec![sums(1), sums(1)],
        ),
        (
            "the sums of another payment",
            vec![one.clone(), next.clone()],
            vec![sums(1), sums(2)],
        ),
        (
            "the key of another refund",
            vec![with(one, "/entryKey", json!("refund:1:4")), next],
            vec![sums(1)],
        ),
    ] {
        let read = refunds_told(refunds_answer(&refunds, &payments), &[REFUND, NEXT_REFUND]).await;
        assert!(read.is_err(), "{why}: {read:?}");
    }
}

#[tokio::test]
async fn refund_records_that_break_the_contract_are_no_answer_and_not_a_finding() {
    let fields = [
        ("debitRequestId", json!(DEBIT)),
        ("payerId", json!("7")),
        ("merchantId", json!("8")),
        ("amount", json!(100)),
        ("fee", json!(3)),
        ("currency", json!("KRW")),
        ("afterPayout", json!(true)),
    ];
    let mut broken = vec![
        with(refunded(REFUND), "/fee", json!(101)),
        with(refunded(REFUND), "/fee", json!(-1)),
        with(refunded(REFUND), "/payerId", json!("")),
        with(
            refunded(REFUND),
            "/evidence",
            refund_disagrees(REFUND)["evidence"].clone(),
        ),
        with(no_refund(REFUND), "/records", json!("UNSURE")),
        with(no_refund(REFUND), "/askedAfterPayout", json!(true)),
        with(refund_disagrees(REFUND), "/evidence", Value::Null),
        with(refund_disagrees(REFUND), "/evidence/reason", json!("")),
    ];
    for (field, value) in &fields {
        let at = format!("/{field}");
        broken.push(with(refunded(REFUND), &at, Value::Null));
        broken.push(with(no_refund(REFUND), &at, value.clone()));
        broken.push(with(refund_disagrees(REFUND), &at, value.clone()));
    }
    for refund in [
        no_refund(REFUND),
        refunded(REFUND),
        refund_disagrees(REFUND),
    ] {
        for field in fields.iter().map(|(field, _)| *field).chain([
            "askedAfterPayout",
            "evidence",
            "entryKey",
        ]) {
            broken.push(without(refund.clone(), "", field));
        }
    }
    for refund in broken {
        let answer = refunds_answer(std::slice::from_ref(&refund), &[sums(1)]);
        let read = refunds_told(answer, &[REFUND]).await;
        assert!(read.is_err(), "{refund}: {read:?}");
    }
    for total in [
        with(sums(1), "/debitRequestId", json!(OTHER)),
        with(sums(1), "/refundCount", json!(-1)),
        with(sums(1), "/amount", json!(-1)),
        with(sums(1), "/fee", json!(-1)),
        without(sums(1), "", "reversedWhole"),
        without(sums(1), "", "amount"),
    ] {
        let answer = refunds_answer(&[no_refund(REFUND)], std::slice::from_ref(&total));
        let read = refunds_told(answer, &[REFUND]).await;
        assert!(read.is_err(), "{total}: {read:?}");
    }
}

#[tokio::test]
async fn as_many_refunds_are_asked_at_once_as_money_service_answers_and_no_more() {
    assert_eq!(REFUNDS_ASKED_AT_ONCE, REFUNDS_ANSWERED);
    let postgres = Postgres::start().await;
    let money = Money::beside(&postgres, EMPTY).await;
    let routes = payment_routes(money.database.pool().clone());
    let ledger = asking(url(serve(routes).await), REQUEST_TIMEOUT);
    let mut asked: Vec<RefundNamed> = (1..)
        .take(REFUNDS_ASKED_AT_ONCE)
        .map(|refund_id| RefundNamed {
            payment_id: 1 + refund_id % 7,
            refund_id,
        })
        .collect();

    let read = ledger.refund_records(&asked).await.unwrap();
    assert_eq!(read.refunds.len(), REFUNDS_ASKED_AT_ONCE);
    assert!(
        read.refunds
            .values()
            .all(|kept| *kept == RefundKept::Nothing)
    );
    assert_eq!(read.payments.len(), 7);

    asked.push(RefundNamed {
        payment_id: 1,
        refund_id: 999,
    });
    let (ledger, sent) = answering(StatusCode::OK, refunds_answer(&[], &[])).await;
    assert!(ledger.refund_records(&asked).await.is_err());
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    let (ledger, _) = answering(StatusCode::NOT_FOUND, json!({})).await;
    let failure = ledger.refund_records(&[REFUND]).await.unwrap_err();
    assert!(failure.to_string().contains("404"), "{failure}");
}
