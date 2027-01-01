mod support;

use payment_service::{
    Policy,
    application::{PaymentUseCases, SweepPolicy},
    domain::{PaymentStatus, Reason, ReasonCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id, test_policy};
use time::OffsetDateTime;

const STAFF: &str = "operator-kim";

fn looked_at() -> Reason {
    Reason {
        code: ReasonCode::SystemFault,
        note: "Looked at it".to_owned(),
        reference: None,
        staff: STAFF.to_owned(),
    }
}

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
        let merchant = service.merchant().await;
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

    async fn after_a_debit_whose_answer_was_lost(balance: i64) -> Self {
        let service = Payment::start().await;
        let payer = service.jaypay.member_with_balance(balance);
        let merchant = service.merchant().await;
        let request_id = request_id();
        service
            .jaypay
            .with(|ledger| ledger.lose_next_debit_answer.insert(payer.clone()));
        let (status, _) = service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        service
            .jaypay
            .with(|ledger| ledger.money_silent.insert(payer.clone()));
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

    fn money_service_answers_again(&self) {
        self.service
            .jaypay
            .with(|ledger| ledger.money_silent.remove(&self.payer));
    }

    fn debit(&self) -> String {
        format!("payment-{}-decrease", self.id)
    }

    fn voids_asked(&self) -> usize {
        self.service.jaypay.with(|ledger| ledger.void_calls.len())
    }

    async fn close_of(&self, id: &str, staff: Option<&str>, body: Value) -> (StatusCode, Value) {
        let mut request = self
            .service
            .client()
            .post(format!(
                "{}/payment/reviews/{id}/close",
                self.service.service
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        self.service.send(request).await
    }

    async fn close(&self) -> (StatusCode, Value) {
        self.close_of(
            &self.id.to_string(),
            Some(STAFF),
            json!({"reasonCode": "SYSTEM_FAULT", "reason": " money-service lost the debit ", "reference": " CASE-9 "}),
        )
        .await
    }

    async fn closings(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT action || ' ' || status_before || ' ' || coalesce(outcome, '-'), \
                    reason_code || ' ' || reason || ' ' || coalesce(reference, '-') || ' ' || staff, \
                    coalesce(voided_request_id, '-') \
             FROM review_action WHERE payment_id = $1 ORDER BY action_id",
        )
        .bind(self.id)
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    fn closing(&self, outcome: &str, voided: bool) -> (String, String, String) {
        (
            format!("CLOSE REQUESTED {outcome}"),
            format!("SYSTEM_FAULT money-service lost the debit CASE-9 {STAFF}"),
            if voided { self.debit() } else { "-".to_owned() },
        )
    }

    async fn reviews(&self) -> Vec<Value> {
        let (status, body) = self.service.get("/payment/reviews").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["reviews"].as_array().unwrap().clone()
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
    let merchant = service.merchant().await;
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
    assert_eq!(
        body,
        json!({ "reviews": [], "nextAfter": null, "total": 0 })
    );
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

#[tokio::test]
async fn closing_a_payment_voids_its_debit_first_and_ends_it_failed_with_who_closed_it_and_why() {
    let stuck = Stuck::before_the_debit().await;
    stuck.money_service_answers_again();

    let closed = stuck.close().await;
    let again = stuck.close().await;
    let late = stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "Once more"}))
        .await;
    let repeated = stuck
        .service
        .post(&payment(
            &stuck.request_id,
            &stuck.payer,
            closed.1["franchiseId"].as_str().unwrap_or_default(),
            "3000",
        ))
        .await;

    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentId"], stuck.id);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(closed.1["debit"], "VOIDED");
    assert_eq!(again.0, StatusCode::CONFLICT);
    assert_eq!(again.1["error"], "NOT_IN_REVIEW");
    assert_eq!(late.1["error"], "NOT_IN_REVIEW");
    assert_eq!(repeated.0, StatusCode::OK, "{}", repeated.1);
    assert_eq!(repeated.1["paymentStatus"], "FAILED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
    assert_eq!(stuck.voids_asked(), 1);
    assert_eq!(stuck.reviews().await.len(), 0);
    assert_eq!(
        stuck.closings().await,
        [
            stuck.closing("STARTED", false),
            stuck.closing("DEBIT_VOIDED", true),
        ]
    );
}

#[tokio::test]
async fn closing_a_payment_whose_debit_was_applied_finishes_it_as_paid() {
    let stuck = Stuck::after_a_debit_whose_answer_was_lost(10000).await;
    stuck.money_service_answers_again();

    let closed = stuck.close().await;

    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "PAID");
    assert_eq!(closed.1["debit"], "APPLIED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 7000);
    assert_eq!(stuck.reviews().await.len(), 0);
    assert_eq!(stuck.service.payable_ids().await, [stuck.id]);
    assert_eq!(
        stuck.closings().await,
        [
            stuck.closing("STARTED", false),
            stuck.closing("DEBIT_APPLIED", false),
        ]
    );
}

#[tokio::test]
async fn closing_a_payment_whose_debit_failed_ends_it_failed_without_a_void() {
    let stuck = Stuck::after_a_debit_whose_answer_was_lost(100).await;
    stuck.money_service_answers_again();

    let closed = stuck.close().await;

    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(closed.1["debit"], "FAILED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 100);
    assert_eq!(
        stuck.closings().await,
        [
            stuck.closing("STARTED", false),
            stuck.closing("DEBIT_FAILED", false),
        ]
    );
}

#[tokio::test]
async fn closing_is_refused_while_money_service_does_not_say_what_became_of_the_debit_and_the_payment_stays()
 {
    let silent = Stuck::before_the_debit().await;
    let running = Stuck::before_the_debit().await;
    running.money_service_answers_again();
    running
        .service
        .jaypay
        .with(|ledger| ledger.debits_still_running.insert(running.debit()));

    for stuck in [silent, running] {
        let refused = stuck.close().await;

        assert_eq!(refused.0, StatusCode::SERVICE_UNAVAILABLE, "{}", refused.1);
        assert_eq!(refused.1["error"], "VOID_NOT_CONFIRMED");
        assert_eq!(stuck.service.status_of(stuck.id).await, "REQUESTED");
        assert_eq!(stuck.reviews().await.len(), 1);
        assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
        assert_eq!(
            stuck.closings().await,
            [
                stuck.closing("STARTED", false),
                stuck.closing("VOID_NOT_CONFIRMED", false),
            ]
        );
    }
}

#[tokio::test]
async fn a_repeated_request_does_not_pay_a_payment_whose_close_did_not_finish_and_the_list_says_so()
{
    let stuck = Stuck::before_the_debit().await;
    let refused = stuck.close().await;
    stuck.money_service_answers_again();
    let merchant = stuck.reviews().await[0]["franchiseId"]
        .as_str()
        .unwrap()
        .to_owned();

    let repeated = stuck
        .service
        .post(&payment(&stuck.request_id, &stuck.payer, &merchant, "3000"))
        .await;
    let listed = stuck.reviews().await;
    let (status, paged) = stuck.service.get("/payment/reviews?size=50").await;
    let closed = stuck.close().await;

    assert_eq!(refused.1["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(repeated.0, StatusCode::CONFLICT, "{}", repeated.1);
    assert_eq!(repeated.1["error"], "PAYMENT_BEING_CLOSED");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0]["lastError"],
        "A staff member started to close the payment and the close did not finish"
    );
    assert_eq!(status, StatusCode::OK, "{paged}");
    assert_eq!(paged["reviews"][0]["lastError"], listed[0]["lastError"]);
    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(closed.1["debit"], "VOIDED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
}

#[tokio::test]
async fn a_retry_by_hand_after_a_close_that_did_not_finish_lets_a_repeated_request_answer_the_payment()
 {
    let stuck = Stuck::before_the_debit().await;
    let refused = stuck.close().await;
    let merchant = stuck.reviews().await[0]["franchiseId"]
        .as_str()
        .unwrap()
        .to_owned();

    let tried = stuck
        .retry(json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "The customer wants to pay"}))
        .await;
    let listed = stuck.reviews().await;
    stuck.money_service_answers_again();
    let repeated = stuck
        .service
        .post(&payment(&stuck.request_id, &stuck.payer, &merchant, "3000"))
        .await;

    assert_eq!(refused.1["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(tried.0, StatusCode::OK, "{}", tried.1);
    assert_eq!(tried.1["paymentStatus"], "REQUESTED");
    assert_eq!(
        listed[0]["lastError"],
        "The debit of the payer is not confirmed"
    );
    assert_eq!(repeated.0, StatusCode::OK, "{}", repeated.1);
    assert_eq!(repeated.1["paymentStatus"], "PAID");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 7000);
}

#[tokio::test]
async fn closing_without_a_reason_a_named_staff_member_or_a_payment_in_review_is_refused_and_asks_nothing()
 {
    let stuck = Stuck::before_the_debit().await;
    stuck.money_service_answers_again();
    let merchant = stuck.service.merchant().await;
    let paid = stuck
        .service
        .pay(&payment(&request_id(), &stuck.payer, &merchant, "100"))
        .await;
    let reason = json!({"reasonCode": "OTHER", "reason": "Looked at it"});

    let refused = [
        stuck
            .close_of(
                &stuck.id.to_string(),
                Some(STAFF),
                json!({"reasonCode": "OTHER"}),
            )
            .await,
        stuck
            .close_of(
                &stuck.id.to_string(),
                Some(STAFF),
                json!({"reasonCode": "BECAUSE", "reason": "Looked at it"}),
            )
            .await,
        stuck
            .close_of(&stuck.id.to_string(), None, reason.clone())
            .await,
        stuck
            .close_of(&support::id(&paid).to_string(), Some(STAFF), reason.clone())
            .await,
        stuck.close_of("nothing", Some(STAFF), reason).await,
    ];

    let answers: Vec<_> = refused
        .iter()
        .map(|(status, body)| (status.as_u16(), body["error"].as_str().unwrap_or_default()))
        .collect();
    assert_eq!(
        answers,
        [
            (400, "REVIEW_REASON_REQUIRED"),
            (400, "REVIEW_REASON_CODE_UNKNOWN"),
            (403, "STAFF_NOT_NAMED"),
            (409, "NOT_IN_REVIEW"),
            (409, "NOT_IN_REVIEW"),
        ]
    );
    assert_eq!(stuck.voids_asked(), 0);
    assert_eq!(stuck.closings().await, []);
    assert_eq!(stuck.service.status_of(stuck.id).await, "REQUESTED");
}

#[tokio::test]
async fn a_close_whose_audit_row_cannot_be_written_voids_nothing() {
    let stuck = Stuck::before_the_debit().await;
    stuck.money_service_answers_again();
    sqlx::query(
        "ALTER TABLE review_action ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER')",
    )
    .execute(stuck.service.database.pool())
    .await
    .unwrap();

    let (status, _) = stuck.close().await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(stuck.voids_asked(), 0);
    assert_eq!(stuck.reviews().await.len(), 1);
}

#[tokio::test]
async fn a_debit_that_was_voided_and_whose_payment_was_not_closed_ends_the_payment_failed_when_tried_again()
 {
    let stuck = Stuck::before_the_debit().await;
    stuck.money_service_answers_again();
    stuck.service.jaypay.with(|ledger| {
        ledger.money_results.insert(
            stuck.debit(),
            json!({"moneyChangingRequestId": stuck.debit(), "moneyChangingType": 2, "moneyChangingResultStatus": 4, "amount": 3000}).to_string(),
        )
    });

    let tried = stuck
        .retry(json!({"reasonCode": "OTHER", "reason": "Once more"}))
        .await;

    assert_eq!(tried.0, StatusCode::OK, "{}", tried.1);
    assert_eq!(tried.1["paymentStatus"], "FAILED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
    assert_eq!(stuck.reviews().await.len(), 0);
}

async fn given_up_payments(service: &Payment) -> Vec<i64> {
    let merchant = service.merchant().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let payer = service.jaypay.member_with_balance(10000);
        service
            .jaypay
            .with(|ledger| ledger.money_silent.insert(payer.clone()));
        let request_id = request_id();
        let (status, _) = service
            .post(&payment(&request_id, &payer, &merchant, "3000"))
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        ids.push(
            sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
                .bind(&request_id)
                .fetch_one(service.database.pool())
                .await
                .unwrap(),
        );
    }
    for _ in 0..3 {
        service.sweep().await;
    }
    ids
}

fn payment_ids(listed: &Value) -> Vec<i64> {
    listed["reviews"]
        .as_array()
        .unwrap()
        .iter()
        .map(|review| review["paymentId"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn the_payments_to_review_page_oldest_first_after_a_mark_also_without_a_page_asked() {
    let service = Payment::start().await;
    let given_up = given_up_payments(&service).await;

    let (status, every) = service.get("/payment/reviews").await;
    assert_eq!(status, StatusCode::OK, "{every}");
    assert_eq!(payment_ids(&every), given_up, "{every}");
    assert_eq!(every["nextAfter"], Value::Null, "{every}");
    assert_eq!(every["total"], 3, "{every}");

    let (status, first) = service.get("/payment/reviews?size=2").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(payment_ids(&first), given_up[..2], "{first}");
    assert_eq!(first["total"], 3, "{first}");
    let mark = first["nextAfter"]
        .as_str()
        .expect("a mark after a full page");
    let (_, rest) = service
        .get(&format!("/payment/reviews?size=2&after={mark}"))
        .await;
    assert_eq!(payment_ids(&rest), given_up[2..], "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null, "{rest}");
    assert_eq!(rest["total"], 3, "{rest}");

    for wrong in ["size=0", "size=201", "after=x", "after=1.0", "before=5"] {
        let (status, body) = service.get(&format!("/payment/reviews?{wrong}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{wrong}: {body}");
    }
}

#[tokio::test]
async fn the_history_and_the_merchant_list_say_how_far_the_confirmation_of_a_payment_got() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10000);
    let merchant = service.merchant().await;
    let request_id = request_id();
    service
        .jaypay
        .with(|ledger| ledger.money_silent.insert(payer.clone()));
    let (status, _) = service
        .post(&payment(&request_id, &payer, &merchant, "3000"))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let confirmation = async |service: &Payment| {
        let (status, history) = service.get(&format!("/payment/history/{payer}")).await;
        assert_eq!(status, StatusCode::OK, "{history}");
        let (status, received) = service
            .get(&format!("/merchants/{merchant}/payments"))
            .await;
        assert_eq!(status, StatusCode::OK, "{received}");
        let made = &history["payments"][0];
        let paid = &received["payments"][0];
        assert_eq!(
            (&made["confirmation"], &made["sweepAttempts"]),
            (&paid["confirmation"], &paid["sweepAttempts"]),
            "{history} {received}"
        );
        (made["confirmation"].clone(), made["sweepAttempts"].clone())
    };

    assert_eq!(
        confirmation(&service).await,
        (json!("CONFIRMING"), json!(0))
    );
    service.sweep().await;
    assert_eq!(confirmation(&service).await, (json!("RETRYING"), json!(1)));
    service.sweep().await;
    service.sweep().await;
    assert_eq!(confirmation(&service).await, (json!("IN_REVIEW"), json!(3)));

    service
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&payer));
    let (status, paid) = service
        .post(&payment(&request_id, &payer, &merchant, "3000"))
        .await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(paid["paymentStatus"], "PAID");
    assert_eq!(paid["confirmation"], Value::Null, "{paid}");
    assert_eq!(confirmation(&service).await, (Value::Null, json!(3)));
}

impl Stuck {
    async fn close_requested_at(&self) -> Option<OffsetDateTime> {
        sqlx::query_scalar("SELECT close_requested_at FROM payment WHERE payment_id = $1")
            .bind(self.id)
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn the_payment_keeps_when_a_close_was_asked_until_a_retry_or_the_end_of_the_close() {
    let stuck = Stuck::before_the_debit().await;
    assert_eq!(stuck.close_requested_at().await, None);

    let refused = stuck.close().await;
    let asked = stuck.close_requested_at().await;
    let refused_again = stuck.close().await;
    let kept = stuck.close_requested_at().await;

    assert_eq!(refused.1["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(refused_again.1["error"], "VOID_NOT_CONFIRMED");
    assert!(asked.is_some());
    assert_eq!(kept, asked);

    let tried = stuck
        .retry(json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "The customer wants to pay"}))
        .await;
    assert_eq!(tried.0, StatusCode::OK, "{}", tried.1);
    assert_eq!(stuck.close_requested_at().await, None);

    stuck.money_service_answers_again();
    let closed = stuck.close().await;
    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(stuck.close_requested_at().await, None);
}

#[tokio::test]
async fn closing_again_after_the_answer_of_a_committed_void_was_lost_ends_the_payment_failed_and_debits_nothing()
 {
    let stuck = Stuck::before_the_debit().await;
    stuck.money_service_answers_again();
    stuck
        .service
        .jaypay
        .with(|ledger| ledger.lose_next_void_answer.insert(stuck.payer.clone()));

    let lost = stuck.close().await;
    let still_listed = stuck.reviews().await.len();
    let closed = stuck.close().await;

    assert_eq!(lost.0, StatusCode::SERVICE_UNAVAILABLE, "{}", lost.1);
    assert_eq!(lost.1["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(still_listed, 1);
    assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
    assert_eq!(closed.1["paymentStatus"], "FAILED");
    assert_eq!(closed.1["debit"], "VOIDED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
    assert_eq!(stuck.voids_asked(), 2);
    assert_eq!(
        stuck.closings().await,
        [
            stuck.closing("STARTED", false),
            stuck.closing("VOID_NOT_CONFIRMED", false),
            stuck.closing("STARTED", false),
            stuck.closing("DEBIT_VOIDED", true),
        ]
    );
}

#[tokio::test]
async fn the_payment_row_alone_says_that_a_close_is_pending() {
    let stuck = Stuck::before_the_debit().await;
    let merchant = stuck.reviews().await[0]["franchiseId"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::query("UPDATE payment SET close_requested_at = now() WHERE payment_id = $1")
        .bind(stuck.id)
        .execute(stuck.service.database.pool())
        .await
        .unwrap();
    stuck.money_service_answers_again();

    let listed = stuck.reviews().await;
    let repeated = stuck
        .service
        .post(&payment(&stuck.request_id, &stuck.payer, &merchant, "3000"))
        .await;

    assert_eq!(
        listed[0]["lastError"],
        "A staff member started to close the payment and the close did not finish"
    );
    assert_eq!(repeated.0, StatusCode::CONFLICT, "{}", repeated.1);
    assert_eq!(repeated.1["error"], "PAYMENT_BEING_CLOSED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
}

#[tokio::test]
async fn a_sweep_that_would_try_more_often_leaves_a_payment_whose_close_is_pending_to_the_staff() {
    let stuck = Stuck::before_the_debit().await;
    stuck.close().await;
    stuck.money_service_answers_again();
    stuck.service.requests_grow_half_a_minute_older().await;
    stuck.service.requests_grow_half_a_minute_older().await;
    let policy = test_policy();
    let patient = stuck.service.instance(Policy {
        sweep: SweepPolicy {
            attempts: policy.sweep.attempts + 2,
            ..policy.sweep
        },
        ..policy
    });

    patient.sweep().await.unwrap();

    assert_eq!(stuck.service.status_of(stuck.id).await, "REQUESTED");
    assert_eq!(stuck.service.jaypay.balance(&stuck.payer), 10000);
    assert_eq!(patient.given_up().await, Ok(1));
    let (listed, total) = patient.review_page(None, 10).await.unwrap();
    assert_eq!((listed.len(), total), (1, 1));

    let closed = patient
        .close_review(stuck.id, looked_at())
        .await
        .unwrap_or_else(|refused| panic!("{refused:?}"));
    assert_eq!(closed.payment.status, PaymentStatus::Failed);
}
