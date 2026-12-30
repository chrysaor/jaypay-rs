use serde_json::{Value, json};
use uuid::Uuid;

use super::{Batches, OF_THE_ACCOUNT, PRICE, StatusCode, new_member, sorted};

const BATCHES: &str = "/ledger/payout-progress/batches";
const MANY: i64 = 1_000 * PRICE;

impl Batches {
    async fn seen(&self, path: &str) -> Value {
        let (status, answer) = self.money.get(&format!("{BATCHES}{path}")).await;
        assert_eq!(status, StatusCode::OK, "{path} {answer}");
        answer
    }

    async fn detail(&self, id: &Value) -> Value {
        self.seen(&format!("/{}", id.as_str().unwrap())).await
    }

    async fn stage(&self, id: &Value) -> Value {
        self.detail(id).await["batch"]["stage"].clone()
    }

    async fn drafts_of_a_history(&self, many: i32) {
        self.money
            .execute(&format!(
                "INSERT INTO payout_batch_draft (batch_id, merchant_id, currency, payout_day, day_ends_at, \
                   account_id, incarnation, through_order, of_payments, of_amount, passed_order, payments, \
                   amount, sealed_at) \
                 SELECT lpad(to_hex(n), 32, '0')::uuid, n, 'KRW', '2026-01-01', '2026-01-02', 9, incarnation, 1, \
                   1, 1, 1, 1, 1, now() FROM payout_control CROSS JOIN generate_series(1, {many}) n; \
                 INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments, \
                   closed_at, closed_as) \
                 SELECT batch_id, merchant_id, 'KRW', payout_day, 1, 1, now(), 'MOVED' FROM payout_batch_draft \
                   WHERE merchant_id <= {many}; \
                 ANALYZE payout_batch_draft; ANALYZE payout_batch; ANALYZE payout_batch_evidence; \
                 ANALYZE payout_batch_work; ANALYZE payout_batch_reservation"
            ))
            .await;
    }

    async fn plan(&self, sql: &str, binds: &str) -> String {
        self.plan_in("force_generic_plan", sql, binds).await
    }

    pub(super) async fn plan_in(&self, mode: &str, sql: &str, binds: &str) -> String {
        let mut transaction = self.money.owner.begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "SET LOCAL plan_cache_mode = {mode}; PREPARE asked AS {sql}"
        )))
        .execute(&mut *transaction)
        .await
        .unwrap();
        let lines: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) EXECUTE asked ({binds})"
        )))
        .persistent(false)
        .fetch_all(&mut *transaction)
        .await
        .unwrap();
        sqlx::raw_sql("DEALLOCATE asked")
            .execute(&mut *transaction)
            .await
            .unwrap();
        lines.join("\n")
    }
}

fn ids(listed: &Value) -> Vec<&str> {
    listed["batches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|batch| batch["batchId"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_ledger_lists_no_batch_and_the_routes_are_there_without_the_switch() {
    let batches = Batches::start().await;

    for query in ["", "?stuck=true"] {
        assert_eq!(
            batches.seen(query).await,
            json!({"batches": [], "nextAfter": null})
        );
    }
    for (path, status, error) in [
        (
            format!("/{}", Uuid::now_v7()),
            StatusCode::NOT_FOUND,
            "PAYOUT_BATCH_NOT_FOUND",
        ),
        (
            format!("/{}/payments", Uuid::now_v7()),
            StatusCode::NOT_FOUND,
            "PAYOUT_BATCH_NOT_FOUND",
        ),
        (
            "/of-today".to_owned(),
            StatusCode::NOT_FOUND,
            "PAYOUT_BATCH_NOT_FOUND",
        ),
        (
            "?stuck=yes".to_owned(),
            StatusCode::BAD_REQUEST,
            "INVALID_BATCHES_ASKED",
        ),
        (
            "?size=201".to_owned(),
            StatusCode::BAD_REQUEST,
            "INVALID_QUEUE_PAGE",
        ),
        (
            "?after=7".to_owned(),
            StatusCode::BAD_REQUEST,
            "INVALID_QUEUE_PAGE",
        ),
    ] {
        let (answered, body) = batches.money.get(&format!("{BATCHES}{path}")).await;
        assert_eq!(
            (answered, &body["error"]),
            (status, &json!(error)),
            "{path} {body}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_is_followed_from_its_draft_to_the_last_confirmation_and_its_return() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let first = batches.recorded(&merchant, PRICE).await;
    let second = batches.recorded(&merchant, 2 * PRICE).await;

    let draft = batches.closed(&merchant).await;
    let id = &draft["batchId"];
    let filling = batches.detail(id).await["batch"].clone();
    assert_eq!(filling["stage"], "DRAFT_FILLING", "{filling}");
    assert_eq!(filling["since"], draft["queuedAt"]);
    assert_eq!(filling["merchantId"], json!(merchant));
    assert_eq!(
        json!([
            filling["payments"],
            filling["amount"],
            filling["draft"]["payments"]
        ]),
        json!([2, 3 * PRICE, 0])
    );

    batches.post_the_payments().await;
    let made = batches.detail(id).await["batch"].clone();
    assert_eq!(made["stage"], "MADE", "{made}");
    assert_eq!(made["since"], made["madeAt"]);
    assert_eq!(made["draft"]["payments"], 2);

    batches.granted(&made).await;
    let granted = batches.detail(id).await["batch"].clone();
    assert_eq!(granted["stage"], "AT_THE_BANK", "{granted}");
    assert_eq!(granted["since"], granted["grantedAt"]);

    assert_eq!(batches.tell(&made, "MOVEMENT", 70).await, StatusCode::OK);
    let moved = batches.detail(id).await;
    assert_eq!(moved["batch"]["stage"], "CONFIRMING", "{moved}");
    assert_eq!(moved["batch"]["transactionNumber"], "70");
    assert_eq!(moved["statement"], Value::Null);
    let payments = |state: &'static str| {
        let sent = if first.payment_id == sorted(&[&first, &second])[0] {
            [PRICE, 2 * PRICE]
        } else {
            [2 * PRICE, PRICE]
        };
        let payments: Vec<_> = sorted(&[&first, &second])
            .into_iter()
            .zip(sent)
            .map(|(payment, sent)| json!({"paymentId": payment, "sent": sent, "state": state}))
            .collect();
        json!({"payments": payments, "nextAfter": null})
    };
    let of_it = format!("/{}/payments", id.as_str().unwrap());
    assert_eq!(batches.seen(&of_it).await, payments("WAITING"));

    batches.post_the_payments().await;
    let confirmed = batches.detail(id).await["batch"].clone();
    assert_eq!(confirmed["stage"], "CONFIRMED", "{confirmed}");
    assert_eq!(confirmed["since"], confirmed["work"][0]["doneAt"]);
    assert_eq!(confirmed["stuck"], false);
    assert_eq!(batches.seen(&of_it).await, payments("CONFIRMED"));
    let page = batches.seen(&format!("{of_it}?size=1")).await;
    assert_eq!(page["payments"].as_array().unwrap().len(), 1);
    assert_eq!(page["nextAfter"], page["payments"][0]["paymentId"]);
    assert!(ids(&batches.seen("?stuck=true").await).is_empty());

    assert_eq!(batches.tell(&made, "RETURN", 70).await, StatusCode::OK);
    batches.post_the_payments().await;
    let returned = batches.detail(id).await["batch"].clone();
    assert_eq!(returned["stage"], "RETURNED", "{returned}");
    assert_eq!(returned["since"], returned["returnedAt"]);
    assert_eq!(returned["returnNumber"], "1070");
    assert_eq!(batches.seen(&of_it).await, payments("RETURNED"));
    assert_eq!(
        ids(&batches.seen("?stuck=true").await),
        [id.as_str().unwrap()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_goes_from_the_newest_in_pages_and_the_stuck_ones_can_be_read_alone() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let mut made = Vec::new();
    for _ in 0..5 {
        let merchant = new_member();
        batches.recorded(&merchant, PRICE).await;
        let batch = batches.made(&merchant).await;
        batches.granted(&batch).await;
        made.push(batch);
    }
    assert_eq!(batches.tell(&made[0], "HOLD", 0).await, StatusCode::OK);
    batches.close(&made[1], OF_THE_ACCOUNT).await;
    assert_eq!(batches.tell(&made[2], "MOVEMENT", 72).await, StatusCode::OK);
    assert_eq!(batches.tell(&made[2], "RETURN", 72).await, StatusCode::OK);
    let merchant = new_member();
    let paid = batches.recorded(&merchant, PRICE).await;
    let draft = batches.closed(&merchant).await;
    batches
        .money
        .execute(&format!(
            "UPDATE payout_batch_draft SET stopped_at = now(), stopped_because = 'PAYMENT_DIFFERS', \
               stopped_at_payment = {} WHERE batch_id::text = '{}'",
            paid.payment_id,
            draft["batchId"].as_str().unwrap()
        ))
        .await;

    let mut expected: Vec<_> = made
        .iter()
        .chain([&draft])
        .map(|batch| batch["batchId"].as_str().unwrap())
        .collect();
    expected.sort_unstable();
    expected.reverse();
    let mut listed = Vec::new();
    let mut after = String::new();
    loop {
        let page = batches.seen(&format!("?size=4{after}")).await;
        listed.extend(ids(&page).into_iter().map(str::to_owned));
        let Some(next) = page["nextAfter"].as_str() else {
            break;
        };
        after = format!("&after={next}");
    }
    assert_eq!(listed, expected);

    let first = batches.seen("?stuck=true&size=2").await;
    let rest = batches
        .seen(&format!(
            "?stuck=true&size=2&after={}",
            first["nextAfter"].as_str().unwrap()
        ))
        .await;
    assert_eq!(rest["nextAfter"], Value::Null);
    let mut stuck = [ids(&first), ids(&rest)].concat();
    let mut of_the_stuck = [&draft, &made[2], &made[0]]
        .map(|batch| batch["batchId"].as_str().unwrap())
        .to_vec();
    of_the_stuck.sort_unstable();
    of_the_stuck.reverse();
    assert_eq!(stuck, of_the_stuck);
    stuck.clear();

    assert_eq!(batches.stage(&draft["batchId"]).await, "DRAFT_STOPPED");
    assert_eq!(batches.stage(&made[0]["batchId"]).await, "HELD");
    assert_eq!(batches.stage(&made[1]["batchId"]).await, "REFUSED");
    assert_eq!(batches.stage(&made[2]["batchId"]).await, "RETURNED");
    let held = batches.detail(&made[0]["batchId"]).await["batch"].clone();
    assert_eq!(held["held"]["reason"], "TOLD_BY_BANKING", "{held}");
    assert_eq!(held["since"], held["held"]["since"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_draft_leaves_the_list_once_it_is_empty_and_can_still_be_read() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    batches.recorded(&merchant, PRICE).await;
    let draft = batches.closed(&merchant).await;
    let id = draft["batchId"].as_str().unwrap();
    batches.stop().await;
    batches
        .money
        .execute("UPDATE payout_batch_draft SET dropped_at = now(), dropped_because = 'BLOCKED'")
        .await;

    let listed = batches.seen("").await;
    assert_eq!(ids(&listed), [id]);
    assert_eq!(listed["batches"][0]["stage"], "DRAFT_DROPPED");
    assert_eq!(listed["batches"][0]["draft"]["droppedBecause"], "BLOCKED");

    batches.post_the_payments().await;
    assert!(ids(&batches.seen("").await).is_empty());
    assert_eq!(batches.stage(&draft["batchId"]).await, "DRAFT_DROPPED");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_statement_says_of_the_movement_and_of_the_return_whether_a_line_matched() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let merchant = new_member();
    let (_, batch) = batches.granted_batch(&merchant, &[PRICE]).await;
    assert_eq!(batches.tell(&batch, "MOVEMENT", 70).await, StatusCode::OK);
    assert_eq!(batches.tell(&batch, "RETURN", 70).await, StatusCode::OK);
    let id = batch["batchId"].as_str().unwrap();
    batches
        .money
        .execute(&format!(
            "SET session_replication_role = replica; \
             INSERT INTO cash_genesis (account, currency, source, statement_day, revision, document, digest, \
               bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
             VALUES ('jaypay', 'KRW', 'STATEMENT', '2026-01-01', 1, 'd', decode(repeat('00', 32), 'hex'), 0, now(), \
               1, now(), '1', 0, '1'); \
             INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
             VALUES ('jaypay', 'KRW', 'payout-batch-{id}', '2026-01-02', 1, '2026-01-02'); \
             INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
               statement_revision, request_id, amount, occurred_at, first_day, state) \
             VALUES ('jaypay', 'KRW', 'BANK', 9, '2026-01-03', 1, 'return-70', 5, now(), '2026-01-03', \
               'AMOUNT_MISMATCH'); \
             SET session_replication_role = origin"
        ))
        .await;

    assert_eq!(
        batches.detail(&batch["batchId"]).await["statement"],
        json!([
            {"step": "MOVEMENT", "state": "MATCHED", "day": "2026-01-02"},
            {"step": "RETURN", "state": "AMOUNT_MISMATCH", "day": null},
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_matched_line_the_bank_gave_another_request_later_no_longer_agrees() {
    let batches = Batches::with_limits(MANY, MANY, MANY).await;
    let (_, batch) = batches.granted_batch(&new_member(), &[PRICE]).await;
    assert_eq!(batches.tell(&batch, "MOVEMENT", 70).await, StatusCode::OK);
    let id = batch["batchId"].as_str().unwrap();
    batches
        .money
        .execute(&format!(
            "SET session_replication_role = replica; \
             INSERT INTO cash_genesis (account, currency, source, statement_day, revision, document, digest, \
               bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, walk_from) \
             VALUES ('jaypay', 'KRW', 'STATEMENT', '2026-01-01', 1, 'd', decode(repeat('00', 32), 'hex'), 0, now(), \
               1, now(), '1', 0, '1'); \
             INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
             VALUES ('jaypay', 'KRW', 'payout-batch-{id}', '2026-01-02', 1, '2026-01-02'); \
             INSERT INTO cash_allocation_bank (account, currency, request_id, transaction_number, amount, \
               booked_second, booked_nanosecond) \
             VALUES ('jaypay', 'KRW', 'payout-batch-{id}', 70, -5, 0, 0); \
             INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
               statement_revision, request_id, amount, occurred_at, first_day, state, detail) \
             VALUES ('jaypay', 'KRW', 'BANK', 69, '2026-01-02', 2, 'payout-batch-{id}', -5, now(), '2026-01-02', \
                 'UNMATCHED', NULL), \
               ('jaypay', 'KRW', 'BANK', 70, '2026-01-02', 2, 'of-another-transfer', -5, now(), '2026-01-02', \
                 'AMBIGUOUS', 'ALLOCATED_LINE_CHANGED'); \
             SET session_replication_role = origin"
        ))
        .await;

    assert_eq!(
        batches.detail(&batch["batchId"]).await["statement"][0]["state"],
        "CHANGED_AFTER_THE_MATCH"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_reads_as_many_rows_among_twenty_thousand_batches_as_among_a_few() {
    use money_service::adapter::payout_progress::{EVERY, PAYMENTS, STUCK};

    let batches = Batches::start().await;
    batches.drafts_of_a_history(20_000).await;
    batches
        .money
        .execute(
            "INSERT INTO payout_batch_evidence (batch_id, kind, held_because, told_kind, hold_number, told_hold, told_sent_back) \
             SELECT batch_id, 'HOLD', 'TOLD_BY_BANKING', 'HOLD', 1, 1, 'NOTHING' FROM payout_batch WHERE merchant_id % 100 = 0; \
             INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
             SELECT batch_id, 'MOVEMENT', merchant_id FROM payout_batch; \
             ANALYZE payout_batch_evidence",
        )
        .await;

    let last = "'ffffffff-ffff-ffff-ffff-ffffffffffff', 51";
    for (sql, binds) in [
        (EVERY, last),
        (STUCK, last),
        (PAYMENTS, "'00000000-0000-0000-0000-000000000001', 0, 51"),
    ] {
        let plan = batches.plan(sql, binds).await;
        println!("{plan}\n");
        for table in [
            "payout_batch_draft",
            "payout_batch",
            "payout_batch_item",
            "payout_batch_evidence",
        ] {
            assert!(
                !plan.lines().any(|line| line.contains("Seq Scan")
                    && line.contains(&format!("on {table} "))
                    && !line.contains("never executed")),
                "{plan}"
            );
        }
        let most = plan
            .lines()
            .filter_map(|line| line.split("rows=").nth(1))
            .filter_map(|rest| rest.split([' ', '.', ')']).next()?.parse::<i64>().ok())
            .max()
            .unwrap();
        assert!(most <= 153, "{most} rows\n{plan}");
    }
}

impl Batches {
    async fn a_merchant_with_a_long_history_and_two_returns(&self) {
        self.money
            .execute(
                "SET session_replication_role = replica; \
                 INSERT INTO payout_batch_draft (batch_id, merchant_id, currency, payout_day, day_ends_at, \
                   account_id, incarnation, through_order, of_payments, of_amount, passed_order, payments, \
                   amount, sealed_at) \
                 SELECT lpad(to_hex(1048576 + n), 32, '0')::uuid, 5, 'KRW', DATE '2026-01-01' + n, DATE '2026-01-02' + n, \
                   9, incarnation, n * 100, 100, 100, n * 100, 100, 100, now() \
                 FROM payout_control CROSS JOIN generate_series(1, 1001) n; \
                 INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments, \
                   closed_at, closed_as) \
                 SELECT batch_id, 5, 'KRW', payout_day, 100, 100, now(), 'MOVED' FROM payout_batch_draft \
                   WHERE of_payments = 100; \
                 INSERT INTO payout_obligation (payment_id, debit_request_id, entry_key, merchant_id, owed, \
                   offset_kept, sent, provenance) \
                 SELECT n, 'debit-' || n, 'payout:' || n, 5, 1, 0, 1, 'VERIFIED_LEGACY' \
                 FROM generate_series(1, 100000) n; \
                 INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) \
                 SELECT n, 5, n FROM generate_series(1, 100000) n; \
                 INSERT INTO payout_batch_item (batch_id, payment_id, sent, released_at) \
                 SELECT lpad(to_hex(1048576 + (n - 1) / 100 + 1), 32, '0')::uuid, n, 1, \
                   CASE WHEN (n - 1) / 100 + 1 IN (100, 200) THEN now() END \
                 FROM generate_series(1, 100000) n; \
                 INSERT INTO payout_batch_item (batch_id, payment_id, sent, sent_again) \
                 SELECT lpad(to_hex(1048576 + 1001), 32, '0')::uuid, n, 1, true FROM generate_series(19901, 20000) n; \
                 INSERT INTO payout_batch_reservation (batch_id, attempt_key, account_id, amount, incarnation, \
                   control_revision, round_id) \
                 SELECT batch_id, 'payout-batch-' || batch_id, 9, amount, incarnation, 1, 1 \
                 FROM payout_batch CROSS JOIN payout_control; \
                 INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
                 SELECT batch_id, 'MOVEMENT', 1000000 + payout_day - DATE '2026-01-01' FROM payout_batch \
                 WHERE amount = 100; \
                 INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number, return_request_id) \
                 SELECT batch_id, 'RETURN', 2000000 + payout_day - DATE '2026-01-01', 'return-' || batch_id \
                 FROM payout_batch WHERE amount = 100 AND payout_day - DATE '2026-01-01' IN (100, 200); \
                 SET session_replication_role = origin; \
                 ANALYZE",
            )
            .await;
    }
}

fn reads_no_table_whole(plan: &str, at_most: i64) {
    for table in [
        "payout_obligation",
        "payout_batch_draft",
        "payout_batch",
        "payout_batch_item",
        "payout_batch_evidence",
        "payout_batch_reservation",
    ] {
        assert!(
            !plan.lines().any(|line| line.contains("Seq Scan")
                && line.contains(&format!("on {table} "))
                && !line.contains("never executed")),
            "{plan}"
        );
    }
    let most = plan
        .lines()
        .filter_map(|line| line.split("rows=").nth(1))
        .filter_map(|rest| rest.split([' ', '.', ')']).next()?.parse::<i64>().ok())
        .max()
        .unwrap();
    assert!(most <= at_most, "{most} rows\n{plan}");
}

#[tokio::test(flavor = "multi_thread")]
async fn returned_money_is_read_from_the_returned_batches_and_not_from_the_history_of_the_merchant()
{
    use money_service::adapter::{
        payout_batch::{RETURNED_AND_FREE, SENT_BEFORE},
        payout_progress::{EVERY, STUCK},
    };

    let batches = Batches::start().await;
    batches.drafts_of_a_history(20_000).await;
    batches
        .money
        .execute(
            "INSERT INTO payout_batch_evidence (batch_id, kind, transaction_number) \
             SELECT batch_id, 'MOVEMENT', merchant_id FROM payout_batch",
        )
        .await;
    batches
        .a_merchant_with_a_long_history_and_two_returns()
        .await;
    let free: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT batch_id FROM ({RETURNED_AND_FREE}) free"
    )))
    .bind(5_i64)
    .bind(None::<Uuid>)
    .fetch_all(batches.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(free, [Uuid::from_u128(1_048_576 + 100)]);

    let last = "'ffffffff-ffff-ffff-ffff-ffffffffffff', 51";
    for mode in ["force_generic_plan", "force_custom_plan"] {
        for (sql, binds) in [
            (RETURNED_AND_FREE, "5, NULL"),
            (
                RETURNED_AND_FREE,
                "5, '00000000-0000-0000-0000-0000001003e9'",
            ),
            (SENT_BEFORE, "'00000000-0000-0000-0000-0000001003e9'"),
            (EVERY, last),
            (STUCK, last),
        ] {
            let plan = batches.plan_in(mode, sql, binds).await;
            println!("{mode} {binds}\n{plan}\n");
            reads_no_table_whole(&plan, 1_100);
        }
    }
}
