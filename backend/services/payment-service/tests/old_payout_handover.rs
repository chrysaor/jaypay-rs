mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::metrics::Gauge;
use payment_service::{
    adapter::{
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        persistence::PgStore,
    },
    application::{PayoutBatches, Payouts},
    domain::{BankAccount, MembershipId, PayoutAttempt, Reason, ReasonCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use support::{
    Payment,
    handovers::{RUN, asking, closed, hand_over, hand_over_in, kept},
    logged,
};
use time::{Date, Month};

const SENT: i64 = 970;

fn store(service: &Payment) -> PgStore {
    PgStore::new(
        service.database.clone(),
        Gauge::default(),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
    )
}

async fn execute(service: &Payment, sql: &'static str, payment: i64) {
    sqlx::query(sql)
        .bind(payment)
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn refused_once_by_the_old_sender(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    execute(
        service,
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
           payout_fee = fee, payout_quote = 1, payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    execute(
        service,
        "WITH sent AS (INSERT INTO payout (amount, merchant_id, requested_at, request_id, \
             bank_account_number, bank_name, payout_status) \
           SELECT payout_owed, franchise_id, now(), 'settlement-' || payment_id, '100-1', 'jaybank', 'REFUSED' \
           FROM payment WHERE payment_id = $1 RETURNING payout_id) \
         INSERT INTO payout_payment (payout_id, payment_id, attempt) SELECT payout_id, $1, 1 FROM sent",
        payment,
    )
    .await;
    payment
}

const ASKED: &str = "INSERT INTO old_payout_handover \
       (payment_id, run_id, sent, attempts, staff, reason_code, reason) \
     SELECT payment_id, gen_random_uuid(), payout_owed, ARRAY['settlement-' || payment_id], \
            'operator-kim', 'CUTOVER', 'Every attempt was proved not sent' \
     FROM payment WHERE payment_id = $1";

async fn started_amount_due(service: &Payment, merchant: &str) -> Option<i64> {
    let day = Date::from_calendar_date(2027, Month::January, 18).unwrap();
    let zone = BusinessZone::named("Asia/Tokyo").unwrap();
    store(service)
        .merchants_due(day, &zone)
        .await
        .unwrap()
        .into_iter()
        .find(|due| due.merchant.as_str() == merchant)
        .map(|due| due.started_amount)
}

#[tokio::test]
async fn a_payout_with_attempts_goes_into_a_batch_only_by_the_mark_its_handover_writes() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(
        &service,
        "INSERT INTO payout_preparation (payment_id) VALUES ($1)",
        payment,
    )
    .await;
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    execute(&service, ASKED, payment).await;
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    execute(
        &service,
        "UPDATE old_payout_handover SET handed_over_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    execute(
        &service,
        "UPDATE payout_preparation SET batch_source = 'HANDOVER' WHERE payment_id = $1",
        payment,
    )
    .await;
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
}

#[tokio::test]
async fn a_run_of_the_batches_beside_a_handover_takes_the_payout_only_once_the_ledger_took_it() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let mut payments = Vec::new();
    for _ in 0..6 {
        payments.push(refused_once_by_the_old_sender(&service, &merchant).await);
    }
    closed(&service);
    let reading = store(&service);
    let database = service.database.clone();
    let handed_over = Arc::new(AtomicBool::new(false));
    let run = {
        let (merchant, handed_over) = (merchant.clone(), Arc::clone(&handed_over));
        tokio::spawn(async move {
            let day = Date::from_calendar_date(2027, Month::January, 18).unwrap();
            let zone = BusinessZone::named("Asia/Tokyo").unwrap();
            let mut reads = 0;
            loop {
                let ended = handed_over.load(Ordering::SeqCst);
                let due = reading
                    .merchants_due(day, &zone)
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|due| due.merchant.as_str() == merchant)
                    .map_or(0, |due| due.started_amount);
                let (taken, marked, torn): (i64, i64, i64) = sqlx::query_as(
                    "SELECT count(*) FILTER (WHERE handover.handed_over_at IS NOT NULL), \
                            count(*) FILTER (WHERE started.batch_source = 'HANDOVER'), \
                            count(*) FILTER (WHERE (handover.handed_over_at IS NOT NULL) \
                                                   <> (started.batch_source IS NOT NULL)) \
                     FROM old_payout_handover handover \
                     LEFT JOIN payout_preparation started USING (payment_id)",
                )
                .fetch_one(database.pool())
                .await
                .unwrap();
                assert_eq!(torn, 0);
                assert_eq!(taken, marked);
                assert!(due <= taken * SENT, "{due} is due and {taken} were taken");
                reads += 1;
                if ended {
                    return (reads, due);
                }
            }
        })
    };

    for payment in &payments {
        let (status, answer) = hand_over(&service, *payment).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["decision"], "HANDED_OVER", "{answer}");
    }
    handed_over.store(true, Ordering::SeqCst);
    let (reads, due) = run.await.unwrap();

    assert!(reads > 0);
    assert_eq!(due, 6 * SENT);
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        6
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation WHERE batch_source = 'HANDOVER'")
            .await,
        6
    );
}

#[tokio::test]
async fn the_old_sender_makes_no_new_attempt_for_a_payout_whose_handover_was_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let free = refused_once_by_the_old_sender(&service, &merchant).await;
    let asked = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(&service, ASKED, asked).await;
    let store = store(&service);
    let second = |payment_id| PayoutAttempt {
        payment_id,
        attempt: 2,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: "100-2".to_owned(),
        },
    };
    let merchant = MembershipId::parse(&merchant).unwrap();

    let (_, _, claimed) = store
        .attempt(&second(free), &merchant, SENT)
        .await
        .unwrap()
        .unwrap();
    assert!(claimed);
    let (last, _, claimed) = store
        .attempt(&second(asked), &merchant, SENT)
        .await
        .unwrap()
        .unwrap();
    assert!(!claimed);
    assert_eq!(last.attempt, 1);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        1
    );
}

#[tokio::test]
async fn the_staff_start_no_new_attempt_for_a_payout_whose_handover_was_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let free = refused_once_by_the_old_sender(&service, &merchant).await;
    let asked = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(&service, ASKED, asked).await;
    let store = store(&service);
    let reason = Reason {
        code: ReasonCode::Other,
        note: "The account was corrected".to_owned(),
        reference: None,
        staff: "operator-kim".to_owned(),
    };
    let refused = |payment: i64| {
        let pool = service.database.pool().clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = 1",
            )
            .bind(payment)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let started = store
        .note_new_attempt(refused(free).await, &reason)
        .await
        .unwrap();
    assert!(started.is_some());
    let started = store
        .note_new_attempt(refused(asked).await, &reason)
        .await
        .unwrap();
    assert!(started.is_none());
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        1
    );
}

const ANOTHER_RUN: &str = "0198f6a0-0000-7000-8000-000000000002";

fn asked_of_the_ledger(service: &Payment) -> Vec<Value> {
    service.jaypay.with(|ledger| ledger.handovers.clone())
}

#[tokio::test]
async fn a_payout_the_bank_proves_not_sent_is_handed_over_once_and_then_goes_into_a_batch() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    closed(&service);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "decision": "HANDED_OVER",
            "paymentId": payment.to_string(),
            "runId": RUN,
            "handedOverAt": "2027-01-18T01:02:03Z",
        })
    );
    assert_eq!(
        kept(&service, payment).await.as_deref(),
        Some("HANDED_OVER")
    );
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
    assert_eq!(
        asked_of_the_ledger(&service),
        [json!({
            "runId": RUN,
            "paymentId": payment.to_string(),
            "merchantId": merchant,
            "sent": SENT,
            "currency": "KRW",
            "attempts": [format!("settlement-{payment}")],
            "staff": "admin-kim",
            "reasonCode": "SYSTEM_FAULT",
            "reason": "The old sender is replaced by the batches",
            "reference": "CUTOVER-1073",
        })]
    );
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.old_transfers_asked.clone()),
        [[format!("settlement-{payment}")]]
    );

    let (status, again) = hand_over(&service, payment).await;
    assert_eq!((status, &again), (StatusCode::OK, &answer));
    assert_eq!(asked_of_the_ledger(&service).len(), 1);
}

#[tokio::test]
async fn nothing_is_kept_or_asked_for_a_payout_that_is_not_to_hand_over() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    closed(&service);
    let paid = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(
        &service,
        "UPDATE payout SET payout_status = 'PAID' WHERE payout_id = \
           (SELECT payout_id FROM payout_payment WHERE payment_id = $1)",
        paid,
    )
    .await;
    let not_proved = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(
        &service,
        "UPDATE payout SET payout_status = 'UNCONFIRMED' WHERE payout_id = \
           (SELECT payout_id FROM payout_payment WHERE payment_id = $1)",
        not_proved,
    )
    .await;

    for (payment, verdict) in [
        (paid, "ENDS_THE_OLD_WAY"),
        (not_proved, "ATTEMPT_NOT_PROVED"),
    ] {
        let (status, answer) = hand_over(&service, payment).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"], "OLD_PAYOUT_NOT_TO_HAND_OVER", "{answer}");
        assert_eq!(answer["verdict"], verdict, "{answer}");
        assert_eq!(kept(&service, payment).await, None);
    }
    let (status, answer) = hand_over(&service, i64::MAX).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert!(asked_of_the_ledger(&service).is_empty());
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.old_transfers_asked.is_empty())
    );
}

#[tokio::test]
async fn a_handover_the_bank_does_not_prove_yet_stays_asked_and_is_finished_by_the_same_request() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["decision"].as_str(), answer["waitsFor"].as_str()),
        (Some("ASKED"), Some("OLD_SENDER_NOT_CLOSED"))
    );
    closed(&service);
    service
        .jaypay
        .with(|ledger| ledger.old_transfers_unanswered = true);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["waitsFor"], "BANKING_NOT_ANSWERED", "{answer}");
    service.jaypay.with(|ledger| {
        ledger.old_transfers_unanswered = false;
        ledger
            .old_transfers_proved
            .insert(format!("settlement-{payment}"), "NOTHING");
    });
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["waitsFor"], "TRANSFER_NOT_PROVED", "{answer}");
    assert_eq!(kept(&service, payment).await.as_deref(), Some("ASKED"));
    assert!(asked_of_the_ledger(&service).is_empty());
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    let (status, answer) = hand_over_in(&service, payment, ANOTHER_RUN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "OLD_PAYOUT_HANDOVER_OF_ANOTHER_RUN");
    assert_eq!(answer["runId"], RUN);

    service
        .jaypay
        .with(|ledger| ledger.old_transfers_proved.clear());
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "HANDED_OVER", "{answer}");
}

#[tokio::test]
async fn a_transfer_the_bank_says_moved_ends_the_handover_as_refused_before_the_ledger_is_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    closed(&service);
    service.jaypay.with(|ledger| {
        ledger
            .old_transfers_proved
            .insert(format!("settlement-{payment}"), "MOVED");
    });

    for _ in 0..2 {
        let (status, answer) = hand_over(&service, payment).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer,
            json!({
                "decision": "REFUSED",
                "paymentId": payment.to_string(),
                "runId": RUN,
                "reason": "OLD_TRANSFER_MOVED",
            })
        );
    }
    assert_eq!(
        kept(&service, payment).await.as_deref(),
        Some("OLD_TRANSFER_MOVED")
    );
    assert!(asked_of_the_ledger(&service).is_empty());
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.old_transfers_asked.len()),
        1
    );
    assert_eq!(started_amount_due(&service, &merchant).await, None);
}

#[tokio::test]
async fn a_refusal_about_the_payout_ends_the_handover_and_one_about_the_stop_or_no_answer_does_not()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let waits = refused_once_by_the_old_sender(&service, &merchant).await;
    let ends = refused_once_by_the_old_sender(&service, &merchant).await;
    closed(&service);
    let refusing = |reason: &str| (200, json!({ "decision": "REFUSED", "reason": reason }));
    service.jaypay.with(|ledger| {
        ledger.handover_answers.extend([
            refusing("PAYOUTS_NOT_STOPPED"),
            (503, json!({})),
            (
                200,
                json!({ "decision": "HANDED_OVER", "runId": ANOTHER_RUN,
                          "handedOverAt": "2027-01-18T01:02:03Z" }),
            ),
            refusing("A_REASON_THIS_VERSION_DOES_NOT_KNOW"),
        ]);
    });

    for waits_for in [
        "PAYOUTS_NOT_STOPPED",
        "LEDGER_NOT_ANSWERED",
        "LEDGER_NOT_ANSWERED",
        "A_REASON_THIS_VERSION_DOES_NOT_KNOW",
    ] {
        let (status, answer) = hand_over(&service, waits).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            (answer["decision"].as_str(), answer["waitsFor"].as_str()),
            (Some("ASKED"), Some(waits_for))
        );
        assert_eq!(kept(&service, waits).await.as_deref(), Some("ASKED"));
    }
    let sent = asked_of_the_ledger(&service);
    assert_eq!(sent.len(), 4);
    assert!(sent.iter().all(|asked| asked == &sent[0]));
    let (_, answer) = hand_over(&service, waits).await;
    assert_eq!(answer["decision"], "HANDED_OVER", "{answer}");

    service.jaypay.with(|ledger| {
        ledger
            .handover_answers
            .push_back(refusing("PAYOUT_DIFFERS"))
    });
    for _ in 0..2 {
        let (status, answer) = hand_over(&service, ends).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            (answer["decision"].as_str(), answer["reason"].as_str()),
            (Some("REFUSED"), Some("PAYOUT_DIFFERS"))
        );
    }
    assert_eq!(
        kept(&service, ends).await.as_deref(),
        Some("PAYOUT_DIFFERS")
    );
    assert_eq!(asked_of_the_ledger(&service).len(), 6);
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
}

#[tokio::test]
async fn only_an_admin_of_the_settlement_site_hands_a_payout_over_and_names_a_run_and_a_reason() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    closed(&service);
    let body = json!({
        "runId": RUN, "reasonCode": "SYSTEM_FAULT",
        "reason": "The old sender is replaced by the batches",
    });

    let (status, _) = service
        .send_once(asking(&service, payment, "manager-kim", "settlement-manager").json(&body))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for wrong in [
        json!({ "reasonCode": "SYSTEM_FAULT", "reason": "No run" }),
        json!({ "runId": "not-a-run", "reasonCode": "SYSTEM_FAULT", "reason": "A run that is no UUID" }),
        json!({ "runId": "00000000-0000-0000-0000-000000000000", "reasonCode": "SYSTEM_FAULT", "reason": "A run without a number" }),
        json!({ "runId": RUN }),
    ] {
        let (status, answer) = service
            .send_once(asking(&service, payment, "admin-kim", "settlement-admin").json(&wrong))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }
    assert_eq!(kept(&service, payment).await, None);
    assert!(asked_of_the_ledger(&service).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_attempt_of_the_staff_that_waited_for_the_handover_to_be_asked_is_not_started() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    let payout: i64 =
        sqlx::query_scalar("SELECT payout_id FROM payout_payment WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    let mut asking = service.database.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payment WHERE payment_id = $1 FOR UPDATE")
        .bind(payment)
        .execute(&mut *asking)
        .await
        .unwrap();
    let store = store(&service);
    let started = tokio::spawn(async move {
        let reason = Reason {
            code: ReasonCode::Other,
            note: "The account was corrected".to_owned(),
            reference: None,
            staff: "operator-kim".to_owned(),
        };
        store.note_new_attempt(payout, &reason).await.unwrap()
    });
    while service
        .count(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
             AND query LIKE '%FROM payment WHERE payment_id = $1 FOR UPDATE%' \
             AND pid <> pg_backend_pid()",
        )
        .await
        == 0
    {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    sqlx::query(ASKED)
        .bind(payment)
        .execute(&mut *asking)
        .await
        .unwrap();
    asking.commit().await.unwrap();

    assert!(started.await.unwrap().is_none());
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment WHERE attempt = 2")
            .await,
        0
    );
}

async fn quoted_but_never_tried(service: &Payment, merchant: &str) -> i64 {
    let payment = service.paid(merchant, SENT).await;
    execute(
        service,
        "UPDATE payment SET payout_started_at = now(), payout_owed = payout, payout_offset = 0, \
           payout_fee = fee, payout_quote = 1 WHERE payment_id = $1",
        payment,
    )
    .await;
    payment
}

fn the_ledger_says(service: &Payment, nothing: bool, closed: bool, stopped: bool) {
    service.jaypay.with(|ledger| {
        ledger.recorded_answers.push_back((
            200,
            json!({
                "paymentId": "0", "nothingRecorded": nothing,
                "singleGrantsClosed": closed, "payoutsStopped": stopped,
            }),
        ));
    });
}

#[tokio::test]
async fn a_payout_the_old_sender_never_tried_is_raised_for_the_batches_when_the_ledger_and_the_bank_hold_nothing()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = quoted_but_never_tried(&service, &merchant).await;
    closed(&service);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], "RAISED", "{answer}");
    assert_eq!(answer["paymentId"], payment.to_string());
    assert_eq!(answer["runId"], RUN);
    assert!(answer["raisedAt"].is_string(), "{answer}");
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE payout_posted_at IS NOT NULL")
            .await,
        0
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM old_payout_handover WHERE attempts = '{}' AND sent = 970")
            .await,
        1
    );
    assert!(asked_of_the_ledger(&service).is_empty());
    service.jaypay.with(|ledger| {
        assert_eq!(
            ledger.old_transfers_asked,
            [[format!("settlement-{payment}")]]
        );
        assert_eq!(
            ledger.recorded_asked,
            [(payment.to_string(), merchant.clone())]
        );
    });

    let (status, again) = hand_over(&service, payment).await;
    assert_eq!((status, &again), (StatusCode::OK, &answer));
    assert_eq!(service.jaypay.with(|ledger| ledger.recorded_asked.len()), 1);
}

#[tokio::test]
async fn a_payout_that_an_offset_takes_whole_and_nobody_recorded_is_raised_and_asked_of_the_ledger_again()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = quoted_but_never_tried(&service, &merchant).await;
    execute(
        &service,
        "UPDATE payment SET payout_offset = payout_owed WHERE payment_id = $1",
        payment,
    )
    .await;
    closed(&service);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], "RAISED", "{answer}");

    let of = MembershipId::parse(&merchant).unwrap();
    let asked_again: Vec<i64> = store(&service)
        .payouts_to_ask_again(&of, 0, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|payment| payment.id)
        .collect();
    assert_eq!(asked_again, [payment]);
    assert!(asked_of_the_ledger(&service).is_empty());
}

#[tokio::test]
async fn a_payout_with_attempts_and_nothing_to_send_is_not_handed_over() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = refused_once_by_the_old_sender(&service, &merchant).await;
    execute(
        &service,
        "UPDATE payment SET payout_offset = payout_owed WHERE payment_id = $1",
        payment,
    )
    .await;
    closed(&service);

    let (status, answer) = hand_over(&service, payment).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        answer["verdict"], "NOT_A_PAYOUT_OF_THE_OLD_SENDER",
        "{answer}"
    );
    assert_eq!(kept(&service, payment).await, None);
}

#[tokio::test]
async fn a_raise_waits_while_the_payouts_are_not_stopped_or_the_ledger_does_not_answer() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = quoted_but_never_tried(&service, &merchant).await;

    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(
        (answer["decision"].as_str(), answer["waitsFor"].as_str()),
        (Some("ASKED"), Some("OLD_SENDER_NOT_CLOSED")),
        "{answer}"
    );
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.recorded_asked.is_empty())
    );
    closed(&service);
    the_ledger_says(&service, true, false, true);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["waitsFor"], "SINGLE_GRANTS_NOT_CLOSED", "{answer}");
    the_ledger_says(&service, true, true, false);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["waitsFor"], "PAYOUTS_NOT_STOPPED", "{answer}");
    service.jaypay.with(|ledger| {
        ledger
            .recorded_answers
            .push_back((503, json!({"error": "INTERNAL_SERVER_ERROR"})));
        ledger
            .recorded_answers
            .push_back((200, json!({"paymentId": "0"})));
    });
    for _ in 0..2 {
        let (_, answer) = hand_over(&service, payment).await;
        assert_eq!(answer["waitsFor"], "LEDGER_NOT_ANSWERED", "{answer}");
    }
    assert_eq!(kept(&service, payment).await.as_deref(), Some("ASKED"));
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "RAISED", "{answer}");
}

#[tokio::test]
async fn a_raise_ends_as_refused_when_the_ledger_holds_something_or_the_bank_says_that_money_moved()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let held = quoted_but_never_tried(&service, &merchant).await;
    let moved = quoted_but_never_tried(&service, &merchant).await;
    closed(&service);
    service.jaypay.with(|ledger| {
        ledger
            .old_transfers_proved
            .insert(format!("settlement-{moved}"), "MOVED");
    });
    the_ledger_says(&service, false, true, true);

    let (status, answer) = hand_over(&service, held).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["decision"].as_str(), answer["reason"].as_str()),
        (Some("REFUSED"), Some("LEDGER_HOLDS_THE_PAYOUT")),
        "{answer}"
    );
    let (_, answer) = hand_over(&service, moved).await;
    assert_eq!(answer["reason"], "OLD_TRANSFER_MOVED", "{answer}");
    assert_eq!(service.jaypay.with(|ledger| ledger.recorded_asked.len()), 1);
    assert_eq!(started_amount_due(&service, &merchant).await, None);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        0
    );
}

async fn recorded_but_never_tried(service: &Payment, merchant: &str) -> i64 {
    let payment = quoted_but_never_tried(service, merchant).await;
    execute(
        service,
        "UPDATE payment SET payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    payment
}

async fn recorded_and_taken_whole_by_an_offset(service: &Payment, merchant: &str) -> i64 {
    let payment = recorded_but_never_tried(service, merchant).await;
    execute(
        service,
        "UPDATE payment SET payout_offset = payout_owed WHERE payment_id = $1",
        payment,
    )
    .await;
    payment
}

async fn status_of(service: &Payment, payment: i64) -> String {
    sqlx::query_scalar("SELECT payment_status FROM payment WHERE payment_id = $1")
        .bind(payment)
        .fetch_one(service.database.pool())
        .await
        .unwrap()
}

fn bank_was_asked(service: &Payment) -> usize {
    service
        .jaypay
        .with(|ledger| ledger.old_transfers_asked.len())
}

const SETTLEMENT_ENDED: [&str; 3] = [
    "SETTLEMENT_STARTED SUCCEEDED",
    "MERCHANT_PAID_OUT SUCCEEDED",
    "PAYMENT_SETTLED SUCCEEDED",
];

#[tokio::test]
async fn a_payout_the_ledger_recorded_and_the_old_sender_never_tried_is_handed_over_with_its_first_request_number()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_but_never_tried(&service, &merchant).await;
    closed(&service);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "decision": "HANDED_OVER",
            "paymentId": payment.to_string(),
            "runId": RUN,
            "handedOverAt": "2027-01-18T01:02:03Z",
        })
    );
    let first = format!("settlement-{payment}");
    let sent = asked_of_the_ledger(&service);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["attempts"], json!([first]));
    assert_eq!(sent[0]["sent"], SENT);
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.old_transfers_asked, [[first.clone()]]);
        assert!(ledger.recorded_asked.is_empty());
    });
    let attempts: Vec<String> =
        sqlx::query_scalar("SELECT attempts FROM old_payout_handover WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert_eq!(attempts, [first]);
    assert_eq!(started_amount_due(&service, &merchant).await, Some(SENT));
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        0
    );

    let (status, again) = hand_over(&service, payment).await;
    assert_eq!((status, &again), (StatusCode::OK, &answer));
    assert_eq!(asked_of_the_ledger(&service).len(), 1);
}

#[tokio::test]
async fn a_recorded_payout_without_an_attempt_waits_while_the_bank_does_not_answer_for_its_first_request_number()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_but_never_tried(&service, &merchant).await;
    closed(&service);
    service
        .jaypay
        .with(|ledger| ledger.old_transfers_unanswered = true);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["decision"].as_str(), answer["waitsFor"].as_str()),
        (Some("ASKED"), Some("BANKING_NOT_ANSWERED")),
        "{answer}"
    );
    assert_eq!(kept(&service, payment).await.as_deref(), Some("ASKED"));
    assert!(asked_of_the_ledger(&service).is_empty());
    assert_eq!(started_amount_due(&service, &merchant).await, None);

    service
        .jaypay
        .with(|ledger| ledger.old_transfers_unanswered = false);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "HANDED_OVER", "{answer}");
}

#[tokio::test]
async fn a_recorded_payout_without_an_attempt_is_refused_when_the_ledger_holds_a_grant_or_the_bank_says_that_money_moved()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let granted = recorded_but_never_tried(&service, &merchant).await;
    let moved = recorded_but_never_tried(&service, &merchant).await;
    closed(&service);
    service.jaypay.with(|ledger| {
        ledger.handover_answers.push_back((
            200,
            json!({ "decision": "REFUSED", "reason": "HAS_A_GRANT" }),
        ));
        ledger
            .old_transfers_proved
            .insert(format!("settlement-{moved}"), "MOVED");
    });

    let (status, answer) = hand_over(&service, granted).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["decision"].as_str(), answer["reason"].as_str()),
        (Some("REFUSED"), Some("HAS_A_GRANT")),
        "{answer}"
    );
    let (_, answer) = hand_over(&service, moved).await;
    assert_eq!(
        (answer["decision"].as_str(), answer["reason"].as_str()),
        (Some("REFUSED"), Some("OLD_TRANSFER_MOVED")),
        "{answer}"
    );
    assert_eq!(asked_of_the_ledger(&service).len(), 1);
    assert_eq!(started_amount_due(&service, &merchant).await, None);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        0
    );
}

#[tokio::test]
async fn the_old_sender_writes_no_first_attempt_for_a_recorded_payout_whose_handover_was_asked() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_but_never_tried(&service, &merchant).await;
    service
        .jaypay
        .with(|ledger| ledger.old_transfers_unanswered = true);
    closed(&service);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "ASKED", "{answer}");

    let first = PayoutAttempt {
        payment_id: payment,
        attempt: 1,
        account: BankAccount {
            bank_name: "jaybank".to_owned(),
            account_number: "100-1".to_owned(),
        },
    };
    let written = store(&service)
        .attempt(&first, &MembershipId::parse(&merchant).unwrap(), SENT)
        .await
        .unwrap();

    assert_eq!(written, None);
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        0
    );
}

#[tokio::test]
async fn the_old_sender_passes_over_a_payment_whose_handover_was_asked_and_pays_the_ones_after_it()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let asked = quoted_but_never_tried(&service, &merchant).await;
    let recorded = recorded_but_never_tried(&service, &merchant).await;
    let after = service.paid(&merchant, SENT).await;
    service
        .jaypay
        .with(|ledger| ledger.old_transfers_unanswered = true);
    for payment in [asked, recorded] {
        let (_, answer) = hand_over(&service, payment).await;
        assert_eq!(answer["decision"], "ASKED", "{answer}");
    }

    let (run, log) = logged(service.payments.settle_paid_payments()).await;

    assert_eq!(status_of(&service, after).await, "SETTLED", "{run:?}");
    assert!(run.is_ok(), "{run:?}");
    for payment in [asked, recorded] {
        assert_eq!(status_of(&service, payment).await, "PAID");
        assert!(
            log.lines().iter().any(|line| line.contains(&format!(
                "The payout of payment {payment} is not sent, because its handover from the old sender to the batches was asked"
            ))),
            "{:?}",
            log.lines()
        );
    }
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_payment JOIN payment USING (payment_id) WHERE payment_status = 'PAID'")
            .await,
        0
    );
    assert_eq!(service.jaypay.landed(), 1);
}

#[tokio::test]
async fn a_payout_that_sends_nothing_and_the_ledger_recorded_is_settled_once_without_a_request_to_the_bank()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    the_ledger_says(&service, false, false, false);

    let (status, answer) = hand_over(&service, payment).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], "SETTLED", "{answer}");
    assert_eq!(answer["paymentId"], payment.to_string());
    assert_eq!(answer["runId"], RUN);
    assert!(answer["settledAt"].is_string(), "{answer}");
    assert_eq!(status_of(&service, payment).await, "SETTLED");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE settled_at IS NOT NULL")
            .await,
        1
    );
    assert_eq!(
        service
            .count(
                "SELECT count(*) FROM old_payout_handover \
                 WHERE attempts = '{}' AND sent = 0 AND handed_over_at IS NOT NULL"
            )
            .await,
        1
    );
    assert_eq!(bank_was_asked(&service), 0);
    assert!(asked_of_the_ledger(&service).is_empty());
    assert_eq!(
        service.jaypay.with(|ledger| ledger.recorded_asked.clone()),
        [(payment.to_string(), merchant.clone())]
    );
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        0
    );
    assert_eq!(
        service.count("SELECT count(*) FROM payout_payment").await,
        0
    );
    let flow = format!("settlement-{payment}");
    assert_eq!(service.steps_and_outcomes(&flow), SETTLEMENT_ENDED);
}

#[tokio::test]
async fn the_same_request_for_a_settled_payout_gives_the_same_answer_and_tells_the_flow_again() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    the_ledger_says(&service, false, true, true);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "SETTLED", "{answer}");
    let settled_at: time::OffsetDateTime =
        sqlx::query_scalar("SELECT settled_at FROM payment WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(service.database.pool())
            .await
            .unwrap();

    let (status, again) = hand_over(&service, payment).await;

    assert_eq!((status, &again), (StatusCode::OK, &answer));
    assert_eq!(service.jaypay.with(|ledger| ledger.recorded_asked.len()), 1);
    let settled_again: time::OffsetDateTime =
        sqlx::query_scalar("SELECT settled_at FROM payment WHERE payment_id = $1")
            .bind(payment)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert_eq!(settled_again, settled_at);
    let flow = format!("settlement-{payment}");
    assert_eq!(
        service.steps_and_outcomes(&flow),
        [SETTLEMENT_ENDED, SETTLEMENT_ENDED].concat()
    );
    let (status, answer) = hand_over_in(&service, payment, ANOTHER_RUN).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "OLD_PAYOUT_HANDOVER_OF_ANOTHER_RUN");
}

#[tokio::test]
async fn a_payout_that_sends_nothing_stays_asked_while_the_ledger_is_not_read() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    service.jaypay.with(|ledger| {
        ledger
            .recorded_answers
            .push_back((503, json!({"error": "INTERNAL_SERVER_ERROR"})));
        ledger
            .recorded_answers
            .push_back((200, json!({"paymentId": "0"})));
    });

    for _ in 0..2 {
        let (status, answer) = hand_over(&service, payment).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            (answer["decision"].as_str(), answer["waitsFor"].as_str()),
            (Some("ASKED"), Some("LEDGER_NOT_ANSWERED")),
            "{answer}"
        );
        assert_eq!(status_of(&service, payment).await, "PAID");
        assert_eq!(kept(&service, payment).await.as_deref(), Some("ASKED"));
    }
    assert!(
        service
            .steps_and_outcomes(&format!("settlement-{payment}"))
            .is_empty()
    );

    the_ledger_says(&service, false, true, true);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "SETTLED", "{answer}");
    assert_eq!(bank_was_asked(&service), 0);
}

#[tokio::test]
async fn a_payout_that_sends_nothing_is_refused_when_the_ledger_holds_nothing_of_what_was_recorded()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    closed(&service);
    the_ledger_says(&service, true, true, true);

    for _ in 0..2 {
        let (status, answer) = hand_over(&service, payment).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer,
            json!({
                "decision": "REFUSED",
                "paymentId": payment.to_string(),
                "runId": RUN,
                "reason": "LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT",
            })
        );
    }
    assert_eq!(status_of(&service, payment).await, "PAID");
    assert_eq!(service.jaypay.with(|ledger| ledger.recorded_asked.len()), 1);
    assert_eq!(
        service
            .count("SELECT count(*) FROM payout_preparation")
            .await,
        0
    );
    assert!(
        service
            .steps_and_outcomes(&format!("settlement-{payment}"))
            .is_empty()
    );
}

#[tokio::test]
async fn a_payout_of_zero_that_was_raised_is_still_answered_as_raised_after_the_batches_settled_it()
{
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = quoted_but_never_tried(&service, &merchant).await;
    execute(
        &service,
        "UPDATE payment SET payout_offset = payout_owed WHERE payment_id = $1",
        payment,
    )
    .await;
    closed(&service);
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "RAISED", "{answer}");

    execute(
        &service,
        "UPDATE payment SET payout_posted_at = now() WHERE payment_id = $1",
        payment,
    )
    .await;
    assert!(
        store(&service)
            .settle_what_the_offset_took_whole(payment)
            .await
            .unwrap()
    );
    assert_eq!(status_of(&service, payment).await, "SETTLED");

    let (status, again) = hand_over(&service, payment).await;

    assert_eq!((status, &again), (StatusCode::OK, &answer));
    assert_eq!(service.jaypay.with(|ledger| ledger.recorded_asked.len()), 1);
    assert!(
        service
            .steps_and_outcomes(&format!("settlement-{payment}"))
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_requests_at_once_settle_a_payout_that_sends_nothing_once() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    the_ledger_says(&service, false, true, true);
    the_ledger_says(&service, false, true, true);

    let ((first_status, first), (second_status, second)) =
        tokio::join!(hand_over(&service, payment), hand_over(&service, payment));

    assert_eq!(first_status, StatusCode::OK, "{first}");
    assert_eq!(second_status, StatusCode::OK, "{second}");
    assert_eq!(first["decision"], "SETTLED", "{first}");
    assert_eq!(first, second);
    assert_eq!(status_of(&service, payment).await, "SETTLED");
    assert_eq!(
        service
            .count("SELECT count(*) FROM old_payout_handover WHERE handed_over_at IS NOT NULL")
            .await,
        1
    );
    assert_eq!(bank_was_asked(&service), 0);
}

#[tokio::test]
async fn a_handover_of_a_payout_that_sends_nothing_ends_as_settled_when_the_payment_was_settled_meanwhile()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let payment = recorded_and_taken_whole_by_an_offset(&service, &merchant).await;
    service.jaypay.with(|ledger| {
        ledger
            .recorded_answers
            .push_back((503, json!({"error": "INTERNAL_SERVER_ERROR"})));
    });
    let (_, answer) = hand_over(&service, payment).await;
    assert_eq!(answer["decision"], "ASKED", "{answer}");
    assert!(
        store(&service)
            .settle_what_the_offset_took_whole(payment)
            .await
            .unwrap()
    );
    the_ledger_says(&service, false, true, true);

    let (status, answer) = hand_over(&service, payment).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["decision"], "SETTLED", "{answer}");
    assert_eq!(
        kept(&service, payment).await.as_deref(),
        Some("HANDED_OVER")
    );
}
