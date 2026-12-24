mod support;

use std::time::Duration;

use jaypay_common::metrics::Metrics;
use money_service::adapter::metrics::GaveUpGauges;
use money_service::adapter::recharge::{RechargeOrder, RechargeState};
use money_service::{KEEP_ENDED_RECHARGES, forget_ended_recharges};
use outlast::deadline::Outcome;
use outlast::outbox::Outcome as Sent;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT, assert_refused,
    banking::{Banking, Charge, Refund, account_of},
    change_body, new_member, new_request_id,
    old_top_ups::{self, Left},
};
use tokio::time::{Instant, sleep, timeout};

const LONG_ENOUGH_TO_HOLD_A_CHARGE: Duration = Duration::from_secs(30);

struct Stack {
    money: Money,
    banking: Banking,
    process: Process,
    member: String,
    id: String,
}

impl Stack {
    async fn start() -> Self {
        Self::start_with(TEST_TIMEOUT).await
    }

    async fn start_with(request_timeout: Duration) -> Self {
        let banking = Banking::default();
        let money = Money::start_recharging(&banking, request_timeout).await;
        let process = money.process().await;
        let member = money.member_with_balance(0).await;
        Self {
            money,
            banking,
            process,
            member,
            id: new_request_id(),
        }
    }

    async fn recharge(&self) -> Value {
        let (status, body) = self.ask().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn recharge_status(&self) -> u64 {
        self.recharge().await["moneyChangingResultStatus"]
            .as_u64()
            .unwrap()
    }

    async fn ask(&self) -> (StatusCode, Value) {
        self.money
            .post_json(
                "/money/increase-eda",
                &change_body(&self.id, &self.member, "700"),
            )
            .await
    }

    async fn settle(&self) {
        self.money.settle(&self.process).await;
    }

    async fn send_until_the_charge_is_next(&self) {
        loop {
            self.money.new_steps_are_due().await;
            let next: Option<String> =
                sqlx::query_scalar("SELECT kind FROM outlast_outbox ORDER BY id LIMIT 1")
                    .fetch_optional(self.money.database.pool())
                    .await
                    .unwrap();
            if next.as_deref() == Some("request-firm-banking") {
                return;
            }
            assert!(
                self.process.steps.run_once().await.unwrap().is_some(),
                "the charge was never sent, the next step was {next:?}"
            );
        }
    }

    async fn pass_time(&self) {
        self.money
            .execute("UPDATE outlast_deadline SET due_at = now() - interval '1 minute' WHERE failed_at IS NULL")
            .await;
        while let Some(outcome) = self.process.deadlines.run_once().await.unwrap() {
            assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        }
        self.settle().await;
    }

    async fn retry_failed_sends(&self) {
        self.money
            .execute("UPDATE outlast_outbox SET available_at = now() - interval '1 minute'")
            .await;
        self.settle().await;
    }

    async fn restart(&mut self) {
        self.process = self.money.process().await;
    }

    async fn status(&self) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&self.id)
            .fetch_optional(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn balance(&self) -> i64 {
        self.money.balance_of(&self.member).await
    }

    async fn saga_ended(&self) -> bool {
        sqlx::query_scalar(
            "SELECT ended_at IS NOT NULL FROM outlast_saga WHERE kind = 'recharge' AND id = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn seconds_until_the_deadline(&self) -> f64 {
        sqlx::query_scalar(
            "SELECT extract(epoch FROM d.due_at - now())::float8 \
             FROM outlast_saga s JOIN outlast_deadline d ON d.id = s.deadline_id \
             WHERE s.kind = 'recharge' AND s.id = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn wallet_recharged(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('rechargingRequestId', payload ->> 'requestId', \
                 'membershipId', stream_id, 'amount', (payload ->> 'amount')::bigint, \
                 'rechargedAt', recorded_at::text) \
             FROM outlast_event WHERE event_type = 'wallet-charged-from-bank' \
             AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = $1",
        )
        .bind(&self.id)
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    fn flow(&self) -> Vec<String> {
        self.money
            .flow_steps(&self.id)
            .into_iter()
            .map(|step| {
                assert_eq!(step.flow_type, "RECHARGE");
                assert_eq!(step.service, "money-service");
                assert_eq!(step.membership_id.as_deref(), Some(self.member.as_str()));
                assert_eq!(step.amount, Some(700));
                let outcome = serde_json::to_value(step.outcome).unwrap();
                format!(
                    "{} {} {}",
                    step.step,
                    outcome.as_str().unwrap(),
                    step.reason.unwrap_or("null")
                )
            })
            .collect()
    }

    async fn suspense(&self) -> (i64, i64) {
        let (status, body) = self.money.get("/ledger/reconciliation").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["difference"], 0, "{body}");
        let held = &body["rechargeSuspense"];
        (
            held["balance"].as_i64().unwrap(),
            held["items"].as_i64().unwrap(),
        )
    }

    async fn review_needed(&self) -> bool {
        sqlx::query_scalar(
            "SELECT review_needed_at IS NOT NULL FROM wallet_change WHERE request_id = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }

    fn membership_checks(&self) -> usize {
        self.money.members.asked(&self.member)
    }

    async fn until(&self, what: &str, done: impl Fn(&Banking) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(&self.banking) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_confirms_credits_the_wallet_once() {
    let stack = Stack::start().await;

    let first = stack.recharge_status().await;
    stack.settle().await;
    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(first, 0);
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(stack.balance().await, 700);
    assert_eq!(repeat, 1);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.membership_checks(), 1);
    let events: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT event_type, payload FROM outlast_event \
         WHERE stream_kind = 'wallet' AND stream_id = $1 ORDER BY version",
    )
    .bind(&stack.member)
    .fetch_all(stack.money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        events,
        [
            ("wallet-opened".to_owned(), serde_json::json!({})),
            (
                "wallet-charged-from-bank".to_owned(),
                serde_json::json!({"requestId": stack.id, "amount": 700})
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_confirms_tells_other_services_once_that_the_wallet_was_increased() {
    let stack = Stack::start().await;

    stack.recharge().await;
    stack.settle().await;
    stack.recharge().await;
    stack.settle().await;

    let recharged = stack.wallet_recharged().await;
    assert_eq!(recharged.len(), 1, "{recharged:?}");
    assert_eq!(recharged[0]["rechargingRequestId"], stack.id.as_str());
    assert_eq!(recharged[0]["membershipId"], stack.member.as_str());
    assert_eq!(recharged[0]["amount"], 700);
    assert!(recharged[0]["rechargedAt"].is_string(), "{recharged:?}");
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_confirms_reports_each_step_to_the_flow_topic() {
    let stack = Stack::start().await;

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.flow(),
        [
            "RECHARGE_REQUESTED SUCCEEDED null",
            "MEMBERSHIP_CHECKED SUCCEEDED null",
            "BANK_ACCOUNT_CHECKED SUCCEEDED null",
            "BANK_CHARGED SUCCEEDED null",
            "WALLET_INCREASED SUCCEEDED null",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_refuses_fails_and_leaves_the_balance() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Refused);

    stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(repeat, 2);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.banking.rollbacks(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_refuses_reports_why_it_failed() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Refused);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.flow(),
        [
            "RECHARGE_REQUESTED SUCCEEDED null",
            "MEMBERSHIP_CHECKED SUCCEEDED null",
            "BANK_ACCOUNT_CHECKED SUCCEEDED null",
            "BANK_CHARGED FAILED The bank refused the charge",
            "RECHARGE_FAILED FAILED The bank refused the charge",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_banking_service_rejects_as_a_request_fails_without_a_rollback() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Rejected);

    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.rollbacks(), 0);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_membership_does_not_confirm_reports_why_it_failed() {
    let stack = Stack::start().await;
    stack.money.members.invalid(&stack.member);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(
        stack.flow(),
        [
            "RECHARGE_REQUESTED SUCCEEDED null",
            "MEMBERSHIP_CHECKED FAILED The member does not exist or is not valid",
            "RECHARGE_FAILED FAILED membership-service did not confirm the member",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_without_a_wallet_opens_a_wallet_with_its_aggregate() {
    let mut stack = Stack::start().await;
    stack.member = new_member();

    stack.recharge().await;
    stack.settle().await;

    let (aggregate, balance): (String, i64) = sqlx::query_as(
        "SELECT aggregate_identifier, balance FROM wallet WHERE membership_id = $1::bigint",
    )
    .bind(&stack.member)
    .fetch_one(stack.money.database.pool())
    .await
    .unwrap();
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert!(!aggregate.trim().is_empty());
    assert_eq!(balance, 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_of_a_credited_recharge_after_the_member_and_the_account_change_answers_the_first_result_without_charging_again()
 {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.settle().await;
    stack.money.members.invalid(&stack.member);
    stack.banking.refuse_accounts(true);
    stack.banking.charge(Charge::Refused);
    stack.banking.without_account(&stack.member);

    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(repeat, 1);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_account_lookup_answer_is_lost_stores_nothing_and_the_repeat_credits_once()
{
    let stack = Stack::start().await;
    stack.banking.lookup_silent(&stack.member, true);

    let (status, body) = stack.ask().await;
    let stored = stack.status().await;
    let checks = stack.banking.account_checks();
    stack.banking.lookup_silent(&stack.member, false);
    stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge_status().await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_refused(
        &body,
        "REGISTERED_ACCOUNT_NOT_CONFIRMED",
        "The registered bank account could not be checked, so nothing changed. Send the same request again.",
    );
    assert_eq!(stored, None);
    assert_eq!(checks, 0);
    assert_eq!(repeat, 1);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_account_lookup_fails_with_5xx_stores_nothing_and_the_repeat_credits_once()
{
    let stack = Stack::start().await;
    stack.banking.lookup_failing(&stack.member, true);

    let first = stack.ask().await;
    let second = stack.ask().await;
    let stored = stack.status().await;
    let (checks, balance) = (stack.banking.account_checks(), stack.balance().await);
    stack.banking.lookup_failing(&stack.member, false);
    stack.recharge().await;
    stack.settle().await;
    let repeat = stack.recharge_status().await;

    for (status, body) in [first, second] {
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "REGISTERED_ACCOUNT_NOT_CONFIRMED");
    }
    assert_eq!(stored, None);
    assert_eq!((checks, balance), (0, 0));
    assert_eq!(repeat, 1);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 700);
}

#[test]
fn reads_a_state_and_a_command_with_a_field_this_release_does_not_know() {
    let order = json!({
        "recharge_id": "r",
        "member": "1",
        "amount": 700,
        "bank_name": "jay-bank",
        "bank_account": "1002-1",
        "added_later": 7,
    });
    let state: RechargeState =
        serde_json::from_value(json!({ "Charging": order.clone() })).unwrap();
    let command: RechargeOrder = serde_json::from_value(order).unwrap();

    let expected = RechargeOrder {
        recharge_id: "r".to_owned(),
        member: "1".to_owned(),
        amount: 700,
        bank_name: "jay-bank".to_owned(),
        bank_account: "1002-1".to_owned(),
        trace: Default::default(),
    };
    assert_eq!(state, RechargeState::Charging(expected.clone()));
    assert_eq!(command, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_charge_the_bank_confirms_after_the_inquiry_went_unanswered_is_rolled_back_without_telling_that_the_wallet_was_increased()
 {
    let stack = Stack::start_with(LONG_ENOUGH_TO_HOLD_A_CHARGE).await;
    stack.banking.hold_charges();
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    let (sent, status) = tokio::join!(stack.process.steps.run_once(), async {
        stack.until("the charge", |bank| bank.charges() == 1).await;
        stack.pass_time().await;
        stack.pass_time().await;
        let status = stack.status().await;
        stack.banking.release_charges();
        status
    });
    stack.settle().await;

    assert!(matches!(sent.unwrap(), Some(Sent::Delivered(_))));
    assert_eq!(status.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.rollbacks(), 1);
    assert!(stack.wallet_recharged().await.is_empty());
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_that_membership_does_not_confirm_fails_before_the_bank() {
    let stack = Stack::start().await;
    stack.money.members.invalid(&stack.member);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.banking.account_checks(), 0);
    assert_eq!(stack.banking.charges(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_membership_never_answers_fails_at_the_deadline_before_the_bank() {
    let stack = Stack::start().await;
    stack.money.members.silent(&stack.member);
    stack.recharge().await;
    stack.settle().await;
    let before = stack.status().await;

    stack.pass_time().await;

    assert_eq!(before.as_deref(), Some("PENDING"));
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.banking.account_checks(), 0);
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(stack.banking.rollbacks(), 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_membership_check_cannot_be_delivered_fails_at_the_deadline_before_the_bank()
 {
    let stack = Stack::start().await;
    stack.money.members.unanswered(&stack.member);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.banking.account_checks(), 0);
    assert_eq!(stack.banking.charges(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_from_an_account_that_fails_the_check_stops_before_the_bank_and_fails() {
    let stack = Stack::start().await;
    stack.banking.refuse_accounts(true);

    stack.recharge().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(
        stack.flow().last().map(String::as_str),
        Some("RECHARGE_FAILED FAILED The bank did not confirm the account")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_never_confirms_fails_at_the_deadline_and_is_rolled_back() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_that_misses_its_deadline_reports_the_deadline() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(
        stack.flow(),
        [
            "RECHARGE_REQUESTED SUCCEEDED null",
            "MEMBERSHIP_CHECKED SUCCEEDED null",
            "BANK_ACCOUNT_CHECKED SUCCEEDED null",
            "BANK_CHARGED IN_PROGRESS The bank has not confirmed the charge yet",
            "RECHARGE_FAILED FAILED The recharge did not finish before its deadline",
            "CHARGE_ROLLED_BACK SUCCEEDED null",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_of_a_recharge_the_member_check_refused_stays_failed_after_the_member_is_confirmed_again()
 {
    let stack = Stack::start().await;
    stack.money.members.invalid(&stack.member);
    stack.recharge().await;
    stack.settle().await;
    stack.money.members.recover(&stack.member);

    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(repeat, 2);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_account_check_is_never_answered_fails_at_the_deadline_without_a_charge() {
    let stack = Stack::start().await;
    stack.banking.account_check_silent();
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.account_checks(), 1);
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(stack.balance().await, 0);
    assert_eq!(repeat, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_account_check_cannot_be_delivered_fails_at_the_deadline_without_a_charge()
{
    let stack = Stack::start().await;
    stack.banking.account_check_unanswered();
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_of_a_recharge_the_account_check_refused_stays_failed_after_the_account_passes() {
    let stack = Stack::start().await;
    stack.banking.refuse_accounts(true);
    stack.recharge().await;
    stack.settle().await;
    stack.banking.refuse_accounts(false);

    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(repeat, 2);
    assert_eq!(stack.banking.account_checks(), 1);
    assert_eq!(stack.banking.charges(), 0);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_delivered_while_the_bank_is_asked_about_it_is_added_to_the_balance_and_not_rolled_back()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unanswered);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.banking.charge(Charge::Confirmed);
    stack.retry_failed_sends().await;

    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.banking.rollbacks(), 0);
    assert_eq!(stack.balance().await, 700);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_charge_cannot_be_delivered_fails_once_the_inquiry_went_unanswered_too_and_its_rollback_waits_for_the_charge()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unanswered);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let asked_at_the_deadline = stack.status().await;
    stack.pass_time().await;
    let status = stack.status().await;
    let while_unanswered = (stack.banking.charges(), stack.banking.rollbacks());
    stack.banking.charge(Charge::Confirmed);
    stack.retry_failed_sends().await;

    assert_eq!(asked_at_the_deadline.as_deref(), Some("PENDING"));
    assert_eq!(status.as_deref(), Some("FAILED"));
    assert_eq!(while_unanswered, (0, 0));
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.banking.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.wallet_recharged().await.is_empty());
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeat_while_the_charge_is_unanswered_charges_nothing_again_and_the_deadline_rolls_the_charge_back_once()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;
    let charged = stack.banking.charges();

    let while_waiting = stack.recharge_status().await;
    stack.settle().await;
    stack.pass_time().await;
    let after_the_deadline = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(charged, 1);
    assert_eq!(while_waiting, 0);
    assert_eq!(after_the_deadline, 2);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.banking.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_rollback_answer_is_lost_is_rolled_back_again_and_is_not_charged_again() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[Refund::Silent], Refund::Finished);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let status = stack.status().await;
    stack.retry_failed_sends().await;
    stack.banking.charge(Charge::Confirmed);
    let repeat = stack.recharge_status().await;
    stack.settle().await;

    assert_eq!(status.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.rollbacks(), 2);
    assert_eq!(repeat, 2);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(stack.wallet_recharged().await.is_empty());
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_banking_service_refuses_is_sent_again_until_banking_service_takes_it() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack
        .banking
        .refunds(&[Refund::Unanswered], Refund::Finished);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let refused = (
        stack.banking.unanswered_rollbacks(),
        stack.banking.rollbacks(),
    );
    stack.retry_failed_sends().await;

    assert_eq!(refused, (1, 0));
    assert_eq!(stack.banking.rollbacks(), 1);
    assert_eq!(stack.banking.unanswered_rollbacks(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.balance().await, 0);
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_that_is_never_taken_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Unanswered);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;
    let before_the_last_attempt = stack.status().await;
    stack.pass_time().await;
    let repeat = stack.recharge_status().await;

    assert_eq!(before_the_last_attempt.as_deref(), Some("FAILED"));
    assert_eq!(
        stack.status().await.as_deref(),
        Some("ROLLBACK_UNCONFIRMED")
    );
    assert_eq!(stack.banking.unanswered_rollbacks(), 1);
    assert_eq!(repeat, 3);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 0);
    assert!(!stack.saga_ended().await);
    assert_eq!(stack.suspense().await, (700, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_whose_refund_the_bank_has_not_confirmed_is_sent_again_until_the_refund_is_confirmed()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack
        .banking
        .refunds(&[Refund::Unconfirmed], Refund::Finished);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    let first_wait = stack.seconds_until_the_deadline().await;
    let ended_after_one = stack.saga_ended().await;
    stack.pass_time().await;

    assert!((20.0..=40.0).contains(&first_wait), "{first_wait}");
    assert!(!ended_after_one);
    assert_eq!(stack.banking.rollbacks(), 2);
    assert!(stack.saga_ended().await);
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_whose_refund_is_never_confirmed_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;
    let second_wait = stack.seconds_until_the_deadline().await;
    stack.pass_time().await;

    assert!((50.0..=70.0).contains(&second_wait), "{second_wait}");
    assert_eq!(
        stack.status().await.as_deref(),
        Some("ROLLBACK_UNCONFIRMED")
    );
    assert_eq!(stack.banking.rollbacks(), 2);
    assert!(!stack.saga_ended().await);
    assert_eq!(stack.suspense().await, (700, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_whose_refund_the_bank_refuses_leaves_the_recharge_rollback_unconfirmed_without_sending_it_again()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Refused);
    stack.recharge().await;
    stack.settle().await;

    stack.pass_time().await;
    stack.pass_time().await;

    assert_eq!(
        stack.status().await.as_deref(),
        Some("ROLLBACK_UNCONFIRMED")
    );
    assert!(stack.saga_ended().await);
    assert_eq!(stack.banking.rollbacks(), 1);
    stack
        .money
        .execute("DELETE FROM outlast_outbox WHERE kind = 'ledger-entry-posted'")
        .await;
    let metrics = Metrics::default();
    let gauges = GaveUpGauges::new(&metrics);
    let before = metrics.encode();
    gauges.read(stack.money.database.pool()).await.unwrap();
    let text = metrics.encode();
    assert!(
        !before.contains("jaypay_recharge_rollbacks_unconfirmed"),
        "{before}"
    );
    for series in [
        "jaypay_recharge_rollbacks_unconfirmed 1.0",
        "jaypay_recharges_needing_review 1.0",
        "jaypay_outbox_messages 0.0",
        "jaypay_outbox_oldest_message_age_seconds 0.0",
        "jaypay_deadlines_failed 0.0",
        "jaypay_deadline_oldest_overdue_seconds 0.0",
    ] {
        assert!(
            text.lines().any(|line| line == series),
            "{series} in {text}"
        );
    }
    assert_eq!(
        stack.flow().last().map(String::as_str),
        Some("CHARGE_ROLLED_BACK FAILED The bank refused the refund")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_refund_the_bank_confirms_late_ends_rolled_back_without_a_person_after_its_processes_restart()
 {
    let mut stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(
        &[Refund::Unconfirmed, Refund::Unconfirmed],
        Refund::Finished,
    );
    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;
    stack.pass_time().await;

    stack.pass_time().await;
    let held = stack.suspense().await;
    let status_while_held = stack.status().await;
    let wait_for_the_first_ask = stack.seconds_until_the_deadline().await;
    let asked_while_held = stack.banking.rollbacks();
    stack.restart().await;
    stack.pass_time().await;

    assert_eq!(held, (700, 1));
    assert_eq!(status_while_held.as_deref(), Some("ROLLBACK_UNCONFIRMED"));
    assert!(
        (280.0..=300.0).contains(&wait_for_the_first_ask),
        "{wait_for_the_first_ask}"
    );
    assert_eq!(asked_while_held, 2);
    assert_eq!(stack.banking.rollbacks(), 3);
    assert_eq!(stack.suspense().await, (0, 0));
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert!(!stack.review_needed().await);
    assert!(stack.saga_ended().await);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_refund_the_bank_never_confirms_is_asked_at_growing_intervals_and_then_needs_review_with_its_amount_in_suspense()
 {
    let mut stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;
    stack.pass_time().await;
    stack.pass_time().await;

    let mut waits = Vec::new();
    for _ in 0..3 {
        stack.restart().await;
        stack.pass_time().await;
        waits.push(stack.seconds_until_the_deadline().await);
    }
    let needed_review_before_the_last_wait = stack.review_needed().await;
    let ended_before_the_last_wait = stack.saga_ended().await;
    stack.restart().await;
    stack.pass_time().await;

    for (wait, expected) in waits.iter().zip([300.0, 600.0, 300.0]) {
        assert!((expected - 20.0..=expected).contains(wait), "{waits:?}");
    }
    assert!(!needed_review_before_the_last_wait);
    assert!(!ended_before_the_last_wait);
    assert_eq!(stack.banking.rollbacks(), 5);
    assert!(stack.review_needed().await);
    assert_eq!(
        stack.status().await.as_deref(),
        Some("ROLLBACK_UNCONFIRMED")
    );
    assert_eq!(stack.suspense().await, (700, 1));
    assert!(stack.saga_ended().await);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_refund_the_bank_refuses_when_asked_again_needs_review_at_once() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack
        .banking
        .refunds(&[Refund::Unconfirmed, Refund::Unconfirmed], Refund::Refused);
    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;
    stack.pass_time().await;
    stack.pass_time().await;

    stack.pass_time().await;

    assert_eq!(stack.banking.rollbacks(), 3);
    assert!(stack.review_needed().await);
    assert_eq!(stack.suspense().await, (700, 1));
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_waiting_for_the_bank_while_every_process_restarts_still_fails_and_is_rolled_back_once()
 {
    let mut stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;

    stack.restart().await;
    stack.pass_time().await;

    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert!(stack.saga_ended().await);
    assert_eq!(stack.banking.rollbacks(), 1);
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_whose_deadline_several_processes_run_at_once_is_rolled_back_once() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;
    let other = stack.money.process().await;
    stack
        .money
        .execute("UPDATE outlast_deadline SET due_at = now() - interval '1 minute'")
        .await;

    let (first, second) = tokio::join!(
        stack.process.deadlines.run_once(),
        other.deadlines.run_once()
    );
    stack.settle().await;

    let outcomes = [first.unwrap(), second.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Some(Outcome::Completed(_))))
            .count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert!(stack.saga_ended().await);
    assert_eq!(stack.banking.rollbacks(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_whose_processes_restart_between_its_retries_is_still_sent_up_to_its_attempts() {
    let mut stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Unconfirmed);
    stack.recharge().await;
    stack.settle().await;
    stack.pass_time().await;

    stack.restart().await;
    stack.pass_time().await;
    stack.restart().await;
    stack.pass_time().await;

    assert_eq!(
        stack.status().await.as_deref(),
        Some("ROLLBACK_UNCONFIRMED")
    );
    assert_eq!(stack.banking.rollbacks(), 2);
    assert!(!stack.saga_ended().await);
    assert_eq!(stack.suspense().await, (700, 1));
    assert_eq!(stack.balance().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_requested_before_any_process_sends_its_steps_is_still_processed() {
    let mut stack = Stack::start().await;
    stack.recharge().await;
    let before = stack.membership_checks();

    stack.restart().await;
    stack.settle().await;

    assert_eq!(before, 0);
    assert_eq!(stack.membership_checks(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_without_a_registered_account_fails_at_once() {
    let stack = Stack::start().await;
    stack.banking.without_account(&stack.member);

    let status = stack.recharge_status().await;
    stack.settle().await;
    let repeat = stack.recharge_status().await;

    assert_eq!(status, 2);
    assert_eq!(repeat, 2);
    assert_eq!(stack.status().await.as_deref(), Some("FAILED"));
    assert_eq!(stack.membership_checks(), 0);
    assert_eq!(stack.banking.account_checks(), 0);
    assert_eq!(stack.banking.charges(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_of_a_member_without_a_registered_account_reports_that_its_request_failed() {
    let stack = Stack::start().await;
    stack.banking.without_account(&stack.member);

    stack.recharge().await;

    assert_eq!(
        stack.flow(),
        ["RECHARGE_REQUESTED FAILED The member has no registered bank account"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_wallet_twice_keeps_its_first_aggregate() {
    let stack = Stack::start().await;
    let aggregate = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT aggregate_identifier FROM wallet WHERE membership_id = $1::bigint",
        )
        .bind(&stack.member)
        .fetch_one(stack.money.database.pool())
        .await
        .unwrap()
    };
    let first = aggregate().await;

    let (status, _) = stack
        .money
        .post_json(
            "/money/create-member-money",
            &json!({ "membershipId": stack.member }).to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert!(!first.is_empty());
    assert_eq!(aggregate().await, first);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_two_processes_send_at_once_credits_the_wallet_once_and_tells_it_once() {
    let stack = Stack::start_with(LONG_ENOUGH_TO_HOLD_A_CHARGE).await;
    let other = stack.money.process().await;
    stack.banking.hold_charges();
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    let (first, second) = tokio::join!(stack.process.steps.run_once(), async {
        stack
            .until("the first charge", |bank| bank.charges() == 1)
            .await;
        stack
            .money
            .execute("UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'")
            .await;
        let (second, ()) = tokio::join!(other.steps.run_once(), async {
            stack
                .until("the second charge", |bank| bank.charges() == 2)
                .await;
            stack.banking.release_charges();
        });
        second
    });
    stack.settle().await;

    let outcomes = [first.unwrap(), second.unwrap()];
    assert!(matches!(outcomes[0], Some(Sent::Fenced(_))), "{outcomes:?}");
    assert!(
        matches!(outcomes[1], Some(Sent::Delivered(_))),
        "{outcomes:?}"
    );
    assert_eq!(stack.balance().await, 700);
    assert_eq!(stack.wallet_recharged().await.len(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(
        stack
            .money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &stack.id
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_whose_process_dies_before_the_answer_is_taken_over_by_another_process_and_credited_once()
 {
    let stack = Stack::start_with(LONG_ENOUGH_TO_HOLD_A_CHARGE).await;
    stack.banking.hold_charges();
    stack.recharge().await;
    stack.send_until_the_charge_is_next().await;

    let died = timeout(Duration::from_secs(20), async {
        tokio::select! {
            sent = stack.process.steps.run_once() => panic!("the held charge was answered: {sent:?}"),
            () = stack.until("the charge", |bank| bank.charges() == 1) => {}
        }
    })
    .await;
    stack
        .money
        .execute("UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'")
        .await;
    stack.banking.release_charges();
    let other = stack.money.process().await;
    stack.money.settle(&other).await;

    assert!(died.is_ok());
    assert_eq!(stack.banking.charges(), 2);
    assert_eq!(stack.balance().await, 700);
    assert_eq!(stack.wallet_recharged().await.len(), 1);
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
    assert!(stack.saga_ended().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_recharge_tables_are_the_ones_the_outlast_crates_create() {
    let tables = [
        outlast::outbox::MIGRATIONS[0].sql,
        outlast::inbox::MIGRATIONS[0].sql,
        outlast::deadline::MIGRATIONS[0].sql,
        outlast::saga::MIGRATIONS[0].sql,
    ]
    .join("\n")
    .replace("outlast", "durably");
    let indexes = [
        outlast::inbox::MIGRATIONS[1].sql,
        outlast::saga::MIGRATIONS[1].sql,
    ]
    .concat()
    .replace("outlast", "durably");

    assert_eq!(
        include_str!("../migrations/0002_durably_saga_deadline_outbox.sql"),
        tables
    );
    assert_eq!(
        include_str!("../migrations/0003_durably_inbox_and_saga_indexes.sql"),
        indexes
    );
    assert_eq!(
        include_str!("../migrations/0006_durably_outbox_published_at.sql"),
        outlast::outbox::MIGRATIONS[1]
            .sql
            .replace("outlast", "durably")
    );
    assert_eq!(
        include_str!("../migrations/0010_durably_deadline_first_due_at.sql"),
        outlast::deadline::MIGRATIONS[1]
            .sql
            .replace("outlast", "durably")
    );
    assert_eq!(outlast::outbox::MIGRATIONS.len(), 2);
    assert_eq!(outlast::deadline::MIGRATIONS.len(), 2);
    assert_eq!(outlast::inbox::MIGRATIONS.len(), 2);
    assert_eq!(outlast::saga::MIGRATIONS.len(), 2);
    let _ = account_of("1");
}

async fn rows(stack: &Stack, count: &'static str) -> i64 {
    sqlx::query_scalar(count)
        .fetch_one(stack.money.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rows_of_a_recharge_that_ended_long_ago_are_deleted_and_its_repeat_is_not_charged_again()
 {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.settle().await;
    stack
        .money
        .execute("UPDATE outlast_saga SET ended_at = now() - interval '31 days'")
        .await;
    stack
        .money
        .execute("UPDATE outlast_inbox SET received_at = now() - interval '31 days'")
        .await;
    let messages = rows(&stack, "SELECT count(*) FROM outlast_inbox").await;

    let forgotten = forget_ended_recharges(stack.money.database.pool(), KEEP_ENDED_RECHARGES)
        .await
        .unwrap();

    assert!(messages > 0);
    assert_eq!(i64::try_from(forgotten).unwrap(), 1 + messages);
    assert_eq!(rows(&stack, "SELECT count(*) FROM outlast_saga").await, 0);
    assert_eq!(rows(&stack, "SELECT count(*) FROM outlast_inbox").await, 0);
    let repeat = stack.recharge_status().await;
    stack.settle().await;
    assert_eq!(repeat, 1);
    assert_eq!(stack.banking.charges(), 1);
    assert_eq!(stack.balance().await, 700);
    assert_eq!(stack.status().await.as_deref(), Some("SUCCEEDED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rows_of_a_recharge_that_ended_within_the_time_they_are_kept_stay() {
    let stack = Stack::start().await;
    stack.recharge().await;
    stack.settle().await;
    stack
        .money
        .execute("UPDATE outlast_saga SET ended_at = now() - interval '29 days'")
        .await;
    stack
        .money
        .execute("UPDATE outlast_inbox SET received_at = now() - interval '29 days'")
        .await;

    let forgotten = forget_ended_recharges(stack.money.database.pool(), KEEP_ENDED_RECHARGES)
        .await
        .unwrap();

    assert_eq!(forgotten, 0);
    assert!(stack.saga_ended().await);
}

const KEPT_APART: [&str; 11] = [
    "aggregate_identifier",
    "counted_up_to",
    "event_id",
    "fingerprint",
    "line_id",
    "member_money_id",
    "message_id",
    "position",
    "posting_xid",
    "transaction_id",
    "deadline_id",
];

fn without_what_differs_by_run(row: Value) -> Value {
    match row {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(name, value)| {
                    !KEPT_APART.contains(&name.as_str()) && !(name == "id" && value.is_number())
                })
                .map(|(name, value)| {
                    let value = if name.ends_with("_at") || name.ends_with("At") {
                        json!(!value.is_null())
                    } else {
                        without_what_differs_by_run(value)
                    };
                    (name, value)
                })
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(without_what_differs_by_run).collect())
        }
        other => other,
    }
}

async fn rows_left(money: &Money, id: &str, member: &str) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename",
    )
    .fetch_all(money.owner.pool())
    .await
    .unwrap();
    let mut left = Vec::new();
    for table in tables {
        let rows: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT to_jsonb(row) FROM {table} row \
             WHERE to_jsonb(row)::text LIKE '%' || $1 || '%' OR to_jsonb(row)::text LIKE '%' || $2 || '%'"
        )))
        .bind(id)
        .bind(member)
        .fetch_all(money.owner.pool())
        .await
        .unwrap();
        let mut rows: Vec<String> = rows
            .into_iter()
            .map(|row| {
                let row = without_what_differs_by_run(row).to_string();
                format!(
                    "{table} {}",
                    row.replace(id, "ID").replace(member, "MEMBER")
                )
            })
            .collect();
        rows.sort();
        left.extend(rows);
    }
    left
}

async fn read_by_wallet_service(money: &Money, id: &str, member: &str) -> Vec<String> {
    let mut read = Vec::new();
    for path in [
        format!("/ledger/request-ids/{id}"),
        format!("/money/old-top-ups?requestId={id}"),
        format!("/ledger/top-ups/{id}"),
    ] {
        let request = money
            .client()
            .get(format!("{}{path}", money.service))
            .header("x-jaypay-service", "wallet-service");
        let (status, body) = money.send(request).await;
        let body = without_what_differs_by_run(body).to_string();
        read.push(format!(
            "{status} {}",
            body.replace(id, "ID").replace(member, "MEMBER")
        ));
    }
    read
}

impl Stack {
    async fn left_by_the_saga(&self, left: Left) {
        match left {
            Left::Running | Left::Credited => {}
            Left::FailedWithoutAnAccount => self.banking.without_account(&self.member),
            Left::FailedBeforeTheBank => self.money.members.invalid(&self.member),
            Left::Refused => self.banking.charge(Charge::Refused),
            Left::RolledBack => {
                self.banking.charge(Charge::Unconfirmed);
                self.banking.refunds(&[], Refund::Finished);
            }
            Left::RefundUnconfirmed => {
                self.banking.charge(Charge::Unconfirmed);
                self.banking.refunds(&[], Refund::Refused);
            }
            Left::ChargeRefusedButMoved => self.banking.charge(Charge::RefusedButMoved),
        }
        self.recharge().await;
        if left != Left::Running {
            self.settle().await;
            for _ in 0..4 {
                self.pass_time().await;
            }
        }
        assert_eq!(
            self.status().await.as_deref(),
            Some(left.status()),
            "{left:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rows_the_tests_write_for_an_old_top_up_are_the_rows_the_saga_leaves_however_it_ended()
{
    for left in Left::ENDED {
        let stack = Stack::start().await;
        stack.left_by_the_saga(left).await;
        let written_for = stack.money.member_with_balance(0).await;
        let written = old_top_ups::left(&stack.money, &written_for, 700, left).await;

        let by_the_saga = rows_left(&stack.money, &stack.id, &stack.member).await;
        assert!(
            by_the_saga
                .iter()
                .any(|row| row.starts_with("wallet_change ")),
            "{left:?} {by_the_saga:#?}"
        );
        assert_eq!(
            by_the_saga
                .iter()
                .any(|row| row.starts_with("outlast_saga ")),
            left != Left::FailedWithoutAnAccount,
            "{left:?} {by_the_saga:#?}"
        );
        assert_eq!(
            rows_left(&stack.money, &written, &written_for).await,
            by_the_saga,
            "{left:?}"
        );
        assert_eq!(
            read_by_wallet_service(&stack.money, &written, &written_for).await,
            read_by_wallet_service(&stack.money, &stack.id, &stack.member).await,
            "{left:?}"
        );
        assert_eq!(stack.review_needed().await, left.in_review(), "{left:?}");

        stack
            .money
            .execute("UPDATE outlast_saga SET ended_at = now() - interval '31 days'")
            .await;
        forget_ended_recharges(stack.money.database.pool(), KEEP_ENDED_RECHARGES)
            .await
            .unwrap();
        let forgotten_for = stack.money.member_with_balance(0).await;
        let forgotten = old_top_ups::forgotten(&stack.money, &forgotten_for, 700, left).await;
        let by_the_saga = rows_left(&stack.money, &stack.id, &stack.member).await;
        assert!(
            !by_the_saga
                .iter()
                .any(|row| row.starts_with("outlast_saga ")),
            "{left:?} {by_the_saga:#?}"
        );
        assert_eq!(
            rows_left(&stack.money, &forgotten, &forgotten_for).await,
            by_the_saga,
            "{left:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rows_the_tests_write_for_a_top_up_that_still_runs_are_its_change_and_its_saga() {
    let stack = Stack::start().await;
    stack.left_by_the_saga(Left::Running).await;
    let written_for = stack.money.member_with_balance(0).await;
    let written = old_top_ups::left(&stack.money, &written_for, 700, Left::Running).await;

    let of_the_change_and_the_saga = |rows: Vec<String>| -> Vec<String> {
        rows.into_iter()
            .filter(|row| {
                !row.starts_with("outlast_outbox ") && !row.starts_with("outlast_deadline ")
            })
            .collect()
    };
    let by_the_saga = rows_left(&stack.money, &stack.id, &stack.member).await;
    assert!(
        by_the_saga
            .iter()
            .any(|row| row.starts_with("outlast_saga ")),
        "{by_the_saga:#?}"
    );
    assert_eq!(
        of_the_change_and_the_saga(rows_left(&stack.money, &written, &written_for).await),
        of_the_change_and_the_saga(by_the_saga)
    );
    assert_eq!(
        read_by_wallet_service(&stack.money, &written, &written_for).await,
        read_by_wallet_service(&stack.money, &stack.id, &stack.member).await
    );
}
