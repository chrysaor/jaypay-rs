mod support;

use std::{sync::Arc, time::Duration};

use jaypay_common::{database::Database, http_client::Url, metrics::Metrics, staff::StaffReason};
use money_service::{
    DEADLINE_ATTEMPTS, Reconciliations, Settings,
    adapter::{
        payout_control::{LedgerLift, LiftAsked, gate_until_the_commit, ledger_lift_asked},
        web::{payout_control_routes, payout_ledger_lift_routes},
    },
    application::{ReconciliationBooks, ReconciliationTiming, Unread},
    domain::{HandoverOf, LiftOf, PayoutBlockedBy, PayoutGate},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    APPROVAL_WAITS_AT_MOST, ASKED_AT_ONCE, NOWHERE, Postgres, RECHARGE_TIMING, TEST_TIMEOUT,
    WarningsOnFailure, owner_tiers, serve,
};
use uuid::Uuid;

const AN_HOUR: Duration = Duration::from_secs(60 * 60);
const PAYMENT: &str = "payment-service";
const IMPORTED: &str = "/ledger/payout-blocks/imported";
const RECONCILED: &str = "/ledger/payout-control/handover-reconciliations";
const ACTIVATION: &str = "/ledger/payout-control/activation";

const BALANCED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('balanced', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('balanced', 'BANK', '', 1, 'KRW'), ('balanced', 'FEE_REVENUE', '', -1, 'KRW')";

const LOPSIDED: &str = "\
INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now()); \
INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES \
  ('lopsided', 'BANK', '', 1, 'KRW')";

fn timing() -> ReconciliationTiming {
    ReconciliationTiming {
        every: AN_HOUR,
        scheduled_budget: Duration::from_secs(5),
        on_demand_budget: Duration::from_secs(5),
        abandoned_after: Duration::from_millis(200),
        asked: ASKED_AT_ONCE,
    }
}

fn settings() -> Settings {
    Settings {
        membership: Url::parse(NOWHERE).unwrap(),
        banking: Url::parse(NOWHERE).unwrap(),
        request_timeout: TEST_TIMEOUT,
        recharge: RECHARGE_TIMING,
        deadline_attempts: DEADLINE_ATTEMPTS,
        tiers: owner_tiers(),
        approval_waits_at_most: APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        top_ups_open: true,
        starts_top_ups: true,
        compares_bank_balances: true,
        failpoints: Arc::default(),
    }
}

struct Handover {
    cutover_id: Uuid,
    source_digest: String,
}

impl Handover {
    fn new() -> Self {
        Self {
            cutover_id: Uuid::now_v7(),
            source_digest: format!("{:064x}", Uuid::now_v7().as_u128()),
        }
    }

    fn named(&self) -> Value {
        json!({ "cutoverId": self.cutover_id.to_string(), "sourceDigest": self.source_digest })
    }
}

struct Handing {
    _warnings: WarningsOnFailure,
    _postgres: Postgres,
    database: Database,
    instance: Arc<Reconciliations>,
    address: std::net::SocketAddr,
    client: reqwest::Client,
}

impl Handing {
    async fn holding(ledger: &'static str) -> Self {
        let warnings = WarningsOnFailure::default();
        let postgres = Postgres::start().await;
        let database = postgres.database().await;
        database.migrate(postgres.migrations()).await.unwrap();
        sqlx::raw_sql(ledger)
            .execute(database.pool())
            .await
            .unwrap();
        let instance = Arc::new(money_service::reconciliations(
            &database,
            &settings(),
            &Metrics::default(),
            "handing",
            2,
            timing(),
        ));
        let address = serve(
            payout_control_routes(database.pool().clone())
                .merge(payout_ledger_lift_routes(instance.clone())),
        )
        .await;
        Self {
            _warnings: warnings,
            _postgres: postgres,
            database,
            instance,
            address,
            client: reqwest::Client::new(),
        }
    }

    async fn sent(&self, request: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let answer = request.send().await.unwrap();
        let status = answer.status();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    async fn post_as(
        &self,
        service: Option<&str>,
        path: &str,
        body: &Value,
    ) -> (StatusCode, Value) {
        let request = self
            .client
            .post(format!("http://{}{path}", self.address))
            .header("content-type", "application/json")
            .body(body.to_string());
        self.sent(match service {
            Some(service) => request.header("x-jaypay-service", service),
            None => request,
        })
        .await
    }

    async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        self.post_as(Some(PAYMENT), path, body).await
    }

    async fn get_as(&self, service: &str, path: &str) -> (StatusCode, Value) {
        self.sent(
            self.client
                .get(format!("http://{}{path}", self.address))
                .header("x-jaypay-service", service),
        )
        .await
    }

    async fn control(&self) -> Value {
        let (status, control) = self.get_as(PAYMENT, "/ledger/payout-control").await;
        assert_eq!(status, StatusCode::OK, "{control}");
        control
    }

    async fn imported(&self, stop: i64, cause: &str, merchant: Option<&str>) -> Value {
        let (status, answer) = self.post(IMPORTED, &import_of(stop, cause, merchant)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn reconciled(&self, handover: &Handover) -> Value {
        let (status, run) = self.post(RECONCILED, &handover.named()).await;
        assert_eq!(status, StatusCode::OK, "{run}");
        assert_eq!(run["outcome"], "COMPLETED", "{run}");
        run
    }

    async fn activate(
        &self,
        key: &str,
        handover: &Handover,
        run: &Value,
        covered: &[&Value],
    ) -> (StatusCode, Value) {
        self.post(ACTIVATION, &activation_of(key, handover, run, covered))
            .await
    }

    async fn gate(&self) -> PayoutGate {
        let mut transaction = self.database.pool().begin().await.unwrap();
        gate_until_the_commit(&mut transaction, "1").await.unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database.pool())
            .await
            .unwrap()
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::raw_sql(sql)
            .execute(self.database.pool())
            .await
            .unwrap();
    }
}

fn import_of(stop: i64, cause: &str, merchant: Option<&str>) -> Value {
    json!({
        "commandKey": format!("payment-stop-{stop}"),
        "cause": cause,
        "merchantId": merchant,
        "staff": "park",
        "reasonCode": "OTHER",
        "reason": "The stops of the payouts are handed over to the ledger.",
        "reference": "CUTOVER-1",
        "source": {
            "stopId": stop,
            "stoppedAt": "2026-12-01T00:00:00Z",
            "stoppedBy": "kim",
            "reasonCode": "OTHER",
            "reference": "CASE-1",
        },
    })
}

fn covered_by(stop: i64, imported: &Value) -> Value {
    json!({
        "commandKey": format!("payment-stop-{stop}"),
        "blockId": imported["blockId"],
        "scope": imported["scope"],
        "merchantId": imported["merchantId"],
        "cause": imported["cause"],
    })
}

fn activation_of(key: &str, handover: &Handover, run: &Value, covered: &[&Value]) -> Value {
    json!({
        "commandKey": key,
        "cutoverId": handover.cutover_id.to_string(),
        "sourceDigest": handover.source_digest,
        "environment": "test",
        "runId": run["runId"],
        "evidenceMaxAgeSeconds": 300,
        "staff": "park",
        "reasonCode": "OTHER",
        "reason": "The stops of the payouts are handed over to the ledger.",
        "reference": "CUTOVER-1",
        "covered": covered,
        "preflight": { "pausedAt": "2026-12-18T00:00:00Z", "images": ["sha256:0"] },
    })
}

fn needs_a_current_reconciliation(answer: &(StatusCode, Value), why: &str) {
    let (status, body) = answer;
    assert_eq!(*status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"], "ACTIVATION_NEEDS_A_CURRENT_RECONCILIATION",
        "{body}"
    );
    assert!(
        body["message"].as_str().unwrap().contains(why),
        "{body} does not say {why}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_imported_stop_opens_a_block_of_its_cause_and_scope_once_under_the_key_of_the_stop() {
    let handing = Handing::holding(BALANCED).await;

    let whole = handing.imported(7, "STAFF", None).await;
    let merchant = handing.imported(8, "STAFF", Some("42")).await;
    let ledger = handing.imported(9, "LEDGER", None).await;
    let again = handing.imported(7, "STAFF", None).await;

    assert_eq!(whole["outcome"], "OPENED");
    assert_eq!(
        (&whole["scope"], &whole["cause"]),
        (&json!("GLOBAL"), &json!("STAFF"))
    );
    assert_eq!(merchant["scope"], "MERCHANT");
    assert_eq!(merchant["merchantId"], "42");
    assert_eq!(ledger["cause"], "LEDGER");
    assert_eq!(again, whole);
    let control = handing.control().await;
    assert_eq!(control["blocks"].as_array().unwrap().len(), 3, "{control}");
    assert_eq!(
        control["blocks"][0]["imported"],
        json!([{ "commandKey": "payment-stop-7", "source": import_of(7, "STAFF", None)["source"] }]),
        "{control}"
    );
    assert_eq!(control["blocks"][0]["staff"], "park", "{control}");
    assert_eq!(control["enforcedSince"], Value::Null);
    let (status, receipt) = handing
        .get_as(PAYMENT, "/ledger/payout-control/commands/payment-stop-8")
        .await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(
        (
            &receipt["operation"],
            &receipt["outcome"],
            &receipt["blockId"]
        ),
        (&json!("IMPORT"), &json!("OPENED"), &merchant["blockId"])
    );
    let (status, missing) = handing
        .get_as(PAYMENT, "/ledger/payout-control/commands/payment-stop-99")
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["error"], "PAYOUT_COMMAND_NOT_FOUND");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_imported_stop_of_a_cause_that_is_open_is_kept_as_an_observation_of_the_same_block() {
    let handing = Handing::holding(LOPSIDED).await;
    handing.reconciled(&Handover::new()).await;
    let found = handing.control().await["blocks"][0]["blockId"].clone();

    let imported = handing.imported(3, "LEDGER", None).await;

    assert_eq!(imported["outcome"], "OBSERVED");
    assert_eq!(imported["blockId"], found);
    let control = handing.control().await;
    assert_eq!(
        control["blocks"][0]["imported"][0]["commandKey"], "payment-stop-3",
        "{control}"
    );
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_is_not_the_stop_it_was_keeps_its_first_answer_and_changes_nothing() {
    let handing = Handing::holding(BALANCED).await;
    handing.imported(7, "STAFF", None).await;
    let before = handing.control().await;

    let other = handing.post(IMPORTED, &import_of(7, "LEDGER", None)).await;
    let mut unnamed = import_of(11, "STAFF", None);
    unnamed["commandKey"] = json!("stop-11");
    let unnamed = handing.post(IMPORTED, &unnamed).await;
    let unknown = handing
        .post(IMPORTED, &import_of(12, "EVIDENCE_GAP", None))
        .await;
    let of_a_merchant = handing
        .post(IMPORTED, &import_of(13, "LEDGER", Some("42")))
        .await;
    let mut sourceless = import_of(14, "STAFF", None);
    sourceless["source"] = Value::Null;
    let sourceless = handing.post(IMPORTED, &sourceless).await;

    assert_eq!(other.0, StatusCode::CONFLICT, "{}", other.1);
    assert_eq!(other.1["error"], "COMMAND_KEY_REUSED");
    assert_eq!(unnamed.0, StatusCode::BAD_REQUEST, "{}", unnamed.1);
    assert_eq!(unnamed.1["error"], "INVALID_COMMAND_KEY");
    for refused in [unknown, of_a_merchant, sourceless] {
        assert_eq!(refused.0, StatusCode::BAD_REQUEST, "{}", refused.1);
        assert_eq!(refused.1["error"], "INVALID_HANDOVER");
    }
    assert_eq!(handing.control().await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn staff_do_not_lift_an_imported_block_of_the_ledger() {
    let handing = Handing::holding(BALANCED).await;
    let imported = handing.imported(9, "LEDGER", None).await;
    let seen = handing.control().await;

    let (status, answer) = handing
        .post(
            &format!("/ledger/payout-blocks/{}/lift", imported["blockId"]),
            &json!({
                "commandKey": "lift-1",
                "revision": seen["revision"],
                "incarnation": seen["incarnation"],
                "staff": "lee",
                "reasonCode": "OTHER",
                "reason": "The payouts were looked at.",
            }),
        )
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "PAYOUT_BLOCK_NOT_OF_STAFF");
    assert_eq!(handing.control().await["blocks"], seen["blocks"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_the_handover_that_saw_the_control_as_it_is_enforces_it_with_the_imported_blocks()
{
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let imported = handing.imported(7, "STAFF", None).await;
    let covered = covered_by(7, &imported);
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
    let run = handing.reconciled(&handover).await;
    assert_eq!(run["result"], "PASS");
    let before = handing.control().await;

    let (status, activated) = handing
        .activate("activate-1", &handover, &run, &[&covered])
        .await;

    assert_eq!(status, StatusCode::OK, "{activated}");
    assert_eq!(activated["cutoverId"], handover.cutover_id.to_string());
    assert_eq!(activated["runId"], run["runId"]);
    assert_eq!(activated["evidenceMaxAgeSeconds"], 300);
    assert_eq!(
        activated["activationRevision"].as_i64().unwrap(),
        before["revision"].as_i64().unwrap() + 1
    );
    let control = handing.control().await;
    assert_eq!(control["activation"], activated, "{control}");
    assert_eq!(control["revision"], activated["activationRevision"]);
    assert_ne!(control["enforcedSince"], Value::Null);
    assert_eq!(control["evidenceMaxAgeSeconds"], 300);
    assert_eq!(
        handing.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::Block)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_enforces_the_control_with_its_block_open_and_still_after_it_is_found_again() {
    let handing = Handing::holding(LOPSIDED).await;
    let handover = Handover::new();
    let first = handing.reconciled(&handover).await;
    let again = handing.reconciled(&handover).await;
    assert_eq!(
        (&first["result"], &again["result"]),
        (&json!("MISMATCH"), &json!("MISMATCH"))
    );

    let with_the_first = handing.activate("activate-1", &handover, &first, &[]).await;
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
    let (status, activated) = handing.activate("activate-2", &handover, &again, &[]).await;

    needs_a_current_reconciliation(&with_the_first, "CHANGED_SINCE_PUBLISHED");
    assert_eq!(status, StatusCode::OK, "{activated}");
    assert_eq!(
        handing.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::Block)
    );
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'LEDGER'")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_whose_block_was_closed_does_not_enforce_the_control() {
    let handing = Handing::holding(LOPSIDED).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    handing
        .sql(
            "UPDATE payout_block SET closed_at = now(), closed_revision = last_observed_revision + 1, \
             closed_incarnation = opened_incarnation WHERE cause = 'LEDGER'",
        )
        .await;

    let refused = handing.activate("activate-1", &handover, &run, &[]).await;

    needs_a_current_reconciliation(&refused, "MISMATCH_WITHOUT_ITS_BLOCK");
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_the_handover_that_closes_a_gap_of_the_evidence_enforces_the_control() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let store = handing.instance.store();
    let scheduled = store
        .claim_slot(AN_HOUR, Duration::from_secs(5))
        .await
        .unwrap()
        .unwrap();
    store
        .not_read(
            &scheduled,
            &Unread::Failed("The ledger was not read".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_block WHERE closed_at IS NULL AND cause = 'EVIDENCE_GAP'")
            .await,
        1
    );

    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing.activate("activate-1", &handover, &run, &[]).await;

    assert_eq!(status, StatusCode::OK, "{activated}");
    assert_eq!(handing.gate().await, PayoutGate::Open);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_changes_the_control_while_the_ledger_is_read_keeps_it_from_being_enforced()
{
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let store = handing.instance.store();
    let claim = store
        .start(
            Duration::from_secs(5),
            Some(&HandoverOf {
                cutover_id: handover.cutover_id,
                source_digest: handover.source_digest.clone(),
            }),
        )
        .await
        .unwrap();
    let read = store.read(&claim).await.unwrap();
    let imported = handing.imported(7, "STAFF", None).await;
    store.finish(&claim, &read).await.unwrap();

    let refused = handing
        .activate(
            "activate-1",
            &handover,
            &json!({ "runId": claim.run_id }),
            &[&covered_by(7, &imported)],
        )
        .await;

    needs_a_current_reconciliation(&refused, "CHANGED_WHILE_READ");
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_from_before_the_last_import_or_of_no_handover_does_not_enforce_the_control() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let early = handing.reconciled(&handover).await;
    let imported = handing.imported(7, "STAFF", None).await;
    let covered = covered_by(7, &imported);
    let of_another = handing.reconciled(&Handover::new()).await;
    let store = handing.instance.store();
    let claim = store.start(Duration::from_secs(5), None).await.unwrap();
    let read = store.read(&claim).await.unwrap();
    store.finish(&claim, &read).await.unwrap();

    let with_the_early = handing
        .activate("activate-1", &handover, &early, &[&covered])
        .await;
    let with_another = handing
        .activate("activate-2", &handover, &of_another, &[&covered])
        .await;
    let with_none = handing
        .activate(
            "activate-3",
            &handover,
            &json!({ "runId": claim.run_id }),
            &[&covered],
        )
        .await;
    let with_no_run = handing
        .activate(
            "activate-4",
            &handover,
            &json!({ "runId": 999_999 }),
            &[&covered],
        )
        .await;

    needs_a_current_reconciliation(&with_the_early, "CHANGED_SINCE_PUBLISHED");
    needs_a_current_reconciliation(&with_another, "NOT_OF_THIS_HANDOVER");
    needs_a_current_reconciliation(&with_none, "NOT_OF_THIS_HANDOVER");
    needs_a_current_reconciliation(&with_no_run, "NO_SUCH_RUN");
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_control_activation")
            .await,
        0
    );

    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing
        .activate("activate-5", &handover, &run, &[&covered])
        .await;
    assert_eq!(status, StatusCode::OK, "{activated}");
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_that_is_older_than_its_limit_does_not_enforce_the_control() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    let mut too_long = activation_of("activate-1", &handover, &run, &[]);
    too_long["evidenceMaxAgeSeconds"] = json!(86_401);
    let mut too_short = activation_of("activate-2", &handover, &run, &[]);
    too_short["evidenceMaxAgeSeconds"] = json!(59);
    handing
        .sql("UPDATE ledger_reconciliation_run SET read_at = read_at - interval '301 seconds'")
        .await;

    let old = handing.activate("activate-3", &handover, &run, &[]).await;
    let too_long = handing.post(ACTIVATION, &too_long).await;
    let too_short = handing.post(ACTIVATION, &too_short).await;

    needs_a_current_reconciliation(&old, "OLD");
    for refused in [too_long, too_short] {
        assert_eq!(refused.0, StatusCode::BAD_REQUEST, "{}", refused.1);
        assert_eq!(refused.1["error"], "INVALID_EVIDENCE_MAX_AGE");
    }
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_imported_stop_is_not_lifted_before_the_handover_and_is_named_by_the_list_of_the_activation()
 {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let whole = handing.imported(7, "STAFF", None).await;
    let merchant = handing.imported(8, "STAFF", Some("42")).await;
    let (whole, merchant) = (covered_by(7, &whole), covered_by(8, &merchant));
    let mut of_another_scope = merchant.clone();
    of_another_scope["merchantId"] = json!("43");
    let run = handing.reconciled(&handover).await;

    let unlisted = handing
        .activate("activate-1", &handover, &run, &[&whole])
        .await;
    let another = handing
        .activate("activate-2", &handover, &run, &[&whole, &of_another_scope])
        .await;
    let seen = handing.control().await;
    let lifted = handing
        .post(
            &format!("/ledger/payout-blocks/{}/lift", merchant["blockId"]),
            &json!({
                "commandKey": "lift-1",
                "revision": seen["revision"],
                "incarnation": seen["incarnation"],
                "staff": "lee",
                "reasonCode": "OTHER",
                "reason": "The payouts were looked at.",
            }),
        )
        .await;

    assert_eq!(lifted.0, StatusCode::CONFLICT, "{}", lifted.1);
    assert_eq!(lifted.1["error"], "PAYOUT_BLOCK_HELD_FOR_THE_HANDOVER");
    assert_eq!(handing.control().await["blocks"], seen["blocks"]);
    for refused in [unlisted, another] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], "HANDOVER_NOT_COVERED");
        assert!(
            refused.1["message"]
                .as_str()
                .unwrap()
                .contains("payment-stop-8")
        );
    }
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_ledger_enforces_the_control_only_when_the_handover_accepts_it() {
    let handing = Handing::holding("SELECT 1").await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    assert_eq!(run["result"], "NOT_APPLICABLE");
    let mut accepted = activation_of("activate-2", &handover, &run, &[]);
    accepted["emptyLedgerAccepted"] = json!(true);

    let refused = handing.activate("activate-1", &handover, &run, &[]).await;
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
    let (status, activated) = handing.post(ACTIVATION, &accepted).await;

    needs_a_current_reconciliation(&refused, "EMPTY_LEDGER_NOT_ACCEPTED");
    assert_eq!(status, StatusCode::OK, "{activated}");
    assert_ne!(handing.control().await["enforcedSince"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_is_enforced_once_and_its_handover_reads_the_same_activation_again() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let imported = handing.imported(7, "STAFF", None).await;
    let covered = covered_by(7, &imported);
    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing
        .activate("activate-1", &handover, &run, &[&covered])
        .await;
    assert_eq!(status, StatusCode::OK, "{activated}");
    let enforced = handing.control().await;

    let same = handing
        .activate("activate-1", &handover, &run, &[&covered])
        .await;
    let later = handing.reconciled(&handover).await;
    let resumed = handing.activate("activate-2", &handover, &later, &[]).await;
    let of_another = handing
        .activate("activate-3", &Handover::new(), &later, &[&covered])
        .await;
    let import_after = handing
        .post(IMPORTED, &import_of(8, "STAFF", Some("42")))
        .await;
    let import_again = handing.post(IMPORTED, &import_of(7, "STAFF", None)).await;

    assert_eq!(same, (StatusCode::OK, activated.clone()));
    assert_eq!(resumed, (StatusCode::OK, activated.clone()));
    for refused in [of_another, import_after] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["error"], "PAYOUT_CONTROL_ALREADY_ENFORCED");
    }
    assert_eq!(import_again, (StatusCode::OK, imported));
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_control_activation")
            .await,
        1
    );
    let control = handing.control().await;
    assert_eq!(control["revision"], enforced["revision"]);
    assert_eq!(control["enforcedSince"], enforced["enforcedSince"]);
    assert_eq!(control["blocks"], enforced["blocks"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_activations_of_one_handover_at_once_leave_one_activation() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;

    let (one, other) = tokio::join!(
        handing.activate("activate-1", &handover, &run, &[]),
        handing.activate("activate-2", &handover, &run, &[]),
    );

    assert_eq!(one.0, StatusCode::OK, "{}", one.1);
    assert_eq!(one, other);
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_control_activation")
            .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_payment_service_hands_the_control_over() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    let before = handing.control().await;
    let runs = handing
        .count("SELECT count(*) FROM ledger_reconciliation_run")
        .await;
    let activation = activation_of("activate-1", &handover, &run, &[]);

    for caller in [Some("wallet-service"), Some("banking-service"), None] {
        for (path, body) in [
            (IMPORTED, import_of(7, "STAFF", None)),
            (RECONCILED, handover.named()),
            (ACTIVATION, activation.clone()),
        ] {
            let (status, answer) = handing.post_as(caller, path, &body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{caller:?} {path} {answer}");
        }
    }
    let (status, receipt) = handing
        .get_as(
            "wallet-service",
            "/ledger/payout-control/commands/activate-1",
        )
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{receipt}");
    assert_eq!(handing.control().await, before);
    assert_eq!(
        handing
            .count("SELECT count(*) FROM ledger_reconciliation_run")
            .await,
        runs
    );
    assert_eq!(handing.gate().await, PayoutGate::NotEnforced);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_completed_run_keeps_the_revisions_it_was_published_between() {
    let handing = Handing::holding(LOPSIDED).await;
    let before = handing.control().await["revision"].as_i64().unwrap();

    let run = handing.reconciled(&Handover::new()).await;

    let kept: (Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT observed_revision, revision_before_publication, published_revision \
         FROM ledger_reconciliation_run WHERE run_id = $1",
    )
    .bind(run["runId"].as_i64().unwrap())
    .fetch_one(handing.database.pool())
    .await
    .unwrap();
    assert_eq!(kept, (Some(before), Some(before), Some(before + 1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_by_a_reconciliation_does_not_close_an_imported_block_before_the_handover_ends() {
    let handing = Handing::holding(BALANCED).await;
    let imported = handing.imported(9, "LEDGER", None).await;
    let lift = json!({
        "commandKey": "ledger-lift-1",
        "staff": "lee",
        "reasonCode": "OTHER",
        "reason": "The ledger was corrected.",
    });
    let path = format!(
        "/ledger/payout-blocks/{}/lift-by-reconciliation",
        imported["blockId"]
    );

    let held = handing.post(&path, &lift).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing
        .activate("activate-1", &handover, &run, &[&covered_by(9, &imported)])
        .await;
    assert_eq!(status, StatusCode::OK, "{activated}");
    let mut after = lift.clone();
    after["commandKey"] = json!("ledger-lift-2");
    let (status, lifted) = handing.post(&path, &after).await;

    assert_eq!(held.0, StatusCode::CONFLICT, "{}", held.1);
    assert_eq!(held.1["error"], "PAYOUT_BLOCK_HELD_FOR_THE_HANDOVER");
    assert_eq!(status, StatusCode::OK, "{lifted}");
    assert_eq!(lifted["outcome"], "LIFTED");
    assert_eq!(handing.gate().await, PayoutGate::Open);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_staff_member_resumes_the_import_of_a_stop_and_reads_its_first_receipt() {
    let handing = Handing::holding(BALANCED).await;
    let imported = handing.imported(7, "STAFF", None).await;
    let mut resumed = import_of(7, "STAFF", None);
    resumed["staff"] = json!("choi");
    resumed["reason"] = json!("The handover is resumed.");

    let (status, again) = handing.post(IMPORTED, &resumed).await;

    assert_eq!((status, again), (StatusCode::OK, imported));
    assert_eq!(handing.control().await["blocks"][0]["staff"], "park");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_activation_that_is_not_in_force_any_more_is_not_answered_as_done() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing.activate("activate-1", &handover, &run, &[]).await;
    assert_eq!(status, StatusCode::OK, "{activated}");
    handing
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1")
        .await;

    let (status, answer) = handing.activate("activate-1", &handover, &run, &[]).await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "ACTIVATION_NOT_IN_FORCE");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_asked_before_the_import_of_its_block_does_not_close_it_when_its_read_ends() {
    let handing = Handing::holding(LOPSIDED).await;
    handing.reconciled(&Handover::new()).await;
    let found = handing.control().await["blocks"][0]["blockId"]
        .as_i64()
        .unwrap();
    handing
        .sql(
            "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
             VALUES ('lopsided', 'FEE_REVENUE', '', -1, 'KRW')",
        )
        .await;
    let by = StaffReason {
        code: "OTHER",
        note: "The ledger was corrected.".to_owned(),
        reference: None,
        staff: "lee".to_owned(),
    };
    let mut transaction = handing.database.pool().begin().await.unwrap();
    let asked = ledger_lift_asked(
        &mut transaction,
        &LedgerLift {
            key: "ledger-lift-1",
            block_id: found,
            by: &by,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(asked, LiftAsked::ToRead);
    let imported = handing.imported(9, "LEDGER", None).await;
    assert_eq!(imported["blockId"], found);

    handing
        .instance
        .read_for_a_lift(LiftOf {
            key: "ledger-lift-1".to_owned(),
            block_id: found,
        })
        .await
        .unwrap();

    let (status, receipt) = handing
        .get_as(PAYMENT, "/ledger/payout-control/commands/ledger-lift-1")
        .await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt["outcome"], "HELD_FOR_THE_HANDOVER");
    assert_eq!(handing.control().await["blocks"][0]["blockId"], found);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_whose_block_was_closed_before_the_handover_ended_opens_a_block_again() {
    let handing = Handing::holding(BALANCED).await;
    let handover = Handover::new();
    let imported = handing.imported(7, "STAFF", None).await;
    handing
        .sql(
            "WITH raised AS (UPDATE payout_control SET revision = revision + 1 RETURNING incarnation, revision) \
             UPDATE payout_block SET closed_at = now(), closed_revision = raised.revision, \
               closed_incarnation = raised.incarnation FROM raised",
        )
        .await;

    let again = handing.imported(7, "STAFF", None).await;
    let run = handing.reconciled(&handover).await;
    let (status, activated) = handing
        .activate("activate-1", &handover, &run, &[&covered_by(7, &again)])
        .await;

    assert_eq!(again["outcome"], "OPENED");
    assert_ne!(again["blockId"], imported["blockId"]);
    assert_eq!(handing.imported(7, "STAFF", None).await, again);
    assert_eq!(status, StatusCode::OK, "{activated}");
    assert_eq!(
        handing.gate().await,
        PayoutGate::Blocked(PayoutBlockedBy::Block)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_run_of_this_algorithm_passes_with_a_scope_that_is_not_clean_so_a_pass_is_a_proof() {
    let handing = Handing::holding(BALANCED).await;
    let run = handing.reconciled(&Handover::new()).await;
    assert_eq!(run["result"], "PASS");

    for scope in [Some("MERCHANT_ONLY"), Some("GLOBAL"), None] {
        let refused = sqlx::query("UPDATE ledger_reconciliation_run SET scope = $1")
            .bind(scope)
            .execute(handing.database.pool())
            .await;

        assert!(
            refused.is_err(),
            "the scope {scope:?} was kept on a run that passed"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_repeats_at_once_of_an_import_whose_block_was_closed_open_one_block_once() {
    let handing = Handing::holding(BALANCED).await;
    handing.imported(7, "STAFF", None).await;
    handing
        .sql(
            "WITH raised AS (UPDATE payout_control SET revision = revision + 1 RETURNING incarnation, revision) \
             UPDATE payout_block SET closed_at = now(), closed_revision = raised.revision, \
               closed_incarnation = raised.incarnation FROM raised",
        )
        .await;
    let before = handing.control().await["revision"].as_i64().unwrap();

    let again = import_of(7, "STAFF", None);
    let (one, other) = tokio::join!(
        handing.post(IMPORTED, &again),
        handing.post(IMPORTED, &again),
    );

    assert_eq!(one.0, StatusCode::OK, "{}", one.1);
    assert_eq!(one, other);
    assert_eq!(handing.control().await["revision"], before + 1);
    assert_eq!(
        handing
            .count("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await,
        1
    );
}
