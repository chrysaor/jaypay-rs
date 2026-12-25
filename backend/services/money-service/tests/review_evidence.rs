mod support;

use outlast::deadline::Outcome;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Money, Process, TEST_TIMEOUT,
    banking::{Banking, Charge, Inquiry, Refund},
    change_body, new_request_id,
};

const STAFF: &str = "operator-kim";
const AMOUNT: i64 = 700;

struct Stack {
    money: Money,
    banking: Banking,
    process: Process,
    member: String,
    id: String,
}

impl Stack {
    async fn started(charge: Charge) -> Self {
        Self::started_for(charge, AMOUNT).await
    }

    async fn started_for(charge: Charge, amount: i64) -> Self {
        let banking = Banking::default();
        let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
        let process = money.process().await;
        let member = money.member_with_balance(0).await;
        let stack = Self {
            money,
            banking,
            process,
            member,
            id: new_request_id(),
        };
        stack.banking.charge(charge);
        stack.banking.refunds(&[], Refund::Unconfirmed);
        let (status, body) = stack
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&stack.id, &stack.member, &amount.to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        stack.money.settle(&stack.process).await;
        stack
    }

    async fn with_a_refund_nobody_confirmed() -> Self {
        let stack = Self::started(Charge::Unconfirmed).await;
        while stack.status().await != "ROLLBACK_UNCONFIRMED" || stack.reviews().await == 0 {
            stack.pass_time().await;
        }
        stack.banking.inquiry(Inquiry::Applied);
        stack
    }

    async fn with_a_charge_refused_although_the_money_moved() -> Self {
        let stack = Self::started(Charge::RefusedButMoved).await;
        assert_eq!(stack.status().await, "CHARGE_REFUSED_BUT_MOVED");
        stack.banking.inquiry(Inquiry::RefusedButMoved);
        stack
    }

    async fn pass_time(&self) {
        self.money
            .execute("UPDATE outlast_deadline SET due_at = now() - interval '1 minute' WHERE failed_at IS NULL")
            .await;
        while let Some(outcome) = self.process.deadlines.run_once().await.unwrap() {
            assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        }
        self.money.settle(&self.process).await;
    }

    async fn reviews(&self) -> usize {
        let (status, body) = self.money.get("/money/reviews").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["reviews"].as_array().unwrap().len()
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
            .json(&body)
    }

    async fn act(&self, action: &str, body: Value) -> (StatusCode, Value) {
        let response = self.acting(action, body).send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn resolve(&self, outcome: &str) -> (StatusCode, Value) {
        self.act("resolve", json!({"outcome": outcome})).await
    }

    async fn ask_again(&self) -> (StatusCode, Value) {
        self.act("ask-again", json!({})).await
    }

    async fn refused(&self, outcome: &str, error: &str) {
        let (status, body) = self.resolve(outcome).await;
        assert_eq!(status, StatusCode::CONFLICT, "{outcome} {body}");
        assert_eq!(body["error"], error, "{outcome} {body}");
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&self.id)
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn suspense(&self) -> i64 {
        let (_, body) = self.money.get("/ledger/reconciliation").await;
        assert_eq!(body["difference"], 0, "{body}");
        body["rechargeSuspense"]["balance"].as_i64().unwrap()
    }

    async fn kept(&self) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT action, outcome, observed FROM review_action \
             WHERE request_id = $1 ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn kept_before_evidence_was_kept(&self, outcome: &str) {
        sqlx::query(
            "INSERT INTO review_action (request_id, action, outcome, reason, staff) \
             VALUES ($1, 'ASK_AGAIN', $2, 'An earlier release asked', $3)",
        )
        .bind(&self.id)
        .bind(outcome)
        .bind(STAFF)
        .execute(self.money.database.pool())
        .await
        .unwrap();
    }

    async fn nothing_moved_on_the_ledger(&self) {
        assert_eq!(self.suspense().await, AMOUNT);
        assert_eq!(self.money.balance_of(&self.member).await, 0);
        assert_eq!(self.reviews().await, 1);
    }
}

fn row(action: &str, outcome: &str, observed: Option<&str>) -> (String, String, Option<String>) {
    (
        action.to_owned(),
        outcome.to_owned(),
        observed.map(str::to_owned),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_nobody_confirmed_is_resolved_neither_way_before_the_bank_settles_it() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;

    stack.refused("CHARGED", "REFUND_NOT_SETTLED").await;
    stack.refused("REFUNDED", "REFUND_NOT_SETTLED").await;

    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    stack.nothing_moved_on_the_ledger().await;
    assert_eq!(stack.kept().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_the_final_word_of_the_bank_settles_nothing() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack.banking.refunds(
        &[Refund::Unconfirmed, Refund::Unanswered],
        Refund::Unconfirmed,
    );

    for outcome in ["UNCONFIRMED", "NOT_ANSWERED"] {
        let (status, body) = stack.ask_again().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["outcome"], outcome);
        stack.refused("CHARGED", "REFUND_NOT_SETTLED").await;
        stack.refused("REFUNDED", "REFUND_NOT_SETTLED").await;
    }

    stack.nothing_moved_on_the_ledger().await;
    assert_eq!(
        stack.kept().await,
        [
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "UNCONFIRMED", Some("UNCONFIRMED")),
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "NOT_ANSWERED", Some("NOT_ANSWERED")),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_that_says_refused_from_before_the_evidence_was_kept_settles_nothing() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack.kept_before_evidence_was_kept("REFUSED").await;

    stack.refused("CHARGED", "REFUND_NOT_SETTLED").await;
    stack.refused("REFUNDED", "REFUND_NOT_SETTLED").await;

    stack.nothing_moved_on_the_ledger().await;
    assert_eq!(stack.kept().await, [row("ASK_AGAIN", "REFUSED", None)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_refused_for_good_is_charged_once_when_the_charge_moved_that_amount() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack.kept_before_evidence_was_kept("REFUSED").await;
    stack.banking.refunds(&[], Refund::Refused);
    let asked_before = stack.banking.rollbacks_of(&stack.id);

    let (status, body) = stack.ask_again().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "REFUSED");
    stack.nothing_moved_on_the_ledger().await;
    let (first, body) = stack.resolve("CHARGED").await;
    let (again, _) = stack.resolve("CHARGED").await;

    assert_eq!(first, StatusCode::OK, "{body}");
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(stack.status().await, "SUCCEEDED");
    assert_eq!(stack.money.balance_of(&stack.member).await, AMOUNT);
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.banking.charges_of(&stack.id), 1);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), asked_before + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_does_not_confirm_for_that_amount_is_not_charged() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack.banking.refunds(&[], Refund::Refused);
    stack.ask_again().await;

    for inquiry in [
        Inquiry::StillProcessing,
        Inquiry::Refused,
        Inquiry::Unanswered,
    ] {
        stack.banking.inquiry(inquiry);
        stack.refused("CHARGED", "CHARGE_NOT_CONFIRMED").await;
    }
    stack.banking.inquiry(Inquiry::Applied);
    stack.banking.charged_amount(&stack.id, AMOUNT + 1);
    stack.refused("CHARGED", "CHARGE_OF_ANOTHER_AMOUNT").await;

    stack.nothing_moved_on_the_ledger().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_refused_although_the_money_moved_is_charged_while_no_refund_was_ever_asked() {
    let stack = Stack::with_a_charge_refused_although_the_money_moved().await;

    let (status, body) = stack.resolve("CHARGED").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.money.balance_of(&stack.member).await, AMOUNT);
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 0);
    assert_eq!(stack.banking.charges_of(&stack.id), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_that_is_on_its_way_to_the_bank_keeps_the_top_up_from_being_charged() {
    let stack = Stack::with_a_charge_refused_although_the_money_moved().await;
    stack.banking.refunds(&[], Refund::Finished);
    stack.banking.hold_rollbacks();

    let asking = tokio::spawn(stack.acting("ask-again", json!({})).send());
    stack.banking.rollbacks_waiting(1).await;
    assert_eq!(
        stack.kept().await,
        [row("ASK_AGAIN", "REQUESTED", Some("REQUESTED"))]
    );
    stack.refused("CHARGED", "REFUND_NOT_SETTLED").await;
    stack.refused("REFUNDED", "REFUND_NOT_SETTLED").await;
    stack.nothing_moved_on_the_ledger().await;
    stack.banking.release_rollbacks();
    let asked = asking.await.unwrap().unwrap();

    assert_eq!(asked.status(), StatusCode::OK);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
    stack.refused("CHARGED", "NOT_IN_REVIEW").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ask_that_died_before_the_bank_answered_keeps_the_top_up_from_being_charged() {
    let stack = Stack::with_a_charge_refused_although_the_money_moved().await;
    sqlx::query(
        "INSERT INTO review_action (request_id, action, outcome, reason, staff, observed) \
         VALUES ($1, 'ASK_AGAIN', 'REQUESTED', 'The instance died', $2, 'REQUESTED')",
    )
    .bind(&stack.id)
    .bind(STAFF)
    .execute(stack.money.database.pool())
    .await
    .unwrap();

    stack.refused("CHARGED", "REFUND_NOT_SETTLED").await;
    stack.nothing_moved_on_the_ledger().await;
    stack.banking.refunds(&[], Refund::Finished);
    let (status, body) = stack.ask_again().await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_of_the_bank_that_comes_after_the_review_closed_is_kept_and_changes_nothing() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack.banking.refunds(&[], Refund::Finished);
    let asked_before = stack.banking.rollbacks_of(&stack.id);
    stack.banking.hold_rollbacks();

    let first = tokio::spawn(stack.acting("ask-again", json!({})).send());
    stack.banking.rollbacks_waiting(1).await;
    let second = tokio::spawn(stack.acting("ask-again", json!({})).send());
    stack.banking.rollbacks_waiting(2).await;
    stack.banking.release_rollbacks();
    let answers = [
        first.await.unwrap().unwrap().status(),
        second.await.unwrap().unwrap().status(),
    ];

    assert_eq!(answers, [StatusCode::OK, StatusCode::OK]);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), asked_before + 2);
    let kept = stack.kept().await;
    assert_eq!(
        kept.iter()
            .filter(|kept| **kept == row("ASK_AGAIN", "REFUNDED", Some("FINISHED")))
            .count(),
        2,
        "{kept:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bank_that_says_refused_and_then_finished_stops_every_resolution_and_every_ask() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack
        .banking
        .refunds(&[Refund::Refused, Refund::Finished], Refund::Finished);

    assert_eq!(stack.ask_again().await.1["outcome"], "REFUSED");
    assert_eq!(stack.ask_again().await.1["outcome"], "REFUNDED");
    let asked = stack.banking.rollbacks_of(&stack.id);

    stack.refused("CHARGED", "REFUND_EVIDENCE_CONFLICTS").await;
    stack.refused("REFUNDED", "REFUND_EVIDENCE_CONFLICTS").await;
    let (status, body) = stack.ask_again().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REFUND_EVIDENCE_CONFLICTS");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), asked);
    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    stack.nothing_moved_on_the_ledger().await;
    let (_, listed) = stack.money.get("/money/reviews").await;
    assert_eq!(
        listed["reviews"][0]["lastError"],
        "The bank said that the refund finished and that it was refused"
    );
    assert_eq!(
        stack.kept().await,
        [
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "REFUSED", Some("REFUSED")),
            row("ASK_AGAIN", "REQUESTED", Some("REQUESTED")),
            row("ASK_AGAIN", "REFUNDED", Some("FINISHED")),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_that_another_service_opened_is_neither_resolved_nor_asked_about_here() {
    let stack = Stack::with_a_charge_refused_although_the_money_moved().await;
    sqlx::query(
        "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ($1, 'wallet-service')",
    )
    .bind(&stack.id)
    .execute(stack.money.database.pool())
    .await
    .unwrap();

    stack.refused("CHARGED", "TOP_UP_OWNED_ELSEWHERE").await;
    stack.refused("REFUNDED", "TOP_UP_OWNED_ELSEWHERE").await;
    let (status, body) = stack.ask_again().await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UP_OWNED_ELSEWHERE");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 0);
    assert_eq!(stack.suspense().await, AMOUNT);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.status().await, "CHARGE_REFUSED_BUT_MOVED");
    assert_eq!(stack.reviews().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_resolution_is_decided_again_by_the_evidence_when_it_is_carried_out() {
    let above_the_first_tier = 150_000;
    let stack = Stack::started_for(Charge::RefusedButMoved, above_the_first_tier).await;
    assert_eq!(stack.status().await, "CHARGE_REFUSED_BUT_MOVED");
    stack.banking.inquiry(Inquiry::RefusedButMoved);
    let (status, waiting) = stack.resolve("CHARGED").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{waiting}");
    let (status, asked) = stack.ask_again().await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["outcome"], "UNCONFIRMED");

    let approve = stack
        .money
        .client()
        .post(format!(
            "{}/money/approvals/{}/approve",
            stack.money.service, waiting["approvalId"]
        ))
        .header("x-jaypay-staff", "operator-lee")
        .header("content-type", "application/json")
        .body(json!({"reasonCode": "OTHER", "reason": "Checked the evidence"}).to_string());
    let (status, approved) = stack.money.send(approve).await;

    assert!(status.is_success(), "{approved}");
    assert_eq!(stack.status().await, "CHARGE_REFUSED_BUT_MOVED");
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.suspense().await, above_the_first_tier);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
}

async fn conflicts_counted(money: &Money) -> String {
    let metrics = jaypay_common::metrics::Metrics::default();
    money_service::adapter::metrics::GaveUpGauges::new(&metrics)
        .read(money.database.pool())
        .await
        .unwrap();
    metrics
        .encode()
        .lines()
        .find_map(|line| line.strip_prefix("jaypay_recharge_refund_evidence_conflicts "))
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_of_the_bank_that_conflict_are_counted_and_shown_to_a_person_who_only_reads() {
    let stack = Stack::with_a_refund_nobody_confirmed().await;
    stack
        .banking
        .refunds(&[Refund::Refused, Refund::Finished], Refund::Finished);

    assert_eq!(stack.ask_again().await.1["outcome"], "REFUSED");
    assert_eq!(conflicts_counted(&stack.money).await, "0.0");
    let (status, shown) = stack
        .money
        .get(&format!("/money/reviews/{}", stack.id))
        .await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["refundSafety"], "TERMINAL_NO_REFUND");

    assert_eq!(stack.ask_again().await.1["outcome"], "REFUNDED");
    assert_eq!(conflicts_counted(&stack.money).await, "1.0");
    let asked = stack.banking.rollbacks_of(&stack.id);
    for other in [
        format!("{}-retry", stack.id),
        format!("payout:{}", stack.id),
        format!("{}-held-again", stack.id),
    ] {
        sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
            .bind(&other)
            .execute(stack.money.database.pool())
            .await
            .unwrap();
    }

    let (status, shown) = stack
        .money
        .get(&format!("/money/reviews/{}", stack.id))
        .await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["requestId"], stack.id);
    assert_eq!(shown["membershipId"], stack.member);
    assert_eq!(shown["amount"], AMOUNT);
    assert_eq!(shown["status"], "ROLLBACK_UNCONFIRMED");
    assert_eq!(shown["inReview"], true);
    assert_eq!(shown["refundSafety"], "CONFLICT");
    assert_eq!(shown["owner"], "money-service");
    assert!(shown["reviewNeededAt"].is_string(), "{shown}");
    let kept: Vec<_> = shown["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| {
            assert_eq!(action["staff"], STAFF, "{action}");
            assert!(action["actedAt"].is_string(), "{action}");
            (
                action["action"].as_str().unwrap(),
                action["outcome"].as_str().unwrap(),
                action["observed"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kept,
        [
            ("ASK_AGAIN", "REQUESTED", "REQUESTED"),
            ("ASK_AGAIN", "REFUSED", "REFUSED"),
            ("ASK_AGAIN", "REQUESTED", "REQUESTED"),
            ("ASK_AGAIN", "REFUNDED", "FINISHED"),
        ]
    );
    let entries = shown["ledgerEntries"].as_array().unwrap();
    assert!(!entries.is_empty(), "{shown}");
    assert!(
        entries.iter().all(|entry| {
            let key = entry["entryKey"].as_str().unwrap();
            [
                stack.id.clone(),
                format!("held:{}", stack.id),
                format!("released:{}", stack.id),
                format!("{}-held", stack.id),
                format!("{}-released", stack.id),
            ]
            .iter()
            .any(|own| own == key)
                && entry["recordedAt"].is_string()
        }),
        "{shown}"
    );

    assert_eq!(stack.banking.rollbacks_of(&stack.id), asked);
    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    stack.nothing_moved_on_the_ledger().await;
    for method in [
        reqwest::Method::POST,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let answer = stack
            .money
            .client()
            .request(
                method,
                format!("{}/money/reviews/{}", stack.money.service, stack.id),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
    let (status, unknown) = stack.money.get("/money/reviews/nobody-asked-this").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
    assert_eq!(unknown["error"], "TOP_UP_NOT_FOUND");
}
