mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use money_service::failpoints::APPROVAL_BEFORE_CARRY_OUT;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use support::{Money, RECONCILE_EVERY, concurrently};

const KIM: &str = "operator-kim";
const LEE: &str = "operator-lee";
const PATH: &str = "/ledger/adjustment-requests";

fn moved(request_id: &str, member: &str, amount: i64) -> Value {
    json!({
        "requestId": request_id,
        "lines": [
            {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": amount},
            {"accountType": "WALLET", "accountOwner": member, "amount": -amount},
        ],
        "incident": "INC-718",
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The wallet row was changed by hand",
        "reference": "ticket 718",
    })
}

async fn by(money: &Money, staff: &str, path: &str, body: &Value) -> (StatusCode, Value) {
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

async fn ask(money: &Money, staff: &str, body: &Value) -> (StatusCode, Value) {
    by(money, staff, PATH, body).await
}

async fn decide(money: &Money, staff: &str, id: &Value, step: &str) -> (StatusCode, Value) {
    by(
        money,
        staff,
        &format!("/money/approvals/{id}/{step}"),
        &json!({"reasonCode": "OTHER", "reason": "Checked the evidence"}),
    )
    .await
}

async fn adjustments(money: &Money) -> i64 {
    money
        .count("SELECT count(*) FROM ledger_adjustment WHERE $1 = $1", "")
        .await
}

async fn requests(money: &Money) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_adjustment_request WHERE $1 = $1",
            "",
        )
        .await
}

async fn alone_today(money: &Money, staff: &str) -> i64 {
    money
        .count(
            "SELECT coalesce(sum(amount), 0)::bigint FROM staff_alone_action WHERE staff = $1",
            staff,
        )
        .await
}

async fn revision(money: &Money) -> i64 {
    money
        .count(
            "SELECT revision - (SELECT count(DISTINCT revision) FROM payout_block_event \
               WHERE run_id IS NOT NULL) \
             FROM payout_control WHERE $1 = $1",
            "",
        )
        .await
}

async fn swept(money: &Money, run_id: i64) -> bool {
    sqlx::query_scalar(
        "SELECT outcome = 'ABANDONED' FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(run_id)
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
}

async fn left_past_its_deadline_by_an_instance(money: &Money) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ledger_reconciliation_run \
           (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
         VALUES ('SCHEDULED', timestamptz '2000-01-01', 1, 'an instance that stopped', 'RUNNING', \
           now() - interval '1 minute', now() - interval '30 seconds') RETURNING run_id",
    )
    .fetch_one(money.owner.pool())
    .await
    .unwrap()
}

async fn counted_alone_already(money: &Money, staff: &str, amount: i64) {
    money
        .execute(&format!(
            "INSERT INTO staff_alone_action (action_key, staff, business_day, service, action, subject, amount) \
             VALUES ('remittance-service:CLOSE_AS_PAID:{key}:{staff}', '{staff}', (now() AT TIME ZONE '{zone}')::date, \
             'remittance-service', 'CLOSE_AS_PAID', '{key}', {amount})",
            key = Uuid::now_v7(),
            zone = support::business_zone().name(),
        ))
        .await;
}

async fn inconsistent(money: &Money) -> Option<f64> {
    money
        .metrics()
        .await
        .lines()
        .find_map(|line| line.strip_prefix("jaypay_adjustment_requests_inconsistent "))
        .map(|value| value.parse().unwrap())
}

async fn refused_as_inconsistent(money: &Money) -> f64 {
    money
        .metrics()
        .await
        .lines()
        .find_map(|line| {
            line.strip_prefix("jaypay_adjustment_requests_refused_as_inconsistent_total ")
        })
        .map(|value| value.parse().unwrap())
        .unwrap()
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

#[tokio::test]
async fn copies_of_one_request_sent_at_once_record_one_adjustment_and_count_it_once() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 5_000);
    let before = revision(&money).await;

    let answers = concurrently(16, || {
        let (money, body) = (money.clone(), body.clone());
        async move { ask(&money, KIM, &body).await }
    })
    .await;

    for (status, answer) in &answers {
        assert_eq!(*status, StatusCode::CREATED, "{answer}");
        assert_eq!(
            answer["adjustmentId"], answers[0].1["adjustmentId"],
            "{answer}"
        );
        assert_eq!(answer["requestId"], body["requestId"], "{answer}");
        assert_eq!(
            answer["entryKey"],
            format!("adjustment:req:{}", body["requestId"].as_str().unwrap())
        );
    }
    assert_eq!(adjustments(&money).await, 1);
    assert_eq!(alone_today(&money, KIM).await, 5_000);
    assert_eq!(revision(&money).await, before + 1);
}

#[tokio::test]
async fn two_requests_at_the_limit_of_the_day_are_decided_one_after_the_other() {
    for _ in 0..5 {
        let money = Arc::new(Money::start_at_noon().await);
        let member = money.member_with_balance(10_000).await;
        counted_alone_already(&money, KIM, 1_000_000).await;
        let next = Arc::new(AtomicUsize::new(0));
        let bodies = [moved(&new_id(), &member, 1), moved(&new_id(), &member, 1)];

        let answers = concurrently(2, || {
            let (money, body) = (
                money.clone(),
                bodies[next.fetch_add(1, Ordering::SeqCst)].clone(),
            );
            async move { ask(&money, KIM, &body).await }
        })
        .await;

        let mut statuses: Vec<u16> = answers.iter().map(|(status, _)| status.as_u16()).collect();
        statuses.sort();
        assert_eq!(statuses, [201, 202], "{answers:?}");
        let waiting = answers
            .iter()
            .find(|(status, _)| *status == StatusCode::ACCEPTED)
            .unwrap();
        assert_eq!(waiting.1["why"], "ALONE_LIMIT_REACHED", "{waiting:?}");
        assert_eq!(alone_today(&money, KIM).await, 1_000_001);
        assert_eq!(requests(&money).await, 2);
    }
}

#[tokio::test]
async fn a_request_past_the_limit_of_the_day_waits_for_approval_while_the_payout_control_is_held() {
    let money = Money::start_at_noon().await;
    let member = money.member_with_balance(10_000).await;
    counted_alone_already(&money, KIM, 1_000_001).await;
    let before = revision(&money).await;
    let mut held = money.database.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();

    let (status, answer) = ask(&money, KIM, &moved(&new_id(), &member, 1)).await;

    held.rollback().await.unwrap();
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
    assert_eq!(answer["why"], "ALONE_LIMIT_REACHED", "{answer}");
    assert_eq!(revision(&money).await, before);
    assert_eq!(alone_today(&money, KIM).await, 1_000_001);
}

#[tokio::test]
async fn a_request_id_sent_again_with_another_body_or_by_another_staff_member_changes_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let id = new_id();
    let first = moved(&id, &member, 5_000);
    let (status, recorded) = ask(&money, KIM, &first).await;
    assert_eq!(status, StatusCode::CREATED, "{recorded}");

    let mut reordered = first.clone();
    reordered["lines"] = json!([first["lines"][1], first["lines"][0]]);
    let mut other_amount = moved(&id, &member, 4_000);
    other_amount["reference"] = first["reference"].clone();
    let mut spaced = first.clone();
    spaced["lines"][1]["accountOwner"] = json!(format!("  {member} "));
    for (staff, body) in [(KIM, &reordered), (KIM, &other_amount), (LEE, &first)] {
        let (status, refused) = ask(&money, staff, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT");
    }
    let (status, same) = ask(&money, KIM, &spaced).await;
    assert_eq!(status, StatusCode::CREATED, "{same}");
    assert_eq!(same["adjustmentId"], recorded["adjustmentId"]);

    assert_eq!(adjustments(&money).await, 1);
    assert_eq!(alone_today(&money, KIM).await, 5_000);
}

#[tokio::test]
async fn a_copy_sent_on_a_later_day_answers_the_adjustment_and_counts_nothing_toward_that_day() {
    let money = Money::start_at_noon().await;
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 5_000);
    let (_, recorded) = ask(&money, KIM, &body).await;
    money
        .execute("UPDATE staff_alone_action SET business_day = business_day - 1")
        .await;

    let (status, again) = ask(&money, KIM, &body).await;

    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again, recorded);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM staff_alone_action WHERE business_day = \
                   (now() AT TIME ZONE split_part($1, '|', 1))::date AND staff = split_part($1, '|', 2)",
                &format!("{}|{KIM}", support::business_zone().name()),
            )
            .await,
        0
    );
}

#[tokio::test]
async fn the_id_is_read_before_anything_is_written_and_the_route_without_one_is_gone() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let mut missing = moved("", &member, 5_000);
    missing.as_object_mut().unwrap().remove("requestId");
    let mut null = missing.clone();
    null["requestId"] = Value::Null;
    let mut number = missing.clone();
    number["requestId"] = json!(7);
    let not_a_uuid = moved("adjustment-1", &member, 5_000);
    let braced = moved(&format!("{{{}}}", new_id()), &member, 5_000);

    for body in [&missing, &null, &number, &not_a_uuid, &braced] {
        let (status, refused) = ask(&money, KIM, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {refused}");
        assert_eq!(refused["error"], "INVALID_ADJUSTMENT", "{refused}");
    }
    assert_eq!((requests(&money).await, adjustments(&money).await), (0, 0));

    let (status, _) = by(&money, KIM, "/ledger/adjustments", &missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(adjustments(&money).await, 0);
}

#[tokio::test]
async fn a_request_that_needs_approval_waits_once_and_answers_the_adjustment_once_it_is_carried_out()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 200_000);
    let before = revision(&money).await;

    let (status, waiting) = ask(&money, KIM, &body).await;
    let (again, still) = ask(&money, KIM, &body).await;

    assert_eq!(
        (status, again),
        (StatusCode::ACCEPTED, StatusCode::ACCEPTED),
        "{waiting} {still}"
    );
    assert_eq!(still["approvalId"], waiting["approvalId"]);
    assert_eq!(waiting["detail"]["requestId"], body["requestId"]);
    assert_eq!(
        waiting["subject"],
        format!(
            "money:adjustment:req:{}",
            body["requestId"].as_str().unwrap()
        )
    );
    assert_eq!(
        revision(&money).await,
        before,
        "a request that waits does not move the control"
    );
    assert_eq!(alone_today(&money, KIM).await, 0);

    let (status, approved) = decide(&money, LEE, &waiting["approvalId"], "approve").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let (status, recorded) = ask(&money, KIM, &body).await;

    assert_eq!(status, StatusCode::CREATED, "{recorded}");
    assert_eq!(recorded["approvalId"], waiting["approvalId"]);
    assert_eq!(
        recorded["entryKey"],
        format!("adjustment:req:{}", body["requestId"].as_str().unwrap())
    );
    assert_eq!(adjustments(&money).await, 1);
    assert_eq!(revision(&money).await, before + 1);
    assert_eq!(alone_today(&money, KIM).await, 0);
}

#[tokio::test]
async fn an_approval_and_copies_of_its_request_at_once_record_one_adjustment() {
    for _ in 0..5 {
        let money = Arc::new(Money::start().await);
        let member = money.member_with_balance(10_000).await;
        let body = moved(&new_id(), &member, 200_000);
        let (_, waiting) = ask(&money, KIM, &body).await;
        let id = waiting["approvalId"].clone();
        let next = Arc::new(AtomicUsize::new(0));

        let answers = concurrently(4, || {
            let (money, body, id) = (money.clone(), body.clone(), id.clone());
            let first = next.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                if first {
                    decide(&money, LEE, &id, "approve").await.0
                } else {
                    ask(&money, KIM, &body).await.0
                }
            }
        })
        .await;

        assert_eq!(answers[0], StatusCode::OK);
        assert!(
            answers[1..]
                .iter()
                .all(|status| [StatusCode::ACCEPTED, StatusCode::CREATED].contains(status)),
            "{answers:?}"
        );
        assert_eq!(adjustments(&money).await, 1);
        let (status, recorded) = ask(&money, KIM, &body).await;
        assert_eq!(status, StatusCode::CREATED, "{recorded}");
    }
}

#[tokio::test]
async fn an_approval_that_ended_without_an_adjustment_spends_its_request_id() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    for (staff, step) in [(LEE, "refuse"), (KIM, "cancel")] {
        let body = moved(&new_id(), &member, 200_000);
        let (_, waiting) = ask(&money, KIM, &body).await;
        let (status, ended) = decide(&money, staff, &waiting["approvalId"], step).await;
        assert_eq!(status, StatusCode::OK, "{ended}");

        let (status, refused) = ask(&money, KIM, &body).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "ADJUSTMENT_REQUEST_ENDED");
    }
    let (_, open) = money.get("/money/approvals").await;
    assert_eq!(open, json!({ "approvals": [], "nextBefore": null }));
    assert_eq!(adjustments(&money).await, 0);
}

#[tokio::test]
async fn an_approval_whose_process_dies_is_carried_out_once_and_a_copy_answers_what_it_finds() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 200_000);
    let (_, waiting) = ask(&money, KIM, &body).await;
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
        .body(json!({"reasonCode": "OTHER", "reason": "Checked the evidence"}).to_string())
        .send()
        .await;
    assert!(died.is_err(), "{died:?}");

    let (status, approved) = ask(&money, KIM, &body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{approved}");
    assert_eq!(approved["status"], "APPROVED");
    assert_eq!(adjustments(&money).await, 0);

    fail_parallel::remove(money.settings.failpoints.clone(), APPROVAL_BEFORE_CARRY_OUT);
    money.approvals.sweep().await.unwrap();
    money.approvals.sweep().await.unwrap();
    let (status, recorded) = ask(&money, KIM, &body).await;

    assert_eq!(status, StatusCode::CREATED, "{recorded}");
    assert_eq!(adjustments(&money).await, 1);
    let (_, carried) = money.get("/money/approvals?status=CARRIED_OUT").await;
    assert_eq!(carried["approvals"][0]["approvalId"], id, "{carried}");
}

async fn carried_as_the_release_before_did(
    money: &Money,
    approval_id: &Value,
    amount: i64,
    incident: &str,
) -> String {
    let key = format!("adjustment:{}", Uuid::now_v7());
    money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('{key}', now()); \
             INSERT INTO ledger_adjustment (entry_key, amount, incident, proposed_by, reason_code, reason, reference, approval_id) \
             VALUES ('{key}', {amount}, '{incident}', '{KIM}', 'SYSTEM_FAULT', 'r', 'ticket 718', {approval_id}); \
             UPDATE approval_request SET status = 'CARRIED_OUT', outcome = 'ADJUSTED', ended_at = now() WHERE approval_id = {approval_id}"
        ))
        .await;
    key
}

#[tokio::test]
async fn an_adjustment_a_carrier_of_the_release_before_wrote_is_answered_only_when_it_is_of_the_request()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 200_000);
    let (_, waiting) = ask(&money, KIM, &body).await;
    let key =
        carried_as_the_release_before_did(&money, &waiting["approvalId"], 200_000, "INC-718").await;

    let (status, recorded) = ask(&money, KIM, &body).await;

    assert_eq!(status, StatusCode::CREATED, "{recorded}");
    assert_eq!(recorded["entryKey"], key);
    assert_eq!(recorded["approvalId"], waiting["approvalId"]);

    let other = moved(&new_id(), &member, 200_000);
    let (_, waiting) = ask(&money, KIM, &other).await;
    carried_as_the_release_before_did(&money, &waiting["approvalId"], 199_999, "INC-718").await;
    let (status, refused) = ask(&money, KIM, &other).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "ADJUSTMENT_REQUEST_INCONSISTENT");
}

async fn legacy_receivable_request(money: &Money, linked: bool) -> (Value, Value) {
    use jaypay_common::staff::StaffReason;
    use money_service::adapter::{adjustment_requests::AdjustmentAsked, approvals::Adjustment};

    let request_id = Uuid::now_v7();
    let mut body = moved(&request_id.to_string(), "77", 200_000);
    body["lines"][1]["accountType"] = json!("MERCHANT_RECEIVABLES");
    let asked = AdjustmentAsked {
        request_id,
        adjustment: Adjustment {
            lines: serde_json::from_value(body["lines"].clone()).unwrap(),
            amount: 200_000,
            incident: "INC-718".to_owned(),
        },
        by: StaffReason {
            code: "SYSTEM_FAULT",
            note: body["reason"].as_str().unwrap().to_owned(),
            reference: Some("ticket 718".to_owned()),
            staff: KIM.to_owned(),
        },
    };
    let mut detail = asked.adjustment.detail();
    if linked {
        detail["requestId"] = json!(request_id.to_string());
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by,
             reason_code, reason, reference, detail, status)
         VALUES ('LEDGER_ADJUSTMENT', $1, 200000, 'SECOND_PERSON', 'AMOUNT', $2,
                 'SYSTEM_FAULT', $3, 'ticket 718', $4, 'WAITING') RETURNING approval_id",
    )
    .bind(asked.subject())
    .bind(KIM)
    .bind(&asked.by.note)
    .bind(detail)
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    if linked {
        sqlx::query(
            "INSERT INTO ledger_adjustment_request
             (request_id, path, approval_id, digest_version, body_digest, staff, amount)
             VALUES ($1, 'APPROVAL', $2, 1, $3, $4, 200000)",
        )
        .bind(request_id)
        .bind(id)
        .bind(asked.digest())
        .bind(KIM)
        .execute(money.database.pool())
        .await
        .unwrap();
    }
    (body, json!(id))
}

#[tokio::test]
async fn a_generic_receivable_adjustment_can_only_replay_a_prior_posting() {
    let money = Money::start().await;
    let (mut body, id) = legacy_receivable_request(&money, true).await;
    let key = carried_as_the_release_before_did(&money, &id, 200_000, "INC-718").await;
    let before = revision(&money).await;

    let (status, recorded) = ask(&money, KIM, &body).await;
    assert_eq!(status, StatusCode::CREATED, "{recorded}");
    assert_eq!(recorded["entryKey"], key);
    assert_eq!(recorded["approvalId"], id);
    assert_eq!(ask(&money, LEE, &body).await.0, StatusCode::CONFLICT);
    body["requestId"] = json!(new_id());
    let (status, refused) = ask(&money, KIM, &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "INVALID_ADJUSTMENT");
    assert_eq!((requests(&money).await, adjustments(&money).await), (1, 1));
    assert_eq!(revision(&money).await, before);
}

#[tokio::test]
async fn an_unposted_receivable_adjustment_saved_by_an_earlier_release_cannot_be_carried_out() {
    let money = Money::start().await;
    let before = revision(&money).await;
    for linked in [true, false] {
        let (_, id) = legacy_receivable_request(&money, linked).await;
        let (status, result) = decide(&money, LEE, &id, "approve").await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["status"], "OVERTAKEN", "{result}");
    }
    assert_eq!(adjustments(&money).await, 0);
    assert_eq!(revision(&money).await, before);
}

#[tokio::test]
async fn the_id_of_an_entry_of_before_starts_a_request_of_its_own_and_a_taken_key_posts_nothing() {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let suffix = Uuid::now_v7();
    money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('adjustment:{suffix}', now())"
        ))
        .await;

    let (status, own) = ask(&money, KIM, &moved(&suffix.to_string(), &member, 1_000)).await;
    assert_eq!(status, StatusCode::CREATED, "{own}");
    assert_eq!(own["entryKey"], format!("adjustment:req:{suffix}"));

    let taken = Uuid::now_v7();
    money
        .execute(&format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('adjustment:req:{taken}', now())"
        ))
        .await;
    let before = (
        adjustments(&money).await,
        alone_today(&money, KIM).await,
        revision(&money).await,
    );
    let refused_before = refused_as_inconsistent(&money).await;
    let (status, refused) = ask(&money, KIM, &moved(&taken.to_string(), &member, 1_000)).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "ADJUSTMENT_REQUEST_INCONSISTENT");
    assert_eq!(
        (
            adjustments(&money).await,
            alone_today(&money, KIM).await,
            revision(&money).await
        ),
        before
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_adjustment_request WHERE request_id = $1::uuid",
                &taken.to_string()
            )
            .await,
        0
    );
    assert!(refused_as_inconsistent(&money).await > refused_before);
}

#[tokio::test]
async fn the_database_refuses_an_adjustment_that_names_another_pair_and_the_gauge_counts_what_disagrees()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(10_000).await;
    let first = moved(&new_id(), &member, 200_000);
    let second = moved(&new_id(), &member, 200_000);
    let (_, one) = ask(&money, KIM, &first).await;
    let (_, two) = ask(&money, KIM, &second).await;
    let alone = new_id();
    ask(&money, KIM, &moved(&alone, &member, 1_000)).await;

    let crossed = |request: &Value, approval: &Value, path: &str| {
        format!(
            "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('crossed:{key}', now()); \
             INSERT INTO ledger_adjustment (entry_key, amount, incident, proposed_by, reason_code, reason, reference, approval_id, request_id, request_path) \
             VALUES ('crossed:{key}', 1, 'i', '{KIM}', 'SYSTEM_FAULT', 'r', 'f', {approval}, '{request}', '{path}')",
            key = Uuid::now_v7(),
            request = request["requestId"].as_str().unwrap(),
        )
    };
    for statement in [
        crossed(&first, &two["approvalId"], "APPROVAL"),
        crossed(&second, &one["approvalId"], "APPROVAL"),
        crossed(&first, &Value::Null, "ALONE"),
        crossed(&json!({"requestId": alone}), &one["approvalId"], "ALONE"),
    ] {
        let refused = sqlx::raw_sql(sqlx::AssertSqlSafe(statement.clone()))
            .execute(money.owner.pool())
            .await;
        assert!(refused.is_err(), "{statement}");
    }

    money.reconciliations.recount().await.unwrap();
    assert_eq!(inconsistent(&money).await, Some(0.0));
    money
        .execute(&format!(
            "UPDATE approval_request SET status = 'CARRIED_OUT', ended_at = now() WHERE approval_id = {}",
            one["approvalId"]
        ))
        .await;
    money
        .execute(&format!(
            "INSERT INTO ledger_adjustment_request (request_id, path, digest_version, body_digest, staff, amount) \
             VALUES ('{}', 'ALONE', 1, 'd', '{KIM}', 5)",
            Uuid::now_v7()
        ))
        .await;
    money.reconciliations.recount().await.unwrap();

    assert_eq!(inconsistent(&money).await, Some(2.0));
    let (status, refused) = ask(&money, KIM, &first).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
}

#[test]
fn no_code_of_the_service_changes_or_deletes_a_request_row() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![source];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(
                std::fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for forbidden in [
            "UPDATE ledger_adjustment_request",
            "DELETE FROM ledger_adjustment_request",
        ] {
            assert!(!text.contains(forbidden), "{} {forbidden}", path.display());
        }
    }
}

#[tokio::test]
async fn a_scheduled_run_swept_beside_copies_of_a_correction_leaves_it_counted_once() {
    let money = Arc::new(Money::start().await);
    let member = money.member_with_balance(10_000).await;
    let body = moved(&new_id(), &member, 5_000);
    let before = revision(&money).await;

    let run_id = left_past_its_deadline_by_an_instance(&money).await;
    let answers = concurrently(16, || {
        let (money, body) = (money.clone(), body.clone());
        async move { ask(&money, KIM, &body).await }
    })
    .await;
    tokio::time::timeout(Duration::from_secs(30), async {
        while !swept(&money, run_id).await {
            tokio::time::sleep(RECONCILE_EVERY).await;
        }
    })
    .await
    .expect("the run left past its deadline was not swept");

    assert!(
        answers
            .iter()
            .all(|(status, _)| *status == StatusCode::CREATED)
    );
    assert_eq!(adjustments(&money).await, 1);
    assert_eq!(revision(&money).await, before + 1);
}
