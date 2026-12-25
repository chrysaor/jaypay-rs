mod support;

use remittance_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Remittance, request_id, to_bank, to_member};

const KIM: &str = "operator-kim";
const LEE: &str = "operator-lee";
const PARK: &str = "operator-park";
const CHOI: &str = "admin-choi";
const PAID: &str = "close-as-paid";
const NOT_PAID: &str = "close-as-not-paid";

struct Waiting {
    remittance: Remittance,
    sender: String,
    account: String,
    request_id: String,
    id: String,
}

impl Waiting {
    async fn of(amount: i64) -> Self {
        let remittance = Remittance::start().await;
        Self::beside(remittance, amount).await
    }

    async fn beside(remittance: Remittance, amount: i64) -> Self {
        let sender = remittance.jaypay.member_with_balance(5_000_000);
        let account = format!("1002-{}", request_id());
        remittance.jaypay.with(|ledger| {
            ledger
                .accounts_the_bank_is_silent_about
                .insert(account.clone())
        });
        let request_id = request_id();
        let (status, body) = remittance
            .post(&to_bank(
                &request_id,
                &sender,
                "jay-bank",
                &account,
                &amount.to_string(),
            ))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        let id = remittance.stored_remittance_id(&request_id).await;
        let waiting = Self {
            remittance,
            sender,
            account,
            request_id,
            id,
        };
        waiting.bank_answers("STILL_PROCESSING");
        waiting.remittance.sweep().await;
        sqlx::query(
            "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours' \
             WHERE request_id = $1",
        )
        .bind(&waiting.request_id)
        .execute(waiting.remittance.database.pool())
        .await
        .unwrap();
        waiting
    }

    fn bank_answers(&self, outcome: &str) {
        self.remittance
            .jaypay
            .answers_inquiries_about(&self.account, outcome);
    }

    async fn close_as(&self, staff: &str, action: &str) -> (StatusCode, Value) {
        self.remittance
            .send(
                self.remittance
                    .client()
                    .post(format!(
                        "{}/remittance/reviews/{}/{action}",
                        self.remittance.service, self.id
                    ))
                    .header("x-jaypay-staff", staff)
                    .json(&json!({
                        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                        "reason": "The bank statement says so",
                        "reference": "STATEMENT-7",
                    })),
            )
            .await
    }

    async fn decide(&self, staff: &str, approval: &Value, step: &str) -> (StatusCode, Value) {
        self.remittance
            .send(
                self.remittance
                    .client()
                    .post(format!(
                        "{}/remittance/approvals/{approval}/{step}",
                        self.remittance.service
                    ))
                    .header("x-jaypay-staff", staff)
                    .json(&json!({"reasonCode": "OTHER", "reason": "Checked the statement"})),
            )
            .await
    }

    async fn status(&self) -> String {
        self.remittance.stored_status(&self.request_id).await
    }

    async fn actions(&self) -> Vec<(String, String, String, Option<i64>)> {
        sqlx::query_as(
            "SELECT action, outcome, staff, approval_id FROM review_action \
             WHERE remittance_id = $1::uuid ORDER BY action_id",
        )
        .bind(&self.id)
        .fetch_all(self.remittance.database.pool())
        .await
        .unwrap()
    }

    async fn listed(&self, status: &str) -> Value {
        let (code, body) = self
            .remittance
            .send(self.remittance.client().get(format!(
                "{}/remittance/approvals?status={status}",
                self.remittance.service
            )))
            .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body["approvals"].clone()
    }

    fn debit_id(&self) -> String {
        format!("remittance-{}-decrease", self.id)
    }
}

#[tokio::test]
async fn the_approvals_page_newest_first_before_the_approval_a_page_ended_on() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, NOT_PAID).await;
    let first = asked["approvalId"].as_i64().unwrap();
    for copy in ["-2", "-3"] {
        sqlx::query(
            "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
             SELECT action, subject || $2, amount, needed, why, requested_by, reason_code, reason, reference, detail, status \
             FROM approval_request WHERE approval_id = $1",
        )
        .bind(first)
        .bind(copy)
        .execute(waiting.remittance.database.pool())
        .await
        .unwrap();
    }
    let page = |query: &'static str| {
        let remittance = &waiting.remittance;
        async move {
            remittance
                .send(remittance.client().get(format!(
                    "{}/remittance/approvals{query}",
                    remittance.service
                )))
                .await
        }
    };

    let (code, newest) = page("?size=2").await;
    assert_eq!(code, StatusCode::OK, "{newest}");
    let ids = |body: &Value| {
        body["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|approval| approval["approvalId"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&newest), vec![first + 2, first + 1], "{newest}");
    assert_eq!(newest["nextBefore"], first + 1, "{newest}");
    let (_, older) = waiting
        .remittance
        .send(waiting.remittance.client().get(format!(
            "{}/remittance/approvals?size=2&before={}",
            waiting.remittance.service,
            first + 1
        )))
        .await;
    assert_eq!(ids(&older), vec![first], "{older}");
    assert_eq!(older["nextBefore"], Value::Null, "{older}");
    sqlx::query(
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status) \
         SELECT action, subject || '-more-' || number, amount, needed, why, requested_by, reason_code, reason, reference, detail, status \
         FROM approval_request, generate_series(1, 48) AS number WHERE approval_id = $1",
    )
    .bind(first)
    .execute(waiting.remittance.database.pool())
    .await
    .unwrap();
    let (code, unasked) = page("").await;
    assert_eq!(code, StatusCode::OK, "{unasked}");
    assert_eq!(ids(&unasked).len(), 50);
    assert_eq!(unasked["nextBefore"], first + 1);
    for refused in [
        "?size=0",
        "?before=0",
        "?size=2&size=3",
        "?status=WAITING&before=x",
        "?after=1",
    ] {
        let (code, body) = page(refused).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{refused} {body}");
        assert_eq!(body["error"], "INVALID_PAGE", "{refused} {body}");
    }
}

#[tokio::test]
async fn closing_a_transfer_at_the_bounds_of_the_tiers_asks_for_the_approvals_its_amount_needs() {
    for (amount, wanted, needed) in [
        (100_000, StatusCode::OK, None),
        (100_001, StatusCode::ACCEPTED, Some("SECOND_PERSON")),
        (1_000_000, StatusCode::ACCEPTED, Some("SECOND_PERSON")),
        (
            1_000_001,
            StatusCode::ACCEPTED,
            Some("SECOND_PERSON_AND_ADMIN"),
        ),
    ] {
        let waiting = Waiting::of(amount).await;

        let (status, body) = waiting.close_as(KIM, PAID).await;

        assert_eq!(status, wanted, "{amount} {body}");
        match needed {
            None => assert_eq!(waiting.status().await, "COMPLETED"),
            Some(needed) => {
                assert_eq!(body["needed"], needed, "{body}");
                assert_eq!(body["action"], "CLOSE_AS_PAID", "{body}");
                assert_eq!(body["status"], "WAITING", "{body}");
                assert_eq!(waiting.status().await, "TRANSFERRING");
                assert_eq!(waiting.actions().await, []);
            }
        }
    }
}

#[tokio::test]
async fn a_second_person_approves_a_closing_that_runs_once_as_the_requester_with_the_approval_linked()
 {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = &asked["approvalId"];

    let (own, refused) = waiting.decide(KIM, approval, "approve").await;
    let (status, approved) = waiting.decide(LEE, approval, "approve").await;
    let (again, _) = waiting.decide(PARK, approval, "approve").await;

    assert_eq!(own, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "APPROVAL_OF_OWN_REQUEST");
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["status"], "CARRIED_OUT", "{approved}");
    assert_eq!(approved["outcome"], "ACCEPTED", "{approved}");
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(waiting.status().await, "COMPLETED");
    let id = approval.as_i64();
    assert_eq!(
        waiting.actions().await,
        [
            (
                "CLOSE_AS_PAID".to_owned(),
                "STARTED".to_owned(),
                KIM.to_owned(),
                id
            ),
            (
                "CLOSE_AS_PAID".to_owned(),
                "ACCEPTED".to_owned(),
                KIM.to_owned(),
                id
            ),
        ]
    );
}

#[tokio::test]
async fn above_the_admin_tier_a_closing_waits_for_a_second_person_and_an_admin_who_are_two_people()
{
    let waiting = Waiting::of(1_500_000).await;
    let (_, asked) = waiting.close_as(KIM, NOT_PAID).await;
    let approval = &asked["approvalId"];

    let (first, _) = waiting.decide(LEE, approval, "approve").await;
    let (same, _) = waiting.decide(LEE, approval, "approve-as-admin").await;
    let still = waiting.status().await;
    let (admin, body) = waiting.decide(CHOI, approval, "approve-as-admin").await;

    assert_eq!(first, StatusCode::ACCEPTED);
    assert_eq!(same, StatusCode::CONFLICT);
    assert_eq!(still, "TRANSFERRING");
    assert_eq!(admin, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "CARRIED_OUT", "{body}");
    assert_eq!(waiting.status().await, "REFUNDED");
}

#[tokio::test]
async fn a_closing_waits_for_a_second_person_when_the_book_of_actions_taken_alone_does_not_answer()
{
    let waiting = Waiting::of(2_500).await;
    waiting
        .remittance
        .jaypay
        .with(|ledger| ledger.alone_book_down = true);

    let (status, body) = waiting.close_as(KIM, PAID).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        (&body["needed"], &body["why"]),
        (&json!("SECOND_PERSON"), &json!("ALONE_BOOK_UNANSWERED"))
    );
    assert_eq!(waiting.status().await, "TRANSFERRING");
}

#[tokio::test]
async fn a_closing_that_waits_is_overtaken_when_the_bank_answers_before_anyone_approves() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, NOT_PAID).await;
    let approval = asked["approvalId"].clone();
    waiting.bank_answers("APPLIED");
    waiting.remittance.sweep().await;

    waiting.remittance.approvals.sweep().await.unwrap();

    let overtaken = waiting.listed("OVERTAKEN").await;
    assert_eq!(overtaken[0]["approvalId"], approval, "{overtaken}");
    assert_eq!(
        overtaken[0]["outcome"], "SUBJECT_LEFT_REVIEW",
        "{overtaken}"
    );
    assert_eq!(waiting.status().await, "COMPLETED");
    let (late, _) = waiting.decide(LEE, &approval, "approve").await;
    assert_eq!(late, StatusCode::CONFLICT);
    assert_eq!(
        waiting.remittance.jaypay.balance(&waiting.sender),
        4_800_000
    );
}

#[tokio::test]
async fn an_approval_whose_process_dies_before_the_closing_is_carried_out_by_the_sweep_once() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = asked["approvalId"].clone();
    fail_parallel::cfg(
        waiting.remittance.failpoints.clone(),
        APPROVAL_BEFORE_CARRY_OUT,
        "panic",
    )
    .unwrap();

    let died = waiting
        .remittance
        .client()
        .post(format!(
            "{}/remittance/approvals/{approval}/approve",
            waiting.remittance.service
        ))
        .header("x-jaypay-staff", LEE)
        .json(&json!({"reasonCode": "OTHER", "reason": "Checked"}))
        .send()
        .await;
    fail_parallel::remove(
        waiting.remittance.failpoints.clone(),
        APPROVAL_BEFORE_CARRY_OUT,
    );
    let approved = waiting.listed("APPROVED").await;
    waiting.remittance.approvals.sweep().await.unwrap();
    waiting.remittance.approvals.sweep().await.unwrap();

    assert!(died.is_err(), "{died:?}");
    assert_eq!(approved[0]["approvalId"], approval, "{approved}");
    assert_eq!(waiting.status().await, "COMPLETED");
    assert_eq!(waiting.actions().await.len(), 2);
    let carried = waiting.listed("CARRIED_OUT").await;
    assert_eq!(carried[0]["approvalId"], approval, "{carried}");
    assert_eq!(
        waiting.remittance.jaypay.confirmed_transfers(),
        [waiting.debit_id()]
    );
}

#[tokio::test]
async fn a_transfer_closed_without_the_bank_is_refunded_ahead_of_the_bank_and_the_claim_is_answered_once_the_bank_answers()
 {
    for (answer, paid) in [("NEVER_RECEIVED", false), ("APPLIED", true)] {
        let waiting = Waiting::of(2_500).await;
        waiting
            .remittance
            .jaypay
            .with(|ledger| ledger.cancels_unanswered = true);
        let (status, body) = waiting.close_as(KIM, NOT_PAID).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["outcome"], "CLOSED_WITHOUT_THE_BANK", "{body}");
        let refunds = waiting
            .remittance
            .jaypay
            .with(|ledger| ledger.refunds_ahead_of_bank.clone());
        assert_eq!(refunds, [format!("remittance-{}-refund", waiting.id)]);
        waiting
            .remittance
            .jaypay
            .with(|ledger| ledger.bank_claims_down = true);
        waiting.bank_answers(answer);
        waiting.remittance.remittances.sweep().await.unwrap();
        assert_eq!(
            waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.bank_claim_answers.clone()),
            []
        );

        waiting
            .remittance
            .jaypay
            .with(|ledger| ledger.bank_claims_down = false);
        waiting.remittance.remittances.sweep().await.unwrap();
        waiting.remittance.remittances.sweep().await.unwrap();

        assert_eq!(
            waiting
                .remittance
                .jaypay
                .with(|ledger| ledger.bank_claim_answers.clone()),
            [(waiting.debit_id(), paid)],
            "{answer}"
        );
    }
}

#[tokio::test]
async fn an_operator_who_closed_more_than_the_daily_limit_alone_waits_for_a_second_person_at_any_amount()
 {
    let waiting = Waiting::of(2_500).await;
    waiting.remittance.jaypay.with(|ledger| {
        ledger.alone_actions.push((
            KIM.to_owned(),
            "payment-service:CLOSE_AS_PAID:payout:1".to_owned(),
            1_000_001,
        ))
    });

    let (status, body) = waiting.close_as(KIM, PAID).await;
    let (other, alone) = waiting.close_as(LEE, PAID).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        (&body["needed"], &body["why"]),
        (&json!("SECOND_PERSON"), &json!("ALONE_LIMIT_REACHED"))
    );
    assert_eq!(other, StatusCode::CONFLICT, "{alone}");
    assert_eq!(alone["error"], "APPROVAL_ALREADY_OPEN");
    assert_eq!(waiting.status().await, "TRANSFERRING");
}

#[tokio::test]
async fn a_decision_that_waits_too_long_for_the_approval_is_told_to_try_again_and_is_taken_later() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = asked["approvalId"].clone();
    let mut held = waiting.remittance.database.begin().await.unwrap();
    sqlx::query("LOCK TABLE approval_request IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();

    let (status, answer) = waiting
        .remittance
        .send_once(
            waiting
                .remittance
                .client()
                .post(format!(
                    "{}/remittance/approvals/{approval}/approve",
                    waiting.remittance.service
                ))
                .header("x-jaypay-staff", LEE)
                .json(&json!({"reasonCode": "OTHER", "reason": "Checked the statement"})),
        )
        .await;
    drop(held);
    let (later, _) = waiting.decide(LEE, &approval, "approve").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], "RECORD_BUSY");
    assert_eq!(later, StatusCode::OK);
    assert_eq!(waiting.status().await, "COMPLETED");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_who_approve_a_closing_at_once_carry_it_out_once() {
    for _ in 0..5 {
        let waiting = Waiting::of(200_000).await;
        let (_, asked) = waiting.close_as(KIM, PAID).await;
        let approval = asked["approvalId"].clone();

        let (lee, park) = tokio::join!(
            waiting.decide(LEE, &approval, "approve"),
            waiting.decide(PARK, &approval, "approve")
        );

        let mut codes = [lee.0, park.0];
        codes.sort();
        assert_eq!(
            codes,
            [StatusCode::OK, StatusCode::CONFLICT],
            "{lee:?} {park:?}"
        );
        assert_eq!(waiting.status().await, "COMPLETED");
        assert_eq!(waiting.actions().await.len(), 2);
        assert_eq!(
            waiting.remittance.jaypay.confirmed_transfers(),
            [waiting.debit_id()]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_and_the_answer_of_the_bank_at_once_end_the_transfer_once_and_the_request_says_which_came_first()
 {
    for _ in 0..5 {
        let waiting = Waiting::of(200_000).await;
        let (_, asked) = waiting.close_as(KIM, NOT_PAID).await;
        let approval = asked["approvalId"].clone();
        waiting.bank_answers("APPLIED");

        let (approved, swept) = tokio::join!(
            waiting.decide(LEE, &approval, "approve"),
            waiting.remittance.remittances.sweep()
        );
        swept.unwrap();
        waiting.remittance.approvals.sweep().await.unwrap();

        assert_eq!(approved.0, StatusCode::OK, "{}", approved.1);
        assert_eq!(waiting.status().await, "COMPLETED");
        assert_eq!(
            waiting.remittance.jaypay.balance(&waiting.sender),
            4_800_000
        );
        let ended = waiting.listed("CARRIED_OUT").await;
        let overtaken = waiting.listed("OVERTAKEN").await;
        let outcome = ended
            .as_array()
            .unwrap()
            .iter()
            .chain(overtaken.as_array().unwrap())
            .map(|request| request["outcome"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(
            outcome == ["BANK_SAID_PAID"] || outcome == ["NOT_IN_REVIEW"],
            "{outcome:?}"
        );
    }
}

#[tokio::test]
async fn a_refund_by_hand_above_the_first_tier_waits_for_a_second_person_and_refunds_the_sender_once()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(500_000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.insert(receiver.clone()));
    let request_id = request_id();
    let (status, _) = remittance
        .post(&to_member(&request_id, &sender, &receiver, "200000"))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    for _ in 0..3 {
        remittance.sweep().await;
    }
    let id = remittance.stored_remittance_id(&request_id).await;
    let waiting = Waiting {
        remittance,
        sender,
        account: String::new(),
        request_id,
        id,
    };

    let (status, asked) = waiting.close_as(KIM, "refund").await;
    let still = waiting.status().await;
    let (approved, body) = waiting.decide(LEE, &asked["approvalId"], "approve").await;

    assert_eq!(status, StatusCode::ACCEPTED, "{asked}");
    assert_eq!(asked["action"], "REFUND", "{asked}");
    assert_eq!(still, "DEBITED");
    assert_eq!(approved, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "CARRIED_OUT", "{body}");
    assert_eq!(waiting.status().await, "REFUNDED");
    assert_eq!(waiting.remittance.jaypay.balance(&waiting.sender), 500_000);
}
