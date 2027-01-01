use payment_service::application::{HeldRun, SettlementRun, StoreFailed};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;

use super::{
    paying::{FRIDAY, Fault, Paying, TEN},
    until_waits_for,
};
use crate::support::{business_zone, ledger::backend_pid};

const NET: i64 = 9_700;
const PRICE: i64 = 10_000;
const STOP: &str = "/ledger/payout-blocks/by-payment-check";
const PREPARE: &str = "/banking/payout-batches/prepare";
const PAYOUT: &str = "PAYOUT_DIFFERS";
const CONTROL_ROW: &str = "FROM payout_control";

struct Unleased;

impl HeldRun for Unleased {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        Ok(true)
    }

    fn recorded_payouts(&self, _: usize) {}
}

struct Shop {
    paying: Paying,
    one: String,
    other: String,
    ids: [i64; 2],
}

async fn two_merchants_with_a_payment_each() -> Shop {
    let paying = Paying::start().await;
    let one = paying.merchant("1042", "1001").await;
    let other = paying.merchant("1043", "1002").await;
    let ids = [
        paying.pays(&one, PRICE).await,
        paying.pays(&other, PRICE).await,
    ];
    paying.shows(FRIDAY, TEN).await;
    Shop {
        paying,
        one,
        other,
        ids,
    }
}

impl Shop {
    async fn found(&self, payment: i64, kind: &str, ledger_merchant: Option<&str>) -> i64 {
        let ledger_merchant = ledger_merchant.unwrap_or("NULL");
        sqlx::query_scalar(AssertSqlSafe(format!(
            "WITH pass AS (INSERT INTO payment_ledger_pass \
                 (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at, phase, \
                  ended_at, result, findings, gave_up) \
                 VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 'INCOMPLETE', 1, true) RETURNING pass_id) \
             INSERT INTO payment_ledger_finding \
                 (payment_id, refund_id, kind, first_pass_id, last_pass_id, payment_service, ledger, \
                  ledger_merchant) \
             SELECT {payment}, CASE WHEN '{kind}' LIKE 'REFUND%' THEN 1 END, '{kind}', pass_id, pass_id, \
                 'the payment', 'the ledger', {ledger_merchant} FROM pass RETURNING finding_id"
        )))
        .fetch_one(self.paying.pay.pool())
        .await
        .unwrap()
    }

    async fn acted(&self, finding: i64, action: &str, sides: Value) {
        let mut body = json!({
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "Looked at both sides", "reference": "INC-735",
        });
        body.as_object_mut()
            .unwrap()
            .extend(sides.as_object().unwrap().clone());
        let answer = reqwest::Client::new()
            .post(format!(
                "{}/payment/ledger-findings/{finding}/{action}",
                self.paying.front()
            ))
            .header("x-jaypay-staff", "manager-kim")
            .header("x-jaypay-staff-roles", "operator,settlement-manager")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let body = answer.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn accepted(&self, finding: i64) {
        let sides = json!({"paymentService": "the payment", "ledger": "the ledger"});
        self.acted(finding, "accept", sides).await;
    }

    async fn stops(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT cause, merchant_id FROM payout_block WHERE closed_at IS NULL \
             ORDER BY merchant_id NULLS FIRST",
        )
        .fetch_all(self.paying.batches().money.database.pool())
        .await
        .unwrap()
    }

    async fn opened(&self) -> i64 {
        self.paying
            .batches()
            .total("SELECT count(*) FROM payout_block")
            .await
    }

    async fn runs_until_the_stops_are(&self, expected: &[(String, Option<String>)]) {
        let instance = self.paying.instance().await;
        for _ in 0..20 {
            self.paying.runs(&instance).await;
            if self.stops().await == expected {
                return;
            }
        }
        panic!("the stops stay {:?}", self.stops().await);
    }

    async fn blocked(&self) -> Vec<String> {
        let mut blocked: Vec<String> = self
            .paying
            .waits()
            .await
            .into_iter()
            .filter(|(_, reason, _)| reason == "BLOCKED")
            .map(|(merchant, _, _)| merchant)
            .collect();
        blocked.sort();
        blocked
    }
}

fn of(merchant: &str) -> (String, Option<String>) {
    ("PAYMENT_CHECK".to_owned(), Some(merchant.to_owned()))
}

fn of_everyone() -> (String, Option<String>) {
    ("PAYMENT_CHECK".to_owned(), None)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_of_one_merchant_stops_its_payouts_and_the_other_is_paid_in_the_same_run() {
    let shop = two_merchants_with_a_payment_each().await;
    shop.found(shop.ids[0], PAYOUT, Some("1042")).await;
    let instance = shop.paying.instance().await;

    assert_eq!(shop.paying.runs(&instance).await, SettlementRun::PaidOut);

    assert_eq!(shop.stops().await, [of(&shop.one)]);
    assert_eq!(shop.blocked().await, std::slice::from_ref(&shop.one));
    shop.paying.sent_once_to(&[("1002", NET)]).await;
    for _ in 0..3 {
        shop.paying.runs(&instance).await;
    }
    assert_eq!(shop.paying.ledger.asked(STOP), 1);
    assert_eq!(shop.opened().await, 1);
    shop.paying.sent_once_to(&[("1002", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_finding_lets_its_merchant_be_paid_and_a_withdrawn_or_changed_one_stops_it_again()
 {
    let shop = two_merchants_with_a_payment_each().await;
    let finding = shop.found(shop.ids[0], PAYOUT, None).await;
    shop.runs_until_the_stops_are(&[of(&shop.one)]).await;

    shop.accepted(finding).await;
    shop.runs_until_the_stops_are(&[]).await;
    shop.acted(finding, "withdraw", json!({})).await;
    shop.runs_until_the_stops_are(&[of(&shop.one)]).await;
    assert_eq!(shop.opened().await, 2);
    shop.accepted(finding).await;
    shop.runs_until_the_stops_are(&[]).await;
    shop.paying
        .in_payment("UPDATE payment_ledger_finding SET ledger = 'the ledger changed'")
        .await;
    shop.runs_until_the_stops_are(&[of(&shop.one)]).await;
    shop.paying
        .in_payment(
            "UPDATE payment_ledger_finding SET cleared_at = now(), cleared_pass_id = last_pass_id",
        )
        .await;
    shop.runs_until_the_stops_are(&[]).await;
    assert_eq!(shop.opened().await, 3);

    shop.paying.pays_out(&shop.paying.instance().await).await;
    shop.paying
        .sent_once_to(&[("1001", NET), ("1002", NET)])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_that_is_not_of_the_money_of_a_merchant_stops_nobody() {
    let shop = two_merchants_with_a_payment_each().await;
    for kind in [
        "DEBIT_OF_A_FAILED_PAYMENT",
        "DEBIT_DIFFERS",
        "REFUND_DIFFERS",
        "NOT_COMPARED",
    ] {
        shop.found(shop.ids[0], kind, None).await;
    }
    let instance = shop.paying.instance().await;

    assert_eq!(shop.paying.runs(&instance).await, SettlementRun::PaidOut);

    assert_eq!(shop.paying.ledger.asked(STOP), 0);
    assert_eq!(shop.stops().await, []);
    shop.paying
        .sent_once_to(&[("1001", NET), ("1002", NET)])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_that_names_two_merchants_stops_both_and_one_that_names_none_stops_everyone() {
    let shop = two_merchants_with_a_payment_each().await;
    let both = shop.found(shop.ids[0], PAYOUT, Some("1043")).await;
    let instance = shop.paying.instance().await;

    shop.paying.runs(&instance).await;
    assert_eq!(shop.stops().await, [of(&shop.one), of(&shop.other)]);
    assert_eq!(shop.blocked().await, [shop.one.clone(), shop.other.clone()]);

    let nobody = shop.found(987_654, PAYOUT, None).await;
    assert_eq!(
        shop.paying.runs(&instance).await,
        SettlementRun::PayoutsStopped
    );
    assert_eq!(
        shop.stops().await,
        [of_everyone(), of(&shop.one), of(&shop.other)]
    );
    shop.paying.sent_once_to(&[]).await;

    shop.accepted(nobody).await;
    shop.runs_until_the_stops_are(&[of(&shop.one), of(&shop.other)])
        .await;
    shop.accepted(both).await;
    shop.runs_until_the_stops_are(&[]).await;
    shop.paying.pays_out(&instance).await;
    shop.paying
        .sent_once_to(&[("1001", NET), ("1002", NET)])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_see_the_same_finding_open_one_stop() {
    let shop = two_merchants_with_a_payment_each().await;
    shop.found(shop.ids[0], PAYOUT, Some("1042")).await;
    let instances = [shop.paying.instance().await, shop.paying.instance().await];
    let money = &shop.paying.batches().money;
    let mut holder = money.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let holding = backend_pid(&mut holder).await;
    let together = instances.each_ref().map(|instance| {
        let settlement = instance.settlement.clone();
        tokio::spawn(async move {
            settlement
                .pay_merchants_by_batch(&business_zone(), &Unleased)
                .await
                .unwrap()
        })
    });
    assert_ne!(until_waits_for(money, CONTROL_ROW).await, holding);
    until_waits_for(money, "pg_advisory_xact_lock(hashtext('payout_control'))").await;

    holder.commit().await.unwrap();
    for run in together {
        run.await.unwrap();
    }

    assert_eq!(shop.paying.ledger.asked(STOP), 2);
    assert_eq!(shop.stops().await, [of(&shop.one)]);
    assert_eq!(shop.opened().await, 1);
    let events = "SELECT count(*) FROM payout_block_event";
    assert_eq!(shop.paying.batches().total(events).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_whose_answer_is_lost_or_that_never_arrives_pays_its_merchant_in_no_run() {
    for (fault, stops_after_the_first_run) in [(Fault::AnswerLost, 1), (Fault::NotReached, 0)] {
        let shop = two_merchants_with_a_payment_each().await;
        shop.found(shop.ids[0], PAYOUT, Some("1042")).await;
        let instance = shop.paying.instance().await;
        shop.paying.ledger.fails(STOP, fault, 1);

        shop.paying.runs_once(&instance).await;
        assert_eq!(shop.opened().await, stops_after_the_first_run, "{fault:?}");
        assert_eq!(
            shop.blocked().await,
            std::slice::from_ref(&shop.one),
            "{fault:?}"
        );
        shop.paying.runs(&instance).await;

        assert_eq!(shop.stops().await, [of(&shop.one)], "{fault:?}");
        assert_eq!(shop.opened().await, 1, "{fault:?}");
        shop.paying.sent_once_to(&[("1002", NET)]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_made_before_the_finding_is_not_sent_even_when_no_stop_can_be_opened() {
    let shop = two_merchants_with_a_payment_each().await;
    assert!(shop.paying.dies_at("batch-after-link").await);
    let finding = shop.found(shop.ids[0], PAYOUT, Some("1042")).await;
    shop.paying
        .ledger
        .fails(STOP, Fault::NotReached, usize::MAX);
    let instance = shop.paying.instance().await;

    for _ in 0..2 {
        shop.paying.runs(&instance).await;
    }
    assert_eq!(shop.stops().await, []);
    shop.paying.sent_once_to(&[("1002", NET)]).await;

    shop.paying.ledger.works_again();
    shop.accepted(finding).await;
    shop.paying.pays_out(&instance).await;
    assert!(shop.paying.bank.asked(PREPARE) >= 2);
    shop.paying
        .sent_once_to(&[("1001", NET), ("1002", NET)])
        .await;
}
