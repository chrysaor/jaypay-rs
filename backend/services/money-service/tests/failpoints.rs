mod support;

use std::sync::Arc;

use money_service::failpoints::{
    FailPointRegistry, MONEY_AFTER_COMMIT, MONEY_BEFORE_COMMIT, OF_A_RECHARGE_STEP, OF_A_REQUEST,
    RECHARGE_AFTER_CALL, RECHARGE_AFTER_COMMIT, RECHARGE_BEFORE_CALL, RECHARGE_BEFORE_COMMIT,
};
use outlast::outbox::failpoints::{AFTER_DELETE, AFTER_SEND, BEFORE_CLAIM, BEFORE_SEND};
use reqwest::StatusCode;
use support::{
    Money, TEST_TIMEOUT,
    banking::{Banking, Charge, Refund},
    change_body, new_member, new_request_id, payment_body,
};

const CHARGE: &str = "request-firm-banking";
const ROLL_BACK: &str = "rollback-firm-banking";

struct Stack {
    money: Money,
    banking: Banking,
    failpoints: Arc<FailPointRegistry>,
}

struct Recharge {
    member: String,
    id: String,
}

struct Settled {
    status: Option<String>,
    balance: i64,
    saga_ended: Option<bool>,
    review_needed: Option<bool>,
    told_recharged: i64,
    ledger_entries: i64,
    charges: usize,
    rollbacks: usize,
}

impl Stack {
    async fn start() -> Self {
        let banking = Banking::default();
        let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
        let failpoints = money.settings.failpoints.clone();
        Self {
            money,
            banking,
            failpoints,
        }
    }

    async fn member(&self) -> Recharge {
        Recharge {
            member: self.money.member_with_balance(0).await,
            id: new_request_id(),
        }
    }

    async fn ask(&self, recharge: &Recharge) -> Option<StatusCode> {
        self.money
            .client()
            .post(format!("{}/money/increase-eda", self.money.service))
            .header("content-type", "application/json")
            .body(change_body(&recharge.id, &recharge.member, "700"))
            .send()
            .await
            .ok()
            .map(|answer| answer.status())
    }

    async fn requested(&self) -> Recharge {
        let recharge = self.member().await;
        assert_eq!(self.ask(&recharge).await, Some(StatusCode::OK));
        recharge
    }

    async fn send_until_the_next_step_is(&self, recharge: &Recharge, step: &str) {
        let process = self.money.process().await;
        loop {
            self.money.new_steps_are_due().await;
            let next: Option<String> = sqlx::query_scalar(
                "SELECT kind FROM outlast_outbox WHERE key = $1 ORDER BY id LIMIT 1",
            )
            .bind(&recharge.id)
            .fetch_optional(self.money.database.pool())
            .await
            .unwrap();
            if next.as_deref() == Some(step) {
                return;
            }
            assert!(
                process.steps.run_once().await.unwrap().is_some(),
                "{step} was never the next step, which was {next:?}"
            );
        }
    }

    async fn deadlines_are_due_and_free(&self) {
        self.money
            .execute(
                "UPDATE outlast_deadline SET due_at = now() - interval '1 minute', \
                     lease_until = now() - interval '1 minute' WHERE failed_at IS NULL",
            )
            .await;
    }

    async fn run_the_deadlines(&self) {
        self.deadlines_are_due_and_free().await;
        let process = self.money.process().await;
        while process.deadlines.run_once().await.unwrap().is_some() {}
    }

    async fn the_process_dies_sending_a_step_at(&self, point: &str) {
        let process = self.money.process().await;
        fail_parallel::cfg(self.failpoints.clone(), point, "panic").unwrap();
        let died = tokio::spawn(async move { process.steps.run_once().await }).await;
        fail_parallel::remove(self.failpoints.clone(), point);
        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the process did not die at {point}"
        );
    }

    async fn the_process_dies_running_a_deadline_at(&self, point: &str) {
        self.deadlines_are_due_and_free().await;
        let process = self.money.process().await;
        fail_parallel::cfg(self.failpoints.clone(), point, "panic").unwrap();
        let died = tokio::spawn(async move { process.deadlines.run_once().await }).await;
        fail_parallel::remove(self.failpoints.clone(), point);
        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the process did not die at {point}"
        );
    }

    async fn another_process_sends_what_is_left(&self) {
        self.money
            .execute("UPDATE outlast_outbox SET lease_until = now() - interval '1 minute'")
            .await;
        self.money.settle(&self.money.process().await).await;
    }

    async fn settled(&self, recharge: &Recharge) -> Settled {
        let pool = self.money.database.pool();
        Settled {
            status: sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
                .bind(&recharge.id)
                .fetch_optional(pool)
                .await
                .unwrap(),
            balance: self.money.balance_of(&recharge.member).await,
            saga_ended: sqlx::query_scalar(
                "SELECT ended_at IS NOT NULL FROM outlast_saga \
                 WHERE kind = 'recharge' AND id = $1",
            )
            .bind(&recharge.id)
            .fetch_optional(pool)
            .await
            .unwrap(),
            review_needed: sqlx::query_scalar(
                "SELECT review_needed_at IS NOT NULL FROM wallet_change WHERE request_id = $1",
            )
            .bind(&recharge.id)
            .fetch_optional(pool)
            .await
            .unwrap(),
            told_recharged: self
                .money
                .count(
                    "SELECT count(*) FROM outlast_event WHERE event_type = 'wallet-charged-from-bank' \
                     AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = $1",
                    &recharge.id,
                )
                .await,
            ledger_entries: self
                .money
                .count(
                    "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                    &recharge.id,
                )
                .await,
            charges: self.banking.charges_of(&recharge.id),
            rollbacks: self.banking.rollbacks_of(&recharge.id),
        }
    }
}

fn points_of_a_step() -> Vec<(&'static str, usize)> {
    let before_the_call = [BEFORE_CLAIM, BEFORE_SEND, RECHARGE_BEFORE_CALL];
    let after_the_call = [RECHARGE_AFTER_CALL]
        .into_iter()
        .chain(outlast::saga::failpoints::ALL.iter().copied())
        .chain([RECHARGE_BEFORE_COMMIT, RECHARGE_AFTER_COMMIT, AFTER_SEND]);
    let points: Vec<_> = before_the_call
        .into_iter()
        .map(|point| (point, 1))
        .chain(after_the_call.map(|point| (point, 2)))
        .chain([(AFTER_DELETE, 1)])
        .collect();
    for point in OF_A_RECHARGE_STEP
        .iter()
        .chain(outlast::saga::failpoints::ALL)
    {
        assert!(points.iter().any(|(named, _)| named == point), "{point}");
    }
    points
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_whose_process_dies_at_any_point_of_the_step_credits_the_wallet_once() {
    let stack = Stack::start().await;
    for (point, calls) in points_of_a_step() {
        let recharge = stack.requested().await;
        stack.send_until_the_next_step_is(&recharge, CHARGE).await;

        stack.the_process_dies_sending_a_step_at(point).await;
        stack.another_process_sends_what_is_left().await;

        let settled = stack.settled(&recharge).await;
        assert_eq!(settled.status.as_deref(), Some("SUCCEEDED"), "{point}");
        assert_eq!(settled.balance, 700, "{point}");
        assert_eq!(settled.ledger_entries, 1, "{point}");
        assert_eq!(settled.told_recharged, 1, "{point}");
        assert_eq!(settled.saga_ended, Some(true), "{point}");
        assert_eq!(settled.charges, calls, "{point}");
        assert_eq!(settled.rollbacks, 0, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_rollback_whose_process_dies_at_any_point_of_the_step_still_reaches_review() {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    stack.banking.refunds(&[], Refund::Refused);
    for (point, calls) in points_of_a_step() {
        let recharge = stack.requested().await;
        stack.another_process_sends_what_is_left().await;
        stack.run_the_deadlines().await;
        stack
            .send_until_the_next_step_is(&recharge, ROLL_BACK)
            .await;

        stack.the_process_dies_sending_a_step_at(point).await;
        stack.another_process_sends_what_is_left().await;

        let settled = stack.settled(&recharge).await;
        assert_eq!(
            settled.status.as_deref(),
            Some("ROLLBACK_UNCONFIRMED"),
            "{point}"
        );
        assert_eq!(settled.review_needed, Some(true), "{point}");
        assert_eq!(settled.saga_ended, Some(true), "{point}");
        assert_eq!(settled.balance, 0, "{point}");
        assert_eq!(settled.told_recharged, 0, "{point}");
        assert_eq!(settled.charges, 1, "{point}");
        assert_eq!(settled.rollbacks, calls, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_whose_process_dies_at_any_point_of_its_step_fails_the_recharge_and_rolls_it_back_once()
 {
    let stack = Stack::start().await;
    stack.banking.charge(Charge::Unconfirmed);
    for point in outlast::saga::failpoints::ALL {
        let recharge = stack.requested().await;
        stack.another_process_sends_what_is_left().await;

        stack.the_process_dies_running_a_deadline_at(point).await;
        let left_by_the_dead = stack.settled(&recharge).await;
        stack.run_the_deadlines().await;
        stack.another_process_sends_what_is_left().await;

        assert_eq!(
            left_by_the_dead.status.as_deref(),
            Some("PENDING"),
            "{point}"
        );
        assert_eq!(left_by_the_dead.rollbacks, 0, "{point}");
        let settled = stack.settled(&recharge).await;
        assert_eq!(settled.status.as_deref(), Some("FAILED"), "{point}");
        assert_eq!(settled.saga_ended, Some(true), "{point}");
        assert_eq!(settled.balance, 0, "{point}");
        assert_eq!(settled.charges, 1, "{point}");
        assert_eq!(settled.rollbacks, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_whose_process_dies_around_its_commit_is_answered_by_its_repeat_and_credits_once()
{
    let stack = Stack::start().await;
    for (point, stored) in [(MONEY_BEFORE_COMMIT, false), (MONEY_AFTER_COMMIT, true)] {
        assert!(OF_A_REQUEST.contains(&point));
        let recharge = stack.member().await;

        fail_parallel::cfg(stack.failpoints.clone(), point, "panic").unwrap();
        let answer = stack.ask(&recharge).await;
        fail_parallel::remove(stack.failpoints.clone(), point);
        let left_by_the_dead = stack.settled(&recharge).await;
        let repeat = stack.ask(&recharge).await;
        stack.another_process_sends_what_is_left().await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(left_by_the_dead.status.is_some(), stored, "{point}");
        assert_eq!(left_by_the_dead.saga_ended.is_some(), stored, "{point}");
        assert_eq!(repeat, Some(StatusCode::OK), "{point}");
        let settled = stack.settled(&recharge).await;
        assert_eq!(settled.status.as_deref(), Some("SUCCEEDED"), "{point}");
        assert_eq!(settled.balance, 700, "{point}");
        assert_eq!(settled.ledger_entries, 1, "{point}");
        assert_eq!(settled.told_recharged, 1, "{point}");
        assert_eq!(settled.saga_ended, Some(true), "{point}");
        assert_eq!(settled.charges, 1, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_whose_process_dies_around_its_commit_is_not_answered_as_paid_and_its_repeat_debits_once()
 {
    let stack = Stack::start().await;
    for (point, stored) in [(MONEY_BEFORE_COMMIT, false), (MONEY_AFTER_COMMIT, true)] {
        let payer = stack.money.member_with_balance(5000).await;
        let id = new_request_id();
        let body = payment_body(&id, &payer, &new_member(), 3000, "90");
        let entries = || {
            stack.money.count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
                &id,
            )
        };

        fail_parallel::cfg(stack.failpoints.clone(), point, "panic").unwrap();
        let answer = stack
            .money
            .client()
            .post(format!("{}/money/decrease", stack.money.service))
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .ok()
            .map(|answer| answer.status());
        fail_parallel::remove(stack.failpoints.clone(), point);
        let left_by_the_dead = (entries().await, stack.money.balance_of(&payer).await);
        let (repeat, paid) = stack.money.post_json("/money/decrease", &body).await;

        assert_ne!(answer, Some(StatusCode::OK), "{point}");
        assert_eq!(
            left_by_the_dead,
            if stored { (1, 2000) } else { (0, 5000) },
            "{point}"
        );
        assert_eq!(repeat, StatusCode::OK, "{point}: {paid}");
        assert_eq!(entries().await, 1, "{point}");
        assert_eq!(stack.money.balance_of(&payer).await, 2000, "{point}");
        assert_eq!(
            stack
                .money
                .count(
                    "SELECT count(*) FROM ledger_command WHERE business_id = $1",
                    &id
                )
                .await,
            1,
            "{point}"
        );
    }
}
