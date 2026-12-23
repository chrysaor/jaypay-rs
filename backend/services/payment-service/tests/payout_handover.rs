mod support;

use std::{
    collections::HashMap,
    sync::{Arc, Barrier},
};

use axum::Router;
use payment_service::failpoints::{
    HANDOVER_AFTER_IMPORT, HANDOVER_BEFORE_FINALIZE, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND,
    SETTLEMENT_BEFORE_PERMIT_TO_SEND, SETTLEMENT_BEFORE_TRANSFER,
};
use payment_service::{
    application::{HandoverTerms, PaymentUseCases, SettlementRun},
    domain::{Reason, ReasonCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Row;
use support::{
    Payment, Postgres,
    money::{BALANCED, EMPTY, LOPSIDED, Money},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const ADMIN: &str = "admin-kim";
const MANAGER: &str = "manager-kim";

struct Handover {
    service: Arc<Payment>,
    money: Arc<Money>,
}

impl Handover {
    async fn beside_money_holding(ledger: &'static str) -> Self {
        let postgres = Postgres::start().await;
        let money = Arc::new(Money::used_before_the_handover(&postgres, ledger).await);
        let service = Payment::before_the_handover_beside(postgres, money.routes()).await;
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

    async fn admin(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.service
            .send_once(
                reqwest::Client::new()
                    .post(format!("{}{path}", self.service.service))
                    .header("x-jaypay-staff", ADMIN)
                    .header("x-jaypay-staff-roles", "settlement-admin")
                    .header("x-jaypay-staff-groups", "finance,risk")
                    .json(&reasoned(body)),
            )
            .await
    }

    async fn stopped_by_staff(&self, merchant: Option<&str>) -> i64 {
        let mut body = json!({"reasonCode": "OTHER", "reason": "The payouts are looked at", "reference": "CASE-729"});
        if let Some(merchant) = merchant {
            body["merchantId"] = json!(merchant);
        }
        let (status, stop) = self
            .service
            .send(
                self.service
                    .client()
                    .post(format!("{}/settlement/payout-stop", self.service.service))
                    .header("x-jaypay-staff", MANAGER)
                    .json(&body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{stop}");
        self.service
            .count("SELECT max(stop_id) FROM payout_stop")
            .await
    }

    async fn paused(&self) -> Value {
        let (status, cutover) = self
            .admin(
                "/settlement/payout-authority/pause",
                json!({"environment": "test", "evidence": {"instances": 1}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{cutover}");
        cutover
    }

    async fn activation(&self, empty_ledger_accepted: bool) -> (StatusCode, Value) {
        self.admin(
            "/settlement/payout-authority/activation",
            json!({
                "evidenceMaxAgeSeconds": 300,
                "emptyLedgerAccepted": empty_ledger_accepted,
                "preflight": {"callersOfTheOldRoutes": 0},
            }),
        )
        .await
    }

    async fn authority(&self) -> Value {
        let (status, authority) = self
            .service
            .send_once(
                reqwest::Client::new()
                    .get(format!(
                        "{}/settlement/payout-authority",
                        self.service.service
                    ))
                    .header("x-jaypay-staff", ADMIN)
                    .header("x-jaypay-staff-roles", "settlement-admin")
                    .header("x-jaypay-staff-groups", "finance"),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{authority}");
        authority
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
}

fn shape(kept: &Value) -> Value {
    match kept {
        Value::Object(fields) => fields
            .iter()
            .map(|(field, kept)| (field.clone(), shape(kept)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(items) => items.iter().map(shape).collect(),
        Value::String(text) if text.starts_with("payment-handover-") => json!("a handover key"),
        Value::String(text) if OffsetDateTime::parse(text, &Rfc3339).is_ok() => json!("an instant"),
        Value::String(text) if uuid::Uuid::parse_str(text).is_ok() => json!("a uuid"),
        Value::String(text) if text.starts_with("admin-") => json!("an admin"),
        kept => kept.clone(),
    }
}

async fn left_by_a_handover(payment: &Payment, money: &Money) -> Vec<(&'static str, Value)> {
    let mut left = Vec::new();
    for (pool, table, order) in [
        (payment.database.pool(), "payout_authority", "1"),
        (
            payment.database.pool(),
            "payout_authority_change",
            "change_id",
        ),
        (payment.database.pool(), "payout_handover_receipt", "1"),
        (payment.database.pool(), "payout_stop", "1"),
        (money.database.pool(), "payout_control", "1"),
        (money.database.pool(), "payout_control_activation", "1"),
        (money.database.pool(), "payout_control_command", "1"),
        (money.database.pool(), "payout_block", "1"),
    ] {
        let rows: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT coalesce(jsonb_agg(to_jsonb(kept)), '[]') FROM (SELECT * FROM {table} ORDER BY {order}) kept"
        )))
        .fetch_one(pool)
        .await
        .unwrap();
        left.push((table, shape(&rows)));
    }
    left
}

fn differing(one: &Value, other: &Value) -> Vec<String> {
    let (one, other) = (one.as_object().unwrap(), other.as_object().unwrap());
    assert_eq!(
        one.keys().collect::<Vec<_>>(),
        other.keys().collect::<Vec<_>>()
    );
    one.iter()
        .filter(|(field, kept)| other[field.as_str()] != **kept)
        .map(|(field, _)| field.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_state_the_other_tests_start_from_differs_from_a_handover_without_stops_only_in_who_enforced_the_control()
 {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.paused().await;
    let (status, activation) = handover.activation(false).await;
    assert_eq!(status, StatusCode::OK, "{activation}");
    let started = Payment::start().await;

    let after_a_handover: HashMap<_, _> = left_by_a_handover(&handover.service, &handover.money)
        .await
        .into_iter()
        .collect();
    let at_the_start: HashMap<_, _> = left_by_a_handover(&started, started.money())
        .await
        .into_iter()
        .collect();

    for nothing_in_either in [
        "payout_handover_receipt",
        "payout_stop",
        "payout_control_command",
        "payout_block",
    ] {
        assert_eq!(at_the_start[nothing_in_either], json!([]));
        assert_eq!(after_a_handover[nothing_in_either], json!([]));
    }
    let (born, handed_over) = (
        &at_the_start["payout_authority"][0],
        &after_a_handover["payout_authority"][0],
    );
    assert_eq!(
        differing(born, handed_over),
        [
            "activation",
            "environment",
            "evidence",
            "finalized_by",
            "pause_reason",
            "pause_reference",
            "paused_by"
        ]
    );
    assert_eq!(
        differing(&born["activation"], &handed_over["activation"]),
        ["activationKey", "environment", "runId"]
    );
    assert_eq!(
        (&born["evidence"], &born["pause_reference"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(
        at_the_start["payout_control"],
        after_a_handover["payout_control"]
    );
    assert_eq!(at_the_start["payout_control_activation"], json!([]));
    assert_eq!(
        after_a_handover["payout_control_activation"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let changes = |left: &HashMap<&str, Value>| -> Vec<String> {
        left["payout_authority_change"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| change["change"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(changes(&at_the_start), ["INCARNATION_ADOPTED"]);
    assert_eq!(changes(&after_a_handover), ["PAUSED", "FINALIZED"]);
}

fn reasoned(mut body: Value) -> Value {
    body["reasonCode"] = json!("OTHER");
    body["reason"] = json!("The stops of the payouts move to money-service");
    body["reference"] = json!("CHANGE-729");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_imports_each_frozen_stop_under_its_own_key_and_ends_with_money_enforcing_them()
{
    let handover = Handover::beside_money_holding(BALANCED).await;
    let merchant = handover.merchant();
    let whole = handover.stopped_by_staff(None).await;
    let one = handover.stopped_by_staff(Some(&merchant)).await;
    let cutover = handover.paused().await;

    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(activation["cutoverId"], cutover["cutoverId"]);
    assert_eq!(activation["sourceDigest"], cutover["sourceDigest"]);
    assert_eq!(activation["environment"], "test");
    let now = handover.authority().await;
    assert_eq!(now["authority"], "MONEY");
    assert_eq!(now["newEffectsAdmitted"], true);
    assert_eq!(now["activation"], activation);
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT command_key FROM payout_control_command WHERE command_key LIKE 'payment-stop-%' ORDER BY 1",
    )
    .fetch_all(handover.money.database.pool())
    .await
    .unwrap();
    let mut expected = vec![
        format!("payment-stop-{whole}"),
        format!("payment-stop-{one}"),
    ];
    expected.sort();
    assert_eq!(keys, expected);
    assert_eq!(
        handover
            .in_money(
                "SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'STAFF'"
            )
            .await,
        2
    );
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control WHERE enforced_since IS NOT NULL")
            .await,
        1
    );
    assert_eq!(handover.changes().await, ["PAUSED", "FINALIZED"]);
    assert_eq!(
        handover
            .service
            .count("SELECT count(*) FROM payout_handover_receipt")
            .await,
        2
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_that_was_finalized_answers_the_same_activation_again_and_asks_money_nothing() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.stopped_by_staff(None).await;
    handover.paused().await;
    let (_, first) = handover.activation(false).await;
    let revision = handover
        .in_money("SELECT revision FROM payout_control")
        .await;

    let (status, again) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, first);
    assert_eq!(
        handover
            .in_money("SELECT revision FROM payout_control")
            .await,
        revision
    );
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control_activation")
            .await,
        1
    );
    assert_eq!(handover.changes().await, ["PAUSED", "FINALIZED"]);
}

async fn dies_at(handover: &Handover, point: &'static str) {
    fail_parallel::cfg(handover.service.payments.failpoints(), point, "panic").unwrap();
    let payments = handover.service.payments.clone();
    let died = tokio::spawn(async move {
        payments
            .hand_payout_authority_over(
                HandoverTerms {
                    evidence_max_age_seconds: 300,
                    empty_ledger_accepted: false,
                    preflight: "{}".to_owned(),
                },
                Reason {
                    code: ReasonCode::Other,
                    note: "The stops of the payouts move to money-service".to_owned(),
                    reference: Some("CHANGE-729".to_owned()),
                    staff: ADMIN.to_owned(),
                },
            )
            .await
    })
    .await;
    assert!(died.is_err_and(|died| died.is_panic()));
    fail_parallel::remove(handover.service.payments.failpoints(), point);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_that_died_after_money_activated_finds_the_activation_first_and_ends_once() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.stopped_by_staff(None).await;
    let cutover = handover.paused().await;
    dies_at(&handover, HANDOVER_BEFORE_FINALIZE).await;
    assert_eq!(handover.authority().await["authority"], "CUTOVER");
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control_activation")
            .await,
        1
    );
    let revision = handover
        .in_money("SELECT revision FROM payout_control")
        .await;

    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(activation["cutoverId"], cutover["cutoverId"]);
    assert_eq!(handover.authority().await["authority"], "MONEY");
    assert_eq!(
        handover
            .in_money("SELECT revision FROM payout_control")
            .await,
        revision
    );
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control_activation")
            .await,
        1
    );
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_that_died_after_the_import_sends_the_same_keys_again_and_opens_no_second_block()
{
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.stopped_by_staff(None).await;
    handover.paused().await;
    dies_at(&handover, HANDOVER_AFTER_IMPORT).await;
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control WHERE enforced_since IS NOT NULL")
            .await,
        0
    );

    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(
        handover.in_money("SELECT count(*) FROM payout_block").await,
        1
    );
    assert_eq!(handover.authority().await["authority"], "MONEY");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_empty_ledger_ends_the_handover_only_when_the_admin_accepts_it_and_a_refusal_is_kept() {
    let handover = Handover::beside_money_holding(EMPTY).await;
    handover.stopped_by_staff(None).await;
    handover.paused().await;

    let (status, refused) = handover.activation(false).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HANDOVER_REFUSED");
    assert_eq!(refused["step"], "ACTIVATION");
    assert_eq!(handover.authority().await["authority"], "CUTOVER");
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control WHERE enforced_since IS NOT NULL")
            .await,
        0
    );
    assert_eq!(handover.changes().await, ["PAUSED", "ACTIVATION_REFUSED"]);

    let (status, activation) = handover.activation(true).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(handover.authority().await["authority"], "MONEY");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_does_not_reconcile_is_handed_over_with_the_block_money_opened_for_it() {
    let handover = Handover::beside_money_holding(LOPSIDED).await;
    handover.paused().await;

    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(handover.authority().await["authority"], "MONEY");
    assert_eq!(
        handover
            .in_money(
                "SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'LEDGER'"
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_imported_block_that_was_closed_in_money_before_the_end_is_open_again_when_money_enforces()
 {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.stopped_by_staff(None).await;
    handover.paused().await;
    dies_at(&handover, HANDOVER_AFTER_IMPORT).await;
    sqlx::raw_sql(
        "UPDATE payout_block SET closed_at = now(), closed_revision = last_observed_revision + 1, \
         closed_incarnation = opened_incarnation",
    )
    .execute(handover.money.database.pool())
    .await
    .unwrap();

    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(handover.authority().await["authority"], "MONEY");
    assert_eq!(
        handover
            .in_money(
                "SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'STAFF'"
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_handover_does_not_go_on_until_an_admin_releases_the_hold() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.paused().await;
    let (status, held) = handover
        .admin("/settlement/payout-authority/hold", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{held}");
    assert_eq!(held["heldBy"], ADMIN);

    let (status, refused) = handover.activation(false).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HANDOVER_HELD");
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control WHERE enforced_since IS NOT NULL")
            .await,
        0
    );

    let (status, released) = handover
        .admin("/settlement/payout-authority/hold/release", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{released}");
    assert_eq!(released["heldBy"], Value::Null);
    let (status, activation) = handover.activation(false).await;
    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(
        handover.changes().await,
        ["PAUSED", "HELD", "HOLD_RELEASED", "FINALIZED"]
    );
}

struct Suspended {
    resumed: Arc<Barrier>,
    run: tokio::task::JoinHandle<SettlementRun>,
    point: &'static str,
}

impl Suspended {
    async fn before_the_transfer(service: &Arc<Payment>) -> Self {
        Self::at(service, SETTLEMENT_BEFORE_TRANSFER).await
    }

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
async fn a_run_that_read_the_authority_before_the_handover_sends_nothing_once_it_ended() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    let suspended = Suspended::at(&handover.service, SETTLEMENT_BEFORE_PERMIT_TO_SEND).await;
    handover.handed_over().await;

    suspended.resume(&handover.service).await;

    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    handover.run().await;
    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_committed_after_the_run_read_the_control_keeps_a_recorded_payout_from_the_bank() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    handover.handed_over().await;
    let suspended = Suspended::at(&handover.service, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND).await;
    let (status, opened) = handover
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"commandKey": "stop-after-the-read"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");

    suspended.resume(&handover.service).await;
    let again = handover.run().await;

    assert_eq!(again, SettlementRun::PayoutsStopped);
    assert_eq!(handover.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(handover.payouts().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_that_keeps_all_of_it_back_is_not_settled_under_a_stop_committed_after_the_read() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    sqlx::query(
        "UPDATE payment SET payout_started_at = now(), payout_owed = 9700, payout_offset = 9700 \
         WHERE payment_id = $1",
    )
    .bind(paid)
    .execute(handover.service.database.pool())
    .await
    .unwrap();
    handover.handed_over().await;
    let suspended = Suspended::at(&handover.service, SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND).await;
    let (status, opened) = handover
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"commandKey": "stop-after-the-read"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");

    suspended.resume(&handover.service).await;

    assert_eq!(handover.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(
        handover.service.jaypay.confirmed_payouts(),
        Vec::<String>::new()
    );
    let status: String =
        sqlx::query_scalar("SELECT payment_status FROM payment WHERE payment_id = $1")
            .bind(paid)
            .fetch_one(handover.service.database.pool())
            .await
            .unwrap();
    assert_eq!(status, "PAID");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recorded_payout_is_not_sent_while_a_reconciliation_of_money_is_past_its_deadline() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    handover.handed_over().await;
    sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
           (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
         VALUES ('SCHEDULED', now(), 3, 'late', 'RUNNING', now() - interval '2 minutes', \
           now() - interval '1 minute')",
    )
    .execute(handover.money.database.pool())
    .await
    .unwrap();

    handover.run().await;

    assert_eq!(handover.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(handover.payouts().await, 0);

    sqlx::query("DELETE FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'")
        .execute(handover.money.database.pool())
        .await
        .unwrap();
    handover.run().await;

    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payout_the_ledger_recorded_before_is_sent_once_the_control_lets_it() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let merchant = handover.merchant();
    let paid = handover.service.paid(&merchant, 9700).await;
    handover.handed_over().await;
    handover
        .service
        .jaypay
        .with(|ledger| ledger.records_lost = 1);

    handover.run().await;
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    handover.service.jaypay.with(|ledger| {
        let asked = json!({
            "paymentId": paid.to_string(),
            "debitRequestId": format!("payment-{paid}-decrease"),
            "merchantId": merchant,
            "amount": 9700,
            "offset": 0,
        });
        ledger.recorded_payouts.insert(paid.to_string(), asked);
    });
    handover.run().await;

    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_that_has_not_reported_back_keeps_money_from_enforcing_until_it_returns() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    let suspended = Suspended::before_the_transfer(&handover.service).await;
    handover.paused().await;

    let (status, refused) = handover.activation(false).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_EFFECTS_NOT_DRAINED");
    assert_eq!(refused["openPermits"][0]["effect"], "BANK_SEND");
    assert_eq!(
        refused["openPermits"][0]["requestId"],
        format!("settlement-{paid}")
    );
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control_command")
            .await,
        0
    );

    suspended.resume(&handover.service).await;
    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(handover.authority().await["authority"], "MONEY");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_permit_whose_request_the_bank_holds_is_closed_by_asking_the_bank_under_the_same_id() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    let request_id = format!("settlement-{paid}");
    sqlx::query(
        "INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor) \
         VALUES ('BANK_SEND', $1, $2, 'an-instance-that-died')",
    )
    .bind(paid)
    .bind(&request_id)
    .execute(handover.service.database.pool())
    .await
    .unwrap();
    handover.paused().await;
    let (status, refused) = handover.activation(false).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_EFFECTS_NOT_DRAINED");
    assert_eq!(
        handover.service.jaypay.inquired(),
        std::slice::from_ref(&request_id)
    );

    handover
        .service
        .jaypay
        .already_paid(&request_id, ACCOUNT.0, ACCOUNT.1, 9700);
    let (status, activation) = handover.activation(false).await;

    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(
        handover
            .service
            .count(
                "SELECT count(*) FROM payout_effect_permit WHERE closed_as = 'HELD_BY_THE_RECEIVER'"
            )
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_permit_the_bank_knows_nothing_of_is_retired_only_by_an_admin_who_names_the_evidence() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    let permit: i64 = sqlx::query_scalar(
        "INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor) \
         VALUES ('LEDGER_ENTRY', $1, $2, 'an-instance-that-died') RETURNING permit_id",
    )
    .bind(paid)
    .bind(format!("payout-{paid}"))
    .fetch_one(handover.service.database.pool())
    .await
    .unwrap();
    let path = format!("/settlement/payout-authority/permits/{permit}/retirement");
    let before = handover.admin(&path, json!({})).await;
    assert_eq!(before.0, StatusCode::CONFLICT, "{}", before.1);
    assert_eq!(before.1["error"], "PERMIT_NOT_OPEN");
    handover.paused().await;
    let (status, refused) = handover.activation(false).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    let unnamed = handover
        .service
        .send_once(
            reqwest::Client::new()
                .post(format!("{}{path}", handover.service.service))
                .header("x-jaypay-staff", ADMIN)
                .header("x-jaypay-staff-roles", "settlement-admin")
                .header("x-jaypay-staff-groups", "finance,risk")
                .json(&json!({"reasonCode": "OTHER", "reason": "The instance was deleted"})),
        )
        .await;
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    let by_a_manager = handover
        .service
        .send_once(
            handover
                .service
                .client()
                .post(format!("{}{path}", handover.service.service))
                .header("x-jaypay-staff", MANAGER)
                .json(&reasoned(json!({}))),
        )
        .await;
    assert_eq!(by_a_manager.0, StatusCode::FORBIDDEN, "{}", by_a_manager.1);

    let (status, retired) = handover.admin(&path, json!({})).await;

    assert_eq!(status, StatusCode::OK, "{retired}");
    assert_eq!(retired["retired"], true);
    let (status, activation) = handover.activation(false).await;
    assert_eq!(status, StatusCode::OK, "{activation}");
    assert_eq!(
        handover.changes().await,
        ["PAUSED", "PERMITS_RETIRED", "FINALIZED"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_money_service_without_the_routes_of_the_handover_leaves_the_authority_paused() {
    let postgres = Postgres::start().await;
    let handover = Handover {
        money: Arc::new(Money::used_before_the_handover(&postgres, BALANCED).await),
        service: Arc::new(Payment::before_the_handover_beside(postgres, Router::new()).await),
    };
    handover.paused().await;

    let (status, refused) = handover.activation(true).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "HANDOVER_REFUSED");
    assert_eq!(refused["step"], "RECOVERY");
    assert_eq!(refused["answeredStatus"], 404);
    assert_eq!(handover.authority().await["authority"], "CUTOVER");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_handed_over_before_the_pause() {
    let handover = Handover::beside_money_holding(BALANCED).await;

    let (status, refused) = handover.activation(false).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_AUTHORITY_NOT_PAUSED");
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_control_command")
            .await,
        0
    );
}

impl Handover {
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

    async fn handed_over(&self) -> Value {
        self.paused().await;
        let (status, activation) = self.activation(false).await;
        assert_eq!(status, StatusCode::OK, "{activation}");
        let authority = self
            .service
            .payments
            .authority_after_its_first_control()
            .await
            .unwrap();
        assert_eq!(payment_service::starts_under(&authority), Ok(()));
        activation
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
async fn after_the_handover_the_stop_is_the_block_of_money_and_a_lift_names_the_block_and_what_was_read()
 {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    handover.stopped_by_staff(None).await;
    handover.handed_over().await;

    let now = handover.stop_now().await;
    assert_eq!(now["authority"], "MONEY");
    assert_eq!(now["stopped"], true);
    assert_eq!(now["cause"], "STAFF");
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["control"]["read"], true);
    assert_eq!(now["control"]["blocks"][0]["blockId"], now["blockId"]);
    assert_eq!(handover.run().await, SettlementRun::PayoutsStopped);
    assert_eq!(
        handover.service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 1"
    );
    let metrics = handover.service.metrics().await;
    for state in [
        r#"jaypay_settlement_payout_authority{state="LEGACY"} 0"#,
        r#"jaypay_settlement_payout_authority{state="CUTOVER"} 0"#,
        r#"jaypay_settlement_payout_authority{state="MONEY"} 1"#,
    ] {
        assert!(metrics.contains(state), "{state} is not in {metrics}");
    }

    let unnamed = handover
        .manager("/settlement/payout-stop/lift", by_the_manager(json!({})))
        .await;
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "PAYOUT_COMMAND_NOT_NAMED");
    let stale = handover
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
    assert_eq!(handover.stop_now().await["stopped"], true);

    let lift = by_the_manager(json!({
        "commandKey": "lift-1",
        "blockId": now["blockId"],
        "incarnation": now["control"]["incarnation"],
        "revision": now["control"]["revision"],
    }));
    let (status, lifted) = handover
        .manager("/settlement/payout-stop/lift", lift.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED");
    assert_eq!(lifted["authority"], "MONEY");
    let replayed = handover
        .manager("/settlement/payout-stop/lift", lift.clone())
        .await;
    assert_eq!(replayed, (StatusCode::OK, lifted.clone()));
    let mut another = lift;
    another["commandKey"] = json!("lift-2");
    let again = handover
        .manager("/settlement/payout-stop/lift", another)
        .await;
    assert_eq!(again.0, StatusCode::CONFLICT, "{}", again.1);
    assert_eq!(again.1["error"], "PAYOUTS_NOT_STOPPED");

    let now = handover.stop_now().await;
    assert_eq!(now["stopped"], false);
    assert_eq!(now["newPayoutsStart"], true);
    assert_eq!(
        handover.service.payouts_stopped_gauge().await,
        "jaypay_settlement_payouts_stopped 0"
    );
    assert_eq!(
        handover
            .service
            .count("SELECT count(*) FROM payout_stop WHERE lifted_at IS NULL")
            .await,
        1
    );
    handover.run().await;
    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_handover_a_stop_of_one_merchant_is_one_command_and_holds_only_its_payouts() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    let stopped = handover.merchant();
    let other = handover
        .service
        .jaypay
        .merchant_with_account("jaybank", "100-2");
    let held = handover.service.paid(&stopped, 9700).await;
    let free = handover.service.paid(&other, 9700).await;
    handover.handed_over().await;

    let unnamed = handover
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"merchantId": stopped})),
        )
        .await;
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    let stop = by_the_manager(json!({"merchantId": format!("0{stopped}"), "commandKey": "stop-1"}));
    let (status, opened) = handover
        .manager("/settlement/payout-stop", stop.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["outcome"], "OPENED");
    let replayed = handover.manager("/settlement/payout-stop", stop).await;
    assert_eq!(replayed, (StatusCode::OK, opened.clone()));
    let another = handover
        .manager(
            "/settlement/payout-stop",
            by_the_manager(json!({"merchantId": stopped, "commandKey": "stop-2"})),
        )
        .await;
    assert_eq!(another.0, StatusCode::CONFLICT, "{}", another.1);
    assert_eq!(another.1["error"], "PAYOUTS_ALREADY_STOPPED");
    assert_eq!(
        handover
            .in_money("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await,
        1
    );

    let now = handover.stop_now().await;
    assert_eq!(now["stopped"], false);
    let (status, merchants) = handover
        .service
        .get("/settlement/payout-stop/merchants")
        .await;
    assert_eq!(status, StatusCode::OK, "{merchants}");
    assert_eq!(merchants[0]["merchantId"], stopped);
    assert_eq!(merchants[0]["blockId"], opened["blockId"]);
    let export = reqwest::Client::new()
        .get(format!(
            "{}/settlement/payout-stop/merchants/export",
            handover.service.service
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
    handover.run().await;
    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{free}")]
    );
    let (status, unpaid) = handover.service.get("/settlement/unpaid-payments").await;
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

    let (status, lifted) = handover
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
    handover.run().await;
    assert!(
        handover
            .service
            .jaypay
            .asked_ids()
            .contains(&format!("settlement-{held}"))
    );
    let (_, unpaid) = handover.service.get("/settlement/unpaid-payments").await;
    assert_eq!(unpaid, json!([]));

    let history: Vec<(i64, String, Option<String>)> = sqlx::query(closed_blocks_of_the_runbook())
        .fetch_all(handover.money.database.pool())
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
async fn after_the_handover_a_control_that_is_not_the_one_activated_starts_nothing_and_shows_no_all_clear()
 {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.service.paid(&handover.merchant(), 9700).await;
    handover.handed_over().await;
    sqlx::raw_sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(handover.money.database.pool())
        .await
        .unwrap();

    let now = handover.stop_now().await;

    assert_eq!(now["authority"], "MONEY");
    assert_eq!(now["stopped"], true);
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["control"]["read"], false);
    assert_eq!(handover.run().await, SettlementRun::ControlUnread);
    assert_eq!(
        handover.service.jaypay.payout_records(),
        Vec::<String>::new()
    );
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    let (status, merchants) = handover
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
    let handover = Handover::beside_money_holding(BALANCED).await;
    let paid = handover.service.paid(&handover.merchant(), 9700).await;
    let activated = handover.handed_over().await["incarnation"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::raw_sql(INCARNATION_OF_MONEY_REPLACED)
        .execute(handover.money.database.pool())
        .await
        .unwrap();
    assert_eq!(handover.run().await, SettlementRun::ControlUnread);
    let restored: String = sqlx::query_scalar("SELECT incarnation::text FROM payout_control")
        .fetch_one(handover.money.database.pool())
        .await
        .unwrap();

    let adopt = |from: String, to: String| {
        let pool = handover.service.database.pool().clone();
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
    assert_eq!(handover.run().await, SettlementRun::ControlUnread);
    assert_eq!(adopt(activated.clone(), restored.clone()).await, 1);
    assert_eq!(adopt(activated, restored.clone()).await, 0);

    let now = handover.stop_now().await;
    assert_eq!(now["control"]["read"], true);
    assert_eq!(now["control"]["incarnation"], restored);
    assert_eq!(now["newPayoutsStart"], false);
    assert_eq!(now["newPayoutsHeldBy"], "EVIDENCE_TOO_OLD");
    assert_ne!(handover.run().await, SettlementRun::ControlUnread);
    assert_eq!(handover.service.jaypay.recorded(), [paid.to_string()]);
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
    assert_eq!(
        handover.changes().await.last().map(String::as_str),
        Some("INCARNATION_ADOPTED")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_handover_a_block_of_the_ledger_is_lifted_only_by_a_reconciliation_of_money() {
    let handover = Handover::beside_money_holding(LOPSIDED).await;
    handover.service.paid(&handover.merchant(), 9700).await;
    handover.paused().await;
    let during = handover.stop_now().await;
    assert_eq!(during["authority"], "CUTOVER");
    assert_eq!(during["newPayoutsStart"], false);
    let (status, activation) = handover.activation(false).await;
    assert_eq!(status, StatusCode::OK, "{activation}");

    let now = handover.stop_now().await;
    assert_eq!(now["stopped"], true);
    assert_eq!(now["cause"], "LEDGER_DOES_NOT_RECONCILE");
    assert_eq!(now["stoppedBy"], Value::Null);
    let (status, refused) = handover
        .manager(
            "/settlement/payout-stop/lift",
            by_the_manager(json!({"commandKey": "lift-ledger-1", "blockId": now["blockId"]})),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_CONTROL_REFUSED");
    assert_eq!(refused["answeredError"], "LEDGER_MISMATCH_FOUND");
    assert_eq!(handover.stop_now().await["stopped"], true);
    assert_eq!(handover.run().await, SettlementRun::PayoutsStopped);
    assert_eq!(handover.service.jaypay.asked_ids(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_handover_the_read_names_what_keeps_new_payouts_from_starting_without_a_block() {
    let handover = Handover::beside_money_holding(BALANCED).await;
    handover.handed_over().await;
    let now = handover.stop_now().await;
    assert_eq!(now["newPayoutsStart"], true, "{now}");
    assert_eq!(now.get("newPayoutsHeldBy"), None, "{now}");
    assert_eq!(now["control"]["runsPastTheirDeadline"], 0);

    sqlx::query(
        "INSERT INTO ledger_reconciliation_run \
           (reason, slot, algorithm_version, instance, outcome, started_at, deadline_at) \
         VALUES ('SCHEDULED', now(), 3, 'late', 'RUNNING', now() - interval '2 minutes', \
           now() - interval '1 minute')",
    )
    .execute(handover.money.database.pool())
    .await
    .unwrap();
    let late = handover.stop_now().await;
    assert_eq!(late["stopped"], false, "{late}");
    assert_eq!(late["newPayoutsStart"], false, "{late}");
    assert_eq!(late["newPayoutsHeldBy"], "RUN_PAST_ITS_DEADLINE");
    assert_eq!(late["control"]["runsPastTheirDeadline"], 1);

    sqlx::query("DELETE FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'")
        .execute(handover.money.database.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE ledger_reconciliation_run SET started_at = started_at - interval '1 hour', \
           deadline_at = deadline_at - interval '1 hour', read_at = read_at - interval '1 hour', \
           ended_at = ended_at - interval '1 hour' \
         WHERE outcome = 'COMPLETED'",
    )
    .execute(handover.money.database.pool())
    .await
    .unwrap();
    let old = handover.stop_now().await;
    assert_eq!(old["stopped"], false, "{old}");
    assert_eq!(old["newPayoutsStart"], false, "{old}");
    assert_eq!(old["newPayoutsHeldBy"], "EVIDENCE_TOO_OLD");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_handover_a_copy_of_a_block_that_money_lifted_names_a_reason_and_holds_no_payout()
{
    let handover = Handover::beside_money_holding(BALANCED).await;
    let merchant = handover.merchant();
    handover.handed_over().await;
    handover.run().await;
    let paid = handover.service.paid(&merchant, 9700).await;
    sqlx::query(
        "INSERT INTO payout_block_read (block_id, merchant_number, cause, opened_at) \
         VALUES (99, $1::bigint, 'STAFF', now())",
    )
    .bind(&merchant)
    .execute(handover.service.database.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE payout_control_read SET revision = 9223372036854775807")
        .execute(handover.service.database.pool())
        .await
        .unwrap();

    handover.run().await;

    assert_eq!(
        handover.service.jaypay.asked_ids(),
        [format!("settlement-{paid}")]
    );
}
