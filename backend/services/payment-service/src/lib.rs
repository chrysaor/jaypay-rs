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
    pub const REVIEW_BEFORE_VOID: &str = "review-before-void";
    pub const SETTLEMENT_BEFORE_RECONCILIATION: &str = "settlement-before-reconciliation";
    pub const SETTLEMENT_AFTER_RECONCILIATION: &str = "settlement-after-reconciliation";
    pub const SETTLEMENT_BEFORE_PERMIT_TO_RECORD: &str = "settlement-before-permit-to-record";
    pub const SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND: &str = "settlement-before-control-of-the-send";
    pub const SETTLEMENT_BEFORE_RECORD: &str = "settlement-before-record";
    pub const SETTLEMENT_AFTER_RECORD: &str = "settlement-after-record";
    pub const SETTLEMENT_BEFORE_RETURNS_TOLD: &str = "settlement-before-returns-told";
    pub const SETTLEMENT_AFTER_RETURNS_TOLD: &str = "settlement-after-returns-told";
    pub const BATCH_AFTER_QUOTE: &str = "batch-after-quote";
    pub const BATCH_AFTER_RECORDED_PAGE: &str = "batch-after-recorded-page";
    pub const BATCH_BEFORE_MAKE: &str = "batch-before-make";
    pub const BATCH_AFTER_MAKE: &str = "batch-after-make";
    pub const BATCH_AFTER_KEEP: &str = "batch-after-keep";
    pub const BATCH_AFTER_LINK: &str = "batch-after-link";
    pub const BATCH_AFTER_LINKED_PAGE: &str = "batch-after-linked-page";
    pub const BATCH_BEFORE_SEND: &str = "batch-before-send";
    pub const BATCH_AFTER_SEND: &str = "batch-after-send";
    pub const BATCH_BEFORE_CONCLUDE: &str = "batch-before-conclude";
    pub const BATCH_AFTER_CONCLUDE: &str = "batch-after-conclude";
    pub const BATCH_AFTER_SETTLED_PAGE: &str = "batch-after-settled-page";
    pub const REFUND_BEFORE_ASK: &str = "refund-before-ask";
    pub const REFUND_AFTER_ASK: &str = "refund-after-ask";
    pub const REFUND_BEFORE_LEDGER: &str = "refund-before-ledger";
    pub const REFUND_AFTER_LEDGER: &str = "refund-after-ledger";
    pub const REFUND_BEFORE_CONCLUDE: &str = "refund-before-conclude";
    pub const REFUND_AFTER_CONCLUDE: &str = "refund-after-conclude";
    pub const REFUND_SWEEP_BEFORE_PICK: &str = "refund-sweep-before-pick";
    pub const REFUND_SWEEP_AFTER_PICK: &str = "refund-sweep-after-pick";
    pub const REFUND_BEFORE_STAFF: &str = "refund-before-staff";
    pub const REFUND_AFTER_STAFF: &str = "refund-after-staff";
    pub const WEBHOOK_BEFORE_SEND: &str = "webhook-before-send";
    pub const WEBHOOK_AFTER_SEND: &str = "webhook-after-send";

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
    pub const OF_A_REFUND: &[&str] = &[
        REFUND_BEFORE_ASK,
        REFUND_AFTER_ASK,
        REFUND_BEFORE_LEDGER,
        REFUND_AFTER_LEDGER,
        REFUND_BEFORE_CONCLUDE,
        REFUND_AFTER_CONCLUDE,
    ];
    pub const OF_A_REFUND_SWEEP: &[&str] = &[
        REFUND_SWEEP_BEFORE_PICK,
        REFUND_SWEEP_AFTER_PICK,
        REFUND_BEFORE_LEDGER,
        REFUND_AFTER_LEDGER,
        REFUND_BEFORE_CONCLUDE,
        REFUND_AFTER_CONCLUDE,
    ];
    pub const OF_A_BATCH: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        BATCH_AFTER_QUOTE,
        SETTLEMENT_BEFORE_PERMIT_TO_RECORD,
        SETTLEMENT_BEFORE_RECORD,
        SETTLEMENT_AFTER_RECORD,
        BATCH_AFTER_RECORDED_PAGE,
        BATCH_BEFORE_MAKE,
        BATCH_AFTER_MAKE,
        BATCH_AFTER_KEEP,
        BATCH_AFTER_LINKED_PAGE,
        BATCH_AFTER_LINK,
        SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND,
        BATCH_BEFORE_SEND,
        BATCH_AFTER_SEND,
        SETTLEMENT_BEFORE_RETURNS_TOLD,
        SETTLEMENT_AFTER_RETURNS_TOLD,
        BATCH_BEFORE_CONCLUDE,
        BATCH_AFTER_CONCLUDE,
        BATCH_AFTER_SETTLED_PAGE,
    ];
}

use std::{error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval_book::{ApprovalBook, ApprovalGauges, Approvals},
    business_zone, config,
    database::{Database, NotMigrated},
    flow::FlowEvents,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    jobs,
    metrics::{Gauge, Metrics},
    server::App,
    workers::{RESTART_AFTER, Workers},
};
use outlast::outbox::{Dispatcher, DispatcherConfig};
use tokio::{sync::Semaphore, time::sleep};
use tracing::{error, warn};

use crate::{
    adapter::{
        approvals::NoPayoutIsInReview,
        banking::BankingService,
        batch_payouts::{BatchPayouts, Pace},
        encryption::Aes,
        first_payout_account_named::FirstPayoutAccountNamed,
        first_payout_accounts::FirstPayoutAccounts,
        flow::Flow,
        ledger::Ledger,
        ledger_findings::LedgerFindings,
        ledger_pass::{self, LOOK_FOR_THE_PASS_EVERY, LedgerPass, PassGauges, PassTiming},
        membership::MembershipService,
        metrics::{MerchantReconciliationGauges, PublicIdGauges, SettlementRuns, UnpaidGauges},
        money::MoneyService,
        payout_account_preview::PayoutAccountPreview,
        payout_account_seed::PayoutAccountSeed,
        persistence::{
            PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP, PgStore, PublicIdFill, WebhookFanOut, migrations,
        },
        reports::{self, CopyGauges, ReadModel},
        scheduled::Scheduled,
        web,
        webhook::HttpWebhookSender,
    },
    application::{
        PaymentService, PayoutPolicy, Rules, ScheduledReconciliation, SettlementRules,
        SettlementService, SettlementUseCases, StoreFailed, SweepPolicy,
    },
    domain::{
        FeeRate, LeftBeforeTheHandover, NEGATIVE_BALANCE_OVERDUE_AFTER, PayoutAuthorityNow,
        REFUND_LIMIT, REFUND_SENT_BEFORE_THE_TURN, REFUND_WINDOW_DAYS, REFUNDS_SENT_BEFORE_LISTED,
        ReconcileEvery, RefundPolicy, webhook::WebhookPolicy,
    },
};

pub const NAME: &str = "payment-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const FEE_RATE_BASIS_POINTS: i64 = 300;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_payment_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished payments that the sweep tried as often as it may and no longer tries";
pub const PAID_DESPITE_CLOSE: &str = "jaypay_payment_paid_despite_close";
pub const PAID_DESPITE_CLOSE_HELP: &str = "Payments that were paid although a staff member had started to close them, and that nobody refunded in full or acknowledged";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const APPROVAL_WAITS_AT_MOST_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const WATCH_UNPAID_EVERY: Duration = Duration::from_secs(30);

pub const WATCH_THE_PAYOUT_STOPS_EVERY: Duration = Duration::from_secs(30);
pub const LOOK_FOR_THE_BATCHES_EVERY: Duration = Duration::from_secs(10);
pub const PUBLIC_ID_FILL_EVERY: Duration = Duration::from_secs(1);
pub const PUBLIC_ID_FILL_BATCH: i64 = 500;
pub const MERCHANT_RECONCILE_EVERY: &str = "PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS";
pub const MERCHANT_RECONCILE_EVERY_SECONDS: i64 = 3600;
pub const MERCHANT_RECONCILE_DUE_CHECK_EVERY: Duration = Duration::from_secs(30);
pub const HANDOVER_OF_THE_RELEASE_BEFORE: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md";
pub const LAST_MIGRATION_OF_0_23_0: i64 = 84;
pub const NOT_UPGRADED_THROUGH_0_23_0: &str = "NOT_UPGRADED_THROUGH_0_23_0";
pub const OLD_PAYOUTS_BEFORE_THIS_RELEASE: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/old-payouts-before-0-23-0.md";
pub const REFUND_WINDOW: &str = "PAYMENT_REFUND_WINDOW_DAYS";
pub const REFUND_LIMIT_PER_PAYMENT: &str = "PAYMENT_REFUND_LIMIT_PER_PAYMENT";
pub const NEGATIVE_BALANCE_OVERDUE: &str = "PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS";
pub const NEGATIVE_BALANCE_OVERDUE_LIMITS: std::ops::RangeInclusive<u64> = 60..=31_536_000;
pub const BALANCES_NEGATIVE: &str = "jaypay_merchant_balances_negative";
pub const BALANCES_NEGATIVE_HELP: &str = "Merchants that owe more for refunds after their payouts than their unpaid payments owe them, so they are not paid";
pub const BALANCES_NEGATIVE_OVERDUE: &str = "jaypay_merchant_balances_negative_overdue";
pub const BALANCES_NEGATIVE_OVERDUE_HELP: &str = "Merchants whose balance has been negative for longer than PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS";
pub const REFUNDS_REQUESTED: &str = "jaypay_refunds_requested";
pub const REFUNDS_REQUESTED_HELP: &str =
    "Refunds that money-service has not answered yet, so the sweep asks it again";
pub const REFUNDS_REQUESTED_OLDEST: &str = "jaypay_refunds_requested_oldest_age_seconds";
pub const REFUNDS_REQUESTED_OLDEST_HELP: &str =
    "How long the oldest refund that money-service has not answered has waited, in seconds";
pub const REFUNDS_AWAITING_APPROVAL: &str = "jaypay_refunds_awaiting_approval";
pub const REFUNDS_AWAITING_APPROVAL_HELP: &str = "Refunds over the limit of a day of their merchant that wait for an operator to approve or refuse them";
pub const REFUNDS_AWAITING_APPROVAL_OLDEST: &str =
    "jaypay_refunds_awaiting_approval_oldest_age_seconds";
pub const REFUNDS_AWAITING_APPROVAL_OLDEST_HELP: &str =
    "How long the oldest refund that waits for an operator to approve it has waited, in seconds";
pub const PAYOUTS_RUN_IN: &str = "PAYMENT_PAYOUTS_RUN_IN";
pub const WEBHOOK_ENCRYPTION_KEY: &str = "PAYMENT_WEBHOOK_ENCRYPTION_KEY";
pub const WEBHOOK_PRIVATE_ADDRESSES_ALLOWED: &str = "PAYMENT_WEBHOOK_PRIVATE_ADDRESSES_ALLOWED";
pub const WEBHOOK_DELIVER_EVERY: Duration = Duration::from_secs(1);
pub const WEBHOOK_DELIVERIES_FAILED: &str = "jaypay_webhook_deliveries_failed";
pub const WEBHOOK_DELIVERIES_FAILED_HELP: &str = "Webhook deliveries to merchants that failed in the last 24 hours after every attempt and wait for the merchant or an operator to resend them";
pub const WEBHOOK_DELIVERIES_PENDING: &str = "jaypay_webhook_deliveries_pending";
pub const WEBHOOK_DELIVERIES_PENDING_HELP: &str =
    "Webhook deliveries to merchants that have not succeeded yet and are tried again";
pub const WEBHOOK_DELIVERIES_PENDING_OLDEST: &str =
    "jaypay_webhook_deliveries_pending_oldest_age_seconds";
pub const WEBHOOK_DELIVERIES_PENDING_OLDEST_HELP: &str =
    "How long the oldest webhook delivery that has not succeeded yet has waited, in seconds";
pub const OUTBOX_MESSAGES: &str = "jaypay_outbox_messages";
pub const OUTBOX_MESSAGES_HELP: &str = "Messages in outlast_outbox that are not sent yet";
pub const OUTBOX_OLDEST: &str = "jaypay_outbox_oldest_message_age_seconds";
pub const OUTBOX_OLDEST_HELP: &str =
    "Time since the oldest message in outlast_outbox was published, 0 when it is empty";
pub const SWEEP: SweepPolicy = SweepPolicy {
    retry_after: Duration::from_secs(60),
    attempts: 5,
};

pub type Payments = PaymentService<
    PgStore,
    MembershipService,
    MoneyService,
    BankingService,
    Flow,
    HttpWebhookSender,
    Aes,
>;

pub type Settlement = SettlementService<PgStore, MoneyService, BankingService, Flow>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutsRunIn {
    Service,
    Jobs,
}

impl PayoutsRunIn {
    pub fn named(value: Option<&str>) -> Option<Self> {
        match value {
            None | Some("service") => Some(Self::Service),
            Some("jobs") => Some(Self::Jobs),
            Some(_) => None,
        }
    }

    fn from_env() -> Result<Self, Box<dyn Error>> {
        let value = std::env::var_os(PAYOUTS_RUN_IN);
        Self::named(
            value
                .as_ref()
                .map(|value| value.to_string_lossy())
                .as_deref(),
        )
        .ok_or_else(|| {
            format!(
                "{PAYOUTS_RUN_IN} must be service or jobs, and it is service when it is not set"
            )
            .into()
        })
    }
}

#[derive(Clone, Debug)]
pub struct PayoutNeighbours {
    pub banking: Url,
    pub money: Url,
}

impl PayoutNeighbours {
    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            banking: config::url("SERVICE_BANKING_URL")?,
            money: config::url("SERVICE_MONEY_URL")?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Neighbours {
    pub membership: Url,
    pub banking: Url,
    pub money: Url,
}

impl Neighbours {
    pub fn of_the_payouts(&self) -> PayoutNeighbours {
        PayoutNeighbours {
            banking: self.banking.clone(),
            money: self.money.clone(),
        }
    }

    pub fn from_env() -> Result<Self, config::ConfigError> {
        Ok(Self {
            membership: config::url("SERVICE_MEMBERSHIP_URL")?,
            banking: config::url("SERVICE_BANKING_URL")?,
            money: config::url("SERVICE_MONEY_URL")?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub refund: RefundPolicy,
    pub negative_balance_overdue_after: Duration,
    pub payouts: PayoutPolicy,
    pub zone: BusinessZone,
    pub request_timeout: Duration,
    pub webhook: WebhookPolicy,
    pub merchant_reconcile_every: ReconcileEvery,
}

impl Policy {
    pub fn in_zone(zone: BusinessZone) -> Self {
        Self {
            fee_rate: FeeRate::new(FEE_RATE_BASIS_POINTS).expect("300 basis points is a fee rate"),
            sweep: SWEEP,
            refund: RefundPolicy::default(),
            negative_balance_overdue_after: NEGATIVE_BALANCE_OVERDUE_AFTER,
            payouts: PayoutPolicy::default(),
            zone,
            request_timeout: REQUEST_TIMEOUT,
            webhook: WebhookPolicy::default(),
            merchant_reconcile_every: ReconcileEvery::of_seconds(MERCHANT_RECONCILE_EVERY_SECONDS)
                .expect("an hour is a schedule of the reconciliation of each merchant"),
        }
    }
}

pub fn refund_policy(window_days: &str, limit: &str) -> Option<RefundPolicy> {
    RefundPolicy::of(window_days.parse().ok()?, limit.parse().ok()?)
}

fn refund_policy_from_env() -> Result<RefundPolicy, Box<dyn Error>> {
    let window = config::required(REFUND_WINDOW)?;
    let limit = config::required(REFUND_LIMIT_PER_PAYMENT)?;
    refund_policy(&window, &limit).ok_or_else(|| {
        format!(
            "{REFUND_WINDOW} must be a whole number of days from 1 to 3650 and {REFUND_LIMIT_PER_PAYMENT} a whole number from 1 to 1000, such as {REFUND_WINDOW_DAYS} and {REFUND_LIMIT}"
        )
        .into()
    })
}

pub fn negative_balance_overdue_after(value: &str) -> Option<Duration> {
    value
        .parse::<u64>()
        .ok()
        .filter(|seconds| NEGATIVE_BALANCE_OVERDUE_LIMITS.contains(seconds))
        .map(Duration::from_secs)
}

pub fn merchant_reconcile_every(value: &str) -> Option<ReconcileEvery> {
    value
        .parse::<i64>()
        .ok()
        .and_then(ReconcileEvery::of_seconds)
}

pub fn webhook_private_addresses_allowed(value: Option<&str>) -> Option<bool> {
    match value.map(str::trim) {
        None | Some("") | Some("false") => Some(false),
        Some("true") => Some(true),
        Some(_) => None,
    }
}

fn webhook_encryption_from_env() -> Result<Aes, Box<dyn Error>> {
    Ok(Aes::new(&config::required(WEBHOOK_ENCRYPTION_KEY)?)?)
}

fn webhook_private_addresses_allowed_from_env() -> Result<bool, Box<dyn Error>> {
    let value = std::env::var(WEBHOOK_PRIVATE_ADDRESSES_ALLOWED).ok();
    webhook_private_addresses_allowed(value.as_deref()).ok_or_else(|| {
        format!("{WEBHOOK_PRIVATE_ADDRESSES_ALLOWED} must be true or false, and it is false when it is not set").into()
    })
}

pub fn webhook_dispatcher(database: &Database) -> Dispatcher<WebhookFanOut> {
    let pool = database.pool().clone();
    Dispatcher::new(
        pool.clone(),
        WebhookFanOut::new(pool),
        DispatcherConfig::default(),
    )
}

fn name_the_refunds_sent_before(refunds: &[i64]) {
    if refunds.is_empty() {
        return;
    }
    error!(
        left = REFUND_SENT_BEFORE_THE_TURN,
        "{REFUND_SENT_BEFORE_THE_TURN}: open refunds of this database were sent to the ledger the earlier way, at most {REFUNDS_SENT_BEFORE_LISTED} of them are {refunds:?}. This release does not send them again and nothing ends them by itself, so a person looks at each as docs/runbooks/refund-controls.md says"
    );
}

fn refused(left: LeftBeforeTheHandover) -> String {
    format!(
        "{}: the stops of the payouts in this database were not handed over to money-service, and this release does not start on it. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, do what {HANDOVER_OF_THE_RELEASE_BEFORE} says, start 0.22.0, then 0.23.0, then this release",
        left.as_str()
    )
}

pub fn starts_under(authority: &PayoutAuthorityNow) -> Result<(), String> {
    authority
        .left_before_the_handover()
        .map_or(Ok(()), |left| Err(refused(left)))
}

pub async fn upgrade(database: &Database) -> Result<(), Box<dyn Error>> {
    match database
        .migrate_since(migrations(), LAST_MIGRATION_OF_0_23_0)
        .await
    {
        Ok(()) => Ok(()),
        Err(NotMigrated::OlderThan { newest, .. }) => Err(format!(
            "{NOT_UPGRADED_THROUGH_0_23_0}: this database holds the migrations of payment-service up to {newest} and not {LAST_MIGRATION_OF_0_23_0}, the last one of 0.23.0, and this release does not start on it. Nothing was changed. Start payment-service 0.23.0 on it as {OLD_PAYOUTS_BEFORE_THIS_RELEASE} says, then start this release"
        )
        .into()),
        Err(NotMigrated::Failed(failed)) => Err(failed.into()),
    }
}

async fn adopts_what_it_starts_under(settlement: &Settlement) -> Result<(), Box<dyn Error>> {
    let authority = settlement
        .authority_after_its_first_control()
        .await
        .map_err(|StoreFailed| "the store failed while the authority over the payouts was read")?;
    Ok(starts_under(&authority)?)
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let payouts_run_in = PayoutsRunIn::from_env()?;
    let zone = business_zone::from_env()?;
    let neighbours = Neighbours::from_env()?;
    let money = neighbours.money.clone();
    let banking = neighbours.banking.clone();
    let reconcile_every = merchant_reconcile_every(&config::required(MERCHANT_RECONCILE_EVERY)?)
        .ok_or_else(|| {
            format!(
                "{MERCHANT_RECONCILE_EVERY} must be a whole number of seconds from {} to {}",
                ReconcileEvery::SHORTEST_SECONDS,
                ReconcileEvery::LONGEST_SECONDS
            )
        })?;
    let refund = refund_policy_from_env()?;
    let encryption = webhook_encryption_from_env()?;
    let private_addresses_allowed = webhook_private_addresses_allowed_from_env()?;
    let negative_balance_overdue_after = negative_balance_overdue_after(&config::required(
        NEGATIVE_BALANCE_OVERDUE,
    )?)
    .ok_or_else(|| {
        format!(
            "{NEGATIVE_BALANCE_OVERDUE} must be a whole number of seconds from {} to {}",
            NEGATIVE_BALANCE_OVERDUE_LIMITS.start(),
            NEGATIVE_BALANCE_OVERDUE_LIMITS.end()
        )
    })?;
    let read_model = read_model(
        &metrics,
        config::url(reports::URL)?,
        &config::required(reports::PASSWORD)?,
    )?;
    let flow = FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, &metrics);
    let database = Database::from_env(&metrics).await?;
    upgrade(&database).await?;
    business_zone::known_to(database.pool(), &zone).await?;
    let policy = Policy {
        refund,
        negative_balance_overdue_after,
        webhook: WebhookPolicy {
            private_addresses_allowed,
            ..WebhookPolicy::default()
        },
        merchant_reconcile_every: reconcile_every,
        ..Policy::in_zone(zone.clone())
    };
    let store = store(database.clone(), &metrics, zone.clone(), payouts_run_in);
    let settlement = Arc::new(settlement(
        store.clone(),
        neighbours.of_the_payouts(),
        flow.clone(),
        metrics.clone(),
        &policy,
    )?);
    let payments = Arc::new(payments(
        store,
        neighbours,
        flow,
        metrics.clone(),
        policy,
        encryption,
    )?);
    let sent_before = payments
        .refunds_sent_before()
        .await
        .map_err(|StoreFailed| "the store failed while the refunds sent before were read")?;
    name_the_refunds_sent_before(&sent_before);
    adopts_what_it_starts_under(&settlement).await?;
    let gauges = SettlementGauges::new(&metrics);
    run_in_background(&payments, &settlement, &metrics, &gauges, BACKGROUND);
    let workers = Workers::new(&metrics);
    let payouts = batch_payouts(
        &settlement,
        &database,
        zone.clone(),
        SettlementRuns::new(&metrics),
        Pace::default(),
    );
    pay_by_batch_in_the_service(
        &workers,
        payouts_run_in,
        &settlement,
        payouts.clone(),
        database.pool().clone(),
    );
    let first_accounts = first_payout_accounts(
        database.pool().clone(),
        banking.clone(),
        &metrics,
        instance(),
    )?;
    designate_in_background(&workers, first_accounts.clone(), database.pool().clone());
    let dispatcher = Arc::new(webhook_dispatcher(&database));
    workers.start_counted(
        "webhook-outbox",
        dispatcher.panics(),
        RESTART_AFTER,
        move || {
            let dispatcher = dispatcher.clone();
            async move { dispatcher.run(std::future::pending::<()>()).await }
        },
    );
    let checked = ledger_pass(
        database.pool().clone(),
        money.clone(),
        &metrics,
        instance(),
        PassTiming::default(),
    )?;
    watch_the_check_of_the_payments(
        &workers,
        PassGauges::new(&metrics),
        database.pool().clone(),
        LOOK_FOR_THE_PASS_EVERY,
    );
    let approving = approvals(
        database.pool().clone(),
        &metrics,
        Duration::from_secs(u64::from(config::count_or(
            "APPROVAL_WAITS_AT_MOST_SECONDS",
            APPROVAL_WAITS_AT_MOST_SECONDS,
        )?)),
    );
    let swept = approving.clone();
    workers.start("approvals", RESTART_AFTER, move || {
        approvals_every(swept.clone(), SWEEP_EVERY)
    });
    let copied = read_model.clone();
    let copy_gauges = CopyGauges::new(&metrics);
    workers.start("report-copies", RESTART_AFTER, move || {
        reports::watch_copies_every(copied.clone(), copy_gauges.clone(), reports::WATCH_EVERY)
    });
    let without_public_id = database.clone();
    let public_id_gauges = PublicIdGauges::new(&metrics);
    workers.start("fill-public-ids", RESTART_AFTER, move || {
        fill_public_ids_every(
            PublicIdFill::new(
                without_public_id.clone(),
                public_id_gauges.clone(),
                PUBLIC_ID_FILL_BATCH,
            ),
            PUBLIC_ID_FILL_EVERY,
        )
    });
    let previewed = payout_account_preview(database.pool().clone(), banking.clone(), &metrics)?;
    let seeded = payout_account_seed(database.pool().clone(), banking.clone(), &metrics)?;
    let named = first_payout_account_named(database.pool().clone(), banking.clone(), &metrics)?;
    Ok(App::with_database(
        router(
            payments,
            settlement,
            AMOUNT_MAX,
            approving,
            read_model,
            database.pool().clone(),
            [checked.into(), payouts.into()]
                .into_iter()
                .chain([first_accounts.into()])
                .collect(),
        )
        .merge(previewed)
        .merge(seeded)
        .merge(named),
        metrics,
        database,
    ))
}

pub fn store(
    database: Database,
    metrics: &Metrics,
    zone: BusinessZone,
    payouts_run_in: PayoutsRunIn,
) -> PgStore {
    PgStore::new(
        database,
        match payouts_run_in {
            PayoutsRunIn::Service => metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP),
            PayoutsRunIn::Jobs => Gauge::default(),
        },
        UnpaidGauges::new(metrics),
        MerchantReconciliationGauges::new(metrics),
        zone,
    )
}

pub fn store_of_the_jobs(database: Database, metrics: &Metrics, zone: BusinessZone) -> PgStore {
    PgStore::new(
        database,
        metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP),
        UnpaidGauges::default(),
        MerchantReconciliationGauges::default(),
        zone,
    )
}

pub fn settlement(
    store: PgStore,
    neighbours: PayoutNeighbours,
    flow: FlowEvents,
    metrics: Metrics,
    policy: &Policy,
) -> Result<Settlement, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), policy.request_timeout)?;
    let direct = HttpClient::direct(NAME, metrics, policy.request_timeout)?;
    Ok(SettlementService::new(
        store,
        MoneyService::new(client, neighbours.money).with_direct_client(direct.clone()),
        BankingService::new(direct, neighbours.banking),
        Flow::new(flow, NAME),
        SettlementRules {
            given_up_after: policy.sweep.attempts,
            reconcile_every: policy.merchant_reconcile_every,
            negative_balance_overdue_after: policy.negative_balance_overdue_after,
            payouts: policy.payouts,
        },
    ))
}

pub fn payments(
    store: PgStore,
    neighbours: Neighbours,
    flow: FlowEvents,
    metrics: Metrics,
    policy: Policy,
    encryption: Aes,
) -> Result<Payments, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), policy.request_timeout)?;
    let direct = HttpClient::direct(NAME, metrics, policy.request_timeout)?;
    Ok(PaymentService::new(
        store,
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client, neighbours.money).with_direct_client(direct.clone()),
        BankingService::new(direct, neighbours.banking),
        Flow::new(flow, NAME),
        HttpWebhookSender::new(policy.webhook.private_addresses_allowed),
        encryption,
        Rules {
            fee_rate: policy.fee_rate,
            sweep: policy.sweep,
        },
    )
    .with_webhook_policy(policy.webhook)
    .with_refund_policy(policy.refund)
    .with_negative_balance_overdue_after(policy.negative_balance_overdue_after))
}

fn instance() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub fn ledger_pass(
    pool: sqlx::PgPool,
    money: Url,
    metrics: &Metrics,
    instance: String,
    timing: PassTiming,
) -> Result<LedgerPass, reqwest::Error> {
    let client = HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?;
    Ok(LedgerPass::new(
        pool,
        Ledger::new(client, money),
        instance,
        timing,
    ))
}

pub struct PayoutsOfTheJobs {
    pub zone: BusinessZone,
    pub neighbours: PayoutNeighbours,
    pub flow: FlowEvents,
}

impl PayoutsOfTheJobs {
    fn from_env(metrics: &Metrics) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            zone: business_zone::from_env()?,
            neighbours: PayoutNeighbours::from_env()?,
            flow: FlowEvents::start(&config::required("KAFKA_BOOTSTRAP_SERVERS")?, metrics),
        })
    }

    pub async fn starts_on(
        self,
        database: &Database,
        metrics: &Metrics,
        pace: Pace,
    ) -> Result<(Arc<Settlement>, BatchPayouts), Box<dyn Error>> {
        business_zone::known_to(database.pool(), &self.zone).await?;
        let settlement = Arc::new(settlement(
            store_of_the_jobs(database.clone(), metrics, self.zone.clone()),
            self.neighbours,
            self.flow,
            metrics.clone(),
            &Policy::in_zone(self.zone.clone()),
        )?);
        adopts_what_it_starts_under(&settlement).await?;
        let payouts = batch_payouts(
            &settlement,
            database,
            self.zone,
            SettlementRuns::new(metrics),
            pace,
        );
        Ok((settlement, payouts))
    }
}

pub async fn jobs(metrics: Metrics) -> Result<Database, Box<dyn Error>> {
    let money = config::url("SERVICE_MONEY_URL")?;
    let payouts = match PayoutsRunIn::from_env()? {
        PayoutsRunIn::Service => None,
        PayoutsRunIn::Jobs => Some(PayoutsOfTheJobs::from_env(&metrics)?),
    };
    let database = Database::from_env(&metrics).await?;
    upgrade(&database).await?;
    let pass = ledger_pass(
        database.pool().clone(),
        money,
        &metrics,
        instance(),
        PassTiming::default(),
    )?;
    let payouts = match payouts {
        Some(payouts) => Some(
            payouts
                .starts_on(&database, &metrics, Pace::default())
                .await?,
        ),
        None => None,
    };
    let workers = Workers::new(&metrics);
    check_the_payments(
        &workers,
        pass,
        database.pool().clone(),
        LOOK_FOR_THE_PASS_EVERY,
    );
    if let Some((settlement, payouts)) = payouts {
        pay_by_batch_in_background(&workers, &settlement, payouts, database.pool().clone());
    }
    Ok(database)
}

pub fn check_the_payments(
    workers: &Workers,
    pass: LedgerPass,
    pool: sqlx::PgPool,
    every: Duration,
) {
    workers.start(ledger_pass::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), pass.clone(), every)
    });
}

pub fn watch_the_check_of_the_payments(
    workers: &Workers,
    gauges: PassGauges,
    pool: sqlx::PgPool,
    every: Duration,
) {
    workers.start(
        "watch-the-check-against-the-ledger",
        RESTART_AFTER,
        move || gauges.clone().read_every(pool.clone(), every),
    );
}

pub type PaymentApprovals = Approvals<NoPayoutIsInReview>;

pub fn approvals(
    pool: sqlx::PgPool,
    metrics: &Metrics,
    waits_at_most: Duration,
) -> Arc<PaymentApprovals> {
    Arc::new(Approvals {
        book: ApprovalBook::new(pool),
        carry: Arc::new(NoPayoutIsInReview),
        gauges: ApprovalGauges::new(metrics),
        waits_at_most,
    })
}

pub fn router(
    payments: Arc<Payments>,
    settlement: Arc<Settlement>,
    amount_max: i64,
    approvals: Arc<PaymentApprovals>,
    read_model: ReadModel,
    pool: sqlx::PgPool,
    scheduled: Vec<Scheduled>,
) -> Router {
    web::routes(payments, settlement, amount_max, approvals.clone())
        .merge(web::ledger_findings::routes(LedgerFindings::new(
            pool.clone(),
        )))
        .merge(web::payout_progress::routes(pool.clone()))
        .merge(jobs::routes_of_several("/payment", pool, scheduled))
        .merge(
            jaypay_common::approval_book::routes("/settlement", approvals)
                .route_layer(axum::middleware::from_fn(adapter::settlement_site::admit)),
        )
        .merge(
            reports::routes(read_model)
                .route_layer(axum::middleware::from_fn(adapter::settlement_site::admit)),
        )
}

pub fn read_model(
    metrics: &Metrics,
    url: Url,
    password: &str,
) -> Result<ReadModel, reqwest::Error> {
    Ok(ReadModel::new(
        HttpClient::new(NAME, metrics.clone(), reports::ANSWER_WITHIN)?,
        url,
        password,
    ))
}

async fn approvals_every(approvals: Arc<PaymentApprovals>, every: Duration) {
    loop {
        if let Err(error) = approvals.sweep().await {
            warn!(%error, "Could not sweep the actions of staff that wait for approval");
        }
        sleep(every).await;
    }
}

async fn fill_public_ids_every(mut fill: PublicIdFill, every: Duration) {
    loop {
        if let Err(error) = fill.step().await {
            warn!(%error, "Could not give a public id to the rows that have none");
        }
        sleep(every).await;
    }
}

pub async fn sweep_once(payments: &Payments, given_up: &Gauge) {
    let _ = payments.sweep().await;
    if let Ok(count) = payments.given_up().await {
        given_up.set(count);
    }
}

pub async fn watch_paid_despite_close(payments: &Payments, paid: &Gauge) {
    if let Ok(count) = payments.paid_despite_close().await {
        paid.set(count);
    }
}

pub struct Background {
    pub sweep_every: Duration,
    pub watch_unpaid_every: Duration,
    pub merchant_reconcile_check_every: Duration,
    pub restart_after: Duration,
}

const FIRST_ACCOUNTS_EVERY: jobs::Every = jobs::Every {
    period: Duration::from_secs(60),
    offset: Duration::ZERO,
};
const FIRST_ACCOUNTS_LEASE: Duration = Duration::from_secs(60);

pub const BACKGROUND: Background = Background {
    sweep_every: SWEEP_EVERY,
    watch_unpaid_every: WATCH_UNPAID_EVERY,
    merchant_reconcile_check_every: MERCHANT_RECONCILE_DUE_CHECK_EVERY,
    restart_after: RESTART_AFTER,
};

pub fn batch_payouts(
    settlement: &Arc<Settlement>,
    database: &Database,
    zone: BusinessZone,
    outcomes: SettlementRuns,
    pace: Pace,
) -> BatchPayouts {
    BatchPayouts::new(
        settlement.clone(),
        database.pool().clone(),
        zone,
        instance(),
        pace,
        outcomes,
    )
}

pub fn pay_by_batch_in_the_service(
    workers: &Workers,
    payouts_run_in: PayoutsRunIn,
    settlement: &Arc<Settlement>,
    payouts: BatchPayouts,
    pool: sqlx::PgPool,
) {
    if payouts_run_in == PayoutsRunIn::Service {
        pay_by_batch_in_background(workers, settlement, payouts, pool);
    }
}

pub fn pay_by_batch_in_background(
    workers: &Workers,
    settlement: &Arc<Settlement>,
    payouts: BatchPayouts,
    pool: sqlx::PgPool,
) {
    watch_the_payout_stops(workers, settlement, WATCH_THE_PAYOUT_STOPS_EVERY);
    workers.start(adapter::batch_payouts::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), payouts.clone(), LOOK_FOR_THE_BATCHES_EVERY)
    });
}

pub fn watch_the_payout_stops(workers: &Workers, settlement: &Arc<Settlement>, every: Duration) {
    let settlement = settlement.clone();
    workers.start("watch-the-payout-stops", RESTART_AFTER, move || {
        watch_the_payout_stops_every(settlement.clone(), every)
    });
}

async fn watch_the_payout_stops_every(settlement: Arc<Settlement>, every: Duration) {
    loop {
        if settlement.watch_the_payout_stops().await.is_err() {
            warn!(
                "Whether the payouts are stopped was not read, because the payment store failed, so the gauge keeps what was read before"
            );
        }
        sleep(every).await;
    }
}

pub fn payout_account_preview(
    pool: sqlx::PgPool,
    banking: Url,
    metrics: &Metrics,
) -> Result<Router, reqwest::Error> {
    Ok(web::payout_account_preview::routes(
        PayoutAccountPreview::new(
            pool,
            HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
            banking,
        ),
    ))
}

pub fn payout_account_seed(
    pool: sqlx::PgPool,
    banking: Url,
    metrics: &Metrics,
) -> Result<Router, reqwest::Error> {
    Ok(web::payout_account_seed::routes(PayoutAccountSeed::new(
        pool,
        BankingService::new(
            HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
            banking,
        ),
    )))
}

pub fn first_payout_account_named(
    pool: sqlx::PgPool,
    banking: Url,
    metrics: &Metrics,
) -> Result<Router, reqwest::Error> {
    Ok(web::first_payout_account_named::routes(
        FirstPayoutAccountNamed::new(
            pool,
            HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
            banking,
        ),
    ))
}

pub fn first_payout_accounts(
    pool: sqlx::PgPool,
    banking: Url,
    metrics: &Metrics,
    instance: String,
) -> Result<FirstPayoutAccounts, reqwest::Error> {
    Ok(FirstPayoutAccounts::new(
        pool,
        HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        banking,
        instance,
        FIRST_ACCOUNTS_EVERY,
        FIRST_ACCOUNTS_LEASE,
    ))
}

fn designate_in_background(workers: &Workers, accounts: FirstPayoutAccounts, pool: sqlx::PgPool) {
    workers.start(
        adapter::first_payout_accounts::JOB,
        RESTART_AFTER,
        move || jobs::look_every(pool.clone(), accounts.clone(), LOOK_FOR_THE_BATCHES_EVERY),
    );
}

pub fn run_in_background(
    payments: &Arc<Payments>,
    settlement: &Arc<Settlement>,
    metrics: &Metrics,
    gauges: &SettlementGauges,
    background: Background,
) {
    let workers = Workers::new(metrics);
    let given_up = metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP);
    let paid_despite_close = metrics.gauge(PAID_DESPITE_CLOSE, PAID_DESPITE_CLOSE_HELP);
    let sweeping = payments.clone();
    workers.start("sweep", background.restart_after, move || {
        sweep_every(
            sweeping.clone(),
            given_up.clone(),
            paid_despite_close.clone(),
            background.sweep_every,
        )
    });
    let settling = settlement.clone();
    let gauges = gauges.clone();
    workers.start("unpaid", background.restart_after, move || {
        watch_what_is_unpaid_every(
            settling.clone(),
            gauges.clone(),
            background.watch_unpaid_every,
        )
    });
    let refunding = payments.clone();
    let refunds = RefundGauges::new(metrics);
    workers.start("sweep-refunds", background.restart_after, move || {
        sweep_refunds_every(refunding.clone(), refunds.clone(), background.sweep_every)
    });
    let delivering = payments.clone();
    let webhooks = WebhookGauges::new(metrics);
    workers.start("deliver-webhooks", background.restart_after, move || {
        deliver_webhooks_every(delivering.clone(), webhooks.clone(), WEBHOOK_DELIVER_EVERY)
    });
    let reconciling = settlement.clone();
    workers.start("reconcile-merchants", background.restart_after, move || {
        reconcile_merchants_on_schedule(
            reconciling.clone(),
            background.merchant_reconcile_check_every,
        )
    });
}

async fn sweep_every(
    payments: Arc<Payments>,
    given_up: Gauge,
    paid_despite_close: Gauge,
    every: Duration,
) {
    loop {
        sweep_once(&payments, &given_up).await;
        watch_paid_despite_close(&payments, &paid_despite_close).await;
        sleep(every).await;
    }
}

#[derive(Clone)]
pub struct RefundGauges {
    requested: Gauge,
    requested_oldest: Gauge,
    awaiting_approval: Gauge,
    awaiting_approval_oldest: Gauge,
}

impl RefundGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            requested: metrics.gauge(REFUNDS_REQUESTED, REFUNDS_REQUESTED_HELP),
            requested_oldest: metrics
                .gauge(REFUNDS_REQUESTED_OLDEST, REFUNDS_REQUESTED_OLDEST_HELP),
            awaiting_approval: metrics
                .gauge(REFUNDS_AWAITING_APPROVAL, REFUNDS_AWAITING_APPROVAL_HELP),
            awaiting_approval_oldest: metrics.gauge(
                REFUNDS_AWAITING_APPROVAL_OLDEST,
                REFUNDS_AWAITING_APPROVAL_OLDEST_HELP,
            ),
        }
    }
}

pub async fn sweep_refunds_once(payments: &Payments, gauges: &RefundGauges) {
    let _ = payments.sweep_refunds().await;
    if let Ok(open) = payments.open_refunds().await {
        gauges.requested.set(open.requested);
        gauges
            .requested_oldest
            .set(open.oldest_requested_age_seconds);
        gauges.awaiting_approval.set(open.awaiting_approval);
        gauges
            .awaiting_approval_oldest
            .set(open.oldest_awaiting_approval_age_seconds);
    }
}

async fn sweep_refunds_every(payments: Arc<Payments>, gauges: RefundGauges, every: Duration) {
    loop {
        sweep_refunds_once(&payments, &gauges).await;
        sleep(every).await;
    }
}

#[derive(Clone)]
pub struct WebhookGauges {
    failed: Gauge,
    pending: Gauge,
    pending_oldest: Gauge,
    outbox: Gauge,
    outbox_oldest: Gauge,
}

impl WebhookGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            failed: metrics.gauge(WEBHOOK_DELIVERIES_FAILED, WEBHOOK_DELIVERIES_FAILED_HELP),
            pending: metrics.gauge(WEBHOOK_DELIVERIES_PENDING, WEBHOOK_DELIVERIES_PENDING_HELP),
            pending_oldest: metrics.gauge(
                WEBHOOK_DELIVERIES_PENDING_OLDEST,
                WEBHOOK_DELIVERIES_PENDING_OLDEST_HELP,
            ),
            outbox: metrics.gauge(OUTBOX_MESSAGES, OUTBOX_MESSAGES_HELP),
            outbox_oldest: metrics.gauge(OUTBOX_OLDEST, OUTBOX_OLDEST_HELP),
        }
    }
}

pub async fn count_webhooks(payments: &Payments, gauges: &WebhookGauges) {
    if let Ok(backlog) = payments.webhook_backlog().await {
        gauges.failed.set(backlog.failed);
        gauges.pending.set(backlog.pending);
        gauges
            .pending_oldest
            .set(backlog.oldest_pending_age_seconds);
        gauges.outbox.set(backlog.outbox_messages);
        gauges.outbox_oldest.set(backlog.outbox_oldest_age_seconds);
    }
}

async fn deliver_webhooks_every(payments: Arc<Payments>, gauges: WebhookGauges, every: Duration) {
    let senders = Arc::new(Semaphore::new(payments.webhook_policy().senders.max(1)));
    loop {
        if let Ok(claimed) = payments.claim_webhooks(senders.available_permits()).await {
            for delivery in claimed {
                let Ok(sender) = senders.clone().acquire_owned().await else {
                    return;
                };
                let payments = payments.clone();
                tokio::spawn(async move {
                    let _ = payments.send_webhook(&delivery).await;
                    drop(sender);
                });
            }
        }
        count_webhooks(&payments, &gauges).await;
        sleep(every).await;
    }
}

#[derive(Clone)]
pub struct SettlementGauges {
    negative: Gauge,
    overdue: Gauge,
}

impl SettlementGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            negative: metrics.gauge(BALANCES_NEGATIVE, BALANCES_NEGATIVE_HELP),
            overdue: metrics.gauge(BALANCES_NEGATIVE_OVERDUE, BALANCES_NEGATIVE_OVERDUE_HELP),
        }
    }
}

pub async fn watch_what_is_unpaid_once(settlement: &Settlement, gauges: &SettlementGauges) {
    settlement.read_what_the_gauges_show().await;
    if let Ok(negative) = settlement.negative_balances().await {
        let overdue = negative.iter().filter(|balance| balance.overdue).count();
        for balance in negative.iter().filter(|balance| balance.overdue) {
            error!(
                merchant_id = balance.merchant,
                balance = balance.balance(),
                "Merchant {} has owed more than it is owed for longer than {NEGATIVE_BALANCE_OVERDUE} allows, so it is not paid until staff settle it",
                balance.merchant
            );
        }
        gauges
            .negative
            .set(i64::try_from(negative.len()).unwrap_or(i64::MAX));
        gauges
            .overdue
            .set(i64::try_from(overdue).unwrap_or(i64::MAX));
    }
}

async fn watch_what_is_unpaid_every(
    settlement: Arc<Settlement>,
    gauges: SettlementGauges,
    every: Duration,
) {
    loop {
        watch_what_is_unpaid_once(&settlement, &gauges).await;
        sleep(every).await;
    }
}

pub async fn reconcile_merchants_once(settlement: &Settlement) {
    match settlement.reconcile_merchants_when_due().await {
        Ok(ScheduledReconciliation::NotDue | ScheduledReconciliation::Reconciled) => {}
        Ok(ScheduledReconciliation::LedgerNotRead) => warn!(
            "The payments of each merchant were not reconciled in this run, because money-service did not answer the ledger of each merchant"
        ),
        Err(_) => warn!(
            "The payments of each merchant were not reconciled in this run, because the payment store failed"
        ),
    }
}

async fn reconcile_merchants_on_schedule(settlement: Arc<Settlement>, check_every: Duration) {
    loop {
        reconcile_merchants_once(&settlement).await;
        sleep(check_every).await;
    }
}
