mod support;

use payment_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::Payment;

const KIM: &str = "operator-kim";
const LEE: &str = "operator-lee";
const PARK: &str = "operator-park";
const CHOI: &str = "admin-choi";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const PAID: &str = "close-as-paid";
const NOT_PAID: &str = "close-as-not-paid";

struct Waiting {
    service: Payment,
    payment: i64,
    payout: i64,
}

impl Waiting {
    async fn of(amount: i64) -> Self {
        let service = Payment::start().await;
        let merchant = service.jaypay.merchant_with_account(ACCOUNT.0, ACCOUNT.1);
        let payment = service.paid(&merchant, amount).await;
        service.jaypay.with(|ledger| {
            ledger.silent_accounts.insert(ACCOUNT.1.to_owned());
        });
        service.settle().await;
        service.settle().await;
        sqlx::query(
            "UPDATE payout SET unanswered_since = unanswered_since - interval '2 hours' WHERE payout_id = \
             (SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1)",
        )
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
        service.settle().await;
        let payout = sqlx::query_scalar(
            "SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1",
        )
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        let waiting = Self {
            service,
            payment,
            payout,
        };
        assert_eq!(waiting.status().await, "NEEDS_REVIEW");
        waiting
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT payout_status FROM payout WHERE payout_id = $1")
            .bind(self.payout)
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }

    async fn close_as(&self, staff: &str, action: &str) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!(
                        "{}/settlement/payouts/{}/{action}",
                        self.service.service, self.payout
                    ))
                    .header("x-jaypay-staff", staff)
                    .json(&json!({
                        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                        "reason": "The bank confirmed it by phone",
                        "reference": "BANK-STATEMENT-279",
                    })),
            )
            .await
    }

    async fn decide(&self, staff: &str, approval: &Value, step: &str) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!(
                        "{}/settlement/approvals/{approval}/{step}",
                        self.service.service
                    ))
                    .header("x-jaypay-staff", staff)
                    .json(&json!({"reasonCode": "OTHER", "reason": "Checked the statement"})),
            )
            .await
    }

    async fn actions(&self) -> Vec<(String, String, Option<i64>)> {
        sqlx::query_as(
            "SELECT action, staff, approval_id FROM review_action WHERE payout_id = $1 ORDER BY action_id",
        )
        .bind(self.payout)
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn listed(&self, status: &str) -> Value {
        let (code, body) = self
            .service
            .get(&format!("/settlement/approvals?status={status}"))
            .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body["approvals"].clone()
    }
}

#[tokio::test]
async fn closing_a_payout_at_the_bounds_of_the_tiers_asks_for_the_approvals_its_amount_needs() {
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
            None => assert_eq!(waiting.status().await, "CLOSED_AS_PAID"),
            Some(needed) => {
                assert_eq!(body["needed"], needed, "{body}");
                assert_eq!(body["action"], "CLOSE_AS_PAID", "{body}");
                assert_eq!(body["amount"], amount, "{body}");
                assert_eq!(waiting.status().await, "NEEDS_REVIEW");
                assert_eq!(waiting.actions().await, []);
            }
        }
    }
}

#[tokio::test]
async fn closing_a_payout_without_evidence_is_refused_at_every_amount() {
    let waiting = Waiting::of(2_500).await;

    let (status, body) = waiting
        .service
        .send(
            waiting
                .service
                .client()
                .post(format!(
                    "{}/settlement/payouts/{}/{PAID}",
                    waiting.service.service, waiting.payout
                ))
                .header("x-jaypay-staff", KIM)
                .json(&json!({"reasonCode": "OTHER", "reason": "Trust me"})),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "REVIEW_REFERENCE_REQUIRED");
    assert_eq!(waiting.status().await, "NEEDS_REVIEW");
}

#[tokio::test]
async fn a_second_person_approves_the_close_of_a_payout_that_runs_once_as_the_requester() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = &asked["approvalId"];

    let (own, refused) = waiting.decide(KIM, approval, "approve").await;
    let (status, approved) = waiting.decide(LEE, approval, "approve").await;

    assert_eq!(own, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["status"], "CARRIED_OUT", "{approved}");
    assert_eq!(waiting.status().await, "CLOSED_AS_PAID");
    assert_eq!(waiting.service.status_of(waiting.payment).await, "SETTLED");
    assert_eq!(
        waiting.actions().await,
        [(
            "CLOSE_AS_PAID".to_owned(),
            KIM.to_owned(),
            approval.as_i64()
        )]
    );
}

#[tokio::test]
async fn above_the_admin_tier_a_lone_second_person_does_not_close_a_payout() {
    let waiting = Waiting::of(1_500_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = &asked["approvalId"];

    let (lee, _) = waiting.decide(LEE, approval, "approve").await;
    let (park, _) = waiting.decide(PARK, approval, "approve").await;
    let still = waiting.status().await;
    let (choi, body) = waiting.decide(CHOI, approval, "approve-as-admin").await;

    assert_eq!((lee, park), (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    assert_eq!(still, "NEEDS_REVIEW");
    assert_eq!(choi, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "CARRIED_OUT", "{body}");
    assert_eq!(waiting.status().await, "CLOSED_AS_PAID");
}

#[tokio::test]
async fn closing_a_payout_waits_for_a_second_person_when_the_book_of_actions_taken_alone_does_not_answer()
 {
    let waiting = Waiting::of(2_500).await;
    waiting
        .service
        .jaypay
        .with(|ledger| ledger.alone_book_down = true);

    let (status, body) = waiting.close_as(KIM, PAID).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["why"], "ALONE_BOOK_UNANSWERED", "{body}");
    assert_eq!(waiting.status().await, "NEEDS_REVIEW");
}

#[tokio::test]
async fn a_close_that_waits_is_overtaken_when_the_bank_answers_the_payout_first() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, NOT_PAID).await;
    let approval = asked["approvalId"].clone();
    waiting
        .service
        .jaypay
        .with(|ledger| ledger.silent_accounts.clear());
    waiting.service.settle().await;

    waiting.service.approvals.sweep().await.unwrap();

    assert_eq!(waiting.status().await, "PAID");
    let overtaken = waiting.listed("OVERTAKEN").await;
    assert_eq!(overtaken[0]["approvalId"], approval, "{overtaken}");
    let (late, _) = waiting.decide(LEE, &approval, "approve").await;
    assert_eq!(late, StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_approval_whose_process_dies_before_the_close_is_carried_out_by_the_sweep_once() {
    let waiting = Waiting::of(200_000).await;
    let (_, asked) = waiting.close_as(KIM, PAID).await;
    let approval = asked["approvalId"].clone();
    fail_parallel::cfg(
        waiting.service.payments.failpoints(),
        APPROVAL_BEFORE_CARRY_OUT,
        "panic",
    )
    .unwrap();

    let died = waiting
        .service
        .client()
        .post(format!(
            "{}/settlement/approvals/{approval}/approve",
            waiting.service.service
        ))
        .header("x-jaypay-staff", LEE)
        .json(&json!({"reasonCode": "OTHER", "reason": "Checked"}))
        .send()
        .await;
    fail_parallel::remove(
        waiting.service.payments.failpoints(),
        APPROVAL_BEFORE_CARRY_OUT,
    );
    waiting.service.approvals.sweep().await.unwrap();
    waiting.service.approvals.sweep().await.unwrap();

    assert!(died.is_err(), "{died:?}");
    assert_eq!(waiting.status().await, "CLOSED_AS_PAID");
    assert_eq!(waiting.actions().await.len(), 1);
    assert_eq!(
        waiting.listed("CARRIED_OUT").await[0]["approvalId"],
        approval
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_who_approve_the_close_of_a_payout_at_once_close_it_once() {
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
        assert_eq!(waiting.status().await, "CLOSED_AS_PAID");
        assert_eq!(waiting.actions().await.len(), 1);
    }
}
