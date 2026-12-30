use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    extract::Request,
    http::HeaderMap,
    middleware::{Next, from_fn},
    response::IntoResponse,
};
use banking_service::{
    adapter::{bank::PretendBank, dispatch_grant::Client, persistence::PgBanking},
    application::Accounts,
    domain::{ChangedBy, Registered, Registration},
};
use jaypay_common::{
    database::{Database, Pool},
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use money_service::application::SlotRun;
use tokio::{sync::Barrier, time::timeout};

use super::{
    Batches, PRICE, StatusCode, Value,
    banking_evidence::delivery,
    grants::scheduler,
    json, new_member,
    paying::{TEN, THURSDAY, shows_between_two_reconciliations},
};
use crate::{
    grant_identity::identity_for,
    support::{business_zone, clock::Clock, concurrently, serve, url},
};

const MANY: i64 = 1_000_000 * PRICE;

#[derive(Clone)]
pub(super) enum Reply {
    Delivered,
    Lost,
    Held(Arc<Barrier>),
}

async fn meet(gate: &Barrier) {
    timeout(Duration::from_secs(10), gate.wait()).await.unwrap();
}

#[derive(Clone)]
pub(super) struct Instance {
    address: String,
    headers: HeaderMap,
    asked: Arc<AtomicUsize>,
    reply: Arc<Mutex<Reply>>,
}

impl Instance {
    pub(super) fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    pub(super) fn reply(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    async fn post(&self, path: &str, body: &Value) -> StatusCode {
        reqwest::Client::new()
            .post(format!("{}/banking/payout-batches/{path}", self.address))
            .headers(self.headers.clone())
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    }

    pub(super) async fn prepare(&self, body: &Value) -> StatusCode {
        self.post("prepare", body).await
    }

    pub(super) async fn inquire(&self, body: &Value) -> StatusCode {
        self.post("inquire", &json!({"batchId": body["batchId"]}))
            .await
    }
}

pub(super) struct Joined {
    pub(super) batches: Batches,
    pub(super) bank: Database,
    pub(super) clock_of_the_bank: Clock,
}

impl Joined {
    pub(super) async fn start() -> Self {
        let batches = Batches::start().await;
        shows_between_two_reconciliations(&batches, THURSDAY, TEN).await;
        let clock_of_the_bank = Clock::showing(
            &batches.money.postgres.banking_database().await,
            business_zone(),
            THURSDAY,
            TEN,
        )
        .await;
        let bank = batches.money.postgres.banking_database().await;
        Self {
            batches,
            bank,
            clock_of_the_bank,
        }
    }

    pub(super) async fn with_room() -> Self {
        let joined = Self::start().await;
        joined.batches.limits(MANY, MANY, MANY).await;
        joined
    }

    pub(super) async fn ledger(
        &self,
        asked: Arc<AtomicUsize>,
        reply: Arc<Mutex<Reply>>,
    ) -> jaypay_common::http_client::Url {
        let money = &self.batches.money;
        let (verifier, headers) = identity_for("money-service", "banking-service").await;
        let routes = guard(
            money_service::payout_batch_routes(
                money.postgres.database().await,
                money.ledger.clone(),
                business_zone(),
                true,
            ),
            Guard::proven("money-service", &Metrics::default(), verifier),
        );
        let token = headers[TOKEN_HEADER].clone();
        let between = from_fn(move |mut request: Request, next: Next| {
            asked.fetch_add(1, Ordering::SeqCst);
            request.headers_mut().insert(TOKEN_HEADER, token.clone());
            let reply = reply.lock().unwrap().clone();
            async move {
                let answer = next.run(request).await;
                match reply {
                    Reply::Delivered => answer,
                    Reply::Lost => StatusCode::BAD_GATEWAY.into_response(),
                    Reply::Held(gate) => {
                        meet(&gate).await;
                        meet(&gate).await;
                        answer
                    }
                }
            }
        });
        url(serve(routes.layer(between)).await)
    }

    pub(super) async fn instance(&self) -> Instance {
        self.instance_that(true, Pool::default()).await
    }

    async fn instance_that_waits_for_locks(&self) -> Instance {
        let pool = Pool {
            lock_wait: Duration::from_secs(9),
            ..Pool::default()
        };
        self.instance_that(true, pool).await
    }

    async fn instance_that(&self, sends: bool, pool: Pool) -> Instance {
        let asked = Arc::new(AtomicUsize::new(0));
        let reply = Arc::new(Mutex::new(Reply::Delivered));
        let metrics = Metrics::default();
        let database = self
            .batches
            .money
            .postgres
            .banking_database_with(pool)
            .await;
        let client = Client::new(
            database.clone(),
            metrics.clone(),
            self.ledger(asked.clone(), reply.clone()).await,
            business_zone(),
        )
        .unwrap();
        let client = if sends {
            client.with_simulated_payouts()
        } else {
            client
        };
        let service = banking_service::banking(
            database.clone(),
            "http://127.0.0.1:9".parse().unwrap(),
            PretendBank::new(database, business_zone()),
            metrics.clone(),
            Duration::from_secs(1),
        )
        .unwrap();
        let (verifier, headers) = identity_for("banking-service", "payment-service").await;
        let address = serve(guard(
            banking_service::banking_routes(Arc::new(service), Some(client)),
            Guard::proven("banking-service", &metrics, verifier),
        ))
        .await;
        Instance {
            address: format!("http://{address}"),
            headers,
            asked,
            reply,
        }
    }

    pub(super) async fn console_of_banking(&self) -> String {
        let database = self.batches.money.postgres.banking_database().await;
        let client = Client::new(
            database.clone(),
            Metrics::default(),
            self.ledger(
                Arc::new(AtomicUsize::new(0)),
                Arc::new(Mutex::new(Reply::Delivered)),
            )
            .await,
            business_zone(),
        )
        .unwrap();
        let service = banking_service::banking(
            database.clone(),
            "http://127.0.0.1:9".parse().unwrap(),
            PretendBank::new(database, business_zone()),
            Metrics::default(),
            Duration::from_secs(1),
        )
        .unwrap();
        let address = serve(banking_service::banking_routes(
            Arc::new(service),
            Some(client),
        ))
        .await;
        format!("http://{address}")
    }

    pub(super) async fn register(&self, merchant: &str, number: &str) -> i64 {
        let seen_change = sqlx::query_scalar(
            "SELECT change_id FROM bank_account_change WHERE membership_id = $1 ORDER BY change_id DESC LIMIT 1",
        )
        .bind(merchant)
        .fetch_optional(self.bank.pool())
        .await
        .unwrap();
        let registered = PgBanking::new(
            self.bank.clone(),
            Metrics::default().gauge("refused_but_moved", "Refused transfers that moved"),
        )
        .add(
            &Registration {
                membership_id: Some(merchant.to_owned()),
                bank_name: Some("KB bank".to_owned()),
                bank_account_number: Some(number.to_owned()),
                seen_change,
            },
            &ChangedBy::Member,
        )
        .await
        .unwrap();
        assert!(
            matches!(registered, Registered::Current(_)),
            "{registered:?}"
        );
        self.designate(merchant, number).await
    }

    async fn designate(&self, merchant: &str, number: &str) -> i64 {
        let merchant: i64 = merchant.parse().unwrap();
        let mut tx = self.bank.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 292))")
            .bind(merchant.to_string())
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO merchant_bank_account (merchant_id, bank_code, account_number)
             VALUES ($1, '004', $2) ON CONFLICT DO NOTHING",
        )
        .bind(merchant)
        .bind(number)
        .execute(&mut *tx)
        .await
        .unwrap();
        let account = sqlx::query_scalar(
            "INSERT INTO payout_designation (merchant_id, revision, account_id, holder_business_number,
                 source, actor, designated_at, eligible_at)
             SELECT $1, (SELECT count(*) + 1 FROM payout_designation WHERE merchant_id = $1), account_id,
                    '0000000017', 'MERCHANT', $1::text, at, at + interval '1 microsecond'
             FROM merchant_bank_account, clock_timestamp() AS at
             WHERE merchant_id = $1 AND account_number = $2 RETURNING account_id",
        )
        .bind(merchant)
        .bind(number)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        account
    }

    pub(super) async fn made(&self, number: &str, prices: &[i64]) -> Value {
        let merchant = new_member();
        let account = self.register(&merchant, number).await;
        for price in prices {
            self.batches.recorded(&merchant, *price).await;
        }
        self.batches.made_to(&merchant, account).await
    }

    pub(super) async fn asked_now(&self, batch: &Value) -> Value {
        let (incarnation, revision) = self.batches.control().await;
        json!({
            "batchId": batch["batchId"], "merchantId": batch["merchantId"],
            "payoutDay": batch["payoutDay"], "amount": batch["amount"], "currency": "KRW",
            "controlIncarnation": incarnation.to_string(), "controlRevision": revision,
        })
    }

    pub(super) async fn booked(&self) -> Vec<(String, String, i64)> {
        sqlx::query_as(
            "SELECT request_id, to_account, amount FROM pretend_bank_received_transfer
             ORDER BY transaction_number",
        )
        .fetch_all(self.bank.pool())
        .await
        .unwrap()
    }

    async fn attempts(&self) -> Vec<(String, i64, i64, i64)> {
        sqlx::query_as(
            "SELECT attempt_key, account_id, amount, control_revision FROM payout_batch_attempt
             ORDER BY attempt_key",
        )
        .fetch_all(self.bank.pool())
        .await
        .unwrap()
    }

    async fn reservations(&self) -> Vec<(String, i64, i64, i64)> {
        sqlx::query_as(
            "SELECT attempt_key, account_id, amount, control_revision FROM payout_batch_reservation
             ORDER BY attempt_key",
        )
        .fetch_all(self.batches.money.database.pool())
        .await
        .unwrap()
    }

    async fn answers(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT answer FROM payout_batch_bank_evidence ORDER BY evidence_id")
            .fetch_all(self.bank.pool())
            .await
            .unwrap()
    }

    async fn left_once(&self, batch: &Value, number: &str) {
        assert_eq!(self.booked().await, [booking(batch, number)]);
        assert_eq!(self.attempts().await.len(), 1);
        assert_eq!(self.attempts().await, self.reservations().await);
        assert_eq!(self.charged().await, (amount(batch), amount(batch)));
    }

    pub(super) async fn charged(&self) -> (i64, i64) {
        let (_, round, unresolved) = self.batches.usage().await;
        (round, unresolved)
    }
}

pub(super) fn amount(batch: &Value) -> i64 {
    batch["amount"].as_i64().unwrap()
}

pub(super) fn booking(batch: &Value, number: &str) -> (String, String, i64) {
    let id = batch["batchId"].as_str().unwrap();
    (
        format!("payout-batch-{id}"),
        number.to_owned(),
        amount(batch),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_many_payouts_leaves_once_under_the_revision_of_its_reservation() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[9_000_000, 8_000_000, PRICE]).await;
    assert!(amount(&batch) > banking_service::AMOUNT_MAX);
    let banking = joined.instance().await;
    let body = joined.asked_now(&batch).await;

    for _ in 0..3 {
        assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);
    }

    assert_eq!(banking.asked(), 1);
    assert_eq!(joined.answers().await, ["LANDED"]);
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_grant_is_charged_once_and_the_next_request_sends_the_batch_once() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let (first, next) = (joined.instance().await, joined.instance().await);
    let body = joined.asked_now(&batch).await;
    first.reply(Reply::Lost);

    assert_eq!(first.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(joined.booked().await, []);
    assert_eq!(joined.charged().await, (PRICE, PRICE));

    for _ in 0..3 {
        assert_eq!(next.prepare(&body).await, StatusCode::ACCEPTED);
    }
    assert_eq!((first.asked(), next.asked()), (1, 1));
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_ended_after_the_ledger_granted_leaves_the_batch_to_another() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let (ends, next) = (joined.instance().await, joined.instance().await);
    let body = joined.asked_now(&batch).await;
    let gate = Arc::new(Barrier::new(2));
    ends.reply(Reply::Held(gate.clone()));
    let request = tokio::spawn({
        let (ends, body) = (ends.clone(), body.clone());
        async move { ends.prepare(&body).await }
    });
    meet(&gate).await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(joined.booked().await, []);
    assert_eq!(joined.charged().await, (PRICE, PRICE));

    for _ in 0..2 {
        assert_eq!(next.prepare(&body).await, StatusCode::ACCEPTED);
    }
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_the_ledger_could_not_keep_leaves_the_attempt_alone_and_no_charge() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let banking = joined.instance().await;
    let body = joined.asked_now(&batch).await;
    let ledger = &joined.batches.money;
    ledger
        .execute("ALTER TABLE payout_batch_reservation ADD CONSTRAINT fails CHECK (false)")
        .await;

    assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(joined.attempts().await.len(), 1);
    assert_eq!(joined.reservations().await, []);
    assert_eq!(joined.charged().await, (0, 0));
    assert_eq!(joined.booked().await, []);
    ledger
        .execute("ALTER TABLE payout_batch_reservation DROP CONSTRAINT fails")
        .await;
    for _ in 0..2 {
        assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);
    }
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_refused_under_a_stop_leaves_once_with_the_revision_read_after_the_lift() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let banking = joined.instance().await;
    let before = joined.asked_now(&batch).await;
    joined.batches.stop().await;
    let stopped = joined.asked_now(&batch).await;
    for body in [&before, &stopped, &stopped] {
        assert_eq!(banking.prepare(body).await, StatusCode::CONFLICT);
    }
    joined.batches.lift().await;
    let lifted = joined.asked_now(&batch).await;
    assert_ne!(lifted["controlRevision"], stopped["controlRevision"]);
    assert_eq!(banking.prepare(&stopped).await, StatusCode::CONFLICT);
    assert_eq!(joined.booked().await, []);
    assert_eq!(joined.charged().await, (0, 0));

    for _ in 0..2 {
        assert_eq!(banking.prepare(&lifted).await, StatusCode::ACCEPTED);
    }

    assert_eq!(banking.asked(), 5);
    assert_eq!(
        joined.attempts().await[0].3,
        lifted["controlRevision"].as_i64().unwrap()
    );
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_granted_before_a_stop_leaves_after_the_lift_under_its_first_revision() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let banking = joined.instance().await;
    let before = joined.asked_now(&batch).await;
    banking.reply(Reply::Lost);
    assert_eq!(banking.prepare(&before).await, StatusCode::ACCEPTED);
    banking.reply(Reply::Delivered);
    joined.batches.stop().await;
    let stopped = joined.asked_now(&batch).await;
    assert_eq!(banking.prepare(&stopped).await, StatusCode::CONFLICT);
    assert_eq!(joined.booked().await, []);
    joined.batches.lift().await;
    let lifted = joined.asked_now(&batch).await;

    for _ in 0..2 {
        assert_eq!(banking.prepare(&lifted).await, StatusCode::ACCEPTED);
    }

    assert_eq!(
        joined.attempts().await[0].3,
        before["controlRevision"].as_i64().unwrap()
    );
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_sent_before_a_stop_is_asked_about_during_it_and_never_sent_again() {
    let joined = Joined::with_room().await;
    let batch = joined.made("100-1-processing", &[PRICE]).await;
    let (first, other) = (joined.instance().await, joined.instance().await);
    let body = joined.asked_now(&batch).await;
    assert_eq!(first.prepare(&body).await, StatusCode::ACCEPTED);
    assert_eq!(joined.answers().await, ["NO_ANSWER"]);
    joined.batches.stop().await;
    let stopped = joined.asked_now(&batch).await;

    assert_eq!(other.prepare(&stopped).await, StatusCode::ACCEPTED);
    assert_eq!(joined.answers().await, ["NO_ANSWER", "STILL_PROCESSING"]);
    sqlx::query("UPDATE pretend_bank_received_transfer SET money_moved = true")
        .execute(joined.bank.pool())
        .await
        .unwrap();
    assert_eq!(first.inquire(&body).await, StatusCode::ACCEPTED);

    assert_eq!(
        joined.answers().await,
        ["NO_ANSWER", "STILL_PROCESSING", "LANDED"]
    );
    assert_eq!((first.asked(), other.asked()), (1, 0));
    joined.left_once(&batch, "100-1-processing").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn many_requests_to_two_bankings_and_two_ledgers_reserve_charge_and_book_once() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let instances = [
        joined.instance_that_waits_for_locks().await,
        joined.instance_that_waits_for_locks().await,
    ];
    let body = joined.asked_now(&batch).await;
    let turn = AtomicUsize::new(0);

    let statuses = concurrently(24, || {
        let banking = instances[turn.fetch_add(1, Ordering::SeqCst) % 2].clone();
        let body = body.clone();
        async move { banking.prepare(&body).await }
    })
    .await;

    assert_eq!(statuses, [StatusCode::ACCEPTED; 24]);
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_bankings_that_hold_a_grant_of_two_ledgers_book_the_batch_once() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let (one, two) = (joined.instance().await, joined.instance().await);
    let gate = Arc::new(Barrier::new(3));
    for banking in [&one, &two] {
        banking.reply(Reply::Held(gate.clone()));
    }
    let body = joined.asked_now(&batch).await;
    let both_granted = async {
        meet(&gate).await;
        assert_eq!(joined.booked().await, []);
        assert_eq!(joined.charged().await, (PRICE, PRICE));
        meet(&gate).await;
    };

    let (first, second, ()) = tokio::join!(one.prepare(&body), two.prepare(&body), both_granted);

    assert_eq!(
        (first, second),
        (StatusCode::ACCEPTED, StatusCode::ACCEPTED)
    );
    assert_eq!((one.asked(), two.asked()), (1, 1));
    joined.left_once(&batch, "1001").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn batches_over_the_limit_of_a_round_wait_and_each_leaves_once_when_a_round_has_room() {
    let joined = Joined::start().await;
    joined.batches.limits(PRICE, 3 * PRICE, PRICE).await;
    let (one, two) = (joined.instance().await, joined.instance().await);
    let mut waiting = Vec::new();
    for number in ["1001", "1002", "1003"] {
        waiting.push((joined.made(number, &[PRICE]).await, number));
    }
    let mut left = Vec::new();
    for round in 1..=2_i64 {
        let mut refused = Vec::new();
        for (nth, (batch, number)) in waiting.into_iter().enumerate() {
            let body = joined.asked_now(&batch).await;
            let (first, again) = tokio::join!(one.prepare(&body), two.prepare(&body));
            let expected = if nth == 0 {
                StatusCode::ACCEPTED
            } else {
                StatusCode::CONFLICT
            };
            assert_eq!((first, again), (expected, expected), "round {round}");
            if nth == 0 {
                left.push(booking(&batch, number));
            } else {
                refused.push((batch, number));
            }
        }
        waiting = refused;
        assert_eq!(joined.booked().await, left);
        assert_eq!(joined.batches.usage().await, (round, PRICE, round * PRICE));
        if round < 2 {
            let run = scheduler(&joined.batches).run_slot().await.unwrap();
            assert!(matches!(run, SlotRun::Published(_)), "{run:?}");
        }
    }
    let reserved = joined.reservations().await;
    assert_eq!(reserved.len(), left.len());
    assert_eq!(joined.attempts().await[..left.len()], reserved);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_granted_batch_leaves_during_a_stop_and_gives_its_charge_back_when_the_account_changed() {
    for changed in [false, true] {
        let joined = Joined::with_room().await;
        let batch = joined.made("1001", &[PRICE]).await;
        let merchant = batch["merchantId"].as_str().unwrap();
        let (holds, next) = (joined.instance().await, joined.instance().await);
        let gate = Arc::new(Barrier::new(2));
        holds.reply(Reply::Held(gate.clone()));
        let body = joined.asked_now(&batch).await;
        let meanwhile = async {
            meet(&gate).await;
            if changed {
                joined.register(merchant, "1002").await;
            }
            joined.batches.stop().await;
            let stopped = joined.asked_now(&batch).await;
            let expected = if changed {
                StatusCode::ACCEPTED
            } else {
                StatusCode::CONFLICT
            };
            assert_eq!(next.prepare(&stopped).await, expected);
            assert_eq!(joined.booked().await, []);
            meet(&gate).await;
        };

        let (status, ()) = tokio::join!(holds.prepare(&body), meanwhile);

        assert_eq!(status, StatusCode::ACCEPTED);
        if !changed {
            joined.left_once(&batch, "1001").await;
            continue;
        }
        assert_eq!(joined.booked().await, []);
        assert_eq!(joined.charged().await, (PRICE, PRICE));
        let (told, _) = delivery(&joined).await;
        assert!(told.deliver_once().await.unwrap());
        assert!(!told.deliver_once().await.unwrap());
        assert_eq!(joined.charged().await, (PRICE, 0));
        let closed: Option<String> =
            sqlx::query_scalar("SELECT closed_as FROM payout_batch WHERE batch_id = $1::uuid")
                .bind(batch["batchId"].as_str().unwrap())
                .fetch_one(joined.batches.money.database.pool())
                .await
                .unwrap();
        assert_eq!(closed.as_deref(), Some("NOT_SENT"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_waited_for_a_limit_is_not_charged_or_sent_after_its_account_changed() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let merchant = batch["merchantId"].as_str().unwrap();
    joined.batches.limits(0, 0, MANY).await;
    let banking = joined.instance().await;
    let body = joined.asked_now(&batch).await;
    assert_eq!(banking.prepare(&body).await, StatusCode::CONFLICT);
    joined.register(merchant, "1002").await;
    joined.batches.limits(MANY, MANY, MANY).await;

    assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);

    assert_eq!(banking.asked(), 1);
    assert_eq!(joined.booked().await, []);
    assert_eq!(joined.charged().await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ledger_grants_nothing_for_another_day_than_the_one_of_its_batch() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let mut body = joined.batches.dispatch_body(&batch).await;
    for (day, status) in [
        (json!("2027-01-15"), StatusCode::CONFLICT),
        (json!("2027-1-14"), StatusCode::BAD_REQUEST),
        (Value::Null, StatusCode::BAD_REQUEST),
    ] {
        body["payoutDay"] = day;
        let (answer, _) = joined.batches.dispatched(&body).await;
        assert_eq!(answer, status, "{body}");
    }
    assert_eq!(joined.charged().await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_to_an_instance_that_does_not_send_stays_open_until_one_that_does_asks() {
    let joined = Joined::with_room().await;
    let batch = joined.made("1001", &[PRICE]).await;
    let (quiet, sends) = (
        joined.instance_that(false, Pool::default()).await,
        joined.instance().await,
    );
    let body = joined.asked_now(&batch).await;
    for _ in 0..2 {
        assert_eq!(quiet.prepare(&body).await, StatusCode::ACCEPTED);
    }
    assert_eq!(quiet.asked(), 2);
    assert_eq!(joined.booked().await, []);
    assert_eq!(joined.charged().await, (PRICE, PRICE));

    assert_eq!(sends.prepare(&body).await, StatusCode::ACCEPTED);

    joined.left_once(&batch, "1001").await;
}
