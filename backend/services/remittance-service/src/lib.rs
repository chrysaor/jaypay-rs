#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($service:expr, $($name:tt)+) => {
        fail_parallel::fail_point!($service.failpoints.clone(), $crate::failpoints::$($name)+)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($service:expr, $($name:tt)+) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    use crate::domain::Step;

    pub const SENDER_CHECK_BEFORE_CALL: &str = "sender-check-before-call";
    pub const SENDER_CHECK_AFTER_CALL: &str = "sender-check-after-call";
    pub const RECEIVER_CHECK_BEFORE_CALL: &str = "receiver-check-before-call";
    pub const RECEIVER_CHECK_AFTER_CALL: &str = "receiver-check-after-call";
    pub const ACCOUNT_CHECK_BEFORE_CALL: &str = "account-check-before-call";
    pub const ACCOUNT_CHECK_AFTER_CALL: &str = "account-check-after-call";
    pub const CLAIM_BEFORE_COMMIT: &str = "claim-before-commit";
    pub const CLAIM_AFTER_COMMIT: &str = "claim-after-commit";
    pub const DEBIT_BEFORE_CALL: &str = "debit-before-call";
    pub const DEBIT_AFTER_CALL: &str = "debit-after-call";
    pub const DEBIT_BEFORE_COMMIT: &str = "debit-before-commit";
    pub const DEBIT_AFTER_COMMIT: &str = "debit-after-commit";
    pub const CREDIT_BEFORE_CALL: &str = "credit-before-call";
    pub const CREDIT_AFTER_CALL: &str = "credit-after-call";
    pub const CREDIT_BEFORE_COMMIT: &str = "credit-before-commit";
    pub const CREDIT_AFTER_COMMIT: &str = "credit-after-commit";
    pub const START_TRANSFER_BEFORE_COMMIT: &str = "start-transfer-before-commit";
    pub const START_TRANSFER_AFTER_COMMIT: &str = "start-transfer-after-commit";
    pub const TRANSFER_BEFORE_CALL: &str = "transfer-before-call";
    pub const TRANSFER_AFTER_CALL: &str = "transfer-after-call";
    pub const CONFIRMATION_BEFORE_CALL: &str = "confirmation-before-call";
    pub const CONFIRMATION_AFTER_CALL: &str = "confirmation-after-call";
    pub const TRANSFER_BEFORE_COMMIT: &str = "transfer-before-commit";
    pub const TRANSFER_AFTER_COMMIT: &str = "transfer-after-commit";
    pub const REFUND_BEFORE_CALL: &str = "refund-before-call";
    pub const REFUND_AFTER_CALL: &str = "refund-after-call";
    pub const REFUND_BEFORE_COMMIT: &str = "refund-before-commit";
    pub const REFUND_AFTER_COMMIT: &str = "refund-after-commit";
    pub const SWEEP_BEFORE_COMMIT: &str = "sweep-before-commit";
    pub const SWEEP_AFTER_COMMIT: &str = "sweep-after-commit";
    pub const INQUIRY_BEFORE_CALL: &str = "inquiry-before-call";
    pub const INQUIRY_AFTER_CALL: &str = "inquiry-after-call";
    pub const VOID_BEFORE_CALL: &str = "void-before-call";
    pub const VOID_AFTER_CALL: &str = "void-after-call";
    pub const CLOSE_BY_HAND_BEFORE_CALL: &str = "close-by-hand-before-call";
    pub const CLOSE_BY_HAND_AFTER_CALL: &str = "close-by-hand-after-call";
    pub const REVIEW_BEFORE_COMMIT: &str = "review-before-commit";
    pub const REVIEW_AFTER_COMMIT: &str = "review-after-commit";
    pub const APPROVAL_BEFORE_CARRY_OUT: &str = "approval-before-carry-out";

    pub const OF_AN_APPROVAL: &[&str] = &[APPROVAL_BEFORE_CARRY_OUT];
    pub const OF_THE_SENDER_CHECK: &[&str] = &[SENDER_CHECK_BEFORE_CALL, SENDER_CHECK_AFTER_CALL];
    pub const OF_THE_RECEIVER_CHECK: &[&str] =
        &[RECEIVER_CHECK_BEFORE_CALL, RECEIVER_CHECK_AFTER_CALL];
    pub const OF_THE_ACCOUNT_CHECK: &[&str] =
        &[ACCOUNT_CHECK_BEFORE_CALL, ACCOUNT_CHECK_AFTER_CALL];
    pub const OF_THE_CLAIM: &[&str] = &[CLAIM_BEFORE_COMMIT, CLAIM_AFTER_COMMIT];
    pub const OF_THE_DEBIT: &[&str] = &[
        DEBIT_BEFORE_CALL,
        DEBIT_AFTER_CALL,
        DEBIT_BEFORE_COMMIT,
        DEBIT_AFTER_COMMIT,
    ];
    pub const OF_THE_CREDIT: &[&str] = &[
        CREDIT_BEFORE_CALL,
        CREDIT_AFTER_CALL,
        CREDIT_BEFORE_COMMIT,
        CREDIT_AFTER_COMMIT,
    ];
    pub const OF_THE_TRANSFER: &[&str] = &[
        START_TRANSFER_BEFORE_COMMIT,
        START_TRANSFER_AFTER_COMMIT,
        TRANSFER_BEFORE_CALL,
        TRANSFER_AFTER_CALL,
        CONFIRMATION_BEFORE_CALL,
        CONFIRMATION_AFTER_CALL,
        TRANSFER_BEFORE_COMMIT,
        TRANSFER_AFTER_COMMIT,
    ];
    pub const OF_THE_REFUND: &[&str] = &[
        REFUND_BEFORE_CALL,
        REFUND_AFTER_CALL,
        REFUND_BEFORE_COMMIT,
        REFUND_AFTER_COMMIT,
    ];
    pub const OF_THE_SWEEP: &[&str] = &[SWEEP_BEFORE_COMMIT, SWEEP_AFTER_COMMIT];
    pub const OF_A_REVIEW: &[&str] = &[REVIEW_BEFORE_COMMIT, REVIEW_AFTER_COMMIT];
    pub const OF_A_VOID: &[&str] = &[VOID_BEFORE_CALL, VOID_AFTER_CALL];
    pub const OF_A_CLOSING_BY_HAND: &[&str] =
        &[CLOSE_BY_HAND_BEFORE_CALL, CLOSE_BY_HAND_AFTER_CALL];
    pub const OF_AN_INQUIRY: &[&str] = &[INQUIRY_BEFORE_CALL, INQUIRY_AFTER_CALL];

    pub fn all() -> Vec<&'static str> {
        [
            OF_THE_SENDER_CHECK,
            OF_THE_RECEIVER_CHECK,
            OF_THE_ACCOUNT_CHECK,
            OF_THE_CLAIM,
            OF_THE_DEBIT,
            OF_THE_CREDIT,
            OF_THE_TRANSFER,
            OF_THE_REFUND,
            OF_THE_SWEEP,
            OF_A_REVIEW,
            OF_A_VOID,
            OF_A_CLOSING_BY_HAND,
            OF_AN_INQUIRY,
            OF_AN_APPROVAL,
        ]
        .concat()
    }

    pub fn before_commit(step: &Step<'_>) -> &'static str {
        match step {
            Step::Debit => DEBIT_BEFORE_COMMIT,
            Step::Credit(_) => CREDIT_BEFORE_COMMIT,
            Step::StartTransfer => START_TRANSFER_BEFORE_COMMIT,
            Step::Transfer(_) => TRANSFER_BEFORE_COMMIT,
            Step::Refund => REFUND_BEFORE_COMMIT,
        }
    }

    pub fn after_commit(step: &Step<'_>) -> &'static str {
        match step {
            Step::Debit => DEBIT_AFTER_COMMIT,
            Step::Credit(_) => CREDIT_AFTER_COMMIT,
            Step::StartTransfer => START_TRANSFER_AFTER_COMMIT,
            Step::Transfer(_) => TRANSFER_AFTER_COMMIT,
            Step::Refund => REFUND_AFTER_COMMIT,
        }
    }
}

use std::{env, error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    approval::Tiers,
    approval_book::{ApprovalBook, ApprovalGauges, Approvals, HttpAloneBook},
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    jobs::{self, Placement},
    metrics::{Gauge, Metrics},
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use sqlx::PgPool;
use tokio::time::sleep;

use crate::{
    adapter::{
        approvals::RemittanceCarry,
        banking::BankingService,
        flow::Flow,
        ledger::Ledger,
        ledger_findings::LedgerFindings,
        ledger_pass::{self, LOOK_FOR_THE_PASS_EVERY, LedgerPass, PassGauges, PassTiming},
        ledger_routes,
        membership::MembershipService,
        money::MoneyService,
        persistence::{PgRemittances, migrations},
        web,
    },
    application::{RemittanceService, SweepPolicy},
};

pub const NAME: &str = "remittance-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_remittance_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished remittances that the sweep tried as often as it may and no longer tries";
pub const BANK_STILL_PROCESSING: &str = "jaypay_remittance_bank_still_processing";
pub const BANK_STILL_PROCESSING_HELP: &str = "Remittances whose transfer the bank has said it still processes for longer than REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS";
pub const BANK_NOT_REACHED: &str = "jaypay_remittance_bank_not_reached";
pub const BANK_NOT_REACHED_HELP: &str = "Remittances whose inquiry about the transfer has not reached the bank for longer than REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS";
pub const BANK_ANSWER_MISMATCHES: &str = "jaypay_remittance_bank_answer_mismatches";
pub const BANK_ANSWER_MISMATCHES_HELP: &str = "Completed remittances whose transfer the bank refused although its money moved, which no person has confirmed yet";
pub const REFUNDED_BUT_PAID: &str = "jaypay_remittance_refunded_but_paid";
pub const REFUNDED_BUT_PAID_HELP: &str = "Refunded remittances whose transfer a person closed as not paid without an answer of the bank and that the bank then paid, which no person has acknowledged yet";
pub const REFUNDS_REFUSED: &str = "jaypay_remittance_refunds_refused";
pub const REFUNDS_REFUSED_HELP: &str = "Remittances whose refund of the sender money-service refuses, which stay debited until a person closes the refused refund or the ledger takes the refund";
pub const BANK_PROCESSING_REVIEW_SECONDS: &str = "REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS";
const LONGEST_REVIEW_SECONDS: u64 = 7 * 24 * 3600;
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const APPROVAL_WAITS_AT_MOST_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
    bank_processing_review_after: Duration::from_secs(3600),
};

pub fn sweep_policy(bank_processing_review: Option<&str>) -> Result<SweepPolicy, String> {
    let Some(set) = bank_processing_review else {
        return Ok(SWEEP);
    };
    match set.parse::<u64>() {
        Ok(seconds) if (1..=LONGEST_REVIEW_SECONDS).contains(&seconds) => Ok(SweepPolicy {
            bank_processing_review_after: Duration::from_secs(seconds),
            ..SWEEP
        }),
        _ => Err(format!(
            "{BANK_PROCESSING_REVIEW_SECONDS} is {set}, not a whole number of seconds from 1 to {LONGEST_REVIEW_SECONDS}"
        )),
    }
}

#[derive(Clone)]
pub struct Gauges {
    pub given_up: Gauge,
    pub bank_still_processing: Gauge,
    pub bank_not_reached: Gauge,
    pub bank_answer_mismatches: Gauge,
    pub refunded_but_paid: Gauge,
    pub refunds_refused: Gauge,
}

impl Gauges {
    pub fn of(metrics: &Metrics) -> Self {
        Self {
            given_up: metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP),
            bank_still_processing: metrics.gauge(BANK_STILL_PROCESSING, BANK_STILL_PROCESSING_HELP),
            bank_not_reached: metrics.gauge(BANK_NOT_REACHED, BANK_NOT_REACHED_HELP),
            bank_answer_mismatches: metrics
                .gauge(BANK_ANSWER_MISMATCHES, BANK_ANSWER_MISMATCHES_HELP),
            refunded_but_paid: metrics.gauge(REFUNDED_BUT_PAID, REFUNDED_BUT_PAID_HELP),
            refunds_refused: metrics.gauge(REFUNDS_REFUSED, REFUNDS_REFUSED_HELP),
        }
    }
}

pub type Remittances =
    RemittanceService<PgRemittances, MembershipService, MoneyService, BankingService, Flow>;

#[derive(Clone, Debug)]
pub struct Neighbours {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
}

impl Neighbours {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            money: config::url("SERVICE_MONEY_URL")?,
        })
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let placement = Placement::from_env()?;
    let transfer_proofs = config::switch("REMITTANCE_TRANSFER_PROOFS")?;
    let neighbours = Neighbours::from_env()?;
    let tiers = config::approval_tiers()?;
    let money = neighbours.money.clone();
    let sweep = sweep_policy(env::var(BANK_PROCESSING_REVIEW_SECONDS).ok().as_deref())?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let remittances = Arc::new(remittances(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        sweep,
    )?);
    let approving = approvals(
        remittances.clone(),
        database.pool().clone(),
        &metrics,
        Duration::from_secs(u64::from(config::count_or(
            "APPROVAL_WAITS_AT_MOST_SECONDS",
            APPROVAL_WAITS_AT_MOST_SECONDS,
        )?)),
    );
    let gate = staff_gate(approving.clone(), tiers, money.clone(), &metrics)?;
    run_in_background(&remittances, &metrics, SWEEP_EVERY, RESTART_AFTER);
    let checked = ledger_pass(database.pool().clone(), money, &metrics)?;
    check_against_the_ledger(
        placement,
        database.pool().clone(),
        checked.clone(),
        &metrics,
    );
    let swept = approving.clone();
    Workers::new(&metrics).start("approvals", RESTART_AFTER, move || {
        approvals_every(swept.clone(), SWEEP_EVERY)
    });
    Ok(App::with_database(
        router(
            remittances,
            AMOUNT_MAX,
            approving,
            gate,
            transfer_proofs,
            database.pool().clone(),
            checked,
        ),
        metrics,
        database,
    ))
}

pub fn remittances(
    database: Database,
    neighbours: Neighbours,
    flow: FlowEvents,
    metrics: Metrics,
    sweep: SweepPolicy,
) -> Result<Remittances, reqwest::Error> {
    let banking = HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    let client = HttpClient::new(NAME, metrics, REQUEST_TIMEOUT)?;
    Ok(RemittanceService::new(
        PgRemittances::new(database),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client, neighbours.money),
        BankingService::new(banking, neighbours.banking),
        Flow::new(flow, NAME),
        sweep,
    ))
}

pub type RemittanceApprovals = Approvals<RemittanceCarry<Remittances>>;

pub fn approvals(
    remittances: Arc<Remittances>,
    pool: sqlx::PgPool,
    metrics: &Metrics,
    waits_at_most: Duration,
) -> Arc<RemittanceApprovals> {
    Arc::new(Approvals {
        book: ApprovalBook::new(pool),
        carry: Arc::new(RemittanceCarry {
            #[cfg(feature = "failpoints")]
            failpoints: remittances.failpoints(),
            remittances,
        }),
        gauges: ApprovalGauges::new(metrics),
        waits_at_most,
    })
}

pub fn staff_gate(
    approvals: Arc<RemittanceApprovals>,
    tiers: Tiers,
    money: Url,
    metrics: &Metrics,
) -> Result<web::StaffGate, reqwest::Error> {
    Ok(web::StaffGate {
        tiers,
        alone: HttpAloneBook::new(
            HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
            money,
        ),
        approvals,
    })
}

pub fn router(
    remittances: Arc<Remittances>,
    amount_max: i64,
    approvals: Arc<RemittanceApprovals>,
    gate: web::StaffGate,
    transfer_proofs: bool,
    pool: PgPool,
    checked: LedgerPass,
) -> Router {
    web::routes(remittances, amount_max, gate, transfer_proofs)
        .merge(jaypay_common::approval_book::routes(
            "/remittance",
            approvals,
        ))
        .merge(ledger_routes::routes(LedgerFindings::new(pool.clone())))
        .merge(jobs::routes("/remittance", pool, checked))
}

pub async fn sweep_once(remittances: &Remittances, gauges: &Gauges) {
    let _ = remittances.sweep().await;
    if let Ok(watched) = remittances.watched().await {
        gauges.given_up.set(watched.given_up);
        gauges
            .bank_still_processing
            .set(watched.bank_still_processing);
        gauges.bank_not_reached.set(watched.bank_not_reached);
        gauges
            .bank_answer_mismatches
            .set(watched.bank_answer_mismatches);
        gauges.refunded_but_paid.set(watched.refunded_but_paid);
        gauges.refunds_refused.set(watched.refunds_refused);
    }
}

async fn approvals_every(approvals: Arc<RemittanceApprovals>, every: Duration) {
    loop {
        if let Err(error) = approvals.sweep().await {
            tracing::warn!(%error, "Could not sweep the actions of staff that wait for approval");
        }
        sleep(every).await;
    }
}

fn instance() -> String {
    env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub fn ledger_pass(
    pool: PgPool,
    money: Url,
    metrics: &Metrics,
) -> Result<LedgerPass, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    Ok(LedgerPass::new(
        pool,
        Ledger::new(client, money),
        instance(),
        PassTiming::default(),
    ))
}

pub async fn jobs(metrics: Metrics) -> Result<Database, Box<dyn Error>> {
    let money = config::url("SERVICE_MONEY_URL")?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let pass = ledger_pass(database.pool().clone(), money, &metrics)?;
    check_the_remittances(database.pool().clone(), pass, &metrics);
    Ok(database)
}

pub fn check_the_remittances(pool: PgPool, pass: LedgerPass, metrics: &Metrics) {
    Workers::new(metrics).start(ledger_pass::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), pass.clone(), LOOK_FOR_THE_PASS_EVERY)
    });
}

pub fn check_against_the_ledger(
    placement: Placement,
    pool: PgPool,
    pass: LedgerPass,
    metrics: &Metrics,
) {
    if placement.runs_here() {
        check_the_remittances(pool.clone(), pass, metrics);
    }
    let workers = Workers::new(metrics);
    let checked = PassGauges::new(metrics, PassTiming::default());
    workers.start(
        "watch-the-check-against-the-ledger",
        RESTART_AFTER,
        move || {
            checked
                .clone()
                .read_every(pool.clone(), LOOK_FOR_THE_PASS_EVERY)
        },
    );
}

pub fn run_in_background(
    remittances: &Arc<Remittances>,
    metrics: &Metrics,
    sweep_every: Duration,
    restart_after: Duration,
) {
    let gauges = Gauges::of(metrics);
    let sweeping = remittances.clone();
    Workers::new(metrics).start("sweep", restart_after, move || {
        self::sweep_every(sweeping.clone(), gauges.clone(), sweep_every)
    });
}

async fn sweep_every(remittances: Arc<Remittances>, gauges: Gauges, every: Duration) {
    loop {
        sweep_once(&remittances, &gauges).await;
        sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_the_bank_still_processes_is_listed_for_review_after_an_hour_when_nothing_is_set()
    {
        let policy = sweep_policy(None).unwrap();

        assert_eq!(
            policy.bank_processing_review_after,
            Duration::from_secs(3600)
        );
        assert_eq!(
            sweep_policy(Some("600"))
                .unwrap()
                .bank_processing_review_after,
            Duration::from_secs(600)
        );
    }

    #[test]
    fn a_review_time_that_is_not_a_whole_number_of_seconds_up_to_a_week_is_refused() {
        for refused in ["", "0", "-1", "1.5", "soon", "604801"] {
            assert_eq!(
                sweep_policy(Some(refused)).err(),
                Some(format!(
                    "REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS is {refused}, not a whole number of seconds from 1 to 604800"
                ))
            );
        }
    }
}
