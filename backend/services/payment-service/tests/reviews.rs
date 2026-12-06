mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id};

const STAFF: &str = "operator-kim";

struct Stuck {
    service: Payment,
    payer: String,
    request_id: String,
    id: i64,
}

impl Stuck {
    async fn before_the_debit() -> Self {
        let service = Payment::start().await;
        let payer = service.jaypay.member_with_balance(10000);
        let merchant = service.jaypay.merchant();
        let request_id = request_id();
        service
            .jaypay
            .with(|ledger| ledger.money_silent.insert(payer.clone()));
        let (status, _) = service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        for _ in 0..3 {
            service.sweep().await;
        }
        let id = sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
            .bind(&request_id)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
        Self {
            service,
            payer,
            request_id,
            id,
        }
    }

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self.service.get("/payment/reviews").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_array().unwrap().clone()
    }

    async fn retry_of(&self, id: &str, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut request = self
            .service
            .client()
            .post(format!(
                "{}/payment/reviews/{id}/retry",
                self.service.service
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        self.service.send(request).await
    }

    async fn retry(&self, body: Value) -> (StatusCode, Value) {
        self.retry_of(&self.id.to_string(), Some(STAFF), body).await
    }

    async fn actions(&self) -> Vec<(String, String, Option<String>, String)> {
        sqlx::query_as(
            "SELECT action || ' ' || status_before || ' ' || reason_code, reason, reference, staff \
             FROM review_action WHERE payment_id = $1 ORDER BY action_id",
        )
        .bind(self.id)
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }
}

fn retried(
    code: &str,
    reason: &str,
    reference: Option<&str>,
) -> (String, String, Option<String>, String) {
    (
        format!("RETRY REQUESTED {code}"),
        reason.to_owned(),
        reference.map(str::to_owned),
        STAFF.to_owned(),
    )
}

#[tokio::test]
async fn a_payment_the_sweep_gave_up_is_listed_with_what_it_waits_for() {
    let stuck = Stuck::before_the_debit().await;

    let reviews = stuck.reviews().await;

    assert_eq!(reviews.len(), 1);
    let review = &reviews[0];
    assert_eq!(review["paymentId"], stuck.id);
    assert_eq!(review["requestId"], stuck.request_id.as_str());
    assert_eq!(review["requestMembershipId"], stuck.payer.as_str());
    assert_eq!(review["amount"], 3000);
    assert_eq!(review["state"], "REQUESTED");
    assert_eq!(review["attempts"], 3);
    assert_eq!(
        review["lastError"],
        "The debit of the payer is not confirmed"
    );
    assert!(review["requestedAt"].is_string());
    assert!(review["ageSeconds"].as_i64().unwrap() >= 0);
}

#[tokio::test]
async fn a_payment_the_sweep_still_tries_or_that_finished_is_not_listed() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.jaypay.merchant();
    service
        .pay(&payment(&request_id(), &payer, &merchant, "3000"))
        .await;
    let silent = service.jaypay.member_with_balance(10000);
    service
        .jaypay
        .with(|ledger| ledger.money_silent.insert(silent.clone()));
    service
        .post(&payment(&request_id(), &silent, &merchant, "100"))
        .await;
    service.sweep().await;

    let (status, body) = service.get("/payment/reviews").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn a_payment_tried_again_by_hand_is_paid_once_money_service_answers_and_keeps_who_tried_and_why()
 {
    let stuck = Stuck::before_the_debit().await;

    let still = stuck
        .retry(json!({"reasonCode": "SYSTEM_FAULT", "reason": " money-service was down ", "reference": " CASE-1 "}))
        .await;
    stuck
        .service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&stuck.payer));
    let done = stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "money-service is back"}))
        .await;
    let again = stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "Once more"}))
        .await;

    assert_eq!(still.0, StatusCode::OK, "{}", still.1);
    assert_eq!(still.1["paymentStatus"], "REQUESTED");
    assert_eq!(done.1["paymentStatus"], "PAID");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 7000);
    assert_eq!(stuck.reviews().await.len(), 0);
    assert_eq!(
        stuck.actions().await,
        [
            retried("SYSTEM_FAULT", "money-service was down", Some("CASE-1")),
            retried("OTHER", "money-service is back", None),
        ]
    );
}

#[tokio::test]
async fn a_retry_without_a_reason_a_known_reason_code_or_a_named_staff_member_is_refused_and_changes_nothing()
 {
    let stuck = Stuck::before_the_debit().await;
    let calls_before = stuck.service.jaypay.money_calls().len();

    let refused = [
        stuck.retry(json!({"reasonCode": "OTHER"})).await,
        stuck
            .retry(json!({"reasonCode": "OTHER", "reason": "   "}))
            .await,
        stuck.retry(json!({"reason": "Looked at it"})).await,
        stuck
            .retry(json!({"reasonCode": "BECAUSE", "reason": "Looked at it"}))
            .await,
        stuck
            .retry_of(
                &stuck.id.to_string(),
                None,
                json!({"reasonCode": "OTHER", "reason": "Looked at it"}),
            )
            .await,
        stuck
            .retry_of(
                "0",
                Some(STAFF),
                json!({"reasonCode": "OTHER", "reason": "A guess"}),
            )
            .await,
        stuck
            .retry_of(
                "nothing",
                Some(STAFF),
                json!({"reasonCode": "OTHER", "reason": "A guess"}),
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
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (403, "STAFF_NOT_NAMED"),
            (409, "NOT_IN_REVIEW"),
            (409, "NOT_IN_REVIEW"),
        ]
    );
    assert_eq!(stuck.actions().await, []);
    assert_eq!(stuck.service.jaypay.money_calls().len(), calls_before);
}

#[tokio::test]
async fn a_retry_whose_audit_row_cannot_be_written_sends_nothing() {
    let stuck = Stuck::before_the_debit().await;
    stuck
        .service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&stuck.payer));
    sqlx::query(
        "ALTER TABLE review_action ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER')",
    )
    .execute(stuck.service.database.pool())
    .await
    .unwrap();

    let (status, _) = stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "Looked at it"}))
        .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
    assert_eq!(stuck.reviews().await.len(), 1);
    assert_eq!(stuck.actions().await, []);
}

#[tokio::test]
async fn an_audit_row_is_neither_changed_nor_deleted() {
    let stuck = Stuck::before_the_debit().await;
    stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "Looked at it"}))
        .await;
    let pool = stuck.service.database.pool();

    let changed = sqlx::query("UPDATE review_action SET staff = 'somebody-else'")
        .execute(pool)
        .await;
    let deleted = sqlx::query("DELETE FROM review_action").execute(pool).await;

    assert!(changed.is_err());
    assert!(deleted.is_err());
    assert_eq!(
        stuck.actions().await,
        [retried("OTHER", "Looked at it", None)]
    );
}
