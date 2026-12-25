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
const SETUP: &str = "The bank is asked once before the test";

struct Stack {
    money: Money,
    banking: Banking,
    process: Process,
    member: String,
    id: String,
}

impl Stack {
    async fn asked(charge: Charge, inquiry: Inquiry) -> Self {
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
        stack.banking.inquiry(inquiry);
        let (status, body) = stack
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&stack.id, &stack.member, "700"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        stack.money.settle(&stack.process).await;
        stack
    }

    async fn with_a_recharge_that_needs_review() -> Self {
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
        stack.banking.charge(Charge::Unconfirmed);
        stack.banking.refunds(&[], Refund::Refused);
        let (status, body) = stack
            .money
            .post_json(
                "/money/increase-eda",
                &change_body(&stack.id, &stack.member, "700"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        stack.money.settle(&stack.process).await;
        stack.pass_time().await;
        stack.pass_time().await;
        assert_eq!(stack.reviews().await.len(), 1);
        stack
    }

    async fn with_a_recharge_whose_refund_the_bank_refused() -> Self {
        let stack = Self::with_a_recharge_that_needs_review().await;
        let (status, body) = stack
            .act("ask-again", Some(STAFF), json!({"reason": SETUP}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["outcome"], "REFUSED");
        stack.banking.inquiry(Inquiry::Applied);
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

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self.money.get("/money/reviews").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["reviews"].as_array().unwrap().clone()
    }

    async fn act(&self, action: &str, staff: Option<&str>, mut body: Value) -> (StatusCode, Value) {
        if body.get("reasonCode").is_none() {
            body["reasonCode"] = json!("SYSTEM_FAULT");
            body["reference"] = json!(" CASE-1 ");
        }
        let mut request = self
            .money
            .client()
            .post(format!(
                "{}/money/reviews/{}/{action}",
                self.money.service, self.id
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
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
        assert_eq!(body["mismatchedWalletCount"], 0, "{body}");
        body["rechargeSuspense"]["balance"].as_i64().unwrap()
    }

    async fn actions(&self) -> Vec<(String, String, String, String)> {
        sqlx::query_as(
            "SELECT action, outcome, reason, staff FROM review_action \
             WHERE request_id = $1 AND outcome <> 'REQUESTED' AND reason <> $2 ORDER BY action_id",
        )
        .bind(&self.id)
        .bind(SETUP)
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn evidence(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT reason_code, reference FROM review_action \
             WHERE request_id = $1 AND outcome <> 'REQUESTED' AND reason <> $2 ORDER BY action_id",
        )
        .bind(&self.id)
        .bind(SETUP)
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }

    async fn told_recharged(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM outlast_event WHERE event_type = 'wallet-charged-from-bank' \
             AND metadata ->> 'toldFrom' = 'events' AND payload ->> 'requestId' = $1",
        )
        .bind(&self.id)
        .fetch_one(self.money.database.pool())
        .await
        .unwrap()
    }
}

fn action(action: &str, outcome: &str, reason: &str) -> (String, String, String, String) {
    (
        action.to_owned(),
        outcome.to_owned(),
        reason.to_owned(),
        STAFF.to_owned(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_that_needs_review_is_listed_with_what_an_operator_needs_to_settle_it() {
    let stack = Stack::with_a_recharge_that_needs_review().await;

    let reviews = stack.reviews().await;

    let review = &reviews[0];
    assert_eq!(review["requestId"], stack.id.as_str());
    assert_eq!(review["membershipId"], stack.member.as_str());
    assert_eq!(review["amount"], 700);
    assert_eq!(review["state"], "ROLLBACK_UNCONFIRMED");
    assert_eq!(review["attempts"], 1);
    assert_eq!(review["lastError"], "The bank refused the refund");
    assert!(review["reviewNeededAt"].is_string(), "{review}");
    assert!((0..60).contains(&review["ageSeconds"].as_i64().unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_the_bank_is_still_asked_about_is_not_listed() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;

    let (status, body) = money.get("/money/reviews").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "reviews": [], "nextAfter": null, "total": 0 })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_without_a_reason_or_without_a_named_staff_member_is_refused_and_changes_nothing()
{
    let stack = Stack::with_a_recharge_that_needs_review().await;

    let refused = [
        stack
            .act("resolve", Some(STAFF), json!({"outcome": "REFUNDED"}))
            .await,
        stack
            .act(
                "resolve",
                Some(STAFF),
                json!({"outcome": "REFUNDED", "reason": "   "}),
            )
            .await,
        stack.act("ask-again", Some(STAFF), json!({})).await,
        stack
            .act(
                "resolve",
                None,
                json!({"outcome": "REFUNDED", "reason": "The bank statement shows the refund"}),
            )
            .await,
        stack
            .act(
                "resolve",
                Some(STAFF),
                json!({"outcome": "GONE", "reason": "The bank statement shows the refund"}),
            )
            .await,
        stack
            .act(
                "resolve",
                Some(STAFF),
                json!({"outcome": "REFUNDED", "reason": "Seen", "reasonCode": null}),
            )
            .await,
        stack
            .act(
                "ask-again",
                Some(STAFF),
                json!({"reason": "Seen", "reasonCode": "BECAUSE"}),
            )
            .await,
        stack
            .act(
                "resolve",
                Some(STAFF),
                json!({"outcome": "REFUNDED", "reason": "Seen at the bank", "reasonCode": "OTHER"}),
            )
            .await,
    ];

    let answers: Vec<_> = refused
        .iter()
        .map(|(status, body)| (status.as_u16(), body["error"].as_str().unwrap_or_default()))
        .collect();
    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED"),
            (400, "REVIEW_REASON_REQUIRED"),
            (400, "REVIEW_REASON_REQUIRED"),
            (403, "STAFF_NOT_NAMED"),
            (400, "REVIEW_OUTCOME_UNKNOWN"),
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (400, "REVIEW_REFERENCE_REQUIRED"),
        ]
    );
    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    assert_eq!(stack.suspense().await, 700);
    assert_eq!(stack.actions().await, []);
    assert_eq!(stack.reviews().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_resolved_as_refunded_fails_leaves_the_suspense_and_the_list_and_keeps_who_resolved_it()
 {
    let stack = Stack::with_a_recharge_whose_refund_the_bank_refused().await;

    let (status, body) = stack
        .act(
            "resolve",
            Some(STAFF),
            json!({"outcome": "REFUNDED", "reason": "  The bank statement shows the refund "}),
        )
        .await;
    let again = stack
        .act(
            "resolve",
            Some(STAFF),
            json!({"outcome": "CHARGED", "reason": "Second thoughts"}),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "REFUNDED");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.reviews().await.len(), 0);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.told_recharged().await, 0);
    assert_eq!(
        stack.actions().await,
        [action(
            "RESOLVE",
            "REFUNDED",
            "The bank statement shows the refund"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recharge_resolved_as_charged_credits_the_wallet_once_through_the_ledger_and_tells_it_once()
 {
    let stack = Stack::with_a_recharge_whose_refund_the_bank_refused().await;

    let (status, body) = stack
        .act(
            "resolve",
            Some(STAFF),
            json!({"outcome": "CHARGED", "reason": "The bank kept the charge"}),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.status().await, "SUCCEEDED");
    assert_eq!(stack.money.balance_of(&stack.member).await, 700);
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.told_recharged().await, 1);
    assert_eq!(stack.reviews().await.len(), 0);
    assert_eq!(
        stack.actions().await,
        [action("RESOLVE", "CHARGED", "The bank kept the charge")]
    );
    assert_eq!(
        stack.evidence().await,
        [("SYSTEM_FAULT".to_owned(), Some("CASE-1".to_owned()))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_audit_row_is_neither_changed_nor_deleted() {
    let stack = Stack::with_a_recharge_whose_refund_the_bank_refused().await;
    stack
        .act(
            "resolve",
            Some(STAFF),
            json!({"outcome": "REFUNDED", "reason": "Seen at the bank", "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reference": "statement 12"}),
        )
        .await;
    let pool = stack.money.database.pool();

    let changed = sqlx::query("UPDATE review_action SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM review_action").execute(pool).await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(
        stack.actions().await,
        [action("RESOLVE", "REFUNDED", "Seen at the bank")]
    );
    assert_eq!(
        stack.evidence().await,
        [(
            "CONFIRMED_WITH_THE_OTHER_SIDE".to_owned(),
            Some("statement 12".to_owned())
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_keeps_the_recharge_listed_while_the_bank_does_not_confirm_and_settles_it_when_it_does()
 {
    let stack = Stack::with_a_recharge_that_needs_review().await;
    stack
        .banking
        .refunds(&[Refund::Unconfirmed], Refund::Finished);
    let asked_before = stack.banking.rollbacks();

    let first = stack
        .act(
            "ask-again",
            Some(STAFF),
            json!({"reason": "The bank was down"}),
        )
        .await;
    let listed_after_the_first = stack.reviews().await;
    let second = stack
        .act(
            "ask-again",
            Some(STAFF),
            json!({"reason": "The bank is back"}),
        )
        .await;

    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first.1["outcome"], "UNCONFIRMED");
    assert_eq!(listed_after_the_first.len(), 1);
    assert_eq!(
        listed_after_the_first[0]["lastError"],
        "The bank has not confirmed the refund"
    );
    assert_eq!(second.1["outcome"], "REFUNDED");
    assert_eq!(stack.banking.rollbacks(), asked_before + 2);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.reviews().await.len(), 0);
    assert_eq!(
        stack.actions().await,
        [
            action("ASK_AGAIN", "UNCONFIRMED", "The bank was down"),
            action("ASK_AGAIN", "REFUNDED", "The bank is back"),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resolution_whose_audit_row_cannot_be_written_changes_nothing() {
    let stack = Stack::with_a_recharge_whose_refund_the_bank_refused().await;
    stack
        .money
        .execute(
            "ALTER TABLE review_action ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER') NOT VALID",
        )
        .await;

    let (status, _) = stack
        .act(
            "resolve",
            Some(STAFF),
            json!({"outcome": "CHARGED", "reason": "The bank kept the charge"}),
        )
        .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    assert_eq!(stack.suspense().await, 700);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.told_recharged().await, 0);
    assert_eq!(stack.actions().await, []);
    assert_eq!(stack.reviews().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_on_a_recharge_that_is_not_in_review_is_refused() {
    let stack = Stack::with_a_recharge_that_needs_review().await;
    let unknown = stack
        .money
        .client()
        .post(format!(
            "{}/money/reviews/never-requested/resolve",
            stack.money.service
        ))
        .header("x-jaypay-staff", STAFF)
        .json(&json!({"outcome": "REFUNDED", "reason": "A guess", "reasonCode": "OTHER", "reference": "none"}))
        .send()
        .await
        .unwrap();

    assert_eq!(unknown.status(), StatusCode::CONFLICT);
    assert_eq!(stack.actions().await, []);
}

async fn settles_as_charged_once(stack: &Stack) {
    let listed = stack.reviews().await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["state"], "CHARGE_REFUSED_BUT_MOVED");
    assert_eq!(listed[0]["lastError"], "CHARGE_REFUSED_BUT_MOVED");
    assert_eq!(stack.status().await, "CHARGE_REFUSED_BUT_MOVED");
    assert_eq!(stack.suspense().await, 700);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 0);
    stack.banking.inquiry(Inquiry::RefusedButMoved);

    let resolution = json!({"outcome": "CHARGED", "reason": "The statement shows the charge"});
    let (first, body) = stack.act("resolve", Some(STAFF), resolution.clone()).await;
    let (again, _) = stack.act("resolve", Some(STAFF), resolution).await;

    assert_eq!(first, StatusCode::OK, "{body}");
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(stack.status().await, "SUCCEEDED");
    assert_eq!(stack.money.balance_of(&stack.member).await, 700);
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.told_recharged().await, 1);
    assert_eq!(stack.reviews().await.len(), 0);
    assert_eq!(
        stack.actions().await,
        [action(
            "RESOLVE",
            "CHARGED",
            "The statement shows the charge"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_does_not_confirm_is_asked_about_and_one_it_refused_although_the_money_moved_is_listed_and_settled_once()
 {
    let stack = Stack::asked(Charge::Unconfirmed, Inquiry::RefusedButMoved).await;
    assert_eq!(stack.banking.inquiries_of(&stack.id), 0);

    stack.pass_time().await;

    assert_eq!(stack.banking.inquiries_of(&stack.id), 1);
    settles_as_charged_once(&stack).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_answered_as_refused_although_the_money_moved_is_not_credited_and_is_listed_and_settled_once()
 {
    let stack = Stack::asked(Charge::RefusedButMoved, Inquiry::StillProcessing).await;

    settles_as_charged_once(&stack).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_refused_although_the_money_moved_is_refunded_through_the_bank_when_a_person_asks_again()
 {
    let stack = Stack::asked(Charge::RefusedButMoved, Inquiry::StillProcessing).await;

    let (status, body) = stack
        .act("ask-again", Some(STAFF), json!({"reason": "Send it back"}))
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.money.balance_of(&stack.member).await, 0);
    assert_eq!(stack.reviews().await.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_does_not_confirm_that_landed_is_credited_when_the_bank_is_asked_and_is_not_rolled_back()
 {
    let stack = Stack::asked(Charge::Unconfirmed, Inquiry::Applied).await;

    stack.pass_time().await;

    assert_eq!(stack.status().await, "SUCCEEDED");
    assert_eq!(stack.money.balance_of(&stack.member).await, 700);
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 0);
    assert_eq!(stack.reviews().await.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_refused_without_moving_money_fails_as_before_and_the_bank_is_not_asked()
{
    let stack = Stack::asked(Charge::Refused, Inquiry::RefusedButMoved).await;

    stack.pass_time().await;

    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.banking.inquiries_of(&stack.id), 0);
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.reviews().await.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charge_the_bank_still_processes_when_asked_fails_and_is_rolled_back_as_before() {
    let stack = Stack::asked(Charge::Unconfirmed, Inquiry::StillProcessing).await;

    stack.pass_time().await;

    assert_eq!(stack.banking.inquiries_of(&stack.id), 1);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), 1);
    assert_eq!(stack.reviews().await.len(), 0);
}

fn rows_of(listed: &Value) -> Vec<(String, String)> {
    listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|review| {
            (
                review["requestId"].as_str().unwrap().to_owned(),
                review["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn the_top_ups_to_review_page_oldest_first_after_a_mark_that_tells_a_deadline_from_its_top_up()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let first = new_request_id();
    let second = new_request_id();
    let third = new_request_id();
    for (request_id, status, minute) in [
        (&first, "ROLLBACK_UNCONFIRMED", 0),
        (&second, "ROLLBACK_UNCONFIRMED", 1),
        (&third, "CHARGE_REFUSED_BUT_MOVED", 1),
    ] {
        money
            .execute(&format!(
                "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at, review_needed_at) \
                 VALUES ('{request_id}', {member}, 'INCREASE', 700, '{status}', now(), \
                 timestamptz '2026-12-06 00:00:00+00' + interval '{minute} minutes')"
            ))
            .await;
    }
    money
        .execute(&format!(
            "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at, failed_at) \
             VALUES (gen_random_uuid(), 'durably-saga:recharge', '\"{first}\"', now(), now(), \
             timestamptz '2026-12-06 00:01:00+00')"
        ))
        .await;

    let (status, every) = money.get("/money/reviews").await;
    assert_eq!(status, StatusCode::OK, "{every}");
    assert_eq!(every["nextAfter"], Value::Null, "{every}");
    assert_eq!(every["total"], 4, "{every}");
    let every = rows_of(&every);
    assert_eq!(every.len(), 4, "{every:?}");
    assert_eq!(every[0], (first.clone(), "ROLLBACK_UNCONFIRMED".to_owned()));

    let (status, page) = money.get("/money/reviews?size=2").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 4, "{page}");
    let mut paged = rows_of(&page);
    let mark = page["nextAfter"]
        .as_str()
        .expect("a mark after a full page")
        .to_owned();
    let (_, rest) = money
        .get(&format!(
            "/money/reviews?size=2&after={}",
            urlencoding(&mark)
        ))
        .await;
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");
    assert_eq!(rest["total"], 4, "{rest}");
    paged.extend(rows_of(&rest));
    assert_eq!(paged, every);

    for wrong in ["size=0", "size=201", "after=x", "after=1.", "before=5"] {
        let (status, body) = money.get(&format!("/money/reviews?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{wrong}: {body}");
    }
}

fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_the_bank_answers_after_the_old_top_ups_were_retired_is_kept_and_settles_nothing()
{
    let stack = Stack::with_a_recharge_that_needs_review().await;
    stack.banking.refunds(&[], Refund::Finished);
    stack.banking.hold_rollbacks();

    let asked = stack.act(
        "ask-again",
        Some(STAFF),
        json!({"reason": "Asked before the retirement"}),
    );
    let retired_meanwhile = async {
        stack.banking.rollbacks_waiting(1).await;
        stack
            .money
            .execute(
                "INSERT INTO top_up_retirement (retirement_id, method, drain_version, admission_closed_at, certified_by, \
                 reason_code, reason_note, drain, legacy_top_ups, notices_expected, notice_set_digest, \
                 notice_evidence_digest, notice_evidence_reference) \
                 VALUES (gen_random_uuid(), 'CERTIFIED', 2, now(), 'test', 'OTHER', 'retired by a test', '{}', 0, 0, \
                 repeat('0', 64), repeat('0', 64), 'test')",
            )
            .await;
        stack.banking.release_rollbacks();
    };
    let ((status, body), ()) = tokio::join!(asked, retired_meanwhile);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "REFUNDED", "{body}");
    assert_eq!(stack.status().await, "ROLLBACK_UNCONFIRMED");
    assert_eq!(stack.reviews().await.len(), 1);
    assert_eq!(
        stack.actions().await,
        [action(
            "ASK_AGAIN",
            "REFUNDED",
            "Asked before the retirement"
        )]
    );
    let (status, body) = stack
        .act("ask-again", Some(STAFF), json!({"reason": "Asked after"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UPS_RETIRED", "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_asking_the_bank_again_at_once_settle_the_refund_once() {
    let stack = Stack::with_a_recharge_that_needs_review().await;
    stack.banking.refunds(&[], Refund::Finished);
    let asked_before = stack.banking.rollbacks_of(&stack.id);
    stack.banking.hold_rollbacks();

    let one = stack.act("ask-again", Some(STAFF), json!({"reason": "One"}));
    let other = stack.act(
        "ask-again",
        Some("operator-lee"),
        json!({"reason": "Other"}),
    );
    let both_wait = async {
        stack.banking.rollbacks_waiting(2).await;
        stack.banking.release_rollbacks();
    };
    let ((one, one_body), (other, other_body), ()) = tokio::join!(one, other, both_wait);

    assert_eq!(one, StatusCode::OK, "{one_body}");
    assert_eq!(other, StatusCode::OK, "{other_body}");
    assert_eq!(stack.banking.rollbacks_of(&stack.id), asked_before + 2);
    assert_eq!(stack.status().await, "FAILED");
    assert_eq!(stack.suspense().await, 0);
    assert_eq!(stack.reviews().await.len(), 0);
    let outcomes: Vec<String> = stack
        .actions()
        .await
        .into_iter()
        .map(|(kind, outcome, ..)| format!("{kind} {outcome}"))
        .collect();
    assert_eq!(outcomes, ["ASK_AGAIN REFUNDED", "ASK_AGAIN REFUNDED"]);
}
