mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Money, new_member};
use tokio::time::{sleep, timeout};

const CALLER: &str = "payment-service";
const VOID: &str = "/ledger/refunds/void";
const DECIDED_BY_THE_LEDGER: &str = "/ledger/refund-decisions";
const PRICE: i64 = 10_000;

async fn sent(money: &Money, caller: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", caller)
                .body(body.to_string()),
        )
        .await
}

struct Paid {
    payment_id: i64,
    payer: String,
    merchant: String,
}

impl Paid {
    async fn on(money: &Money, payment_id: i64) -> Self {
        let paid = Self {
            payment_id,
            payer: money.member_with_balance(PRICE).await,
            merchant: new_member(),
        };
        money
            .pay(&paid.debit(), &paid.payer, &paid.merchant, PRICE, "300")
            .await;
        paid
    }

    fn debit(&self) -> String {
        format!("payment-{}-decrease", self.payment_id)
    }

    fn refund(&self, refund_id: i64) -> Value {
        json!({
            "paymentId": self.payment_id.to_string(),
            "refundId": refund_id.to_string(),
            "debitRequestId": self.debit(),
            "payerId": self.payer,
            "merchantId": self.merchant,
            "amount": 1000,
            "fee": 30,
            "afterPayout": false,
        })
    }

    fn named(&self, refund_id: i64) -> Value {
        json!({"paymentId": self.payment_id.to_string(), "refundId": refund_id.to_string()})
    }

    fn told(&self, refund_id: i64, outcome: &str) -> (StatusCode, Value) {
        let mut told = self.named(refund_id);
        told["outcome"] = json!(outcome);
        (StatusCode::OK, told)
    }
}

async fn entries_of_refunds(money: &Money) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'refund:%'")
        .fetch_one(money.owner.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_refund_made_void_is_never_recorded_and_another_refund_of_the_payment_is() {
    let money = Money::start().await;
    let paid = Paid::on(&money, 1).await;

    for _ in 0..2 {
        assert_eq!(
            sent(&money, CALLER, VOID, &paid.named(1)).await,
            paid.told(1, "VOIDED")
        );
    }

    let (status, refused) = sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &paid.refund(1)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REFUND_VOIDED", "{refused}");
    assert_eq!(money.balance_of(&paid.payer).await, 0);
    assert_eq!(entries_of_refunds(&money).await, 0);
    let (status, kept) = sent(
        &money,
        CALLER,
        "/ledger/refund-records",
        &json!({"refunds": [paid.named(1)]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["refunds"][0]["records"], "NOTHING", "{kept}");

    let (status, recorded) = sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &paid.refund(2)).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(money.balance_of(&paid.payer).await, 1000);
}

#[tokio::test]
async fn a_refund_the_ledger_recorded_is_not_made_void_and_is_answered_again() {
    let money = Money::start().await;
    let paid = Paid::on(&money, 1).await;
    let first = sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &paid.refund(1)).await;
    assert_eq!(first.0, StatusCode::OK, "{first:?}");

    assert_eq!(
        sent(&money, CALLER, VOID, &paid.named(1)).await,
        paid.told(1, "RECORDED")
    );

    assert_eq!(
        sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &paid.refund(1)).await,
        first
    );
    assert_eq!(money.balance_of(&paid.payer).await, 1000);
    let voids: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ledger_command WHERE scope = 'PAYMENT_REFUND_VOID'",
    )
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(voids, 0);
}

async fn waiting_for_a_lock(money: &Money) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND datname = current_database()",
    )
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
}

async fn until_waiting(money: &Money, count: i64) {
    timeout(Duration::from_secs(20), async {
        while waiting_for_a_lock(money).await < count {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the requests wait for the debit of the payment");
}

#[tokio::test]
async fn a_refund_and_its_void_that_wait_for_each_other_end_as_the_first_of_them() {
    let money = Money::start().await;
    for (payment_id, void_first) in [(1, true), (2, false)] {
        let paid = Paid::on(&money, payment_id).await;
        let mut debit = money.owner.pool().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM wallet_change WHERE request_id = $1 FOR UPDATE")
            .bind(paid.debit())
            .execute(&mut *debit)
            .await
            .unwrap();
        let (named, refund) = (paid.named(1), paid.refund(1));
        let second_after_the_first = async {
            until_waiting(&money, 1).await;
        };
        let (voided, recorded) = if void_first {
            let (voided, recorded, ()) = tokio::join!(
                sent(&money, CALLER, VOID, &named),
                async {
                    second_after_the_first.await;
                    sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &refund).await
                },
                async {
                    until_waiting(&money, 2).await;
                    debit.commit().await.unwrap();
                }
            );
            (voided, recorded)
        } else {
            let (recorded, voided, ()) = tokio::join!(
                sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &refund),
                async {
                    second_after_the_first.await;
                    sent(&money, CALLER, VOID, &named).await
                },
                async {
                    until_waiting(&money, 2).await;
                    debit.commit().await.unwrap();
                }
            );
            (voided, recorded)
        };
        if void_first {
            assert_eq!(voided, paid.told(1, "VOIDED"));
            assert_eq!(recorded.0, StatusCode::CONFLICT, "{recorded:?}");
            assert_eq!(recorded.1["error"], "REFUND_VOIDED");
            assert_eq!(money.balance_of(&paid.payer).await, 0);
        } else {
            assert_eq!(recorded.0, StatusCode::OK, "{recorded:?}");
            assert_eq!(voided, paid.told(1, "RECORDED"));
            assert_eq!(money.balance_of(&paid.payer).await, 1000);
        }
    }
}

#[tokio::test]
async fn refunds_and_voids_sent_at_once_agree_on_what_became_of_each_refund() {
    let money = Money::start().await;
    let paid = Paid::on(&money, 1).await;
    let mut recorded_refunds = 0;
    for refund_id in 1..=10 {
        let (named, refund) = (paid.named(refund_id), paid.refund(refund_id));
        let (voided, recorded, again) = tokio::join!(
            sent(&money, CALLER, VOID, &named),
            sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &refund),
            sent(&money, CALLER, DECIDED_BY_THE_LEDGER, &refund),
        );
        let outcome = if recorded.0 == StatusCode::OK {
            recorded_refunds += 1;
            "RECORDED"
        } else {
            assert_eq!(recorded.1["error"], "REFUND_VOIDED", "{recorded:?}");
            "VOIDED"
        };
        assert_eq!(voided, paid.told(refund_id, outcome));
        assert_eq!(recorded, again);
    }
    assert_eq!(entries_of_refunds(&money).await, recorded_refunds);
    assert_eq!(money.balance_of(&paid.payer).await, 1000 * recorded_refunds);
}

#[tokio::test]
async fn only_the_service_of_the_payments_makes_a_refund_void_and_only_of_a_payment_the_ledger_holds()
 {
    let money = Money::start().await;
    let paid = Paid::on(&money, 1).await;

    let (status, refused) = sent(&money, "remittance-service", VOID, &paid.named(1)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "PAYMENTS_NOT_FOR_THIS_SERVICE");
    let missing = json!({"paymentId": "2", "refundId": "1"});
    let (status, refused) = sent(&money, CALLER, VOID, &missing).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYMENT_DEBIT_NOT_IN_LEDGER");
    for (body, error) in [
        (json!({"refundId": "1"}), "INVALID_PAYMENT_ID"),
        (json!({"paymentId": "1"}), "INVALID_REFUND_ID"),
        (
            json!({"paymentId": "1", "refundId": "x"}),
            "INVALID_REFUND_ID",
        ),
    ] {
        let (status, refused) = sent(&money, CALLER, VOID, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["error"], error);
    }
    let voids: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ledger_command WHERE scope = 'PAYMENT_REFUND_VOID'",
    )
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(voids, 0);
}
