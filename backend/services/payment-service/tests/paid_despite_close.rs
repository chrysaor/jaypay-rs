mod support;

use std::sync::{Arc, Barrier};

use jaypay_common::metrics::Metrics;
use payment_service::{
    PAID_DESPITE_CLOSE, PAID_DESPITE_CLOSE_HELP,
    application::{PaymentUseCases, ReviewRefused},
    domain::{Reason, ReasonCode},
    failpoints::{PAYMENT_BEFORE_DEBIT, REVIEW_BEFORE_VOID},
    watch_paid_despite_close,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, payment, request_id, test_policy};
use uuid::Uuid;

const STAFF: &str = "operator-kim";
const PRICE: i64 = 3000;
const WAITING_FOR_A_LOCK: &str = "\
SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";

struct Desk {
    service: Payment,
    payer: String,
    merchant: String,
}

struct Stuck {
    id: i64,
    request_id: String,
}

impl Desk {
    async fn start() -> Self {
        let service = Payment::start().await;
        let payer = service.jaypay.member_with_balance(100_000);
        let merchant = service.merchant().await;
        Self {
            service,
            payer,
            merchant,
        }
    }

    fn money_service_is_silent(&self, silent: bool) {
        self.service.jaypay.with(|ledger| {
            if silent {
                ledger.money_silent.insert(self.payer.clone());
            } else {
                ledger.money_silent.remove(&self.payer);
            }
        });
    }

    async fn asks(&self, request_id: &str) -> (StatusCode, Value) {
        self.service
            .post(&payment(
                request_id,
                &self.payer,
                &self.merchant,
                &PRICE.to_string(),
            ))
            .await
    }

    async fn in_review(&self, debited: bool) -> Stuck {
        let request_id = request_id();
        if debited {
            self.service
                .jaypay
                .with(|ledger| ledger.lose_next_debit_answer.insert(self.payer.clone()));
        } else {
            self.money_service_is_silent(true);
        }
        let (status, _) = self.asks(&request_id).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        self.money_service_is_silent(true);
        for _ in 0..3 {
            self.service.sweep().await;
        }
        self.money_service_is_silent(false);
        let id = sqlx::query_scalar("SELECT payment_id FROM payment WHERE request_id = $1")
            .bind(&request_id)
            .fetch_one(self.service.database.pool())
            .await
            .unwrap();
        Stuck { id, request_id }
    }

    async fn paid_despite_a_close(&self) -> Stuck {
        let stuck = self.in_review(true).await;
        let (status, closed) = self.acts(stuck.id, "close", reason()).await;
        assert_eq!(status, StatusCode::OK, "{closed}");
        assert_eq!(closed["debit"], "APPLIED");
        stuck
    }

    async fn acts_as(
        &self,
        staff: Option<&str>,
        id: &str,
        action: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = self
            .service
            .client()
            .post(format!(
                "{}/payment/reviews/{id}/{action}",
                self.service.service
            ))
            .json(&body);
        if let Some(staff) = staff {
            request = request.header("x-jaypay-staff", staff);
        }
        self.service.send(request).await
    }

    async fn acts(&self, id: i64, action: &str, body: Value) -> (StatusCode, Value) {
        self.acts_as(Some(STAFF), &id.to_string(), action, body)
            .await
    }

    async fn acknowledges(&self, id: i64) -> (StatusCode, Value) {
        self.acts(
            id,
            "acknowledge-paid-despite-close",
            json!({"reasonCode": "CUSTOMER_REQUEST", "reason": " the customer keeps the goods ", "reference": " CASE-12 "}),
        )
        .await
    }

    async fn refunds(&self, id: i64, amount: i64) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!("{}/payments/{id}/refunds", self.service.service))
                    .header("x-jaypay-staff", STAFF)
                    .header("Idempotency-Key", Uuid::new_v4().to_string())
                    .json(&json!({"amount": amount, "reason": "REQUESTED_BY_CUSTOMER", "memo": "the close came too late", "reference": "CASE-12"})),
            )
            .await
    }

    async fn list(&self, query: &str) -> Value {
        let (status, listed) = self
            .service
            .get(&format!("/payment/reviews/paid-despite-close{query}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        listed
    }

    async fn listed(&self) -> Vec<i64> {
        ids(&self.list("").await)
    }

    async fn counted(&self) -> String {
        let metrics = Metrics::default();
        let gauge = metrics.gauge(PAID_DESPITE_CLOSE, PAID_DESPITE_CLOSE_HELP);
        watch_paid_despite_close(&self.service.payments, &gauge).await;
        metrics
            .encode()
            .lines()
            .find(|line| line.starts_with(&format!("{PAID_DESPITE_CLOSE} ")))
            .unwrap()
            .to_owned()
    }

    async fn acknowledgements(&self, id: i64) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT status_before || ' ' || reason_code || ' ' || reason || ' ' || reference || ' ' || staff \
             FROM review_action WHERE payment_id = $1 AND action = 'ACKNOWLEDGE_PAID_DESPITE_CLOSE' \
             ORDER BY action_id",
        )
        .bind(id)
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn until_waiting_for_a_lock(&self, sessions: i64) {
        while self.service.count(WAITING_FOR_A_LOCK).await < sessions {
            tokio::task::yield_now().await;
        }
    }
}

fn ids(listed: &Value) -> Vec<i64> {
    listed["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|listed| listed["paymentId"].as_i64().unwrap())
        .collect()
}

fn reason() -> Value {
    json!({"reasonCode": "CUSTOMER_REQUEST", "reason": "the customer asked to cancel", "reference": "CASE-9"})
}

fn looked_at() -> Reason {
    Reason {
        code: ReasonCode::Other,
        note: "looked at it".to_owned(),
        reference: Some("CASE-12".to_owned()),
        staff: STAFF.to_owned(),
    }
}

#[tokio::test]
async fn a_payment_whose_close_found_the_debit_applied_is_listed_and_counted_until_it_is_acknowledged()
 {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 1"));

    let listed = desk.list("").await;
    let (status, acknowledged) = desk.acknowledges(stuck.id).await;
    let (again, repeated) = desk.acknowledges(stuck.id).await;

    assert_eq!(listed["total"], 1, "{listed}");
    let waits = &listed["payments"][0];
    assert_eq!(waits["paymentId"], stuck.id);
    assert_eq!(waits["requestId"], stuck.request_id.as_str());
    assert_eq!(waits["requestMembershipId"], desk.payer.as_str());
    assert_eq!(waits["franchiseId"], desk.merchant.as_str());
    assert_eq!(waits["amount"], PRICE);
    assert_eq!(waits["state"], "PAID");
    assert_eq!(waits["refundedAmount"], 0);
    assert_eq!(waits["refundOpen"], false);
    assert_eq!(waits["closedBy"], STAFF);
    assert_eq!(waits["closeReason"], "the customer asked to cancel");
    assert_eq!(waits["closeReference"], "CASE-9");
    assert!(waits["closeRequestedAt"].is_string() && waits["paidAt"].is_string());
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert_eq!(acknowledged["paymentStatus"], "PAID");
    assert_eq!(again, StatusCode::CONFLICT);
    assert_eq!(repeated["error"], "NOT_IN_REVIEW");
    assert_eq!(desk.listed().await, Vec::<i64>::new());
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 0"));
    assert_eq!(
        desk.acknowledgements(stuck.id).await,
        [format!(
            "PAID CUSTOMER_REQUEST the customer keeps the goods CASE-12 {STAFF}"
        )]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_a_repeated_request_paid_while_a_close_was_pending_is_listed() {
    let desk = Desk::start().await;
    let stuck = desk.in_review(false).await;
    let debit = format!("payment-{}-decrease", stuck.id);
    desk.service
        .jaypay
        .with(|ledger| ledger.debits_still_running.insert(debit));
    let passed_its_check = Arc::new(Barrier::new(2));
    let goes_on = Arc::new(Barrier::new(2));
    let (reached, released) = (passed_its_check.clone(), goes_on.clone());
    let failpoints = desk.service.payments.failpoints();
    fail_parallel::cfg_callback(failpoints.clone(), PAYMENT_BEFORE_DEBIT, move || {
        tokio::task::block_in_place(|| {
            reached.wait();
            released.wait();
        });
    })
    .unwrap();

    let (repeated, closed) = tokio::join!(desk.asks(&stuck.request_id), async {
        tokio::task::block_in_place(|| passed_its_check.wait());
        let closed = desk.acts(stuck.id, "close", reason()).await;
        tokio::task::block_in_place(|| goes_on.wait());
        closed
    });
    fail_parallel::remove(failpoints, PAYMENT_BEFORE_DEBIT);

    assert_eq!(closed.0, StatusCode::SERVICE_UNAVAILABLE, "{}", closed.1);
    assert_eq!(closed.1["error"], "VOID_NOT_CONFIRMED");
    assert_eq!(repeated.0, StatusCode::OK, "{}", repeated.1);
    assert_eq!(repeated.1["paymentStatus"], "PAID");
    assert_eq!(desk.listed().await, [stuck.id]);
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_a_staff_member_tried_again_since_the_close_is_not_listed_when_the_late_close_finds_it_paid()
 {
    let desk = Desk::start().await;
    let stuck = desk.in_review(false).await;
    let started = Arc::new(Barrier::new(2));
    let goes_on = Arc::new(Barrier::new(2));
    let (reached, released) = (started.clone(), goes_on.clone());
    let failpoints = desk.service.payments.failpoints();
    fail_parallel::cfg_callback(failpoints.clone(), REVIEW_BEFORE_VOID, move || {
        tokio::task::block_in_place(|| {
            reached.wait();
            released.wait();
        });
    })
    .unwrap();

    let (closed, retried) = tokio::join!(desk.acts(stuck.id, "close", reason()), async {
        tokio::task::block_in_place(|| started.wait());
        let retried = desk.acts(stuck.id, "retry", reason()).await;
        tokio::task::block_in_place(|| goes_on.wait());
        retried
    });
    fail_parallel::remove(failpoints, REVIEW_BEFORE_VOID);

    assert_eq!(retried.1["paymentStatus"], "PAID", "{}", retried.1);
    assert_eq!(closed.1["debit"], "APPLIED", "{}", closed.1);
    assert_eq!(desk.listed().await, Vec::<i64>::new());
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 0"));
}

#[tokio::test]
async fn only_refunds_that_gave_the_whole_price_back_take_a_payment_off_the_list() {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    let waits = async || {
        let listed = desk.list("").await;
        assert_eq!(listed["payments"][0]["paymentId"], stuck.id, "{listed}");
        (
            listed["payments"][0]["refundedAmount"].as_i64().unwrap(),
            listed["payments"][0]["refundOpen"].as_bool().unwrap(),
        )
    };

    desk.service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = Some("REFUND_OVER_THE_PAYMENT".to_owned()));
    let (_, refused) = desk.refunds(stuck.id, PRICE).await;
    assert_eq!(refused["refund"]["refundStatus"], "REFUSED", "{refused}");
    assert_eq!(waits().await, (0, false));

    desk.service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = None);
    let (status, part) = desk.refunds(stuck.id, 1000).await;
    assert_eq!(status, StatusCode::CREATED, "{part}");
    assert_eq!(waits().await, (1000, false));

    desk.service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = Some("MERCHANT_MONEY_HELD".to_owned()));
    desk.refunds(stuck.id, 2000).await;
    assert_eq!(waits().await, (1000, true));
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 1"));

    desk.service
        .jaypay
        .with(|ledger| ledger.refund_refusing_with = None);
    desk.service.sweep_refunds().await;
    assert_eq!(desk.listed().await, Vec::<i64>::new());
    assert_eq!(desk.counted().await, format!("{PAID_DESPITE_CLOSE} 0"));
    let (status, late) = desk.acknowledges(stuck.id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(late["error"], "NOT_IN_REVIEW");
    assert_eq!(desk.acknowledgements(stuck.id).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_payment_that_was_paid_out_stays_listed_and_can_be_acknowledged() {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    sqlx::query(
        "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() WHERE payment_id = $1",
    )
    .bind(stuck.id)
    .execute(desk.service.database.pool())
    .await
    .unwrap();

    let listed = desk.list("").await;
    let (status, acknowledged) = desk.acknowledges(stuck.id).await;

    assert_eq!(listed["payments"][0]["state"], "SETTLED", "{listed}");
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert!(desk.acknowledgements(stuck.id).await[0].starts_with("SETTLED "));
}

#[tokio::test]
async fn an_acknowledgement_without_a_reason_a_reference_a_named_staff_member_or_a_payment_that_waits_is_refused()
 {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    let waiting = desk.in_review(false).await;
    let paid = support::id(&desk.asks(&request_id()).await.1);
    let action = "acknowledge-paid-despite-close";
    let id = stuck.id.to_string();

    let refused = [
        desk.acts_as(
            Some(STAFF),
            &id,
            action,
            json!({"reasonCode": "OTHER", "reference": "CASE-12"}),
        )
        .await,
        desk.acts_as(
            Some(STAFF),
            &id,
            action,
            json!({"reasonCode": "BECAUSE", "reason": "looked", "reference": "CASE-12"}),
        )
        .await,
        desk.acts_as(
            Some(STAFF),
            &id,
            action,
            json!({"reasonCode": "OTHER", "reason": "looked", "reference": "  "}),
        )
        .await,
        desk.acts_as(None, &id, action, reason()).await,
        desk.acts_as(Some(STAFF), &waiting.id.to_string(), action, reason())
            .await,
        desk.acts_as(Some(STAFF), &paid.to_string(), action, reason())
            .await,
        desk.acts_as(Some(STAFF), "nothing", action, reason()).await,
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
            (400, "REVIEW_REFERENCE_REQUIRED"),
            (403, "STAFF_NOT_NAMED"),
            (409, "NOT_IN_REVIEW"),
            (409, "NOT_IN_REVIEW"),
            (409, "NOT_IN_REVIEW"),
        ]
    );
    assert_eq!(desk.listed().await, [stuck.id]);
}

#[tokio::test]
async fn an_acknowledgement_whose_audit_row_cannot_be_written_leaves_the_payment_on_the_list() {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    sqlx::query(
        "ALTER TABLE review_action ADD CONSTRAINT refuses_every_row CHECK (action = 'NEVER') NOT VALID",
    )
    .execute(desk.service.database.pool())
    .await
    .unwrap();

    let (status, _) = desk.acknowledges(stuck.id).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(desk.listed().await, [stuck.id]);
}

#[tokio::test]
async fn two_instances_that_acknowledge_a_payment_at_the_same_moment_write_one_row() {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    let (first, second) = (
        desk.service.instance(test_policy()),
        desk.service.instance(test_policy()),
    );
    let mut held = desk.service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(stuck.id)
        .execute(&mut *held)
        .await
        .unwrap();

    let (one, other, ()) = tokio::join!(
        first.acknowledge_paid_despite_close(stuck.id, looked_at()),
        second.acknowledge_paid_despite_close(stuck.id, looked_at()),
        async {
            desk.until_waiting_for_a_lock(2).await;
            held.commit().await.unwrap();
        }
    );

    let mut acknowledged = [one, other].map(|answer| answer.map(|payment| payment.id));
    acknowledged.sort_by_key(Result::is_err);
    assert_eq!(
        acknowledged,
        [Ok(stuck.id), Err(ReviewRefused::NotInReview)]
    );
    assert_eq!(desk.acknowledgements(stuck.id).await.len(), 1);
}

#[tokio::test]
async fn an_acknowledgement_that_waited_for_the_last_refund_of_the_payment_is_refused() {
    let desk = Desk::start().await;
    let stuck = desk.paid_despite_a_close().await;
    let other = desk.service.instance(test_policy());
    let mut refund = desk.service.database.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(stuck.id)
        .execute(&mut *refund)
        .await
        .unwrap();

    let (acknowledged, ()) = tokio::join!(
        other.acknowledge_paid_despite_close(stuck.id, looked_at()),
        async {
            desk.until_waiting_for_a_lock(1).await;
            sqlx::query(
                "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, \
                     fee_back, merchant_share, reason, requester_kind, requester, refund_status, \
                     requested_at, concluded_at, ledger_entry_key) \
                 SELECT payment_id, franchise_id, request_membership_id, gen_random_uuid()::text, \
                     request_price, fee, request_price - fee, 'REQUESTED_BY_CUSTOMER', 'STAFF', 'operator-lee', \
                     'SUCCEEDED', now(), now(), 'refund:' || payment_id || ':1' \
                 FROM payment WHERE payment_id = $1",
            )
            .bind(stuck.id)
            .execute(&mut *refund)
            .await
            .unwrap();
            refund.commit().await.unwrap();
        }
    );

    assert_eq!(acknowledged, Err(ReviewRefused::NotInReview));
    assert_eq!(desk.acknowledgements(stuck.id).await, Vec::<String>::new());
    assert_eq!(desk.listed().await, Vec::<i64>::new());
}

#[tokio::test]
async fn the_list_pages_by_the_time_the_close_was_asked_the_oldest_first() {
    let desk = Desk::start().await;
    let mut paid = Vec::new();
    for _ in 0..3 {
        paid.push(desk.paid_despite_a_close().await.id);
    }

    let first = desk.list("?size=2").await;
    let mark = first["nextAfter"]
        .as_str()
        .expect("a mark after a full page");
    let rest = desk.list(&format!("?size=2&after={mark}")).await;

    assert_eq!(ids(&first), paid[..2], "{first}");
    assert_eq!(first["total"], 3);
    assert_eq!(ids(&rest), paid[2..], "{rest}");
    assert_eq!(rest["nextAfter"], Value::Null);
    for wrong in ["size=0", "after=x", "before=5"] {
        let (status, body) = desk
            .service
            .get(&format!("/payment/reviews/paid-despite-close?{wrong}"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
        assert_eq!(body["error"], "INVALID_QUEUE_PAGE", "{wrong}: {body}");
    }
}
