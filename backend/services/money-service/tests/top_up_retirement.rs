mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use support::{Money, new_member, new_request_id};

const ADMIN: &str = "ops-admin";
const REASON: &str = "every old top-up is settled and its notices were applied";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest_of(lines: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"jaypay-legacy-notices/1\n");
    for line in lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    hex(&hasher.finalize())
}

fn evidence() -> String {
    hex(&Sha256::digest(new_request_id().as_bytes()))
}

async fn staff(
    money: &Money,
    method: reqwest::Method,
    path: &str,
    who: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = money
        .client()
        .request(method, format!("{}{path}", money.service));
    if let Some(who) = who {
        request = request.header("x-jaypay-staff", who);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

async fn retirement(money: &Money) -> (StatusCode, Value) {
    staff(
        money,
        reqwest::Method::GET,
        "/money/top-up-retirement",
        Some(ADMIN),
        None,
    )
    .await
}

async fn notices(money: &Money) -> Value {
    let (status, body) = staff(
        money,
        reqwest::Method::GET,
        "/money/top-up-retirement/notices",
        Some(ADMIN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn asked(expected: i64, set_digest: &str) -> Value {
    json!({
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": REASON,
        "reference": "CASE-572",
        "noticesExpected": expected,
        "noticeSetDigest": set_digest,
        "noticeEvidenceDigest": evidence(),
        "noticeEvidenceReference": "s3://jaypay-ops/retirement/report.json",
    })
}

async fn retire_with(money: &Money, body: Value) -> (StatusCode, Value) {
    staff(
        money,
        reqwest::Method::POST,
        "/money/top-up-retirement",
        Some(ADMIN),
        Some(body),
    )
    .await
}

async fn retire(money: &Money) -> (StatusCode, Value) {
    let set = notices(money).await;
    retire_with(
        money,
        asked(
            set["count"].as_i64().unwrap(),
            set["digest"].as_str().unwrap(),
        ),
    )
    .await
}

async fn audited(money: &Money) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT action, outcome, staff FROM review_action WHERE request_id = 'top-up-retirement' ORDER BY action_id",
    )
    .fetch_all(money.database.pool())
    .await
    .unwrap()
}

async fn set_aside(money: &Money, sent_again: bool) -> (String, String, String) {
    let message_id = uuid::Uuid::now_v7().to_string();
    let request_id = new_request_id();
    let member = new_member();
    sqlx::query(
        "INSERT INTO wallet_recharged_set_aside (message_id, request_id, membership_id, payload, attempts, sent_again_at) \
         VALUES ($1::uuid, $2, $3, jsonb_build_object('rechargingRequestId', $2, 'membershipId', $3, 'amount', 700, 'rechargedAt', '2026-12-01T10:00:00Z'), 3, \
         CASE WHEN $4 THEN now() END)",
    )
    .bind(&message_id)
    .bind(&request_id)
    .bind(&member)
    .bind(sent_again)
    .execute(money.owner.pool())
    .await
    .unwrap();
    (message_id, request_id, member)
}

#[tokio::test]
async fn an_admission_still_open_is_not_closed_by_a_retirement_and_the_refusal_is_kept() {
    let money = Money::start().await;

    let (status, body) = retire(&money).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UPS_NOT_CLOSED", "{body}");
    let open: bool = sqlx::query_scalar("SELECT closed_at IS NULL FROM top_up_admission")
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert!(open);
    assert_eq!(
        audited(&money).await,
        [(
            "RETIRE_TOP_UPS".to_owned(),
            "REFUSED_TOP_UPS_NOT_CLOSED".to_owned(),
            ADMIN.to_owned()
        )]
    );
    let (status, state) = retirement(&money).await;
    assert_eq!(status, StatusCode::OK, "{state}");
    assert_eq!(state["retired"], false, "{state}");
    assert_eq!(state["safeNow"], false, "{state}");
    assert_eq!(state["admissionClosedAt"], Value::Null, "{state}");
}

#[tokio::test]
async fn a_drained_money_service_is_retired_once_under_one_id_whoever_asks_again() {
    let money = Money::start_after_the_handover().await;

    let (one, other) = tokio::join!(retire(&money), retire(&money));
    let answers = [one, other];
    let (again, repeated) = retire(&money).await;

    let ids: Vec<&Value> = answers
        .iter()
        .map(|(status, body)| {
            assert_eq!(*status, StatusCode::OK, "{body}");
            &body["record"]["retirementId"]
        })
        .collect();
    assert_eq!(ids[0], ids[1]);
    assert_eq!(again, StatusCode::OK, "{repeated}");
    assert_eq!(&repeated["record"]["retirementId"], ids[0]);
    assert_eq!(repeated["safeNow"], true, "{repeated}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up_retirement")
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let (status, state) = retirement(&money).await;
    assert_eq!(status, StatusCode::OK, "{state}");
    assert_eq!(state["retired"], true, "{state}");
    assert_eq!(state["safeNow"], true, "{state}");
    assert_eq!(&state["record"]["retirementId"], ids[0]);
    assert_eq!(state["record"]["method"], "CERTIFIED", "{state}");
    assert_eq!(state["record"]["certifiedBy"], ADMIN, "{state}");
    assert_eq!(state["record"]["drainVersion"], 2, "{state}");
    assert_eq!(
        state["admissionClosedAt"], state["record"]["admissionClosedAt"],
        "{state}"
    );
    assert!(state["admissionClosedAt"].is_string(), "{state}");
    assert_eq!(state["drain"]["drained"], true, "{state}");
    let outcomes: Vec<String> = audited(&money)
        .await
        .into_iter()
        .map(|(_, outcome, _)| outcome)
        .collect();
    assert_eq!(outcomes, ["RETIRED"]);
}

#[tokio::test]
async fn work_left_of_an_old_top_up_keeps_it_from_being_retired_and_says_what_is_left() {
    let money = Money::start_after_the_handover().await;
    money
        .execute(
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', 'left-running', '\"Recharged\"', 1)",
        )
        .await;

    let (status, body) = retire(&money).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UPS_NOT_DRAINED", "{body}");
    assert_eq!(body["drain"]["running"], 1, "{body}");
    assert_eq!(body["drain"]["drained"], false, "{body}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up_retirement")
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn the_notices_sent_again_are_bound_by_their_digest_and_another_set_is_refused() {
    let money = Money::start_after_the_handover().await;
    let mut sent = vec![set_aside(&money, true).await, set_aside(&money, true).await];
    set_aside(&money, false).await;
    money
        .execute("UPDATE wallet_recharged_set_aside SET sent_again_at = now()")
        .await;
    let third = sqlx::query_as::<_, (String, String, String)>(
        "SELECT message_id::text, request_id, membership_id FROM wallet_recharged_set_aside \
         WHERE message_id::text <> ALL($1)",
    )
    .bind(
        sent.iter()
            .map(|(message_id, ..)| message_id.clone())
            .collect::<Vec<_>>(),
    )
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    sent.push(third);
    sent.sort();
    let lines: Vec<String> = sent
        .iter()
        .map(|(message_id, request_id, member)| {
            format!("{message_id}\t{request_id}\t{member}\t700\t2026-12-01T10:00:00Z")
        })
        .collect();

    let listed = notices(&money).await;

    assert_eq!(listed["count"], 3, "{listed}");
    assert_eq!(listed["digest"], digest_of(&lines), "{listed}");
    let ids: Vec<&str> = listed["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|notice| notice["messageId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        sent.iter()
            .map(|(message_id, ..)| message_id.as_str())
            .collect::<Vec<_>>()
    );

    let same_count_other_set = digest_of(&lines[..2]);
    let (status, body) = retire_with(&money, asked(3, &same_count_other_set)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "NOTICES_CHANGED", "{body}");
    let (status, body) = retire_with(&money, asked(2, &digest_of(&lines))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "NOTICES_CHANGED", "{body}");

    let (status, body) = retire(&money).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["record"]["noticesExpected"], 3, "{body}");
    assert_eq!(
        body["record"]["noticeSetDigest"],
        digest_of(&lines),
        "{body}"
    );
}

#[tokio::test]
async fn no_notice_set_aside_is_an_empty_set_with_a_digest_of_its_own() {
    let money = Money::start_after_the_handover().await;

    let listed = notices(&money).await;

    assert_eq!(listed["count"], 0, "{listed}");
    assert_eq!(listed["digest"], digest_of(&[]), "{listed}");
    assert_eq!(listed["notices"], json!([]), "{listed}");
}

#[tokio::test]
async fn a_retirement_asked_without_its_evidence_is_refused_before_anything_is_read() {
    let money = Money::start_after_the_handover().await;
    let set = notices(&money).await;
    let digest = set["digest"].as_str().unwrap();
    let mut no_reference = asked(0, digest);
    no_reference["noticeEvidenceReference"] = json!(" ");
    let mut short_digest = asked(0, digest);
    short_digest["noticeEvidenceDigest"] = json!("abc");
    let mut upper_digest = asked(0, &digest.to_uppercase());
    upper_digest["noticeSetDigest"] = json!(digest.to_uppercase());
    let mut negative = asked(0, digest);
    negative["noticesExpected"] = json!(-1);

    for body in [no_reference, short_digest, upper_digest, negative] {
        let (status, answer) = retire_with(&money, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer["error"], "INVALID_RETIREMENT", "{body}: {answer}");
    }
    let (status, answer) = staff(
        &money,
        reqwest::Method::POST,
        "/money/top-up-retirement",
        None,
        Some(asked(0, digest)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up_retirement")
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn after_the_retirement_no_action_of_staff_starts_work_of_an_old_top_up() {
    let money = Money::start_after_the_handover().await;
    let (status, body) = retire(&money).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (message_id, ..) = set_aside(&money, false).await;
    let body =
        json!({"reasonCode": "SYSTEM_FAULT", "reason": "a late request", "reference": "CASE-9"});

    for path in [
        format!("/money/late-work/set-aside/{message_id}/send-again"),
        format!("/money/late-work/messages/{message_id}/set-aside"),
        format!("/money/late-work/messages/{message_id}/cancel"),
        format!(
            "/money/late-work/deadlines/{}/run-again",
            uuid::Uuid::now_v7()
        ),
        "/money/reviews/legacy-held/ask-again".to_owned(),
    ] {
        let (status, answer) = staff(
            &money,
            reqwest::Method::POST,
            &path,
            Some(ADMIN),
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {answer}");
        assert_eq!(answer["error"], "TOP_UPS_RETIRED", "{path}: {answer}");
    }
    let (status, answer) = staff(
        &money,
        reqwest::Method::POST,
        "/money/reviews/legacy-held/resolve",
        Some(ADMIN),
        Some(json!({"outcome": "REFUNDED", "reasonCode": "SYSTEM_FAULT", "reason": "a late request", "reference": "CASE-9"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "TOP_UPS_RETIRED", "{answer}");
    let sent_again: Option<bool> = sqlx::query_scalar(
        "SELECT sent_again_at IS NOT NULL FROM wallet_recharged_set_aside WHERE message_id = $1::uuid",
    )
    .bind(&message_id)
    .fetch_optional(money.database.pool())
    .await
    .unwrap();
    assert_eq!(sent_again, Some(false));
}

async fn holding_the_admission(money: &Money, mode: &str) -> PgConnection {
    let mut holder = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT 1 FROM top_up_admission FOR {mode}"
    )))
    .execute(&mut holder)
    .await
    .unwrap();
    holder
}

async fn waits_on_the_admission(money: &Money) {
    for _ in 0..200 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE NOT granted AND locktype IN ('transactionid', 'tuple')",
        )
        .fetch_one(money.database.pool())
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nothing waited on the row of top_up_admission");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_action_that_waited_on_the_admission_while_the_retirement_committed_is_refused() {
    let money = Money::start_after_the_handover().await;
    let (message_id, ..) = set_aside(&money, false).await;
    let mut holder = holding_the_admission(&money, "UPDATE").await;

    let path = format!("/money/late-work/set-aside/{message_id}/send-again");
    let late = {
        let money = &money;
        let path = path.clone();
        async move {
            staff(
                money,
                reqwest::Method::POST,
                &path,
                Some(ADMIN),
                Some(json!({"reasonCode": "SYSTEM_FAULT", "reason": "a late request"})),
            )
            .await
        }
    };
    let retired_meanwhile = async {
        waits_on_the_admission(&money).await;
        sqlx::query(
            "INSERT INTO top_up_retirement (retirement_id, method, drain_version, admission_closed_at, certified_by, \
             reason_code, reason_note, drain, legacy_top_ups, notices_expected, notice_set_digest, \
             notice_evidence_digest, notice_evidence_reference) \
             VALUES (gen_random_uuid(), 'CERTIFIED', 2, now(), 'test', 'OTHER', 'held by a test', '{}', 0, 0, \
             repeat('0', 64), repeat('0', 64), 'test')",
        )
        .execute(&mut holder)
        .await
        .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let ((status, answer), ()) = tokio::join!(late, retired_meanwhile);

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "TOP_UPS_RETIRED", "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_that_waited_on_an_action_counts_what_the_action_left() {
    let money = Money::start_after_the_handover().await;
    let set = notices(&money).await;
    let mut holder = holding_the_admission(&money, "SHARE").await;

    let retirement = retire_with(
        &money,
        asked(
            set["count"].as_i64().unwrap(),
            set["digest"].as_str().unwrap(),
        ),
    );
    let action_meanwhile = async {
        waits_on_the_admission(&money).await;
        sqlx::query(
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', 'started-meanwhile', '\"Recharged\"', 1)",
        )
        .execute(&mut holder)
        .await
        .unwrap();
        sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
    };
    let ((status, body), ()) = tokio::join!(retirement, action_meanwhile);

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "TOP_UPS_NOT_DRAINED", "{body}");
    assert_eq!(body["drain"]["running"], 1, "{body}");
}

async fn drain_read_by_wallet_service(money: &Money) -> Value {
    let request = money
        .client()
        .get(format!("{}/money/old-top-ups?size=1", money.service))
        .header("x-jaypay-service", "wallet-service");
    let (status, page) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page["drain"].clone()
}

#[tokio::test]
async fn wallet_service_is_told_how_many_old_top_ups_were_retired_and_nothing_of_it_before() {
    let money = Money::start_after_the_handover().await;
    money
        .execute(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             SELECT 'old-' || n, 1, 'INCREASE', 1000, 'SUCCEEDED', now() FROM generate_series(1, 3) n",
        )
        .await;

    let before = drain_read_by_wallet_service(&money).await;
    assert_eq!(before["drained"], true, "{before}");
    assert_eq!(before.get("retirementId"), None, "{before}");
    assert_eq!(before.get("legacyTopUps"), None, "{before}");

    let (status, retired) = retire(&money).await;
    assert_eq!(status, StatusCode::OK, "{retired}");
    money
        .execute(
            "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
             VALUES ('deposit-after', 1, 'INCREASE', 1000, 'SUCCEEDED', now())",
        )
        .await;

    let after = drain_read_by_wallet_service(&money).await;
    assert_eq!(retired["record"]["legacyTopUps"], 3, "{retired}");
    assert_eq!(after["legacyTopUps"], 3, "{after}");
    assert_eq!(after["retirementId"], retired["record"]["retirementId"]);
}

#[tokio::test]
async fn a_retirement_kept_in_a_database_with_old_work_again_is_kept_but_not_safe() {
    let money = Money::start_after_the_handover().await;
    let (status, first) = retire(&money).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    money
        .execute(
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', 'restored', '\"Recharged\"', 1)",
        )
        .await;

    let (status, state) = retirement(&money).await;
    let (again, repeated) = retire(&money).await;

    assert_eq!(status, StatusCode::OK, "{state}");
    assert_eq!(state["retired"], true, "{state}");
    assert_eq!(state["safeNow"], false, "{state}");
    assert_eq!(state["drain"]["running"], 1, "{state}");
    assert_eq!(again, StatusCode::OK, "{repeated}");
    assert_eq!(
        repeated["record"]["retirementId"],
        first["record"]["retirementId"]
    );
    assert_eq!(repeated["safeNow"], false, "{repeated}");
}

#[tokio::test]
async fn a_retirement_that_cannot_be_read_is_answered_503_and_never_as_nothing_left() {
    let money = Money::start_after_the_handover().await;
    money
        .execute("ALTER TABLE top_up_retirement RENAME TO top_up_retirement_unreadable")
        .await;

    let (status, body) = retirement(&money).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["retired"], Value::Null, "{body}");
}

#[test]
fn no_code_changes_or_deletes_a_retirement() {
    let source = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
        .unwrap()
        .chain(std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/adapter")).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| std::fs::read_to_string(path).unwrap().to_lowercase())
        .collect::<String>();

    assert!(!source.contains("update top_up_retirement"));
    assert!(!source.contains("delete from top_up_retirement"));
    assert!(source.contains("insert into top_up_retirement"));
}

fn series(text: &str, series: &str) -> f64 {
    text.lines()
        .find_map(|line| line.strip_prefix(series)?.trim().parse().ok())
        .unwrap_or_else(|| panic!("{series} in {text}"))
}

#[tokio::test]
async fn the_gauges_tell_the_work_left_of_the_old_top_ups_and_whether_they_were_retired() {
    let money = Money::start_after_the_handover().await;
    let metrics = jaypay_common::metrics::Metrics::default();
    let gauges = money_service::adapter::metrics::GaveUpGauges::new(&metrics);
    money
        .execute(
            "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('recharge', 'left-running', '\"Recharged\"', 1)",
        )
        .await;

    gauges.read(money.database.pool()).await.unwrap();
    let before = metrics.encode();
    money
        .execute("UPDATE outlast_saga SET ended_at = now() WHERE id = 'left-running'")
        .await;
    let (status, body) = retire(&money).await;
    gauges.read(money.database.pool()).await.unwrap();
    let after = metrics.encode();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        series(&before, "jaypay_legacy_top_up_work{what=\"running\"} "),
        1.0
    );
    assert_eq!(
        series(
            &before,
            "jaypay_legacy_top_up_work{what=\"starts_top_ups\"} "
        ),
        0.0
    );
    assert_eq!(series(&before, "jaypay_legacy_top_ups_retired "), 0.0);
    assert_eq!(
        series(&after, "jaypay_legacy_top_up_work{what=\"running\"} "),
        0.0
    );
    assert_eq!(series(&after, "jaypay_legacy_top_ups_retired "), 1.0);
}
