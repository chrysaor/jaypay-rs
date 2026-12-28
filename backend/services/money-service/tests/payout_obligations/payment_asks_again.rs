use super::settlement_chain::{linked_return, other, proof};
use super::{Money, bank_binding, generated, lift_the_stop, recorded_usage, support};
use axum::{
    Json, Router,
    extract::Request,
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::get,
};
use banking_service::adapter::{
    bank::PretendBank, dispatch_grant::Client, movement_delivery::Delivery,
};
use jaypay_common::{
    approval::Tiers, database::Database, flow::FlowEvents, http_client::Url, metrics::Metrics,
};
use payment_service::{
    Payments,
    adapter::encryption::Aes,
    failpoints::{SETTLEMENT_AFTER_ATTEMPT, SETTLEMENT_AFTER_RECORD},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::{new_request_id, serve, url};
use uuid::Uuid;

const MERCHANT: &str = "42";
const SENT: i64 = 9700;
const RECORD: &str = "/ledger/payouts";
const OUTCOME: &str = "/ledger/payouts/outcome";
const GRANT: &str = "/ledger/payouts/dispatch-grants";

#[derive(Default)]
struct Faults {
    preparations_lost: AtomicUsize,
    asked_of_banking: AtomicUsize,
    outcomes_asked: AtomicUsize,
    revision_rises_after_the_record: AtomicBool,
    stop_at: Mutex<Option<&'static str>>,
    stopped: Mutex<Option<Value>>,
}

struct Chain {
    m: Money,
    bank: Database,
    pay: Database,
    members: Url,
    wallet: Url,
    payment_bank: Url,
    bank_ledger: Url,
    base: SocketAddr,
    payer: String,
    encryption: String,
    faults: Arc<Faults>,
    http: reqwest::Client,
}

async fn stop(service: &str) -> Value {
    let answer: Value = reqwest::Client::new()
        .post(format!("{service}/ledger/payout-blocks"))
        .header("x-jaypay-service", "payment-service")
        .json(&json!({
            "commandKey": generated(12),
            "merchantId": null,
            "staff": "kim",
            "reasonCode": "OTHER",
            "reason": "The payouts are looked at before more leave.",
            "reference": "CASE-1073",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(answer["outcome"], "OPENED", "{answer}");
    answer
}

impl Faults {
    async fn stop_once_at(&self, path: &'static str, service: &str) {
        let stops = {
            let mut at = self.stop_at.lock().unwrap();
            (*at == Some(path)).then(|| at.take()).is_some()
        };
        if stops {
            let stopped = stop(service).await;
            *self.stopped.lock().unwrap() = Some(stopped);
        }
    }
}

impl Chain {
    async fn with_limits(limits: [i64; 4]) -> Self {
        let m = Money::start().await;
        let bank = m.postgres.banking_database().await;
        let pay = other(&m, "payment").await;
        pay.migrate(payment_service::adapter::persistence::migrations())
            .await
            .unwrap();
        bank_binding::register(&bank, MERCHANT).await;
        sqlx::raw_sql(
            "CREATE ROLE maker LOGIN;
             CREATE ROLE checker LOGIN;
             GRANT CONNECT ON DATABASE money TO maker, checker;
             GRANT USAGE ON SCHEMA public TO maker, checker;
             GRANT EXECUTE ON FUNCTION public.request_payout_limit(text,bigint,bigint[],bigint[],text,text)
                 TO maker;
             GRANT EXECUTE ON FUNCTION public.approve_payout_limit(text) TO maker, checker",
        )
        .execute(m.owner.pool())
        .await
        .unwrap();
        let maker = m.postgres.signed_in_as("maker").await;
        let checker = m.postgres.signed_in_as("checker").await;
        sqlx::query(
            "INSERT INTO payout_block
               (scope, cause, opened_incarnation, opened_at, opened_revision,
                last_observed_incarnation, last_observed_revision)
             SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision
             FROM payout_control",
        )
        .execute(m.owner.pool())
        .await
        .unwrap();
        let command = generated(32);
        sqlx::query(
            "SELECT public.request_payout_limit($1, 42, $2, $2, 'Payment asks again', 'CASE-1073')",
        )
        .bind(&command)
        .bind(limits.to_vec())
        .execute(maker.pool())
        .await
        .unwrap();
        sqlx::query("SELECT public.approve_payout_limit($1)")
            .bind(&command)
            .execute(checker.pool())
            .await
            .unwrap();
        sqlx::query("DELETE FROM payout_block WHERE cause = 'STAFF'")
            .execute(m.owner.pool())
            .await
            .unwrap();

        async fn member(axum::extract::Path(id): axum::extract::Path<String>) -> Json<Value> {
            Json(json!({
                "membershipId": id, "name": "Member", "email": "member@example.com",
                "address": "Seocho", "valid": true, "corp": id == MERCHANT
            }))
        }
        let members = url(serve(Router::new().route("/memberships/{id}", get(member))).await);
        let faults = Arc::new(Faults::default());
        let routes = money_service::payout_routes(m.database.clone(), true);
        let bank_ledger = url(serve(Self::stopping_before(
            proof(routes.clone(), "money-service", "banking-service").await,
            GRANT,
            faults.clone(),
            m.service.to_string(),
        ))
        .await);
        let payment_ledger =
            money_service::router(m.ledger.clone(), m.approvals.clone(), &m.settings)
                .merge(money_service::adapter::web::reconciliation_routes(
                    m.reconciliations.clone(),
                ))
                .merge(routes);
        let wallet = url(serve(Self::acting_after_the_record(
            proof(payment_ledger, "money-service", "payment-service").await,
            faults.clone(),
            m.service.to_string(),
            m.owner.clone(),
        ))
        .await);
        let banking = banking_service::banking_with_remittance(
            bank.clone(),
            members.clone(),
            PretendBank::new(bank.clone(), crate::support::business_zone()),
            Metrics::default(),
            Duration::from_secs(10),
            None,
        )
        .unwrap();
        let grants = Client::new(
            bank.clone(),
            Metrics::default(),
            bank_ledger.clone(),
            crate::support::business_zone(),
        )
        .unwrap()
        .with_simulated_payouts();
        let lost = faults.clone();
        let payment_bank = url(serve(
            proof(
                banking_service::banking_routes(Arc::new(banking), Some(grants)),
                "banking-service",
                "payment-service",
            )
            .await
            .layer(from_fn(move |request: Request, next: Next| {
                let faults = lost.clone();
                async move {
                    if request.uri().path().starts_with("/banking/payouts/") {
                        faults.asked_of_banking.fetch_add(1, Ordering::SeqCst);
                    }
                    let lose = request.uri().path() == "/banking/payouts/prepare"
                        && faults
                            .preparations_lost
                            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                                left.checked_sub(1)
                            })
                            .is_ok();
                    if lose {
                        return StatusCode::BAD_GATEWAY.into_response();
                    }
                    next.run(request).await
                }
            })),
        )
        .await);
        let payer = m.member_with_balance(100_000).await;
        let mut chain = Self {
            m,
            bank,
            pay,
            members,
            wallet,
            payment_bank,
            bank_ledger,
            base: SocketAddr::from(([127, 0, 0, 1], 0)),
            payer,
            encryption: Uuid::new_v4().simple().to_string(),
            faults,
            http: reqwest::Client::new(),
        };
        let first = chain.instance().await;
        let authority = first.authority_after_its_first_control().await.unwrap();
        assert_eq!(
            authority.state,
            payment_service::domain::PayoutAuthorityState::Money
        );
        let metrics = Metrics::default();
        let approvals = payment_service::approvals(
            first.clone(),
            chain.pay.pool().clone(),
            &metrics,
            Duration::from_secs(3600),
        );
        let gate = payment_service::staff_gate(
            approvals.clone(),
            Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            chain.wallet.clone(),
            &metrics,
        )
        .unwrap();
        let checked = payment_service::ledger_pass(
            chain.pay.pool().clone(),
            chain.wallet.clone(),
            &metrics,
            "payment-service-under-test".to_owned(),
            payment_service::adapter::ledger_pass::PassTiming::default(),
        )
        .unwrap();
        let read = payment_service::read_model(
            &metrics,
            Url::parse("http://127.0.0.1:9").unwrap(),
            &chain.encryption,
        )
        .unwrap();
        chain.base = serve(payment_service::router(
            first,
            payment_service::AMOUNT_MAX,
            approvals,
            gate,
            read,
            chain.pay.pool().clone(),
            checked,
        ))
        .await;
        bank_binding::admit(chain.base, MERCHANT).await;
        chain
    }

    fn stopping_before(
        app: Router,
        path: &'static str,
        faults: Arc<Faults>,
        service: String,
    ) -> Router {
        app.layer(from_fn(move |request: Request, next: Next| {
            let (faults, service) = (faults.clone(), service.clone());
            async move {
                if request.uri().path() == path {
                    faults.stop_once_at(path, &service).await;
                }
                next.run(request).await
            }
        }))
    }

    fn acting_after_the_record(
        app: Router,
        faults: Arc<Faults>,
        service: String,
        owner: Database,
    ) -> Router {
        app.layer(from_fn(move |request: Request, next: Next| {
            let (faults, service, owner) = (faults.clone(), service.clone(), owner.clone());
            async move {
                let record = request.uri().path() == RECORD;
                if request.uri().path() == OUTCOME {
                    faults.outcomes_asked.fetch_add(1, Ordering::SeqCst);
                }
                let reply: Response = next.run(request).await;
                if !record || reply.status() != StatusCode::OK {
                    return reply;
                }
                if faults
                    .revision_rises_after_the_record
                    .swap(false, Ordering::SeqCst)
                {
                    sqlx::query(
                        "UPDATE payout_control SET revision = revision + 2, changed_at = now()",
                    )
                    .execute(owner.pool())
                    .await
                    .unwrap();
                }
                faults.stop_once_at(RECORD, &service).await;
                reply
            }
        }))
    }

    async fn instance(&self) -> Arc<Payments> {
        self.instance_that(true).await
    }

    async fn instance_that(&self, prepares: bool) -> Arc<Payments> {
        let metrics = Metrics::default();
        let (flow, steps) = FlowEvents::waiting_on(&metrics);
        std::mem::forget(steps);
        let mut policy = payment_service::Policy::default();
        policy.payouts.prepare_only = prepares;
        Arc::new(
            payment_service::payments(
                other(&self.m, "payment").await,
                payment_service::Neighbours {
                    membership: self.members.clone(),
                    money: self.wallet.clone(),
                    banking: self.payment_bank.clone(),
                },
                flow,
                metrics,
                policy,
                Aes::new(&self.encryption).unwrap(),
            )
            .unwrap(),
        )
    }

    async fn run(&self) {
        self.instance().await.settle_paid_payments().await.unwrap();
    }

    async fn paid(&self) -> i64 {
        let response = self
            .http
            .post(format!("http://{}/payment/request", self.base))
            .json(&json!({
                "requestId": new_request_id(), "requestMembershipId": self.payer,
                "franchiseId": MERCHANT, "requestPrice": 10_000
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let paid: Value = response.json().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{paid}");
        assert_eq!(paid["paymentStatus"], "PAID", "{paid}");
        paid["paymentId"].as_i64().unwrap()
    }

    async fn deliver(&self) {
        sqlx::query("UPDATE payout_movement_delivery SET due_at = statement_timestamp()")
            .execute(self.bank.pool())
            .await
            .unwrap();
        let worker = Delivery::new(
            other(&self.m, "banking").await,
            Metrics::default(),
            self.bank_ledger.clone(),
            crate::support::business_zone(),
        )
        .unwrap()
        .with_simulated_returns(true);
        while worker.deliver_once().await.unwrap() {}
    }

    async fn the_bank_refuses_the_account(&self, refuses: bool) {
        sqlx::query(
            "UPDATE registered_bank_account SET bank_account_number =
               replace(bank_account_number, '-refused', '') || CASE WHEN $1 THEN '-refused' ELSE '' END",
        )
        .bind(refuses)
        .execute(self.bank.pool())
        .await
        .unwrap();
    }

    async fn refused_and_closed(&self) -> usize {
        self.the_bank_refuses_the_account(true).await;
        self.paid().await;
        self.run().await;
        assert_eq!(self.evidence().await, ["REFUSED"]);
        assert_eq!(self.booked().await, (0, 1));
        self.deliver_closings().await;
        assert_eq!(self.closings().await, ["REFUSED"]);
        assert_eq!(recorded_usage(&self.m).await, (1, SENT));
        self.faults.asked_of_banking.load(Ordering::SeqCst)
    }

    async fn deliver_closings(&self) {
        sqlx::query("UPDATE payout_cancellation_delivery SET due_at = statement_timestamp()")
            .execute(self.bank.pool())
            .await
            .unwrap();
        self.deliver().await;
    }

    async fn closings(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT outcome FROM payout_cancellation WHERE NOT EXISTS (
               SELECT FROM payout_evidence_hold h WHERE h.payment_id = payout_cancellation.payment_id)",
        )
        .fetch_all(self.m.database.pool())
        .await
        .unwrap()
    }

    async fn sent_by_the_old_sender(&self) -> i64 {
        let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_payment")
            .fetch_one(self.pay.pool())
            .await
            .unwrap();
        attempts + self.in_bank("SELECT count(*) FROM bank_transfer").await
    }

    async fn in_bank(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.bank.pool())
            .await
            .unwrap()
    }

    async fn booked(&self) -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM pretend_bank_received_transfer WHERE money_moved),
                    (SELECT count(*) FROM payout_attempt)",
        )
        .fetch_one(self.bank.pool())
        .await
        .unwrap()
    }

    async fn evidence(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT answer FROM bank_evidence ORDER BY evidence_id")
            .fetch_all(self.bank.pool())
            .await
            .unwrap()
    }

    async fn claimed(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM payout_preparation WHERE claimed_at IS NOT NULL")
            .fetch_one(self.pay.pool())
            .await
            .unwrap()
    }

    async fn states(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT payment_status FROM payment ORDER BY payment_id")
            .fetch_all(self.pay.pool())
            .await
            .unwrap()
    }

    async fn revision(&self) -> i64 {
        sqlx::query_scalar("SELECT revision FROM payout_control")
            .fetch_one(self.m.database.pool())
            .await
            .unwrap()
    }

    async fn revisions_of_the_payout(&self) -> (i64, i64, i64) {
        let obligation: i64 =
            sqlx::query_scalar("SELECT obligation_revision FROM payout_preparation")
                .fetch_one(self.pay.pool())
                .await
                .unwrap();
        let attempt: i64 = self
            .in_bank("SELECT control_revision FROM payout_attempt")
            .await;
        let reservation: i64 =
            sqlx::query_scalar("SELECT control_revision FROM payout_reservation")
                .fetch_one(self.m.database.pool())
                .await
                .unwrap();
        (obligation, attempt, reservation)
    }

    async fn next_round(&self) {
        let mut tx = self.m.owner.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'))")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE payout_control SET revision = revision + 1, changed_at = now()")
            .execute(&mut *tx)
            .await
            .unwrap();
        let limits = sqlx::query(
            "UPDATE payout_budget_limit SET round_id = round_id + 1
             WHERE incarnation = (SELECT incarnation FROM payout_control) AND currency = 'KRW'",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        assert_eq!(limits.rows_affected(), 2);
        tx.commit().await.unwrap();
    }

    async fn settled_once(&self, payouts: i64) {
        self.deliver().await;
        self.run().await;
        assert_eq!(
            self.states().await,
            vec!["SETTLED"; usize::try_from(payouts).unwrap()]
        );
        self.run().await;
        assert_eq!(self.booked().await, (payouts, payouts));
        assert_eq!(recorded_usage(&self.m).await, (payouts, payouts * SENT));
        assert_eq!(
            self.in_bank("SELECT count(DISTINCT request_id) FROM pretend_bank_received_transfer")
                .await,
            payouts
        );
        let confirmed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE 'confirmed:payout:%'",
        )
        .fetch_one(self.m.database.pool())
        .await
        .unwrap();
        assert_eq!(confirmed, payouts);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preparation_that_never_reached_banking_is_booked_once_by_two_instances_of_the_next_run()
{
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    chain.paid().await;
    chain.faults.preparations_lost.store(1, Ordering::SeqCst);
    chain.run().await;
    assert_eq!(chain.faults.preparations_lost.load(Ordering::SeqCst), 0);
    assert_eq!(chain.claimed().await, 1);
    assert_eq!(chain.booked().await, (0, 0));
    assert_eq!(recorded_usage(&chain.m).await, (0, 0));
    let (one, two) = (chain.instance().await, chain.instance().await);
    let (first, second) = tokio::join!(one.settle_paid_payments(), two.settle_paid_payments());
    first.unwrap();
    second.unwrap();
    assert_eq!(chain.booked().await, (1, 1));
    assert_eq!(recorded_usage(&chain.m).await, (1, SENT));
    assert_eq!(chain.states().await, ["PAID"]);
    let (first, second) = tokio::join!(one.settle_paid_payments(), two.settle_paid_payments());
    first.unwrap();
    second.unwrap();
    assert_eq!(chain.booked().await, (1, 1));
    chain.settled_once(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_recorded_before_the_revision_rose_twice_is_booked_under_the_revision_read_then() {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    chain.paid().await;
    let recorded = chain.revision().await;
    chain
        .faults
        .revision_rises_after_the_record
        .store(true, Ordering::SeqCst);
    chain.run().await;
    assert_eq!(chain.revision().await, recorded + 2);
    assert_eq!(chain.booked().await, (1, 1));
    assert_eq!(
        chain.revisions_of_the_payout().await,
        (recorded, recorded + 2, recorded + 2)
    );
    chain.settled_once(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_ended_after_the_record_or_after_the_claim_is_carried_on_and_booked_once() {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    for (payouts, point) in [(1, SETTLEMENT_AFTER_RECORD), (2, SETTLEMENT_AFTER_ATTEMPT)] {
        chain.paid().await;
        let ended = chain.instance().await;
        fail_parallel::cfg(ended.failpoints(), point, "1*panic").unwrap();
        let run = tokio::spawn(async move { ended.settle_paid_payments().await }).await;
        assert!(run.unwrap_err().is_panic());
        assert_eq!(chain.booked().await, (payouts - 1, payouts - 1));
        assert_eq!(
            chain.claimed().await,
            payouts - i64::from(point == SETTLEMENT_AFTER_RECORD)
        );
        chain.run().await;
        assert_eq!(chain.booked().await, (payouts, payouts));
        assert_eq!(recorded_usage(&chain.m).await, (payouts, payouts * SENT));
        chain.settled_once(payouts).await;
    }
}

async fn waits_for_the_lift(stop_at: &'static str) {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    chain.paid().await;
    let recorded = chain.revision().await;
    *chain.faults.stop_at.lock().unwrap() = Some(stop_at);
    let attempts = i64::from(stop_at == GRANT);
    for _ in 0..3 {
        chain.run().await;
        assert_eq!(chain.booked().await, (0, attempts));
        assert_eq!(recorded_usage(&chain.m).await, (0, 0));
        assert_eq!(chain.claimed().await, attempts);
    }
    let waited = if stop_at == GRANT {
        vec!["NEVER_RECEIVED"]
    } else {
        vec![]
    };
    assert_eq!(chain.evidence().await, waited);
    let stopped = chain.faults.stopped.lock().unwrap().take().unwrap();
    lift_the_stop(&chain.m, &stopped).await;
    let lifted = chain.revision().await;
    assert!(lifted >= recorded + 2, "{lifted} {recorded}");
    chain.run().await;
    assert_eq!(chain.booked().await, (1, 1));
    assert_eq!(
        chain.revisions_of_the_payout().await,
        (recorded, lifted, lifted)
    );
    chain.settled_once(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_stopped_after_its_record_waits_and_is_booked_once_after_the_lift() {
    waits_for_the_lift(RECORD).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_stopped_before_its_grant_waits_and_is_booked_once_after_the_lift() {
    waits_for_the_lift(GRANT).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn payouts_over_the_limit_of_a_round_wait_and_each_is_booked_once_when_a_round_has_room() {
    let chain = Chain::with_limits([2, 2 * SENT, 5, 5 * SENT]).await;
    for _ in 0..5 {
        chain.paid().await;
    }
    for booked in [2, 4, 5] {
        for _ in 0..2 {
            chain.run().await;
            assert_eq!(chain.booked().await, (booked, 5));
            assert_eq!(recorded_usage(&chain.m).await, (booked, booked * SENT));
            assert_eq!(chain.claimed().await, 5);
        }
        assert_eq!(
            chain
                .in_bank("SELECT count(*) FROM bank_evidence WHERE answer = 'NEVER_RECEIVED'")
                .await,
            0
        );
        chain.next_round().await;
    }
    chain.settled_once(5).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_the_bank_refused_stays_closed_and_no_run_takes_it_to_banking_or_sends_it() {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    let asked = chain.refused_and_closed().await;
    let old = chain.instance_that(false).await;
    for _ in 0..5 {
        chain.run().await;
        old.settle_paid_payments().await.unwrap();
        let (one, two) = (chain.instance().await, chain.instance_that(false).await);
        let (first, second) = tokio::join!(one.settle_paid_payments(), two.settle_paid_payments());
        first.unwrap();
        second.unwrap();
        assert_eq!(chain.faults.asked_of_banking.load(Ordering::SeqCst), asked);
    }
    assert_eq!(chain.booked().await, (0, 1));
    assert_eq!(
        chain
            .in_bank("SELECT count(*) FROM pretend_bank_received_transfer")
            .await,
        1
    );
    assert_eq!(chain.sent_by_the_old_sender().await, 0);
    assert_eq!(chain.evidence().await, ["REFUSED"]);
    assert_eq!(chain.closings().await, ["REFUSED"]);
    assert_eq!(recorded_usage(&chain.m).await, (1, SENT));
    assert_eq!(chain.claimed().await, 1);
    assert_eq!(chain.states().await, ["PAID"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_payout_the_ledger_holds_afterwards_is_taken_to_banking_again_and_never_sent_twice()
 {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    let asked = chain.refused_and_closed().await;
    chain.run().await;
    assert_eq!(chain.faults.asked_of_banking.load(Ordering::SeqCst), asked);
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(chain.bank.pool())
        .await
        .unwrap();
    chain.deliver_closings().await;
    assert!(chain.closings().await.is_empty());
    let old = chain.instance_that(false).await;
    for run in 1..=3 {
        chain.run().await;
        old.settle_paid_payments().await.unwrap();
        assert!(
            chain.faults.asked_of_banking.load(Ordering::SeqCst) >= asked + 2 * run,
            "{run}"
        );
        assert_eq!(
            chain
                .in_bank("SELECT count(*) FROM pretend_bank_received_transfer")
                .await,
            1
        );
        assert_eq!(chain.sent_by_the_old_sender().await, 0);
        assert_eq!(chain.states().await, ["PAID"]);
    }
    assert_eq!(chain.evidence().await, ["REFUSED", "REFUSED_BUT_MOVED"]);
    assert_eq!(recorded_usage(&chain.m).await, (1, SENT));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_payout_of_the_merchant_leaves_after_a_refused_one_closed_under_a_limit_of_one() {
    let chain = Chain::with_limits([2, 2 * SENT, 1, SENT]).await;
    let asked = chain.refused_and_closed().await;
    chain.the_bank_refuses_the_account(false).await;
    chain.paid().await;
    chain.run().await;
    assert_eq!(chain.booked().await, (1, 2));
    assert_eq!(recorded_usage(&chain.m).await, (2, 2 * SENT));
    assert_eq!(
        chain.faults.asked_of_banking.load(Ordering::SeqCst),
        asked + 1
    );
    chain.deliver().await;
    for _ in 0..2 {
        chain.run().await;
        assert_eq!(chain.states().await, ["PAID", "SETTLED"]);
    }
    assert_eq!(chain.booked().await, (1, 2));
    assert_eq!(
        chain.faults.asked_of_banking.load(Ordering::SeqCst),
        asked + 1
    );
    assert_eq!(chain.sent_by_the_old_sender().await, 0);
    assert_eq!(chain.closings().await, ["REFUSED"]);
}

impl Chain {
    async fn settled_payouts(&self, many: i64) -> Vec<i64> {
        let mut ids = Vec::new();
        for _ in 0..many {
            ids.push(self.paid().await);
        }
        self.run().await;
        self.settled_once(many).await;
        self.outcomes_asked_since();
        ids
    }

    fn outcomes_asked_since(&self) -> usize {
        self.faults.outcomes_asked.swap(0, Ordering::SeqCst)
    }

    async fn the_bank_returns(&self, id: i64) -> i64 {
        let number = linked_return(&self.bank, &format!("settlement-{id}"), SENT).await;
        self.deliver().await;
        let booked: i64 =
            sqlx::query_scalar("SELECT count(*) FROM ledger_entry WHERE entry_key = $1")
                .bind(format!("returned:payout:{id}"))
                .fetch_one(self.m.database.pool())
                .await
                .unwrap();
        assert_eq!(booked, 1);
        number
    }

    async fn returns(&self) -> Vec<(i64, i64)> {
        sqlx::query_as(
            "SELECT payment_id, return_number FROM payout_preparation
             WHERE return_number IS NOT NULL ORDER BY payment_id",
        )
        .fetch_all(self.pay.pool())
        .await
        .unwrap()
    }

    async fn returns_told(&self) -> Vec<i64> {
        sqlx::query_scalar(
            "SELECT payment_id FROM payout_preparation
             WHERE return_told_at IS NOT NULL ORDER BY payment_id",
        )
        .fetch_all(self.pay.pool())
        .await
        .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_payout_the_bank_returned_is_asked_about_after_many_settled() {
    let chain = Chain::with_limits([5, 5 * SENT, 5, 5 * SENT]).await;
    let ids = chain.settled_payouts(5).await;
    for _ in 0..3 {
        chain.run().await;
    }
    assert_eq!(chain.outcomes_asked_since(), 0);

    let number = chain.the_bank_returns(ids[2]).await;
    chain.run().await;
    assert_eq!(chain.outcomes_asked_since(), 1);
    assert_eq!(chain.returns().await, [(ids[2], number)]);
    for _ in 0..3 {
        chain.run().await;
    }
    assert_eq!(chain.outcomes_asked_since(), 0);
    assert_eq!(chain.returns().await, [(ids[2], number)]);
    assert_eq!(chain.states().await, ["SETTLED"; 5]);
    assert_eq!(chain.booked().await, (6, 5));
    assert_eq!(chain.sent_by_the_old_sender().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_behind_a_transaction_that_is_still_open_waits_for_it_and_is_not_passed_over() {
    let chain = Chain::with_limits([2, 2 * SENT, 2, 2 * SENT]).await;
    let ids = chain.settled_payouts(2).await;
    let mut open = chain.m.owner.begin().await.unwrap();
    let held: String = sqlx::query_scalar("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *open)
        .await
        .unwrap();
    let number = chain.the_bank_returns(ids[0]).await;
    for _ in 0..3 {
        chain.run().await;
        assert!(chain.returns_told().await.is_empty());
        let place: String = sqlx::query_scalar("SELECT walk_after FROM payout_return_walk")
            .fetch_one(chain.pay.pool())
            .await
            .unwrap();
        assert!(
            place.parse::<u64>().unwrap() <= held.parse().unwrap(),
            "{place} {held}"
        );
    }
    assert_eq!(chain.outcomes_asked_since(), 0);

    open.commit().await.unwrap();
    chain.run().await;
    assert_eq!(chain.returns_told().await, [ids[0]]);
    assert_eq!(chain.returns().await, [(ids[0], number)]);
    assert_eq!(chain.outcomes_asked_since(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_the_ledger_holds_is_the_only_settled_payout_asked_about_and_is_not_recorded() {
    let chain = Chain::with_limits([3, 3 * SENT, 3, 3 * SENT]).await;
    let ids = chain.settled_payouts(3).await;
    chain.the_bank_returns(ids[1]).await;
    sqlx::query(
        "INSERT INTO payout_evidence_hold (payment_id, attempt_key, account_id, prior_grant)
         SELECT payment_id, attempt_key, account_id, true FROM payout_reservation
         WHERE payment_id = $1",
    )
    .bind(ids[1])
    .execute(chain.m.owner.pool())
    .await
    .unwrap();
    for _ in 0..3 {
        chain.run().await;
        assert_eq!(chain.outcomes_asked_since(), 1);
        assert_eq!(chain.returns_told().await, [ids[1]]);
        assert!(chain.returns().await.is_empty());
    }
    assert_eq!(chain.states().await, ["SETTLED"; 3]);
    assert_eq!(chain.sent_by_the_old_sender().await, 0);
}
