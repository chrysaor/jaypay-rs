mod support;

use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

use jaypay_common::{approval::Tiers, database::Database, http_client::Url, metrics::Metrics};
use money_service::{
    DEADLINE_ATTEMPTS, Settings,
    adapter::web::{payout_control_routes, payout_ledger_lift_routes},
    application::ReconciliationTiming,
};
use payment_service::failpoints::{
    HANDOVER_AFTER_IMPORT, HANDOVER_BEFORE_FINALIZE, SETTLEMENT_BEFORE_TRANSFER,
};
use payment_service::{
    application::{HandoverTerms, PaymentUseCases, SettlementRun},
    domain::{Reason, ReasonCode},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, test_policy};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const ADMIN: &str = "admin-kim";
const MANAGER: &str = "manager-kim";
const NOWHERE: &str = "http://127.0.0.1:9";
const AN_HOUR: Duration = Duration::from_secs(60 * 60);

const BALANCED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('balanced', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('balanced', 'BANK', '', 1, 'KRW'), ('balanced', 'FEE_REVENUE', '', -1, 'KRW')";

const LOPSIDED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided', 'BANK', '', 1, 'KRW')";

struct Handover {
    service: Arc<Payment>,
    money: Database,
}

impl Handover {
    async fn beside_money_holding(ledger: &'static str) -> Self {
        let postgres = Postgres::start().await;
        sqlx::raw_sql("CREATE DATABASE money")
            .execute(postgres.database().await.pool())
            .await
            .unwrap();
        let url = postgres.url.replace("/payment", "/money");
        let money = Database::connect(&url, None, &Metrics::default())
            .await
            .unwrap();
        money
            .migrate(money_service::adapter::persistence::migrations())
            .await
            .unwrap();
        sqlx::raw_sql(ledger).execute(money.pool()).await.unwrap();
        let settings = Settings {
            membership: Url::parse(NOWHERE).unwrap(),
            banking: Url::parse(NOWHERE).unwrap(),
            request_timeout: Duration::from_secs(1),
            recharge: Default::default(),
            deadline_attempts: DEADLINE_ATTEMPTS,
            tiers: Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            approval_waits_at_most: Duration::from_secs(7 * 24 * 60 * 60),
            holds_open: true,
            top_ups_open: true,
            starts_top_ups: true,
            failpoints: Arc::default(),
        };
        let timing = ReconciliationTiming {
            every: AN_HOUR,
            scheduled_budget: Duration::from_secs(5),
            on_demand_budget: Duration::from_secs(5),
            abandoned_after: Duration::from_millis(200),
            asked: money_service::application::AskedReads {
                spacing: Duration::ZERO,
                ..money_service::ASKED_RECONCILIATIONS
            },
        };
        let reconciliations = Arc::new(money_service::reconciliations(
            &money,
            &settings,
            &Metrics::default(),
            "beside-payment",
            2,
            timing,
        ));
        let routes = payout_control_routes(money.pool().clone())
            .merge(payout_ledger_lift_routes(reconciliations));
        Self {
            service: Arc::new(Payment::start_beside(postgres, test_policy(), routes).await),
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
                "/payout-authority/pause",
                json!({"environment": "test", "evidence": {"instances": 1}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{cutover}");
        cutover
    }

    async fn activation(&self, empty_ledger_accepted: bool) -> (StatusCode, Value) {
        self.admin(
            "/payout-authority/activation",
            json!({
                "evidenceMaxAgeSeconds": 300,
                "emptyLedgerAccepted": empty_ledger_accepted,
                "preflight": {"callersOfTheOldRoutes": 0},
            }),
        )
        .await
    }

    async fn authority(&self) -> Value {
        let (status, authority) = self.service.get("/payout-authority").await;
        assert_eq!(status, StatusCode::OK, "{authority}");
        authority
    }

    async fn in_money(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.money.pool())
            .await
            .unwrap()
    }

    async fn changes(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT change FROM payout_authority_change ORDER BY change_id")
            .fetch_all(self.service.database.pool())
            .await
            .unwrap()
    }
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
    .fetch_all(handover.money.pool())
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
    let handover = Handover::beside_money_holding("SELECT 1").await;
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
    .execute(handover.money.pool())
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
    let (status, held) = handover.admin("/payout-authority/hold", json!({})).await;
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
        .admin("/payout-authority/hold/release", json!({}))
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
}

impl Suspended {
    async fn before_the_transfer(service: &Arc<Payment>) -> Self {
        let reached = Arc::new(Barrier::new(2));
        let resumed = Arc::new(Barrier::new(2));
        let (reaches, waits) = (reached.clone(), resumed.clone());
        fail_parallel::cfg_callback(
            service.payments.failpoints(),
            SETTLEMENT_BEFORE_TRANSFER,
            move || {
                tokio::task::block_in_place(|| {
                    reaches.wait();
                    waits.wait();
                });
            },
        )
        .unwrap();
        let payments = service.payments.clone();
        let run = tokio::spawn(async move { payments.settle_paid_payments().await.unwrap() });
        tokio::task::spawn_blocking(move || reached.wait())
            .await
            .unwrap();
        Self { resumed, run }
    }

    async fn resume(self, service: &Payment) -> SettlementRun {
        fail_parallel::remove(service.payments.failpoints(), SETTLEMENT_BEFORE_TRANSFER);
        tokio::task::spawn_blocking(move || self.resumed.wait())
            .await
            .unwrap();
        self.run.await.unwrap()
    }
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
    let path = format!("/payout-authority/permits/{permit}/retirement");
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
    let service = Payment::start().await;
    let handover = Handover {
        money: service.database.clone(),
        service: Arc::new(service),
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
