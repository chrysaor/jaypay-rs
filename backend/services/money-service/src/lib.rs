#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($recharge:expr, $name:ident) => {
        fail_parallel::fail_point!(
            outlast::saga::Saga::failpoints(&$recharge),
            $crate::failpoints::$name
        )
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($recharge:expr, $name:ident) => {};
}

#[cfg(feature = "failpoints")]
macro_rules! failpoint_in {
    ($registry:expr, $name:ident) => {
        fail_parallel::fail_point!($registry.clone(), $crate::failpoints::$name)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint_in {
    ($registry:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;
pub mod ledger;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    pub const RECHARGE_BEFORE_CALL: &str = "recharge-before-call";
    pub const RECHARGE_AFTER_CALL: &str = "recharge-after-call";
    pub const RECHARGE_BEFORE_COMMIT: &str = "recharge-before-commit";
    pub const RECHARGE_AFTER_COMMIT: &str = "recharge-after-commit";
    pub const MONEY_BEFORE_COMMIT: &str = "money-before-commit";
    pub const MONEY_AFTER_COMMIT: &str = "money-after-commit";
    pub const APPROVAL_BEFORE_CARRY_OUT: &str = "approval-before-carry-out";
    pub const RECONCILE_AFTER_CLAIM: &str = "reconcile-after-claim";
    pub const RECONCILE_AFTER_READ: &str = "reconcile-after-read";
    pub const RECONCILE_BEFORE_COMMIT: &str = "reconcile-before-commit";

    static NOT_POSTABLE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    pub fn entries_holding_are_not_postable(part_of_the_key: &str) {
        NOT_POSTABLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(part_of_the_key.to_owned());
    }

    pub fn entries_holding_are_postable_again(part_of_the_key: &str) {
        NOT_POSTABLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|part| part != part_of_the_key);
    }

    pub fn not_postable(entry_key: &str) -> bool {
        NOT_POSTABLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|part| entry_key.contains(part.as_str()))
    }

    pub const OF_A_RECHARGE_STEP: &[&str] = &[
        RECHARGE_BEFORE_CALL,
        RECHARGE_AFTER_CALL,
        RECHARGE_BEFORE_COMMIT,
        RECHARGE_AFTER_COMMIT,
    ];
    pub const OF_A_REQUEST: &[&str] = &[MONEY_BEFORE_COMMIT, MONEY_AFTER_COMMIT];
}

use std::{error::Error, future::pending, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    approval::Tiers,
    approval_book::{ApprovalBook, ApprovalGauges, Approvals},
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use outlast::deadline::{Backoff, DeadlineWorker, WorkerConfig};
use outlast::outbox::{Dispatcher, DispatcherConfig, Wake};
use outlast::relay::{Part, Runner, RunnerConfig};
use outlast::saga::{Timeouts, forget_ended};
use sqlx::PgPool;
use tokio::time::sleep;

use crate::{
    adapter::{
        approvals::{MoneyCarry, PgAloneBook, StaffActions},
        bank_balance::{BalanceTiming, PgBalances},
        banking::BankingService,
        banking_statements::StatementReads,
        cash_days::CashDays,
        cash_pass::{CashPass, CashPassGauges, CashTiming, MOST_WATCHED_DAYS, WATCHED_DAYS},
        facts::LedgerFacts,
        flow::Flow,
        membership::MembershipService,
        metrics::ReconciliationMetrics,
        metrics::{BankBalanceGauges, GaveUpGauges, LedgerGauges},
        notices::{NOTICES, NOTICES_OF_A_READ, RechargeNotices, WORKERS_OF_THE_NOTICES},
        persistence::PgMoney,
        recharge::{Calls, Recharge, RechargeTiming, WalletRecharges},
        reconciliation::{PgReconciliations, RECONCILIATION_POOL, reconciliation_pool},
        revision::RevisionTiming,
        web,
    },
    application::{AskedReads, BankBalances, MoneyService, ReconciliationTiming, TopUpDrain},
    domain::{VerificationTiming, VerifyWhen},
};

pub const NAME: &str = "money-service";
pub const OLD_TOP_UPS_NOT_RETIRED: &str = "OLD_TOP_UPS_NOT_RETIRED";
pub const OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT: &str = "OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT";
pub const RETIREMENT_OF_THE_RELEASE_BEFORE: &str = "https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/wallet-top-ups.md#retiring-the-old-top-ups";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const RECONCILE_EVERY: Duration = Duration::from_secs(60);
pub const SCHEDULED_RECONCILIATION_BUDGET: Duration = Duration::from_secs(25);
pub const ON_DEMAND_RECONCILIATION_BUDGET: Duration = Duration::from_secs(8);
pub const RECONCILIATION_ABANDONED_AFTER: Duration = Duration::from_secs(5);
pub const RECONCILIATION_TIMING: ReconciliationTiming = ReconciliationTiming {
    every: RECONCILE_EVERY,
    scheduled_budget: SCHEDULED_RECONCILIATION_BUDGET,
    on_demand_budget: ON_DEMAND_RECONCILIATION_BUDGET,
    abandoned_after: RECONCILIATION_ABANDONED_AFTER,
    asked: ASKED_RECONCILIATIONS,
};
pub const ASKED_RECONCILIATIONS: AskedReads = AskedReads {
    spacing: Duration::from_secs(5),
    callers: 64,
    callers_not_a_service: 32,
    caller_deadline: Duration::from_secs(15),
    headroom: Duration::from_secs(1),
};
pub const COMPARE_BANK_BALANCE_EVERY: Duration = Duration::from_secs(60);
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
pub const LOOK_AT_BANK_STATEMENTS_EVERY: Duration = Duration::from_secs(60);
pub const CASH_STATEMENT_WATCHED_DAYS: &str = "CASH_STATEMENT_WATCHED_DAYS";
pub const KEEP_ENDED_RECHARGES: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
const FORGET_AT_ONCE: u32 = 1000;
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const DEADLINE_ATTEMPTS: u32 = 10;
pub const STEPS_AT_ONCE: usize = 16;
pub const BALANCE_READS_THE_LEDGER_FOR_AT_MOST: Duration = Duration::from_secs(30);
pub const VERIFY_BANK_BALANCE_SUMS_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
pub const VERIFY_BANK_BALANCE_SUMS_AGAIN_AFTER_A_FAILURE: Duration = Duration::from_secs(60 * 60);
pub const BANK_BALANCE_SUMS_ARE_VERIFIED_FOR_AT_MOST: Duration = Duration::from_secs(60);
pub const A_VERIFICATION_WAITS_FOR_A_COMPARISON_FOR_AT_MOST: Duration = Duration::from_secs(60);
pub const LOOK_AT_BANK_BALANCE_SUMS_EVERY: Duration = Duration::from_secs(60);
pub const REVISE_BANK_BALANCE_EVERY: Duration = Duration::from_secs(60);
pub const REPAIR_BANK_BALANCE_CHECKPOINT_EVERY: Duration = Duration::from_secs(60);
pub const RECOUNT_BANK_BALANCE_EVERY: Duration = Duration::from_secs(60);
pub const CHECKS_AT_ONCE: u32 = 100;
pub const DAYS_REVISED_AT_ONCE: u32 = 31;
pub const BANK_BALANCE_REVISES_FOR_AT_MOST: Duration = Duration::from_secs(10);
pub const BALANCE_TIMING: BalanceTiming = BalanceTiming {
    reads_the_ledger_for_at_most: BALANCE_READS_THE_LEDGER_FOR_AT_MOST,
    verifies_the_sums: VerificationTiming {
        every: VERIFY_BANK_BALANCE_SUMS_EVERY,
        again_after_a_failure: VERIFY_BANK_BALANCE_SUMS_AGAIN_AFTER_A_FAILURE,
    },
    verifies_the_sums_for_at_most: BANK_BALANCE_SUMS_ARE_VERIFIED_FOR_AT_MOST,
    a_verification_waits_for_a_comparison_for_at_most:
        A_VERIFICATION_WAITS_FOR_A_COMPARISON_FOR_AT_MOST,
    revises: RevisionTiming {
        checks_at_once: CHECKS_AT_ONCE,
        days_at_once: DAYS_REVISED_AT_ONCE,
        for_at_most: BANK_BALANCE_REVISES_FOR_AT_MOST,
    },
};
pub const APPROVAL_WAITS_AT_MOST_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const APPROVALS_EVERY: Duration = Duration::from_secs(30);
pub const EXPIRE_HOLDS_EVERY: Duration = Duration::from_secs(30);

pub type Money = web::Money;
pub type Balances = web::Balances;
pub type Reconciliations = web::Reconciliations;

#[derive(Clone, Debug)]
pub struct Settings {
    pub membership: Url,
    pub banking: Url,
    pub request_timeout: Duration,
    pub recharge: RechargeTiming,
    pub deadline_attempts: u32,
    pub tiers: Tiers,
    pub approval_waits_at_most: Duration,
    pub holds_open: bool,
    pub top_ups_open: bool,
    pub starts_top_ups: bool,
    pub compares_bank_balances: bool,
    #[cfg(feature = "failpoints")]
    pub failpoints: Arc<failpoints::FailPointRegistry>,
}

impl Settings {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            request_timeout: REQUEST_TIMEOUT,
            recharge: RechargeTiming::default(),
            deadline_attempts: config::count_or("RECHARGE_DEADLINE_ATTEMPTS", DEADLINE_ATTEMPTS)?,
            tiers: config::approval_tiers()?,
            approval_waits_at_most: Duration::from_secs(u64::from(config::count_or(
                "APPROVAL_WAITS_AT_MOST_SECONDS",
                APPROVAL_WAITS_AT_MOST_SECONDS,
            )?)),
            holds_open: config::switch("LEDGER_HOLDS_OPEN")?,
            top_ups_open: config::switch("LEDGER_TOP_UPS_OPEN")?,
            starts_top_ups: !config::switch("MONEY_TOP_UPS_CLOSED")?,
            compares_bank_balances: config::switch_on_unless_false("BANK_BALANCE_COMPARISON")?,
            #[cfg(feature = "failpoints")]
            failpoints: Arc::default(),
        })
    }
}

pub fn starts_after_the_old_top_ups(drain: TopUpDrain, retired: bool) -> Result<(), String> {
    let left = drain.left_of_the_old_top_ups();
    if retired && left.is_empty() {
        return Ok(());
    }
    let named = if left.is_empty() {
        "no work".to_owned()
    } else {
        left.iter()
            .map(|(what, left)| format!("{what} {left}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(if retired {
        format!(
            "{OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT}: the top-ups that money-service started in this database were retired, and work of them is there again: {named}. No action of money-service settles it, and this release does not start on it. Nothing was changed. Find the instance or the restore that wrote it, as {RETIREMENT_OF_THE_RELEASE_BEFORE} says after its steps, and report it"
        )
    } else {
        format!(
            "{OLD_TOP_UPS_NOT_RETIRED}: the top-ups that money-service started in this database were not retired, and this release does not start on them. Left of them: {named}. Nothing was changed. Run money-service 0.21.0 on this database, retire them as {RETIREMENT_OF_THE_RELEASE_BEFORE} says, then start this release"
        )
    })
}

pub async fn bootstrap(metrics: Metrics) -> Result<(), Box<dyn Error>> {
    let database = Database::one_from_env(&metrics).await?;
    adapter::schema::bootstrap(&database).await?;
    Ok(())
}

pub async fn migrate(metrics: Metrics) -> Result<(), Box<dyn Error>> {
    let database = Database::one_from_env(&metrics).await?;
    adapter::schema::migrate(&database).await?;
    Ok(())
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let dispatch_grants = config::switch("MONEY_PAYOUT_DISPATCH_GRANTS")?;
    let settings = Settings::from_env()?;
    let decides_payout_rounds = config::switch("PAYOUT_DECIDING_ROUNDS")?;
    let kafka = config::required("KAFKA_BOOTSTRAP_SERVERS")?;
    let database = Database::from_env(&metrics).await?;
    adapter::schema::ready_to_serve(database.pool()).await?;
    let reconciling_pool = reconciliation_pool(&database, 1);
    let ready = adapter::schema::ready_to_serve(&reconciling_pool).await;
    reconciling_pool.close().await;
    ready?;
    let (drain, retired) = adapter::persistence::legacy_top_up_work(database.pool()).await?;
    starts_after_the_old_top_ups(drain, retired)?;
    let flow = FlowEvents::start(&kafka, &metrics);
    let pool = database.pool().clone();
    let workers = Workers::new(&metrics);
    let steps = Arc::new(recharge_steps(
        pool.clone(),
        &settings,
        flow.clone(),
        metrics.clone(),
        several_steps_at_once(),
    )?);
    let money = Arc::new(money(
        database.clone(),
        &settings,
        flow.clone(),
        metrics.clone(),
        Some(steps.wake()),
    )?);
    if !settings.starts_top_ups {
        money
            .close_top_ups_for_good(NAME)
            .await
            .map_err(|_| "the store failed to close the top-ups of money-service for good")?;
    }
    workers.start_counted("recharge-steps", steps.panics(), RESTART_AFTER, move || {
        let steps = steps.clone();
        async move { steps.run(pending()).await }
    });
    for (worker, notices) in
        WORKERS_OF_THE_NOTICES
            .into_iter()
            .zip(recharge_notices(pool.clone(), &kafka, &metrics))
    {
        let notices = Arc::new(notices);
        workers.start_counted(worker, notices.panics(), RESTART_AFTER, move || {
            let notices = notices.clone();
            async move { notices.run(pending()).await }
        });
    }
    let relay = Arc::new(wallet_recharges(pool.clone(), &kafka, &metrics));
    workers.start_counted(
        "wallet-recharges",
        relay.panics(),
        RESTART_AFTER,
        move || {
            let relay = relay.clone();
            async move { relay.run(pending()).await }
        },
    );
    let facts = Arc::new(ledger_facts(pool.clone(), &kafka, &metrics));
    workers.start_counted("ledger-facts", facts.panics(), RESTART_AFTER, move || {
        let facts = facts.clone();
        async move { facts.run(pending()).await }
    });
    let deadlines = Arc::new(recharge_deadlines(pool.clone(), &settings, flow));
    workers.start_counted(
        "recharge-deadlines",
        deadlines.panics(),
        RESTART_AFTER,
        move || {
            let deadlines = deadlines.clone();
            async move { deadlines.run(pending()).await }
        },
    );
    let reconciliations = Arc::new(
        reconciliations(
            &database,
            &settings,
            &metrics,
            &instance(),
            config::count_or("DATABASE_RECONCILIATION_POOL_SIZE", RECONCILIATION_POOL)?,
            RECONCILIATION_TIMING,
        )
        .with_deciding_rounds(decides_payout_rounds),
    );
    let reconciling = reconciliations.clone();
    workers.start("reconcile", RESTART_AFTER, move || {
        reconcile_every(reconciling.clone())
    });
    let bank_balance_gauges = BankBalanceGauges::new(&metrics);
    let balances = Arc::new(bank_balances(
        database.clone(),
        &settings,
        bank_balance_gauges.clone(),
        metrics.clone(),
        BALANCE_TIMING,
    )?);
    start_bank_balance_workers(&workers, &balances, &bank_balance_gauges, &settings);
    let cash_timing = CashTiming::watching(watched_days(
        std::env::var(CASH_STATEMENT_WATCHED_DAYS).ok().as_deref(),
    )?);
    let cash_days = Arc::new(CashDays::new(pool.clone(), cash_timing.watch));
    let cash = cash_pass(pool.clone(), &settings, metrics.clone(), cash_timing)?;
    workers.start("pin-bank-statements", RESTART_AFTER, move || {
        cash.clone().turn_every(LOOK_AT_BANK_STATEMENTS_EVERY)
    });
    let cash_gauges = CashPassGauges::register(&metrics);
    let cash_pool = pool.clone();
    workers.start("watch-bank-statement-pins", RESTART_AFTER, move || {
        cash_gauges
            .clone()
            .read_every(cash_pool.clone(), WATCH_EVERY)
    });
    let gave_up = GaveUpGauges::new(&metrics);
    let watched = pool.clone();
    workers.start("watch-what-gave-up", RESTART_AFTER, move || {
        watch_what_gave_up_every(watched.clone(), gave_up.clone(), WATCH_EVERY)
    });
    let holding = pool.clone();
    workers.start("expire-holds", RESTART_AFTER, move || {
        expire_holds_every(holding.clone(), EXPIRE_HOLDS_EVERY)
    });
    workers.start("forget-ended-recharges", RESTART_AFTER, move || {
        forget_ended_recharges_every(pool.clone(), KEEP_ENDED_RECHARGES, FORGET_EVERY)
    });
    let proving = money.clone();
    workers.start("prove-payout-obligations", RESTART_AFTER, move || {
        let money = proving.clone();
        async move {
            loop {
                match money
                    .prove_the_payouts_recorded_before(PROVE_OBLIGATIONS_AT_ONCE)
                    .await
                {
                    Ok(round) if round.proved + round.unproven > 0 => {
                        tracing::info!(
                            proved = round.proved,
                            unproven = round.unproven,
                            not_read = round.not_read,
                            "Payouts recorded without an obligation were looked at"
                        );
                        continue;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        tracing::warn!(
                            "Could not look at the payouts recorded without an obligation"
                        );
                    }
                }
                sleep(PROVE_OBLIGATIONS_EVERY).await;
            }
        }
    });
    let approving = approvals(money.clone(), &settings, &metrics);
    let swept = approving.clone();
    workers.start("approvals", RESTART_AFTER, move || {
        approvals_every(swept.clone(), APPROVALS_EVERY)
    });
    Ok(App::with_database(
        router(money, approving, &settings)
            .merge(payout_routes(database.clone(), dispatch_grants))
            .merge(web::bank_balance_routes(balances))
            .merge(web::cash_reconciliation_routes(cash_days))
            .merge(web::payout_ledger_lift_routes(reconciliations.clone()))
            .merge(web::reconciliation_routes(reconciliations)),
        metrics,
        database,
    ))
}

pub fn money(
    database: Database,
    settings: &Settings,
    flow: FlowEvents,
    metrics: Metrics,
    steps: Option<Wake>,
) -> Result<Money, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    let flow = Flow::new(flow);
    Ok(MoneyService::new(
        PgMoney::new(
            database.clone(),
            recharge(settings, flow.clone(), database.pool().clone()),
            steps,
        ),
        MembershipService::new(client.clone(), settings.membership.clone()),
        BankingService::new(client, settings.banking.clone()),
        flow,
    ))
}

pub fn bank_balances(
    database: Database,
    settings: &Settings,
    gauges: BankBalanceGauges,
    metrics: Metrics,
    timing: BalanceTiming,
) -> Result<Balances, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    Ok(BankBalances::new(
        PgBalances::new(database, gauges, timing),
        BankingService::new(client, settings.banking.clone()),
    ))
}

pub fn watched_days(set: Option<&str>) -> Result<u32, String> {
    let Some(set) = set.map(str::trim).filter(|set| !set.is_empty()) else {
        return Ok(WATCHED_DAYS);
    };
    set.parse()
        .ok()
        .filter(|days| *days <= MOST_WATCHED_DAYS)
        .ok_or_else(|| {
            format!(
                "{CASH_STATEMENT_WATCHED_DAYS} is {set}, not a whole number of days from 0 to {MOST_WATCHED_DAYS}"
            )
        })
}

pub fn cash_pass(
    pool: PgPool,
    settings: &Settings,
    metrics: Metrics,
    timing: CashTiming,
) -> Result<CashPass, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    Ok(CashPass::new(
        pool,
        StatementReads::new(client, settings.banking.clone()),
        instance(),
        timing,
    ))
}

pub fn start_bank_balance_workers(
    workers: &Workers,
    balances: &Arc<Balances>,
    gauges: &BankBalanceGauges,
    settings: &Settings,
) {
    gauges.comparison_enabled(settings.compares_bank_balances);
    if !settings.compares_bank_balances {
        tracing::warn!(
            "BANK_BALANCE_COMPARISON is false, so this instance neither compares the bank balance, verifies its sums, revises or recounts its days nor repairs its checkpoint"
        );
        return;
    }
    tracing::info!(
        "This instance compares the bank balance, verifies its sums, revises and recounts its days and repairs its checkpoint"
    );
    let comparing = balances.clone();
    workers.start("compare-bank-balance", RESTART_AFTER, move || {
        compare_bank_balance_every(comparing.clone(), COMPARE_BANK_BALANCE_EVERY)
    });
    let verifying = balances.clone();
    workers.start("verify-bank-balance-sums", RESTART_AFTER, move || {
        verify_bank_balance_sums_every(verifying.clone(), LOOK_AT_BANK_BALANCE_SUMS_EVERY)
    });
    let revising = balances.clone();
    workers.start("revise-bank-balance", RESTART_AFTER, move || {
        revise_bank_balance_every(revising.clone(), REVISE_BANK_BALANCE_EVERY)
    });
    let repairing = balances.clone();
    workers.start("repair-bank-balance-checkpoint", RESTART_AFTER, move || {
        repair_bank_balance_checkpoint_every(
            repairing.clone(),
            REPAIR_BANK_BALANCE_CHECKPOINT_EVERY,
        )
    });
    let recounting = balances.clone();
    workers.start("recount-bank-balance", RESTART_AFTER, move || {
        recount_bank_balance_every(recounting.clone(), RECOUNT_BANK_BALANCE_EVERY)
    });
}

pub async fn recount_bank_balance_every(balances: Arc<Balances>, every: Duration) {
    loop {
        if balances.recount_days().await.is_err() {
            tracing::warn!("Could not recount the days of the bank balance");
        }
        sleep(every).await;
    }
}

pub async fn repair_bank_balance_checkpoint_every(balances: Arc<Balances>, every: Duration) {
    loop {
        if balances.repair().await.is_err() {
            tracing::warn!("Could not repair the checkpoint of the bank balance");
        }
        sleep(every).await;
    }
}

pub async fn revise_bank_balance_every(balances: Arc<Balances>, every: Duration) {
    loop {
        balances.revise().await;
        sleep(every).await;
    }
}

pub async fn compare_bank_balance_every(balances: Arc<Balances>, every: Duration) {
    loop {
        if balances.compare_due_days().await.is_err() {
            tracing::warn!("Could not compare the balance of the bank with the ledger");
        }
        sleep(every).await;
    }
}

pub async fn verify_bank_balance_sums_every(balances: Arc<Balances>, every: Duration) {
    let mut when = VerifyWhen::Now;
    loop {
        let run = balances.verify_sums(when).await;
        if run.is_err() {
            tracing::warn!("Could not verify the sums the comparison of the bank balance keeps");
        }
        when = when.after(&run);
        sleep(every).await;
    }
}

pub fn recharge_steps(
    pool: PgPool,
    settings: &Settings,
    flow: FlowEvents,
    metrics: Metrics,
    retries: DispatcherConfig,
) -> Result<Dispatcher<Calls>, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics, settings.request_timeout)?;
    let calls = Calls::new(
        pool.clone(),
        recharge(settings, Flow::new(flow), pool.clone()),
        MembershipService::new(client.clone(), settings.membership.clone()),
        BankingService::new(client, settings.banking.clone()),
    );
    let steps = Dispatcher::new(pool, calls, retries);
    #[cfg(feature = "failpoints")]
    let steps = steps.with_failpoints(settings.failpoints.clone());
    Ok(steps)
}

fn recharge(settings: &Settings, flow: Flow, defects: PgPool) -> Recharge {
    let recharge = Recharge::new(settings.recharge, flow, defects);
    #[cfg(feature = "failpoints")]
    let recharge = recharge.with_failpoints(settings.failpoints.clone());
    recharge
}

fn several_steps_at_once() -> DispatcherConfig {
    let mut config = DispatcherConfig::default();
    config.concurrency = STEPS_AT_ONCE;
    config
}

fn deadlines_of(settings: &Settings) -> WorkerConfig {
    let mut config = WorkerConfig::default();
    config.max_attempts = settings.deadline_attempts;
    config.backoff = Backoff::new(Duration::from_secs(1), SWEEP_EVERY);
    config
}

pub fn recharge_deadlines(
    pool: PgPool,
    settings: &Settings,
    flow: FlowEvents,
) -> DeadlineWorker<Timeouts<Recharge>> {
    DeadlineWorker::new(
        pool.clone(),
        Timeouts::new(recharge(settings, Flow::new(flow), pool)),
        deadlines_of(settings),
    )
}

fn notices_of_a_read() -> RunnerConfig {
    let mut config = RunnerConfig::default();
    config.batch = NOTICES_OF_A_READ;
    config
}

pub fn recharge_notices(
    pool: PgPool,
    bootstrap_servers: &str,
    metrics: &Metrics,
) -> Vec<Runner<RechargeNotices>> {
    Part::every(WORKERS_OF_THE_NOTICES.len() as u32)
        .into_iter()
        .map(|part| {
            Runner::of_part(
                pool.clone(),
                NOTICES,
                part,
                RechargeNotices::new(bootstrap_servers, metrics),
                notices_of_a_read(),
            )
        })
        .collect()
}

pub fn wallet_recharges(
    pool: PgPool,
    bootstrap_servers: &str,
    metrics: &Metrics,
) -> Dispatcher<WalletRecharges> {
    Dispatcher::new(
        pool,
        WalletRecharges::new(bootstrap_servers, metrics),
        several_steps_at_once(),
    )
}

pub fn ledger_facts(
    pool: PgPool,
    bootstrap_servers: &str,
    metrics: &Metrics,
) -> Dispatcher<LedgerFacts> {
    Dispatcher::new(
        pool,
        LedgerFacts::new(bootstrap_servers, metrics),
        several_steps_at_once(),
    )
}

pub fn payout_routes(database: Database, dispatch_grants: bool) -> Router {
    let routes = web::movement_routes(database.clone());
    if dispatch_grants {
        routes.merge(web::dispatch_routes(database))
    } else {
        routes
    }
}

pub fn router(
    money: Arc<Money>,
    approvals: Arc<Approvals<MoneyCarry>>,
    settings: &Settings,
) -> Router {
    let alone = PgAloneBook::new(money.store().pool().clone());
    let defects = money.store().pool().clone();
    let tiers = settings.tiers;
    web::routes(money.clone())
        .merge(web::top_up_routes(Arc::new(web::TopUps {
            money: money.clone(),
            open: settings.top_ups_open,
        })))
        .merge(web::hold_routes(Arc::new(web::Holds {
            pool: money.store().pool().clone(),
            open: settings.holds_open,
        })))
        .merge(web::payout_control_routes(money.store().pool().clone()))
        .merge(web::payment_routes(money.store().pool().clone()))
        .merge(jaypay_common::approval_book::routes(
            "/money",
            approvals.clone(),
        ))
        .merge(web::staff_routes(Arc::new(StaffActions {
            money,
            approvals,
            tiers,
            alone,
        })))
        .layer(axum::middleware::from_fn_with_state(
            defects,
            web::note_entries_not_posted,
        ))
}

pub fn approvals(
    money: Arc<Money>,
    settings: &Settings,
    metrics: &Metrics,
) -> Arc<Approvals<MoneyCarry>> {
    Arc::new(Approvals {
        book: ApprovalBook::new(money.store().pool().clone()),
        carry: Arc::new(MoneyCarry {
            pool: money.store().pool().clone(),
            money,
            #[cfg(feature = "failpoints")]
            failpoints: settings.failpoints.clone(),
        }),
        gauges: ApprovalGauges::new(metrics),
        waits_at_most: settings.approval_waits_at_most,
    })
}

pub async fn approvals_every(approvals: Arc<Approvals<MoneyCarry>>, every: Duration) {
    loop {
        if let Err(error) = approvals.sweep().await {
            tracing::warn!(%error, "Could not sweep the actions of staff that wait for approval");
        }
        sleep(every).await;
    }
}

pub async fn watch_what_gave_up_every(pool: PgPool, gauges: GaveUpGauges, every: Duration) {
    loop {
        if let Err(failure) = gauges.read(&pool).await {
            tracing::warn!(error = %failure, "Could not read what the automatic recovery gave up");
        }
        sleep(every).await;
    }
}

fn instance() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub fn reconciliations(
    database: &Database,
    settings: &Settings,
    metrics: &Metrics,
    instance: &str,
    pool_size: u32,
    timing: ReconciliationTiming,
) -> Reconciliations {
    let store = PgReconciliations::new(
        database.pool().clone(),
        reconciliation_pool(database, pool_size),
        instance,
        LedgerGauges::new(metrics),
        ReconciliationMetrics::new(metrics),
    );
    #[cfg(feature = "failpoints")]
    return Reconciliations::new(store.with_failpoints(settings.failpoints.clone()), timing)
        .with_failpoints(settings.failpoints.clone());
    #[cfg(not(feature = "failpoints"))]
    {
        let _ = settings;
        Reconciliations::new(store, timing)
    }
}

const SLOT_WAKES_AFTER_ITS_START_AT_MOST: Duration = Duration::from_secs(5);
const PROVE_OBLIGATIONS_AT_ONCE: i64 = 200;
const PROVE_OBLIGATIONS_EVERY: Duration = Duration::from_secs(60);

pub fn until_the_next_slot(every: Duration, now: Duration) -> Duration {
    let every_millis = every.as_millis().max(1);
    let to_the_start = every_millis - now.as_millis() % every_millis;
    let past_the_start = (every / 10).min(SLOT_WAKES_AFTER_ITS_START_AT_MOST);
    Duration::from_millis(u64::try_from(to_the_start).unwrap_or(0)) + past_the_start
}

pub async fn reconcile_every(reconciliations: Arc<Reconciliations>) {
    let every = reconciliations.timing().every;
    loop {
        if reconciliations.run_slot().await.is_err() {
            tracing::warn!("Could not run the scheduled reconciliation of the ledger");
        }
        if reconciliations.recount().await.is_err() {
            tracing::warn!("Could not read the latest reconciliation of the ledger for its gauges");
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        sleep(until_the_next_slot(every, now)).await;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoldsExpired {
    pub expired: u64,
    pub not_expired: u64,
}

pub async fn expire_holds_past_their_time(pool: &PgPool) -> Result<HoldsExpired, sqlx::Error> {
    let mut round = HoldsExpired::default();
    let mut after = None;
    loop {
        let mut transaction = pool.begin().await?;
        let Some(due) =
            adapter::holds::next_past_its_time(&mut transaction, after.as_ref()).await?
        else {
            return Ok(round);
        };
        let ended = match adapter::holds::expire(&mut transaction, NAME, &due.hold_key).await {
            Ok(_) => transaction.commit().await,
            Err(error) => Err(error),
        };
        match ended {
            Ok(()) => {
                tracing::info!(hold_key = %due.hold_key, "Expired a hold past its time");
                round.expired += 1;
            }
            Err(error) => {
                tracing::warn!(
                    hold_key = %due.hold_key,
                    %error,
                    "Could not expire a hold past its time, which stays open"
                );
                round.not_expired += 1;
            }
        }
        after = Some(due);
    }
}

pub async fn expire_holds_every(pool: PgPool, every: Duration) {
    loop {
        if let Err(error) = expire_holds_past_their_time(&pool).await {
            tracing::warn!(%error, "Could not expire the holds past their time");
        }
        sleep(every).await;
    }
}

pub async fn forget_ended_recharges(
    pool: &PgPool,
    older_than: Duration,
) -> Result<u64, outlast::saga::Error> {
    let mut conn = pool.acquire().await?;
    let mut forgotten = 0;
    loop {
        let deleted = forget_ended::<Recharge>(&mut conn, older_than, FORGET_AT_ONCE).await?;
        if deleted == 0 {
            return Ok(forgotten);
        }
        forgotten += deleted;
    }
}

pub async fn forget_ended_recharges_every(pool: PgPool, older_than: Duration, every: Duration) {
    loop {
        match forget_ended_recharges(&pool, older_than).await {
            Ok(0) => {}
            Ok(forgotten) => {
                tracing::info!(
                    forgotten,
                    "Deleted the rows of recharges that ended long ago"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "Could not delete the rows of recharges that ended long ago");
            }
        }
        sleep(every).await;
    }
}
