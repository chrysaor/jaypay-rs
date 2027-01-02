mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use support::{Money, concurrently, generated, new_member};
use tokio::task::yield_now;

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

const PRICE: i64 = 10_000;
const FEE: i64 = 300;

async fn paid(money: &Money) -> Paid {
    let payment_id = new_member();
    let debit = format!("payment-{payment_id}-decrease");
    let payer = money.member_with_balance(PRICE).await;
    let merchant = new_member();
    money
        .pay(&debit, &payer, &merchant, PRICE, &FEE.to_string())
        .await;
    Paid {
        payment_id,
        debit,
        payer,
        merchant,
    }
}

async fn payout_of(money: &Money, paid: &Paid, fee: i64) -> reqwest::RequestBuilder {
    money
        .payout_request(&json!({
            "paymentId": paid.payment_id,
            "debitRequestId": paid.debit,
            "merchantId": paid.merchant,
            "amount": PRICE - fee,
            "fee": fee,
        }))
        .await
}

async fn answered(request: reqwest::RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body = response.bytes().await.unwrap();
    let answer = serde_json::from_slice(&body).unwrap_or(Value::Null);
    support::payouts::answer_of_the_one(status, answer)
}

async fn enforcing() -> Money {
    let money = Money::start_used_before_the_handover().await;
    let (status, read) = money.get("/ledger/reconciliation?freshness=strict").await;
    assert_eq!(status, StatusCode::OK, "{read}");
    sqlx::query(
        "UPDATE payout_control SET enforced_since = clock_timestamp(), evidence_max_age_seconds = 3600",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    money
}

async fn payout(money: &Money, paid: &Paid) -> (StatusCode, Value) {
    answered(payout_of(money, paid, FEE).await).await
}

async fn entries_of(money: &Money, paid: &Paid) -> i64 {
    money
        .count(
            "SELECT count(*) FROM ledger_entry WHERE entry_key = $1",
            &format!("payout:{}", paid.payment_id),
        )
        .await
}

fn command(money: &Money, path: &str, body: Value) -> reqwest::RequestBuilder {
    money
        .client()
        .post(format!("{}{path}", money.service))
        .header("content-type", "application/json")
        .header("x-jaypay-service", "payment-service")
        .body(body.to_string())
}

fn stop_body(key: &str, merchant: Option<&str>, staff: &str) -> Value {
    json!({
        "commandKey": key,
        "merchantId": merchant,
        "staff": staff,
        "reasonCode": "OTHER",
        "reason": "The payouts are looked at before more leave.",
        "reference": "CASE-1",
    })
}

async fn stop(money: &Money, key: &str, merchant: Option<&str>) -> Value {
    let (status, answer) = money
        .send_once(command(
            money,
            "/ledger/payout-blocks",
            stop_body(key, merchant, "kim"),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

fn lift_body(key: &str, seen: &Value) -> Value {
    json!({
        "commandKey": key,
        "revision": seen["revision"],
        "incarnation": seen["incarnation"],
        "staff": "lee",
        "reasonCode": "OTHER",
        "reason": "The payouts were looked at.",
    })
}

async fn lift(money: &Money, key: &str, block: &Value, seen: &Value) -> (StatusCode, Value) {
    money
        .send_once(command(
            money,
            &format!("/ledger/payout-blocks/{}/lift", block["blockId"]),
            lift_body(key, seen),
        ))
        .await
}

async fn control(money: &Money) -> Value {
    let (status, answer) = money
        .send_once(
            money
                .client()
                .get(format!("{}/ledger/payout-control", money.service))
                .header("x-jaypay-service", "payment-service"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn revision(money: &Money) -> i64 {
    sqlx::query_scalar("SELECT revision FROM payout_control")
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

async fn rows(money: &Money, table: &'static str) -> i64 {
    sqlx::query_scalar(match table {
        "payout_control" => "SELECT count(*) FROM payout_control",
        "payout_block" => "SELECT count(*) FROM payout_block",
        "payout_block_event" => "SELECT count(*) FROM payout_block_event",
        "ledger_adjustment" => "SELECT count(*) FROM ledger_adjustment",
        _ => "SELECT count(*) FROM payout_control_command",
    })
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

async fn open_block_of(money: &Money, cause: &str) -> i64 {
    open_block_observed_ahead(money, cause, 0).await
}

async fn open_gap_that_no_run_of_the_test_closes(money: &Money) -> i64 {
    open_block_observed_ahead(money, "EVIDENCE_GAP", 1_000_000).await
}

async fn open_block_observed_ahead(money: &Money, cause: &str, ahead: i64) -> i64 {
    sqlx::query_scalar(
        "WITH control AS (UPDATE payout_control SET revision = revision + 1 RETURNING incarnation, revision) \
         INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision, \
           last_observed_incarnation, last_observed_revision) \
         SELECT 'GLOBAL', $1, incarnation, now(), revision, incarnation, revision + $2 FROM control \
         RETURNING block_id",
    )
    .bind(cause)
    .bind(ahead)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

const THE_STOP_AND_THE_END_OF_A_RUN: i64 = 2;

async fn queued_for_the_control(connection: &mut PgConnection, lock: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
         AND position($1 in query) > 0 AND pid <> pg_backend_pid()",
    )
    .bind(lock)
    .fetch_one(&mut *connection)
    .await
    .unwrap()
}

async fn waits_for_the_control(connection: &mut PgConnection) {
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
             AND query LIKE '%payout_control%' AND pid <> pg_backend_pid()",
        )
        .fetch_one(&mut *connection)
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_database_holds_one_control_row_and_takes_no_second_one() {
    let money = enforcing().await;

    assert_eq!(rows(&money, "payout_control").await, 1);
    assert_eq!(revision(&money).await, 1);
    let second = sqlx::query(
        "INSERT INTO payout_control (the_only_row, incarnation, revision, changed_at) \
         VALUES (false, gen_random_uuid(), 1, now())",
    )
    .execute(money.owner.pool())
    .await;
    assert!(second.is_err());
    let read = control(&money).await;
    assert_eq!(read["revision"], 1, "{read}");
    assert_eq!(read["blocks"], json!([]), "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_recorded_while_no_block_is_open() {
    let money = enforcing().await;
    let paid = paid(&money).await;

    let (status, answer) = payout(&money, &paid).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(entries_of(&money, &paid).await, 1);
    assert_eq!(revision(&money).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_payout_is_refused_under_a_stop_of_every_payout_and_recorded_after_its_lift() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let stopped = stop(&money, &generated(12), None).await;
    assert_eq!(stopped["outcome"], "OPENED", "{stopped}");
    assert_eq!(stopped["cause"], "STAFF", "{stopped}");
    assert_eq!(stopped["revision"], 2, "{stopped}");

    let (status, refused) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 0);

    let (status, lifted) = lift(&money, &generated(12), &stopped, &stopped).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED", "{lifted}");
    assert_eq!(lifted["revision"], 3, "{lifted}");
    let (status, answer) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_one_merchant_refuses_its_payouts_and_no_payout_of_another_merchant() {
    let money = enforcing().await;
    let (stopped, other) = (paid(&money).await, paid(&money).await);
    stop(&money, &generated(12), Some(&stopped.merchant)).await;

    let (status, refused) = payout(&money, &stopped).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    let (status, answer) = payout(&money, &other).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let read = control(&money).await;
    assert_eq!(read["blocks"][0]["scope"], "MERCHANT", "{read}");
    assert_eq!(read["blocks"][0]["merchantId"], stopped.merchant, "{read}");
    assert_eq!(read["blocks"][0]["staff"], "kim", "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_payout_is_answered_under_a_stop_and_another_content_of_it_is_refused() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let (status, answer) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    stop(&money, &generated(12), None).await;

    let (status, repeated) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::OK, "{repeated}");
    let (status, refused) = answered(payout_of(&money, &paid, FEE - 1).await).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_refused_when_the_control_row_is_gone() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    money.execute("DELETE FROM payout_control").await;

    let (status, refused) = payout(&money, &paid).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused, Value::Null);
    assert_eq!(entries_of(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_that_waits_behind_a_stop_reads_the_stop_once_it_commits() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let mut stopping = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut stopping).await.unwrap();
    sqlx::query(
        "WITH control AS (UPDATE payout_control SET revision = revision + 1 RETURNING incarnation, revision) \
         INSERT INTO payout_block (scope, cause, opened_incarnation, opened_at, opened_revision, \
           last_observed_incarnation, last_observed_revision) \
         SELECT 'GLOBAL', 'LEDGER', incarnation, now(), revision, incarnation, revision FROM control",
    )
    .execute(&mut stopping)
    .await
    .unwrap();

    let racing = tokio::spawn({
        let request = payout_of(&money, &paid, FEE).await;
        answered(request)
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    waits_for_the_control(&mut watching).await;
    sqlx::query("COMMIT").execute(&mut stopping).await.unwrap();
    let (status, refused) = racing.await.unwrap();

    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_is_refused_when_a_stop_holds_the_control_row_longer_than_it_waits() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let mut stopping = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut stopping).await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut stopping)
        .await
        .unwrap();

    let (status, refused) = payout(&money, &paid).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused, Value::Null);
    sqlx::query("ROLLBACK")
        .execute(&mut stopping)
        .await
        .unwrap();
    assert_eq!(entries_of(&money, &paid).await, 0);
    let (status, answer) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_waits_for_a_payout_that_holds_the_control_row_and_is_in_force_once_it_commits() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let mut paying = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut paying).await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut paying)
        .await
        .unwrap();

    let stopping = tokio::spawn({
        let request = command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&generated(12), None, "kim"),
        );
        async move { request.send().await.unwrap() }
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    waits_for_the_control(&mut watching).await;
    assert_eq!(rows(&money, "payout_block").await, 0);
    sqlx::query("COMMIT").execute(&mut paying).await.unwrap();

    assert_eq!(stopping.await.unwrap().status(), StatusCode::OK);
    let (status, refused) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_that_arrives_while_a_stop_waits_queues_behind_the_stop_and_reads_it() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let mut paying = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut paying).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtext('payout_control'))")
        .execute(&mut paying)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut paying)
        .await
        .unwrap();
    let stopping = tokio::spawn({
        let request = command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&generated(12), None, "kim"),
        );
        async move { request.send().await.unwrap() }
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    while queued_for_the_control(&mut watching, "pg_advisory_xact_lock(").await
        < THE_STOP_AND_THE_END_OF_A_RUN
    {
        yield_now().await;
    }

    let arriving = tokio::spawn({
        let request = payout_of(&money, &paid, FEE).await;
        answered(request)
    });
    while queued_for_the_control(&mut watching, "pg_advisory_xact_lock_shared(").await == 0
        && !arriving.is_finished()
    {
        yield_now().await;
    }
    sqlx::query("COMMIT").execute(&mut paying).await.unwrap();

    assert_eq!(stopping.await.unwrap().status(), StatusCode::OK);
    let (status, refused) = arriving.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_is_not_given_the_control_row_says_it_was_not_committed() {
    let money = enforcing().await;
    let mut paying = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut paying).await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut paying)
        .await
        .unwrap();
    let key = generated(12);

    let (status, refused) = money
        .send_once(command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&key, None, "kim"),
        ))
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(
        refused["error"], "PAYOUT_COMMAND_NOT_COMMITTED",
        "{refused}"
    );
    sqlx::query("ROLLBACK").execute(&mut paying).await.unwrap();
    assert_eq!(rows(&money, "payout_block").await, 0);
    assert_eq!(rows(&money, "payout_control_command").await, 0);
    assert_eq!(revision(&money).await, 1);
    assert_eq!(stop(&money, &key, None).await["outcome"], "OPENED");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_stop_sent_again_answers_its_receipt_and_another_content_under_its_key_is_refused()
{
    let money = enforcing().await;
    let key = generated(12);
    let first = stop(&money, &key, None).await;

    let again = stop(&money, &key, None).await;
    let (status, refused) = money
        .send_once(command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&key, None, "park"),
        ))
        .await;

    assert_eq!(again, first);
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "COMMAND_KEY_REUSED", "{refused}");
    assert_eq!(revision(&money).await, 2);
    assert_eq!(rows(&money, "payout_block_event").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_stop_of_the_same_scope_is_kept_as_an_observation_of_the_one_open_block() {
    let money = enforcing().await;
    let first = stop(&money, &generated(12), None).await;

    let second = stop(&money, &generated(12), None).await;

    assert_eq!(second["outcome"], "OBSERVED", "{second}");
    assert_eq!(second["blockId"], first["blockId"], "{second}");
    assert_eq!(second["revision"], 3, "{second}");
    assert_eq!(rows(&money, "payout_block").await, 1);
    assert_eq!(rows(&money, "payout_block_event").await, 2);
    assert_eq!(rows(&money, "payout_control_command").await, 2);
    let (status, stale) = lift(&money, &generated(12), &first, &first).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["error"], "STALE_EVIDENCE", "{stale}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_that_was_refused_as_stale_stays_refused_under_its_key_and_lifts_nothing_later() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let old = stop(&money, &generated(12), None).await;
    let key = generated(12);
    let (status, lifted) = lift(&money, &generated(12), &old, &old).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    let new = stop(&money, &generated(12), None).await;
    assert_ne!(new["blockId"], old["blockId"]);

    let (status, refused) = lift(&money, &key, &old, &new).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BLOCK_NOT_OPEN", "{refused}");
    let (status, again) = lift(&money, &key, &old, &new).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["error"], "PAYOUT_BLOCK_NOT_OPEN", "{again}");

    let (status, blocked) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
    assert_eq!(blocked["error"], "PAYOUTS_BLOCKED", "{blocked}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_lift_sent_again_answers_its_receipt_and_closes_nothing_that_opened_since() {
    let money = enforcing().await;
    let old = stop(&money, &generated(12), None).await;
    let key = generated(12);
    let (status, lifted) = lift(&money, &key, &old, &old).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    let new = stop(&money, &generated(12), None).await;

    let (status, again) = lift(&money, &key, &old, &old).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, lifted);
    assert_eq!(revision(&money).await, 4);
    let read = control(&money).await;
    assert_eq!(read["blocks"][0]["blockId"], new["blockId"], "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn staff_lift_their_own_stop_and_never_a_block_of_the_ledger_or_of_missing_evidence() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let staff = stop(&money, &generated(12), None).await;
    let ledger = open_block_of(&money, "LEDGER").await;
    let gap = open_gap_that_no_run_of_the_test_closes(&money).await;
    let seen = control(&money).await;
    assert_eq!(seen["blocks"].as_array().unwrap().len(), 3, "{seen}");

    for block in [ledger, gap] {
        let (status, refused) =
            lift(&money, &generated(12), &json!({ "blockId": block }), &seen).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "PAYOUT_BLOCK_NOT_OF_STAFF", "{refused}");
    }
    let (status, lifted) = lift(&money, &generated(12), &staff, &seen).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");

    let read = control(&money).await;
    let causes: Vec<&str> = read["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["cause"].as_str().unwrap())
        .collect();
    assert_eq!(causes, ["LEDGER", "EVIDENCE_GAP"], "{read}");
    let (status, blocked) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
    assert_eq!(blocked["error"], "PAYOUTS_BLOCKED", "{blocked}");
}

const STOP_BY_THE_CHECK: &str = "/ledger/payout-blocks/by-payment-check";

fn stop_by_the_check_body(key: &str, merchant: Option<&str>) -> Value {
    json!({
        "commandKey": key,
        "merchantId": merchant,
        "staff": "payment-service",
        "reasonCode": "OTHER",
        "reason": "Finding 7 of the check of the payments against the ledger is open.",
    })
}

async fn stop_by_the_check(money: &Money, key: &str, merchant: Option<&str>) -> Value {
    let (status, answer) = money
        .send_once(command(
            money,
            STOP_BY_THE_CHECK,
            stop_by_the_check_body(key, merchant),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn lift_by_the_check(
    money: &Money,
    key: &str,
    block: &Value,
    seen: &Value,
) -> (StatusCode, Value) {
    money
        .send_once(command(
            money,
            &format!(
                "/ledger/payout-blocks/{}/lift-by-payment-check",
                block["blockId"]
            ),
            lift_body(key, seen),
        ))
        .await
}

fn open_causes(read: &Value) -> Vec<&str> {
    read["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["cause"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_by_the_payment_check_refuses_the_payouts_of_its_merchant_until_the_check_lifts_it()
{
    let money = enforcing().await;
    let (stopped, other) = (paid(&money).await, paid(&money).await);

    let opened = stop_by_the_check(&money, &generated(12), Some(&stopped.merchant)).await;

    assert_eq!(opened["outcome"], "OPENED", "{opened}");
    assert_eq!(opened["cause"], "PAYMENT_CHECK", "{opened}");
    assert_eq!(opened["merchantId"], stopped.merchant, "{opened}");
    assert_eq!(opened["revision"], 2, "{opened}");
    let (status, refused) = payout(&money, &stopped).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
    let (status, answer) = payout(&money, &other).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let (status, lifted) = lift_by_the_check(&money, &generated(12), &opened, &opened).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED", "{lifted}");
    assert_eq!(lifted["revision"], 3, "{lifted}");
    let (status, answer) = payout(&money, &stopped).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_by_the_payment_check_without_a_merchant_stops_every_payout() {
    let money = enforcing().await;
    let paid = paid(&money).await;

    let opened = stop_by_the_check(&money, &generated(12), None).await;

    assert_eq!(opened["scope"], "GLOBAL", "{opened}");
    let (status, refused) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUTS_BLOCKED", "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_staff_and_one_of_the_payment_check_are_lifted_each_by_who_opened_it() {
    let money = enforcing().await;
    let paid = paid(&money).await;
    let by_staff = stop(&money, &generated(12), Some(&paid.merchant)).await;
    let by_the_check = stop_by_the_check(&money, &generated(12), Some(&paid.merchant)).await;
    assert_eq!(by_the_check["outcome"], "OPENED", "{by_the_check}");
    assert_ne!(by_the_check["blockId"], by_staff["blockId"]);
    let seen = control(&money).await;
    assert_eq!(open_causes(&seen), ["STAFF", "PAYMENT_CHECK"], "{seen}");

    let (status, refused) = lift(&money, &generated(12), &by_the_check, &seen).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_BLOCK_NOT_OF_STAFF", "{refused}");
    let ledger = json!({ "blockId": open_block_of(&money, "LEDGER").await });
    let seen = control(&money).await;
    for block in [&by_staff, &ledger] {
        let (status, missing) = lift_by_the_check(&money, &generated(12), block, &seen).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(missing["error"], "PAYOUT_BLOCK_NOT_FOUND", "{missing}");
    }

    let (status, lifted) = lift_by_the_check(&money, &generated(12), &by_the_check, &seen).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    let read = control(&money).await;
    assert_eq!(open_causes(&read), ["STAFF", "LEDGER"], "{read}");
    let (status, blocked) = payout(&money, &paid).await;
    assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_read_the_same_control_open_one_stop_of_the_payment_check() {
    let money = enforcing().await;
    let merchant = new_member();
    let mut holder = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut holder)
        .await
        .unwrap();
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    let asking = || {
        let request = command(
            &money,
            STOP_BY_THE_CHECK,
            stop_by_the_check_body("payment-check-stop-1", Some(&merchant)),
        );
        tokio::spawn(async move {
            let answer = request.send().await.unwrap();
            (answer.status(), answer.json::<Value>().await.unwrap())
        })
    };
    let first = asking();
    let second = asking();
    tokio::time::timeout(Duration::from_secs(4), async {
        while queued_for_the_control(&mut watching, "payout_control").await < 2 {
            yield_now().await;
        }
    })
    .await
    .expect("both stops wait for the control row");
    sqlx::query("COMMIT").execute(&mut holder).await.unwrap();

    let (first, second) = (first.await.unwrap(), second.await.unwrap());

    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(second, first);
    assert_eq!(first.1["outcome"], "OPENED", "{}", first.1);
    assert_eq!(rows(&money, "payout_block").await, 1);
    assert_eq!(rows(&money, "payout_control_command").await, 1);
    assert_eq!(revision(&money).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_the_payment_check_that_read_an_older_control_lifts_nothing() {
    let money = enforcing().await;
    let merchant = new_member();
    let opened = stop_by_the_check(&money, &generated(12), Some(&merchant)).await;
    stop(&money, &generated(12), None).await;
    let key = generated(12);

    for _ in 0..2 {
        let (status, stale) = lift_by_the_check(&money, &key, &opened, &opened).await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale}");
        assert_eq!(stale["error"], "STALE_EVIDENCE", "{stale}");
    }

    let read = control(&money).await;
    assert_eq!(open_causes(&read), ["PAYMENT_CHECK", "STAFF"], "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_of_a_stop_of_staff_opens_nothing_for_the_payment_check() {
    let money = enforcing().await;
    let key = generated(12);
    let merchant = new_member();
    let (status, answer) = money
        .send_once(command(
            &money,
            "/ledger/payout-blocks",
            stop_by_the_check_body(&key, Some(&merchant)),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["cause"], "STAFF", "{answer}");

    let (status, refused) = money
        .send_once(command(
            &money,
            STOP_BY_THE_CHECK,
            stop_by_the_check_body(&key, Some(&merchant)),
        ))
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "COMMAND_KEY_REUSED", "{refused}");
    assert_eq!(rows(&money, "payout_block").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_service_that_pays_merchants_out_stops_and_lifts_for_the_payment_check() {
    let money = enforcing().await;
    for path in [
        STOP_BY_THE_CHECK,
        "/ledger/payout-blocks/1/lift-by-payment-check",
    ] {
        let (status, refused) = money
            .send_once(
                money
                    .client()
                    .post(format!("{}{path}", money.service))
                    .header("content-type", "application/json")
                    .header("x-jaypay-service", "remittance-service")
                    .body(stop_by_the_check_body(&generated(12), None).to_string()),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(
            refused["error"], "PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE",
            "{refused}"
        );
    }
    assert_eq!(rows(&money, "payout_block").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_is_refused_for_another_incarnation_and_for_a_block_that_does_not_exist() {
    let money = enforcing().await;
    let stopped = stop(&money, &generated(12), None).await;
    let other = json!({
        "revision": stopped["revision"],
        "incarnation": uuid::Uuid::new_v4().to_string(),
    });

    let (status, stale) = lift(&money, &generated(12), &stopped, &other).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["error"], "STALE_EVIDENCE", "{stale}");
    let (status, missing) = lift(
        &money,
        &generated(12),
        &json!({ "blockId": 987_654 }),
        &stopped,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["error"], "PAYOUT_BLOCK_NOT_FOUND", "{missing}");
    assert_eq!(revision(&money).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_names_its_service_and_its_staff_member_and_a_stop_takes_no_cause() {
    let money = enforcing().await;
    let key = generated(12);

    let (status, unnamed) = money
        .post_json(
            "/ledger/payout-blocks",
            &stop_body(&key, None, "kim").to_string(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{unnamed}");
    assert_eq!(unnamed["error"], "SERVICE_NOT_NAMED", "{unnamed}");
    let (status, nobody) = money
        .send_once(command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&key, None, " "),
        ))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{nobody}");
    assert_eq!(nobody["error"], "STAFF_NOT_NAMED", "{nobody}");
    let mut with_a_cause = stop_body(&key, None, "kim");
    with_a_cause["cause"] = json!("LEDGER");
    let (status, answer) = money
        .send_once(command(&money, "/ledger/payout-blocks", with_a_cause))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["cause"], "STAFF", "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_and_a_refund_of_a_recorded_payment_are_confirmed_under_a_stop() {
    let money = enforcing().await;
    let (sent, refunded) = (paid(&money).await, paid(&money).await);
    let (status, answer) = payout(&money, &sent).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    stop(&money, &generated(12), None).await;

    money.payout_confirmed_as_0_22_0_did(&sent.payment_id).await;
    let (refund_status, refund) = money
        .post_json(
            "/ledger/refund-decisions",
            &json!({
                "paymentId": refunded.payment_id,
                "refundId": "1",
                "debitRequestId": refunded.debit,
                "payerId": refunded.payer,
                "merchantId": refunded.merchant,
                "amount": PRICE,
                "fee": FEE,
            })
            .to_string(),
        )
        .await;

    assert_eq!(refund_status, StatusCode::OK, "{refund}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_payout_sent_many_times_at_once_is_recorded_once_and_answered_to_each() {
    let money = enforcing().await;
    let paid = paid(&money).await;

    let request = payout_of(&money, &paid, FEE).await;
    let answers = concurrently(8, || {
        let request = request.try_clone().unwrap();
        async move { answered(request).await.0 }
    })
    .await;

    assert_eq!(answers, [StatusCode::OK; 8]);
    assert_eq!(entries_of(&money, &paid).await, 1);
    let (status, refused) = answered(payout_of(&money, &paid, FEE - 1).await).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE", "{refused}");
    let other_merchant = Paid {
        merchant: new_member(),
        payment_id: paid.payment_id.clone(),
        debit: paid.debit.clone(),
        payer: paid.payer.clone(),
    };
    let (status, refused) = payout(&money, &other_merchant).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_RECORDED_OTHERWISE", "{refused}");
    assert_eq!(entries_of(&money, &paid).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn payouts_sent_at_once_with_a_stop_are_each_recorded_or_refused_and_none_is_recorded_later()
{
    let money = enforcing().await;
    let mut all = Vec::new();
    for _ in 0..6 {
        all.push(paid(&money).await);
    }
    let stopping = tokio::spawn({
        let request = command(
            &money,
            "/ledger/payout-blocks",
            stop_body(&generated(12), None, "kim"),
        );
        async move { request.send().await.unwrap().status() }
    });
    let mut paying = Vec::new();
    for paid in &all {
        let request = payout_of(&money, paid, FEE).await;
        paying.push(tokio::spawn(async move { answered(request).await.0 }));
    }
    assert_eq!(stopping.await.unwrap(), StatusCode::OK);
    for answer in paying {
        let status = answer.await.unwrap();
        assert!(
            status == StatusCode::OK || status == StatusCode::CONFLICT,
            "{status}"
        );
    }

    for paid in &all {
        let (status, answer) = payout(&money, paid).await;
        match entries_of(&money, paid).await {
            1 => assert_eq!(status, StatusCode::OK, "{answer}"),
            _ => assert_eq!(answer["error"], "PAYOUTS_BLOCKED", "{answer}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_open_cause_blocks_and_each_is_lifted_alone() {
    let money = enforcing().await;
    let (stopped, other) = (paid(&money).await, paid(&money).await);
    let of_all = stop(&money, &generated(12), None).await;
    let of_one = stop(&money, &generated(12), Some(&stopped.merchant)).await;
    assert_ne!(of_all["blockId"], of_one["blockId"]);
    let ledger = open_block_of(&money, "LEDGER").await;

    let seen = control(&money).await;
    let (status, lifted) = lift(&money, &generated(12), &of_all, &seen).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    for paid in [&stopped, &other] {
        let (status, blocked) = payout(&money, paid).await;
        assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
        assert_eq!(blocked["error"], "PAYOUTS_BLOCKED", "{blocked}");
    }

    sqlx::query(
        "WITH control AS (UPDATE payout_control SET revision = revision + 1 RETURNING incarnation, revision) \
         UPDATE payout_block SET closed_at = now(), closed_incarnation = control.incarnation, \
           closed_revision = control.revision FROM control WHERE block_id = $1",
    )
    .bind(ledger)
    .execute(money.owner.pool())
    .await
    .unwrap();
    let (status, blocked) = payout(&money, &stopped).await;
    assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
    assert_eq!(blocked["error"], "PAYOUTS_BLOCKED", "{blocked}");
    let (status, answer) = payout(&money, &other).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let seen = control(&money).await;
    let (status, lifted) = lift(&money, &generated(12), &of_one, &seen).await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    let (status, answer) = payout(&money, &stopped).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(control(&money).await["blocks"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_does_not_pay_merchants_out_neither_reads_nor_commands_the_control() {
    let money = enforcing().await;
    let body = stop_body(&generated(12), None, "kim").to_string();
    let as_another = |request: reqwest::RequestBuilder| {
        request
            .header("content-type", "application/json")
            .header("x-jaypay-service", "remittance-service")
    };

    for request in [
        as_another(
            money
                .client()
                .post(format!("{}/ledger/payout-blocks", money.service)),
        )
        .body(body.clone()),
        as_another(
            money
                .client()
                .post(format!("{}/ledger/payout-blocks/1/lift", money.service)),
        )
        .body(body.clone()),
        as_another(
            money
                .client()
                .get(format!("{}/ledger/payout-control", money.service)),
        ),
    ] {
        let (status, refused) = money.send_once(request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(
            refused["error"], "PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE",
            "{refused}"
        );
    }
    assert_eq!(rows(&money, "payout_block").await, 0);
    assert_eq!(revision(&money).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_that_is_not_enforced_keeps_a_block_and_records_no_payout() {
    let money = Money::start_used_before_the_handover().await;
    let paid = paid(&money).await;

    let stopped = stop(&money, &generated(12), None).await;
    let (status, answer) = payout(&money, &paid).await;

    assert_eq!(stopped["outcome"], "OPENED");
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "PAYOUTS_BLOCKED", "{answer}");
    assert_eq!(entries_of(&money, &paid).await, 0);
    let (_, control) = money
        .send_once(
            money
                .client()
                .get(format!("{}/ledger/payout-control", money.service))
                .header("x-jaypay-service", "payment-service"),
        )
        .await;
    assert_eq!(control["enforcedSince"], Value::Null, "{control}");
    assert_eq!(control["blocks"].as_array().unwrap().len(), 1, "{control}");
}

fn correction() -> Value {
    json!({
        "requestId": uuid::Uuid::now_v7().to_string(),
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The fee of a day was booked twice",
        "reference": "ticket 729",
        "incident": "INC-729",
        "lines": [
            {"accountType": "BANK", "accountOwner": "", "amount": 1},
            {"accountType": "ADJUSTMENTS", "accountOwner": "", "amount": -1}
        ]
    })
}

async fn adjusted(money: &Money) -> (StatusCode, Value) {
    money
        .send_once(
            money
                .client()
                .post(format!("{}/ledger/adjustment-requests", money.service))
                .header("x-jaypay-staff", "kim")
                .json(&correction()),
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_adjustment_of_the_ledger_raises_the_revision_and_makes_a_lift_read_before_it_stale() {
    let money = enforcing().await;
    let stopped = stop(&money, &generated(12), None).await;
    let read = control(&money).await;
    let seen = revision(&money).await;

    let (status, adjustment) = adjusted(&money).await;
    assert_eq!(status, StatusCode::CREATED, "{adjustment}");

    assert_eq!(revision(&money).await, seen + 1);
    let kept: Option<i64> = sqlx::query_scalar("SELECT control_revision FROM ledger_adjustment")
        .fetch_one(money.database.pool())
        .await
        .unwrap();
    assert_eq!(kept, Some(seen + 1));
    let (status, refused) = lift(&money, &generated(12), &stopped, &read).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "STALE_EVIDENCE", "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_adjustment_waits_for_the_control_before_any_other_lock_and_is_recorded_under_a_stop() {
    let money = enforcing().await;
    stop(&money, &generated(12), None).await;
    let mut paying = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut paying).await.unwrap();
    sqlx::query("SELECT 1 FROM payout_control FOR SHARE")
        .execute(&mut paying)
        .await
        .unwrap();
    let adjusting = tokio::spawn({
        let money_service = money.service.clone();
        let client = money.client().clone();
        async move {
            client
                .post(format!("{money_service}/ledger/adjustment-requests"))
                .header("x-jaypay-staff", "kim")
                .json(&correction())
                .send()
                .await
                .unwrap()
        }
    });
    let mut watching = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    waits_for_the_control(&mut watching).await;
    assert_eq!(rows(&money, "ledger_adjustment").await, 0);
    sqlx::query("COMMIT").execute(&mut paying).await.unwrap();

    assert_eq!(adjusting.await.unwrap().status(), StatusCode::CREATED);
    assert_eq!(rows(&money, "ledger_adjustment").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_adjustment_that_is_not_given_the_control_answers_that_nothing_changed() {
    let money = Money::start().await;
    let seen = revision(&money).await;
    let mut holder = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    sqlx::raw_sql("BEGIN; SELECT 1 FROM payout_control FOR UPDATE")
        .execute(&mut holder)
        .await
        .unwrap();

    let (status, refused) = adjusted(&money).await;
    holder.close().await.unwrap();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_CONTROL_NOT_READ", "{refused}");
    assert_eq!(revision(&money).await, seen);
    let mut reading = PgConnection::connect(&money.postgres.owner_url)
        .await
        .unwrap();
    let alone: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_alone_action")
        .fetch_one(&mut reading)
        .await
        .unwrap();
    reading.close().await.unwrap();
    assert_eq!(alone, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_requests_of_the_handover_are_gone() {
    let money = Money::start().await;

    for route in [
        "/ledger/payout-blocks/imported",
        "/ledger/payout-control/handover-reconciliations",
        "/ledger/payout-control/activation",
    ] {
        let response = money
            .client()
            .post(format!("{}{route}", money.service))
            .header("content-type", "application/json")
            .header("x-jaypay-service", "payment-service")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert!(
            matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{route} answered {}",
            response.status()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_of_a_handover_shows_the_stop_it_came_from_and_is_lifted_like_any_other() {
    let money = enforcing().await;
    let block = stop(&money, "payment-stop-7", None).await;
    sqlx::query(
        "UPDATE payout_control_command SET operation = 'IMPORT', source = '{\"stopId\": 7}' \
         WHERE command_key = 'payment-stop-7'",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();

    let seen = control(&money).await;
    let (status, lifted) = lift(&money, &generated(12), &block, &seen).await;

    assert_eq!(
        seen["blocks"][0]["imported"],
        json!([{ "commandKey": "payment-stop-7", "source": { "stopId": 7 } }]),
        "{seen}"
    );
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED", "{lifted}");
}
