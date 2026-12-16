mod support;

use outlast::deadline::Outcome;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT,
    banking::{Banking, Charge, Refund},
    change_body, new_request_id,
};

const WALLET_SERVICE: &str = "wallet-service";
const STAFF: &str = "operator-kim";
const AMOUNT: i64 = 700;

struct Stack {
    money: Money,
    banking: Banking,
    member: String,
    id: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Moved {
    charges_at_the_bank: usize,
    refunds_at_the_bank: usize,
    credits_on_the_ledger: i64,
    balance: i64,
}

impl Stack {
    async fn start() -> Self {
        let banking = Banking::default();
        let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
        let member = money.member_with_balance(0).await;
        Self {
            money,
            banking,
            member,
            id: new_request_id(),
        }
    }

    async fn asked_of_money_service(&self, amount: i64) -> (StatusCode, Value) {
        self.money
            .post_json(
                "/money/increase-eda",
                &change_body(&self.id, &self.member, &amount.to_string()),
            )
            .await
    }

    async fn step_of_wallet_service(&self, step: &str, body: Value) -> (StatusCode, Value) {
        let request = self
            .money
            .client()
            .post(format!(
                "{}/ledger/top-ups/{}/{step}",
                self.money.service, self.id
            ))
            .header("x-jaypay-service", WALLET_SERVICE)
            .header("content-type", "application/json")
            .body(body.to_string());
        self.money.send(request).await
    }

    fn top_up(&self, amount: i64) -> Value {
        json!({"membershipId": self.member, "amount": amount})
    }

    fn held(&self, held: &str) -> Value {
        json!({"membershipId": self.member, "amount": AMOUNT, "held": held})
    }

    async fn every_step_of_wallet_service_is_refused(&self) {
        for (step, body) in [
            ("credit", self.top_up(AMOUNT)),
            ("void", self.top_up(AMOUNT)),
            ("hold", self.held("REFUND_UNCONFIRMED")),
            ("hold", self.held("REFUSED_CHARGE")),
            ("credit", self.held("REFUND_UNCONFIRMED")),
            ("release", self.held("REFUND_UNCONFIRMED")),
            ("release", self.held("REFUSED_CHARGE")),
        ] {
            let (status, refused) = self.step_of_wallet_service(step, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{step} {refused}");
            assert_eq!(refused["error"], "TOP_UP_OPENED_ELSEWHERE", "{step}");
        }
    }

    async fn pass_time(&self, process: &Process) {
        self.money
            .execute("UPDATE outlast_deadline SET due_at = now() - interval '1 minute' WHERE failed_at IS NULL")
            .await;
        while let Some(outcome) = process.deadlines.run_once().await.unwrap() {
            assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        }
        self.money.settle(process).await;
    }

    async fn status(&self) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&self.id)
            .fetch_optional(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn sagas_of_money_service(&self) -> i64 {
        self.money
            .count(
                "SELECT count(*) FROM outlast_saga WHERE kind = 'recharge' AND id = $1",
                &self.id,
            )
            .await
    }

    async fn moved(&self) -> Moved {
        Moved {
            charges_at_the_bank: self.banking.charges_of(&self.id),
            refunds_at_the_bank: self.banking.rollbacks_of(&self.id),
            credits_on_the_ledger: self
                .money
                .count(
                    "SELECT count(*) FROM ledger_line WHERE account_type = 'WALLET' AND account_owner = $1",
                    &self.member,
                )
                .await,
            balance: self.money.balance_of(&self.member).await,
        }
    }

    fn acting(&self, action: &str, body: Value) -> reqwest::RequestBuilder {
        let mut body = body;
        body["reasonCode"] = json!("SYSTEM_FAULT");
        body["reference"] = json!("CASE-1");
        body["reason"] = json!("The statement of the bank");
        self.money
            .client()
            .post(format!(
                "{}/money/reviews/{}/{action}",
                self.money.service, self.id
            ))
            .header("x-jaypay-staff", STAFF)
            .header("content-type", "application/json")
            .body(body.to_string())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_money_service_took_first_is_charged_once_and_credited_once_by_its_saga() {
    let stack = Stack::start().await;
    let process = stack.money.process().await;
    let (status, started) = stack.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{started}");

    stack.every_step_of_wallet_service_is_refused().await;
    stack.money.settle(&process).await;
    stack.every_step_of_wallet_service_is_refused().await;

    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(
        stack.moved().await,
        Moved {
            charges_at_the_bank: 1,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 1,
            balance: AMOUNT,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_wallet_service_opened_first_starts_no_saga_and_no_charge_in_money_service() {
    let stack = Stack::start().await;
    let process = stack.money.process().await;
    let (status, credited) = stack
        .step_of_wallet_service("credit", stack.top_up(AMOUNT))
        .await;
    assert_eq!(status, StatusCode::OK, "{credited}");

    let (status, refused) = stack.asked_of_money_service(AMOUNT).await;
    stack.money.settle(&process).await;
    stack.pass_time(&process).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "REQUEST_ID_REUSED");
    assert_eq!(stack.sagas_of_money_service().await, 0);
    assert_eq!(
        stack.moved().await,
        Moved {
            charges_at_the_bank: 0,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 1,
            balance: AMOUNT,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_whose_instance_of_money_service_died_stays_with_money_service_and_is_credited_once()
 {
    let stack = Stack::start().await;
    let died = stack.money.process().await;
    let (status, started) = stack.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    stack.money.new_steps_are_due().await;
    assert!(died.steps.run_once().await.unwrap().is_some());
    drop(died);

    stack.every_step_of_wallet_service_is_refused().await;
    let (status, repeated) = stack.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    let another = stack.money.process().await;
    stack.money.settle(&another).await;

    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(stack.sagas_of_money_service().await, 1);
    assert_eq!(
        stack.moved().await,
        Moved {
            charges_at_the_bank: 1,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 1,
            balance: AMOUNT,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_of_money_service_refunds_its_own_top_up_once_and_wallet_service_credits_nothing()
 {
    let stack = Stack::start().await;
    let process = stack.money.process().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Finished);
    let (status, started) = stack.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    stack.money.settle(&process).await;

    stack.every_step_of_wallet_service_is_refused().await;
    stack.pass_time(&process).await;
    stack.every_step_of_wallet_service_is_refused().await;
    stack.pass_time(&process).await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(
        stack.moved().await,
        Moved {
            charges_at_the_bank: 1,
            refunds_at_the_bank: 1,
            credits_on_the_ledger: 0,
            balance: 0,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_request_id_with_another_amount_moves_nothing_more_whoever_holds_it() {
    let taken_by_money_service = Stack::start().await;
    let process = taken_by_money_service.money.process().await;
    let (status, started) = taken_by_money_service.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    taken_by_money_service.money.settle(&process).await;

    let (status, other) = taken_by_money_service
        .asked_of_money_service(AMOUNT + 100)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REQUEST_ID_REUSED");
    let (status, other) = taken_by_money_service
        .step_of_wallet_service("credit", taken_by_money_service.top_up(AMOUNT + 100))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "TOP_UP_OPENED_ELSEWHERE");
    taken_by_money_service.money.settle(&process).await;
    assert_eq!(
        taken_by_money_service.moved().await,
        Moved {
            charges_at_the_bank: 1,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 1,
            balance: AMOUNT,
        }
    );

    let opened_by_wallet_service = Stack::start().await;
    let process = opened_by_wallet_service.money.process().await;
    let (status, credited) = opened_by_wallet_service
        .step_of_wallet_service("credit", opened_by_wallet_service.top_up(AMOUNT))
        .await;
    assert_eq!(status, StatusCode::OK, "{credited}");

    let (status, other) = opened_by_wallet_service
        .step_of_wallet_service("credit", opened_by_wallet_service.top_up(AMOUNT + 100))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REQUEST_ID_REUSED");
    let (status, other) = opened_by_wallet_service
        .asked_of_money_service(AMOUNT + 100)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{other}");
    assert_eq!(other["error"], "REQUEST_ID_REUSED");
    opened_by_wallet_service.money.settle(&process).await;
    assert_eq!(
        opened_by_wallet_service.moved().await,
        Moved {
            charges_at_the_bank: 0,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 1,
            balance: AMOUNT,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_of_money_service_is_closed_to_wallet_service_and_a_hold_of_wallet_service_to_the_review_of_money_service()
 {
    let in_review_here = Stack::start().await;
    let process = in_review_here.money.process().await;
    in_review_here.banking.charge(Charge::RefusedButMoved);
    let (status, started) = in_review_here.asked_of_money_service(AMOUNT).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    in_review_here.money.settle(&process).await;
    assert_eq!(
        in_review_here.status().await.as_deref(),
        Some("CHARGE_REFUSED_BUT_MOVED")
    );

    in_review_here
        .every_step_of_wallet_service_is_refused()
        .await;

    assert_eq!(
        in_review_here.moved().await,
        Moved {
            charges_at_the_bank: 1,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 0,
            balance: 0,
        }
    );

    let held_by_wallet_service = Stack::start().await;
    let (status, hold) = held_by_wallet_service
        .step_of_wallet_service("hold", held_by_wallet_service.held("REFUSED_CHARGE"))
        .await;
    assert_eq!(status, StatusCode::OK, "{hold}");

    for error in ["NOT_IN_REVIEW", "TOP_UP_OWNED_ELSEWHERE"] {
        for (action, body) in [
            ("resolve", json!({"outcome": "CHARGED"})),
            ("resolve", json!({"outcome": "REFUNDED"})),
            ("ask-again", json!({})),
        ] {
            let (status, refused) = held_by_wallet_service
                .money
                .send(held_by_wallet_service.acting(action, body))
                .await;
            assert_eq!(status, StatusCode::CONFLICT, "{action} {refused}");
            assert_eq!(refused["error"], error, "{action}");
        }
        held_by_wallet_service
            .money
            .execute(
                "UPDATE wallet_change SET review_needed_at = now() WHERE review_needed_at IS NULL",
            )
            .await;
    }

    assert_eq!(
        held_by_wallet_service.moved().await,
        Moved {
            charges_at_the_bank: 0,
            refunds_at_the_bank: 0,
            credits_on_the_ledger: 0,
            balance: 0,
        }
    );
}
