use std::{sync::Arc, time::Duration};

use banking_service::{
    AMOUNT_MAX, PAYOUT_BATCH_AMOUNT_MAX,
    adapter::{bank::PretendBank, dispatch_grant::Client, payout_preparation::routes},
};
use banking_service::{
    COMPANY_BANK_ACCOUNT_NUMBER,
    application::{StatementAnswer, Statements},
};
use jaypay_common::metrics::Metrics;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::{sync::Barrier, time::timeout};
use uuid::Uuid;

use super::support::{
    self, new_request_id,
    payout_sender::{
        INQUIRE, Ledger, PREPARE, Sender, attempts, batch, evidence, key_of, paid_to, queued,
        register, registered,
    },
};

const PRICE: i64 = 5000;

fn with(body: &Value, changes: &Value) -> Value {
    let mut changed = body.clone();
    changed
        .as_object_mut()
        .unwrap()
        .extend(changes.as_object().unwrap().clone());
    changed
}

fn paid(body: &Value, account: &str) -> (String, String, i64) {
    (
        key_of(body),
        account.to_owned(),
        body["amount"].as_i64().unwrap(),
    )
}

#[tokio::test]
async fn a_batch_above_the_limit_of_a_transfer_leaves_whole_and_a_transfer_keeps_its_limit() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let large = batch(3 * AMOUNT_MAX + 1);

    assert_eq!(sender.prepare(&large).await, StatusCode::ACCEPTED);

    assert_eq!(paid_to(&banking).await, [paid(&large, "100-1")]);
    assert_eq!(
        queued(&banking).await,
        [(key_of(&large), "MOVEMENT".to_owned(), None)]
    );
    sqlx::query(
        "UPDATE pretend_bank_received_transfer SET received_at = received_at - interval '1 day'",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let zone = support::business_zone();
    let day: time::Date = sqlx::query_scalar(
        "SELECT (received_at AT TIME ZONE $1)::date FROM pretend_bank_received_transfer",
    )
    .bind(zone.name())
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    let bank = PretendBank::new(banking.database.clone(), zone);
    let StatementAnswer::Issued(statement, _) =
        bank.statement(COMPANY_BANK_ACCOUNT_NUMBER, day).await
    else {
        panic!("the bank issued no statement");
    };
    assert_eq!(statement.lines.len(), 1);
    assert_eq!(statement.lines[0].amount, -(3 * AMOUNT_MAX + 1));

    for amount in [0, -1, PAYOUT_BATCH_AMOUNT_MAX + 1] {
        assert_eq!(
            sender.prepare(&batch(amount)).await,
            StatusCode::BAD_REQUEST
        );
    }
    let over = (AMOUNT_MAX + 1).to_string();
    let (status, body) = banking.transfer(&new_request_id(), "771", &over).await;
    assert_eq!(
        (status, &body["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_AMOUNT"))
    );
    let (status, body) = banking
        .charge(&new_request_id(), "888", AMOUNT_MAX + 1)
        .await;
    assert_eq!(
        (status, &body["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_AMOUNT"))
    );
    assert_eq!(attempts(&banking).await.len(), 1);
}

#[tokio::test]
async fn the_largest_batch_is_booked_by_the_bank_and_one_won_more_is_not_recorded() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let largest = batch(PAYOUT_BATCH_AMOUNT_MAX);

    assert_eq!(sender.prepare(&largest).await, StatusCode::ACCEPTED);

    assert_eq!(paid_to(&banking).await, [paid(&largest, "100-1")]);
    assert_eq!(evidence(&banking, &largest).await, ["LANDED"]);
}

#[tokio::test]
async fn two_instances_granted_at_once_make_one_booking_at_the_bank() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(3));
    let first = Sender::gated(&banking, gate.clone()).await;
    let second = Sender::gated(&banking, gate.clone()).await;
    let body = batch(PRICE);
    let both_granted = async {
        gate.wait().await;
        assert_eq!(paid_to(&banking).await, []);
        gate.wait().await;
    };

    let (one, two, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(first.prepare(&body), second.prepare(&body), both_granted)
    })
    .await
    .unwrap();

    assert_eq!((one, two), (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    assert_eq!((first.asked(), second.asked()), (1, 1));
    assert_eq!(attempts(&banking).await, [(key_of(&body), 1, PRICE)]);
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
    assert_eq!(evidence(&banking, &body).await, ["LANDED"]);
    assert_eq!(queued(&banking).await.len(), 1);
}

#[tokio::test]
async fn the_attempt_is_kept_and_nothing_reaches_the_bank_before_the_ledger_grants_it() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    for (ledger, status) in [
        (Ledger::Refuses, StatusCode::CONFLICT),
        (Ledger::Unavailable, StatusCode::ACCEPTED),
        (Ledger::InquireOnly, StatusCode::ACCEPTED),
        (Ledger::GrantsAnotherCall, StatusCode::ACCEPTED),
        (Ledger::GrantsWithoutTheReservation, StatusCode::ACCEPTED),
        (Ledger::GrantedAt(5), StatusCode::ACCEPTED),
        (Ledger::GrantedAt(0), StatusCode::ACCEPTED),
    ] {
        sender.ledger(ledger);
        assert_eq!(sender.prepare(&body).await, status, "{ledger:?}");
        assert_eq!(attempts(&banking).await, [(key_of(&body), 1, PRICE)]);
        assert_eq!(paid_to(&banking).await, [], "{ledger:?}");
        assert_eq!(evidence(&banking, &body).await, [""; 0], "{ledger:?}");
    }

    sender.ledger(Ledger::GrantedAt(3));
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
    let reserved: i64 = sqlx::query_scalar("SELECT control_revision FROM payout_batch_attempt")
        .fetch_one(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(reserved, 3);
    let asked = sender.asked_for();
    assert_eq!(asked.len(), 8);
    let last = asked.last().unwrap();
    assert_eq!(
        last,
        &json!({
            "batchId": body["batchId"], "merchantId": "1", "accountId": "1",
            "attemptKey": key_of(&body), "amount": PRICE, "currency": "KRW",
            "controlIncarnation": body["controlIncarnation"], "controlRevision": 4,
            "callId": last["callId"],
        })
    );
    let calls: std::collections::HashSet<_> =
        asked.iter().map(|ask| ask["callId"].to_string()).collect();
    assert_eq!(calls.len(), 8);
}

#[tokio::test]
async fn an_instance_that_ends_after_the_grant_leaves_the_batch_to_be_sent_once_by_another() {
    let banking = registered().await;
    let gate = Arc::new(Barrier::new(2));
    let ends = Sender::gated(&banking, gate.clone()).await;
    let body = batch(PRICE);
    let request = tokio::spawn({
        let (ends, body) = (ends.clone(), body.clone());
        async move { ends.prepare(&body).await }
    });
    timeout(Duration::from_secs(10), gate.wait()).await.unwrap();
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(attempts(&banking).await, [(key_of(&body), 1, PRICE)]);
    assert_eq!(paid_to(&banking).await, []);

    let next = Sender::start(&banking).await;
    for _ in 0..2 {
        assert_eq!(next.prepare(&body).await, StatusCode::ACCEPTED);
    }

    assert_eq!(next.asked(), 1);
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
    assert_eq!(evidence(&banking, &body).await, ["LANDED"]);
}

#[tokio::test]
async fn a_lost_answer_of_the_bank_is_asked_for_under_the_same_key_and_never_sent_again() {
    let banking = registered().await;
    let account = register(&banking, "100-1-processing").await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(evidence(&banking, &body).await, ["NO_ANSWER"]);
    assert_eq!(queued(&banking).await, []);

    let later = with(&body, &json!({"controlRevision": 9}));
    assert_eq!(sender.prepare(&later).await, StatusCode::ACCEPTED);
    assert_eq!(sender.inquire(&body).await, StatusCode::ACCEPTED);
    assert_eq!(
        evidence(&banking, &body).await,
        ["NO_ANSWER", "STILL_PROCESSING"]
    );
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(banking.database.pool())
        .await
        .unwrap();
    assert_eq!(sender.prepare(&later).await, StatusCode::ACCEPTED);

    assert_eq!(sender.asked(), 1);
    assert_eq!(attempts(&banking).await, [(key_of(&body), account, PRICE)]);
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1-processing")]);
    assert_eq!(
        evidence(&banking, &body).await,
        ["NO_ANSWER", "STILL_PROCESSING", "LANDED"]
    );
    assert_eq!(
        queued(&banking).await,
        [(key_of(&body), "MOVEMENT".to_owned(), None)]
    );
}

#[tokio::test]
async fn the_same_batch_asked_again_with_other_terms_is_refused_and_keeps_its_account() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    sender.ledger(Ledger::Refuses);
    assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
    let next = register(&banking, "100-2").await;
    assert_ne!(next, 1);
    sender.ledger(Ledger::Grants);

    for changes in [
        json!({"amount": PRICE + 1}),
        json!({"merchantId": "2"}),
        json!({"controlIncarnation": Uuid::new_v4().to_string()}),
    ] {
        assert_eq!(
            sender.prepare(&with(&body, &changes)).await,
            StatusCode::CONFLICT,
            "{changes}"
        );
    }
    for changes in [
        json!({"accountId": next.to_string()}),
        json!({"attemptKey": key_of(&body)}),
        json!({"batchId": Uuid::new_v4().to_string()}),
        json!({"batchId": body["batchId"].as_str().unwrap().to_uppercase()}),
        json!({"merchantId": "01"}),
        json!({"amount": PRICE.to_string()}),
        json!({"currency": "USD"}),
        json!({"controlIncarnation": Uuid::nil().to_string()}),
        json!({"controlRevision": 0}),
    ] {
        assert_eq!(
            sender.prepare(&with(&body, &changes)).await,
            StatusCode::BAD_REQUEST,
            "{changes}"
        );
    }
    assert_eq!(sender.asked(), 1);
    assert_eq!(paid_to(&banking).await, []);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(attempts(&banking).await, [(key_of(&body), 1, PRICE)]);
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
    for changes in [json!({"amount": PRICE + 1}), json!({"merchantId": "2"})] {
        assert_eq!(
            sender.prepare(&with(&body, &changes)).await,
            StatusCode::CONFLICT
        );
    }
    assert_eq!(paid_to(&banking).await.len(), 1);
}

#[tokio::test]
async fn a_refused_grant_still_asks_the_bank_about_a_batch_another_instance_sent_meanwhile() {
    let banking = registered().await;
    register(&banking, "100-1-processing").await;
    let gate = Arc::new(Barrier::new(2));
    let stopped = Sender::gated(&banking, gate.clone()).await;
    stopped.ledger(Ledger::Refuses);
    let granted = Sender::start(&banking).await;
    let body = batch(PRICE);
    let sent_meanwhile = async {
        gate.wait().await;
        assert_eq!(granted.prepare(&body).await, StatusCode::ACCEPTED);
        assert_eq!(evidence(&banking, &body).await, ["NO_ANSWER"]);
        gate.wait().await;
    };

    let (status, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(stopped.prepare(&body), sent_meanwhile)
    })
    .await
    .unwrap();

    assert_eq!(
        evidence(&banking, &body).await,
        ["NO_ANSWER", "STILL_PROCESSING"]
    );
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!((stopped.asked(), granted.asked()), (1, 1));
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1-processing")]);
}

#[tokio::test]
async fn a_batch_refused_during_a_stop_leaves_once_after_the_stop_ended() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    sender.ledger(Ledger::Refuses);
    for _ in 0..3 {
        assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
    }
    assert_eq!(sender.asked(), 3);
    assert_eq!(paid_to(&banking).await, []);

    sender.ledger(Ledger::Grants);
    let resumed = with(&body, &json!({"controlRevision": 6}));
    for _ in 0..3 {
        assert_eq!(sender.prepare(&resumed).await, StatusCode::ACCEPTED);
    }

    assert_eq!(sender.asked(), 4);
    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
}

#[tokio::test]
async fn an_account_the_bank_refused_gets_no_later_batch_until_another_is_registered() {
    for code in ["account-suspended", "no-such-account", "holder-mismatch"] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let number = format!("100-1-refused-{code}");
        let refusing = register(&banking, "100-1-of-a-merchant").await;
        sqlx::query("UPDATE registered_bank_account SET bank_account_number = $2 WHERE registered_bank_account_id = $1")
            .bind(refusing)
            .bind(&number)
            .execute(banking.database.pool())
            .await
            .unwrap();
        let refused = batch(PRICE);
        assert_eq!(sender.prepare(&refused).await, StatusCode::ACCEPTED);
        assert_eq!(evidence(&banking, &refused).await, ["REFUSED"]);
        assert_eq!(
            queued(&banking).await,
            [(key_of(&refused), "REFUSAL".to_owned(), Some(true))]
        );

        let next = batch(2 * PRICE);
        assert_eq!(sender.prepare(&next).await, StatusCode::CONFLICT);
        assert_eq!(sender.asked(), 1);
        assert_eq!(
            attempts(&banking).await,
            [(key_of(&refused), refusing, PRICE)]
        );

        let another = register(&banking, "100-3").await;
        assert_eq!(sender.prepare(&next).await, StatusCode::ACCEPTED);
        assert_eq!(sender.prepare(&refused).await, StatusCode::ACCEPTED);
        assert_eq!(
            attempts(&banking).await,
            [
                (key_of(&refused), refusing, PRICE),
                (key_of(&next), another, 2 * PRICE)
            ]
        );
        assert_eq!(
            paid_to(&banking).await,
            [paid(&refused, &number), paid(&next, "100-3")]
        );
    }
}

async fn numbered(banking: &support::Banking, account: i64, number: &str) {
    sqlx::query("UPDATE registered_bank_account SET bank_account_number = $2 WHERE registered_bank_account_id = $1")
        .bind(account)
        .bind(number)
        .execute(banking.database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_account_the_bank_refused_is_paid_again_only_after_a_batch_was_paid_to_another_account()
{
    for (other, paid_meanwhile) in [
        ("100-3", true),
        ("100-3-refused-bank-error", false),
        ("", false),
    ] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let healed = "100-1-of-a-merchant";
        let refusing = register(&banking, healed).await;
        numbered(&banking, refusing, "100-1-refused-account-suspended").await;
        let refused = batch(PRICE);
        assert_eq!(sender.prepare(&refused).await, StatusCode::ACCEPTED);
        numbered(&banking, refusing, healed).await;
        let between = batch(PRICE);
        if !other.is_empty() {
            register(&banking, other).await;
            assert_eq!(sender.prepare(&between).await, StatusCode::ACCEPTED);
        }
        assert_eq!(register(&banking, healed).await, refusing, "{other}");

        let back = batch(2 * PRICE);
        let answer = sender.prepare(&back).await;

        let sent_back: Vec<_> = paid_to(&banking)
            .await
            .into_iter()
            .filter(|(key, _, _)| *key == key_of(&back))
            .collect();
        if paid_meanwhile {
            assert_eq!(answer, StatusCode::ACCEPTED, "{other}");
            assert_eq!(sent_back, [paid(&back, healed)], "{other}");
        } else {
            assert_eq!(answer, StatusCode::CONFLICT, "{other}");
            assert_eq!(sent_back, [], "{other}");
        }
    }
}

#[tokio::test]
async fn a_refusal_that_is_not_of_the_account_leaves_the_account_to_the_next_batch() {
    for code in ["limit-exceeded", "bank-error", "other"] {
        let banking = registered().await;
        let sender = Sender::start(&banking).await;
        let number = format!("100-1-refused-{code}");
        let account = register(&banking, &number).await;
        let refused = batch(PRICE);
        assert_eq!(sender.prepare(&refused).await, StatusCode::ACCEPTED);
        assert_eq!(
            queued(&banking).await,
            [(key_of(&refused), "REFUSAL".to_owned(), Some(false))]
        );

        let next = batch(PRICE);
        assert_eq!(sender.prepare(&next).await, StatusCode::ACCEPTED);

        assert_eq!(attempts(&banking).await.len(), 2);
        assert_eq!(attempts(&banking).await[1].1, account);
    }
}

const OF_THE_RELEASE_BEFORE: &str = "SELECT string_agg(kept, E'\\n' ORDER BY kept) FROM (
     SELECT to_jsonb(t)::text AS kept FROM payout_attempt t
     UNION ALL SELECT to_jsonb(t)::text FROM bank_evidence t
     UNION ALL SELECT to_jsonb(t)::text FROM payout_movement_delivery t
     UNION ALL SELECT to_jsonb(t)::text FROM payout_cancellation_delivery t
     UNION ALL SELECT to_jsonb(t)::text FROM bank_transfer t) of_before";

#[tokio::test]
async fn attempts_of_the_release_before_and_batches_do_not_read_each_other() {
    let banking = registered().await;
    sqlx::raw_sql(
        "INSERT INTO payout_attempt (payment_id, attempt_key, merchant_id, account_id, amount, currency,
                                     control_incarnation, control_revision, obligation_revision)
         VALUES (10, 'settlement-10', 1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3),
                (11, 'settlement-11', 1, 1, 5000, 'KRW', gen_random_uuid(), 4, 3);
         INSERT INTO bank_evidence (attempt_key, answer, refusal_code)
         VALUES ('settlement-10', 'REFUSED', 'ACCOUNT_SUSPENDED'), ('settlement-11', 'LANDED', NULL);
         INSERT INTO payout_movement_delivery (attempt_key) VALUES ('settlement-11');
         INSERT INTO bank_transfer (request_id, amount, requested_at, status)
         VALUES ('settlement-12', 5000, now(), 'SUCCEEDED')",
    )
    .execute(banking.database.pool())
    .await
    .unwrap();
    let kept = || {
        sqlx::query_scalar::<_, String>(OF_THE_RELEASE_BEFORE).fetch_one(banking.database.pool())
    };
    let before = kept().await.unwrap();
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);

    assert_eq!(sender.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(sender.inquire(&body).await, StatusCode::ACCEPTED);

    assert_eq!(paid_to(&banking).await, [paid(&body, "100-1")]);
    assert_eq!(attempts(&banking).await, [(key_of(&body), 1, PRICE)]);
    assert_eq!(
        queued(&banking).await,
        [(key_of(&body), "MOVEMENT".to_owned(), None)]
    );
    assert_eq!(kept().await.unwrap(), before);
}

#[tokio::test]
async fn a_batch_and_a_transfer_never_share_a_key() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let taken = batch(PRICE);
    let (status, _) = banking.transfer(&key_of(&taken), "771", "5000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sender.prepare(&taken).await, StatusCode::CONFLICT);
    assert_eq!(attempts(&banking).await, []);
    assert_eq!(sender.asked(), 0);

    let kept = batch(PRICE);
    sender.ledger(Ledger::Refuses);
    assert_eq!(sender.prepare(&kept).await, StatusCode::CONFLICT);
    let (status, _) = banking.transfer(&key_of(&kept), "771", "5000").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    for path in ["void", "inquire", "close-as-not-paid"] {
        let asked = json!({
            "requestId": key_of(&kept), "staff": "operator-kim",
            "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
            "reason": "Confirmed with the bank", "reference": "CALL-7",
        });
        let asked = if path == "close-as-not-paid" {
            asked
        } else {
            json!({"requestId": key_of(&kept)})
        };
        let (status, body) = banking
            .post_json(&format!("/banking/firmbanking/{path}"), &asked.to_string())
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path} {body}");
    }
    assert_eq!(banking.bank.inquired(&key_of(&kept)), 0);
    assert_eq!(banking.bank.cancels(&key_of(&kept)), 0);
    assert_eq!(banking.bank.sent(&key_of(&kept)), 0);
    assert!(banking.transfer_row(&key_of(&kept)).await.is_none());
}

#[tokio::test]
async fn a_batch_whose_key_an_older_transfer_holds_as_well_is_never_sent() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    sender.ledger(Ledger::Refuses);
    assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
    sqlx::query(
        "INSERT INTO bank_transfer (request_id, amount, requested_at, status)
         VALUES ($1, $2, now(), 'PENDING')",
    )
    .bind(key_of(&body))
    .bind(PRICE)
    .execute(banking.database.pool())
    .await
    .unwrap();
    sender.ledger(Ledger::Grants);

    for _ in 0..2 {
        assert_eq!(sender.prepare(&body).await, StatusCode::CONFLICT);
        assert_eq!(sender.inquire(&body).await, StatusCode::CONFLICT);
    }

    assert_eq!(sender.asked(), 1);
    assert_eq!(paid_to(&banking).await, []);
    assert_eq!(evidence(&banking, &body).await, [""; 0]);
    assert_eq!(queued(&banking).await, []);
}

#[tokio::test]
async fn only_payment_service_asks_and_only_where_the_sender_is_on() {
    let banking = registered().await;
    let sender = Sender::start(&banking).await;
    let body = batch(PRICE);
    let inquiry = json!({"batchId": body["batchId"]});
    for (path, body) in [(PREPARE, &body), (INQUIRE, &inquiry)] {
        assert_eq!(
            sender.post_as_remittance(path, body).await,
            StatusCode::FORBIDDEN
        );
        let (status, _) = banking.post_json(path, &body.to_string()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let allowed = jaypay_common::service_identity::callers()["banking-service"]
            .get(&format!("POST {path}"));
        assert_eq!(allowed.unwrap(), &["payment-service"]);
    }
    let declared = support::serve(routes(
        Client::new(
            banking.database.clone(),
            Metrics::default(),
            banking.members.start().await,
            support::business_zone(),
        )
        .unwrap(),
    ))
    .await;
    for (path, body) in [(PREPARE, &body), (INQUIRE, &inquiry)] {
        let answer = reqwest::Client::new()
            .post(format!("http://{declared}{path}"))
            .header("x-jaypay-service", "payment-service")
            .header("x-jaypay-service-proof", "PROVEN")
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(attempts(&banking).await, []);
    assert_eq!(sender.asked(), 0);
    assert_eq!(sender.inquire(&body).await, StatusCode::NOT_FOUND);
    for malformed in [
        json!({}),
        json!({"batchId": Uuid::new_v4().to_string()}),
        json!({"batchId": Uuid::nil().to_string()}),
        json!({"batchId": body["batchId"].as_str().unwrap().to_uppercase()}),
        json!({"batchId": key_of(&body)}),
        json!({"batchId": body["batchId"], "amount": PRICE}),
    ] {
        assert_eq!(
            sender.post(INQUIRE, &malformed).await,
            StatusCode::BAD_REQUEST,
            "{malformed}"
        );
    }
    for path in ["/banking/payouts/prepare", "/banking/payouts/inquire"] {
        assert_eq!(sender.post(path, &body).await, StatusCode::NOT_FOUND);
    }
}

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
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_banking-service"))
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
