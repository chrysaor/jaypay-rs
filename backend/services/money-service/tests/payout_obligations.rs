#[path = "payout_obligations/closings_of_before.rs"]
mod closings_of_before;
mod support;
#[path = "payout_obligations/verification.rs"]
mod verification;

use money_service::{adapter::payout_control::Control, domain::PayoutObligation};

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, concurrently, generated, new_member};

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

const PRICE: i64 = 10_000;

async fn paid_by(money: &Money, merchant: &str, price: i64) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(price).await;
    money.pay(&debit, &payer, merchant, price, "0").await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant: merchant.to_owned(),
    }
}

async fn paid(money: &Money) -> Paid {
    paid_by(money, &new_member(), PRICE).await
}

fn asked(paid: &Paid, owed: i64) -> Value {
    json!({
        "paymentId": paid.payment_id,
        "debitRequestId": paid.debit,
        "merchantId": paid.merchant,
        "amount": owed,
    })
}

async fn payout(money: &Money, paid: &Paid, owed: i64) -> (StatusCode, Value) {
    money.record_payout_once(&asked(paid, owed)).await
}

async fn answered(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    support::payouts::answer_of_the_one(status, response.json().await.unwrap())
}

async fn refund(money: &Money, paid: &Paid, amount: i64) {
    let (status, body) = money
        .post_json(
            "/ledger/refund-decisions",
            &json!({
                "paymentId": paid.payment_id,
                "refundId": new_member(),
                "debitRequestId": paid.debit,
                "payerId": paid.payer,
                "merchantId": paid.merchant,
                "amount": amount,
                "fee": 0,
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn enforcing() -> Money {
    let money = Money::start_with_rounds_left_to_the_test(
        support::Postgres::start_used_before_the_handover().await,
    )
    .await;
    let (status, read) = money.get("/ledger/reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{read}");
    sqlx::query(
        "UPDATE payout_control SET enforced_since = clock_timestamp(), evidence_max_age_seconds = 3600",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    money
}

async fn stop_every_payout(money: &Money) -> Value {
    let (status, answer) = money
        .send_once(
            money
                .client()
                .post(format!("{}/ledger/payout-blocks", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12),
                        "merchantId": null,
                        "staff": "kim",
                        "reasonCode": "OTHER",
                        "reason": "The payouts are looked at before more leave.",
                        "reference": "CASE-1",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "OPENED", "{answer}");
    answer
}

async fn lift_the_stop(money: &Money, stopped: &Value) {
    let (status, answer) = money
        .send_once(
            money
                .client()
                .post(format!(
                    "{}/ledger/payout-blocks/{}/lift",
                    money.service, stopped["blockId"]
                ))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12),
                        "revision": stopped["revision"],
                        "incarnation": stopped["incarnation"],
                        "staff": "lee",
                        "reasonCode": "OTHER",
                        "reason": "The payouts were looked at.",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "LIFTED", "{answer}");
}

async fn entries_of(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
            &format!("payout:{}", paid.payment_id),
        )
        .await
}

async fn obligations_of(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM payout_obligation WHERE payment_id::text = $1",
            &paid.payment_id,
        )
        .await
}

async fn provenance_of(money: &Money, paid: &Paid) -> (String, Option<i64>) {
    sqlx::query_as(
        "SELECT provenance, control_revision FROM payout_obligation WHERE payment_id::text = $1",
    )
    .bind(&paid.payment_id)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_committed_between_two_payouts_refuses_the_second_and_keeps_no_obligation_of_it() {
    let money = enforcing().await;
    let (first, second) = (paid(&money).await, paid(&money).await);

    let (status, recorded) = payout(&money, &first, PRICE).await;
    stop_every_payout(&money).await;
    let (refused_status, refused) = payout(&money, &second, PRICE).await;

    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["recorded"], "NOW", "{recorded}");
    assert_eq!(recorded["controlRevision"], 1, "{recorded}");
    assert_eq!(
        provenance_of(&money, &first).await,
        ("LIVE".to_owned(), Some(1))
    );
    assert_eq!(refused_status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    assert_eq!(entries_of(&money, &second).await, 0);
    assert_eq!(obligations_of(&money, &second).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payout_control_incarnation_is_original_and_only_for_the_proven_payment_service() {
    use jaypay_common::service_identity::PROOF_HEADER;
    let money = enforcing().await;
    let paid = paid(&money).await;
    let requested = binding(&paid);
    let fully_offset = offset_payout(&money, PRICE).await;
    let original = control(&money).await;
    let post = |payout: &PayoutObligation| {
        let asked = json!({
            "paymentId": payout.payment_id, "debitRequestId": payout.debit_request_id,
            "merchantId": payout.merchant_id, "amount": payout.owed, "offset": payout.offset,
        });
        let money = &money;
        async move { money.record_payout_once(&asked).await }
    };
    let (status, first) = post(&requested).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["recorded"], "NOW");
    assert_eq!(
        first["controlIncarnation"],
        original.incarnation.to_string()
    );
    assert_eq!(first["controlRevision"], original.revision);

    stop_every_payout(&money).await;
    money
        .execute("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    let (status, again) = post(&requested).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["recorded"], "BEFORE");
    assert_eq!(again["controlIncarnation"], first["controlIncarnation"]);
    assert_eq!(again["controlRevision"], original.revision);

    let caller = money.payment_service().await;
    let (status, declared) = money
        .send_once(
            money
                .client()
                .post(format!("{}{}", caller.address, support::payouts::RECORDING))
                .header("x-jaypay-service", "payment-service")
                .header(PROOF_HEADER, "PROVEN")
                .json(&json!({"merchantId": paid.merchant, "payments": [{
                    "paymentId": paid.payment_id, "debitRequestId": paid.debit, "amount": PRICE,
                }]})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{declared}");
    assert_eq!(declared["error"], "SERVICE_TOKEN_MISSING", "{declared}");

    let (status, offset) = post(&fully_offset).await;
    assert_eq!(status, StatusCode::OK, "{offset}");
    assert_eq!(offset["sent"], 0);
    assert!(offset.get("controlIncarnation").is_none());

    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;
    assert_eq!(money.prove_the_payouts_recorded_before().await.1, 0);
    let (status, legacy) = post(&requested).await;
    assert_eq!(status, StatusCode::CONFLICT, "{legacy}");
    assert_eq!(legacy["error"], "PAYOUT_RECORDED_OTHERWISE", "{legacy}");
    assert!(legacy.get("controlIncarnation").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_asked_again_under_a_stop_is_answered_as_recorded_before() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let (_, recorded) = payout(&money, &paid, PRICE).await;
    stop_every_payout(&money).await;

    let (status, again) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["recorded"], "BEFORE", "{again}");
    for fact in [
        "paymentId",
        "debitRequestId",
        "merchantId",
        "currency",
        "owed",
        "offset",
        "sent",
        "entryKey",
        "controlRevision",
    ] {
        assert_eq!(again[fact], recorded[fact], "{fact}");
    }
    assert_eq!(obligations_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_payment_asked_many_times_at_once_gets_one_obligation_recorded_now_once() {
    let money = enforcing().await;
    let paid = paid(&money).await;

    let request = money.payout_request(&asked(&paid, PRICE)).await;
    let answers = concurrently(8, || answered(request.try_clone().unwrap())).await;

    let recorded_now = answers
        .iter()
        .filter(|(_, answer)| answer["recorded"] == "NOW")
        .count();
    assert!(
        answers.iter().all(|(status, _)| *status == StatusCode::OK),
        "{answers:?}"
    );
    assert_eq!(recorded_now, 1, "{answers:?}");
    assert_eq!(obligations_of(&money, &paid).await, 1);
    let (provenance, revision) = provenance_of(&money, &paid).await;
    assert_eq!(provenance, "LIVE");
    assert!(revision.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_not_recorded_while_the_control_is_not_enforced() {
    let money = Money::start_used_before_the_handover().await;
    let paid = paid(&money).await;

    let (status, refused) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 0);
    assert_eq!(obligations_of(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_debit_backs_the_payout_of_one_payment_only() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let (status, _) = payout(&money, &paid, PRICE).await;
    assert_eq!(status, StatusCode::OK);
    let other = Paid {
        payment_id: new_member(),
        debit: paid.debit.clone(),
        payer: paid.payer.clone(),
        merchant: paid.merchant.clone(),
    };

    let (status, refused) = payout(&money, &other, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE", "{refused}");
    assert_eq!(entries_of(&money, &other).await, 0);
    assert_eq!(obligations_of(&money, &other).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_under_a_debit_the_ledger_does_not_hold_writes_nothing() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let unknown = Paid {
        payment_id: new_member(),
        debit: format!("payment-{}-decrease", new_member()),
        payer: paid.payer.clone(),
        merchant: paid.merchant.clone(),
    };

    let (status, refused) = payout(&money, &unknown, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYMENT_DEBIT_NOT_IN_LEDGER", "{refused}");
    assert_eq!(entries_of(&money, &unknown).await, 0);
    assert_eq!(obligations_of(&money, &unknown).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quote_older_than_a_refund_is_answered_as_stale_and_the_new_one_is_recorded() {
    let money = Money::start().await;
    let (partly, wholly) = (paid(&money).await, paid(&money).await);
    refund(&money, &partly, 2_000).await;
    refund(&money, &wholly, PRICE).await;

    let (stale_status, stale) = payout(&money, &partly, PRICE).await;
    let (over_status, over) = payout(&money, &partly, PRICE + 1).await;
    let (status, recorded) = payout(&money, &partly, PRICE - 2_000).await;
    let (whole_status, whole) = payout(&money, &wholly, PRICE).await;

    assert_eq!(stale_status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["error"], "PAYOUT_QUOTE_STALE", "{stale}");
    assert_eq!(over_status, StatusCode::CONFLICT, "{over}");
    assert_eq!(over["error"], "PAYMENT_DEBIT_OF_ANOTHER_AMOUNT", "{over}");
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["owed"], PRICE - 2_000, "{recorded}");
    assert_eq!(whole_status, StatusCode::CONFLICT, "{whole}");
    assert_eq!(whole["error"], "PAYOUT_QUOTE_STALE", "{whole}");
    assert_eq!(entries_of(&money, &wholly).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_payouts_of_one_merchant_are_not_both_recorded_over_what_the_merchant_is_owed() {
    let money = Money::start().await;
    let merchant = new_member();
    let (first, second) = (
        paid_by(&money, &merchant, 70).await,
        paid_by(&money, &merchant, 70).await,
    );
    sqlx::query(
        "UPDATE account_balance SET booked = 100 WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(&merchant)
    .execute(money.owner.pool())
    .await
    .unwrap();

    let answers = concurrently(2, {
        let requests = std::sync::Mutex::new(vec![
            money.payout_request(&asked(&first, 70)).await,
            money.payout_request(&asked(&second, 70)).await,
        ]);
        move || answered(requests.lock().unwrap().pop().unwrap())
    })
    .await;

    let recorded = answers
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .count();
    let short = answers
        .iter()
        .filter(|(_, answer)| answer["error"] == "PAYABLE_SHORT")
        .count();
    assert_eq!((recorded, short), (1, 1), "{answers:?}");
    assert_eq!(
        obligations_of(&money, &first).await + obligations_of(&money, &second).await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_refused_when_the_merchant_has_no_balance_row() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    sqlx::query(
        "DELETE FROM account_balance WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1",
    )
    .bind(&paid.merchant)
    .execute(money.owner.pool())
    .await
    .unwrap();

    let (status, refused) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYABLE_SHORT", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_recorded_without_an_obligation_is_refused_for_a_batch_and_gets_it_from_the_run_that_proves()
 {
    let money = Money::start().await;
    let paid = paid(&money).await;
    payout(&money, &paid, PRICE).await;
    for of_the_payment in [
        "DELETE FROM payout_batch_input WHERE payment_id::text = $1",
        "DELETE FROM payout_obligation WHERE payment_id::text = $1",
    ] {
        sqlx::query(of_the_payment)
            .bind(&paid.payment_id)
            .execute(money.owner.pool())
            .await
            .unwrap();
    }

    let (status, again) = payout(&money, &paid, PRICE).await;
    let unproved = obligations_of(&money, &paid).await;
    let round = money.prove_the_payouts_recorded_before().await;
    let (status_once_proved, once_proved) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
    assert_eq!(unproved, 0);
    assert_eq!(round, (1, 0));
    assert_eq!(status_once_proved, StatusCode::CONFLICT, "{once_proved}");
    assert_eq!(
        once_proved["error"], "PAYOUT_RECORDED_OTHERWISE",
        "{once_proved}"
    );
    assert_eq!(
        provenance_of(&money, &paid).await,
        ("VERIFIED_LEGACY".to_owned(), None)
    );
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payouts_recorded_before_get_an_obligation_only_where_the_ledger_proves_it() {
    let money = Money::start().await;
    let (proven, of_another_debit) = (paid(&money).await, paid(&money).await);
    payout(&money, &proven, PRICE).await;
    payout(&money, &of_another_debit, PRICE).await;
    money
        .execute(&format!(
            "DELETE FROM payout_batch_input; DELETE FROM payout_obligation; \
             UPDATE ledger_command SET fingerprint = 'another' WHERE business_id = '{}'; \
             INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:not-a-number', now())",
            of_another_debit.payment_id
        ))
        .await;

    let round = money.prove_the_payouts_recorded_before().await;
    let again = money.prove_the_payouts_recorded_before().await;

    assert_eq!(round, (1, 2));
    assert_eq!(again, (0, 0));
    assert_eq!(
        provenance_of(&money, &proven).await,
        ("VERIFIED_LEGACY".to_owned(), None)
    );
    assert_eq!(obligations_of(&money, &of_another_debit).await, 0);
    let unproven: Vec<(String, String)> =
        sqlx::query_as("SELECT entry_key, reason FROM payout_obligation_unproven ORDER BY reason")
            .fetch_all(money.database.pool())
            .await
            .unwrap();
    assert_eq!(
        unproven,
        vec![
            (
                format!("payout:{}", of_another_debit.payment_id),
                "COMMAND_RECORDED_OTHERWISE".to_owned()
            ),
            (
                "payout:not-a-number".to_owned(),
                "KEY_NOT_OF_A_PAYMENT".to_owned()
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_the_ledger_could_not_prove_stays_apart_when_a_batch_names_its_debit() {
    let money = Money::start().await;
    let merchant = new_member();
    let payer = money.member_with_balance(PRICE).await;
    let paid = Paid {
        payment_id: new_member(),
        debit: format!("debit-{}", new_member()),
        payer: payer.clone(),
        merchant: merchant.clone(),
    };
    money.pay(&paid.debit, &payer, &merchant, PRICE, "0").await;
    payout(&money, &paid, PRICE).await;
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;

    let round = money.prove_the_payouts_recorded_before().await;
    let unproven: Vec<String> = sqlx::query_scalar("SELECT reason FROM payout_obligation_unproven")
        .fetch_all(money.database.pool())
        .await
        .unwrap();
    let (status, again) = payout(&money, &paid, PRICE).await;

    assert_eq!(round, (0, 1));
    assert_eq!(unproven, ["NO_DEBIT_UNDER_THE_PAYMENT"]);
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
    assert_eq!(obligations_of(&money, &paid).await, 0);
    assert_eq!(entries_of(&money, &paid).await, 1);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven \
                 WHERE entry_key = $1 AND reason = 'NO_DEBIT_UNDER_THE_PAYMENT'",
                &format!("payout:{}", paid.payment_id)
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_payment_asked_at_once_under_two_debits_is_recorded_once_and_refused_once() {
    let money = Money::start().await;
    for _ in 0..5 {
        let first = paid(&money).await;
        let payer = money.member_with_balance(PRICE).await;
        let other = Paid {
            payment_id: first.payment_id.clone(),
            debit: format!("debit-{}", new_member()),
            payer: payer.clone(),
            merchant: first.merchant.clone(),
        };
        money
            .pay(&other.debit, &payer, &other.merchant, PRICE, "0")
            .await;

        let (one, two) = tokio::join!(payout(&money, &first, PRICE), payout(&money, &other, PRICE));

        let mut answers = [one.0, two.0];
        answers.sort();
        assert_eq!(
            answers,
            [StatusCode::OK, StatusCode::CONFLICT],
            "{} {}",
            one.1,
            two.1
        );
        assert_eq!(entries_of(&money, &first).await, 1);
        assert_eq!(obligations_of(&money, &first).await, 1);
    }
}

async fn paid_again_under(money: &Money, debit: &str, merchant: &str) -> Paid {
    let payer = money.member_with_balance(PRICE).await;
    money.pay(debit, &payer, merchant, PRICE, "0").await;
    Paid {
        payment_id: new_member(),
        debit: debit.to_owned(),
        payer,
        merchant: merchant.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_whose_debit_backs_another_obligation_is_refused_and_kept_apart() {
    let money = Money::start().await;
    let merchant = new_member();
    let first = paid_again_under(&money, &format!("debit-{}", new_member()), &merchant).await;
    paid_again_under(&money, &format!("debit-{}", new_member()), &merchant).await;
    payout(&money, &first, PRICE).await;
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;
    let second = Paid {
        payment_id: new_member(),
        debit: first.debit.clone(),
        payer: first.payer.clone(),
        merchant: merchant.clone(),
    };
    let (recorded, of_the_second) = payout(&money, &second, PRICE).await;
    assert_eq!(recorded, StatusCode::OK, "{of_the_second}");

    let (status, again) = payout(&money, &first, PRICE).await;
    let round = money.prove_the_payouts_recorded_before().await;

    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
    assert_eq!(round, (0, 1));
    assert_eq!(obligations_of(&money, &first).await, 0);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven \
                 WHERE entry_key = $1 AND reason = 'NO_DEBIT_UNDER_THE_PAYMENT'",
                &format!("payout:{}", first.payment_id)
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_whose_debit_is_held_by_the_obligation_of_another_payment_is_kept_apart_by_the_run_that_proves()
 {
    let money = Money::start().await;
    let (first, other) = (paid(&money).await, paid(&money).await);
    payout(&money, &first, PRICE).await;
    payout(&money, &other, PRICE).await;
    for of_the_first in [
        "DELETE FROM payout_batch_input WHERE payment_id::text = $1",
        "DELETE FROM payout_obligation WHERE payment_id::text = $1",
    ] {
        sqlx::query(of_the_first)
            .bind(&first.payment_id)
            .execute(money.owner.pool())
            .await
            .unwrap();
    }
    sqlx::query("UPDATE payout_obligation SET debit_request_id = $1 WHERE payment_id::text = $2")
        .bind(&first.debit)
        .bind(&other.payment_id)
        .execute(money.owner.pool())
        .await
        .unwrap();

    let round = money.prove_the_payouts_recorded_before().await;

    assert_eq!(round, (0, 1));
    assert_eq!(obligations_of(&money, &first).await, 0);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven \
                 WHERE entry_key = $1 AND reason = 'DEBIT_OF_ANOTHER_OBLIGATION'",
                &format!("payout:{}", first.payment_id)
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_asked_again_under_a_debit_the_ledger_does_not_name_gets_no_obligation() {
    let money = Money::start().await;
    let first = paid(&money).await;
    let other = paid_again_under(&money, &format!("debit-{}", new_member()), &first.merchant).await;
    payout(&money, &first, PRICE).await;
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation; DELETE FROM ledger_command")
        .await;
    let under_another_debit = Paid {
        payment_id: first.payment_id.clone(),
        debit: other.debit.clone(),
        payer: first.payer.clone(),
        merchant: first.merchant.clone(),
    };

    let (status, again) = payout(&money, &under_another_debit, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
    assert_eq!(obligations_of(&money, &first).await, 0);
    assert_eq!(entries_of(&money, &first).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_debit_of_a_payment_whose_payout_has_no_obligation_yet_backs_no_other_payout() {
    let money = Money::start().await;
    let first = paid(&money).await;
    paid_again_under(&money, &format!("debit-{}", new_member()), &first.merchant).await;
    payout(&money, &first, PRICE).await;
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;
    let other = Paid {
        payment_id: new_member(),
        debit: first.debit.clone(),
        payer: first.payer.clone(),
        merchant: first.merchant.clone(),
    };

    let (status, refused) = payout(&money, &other, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE");
    assert_eq!(entries_of(&money, &other).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_over_what_is_booked_is_short_also_while_a_hold_is_open() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    money
        .execute(&format!(
            "UPDATE account_balance SET booked = {}, reserved = 10 \
             WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = '{}'",
            PRICE - 1,
            paid.merchant
        ))
        .await;

    let (status, refused) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYABLE_SHORT");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_or_a_merchant_written_with_a_leading_zero_is_not_a_payout() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    let zero_before = |what: &str| {
        Paid {
            payment_id: paid.payment_id.clone(),
            debit: paid.debit.clone(),
            payer: paid.payer.clone(),
            merchant: paid.merchant.clone(),
        }
        .with(what)
    };

    let (payment, of_the_payment) = payout(&money, &zero_before("payment"), PRICE).await;
    let (merchant, of_the_merchant) = payout(&money, &zero_before("merchant"), PRICE).await;

    assert_eq!(payment, StatusCode::BAD_REQUEST, "{of_the_payment}");
    assert_eq!(merchant, StatusCode::BAD_REQUEST, "{of_the_merchant}");
    assert_eq!(entries_of(&money, &paid).await, 0);
}

impl Paid {
    fn with(mut self, zero_before: &str) -> Self {
        match zero_before {
            "payment" => self.payment_id = format!("0{}", self.payment_id),
            _ => self.merchant = format!("0{}", self.merchant),
        }
        self
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_that_cannot_be_read_does_not_keep_the_ones_after_it_from_being_proved() {
    let money = Money::start().await;
    let mut both = [paid(&money).await, paid(&money).await];
    both.sort_by(|one, other| one.payment_id.cmp(&other.payment_id));
    let [not_read, proven] = both;
    payout(&money, &not_read, PRICE).await;
    payout(&money, &proven, PRICE).await;
    money
        .execute(&format!(
            "DELETE FROM payout_batch_input; DELETE FROM payout_obligation; \
             INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('refund:without-a-line', now()); \
             INSERT INTO payment_refund \
               (entry_key, payment_id, refund_id, debit_request_id, payer_id, merchant_id, amount, fee) \
             VALUES ('refund:without-a-line', {}, 1, '{}', {}, {}, 1, 0)",
            not_read.payment_id, not_read.debit, not_read.payer, not_read.merchant
        ))
        .await;

    let round = money.prove_the_payouts_recorded_before().await;

    assert_eq!(round, (1, 0));
    assert_eq!(obligations_of(&money, &proven).await, 1);
    assert_eq!(obligations_of(&money, &not_read).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_key_written_with_a_leading_zero_is_kept_apart_and_takes_the_place_of_no_payment()
{
    let money = Money::start().await;
    let paid = paid(&money).await;
    money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:0{payment}', now()); \
             INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) VALUES \
             ('payout:0{payment}', 'MERCHANT_PAYABLES', '{merchant}', 1), \
             ('payout:0{payment}', 'MERCHANT_PAYABLES', '{merchant}', -1)",
            payment = paid.payment_id,
            merchant = paid.merchant
        ))
        .await;

    let round = money.prove_the_payouts_recorded_before().await;
    let (status, recorded) = payout(&money, &paid, PRICE).await;

    assert_eq!(round, (0, 1));
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["recorded"], "NOW", "{recorded}");
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven \
                 WHERE entry_key = $1 AND reason = 'KEY_NOT_OF_A_PAYMENT'",
                &format!("payout:0{}", paid.payment_id)
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_asked_again_gets_no_obligation_under_the_debit_of_another_recorded_payout()
 {
    let money = Money::start().await;
    let other = paid(&money).await;
    paid_again_under(&money, &format!("debit-{}", new_member()), &other.merchant).await;
    let under_the_debit_of_the_other = Paid {
        payment_id: new_member(),
        debit: other.debit.clone(),
        payer: other.payer.clone(),
        merchant: other.merchant.clone(),
    };
    payout(&money, &under_the_debit_of_the_other, PRICE).await;
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;
    let (status, recorded) = payout(&money, &other, PRICE).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    money
        .execute("DELETE FROM payout_batch_input; DELETE FROM payout_obligation")
        .await;

    let (status, again) = payout(&money, &under_the_debit_of_the_other, PRICE).await;
    money.prove_the_payouts_recorded_before().await;

    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
    assert_eq!(
        obligations_of(&money, &under_the_debit_of_the_other).await,
        0
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven \
                 WHERE entry_key = $1 AND reason = 'NO_DEBIT_UNDER_THE_PAYMENT'",
                &format!("payout:{}", under_the_debit_of_the_other.payment_id)
            )
            .await,
        1
    );
}

fn binding(paid: &Paid) -> PayoutObligation {
    PayoutObligation::asked(&paid.payment_id, &paid.debit, &paid.merchant, PRICE, 0)
}

async fn control(money: &Money) -> Control {
    sqlx::query_as("SELECT incarnation, revision FROM payout_control")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn offset_payout(money: &Money, offset: i64) -> PayoutObligation {
    let first = paid(money).await;
    assert_eq!(payout(money, &first, PRICE).await.0, StatusCode::OK);
    let (status, response) = money
        .post_json(
            "/ledger/refund-decisions",
            &json!({
                "paymentId": first.payment_id, "refundId": new_member(),
                "debitRequestId": first.debit, "payerId": first.payer,
                "merchantId": first.merchant, "amount": offset, "fee": 0, "afterPayout": true
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let next = paid_by(money, &first.merchant, PRICE).await;
    let mut with_offset = asked(&next, PRICE);
    with_offset["offset"] = json!(offset);
    let (status, recorded) = money.record_payout_once(&with_offset).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["sent"], PRICE - offset);
    PayoutObligation {
        offset,
        ..binding(&next)
    }
}

async fn approve_limit(money: &Money, merchant: Option<&str>, count: i64) {
    let approved = if merchant.is_some() {
        "INSERT INTO payout_merchant_limit (currency, merchant_id, maximum) VALUES ('KRW', $1, $2)"
    } else {
        "WITH used AS (
             INSERT INTO payout_usage (currency, incarnation, round_id, round_amount, unresolved_amount)
             SELECT 'KRW', incarnation, 1, 0, 0 FROM payout_control)
         INSERT INTO payout_total_limit (currency, round_amount, unresolved_amount)
         SELECT 'KRW', $2, $2 WHERE $1::bigint IS NULL"
    };
    sqlx::query(approved)
        .bind(merchant.map(|m| m.parse::<i64>().unwrap()))
        .bind(count * PRICE)
        .execute(money.owner.pool())
        .await
        .unwrap();
}

async fn blocked_by(pool: &sqlx::PgPool, blocker: i32) -> i32 {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let waiting = sqlx::query_scalar(
                "SELECT pid FROM pg_locks WHERE NOT granted AND $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(blocker)
            .fetch_optional(pool)
            .await
            .unwrap();
            if let Some(pid) = waiting {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

async fn posted(money: &Money, merchant: &str) -> PayoutObligation {
    let payment = paid_by(money, merchant, PRICE).await;
    assert_eq!(payout(money, &payment, PRICE).await.0, StatusCode::OK);
    binding(&payment)
}
