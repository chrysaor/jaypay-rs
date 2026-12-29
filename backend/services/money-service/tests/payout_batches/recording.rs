use std::{cell::Cell, collections::BTreeSet};

use super::{
    Batches, Caller, PRICE, Paid, StatusCode, Value, json,
    making::{refunded, refunded_after_its_payout},
    names, new_member, sorted, until_waits_for,
};
use crate::support::concurrently;
use money_service::domain::payout_batch::MOST_PAYMENTS_OF_A_RECORDING;

const MANY: i64 = 1_000 * PRICE;
const PATH: &str = "/ledger/payout-batches/payouts";
const RECORDED: &str = "SELECT count(*) FROM payout_obligation WHERE for_batch";
const ENTRIES: &str = "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'payout:%'";
const COMMANDS: &str = "SELECT count(*) FROM ledger_command WHERE scope = 'PAYOUT'";
const FACTS: &str = "SELECT count(*) FROM ledger_fact WHERE entry_key LIKE 'payout:%'";
const PAYABLE_ROWS_THAT_DIFFER: &str = "SELECT count(*) FROM account_balance kept
     WHERE account_type = 'MERCHANT_PAYABLES' AND booked <> (
         SELECT -coalesce(sum(amount), 0) FROM ledger_line line
         WHERE line.account_type = kept.account_type AND line.account_owner = kept.account_owner)";

fn asked(merchant: &str, payments: &[Value]) -> Value {
    json!({"merchantId": merchant, "payments": payments})
}

fn outcome(answer: &Value) -> Value {
    if answer["error"].is_null() {
        answer["recorded"].clone()
    } else {
        answer["error"].clone()
    }
}

fn outcomes(answer: &Value) -> Vec<Value> {
    answer["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(outcome)
        .collect()
}

impl Batches {
    async fn several_paid(&self, merchant: &str, payments: usize) -> Vec<Paid> {
        let mut paid = Vec::new();
        for _ in 0..payments {
            paid.push(self.paid(merchant, PRICE).await);
        }
        paid
    }

    async fn all_agree_on(&self, payments: i64) {
        for of in [RECORDED, ENTRIES, COMMANDS, FACTS] {
            assert_eq!(self.total(of).await, payments, "{of}");
        }
        assert_eq!(self.total(PAYABLE_ROWS_THAT_DIFFER).await, 0);
    }
}

fn each(paid: &[Paid]) -> Vec<Value> {
    paid.iter()
        .map(|paid| paid.in_a_request(PRICE, 0))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_payment_gets_its_own_answer_and_a_refused_one_keeps_no_other_from_being_recorded() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.several_paid(&merchant, 6).await;
    let elsewhere = batches.paid(&new_member(), PRICE).await;
    let before = batches.recorded(&merchant, PRICE).await;
    let earlier = batches.recorded(&merchant, PRICE).await;
    let alone = batches.paid(&merchant, PRICE).await;
    let (status, answer) = batches
        .money
        .post_json("/ledger/payouts", &alone.body(PRICE, 0).to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    refunded(&batches, &merchant, &paid[1], 1_000, false).await;
    let mut unknown = paid[2].in_a_request(PRICE, 0);
    unknown["debitRequestId"] = json!("payment-1-elsewhere");
    let mut fee = paid[3].in_a_request(PRICE, 0);
    fee["fee"] = json!(1);
    let mut under_another = paid[5].in_a_request(PRICE, 0);
    under_another["debitRequestId"] = json!(earlier.debit);
    let mut request = asked(
        &merchant,
        &[
            paid[0].in_a_request(PRICE, 0),
            paid[1].in_a_request(PRICE, 0),
            unknown,
            fee,
            elsewhere.in_a_request(PRICE, 0),
            before.in_a_request(PRICE / 2, 0),
            alone.in_a_request(PRICE, 0),
            under_another,
            paid[4].in_a_request(PRICE, PRICE),
            paid[2].in_a_request(PRICE - 1, 0),
        ],
    );
    let refused = [
        "PAYOUT_QUOTE_STALE",
        "PAYMENT_DEBIT_NOT_IN_LEDGER",
        "PAYMENT_DEBIT_OF_ANOTHER_FEE",
        "PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT",
        "PAYOUT_RECORDED_OTHERWISE",
        "PAYOUT_RECORDED_OTHERWISE",
        "PAYOUT_RECORDED_OTHERWISE",
        "OFFSET_OVER_THE_RECEIVABLE",
    ];
    assert_eq!(
        batches.asked(PATH, &request).await.0,
        StatusCode::BAD_REQUEST,
        "one payment is named twice"
    );
    request["payments"].as_array_mut().unwrap().pop();

    for recorded in ["NOW", "BEFORE"] {
        let (status, answer) = batches.asked(PATH, &request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let mut expected = vec![json!(recorded)];
        expected.extend(refused.iter().map(|code| json!(code)));
        assert_eq!(outcomes(&answer), expected, "{answer}");
        assert_eq!(
            answer["payments"][0]["entryKey"],
            format!("payout:{}", paid[0].payment_id)
        );
        assert_eq!(answer["payments"][0]["sent"], PRICE);
        for (answer, asked) in answer["payments"]
            .as_array()
            .unwrap()
            .iter()
            .zip(request["payments"].as_array().unwrap())
        {
            assert_eq!(answer["paymentId"], asked["paymentId"]);
        }
        assert_eq!(batches.total(RECORDED).await, 3);
        assert_eq!(batches.total(ENTRIES).await, 4);
        assert_eq!(batches.total(PAYABLE_ROWS_THAT_DIFFER).await, 0);
    }

    let requoted = asked(&merchant, &[paid[1].in_a_request(PRICE - 1_000, 0)]);
    let (_, answer) = batches.asked(PATH, &requoted).await;
    assert_eq!(outcomes(&answer), ["NOW"], "{answer}");
    let batch = batches.made(&merchant).await;
    assert_eq!(
        names(batches.items(&batch).await),
        sorted(&[&paid[0], &paid[1], &before, &earlier])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_asked_again_in_another_grouping_records_only_what_is_missing() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.several_paid(&merchant, 4).await;
    let (_, first) = batches
        .asked(PATH, &asked(&merchant, &each(&paid[..2])))
        .await;
    assert_eq!(outcomes(&first), ["NOW", "NOW"]);

    let (_, second) = batches
        .asked(PATH, &asked(&merchant, &each(&paid[1..])))
        .await;

    assert_eq!(outcomes(&second), ["BEFORE", "NOW", "NOW"]);
    batches.all_agree_on(4).await;
    let mut kept = first["payments"][1].clone();
    kept["recorded"] = json!("BEFORE");
    assert_eq!(second["payments"][0], kept);
    let batch = batches.made(&merchant).await;
    assert_eq!(batch["payments"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_asked_at_once_for_the_same_and_for_overlapping_payments_record_each_once() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let peer = Caller::of(&batches.money, "payment-service").await;
    let merchant = new_member();
    let paid = batches.several_paid(&merchant, 6).await;
    let mut backwards = each(&paid);
    backwards.reverse();
    let requests = [
        asked(&merchant, &each(&paid)),
        asked(&merchant, &backwards),
        asked(&merchant, &each(&paid[..4])),
        asked(&merchant, &each(&paid[2..])),
    ];
    let turns = Cell::new(0_usize);

    let answers = concurrently(8, || {
        let turn = turns.replace(turns.get() + 1);
        let caller = if turn.is_multiple_of(2) {
            &batches.payment
        } else {
            &peer
        };
        let request = batches.post(caller, PATH, &requests[turn % requests.len()]);
        async move {
            let answer = request.send().await.unwrap();
            (answer.status(), answer.json::<Value>().await.unwrap())
        }
    })
    .await;

    let mut now = BTreeSet::new();
    let mut times = 0;
    for (status, answer) in answers {
        assert_eq!(status, StatusCode::OK, "{answer}");
        for payment in answer["payments"].as_array().unwrap() {
            assert_eq!(payment["error"], Value::Null, "{payment}");
            if payment["recorded"] == "NOW" {
                now.insert(payment["paymentId"].as_str().unwrap().to_owned());
                times += 1;
            }
        }
    }
    assert_eq!((now.len(), times), (6, 6));
    batches.all_agree_on(6).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_whose_instance_ends_before_the_commit_records_nothing_and_is_asked_again() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.several_paid(&merchant, 3).await;
    let request = asked(&merchant, &each(&paid));
    let mut holder = batches.money.owner.begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_command (scope, business_id, operation, caller, fingerprint, fingerprint_version, result, entry_keys)
                 VALUES ('PAYOUT', $1, 'PAYOUT', 'payment-service', '', 1, 'RECORDED', '{}')")
        .bind(&paid[2].payment_id)
        .execute(&mut *holder)
        .await
        .unwrap();
    let recording = batches.post(&batches.payment, PATH, &request);
    let recording = tokio::spawn(async move { recording.send().await.unwrap().status() });
    let pid = until_waits_for(&batches.money, "INSERT INTO ledger_command").await;
    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .execute(batches.money.owner.pool())
        .await
        .unwrap();
    holder.rollback().await.unwrap();

    assert_eq!(recording.await.unwrap(), StatusCode::SERVICE_UNAVAILABLE);
    batches.all_agree_on(0).await;
    let (_, answer) = batches.asked(PATH, &request).await;
    assert_eq!(outcomes(&answer), ["NOW", "NOW", "NOW"]);
    batches.all_agree_on(3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_of_a_request_share_what_the_merchant_owes_and_is_owed() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let refunded = batches.recorded(&merchant, PRICE).await;
    refunded_after_its_payout(&batches, &merchant, &refunded, PRICE).await;
    let paid = batches.several_paid(&merchant, 3).await;
    let offsets = [6_000, 5_000, 4_000];
    let request: Vec<_> = paid
        .iter()
        .zip(offsets)
        .map(|(paid, offset)| paid.in_a_request(PRICE, offset))
        .collect();

    let (_, answer) = batches.asked(PATH, &asked(&merchant, &request)).await;

    assert_eq!(
        outcomes(&answer),
        ["NOW", "OFFSET_OVER_THE_RECEIVABLE", "NOW"],
        "{answer}"
    );
    assert_eq!(
        batches
            .total("SELECT coalesce(sum(amount), 0)::bigint FROM ledger_line WHERE account_type = 'MERCHANT_RECEIVABLES'")
            .await,
        0
    );
    assert_eq!(batches.total(PAYABLE_ROWS_THAT_DIFFER).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_refuses_what_is_not_recorded_and_still_answers_what_is() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let before = batches.recorded(&merchant, PRICE).await;
    let late = batches.paid(&merchant, PRICE).await;
    batches.stop().await;
    let request = asked(&merchant, &each(&[before, late]));

    let (_, stopped) = batches.asked(PATH, &request).await;
    assert_eq!(outcomes(&stopped), ["BEFORE", "PAYOUTS_BLOCKED"]);

    batches.lift().await;
    let (_, lifted) = batches.asked(PATH, &request).await;
    assert_eq!(outcomes(&lifted), ["BEFORE", "NOW"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_is_not_one_of_the_payments_of_one_merchant_records_nothing() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let paid = batches.several_paid(&merchant, 2).await;
    let good = paid[0].in_a_request(PRICE, 0);
    let with = |field: &str, value: Value| {
        let mut payment = paid[1].in_a_request(PRICE, 0);
        payment[field] = value;
        asked(&merchant, &[good.clone(), payment])
    };
    let too_many: Vec<_> = (0..=MOST_PAYMENTS_OF_A_RECORDING)
        .map(|nth| json!({"paymentId": (9_000_000_000_usize + nth).to_string(), "debitRequestId": format!("debit-{nth}"), "amount": 1}))
        .collect();

    for wrong in [
        asked(&merchant, &[]),
        asked(&merchant, &too_many),
        asked("0", std::slice::from_ref(&good)),
        with("paymentId", good["paymentId"].clone()),
        with("debitRequestId", good["debitRequestId"].clone()),
        with("merchantId", json!(new_member())),
        with("paymentId", json!("01")),
        with("debitRequestId", json!("a b")),
        with("amount", json!(0)),
        with("amount", json!("10000")),
        with("fee", json!(-1)),
        with("offset", json!(PRICE + 1)),
        paid[0].body(PRICE, 0),
    ] {
        let (status, answer) = batches.asked(PATH, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {answer}");
    }
    assert_eq!(batches.total(RECORDED).await, 0);
    let (status, _) = batches
        .money
        .send_once(batches.post(&batches.banking, PATH, &asked(&merchant, &[good])))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
