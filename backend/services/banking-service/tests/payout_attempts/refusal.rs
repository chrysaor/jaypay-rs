use super::super::{delivery::delayed, observe, payment};
use super::cancellation::{expire, ledger, state, worker};
use super::{INQUIRE, Simulator, evidence, preparation, register, registered, support};
use banking_service::domain::{BankDecision, BankLookup};
use jaypay_common::database::Database;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;

const CLOSE: &str = "/ledger/payouts/cancellations";
const HOLD: &str = "/ledger/payouts/evidence-holds";
const MOVE: &str = "/ledger/payouts/movements";
const ATTEMPT: &str = "settlement-10";

async fn sent_to(suffix: &str) -> (support::Banking, Simulator, Value) {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    let account = register(&banking, &format!("100-1{suffix}")).await;
    let body = preparation(10, account);
    assert_eq!(simulator.prepare(&body).await, StatusCode::ACCEPTED);
    (banking, simulator, body)
}

async fn queued(db: &Database) -> Vec<(String, String, i64)> {
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_cancellation_delivery")
        .fetch_one(db.pool())
        .await
        .unwrap();
    if rows == 0 {
        return Vec::new();
    }
    sqlx::query_as("SELECT outcome, state, control_revision FROM payout_cancellation_delivery")
        .fetch_all(db.pool())
        .await
        .unwrap()
}

async fn moved_at_the_bank(db: &Database) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM pretend_bank_received_transfer WHERE money_moved")
        .fetch_one(db.pool())
        .await
        .unwrap()
}

async fn refused() -> (support::Banking, Simulator, Value) {
    let (banking, simulator, mut body) = sent_to("-refused").await;
    let db = &banking.database;
    assert_eq!(evidence(&banking, 10).await, ["REFUSED"]);
    assert_eq!(
        queued(db).await,
        [("REFUSED".to_owned(), "PENDING".to_owned(), 4)]
    );
    let number: i64 = sqlx::query_scalar(
        "SELECT transaction_number FROM pretend_bank_received_transfer
         WHERE bank_decision = 'REFUSED' AND NOT money_moved",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    body["transactionNumber"] = number.to_string().into();
    body["outcome"] = "REFUSED".into();
    (banking, simulator, body)
}

async fn acknowledged() -> (support::Banking, Simulator, Value) {
    let (banking, simulator, body) = refused().await;
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
    assert!(
        worker(&banking.database, base)
            .deliver_once()
            .await
            .unwrap()
    );
    assert_eq!(told.try_recv().unwrap(), body);
    assert_eq!(
        state(&banking.database).await,
        ("ACKNOWLEDGED".into(), true, false)
    );
    (banking, simulator, body)
}

fn the_hold_of(body: &Value) -> Value {
    json!({
        "paymentId":"10", "merchantId":"1", "accountId":body["accountId"],
        "attemptKey":ATTEMPT, "amount":5000, "currency":"KRW"
    })
}

async fn the_ledger_is_told_of_the_hold(db: &Database, body: &Value) {
    let (base, mut holds) = ledger(HOLD, StatusCode::OK).await;
    assert!(worker(db, base).deliver_once().await.unwrap());
    assert_eq!(holds.try_recv().unwrap(), the_hold_of(body));
    assert!(holds.try_recv().is_err());
    assert_eq!(state(db).await, ("HELD".into(), true, true));
}

#[tokio::test]
async fn a_refusal_of_the_bank_is_queued_with_the_booking_and_reaches_the_ledger_once() {
    let (banking, _, body) = refused().await;
    let db = &banking.database;
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
    let sender = worker(db, base);

    assert!(sender.deliver_once().await.unwrap());

    assert_eq!(told.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    assert!(!sender.deliver_once().await.unwrap());
    assert!(told.try_recv().is_err());
    assert_eq!(moved_at_the_bank(db).await, 0);
}

#[tokio::test]
async fn an_acknowledged_refusal_is_not_held_by_its_own_answer_and_the_answer_is_kept_once() {
    let (banking, simulator, body) = acknowledged().await;
    let db = &banking.database;
    let inquiry = json!({"attemptKey":ATTEMPT});

    for _ in 0..3 {
        assert_eq!(
            simulator.request(INQUIRE, &inquiry).await,
            StatusCode::ACCEPTED
        );
        let mut again = body.clone();
        again.as_object_mut().unwrap().remove("transactionNumber");
        again.as_object_mut().unwrap().remove("outcome");
        assert_eq!(simulator.prepare(&again).await, StatusCode::ACCEPTED);
    }

    assert_eq!(evidence(&banking, 10).await, ["REFUSED"]);
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    expire(db).await;
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
    let sender = worker(db, base);
    assert!(sender.deliver_once().await.unwrap());
    assert!(told.try_recv().is_err());
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    assert_eq!(simulator.asked(), 1);
    assert_eq!(moved_at_the_bank(db).await, 0);
}

#[tokio::test]
async fn a_refusal_with_a_movement_and_a_payout_that_pays_late_queue_no_closing() {
    let banking = registered().await;
    let simulator = Simulator::start(&banking, None).await;
    for (id, suffix, answers) in [
        (11, "-refused-moved", vec!["NO_ANSWER", "REFUSED_BUT_MOVED"]),
        (12, "-pays-late", vec!["NO_ANSWER", "STILL_PROCESSING"]),
    ] {
        let account = register(&banking, &format!("100-1{suffix}")).await;
        let body = preparation(id, account);
        assert_eq!(simulator.prepare(&body).await, StatusCode::ACCEPTED);
        for _ in 0..2 {
            assert_eq!(
                simulator
                    .request(INQUIRE, &json!({"attemptKey":body["attemptKey"]}))
                    .await,
                StatusCode::ACCEPTED
            );
        }
        assert_eq!(evidence(&banking, id).await, answers);
    }
    assert_eq!(queued(&banking.database).await, []);
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
    assert!(
        !worker(&banking.database, base)
            .deliver_once()
            .await
            .unwrap()
    );
    assert!(told.try_recv().is_err());
}

#[tokio::test]
async fn a_refusal_whose_booking_moved_afterwards_is_held_at_the_next_look_and_the_ledger_is_told()
{
    let (banking, _, body) = acknowledged().await;
    let db = &banking.database;
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(db.pool())
        .await
        .unwrap();
    expire(db).await;
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;

    assert!(worker(db, base).deliver_once().await.unwrap());

    assert!(told.try_recv().is_err());
    assert_eq!(state(db).await, ("HELD".into(), true, false));
    the_ledger_is_told_of_the_hold(db, &body).await;
}

#[tokio::test]
async fn the_bank_saying_that_a_refused_payout_moved_holds_the_closing_and_the_ledger_is_told() {
    let (banking, simulator, body) = acknowledged().await;
    let db = &banking.database;
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(db.pool())
        .await
        .unwrap();

    assert_eq!(
        simulator
            .request(INQUIRE, &json!({"attemptKey":ATTEMPT}))
            .await,
        StatusCode::ACCEPTED
    );

    assert_eq!(
        evidence(&banking, 10).await,
        ["REFUSED", "REFUSED_BUT_MOVED"]
    );
    assert_eq!(state(db).await, ("HELD".into(), true, false));
    the_ledger_is_told_of_the_hold(db, &body).await;
    let mut again = body.clone();
    again.as_object_mut().unwrap().remove("transactionNumber");
    again.as_object_mut().unwrap().remove("outcome");
    assert_eq!(simulator.prepare(&again).await, StatusCode::ACCEPTED);
    assert_eq!(simulator.asked(), 1);
    let bookings: i64 = sqlx::query_scalar("SELECT count(*) FROM pretend_bank_received_transfer")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(bookings, 1);
}

#[tokio::test]
async fn another_final_answer_after_the_refusal_holds_the_closing() {
    for contrary in [
        BankLookup::Cancelled,
        BankLookup::NeverReceived,
        BankLookup::Received {
            decision: BankDecision::Accepted,
            money_moved: true,
        },
    ] {
        let (banking, _, body) = refused().await;
        let db = &banking.database;
        let mut attempt = payment(ATTEMPT);
        attempt.account_id = body["accountId"].as_str().unwrap().parse().unwrap();

        assert!(observe(db, &attempt, Some(&contrary)).await.unwrap());

        assert_eq!(state(db).await, ("HELD".into(), false, false));
        let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
        worker(db, base).deliver_once().await.unwrap();
        assert!(told.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_ledger_that_does_not_know_the_refusal_leaves_it_due_and_never_held() {
    let (banking, _, body) = refused().await;
    let db = &banking.database;
    for not_yet in [StatusCode::NOT_FOUND, StatusCode::BAD_REQUEST] {
        let (base, mut told) = ledger(CLOSE, not_yet).await;
        let sender = worker(db, base);
        assert!(sender.deliver_once().await.unwrap());
        assert_eq!(told.try_recv().unwrap(), body);
        assert_eq!(state(db).await, ("PENDING".into(), false, false));
        assert!(!sender.deliver_once().await.unwrap());
        expire(db).await;
    }
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;

    assert!(worker(db, base).deliver_once().await.unwrap());

    assert_eq!(told.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
}

#[tokio::test]
async fn a_ledger_that_refuses_the_refusal_holds_it_and_is_told_of_the_hold() {
    let (banking, _, body) = refused().await;
    let db = &banking.database;
    let (base, mut told) = ledger(CLOSE, StatusCode::CONFLICT).await;

    assert!(worker(db, base).deliver_once().await.unwrap());

    assert_eq!(told.try_recv().unwrap(), body);
    assert_eq!(state(db).await, ("HELD".into(), false, false));
    let (base, mut holds) = ledger(HOLD, StatusCode::OK).await;
    assert!(worker(db, base).deliver_once().await.unwrap());
    assert_eq!(holds.try_recv().unwrap(), the_hold_of(&body));
    assert_eq!(state(db).await, ("HELD".into(), false, true));
}

#[tokio::test]
async fn a_worker_that_died_after_it_sent_and_two_replicas_deliver_the_same_refusal_once() {
    let (banking, _, body) = refused().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed(CLOSE).await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (proof, lost) = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof, body);
    sending.abort();
    assert!(sending.await.unwrap_err().is_cancelled());
    drop(lost);
    let (base, mut told) = ledger(CLOSE, StatusCode::OK).await;
    let one = worker(db, base.clone());
    let two = worker(&peer, base);
    assert!(!two.deliver_once().await.unwrap());
    expire(db).await;

    let (left, right) = tokio::join!(one.deliver_once(), two.deliver_once());

    assert_ne!(left.unwrap(), right.unwrap());
    assert_eq!(told.try_recv().unwrap(), body);
    assert!(told.try_recv().is_err());
    assert_eq!(state(db).await, ("ACKNOWLEDGED".into(), true, false));
    assert_eq!(moved_at_the_bank(db).await, 0);
}

#[tokio::test]
async fn a_late_acknowledgement_of_a_refusal_does_not_end_the_lease_of_another_worker() {
    let (banking, _, body) = refused().await;
    let db = &banking.database;
    let peer = banking.postgres.database().await;
    let (base, mut incoming) = delayed(CLOSE).await;
    let first = worker(db, base);
    let sending = tokio::spawn(async move { first.deliver_once().await });
    let (proof, reply) = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof, body);
    expire(db).await;
    let (base, mut told) = ledger(CLOSE, StatusCode::SERVICE_UNAVAILABLE).await;
    assert!(worker(&peer, base).deliver_once().await.unwrap());
    assert_eq!(told.try_recv().unwrap(), body);

    reply.send(StatusCode::OK).unwrap();

    assert!(sending.await.unwrap().unwrap());
    assert_eq!(state(db).await, ("PENDING".into(), false, false));
}

#[tokio::test]
async fn a_refusal_of_an_attempt_without_the_control_of_its_grant_is_never_queued() {
    let banking = registered().await;
    let db = &banking.database;
    let mut attempt = payment(ATTEMPT);
    assert_eq!(
        super::super::record(db, &attempt).await.unwrap(),
        super::super::RECORDED
    );
    attempt.account_id = 1;
    let refusal = BankLookup::Received {
        decision: BankDecision::Refused(banking_service::domain::Refusal {
            code: banking_service::domain::RefusalCode::NoSuchAccount,
            message: String::new(),
        }),
        money_moved: false,
    };

    assert!(observe(db, &attempt, Some(&refusal)).await.unwrap());

    assert_eq!(evidence(&banking, 10).await, ["REFUSED"]);
    assert_eq!(queued(db).await, []);
}

#[tokio::test]
async fn an_answer_of_the_bank_is_kept_only_when_it_differs_from_the_one_before() {
    let banking = registered().await;
    let db = &banking.database;
    let simulator = Simulator::start(&banking, None).await;
    let attempt = payment(ATTEMPT);
    assert_eq!(
        super::super::record(db, &attempt).await.unwrap(),
        super::super::RECORDED
    );
    let inquiry = json!({"attemptKey":ATTEMPT});

    for _ in 0..5 {
        assert_eq!(
            simulator.request(INQUIRE, &inquiry).await,
            StatusCode::ACCEPTED
        );
    }
    let both = tokio::join!(
        simulator.request(INQUIRE, &inquiry),
        simulator.request(INQUIRE, &inquiry)
    );

    assert_eq!(both, (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    assert_eq!(evidence(&banking, 10).await, ["NEVER_RECEIVED"]);
    for answer in [
        BankLookup::Cancelled,
        BankLookup::Cancelled,
        BankLookup::NeverReceived,
        BankLookup::NeverReceived,
        BankLookup::Cancelled,
    ] {
        assert!(observe(db, &attempt, Some(&answer)).await.unwrap());
    }
    assert_eq!(
        evidence(&banking, 10).await,
        ["NEVER_RECEIVED", "CANCELLED", "NEVER_RECEIVED", "CANCELLED"]
    );
}

#[tokio::test]
async fn a_refusal_with_another_code_than_the_one_before_is_kept() {
    use banking_service::domain::{Refusal, RefusalCode};

    let banking = registered().await;
    let db = &banking.database;
    let attempt = payment(ATTEMPT);
    assert_eq!(
        super::super::record(db, &attempt).await.unwrap(),
        super::super::RECORDED
    );
    let refused_as = |code| BankLookup::Received {
        decision: BankDecision::Refused(Refusal {
            code,
            message: String::new(),
        }),
        money_moved: false,
    };

    for code in [
        RefusalCode::NoSuchAccount,
        RefusalCode::NoSuchAccount,
        RefusalCode::AccountSuspended,
    ] {
        assert!(
            observe(db, &attempt, Some(&refused_as(code)))
                .await
                .unwrap()
        );
    }

    let kept: Vec<String> =
        sqlx::query_scalar("SELECT refusal_code FROM bank_evidence ORDER BY evidence_id")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(kept, ["NO_SUCH_ACCOUNT", "ACCOUNT_SUSPENDED"]);
}

#[tokio::test]
async fn a_repeated_answer_that_the_payout_landed_still_looks_at_the_pinned_number_again() {
    let (banking, simulator, body) = sent_to("").await;
    let db = &banking.database;
    assert_eq!(evidence(&banking, 10).await, ["LANDED"]);
    let (base, mut told) = ledger(MOVE, StatusCode::OK).await;
    assert!(worker(db, base).deliver_once().await.unwrap());
    assert_eq!(told.try_recv().unwrap()["outcome"], "LANDED");
    let pinned = || async {
        sqlx::query_scalar::<_, String>("SELECT state FROM payout_movement_delivery")
            .fetch_one(db.pool())
            .await
            .unwrap()
    };
    assert_eq!(pinned().await, "ACKNOWLEDGED");
    let inquiry = json!({"attemptKey":body["attemptKey"]});
    sqlx::query("UPDATE payout_movement_delivery SET state = 'PENDING', acknowledged_at = NULL")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );
    assert_eq!(pinned().await, "PENDING");
    sqlx::query("UPDATE pretend_bank_received_transfer SET refusal_message = 'late'")
        .execute(db.pool())
        .await
        .unwrap();

    assert_eq!(
        simulator.request(INQUIRE, &inquiry).await,
        StatusCode::ACCEPTED
    );

    assert_eq!(evidence(&banking, 10).await, ["LANDED"]);
    assert_eq!(pinned().await, "HELD");
}

#[tokio::test]
async fn the_migration_names_every_delivery_of_before_a_cancellation_and_takes_none_without_a_name()
{
    use sqlx::Connection;

    let postgres = super::super::Postgres::start().await;
    let mut connection = sqlx::PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(25, &mut connection)
        .await
        .unwrap();
    let delivery = |columns: &str, values: &str| {
        sqlx::AssertSqlSafe(format!(
            "INSERT INTO payout_cancellation_delivery
                 (attempt_key, payment_id, merchant_id, account_id, amount, currency,
                  control_incarnation, control_revision, obligation_revision,
                  transaction_number{columns})
             VALUES ('settlement-' || {values})"
        ))
    };
    let terms = "1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3";
    sqlx::raw_sql("SET session_replication_role = replica")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query(delivery("", &format!("7, 7, {terms}, 71")))
        .execute(&mut connection)
        .await
        .unwrap();

    postgres
        .migrations()
        .run_to(26, &mut connection)
        .await
        .unwrap();

    let named: Vec<String> = sqlx::query_scalar("SELECT outcome FROM payout_cancellation_delivery")
        .fetch_all(&mut connection)
        .await
        .unwrap();
    assert_eq!(named, ["CANCELLED"]);
    for (statement, constraint) in [
        (delivery("", &format!("8, 8, {terms}, 72")), "outcome"),
        (
            delivery(", outcome", &format!("8, 8, {terms}, 72, 'LANDED'")),
            "payout_cancellation_delivery_outcome_check",
        ),
    ] {
        let refused = sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains(constraint), "{refused}");
    }
}
