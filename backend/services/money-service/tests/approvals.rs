mod support;

use std::sync::Arc;

use money_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

use support::{Money, concurrently, new_request_id};

const KIM: &str = "operator-kim";
const LEE: &str = "operator-lee";
const PARK: &str = "operator-park";
const CHOI: &str = "admin-choi";

async fn by(money: &Money, staff: &str, path: &str, body: Value) -> (StatusCode, Value) {
    money
        .send(
            money
                .client()
                .post(format!("{}{path}", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-staff", staff)
                .body(body.to_string()),
        )
        .await
}

fn moved(member: &str, amount: i64) -> Value {
    json!({
        "lines": [
            {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": amount},
            {"accountType": "WALLET", "accountOwner": member, "amount": -amount},
        ],
        "incident": "INC-7",
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The wallet row was changed by hand",
        "reference": "ticket 7",
    })
}

async fn propose(money: &Money, staff: &str, member: &str, amount: i64) -> (StatusCode, Value) {
    by(money, staff, "/ledger/adjustments", moved(member, amount)).await
}

fn decision(reference: Option<&str>) -> Value {
    let mut body = json!({"reasonCode": "OTHER", "reason": "Checked the evidence"});
    if let Some(reference) = reference {
        body["reference"] = json!(reference);
    }
    body
}

async fn decide(money: &Money, staff: &str, id: &Value, step: &str) -> (StatusCode, Value) {
    by(
        money,
        staff,
        &format!("/money/approvals/{id}/{step}"),
        decision(None),
    )
    .await
}

async fn adjustments(money: &Money) -> i64 {
    money
        .count("SELECT count(*) FROM ledger_adjustment WHERE $1 = $1", "")
        .await
}

async fn transferred(money: &Money, sender: &str, amount: i64) -> String {
    let debit = format!("remittance-{}-decrease", new_request_id());
    let (status, body) = money
        .post_json(
            "/money/decrease",
            &json!({"requestId": debit, "targetMembershipId": sender, "amount": amount, "bankTransfer": true})
                .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    debit
}

async fn difference(money: &Money) -> (i64, i64) {
    let reconciled = money.reconciliation().await;
    (
        reconciled["difference"].as_i64().unwrap(),
        reconciled["mismatchedWalletCount"].as_i64().unwrap(),
    )
}

#[tokio::test]
async fn an_adjustment_for_a_wallet_row_changed_by_hand_brings_the_reconciliation_back_to_zero() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    money
        .execute(&format!(
            "UPDATE wallet SET balance = balance + 500 WHERE membership_id = {member}"
        ))
        .await;
    assert_eq!(difference(&money).await, (-500, 1));

    let (status, adjusted) = propose(&money, KIM, &member, 500).await;

    assert_eq!(status, StatusCode::CREATED, "{adjusted}");
    assert_eq!(adjusted["amount"], 500, "{adjusted}");
    assert_eq!(adjusted["proposedBy"], KIM, "{adjusted}");
    assert_eq!(difference(&money).await, (0, 0));
    assert_eq!(money.balance_of(&member).await, 10_500);
    let reconciled = money.reconciliation().await;
    assert_eq!(reconciled["adjustments"], 500, "{reconciled}");
}

#[tokio::test]
async fn an_adjustment_without_evidence_or_that_does_not_balance_is_refused_and_writes_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let mut unproven = moved(&member, 500);
    unproven.as_object_mut().unwrap().remove("reference");
    let (status, answer) = by(&money, KIM, "/ledger/adjustments", unproven).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("REVIEW_REFERENCE_REQUIRED"))
    );
    let mut unbalanced = moved(&member, 500);
    unbalanced["lines"][1]["amount"] = json!(-499);
    let (status, answer) = by(&money, KIM, "/ledger/adjustments", unbalanced).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_ADJUSTMENT"))
    );
    let mut nameless = moved(&member, 500);
    nameless.as_object_mut().unwrap().remove("incident");
    let (status, _) = by(&money, KIM, "/ledger/adjustments", nameless).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(adjustments(&money).await, 0);
}

#[tokio::test]
async fn an_adjustment_whose_debits_add_up_past_the_largest_amount_is_refused_and_writes_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let mut wrapping = moved(&member, 500);
    wrapping["lines"] = json!([
        {"accountType": "BANK", "accountOwner": "", "amount": i64::MAX},
        {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": -i64::MAX},
        {"accountType": "BANK", "accountOwner": "", "amount": i64::MAX},
        {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": -i64::MAX},
    ]);
    let (status, answer) = by(&money, KIM, "/ledger/adjustments", wrapping).await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_ADJUSTMENT")),
        "{answer}"
    );
    assert_eq!(adjustments(&money).await, 0);
}

#[tokio::test]
async fn the_amount_of_an_adjustment_picks_who_must_approve_it_at_the_bounds_of_the_tiers() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let cases = [
        (100_000, StatusCode::CREATED, None),
        (100_001, StatusCode::ACCEPTED, Some("SECOND_PERSON")),
        (1_000_000, StatusCode::ACCEPTED, Some("SECOND_PERSON")),
        (
            1_000_001,
            StatusCode::ACCEPTED,
            Some("SECOND_PERSON_AND_ADMIN"),
        ),
    ];
    for (amount, wanted, needed) in cases {
        let (status, answer) = propose(&money, KIM, &member, amount).await;
        assert_eq!(status, wanted, "{amount} {answer}");
        if let Some(needed) = needed {
            assert_eq!(answer["needed"], needed, "{amount} {answer}");
            assert_eq!(answer["why"], "AMOUNT", "{amount} {answer}");
            assert_eq!(answer["status"], "WAITING", "{amount} {answer}");
        }
    }
    assert_eq!(adjustments(&money).await, 1);
}

#[tokio::test]
async fn nobody_approves_their_own_adjustment_and_a_second_person_writes_it_with_both_names() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let (_, waiting) = propose(&money, KIM, &member, 200_000).await;
    let id = &waiting["approvalId"];

    let (status, answer) = decide(&money, KIM, id, "approve").await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::FORBIDDEN, &json!("APPROVAL_OF_OWN_REQUEST"))
    );
    let (status, answer) = decide(&money, KIM, id, "approve-as-admin").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(adjustments(&money).await, 0);

    let (status, approved) = decide(&money, LEE, id, "approve").await;

    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["status"], "CARRIED_OUT", "{approved}");
    let decisions: Vec<(String, Option<String>)> = approved["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|decision| {
            (
                decision["decision"].as_str().unwrap().to_owned(),
                decision["staff"].as_str().map(str::to_owned),
            )
        })
        .collect();
    assert_eq!(
        decisions,
        [
            ("REQUESTED".to_owned(), Some(KIM.to_owned())),
            ("APPROVED".to_owned(), Some(LEE.to_owned())),
            ("CARRIED_OUT".to_owned(), None),
        ]
    );
    assert_eq!(adjustments(&money).await, 1);
    let named: (String, i64) =
        sqlx::query_as("SELECT proposed_by, approval_id FROM ledger_adjustment")
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(named, (KIM.to_owned(), id.as_i64().unwrap()));
    let (status, _) = decide(&money, PARK, id, "approve").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn above_the_admin_tier_a_second_person_alone_or_an_admin_alone_does_not_write_it() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let (_, waiting) = propose(&money, KIM, &member, 1_000_001).await;
    let id = &waiting["approvalId"];

    let (status, answer) = decide(&money, LEE, id, "approve").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    assert_eq!(answer["status"], "WAITING", "{answer}");
    let (status, answer) = decide(&money, LEE, id, "approve-as-admin").await;
    assert_eq!(
        (status, &answer["error"]),
        (StatusCode::CONFLICT, &json!("ALREADY_APPROVED"))
    );
    let (status, answer) = decide(&money, PARK, id, "approve").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    assert_eq!(adjustments(&money).await, 0);

    let (status, answer) = decide(&money, CHOI, id, "approve-as-admin").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], "CARRIED_OUT", "{answer}");
    assert_eq!(adjustments(&money).await, 1);

    let (_, other) = propose(&money, KIM, &member, 1_000_001).await;
    let other = &other["approvalId"];
    let (status, _) = decide(&money, CHOI, other, "approve-as-admin").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(adjustments(&money).await, 1);
}

#[tokio::test]
async fn once_an_operator_acted_alone_on_more_than_the_limit_of_a_day_every_further_action_waits_for_approval()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    for _ in 0..10 {
        let (status, answer) = propose(&money, KIM, &member, 100_000).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }
    let (status, answer) = propose(&money, KIM, &member, 1).await;
    assert_eq!(status, StatusCode::CREATED, "at the limit {answer}");

    let (status, answer) = propose(&money, KIM, &member, 1).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    assert_eq!(
        (&answer["needed"], &answer["why"]),
        (&json!("SECOND_PERSON"), &json!("ALONE_LIMIT_REACHED"))
    );
    let (status, answer) = propose(&money, LEE, &member, 1).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
}

#[tokio::test]
async fn the_actions_an_operator_took_alone_in_other_services_count_toward_the_same_day() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let alone = |subject: String, amount: i64| {
        json!({
            "staff": KIM,
            "amount": amount,
            "service": "remittance-service",
            "action": "CLOSE_AS_PAID",
            "subject": subject,
            "limit": 1_000_000,
        })
    };
    let recorded = |body: Value| {
        money.send(
            money
                .client()
                .post(format!("{}/ledger/staff-alone-actions", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "remittance-service")
                .body(body.to_string()),
        )
    };
    let (status, answer) = recorded(alone("remittance:a".to_owned(), 1_000_001)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"recorded": true, "totalBefore": 0}));
    let (status, again) = recorded(alone("remittance:a".to_owned(), 1_000_001)).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        again["recorded"], true,
        "the same action is counted once {again}"
    );

    let (status, answer) = propose(&money, KIM, &member, 1).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    assert_eq!(answer["why"], "ALONE_LIMIT_REACHED", "{answer}");
    let (status, answer) = recorded(alone("remittance:b".to_owned(), 1)).await;
    assert_eq!(
        (status, &answer["recorded"], &answer["totalBefore"]),
        (StatusCode::OK, &json!(false), &json!(1_000_001))
    );
    let (status, _) = money
        .send(
            money
                .client()
                .post(format!("{}/ledger/staff-alone-actions", money.service))
                .header("content-type", "application/json")
                .body(alone("remittance:c".to_owned(), 1).to_string()),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_request_is_refused_by_another_or_cancelled_by_its_requester_and_each_decision_is_kept() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let (_, first) = propose(&money, KIM, &member, 200_000).await;
    let first = &first["approvalId"];
    let (status, _) = decide(&money, KIM, first, "refuse").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = decide(&money, LEE, first, "refuse").await;
    assert_eq!(status, StatusCode::OK, "{refused}");
    assert_eq!(refused["status"], "REFUSED");
    let (status, _) = decide(&money, PARK, first, "approve").await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (_, second) = propose(&money, KIM, &member, 200_000).await;
    let second = &second["approvalId"];
    let (status, _) = decide(&money, LEE, second, "cancel").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, cancelled) = decide(&money, KIM, second, "cancel").await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["status"], "CANCELLED");

    let (status, listed) = money.get("/money/approvals?status=REFUSED").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    let (_, open) = money.get("/money/approvals").await;
    assert_eq!(open, json!([]));
    assert_eq!(adjustments(&money).await, 0);
    let changed = sqlx::query("UPDATE approval_decision SET staff = 'someone-else'")
        .execute(money.database.pool())
        .await;
    assert!(changed.is_err(), "a decision is never changed");
    let deleted = sqlx::query("DELETE FROM approval_decision")
        .execute(money.database.pool())
        .await;
    assert!(deleted.is_err(), "a decision is never deleted");
}

#[tokio::test]
async fn a_request_that_waits_longer_than_allowed_expires_and_is_counted_while_it_waits() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let (_, waiting) = propose(&money, KIM, &member, 200_000).await;
    let id = waiting["approvalId"].as_i64().unwrap();
    money.approvals.sweep().await.unwrap();
    let metrics = money.metrics().await;
    assert!(
        metrics.contains(r#"jaypay_approval_requests{status="WAITING"} 1"#),
        "{metrics}"
    );
    money
        .execute(&format!(
            "UPDATE approval_request SET requested_at = now() - interval '8 days' WHERE approval_id = {id}"
        ))
        .await;

    money.approvals.sweep().await.unwrap();

    let (_, expired) = money.get("/money/approvals?status=EXPIRED").await;
    assert_eq!(expired[0]["approvalId"], id, "{expired}");
    let (status, _) = decide(&money, LEE, &json!(id), "approve").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let metrics = money.metrics().await;
    assert!(
        metrics.contains(r#"jaypay_approval_requests{status="WAITING"} 0"#),
        "{metrics}"
    );
}

#[tokio::test]
async fn two_people_who_approve_at_once_write_the_adjustment_once() {
    for _ in 0..5 {
        let money = Arc::new(Money::start().await);
        let member = money.member_with_balance(10_000).await;
        let (_, waiting) = propose(&money, KIM, &member, 200_000).await;
        let id = waiting["approvalId"].clone();
        let next = Arc::new(AtomicUsize::new(0));
        let answers = concurrently(2, || {
            let money = money.clone();
            let id = id.clone();
            let staff = [LEE, PARK][next.fetch_add(1, Ordering::SeqCst)];
            async move { decide(&money, staff, &id, "approve").await.0 }
        })
        .await;
        let mut statuses: Vec<u16> = answers.iter().map(StatusCode::as_u16).collect();
        statuses.sort();
        assert_eq!(statuses, [200, 409]);
        assert_eq!(adjustments(&money).await, 1);
    }
}

#[tokio::test]
async fn an_approval_whose_process_dies_before_the_adjustment_is_carried_out_by_the_sweep_once() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let (_, waiting) = propose(&money, KIM, &member, 200_000).await;
    let id = waiting["approvalId"].clone();
    fail_parallel::cfg(
        money.settings.failpoints.clone(),
        APPROVAL_BEFORE_CARRY_OUT,
        "panic",
    )
    .unwrap();

    let died = money
        .client()
        .post(format!("{}/money/approvals/{id}/approve", money.service))
        .header("content-type", "application/json")
        .header("x-jaypay-staff", LEE)
        .body(decision(None).to_string())
        .send()
        .await;
    assert!(died.is_err(), "{died:?}");

    let (_, approved) = money.get("/money/approvals?status=APPROVED").await;
    assert_eq!(approved[0]["approvalId"], id, "{approved}");
    assert_eq!(adjustments(&money).await, 0);
    fail_parallel::remove(money.settings.failpoints.clone(), APPROVAL_BEFORE_CARRY_OUT);
    money.approvals.sweep().await.unwrap();
    money.approvals.sweep().await.unwrap();
    assert_eq!(adjustments(&money).await, 1);
    let (_, carried) = money.get("/money/approvals?status=CARRIED_OUT").await;
    assert_eq!(carried[0]["approvalId"], id, "{carried}");
}

#[tokio::test]
async fn a_refund_paid_ahead_of_the_bank_is_a_claim_on_the_bank_that_the_ledger_reads_and_reconciles()
 {
    let money = Money::start().await;
    let sender = money.member_with_balance(50_000).await;
    let debit = transferred(&money, &sender, 30_000).await;
    let refund = new_request_id();
    let (status, refunded) = money
        .post_json(
            "/money/refund",
            &json!({"requestId": refund, "refundedRequestId": debit, "aheadOfBank": true})
                .to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{refunded}");
    assert_eq!(money.balance_of(&sender).await, 50_000);
    let reconciled = money.reconciliation().await;
    assert_eq!(
        (
            &reconciled["paidAheadOfBank"],
            &reconciled["bankClaims"],
            &reconciled["bankClaimsDifference"],
            &reconciled["difference"]
        ),
        (&json!(30_000), &json!(30_000), &json!(0), &json!(0)),
        "{reconciled}"
    );

    let (status, answered) = money
        .post_json(
            "/ledger/bank-claims/answer",
            &json!({"requestId": debit, "bankPaid": false}).to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["status"], "SETTLED", "{answered}");
    let reconciled = money.reconciliation().await;
    assert_eq!(
        (
            &reconciled["paidAheadOfBank"],
            &reconciled["bankClaims"],
            &reconciled["difference"]
        ),
        (&json!(0), &json!(0), &json!(0)),
        "{reconciled}"
    );
}

#[tokio::test]
async fn a_claim_the_bank_paid_anyway_stays_open_to_recover_and_a_claim_missing_from_its_rows_is_a_difference()
 {
    let money = Money::start().await;
    let sender = money.member_with_balance(50_000).await;
    let debit = transferred(&money, &sender, 30_000).await;
    money
        .post_json(
            "/money/refund",
            &json!({"requestId": new_request_id(), "refundedRequestId": debit, "aheadOfBank": true})
                .to_string(),
        )
        .await;
    let bank_before = money.reconciliation().await["bank"].as_i64().unwrap();

    let (status, answered) = money
        .post_json(
            "/ledger/bank-claims/answer",
            &json!({"requestId": debit, "bankPaid": true}).to_string(),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["status"], "RECOVERABLE", "{answered}");
    let reconciled = money.reconciliation().await;
    assert_eq!(reconciled["bank"], bank_before - 30_000, "{reconciled}");
    assert_eq!(
        (
            &reconciled["paidAheadOfBank"],
            &reconciled["bankClaims"],
            &reconciled["bankClaimsDifference"],
            &reconciled["difference"]
        ),
        (&json!(30_000), &json!(30_000), &json!(0), &json!(0)),
        "{reconciled}"
    );
    let (_, again) = money
        .post_json(
            "/ledger/bank-claims/answer",
            &json!({"requestId": debit, "bankPaid": true}).to_string(),
        )
        .await;
    assert_eq!(again["status"], "RECOVERABLE");
    assert_eq!(money.reconciliation().await["bank"], bank_before - 30_000);
    money.execute("DELETE FROM bank_claim").await;
    let reconciled = money.reconciliation().await;
    assert_eq!(reconciled["bankClaimsDifference"], 30_000, "{reconciled}");
}

fn keyed(member: &str, amount: i64, request_id: &str) -> Value {
    let mut body = moved(member, amount);
    body["requestId"] = json!(request_id);
    body
}

#[tokio::test]
async fn an_adjustment_sent_again_under_its_request_id_answers_the_one_recorded() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let request_id = new_request_id();

    let (status, first) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 500, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["entryKey"], format!("adjustment:{request_id}"));
    let (status, again) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 500, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["adjustmentId"], first["adjustmentId"]);
    assert_eq!(again["entryKey"], first["entryKey"]);
    assert_eq!(adjustments(&money).await, 1);

    let (status, other) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 400, &request_id),
    )
    .await;
    assert_eq!(
        (status, &other["error"]),
        (StatusCode::CONFLICT, &json!("REQUEST_ID_REUSED")),
        "{other}"
    );
    let (status, badly) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 500, "not a key"),
    )
    .await;
    assert_eq!(
        (status, &badly["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_REQUEST_ID")),
        "{badly}"
    );
    assert_eq!(adjustments(&money).await, 1);
}

#[tokio::test]
async fn copies_of_an_adjustment_sent_at_once_under_one_request_id_record_it_once() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(10_000).await;
    let request_id = new_request_id();
    let answers = concurrently(4, || {
        let money = money.clone();
        let body = keyed(&member, 500, &request_id);
        async move { by(&money, KIM, "/ledger/adjustments", body).await }
    })
    .await;
    let mut statuses: Vec<u16> = answers.iter().map(|(status, _)| status.as_u16()).collect();
    statuses.sort();
    assert_eq!(statuses, [200, 200, 200, 201], "{answers:?}");
    let ids: std::collections::BTreeSet<String> = answers
        .iter()
        .map(|(_, answer)| answer["adjustmentId"].to_string())
        .collect();
    assert_eq!(ids.len(), 1, "{answers:?}");
    assert_eq!(adjustments(&money).await, 1);
}

#[tokio::test]
async fn an_adjustment_that_waits_for_approval_is_not_opened_again_and_once_approved_answers_under_its_request_id()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let request_id = new_request_id();

    let (status, waiting) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 200_000, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{waiting}");
    let (status, again) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 200_000, &request_id),
    )
    .await;
    assert_eq!(
        (status, &again["error"]),
        (StatusCode::CONFLICT, &json!("APPROVAL_ALREADY_OPEN")),
        "{again}"
    );

    let (status, approved) = decide(&money, LEE, &waiting["approvalId"], "approve").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let (status, done) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 200_000, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["entryKey"], format!("adjustment:{request_id}"));
    assert_eq!(done["approvalId"], waiting["approvalId"]);
    assert_eq!(adjustments(&money).await, 1);
}

#[tokio::test]
async fn an_approved_adjustment_whose_request_id_was_recorded_meanwhile_ends_overtaken() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let request_id = new_request_id();

    let (status, waiting) = by(
        &money,
        KIM,
        "/ledger/adjustments",
        keyed(&member, 200_000, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{waiting}");
    sqlx::query("UPDATE approval_request SET subject = 'parked' WHERE approval_id = $1")
        .bind(waiting["approvalId"].as_i64().unwrap())
        .execute(money.database.pool())
        .await
        .unwrap();
    let (status, recorded) = by(
        &money,
        LEE,
        "/ledger/adjustments",
        keyed(&member, 1_000, &request_id),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{recorded}");
    sqlx::query("UPDATE approval_request SET subject = $2 WHERE approval_id = $1")
        .bind(waiting["approvalId"].as_i64().unwrap())
        .bind(format!("money:adjustment:{request_id}"))
        .execute(money.database.pool())
        .await
        .unwrap();

    let (status, approved) = decide(&money, LEE, &waiting["approvalId"], "approve").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let ended: (String, Option<String>) =
        sqlx::query_as("SELECT status, outcome FROM approval_request WHERE approval_id = $1")
            .bind(waiting["approvalId"].as_i64().unwrap())
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert_eq!(
        ended,
        (
            "OVERTAKEN".to_owned(),
            Some("ADJUSTMENT_ALREADY_RECORDED".to_owned())
        )
    );
    assert_eq!(adjustments(&money).await, 1);
}
