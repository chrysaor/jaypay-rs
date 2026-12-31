#[path = "payout_batches/banking_evidence.rs"]
mod banking_evidence;
#[path = "payout_batches/banking_sends.rs"]
mod banking_sends;
#[path = "payout_batches/closes.rs"]
mod closes;
#[path = "payout_batches/drafts.rs"]
mod drafts;
#[path = "payout_batches/evidence.rs"]
mod evidence;
#[path = "payout_obligations/grant_identity.rs"]
#[allow(dead_code)]
mod grant_identity;
#[path = "payout_batches/grants.rs"]
mod grants;
#[path = "payout_batches/handovers.rs"]
mod handovers;
#[path = "payout_batches/limits.rs"]
mod limits;
#[path = "payout_batches/locks.rs"]
mod locks;
#[path = "payout_batches/making.rs"]
mod making;
#[path = "payout_batches/measured.rs"]
mod measured;
#[path = "payout_batches/not_sent.rs"]
mod not_sent;
#[path = "payout_batches/nothing_recorded.rs"]
mod nothing_recorded;
#[path = "payout_batches/paying.rs"]
mod paying;
#[path = "payout_batches/payment_measured.rs"]
mod payment_measured;
#[path = "payout_batches/payment_pays.rs"]
mod payment_pays;
#[path = "payout_batches/posting.rs"]
mod posting;
#[path = "payout_batches/progress.rs"]
mod progress;
#[path = "payout_batches/rechecks.rs"]
mod rechecks;
#[path = "payout_batches/recording.rs"]
mod recording;
#[path = "payout_batches/releases.rs"]
mod releases;
#[path = "payout_batches/rollback_to_0_22_0.rs"]
mod rollback_to_0_22_0;
#[path = "payout_batches/sent_again.rs"]
mod sent_again;
mod support;

use std::time::Duration;

use axum::http::HeaderMap;
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, guard},
};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};
use support::{Money, Postgres, business_zone, clock::Clock, new_member};
use time::Date;
use tokio::task::JoinHandle;

const PRICE: i64 = 10_000;
const ACCOUNT: i64 = 41;
const ANOTHER_ACCOUNT: i64 = 42;

struct Caller {
    address: String,
    headers: HeaderMap,
}

impl Caller {
    async fn of(money: &Money, service: &str) -> Self {
        let (verifier, headers) = grant_identity::identity_for("money-service", service).await;
        let direct = Guard::proven("money-service", &Metrics::default(), verifier);
        let routes = money_service::payout_batch_routes(
            money.database.clone(),
            money.ledger.clone(),
            business_zone(),
            true,
        );
        let address = support::serve(guard(routes, direct)).await;
        Self {
            address: format!("http://{address}"),
            headers,
        }
    }
}

struct Batches {
    money: Money,
    clock: Clock,
    payment: Caller,
    banking: Caller,
}

struct Paid {
    payment_id: String,
    debit: String,
    payer: String,
    merchant: String,
}

impl Paid {
    fn body(&self, amount: i64, offset: i64) -> Value {
        json!({
            "paymentId": self.payment_id, "debitRequestId": self.debit,
            "merchantId": self.merchant, "amount": amount, "offset": offset,
        })
    }

    fn in_a_request(&self, amount: i64, offset: i64) -> Value {
        json!({
            "paymentId": self.payment_id, "debitRequestId": self.debit,
            "amount": amount, "offset": offset,
        })
    }

    fn alone_in_a_request(&self, amount: i64, offset: i64) -> Value {
        json!({"merchantId": self.merchant, "payments": [self.in_a_request(amount, offset)]})
    }
}

impl Batches {
    async fn start() -> Self {
        let postgres = Postgres::start_used_before_the_handover().await;
        let clock = Clock::at_noon(&postgres.owner().await).await;
        let money = Money::start_on(postgres).await;
        let (status, read) = money.get("/ledger/reconciliation").await;
        assert_eq!(status, StatusCode::OK, "{read}");
        money
            .execute(
                "UPDATE payout_control SET enforced_since = clock_timestamp(), evidence_max_age_seconds = 3600",
            )
            .await;
        let payment = Caller::of(&money, "payment-service").await;
        let banking = Caller::of(&money, "banking-service").await;
        Self {
            money,
            clock,
            payment,
            banking,
        }
    }

    async fn with_limits(round: i64, unresolved: i64, maximum: i64) -> Self {
        let batches = Self::start().await;
        batches.limits(round, unresolved, maximum).await;
        batches
    }

    async fn limits(&self, round: i64, unresolved: i64, maximum: i64) {
        self.money
            .execute(&format!(
                "INSERT INTO payout_usage SELECT 'KRW', incarnation, 1, 0, 0 FROM payout_control
                     ON CONFLICT DO NOTHING;
                 DELETE FROM payout_total_limit;
                 DELETE FROM payout_merchant_limit WHERE merchant_id IS NULL;
                 INSERT INTO payout_total_limit VALUES ('KRW', {round}, {unresolved});
                 INSERT INTO payout_merchant_limit VALUES ('KRW', NULL, {maximum})"
            ))
            .await;
    }

    fn post(&self, caller: &Caller, path: &str, body: &Value) -> RequestBuilder {
        self.money
            .client()
            .post(format!("{}{path}", caller.address))
            .headers(caller.headers.clone())
            .json(body)
    }

    async fn asked(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        self.money
            .send_once(self.post(&self.payment, path, body))
            .await
    }

    async fn today(&self) -> Date {
        sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
            .bind(business_zone().name())
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn paid(&self, merchant: &str, price: i64) -> Paid {
        let payment_id = new_member();
        let debit = format!("payment-{payment_id}-decrease");
        let payer = self.money.member_with_balance(price).await;
        self.money.pay(&debit, &payer, merchant, price, "0").await;
        Paid {
            payment_id,
            debit,
            payer,
            merchant: merchant.to_owned(),
        }
    }

    async fn record(&self, paid: &Paid, amount: i64, offset: i64) -> (StatusCode, Value) {
        let body = paid.alone_in_a_request(amount, offset);
        let (status, answer) = self.asked("/ledger/payout-batches/payouts", &body).await;
        (status, answer["payments"][0].clone())
    }

    async fn recorded(&self, merchant: &str, price: i64) -> Paid {
        let paid = self.paid(merchant, price).await;
        let (status, answer) = self.record(&paid, price, 0).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["recorded"], "NOW", "{answer}");
        paid
    }

    async fn make_body(&self, merchant: &str, account: i64) -> Value {
        json!({
            "merchantId": merchant, "payoutDay": self.today().await.to_string(),
            "accountId": account.to_string(), "currency": "KRW",
        })
    }

    async fn make(&self, merchant: &str, account: i64) -> Value {
        let body = self.make_body(merchant, account).await;
        let (status, answer) = self.asked("/ledger/payout-batches", &body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn closed(&self, merchant: &str) -> Value {
        let answer = self.make(merchant, ACCOUNT).await;
        assert_eq!(answer["decision"], "MAKING", "{answer}");
        answer["draft"].clone()
    }

    async fn made(&self, merchant: &str) -> Value {
        self.made_to(merchant, ACCOUNT).await
    }

    async fn made_to(&self, merchant: &str, account: i64) -> Value {
        let answer = self.make(merchant, account).await;
        assert_eq!(answer["decision"], "MAKING", "{answer}");
        self.post_the_payments().await;
        let sealed = self.make(merchant, account).await;
        assert_eq!(sealed["decision"], "BATCH_OF_THE_DAY", "{sealed}");
        assert_eq!(sealed["batch"]["batchId"], answer["draft"]["batchId"]);
        sealed["batch"].clone()
    }

    async fn ready(&self, merchant: &str, coming: i64) -> Value {
        self.ready_for(merchant, i64::from(coming > 0), coming)
            .await
    }

    async fn ready_for(&self, merchant: &str, payments: i64, coming: i64) -> Value {
        let mut body = self.make_body(merchant, ACCOUNT).await;
        body["payments"] = json!(payments);
        body["amount"] = json!(coming);
        let (status, answer) = self.asked("/ledger/payout-batches/readiness", &body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn control(&self) -> (uuid::Uuid, i64) {
        sqlx::query_as("SELECT incarnation, revision FROM payout_control")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn dispatch_body(&self, batch: &Value) -> Value {
        let (incarnation, revision) = self.control().await;
        json!({
            "batchId": batch["batchId"], "merchantId": batch["merchantId"],
            "accountId": ACCOUNT.to_string(),
            "attemptKey": format!("payout-batch-{}", batch["batchId"].as_str().unwrap()),
            "payoutDay": batch["payoutDay"], "amount": batch["amount"], "currency": "KRW",
            "controlIncarnation": incarnation.to_string(), "controlRevision": revision,
            "callId": uuid::Uuid::new_v4().to_string(),
        })
    }

    async fn dispatched(&self, body: &Value) -> (StatusCode, Value) {
        self.money
            .send_once(self.post(
                &self.banking,
                "/ledger/payout-batches/dispatch-grants",
                body,
            ))
            .await
    }

    async fn dispatch(&self, batch: &Value) -> (StatusCode, Value) {
        let body = self.dispatch_body(batch).await;
        self.dispatched(&body).await
    }

    async fn granted(&self, batch: &Value) {
        let (status, answer) = self.dispatch(batch).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["decision"], "GRANTED_NOW", "{answer}");
    }

    async fn close(&self, batch: &Value, sql: &str) {
        self.money.execute(&closing(batch, sql)).await;
    }

    async fn a_day_passes(&self) {
        self.money
            .execute(
                "UPDATE payout_batch SET payout_day = payout_day - 1;
                 UPDATE payout_batch_draft SET payout_day = payout_day - 1,
                     day_ends_at = day_ends_at - interval '1 day'",
            )
            .await;
    }

    async fn stop(&self) {
        self.money
            .execute(
                "INSERT INTO payout_block
                     (scope, cause, opened_incarnation, opened_at, opened_revision,
                      last_observed_incarnation, last_observed_revision)
                 SELECT 'GLOBAL', 'STAFF', incarnation, now(), revision, incarnation, revision
                 FROM payout_control;
                 UPDATE payout_control SET revision = revision + 1",
            )
            .await;
    }

    async fn lift(&self) {
        self.money
            .execute(
                "UPDATE payout_block SET closed_at = now(), closed_revision = opened_revision + 1,
                     closed_incarnation = opened_incarnation WHERE closed_at IS NULL;
                 UPDATE payout_control SET revision = revision + 1",
            )
            .await;
    }

    async fn usage(&self) -> (i64, i64, i64) {
        sqlx::query_as("SELECT round_id, round_amount, unresolved_amount FROM payout_usage")
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn total(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn items(&self, batch: &Value) -> Vec<(String, i64)> {
        sqlx::query_as(
            "SELECT payment_id::text, sent FROM payout_batch_item WHERE batch_id::text = $1
             ORDER BY payment_id",
        )
        .bind(batch["batchId"].as_str().unwrap())
        .fetch_all(self.money.database.pool())
        .await
        .unwrap()
    }
}

const NOT_OF_THE_ACCOUNT: &str = "closed_as = 'REFUSED', of_the_account = false";
const OF_THE_ACCOUNT: &str = "closed_as = 'REFUSED', of_the_account = true";

fn closing(batch: &Value, closed: &str) -> String {
    let id = batch["batchId"].as_str().unwrap();
    format!(
        "UPDATE payout_usage SET unresolved_amount = unresolved_amount - coalesce(
             (SELECT amount FROM payout_batch_reservation WHERE batch_id = '{id}'), 0);
         UPDATE payout_batch SET closed_at = now(), {closed} WHERE batch_id = '{id}';
         UPDATE payout_batch_item i SET released_at = now() FROM payout_batch b
             WHERE i.batch_id = '{id}' AND b.batch_id = i.batch_id AND b.closed_as <> 'MOVED'"
    )
}

fn sorted(paid: &[&Paid]) -> Vec<String> {
    let mut ids: Vec<_> = paid.iter().map(|paid| paid.payment_id.clone()).collect();
    ids.sort_by_key(|id| id.parse::<i64>().unwrap());
    ids
}

fn names(items: Vec<(String, i64)>) -> Vec<String> {
    items.into_iter().map(|(id, _)| id).collect()
}

const TRIES: usize = 10;

fn sent(request: RequestBuilder) -> JoinHandle<(StatusCode, Value)> {
    tokio::spawn(async move {
        let answer = request.send().await.unwrap();
        let status = answer.status();
        let body = answer.text().await.unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    })
}

async fn waits_before_it_is_answered<T>(
    money: &Money,
    statement: &str,
    before: &JoinHandle<T>,
) -> bool {
    tokio::select! {
        _ = until_waits_for(money, statement) => true,
        () = async {
            while !before.is_finished() {
                tokio::task::yield_now().await;
            }
        } => false,
    }
}

async fn until_waits_for(money: &Money, statement: &str) -> i32 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let pid = sqlx::query_scalar(
                "SELECT pid FROM pg_stat_activity WHERE datname = current_database()
                 AND wait_event_type = 'Lock' AND strpos(query, $1) > 0 LIMIT 1",
            )
            .bind(statement)
            .fetch_optional(money.owner.pool())
            .await
            .unwrap();
            if let Some(pid) = pid {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("nothing waits in {statement}"))
}
