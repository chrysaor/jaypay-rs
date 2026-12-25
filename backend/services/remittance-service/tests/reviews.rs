mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Remittance, request_id, to_bank, to_member};

const STAFF: &str = "operator-kim";

struct Stuck {
    remittance: Remittance,
    sender: String,
    receiver: String,
    request_id: String,
    id: String,
}

impl Stuck {
    async fn after_the_debit() -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance
            .jaypay
            .with(|ledger| ledger.money_silent.insert(receiver.clone()));
        Self::given_up(remittance, sender, receiver, "DEBITED").await
    }

    async fn before_the_debit() -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance
            .jaypay
            .with(|ledger| ledger.money_silent.insert(sender.clone()));
        Self::given_up(remittance, sender, receiver, "REQUESTED").await
    }

    async fn after_a_credit_whose_answer_was_lost() -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance.jaypay.unanswered("-increase", 4);
        Self::given_up(remittance, sender, receiver, "DEBITED").await
    }

    async fn in_a_transfer(silent: impl FnOnce(&mut support::jaypay::Ledger, String)) -> Self {
        let remittance = Remittance::start().await;
        let sender = remittance.jaypay.member_with_balance(10000);
        let account = format!("1002-{}", request_id());
        remittance
            .jaypay
            .with(|ledger| silent(ledger, account.clone()));
        let request_id = request_id();
        let body = to_bank(&request_id, &sender, "jay-bank", &account, "2500");
        Self::given_up_on(
            remittance,
            sender,
            account,
            request_id,
            &body,
            "TRANSFERRING",
        )
        .await
    }

    async fn given_up(
        remittance: Remittance,
        sender: String,
        receiver: String,
        stays: &str,
    ) -> Self {
        let request_id = request_id();
        let body = to_member(&request_id, &sender, &receiver, "2500");
        Self::given_up_on(remittance, sender, receiver, request_id, &body, stays).await
    }

    async fn given_up_on(
        remittance: Remittance,
        sender: String,
        receiver: String,
        request_id: String,
        body: &str,
        stays: &str,
    ) -> Self {
        let (status, _) = remittance.post(body).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        for _ in 0..3 {
            remittance.sweep().await;
        }
        assert_eq!(remittance.stored_status(&request_id).await, stays);
        sqlx::query(
            "UPDATE remittance SET bank_unreached_since = bank_unreached_since - interval '2 hours' \
             WHERE request_id = $1",
        )
        .bind(&request_id)
        .execute(remittance.database.pool())
        .await
        .unwrap();
        let id = remittance.stored_remittance_id(&request_id).await;
        Self {
            remittance,
            sender,
            receiver,
            request_id,
            id,
        }
    }

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self
            .remittance
            .send(
                self.remittance
                    .client()
                    .get(format!("{}/remittance/reviews", self.remittance.service)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["reviews"].as_array().unwrap().clone()
    }

    async fn act_on(
        &self,
        id: &str,
        action: &str,
        staff: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = self
            .remittance
            .client()
            .post(format!(
                "{}/remittance/reviews/{id}/{action}",
                self.remittance.service
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        self.remittance.send(request).await
    }

    async fn act(&self, action: &str, reason: &str) -> (StatusCode, Value) {
        self.act_on(
            &self.id,
            action,
            Some(STAFF),
            json!({ "reasonCode": "SYSTEM_FAULT", "reason": reason, "reference": " CASE-1 " }),
        )
        .await
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    fn arrival(&self, move_name: &str) -> String {
        format!("remittance-{}-{move_name}", self.id)
    }

    fn refunds_asked(&self) -> usize {
        let refund = self.arrival("refund");
        self.remittance
            .jaypay
            .money_calls()
            .iter()
            .filter(|call| **call == refund)
            .count()
    }

    async fn late(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self
            .remittance
            .send(
                self.remittance
                    .client()
                    .post(format!("{}{path}", self.remittance.others))
                    .json(&body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn outcomes(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT status_before, outcome, coalesce(voided_request_id, '-') FROM review_action \
             WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }

    async fn actions(&self) -> Vec<(String, String, String, String)> {
        sqlx::query_as(
            "SELECT action, status_before || ' ' || reason_code || ' ' || coalesce(reference, '-'), \
                    reason, staff FROM review_action \
             WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }
}

fn outcome(before: &str, outcome: &str, voided: &str) -> (String, String, String) {
    (before.to_owned(), outcome.to_owned(), voided.to_owned())
}

fn action(action: &str, before: &str, reason: &str) -> (String, String, String, String) {
    (
        action.to_owned(),
        format!("{before} SYSTEM_FAULT CASE-1"),
        reason.to_owned(),
        STAFF.to_owned(),
    )
}

#[tokio::test]
async fn a_remittance_the_sweep_gave_up_is_listed_with_its_state_and_what_it_waits_for() {
    let stuck = Stuck::after_the_debit().await;

    let reviews = stuck.reviews().await;

    assert_eq!(reviews.len(), 1);
    let review = &reviews[0];
    assert_eq!(review["remittanceId"], stuck.id.as_str());
    assert_eq!(review["requestId"], stuck.request_id.as_str());
    assert_eq!(review["fromMembershipId"], stuck.sender.as_str());
    assert_eq!(review["amount"], 2500);
    assert_eq!(review["state"], "DEBITED");
    assert_eq!(review["attempts"], 3);
    assert_eq!(
        review["lastError"],
        "The sender is debited and the credit of the receiver is not confirmed"
    );
    assert!(review["requestedAt"].is_string());
    assert!(review["ageSeconds"].as_i64().unwrap() >= 0);
}

#[tokio::test]
async fn a_remittance_the_sweep_still_tries_or_that_finished_is_not_listed() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(10000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "2500"))
        .await;
    let silent = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.insert(silent.clone()));
    remittance
        .post(&to_member(&request_id(), &sender, &silent, "100"))
        .await;
    remittance.sweep().await;

    let (status, body) = remittance
        .send(
            remittance
                .client()
                .get(format!("{}/remittance/reviews", remittance.service)),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "reviews": [], "nextAfter": null, "total": 0 })
    );
}

#[tokio::test]
async fn a_remittance_refunded_by_hand_gives_the_sender_the_money_back_and_keeps_who_did_it_and_why()
 {
    let stuck = Stuck::after_the_debit().await;
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 7500);

    let (status, body) = stuck
        .act(
            "refund",
            "  The receiver never got it, refunded for the system fault ",
        )
        .await;
    let again = stuck.act("refund", "Once more").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(stuck.status().await, "REFUNDED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 10000);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.receiver), 0);
    assert_eq!(stuck.reviews().await.len(), 0);
    let reason = "The receiver never got it, refunded for the system fault";
    assert_eq!(
        stuck.actions().await,
        [
            action("REFUND", "DEBITED", reason),
            action("REFUND", "DEBITED", reason)
        ]
    );
    let credit = stuck.arrival("increase");
    assert_eq!(
        stuck.outcomes().await,
        [
            outcome("DEBITED", "STARTED", &credit),
            outcome("DEBITED", "ACCEPTED", &credit)
        ]
    );
    assert_eq!(
        stuck.remittance.jaypay.with(|l| l.void_calls.clone()),
        [credit]
    );
}

#[tokio::test]
async fn a_refund_by_hand_of_a_remittance_whose_credit_was_applied_is_refused_and_the_remittance_is_completed()
 {
    let stuck = Stuck::after_a_credit_whose_answer_was_lost().await;
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.receiver), 2500);

    let (status, body) = stuck.act("refund", "The receiver says nothing came").await;
    let again = stuck.act("refund", "Once more").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "REMITTANCE_ARRIVED");
    assert!(body["message"].as_str().unwrap().contains("completed"));
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(stuck.status().await, "COMPLETED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 7500);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.receiver), 2500);
    assert_eq!(stuck.refunds_asked(), 0);
    assert_eq!(stuck.reviews().await.len(), 0);
    let credit = stuck.arrival("increase");
    assert_eq!(
        stuck.outcomes().await,
        [
            outcome("DEBITED", "STARTED", &credit),
            outcome("DEBITED", "ARRIVED", &credit)
        ]
    );
}

#[tokio::test]
async fn a_credit_that_arrives_after_the_refund_by_hand_is_refused_and_moves_no_money() {
    let stuck = Stuck::after_the_debit().await;
    let (status, body) = stuck.act("refund", "Give it back").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&stuck.receiver));

    let late = stuck
        .late(
            "/money/increase",
            json!({
                "requestId": stuck.arrival("increase"),
                "targetMembershipId": stuck.receiver,
                "amount": 2500,
            }),
        )
        .await;
    stuck.remittance.sweep().await;

    assert_eq!(late["moneyChangingResultStatus"], 4, "{late}");
    assert_eq!(stuck.status().await, "REFUNDED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 10000);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.receiver), 0);
    assert_eq!(stuck.refunds_asked(), 1);
}

#[tokio::test]
async fn a_refund_by_hand_of_a_transfer_whose_bank_cannot_be_reached_is_refused_and_the_list_says_why()
 {
    let stuck = Stuck::in_a_transfer(|ledger, account| {
        ledger.accounts_the_bank_is_silent_about.insert(account);
    })
    .await;

    let (status, body) = stuck.act("refund", "The bank never sent it").await;
    let listed = stuck.reviews().await;
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.accounts_the_bank_is_silent_about.clear());
    let retried = stuck.act("retry", "Ask the bank").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "BANK_ANSWER_UNKNOWN");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["state"], "TRANSFERRING");
    assert_eq!(listed[0]["reviewReason"], "BANK_NOT_REACHED");
    assert_eq!(listed[0]["bankAnswer"], "BANK_DID_NOT_ANSWER");
    assert!(listed[0]["bankUnreachedSince"].is_string(), "{}", listed[0]);
    assert_eq!(
        listed[0]["lastError"],
        "The sender is debited and the inquiry about the transfer has not reached the bank, which the sweep keeps asking. Close it as paid or as not paid with the evidence from the bank. A refund was refused because the inquiry did not reach the bank. The sweep asks the bank again"
    );
    assert_eq!(retried.1["remittanceStatus"], "REFUNDED", "{}", retried.1);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 10000);
    assert_eq!(stuck.refunds_asked(), 1);
    assert_eq!(
        stuck.remittance.jaypay.transfers_to(&stuck.receiver).len(),
        0
    );
    let transfer = stuck.arrival("transfer");
    assert_eq!(
        stuck.outcomes().await,
        [
            outcome("TRANSFERRING", "STARTED", &transfer),
            outcome("TRANSFERRING", "BANK_NOT_REACHED", &transfer),
            outcome("TRANSFERRING", "ACCEPTED", "-"),
        ]
    );
}

#[tokio::test]
async fn a_transfer_that_arrives_after_the_refund_by_hand_is_refused_and_never_lands() {
    let stuck = Stuck::in_a_transfer(|ledger, account| {
        ledger.failing_accounts.insert(account);
    })
    .await;

    let (status, body) = stuck.act("refund", "banking-service was down").await;
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.failing_accounts.clear());
    let late = stuck
        .late(
            "/banking/firmbanking/request",
            json!({
                "requestId": stuck.arrival("transfer"),
                "toBankName": "jay-bank",
                "toBankAccountNumber": stuck.receiver,
                "moneyAmount": 2500,
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["remittanceStatus"], "REFUNDED");
    assert_eq!(late["transferStatus"], "FAILED", "{late}");
    assert_eq!(
        stuck.remittance.jaypay.transfers_to(&stuck.receiver).len(),
        0
    );
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 10000);
    assert_eq!(stuck.refunds_asked(), 1);
    let transfer = stuck.arrival("transfer");
    assert_eq!(
        stuck.outcomes().await,
        [
            outcome("TRANSFERRING", "STARTED", &transfer),
            outcome("TRANSFERRING", "ACCEPTED", &transfer)
        ]
    );
}

#[tokio::test]
async fn a_refund_by_hand_whose_void_is_not_answered_refunds_nothing_and_can_be_sent_again() {
    let stuck = Stuck::after_the_debit().await;
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.voids_silent = true);

    let (status, body) = stuck.act("refund", "Give it back").await;
    let left = (stuck.status().await, stuck.refunds_asked());
    let listed = stuck.reviews().await;
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.voids_silent = false);
    let again = stuck.act("refund", "Give it back now").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(left, ("DEBITED".to_owned(), 0));
    assert!(
        listed[0]["lastError"]
            .as_str()
            .unwrap()
            .ends_with("did not confirm that it never will. Refund again"),
        "{}",
        listed[0]
    );
    assert_eq!(again.0, StatusCode::OK, "{}", again.1);
    assert_eq!(again.1["remittanceStatus"], "REFUNDED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 10000);
    assert_eq!(stuck.refunds_asked(), 1);
    let credit = stuck.arrival("increase");
    assert_eq!(
        stuck.outcomes().await,
        [
            outcome("DEBITED", "STARTED", &credit),
            outcome("DEBITED", "VOID_NOT_CONFIRMED", &credit),
            outcome("DEBITED", "STARTED", &credit),
            outcome("DEBITED", "ACCEPTED", &credit),
        ]
    );
}

#[tokio::test]
async fn a_remittance_tried_again_by_hand_finishes_once_the_call_it_waited_for_answers() {
    let stuck = Stuck::after_the_debit().await;

    let still = stuck.act("retry", "money-service was down").await;
    stuck
        .remittance
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&stuck.receiver));
    let done = stuck.act("retry", "money-service is back").await;

    assert_eq!(still.0, StatusCode::OK, "{}", still.1);
    assert_eq!(still.1["remittanceStatus"], "DEBITED");
    assert_eq!(done.1["remittanceStatus"], "COMPLETED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 7500);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.receiver), 2500);
    assert_eq!(stuck.reviews().await.len(), 0);
    assert_eq!(
        stuck.actions().await,
        [
            action("RETRY", "DEBITED", "money-service was down"),
            action("RETRY", "DEBITED", "money-service is back"),
        ]
    );
}

#[tokio::test]
async fn a_remittance_whose_debit_is_not_confirmed_is_not_refunded_by_hand() {
    let stuck = Stuck::before_the_debit().await;

    let (status, body) = stuck.act("refund", "Give it back").await;

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "DEBIT_NOT_CONFIRMED");
    assert_eq!(stuck.status().await, "REQUESTED");
    assert_eq!(stuck.actions().await, []);
    assert_eq!(stuck.reviews().await.len(), 1);
}

#[tokio::test]
async fn an_action_without_a_reason_or_without_a_named_staff_member_is_refused_and_changes_nothing()
{
    let stuck = Stuck::after_the_debit().await;

    let refused = [
        stuck
            .act_on(
                &stuck.id,
                "refund",
                Some(STAFF),
                json!({"reasonCode": "OTHER"}),
            )
            .await,
        stuck.act("refund", "   ").await,
        stuck.act("retry", "").await,
        stuck
            .act_on(
                &stuck.id,
                "refund",
                None,
                json!({"reasonCode": "OTHER", "reason": "Give it back"}),
            )
            .await,
        stuck
            .act_on(
                &stuck.id,
                "refund",
                Some(STAFF),
                json!({"reason": "Give it back"}),
            )
            .await,
        stuck
            .act_on(
                &stuck.id,
                "refund",
                Some(STAFF),
                json!({"reasonCode": "BECAUSE", "reason": "Give it back"}),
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
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
        ]
    );
    assert_eq!(stuck.status().await, "DEBITED");
    assert_eq!(stuck.actions().await, []);
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 7500);
}

#[tokio::test]
async fn a_refund_by_hand_whose_audit_row_cannot_be_written_changes_nothing() {
    let stuck = Stuck::after_the_debit().await;
    sqlx::query(
        "ALTER TABLE review_action ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER')",
    )
    .execute(stuck.remittance.database.pool())
    .await
    .unwrap();

    let (status, _) = stuck.act("refund", "Give it back").await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(stuck.status().await, "DEBITED");
    assert_eq!(stuck.remittance.jaypay.balance(&stuck.sender), 7500);
    assert_eq!(stuck.actions().await, []);
    assert_eq!(stuck.reviews().await.len(), 1);
    assert_eq!(
        stuck
            .remittance
            .jaypay
            .with(|ledger| ledger.void_calls.len()),
        0
    );
}

#[tokio::test]
async fn an_action_on_a_remittance_that_is_not_in_review_is_refused() {
    let stuck = Stuck::after_the_debit().await;

    let unknown = stuck
        .act_on(
            "00000000-0000-0000-0000-000000000000",
            "refund",
            Some(STAFF),
            json!({"reasonCode": "OTHER", "reason": "A guess", "reference": "CASE-1"}),
        )
        .await;
    let not_an_id = stuck
        .act_on(
            "nothing",
            "retry",
            Some(STAFF),
            json!({"reasonCode": "OTHER", "reason": "A guess"}),
        )
        .await;

    assert_eq!(unknown.0, StatusCode::CONFLICT);
    assert_eq!(unknown.1["error"], "NOT_IN_REVIEW");
    assert_eq!(not_an_id.0, StatusCode::CONFLICT);
    assert_eq!(stuck.actions().await, []);
}

#[tokio::test]
async fn an_audit_row_is_neither_changed_nor_deleted_and_an_action_without_a_reference_stores_none()
{
    let stuck = Stuck::after_the_debit().await;
    stuck
        .act_on(
            &stuck.id,
            "retry",
            Some(STAFF),
            json!({"reasonCode": "OTHER", "reason": "Looked at it"}),
        )
        .await;
    let pool = stuck.remittance.database.pool();

    let changed = sqlx::query("UPDATE review_action SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM review_action").execute(pool).await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    let kept: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT staff, reason_code, reference FROM review_action")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(kept, [(STAFF.to_owned(), "OTHER".to_owned(), None)]);
}

fn remittance_ids(listed: &Value) -> Vec<String> {
    listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|review| review["remittanceId"].as_str().unwrap().to_owned())
        .collect()
}

async fn listed(remittance: &Remittance, query: &str) -> (StatusCode, Value) {
    remittance
        .send(
            remittance
                .client()
                .get(format!("{}/remittance/reviews{query}", remittance.service)),
        )
        .await
}

#[tokio::test]
async fn the_remittances_to_review_page_oldest_first_after_a_mark_also_without_a_page_asked() {
    let remittance = Remittance::start().await;
    let mut given_up = Vec::new();
    for _ in 0..3 {
        let sender = remittance.jaypay.member_with_balance(10000);
        let receiver = remittance.jaypay.member_with_balance(0);
        remittance
            .jaypay
            .with(|ledger| ledger.money_silent.insert(sender.clone()));
        let request_id = request_id();
        let (status, _) = remittance
            .post(&to_member(&request_id, &sender, &receiver, "2500"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        given_up.push(remittance.stored_remittance_id(&request_id).await);
    }
    for _ in 0..3 {
        remittance.sweep().await;
    }

    let (status, every) = listed(&remittance, "").await;
    assert_eq!(status, StatusCode::OK, "{every}");
    assert_eq!(remittance_ids(&every), given_up, "{every}");
    assert_eq!(every["nextAfter"], Value::Null, "{every}");
    assert_eq!(every["total"], 3, "{every}");

    let (status, first) = listed(&remittance, "?size=2").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(remittance_ids(&first), given_up[..2], "{first}");
    assert_eq!(first["total"], 3, "{first}");
    let mark = first["nextAfter"]
        .as_str()
        .expect("a mark after a full page");
    let (_, rest) = listed(&remittance, &format!("?size=2&after={mark}")).await;
    assert_eq!(remittance_ids(&rest), given_up[2..], "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");
    assert_eq!(rest["total"], 3, "{rest}");

    for wrong in ["size=0", "size=201", "after=x", "after=1.42", "before=5"] {
        let (status, body) = listed(&remittance, &format!("?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{wrong}: {body}");
    }
}
