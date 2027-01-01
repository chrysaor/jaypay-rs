mod support;

use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use jaypay_common::{
    database::{Database, Pool},
    flow::FlowEvents,
    jobs::{self, Admitted, Every, StartedBy},
    metrics::Metrics,
    workers::Workers,
};
use payment_service::{
    PayoutsOfTheJobs, PayoutsRunIn, Settlement,
    adapter::{
        batch_payouts::{BatchPayouts, JOB, Pace},
        ledger_pass::PassTiming,
        metrics::SettlementRuns,
    },
    application::SettlementUseCases,
    failpoints::{
        BATCH_AFTER_QUOTE, BATCH_BEFORE_MAKE, BATCH_BEFORE_SEND, FailPointRegistry,
        SETTLEMENT_BEFORE_PERMIT_TO_RECORD,
    },
    pay_by_batch_in_the_service, watch_the_payout_stops,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{
    Payment,
    batches::tokyo,
    beside::{Beside, FEE, PRICE},
    test_policy,
};
use tokio::{sync::oneshot, task::JoinHandle};
use uuid::Uuid;

const POOL_OF_THE_JOBS: u32 = 2;
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
const NEVER_IN_A_TEST: Duration = Duration::from_secs(60 * 60);
const ACCOUNT: (&str, &str) = ("jaybank", "100-1");
const RUNS_UNTIL_SETTLED: usize = 6;
const ONE_RUN_A_DAY_AND_NO_NEWS_OF_A_LOST_LEASE: Pace = Pace {
    every: Every {
        period: A_DAY,
        offset: Duration::ZERO,
    },
    lease: Duration::from_secs(360),
    renewed_every: NEVER_IN_A_TEST,
};

struct Executor {
    settlement: Arc<Settlement>,
    payouts: BatchPayouts,
    database: Database,
    metrics: Metrics,
}

impl Executor {
    async fn of_the_jobs(service: &Payment) -> Self {
        let metrics = Metrics::default();
        let database = Database::connect_sized(
            &service.postgres.url,
            None,
            &metrics,
            Duration::from_secs(10),
            Pool {
                size: POOL_OF_THE_JOBS,
                ..Pool::default()
            },
        )
        .await
        .unwrap();
        let (settlement, payouts) = PayoutsOfTheJobs {
            zone: tokyo(),
            neighbours: service.payout_neighbours(),
            flow: FlowEvents::waiting().0,
        }
        .starts_on(
            &database,
            &metrics,
            ONE_RUN_A_DAY_AND_NO_NEWS_OF_A_LOST_LEASE,
        )
        .await
        .unwrap();
        Self {
            settlement,
            payouts,
            database,
            metrics,
        }
    }

    fn of_the_service(service: &Payment) -> Self {
        let metrics = Metrics::default();
        Self {
            settlement: service.settlement.clone(),
            payouts: payment_service::batch_payouts(
                &service.settlement,
                &service.database,
                tokyo(),
                SettlementRuns::new(&metrics),
                ONE_RUN_A_DAY_AND_NO_NEWS_OF_A_LOST_LEASE,
            ),
            database: service.database.clone(),
            metrics,
        }
    }

    async fn looks(&self) -> Admitted {
        jobs::look(self.database.pool(), &self.payouts)
            .await
            .unwrap()
    }

    fn stopped_at(&self, point: &'static str) -> Stopped {
        let failpoints = self.settlement.failpoints();
        let (reached, arrives) = oneshot::channel();
        let (wakes, sleeps) = mpsc::channel();
        let first = Mutex::new(Some((reached, sleeps)));
        fail_parallel::cfg_callback(failpoints.clone(), point, move || {
            let Some((reached, sleeps)) = first.lock().unwrap().take() else {
                return;
            };
            reached.send(()).unwrap();
            tokio::task::block_in_place(|| sleeps.recv().unwrap());
        })
        .unwrap();
        Stopped {
            failpoints,
            point,
            arrives,
            wakes,
        }
    }
}

struct Stopped {
    failpoints: Arc<FailPointRegistry>,
    point: &'static str,
    arrives: oneshot::Receiver<()>,
    wakes: mpsc::Sender<()>,
}

struct Asleep {
    failpoints: Arc<FailPointRegistry>,
    point: &'static str,
    run: JoinHandle<Result<Admitted, sqlx::Error>>,
    wakes: mpsc::Sender<()>,
}

impl Stopped {
    async fn reached_by(mut self, executor: &Executor, service: &Payment) -> Asleep {
        for _ in 0..RUNS_UNTIL_SETTLED {
            let (pool, payouts) = (executor.database.pool().clone(), executor.payouts.clone());
            let mut run = tokio::spawn(async move { jobs::look(&pool, &payouts).await });
            tokio::select! {
                arrived = &mut self.arrives => {
                    arrived.unwrap();
                    return Asleep {
                        failpoints: self.failpoints,
                        point: self.point,
                        run,
                        wakes: self.wakes,
                    };
                }
                ended = &mut run => {
                    ended.unwrap().unwrap();
                }
            }
            the_ledger_goes_on(service).await;
            asks_for_a_run(service).await;
        }
        panic!("no run reached {}", self.point);
    }
}

impl Asleep {
    async fn wakes(self) -> Admitted {
        self.wakes.send(()).unwrap();
        let admitted = self.run.await.unwrap().unwrap();
        fail_parallel::remove(self.failpoints, self.point);
        admitted
    }
}

async fn the_ledger_goes_on(service: &Payment) {
    if service.jaypay.is_beside_the_ledger() {
        service.money().posts_the_batches().await;
    }
}

async fn staff_asks(service: &Payment, action: &str, until: Option<String>) -> (StatusCode, Value) {
    let mut body = json!({
        "requestKey": Uuid::now_v7().to_string(),
        "reasonCode": "SYSTEM_FAULT",
        "reason": "the payouts of today",
        "reference": "OPS-483",
    });
    if let Some(until) = until {
        body["until"] = json!(until);
    }
    service
        .send(
            service
                .client()
                .post(format!("{}/payment/jobs/{JOB}/{action}", service.service))
                .header("x-jaypay-staff", "admin-lee")
                .json(&body),
        )
        .await
}

async fn asks_for_a_run(service: &Payment) {
    let (status, answer) = staff_asks(service, "run-now", None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

async fn runs(pool: &PgPool) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT started_by, result FROM scheduled_job_run WHERE job_name = $1 ORDER BY run_id",
    )
    .bind(JOB)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn the_lease_ends(pool: &PgPool) {
    let ended = sqlx::query(
        "UPDATE scheduled_job_run SET leased_until = clock_timestamp() - interval '1 second' \
         WHERE job_name = $1 AND ended_at IS NULL AND leased_until > clock_timestamp()",
    )
    .bind(JOB)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(ended.rows_affected(), 1, "nobody held the lease of a run");
}

async fn settled(service: &Payment, payments: &[i64]) -> bool {
    for payment in payments {
        if service.status_of(*payment).await != "SETTLED" {
            return false;
        }
    }
    true
}

async fn pays_until_settled(executor: &Executor, service: &Payment, payments: &[i64]) {
    for _ in 0..RUNS_UNTIL_SETTLED {
        the_ledger_goes_on(service).await;
        if settled(service, payments).await {
            return;
        }
        asks_for_a_run(service).await;
        executor.looks().await;
    }
    panic!(
        "the payments were not settled: {:?}",
        service.batches().await
    );
}

async fn is_batched_once(service: &Payment, merchant: &str, payments: &[i64]) {
    let batches: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT batch_id::text, linked_payments::bigint, linked_amount::bigint \
         FROM payout_batch WHERE merchant_id::text = $1",
    )
    .bind(merchant)
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(batches.len(), 1, "{batches:?}");
    assert_eq!(batches[0].1, i64::try_from(payments.len()).unwrap());
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.sent.len(), 1, "{:?}", ledger.sent);
        assert_eq!(
            ledger.transfers.keys().collect::<Vec<_>>(),
            [&batches[0].0],
            "the bank moved another batch"
        );
        for asked in &ledger.batches_prepared {
            assert_eq!(asked["batchId"], batches[0].0.as_str(), "{asked}");
            assert_eq!(asked["amount"], batches[0].2, "{asked}");
        }
    });
}

async fn asked_each_neighbour_once(service: &Payment, payments: &[i64]) {
    service.jaypay.with(|ledger| {
        let mut recorded = ledger.payout_records.clone();
        recorded.sort();
        let mut each_once: Vec<String> = payments.iter().map(i64::to_string).collect();
        each_once.sort();
        assert_eq!(recorded, each_once);
        assert_eq!(ledger.batches_asked.len(), 1, "{:?}", ledger.batches_asked);
        assert_eq!(ledger.batches_made.len(), 1, "{:?}", ledger.batches_made);
        assert_eq!(
            ledger.batches_prepared.len(),
            1,
            "{:?}",
            ledger.batches_prepared
        );
    });
}

async fn two_payments_due(service: &Payment) -> (String, [i64; 2]) {
    let merchant = service.merchant_with_account(ACCOUNT.0, ACCOUNT.1).await;
    let payments = [
        service.paid(&merchant, 9700).await,
        service.paid(&merchant, 4700).await,
    ];
    service.the_next_payout_day_begins().await;
    (merchant, payments)
}

#[test]
fn the_payouts_run_in_the_service_unless_the_setting_names_the_jobs() {
    assert_eq!(PayoutsRunIn::named(None), Some(PayoutsRunIn::Service));
    assert_eq!(
        PayoutsRunIn::named(Some("service")),
        Some(PayoutsRunIn::Service)
    );
    assert_eq!(PayoutsRunIn::named(Some("jobs")), Some(PayoutsRunIn::Jobs));
    for unknown in ["", " jobs", "JOBS", "true", "both", "apart"] {
        assert_eq!(PayoutsRunIn::named(Some(unknown)), None, "{unknown}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_process_of_the_jobs_pays_a_day_with_two_connections_beside_the_check() {
    let service = Payment::start().await;
    let (merchant, payments) = two_payments_due(&service).await;
    let members_asked = service
        .jaypay
        .with(|ledger| ledger.membership_calls.clone());
    let process = Executor::of_the_jobs(&service).await;
    let check = payment_service::ledger_pass(
        process.database.pool().clone(),
        service.payout_neighbours().money,
        &process.metrics,
        "payment-service-jobs-0".to_owned(),
        PassTiming::default(),
    )
    .unwrap();

    for _ in 0..RUNS_UNTIL_SETTLED {
        let (_, checked) =
            tokio::join!(process.looks(), jobs::look(process.database.pool(), &check));
        checked.unwrap();
        asks_for_a_run(&service).await;
    }

    assert!(settled(&service, &payments).await);
    is_batched_once(&service, &merchant, &payments).await;
    asked_each_neighbour_once(&service, &payments).await;
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.membership_calls.clone()),
        members_asked
    );
    let served = process.metrics.encode();
    for line in [
        "jaypay_settlement_payouts_stopped 0",
        r#"jaypay_settlement_runs_total{outcome="PAID_OUT"} 1"#,
    ] {
        assert!(served.lines().any(|served| served == line), "{served}");
    }
    for of_the_service in [
        "jaypay_settlement_unpaid_payments",
        "jaypay_settlement_oldest_unpaid_payment_age_seconds",
        "jaypay_settlement_most_overdue_payout_seconds",
        "jaypay_settlement_payout_authority",
        "jaypay_merchant_",
    ] {
        assert!(!served.contains(of_the_service), "{served}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_takes_no_run_while_the_jobs_pay_and_still_hears_a_pause_and_a_request() {
    let service = Payment::start().await;
    let (_, payments) = two_payments_due(&service).await;
    let process = Executor::of_the_jobs(&service).await;
    let pool = service.database.pool();
    let in_the_service = Executor::of_the_service(&service);
    let worker = format!(r#"jaypay_worker_panics_total{{worker="{JOB}"}}"#);
    let starts_with = |run_in| {
        let metrics = Metrics::default();
        pay_by_batch_in_the_service(
            &Workers::new(&metrics),
            run_in,
            &in_the_service.settlement,
            in_the_service.payouts.clone(),
            pool.clone(),
        );
        metrics.encode().contains(&worker)
    };

    assert!(!starts_with(PayoutsRunIn::Jobs));
    asks_for_a_run(&service).await;
    assert_eq!(runs(pool).await, []);
    let (status, job) = service.get(&format!("/payment/jobs/{JOB}")).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert!(
        job["states"]
            .as_array()
            .unwrap()
            .contains(&json!("RUN_ASKED")),
        "{job}"
    );

    assert!(matches!(
        process.looks().await,
        Admitted::Began(StartedBy::Staff { .. })
    ));
    assert_eq!(
        runs(pool).await,
        [("STAFF".to_owned(), Some("DONE".to_owned()))]
    );

    let until: String = sqlx::query_scalar(
        "SELECT to_char((clock_timestamp() + interval '1 hour') AT TIME ZONE 'UTC', \
         'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let (status, answer) = staff_asks(&service, "pause", Some(until)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(process.looks().await, Admitted::Paused);
    let (status, answer) = staff_asks(&service, "run-now", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(runs(pool).await.len(), 1);
    assert!(!settled(&service, &payments).await);

    let (status, answer) = staff_asks(&service, "resume", None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    pays_until_settled(&process, &service, &payments).await;

    assert!(starts_with(PayoutsRunIn::Service));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_process_that_pays_says_whether_the_payouts_are_stopped() {
    let service = Payment::start().await;
    let (_, payments) = two_payments_due(&service).await;
    let process = Executor::of_the_jobs(&service).await;
    let metrics = Metrics::default();
    let beside_the_jobs = payment_service::settlement(
        payment_service::store(
            service.database.clone(),
            &metrics,
            tokyo(),
            PayoutsRunIn::Jobs,
        ),
        service.payout_neighbours(),
        FlowEvents::waiting().0,
        metrics.clone(),
        &test_policy(),
    )
    .unwrap();
    let (status, answer) = service
        .send(
            service
                .client()
                .post(format!("{}/settlement/payout-stop", service.service))
                .header("x-jaypay-staff", "manager-kim")
                .json(&json!({
                    "commandKey": format!("stop-{}", Uuid::new_v4()),
                    "reasonCode": "OTHER",
                    "reason": "the bank asked for it",
                })),
        )
        .await;
    assert!(status.is_success(), "{answer}");

    let control = beside_the_jobs.payout_control_now().await.unwrap().unwrap();
    process.looks().await;

    assert!(control.stops_every_merchant());
    assert!(
        !metrics
            .encode()
            .contains("jaypay_settlement_payouts_stopped"),
        "{}",
        metrics.encode()
    );
    let served = process.metrics.encode();
    for line in [
        "jaypay_settlement_payouts_stopped 1",
        r#"jaypay_settlement_runs_total{outcome="PAYOUTS_STOPPED"} 1"#,
    ] {
        assert!(served.lines().any(|served| served == line), "{served}");
    }
    assert!(!settled(&service, &payments).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_and_its_lift_are_served_while_the_job_that_pays_is_paused() {
    let service = Payment::start().await;
    let process = Executor::of_the_jobs(&service).await;
    let served = async |line: &str| {
        for _ in 0..300 {
            if process
                .metrics
                .encode()
                .lines()
                .any(|served| served == line)
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    };
    let stops = async || {
        let (status, answer) = service
            .send(
                service
                    .client()
                    .post(format!("{}/settlement/payout-stop", service.service))
                    .header("x-jaypay-staff", "manager-kim")
                    .json(&json!({
                        "commandKey": format!("stop-{}", Uuid::new_v4()),
                        "reasonCode": "OTHER",
                        "reason": "the bank asked for it",
                    })),
            )
            .await;
        assert!(status.is_success(), "{answer}");
    };
    let until: String = sqlx::query_scalar(
        "SELECT to_char((clock_timestamp() + interval '1 hour') AT TIME ZONE 'UTC', \
         'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    let (status, answer) = staff_asks(&service, "pause", Some(until)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(process.looks().await, Admitted::Paused);
    watch_the_payout_stops(
        &Workers::new(&process.metrics),
        &process.settlement,
        Duration::from_millis(20),
    );
    assert!(served("jaypay_settlement_payouts_stopped 0").await);

    service
        .jaypay
        .with(|ledger| ledger.payout_control_unread = true);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(served("jaypay_settlement_payouts_stopped 0").await);
    service
        .jaypay
        .with(|ledger| ledger.payout_control_unread = false);

    stops().await;
    assert!(served("jaypay_settlement_payouts_stopped 1").await);

    let (status, answer) = service
        .lift(
            Some("manager-kim"),
            r#"{"reasonCode":"OTHER","reason":"the bank is back"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(served("jaypay_settlement_payouts_stopped 0").await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_serves_what_a_run_of_the_jobs_found_of_the_merchants() {
    let service = Payment::start().await;
    let (merchant, _) = two_payments_due(&service).await;
    let process = Executor::of_the_jobs(&service).await;
    let mismatched = async || {
        service.watch().await;
        service
            .metrics()
            .await
            .lines()
            .find(|line| line.starts_with("jaypay_merchant_reconciliation_mismatched_merchants "))
            .map(str::to_owned)
    };

    service.jaypay.shifts_the_ledger_of(&merchant, [-1, 0, 0]);
    process.looks().await;
    let held = mismatched().await;
    service
        .jaypay
        .with(|ledger| ledger.merchant_ledger_shifts.clear());
    asks_for_a_run(&service).await;
    process.looks().await;

    assert_eq!(
        held.as_deref(),
        Some("jaypay_merchant_reconciliation_mismatched_merchants 1")
    );
    assert_eq!(
        mismatched().await.as_deref(),
        Some("jaypay_merchant_reconciliation_mismatched_merchants 0")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_service_serves_the_authority_that_a_run_of_the_jobs_adopted() {
    let service = Payment::start().await;
    let metrics = Metrics::default();
    let beside_the_jobs = payment_service::settlement(
        payment_service::store(
            service.database.clone(),
            &metrics,
            tokyo(),
            PayoutsRunIn::Jobs,
        ),
        service.payout_neighbours(),
        FlowEvents::waiting().0,
        metrics.clone(),
        &test_policy(),
    )
    .unwrap();

    payment_service::watch_what_is_unpaid_once(
        &beside_the_jobs,
        &payment_service::SettlementGauges::new(&metrics),
    )
    .await;

    let served = metrics.encode();
    assert!(
        served.contains(r#"jaypay_settlement_payout_authority{state="MONEY"} 1"#),
        "{served}"
    );
}

async fn two_executors_pay_each_merchant_once(service: &Payment, one: Executor, other: Executor) {
    let (merchant, payments) = two_payments_due(service).await;
    let pool = service.database.pool();
    let asleep = one
        .stopped_at(BATCH_AFTER_QUOTE)
        .reached_by(&one, service)
        .await;

    assert_eq!(other.looks().await, Admitted::GoesOn);
    assert_eq!(other.payouts.turn().await.unwrap(), None);
    assert_eq!(runs(pool).await, [("TIMER".to_owned(), None)]);
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.payout_records, Vec::<String>::new());
        assert_eq!(ledger.batches_asked, Vec::<String>::new());
        assert_eq!(ledger.batches_prepared, Vec::<Value>::new());
    });

    assert_eq!(asleep.wakes().await, Admitted::Began(StartedBy::Timer));
    assert_eq!(other.looks().await, Admitted::Rests);
    assert_eq!(one.looks().await, Admitted::Rests);
    assert_eq!(
        runs(pool).await,
        [("TIMER".to_owned(), Some("DONE".to_owned()))]
    );

    for _ in 0..RUNS_UNTIL_SETTLED {
        asks_for_a_run(service).await;
        tokio::join!(one.looks(), other.looks());
    }

    assert!(settled(service, &payments).await);
    is_batched_once(service, &merchant, &payments).await;
    asked_each_neighbour_once(service, &payments).await;
    let runs = runs(pool).await;
    assert_eq!(runs.len(), 1 + RUNS_UNTIL_SETTLED, "{runs:?}");
    assert!(
        runs.iter()
            .all(|(_, result)| result.as_deref() == Some("DONE")),
        "{runs:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_service_and_the_jobs_on_one_database_pay_each_merchant_once_a_day() {
    let service = Payment::start().await;
    let of_the_service = Executor::of_the_service(&service);
    let of_the_jobs = Executor::of_the_jobs(&service).await;

    two_executors_pay_each_merchant_once(&service, of_the_service, of_the_jobs).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_jobs_and_the_service_on_one_database_pay_each_merchant_once_a_day() {
    let service = Payment::start().await;
    let of_the_service = Executor::of_the_service(&service);
    let of_the_jobs = Executor::of_the_jobs(&service).await;

    two_executors_pay_each_merchant_once(&service, of_the_jobs, of_the_service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_processes_of_the_jobs_on_one_database_pay_each_merchant_once_a_day() {
    let service = Payment::start().await;
    let one = Executor::of_the_jobs(&service).await;
    let other = Executor::of_the_jobs(&service).await;

    two_executors_pay_each_merchant_once(&service, one, other).await;
}

#[derive(Clone, Copy, Debug)]
enum Wakes {
    AfterTheNextRun,
    AfterTheDayIsSettled,
}

async fn a_lost_lease_makes_no_second_batch(
    service: &Payment,
    merchant: &str,
    payments: &[i64],
    point: &'static str,
    wakes: Wakes,
) {
    let of_the_service = Executor::of_the_service(service);
    let of_the_jobs = Executor::of_the_jobs(service).await;
    let asleep = of_the_service
        .stopped_at(point)
        .reached_by(&of_the_service, service)
        .await;

    the_lease_ends(service.database.pool()).await;
    assert_eq!(of_the_jobs.looks().await, Admitted::GoesOn, "{point}");
    let taken_over = runs(service.database.pool()).await;
    assert_eq!(
        taken_over.last().unwrap().1.as_deref(),
        Some("DONE"),
        "{point}: {taken_over:?}"
    );
    if matches!(wakes, Wakes::AfterTheDayIsSettled) {
        pays_until_settled(&of_the_jobs, service, payments).await;
    }
    let before = runs(service.database.pool()).await;

    asleep.wakes().await;

    assert_eq!(runs(service.database.pool()).await, before, "{point}");
    pays_until_settled(&of_the_jobs, service, payments).await;
    asks_for_a_run(service).await;
    of_the_service.looks().await;
    is_batched_once(service, merchant, payments).await;
    let mismatches = service
        .count("SELECT count(*) FROM merchant_reconciliation_mismatch")
        .await;
    assert_eq!(mismatches, 0, "{point}");
}

#[derive(Debug, PartialEq, Eq)]
struct Requests {
    recorded_payments: usize,
    for_a_batch: usize,
    to_the_bank: usize,
}

async fn wakes_beside_the_ledger_of_the_tests(point: &'static str, both_sent: Requests) {
    for wakes in [Wakes::AfterTheNextRun, Wakes::AfterTheDayIsSettled] {
        let service = Payment::start().await;
        let (merchant, payments) = two_payments_due(&service).await;

        a_lost_lease_makes_no_second_batch(&service, &merchant, &payments, point, wakes).await;

        service.jaypay.with(|ledger| {
            assert_eq!(ledger.batches_made.len(), 1, "{point} {wakes:?}");
            assert_eq!(
                Requests {
                    recorded_payments: ledger.payout_records.len(),
                    for_a_batch: ledger.batches_asked.len(),
                    to_the_bank: ledger.batches_prepared.len(),
                },
                both_sent,
                "{point} {wakes:?}"
            );
        });
    }
}

async fn wakes_beside_money_service(point: &'static str) {
    for wakes in [Wakes::AfterTheNextRun, Wakes::AfterTheDayIsSettled] {
        let beside = Beside::start().await;
        let service = &beside.service;
        let merchant = beside.a_merchant().await;
        let payments = [
            beside.paid_to(&merchant).await,
            beside.paid_to(&merchant).await,
        ];
        service.the_next_payout_day_begins().await;

        a_lost_lease_makes_no_second_batch(service, &merchant, &payments, point, wakes).await;

        let made: Vec<(i64, i64)> =
            sqlx::query_as("SELECT payments::bigint, amount::bigint FROM payout_batch")
                .fetch_all(beside.money.pool())
                .await
                .unwrap();
        assert_eq!(made, [(2, 2 * (PRICE - FEE))], "{point} {wakes:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_executor_that_wakes_after_its_lease_once_it_quoted_the_payouts_sends_nothing() {
    wakes_beside_the_ledger_of_the_tests(
        BATCH_AFTER_QUOTE,
        Requests {
            recorded_payments: 2,
            for_a_batch: 1,
            to_the_bank: 1,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_executor_that_wakes_after_its_lease_before_it_records_the_payouts_makes_no_second_batch()
 {
    wakes_beside_the_ledger_of_the_tests(
        SETTLEMENT_BEFORE_PERMIT_TO_RECORD,
        Requests {
            recorded_payments: 4,
            for_a_batch: 2,
            to_the_bank: 1,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_executor_that_wakes_after_its_lease_before_it_asks_for_the_batch_makes_no_second_batch()
{
    wakes_beside_the_ledger_of_the_tests(
        BATCH_BEFORE_MAKE,
        Requests {
            recorded_payments: 2,
            for_a_batch: 2,
            to_the_bank: 1,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_executor_that_wakes_after_its_lease_before_it_asks_the_bank_makes_no_second_batch() {
    wakes_beside_the_ledger_of_the_tests(
        BATCH_BEFORE_SEND,
        Requests {
            recorded_payments: 2,
            for_a_batch: 1,
            to_the_bank: 2,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn money_service_makes_one_batch_when_an_executor_wakes_before_it_records_the_payouts() {
    wakes_beside_money_service(SETTLEMENT_BEFORE_PERMIT_TO_RECORD).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn money_service_makes_one_batch_when_an_executor_wakes_before_it_asks_for_the_batch() {
    wakes_beside_money_service(BATCH_BEFORE_MAKE).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn money_service_makes_one_batch_when_an_executor_wakes_before_it_asks_the_bank() {
    wakes_beside_money_service(BATCH_BEFORE_SEND).await;
}
