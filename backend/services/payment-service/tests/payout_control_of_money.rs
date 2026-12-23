mod support;

use std::sync::{Arc, Barrier};

use payment_service::{
    application::SettlementRun, failpoints::SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Row;
use support::{
    Payment, Postgres,
    money::{BALANCED, LOPSIDED, Money},
};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const MANAGER: &str = "manager-kim";

struct Controlled {
    service: Arc<Payment>,
    money: Arc<Money>,
}

impl Controlled {
    async fn beside_money_holding(ledger: &'static str) -> Self {
        let postgres = Postgres::start().await;
        let money = Arc::new(Money::beside(&postgres, ledger).await);
        let service = Payment::as_its_database_is_beside(postgres, money.clone(), true).await;
        money
            .is_adopted_by(&service.payments, &service.database)
            .await;
        Self {
            service: Arc::new(service),
            money,
        }
    }

    fn merchant(&self) -> String {
        self.service
            .jaypay
            .merchant_with_account(ACCOUNT.0, ACCOUNT.1)
    }

    async fn in_money(&self, sql: &'static str) -> i64 {
        self.money.scalar(sql).await
    }

    async fn changes(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT change FROM payout_authority_change ORDER BY change_id")
            .fetch_all(self.service.database.pool())
            .await
            .unwrap()
    }

    async fn stopped(&self, command_key: &str) -> Value {
        let (status, opened) = self
            .manager(
                "/settlement/payout-stop",
                by_the_manager(json!({"commandKey": command_key})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        opened
    }

    async fn incarnation(&self) -> String {
        sqlx::query_scalar("SELECT activation ->> 'incarnation' FROM payout_authority")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

struct Suspended {
    resumed: Arc<Barrier>,
    run: tokio::task::JoinHandle<SettlementRun>,
    point: &'static str,
}

impl Suspended {
    async fn at(service: &Arc<Payment>, point: &'static str) -> Self {
        let reached = Arc::new(Barrier::new(2));
        let resumed = Arc::new(Barrier::new(2));
        let (reaches, waits) = (reached.clone(), resumed.clone());
        fail_parallel::cfg_callback(service.payments.failpoints(), point, move || {
            tokio::task::block_in_place(|| {
                reaches.wait();
                waits.wait();
            });
        })
        .unwrap();
        let payments = service.payments.clone();
        let run = tokio::spawn(async move { payments.settle_paid_payments().await.unwrap() });
        tokio::task::spawn_blocking(move || reached.wait())
            .await
            .unwrap();
        Self {
            resumed,
            run,
            point,
        }
    }

    async fn resume(self, service: &Payment) -> SettlementRun {
        fail_parallel::remove(service.payments.failpoints(), self.point);
        tokio::task::spawn_blocking(move || self.resumed.wait())
            .await
            .unwrap();
        self.run.await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_committed_after_the_run_read_the_control_keeps_a_recorded_payout_from_the_bank() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let paid = controlled.service.paid(&controlled.merchant(), 9700).await;
    let suspended = Suspended::at(&controlled.service, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND).await;
    controlled.stopped("stop-after-the-read").await;

    suspended.resume(&controlled.service).await;
    let again = controlled.run().await;

    assert_eq!(again, SettlementRun::PayoutsStopped);
    assert_eq!(controlled.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(controlled.payouts().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_that_keeps_all_of_it_back_is_not_settled_under_a_stop_committed_after_the_read() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let paid = controlled.service.paid(&controlled.merchant(), 9700).await;
    sqlx::query(
        "UPDATE payment SET payout_started_at = now(), payout_owed = 9700, payout_offset = 9700 \
         WHERE payment_id = $1",
    )
    .bind(paid)
    .execute(controlled.service.database.pool())
    .await
    .unwrap();
    let suspended = Suspended::at(&controlled.service, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND).await;
    controlled.stopped("stop-after-the-read").await;

    suspended.resume(&controlled.service).await;

    assert_eq!(controlled.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(
        controlled.service.jaypay.confirmed_payouts(),
        Vec::<String>::new()
    );
    let status: String =
        sqlx::query_scalar("SELECT payment_status FROM payment WHERE payment_id = $1")
            .bind(paid)
            .fetch_one(controlled.service.database.pool())
            .await
            .unwrap();
    assert_eq!(status, "PAID");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recorded_payout_is_not_sent_while_a_reconciliation_of_money_is_past_its_deadline() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let paid = controlled.service.paid(&controlled.merchant(), 9700).await;
    sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
           (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
         VALUES ('SCHEDULED', now(), 3, 'late', 'RUNNING', now() - interval '2 minutes', \
           now() - interval '1 minute')",
    )
    .execute(controlled.money.database.pool())
    .await
    .unwrap();

    controlled.run().await;

    assert_eq!(controlled.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(controlled.payouts().await, 0);

    sqlx::query("DELETE FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'")
        .execute(controlled.money.database.pool())
        .await
        .unwrap();
    controlled.run().await;

    assert_eq!(
        controlled.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_the_ledger_recorded_before_is_sent_once_the_control_lets_it() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let merchant = controlled.merchant();
    let paid = controlled.service.paid(&merchant, 9700).await;
    controlled
        .service
        .jaypay
        .with(|ledger| ledger.records_lost = 1);

    controlled.run().await;
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
    controlled.service.jaypay.with(|ledger| {
        let asked = json!({
            "paymentId": paid.to_string(),
            "debitRequestId": format!("payment-{paid}-decrease"),
            "merchantId": merchant,
            "amount": 9700,
            "offset": 0,
        });
        ledger.recorded_payouts.insert(paid.to_string(), asked);
    });
    controlled.run().await;

    assert_eq!(
        controlled.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

impl Controlled {
    async fn manager(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.service
            .send_once(
                self.service
                    .client()
                    .post(format!("{}{path}", self.service.service))
                    .header("x-jaypay-staff", MANAGER)
                    .json(&body),
            )
            .await
    }

    async fn stop_now(&self) -> Value {
        self.service.payout_stop().await
    }

    async fn run(&self) -> SettlementRun {
        self.service.payments.settle_paid_payments().await.unwrap()
    }

    async fn payouts(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM payout")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }
}

fn by_the_manager(mut body: Value) -> Value {
    body["reasonCode"] = json!("OTHER");
    body["reason"] = json!("The payouts were looked at");
    body["reference"] = json!("CASE-729");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stop_is_the_block_of_money_and_a_lift_names_the_block_and_what_was_read() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let paid = controlled.service.paid(&controlled.merchant(), 9700).await;
    controlled.stopped("stop-of-every-payout").await;

    let now = controlled.stop_now().await;
    assert_eq!(now["authority"], "MONEY");
    assert_eq!(now["stopped"], true);
    assert_eq!(now["cause"], "STAFF");
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["control"]["read"], true);
    assert_eq!(now["control"]["blocks"][0]["blockId"], now["blockId"]);
    assert_eq!(controlled.run().await, SettlementRun::PayoutsStopped);
    assert_eq!(
        controlled.service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );
    let metrics = controlled.service.metrics().await;
    for state in [
        r#"jaypay_settlement_payout_authority{state="LEGACY"} 0"#,
        r#"jaypay_settlement_payout_authority{state="CUTOVER"} 0"#,
        r#"jaypay_settlement_payout_authority{state="MONEY"} 1"#,
    ] {
        assert!(metrics.contains(state), "{state} is not in {metrics}");
    }

    let unnamed = controlled
        .manager("/settlement/payout-stop/lift", by_the_manager(json!({})))
        .await;
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "PAYOUT_COMMAND_NOT_NAMED");
    let stale = controlled
        .manager(
            "/settlement/payout-stop/lift",
            by_the_manager(json!({
                "commandKey": "lift-stale",
                "blockId": now["blockId"],
                "incarnation": now["control"]["incarnation"],
                "revision": now["control"]["revision"].as_i64().unwrap() - 1,
            })),
        )
        .await;
    assert_eq!(stale.0, StatusCode::CONFLICT, "{}", stale.1);
    assert_eq!(stale.1["error"], "PAYOUT_CONTROL_REFUSED");
    assert_eq!(stale.1["answeredError"], "STALE_EVIDENCE");
    assert_eq!(controlled.stop_now().await["stopped"], true);

    let lift = by_the_manager(json!({
        "commandKey": "lift-1",
        "blockId": now["blockId"],
        "incarnation": now["control"]["incarnation"],
        "revision": now["control"]["revision"],
    }));
    let (status, lifted) = controlled
        .manager("/settlement/payout-stop/lift", lift.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED");
    assert_eq!(lifted["authority"], "MONEY");
    let replayed = controlled
        .manager("/settlement/payout-stop/lift", lift.clone())
        .await;
    assert_eq!(replayed, (StatusCode::OK, lifted.clone()));
    let mut another = lift;
    another["commandKey"] = json!("lift-2");
    let again = controlled
        .manager("/settlement/payout-stop/lift", another)
        .await;
    assert_eq!(again.0, StatusCode::CONFLICT, "{}", again.1);
    assert_eq!(again.1["error"], "PAYOUTS_NOT_STOPPED");

    let now = controlled.stop_now().await;
    assert_eq!(now["stopped"], false);
    assert_eq!(now["newPayoutsStart"], true);
    assert_eq!(
        controlled.service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    controlled.run().await;
    assert_eq!(
        controlled.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_of_one_merchant_is_one_command_and_holds_only_its_payouts() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let stopped = controlled.merchant();
    let other = controlled
        .service
        .jaypay
        .merchant_with_account("jaybank", "100-2");
    let held = controlled.service.paid(&stopped, 9700).await;
    let free = controlled.service.paid(&other, 9700).await;

    let unnamed = controlled
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"merchantId": stopped})),
        )
        .await;
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    let stop = by_the_manager(json!({"merchantId": format!("0{stopped}"), "commandKey": "stop-1"}));
    let (status, opened) = controlled
        .manager("/settlement/payout-stop", stop.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["outcome"], "OPENED");
    let replayed = controlled.manager("/settlement/payout-stop", stop).await;
    assert_eq!(replayed, (StatusCode::OK, opened.clone()));
    let another = controlled
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"merchantId": stopped, "commandKey": "stop-2"})),
        )
        .await;
    assert_eq!(another.0, StatusCode::CONFLICT, "{}", another.1);
    assert_eq!(another.1["error"], "PAYOUTS_ALREADY_STOPPED");
    assert_eq!(
        controlled
            .in_money("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await,
        1
    );

    let now = controlled.stop_now().await;
    assert_eq!(now["stopped"], false);
    let (status, merchants) = controlled
        .service
        .get("/settlement/payout-stop/merchants")
        .await;
    assert_eq!(status, StatusCode::OK, "{merchants}");
    assert_eq!(merchants[0]["merchantId"], stopped);
    assert_eq!(merchants[0]["blockId"], opened["blockId"]);
    let export = reqwest::Client::new()
        .get(format!(
            "{}/settlement/payout-stop/merchants/export",
            controlled.service.service
        ))
        .header("x-jaypay-staff", MANAGER)
        .header("x-jaypay-staff-roles", "settlement-viewer")
        .header("x-jaypay-staff-groups", "finance,risk")
        .send()
        .await
        .unwrap();
    assert_eq!(export.status(), StatusCode::OK);
    let exported = export.text().await.unwrap();
    let lines: Vec<&str> = exported.lines().collect();
    assert_eq!(lines.len(), 2, "{exported}");
    assert!(lines[0].ends_with(",authority,blockId"), "{exported}");
    assert!(
        lines[1].ends_with(&format!(",MONEY,{}", opened["blockId"])),
        "{exported}"
    );
    controlled.run().await;
    assert_eq!(
        controlled.service.jaypay.asked_ids(),
        [format!("settlement-{free}")]
    );
    let (status, unpaid) = controlled.service.get("/settlement/unpaid-payments").await;
    assert_eq!(status, StatusCode::OK, "{unpaid}");
    let waiting: Vec<(i64, &str)> = unpaid
        .as_array()
        .unwrap()
        .iter()
        .map(|payment| {
            (
                payment["paymentId"].as_i64().unwrap(),
                payment["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(waiting, [(held, "MERCHANT_PAYOUTS_STOPPED")]);

    let (status, lifted) = controlled
        .manager(
            "/settlement/payout-stop/lift",
            by_the_manager(json!({
                "merchantId": stopped,
                "commandKey": "lift-1",
                "blockId": opened["blockId"],
                "incarnation": now["control"]["incarnation"],
                "revision": now["control"]["revision"],
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    controlled.run().await;
    assert!(
        controlled
            .service
            .jaypay
            .asked_ids()
            .contains(&format!("settlement-{held}"))
    );
    let (_, unpaid) = controlled.service.get("/settlement/unpaid-payments").await;
    assert_eq!(unpaid, json!([]));

    let history: Vec<(i64, String, Option<String>)> = sqlx::query(closed_blocks_of_the_runbook())
        .fetch_all(controlled.money.database.pool())
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get("block_id"), row.get("kind"), row.get("staff")))
        .collect();
    let block = opened["blockId"].as_i64().unwrap();
    let staff = history[0].2.clone();
    assert!(staff.is_some(), "{history:?}");
    assert_eq!(
        history,
        [
            (block, "OPENED".to_owned(), staff.clone()),
            (block, "OBSERVED".to_owned(), staff.clone()),
            (block, "LIFTED".to_owned(), staff)
        ]
    );
}

fn closed_blocks_of_the_runbook() -> &'static str {
    let runbook = include_str!("../../../../docs/runbooks/payout-stop.md");
    let (_, after) = runbook.split_once("```sql\n").unwrap();
    let (statement, _) = after.split_once(";\n```").unwrap();
    statement
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_that_is_not_the_one_activated_starts_nothing_and_shows_no_all_clear() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    controlled.service.paid(&controlled.merchant(), 9700).await;
    sqlx::raw_sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(controlled.money.database.pool())
        .await
        .unwrap();

    let now = controlled.stop_now().await;

    assert_eq!(now["authority"], "MONEY");
    assert_eq!(now["stopped"], true);
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["control"]["read"], false);
    assert_eq!(controlled.run().await, SettlementRun::ControlUnread);
    assert_eq!(
        controlled.service.jaypay.payout_records(),
        Vec::<String>::new()
    );
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
    let (status, merchants) = controlled
        .service
        .get("/settlement/payout-stop/merchants")
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{merchants}");
    assert_eq!(merchants["error"], "PAYOUT_CONTROL_NOT_READ");
}

const INCARNATION_OF_MONEY_REPLACED: &str = "\
UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()";

const INCARNATION_ADOPTED: &str = "\
WITH adopted AS ( \
    UPDATE payout_authority \
    SET activation = jsonb_set(activation, '{incarnation}', to_jsonb($2::text)) \
    WHERE state = 'MONEY' AND activation ->> 'incarnation' = $1 \
    RETURNING cutover_id) \
INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
SELECT cutover_id, 'INCARNATION_ADOPTED', $3, \
       jsonb_build_object('from', $1::text, 'to', $2::text, 'reference', $4::text) \
FROM adopted";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_of_money_restored_under_a_new_incarnation_decides_again_once_it_is_adopted_by_hand()
 {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let paid = controlled.service.paid(&controlled.merchant(), 9700).await;
    let activated = controlled.incarnation().await;
    sqlx::raw_sql(INCARNATION_OF_MONEY_REPLACED)
        .execute(controlled.money.database.pool())
        .await
        .unwrap();
    assert_eq!(controlled.run().await, SettlementRun::ControlUnread);
    let restored: String = sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
        .fetch_one(controlled.money.database.pool())
        .await
        .unwrap();

    let adopt = |from: String, to: String| {
        let pool = controlled.service.database.pool().clone();
        async move {
            sqlx::query(INCARNATION_ADOPTED)
                .bind(from)
                .bind(to)
                .bind("kim")
                .bind("INCIDENT-729")
                .execute(&pool)
                .await
                .unwrap()
                .rows_affected()
        }
    };
    assert_eq!(adopt(restored.clone(), restored.clone()).await, 0);
    assert_eq!(controlled.run().await, SettlementRun::ControlUnread);
    assert_eq!(adopt(activated.clone(), restored.clone()).await, 1);
    assert_eq!(adopt(activated, restored.clone()).await, 0);

    let now = controlled.stop_now().await;
    assert_eq!(now["control"]["read"], true);
    assert_eq!(now["control"]["incarnation"], restored);
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["newPayoutsHeldBy"], "EVIDENCE_TOO_OLD");
    assert_ne!(controlled.run().await, SettlementRun::ControlUnread);
    assert_eq!(controlled.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(
        controlled.changes().await.last().map(String::as_str),
        Some("INCARNATION_ADOPTED")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_block_of_the_ledger_is_lifted_only_by_a_reconciliation_of_money() {
    let controlled = Controlled::beside_money_holding(LOPSIDED).await;
    controlled.service.paid(&controlled.merchant(), 9700).await;

    let now = controlled.stop_now().await;
    assert_eq!(now["stopped"], true);
    assert_eq!(now["cause"], "LEDGER_DOES_NOT_RECONCILE");
    assert_eq!(now["stoppedBy"], Value::Null);
    let (status, refused) = controlled
        .manager(
            "/settlement/payout-stop/lift",
            by_the_manager(json!({"commandKey": "lift-ledger-1", "blockId": now["blockId"]})),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_CONTROL_REFUSED");
    assert_eq!(refused["answeredError"], "LEDGER_MISMATCH_FOUND");
    assert_eq!(controlled.stop_now().await["stopped"], true);
    assert_eq!(controlled.run().await, SettlementRun::PayoutsStopped);
    assert_eq!(controlled.service.jaypay.asked_ids(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_read_names_what_keeps_new_payouts_from_starting_without_a_block() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let now = controlled.stop_now().await;
    assert_eq!(now["newPayoutsStart"], true, "{now}");
    assert_eq!(now.get("newPayoutsHeldBy"), None, "{now}");
    assert_eq!(now["control"]["runsPastTheirDeadline"], 0);

    sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
           (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
         VALUES ('SCHEDULED', now(), 3, 'late', 'RUNNING', now() - interval '2 minutes', \
           now() - interval '1 minute')",
    )
    .execute(controlled.money.database.pool())
    .await
    .unwrap();
    let late = controlled.stop_now().await;
    assert_eq!(late["stopped"], false, "{late}");
    assert_eq!(late["newPayoutsStart"], false, "{late}");
    assert_eq!(late["newPayoutsHeldBy"], "RUN_PAST_ITS_DEADLINE");
    assert_eq!(late["control"]["runsPastTheirDeadline"], 1);

    sqlx::query("DELETE FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'")
        .execute(controlled.money.database.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = started_at - interval '1 hour', \
           deadline_at = deadline_at - interval '1 hour', read_at = read_at - interval '1 hour', \
           ended_at = ended_at - interval '1 hour' \
         WHERE outcome = 'COMPLETED'",
    )
    .execute(controlled.money.database.pool())
    .await
    .unwrap();
    let old = controlled.stop_now().await;
    assert_eq!(old["stopped"], false, "{old}");
    assert_eq!(old["newPayoutsStart"], false, "{old}");
    assert_eq!(old["newPayoutsHeldBy"], "EVIDENCE_TOO_OLD");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_of_a_block_that_money_lifted_names_a_reason_and_holds_no_payout() {
    let controlled = Controlled::beside_money_holding(BALANCED).await;
    let merchant = controlled.merchant();
    controlled.run().await;
    let paid = controlled.service.paid(&merchant, 9700).await;
    sqlx::query(
        "INSERT INTO payout_block_read (block_id, merchant_number, cause, opened_at) \
         VALUES (99, $1::bigint, 'STAFF', now())",
    )
    .bind(&merchant)
    .execute(controlled.service.database.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE payout_control_read SET revision = 9223372036854775807")
        .execute(controlled.service.database.pool())
        .await
        .unwrap();

    controlled.run().await;

    assert_eq!(
        controlled.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}
