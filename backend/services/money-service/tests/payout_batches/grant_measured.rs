use std::{
    collections::HashMap,
    ops::{Deref, Range},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::Request,
    middleware::{Next, from_fn},
};
use banking_service::adapter::payout_delivery::Delivery;
use jaypay_common::{
    database::{Database, Pool},
    flow::FlowEvents,
    http_client::Url,
    jobs,
    metrics::Metrics,
    service_identity::{Guard, guard},
};
use money_service::{
    adapter::payout_batch::posting::BatchPosting,
    adapter::reconciliation::RECONCILIATION_POOL,
    application::{Ended, ReconciliationTiming},
    domain::{ControlResult, RunOutcome},
};
use time::OffsetDateTime;
use tokio::{
    sync::Semaphore,
    task::{JoinHandle, JoinSet},
    time::{MissedTickBehavior, interval, sleep, timeout},
};
use uuid::Uuid;

use super::{
    Batches, Caller, PRICE, StatusCode, Value,
    banking_sends::{Instance, Joined, Reply, ledger_asked_by_banking},
    json, new_member,
    posting::pace,
};
use crate::support::{
    Money, Postgres, asked, business_zone,
    ended_process::{
        Boundary, COMMITS_WITHIN, DATABASE_OF_THE_PROCESS, Paused, Process, once_or_never,
        replying_as_the_process, serves_until_it_is_killed,
    },
    generated,
    identity::identity_for,
    ledger_on, serve, url,
};

const INSTANCES: usize = 2;
const ROOM: i64 = 1_000_000 * PRICE;
const SLOW: Duration = Duration::from_secs(2);
const STOP_LIMIT: Duration = Duration::from_secs(5);
const ASKED_AGAIN_EVERY: Duration = Duration::from_millis(50);
const SETTLES_WITHIN: Duration = Duration::from_secs(120);
const BY_SQL_ABOVE: i64 = 20;
const COMMIT_TIMES: &[&str] = &["-c", "track_commit_timestamp=on"];
const GRANTS: &str = "/dispatch-grants";

#[derive(Clone, Copy)]
struct Heard {
    took: Duration,
    status: StatusCode,
}

#[derive(Clone, Default)]
struct Hearing(Arc<Mutex<Vec<Heard>>>);

impl Hearing {
    fn taken(&self) -> Vec<Heard> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn timed(routes: Router, hearing: Hearing) -> Router {
    routes.layer(from_fn(move |request: Request, next: Next| {
        let hearing = hearing.clone();
        async move {
            let grant = request.uri().path().ends_with(GRANTS);
            let asked = Instant::now();
            let answer = next.run(request).await;
            if grant {
                hearing.0.lock().unwrap().push(Heard {
                    took: asked.elapsed(),
                    status: answer.status(),
                });
            }
            answer
        }
    }))
}

async fn ledger_of_its_own(money: &Money, hearing: Hearing) -> Url {
    let database = money.postgres.database().await;
    let (flow, _) = FlowEvents::waiting_on(&Metrics::default());
    let ledger = Arc::new(
        money_service::money(database.clone(), &money.settings, flow, Metrics::default()).unwrap(),
    );
    let routes = ledger_asked_by_banking(
        database,
        ledger,
        Arc::default(),
        Arc::new(Mutex::new(Reply::Delivered)),
    )
    .await;
    url(serve(timed(routes, hearing)).await)
}

async fn at_once(count: usize, work: impl AsyncFn(usize)) {
    let next = AtomicUsize::new(0);
    let one = async || {
        loop {
            let nth = next.fetch_add(1, Ordering::SeqCst);
            if nth >= count {
                break;
            }
            work(nth).await;
        }
    };
    tokio::join!(one(), one(), one(), one(), one(), one(), one(), one());
}

struct Seed {
    batches: usize,
    payments: i64,
    unanswered_every: usize,
    postgres: &'static [&'static str],
}

impl Seed {
    fn of(batches: usize) -> Self {
        Self {
            batches,
            payments: asked("PAYOUT_BATCH_PAYMENTS", 2),
            unanswered_every: 0,
            postgres: &[],
        }
    }
}

struct Job {
    batch: Value,
    unanswered: bool,
}

struct Fleet {
    joined: Joined,
    ledgers: Vec<Url>,
    hearing: Hearing,
    hands: Arc<Hands>,
}

struct Hands {
    bankings: Vec<Instance>,
    jobs: Vec<Job>,
    owner: Database,
}

impl Deref for Fleet {
    type Target = Hands;

    fn deref(&self) -> &Hands {
        &self.hands
    }
}

type Seen = (Uuid, i64);

#[derive(Clone, Copy)]
enum Control {
    ReadOnce(Seen),
    ReadForEach,
}

#[derive(Clone, Copy)]
struct Sample {
    job: usize,
    asked: Instant,
    took: Duration,
    status: StatusCode,
    asked_again: usize,
    settled_in: Duration,
}

#[derive(Debug, PartialEq, Eq)]
struct Books {
    reserved: i64,
    reserved_amount: i64,
    open_amount: i64,
    of_the_round: i64,
    used_of_the_round: i64,
    unresolved: i64,
    booked: i64,
    booked_amount: i64,
}

impl Books {
    fn left_once(&self, batches: usize) -> Result<(), String> {
        let batches = i64::try_from(batches).unwrap();
        self.charged_as_reserved()?;
        if (self.reserved, self.booked, self.booked_amount)
            == (batches, batches, self.reserved_amount)
        {
            Ok(())
        } else {
            Err(format!("{batches} batches left as {self:?}"))
        }
    }

    fn charged_as_reserved(&self) -> Result<(), String> {
        if self.used_of_the_round == self.of_the_round && self.unresolved == self.open_amount {
            Ok(())
        } else {
            Err(format!("{self:?}"))
        }
    }
}

impl Fleet {
    async fn start(seed: Seed) -> Self {
        let postgres = Postgres::start_used_before_the_handover_with(seed.postgres).await;
        let joined = Joined::start_on(Batches::start_on(postgres).await).await;
        joined.batches.limits(ROOM, ROOM, ROOM).await;
        let hearing = Hearing::default();
        let mut ledgers = Vec::new();
        let mut bankings = Vec::new();
        for _ in 0..INSTANCES {
            let ledger = ledger_of_its_own(&joined.batches.money, hearing.clone()).await;
            bankings.push(
                joined
                    .instance_asking(
                        ledger.clone(),
                        Arc::default(),
                        Arc::new(Mutex::new(Reply::Delivered)),
                        Pool::default(),
                    )
                    .await,
            );
            ledgers.push(ledger);
        }
        let prepared = Instant::now();
        let jobs = made(&joined, &seed).await;
        println!(
            "measured preparation: batches={} payments_each={} in {:.1}s",
            seed.batches,
            seed.payments,
            prepared.elapsed().as_secs_f64()
        );
        hearing.taken();
        let owner = joined.batches.money.owner.clone();
        Self {
            joined,
            ledgers,
            hearing,
            hands: Arc::new(Hands {
                bankings,
                jobs,
                owner,
            }),
        }
    }

    fn batches(&self) -> &Batches {
        &self.joined.batches
    }

    fn money(&self) -> &Money {
        &self.joined.batches.money
    }
}

impl Hands {
    async fn seen(&self) -> Seen {
        sqlx::query_as("SELECT incarnation, revision FROM payout_control")
            .fetch_one(self.owner.pool())
            .await
            .unwrap()
    }

    fn body(&self, job: usize, seen: Seen) -> Value {
        let batch = &self.jobs[job].batch;
        json!({
            "batchId": batch["batchId"], "merchantId": batch["merchantId"],
            "payoutDay": batch["payoutDay"], "amount": batch["amount"], "currency": "KRW",
            "controlIncarnation": seen.0.to_string(), "controlRevision": seen.1,
        })
    }

    fn amount(&self, job: usize) -> i64 {
        self.jobs[job].batch["amount"].as_i64().unwrap()
    }

    fn key(&self, job: usize) -> String {
        format!(
            "payout-batch-{}",
            self.jobs[job].batch["batchId"].as_str().unwrap()
        )
    }

    async fn ask(&self, job: usize, seen: Seen) -> Sample {
        let body = self.body(job, seen);
        let asked = Instant::now();
        let status = self.bankings[job % INSTANCES].prepare(&body).await;
        let took = asked.elapsed();
        Sample {
            job,
            asked,
            took,
            status,
            asked_again: 0,
            settled_in: took,
        }
    }

    async fn asked_until_it_leaves(&self, mut sample: Sample) -> Sample {
        while sample.status == StatusCode::CONFLICT && sample.asked.elapsed() < SETTLES_WITHIN {
            sleep(ASKED_AGAIN_EVERY).await;
            let again = self.ask(sample.job, self.seen().await).await;
            sample.status = again.status;
            sample.asked_again += 1;
            sample.settled_in = sample.asked.elapsed();
        }
        sample
    }
}

impl Fleet {
    async fn books(&self) -> Books {
        let (reserved, reserved_amount, open_amount, of_the_round, used_of_the_round, unresolved) =
            sqlx::query_as(
                "SELECT (SELECT count(*) FROM payout_batch_reservation), \
                   (SELECT coalesce(sum(amount), 0)::bigint FROM payout_batch_reservation), \
                   (SELECT coalesce(sum(r.amount), 0)::bigint FROM payout_batch_reservation r \
                      JOIN payout_batch b USING (batch_id) WHERE b.closed_at IS NULL), \
                   (SELECT coalesce(sum(r.amount), 0)::bigint FROM payout_batch_reservation r \
                      JOIN payout_usage u USING (round_id)) \
                     + (SELECT coalesce(max(run.payout_round_carried), 0)::bigint \
                        FROM ledger_reconciliation_run run \
                        JOIN payout_usage u ON u.round_id = run.payout_round_id), \
                   (SELECT round_amount FROM payout_usage), \
                   (SELECT unresolved_amount FROM payout_usage)",
            )
            .fetch_one(self.money().owner.pool())
            .await
            .unwrap();
        let (booked, booked_amount) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(amount), 0)::bigint FROM pretend_bank_received_transfer",
        )
        .fetch_one(self.joined.bank.pool())
        .await
        .unwrap();
        Books {
            reserved,
            reserved_amount,
            open_amount,
            of_the_round,
            used_of_the_round,
            unresolved,
            booked,
            booked_amount,
        }
    }

    async fn every_batch_left_once(&self, batches: usize) -> Books {
        let books = self.books().await;
        assert_eq!(books.left_once(batches), Ok(()));
        books
    }
}

impl Hands {
    async fn unresolved(&self) -> (i64, i64, Option<f64>) {
        sqlx::query_as(
            "SELECT (SELECT unresolved_amount FROM payout_usage), count(*), \
               extract(epoch FROM clock_timestamp() - min(r.recorded_at))::float8 \
             FROM payout_batch_reservation r JOIN payout_batch b USING (batch_id) \
             WHERE b.closed_at IS NULL",
        )
        .fetch_one(self.owner.pool())
        .await
        .unwrap()
    }

    async fn settles_at(&self, unresolved: i64) -> Duration {
        let began = Instant::now();
        loop {
            let (amount, ..) = self.unresolved().await;
            if amount == unresolved {
                return began.elapsed();
            }
            assert!(
                began.elapsed() < SETTLES_WITHIN,
                "{amount} stayed unresolved and {unresolved} was awaited"
            );
            sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Fleet {
    async fn tells_the_ledger_as_banking_does(&self) -> Vec<JoinHandle<()>> {
        let mut running = Vec::new();
        for ledger in &self.ledgers {
            let database = self.money().postgres.banking_database().await;
            let told = Delivery::new(
                database,
                Metrics::default(),
                ledger.clone(),
                business_zone(),
            )
            .unwrap();
            running.push(tokio::spawn(async move {
                told.run().await;
            }));
        }
        let database = self.money().database.clone();
        let posting = tokio::spawn(async move {
            let posting = BatchPosting::new(database.clone(), "an-instance".into(), pace(1_000));
            while let Ok(looked) = jobs::look(database.pool(), &posting).await {
                if !looked.has_an_open_run() {
                    sleep(Duration::from_millis(200)).await;
                }
            }
        });
        running.push(posting);
        running
    }
}

struct Watched {
    task: JoinHandle<()>,
    most: Arc<Mutex<(i64, i64)>>,
    series: Arc<Mutex<Vec<String>>>,
}

fn watched(fleet: &Arc<Hands>, every: Duration) -> Watched {
    let most = Arc::new(Mutex::new((0, 0)));
    let series = Arc::new(Mutex::new(Vec::new()));
    let began = Instant::now();
    let task = tokio::spawn({
        let (fleet, most, series) = (fleet.clone(), most.clone(), series.clone());
        async move {
            loop {
                let (amount, open, oldest) = fleet.unresolved().await;
                {
                    let mut most = most.lock().unwrap();
                    *most = (most.0.max(amount), most.1.max(open));
                }
                series.lock().unwrap().push(format!(
                    "{:.1}s:{amount}/{open}/{:.1}s",
                    began.elapsed().as_secs_f64(),
                    oldest.unwrap_or(0.0)
                ));
                sleep(every).await;
            }
        }
    });
    Watched { task, most, series }
}

impl Watched {
    async fn most(self) -> ((i64, i64), String) {
        ended(vec![self.task]).await;
        let series = self.series.lock().unwrap().join(" ");
        (*self.most.lock().unwrap(), series)
    }
}

async fn ended<T>(tasks: Vec<JoinHandle<T>>) {
    for task in tasks {
        task.abort();
        assert!(task.await.is_err_and(|ended| ended.is_cancelled()));
    }
}

fn number_of(nth: usize, unanswered: bool) -> String {
    let number = 100_000 + nth;
    if unanswered {
        format!("{number}-processing")
    } else {
        number.to_string()
    }
}

async fn sealed(joined: &Joined) {
    for _ in 0..10_000 {
        if !joined.batches.look(pace(1_000)).await {
            return;
        }
    }
    panic!("the payments of the batches were not posted in ten thousand runs");
}

async fn made(joined: &Joined, seed: &Seed) -> Vec<Job> {
    let batches = &joined.batches;
    let merchants: Vec<String> = (0..seed.batches).map(|_| new_member()).collect();
    let unanswered =
        |nth: usize| seed.unanswered_every > 0 && nth.is_multiple_of(seed.unanswered_every);
    let accounts = Mutex::new(vec![0_i64; seed.batches]);
    at_once(seed.batches, async |nth| {
        let number = number_of(nth, unanswered(nth));
        let account = joined.register(&merchants[nth], &number).await;
        accounts.lock().unwrap()[nth] = account;
        if seed.payments <= BY_SQL_ABOVE {
            for _ in 0..seed.payments {
                batches.recorded(&merchants[nth], PRICE).await;
            }
        }
    })
    .await;
    if seed.payments > BY_SQL_ABOVE {
        for (nth, merchant) in merchants.iter().enumerate() {
            let first = 9_000_000_000 + i64::try_from(nth).unwrap() * 100_000;
            batches.many_recorded(merchant, first, seed.payments).await;
        }
    }
    let accounts = accounts.into_inner().unwrap();
    at_once(seed.batches, async |nth| {
        let answer = batches.make(&merchants[nth], accounts[nth]).await;
        assert_eq!(answer["decision"], "MAKING", "{answer}");
    })
    .await;
    sealed(joined).await;
    let made = Mutex::new(vec![Value::Null; seed.batches]);
    at_once(seed.batches, async |nth| {
        let answer = batches.make(&merchants[nth], accounts[nth]).await;
        assert_eq!(answer["decision"], "BATCH_OF_THE_DAY", "{answer}");
        assert_eq!(answer["batch"]["amount"], seed.payments * PRICE, "{answer}");
        made.lock().unwrap()[nth] = answer["batch"].clone();
    })
    .await;
    made.into_inner()
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(nth, batch)| Job {
            batch,
            unanswered: unanswered(nth),
        })
        .collect()
}

async fn paced(
    fleet: &Arc<Hands>,
    jobs: Range<usize>,
    rate: u64,
    control: Control,
    asked_again: bool,
) -> Vec<Sample> {
    let mut tick = interval(Duration::from_secs_f64(1.0 / rate as f64));
    tick.set_missed_tick_behavior(MissedTickBehavior::Burst);
    let mut running = JoinSet::new();
    for job in jobs {
        tick.tick().await;
        let fleet = fleet.clone();
        running.spawn(async move {
            let seen = match control {
                Control::ReadOnce(seen) => seen,
                Control::ReadForEach => fleet.seen().await,
            };
            let sample = fleet.ask(job, seen).await;
            if asked_again {
                fleet.asked_until_it_leaves(sample).await
            } else {
                sample
            }
        });
    }
    running.join_all().await
}

async fn all_together(fleet: &Arc<Hands>, jobs: Range<usize>, in_flight: usize) -> Vec<Sample> {
    let room = Arc::new(Semaphore::new(in_flight));
    let seen = fleet.seen().await;
    let mut running = JoinSet::new();
    for job in jobs {
        let (fleet, room) = (fleet.clone(), room.clone());
        running.spawn(async move {
            let _place = room.acquire().await.unwrap();
            fleet.ask(job, seen).await
        });
    }
    running.join_all().await
}

fn at_rank(sorted: &[f64], rank: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let place = (rank * sorted.len() as f64).ceil() as usize;
    sorted[place.clamp(1, sorted.len()) - 1]
}

fn millis(times: impl Iterator<Item = Duration>) -> Vec<f64> {
    let mut sorted: Vec<f64> = times.map(|took| took.as_secs_f64() * 1000.0).collect();
    sorted.sort_by(f64::total_cmp);
    sorted
}

fn spread(sorted: &[f64]) -> String {
    format!(
        "n={} p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms",
        sorted.len(),
        at_rank(sorted, 0.50),
        at_rank(sorted, 0.95),
        at_rank(sorted, 0.99),
        sorted.last().copied().unwrap_or(f64::NAN),
    )
}

fn answered(samples: &[Sample], status: StatusCode) -> usize {
    samples
        .iter()
        .filter(|sample| sample.status == status)
        .count()
}

fn heard_as(heard: &[Heard], status: StatusCode) -> usize {
    heard.iter().filter(|grant| grant.status == status).count()
}

fn report(what: &str, lasted: Duration, samples: &[Sample], heard: &[Heard]) {
    println!(
        "measured {what}: asked={} in {:.1}s accepted={} refused={} other={} slower_than_2s={} \
         prepare[{}] grant_at_the_ledger[{}] granted_there={} refused_there={}",
        samples.len(),
        lasted.as_secs_f64(),
        answered(samples, StatusCode::ACCEPTED),
        answered(samples, StatusCode::CONFLICT),
        samples.len()
            - answered(samples, StatusCode::ACCEPTED)
            - answered(samples, StatusCode::CONFLICT),
        heard.iter().filter(|grant| grant.took > SLOW).count(),
        spread(&millis(samples.iter().map(|sample| sample.took))),
        spread(&millis(heard.iter().map(|grant| grant.took))),
        heard_as(heard, StatusCode::OK),
        heard_as(heard, StatusCode::CONFLICT),
    );
}

fn rates(name: &str, otherwise: &str) -> Vec<u64> {
    asked(name, otherwise.to_owned())
        .split(',')
        .map(|rate| rate.parse().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_batch_asked_at_a_steady_rate_and_all_together_is_charged_and_booked_once() {
    let rates = rates("PAYOUT_BATCH_RATES", "10");
    let seconds: u64 = asked("PAYOUT_BATCH_SECONDS", 2);
    let together: usize = asked("PAYOUT_BATCH_TOGETHER", 16);
    let in_flight: usize = asked("PAYOUT_BATCH_IN_FLIGHT", 8);
    let steady: u64 = rates.iter().map(|rate| rate * seconds).sum();
    let steady = usize::try_from(steady).unwrap();
    let fleet = Fleet::start(Seed::of(steady + together)).await;
    let telling = fleet.tells_the_ledger_as_banking_does().await;
    let mut next = 0;
    for rate in rates {
        let count = usize::try_from(rate * seconds).unwrap();
        let seen = Control::ReadOnce(fleet.seen().await);
        let watching = watched(&fleet.hands, Duration::from_millis(100));
        let began = Instant::now();
        let samples = paced(&fleet.hands, next..next + count, rate, seen, false).await;
        let heard = fleet.hearing.taken();
        let told_in = fleet.settles_at(0).await;
        println!(
            "measured unresolved at {rate} a second: most={:?} none_after={:.3}s",
            watching.most().await.0,
            told_in.as_secs_f64()
        );
        report(
            &format!("grants at {rate} a second"),
            began.elapsed(),
            &samples,
            &heard,
        );
        assert_eq!(answered(&samples, StatusCode::ACCEPTED), count);
        assert_eq!(heard_as(&heard, StatusCode::OK), count);
        next += count;
    }
    fleet.every_batch_left_once(steady).await;
    let watching = watched(&fleet.hands, Duration::from_millis(100));
    let began = Instant::now();
    let samples = all_together(&fleet.hands, steady..steady + together, in_flight).await;
    let heard = fleet.hearing.taken();
    let asked_in = began.elapsed();
    fleet.settles_at(0).await;
    println!(
        "measured unresolved of {together} batches asked together: most={:?} all_asked_in={:.3}s \
         none_after={:.3}s",
        watching.most().await.0,
        asked_in.as_secs_f64(),
        began.elapsed().as_secs_f64()
    );
    report(
        &format!("grants of {together} batches asked together, {in_flight} in flight"),
        began.elapsed(),
        &samples,
        &heard,
    );
    assert_eq!(answered(&samples, StatusCode::ACCEPTED), together);
    let books = fleet.every_batch_left_once(steady + together).await;
    println!("measured books: {books:?}");
    ended(telling).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grant_of_a_batch_is_timed_by_the_payments_it_holds() {
    let sizes = rates("PAYOUT_BATCH_SIZES", "1,30");
    let each: usize = asked("PAYOUT_BATCH_OF_EACH_SIZE", 2);
    for payments in sizes {
        let fleet = Fleet::start(Seed {
            payments: i64::try_from(payments).unwrap(),
            ..Seed::of(each)
        })
        .await;
        let seen = fleet.seen().await;
        let began = Instant::now();
        let mut samples = Vec::new();
        for job in 0..each {
            samples.push(fleet.ask(job, seen).await);
        }
        let heard = fleet.hearing.taken();
        report(
            &format!("grants of batches of {payments} payments"),
            began.elapsed(),
            &samples,
            &heard,
        );
        assert_eq!(answered(&samples, StatusCode::ACCEPTED), each);
        fleet.every_batch_left_once(each).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_books_see_a_batch_charged_or_booked_a_second_time() {
    let fleet = Fleet::start(Seed::of(1)).await;
    let sample = fleet.ask(0, fleet.seen().await).await;
    assert_eq!(sample.status, StatusCode::ACCEPTED);
    let books = fleet.every_batch_left_once(1).await;
    fleet
        .money()
        .execute("UPDATE payout_usage SET unresolved_amount = unresolved_amount + 1")
        .await;
    assert!(fleet.books().await.charged_as_reserved().is_err());
    fleet
        .money()
        .execute(
            "UPDATE payout_usage SET unresolved_amount = unresolved_amount - 1, \
             round_amount = round_amount + 1",
        )
        .await;
    assert!(fleet.books().await.charged_as_reserved().is_err());
    fleet
        .money()
        .execute("UPDATE payout_usage SET round_amount = round_amount - 1")
        .await;
    assert_eq!(fleet.books().await, books);
    let again = sqlx::query(
        "INSERT INTO pretend_bank_received_transfer SELECT * FROM pretend_bank_received_transfer",
    )
    .execute(fleet.joined.bank.pool())
    .await
    .unwrap_err();
    assert!(again.as_database_error().unwrap().is_unique_violation());
    sqlx::query(
        "INSERT INTO pretend_bank_received_transfer \
         SELECT (jsonb_populate_record(t, jsonb_build_object( \
           'request_id', t.request_id || '-again', \
           'transaction_number', t.transaction_number + 1))).* \
         FROM pretend_bank_received_transfer t",
    )
    .execute(fleet.joined.bank.pool())
    .await
    .unwrap();
    assert!(fleet.books().await.left_once(1).is_err());
}

struct Stop {
    block: Value,
    took: Duration,
    answered: Instant,
    committed: OffsetDateTime,
    in_the_database: Duration,
}

struct Window {
    answered: Instant,
    lifting: Instant,
    committed: OffsetDateTime,
    lifted: OffsetDateTime,
}

fn command(money: &Money, path: &str, body: &Value) -> reqwest::RequestBuilder {
    money
        .client()
        .post(format!("{}{path}", money.service))
        .header("content-type", "application/json")
        .header("x-jaypay-service", "payment-service")
        .body(body.to_string())
}

async fn stop(fleet: &Fleet) -> Stop {
    let money = fleet.money();
    let body = json!({
        "commandKey": generated(12),
        "merchantId": null,
        "staff": "kim",
        "reasonCode": "OTHER",
        "reason": "The payouts are looked at before more leave.",
        "reference": "CASE-1",
    });
    let asked = Instant::now();
    let (status, block) = money
        .send_once(command(money, "/ledger/payout-blocks", &body))
        .await;
    let took = asked.elapsed();
    let answered = Instant::now();
    assert_eq!(status, StatusCode::OK, "{block}");
    assert_eq!(block["outcome"], "OPENED", "{block}");
    let (committed, began): (OffsetDateTime, OffsetDateTime) = sqlx::query_as(
        "SELECT pg_xact_commit_timestamp(xmin), opened_at - (SELECT by FROM public.moved_clock) \
         FROM payout_block WHERE block_id = $1",
    )
    .bind(block["blockId"].as_i64().unwrap())
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    Stop {
        block,
        took,
        answered,
        committed,
        in_the_database: (committed - began).unsigned_abs(),
    }
}

async fn lift(fleet: &Fleet, stop: &Stop) -> Window {
    let money = fleet.money();
    let seen = fleet.seen().await;
    let body = json!({
        "commandKey": generated(12),
        "revision": seen.1,
        "incarnation": seen.0.to_string(),
        "staff": "lee",
        "reasonCode": "OTHER",
        "reason": "The payouts were looked at.",
    });
    let lifting = Instant::now();
    let path = format!("/ledger/payout-blocks/{}/lift", stop.block["blockId"]);
    let (status, answer) = money.send_once(command(money, &path, &body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let lifted = sqlx::query_scalar(
        "SELECT pg_xact_commit_timestamp(xmin) FROM payout_block \
         WHERE block_id = $1 AND closed_at IS NOT NULL",
    )
    .bind(stop.block["blockId"].as_i64().unwrap())
    .fetch_one(money.owner.pool())
    .await
    .unwrap();
    Window {
        answered: stop.answered,
        lifting,
        committed: stop.committed,
        lifted,
    }
}

const GRANTED_UNDER_A_STOP: &str = "\
SELECT count(*) FROM payout_batch_reservation r JOIN payout_block b \
  ON b.scope = 'GLOBAL' AND b.opened_incarnation = r.incarnation \
 AND r.control_revision >= b.opened_revision \
 AND (b.closed_revision IS NULL OR r.control_revision < b.closed_revision)";

struct Left {
    key: String,
    amount: i64,
    granted: OffsetDateTime,
    booked: Option<OffsetDateTime>,
}

impl Fleet {
    async fn granted_under_a_stop(&self) -> i64 {
        sqlx::query_scalar(GRANTED_UNDER_A_STOP)
            .fetch_one(self.money().owner.pool())
            .await
            .unwrap()
    }

    async fn left(&self) -> Vec<Left> {
        let booked: HashMap<String, OffsetDateTime> = sqlx::query_as(
            "SELECT request_id, pg_xact_commit_timestamp(xmin) FROM pretend_bank_received_transfer",
        )
        .fetch_all(self.joined.bank.pool())
        .await
        .unwrap()
        .into_iter()
        .collect();
        let granted: Vec<(String, i64, OffsetDateTime)> = sqlx::query_as(
            "SELECT attempt_key, amount, pg_xact_commit_timestamp(xmin) FROM payout_batch_reservation",
        )
        .fetch_all(self.money().owner.pool())
        .await
        .unwrap();
        granted
            .into_iter()
            .map(|(key, amount, granted)| Left {
                booked: booked.get(&key).copied(),
                key,
                amount,
                granted,
            })
            .collect()
    }
}

fn inside(window: &Window, at: OffsetDateTime) -> bool {
    window.committed < at && at < window.lifted
}

fn granted_in_a_stop(left: &[Left], windows: &[Window]) -> usize {
    left.iter()
        .filter(|left| windows.iter().any(|window| inside(window, left.granted)))
        .count()
}

struct Waited {
    alone: bool,
    millis: f64,
}

async fn waits_for_the_control(owner: Database, ended: Arc<AtomicBool>) -> Vec<Waited> {
    let mut seen: HashMap<(i32, String), Waited> = HashMap::new();
    while !ended.load(Ordering::SeqCst) {
        let waiting: Vec<(i32, String, bool, f64)> = sqlx::query_as(
            "SELECT pid, query_start::text, \
               strpos(query, 'xact_lock(hashtext') > 0 OR strpos(query, 'FOR UPDATE') > 0, \
               extract(epoch FROM pg_catalog.clock_timestamp() - query_start)::float8 * 1000 \
             FROM pg_stat_activity WHERE datname = 'money' AND wait_event_type = 'Lock' \
               AND strpos(query, 'payout_control') > 0 AND pid <> pg_backend_pid()",
        )
        .fetch_all(owner.pool())
        .await
        .unwrap();
        for (pid, started, alone, millis) in waiting {
            let waited = seen
                .entry((pid, started))
                .or_insert(Waited { alone, millis: 0.0 });
            waited.millis = waited.millis.max(millis);
        }
        sleep(Duration::from_millis(1)).await;
    }
    seen.into_values().collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_batch_is_granted_between_the_commit_of_a_stop_of_everyone_and_the_commit_of_its_lift() {
    let rate: u64 = asked("PAYOUT_BATCH_STOP_RATE", 10);
    let stops: usize = asked("PAYOUT_BATCH_STOPS", 2);
    let held = Duration::from_millis(asked("PAYOUT_BATCH_STOP_HELD_MS", 400));
    let apart = Duration::from_millis(asked("PAYOUT_BATCH_STOP_APART_MS", 600));
    let cycle = (held + apart).as_secs_f64() + 0.1;
    let steady = (rate as f64 * cycle * stops as f64).ceil() as usize + rate as usize;
    let fleet = Fleet::start(Seed {
        postgres: COMMIT_TIMES,
        ..Seed::of(steady)
    })
    .await;

    let mut quiet = Vec::new();
    for _ in 0..stops {
        let stop = stop(&fleet).await;
        lift(&fleet, &stop).await;
        quiet.push(stop);
    }

    let ended = Arc::new(AtomicBool::new(false));
    let watching = tokio::spawn(waits_for_the_control(
        fleet.money().owner.clone(),
        ended.clone(),
    ));
    let began = Instant::now();
    let load = tokio::spawn({
        let hands = fleet.hands.clone();
        async move { paced(&hands, 0..steady, rate, Control::ReadForEach, false).await }
    });
    let mut busy = Vec::new();
    let mut windows = Vec::new();
    for _ in 0..stops {
        sleep(apart).await;
        let stop = stop(&fleet).await;
        sleep(held).await;
        windows.push(lift(&fleet, &stop).await);
        busy.push(stop);
    }
    let samples = load.await.unwrap();
    ended.store(true, Ordering::SeqCst);
    let waited = watching.await.unwrap();
    let heard = fleet.hearing.taken();
    report("grants beside stops", began.elapsed(), &samples, &heard);

    let asked_inside: Vec<&Sample> = samples
        .iter()
        .filter(|sample| {
            windows.iter().any(|window| {
                sample.asked >= window.answered && sample.asked + sample.took <= window.lifting
            })
        })
        .collect();
    let accepted_inside = asked_inside
        .iter()
        .filter(|sample| sample.status == StatusCode::ACCEPTED)
        .count();
    let left = fleet.left().await;
    let granted_inside = granted_in_a_stop(&left, &windows);
    let left_inside: Vec<&Left> = left
        .iter()
        .filter(|left| {
            left.booked
                .is_some_and(|booked| windows.iter().any(|window| inside(window, booked)))
        })
        .collect();
    let granted_before: i64 = left.iter().map(|left| left.amount).sum();
    for (what, stops) in [("quiet", &quiet), ("beside grants", &busy)] {
        println!(
            "measured stops {what}: request[{}] from_begin_to_commit[{}] over_5s={}",
            spread(&millis(stops.iter().map(|stop| stop.took))),
            spread(&millis(stops.iter().map(|stop| stop.in_the_database))),
            stops.iter().filter(|stop| stop.took > STOP_LIMIT).count(),
        );
    }
    for (what, alone) in [("a stop or a lift", true), ("a grant", false)] {
        let waits: Vec<f64> = {
            let mut waits: Vec<f64> = waited
                .iter()
                .filter(|waited| waited.alone == alone)
                .map(|waited| waited.millis)
                .collect();
            waits.sort_by(f64::total_cmp);
            waits
        };
        println!(
            "measured waits for the control of {what}, seen by a look each millisecond: [{}]",
            spread(&waits)
        );
    }
    println!(
        "measured grants around stops: stops={} asked_inside_a_stop={} accepted_inside_a_stop={accepted_inside} \
         granted_between_the_commits={granted_inside} granted_under_the_revision_of_a_stop={} \
         granted_in_all={} amount_in_all={granted_before} booked_between_the_commits={} amount={}",
        windows.len(),
        asked_inside.len(),
        fleet.granted_under_a_stop().await,
        left.len(),
        left_inside.len(),
        left_inside.iter().map(|left| left.amount).sum::<i64>(),
    );
    assert!(asked_inside.len() >= windows.len());
    assert_eq!(accepted_inside, 0);
    assert_eq!(granted_inside, 0);
    assert_eq!(fleet.granted_under_a_stop().await, 0);
    for left in &left_inside {
        assert!(
            windows.iter().any(|window| left.granted < window.committed
                && left.booked.is_some_and(|booked| inside(window, booked))),
            "{} was booked in a stop it was not granted before",
            left.key
        );
    }
    let mut again = Vec::new();
    let seen = fleet.seen().await;
    for sample in &samples {
        if sample.status != StatusCode::ACCEPTED {
            again.push(fleet.ask(sample.job, seen).await);
        }
    }
    assert_eq!(answered(&again, StatusCode::ACCEPTED), again.len());
    fleet.every_batch_left_once(steady).await;
    assert_eq!(granted_in_a_stop(&fleet.left().await, &windows), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_between_the_commits_sees_a_reservation_that_the_count_by_revision_misses() {
    let fleet = Fleet::start(Seed {
        postgres: COMMIT_TIMES,
        ..Seed::of(2)
    })
    .await;
    let before = fleet.seen().await;
    let stop = stop(&fleet).await;
    let during = fleet.seen().await;
    for seen in [before, during] {
        assert_eq!(fleet.ask(0, seen).await.status, StatusCode::CONFLICT);
    }
    for (job, seen) in [(0, during), (1, before)] {
        sqlx::query(
            "INSERT INTO payout_batch_reservation \
               (batch_id, attempt_key, account_id, amount, incarnation, control_revision, round_id) \
             SELECT $1::uuid, $2, 9, $3, $4, $5, round_id FROM payout_usage",
        )
        .bind(fleet.jobs[job].batch["batchId"].as_str().unwrap())
        .bind(fleet.key(job))
        .bind(fleet.amount(job))
        .bind(seen.0)
        .bind(seen.1)
        .execute(fleet.money().owner.pool())
        .await
        .unwrap();
    }
    let window = lift(&fleet, &stop).await;
    assert_eq!(fleet.granted_under_a_stop().await, 1);
    assert_eq!(granted_in_a_stop(&fleet.left().await, &[window]), 2);
}

fn ledger_of(entries: u64, merchants: u64) -> String {
    format!(
        "SET statement_timeout = 0; \
         INSERT INTO ledger_entry (entry_key, recorded_at) \
           SELECT 'sale-' || n, now() FROM generate_series(1, {entries}) n; \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
           SELECT 'sale-' || n, side.account_type, \
             CASE WHEN side.account_type = 'BANK' THEN '' ELSE (1 + n % {merchants})::text END, \
             side.amount, 'KRW' \
           FROM generate_series(1, {entries}) n, (VALUES ('BANK', 1), ('MERCHANT_PAYABLES', -1)) \
             side (account_type, amount); \
         INSERT INTO account_balance (account_type, account_owner, currency, booked) \
           SELECT account_type, account_owner, currency, -sum(amount) FROM ledger_line \
           WHERE account_type = 'MERCHANT_PAYABLES' AND entry_key LIKE 'sale-%' \
           GROUP BY account_type, account_owner, currency; \
         ANALYZE; \
         RESET statement_timeout"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_asked_while_reconciliations_open_rounds_leaves_once() {
    let rate: u64 = asked("PAYOUT_BATCH_ROUND_RATE", 10);
    let rounds: usize = asked("PAYOUT_BATCH_ROUNDS", 2);
    let every = Duration::from_secs(asked("PAYOUT_BATCH_ROUND_EVERY_SECONDS", 1));
    let entries: u64 = asked("PAYOUT_BATCH_LEDGER_ENTRIES", 2_000);
    let steady =
        usize::try_from(rate).unwrap() * usize::try_from(every.as_secs()).unwrap() * (rounds + 1);
    let fleet = Fleet::start(Seed::of(steady)).await;
    let filled = Instant::now();
    fleet.money().execute(&ledger_of(entries, 1_000)).await;
    println!(
        "measured ledger: entries={entries} filled_in={:.1}s",
        filled.elapsed().as_secs_f64()
    );
    let money = fleet.money();
    let mut instances = Vec::new();
    for nth in 0..INSTANCES {
        instances.push(money_service::reconciliations(
            &money.postgres.database().await,
            &money.settings,
            &Metrics::default(),
            &format!("measured-{nth}"),
            RECONCILIATION_POOL,
            ReconciliationTiming {
                every,
                ..money_service::RECONCILIATION_TIMING
            },
        ));
    }
    let began = Instant::now();
    let load = tokio::spawn({
        let hands = fleet.hands.clone();
        async move { paced(&hands, 0..steady, rate, Control::ReadForEach, true).await }
    });
    let mut slots = Vec::new();
    let mut published = 0;
    let mut tick = interval(every);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.tick().await;
    while published < rounds && began.elapsed() < SETTLES_WITHIN {
        tick.tick().await;
        let asked = Instant::now();
        let (one, other) = tokio::join!(instances[0].run_slot(), instances[1].run_slot());
        let runs = [one.unwrap(), other.unwrap()];
        let clean = Some(Ended::Kept(RunOutcome::Completed, ControlResult::Pass));
        let opening = runs.iter().filter(|run| **run == clean).count();
        assert!(opening <= 1, "{runs:?}");
        if opening == 1 {
            published += 1;
            slots.push(asked.elapsed());
        }
    }
    let samples = load.await.unwrap();
    let heard = fleet.hearing.taken();
    report("grants beside rounds", began.elapsed(), &samples, &heard);
    let runs: Vec<(Option<i64>, f64, Option<i64>)> = sqlx::query_as(
        "SELECT payout_round_id, extract(epoch FROM ended_at - started_at)::float8 * 1000, \
           entries_counted \
         FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED' AND instance LIKE 'measured-%' \
           AND outcome = 'COMPLETED' ORDER BY run_id",
    )
    .fetch_all(money.owner.pool())
    .await
    .unwrap();
    let mut reads: Vec<f64> = runs.iter().map(|(_, read, _)| *read).collect();
    reads.sort_by(f64::total_cmp);
    let refused_first: Vec<&Sample> = samples
        .iter()
        .filter(|sample| sample.asked_again > 0)
        .collect();
    println!(
        "measured rounds: published={published} runs={} entries_counted={:?} reconciliation[{}] \
         slot_from_claim_to_the_round[{}] refused_at_first={} asked_again_at_most={} \
         from_the_first_request_until_it_left[{}]",
        runs.len(),
        runs.last().and_then(|(_, _, entries)| *entries),
        spread(&reads),
        spread(&millis(slots.iter().copied())),
        refused_first.len(),
        refused_first
            .iter()
            .map(|sample| sample.asked_again)
            .max()
            .unwrap_or(0),
        spread(&millis(
            refused_first.iter().map(|sample| sample.settled_in)
        )),
    );
    assert_eq!(published, rounds);
    assert_eq!(
        runs.iter().filter(|(round, ..)| round.is_some()).count(),
        rounds
    );
    assert_eq!(answered(&samples, StatusCode::ACCEPTED), steady);
    fleet.every_batch_left_once(steady).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_bank_did_not_answer_for_stays_unresolved_and_its_evidence_frees_it_once() {
    let rate: u64 = asked("PAYOUT_BATCH_RATE", 10);
    let seconds: u64 = asked("PAYOUT_BATCH_SECONDS", 2);
    let unanswered_every: usize = asked("PAYOUT_BATCH_UNANSWERED_EVERY", 5);
    let waited = Duration::from_secs(asked("PAYOUT_BATCH_UNRESOLVED_WAIT_SECONDS", 1));
    let count = usize::try_from(rate * seconds).unwrap();
    let fleet = Fleet::start(Seed {
        unanswered_every,
        ..Seed::of(count + 2)
    })
    .await;
    let spare = (count..count + 2)
        .find(|job| !fleet.jobs[*job].unanswered)
        .unwrap();
    let telling = fleet.tells_the_ledger_as_banking_does().await;
    let seen = fleet.seen().await;
    let began = Instant::now();
    let watching = watched(&fleet.hands, Duration::from_millis(500));
    let samples = paced(&fleet.hands, 0..count, rate, Control::ReadOnce(seen), false).await;
    let heard = fleet.hearing.taken();
    report(
        "grants with batches the bank did not answer for",
        began.elapsed(),
        &samples,
        &heard,
    );
    assert_eq!(answered(&samples, StatusCode::ACCEPTED), count);
    let lost: Vec<usize> = (0..count)
        .filter(|job| fleet.jobs[*job].unanswered)
        .collect();
    let lost_amount: i64 = lost.iter().map(|job| fleet.amount(*job)).sum();
    let at_the_end = fleet.unresolved().await;
    let settled_in = fleet.settles_at(lost_amount).await;
    let settled = fleet.unresolved().await;
    sleep(waited).await;
    let later = fleet.unresolved().await;
    let (most, series) = watching.most().await;
    println!(
        "measured unresolved each half second, as amount/batches/age of the oldest: {series} most={most:?}"
    );
    let told: (i64, Option<f64>, Option<f64>, Option<f64>) = sqlx::query_as(
        "SELECT count(*), \
           (percentile_cont(0.5) WITHIN GROUP (ORDER BY extract(epoch FROM b.closed_at - r.recorded_at)))::float8, \
           (percentile_cont(0.99) WITHIN GROUP (ORDER BY extract(epoch FROM b.closed_at - r.recorded_at)))::float8, \
           max(extract(epoch FROM b.closed_at - r.recorded_at))::float8 \
         FROM payout_batch_reservation r JOIN payout_batch b USING (batch_id) WHERE b.closed_at IS NOT NULL",
    )
    .fetch_one(fleet.money().owner.pool())
    .await
    .unwrap();
    println!(
        "measured unresolved: granted={count} unanswered={} amount={lost_amount} \
         at_the_last_grant={at_the_end:?} answered_all_told_after={:.3}s then={settled:?} \
         after_{}s_more={later:?} from_grant_to_the_end_at_the_ledger: n={} p50={:.3}s p99={:.3}s max={:.3}s",
        lost.len(),
        settled_in.as_secs_f64(),
        waited.as_secs(),
        told.0,
        told.1.unwrap_or(f64::NAN),
        told.2.unwrap_or(f64::NAN),
        told.3.unwrap_or(f64::NAN),
    );
    let lost_count = i64::try_from(lost.len()).unwrap();
    assert_eq!((settled.0, settled.1), (lost_amount, lost_count));
    assert_eq!((later.0, later.1), (lost_amount, lost_count));
    assert!(later.2 >= settled.2);

    fleet
        .money()
        .execute(&format!(
            "UPDATE payout_total_limit SET unresolved_amount = {lost_amount}"
        ))
        .await;
    assert_eq!(fleet.ask(spare, seen).await.status, StatusCode::CONFLICT);
    let first = lost[0];
    let moved = sqlx::query(
        "UPDATE pretend_bank_received_transfer SET money_moved = true WHERE request_id = $1",
    )
    .bind(fleet.key(first))
    .execute(fleet.joined.bank.pool())
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    let body = fleet.body(first, seen);
    let proven = Instant::now();
    assert_eq!(fleet.bankings[0].inquire(&body).await, StatusCode::ACCEPTED);
    let freed_in = fleet.settles_at(lost_amount - fleet.amount(first)).await;
    for banking in &fleet.bankings {
        assert_eq!(banking.inquire(&body).await, StatusCode::ACCEPTED);
        assert_eq!(banking.prepare(&body).await, StatusCode::ACCEPTED);
    }
    sleep(Duration::from_secs(2)).await;
    let freed = fleet.unresolved().await;
    println!(
        "measured evidence: freed={} in {:.3}s of the inquiry, {:.3}s in all, then={freed:?}",
        fleet.amount(first),
        freed_in.as_secs_f64(),
        proven.elapsed().as_secs_f64(),
    );
    assert_eq!(
        (freed.0, freed.1),
        (lost_amount - fleet.amount(first), lost_count - 1)
    );
    assert_eq!(fleet.ask(spare, seen).await.status, StatusCode::ACCEPTED);
    fleet.settles_at(lost_amount - fleet.amount(first)).await;
    let books = fleet.books().await;
    assert_eq!(books.charged_as_reserved(), Ok(()));
    assert_eq!(books.reserved, i64::try_from(count).unwrap() + 1);
    assert_eq!(books.booked, books.reserved);
    ended(telling).await;
}

const PROCESS: &str = "grant_measured::a_ledger_process_that_a_test_ends";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started and ended by the test of a ledger process that ends around a grant"]
async fn a_ledger_process_that_a_test_ends() {
    let database = Database::connect(
        &asked(DATABASE_OF_THE_PROCESS, String::new()),
        None,
        &Metrics::default(),
    )
    .await
    .unwrap();
    let routes = ledger_asked_by_banking(
        database.clone(),
        ledger_on(database).await,
        Arc::default(),
        Arc::new(Mutex::new(Reply::Delivered)),
    )
    .await;
    let grants = serve(replying_as_the_process(routes)).await;
    serves_until_it_is_killed(&[grants]).await;
}

impl Fleet {
    async fn counted(&self, job: usize, before: &Books) -> (Vec<i64>, i64) {
        let reserved: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM payout_batch_reservation WHERE attempt_key = $1",
        )
        .bind(self.key(job))
        .fetch_one(self.money().owner.pool())
        .await
        .unwrap();
        let booked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pretend_bank_received_transfer WHERE request_id = $1",
        )
        .bind(self.key(job))
        .fetch_one(self.joined.bank.pool())
        .await
        .unwrap();
        let books = self.books().await;
        assert_eq!(books.charged_as_reserved(), Ok(()));
        let amount = self.amount(job);
        assert_eq!((books.unresolved - before.unresolved) % amount, 0);
        assert_eq!(
            (books.used_of_the_round - before.used_of_the_round) % amount,
            0
        );
        (
            vec![
                reserved,
                (books.unresolved - before.unresolved) / amount,
                (books.used_of_the_round - before.used_of_the_round) / amount,
            ],
            booked,
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_process_ended_around_the_grant_of_a_batch_leaves_it_charged_once_or_not_at_all_and_booked_once()
 {
    let ends: usize = asked("PAYOUT_BATCH_PROCESS_ENDS", 3);
    let fleet = Fleet::start(Seed::of(ends)).await;
    let postgres = &fleet.money().postgres;
    for job in 0..ends {
        let boundary = Boundary::of_the(job);
        let before = fleet.books().await;
        let paused = Paused::on(
            &fleet.money().owner,
            &postgres.owner_url,
            "payout_batch_reservation",
            "INSERT",
            boundary,
        )
        .await;
        let process = Process::started(PROCESS, &postgres.url, boundary).await;
        let ledger = Url::parse(&format!("http://{}", process.serves[0])).unwrap();
        let banking = fleet
            .joined
            .instance_asking(
                ledger,
                Arc::default(),
                Arc::new(Mutex::new(Reply::Delivered)),
                Pool::default(),
            )
            .await;
        let body = fleet.body(job, fleet.seen().await);
        let reply = tokio::spawn({
            let (banking, body) = (banking.clone(), body.clone());
            async move { banking.prepare(&body).await }
        });
        let ended = Instant::now();
        match paused {
            Some(paused) => {
                let session = paused.reached().await;
                process.killed().await;
                paused.lifted_until_the_session_is_gone(session).await;
            }
            None => {
                timeout(COMMITS_WITHIN, async {
                    while fleet.counted(job, &before).await.0[0] != 1 {
                        sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("the process did not commit");
                process.killed().await;
            }
        }
        let answered = reply.await.unwrap();
        let answered_in = ended.elapsed();
        let (after, booked_after) = fleet.counted(job, &before).await;
        let mut again = Vec::new();
        for sender in [
            &fleet.bankings[job % INSTANCES],
            &banking,
            &fleet.bankings[(job + 1) % INSTANCES],
        ] {
            again.push(sender.prepare(&body).await);
        }
        let (then, booked_then) = fleet.counted(job, &before).await;
        println!(
            "measured end of a process: commit=grant boundary={boundary:?} the_caller_was_answered={answered} \
             in {:.3}s after_the_end={after:?} booked={booked_after} sent_again={again:?} \
             then={then:?} booked={booked_then}",
            answered_in.as_secs_f64()
        );
        let kept = once_or_never(&after);
        match boundary {
            Boundary::Before => assert_eq!(kept, Ok(false)),
            Boundary::Committed => assert_eq!(kept, Ok(true)),
            Boundary::InCommit => assert!(kept.is_ok(), "{kept:?}"),
        }
        assert_eq!(booked_after, 0);
        assert_eq!(again[0], StatusCode::ACCEPTED);
        assert_eq!(again[2], StatusCode::ACCEPTED);
        assert_eq!(once_or_never(&then), Ok(true));
        assert_eq!(booked_then, 1);
    }
    fleet.every_batch_left_once(ends).await;
}

async fn granted_by(caller: &Caller, fleet: &Fleet, job: usize, seen: Seen) -> (StatusCode, Value) {
    let batch = &fleet.jobs[job].batch;
    let account: i64 = sqlx::query_scalar(
        "SELECT account_id FROM payout_batch_attempt WHERE attempt_key = $1 \
         UNION ALL SELECT account_id FROM payout_designation WHERE merchant_id = $2::bigint LIMIT 1",
    )
    .bind(fleet.key(job))
    .bind(batch["merchantId"].as_str().unwrap())
    .fetch_one(fleet.joined.bank.pool())
    .await
    .unwrap();
    let body = json!({
        "batchId": batch["batchId"], "merchantId": batch["merchantId"],
        "accountId": account.to_string(), "attemptKey": fleet.key(job),
        "payoutDay": batch["payoutDay"], "amount": batch["amount"], "currency": "KRW",
        "controlIncarnation": seen.0.to_string(), "controlRevision": seen.1,
        "callId": Uuid::new_v4().to_string(),
    });
    fleet
        .money()
        .send_once(
            fleet
                .batches()
                .post(caller, "/ledger/payout-batches/dispatch-grants", &body),
        )
        .await
}

async fn reserved_in(database: &Database) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_batch_reservation), \
           (SELECT coalesce(sum(amount), 0)::bigint FROM payout_batch_reservation), \
           round_amount, unresolved_amount FROM payout_usage",
    )
    .fetch_one(database.pool())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_restored_into_a_new_database_grants_nothing_once_its_incarnation_is_replaced() {
    let restores: usize = asked("PAYOUT_BATCH_RESTORES", 1);
    let entries: u64 = asked("PAYOUT_BATCH_LEDGER_ENTRIES", 2_000);
    let fleet = Fleet::start(Seed::of(3)).await;
    fleet.money().execute(&ledger_of(entries, 1_000)).await;
    let size: i64 = sqlx::query_scalar("SELECT pg_database_size('money')")
        .fetch_one(fleet.money().owner.pool())
        .await
        .unwrap();
    println!("measured ledger: entries={entries} bytes={size}");
    let before = fleet.seen().await;
    assert_eq!(fleet.ask(0, before).await.status, StatusCode::ACCEPTED);
    let kept = reserved_in(&fleet.money().owner).await;
    assert_eq!(kept.0, 1);
    for nth in 0..restores {
        let began = Instant::now();
        let restored_to = fleet
            .money()
            .postgres
            .copied_by_a_dump_into(&format!("money_restored_{nth}"))
            .await;
        let copied_in = began.elapsed();
        let administrator = Database::connect(&restored_to, None, &Metrics::default())
            .await
            .unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "ALTER DATABASE money_restored_{nth} SET search_path = public, pg_catalog"
        )))
        .execute(administrator.pool())
        .await
        .unwrap();
        let restored = Database::connect(&restored_to, None, &Metrics::default())
            .await
            .unwrap();
        let (verifier, headers) = identity_for("money-service", "banking-service").await;
        let routes = guard(
            money_service::adapter::web::batch_routes(
                restored.clone(),
                ledger_on(restored.clone()).await,
                business_zone(),
            ),
            Guard::proven("money-service", &Metrics::default(), verifier),
        );
        let ledger = Caller {
            address: format!("http://{}", serve(routes).await),
            headers,
        };
        assert_eq!(reserved_in(&restored).await, kept);
        let served_in = began.elapsed();

        let (open_again, _) = granted_by(&ledger, &fleet, 0, before).await;
        let (made_before, _) = granted_by(&ledger, &fleet, 1, before).await;
        let with_the_old_incarnation = reserved_in(&restored).await;

        let replacing = Instant::now();
        let replaced: Seen = sqlx::query_as(
            "UPDATE payout_control SET incarnation = gen_random_uuid(), revision = revision + 1, \
               changed_at = now() RETURNING incarnation, revision",
        )
        .fetch_one(restored.pool())
        .await
        .unwrap();
        let replaced_in = replacing.elapsed();
        let mut refused = Vec::new();
        let asked_after = Instant::now();
        for job in 0..3 {
            for seen in [before, replaced] {
                refused.push(granted_by(&ledger, &fleet, job, seen).await.0);
            }
        }
        let refused_in = asked_after.elapsed() / 6;
        println!(
            "measured restore: dump_create_and_load={:.3}s served_after={:.3}s \
             before_the_incarnation_was_replaced: open_grant={open_again} batch_made_before={made_before} \
             reserved={with_the_old_incarnation:?} replaced_in={:.3}ms then_refused={} of 6 \
             each_in={:.3}ms reserved={:?}",
            copied_in.as_secs_f64(),
            served_in.as_secs_f64(),
            replaced_in.as_secs_f64() * 1000.0,
            refused
                .iter()
                .filter(|status| **status == StatusCode::CONFLICT)
                .count(),
            refused_in.as_secs_f64() * 1000.0,
            reserved_in(&restored).await,
        );
        assert_eq!(refused, [StatusCode::CONFLICT; 6]);
        assert_eq!(reserved_in(&restored).await, with_the_old_incarnation);
    }
    assert_eq!(reserved_in(&fleet.money().owner).await, kept);
}
