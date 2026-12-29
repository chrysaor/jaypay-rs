mod support;

use payment_service::Policy;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres};
use uuid::Uuid;

const WAITS: &str = "/payment/payout-progress/waits";
const BATCHES: &str = "/payment/payout-progress/batches";
const JOB: &str = "pay-merchants-by-batch";

async fn read(service: &Payment, path: &str) -> Value {
    let (status, answer) = service.get(path).await;
    assert_eq!(status, StatusCode::OK, "{path} {answer}");
    answer
}

async fn execute(service: &Payment, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(service.database.pool())
        .await
        .unwrap();
}

async fn paying_by_batch() -> Payment {
    let mut policy = Policy::default();
    policy.payouts.in_batches = true;
    Payment::start_with(Postgres::start().await, policy).await
}

fn merchants(listed: &Value) -> Vec<&str> {
    listed["waits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|wait| wait["merchantId"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_waits_are_read_oldest_first_in_pages_with_a_reason_this_build_does_not_know() {
    let service = paying_by_batch().await;
    let batch = Uuid::now_v7();
    execute(
        &service,
        &format!(
            "INSERT INTO payout_batch_wait (merchant_id, reason, since, amount, waits_for, noted_at) VALUES \
             (71, 'OVER_THE_MAXIMUM', '2027-01-05T00:01:00Z', 152000000, NULL, '2027-01-06T00:00:00Z'), \
             (72, 'BATCH_BEING_MADE', '2027-01-04T00:01:00Z', 500, '{batch}', '2027-01-06T00:00:00Z'), \
             (73, 'A_REASON_OF_LATER', '2027-01-05T00:01:00Z', 700, NULL, '2027-01-06T00:00:00Z'), \
             (74, 'HOLIDAYS_NOT_LISTED', '2027-01-03T00:01:00Z', 900, NULL, '2027-01-06T00:00:00Z')"
        ),
    )
    .await;

    let listed = read(&service, WAITS).await;
    assert_eq!(merchants(&listed), ["74", "72", "71", "73"]);
    assert_eq!(listed["paysByBatch"], true);
    assert_eq!(listed["nextAfter"], Value::Null);
    assert_eq!(
        listed["waits"][1],
        json!({
            "merchantId": "72", "reason": "BATCH_BEING_MADE", "since": "2027-01-04T00:01:00Z",
            "amount": 500, "waitsFor": batch.to_string(), "notedAt": "2027-01-06T00:00:00Z",
            "stuck": false,
        })
    );

    let first = read(&service, &format!("{WAITS}?stuck=true&size=2")).await;
    assert_eq!(merchants(&first), ["74", "71"]);
    let next = first["nextAfter"].as_str().unwrap();
    let rest = read(&service, &format!("{WAITS}?stuck=true&size=2&after={next}")).await;
    assert_eq!(merchants(&rest), ["73"]);
    assert_eq!(rest["waits"][0]["reason"], "A_REASON_OF_LATER");
    assert_eq!(rest["nextAfter"], Value::Null);

    for (query, error) in [
        ("?stuck=false", "INVALID_WAITS_ASKED"),
        ("?stuck=true&stuck=true", "INVALID_WAITS_ASKED"),
        ("?size=0", "INVALID_QUEUE_PAGE"),
        ("?after=7", "INVALID_QUEUE_PAGE"),
    ] {
        let (status, body) = service.get(&format!("{WAITS}{query}")).await;
        assert_eq!(
            (status, &body["error"]),
            (StatusCode::BAD_REQUEST, &json!(error)),
            "{query} {body}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_settlement_of_the_batches_of_a_page_is_read_by_their_ids() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let settled = service.paid(&merchant, 970).await;
    let settled = service.in_a_batch(settled, Some(90_117)).await;
    execute(
        &service,
        "UPDATE payout_batch SET payout_day = '2026-01-01'",
    )
    .await;
    let open = service.paid(&merchant, 970).await;
    let open = service.in_a_batch(open, None).await;
    let unknown = Uuid::now_v7();

    let listed = read(
        &service,
        &format!("{BATCHES}?batchId={settled}&batchId={open}&batchId={unknown}"),
    )
    .await;
    let of = |id: Uuid| {
        listed["batches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|batch| batch["batchId"] == id.to_string())
    };
    assert_eq!(listed["batches"].as_array().unwrap().len(), 2, "{listed}");
    assert!(of(unknown).is_none());
    let settled = of(settled).unwrap();
    assert_eq!(settled["outcome"], "MOVED");
    assert_eq!(
        json!([settled["settledPayments"], settled["payments"]]),
        json!([1, 1])
    );
    assert!(settled["settledAt"].is_string(), "{settled}");
    let open = of(open).unwrap();
    assert_eq!(
        json!([open["outcome"], open["settledPayments"], open["settledAt"]]),
        json!([null, 0, null])
    );

    let too_many = vec![format!("batchId={unknown}"); 201].join("&");
    for query in ["", "batchId=7", "batch=7", too_many.as_str()] {
        let (status, body) = service.get(&format!("{BATCHES}?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"], "INVALID_BATCHES_ASKED", "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_job_that_pays_by_batch_is_listed_and_paused_also_while_its_switch_is_off() {
    for on in [false, true] {
        let service = if on {
            paying_by_batch().await
        } else {
            Payment::start().await
        };
        assert_eq!(read(&service, WAITS).await["paysByBatch"], on);

        let listed = read(&service, "/payment/jobs").await;
        let jobs = listed["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(), 2, "{listed}");
        assert_eq!(jobs[0].get("switchedOn"), None, "{listed}");
        assert_eq!(jobs[1]["name"], JOB);
        assert_eq!(jobs[1]["switchedOn"], on);
        assert_eq!(jobs[1]["periodSeconds"], 300);

        let act = async |action: &str, more: Value| {
            let mut body = json!({
                "requestKey": Uuid::now_v7().to_string(), "reasonCode": "SYSTEM_FAULT",
                "reason": "The bank asked us to wait", "reference": "OPS-1073",
            });
            body.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            service
                .send(
                    reqwest::Client::new()
                        .post(format!("{}/payment/jobs/{JOB}/{action}", service.service))
                        .header("x-jaypay-staff", "admin-lee")
                        .json(&body),
                )
                .await
        };
        let until: String = sqlx::query_scalar(
            "SELECT to_char(now() AT TIME ZONE 'UTC' + interval '1 hour', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
        )
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        let (status, paused) = act("pause", json!({ "until": until })).await;
        assert_eq!(status, StatusCode::OK, "{paused}");
        assert_eq!(paused["job"]["name"], JOB);
        let (status, refused) = act("run-now", json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "JOB_PAUSED");
        let (status, resumed) = act("resume", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{resumed}");
        let (status, asked) = act("run-now", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{asked}");
        assert_eq!(asked["job"]["states"], json!(["RUN_ASKED"]));
        let check = read(&service, "/payment/jobs/check-payments-against-the-ledger").await;
        assert_eq!(check["states"], json!(["IDLE"]), "{check}");
        let changes = read(&service, &format!("/payment/jobs/{JOB}/changes")).await;
        assert_eq!(changes["changes"].as_array().unwrap().len(), 3, "{changes}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_the_waits_reads_no_more_rows_than_it_shows() {
    use payment_service::adapter::payout_progress::{EVERY_WAIT, STUCK_WAITS};

    let service = Payment::start().await;
    execute(
        &service,
        "INSERT INTO payout_batch_wait (merchant_id, reason, since, amount) \
         SELECT n, CASE WHEN n % 100 = 0 THEN 'BLOCKED' ELSE 'BATCH_BEING_MADE' END, \
           now() - n * interval '1 second', n FROM generate_series(1, 20000) n; \
         ANALYZE payout_batch_wait",
    )
    .await;
    for sql in [EVERY_WAIT, STUCK_WAITS] {
        let mut transaction = service.database.pool().begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "SET LOCAL plan_cache_mode = force_generic_plan; PREPARE asked AS {sql}"
        )))
        .execute(&mut *transaction)
        .await
        .unwrap();
        let plan: Vec<String> = sqlx::query_scalar(
            "EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) EXECUTE asked ('epoch', 0, 51)",
        )
        .persistent(false)
        .fetch_all(&mut *transaction)
        .await
        .unwrap();
        let plan = plan.join("\n");
        println!("{plan}\n");
        assert!(plan.contains("Index Scan"), "{plan}");
        assert!(
            !plan.contains("Sort") && !plan.contains("Rows Removed"),
            "{plan}"
        );
        assert!(plan.contains("rows=51"), "{plan}");
        sqlx::raw_sql("DEALLOCATE asked")
            .execute(&mut *transaction)
            .await
            .unwrap();
    }
}
