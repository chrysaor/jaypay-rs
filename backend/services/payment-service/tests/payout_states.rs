mod support;

use std::sync::Arc;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, error};

const STAFF: &str = "operator-kim";
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const OTHER: (&str, &str) = ("otherbank", "200-2");

async fn merchant_with(service: &Payment, account: (&str, &str)) -> String {
    service.merchant_with_account(account.0, account.1).await
}

fn on(
    service: &Payment,
    account: (&str, &str),
    change: impl FnOnce(&mut support::jaypay::Ledger, String),
) {
    service
        .jaypay
        .with(|ledger| change(ledger, account.1.to_owned()));
}

async fn payout_of(service: &Payment, payment: i64) -> Value {
    sqlx::query_scalar(
        "SELECT to_jsonb(payout) || jsonb_build_object('attempt', payout_payment.attempt) FROM payout \
         JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
         WHERE payout_payment.payment_id = $1 ORDER BY payout_payment.attempt DESC LIMIT 1",
    )
    .bind(payment)
    .fetch_one(service.database.pool())
    .await
    .unwrap()
}

async fn status_of_payout(service: &Payment, payment: i64) -> String {
    payout_of(service, payment).await["payout_status"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn act(service: &Payment, path: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}{path}", service.service))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank confirmed it by phone", "reference": "BANK-STATEMENT-279"})),
        )
        .await
}

async fn act_on_payout(service: &Payment, payment: i64, action: &str) -> (StatusCode, Value) {
    let payout = payout_of(service, payment).await["payout_id"]
        .as_i64()
        .unwrap();
    act(service, &format!("/settlement/payouts/{payout}/{action}")).await
}

async fn actions(service: &Payment) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payment_id || ' ' || coalesce(payout_id::text, '-') || ' ' || action || ' ' || status_before || ' ' \
         || reason_code || ' ' || coalesce(reference, '-') || ' ' || staff FROM review_action ORDER BY action_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

async fn to_handle(service: &Payment, situation: &str) -> Option<String> {
    let _ = service.get("/settlement/unpaid-payments").await;
    let series = format!("jaypay_settlement_payouts_to_handle{{situation=\"{situation}\"}} ");
    service
        .metrics()
        .await
        .lines()
        .find_map(|line| line.strip_prefix(&series).map(str::to_owned))
}

async fn reason_of(service: &Payment, payment: i64) -> Option<String> {
    let (status, body) = service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|waiting| waiting["paymentId"] == payment)
        .map(|waiting| waiting["reason"].as_str().unwrap().to_owned())
}

async fn reconciles(service: &Payment) {
    service
        .payments
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();
    let (status, listed) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["mismatches"], json!([]), "{listed}");
}

async fn shift(service: &Payment, column: &str, payment: i64) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE payout SET {column} = {column} - interval '2 hours' WHERE payout_id = \
         (SELECT payout_id FROM payout_payment WHERE payment_id = $1 ORDER BY attempt DESC LIMIT 1)"
    )))
    .bind(payment)
    .execute(service.database.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn a_payout_whose_answer_was_lost_is_inquired_about_and_never_sent_again() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });

    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "UNCONFIRMED");
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
    service.settle().await;

    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(service.jaypay.inquired(), [format!("settlement-{one}")]);
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_payout_the_bank_still_processes_is_inquired_about_by_each_run_until_it_lands() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.processing_accounts.insert(account);
    });

    service.settle().await;
    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "PROCESSING");
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYOUT_PROCESSING")
    );
    reconciles(&service).await;
    assert_eq!(
        to_handle(&service, "PROCESSING_OVERDUE").await.as_deref(),
        Some("0")
    );
    shift(&service, "requested_at", one).await;
    assert_eq!(
        to_handle(&service, "PROCESSING_OVERDUE").await.as_deref(),
        Some("1")
    );

    service
        .jaypay
        .transfer_becomes(&format!("settlement-{one}"), "SUCCEEDED");
    service.settle().await;

    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        to_handle(&service, "PROCESSING_OVERDUE").await.as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_payout_the_bank_never_received_is_closed_and_a_new_attempt_lands_once() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.never_received_accounts.insert(account);
    });

    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.never_received_accounts.clear());
    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 NOT_SENT"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
}

#[tokio::test]
async fn a_payout_banking_service_refuses_because_the_old_sender_is_closed_stays_one_open_attempt()
{
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.old_payout_sender_closed = true);

    for _ in 0..4 {
        service.settle().await;
    }

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 UNCONFIRMED")]
    );
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYOUT_UNCONFIRMED")
    );
}

#[tokio::test]
async fn a_payout_the_bank_never_received_gets_one_more_attempt_that_the_closed_old_sender_refuses()
{
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.never_received_accounts.insert(account);
    });
    service.settle().await;
    service.jaypay.with(|ledger| {
        ledger.never_received_accounts.clear();
        ledger.old_payout_sender_closed = true;
    });

    for _ in 0..4 {
        service.settle().await;
    }

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 NOT_SENT"),
            format!("settlement-{one}-2 2 100-1 UNCONFIRMED")
        ]
    );
    assert_eq!(service.jaypay.landed(), 0);
    assert_eq!(service.status_of(one).await, "PAID");
}

#[tokio::test]
async fn a_refused_payout_keeps_the_refusal_of_the_bank_and_is_listed_with_it() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.refused_accounts.insert(account.clone());
        ledger
            .refusal_codes
            .insert(account, "LIMIT_EXCEEDED".to_owned());
    });

    service.settle().await;
    service.settle().await;

    let payout = payout_of(&service, one).await;
    assert_eq!(payout["payout_status"], "REFUSED");
    assert_eq!(payout["refusal_code"], "LIMIT_EXCEEDED");
    assert_eq!(
        payout["refusal_message"],
        "The bank refused: LIMIT_EXCEEDED"
    );
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    let (status, listed) = service.get("/settlement/payouts?status=REFUSED").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed["payouts"][0]["refusalCode"], "LIMIT_EXCEEDED",
        "{listed}"
    );
    assert_eq!(
        listed["payouts"][0]["refusalMessage"],
        "The bank refused: LIMIT_EXCEEDED"
    );
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYOUT_REFUSED")
    );
    reconciles(&service).await;
}

#[tokio::test]
async fn a_new_attempt_after_a_refusal_is_recorded_with_its_reason_and_lands_once() {
    let service = Arc::new(Payment::start().await);
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.refused_accounts.insert(account.clone());
        ledger
            .refusal_codes
            .insert(account, "BANK_ERROR".to_owned());
    });
    service.settle().await;
    let refused = payout_of(&service, one).await["payout_id"]
        .as_i64()
        .unwrap();
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.clear());

    let mut sent = Vec::new();
    for _ in 0..4 {
        let service = service.clone();
        sent.push(tokio::spawn(async move {
            act(
                &service,
                &format!("/settlement/payouts/{refused}/new-attempt"),
            )
            .await
        }));
    }
    let mut answers = Vec::new();
    for one in sent {
        answers.push(one.await.unwrap());
    }

    let accepted: Vec<&Value> = answers
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .map(|(_, body)| body)
        .collect();
    assert_eq!(accepted.len(), 1, "{answers:?}");
    assert_eq!(accepted[0]["attempt"], 2);
    assert!(
        answers
            .iter()
            .filter(|(status, _)| *status != StatusCode::OK)
            .all(|(status, body)| *status == StatusCode::CONFLICT
                && error(body) == "PAYOUT_NOT_WAITING"),
        "{answers:?}"
    );
    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 REFUSED"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} {refused} NEW_ATTEMPT REFUSED CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
}

#[tokio::test]
async fn a_refusal_whose_money_moved_is_settled_once_and_raises_its_flag_until_a_person_acknowledges_it()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.moved_despite_refusal.insert(account.clone());
        ledger
            .refusal_codes
            .insert(account, "HOLDER_MISMATCH".to_owned());
    });

    service.settle().await;
    service.settle().await;

    let payout = payout_of(&service, one).await;
    assert_eq!(payout["payout_status"], "PAID_DESPITE_REFUSAL");
    assert_eq!(payout["refusal_code"], "HOLDER_MISMATCH");
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts(), [one.to_string()]);
    assert_eq!(
        to_handle(&service, "PAID_DESPITE_REFUSAL").await.as_deref(),
        Some("1")
    );
    reconciles(&service).await;
    let (status, listed) = service
        .get("/settlement/payouts?status=PAID_DESPITE_REFUSAL")
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed["payouts"][0]["acknowledgedAt"],
        Value::Null,
        "{listed}"
    );

    let (status, acknowledged) = act_on_payout(&service, one, "acknowledge").await;
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert!(acknowledged["acknowledgedAt"].is_string(), "{acknowledged}");
    let (again, body) = act_on_payout(&service, one, "acknowledge").await;
    assert_eq!(again, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYOUT_NOT_WAITING");

    assert_eq!(
        to_handle(&service, "PAID_DESPITE_REFUSAL").await.as_deref(),
        Some("0")
    );
    let payout = payout["payout_id"].as_i64().unwrap();
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} {payout} ACKNOWLEDGE PAID_DESPITE_REFUSAL CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
}

#[tokio::test]
async fn a_payout_the_ledger_answers_with_other_facts_than_were_asked_is_held_and_not_sent() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.owed_recorded_over_the_asked = 1);

    service.settle().await;

    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
    assert_eq!(service.jaypay.asked_ids(), Vec::<String>::new());
}

async fn held_for_payout_reply(change: fn(&mut Value)) -> (Payment, i64) {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    service
        .jaypay
        .with(|ledger| ledger.change_payout_reply = Some(change));

    service.settle().await;

    assert!(service.jaypay.asked_ids().is_empty());
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("LEDGER_REFUSED")
    );
    (service, one)
}

#[tokio::test]
async fn matching_amounts_without_a_recorded_outcome_do_not_authorize_a_payout() {
    held_for_payout_reply(|reply| {
        reply.as_object_mut().unwrap().remove("recorded");
    })
    .await;
}

#[tokio::test]
async fn matching_owed_with_a_different_amount_does_not_authorize_a_payout() {
    held_for_payout_reply(|reply| {
        reply["amount"] = json!(reply["owed"].as_i64().unwrap() + 1);
    })
    .await;
}

#[tokio::test]
async fn a_new_payout_without_its_debit_request_id_is_held() {
    held_for_payout_reply(|reply| {
        reply.as_object_mut().unwrap().remove("debitRequestId");
    })
    .await;
}

#[tokio::test]
async fn a_different_payout_entry_is_refused_even_when_the_payment_id_matches() {
    held_for_payout_reply(|reply| {
        reply["entryKey"] = json!("payout:999999999999999999");
    })
    .await;
}

#[tokio::test]
async fn an_earlier_payout_with_no_proved_debit_can_still_be_settled_once() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    service.jaypay.with(|ledger| {
        ledger.change_payout_reply = Some(|reply| {
            reply["recorded"] = json!("BEFORE");
            reply["debitRequestId"] = Value::Null;
        });
    });

    service.settle().await;
    service.settle().await;

    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
}

#[tokio::test]
async fn an_incomplete_payout_reply_holds_the_payment_until_the_ledger_confirms_the_retry() {
    let (service, one) = held_for_payout_reply(|reply| {
        *reply = json!({"paymentId": reply["paymentId"]});
    })
    .await;
    service
        .jaypay
        .with(|ledger| ledger.change_payout_reply = None);
    let (status, settled) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["paymentStatus"], "SETTLED", "{settled}");
    service.settle().await;
    assert_eq!(reason_of(&service, one).await, None);
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
}

#[tokio::test]
async fn a_payment_the_ledger_refused_is_settled_again_by_a_person_once_the_cause_is_fixed() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    let two = service
        .paid(&merchant_with(&service, OTHER).await, 4825)
        .await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "PAYMENT_DEBIT_NOT_IN_LEDGER".to_owned())
    });
    service.settle().await;
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYMENT_DEBIT_NOT_IN_LEDGER")
    );
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());

    let (status, settled) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["paymentStatus"], "SETTLED", "{settled}");
    let (not_held, body) = act(
        &service,
        &format!("/settlement/unpaid-payments/{two}/settle-again"),
    )
    .await;
    assert_eq!(not_held, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYMENT_NOT_HELD_BY_THE_LEDGER");

    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        service.jaypay.landed_on(ACCOUNT.1),
        [format!("settlement-{one}")]
    );
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} - SETTLE_AGAIN PAYMENT_DEBIT_NOT_IN_LEDGER CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
}

#[tokio::test]
async fn a_payout_the_ledger_cannot_post_is_held_and_left_out_of_the_runs_until_a_person_settles_it_again()
 {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.insert(merchant.clone()));

    service.settle().await;
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.payouts_not_postable.clear());
    service.settle().await;
    let tried = service.jaypay.payout_records().len();
    let held = reason_of(&service, one).await;
    let (status, settled) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;

    assert_eq!(tried, 1);
    assert_eq!(held.as_deref(), Some("ENTRY_NOT_POSTABLE"));
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["paymentStatus"], "SETTLED", "{settled}");
    assert_eq!(
        service.jaypay.landed_on(ACCOUNT.1),
        [format!("settlement-{one}")]
    );
}

async fn unanswered(account: (&str, &str)) -> (Payment, i64) {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, account).await, 9700)
        .await;
    on(&service, account, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service.settle().await;
    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "UNCONFIRMED");
    assert!(payout_of(&service, one).await["unanswered_since"].is_string());
    shift(&service, "unanswered_since", one).await;
    service.settle().await;
    (service, one)
}

#[tokio::test]
async fn a_payout_whose_inquiries_do_not_reach_the_bank_for_too_long_needs_review() {
    let (service, one) = unanswered(ACCOUNT).await;

    assert_eq!(status_of_payout(&service, one).await, "NEEDS_REVIEW");
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYOUT_NEEDS_REVIEW")
    );
    reconciles(&service).await;
    assert_eq!(
        to_handle(&service, "NEEDS_REVIEW").await.as_deref(),
        Some("1")
    );
    assert_eq!(service.jaypay.asked_ids().len(), 1);

    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
    service.settle().await;

    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        to_handle(&service, "NEEDS_REVIEW").await.as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_person_closes_a_payout_that_needs_review_as_paid_with_evidence_and_the_payment_is_settled()
 {
    let (service, one) = unanswered(ACCOUNT).await;

    let (status, closed) = act_on_payout(&service, one, "close-as-paid").await;

    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["payoutStatus"], "CLOSED_AS_PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
    assert_eq!(service.jaypay.confirmed_payouts(), [one.to_string()]);
    let payout = payout_of(&service, one).await["payout_id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        actions(&service).await,
        [format!(
            "{one} {payout} CLOSE_AS_PAID NEEDS_REVIEW CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
        )]
    );
    service.settle().await;
    assert_eq!(service.jaypay.asked_ids().len(), 1);
}

#[tokio::test]
async fn a_payout_closed_as_not_paid_without_the_bank_gets_no_new_attempt_until_the_bank_says_it_did_not_pay()
 {
    let (service, one) = unanswered(ACCOUNT).await;
    pending_at_the_bank(&service);
    service
        .jaypay
        .with(|ledger| ledger.inquiries_unanswered = true);

    let (status, closed) = act_on_payout(&service, one, "close-as-not-paid").await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["payoutStatus"], "CLOSED_AS_NOT_PAID");
    assert_eq!(closed["outcome"], "CLOSED_WITHOUT_THE_BANK");
    assert_eq!(
        service.jaypay.with(|ledger| ledger.voids.clone()),
        [
            format!("void settlement-{one}"),
            format!("close-as-not-paid settlement-{one}")
        ]
    );
    reconciles(&service).await;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = false;
    });
    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 CLOSED_AS_NOT_PAID")]
    );
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(
        reason_of(&service, one).await.as_deref(),
        Some("PAYOUT_CLOSED_WITHOUT_THE_BANK")
    );
    assert_eq!(service.status_of(one).await, "PAID");

    the_bank_ends(&service, one, "", "FAILED");
    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 CLOSED_AS_NOT_PAID"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
}

#[tokio::test]
async fn a_payout_closed_without_the_bank_that_the_bank_pays_runs_later_is_paid_once() {
    let (service, one) = closed_without_the_bank().await;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = false;
    });
    service.settle().await;
    service.settle().await;
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);

    the_bank_ends(&service, one, "", "SUCCEEDED");
    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 CLOSED_BUT_PAID")]
    );
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
}

#[tokio::test]
async fn the_merchant_reads_that_a_payout_closed_without_the_bank_waits_and_is_not_sent_again() {
    let (service, one) = closed_without_the_bank().await;
    let merchant: i64 =
        sqlx::query_scalar("SELECT franchise_id FROM payment WHERE payment_id = $1")
            .bind(one)
            .fetch_one(service.database.pool())
            .await
            .unwrap();

    let (status, listed) = service
        .send(
            service
                .client()
                .get(format!("{}/merchants/{merchant}/payouts", service.service)),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed["payouts"][0]["payoutStatus"], "CLOSED_AS_NOT_PAID",
        "{listed}"
    );
    assert_eq!(
        listed["payouts"][0]["notPaidReason"], "PAYOUT_CLOSED_WITHOUT_THE_BANK",
        "{listed}"
    );
}

#[tokio::test]
async fn a_payout_closed_without_the_bank_that_the_bank_pays_during_a_stop_is_settled_during_it() {
    let (service, one) = closed_without_the_bank().await;
    stop_payouts(&service).await;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = false;
    });
    the_bank_ends(&service, one, "", "SUCCEEDED");

    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 CLOSED_BUT_PAID")]
    );
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.landed(), 1);
}

#[tokio::test]
async fn a_run_leaves_the_rest_of_the_open_payouts_to_a_later_run_once_the_inquiries_nobody_answered_took_too_long()
 {
    let service = Payment::start_with(
        support::Postgres::start().await,
        payment_service::Policy {
            payouts: payment_service::application::PayoutPolicy {
                unanswered_inquiries: std::time::Duration::from_nanos(1),
                ..support::test_policy().payouts
            },
            ..support::test_policy()
        },
    )
    .await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let payments = [
        service.paid(&merchant, 9700).await,
        service.paid(&merchant, 9700).await,
        service.paid(&merchant, 9700).await,
    ];
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service
        .jaypay
        .with(|ledger| ledger.inquiries_unanswered = true);
    service.settle().await;
    for payment in payments {
        assert_eq!(status_of_payout(&service, payment).await, "UNCONFIRMED");
    }
    let inquired_before = service.jaypay.inquired().len();

    payment_service::settle_once(&service.payments, &service.gauges).await;

    assert_eq!(service.jaypay.inquired().len(), inquired_before + 1);
    assert_eq!(service.jaypay.asked_ids().len(), payments.len());
    assert!(
        service
            .metrics()
            .await
            .contains(r#"jaypay_settlement_runs_total{outcome="PAYOUTS_LEFT_TO_A_LATER_RUN"} 1"#)
    );
}

#[tokio::test]
async fn a_run_leaves_the_rest_of_the_payouts_the_ledger_did_not_confirm_to_a_later_run_and_still_asks_the_bank()
 {
    let service = Payment::start_with(
        support::Postgres::start().await,
        payment_service::Policy {
            payouts: payment_service::application::PayoutPolicy {
                unanswered_confirmations: std::time::Duration::from_nanos(1),
                ..support::test_policy().payouts
            },
            ..support::test_policy()
        },
    )
    .await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let paid = [
        service.paid(&merchant, 9700).await,
        service.paid(&merchant, 9700).await,
    ];
    let lose_the_confirmations = || {
        service.jaypay.with(|ledger| {
            ledger
                .confirmations_lost
                .extend(paid.map(|payment| payment.to_string()));
        })
    };
    lose_the_confirmations();
    service.settle().await;
    let open = service.paid(&merchant, 9700).await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    lose_the_confirmations();
    service.settle().await;
    assert_eq!(status_of_payout(&service, open).await, "UNCONFIRMED");
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());
    stop_payouts(&service).await;
    lose_the_confirmations();
    let confirmed_before = service.jaypay.confirmed_payouts().len();

    service.settle().await;

    assert_eq!(service.status_of(open).await, "SETTLED");
    assert_eq!(
        service.jaypay.confirmed_payouts().len(),
        confirmed_before + 1
    );
}

async fn stop_payouts(service: &Payment) {
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/settlement/payout-stop", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .json(&service.naming_the_stop(json!({"reasonCode": "OTHER", "reason": "The payouts are looked at", "reference": "CASE-728"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn lift_the_stop(service: &Payment) {
    let lift = service
        .naming_the_block(json!({"reasonCode": "OTHER", "reason": "The payouts were looked at", "reference": "CASE-728"}))
        .await;
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/settlement/payout-stop/lift", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .json(&lift),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_payout_whose_answer_was_lost_is_asked_about_and_settled_while_the_payouts_are_stopped() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "UNCONFIRMED");
    let two = service.paid(&merchant, 9700).await;
    stop_payouts(&service).await;
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());

    service.settle().await;

    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(service.jaypay.inquired(), [format!("settlement-{one}")]);
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.status_of(two).await, "PAID");
}

#[tokio::test]
async fn a_payout_found_paid_during_a_stop_whose_confirmation_was_lost_is_settled_by_the_next_run_of_the_stop()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service.settle().await;
    stop_payouts(&service).await;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.confirmations_lost.insert(one.to_string());
    });

    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "PAID");
    service.settle().await;

    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.inquired(), [format!("settlement-{one}")]);
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
}

#[tokio::test]
async fn an_inquiry_sends_nothing_when_the_bank_holds_no_transfer_and_the_run_that_may_pay_sends_it_under_the_same_id()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "UNCONFIRMED");
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.transfers.clear();
    });
    stop_payouts(&service).await;

    service.settle().await;
    service.settle().await;

    assert_eq!(service.jaypay.inquired().len(), 2);
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);
    assert_eq!(status_of_payout(&service, one).await, "UNCONFIRMED");
    assert_eq!(service.jaypay.landed(), 0);

    lift_the_stop(&service).await;
    service.settle().await;

    assert_eq!(
        service.jaypay.asked_ids(),
        [format!("settlement-{one}"), format!("settlement-{one}")]
    );
    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 PAID")]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
}

#[tokio::test]
async fn a_payout_the_bank_never_received_while_the_payouts_were_stopped_gets_its_new_attempt_after_the_lift()
 {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.silent_accounts.insert(account);
    });
    service.settle().await;
    stop_payouts(&service).await;
    the_bank_ends(&service, one, "", "NEVER_RECEIVED");

    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 NOT_SENT")]
    );
    assert_eq!(service.jaypay.asked_ids(), [format!("settlement-{one}")]);

    lift_the_stop(&service).await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 NOT_SENT"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 1);
}

fn pending_at_the_bank(service: &Payment) {
    service.jaypay.with(|ledger| {
        for (_, status) in ledger.transfers.values_mut() {
            *status = "PENDING".to_owned();
        }
    });
}

#[tokio::test]
async fn closing_a_payout_as_not_paid_cancels_its_transfer_when_the_bank_answers_the_cancel() {
    let (service, one) = unanswered(ACCOUNT).await;
    pending_at_the_bank(&service);
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = true;
    });

    let (status, closed) = act_on_payout(&service, one, "close-as-not-paid").await;

    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["payoutStatus"], "CLOSED_AS_NOT_PAID");
    assert_eq!(closed["outcome"], "BANK_VOIDED");
    assert_eq!(
        service.jaypay.with(|ledger| ledger.voids.clone()),
        [format!("void settlement-{one}")]
    );
    service
        .jaypay
        .with(|ledger| ledger.inquiries_unanswered = false);
    let inquired_before = service.jaypay.inquired().len();
    service.settle().await;
    service.settle().await;
    assert!(
        !service.jaypay.inquired()[inquired_before..].contains(&format!("settlement-{one}")),
        "{:?}",
        service.jaypay.inquired()
    );
    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 CLOSED_AS_NOT_PAID"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
}

#[tokio::test]
async fn a_close_as_not_paid_follows_the_bank_when_the_cancel_finds_the_money_moved() {
    let (service, one) = unanswered(ACCOUNT).await;
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = true;
    });

    let (status, body) = act_on_payout(&service, one, "close-as-not-paid").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "BANK_ANSWERED");
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert!(actions(&service).await.is_empty());
    reconciles(&service).await;
}

#[tokio::test]
async fn a_payout_is_not_closed_as_not_paid_while_banking_service_cannot_cancel_its_transfer() {
    let (service, one) = unanswered(ACCOUNT).await;
    pending_at_the_bank(&service);
    service.jaypay.with(|ledger| {
        ledger.inquiries_unanswered = true;
        ledger.voids_failing = true;
    });

    let (status, body) = act_on_payout(&service, one, "close-as-not-paid").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(error(&body), "TRANSFER_NOT_CANCELLED");
    assert_eq!(status_of_payout(&service, one).await, "NEEDS_REVIEW");
    assert!(actions(&service).await.is_empty());
}

async fn closed_without_the_bank() -> (Payment, i64) {
    let (service, one) = unanswered(ACCOUNT).await;
    pending_at_the_bank(&service);
    let (status, closed) = act_on_payout(&service, one, "close-as-not-paid").await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(closed["outcome"], "CLOSED_WITHOUT_THE_BANK", "{closed}");
    (service, one)
}

async fn a_new_attempt_as_0_20_sent_it(service: &Payment, payment: i64) {
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = false;
    });
    for without_the_bank in [false, true] {
        sqlx::query(
            "UPDATE payout SET closed_without_the_bank = $2 WHERE payout_id = \
             (SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = 1)",
        )
        .bind(payment)
        .bind(without_the_bank)
        .execute(service.database.pool())
        .await
        .unwrap();
        if !without_the_bank {
            service.settle().await;
        }
    }
}

fn the_bank_ends(service: &Payment, payment: i64, attempt: &str, status: &str) {
    service.jaypay.with(|ledger| {
        ledger.silent_accounts.clear();
        ledger.inquiries_unanswered = false;
        ledger
            .transfers
            .get_mut(&format!("settlement-{payment}{attempt}"))
            .unwrap()
            .1 = status.to_owned();
    });
}

async fn outcomes(service: &Payment) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT action || ' ' || coalesce(outcome, '-') FROM review_action ORDER BY action_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_payout_closed_without_the_bank_that_the_bank_pays_later_settles_the_payment_and_sends_no_new_attempt()
 {
    let (service, one) = closed_without_the_bank().await;
    the_bank_ends(&service, one, "", "SUCCEEDED");

    service.settle().await;
    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [format!("settlement-{one} 1 100-1 CLOSED_BUT_PAID")]
    );
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(service.jaypay.confirmed_payouts(), [one.to_string()]);
    assert_eq!(reason_of(&service, one).await, None);
    reconciles(&service).await;
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("1")
    );
    let (status, listed) = service
        .get("/settlement/payouts?status=CLOSED_BUT_PAID")
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["payouts"][0]["paymentId"], one, "{listed}");
    assert_eq!(
        listed["payouts"][0]["acknowledgedAt"],
        Value::Null,
        "{listed}"
    );
    let inquired = service.jaypay.inquired().len();
    service.settle().await;
    assert_eq!(service.jaypay.inquired().len(), inquired);

    let (status, acknowledged) = act_on_payout(&service, one, "acknowledge-closed-but-paid").await;
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert!(acknowledged["acknowledgedAt"].is_string(), "{acknowledged}");
    let (again, body) = act_on_payout(&service, one, "acknowledge-closed-but-paid").await;
    assert_eq!(again, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYOUT_NOT_WAITING");
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("0")
    );
    let payout = payout_of(&service, one).await["payout_id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        actions(&service).await,
        [
            format!(
                "{one} {payout} CLOSE_AS_NOT_PAID NEEDS_REVIEW CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
            ),
            format!(
                "{one} {payout} ACKNOWLEDGE_CLOSED_BUT_PAID CLOSED_BUT_PAID CONFIRMED_WITH_THE_OTHER_SIDE BANK-STATEMENT-279 {STAFF}"
            )
        ]
    );
    assert_eq!(
        outcomes(&service).await,
        [
            "CLOSE_AS_NOT_PAID CLOSED_WITHOUT_THE_BANK",
            "ACKNOWLEDGE_CLOSED_BUT_PAID -"
        ]
    );
}

#[tokio::test]
async fn a_payout_closed_without_the_bank_that_the_bank_pays_after_a_new_attempt_landed_is_named_and_holds_the_merchant()
 {
    let (service, one) = closed_without_the_bank().await;
    a_new_attempt_as_0_20_sent_it(&service, one).await;
    assert_eq!(service.status_of(one).await, "SETTLED");
    reconciles(&service).await;
    the_bank_ends(&service, one, "", "SUCCEEDED");

    service.settle().await;

    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 CLOSED_BUT_PAID"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.jaypay.landed(), 2);
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("1")
    );
    let merchant = service
        .payments
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(merchant.mismatches.len(), 1, "{merchant:?}");
    assert_eq!(
        merchant.mismatches[0].mismatch.equation.as_str(),
        "SETTLED_PAYOUTS",
        "{merchant:?}"
    );
    let payee = payout_of(&service, one).await["merchant_id"]
        .as_i64()
        .unwrap();
    let two = service.paid(&payee.to_string(), 9700).await;
    service.settle().await;
    assert_eq!(
        reason_of(&service, two).await.as_deref(),
        Some("MERCHANT_NOT_RECONCILED")
    );
    assert_eq!(service.jaypay.landed(), 2);

    let first = sqlx::query_scalar::<_, i64>(
        "SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = 1",
    )
    .bind(one)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    let (status, body) = act(
        &service,
        &format!("/settlement/payouts/{first}/acknowledge-closed-but-paid"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    reconciles(&service).await;
    service.settle().await;
    assert_eq!(service.status_of(two).await, "SETTLED");
}

#[tokio::test]
async fn a_payout_closed_without_the_bank_is_asked_about_until_the_bank_says_it_never_sent_it() {
    let (service, one) = closed_without_the_bank().await;
    the_bank_ends(&service, one, "", "FAILED");

    service.settle().await;
    service.settle().await;
    let inquired = service.jaypay.inquired().len();
    service.settle().await;

    assert!(
        service.jaypay.inquired()[..inquired].contains(&format!("settlement-{one}")),
        "{:?}",
        service.jaypay.inquired()
    );
    assert_eq!(service.jaypay.inquired().len(), inquired);
    assert_eq!(
        service.payouts().await,
        [
            format!("settlement-{one} 1 100-1 CLOSED_AS_NOT_PAID"),
            format!("settlement-{one}-2 2 100-1 PAID")
        ]
    );
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("0")
    );
    reconciles(&service).await;
}

async fn paid_twice() -> (Payment, i64, i64) {
    let (service, one) = closed_without_the_bank().await;
    a_new_attempt_as_0_20_sent_it(&service, one).await;
    the_bank_ends(&service, one, "", "SUCCEEDED");
    let first = sqlx::query_scalar::<_, i64>(
        "SELECT payout_id FROM payout_payment WHERE payment_id = $1 AND attempt = 1",
    )
    .bind(one)
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    (service, one, first)
}

#[tokio::test]
async fn a_payout_paid_twice_is_a_claim_on_the_merchant_in_the_ledger_once_and_acknowledging_it_marks_it_recovered()
 {
    let (service, one, first) = paid_twice().await;
    service.jaypay.with(|ledger| ledger.claims_lost = 1);

    service.settle().await;
    assert!(service.jaypay.with(|ledger| ledger.claims.is_empty()));
    service.settle().await;
    service.settle().await;

    let merchant = payout_of(&service, one).await["merchant_id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        service.jaypay.with(|ledger| ledger.claims.clone()),
        [json!({
            "requestId": format!("settlement-{one}"),
            "paymentId": one.to_string(),
            "merchantId": merchant.to_string(),
            "amount": 9700
        })]
    );
    service.jaypay.with(|ledger| ledger.recoveries_lost = 1);
    let path = format!("/settlement/payouts/{first}/acknowledge-closed-but-paid");

    let (lost, body) = act(&service, &path).await;

    assert_eq!(lost, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("1")
    );
    let (status, body) = act(&service, &path).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let recoveries = service.jaypay.with(|ledger| ledger.recoveries.clone());
    assert_eq!(recoveries.len(), 1, "{recoveries:?}");
    assert_eq!(
        (
            &recoveries[0]["requestId"],
            &recoveries[0]["staff"],
            &recoveries[0]["reference"]
        ),
        (
            &json!(format!("settlement-{one}")),
            &json!(STAFF),
            &json!("BANK-STATEMENT-279")
        ),
        "{recoveries:?}"
    );
    let acknowledged: bool =
        sqlx::query_scalar("SELECT acknowledged_at IS NOT NULL FROM payout WHERE payout_id = $1")
            .bind(first)
            .fetch_one(service.database.pool())
            .await
            .unwrap();
    assert!(acknowledged);
}

#[tokio::test]
async fn a_payout_the_bank_paid_once_after_its_close_is_no_claim_and_acknowledging_it_asks_the_ledger_nothing()
 {
    let (service, one) = closed_without_the_bank().await;
    the_bank_ends(&service, one, "", "SUCCEEDED");
    service.settle().await;
    service.settle().await;
    let payout = payout_of(&service, one).await["payout_id"]
        .as_i64()
        .unwrap();

    let (status, body) = act(
        &service,
        &format!("/settlement/payouts/{payout}/acknowledge-closed-but-paid"),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        service
            .jaypay
            .with(|ledger| ledger.claims.is_empty() && ledger.recoveries.is_empty())
    );
}

#[tokio::test]
async fn acknowledging_a_payout_closed_but_paid_needs_the_reference_of_the_evidence() {
    let (service, one) = closed_without_the_bank().await;
    the_bank_ends(&service, one, "", "SUCCEEDED");
    service.settle().await;
    let payout = payout_of(&service, one).await["payout_id"]
        .as_i64()
        .unwrap();

    let (status, body) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/payouts/{payout}/acknowledge-closed-but-paid",
                    service.service
                ))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank paid it late"})),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(error(&body), "REVIEW_REFERENCE_REQUIRED");
    assert_eq!(
        to_handle(&service, "CLOSED_BUT_PAID").await.as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn a_close_follows_the_bank_when_it_answers_the_inquiry_made_before_it() {
    let (service, one) = unanswered(ACCOUNT).await;
    service.jaypay.with(|ledger| ledger.silent_accounts.clear());

    let (status, body) = act_on_payout(&service, one, "close-as-not-paid").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "BANK_ANSWERED");
    assert_eq!(status_of_payout(&service, one).await, "PAID");
    assert_eq!(service.status_of(one).await, "SETTLED");
    assert!(actions(&service).await.is_empty());
}

#[tokio::test]
async fn only_a_payout_in_the_state_an_action_is_for_takes_it() {
    let service = Payment::start().await;
    let one = service
        .paid(&merchant_with(&service, ACCOUNT).await, 9700)
        .await;
    service.settle().await;

    for action in [
        "new-attempt",
        "acknowledge",
        "acknowledge-closed-but-paid",
        "close-as-paid",
        "close-as-not-paid",
    ] {
        let (status, body) = act_on_payout(&service, one, action).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action} {body}");
        assert_eq!(error(&body), "PAYOUT_NOT_WAITING", "{action}");
    }
    let (status, body) = service
        .send(
            service
                .client()
                .post(format!(
                    "{}/settlement/payouts/1/close-as-paid",
                    service.service
                ))
                .json(&json!({"reasonCode": "OTHER", "reason": "no staff header"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(actions(&service).await.is_empty());
}

#[tokio::test]
async fn the_payouts_of_every_state_can_be_listed() {
    let service = Payment::start().await;

    for status in [
        "UNCONFIRMED",
        "PROCESSING",
        "PAID",
        "NOT_SENT",
        "REFUSED",
        "PAID_DESPITE_REFUSAL",
        "NEEDS_REVIEW",
        "CLOSED_AS_PAID",
        "CLOSED_AS_NOT_PAID",
        "CLOSED_BUT_PAID",
    ] {
        let (answered, body) = service
            .get(&format!("/settlement/payouts?status={status}"))
            .await;
        assert_eq!(answered, StatusCode::OK, "{status} {body}");
    }
}

async fn held_by_the_reconciliation(service: &Payment, merchant: &str) {
    service.jaypay.shifts_the_ledger_of(merchant, [-1, 0, 0]);
    service
        .payments
        .reconcile_merchants()
        .await
        .unwrap()
        .unwrap();
    let (status, listed) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["mismatches"][0]["merchantId"], merchant, "{listed}");
}

#[tokio::test]
async fn a_merchant_the_reconciliation_holds_gets_no_new_attempt() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    on(&service, ACCOUNT, |ledger, account| {
        ledger.refused_accounts.insert(account);
    });
    service.settle().await;
    assert_eq!(status_of_payout(&service, one).await, "REFUSED");
    service
        .jaypay
        .with(|ledger| ledger.refused_accounts.clear());
    held_by_the_reconciliation(&service, &merchant).await;

    let (status, body) = act_on_payout(&service, one, "new-attempt").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYOUT_NOT_WAITING");
    assert_eq!(service.jaypay.asked_ids().len(), 1);
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(actions(&service).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_merchant_the_reconciliation_holds_is_not_settled_again() {
    let service = Payment::start().await;
    let merchant = merchant_with(&service, ACCOUNT).await;
    let one = service.paid(&merchant, 9700).await;
    service.jaypay.with(|ledger| {
        ledger
            .ledger_refusing_with
            .insert(merchant.clone(), "PAYMENT_DEBIT_NOT_IN_LEDGER".to_owned())
    });
    service.settle().await;
    service
        .jaypay
        .with(|ledger| ledger.ledger_refusing_with.clear());
    held_by_the_reconciliation(&service, &merchant).await;

    let (status, body) = act(
        &service,
        &format!("/settlement/unpaid-payments/{one}/settle-again"),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error(&body), "PAYMENT_NOT_HELD_BY_THE_LEDGER");
    assert_eq!(service.jaypay.landed_on(ACCOUNT.1), Vec::<String>::new());
    assert_eq!(service.status_of(one).await, "PAID");
    assert_eq!(actions(&service).await, Vec::<String>::new());
}
