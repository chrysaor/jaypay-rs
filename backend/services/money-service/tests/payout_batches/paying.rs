use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Path, Request},
    middleware::{Next, from_fn},
    response::IntoResponse,
    routing::get,
};
use banking_service::adapter::{
    bank::PretendBank, dispatch_grant::Client, payout_delivery::Delivery,
};
use jaypay_common::{
    approval::Tiers,
    database::Database,
    flow::{FlowEvents, WaitingSteps},
    http_client::Url,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use payment_service::{
    Neighbours, Payments, Policy, SettlementGauges,
    adapter::{
        batch_payouts::{BatchPayouts, JOB, Pace},
        encryption::Aes,
        ledger_pass::PassTiming,
    },
    application::SettlementRun,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use time::{Date, Month, Time};
use uuid::Uuid;

use super::{Batches, banking_evidence::delivery, banking_sends::Joined};
use crate::{
    grant_identity::identity_for,
    support::{business_zone, clock::Clock, new_request_id, serve, url},
};

pub(super) const MOST: i64 = 100_000_000_000;
pub(super) const TEN: Time = match Time::from_hms(10, 0, 0) {
    Ok(ten) => ten,
    Err(_) => panic!("ten is a time of day"),
};

pub(super) const A_BATCH: &str = "/ledger/payout-batches/{batchId}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    AnswerLost,
    NotReached,
    LastPayoutLeftOut,
    PayoutsTurned,
    AnotherPayoutTold,
}

impl Fault {
    fn retold(self, mut answer: Value) -> Value {
        let payouts = answer["payments"].as_array_mut().unwrap();
        match self {
            Self::LastPayoutLeftOut => {
                payouts.pop();
            }
            Self::PayoutsTurned => payouts.reverse(),
            Self::AnotherPayoutTold => payouts[0]["paymentId"] = json!("999999"),
            Self::AnswerLost | Self::NotReached => {}
        }
        answer
    }
}

#[derive(Clone)]
pub(super) struct Answered {
    pub(super) path: String,
    pub(super) asked: Instant,
    pub(super) took: Duration,
}

#[derive(Clone, Default)]
pub(super) struct Line {
    asked: Arc<Mutex<Vec<String>>>,
    faults: Arc<Mutex<HashMap<&'static str, (Fault, usize)>>>,
    answered: Arc<Mutex<Vec<Answered>>>,
}

impl Line {
    pub(super) fn fails(&self, path: &'static str, fault: Fault, times: usize) {
        self.faults.lock().unwrap().insert(path, (fault, times));
    }

    pub(super) fn asked(&self, path: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|asked| asked.as_str() == path)
            .count()
    }

    pub(super) fn answers_since_the_last_look(&self) -> Vec<Answered> {
        std::mem::take(&mut self.answered.lock().unwrap())
    }

    pub(super) fn works_again(&self) {
        self.faults.lock().unwrap().clear();
    }

    fn fault_of(&self, path: &str) -> Option<Fault> {
        let batch = path
            .strip_prefix("/ledger/payout-batches/")
            .is_some_and(|last| Uuid::parse_str(last).is_ok());
        let path = if batch { A_BATCH } else { path };
        self.asked.lock().unwrap().push(path.to_owned());
        let mut faults = self.faults.lock().unwrap();
        let (fault, times) = faults.get_mut(path)?;
        *times = times.checked_sub(1)?;
        Some(*fault)
    }

    async fn between(&self, app: Router, audience: &'static str) -> Url {
        let (verifier, headers) = identity_for(audience, "payment-service").await;
        let token = headers[TOKEN_HEADER].clone();
        let line = self.clone();
        let app = guard(app, Guard::proven(audience, &Metrics::default(), verifier)).layer(
            from_fn(move |mut request: Request, next: Next| {
                request.headers_mut().insert(TOKEN_HEADER, token.clone());
                let path = request.uri().path().to_owned();
                let fault = line.fault_of(&path);
                let answered = line.answered.clone();
                async move {
                    let asked = Instant::now();
                    let answer = match fault {
                        None => next.run(request).await,
                        Some(Fault::NotReached) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                        Some(Fault::AnswerLost) => {
                            next.run(request).await;
                            StatusCode::BAD_GATEWAY.into_response()
                        }
                        Some(retells) => {
                            let answer = next.run(request).await;
                            let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
                            Json(retells.retold(serde_json::from_slice(&body).unwrap()))
                                .into_response()
                        }
                    };
                    answered.lock().unwrap().push(Answered {
                        path,
                        asked,
                        took: asked.elapsed(),
                    });
                    answer
                }
            }),
        );
        url(serve(app).await)
    }
}

pub(super) struct Paying {
    pub(super) joined: Joined,
    pub(super) pay: Database,
    pub(super) ledger: Line,
    pub(super) bank: Line,
    neighbours: Neighbours,
    bank_of_0_22_0: Url,
    encryption: String,
    front: String,
    told: Delivery,
    clock: Clock,
}

pub(super) struct Instance {
    pub(super) payments: Arc<Payments>,
    pub(super) payouts: BatchPayouts,
    _flow: WaitingSteps,
}

async fn payment_database(joined: &Joined) -> Database {
    let (server, _) = joined
        .batches
        .money
        .postgres
        .owner_url
        .rsplit_once('/')
        .unwrap();
    Database::connect(&format!("{server}/payment"), None, &Metrics::default())
        .await
        .unwrap()
}

pub(super) async fn shows_between_two_reconciliations(batches: &Batches, day: Date, at: Time) {
    let owner = batches.money.owner.pool();
    for _ in 0..200 {
        let mut none_starts = owner.begin().await.unwrap();
        sqlx::query("LOCK TABLE ledger_reconciliation_run IN EXCLUSIVE MODE")
            .execute(&mut *none_starts)
            .await
            .unwrap();
        let runs: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM ledger_reconciliation_run WHERE outcome = 'RUNNING')",
        )
        .fetch_one(&mut *none_starts)
        .await
        .unwrap();
        if !runs {
            batches.clock.shows(day, at).await;
            none_starts.commit().await.unwrap();
            let (status, read) = batches.money.get("/ledger/reconciliation").await;
            assert_eq!(status, StatusCode::OK, "{read}");
            return;
        }
        drop(none_starts);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("a reconciliation of the ledger always ran");
}

async fn member(Path(id): Path<String>) -> Json<Value> {
    Json(json!({
        "membershipId": id, "name": "Member", "email": "member@example.com",
        "address": "Seocho", "valid": true, "corp": id.len() < 9
    }))
}

pub(super) const fn day(month: Month, day: u8) -> Date {
    match Date::from_calendar_date(2027, month, day) {
        Ok(day) => day,
        Err(_) => panic!("the day is in the calendar"),
    }
}

pub(super) const THURSDAY: Date = day(Month::January, 14);
pub(super) const FRIDAY: Date = day(Month::January, 15);
pub(super) const MONDAY: Date = day(Month::January, 18);
pub(super) const TUESDAY: Date = day(Month::January, 19);

impl Paying {
    pub(super) async fn start() -> Self {
        let joined = Joined::start().await;
        joined.batches.limits(MOST, MOST, MOST).await;
        let pay = payment_database(&joined).await;
        pay.migrate(payment_service::adapter::persistence::migrations())
            .await
            .unwrap();
        let clock = Clock::showing(&pay, business_zone(), THURSDAY, TEN).await;
        let pay = payment_database(&joined).await;
        let money = &joined.batches.money;
        let routes = money_service::router(
            money.ledger.clone(),
            money.approvals.clone(),
            &money.settings,
        )
        .merge(money_service::adapter::web::reconciliation_routes(
            money.reconciliations.clone(),
        ))
        .merge(money_service::payout_batch_routes(
            money.database.clone(),
            money.ledger.clone(),
            business_zone(),
            true,
        ));
        let (ledger, bank) = (Line::default(), Line::default());
        let members = url(serve(Router::new().route("/memberships/{id}", get(member))).await);
        let database = money.postgres.banking_database().await;
        let grants = Client::new(
            database.clone(),
            Metrics::default(),
            joined
                .ledger(
                    Arc::new(AtomicUsize::new(0)),
                    Arc::new(Mutex::new(super::banking_sends::Reply::Delivered)),
                )
                .await,
            business_zone(),
        )
        .unwrap()
        .with_simulated_payouts();
        let banking = || {
            let banking = banking_service::banking(
                database.clone(),
                members.clone(),
                PretendBank::new(database.clone(), business_zone()),
                Metrics::default(),
                Duration::from_secs(5),
            );
            Arc::new(banking.unwrap())
        };
        let bank_of_0_22_0 = bank
            .between(
                banking_service::banking_routes(banking(), None),
                "banking-service",
            )
            .await;
        let neighbours = Neighbours {
            membership: members.clone(),
            money: ledger.between(routes, "money-service").await,
            banking: bank
                .between(
                    banking_service::banking_routes(banking(), Some(grants)).merge(
                        banking_service::payout_account_routes(
                            database.clone(),
                            business_zone(),
                            PretendBank::new(database.clone(), business_zone()),
                        ),
                    ),
                    "banking-service",
                )
                .await,
        };
        let (told, _) = delivery(&joined).await;
        let mut paying = Self {
            joined,
            pay,
            ledger,
            bank,
            neighbours,
            bank_of_0_22_0,
            encryption: Uuid::new_v4().simple().to_string(),
            front: String::new(),
            told,
            clock,
        };
        let first = paying.instance().await;
        first
            .payments
            .authority_after_its_first_control()
            .await
            .unwrap();
        paying.front = paying.front_of(&first).await;
        paying
    }

    async fn front_of(&self, of: &Instance) -> String {
        let metrics = Metrics::default();
        let approvals = payment_service::approvals(
            of.payments.clone(),
            self.pay.pool().clone(),
            &metrics,
            Duration::from_secs(3600),
        );
        let money = self.neighbours.money.clone();
        let gate = payment_service::staff_gate(
            approvals.clone(),
            Tiers::new(100_000, 1_000_000, 1_000_000).unwrap(),
            money.clone(),
            &metrics,
        )
        .unwrap();
        let checked = payment_service::ledger_pass(
            self.pay.pool().clone(),
            money,
            &metrics,
            "payment-service-under-test".to_owned(),
            PassTiming::default(),
        )
        .unwrap();
        let payouts = payment_service::adapter::batch_payouts::BatchPayouts::new(
            of.payments.clone(),
            self.pay.pool().clone(),
            jaypay_business_zone::BusinessZone::named("Asia/Tokyo").unwrap(),
            "payment-service-under-test".to_owned(),
            payment_service::adapter::batch_payouts::Pace::default(),
            payment_service::adapter::metrics::SettlementRuns::default(),
        );
        let read = payment_service::read_model(
            &metrics,
            Url::parse("http://127.0.0.1:9").unwrap(),
            &self.encryption,
        )
        .unwrap();
        let address = serve(payment_service::router(
            of.payments.clone(),
            payment_service::AMOUNT_MAX,
            approvals,
            gate,
            read,
            self.pay.pool().clone(),
            vec![checked.into(), payouts.into()],
        ))
        .await;
        format!("http://{address}")
    }

    pub(super) async fn instance(&self) -> Instance {
        self.instance_that(true).await
    }

    pub(super) async fn instance_that(&self, in_batches: bool) -> Instance {
        let pace = Pace {
            renewed_every: Duration::ZERO,
            ..Pace::default()
        };
        self.instance_of(in_batches, 2, pace).await
    }

    pub(super) async fn instance_of(&self, in_batches: bool, at_once: u16, pace: Pace) -> Instance {
        let metrics = Metrics::default();
        let (flow, events) = FlowEvents::waiting_on(&metrics);
        let mut policy = Policy::default();
        policy.payouts.in_batches = in_batches;
        policy.payouts.payments_a_page = at_once;
        policy.payouts.payouts_a_request = at_once.min(policy.payouts.payouts_a_request);
        let mut neighbours = self.neighbours.clone();
        if !in_batches {
            neighbours.banking = self.bank_of_0_22_0.clone();
        }
        let database = payment_database(&self.joined).await;
        let payments = Arc::new(
            payment_service::payments(
                database.clone(),
                neighbours,
                flow,
                metrics.clone(),
                policy,
                Aes::new(&self.encryption).unwrap(),
            )
            .unwrap(),
        );
        Instance {
            payouts: payment_service::batch_payouts(
                &payments,
                &database,
                business_zone(),
                &SettlementGauges::new(&metrics),
                pace,
            ),
            payments,
            _flow: events,
        }
    }

    pub(super) fn batches(&self) -> &Batches {
        &self.joined.batches
    }

    pub(super) async fn begins(&self) {
        sqlx::query(
            "INSERT INTO scheduled_job_run (job_name, slot_start, started_by) \
             VALUES ($1, clock_timestamp(), 'TIMER') ON CONFLICT DO NOTHING",
        )
        .bind(JOB)
        .execute(self.pay.pool())
        .await
        .unwrap();
    }

    pub(super) async fn runs(&self, instance: &Instance) -> SettlementRun {
        let run = self.runs_once(instance).await;
        if !self.waits_for_a_batch_that_is_being_made().await {
            return run;
        }
        self.batches().post_the_payments().await;
        self.runs_once(instance).await
    }

    async fn waits_for_a_batch_that_is_being_made(&self) -> bool {
        self.count("SELECT count(*) FROM payout_batch_wait WHERE reason = 'BATCH_BEING_MADE'")
            .await
            > 0
    }

    pub(super) async fn runs_once(&self, instance: &Instance) -> SettlementRun {
        for _ in 0..50 {
            self.begins().await;
            let run = instance.payouts.turn().await.unwrap().unwrap();
            if !matches!(
                run,
                SettlementRun::LedgerUnread | SettlementRun::ReturnsUnread
            ) {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("the ledger could not be read in fifty runs");
    }

    pub(super) async fn delivered(&self) {
        self.told_to_the_ledger().await;
        self.batches().post_the_payments().await;
    }

    pub(super) async fn told_to_the_ledger(&self) {
        self.in_bank("UPDATE payout_batch_delivery SET due_at = statement_timestamp()")
            .await;
        while self.told.deliver_once().await.unwrap() {}
    }

    pub(super) async fn in_bank(&self, sql: &str) {
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(self.joined.bank.pool())
            .await
            .unwrap();
    }

    pub(super) async fn in_payment(&self, sql: &str) {
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(self.pay.pool())
            .await
            .unwrap();
    }

    pub(super) async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.pay.pool())
            .await
            .unwrap()
    }

    pub(super) async fn shows(&self, day: Date, at: Time) {
        shows_between_two_reconciliations(self.batches(), day, at).await;
        self.clock.shows(day, at).await;
        self.joined.clock_of_the_bank.shows(day, at).await;
    }

    pub(super) async fn merchant(&self, id: &str, account: &str) -> String {
        self.joined.register(id, account).await;
        let digits: Vec<u32> = format!("{id:0>9}")
            .chars()
            .map(|digit| digit.to_digit(10).unwrap())
            .collect();
        let weighted: u32 = digits
            .iter()
            .zip([1, 3, 7, 1, 3, 7, 1, 3, 5])
            .map(|(digit, weight)| digit * weight)
            .sum();
        let check = (10 - (weighted + digits[8] * 5 / 10) % 10) % 10;
        let answer = reqwest::Client::new()
            .put(format!("{}/merchants/{id}/admission", self.front))
            .header("x-jaypay-customer-site", "1")
            .header("x-jaypay-member-id", id)
            .json(&json!({
                "businessNumber": format!("{id:0>9}{check}"),
                "representativeName": "Kim Representative", "termsAccepted": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        id.to_owned()
    }

    pub(super) async fn pays(&self, merchant: &str, price: i64) -> i64 {
        let payer = self.batches().money.member_with_balance(price).await;
        let paid: Value = reqwest::Client::new()
            .post(format!("{}/payment/request", self.front))
            .json(&json!({
                "requestId": new_request_id(), "requestMembershipId": payer,
                "franchiseId": merchant, "requestPrice": price
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(paid["paymentStatus"], "PAID", "{paid}");
        paid["paymentId"].as_i64().unwrap()
    }

    pub(super) async fn statuses(&self) -> Vec<(i64, String)> {
        sqlx::query_as("SELECT payment_id, payment_status FROM payment ORDER BY payment_id")
            .fetch_all(self.pay.pool())
            .await
            .unwrap()
    }

    pub(super) async fn waits(&self) -> Vec<(String, String, i64)> {
        sqlx::query_as(
            "SELECT merchant_id::text, reason, amount FROM payout_batch_wait ORDER BY merchant_id",
        )
        .fetch_all(self.pay.pool())
        .await
        .unwrap()
    }

    pub(super) async fn wait_is_of_the_account(&self) -> Option<i64> {
        sqlx::query_scalar("SELECT account_id FROM payout_batch_wait")
            .fetch_one(self.pay.pool())
            .await
            .unwrap()
    }

    pub(super) async fn payout_account_at_the_bank(&self, merchant: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT account_id FROM payout_designation WHERE merchant_id = $1 \
             ORDER BY revision DESC LIMIT 1",
        )
        .bind(merchant.parse::<i64>().unwrap())
        .fetch_one(self.joined.bank.pool())
        .await
        .unwrap()
    }

    pub(super) async fn waits_for_the_batch(&self) -> Option<Uuid> {
        sqlx::query_scalar("SELECT waits_for FROM payout_batch_wait")
            .fetch_one(self.pay.pool())
            .await
            .unwrap()
    }

    pub(super) async fn kept(&self) -> Vec<(String, i64, i64, Option<String>, bool, bool)> {
        sqlx::query_as(
            "SELECT merchant_id::text, amount, payments, outcome, linked_at IS NOT NULL, \
                    return_number IS NOT NULL FROM payout_batch ORDER BY stored_at, batch_id",
        )
        .fetch_all(self.pay.pool())
        .await
        .unwrap()
    }

    pub(super) async fn entries_named(&self, name: &str) -> i64 {
        self.batches()
            .money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key LIKE $1 || '%'",
                name,
            )
            .await
    }

    pub(super) async fn lease_runs_out(&self) {
        self.in_payment(
            "UPDATE scheduled_job_run SET leased_until = '2000-01-01' WHERE lease_id IS NOT NULL",
        )
        .await;
    }

    pub(super) async fn dies_at(&self, point: &'static str) -> bool {
        let instance = self.instance().await;
        let failpoints = instance.payments.failpoints();
        fail_parallel::cfg(failpoints.clone(), point, "1*panic").unwrap();
        for _ in 0..20 {
            self.begins().await;
            let payouts = instance.payouts.clone();
            let ended = tokio::spawn(async move { payouts.turn().await }).await;
            self.lease_runs_out().await;
            if ended.is_err_and(|ended| ended.is_panic()) {
                return true;
            }
            self.delivered().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        false
    }

    pub(super) async fn pays_out(&self, instance: &Instance) {
        self.runs(instance).await;
        self.delivered().await;
        self.runs(instance).await;
    }

    pub(super) async fn sent_once_to(&self, accounts: &[(&str, i64)]) {
        let mut sent: Vec<_> = self
            .joined
            .booked()
            .await
            .into_iter()
            .map(|(_, account, amount)| (account, amount))
            .collect();
        sent.sort();
        let mut expected: Vec<_> = accounts
            .iter()
            .map(|(account, amount)| ((*account).to_owned(), *amount))
            .collect();
        expected.sort();
        assert_eq!(sent, expected);
    }

    pub(super) async fn refunded(&self, payment: i64, amount: i64) {
        let answer = reqwest::Client::new()
            .post(format!("{}/payments/{payment}/refunds", self.front))
            .header("x-jaypay-staff", "manager-kim")
            .header("Idempotency-Key", new_request_id())
            .json(&json!({"amount": amount, "reason": "DUPLICATE", "memo": "Paid twice"}))
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let body: Value = answer.json().await.unwrap();
        assert_eq!(body["refundStatus"], "SUCCEEDED", "{status} {body}");
    }

    pub(super) async fn shown_to(&self, merchant: &str) -> Vec<Value> {
        let answer: Value = reqwest::get(format!("{}/merchants/{merchant}/payments", self.front))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        answer["payments"].as_array().unwrap().clone()
    }

    pub(super) async fn the_bank_corrects_what_it_booked_for_the_batches(&self) {
        let keys: Vec<String> = sqlx::query_scalar("SELECT attempt_key FROM payout_batch_attempt")
            .fetch_all(self.joined.bank.pool())
            .await
            .unwrap();
        let bank = PretendBank::new(self.joined.bank.clone(), business_zone());
        for key in keys {
            bank.correct_booking(&key, Some(1)).await;
        }
    }

    pub(super) async fn the_bank_returns(&self, amount: i64) {
        self.the_bank_returns_as("returned-", amount).await;
    }

    pub(super) async fn the_bank_returns_again(&self, amount: i64) {
        self.the_bank_returns_as("returned-again-", amount).await;
    }

    async fn the_bank_returns_as(&self, named: &str, amount: i64) {
        self.in_bank(&format!(
            "WITH sent AS (SELECT * FROM pretend_bank_received_transfer \
                           WHERE request_id LIKE 'payout-batch-%' AND money_moved \
                           ORDER BY transaction_number LIMIT 1), \
             back AS (INSERT INTO pretend_bank_received_transfer \
                        (request_id, bank_decision, money_moved, amount, from_account, to_account) \
                      SELECT '{named}' || request_id, 'ACCEPTED', true, {amount}, to_account, from_account \
                      FROM sent RETURNING transaction_number) \
             INSERT INTO pretend_bank_return (original_number, return_number) \
             SELECT sent.transaction_number, back.transaction_number FROM sent, back"
        ))
        .await;
    }

    pub(super) async fn books_agree(&self, instance: &Instance) {
        let found = instance.payments.reconcile_merchants().await.unwrap();
        assert_eq!(found.expect("the ledger was read").mismatches, []);
    }
}
