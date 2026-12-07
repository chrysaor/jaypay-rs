#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($payments:expr, $name:ident) => {
        fail_parallel::fail_point!($payments.failpoints.clone(), $crate::failpoints::$name)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($payments:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    pub const PAYMENT_BEFORE_CLAIM: &str = "payment-before-claim";
    pub const PAYMENT_AFTER_CLAIM: &str = "payment-after-claim";
    pub const PAYMENT_BEFORE_DEBIT: &str = "payment-before-debit";
    pub const PAYMENT_AFTER_DEBIT: &str = "payment-after-debit";
    pub const PAYMENT_BEFORE_CONCLUDE: &str = "payment-before-conclude";
    pub const PAYMENT_AFTER_CONCLUDE: &str = "payment-after-conclude";
    pub const SWEEP_BEFORE_PICK: &str = "sweep-before-pick";
    pub const SWEEP_AFTER_PICK: &str = "sweep-after-pick";
    pub const REVIEW_BEFORE_NOTE: &str = "review-before-note";
    pub const REVIEW_AFTER_NOTE: &str = "review-after-note";
    pub const SETTLEMENT_BEFORE_RECONCILIATION: &str = "settlement-before-reconciliation";
    pub const SETTLEMENT_AFTER_RECONCILIATION: &str = "settlement-after-reconciliation";
    pub const SETTLEMENT_BEFORE_STOP: &str = "settlement-before-stop";
    pub const SETTLEMENT_AFTER_STOP: &str = "settlement-after-stop";
    pub const SETTLEMENT_BEFORE_ACCOUNT: &str = "settlement-before-account";
    pub const SETTLEMENT_AFTER_ACCOUNT: &str = "settlement-after-account";
    pub const SETTLEMENT_BEFORE_RECORD: &str = "settlement-before-record";
    pub const SETTLEMENT_AFTER_RECORD: &str = "settlement-after-record";
    pub const SETTLEMENT_BEFORE_ATTEMPT: &str = "settlement-before-attempt";
    pub const SETTLEMENT_AFTER_ATTEMPT: &str = "settlement-after-attempt";
    pub const SETTLEMENT_BEFORE_TRANSFER: &str = "settlement-before-transfer";
    pub const SETTLEMENT_AFTER_TRANSFER: &str = "settlement-after-transfer";
    pub const SETTLEMENT_BEFORE_ANSWER: &str = "settlement-before-answer";
    pub const SETTLEMENT_AFTER_ANSWER: &str = "settlement-after-answer";
    pub const SETTLEMENT_BEFORE_CONFIRM: &str = "settlement-before-confirm";
    pub const SETTLEMENT_AFTER_CONFIRM: &str = "settlement-after-confirm";
    pub const SETTLEMENT_BEFORE_SETTLE: &str = "settlement-before-settle";
    pub const SETTLEMENT_AFTER_SETTLE: &str = "settlement-after-settle";
    pub const SETTLEMENT_BEFORE_INQUIRY: &str = "settlement-before-inquiry";
    pub const SETTLEMENT_AFTER_INQUIRY: &str = "settlement-after-inquiry";
    pub const SETTLEMENT_BEFORE_VOID: &str = "settlement-before-void";
    pub const SETTLEMENT_AFTER_VOID: &str = "settlement-after-void";
    pub const SETTLEMENT_BEFORE_CLOSE_BY_HAND: &str = "settlement-before-close-by-hand";
    pub const SETTLEMENT_AFTER_CLOSE_BY_HAND: &str = "settlement-after-close-by-hand";
    pub const ASK_BEFORE_NOTE: &str = "ask-before-note";
    pub const ASK_AFTER_NOTE: &str = "ask-after-note";
    pub const ACTION_BEFORE_NOTE: &str = "action-before-note";
    pub const ACTION_AFTER_NOTE: &str = "action-after-note";

    pub const OF_A_REQUEST: &[&str] = &[
        PAYMENT_BEFORE_CLAIM,
        PAYMENT_AFTER_CLAIM,
        PAYMENT_BEFORE_DEBIT,
        PAYMENT_AFTER_DEBIT,
        PAYMENT_BEFORE_CONCLUDE,
        PAYMENT_AFTER_CONCLUDE,
    ];
    pub const OF_A_SWEEP: &[&str] = &[
        SWEEP_BEFORE_PICK,
        SWEEP_AFTER_PICK,
        PAYMENT_BEFORE_DEBIT,
        PAYMENT_AFTER_DEBIT,
        PAYMENT_BEFORE_CONCLUDE,
        PAYMENT_AFTER_CONCLUDE,
    ];
    pub const OF_A_REVIEW_RETRY: &[&str] = &[
        REVIEW_BEFORE_NOTE,
        REVIEW_AFTER_NOTE,
        PAYMENT_BEFORE_DEBIT,
        PAYMENT_AFTER_DEBIT,
        PAYMENT_BEFORE_CONCLUDE,
        PAYMENT_AFTER_CONCLUDE,
    ];
    pub const OF_A_PAYOUT_STOP: &[&str] = &[SETTLEMENT_BEFORE_STOP, SETTLEMENT_AFTER_STOP];
    pub const OF_AN_ASK: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        ASK_BEFORE_NOTE,
        ASK_AFTER_NOTE,
        SETTLEMENT_BEFORE_INQUIRY,
        SETTLEMENT_AFTER_INQUIRY,
        SETTLEMENT_BEFORE_ANSWER,
        SETTLEMENT_AFTER_ANSWER,
        SETTLEMENT_BEFORE_CONFIRM,
        SETTLEMENT_AFTER_CONFIRM,
        SETTLEMENT_BEFORE_SETTLE,
        SETTLEMENT_AFTER_SETTLE,
    ];
    pub const OF_AN_INQUIRY: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        SETTLEMENT_BEFORE_ACCOUNT,
        SETTLEMENT_AFTER_ACCOUNT,
        SETTLEMENT_BEFORE_RECORD,
        SETTLEMENT_AFTER_RECORD,
        SETTLEMENT_BEFORE_INQUIRY,
        SETTLEMENT_AFTER_INQUIRY,
        SETTLEMENT_BEFORE_ANSWER,
        SETTLEMENT_AFTER_ANSWER,
        SETTLEMENT_BEFORE_CONFIRM,
        SETTLEMENT_AFTER_CONFIRM,
        SETTLEMENT_BEFORE_SETTLE,
        SETTLEMENT_AFTER_SETTLE,
    ];
    pub const OF_A_NEW_ATTEMPT: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        ACTION_BEFORE_NOTE,
        ACTION_AFTER_NOTE,
        SETTLEMENT_BEFORE_TRANSFER,
        SETTLEMENT_AFTER_TRANSFER,
        SETTLEMENT_BEFORE_ANSWER,
        SETTLEMENT_AFTER_ANSWER,
        SETTLEMENT_BEFORE_CONFIRM,
        SETTLEMENT_AFTER_CONFIRM,
        SETTLEMENT_BEFORE_SETTLE,
        SETTLEMENT_AFTER_SETTLE,
    ];
    pub const OF_A_CLOSE_AS_NOT_PAID: &[&str] = &[
        SETTLEMENT_BEFORE_INQUIRY,
        SETTLEMENT_AFTER_INQUIRY,
        SETTLEMENT_BEFORE_VOID,
        SETTLEMENT_AFTER_VOID,
        SETTLEMENT_BEFORE_CLOSE_BY_HAND,
        SETTLEMENT_AFTER_CLOSE_BY_HAND,
        ACTION_BEFORE_NOTE,
        ACTION_AFTER_NOTE,
    ];
    pub const OF_A_SETTLEMENT: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        SETTLEMENT_BEFORE_ACCOUNT,
        SETTLEMENT_AFTER_ACCOUNT,
        SETTLEMENT_BEFORE_RECORD,
        SETTLEMENT_AFTER_RECORD,
        SETTLEMENT_BEFORE_ATTEMPT,
        SETTLEMENT_AFTER_ATTEMPT,
        SETTLEMENT_BEFORE_TRANSFER,
        SETTLEMENT_AFTER_TRANSFER,
        SETTLEMENT_BEFORE_ANSWER,
        SETTLEMENT_AFTER_ANSWER,
        SETTLEMENT_BEFORE_CONFIRM,
        SETTLEMENT_AFTER_CONFIRM,
        SETTLEMENT_BEFORE_SETTLE,
        SETTLEMENT_AFTER_SETTLE,
    ];
}

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::{Gauge, Metrics},
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use tokio::time::sleep;
use tracing::{error, warn};

use crate::{
    adapter::{
        banking::BankingService,
        flow::Flow,
        membership::MembershipService,
        metrics::{MerchantReconciliationGauges, UnpaidGauges},
        money::MoneyService,
        persistence::{PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP, PgStore, migrations},
        web,
    },
    application::{
        PaymentService, PaymentUseCases, PayoutPolicy, Rules, RunStopped, ScheduledReconciliation,
        SweepPolicy,
    },
    domain::{FeeRate, ReconcileEvery},
};

pub const NAME: &str = "payment-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const FEE_RATE_BASIS_POINTS: i64 = 300;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_payment_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished payments that the sweep tried as often as it may and no longer tries";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const SETTLE_EVERY: Duration = Duration::from_secs(30);
pub const MERCHANT_RECONCILE_EVERY: &str = "PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS";
pub const MERCHANT_RECONCILE_EVERY_SECONDS: i64 = 3600;
pub const MERCHANT_RECONCILE_DUE_CHECK_EVERY: Duration = Duration::from_secs(30);
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
};

pub const PROCESSING_ALERT_SECONDS: &str = "PAYOUT_PROCESSING_ALERT_SECONDS";
pub const UNANSWERED_REVIEW_SECONDS: &str = "PAYOUT_UNANSWERED_REVIEW_SECONDS";
const LONGEST_SECONDS: u64 = 604_800;

pub type Payments = PaymentService<PgStore, MembershipService, MoneyService, BankingService, Flow>;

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

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub payouts: PayoutPolicy,
    pub request_timeout: Duration,
    pub merchant_reconcile_every: ReconcileEvery,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            fee_rate: FeeRate::new(FEE_RATE_BASIS_POINTS).expect("300 basis points is a fee rate"),
            sweep: SWEEP,
            payouts: PayoutPolicy::default(),
            request_timeout: REQUEST_TIMEOUT,
            merchant_reconcile_every: ReconcileEvery::of_seconds(MERCHANT_RECONCILE_EVERY_SECONDS)
                .expect("an hour is a schedule of the reconciliation of each merchant"),
        }
    }
}

fn seconds(name: &str, set: Option<&str>, unset: Duration) -> Result<Duration, String> {
    let Some(set) = set else {
        return Ok(unset);
    };
    match set.parse::<u64>() {
        Ok(seconds) if (1..=LONGEST_SECONDS).contains(&seconds) => Ok(Duration::from_secs(seconds)),
        _ => Err(format!(
            "{name} is {set}, not a whole number of seconds from 1 to {LONGEST_SECONDS}"
        )),
    }
}

pub fn payout_policy(
    processing_alert: Option<&str>,
    unanswered_review: Option<&str>,
) -> Result<PayoutPolicy, String> {
    let unset = PayoutPolicy::default();
    Ok(PayoutPolicy {
        processing_alert: seconds(
            PROCESSING_ALERT_SECONDS,
            processing_alert,
            unset.processing_alert,
        )?,
        review_after: seconds(
            UNANSWERED_REVIEW_SECONDS,
            unanswered_review,
            unset.review_after,
        )?,
    })
}

pub fn merchant_reconcile_every(value: &str) -> Option<ReconcileEvery> {
    value
        .parse::<i64>()
        .ok()
        .and_then(ReconcileEvery::of_seconds)
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let neighbours = Neighbours::from_env()?;
    let payouts = payout_policy(
        std::env::var(PROCESSING_ALERT_SECONDS).ok().as_deref(),
        std::env::var(UNANSWERED_REVIEW_SECONDS).ok().as_deref(),
    )?;
    let reconcile_every = merchant_reconcile_every(&config::required(MERCHANT_RECONCILE_EVERY)?)
        .ok_or_else(|| {
            format!(
                "{MERCHANT_RECONCILE_EVERY} must be a whole number of seconds from {} to {}",
                ReconcileEvery::SHORTEST_SECONDS,
                ReconcileEvery::LONGEST_SECONDS
            )
        })?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let payments = Arc::new(payments(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        Policy {
            payouts,
            merchant_reconcile_every: reconcile_every,
            ..Policy::default()
        },
    )?);
    run_in_background(&payments, &metrics, BACKGROUND);
    Ok(App::with_database(
        router(payments, AMOUNT_MAX),
        metrics,
        database,
    ))
}

pub fn payments(
    database: Database,
    neighbours: Neighbours,
    flow: FlowEvents,
    metrics: Metrics,
    policy: Policy,
) -> Result<Payments, reqwest::Error> {
    let payouts_stopped = metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP);
    let unpaid = UnpaidGauges::new(&metrics);
    let reconciliation = MerchantReconciliationGauges::new(&metrics);
    let client = HttpClient::new(NAME, metrics, policy.request_timeout)?;
    Ok(PaymentService::new(
        PgStore::new(database, payouts_stopped, unpaid, reconciliation),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client.clone(), neighbours.money),
        BankingService::new(client, neighbours.banking),
        Flow::new(flow, NAME),
        Rules {
            fee_rate: policy.fee_rate,
            sweep: policy.sweep,
            reconcile_every: policy.merchant_reconcile_every,
        },
    )
    .with_payouts(policy.payouts))
}

pub fn router(payments: Arc<Payments>, amount_max: i64) -> Router {
    web::routes(payments, amount_max)
}

pub async fn sweep_once(payments: &Payments, given_up: &Gauge) {
    let _ = payments.sweep().await;
    if let Ok(count) = payments.given_up().await {
        given_up.set(count);
    }
}

pub struct Background {
    pub sweep_every: Duration,
    pub settle_every: Duration,
    pub merchant_reconcile_check_every: Duration,
    pub restart_after: Duration,
}

pub const BACKGROUND: Background = Background {
    sweep_every: SWEEP_EVERY,
    settle_every: SETTLE_EVERY,
    merchant_reconcile_check_every: MERCHANT_RECONCILE_DUE_CHECK_EVERY,
    restart_after: RESTART_AFTER,
};

pub fn run_in_background(payments: &Arc<Payments>, metrics: &Metrics, background: Background) {
    let workers = Workers::new(metrics);
    let given_up = metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP);
    let sweeping = payments.clone();
    workers.start("sweep", background.restart_after, move || {
        sweep_every(sweeping.clone(), given_up.clone(), background.sweep_every)
    });
    let settling = payments.clone();
    workers.start("settle", background.restart_after, move || {
        settle_every(settling.clone(), background.settle_every)
    });
    let reconciling = payments.clone();
    workers.start("reconcile-merchants", background.restart_after, move || {
        reconcile_merchants_on_schedule(
            reconciling.clone(),
            background.merchant_reconcile_check_every,
        )
    });
}

async fn sweep_every(payments: Arc<Payments>, given_up: Gauge, every: Duration) {
    loop {
        sweep_once(&payments, &given_up).await;
        sleep(every).await;
    }
}

pub async fn settle_once(payments: &Payments) {
    if let Err(RunStopped::BankNotAnswered) = payments.settle_paid_payments().await {
        error!(
            "Settlement stopped this run, because banking-service did not answer about the account of a merchant"
        );
    }
    let _ = payments.unpaid().await;
}

async fn settle_every(payments: Arc<Payments>, every: Duration) {
    loop {
        settle_once(&payments).await;
        sleep(every).await;
    }
}

pub async fn reconcile_merchants_once(payments: &Payments) {
    match payments.reconcile_merchants_when_due().await {
        Ok(ScheduledReconciliation::NotDue | ScheduledReconciliation::Reconciled) => {}
        Ok(ScheduledReconciliation::LedgerNotRead) => warn!(
            "The payments of each merchant were not reconciled in this run, because money-service did not answer the ledger of each merchant"
        ),
        Err(_) => warn!(
            "The payments of each merchant were not reconciled in this run, because the payment store failed"
        ),
    }
}

async fn reconcile_merchants_on_schedule(payments: Arc<Payments>, check_every: Duration) {
    loop {
        reconcile_merchants_once(&payments).await;
        sleep(check_every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payout_is_flagged_after_an_hour_of_processing_and_needs_review_after_an_hour_without_an_answer_when_nothing_is_set()
     {
        let policy = payout_policy(None, None).unwrap();

        assert_eq!(policy.processing_alert, Duration::from_secs(3600));
        assert_eq!(policy.review_after, Duration::from_secs(3600));
    }

    #[test]
    fn the_payout_timings_are_read_as_whole_seconds_up_to_a_week() {
        let policy = payout_policy(Some("600"), Some("604800")).unwrap();

        assert_eq!(policy.processing_alert, Duration::from_secs(600));
        assert_eq!(policy.review_after, Duration::from_secs(604_800));
        for wrong in ["0", "604801", "1.5", "an hour", ""] {
            assert_eq!(
                payout_policy(None, Some(wrong)).unwrap_err(),
                format!(
                    "PAYOUT_UNANSWERED_REVIEW_SECONDS is {wrong}, not a whole number of seconds from 1 to 604800"
                )
            );
        }
    }
}
