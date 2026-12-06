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
    pub const VOID_BEFORE_CALL: &str = "void-before-call";
    pub const VOID_AFTER_CALL: &str = "void-after-call";
    pub const REVIEW_BEFORE_COMMIT: &str = "review-before-commit";
    pub const REVIEW_AFTER_COMMIT: &str = "review-after-commit";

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

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::{Gauge, Metrics},
    server::App,
};
use tokio::time::sleep;

use crate::{
    adapter::{
        banking::BankingService,
        flow::Flow,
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
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
};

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
    let neighbours = Neighbours::from_env()?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let remittances = Arc::new(remittances(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        SWEEP,
    )?);
    tokio::spawn(sweep_every(
        remittances.clone(),
        metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP),
        SWEEP_EVERY,
    ));
    Ok(App::with_database(
        router(remittances, AMOUNT_MAX),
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
    let client = HttpClient::new(NAME, metrics, REQUEST_TIMEOUT)?;
    Ok(RemittanceService::new(
        PgRemittances::new(database),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client.clone(), neighbours.money),
        BankingService::new(client, neighbours.banking),
        Flow::new(flow, NAME),
        sweep,
    ))
}

pub fn router(remittances: Arc<Remittances>, amount_max: i64) -> Router {
    web::routes(remittances, amount_max)
}

pub async fn sweep_once(remittances: &Remittances, given_up: &Gauge) {
    let _ = remittances.sweep().await;
    if let Ok(count) = remittances.given_up().await {
        given_up.set(count);
    }
}

async fn sweep_every(remittances: Arc<Remittances>, given_up: Gauge, every: Duration) {
    loop {
        sweep_once(&remittances, &given_up).await;
        sleep(every).await;
    }
}
