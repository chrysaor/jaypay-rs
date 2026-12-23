mod support;

use std::{sync::Arc, time::Duration};

use payment_service::{
    application::SettlementRun,
    domain::{PayoutAuthorityState, digest_of_the_stops},
};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use support::{
    Payment, Postgres, logged,
    money::{BALANCED, Money},
    test_policy,
};
use tokio::{
    sync::Barrier,
    time::{Instant, sleep},
};

const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const PAYOUT: i64 = 9_700;
const INSTANCES: usize = 4;
const THE_ADOPTION_WAITS_WITHIN: Duration = Duration::from_secs(10);
const A_STOP_THAT_WAS_LIFTED: &str = "\
INSERT INTO payout_stop (reason, stopped_at, lifted_at, lifted_by, lift_reason) \
VALUES ('The ledger did not reconcile', now() - interval '2 days', now() - interval '1 day', \
  'manager-kim', 'The ledger reconciles again')";
const A_STOP_IN_FORCE: &str = "\
INSERT INTO payout_stop (reason, stopped_at) VALUES ('The ledger does not reconcile', now())";
const A_PERMIT_THAT_WAS_CLOSED: &str = "\
INSERT INTO payout_effect_permit (effect, payment_id, request_id, executor, closed_at, closed_as) \
VALUES ('BANK_SEND', 0, 'settlement-of-before', 'of-before', now(), 'RETURNED')";
const A_HANDOVER_THAT_WAS_RESUMED: &str = "\
INSERT INTO payout_authority_change (cutover_id, change, staff, detail) \
VALUES (gen_random_uuid(), 'RESUMED', 'admin-kim', '{}')";
const A_PAYOUT_THAT_WAS_PAID: &str = "\
INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, \
  requested_at, answered_at, public_id) \
VALUES ('settlement-of-before', 7, 1, 'jaybank', '100-1', 'PAID', now() - interval '1 day', \
  now() - interval '1 day', gen_random_uuid())";
const PAUSED_BY_THE_RELEASE_BEFORE: &str = "\
UPDATE payout_authority SET state = 'CUTOVER', cutover_id = gen_random_uuid(), source = '[]', \
  source_digest = md5('nothing in force'), environment = 'test', paused_at = now(), \
  paused_by = 'admin-kim', pause_reason_code = 'OTHER', pause_reason = 'Handover of the stops'";
const A_LEDGER_THAT_DOES_NOT_RECONCILE: &str =
    r#"{"difference":5,"unbalancedEntries":0,"mismatchedWalletCount":0}"#;
const ENFORCED_BY_A_HANDOVER: &str = "\
INSERT INTO payout_control_activation \
  (activation_key, cutover_id, source_digest, environment, incarnation, activation_revision, run_id, \
   evidence_max_age_seconds, staff, reason_code, covered, preflight, activated_at) \
SELECT 'payment-handover-of-another', gen_random_uuid(), 'of-another', 'test', incarnation, revision, \
  (SELECT max(run_id) FROM ledger_reconciliation_run), evidence_max_age_seconds, 'admin-kim', 'OTHER', \
  '[]', '{}', now() \
FROM payout_control";
const A_SECOND_INCARNATION: &str = "UPDATE payout_control \
     SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()";
const WAITS_FOR_THE_AUTHORITY: &str = "SELECT count(*) FROM pg_stat_activity \
     WHERE wait_event_type = 'Lock' AND query LIKE '%payout_authority FOR UPDATE%' \
       AND pid <> pg_backend_pid()";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivationReadByTheReleaseBefore {
    activation_key: String,
    cutover_id: String,
    source_digest: String,
    environment: String,
    incarnation: String,
    activation_revision: i64,
    run_id: i64,
    evidence_max_age_seconds: i32,
    activated_at: String,
}

const NEVER_NULL_UNDER_MONEY_FOR_THE_RELEASE_BEFORE: [&str; 10] = [
    "cutover_id",
    "source",
    "source_digest",
    "environment",
    "paused_at",
    "paused_by",
    "pause_reason_code",
    "activation",
    "finalized_at",
    "finalized_by",
];

struct New {
    service: Arc<Payment>,
    money: Arc<Money>,
}

impl New {
    async fn beside(money: impl AsyncFnOnce(&Postgres) -> Money, control_answers: bool) -> Self {
        let postgres = Postgres::start().await;
        let money = Arc::new(money(&postgres).await);
        let service = Arc::new(
            Payment::as_its_database_is_beside(postgres, money.clone(), control_answers).await,
        );
        Self { service, money }
    }

    async fn database() -> Self {
        Self::beside(
            async |postgres| {
                let money = Money::beside(postgres, BALANCED).await;
                money.reconciles().await;
                money
            },
            true,
        )
        .await
    }

    async fn something_to_pay(&self) -> i64 {
        let merchant = self
            .service
            .jaypay
            .merchant_with_account(ACCOUNT.0, ACCOUNT.1);
        self.service.paid(&merchant, PAYOUT).await
    }

    async fn run(&self) -> SettlementRun {
        self.service.payments.settle_paid_payments().await.unwrap()
    }

    async fn in_payment(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.service.database.pool())
            .await
            .unwrap();
    }

    async fn in_money(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.money.database.pool())
            .await
            .unwrap();
    }

    async fn authority(&self) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(kept) FROM payout_authority kept")
            .fetch_one(self.service.database.pool())
            .await
            .unwrap()
    }

    async fn changes(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT to_jsonb(kept) FROM payout_authority_change kept ORDER BY change_id",
        )
        .fetch_all(self.service.database.pool())
        .await
        .unwrap()
    }

    async fn adoptions(&self) -> i64 {
        self.service
            .count(
                "SELECT count(*) FROM payout_authority_change WHERE change = 'INCARNATION_ADOPTED'",
            )
            .await
    }

    async fn incarnation_of_money(&self) -> (String, i64) {
        sqlx::query_as("SELECT incarnation::text, revision FROM payout_control")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn nothing_of_a_payout_started(&self) {
        assert_eq!(self.service.count("SELECT count(*) FROM payout").await, 0);
        assert_eq!(
            self.service
                .count("SELECT count(*) FROM payout_effect_permit")
                .await,
            0
        );
        assert_eq!(self.service.jaypay.payout_records(), Vec::<String>::new());
        assert_eq!(self.service.jaypay.asked_ids(), Vec::<String>::new());
    }

    async fn stop(&self) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!("{}/settlement/payout-stop", self.service.service))
                    .header("x-jaypay-staff", "manager-kim")
                    .json(&json!({
                        "reasonCode": "OTHER",
                        "reason": "The payouts are looked at",
                        "reference": "CASE-748",
                        "commandKey": format!("stop-{}", uuid::Uuid::new_v4()),
                    })),
            )
            .await
    }

    async fn lift(&self) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!(
                        "{}/settlement/payout-stop/lift",
                        self.service.service
                    ))
                    .header("x-jaypay-staff", "manager-kim")
                    .json(&json!({
                        "reasonCode": "OTHER",
                        "reason": "The payouts were looked at",
                        "reference": "CASE-748",
                    })),
            )
            .await
    }

    async fn starts_again(&self) {
        let authority = self
            .service
            .payments
            .authority_after_its_first_control()
            .await
            .unwrap();
        assert_eq!(payment_service::starts_under(&authority), Ok(()));
    }

    async fn asked_by_a_manager(&self, path: &str) -> (StatusCode, Value) {
        self.service
            .send(
                self.service
                    .client()
                    .post(format!("{}{path}", self.service.service))
                    .header("x-jaypay-staff", "manager-kim")
                    .json(&json!({"reasonCode": "OTHER", "reason": "The payouts are looked at"})),
            )
            .await
    }

    async fn written(&self) -> Vec<i64> {
        let mut written = Vec::new();
        for table in [
            "SELECT count(*) FROM payout",
            "SELECT count(*) FROM payout_payment",
            "SELECT count(*) FROM payout_effect_permit",
            "SELECT count(*) FROM payout_stop",
            "SELECT count(*) FROM payout_stop WHERE lifted_at IS NULL",
            "SELECT count(*) FROM payout_authority_change",
        ] {
            written.push(self.service.count(table).await);
        }
        written
    }

    async fn is_closed(&self) {
        let payment = self.something_to_pay().await;
        let (authority, written) = (self.authority().await, self.written().await);

        assert_eq!(self.run().await, SettlementRun::ControlUnread);
        assert_eq!(
            self.service.payouts_stopped_gauge().await,
            "jaypay_settlement_payouts_stopped 1"
        );

        for (asked, (status, refused)) in [
            ("stop", self.stop().await),
            ("lift", self.lift().await),
            (
                "new attempt",
                self.asked_by_a_manager("/settlement/payouts/1/new-attempt")
                    .await,
            ),
            (
                "settle again",
                self.asked_by_a_manager(&format!(
                    "/settlement/unpaid-payments/{payment}/settle-again"
                ))
                .await,
            ),
            (
                "stopped merchants",
                self.service.get("/settlement/payout-stop/merchants").await,
            ),
            (
                "export of the stopped merchants",
                self.service
                    .send(
                        self.service
                            .client()
                            .get(format!(
                                "{}/settlement/payout-stop/merchants/export",
                                self.service.service
                            ))
                            .header("x-jaypay-staff", "manager-kim"),
                    )
                    .await,
            ),
        ] {
            assert_eq!(
                (status, &refused["error"]),
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    &json!("PAYOUT_CONTROL_NOT_READ")
                ),
                "{asked}: {refused}"
            );
        }

        let now = self.service.payout_stop().await;
        assert_eq!(now["authority"], "MONEY", "{now}");
        assert_eq!(now["stopped"], true, "{now}");
        assert_eq!(now["newPayoutsStart"], false, "{now}");
        assert_eq!(now["newPayoutsHeldBy"], "CONTROL_NOT_READ", "{now}");
        assert_eq!(now["control"]["read"], false, "{now}");
        assert_eq!(self.service.status_of(payment).await, "PAID");
        assert_eq!(self.service.jaypay.payout_records(), Vec::<String>::new());
        assert_eq!(self.service.jaypay.asked_ids(), Vec::<String>::new());
        assert_eq!(self.written().await, written);
        assert_eq!(self.authority().await, authority);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_enforced_control_is_adopted_once_by_two_instances() {
    let new = New::database().await;
    let together = Arc::new(Barrier::new(INSTANCES));
    let mut instances = Vec::new();
    for _ in 0..INSTANCES {
        let (instance, together) = (new.service.instance(test_policy()), together.clone());
        instances.push(tokio::spawn(async move {
            together.wait().await;
            instance.authority_after_its_first_control().await.unwrap()
        }));
    }

    let mut read = Vec::new();
    for instance in instances {
        read.push(instance.await.unwrap());
    }

    let (incarnation, revision) = new.incarnation_of_money().await;
    for authority in &read {
        assert_eq!(authority.state, PayoutAuthorityState::Money);
        assert_eq!(
            authority.activation.as_ref().unwrap().incarnation,
            incarnation
        );
    }
    let changes = new.changes().await;
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0]["change"], "INCARNATION_ADOPTED");
    assert_eq!(changes[0]["staff"], "payment-service");
    assert_eq!(changes[0]["detail"]["from"], Value::Null);
    assert_eq!(changes[0]["detail"]["to"], incarnation.as_str());
    let kept = new.authority().await;
    assert_eq!(kept["state"], "MONEY");
    assert_eq!(kept["cutover_id"], changes[0]["cutover_id"]);
    assert_eq!(changes[0]["detail"]["activation"], kept["activation"]);
    assert_eq!(kept["activation"]["activationRevision"], revision);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_database_adopts_the_control_on_its_first_run_and_pays_out_under_it() {
    let new = New::database().await;
    let payment = new.something_to_pay().await;

    assert_eq!(new.run().await, SettlementRun::PaidOut);

    assert_eq!(new.authority().await["state"], "MONEY");
    assert_eq!(new.adoptions().await, 1);
    assert_eq!(new.service.status_of(payment).await, "SETTLED");
    assert_eq!(new.run().await, SettlementRun::NothingToPay);
    assert_eq!(new.adoptions().await, 1);
    new.starts_again().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_asked_of_a_new_database_is_a_block_of_money_from_the_first_one() {
    let new = New::database().await;

    let (status, stopped) = new.stop().await;

    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(new.authority().await["state"], "MONEY");
    assert_eq!(
        new.service.count("SELECT count(*) FROM payout_stop").await,
        0
    );
    assert_eq!(
        new.money
            .scalar("SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'STAFF'")
            .await,
        1
    );
    new.something_to_pay().await;
    assert_eq!(new.run().await, SettlementRun::PayoutsStopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_with_a_stop_of_its_own_adopts_nothing_and_pays_nothing() {
    let new = New::database().await;
    new.in_payment(A_STOP_THAT_WAS_LIFTED).await;

    new.is_closed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_with_a_stop_of_its_own_in_force_adopts_nothing_and_keeps_the_stop() {
    let new = New::database().await;
    new.in_payment(A_STOP_IN_FORCE).await;

    new.is_closed().await;

    assert_eq!(new.authority().await["state"], "LEGACY");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handover_that_the_release_before_paused_while_this_one_runs_closes_the_payouts() {
    let new = New::database().await;
    new.in_payment(PAUSED_BY_THE_RELEASE_BEFORE).await;

    new.is_closed().await;

    assert_eq!(new.authority().await["state"], "CUTOVER");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_with_a_permit_of_its_own_adopts_nothing_and_pays_nothing() {
    let new = New::database().await;
    new.in_payment(A_PERMIT_THAT_WAS_CLOSED).await;

    new.is_closed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_with_a_payout_of_its_own_adopts_nothing_and_pays_nothing() {
    let new = New::database().await;
    new.in_payment(A_PAYOUT_THAT_WAS_PAID).await;

    new.is_closed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_database_with_a_change_of_its_authority_adopts_nothing_and_pays_nothing() {
    let new = New::database().await;
    new.in_payment(A_HANDOVER_THAT_WAS_RESUMED).await;

    new.is_closed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_does_not_reconcile_writes_no_stop_of_this_service() {
    let new = New::database().await;
    new.something_to_pay().await;
    new.service
        .jaypay
        .reconciliation_answers(200, A_LEDGER_THAT_DOES_NOT_RECONCILE);
    assert_eq!(new.run().await, SettlementRun::LedgerNotReconciled);
    assert_eq!(new.authority().await["state"], "MONEY");
    new.nothing_of_a_payout_started().await;
    assert_eq!(
        new.service.count("SELECT count(*) FROM payout_stop").await,
        0
    );

    let left = New::database().await;
    left.in_payment(A_PERMIT_THAT_WAS_CLOSED).await;
    left.service
        .jaypay
        .reconciliation_answers(200, A_LEDGER_THAT_DOES_NOT_RECONCILE);
    left.is_closed().await;
    assert_eq!(
        left.service.count("SELECT count(*) FROM payout_stop").await,
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_that_another_handover_enforced_is_not_adopted() {
    let new = New::database().await;
    new.in_money(ENFORCED_BY_A_HANDOVER).await;
    new.something_to_pay().await;

    let (run, output) = logged(new.run()).await;

    assert_eq!(run, SettlementRun::ControlUnread);
    assert_eq!(new.authority().await["state"], "LEGACY");
    assert_eq!(new.changes().await, Vec::<Value>::new());
    new.nothing_of_a_payout_started().await;
    assert!(
        output
            .lines()
            .iter()
            .any(|line| line.contains("ERROR") && line.contains("ENFORCED_BY_A_HANDOVER")),
        "{:?}",
        output.lines()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_that_is_not_enforced_is_not_adopted_and_nothing_is_paid() {
    let new = New::beside(
        async |postgres| {
            let money = Money::used_before_the_handover(postgres, BALANCED).await;
            money.reconciles().await;
            money
        },
        true,
    )
    .await;
    new.something_to_pay().await;

    let (run, output) = logged(new.run()).await;

    assert_eq!(run, SettlementRun::ControlUnread);
    assert_eq!(new.authority().await["state"], "LEGACY");
    assert_eq!(new.changes().await, Vec::<Value>::new());
    new.nothing_of_a_payout_started().await;
    assert!(
        output
            .lines()
            .iter()
            .any(|line| line.contains("ERROR") && line.contains("NOT_ENFORCED")),
        "{:?}",
        output.lines()
    );
    let (status, refused) = new.stop().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_CONTROL_NOT_READ");
    assert_eq!(
        new.service.count("SELECT count(*) FROM payout_stop").await,
        0
    );
    let (status, refused) = new.lift().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_CONTROL_NOT_READ");
    let now = new.service.payout_stop().await;
    assert_eq!(now["stopped"], true);
    assert_eq!(now["control"]["read"], false);
    assert_eq!(new.authority().await["state"], "LEGACY");
    new.starts_again().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_that_is_not_read_is_not_adopted_and_nothing_is_paid() {
    let new = New::beside(
        async |postgres| {
            let money = Money::beside(postgres, BALANCED).await;
            money.reconciles().await;
            money
        },
        false,
    )
    .await;
    new.something_to_pay().await;

    assert_eq!(new.run().await, SettlementRun::ControlUnread);

    assert_eq!(new.authority().await["state"], "LEGACY");
    assert_eq!(new.changes().await, Vec::<Value>::new());
    new.nothing_of_a_payout_started().await;
    let (status, refused) = new.stop().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(
        new.service.count("SELECT count(*) FROM payout_stop").await,
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_incarnation_is_not_adopted_by_itself() {
    let new = New::database().await;
    assert_eq!(new.run().await, SettlementRun::NothingToPay);
    let (first, _) = new.incarnation_of_money().await;
    new.in_money(A_SECOND_INCARNATION).await;
    new.money.reconciles().await;
    new.something_to_pay().await;

    assert_eq!(new.run().await, SettlementRun::ControlUnread);

    let kept = new.authority().await;
    assert_eq!(kept["state"], "MONEY");
    assert_eq!(kept["activation"]["incarnation"], first.as_str());
    assert_ne!(new.incarnation_of_money().await.0, first);
    assert_eq!(new.adoptions().await, 1);
    assert_eq!(new.service.count("SELECT count(*) FROM payout").await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_row_of_a_birth_keeps_every_field_the_release_before_reads() {
    let new = New::database().await;
    assert_eq!(new.run().await, SettlementRun::NothingToPay);

    let kept = new.authority().await;

    assert_eq!(kept["state"], "MONEY");
    for never_null in NEVER_NULL_UNDER_MONEY_FOR_THE_RELEASE_BEFORE {
        assert_ne!(kept[never_null], Value::Null, "{never_null} of {kept}");
    }
    assert_eq!(kept["source"], json!([]));
    assert_eq!(kept["source_digest"], digest_of_the_stops(&[]).as_str());
    assert_eq!(kept["held_by"], Value::Null);
    let activation: ActivationReadByTheReleaseBefore =
        serde_json::from_value(kept["activation"].clone()).unwrap();
    let (incarnation, revision) = new.incarnation_of_money().await;
    assert_eq!(activation.incarnation, incarnation);
    assert_eq!(activation.activation_revision, revision);
    assert_eq!(activation.run_id, 0);
    assert_eq!(activation.evidence_max_age_seconds, 300);
    assert_eq!(Value::from(activation.cutover_id), kept["cutover_id"]);
    assert_eq!(Value::from(activation.source_digest), kept["source_digest"]);
    assert_eq!(Value::from(activation.environment), kept["environment"]);
    assert!(
        activation
            .activation_key
            .starts_with("payment-first-control-")
    );
    assert!(
        time::OffsetDateTime::parse(
            &activation.activated_at,
            &time::format_description::well_known::Rfc3339
        )
        .is_ok(),
        "{}",
        activation.activated_at
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_written_while_the_adoption_waits_leaves_nothing_adopted_and_nothing_paid() {
    let new = New::database().await;
    let mut of_the_release_before = sqlx::PgConnection::connect(&new.service.postgres.url)
        .await
        .unwrap();
    let mut stopping = of_the_release_before.begin().await.unwrap();
    for statement in [
        "SELECT state FROM payout_authority FOR SHARE",
        A_STOP_IN_FORCE,
    ] {
        sqlx::raw_sql(statement)
            .execute(&mut *stopping)
            .await
            .unwrap();
    }
    let adopting = {
        let service = new.service.clone();
        tokio::spawn(async move {
            service
                .payments
                .authority_after_its_first_control()
                .await
                .unwrap()
        })
    };
    let asked = Instant::now();
    while new.service.count(WAITS_FOR_THE_AUTHORITY).await == 0 {
        assert!(
            !adopting.is_finished(),
            "the adoption did not wait for the stop that was being written"
        );
        assert!(
            asked.elapsed() < THE_ADOPTION_WAITS_WITHIN,
            "the adoption never asked for the row of the authority"
        );
        sleep(Duration::from_millis(20)).await;
    }

    stopping.commit().await.unwrap();
    let read = adopting.await.unwrap();

    assert_eq!(read.state, PayoutAuthorityState::Legacy);
    assert_eq!(new.authority().await["state"], "LEGACY");
    assert_eq!(new.changes().await, Vec::<Value>::new());
    new.is_closed().await;
}
