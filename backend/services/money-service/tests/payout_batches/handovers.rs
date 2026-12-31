use money_service::adapter::payout_reservation::{Closing, close_single_grants};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::new_member;
use uuid::Uuid;

use super::{Batches, PRICE, Paid, support};

const HANDOVERS: &str = "/ledger/payout-batches/handovers";

impl Batches {
    pub(super) async fn recorded_the_old_way(&self, merchant: &str) -> Paid {
        let paid = self.paid(merchant, PRICE).await;
        let (status, answer) = self
            .money
            .send(
                self.money
                    .client()
                    .post(format!("{}/ledger/payouts", self.money.service))
                    .header("x-jaypay-service", "payment-service")
                    .json(&paid.body(PRICE, 0)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        paid
    }

    async fn single_grants_closed(&self) {
        close_single_grants(
            &self.money.database,
            &Closing {
                staff: "operator-kim",
                reason_code: "CUTOVER",
                reason: "The payouts leave in batches from now on",
                reference: Some("cutover-1073"),
                service: "payment-service",
            },
        )
        .await
        .unwrap();
    }

    pub(super) async fn stopped_after_the_closure(&self) {
        self.single_grants_closed().await;
        self.stop().await;
    }

    async fn hand_over(&self, body: &Value) -> (StatusCode, Value) {
        self.asked(HANDOVERS, body).await
    }

    async fn listed(&self, paid: &Paid) -> i64 {
        self.money
            .count(
                "SELECT count(*) FROM payout_batch_input WHERE payment_id = $1::bigint",
                &paid.payment_id,
            )
            .await
    }
}

fn asked(paid: &Paid, run: Uuid) -> Value {
    json!({
        "runId": run.to_string(), "paymentId": paid.payment_id, "merchantId": paid.merchant,
        "sent": PRICE, "currency": "KRW",
        "attempts": [format!("settlement-{}", paid.payment_id), format!("settlement-{}-2", paid.payment_id)],
        "staff": "operator-kim", "reasonCode": "CUTOVER",
        "reason": "Every attempt of the old sender was proved not sent",
        "reference": "cutover-1073",
    })
}

fn refused(answer: &(StatusCode, Value), reason: &str) {
    assert_eq!(answer.0, StatusCode::OK, "{}", answer.1);
    assert_eq!(
        answer.1,
        json!({"decision": "REFUSED", "reason": reason}),
        "{}",
        answer.1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_recorded_the_old_way_is_handed_over_once_while_the_payouts_are_stopped_and_leaves_in_a_batch()
 {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let merchant = new_member();
    let paid = batches.recorded_the_old_way(&merchant).await;
    let run = Uuid::now_v7();
    let body = asked(&paid, run);

    refused(&batches.hand_over(&body).await, "SINGLE_GRANTS_NOT_CLOSED");
    batches.single_grants_closed().await;
    refused(&batches.hand_over(&body).await, "PAYOUTS_NOT_STOPPED");
    assert_eq!(batches.listed(&paid).await, 0);

    batches.stop().await;
    let (status, first) = batches.hand_over(&body).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["decision"], "HANDED_OVER", "{first}");
    assert_eq!(first["runId"], run.to_string(), "{first}");
    assert!(first["handedOverAt"].is_string(), "{first}");
    assert_eq!(batches.listed(&paid).await, 1);
    let kept: (i64, i64, Vec<String>, String, String, Option<String>) = sqlx::query_as(
        "SELECT merchant_id, sent, attempts, staff, reason_code, reference FROM payout_handover \
         WHERE payment_id = $1",
    )
    .bind(paid.payment_id.parse::<i64>().unwrap())
    .fetch_one(batches.money.database.pool())
    .await
    .unwrap();
    assert_eq!(
        kept,
        (
            merchant.parse().unwrap(),
            PRICE,
            vec![
                format!("settlement-{}", paid.payment_id),
                format!("settlement-{}-2", paid.payment_id)
            ],
            "operator-kim".to_owned(),
            "CUTOVER".to_owned(),
            Some("cutover-1073".to_owned()),
        )
    );

    let again = batches.hand_over(&body).await;
    assert_eq!(again, (StatusCode::OK, first.clone()));
    let mut by_another_run = body.clone();
    by_another_run["runId"] = json!(Uuid::now_v7().to_string());
    refused(
        &batches.hand_over(&by_another_run).await,
        "HANDED_OVER_OTHERWISE",
    );
    let mut on_other_evidence = body.clone();
    on_other_evidence["attempts"] = json!([format!("settlement-{}", paid.payment_id)]);
    refused(
        &batches.hand_over(&on_other_evidence).await,
        "HANDED_OVER_OTHERWISE",
    );
    assert_eq!(batches.listed(&paid).await, 1);
    assert_eq!(
        batches
            .total("SELECT count(*)::bigint FROM payout_handover")
            .await,
        1
    );

    let (status, answer) = batches
        .money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({"paymentId": paid.payment_id, "requestId": format!("settlement-{}", paid.payment_id)})
                .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "PAYOUT_EVIDENCE_REQUIRED", "{answer}");

    batches.lift().await;
    let batch = batches.made(&merchant).await;
    assert_eq!(
        batches.items(&batch).await,
        vec![(paid.payment_id.clone(), PRICE)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_not_handed_over_when_the_ledger_does_not_hold_it_as_the_request_says() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let merchant = new_member();
    let paid = batches.recorded_the_old_way(&merchant).await;
    let for_a_batch = batches.recorded(&merchant, PRICE).await;
    let not_recorded = batches.paid(&merchant, PRICE).await;
    let held = batches.recorded_the_old_way(&merchant).await;
    let confirmed = batches.recorded_the_old_way(&merchant).await;
    let (status, answer) = batches
        .money
        .post_json(
            "/ledger/payouts/confirm",
            &json!({"paymentId": confirmed.payment_id, "requestId": format!("settlement-{}", confirmed.payment_id)})
                .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    batches
        .money
        .execute(&format!(
            "INSERT INTO payout_evidence_hold (payment_id, attempt_key, account_id, prior_grant) \
             VALUES ({0}, 'settlement-{0}', 41, false)",
            held.payment_id
        ))
        .await;
    let by_no_service = batches.paid(&merchant, PRICE).await;
    let (status, answer) = batches
        .money
        .post_json("/ledger/payouts", &by_no_service.body(PRICE, 0).to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    batches.stopped_after_the_closure().await;
    let run = Uuid::now_v7();

    refused(
        &batches.hand_over(&asked(&by_no_service, run)).await,
        "COMMAND_DIFFERS",
    );
    refused(
        &batches.hand_over(&asked(&not_recorded, run)).await,
        "NO_PAYOUT_RECORDED",
    );
    refused(
        &batches.hand_over(&asked(&for_a_batch, run)).await,
        "RECORDED_FOR_A_BATCH",
    );
    refused(&batches.hand_over(&asked(&held, run)).await, "HAS_A_GRANT");
    refused(&batches.hand_over(&asked(&confirmed, run)).await, "SETTLED");
    let mut another_amount = asked(&paid, run);
    another_amount["sent"] = json!(PRICE - 1);
    refused(&batches.hand_over(&another_amount).await, "PAYOUT_DIFFERS");
    let mut another_merchant = asked(&paid, run);
    another_merchant["merchantId"] = json!(new_member());
    refused(
        &batches.hand_over(&another_merchant).await,
        "PAYOUT_DIFFERS",
    );
    batches
        .money
        .execute("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    refused(
        &batches.hand_over(&asked(&paid, run)).await,
        "OF_ANOTHER_INCARNATION",
    );

    assert_eq!(
        batches
            .total("SELECT count(*)::bigint FROM payout_handover")
            .await,
        0
    );
    for payment in [&paid, &not_recorded, &held, &confirmed, &by_no_service] {
        assert_eq!(batches.listed(payment).await, 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_payment_service_hands_over_and_only_with_attempts_of_that_payment() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let merchant = new_member();
    let paid = batches.recorded_the_old_way(&merchant).await;
    batches.stopped_after_the_closure().await;
    let run = Uuid::now_v7();
    let body = asked(&paid, run);

    let (status, _) = batches
        .money
        .send_once(batches.post(&batches.banking, HANDOVERS, &body))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (field, value) in [
        ("attempts", json!([])),
        ("attempts", json!(["settlement-1-of-another"])),
        ("attempts", json!([format!("payout-{}", paid.payment_id)])),
        (
            "attempts",
            json!([
                format!("settlement-{}", paid.payment_id),
                format!("settlement-{}", paid.payment_id)
            ]),
        ),
        ("runId", json!("not-a-run")),
        ("currency", json!("USD")),
        ("sent", json!(0)),
        ("staff", json!(" ")),
        ("reason", json!("")),
        ("reasonCode", json!("")),
    ] {
        let mut wrong = body.clone();
        wrong[field] = value;
        let (status, answer) = batches.hand_over(&wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field} {answer}");
    }
    assert_eq!(batches.listed(&paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handover_and_a_confirmation_of_the_same_payout_never_both_succeed() {
    let batches = Batches::with_limits(PRICE * 10, PRICE * 10, PRICE * 10).await;
    let merchant = new_member();
    batches.stopped_after_the_closure().await;
    batches.lift().await;
    let mut payouts = Vec::new();
    for _ in 0..6 {
        payouts.push(batches.recorded_the_old_way(&merchant).await);
    }
    batches.stop().await;
    for paid in &payouts {
        let confirmation = json!({"paymentId": paid.payment_id, "requestId": format!("settlement-{}", paid.payment_id)})
            .to_string();
        let handover = asked(paid, Uuid::now_v7());
        let (handed, confirmed) = tokio::join!(
            batches.hand_over(&handover),
            batches
                .money
                .post_json("/ledger/payouts/confirm", &confirmation),
        );
        assert_eq!(handed.0, StatusCode::OK, "{}", handed.1);
        let handed_over = handed.1["decision"] == "HANDED_OVER";
        let was_confirmed = confirmed.0 == StatusCode::OK;
        assert!(handed_over != was_confirmed, "{} {}", handed.1, confirmed.1);
        if !handed_over {
            assert_eq!(handed.1["reason"], "SETTLED", "{}", handed.1);
        }
        assert_eq!(batches.listed(paid).await, i64::from(handed_over));
    }
}
