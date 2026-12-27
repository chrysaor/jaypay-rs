use super::{
    Control, Money, PRICE, Paid, PayoutObligation, approve_limit,
    bank_binding::{attempt, register, terms_of},
    binding, enforcing,
    grant_identity::identity_lasting,
    new_member, paid_by, payout, payout_asked_of, posted,
};
use crate::support::{
    asked, business_zone,
    ended_process::{
        Boundary, COMMITS_WITHIN, DATABASE_OF_THE_PROCESS, Paused, Process, once_or_never,
        replying_as_the_process, serves_until_it_is_killed,
    },
    generated, ledger_service_on, serve, url,
};
use axum::{
    Router,
    extract::Request,
    http::{HeaderMap, StatusCode},
    middleware::{Next, from_fn},
};
use banking_service::adapter::dispatch_grant::{Client, Decision, Fence};
use jaypay_common::{
    database::Database,
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, Verifier, guard},
};
use money_service::payout_routes;
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::Semaphore,
    task::JoinSet,
    time::{MissedTickBehavior, interval, sleep, timeout},
};

const INSTANCES: usize = 2;
const A_MEASUREMENT_LASTS: u64 = 3600;
const POSTED_AT_ONCE: usize = 8;
const SLOW: Duration = Duration::from_secs(2);
const STOP_LIMIT: Duration = Duration::from_secs(5);

fn rates(name: &str, otherwise: &str) -> Vec<u64> {
    asked(name, otherwise.to_owned())
        .split(',')
        .map(|rate| rate.parse().unwrap())
        .collect()
}

struct Job {
    payout: PayoutObligation,
    account: i64,
    key: String,
}

struct Fleet {
    money: Money,
    watch: Database,
    bank: Database,
    jobs: Vec<Job>,
    banks: Vec<Client>,
    ledgers: Vec<SocketAddr>,
    headers: HeaderMap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Granted,
    Inquire,
    Refused,
    Failed,
}

#[derive(Clone, Copy)]
struct Sample {
    job: usize,
    asked: Instant,
    took: Duration,
    answer: Answer,
}

async fn revision_of(money: &Money, payout: &PayoutObligation) -> i64 {
    sqlx::query_scalar("SELECT control_revision FROM payout_obligation WHERE entry_key = $1")
        .bind(&payout.entry_key)
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

impl Fleet {
    async fn start(merchants: usize, payouts: usize) -> Arc<Self> {
        let money = Arc::new(enforcing().await);
        let bank = money.postgres.banking_database().await;
        let mut accounts = Vec::with_capacity(merchants);
        for _ in 0..merchants {
            let merchant = new_member();
            let account = register(&bank, &merchant).await;
            accounts.push((merchant, account));
        }
        let room = Arc::new(Semaphore::new(POSTED_AT_ONCE));
        let mut posting = JoinSet::new();
        for index in 0..payouts {
            let (money, room) = (money.clone(), room.clone());
            let (merchant, account) = accounts[index % merchants].clone();
            posting.spawn(async move {
                let _place = room.acquire().await.unwrap();
                let mut payout = posted(&money, &merchant).await;
                payout.control_revision = Some(revision_of(&money, &payout).await);
                let job = Job {
                    payout,
                    account,
                    key: new_member(),
                };
                (index, job)
            });
        }
        let mut jobs: Vec<(usize, Job)> = posting.join_all().await;
        jobs.sort_by_key(|(index, _)| *index);
        let money = Arc::into_inner(money).unwrap();
        let count = i64::try_from(payouts).unwrap();
        approve_limit(&money, None, count).await;
        for (merchant, _) in &accounts {
            approve_limit(&money, Some(merchant), count).await;
        }
        let (verifier, headers) =
            identity_lasting("money-service", "banking-service", A_MEASUREMENT_LASTS).await;
        let mut banks = Vec::new();
        let mut ledgers = Vec::new();
        for _ in 0..INSTANCES {
            let routes = signed(money.postgres.database().await, verifier.clone(), &headers);
            let address = serve(routes).await;
            ledgers.push(address);
            banks.push(
                Client::new(
                    money.postgres.banking_database().await,
                    Metrics::default(),
                    url(address),
                    business_zone(),
                )
                .unwrap(),
            );
        }
        Arc::new(Self {
            watch: money.postgres.database().await,
            bank,
            money,
            jobs: jobs.into_iter().map(|(_, job)| job).collect(),
            banks,
            ledgers,
            headers,
        })
    }

    async fn control(&self) -> Control {
        sqlx::query_as("SELECT incarnation, revision FROM payout_control")
            .fetch_one(self.watch.pool())
            .await
            .unwrap()
    }

    async fn grant(&self, index: usize, seen: Control) -> Sample {
        let job = &self.jobs[index];
        let fence = Fence {
            incarnation: seen.incarnation,
            revision: seen.revision,
            obligation_revision: job.payout.control_revision.unwrap(),
        };
        let request = attempt(&job.payout, job.account, &job.key);
        let asked = Instant::now();
        let answer = match self.banks[index % INSTANCES]
            .prepare(&terms_of(&request), fence)
            .await
        {
            Ok(Decision::Granted { .. }) => Answer::Granted,
            Ok(Decision::InquireOnly) => Answer::Inquire,
            Ok(Decision::Refused) => Answer::Refused,
            Err(_) => Answer::Failed,
        };
        Sample {
            job: index,
            asked,
            took: asked.elapsed(),
            answer,
        }
    }

    fn receipt(&self, index: usize) -> Value {
        let job = &self.jobs[index];
        let request = attempt(&job.payout, job.account, &job.key);
        json!({
            "paymentId": job.payout.payment_id, "merchantId": job.payout.merchant_id,
            "accountId": job.account.to_string(), "attemptKey": job.key,
            "amount": request.amount, "currency": "KRW",
            "transactionNumber": (index + 1).to_string(), "outcome": "LANDED"
        })
    }

    async fn landed(&self, index: usize) -> StatusCode {
        self.money
            .client()
            .post(format!(
                "http://{}/ledger/payouts/movements",
                self.ledgers[index % INSTANCES]
            ))
            .headers(self.headers.clone())
            .json(&self.receipt(index))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn counted(&self, sql: &str, named: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(named)
            .fetch_one(self.watch.pool())
            .await
            .unwrap()
    }

    async fn reserved(&self) -> (i64, i64) {
        sqlx::query_as("SELECT count(*), count(DISTINCT attempt_key) FROM payout_reservation")
            .fetch_one(self.watch.pool())
            .await
            .unwrap()
    }

    async fn granted_under_a_stop(&self) -> i64 {
        sqlx::query_scalar(GRANTED_UNDER_A_STOP)
            .fetch_one(self.watch.pool())
            .await
            .unwrap()
    }

    async fn unresolved(&self) -> (i64, i64, Option<f64>) {
        sqlx::query_as(
            "SELECT count(*), coalesce(sum(r.sent), 0)::bigint, \
             extract(epoch FROM clock_timestamp() - min(r.recorded_at))::float8 \
             FROM payout_reservation r \
             WHERE NOT EXISTS (SELECT 1 FROM payout_movement m WHERE m.payment_id = r.payment_id) \
               AND NOT EXISTS (SELECT 1 FROM payout_cancellation c WHERE c.payment_id = r.payment_id)",
        )
        .fetch_one(self.watch.pool())
        .await
        .unwrap()
    }
}

fn signed(database: Database, verifier: Verifier, headers: &HeaderMap) -> Router {
    let direct = Guard::proven("money-service", &Metrics::default(), verifier);
    let credential = headers[TOKEN_HEADER].clone();
    guard(payout_routes(database, true), direct).layer(from_fn(
        move |mut request: Request, next: Next| {
            let credential = credential.clone();
            async move {
                request.headers_mut().insert(TOKEN_HEADER, credential);
                next.run(request).await
            }
        },
    ))
}

const GRANTED_UNDER_A_STOP: &str = "\
SELECT count(*) FROM payout_reservation r JOIN payout_block b \
  ON b.opened_incarnation = r.incarnation AND r.control_revision >= b.opened_revision \
 AND (b.closed_revision IS NULL OR r.control_revision < b.closed_revision) \
 AND (b.scope = 'GLOBAL' OR b.merchant_id = r.merchant_id::text)";

async fn paced(
    fleet: &Arc<Fleet>,
    jobs: Range<usize>,
    rate: u64,
    fresh_control: bool,
    lost_every: usize,
) -> Vec<Sample> {
    let mut tick = interval(Duration::from_secs_f64(1.0 / rate as f64));
    tick.set_missed_tick_behavior(MissedTickBehavior::Burst);
    let seen = fleet.control().await;
    let mut running = JoinSet::new();
    for index in jobs {
        tick.tick().await;
        let fleet = fleet.clone();
        running.spawn(async move {
            let seen = if fresh_control {
                fleet.control().await
            } else {
                seen
            };
            let sample = fleet.grant(index, seen).await;
            let answered = lost_every == 0 || index % lost_every != 0;
            if sample.answer == Answer::Granted && answered {
                assert_eq!(fleet.landed(index).await, StatusCode::OK);
            }
            sample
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

fn how_many(samples: &[Sample], answer: Answer) -> usize {
    samples
        .iter()
        .filter(|sample| sample.answer == answer)
        .count()
}

fn report(what: &str, rate: u64, lasted: Duration, samples: &[Sample]) {
    let times = millis(samples.iter().map(|sample| sample.took));
    println!(
        "measured {what}: rate={rate}/s asked={} in {:.1}s granted={} inquire={} refused={} failed={} \
         p50={:.3}ms p95={:.3}ms p99={:.3}ms max={:.3}ms slower_than_2s={}",
        samples.len(),
        lasted.as_secs_f64(),
        how_many(samples, Answer::Granted),
        how_many(samples, Answer::Inquire),
        how_many(samples, Answer::Refused),
        how_many(samples, Answer::Failed),
        at_rank(&times, 0.50),
        at_rank(&times, 0.95),
        at_rank(&times, 0.99),
        times.last().copied().unwrap_or(f64::NAN),
        samples.iter().filter(|sample| sample.took > SLOW).count(),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn every_grant_asked_at_a_steady_rate_of_two_instances_is_reserved_once() {
    let rates = rates("PAYOUT_LOAD_RATES", "10");
    let seconds: u64 = asked("PAYOUT_LOAD_SECONDS", 2);
    let merchants = asked("PAYOUT_LOAD_MERCHANTS", 5);
    let total: u64 = rates.iter().map(|rate| rate * seconds).sum();
    let prepared = Instant::now();
    let fleet = Fleet::start(merchants, usize::try_from(total).unwrap()).await;
    println!(
        "measured preparation: payouts={total} merchants={merchants} in {:.1}s",
        prepared.elapsed().as_secs_f64()
    );
    let mut next = 0;
    let mut granted = 0;
    for rate in rates {
        let count = usize::try_from(rate * seconds).unwrap();
        let began = Instant::now();
        let samples = paced(&fleet, next..next + count, rate, false, 0).await;
        report("grants", rate, began.elapsed(), &samples);
        assert_eq!(how_many(&samples, Answer::Granted), count);
        next += count;
        granted += count;
    }
    let granted = i64::try_from(granted).unwrap();
    assert_eq!(fleet.reserved().await, (granted, granted));
    assert_eq!(fleet.unresolved().await.0, 0);
}

async fn stop(fleet: &Fleet, merchant: Option<&str>) -> (Value, Duration) {
    let asked = Instant::now();
    let (status, answer) = fleet
        .money
        .send_once(
            fleet
                .money
                .client()
                .post(format!("{}/ledger/payout-blocks", fleet.money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12),
                        "merchantId": merchant,
                        "staff": "kim",
                        "reasonCode": "OTHER",
                        "reason": "The payouts are looked at before more leave.",
                        "reference": "CASE-1",
                    })
                    .to_string(),
                ),
        )
        .await;
    let took = asked.elapsed();
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["outcome"], "OPENED", "{answer}");
    (answer, took)
}

async fn lift(fleet: &Fleet, block: &Value) {
    let seen = fleet.control().await;
    let (status, answer) = fleet
        .money
        .send_once(
            fleet
                .money
                .client()
                .post(format!(
                    "{}/ledger/payout-blocks/{}/lift",
                    fleet.money.service, block["blockId"]
                ))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12),
                        "revision": seen.revision,
                        "incarnation": seen.incarnation.to_string(),
                        "staff": "lee",
                        "reasonCode": "OTHER",
                        "reason": "The payouts were looked at.",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

struct Window {
    merchant: Option<String>,
    stopped: Instant,
    lifting: Instant,
}

impl Window {
    fn covers(&self, fleet: &Fleet, sample: &Sample) -> bool {
        sample.asked >= self.stopped
            && sample.asked + sample.took <= self.lifting
            && self
                .merchant
                .as_ref()
                .is_none_or(|merchant| merchant == &fleet.jobs[sample.job].payout.merchant_id)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_grant_is_reserved_under_a_stop_of_its_merchant_or_of_everyone_while_grants_are_asked() {
    let rate: u64 = asked("PAYOUT_STOP_RATE", 10);
    let stops: usize = asked("PAYOUT_STOPS", 1);
    let held = Duration::from_millis(asked("PAYOUT_STOP_HELD_MS", 300));
    let apart = Duration::from_millis(asked("PAYOUT_STOP_APART_MS", 500));
    let merchants: usize = asked("PAYOUT_LOAD_MERCHANTS", 5);
    let cycle = (held + apart).as_secs_f64() + 0.2;
    let steady = (rate as f64 * cycle * (2 * stops) as f64).ceil() as usize + rate as usize;
    let probes = 2 * stops * 2 + 2 * merchants;
    let fleet = Fleet::start(merchants, steady + probes).await;
    let mut spare: Vec<usize> = (steady..steady + probes).collect();
    let began = Instant::now();
    let load = tokio::spawn({
        let fleet = fleet.clone();
        async move { paced(&fleet, 0..steady, rate, true, 0).await }
    });
    let mut windows = Vec::new();
    let mut requests = Vec::new();
    let mut probed = Vec::new();
    for round in 0..2 * stops {
        sleep(apart).await;
        let global = round % 2 == 1;
        let probe = spare.remove(0);
        let under = fleet.jobs[probe].payout.merchant_id.clone();
        let same = spare
            .iter()
            .position(|other| fleet.jobs[*other].payout.merchant_id == under)
            .unwrap();
        let next = spare.remove(same);
        let (block, took) = stop(&fleet, (!global).then_some(under.as_str())).await;
        let stopped = Instant::now();
        requests.push(took);
        let inside = fleet.grant(probe, fleet.control().await).await;
        assert_ne!(inside.answer, Answer::Granted, "a grant under a stop");
        sleep(held).await;
        let lifting = Instant::now();
        lift(&fleet, &block).await;
        let after = fleet.grant(next, fleet.control().await).await;
        probed.extend([inside, after]);
        windows.push(Window {
            merchant: (!global).then_some(under),
            stopped,
            lifting,
        });
    }
    let samples = load.await.unwrap();
    report("grants beside stops", rate, began.elapsed(), &samples);
    let inside: Vec<&Sample> = samples
        .iter()
        .chain(&probed)
        .filter(|sample| windows.iter().any(|window| window.covers(&fleet, sample)))
        .collect();
    let granted_inside = inside
        .iter()
        .filter(|sample| sample.answer == Answer::Granted)
        .count();
    let times = millis(requests.iter().copied());
    println!(
        "measured stops: stops={} asked_inside_a_stop={} granted_inside_a_stop={granted_inside} \
         reserved_under_a_stop={} stop_p50={:.3}ms stop_p99={:.3}ms stop_max={:.3}ms over_5s={}",
        windows.len(),
        inside.len(),
        fleet.granted_under_a_stop().await,
        at_rank(&times, 0.50),
        at_rank(&times, 0.99),
        times.last().copied().unwrap(),
        requests.iter().filter(|took| **took > STOP_LIMIT).count(),
    );
    let unsure: Vec<String> = samples
        .iter()
        .chain(&probed)
        .filter(|sample| matches!(sample.answer, Answer::Inquire | Answer::Failed))
        .map(|sample| {
            format!(
                "{}:{:?}:{:.0}ms:{:.1}s",
                sample.job,
                sample.answer,
                sample.took.as_secs_f64() * 1000.0,
                sample.asked.duration_since(began).as_secs_f64()
            )
        })
        .collect();
    let probes_inside: Vec<&Sample> = probed.iter().step_by(2).collect();
    let probes_after: Vec<&Sample> = probed.iter().skip(1).step_by(2).collect();
    let answered = |probes: &[&Sample], answer: Answer| {
        probes
            .iter()
            .filter(|sample| sample.answer == answer)
            .count()
    };
    let (reserved, keys) = fleet.reserved().await;
    println!(
        "measured probes: inside_refused={} inside_inquire={} after_granted={} after_inquire={} \
         after_refused={} reserved={reserved} unsure={unsure:?}",
        answered(&probes_inside, Answer::Refused),
        answered(&probes_inside, Answer::Inquire),
        answered(&probes_after, Answer::Granted),
        answered(&probes_after, Answer::Inquire),
        answered(&probes_after, Answer::Refused),
    );
    assert!(inside.len() >= windows.len());
    assert_eq!(granted_inside, 0);
    assert_eq!(fleet.granted_under_a_stop().await, 0);
    let granted = how_many(&samples, Answer::Granted) + how_many(&probed, Answer::Granted);
    let granted = i64::try_from(granted).unwrap();
    assert_eq!(answered(&probes_inside, Answer::Refused), windows.len());
    assert_eq!(answered(&probes_after, Answer::Granted), windows.len());
    assert!(unsure.is_empty(), "{unsure:?}");
    assert_eq!((reserved, keys), (granted, granted));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_of_grants_under_a_stop_sees_a_reservation_written_past_the_gate() {
    let fleet = Fleet::start(2, 2).await;
    let job = &fleet.jobs[0];
    let (_, _) = stop(&fleet, Some(job.payout.merchant_id.as_str())).await;
    let seen = fleet.control().await;
    assert_eq!(fleet.grant(0, seen).await.answer, Answer::Refused);
    assert_eq!(fleet.granted_under_a_stop().await, 0);
    for index in [0, 1] {
        let job = &fleet.jobs[index];
        sqlx::query(
            "INSERT INTO payout_reservation (payment_id, attempt_key, currency, merchant_id, sent, \
             incarnation, control_revision, round_id, account_id) \
             VALUES ($1::bigint, $2, 'KRW', $3::bigint, $4, $5, $6, 1, $7)",
        )
        .bind(&job.payout.payment_id)
        .bind(format!("past-{index}"))
        .bind(&job.payout.merchant_id)
        .bind(PRICE)
        .bind(seen.incarnation)
        .bind(seen.revision)
        .bind(job.account)
        .execute(fleet.money.owner.pool())
        .await
        .unwrap();
    }
    assert_eq!(fleet.granted_under_a_stop().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payout_whose_receipt_never_comes_stays_unresolved_and_fills_the_limit() {
    let rate: u64 = asked("PAYOUT_LOAD_RATE", 10);
    let seconds: u64 = asked("PAYOUT_LOAD_SECONDS", 2);
    let lost_every: usize = asked("PAYOUT_LOST_EVERY", 5);
    let waited = Duration::from_secs(asked("PAYOUT_UNRESOLVED_WAIT_SECONDS", 1));
    let merchants = asked("PAYOUT_LOAD_MERCHANTS", 5);
    let count = usize::try_from(rate * seconds).unwrap();
    let fleet = Fleet::start(merchants, count + 2).await;
    let began = Instant::now();
    let samples = paced(&fleet, 0..count, rate, false, lost_every).await;
    report("grants with lost receipts", rate, began.elapsed(), &samples);
    assert_eq!(how_many(&samples, Answer::Granted), count);
    let lost = i64::try_from((0..count).filter(|index| index % lost_every == 0).count()).unwrap();
    let (unresolved, amount, oldest) = fleet.unresolved().await;
    sleep(waited).await;
    let (later, later_amount, older) = fleet.unresolved().await;
    println!(
        "measured unresolved: granted={count} lost={lost} unresolved={unresolved} amount={amount} \
         oldest={:.3}s after_{}s={later} amount={later_amount} oldest={:.3}s",
        oldest.unwrap_or(f64::NAN),
        waited.as_secs(),
        older.unwrap_or(f64::NAN),
    );
    assert_eq!((unresolved, amount), (lost, lost * PRICE));
    assert_eq!((later, later_amount), (lost, lost * PRICE));
    sqlx::query("UPDATE payout_budget_limit SET unresolved_count = $1 WHERE merchant_id IS NULL")
        .bind(lost)
        .execute(fleet.money.owner.pool())
        .await
        .unwrap();
    let seen = fleet.control().await;
    assert_eq!(fleet.grant(count, seen).await.answer, Answer::Refused);
    assert_eq!(fleet.landed(0).await, StatusCode::OK);
    assert_eq!(fleet.grant(count + 1, seen).await.answer, Answer::Granted);
    assert_eq!(fleet.unresolved().await.0, lost);
}

const PROCESS: &str = "measured::a_ledger_process_that_a_test_ends";
const PAYABLE_LINES: &str = "SELECT count(*) FROM ledger_line \
     WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = $1";
const ENTRIES: &str = "SELECT count(*) FROM ledger_entry WHERE entry_key = $1";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "started and ended by the tests of a ledger process that ends"]
async fn a_ledger_process_that_a_test_ends() {
    let database = Database::connect(
        &asked(DATABASE_OF_THE_PROCESS, String::new()),
        None,
        &Metrics::default(),
    )
    .await
    .unwrap();
    let (verifier, headers) =
        identity_lasting("money-service", "banking-service", A_MEASUREMENT_LASTS).await;
    let service = serve(replying_as_the_process(
        ledger_service_on(database.clone()).await,
    ))
    .await;
    let receipts = serve(replying_as_the_process(signed(
        database, verifier, &headers,
    )))
    .await;
    serves_until_it_is_killed(&[service, receipts]).await;
}

enum Commit<'a> {
    Record { paid: &'a Paid, lines_before: i64 },
    Receipt(usize),
}

impl Commit<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Record { .. } => "record",
            Self::Receipt(_) => "receipt",
        }
    }

    fn table(&self) -> &'static str {
        match self {
            Self::Record { .. } => "payout_obligation",
            Self::Receipt(_) => "payout_movement",
        }
    }

    fn sent_to(&self, fleet: &Fleet, process: &Process) -> reqwest::RequestBuilder {
        match self {
            Self::Record { paid, .. } => payout_asked_of(
                fleet.money.client(),
                &format!("http://{}", process.serves[0]),
                paid,
                PRICE,
            ),
            Self::Receipt(index) => fleet
                .money
                .client()
                .post(format!(
                    "http://{}/ledger/payouts/movements",
                    process.serves[1]
                ))
                .json(&fleet.receipt(*index)),
        }
    }

    async fn sent_again(&self, fleet: &Fleet) -> StatusCode {
        match self {
            Self::Record { paid, .. } => payout(&fleet.money, paid, PRICE).await.0,
            Self::Receipt(index) => fleet.landed(*index).await,
        }
    }

    async fn counted(&self, fleet: &Fleet) -> Vec<i64> {
        match self {
            Self::Record { paid, lines_before } => vec![
                fleet
                    .counted(
                        "SELECT count(*) FROM payout_obligation WHERE payment_id = $1::bigint",
                        &paid.payment_id,
                    )
                    .await,
                fleet.counted(ENTRIES, &binding(paid).entry_key).await,
                fleet.counted(PAYABLE_LINES, &paid.merchant).await - lines_before,
            ],
            Self::Receipt(index) => {
                let payout = &fleet.jobs[*index].payout;
                vec![
                    fleet
                        .counted(
                            "SELECT count(*) FROM payout_movement WHERE payment_id = $1::bigint",
                            &payout.payment_id,
                        )
                        .await,
                    fleet
                        .counted(ENTRIES, &format!("confirmed:{}", payout.entry_key))
                        .await,
                ]
            }
        }
    }
}

async fn ended_around(fleet: &Fleet, commit: &Commit<'_>, boundary: Boundary) {
    let postgres = &fleet.money.postgres;
    let paused = Paused::on(
        &fleet.money.owner,
        &postgres.owner_url,
        commit.table(),
        "INSERT",
        boundary,
    )
    .await;
    let process = Process::started(PROCESS, &postgres.url, boundary).await;
    let reply = tokio::spawn(commit.sent_to(fleet, &process).send());
    match paused {
        Some(paused) => {
            let session = paused.reached().await;
            process.killed().await;
            paused.lifted_until_the_session_is_gone(session).await;
        }
        None => {
            timeout(COMMITS_WITHIN, async {
                while once_or_never(&commit.counted(fleet).await) != Ok(true) {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the process did not commit");
            process.killed().await;
        }
    }
    let reply_lost = reply.await.unwrap().is_err();
    let after = commit.counted(fleet).await;
    let again = commit.sent_again(fleet).await;
    let then = commit.counted(fleet).await;
    println!(
        "measured end of a process: commit={} boundary={boundary:?} reply_lost={reply_lost} \
         after_the_end={after:?} sent_again={again} then={then:?}",
        commit.name()
    );
    assert!(reply_lost);
    let kept = once_or_never(&after);
    match boundary {
        Boundary::Before => assert_eq!(kept, Ok(false)),
        Boundary::Committed => assert_eq!(kept, Ok(true)),
        Boundary::InCommit => assert!(kept.is_ok(), "{kept:?}"),
    }
    assert_eq!(again, StatusCode::OK);
    assert_eq!(once_or_never(&then), Ok(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_process_ended_around_the_record_or_the_receipt_of_a_payout_leaves_each_once_or_not_at_all()
 {
    let ends: usize = asked("PAYOUT_PROCESS_ENDS", 1);
    let fleet = Fleet::start(1, ends).await;
    let seen = fleet.control().await;
    for nth in 0..ends {
        let boundary = Boundary::of_the(nth);
        let paid = paid_by(&fleet.money, &new_member(), PRICE).await;
        let lines_before = fleet.counted(PAYABLE_LINES, &paid.merchant).await;
        let record = Commit::Record {
            paid: &paid,
            lines_before,
        };
        ended_around(&fleet, &record, boundary).await;
        assert_eq!(fleet.grant(nth, seen).await.answer, Answer::Granted);
        ended_around(&fleet, &Commit::Receipt(nth), boundary).await;
        let attempts: i64 =
            sqlx::query_scalar("SELECT count(*) FROM payout_attempt WHERE payment_id::text = $1")
                .bind(&fleet.jobs[nth].payout.payment_id)
                .fetch_one(fleet.bank.pool())
                .await
                .unwrap();
        println!("measured end of a process: commit=receipt bank_attempts={attempts}");
        assert_eq!(attempts, 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_count_of_a_record_sees_a_payout_posted_a_second_time() {
    let fleet = Fleet::start(1, 0).await;
    let paid = paid_by(&fleet.money, &new_member(), PRICE).await;
    let lines_before = fleet.counted(PAYABLE_LINES, &paid.merchant).await;
    let record = Commit::Record {
        paid: &paid,
        lines_before,
    };
    assert_eq!(once_or_never(&record.counted(&fleet).await), Ok(false));
    assert_eq!(payout(&fleet.money, &paid, PRICE).await.0, StatusCode::OK);
    assert_eq!(once_or_never(&record.counted(&fleet).await), Ok(true));
    sqlx::query(
        "WITH again AS (INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now()) RETURNING entry_key) \
         INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
         SELECT entry_key, 'MERCHANT_PAYABLES', $2, $3, 'KRW' FROM again",
    )
    .bind(format!("again-{}", binding(&paid).entry_key))
    .bind(&paid.merchant)
    .bind(PRICE)
    .execute(fleet.money.owner.pool())
    .await
    .unwrap();
    assert_eq!(
        once_or_never(&record.counted(&fleet).await),
        Err("[1, 1, 2]".to_owned())
    );
}
