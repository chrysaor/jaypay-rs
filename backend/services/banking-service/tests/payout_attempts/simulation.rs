use std::{
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use super::{register, registered, remittance_caller::callers, support, wait_for_claims};
use axum::{Json, Router, http::HeaderValue, routing::post};
use banking_service::{
    COMPANY_BANK_ACCOUNT_NUMBER, NAME,
    adapter::{dispatch_grant::Client, payout_preparation::routes},
};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::{sync::Barrier, time::timeout};

const INQUIRE: &str = "/banking/payouts/inquire";
const PREPARE: &str = "/banking/payouts/prepare";

#[test]
fn simulation_requires_preparation_at_startup() {
    for (value, error) in [
        (
            "true",
            "BANKING_SIMULATE_PAYOUTS requires BANKING_PREPARE_PAYOUTS",
        ),
        (
            "sometimes",
            "BANKING_SIMULATE_PAYOUTS must be true or false",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_banking-service"))
            .env_clear()
            .env("SERVICE_IDENTITY", "declared")
            .env("SERVICE_MEMBERSHIP_URL", "http://localhost")
            .env("SERVICE_MONEY_URL", "http://localhost")
            .env("BANKING_SIMULATE_PAYOUTS", value)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let message = [output.stdout, output.stderr].concat();
        assert!(String::from_utf8_lossy(&message).contains(error));
    }
}

#[tokio::test]
async fn inquiry_requires_proof_even_on_a_preparation_only_instance() {
    let banking = registered().await;
    let client = Client::new(
        banking.database.clone(),
        Metrics::default(),
        banking.members.start().await,
        support::business_zone(),
    )
    .unwrap();
    let address = support::serve(routes(client)).await;
    let response = reqwest::Client::new()
        .post(format!("http://{address}{INQUIRE}"))
        .header("x-jaypay-service", "payment-service")
        .json(&json!({"attemptKey": "settlement-10"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

struct Simulator {
    address: std::net::SocketAddr,
    proof: HeaderValue,
    asked: Arc<AtomicUsize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ledger {
    Grants,
    Refuses,
    GrantsWithoutTheReservation,
}

impl Simulator {
    async fn start(banking: &support::Banking, gate: Option<Arc<Barrier>>) -> Self {
        Self::beside(banking, gate, Ledger::Grants).await
    }

    async fn beside(
        banking: &support::Banking,
        gate: Option<Arc<Barrier>>,
        ledger: Ledger,
    ) -> Self {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let grant = move |Json(body): Json<Value>| async move {
            counter.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = gate {
                gate.wait().await;
                gate.wait().await;
            }
            let mut answer = json!({
                "callId":body["callId"], "attemptKey":body["attemptKey"], "decision":"GRANTED_NOW",
                "controlRevision":body["controlRevision"]
            });
            match ledger {
                Ledger::Grants => Ok(Json(answer)),
                Ledger::Refuses => Err(StatusCode::CONFLICT),
                Ledger::GrantsWithoutTheReservation => {
                    answer.as_object_mut().unwrap().remove("controlRevision");
                    Ok(Json(answer))
                }
            }
        };
        let ledger = Router::new().route("/ledger/payouts/dispatch-grants", post(grant));
        let metrics = Metrics::default();
        let client = Client::new(
            banking.database.clone(),
            metrics.clone(),
            support::url(support::serve(ledger).await),
            support::business_zone(),
        )
        .unwrap()
        .with_simulated_payouts();
        let (verifier, _, proof) = callers().await;
        let protected = guard(routes(client), Guard::proven(NAME, &metrics, verifier));
        Self {
            address: support::serve(protected).await,
            proof,
            asked,
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    async fn request(&self, path: &str, body: &Value) -> StatusCode {
        reqwest::Client::new()
            .post(format!("http://{}{path}", self.address))
            .header("x-jaypay-service", "payment-service")
            .header(TOKEN_HEADER, self.proof.clone())
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    }
}

fn preparation(id: i64, account: i64) -> Value {
    json!({
        "paymentId":id.to_string(), "merchantId":"1", "accountId":account.to_string(),
        "amount":5000, "currency":"KRW", "attemptKey":format!("settlement-{id}"),
        "controlIncarnation":uuid::Uuid::new_v4().to_string(), "controlRevision":4, "obligationRevision":3
    })
}

async fn evidence(banking: &support::Banking, id: i64) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT answer FROM bank_evidence WHERE attempt_key = $1 ORDER BY evidence_id",
    )
    .bind(format!("settlement-{id}"))
    .fetch_all(banking.database.pool())
    .await
    .unwrap()
}

async fn counts(banking: &support::Banking) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM bank_transfer),
                (SELECT count(*) FROM pretend_bank_received_transfer),
                (SELECT count(*) FROM bank_evidence),
                (SELECT count(*) FROM payout_movement_delivery)",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn an_uncertain_send_stays_open_and_inquiries_only_read_the_original_booking() {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    for (id, suffix, sent, asked) in [
        (1, "-processing", "NO_ANSWER", "STILL_PROCESSING"),
        (2, "-refused-moved", "NO_ANSWER", "REFUSED_BUT_MOVED"),
        (3, "-uncancellable", "NO_ANSWER", "STILL_PROCESSING"),
        (4, "-refused", "REFUSED", "REFUSED"),
        (5, "-pays-late", "NO_ANSWER", "STILL_PROCESSING"),
    ] {
        let account = register(&banking, &format!("100-1{suffix}")).await;
        let body = preparation(id, account);
        let inquiry = json!({"attemptKey":body["attemptKey"]});
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
        assert_eq!(evidence(&banking, id).await, [sent]);
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
        assert_eq!(evidence(&banking, id).await, [sent, asked]);
        assert_eq!(
            simulator.request(INQUIRE, &inquiry).await,
            StatusCode::ACCEPTED
        );
        assert_eq!(evidence(&banking, id).await, [sent, asked, asked]);
    }
    assert_eq!(simulator.asked(), 5);
    assert_eq!(counts(&banking).await, (0, 5, 15, 0));
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true WHERE pays_late")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let inquiry = json!({"attemptKey":"settlement-5"});
    for _ in 0..2 {
        assert_eq!(
            simulator.request(INQUIRE, &inquiry).await,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(
        evidence(&banking, 5).await,
        [
            "NO_ANSWER",
            "STILL_PROCESSING",
            "STILL_PROCESSING",
            "LANDED",
            "LANDED"
        ]
    );
    assert_eq!(counts(&banking).await, (0, 5, 17, 1));
}

#[tokio::test]
async fn booking_uses_the_granted_destination_even_if_the_merchant_registers_another() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(2));
    let simulator = Simulator::start(&banking, Some(gate.clone())).await;
    let body = preparation(10, 1);
    let change = async {
        gate.wait().await;
        register(&banking, "100-2").await;
        gate.wait().await;
    };
    let (status, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(simulator.request(PREPARE, &body), change)
    })
    .await
    .unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    let booking: (String, String, i64) = sqlx::query_as(
        "SELECT from_account, to_account, amount FROM pretend_bank_received_transfer",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(
        booking,
        (COMPANY_BANK_ACCOUNT_NUMBER.into(), "100-1".into(), 5000)
    );
    assert_eq!(counts(&banking).await, (0, 1, 1, 1));
    sqlx::query("UPDATE payout_movement_delivery SET state = 'ACKNOWLEDGED',
                 transaction_number = (SELECT transaction_number FROM pretend_bank_received_transfer),
                 acknowledged_at = now()")
        .execute(banking.database.pool()).await.unwrap();
    let query = json!({"attemptKey":body["attemptKey"]});
    assert_eq!(
        simulator.request(INQUIRE, &query).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(counts(&banking).await, (0, 1, 1, 1));
}

#[tokio::test]
async fn a_grant_waiting_for_the_attempt_lock_rechecks_new_evidence_before_booking() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(2));
    let simulator = Simulator::start(&banking, Some(gate.clone())).await;
    let body = preparation(10, 1);
    let contrary = async {
        gate.wait().await;
        let mut tx = banking.database.begin().await.unwrap();
        sqlx::query("SELECT attempt_key FROM payout_attempt FOR UPDATE")
            .execute(&mut *tx)
            .await
            .unwrap();
        gate.wait().await;
        wait_for_claims(&mut tx, 1).await;
        sqlx::query("INSERT INTO bank_evidence (attempt_key, answer) SELECT attempt_key, 'CANCELLED' FROM payout_attempt")
            .execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (status, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(simulator.request(PREPARE, &body), contrary)
    })
    .await
    .unwrap();
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(counts(&banking).await, (0, 0, 1, 0));
    assert_eq!(evidence(&banking, 10).await, ["CANCELLED"]);
}

#[tokio::test]
async fn a_failed_enqueue_rolls_back_the_booking_and_the_repeat_books_once() {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    sqlx::query("ALTER TABLE payout_movement_delivery ADD CONSTRAINT fail_enqueue CHECK (false)")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let body = preparation(10, 1);
    assert_eq!(
        simulator.request(PREPARE, &body).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(counts(&banking).await, (0, 0, 0, 0));
    sqlx::query("ALTER TABLE payout_movement_delivery DROP CONSTRAINT fail_enqueue")
        .execute(banking.database.pool())
        .await
        .unwrap();
    let inquiry = json!({"attemptKey":"settlement-10"});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(counts(&banking).await, (0, 0, 1, 0));
    for _ in 0..2 {
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(counts(&banking).await, (0, 1, 3, 1));
    assert_eq!(
        evidence(&banking, 10).await,
        ["NEVER_RECEIVED", "LANDED", "LANDED"]
    );
    assert_eq!(simulator.asked(), 2);
}

#[tokio::test]
async fn an_unanswered_send_that_is_not_committed_leaves_nothing_at_the_bank_and_is_sent_once_later()
 {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    let account = register(&banking, "100-1-processing").await;
    let body = preparation(10, account);
    sqlx::query("ALTER TABLE bank_evidence ADD CONSTRAINT fail_evidence CHECK (false)")
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(
        simulator.request(PREPARE, &body).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(counts(&banking).await, (0, 0, 0, 0));
    sqlx::query("ALTER TABLE bank_evidence DROP CONSTRAINT fail_evidence")
        .execute(banking.database.pool())
        .await
        .unwrap();
    for _ in 0..3 {
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(counts(&banking).await, (0, 1, 3, 0));
    assert_eq!(
        evidence(&banking, 10).await,
        ["NO_ANSWER", "STILL_PROCESSING", "STILL_PROCESSING"]
    );
    assert_eq!(simulator.asked(), 2);
}

#[tokio::test]
async fn a_key_with_an_unanswered_send_and_no_record_at_the_bank_is_asked_about_and_not_sent() {
    let banking = registered().await;
    let refusing = Simulator::beside(&banking, None, Ledger::Refuses).await;
    let body = preparation(10, 1);
    assert_eq!(refusing.request(PREPARE, &body).await, StatusCode::CONFLICT);
    sqlx::query(
        "INSERT INTO bank_evidence (attempt_key, answer) VALUES ('settlement-10', 'NO_ANSWER')",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let simulator = Simulator::start(&banking, None).await;
    for _ in 0..2 {
        assert_eq!(
            simulator.request(PREPARE, &body).await,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(simulator.asked(), 0);
    assert_eq!(counts(&banking).await, (0, 0, 3, 0));
    assert_eq!(
        evidence(&banking, 10).await,
        ["NO_ANSWER", "NEVER_RECEIVED", "NEVER_RECEIVED"]
    );
}

#[tokio::test]
async fn a_key_with_an_evidence_case_is_asked_about_and_not_sent() {
    let banking = registered().await;
    let refusing = Simulator::beside(&banking, None, Ledger::Refuses).await;
    let body = preparation(10, 1);
    assert_eq!(refusing.request(PREPARE, &body).await, StatusCode::CONFLICT);
    assert_eq!(refusing.asked(), 1);
    sqlx::query(
        "INSERT INTO payout_evidence_case (attempt_key, initial_reason, assignee, review_at)
         VALUES ('settlement-10', 'CONTRADICTORY', 'kim', statement_timestamp() + interval '1 hour')",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let simulator = Simulator::start(&banking, None).await;
    assert_eq!(
        simulator.request(PREPARE, &body).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(simulator.asked(), 0);
    assert_eq!(counts(&banking).await, (0, 0, 1, 0));
    assert_eq!(evidence(&banking, 10).await, ["NEVER_RECEIVED"]);
}

#[tokio::test]
async fn a_grant_that_does_not_name_the_revision_of_its_reservation_is_never_sent() {
    let banking = registered().await;
    let older = Simulator::beside(&banking, None, Ledger::GrantsWithoutTheReservation).await;
    let body = preparation(10, 1);
    for _ in 0..2 {
        assert_eq!(older.request(PREPARE, &body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(older.asked(), 2);
    assert_eq!(counts(&banking).await, (0, 0, 0, 0));
    let simulator = Simulator::start(&banking, None).await;
    let mut later = body.clone();
    later["controlRevision"] = 6.into();
    assert_eq!(
        simulator.request(PREPARE, &later).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(counts(&banking).await, (0, 1, 1, 1));
    let written: i64 = sqlx::query_scalar("SELECT control_revision FROM payout_attempt")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(written, 6);
}

#[tokio::test]
async fn inquiry_rejects_other_terms_and_an_unrelated_receipt() {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    for malformed in [
        json!({"attemptKey":"settlement-0"}),
        json!({"attemptKey":"settlement-01"}),
        json!({"attemptKey":"settlement-10-2"}),
        json!({"attemptKey":"remittance-10-transfer"}),
        json!({"attemptKey":"settlement-10", "amount":5000}),
    ] {
        assert_eq!(
            simulator.request(INQUIRE, &malformed).await,
            StatusCode::BAD_REQUEST
        );
    }
    sqlx::query(
        "INSERT INTO pretend_bank_received_transfer
           (request_id, bank_decision, money_moved, from_account, to_account, amount)
         VALUES ('settlement-10', 'ACCEPTED', true, $1, 'another-account', 5000)",
    )
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(
        simulator.request(PREPARE, &preparation(10, 1)).await,
        StatusCode::ACCEPTED
    );
    let inquiry = json!({"attemptKey":"settlement-10"});
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::CONFLICT
    );
    assert_eq!(counts(&banking).await, (0, 1, 0, 0));
}

#[tokio::test]
async fn the_company_account_registered_before_it_was_refused_reserves_no_payout() {
    let banking = registered().await;
    let account = 2;
    sqlx::query(
        "INSERT INTO registered_bank_account \
         (registered_bank_account_id, membership_id, bank_name, bank_account_number, linked_status_is_valid) \
         VALUES ($1, '1', 'KB bank', $2, true)",
    )
    .bind(account)
    .bind(COMPANY_BANK_ACCOUNT_NUMBER)
    .execute(banking.database.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bank_account_change (membership_id, account_before, account_after, changed_by) \
         VALUES ('1', 1, $1, 'MEMBER')",
    )
    .bind(account)
    .execute(banking.database.pool())
    .await
    .unwrap();
    let simulator = Simulator::start(&banking, None).await;
    let request = preparation(10, account);
    assert_eq!(
        simulator.request(PREPARE, &request).await,
        StatusCode::CONFLICT
    );
    let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_attempt")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(attempts, 0);
}

mod cancellation;
