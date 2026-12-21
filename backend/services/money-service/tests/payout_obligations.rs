mod support;

use money_service::{
    adapter::payout_control::{Control, DispatchEvidence, inspect_dispatch},
    domain::PayoutObligation,
};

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

fn payout_of(money: &Money, paid: &Paid, owed: i64) -> reqwest::RequestBuilder {
    money
        .client()
        .post(format!("{}/ledger/payouts", money.service))
        .header("content-type", "application/json")
        .header("x-jaypay-service", "payment-service")
        .body(
            json!({
                "paymentId": paid.payment_id,
                "debitRequestId": paid.debit,
                "merchantId": paid.merchant,
                "amount": owed,
            })
            .to_string(),
        )
}

async fn payout(money: &Money, paid: &Paid, owed: i64) -> (StatusCode, Value) {
    money.send_once(payout_of(money, paid, owed)).await
}

async fn refund(money: &Money, paid: &Paid, amount: i64) {
    let (status, body) = money
        .post_json(
            "/ledger/refunds",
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
    let money = Money::start().await;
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

async fn stop_every_payout(money: &Money) {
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
    let money = Money::start().await;
    let paid = paid(&money).await;

    let answers = concurrently(8, || {
        let request = payout_of(&money, &paid, PRICE);
        async move {
            let response = request.send().await.unwrap();
            let status = response.status();
            (status, response.json::<Value>().await.unwrap())
        }
    })
    .await;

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
    assert_eq!(
        provenance_of(&money, &paid).await,
        ("PRE_ENFORCEMENT".to_owned(), None)
    );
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
            payout_of(&money, &first, 70),
            payout_of(&money, &second, 70),
        ]);
        move || {
            let request = requests.lock().unwrap().pop().unwrap();
            async move {
                let response = request.send().await.unwrap();
                let status = response.status();
                (status, response.json::<Value>().await.unwrap())
            }
        }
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
async fn a_payout_recorded_without_an_obligation_gets_it_when_it_is_asked_again() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    payout(&money, &paid, PRICE).await;
    sqlx::query("DELETE FROM payout_obligation WHERE payment_id::text = $1")
        .bind(&paid.payment_id)
        .execute(money.owner.pool())
        .await
        .unwrap();

    let (status, again) = payout(&money, &paid, PRICE).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["recorded"], "BEFORE", "{again}");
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
            "DELETE FROM payout_obligation; \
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
async fn a_payout_the_ledger_could_not_prove_is_proved_by_a_request_that_names_its_debit() {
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
    money.execute("DELETE FROM payout_obligation").await;

    let round = money.prove_the_payouts_recorded_before().await;
    let unproven: Vec<String> = sqlx::query_scalar("SELECT reason FROM payout_obligation_unproven")
        .fetch_all(money.database.pool())
        .await
        .unwrap();
    let (status, again) = payout(&money, &paid, PRICE).await;

    assert_eq!(round, (0, 1));
    assert_eq!(unproven, ["NO_DEBIT_UNDER_THE_PAYMENT"]);
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        provenance_of(&money, &paid).await,
        ("VERIFIED_LEGACY".to_owned(), None)
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation_unproven WHERE entry_key <> $1",
                ""
            )
            .await,
        0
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
    money.execute("DELETE FROM payout_obligation").await;
    let second = Paid {
        payment_id: new_member(),
        debit: first.debit.clone(),
        payer: first.payer.clone(),
        merchant: merchant.clone(),
    };
    let (recorded, of_the_second) = payout(&money, &second, PRICE).await;
    assert_eq!(recorded, StatusCode::OK, "{of_the_second}");

    let (status, again) = payout(&money, &first, PRICE).await;

    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_RECORDED_OTHERWISE", "{again}");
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
        .execute("DELETE FROM payout_obligation; DELETE FROM ledger_command")
        .await;
    let under_another_debit = Paid {
        payment_id: first.payment_id.clone(),
        debit: other.debit.clone(),
        payer: first.payer.clone(),
        merchant: first.merchant.clone(),
    };

    let (status, again) = payout(&money, &under_another_debit, PRICE).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["recorded"], "BEFORE", "{again}");
    assert_eq!(again["debitRequestId"], Value::Null, "{again}");
    assert_eq!(obligations_of(&money, &first).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_debit_of_a_payment_whose_payout_has_no_obligation_yet_backs_no_other_payout() {
    let money = Money::start().await;
    let first = paid(&money).await;
    paid_again_under(&money, &format!("debit-{}", new_member()), &first.merchant).await;
    payout(&money, &first, PRICE).await;
    money.execute("DELETE FROM payout_obligation").await;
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
    assert_eq!(of_the_payment["error"], "INVALID_PAYMENT_ID");
    assert_eq!(merchant, StatusCode::BAD_REQUEST, "{of_the_merchant}");
    assert_eq!(of_the_merchant["error"], "INVALID_MEMBERSHIP_ID");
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
            "DELETE FROM payout_obligation; \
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
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('payout:0{}', now())",
            paid.payment_id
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
    money.execute("DELETE FROM payout_obligation").await;
    let (status, recorded) = payout(&money, &other, PRICE).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    money.execute("DELETE FROM payout_obligation").await;

    let (status, again) = payout(&money, &under_the_debit_of_the_other, PRICE).await;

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
                 WHERE entry_key = $1 AND reason = 'DEBIT_OF_ANOTHER_OBLIGATION'",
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

async fn evidence(money: &Money, seen: Control, binding: &PayoutObligation) -> DispatchEvidence {
    let mut tx = money.database.begin().await.unwrap();
    let result = inspect_dispatch(&mut tx, seen, binding).await.unwrap();
    tx.rollback().await.unwrap();
    result
}

async fn exclusive_control_available(money: &Money) -> bool {
    sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext('payout_control'))")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_evidence_under_a_stop_cannot_be_the_original_payout_record() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    assert_eq!(payout(&money, &paid, PRICE).await.0, StatusCode::OK);
    let seen = control(&money).await;
    let asked = binding(&paid);
    let mut tx = money.database.begin().await.unwrap();
    assert_eq!(
        inspect_dispatch(&mut tx, seen, &asked).await.unwrap(),
        DispatchEvidence::Matches
    );
    assert!(!exclusive_control_available(&money).await);
    tx.rollback().await.unwrap();
    assert_eq!(
        evidence(&money, seen, &asked).await,
        DispatchEvidence::Matches
    );
    stop_every_payout(&money).await;
    let (status, again) = payout(&money, &paid, PRICE).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["recorded"], "BEFORE");
    assert_eq!(
        evidence(&money, seen, &asked).await,
        DispatchEvidence::StaleControl
    );
    assert_eq!(
        evidence(&money, control(&money).await, &asked).await,
        DispatchEvidence::Blocked
    );
    assert_eq!(entries_of(&money, &paid).await, 1);
    assert_eq!(obligations_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_evidence_requires_the_current_control_and_the_exact_unconfirmed_obligation() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let asked = binding(&paid);
    let seen = control(&money).await;
    assert_eq!(
        evidence(&money, seen, &asked).await,
        DispatchEvidence::Unproven
    );
    assert_eq!(payout(&money, &paid, PRICE).await.0, StatusCode::OK);
    let wrong = Control {
        incarnation: uuid::Uuid::new_v4(),
        ..seen
    };
    assert_eq!(
        evidence(&money, wrong, &asked).await,
        DispatchEvidence::StaleControl
    );
    for change in [
        |p: &mut PayoutObligation| p.payment_id = new_member(),
        |p: &mut PayoutObligation| p.debit_request_id = new_member(),
        |p: &mut PayoutObligation| p.entry_key = new_member(),
        |p: &mut PayoutObligation| p.merchant_id = new_member(),
        |p: &mut PayoutObligation| p.owed += 1,
        |p: &mut PayoutObligation| p.offset += 1,
        |p: &mut PayoutObligation| p.control_revision = Some(0),
    ] {
        let mut other = asked.clone();
        change(&mut other);
        assert_eq!(
            evidence(&money, seen, &other).await,
            DispatchEvidence::Unproven
        );
    }
    assert_eq!(
        evidence(&money, seen, &asked).await,
        DispatchEvidence::Matches
    );
    let mut stale = money.database.begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *stale)
        .await
        .unwrap();
    let before: Control = sqlx::query_as("SELECT incarnation, revision FROM payout_control")
        .fetch_one(&mut *stale)
        .await
        .unwrap();
    let (status, response) = money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({"paymentId": paid.payment_id}).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(
        inspect_dispatch(&mut stale, before, &asked).await.unwrap(),
        DispatchEvidence::Unproven
    );
    stale.rollback().await.unwrap();
    assert_eq!(
        evidence(&money, control(&money).await, &asked).await,
        DispatchEvidence::Unproven
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_evidence_does_not_accept_an_obligation_from_before_enforcement() {
    let money = Money::start().await;
    let paid = paid(&money).await;
    assert_eq!(payout(&money, &paid, PRICE).await.0, StatusCode::OK);
    assert_eq!(
        evidence(&money, control(&money).await, &binding(&paid)).await,
        DispatchEvidence::Unproven
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dispatch_evidence_refuses_a_payout_fully_offset_against_a_refund() {
    let money = enforcing().await;
    let first = paid(&money).await;
    assert_eq!(payout(&money, &first, PRICE).await.0, StatusCode::OK);
    let (status, response) = money
        .post_json(
            "/ledger/refunds",
            &json!({
                "paymentId": first.payment_id, "refundId": new_member(),
                "debitRequestId": first.debit, "payerId": first.payer,
                "merchantId": first.merchant, "amount": PRICE, "fee": 0, "afterPayout": true
            })
            .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let next = paid_by(&money, &first.merchant, PRICE).await;
    let (status, recorded) = money.post_json("/ledger/payouts", &json!({
        "paymentId": next.payment_id, "debitRequestId": next.debit, "merchantId": next.merchant,
        "amount": PRICE, "offset": PRICE
    }).to_string()).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["sent"], 0);
    let asked = PayoutObligation {
        offset: PRICE,
        ..binding(&next)
    };
    assert_eq!(
        evidence(&money, control(&money).await, &asked).await,
        DispatchEvidence::Unproven
    );
}
