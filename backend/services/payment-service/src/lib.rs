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
    pub const SETTLEMENT_BEFORE_ACCOUNT: &str = "settlement-before-account";
    pub const SETTLEMENT_AFTER_ACCOUNT: &str = "settlement-after-account";
    pub const SETTLEMENT_BEFORE_PERMIT_TO_RECORD: &str = "settlement-before-permit-to-record";
    pub const SETTLEMENT_BEFORE_PERMIT_TO_SEND: &str = "settlement-before-permit-to-send";
    pub const SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND: &str = "settlement-before-control-of-the-send";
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
    pub const SETTLEMENT_BEFORE_INQUIRY: &str = "settlement-before-inquiry";
    pub const SETTLEMENT_AFTER_INQUIRY: &str = "settlement-after-inquiry";
    pub const SETTLEMENT_BEFORE_VOID: &str = "settlement-before-void";
    pub const SETTLEMENT_AFTER_VOID: &str = "settlement-after-void";
    pub const SETTLEMENT_BEFORE_CLOSE_BY_HAND: &str = "settlement-before-close-by-hand";
    pub const SETTLEMENT_AFTER_CLOSE_BY_HAND: &str = "settlement-after-close-by-hand";
    pub const ASK_BEFORE_NOTE: &str = "ask-before-note";
    pub const ASK_AFTER_NOTE: &str = "ask-after-note";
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
    pub const ACTION_BEFORE_NOTE: &str = "action-before-note";
    pub const ACTION_AFTER_NOTE: &str = "action-after-note";
    pub const APPROVAL_BEFORE_CARRY_OUT: &str = "approval-before-carry-out";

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
    pub const OF_AN_ASK: &[&str] = &[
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
        SETTLEMENT_BEFORE_PERMIT_TO_SEND,
        SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND,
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
    pub const OF_A_SETTLEMENT: &[&str] = &[
        SETTLEMENT_BEFORE_RECONCILIATION,
        SETTLEMENT_AFTER_RECONCILIATION,
        SETTLEMENT_BEFORE_ACCOUNT,
        SETTLEMENT_AFTER_ACCOUNT,
        SETTLEMENT_BEFORE_PERMIT_TO_RECORD,
        SETTLEMENT_BEFORE_RECORD,
        SETTLEMENT_AFTER_RECORD,
        SETTLEMENT_BEFORE_ATTEMPT,
        SETTLEMENT_AFTER_ATTEMPT,
        SETTLEMENT_BEFORE_PERMIT_TO_SEND,
        SETTLEMENT_BEFORE_CONTROL_OF_THE_SEND,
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
use domain::payout_day::PayoutsDue;
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    approval::Tiers,
    approval_book::{ApprovalBook, ApprovalGauges, Approvals, HttpAloneBook},
    business_zone, config,
    database::Database,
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
        approvals::PaymentCarry,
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
        old_payout_closure::OldPayoutClosures,
        old_payout_forecast::OldPayoutForecast,
        old_payout_handover::OldPayoutHandovers,
        old_payout_preview::OldPayoutPreview,
        payout_account_preview::PayoutAccountPreview,
        payout_account_seed::PayoutAccountSeed,
        persistence::{
            OldPayouts, PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP, PgStore, PublicIdFill,
            WebhookFanOut, left_by_the_old_sender, left_for_the_release_before, migrations,
            old_payouts_are_kept,
        },
        reports::{self, CopyGauges, ReadModel},
        scheduled::Scheduled,
        web,
        webhook::HttpWebhookSender,
    },
    application::{
        PaymentService, PaymentUseCases, PayoutPolicy, Rules, ScheduledReconciliation,
        SettlementRun, StoreFailed, SweepPolicy,
    },
    domain::{
        FeeRate, LeftBeforeTheHandover, NEGATIVE_BALANCE_OVERDUE_AFTER, PayoutAuthorityNow,
        REFUND_LIMIT, REFUND_SENT_BEFORE_THE_TURN, REFUND_WINDOW_DAYS, REFUNDS_SENT_BEFORE_LISTED,
        ReconcileEvery, RefundPolicy, left_by_the_old_sender::OldSenderLeft,
        webhook::WebhookPolicy,
    },
};

pub const NAME: &str = "payment-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const FEE_RATE_BASIS_POINTS: i64 = 300;
pub const SWEEPS_GIVEN_UP: &str = "jaypay_payment_sweeps_given_up";
pub const SWEEPS_GIVEN_UP_HELP: &str =
    "Unfinished payments that the sweep tried as often as it may and no longer tries";
pub const CLOSE_RULES_DISAGREE: &str = "jaypay_payment_close_rules_disagree";
pub const CLOSE_RULES_DISAGREE_HELP: &str = "Payments in review whose last RETRY or CLOSE of review_action and close_requested_at disagree on whether a close is pending";
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
pub const APPROVAL_WAITS_AT_MOST_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const SETTLE_EVERY: Duration = Duration::from_secs(30);
pub const LOOK_FOR_THE_BATCHES_EVERY: Duration = Duration::from_secs(10);
pub const PUBLIC_ID_FILL_EVERY: Duration = Duration::from_secs(1);
pub const PUBLIC_ID_FILL_BATCH: i64 = 500;
pub const MERCHANT_RECONCILE_EVERY: &str = "PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS";
pub const MERCHANT_RECONCILE_EVERY_SECONDS: i64 = 3600;
pub const MERCHANT_RECONCILE_DUE_CHECK_EVERY: Duration = Duration::from_secs(30);
pub const HANDOVER_OF_THE_RELEASE_BEFORE: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md";
pub const TURN_OF_THE_REFUND_LINE: &str =
    "https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md";
pub const LAST_MIGRATION_OF_0_22_0: i64 = 55;
pub const OLD_PAYOUTS_NOT_ENDED: &str = "OLD_PAYOUTS_NOT_ENDED";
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
pub const REFUNDS_NO_WALLET: &str = "jaypay_refunds_no_wallet_to_receive";
pub const REFUNDS_NO_WALLET_HELP: &str =
    "Refunds that wait for staff, because the payer has no wallet to receive them";
pub const REFUNDS_NO_WALLET_OLDEST: &str = "jaypay_refunds_no_wallet_to_receive_oldest_age_seconds";
pub const REFUNDS_NO_WALLET_OLDEST_HELP: &str =
    "How long the oldest refund that waits for a wallet to receive it has waited, in seconds";
pub const REFUNDS_AWAITING_APPROVAL: &str = "jaypay_refunds_awaiting_approval";
pub const REFUNDS_AWAITING_APPROVAL_HELP: &str = "Refunds over the limit of a day of their merchant that wait for an operator to approve or refuse them";
pub const REFUNDS_AWAITING_APPROVAL_OLDEST: &str =
    "jaypay_refunds_awaiting_approval_oldest_age_seconds";
pub const REFUNDS_AWAITING_APPROVAL_OLDEST_HELP: &str =
    "How long the oldest refund that waits for an operator to approve it has waited, in seconds";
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

pub const PROCESSING_ALERT_SECONDS: &str = "PAYOUT_PROCESSING_ALERT_SECONDS";
pub const UNANSWERED_REVIEW_SECONDS: &str = "PAYOUT_UNANSWERED_REVIEW_SECONDS";
const LONGEST_SECONDS: u64 = 604_800;

pub type Payments = PaymentService<
    PgStore,
    MembershipService,
    MoneyService,
    BankingService,
    Flow,
    HttpWebhookSender,
    Aes,
>;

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

#[derive(Clone, Debug)]
pub struct Policy {
    pub fee_rate: FeeRate,
    pub sweep: SweepPolicy,
    pub refund: RefundPolicy,
    pub negative_balance_overdue_after: Duration,
    pub payouts: PayoutPolicy,
    pub payouts_due: PayoutsDue,
    pub request_timeout: Duration,
    pub webhook: WebhookPolicy,
    pub merchant_reconcile_every: ReconcileEvery,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            fee_rate: FeeRate::new(FEE_RATE_BASIS_POINTS).expect("300 basis points is a fee rate"),
            sweep: SWEEP,
            refund: RefundPolicy::default(),
            negative_balance_overdue_after: NEGATIVE_BALANCE_OVERDUE_AFTER,
            payouts: PayoutPolicy::default(),
            payouts_due: PayoutsDue::default(),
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
        in_batches: unset.in_batches,
        designate_first_accounts: unset.designate_first_accounts,
        payments_a_page: unset.payments_a_page,
        payouts_a_request: unset.payouts_a_request,
        account_lookups: unset.account_lookups,
        unanswered_inquiries: unset.unanswered_inquiries,
        unanswered_confirmations: unset.unanswered_confirmations,
    })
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
    let (what, page) = match left {
        LeftBeforeTheHandover::RefundLineNotTurned => (
            "this database was not turned to refunds whose side the ledger decides",
            TURN_OF_THE_REFUND_LINE,
        ),
        LeftBeforeTheHandover::NotHandedOver | LeftBeforeTheHandover::HandoverNotEnded => (
            "the stops of the payouts in this database were not handed over to money-service",
            HANDOVER_OF_THE_RELEASE_BEFORE,
        ),
    };
    format!(
        "{}: {what}, and this release does not start on it. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, do what {page} says, start 0.22.0, then start this release",
        left.as_str()
    )
}

pub fn starts_under(authority: &PayoutAuthorityNow) -> Result<(), String> {
    authority
        .left_before_the_handover()
        .map_or(Ok(()), |left| Err(refused(left)))
}

#[derive(Clone, Copy)]
enum Migrated {
    NotYet,
    ByThisStart,
}

fn refused_by_the_old_sender(
    left: &OldSenderLeft,
    migrated: Migrated,
    old_payouts: OldPayouts,
) -> String {
    let changed = match migrated {
        Migrated::NotYet => "Nothing was changed",
        Migrated::ByThisStart => {
            "The migrations of this release ran, and no payment or payout was changed"
        }
    };
    let to_do = match old_payouts {
        OldPayouts::NotKeptYet | OldPayouts::KeptByThisStart => format!(
            "Stop every payout, end them with payment-service 0.22.0 as {OLD_PAYOUTS_BEFORE_THIS_RELEASE} says, stop every instance of 0.22.0, then start this release"
        ),
        OldPayouts::KeptBefore => format!(
            "An instance of 0.22.0 wrote them after this release kept the old payouts. Stop every payout, stop every instance of 0.22.0 and do what {OLD_PAYOUTS_BEFORE_THIS_RELEASE} says of a database that was kept before"
        ),
    };
    format!(
        "{OLD_PAYOUTS_NOT_ENDED}: this database holds payouts of the sender of 0.22.0 that are not ended, and this release does not start on it. {changed}. Left: {}. {to_do}",
        left.named()
    )
}

async fn ended_by_the_old_sender(
    database: &Database,
    migrated: Migrated,
    old_payouts: OldPayouts,
) -> Result<(), String> {
    let left = left_by_the_old_sender(database.pool(), old_payouts)
        .await
        .map_err(|StoreFailed| "the store failed while what the old sender left was read")?;
    if left.nothing() {
        Ok(())
    } else {
        Err(refused_by_the_old_sender(&left, migrated, old_payouts))
    }
}

pub async fn upgrade(database: &Database) -> Result<(), Box<dyn Error>> {
    let mut of_0_22_0 = migrations();
    of_0_22_0
        .migrations
        .to_mut()
        .retain(|migration| migration.version <= LAST_MIGRATION_OF_0_22_0);
    database.migrate(of_0_22_0).await?;
    let left = left_for_the_release_before(database.pool())
        .await
        .map_err(|StoreFailed| "the store failed while what 0.21.0 left was read")?;
    if let Some(left) = left {
        return Err(refused(left).into());
    }
    let kept_before = old_payouts_are_kept(database.pool()).await.map_err(
        |StoreFailed| "the store failed while the copy of the old payouts was looked for",
    )?;
    let (before, after) = if kept_before {
        (OldPayouts::KeptBefore, OldPayouts::KeptBefore)
    } else {
        (OldPayouts::NotKeptYet, OldPayouts::KeptByThisStart)
    };
    ended_by_the_old_sender(database, Migrated::NotYet, before).await?;
    database.migrate(migrations()).await?;
    ended_by_the_old_sender(database, Migrated::ByThisStart, after).await?;
    Ok(())
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let zone = business_zone::from_env()?;
    let neighbours = Neighbours::from_env()?;
    let tiers = config::approval_tiers()?;
    let money = neighbours.money.clone();
    let banking = neighbours.banking.clone();
    let mut payouts = payout_policy(
        std::env::var(PROCESSING_ALERT_SECONDS).ok().as_deref(),
        std::env::var(UNANSWERED_REVIEW_SECONDS).ok().as_deref(),
    )?;
    payouts.in_batches = config::switch("PAYMENT_PREPARE_PAYOUTS")?;
    payouts.designate_first_accounts = config::switch("PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS")?;
    let reconcile_every = merchant_reconcile_every(&config::required(MERCHANT_RECONCILE_EVERY)?)
        .ok_or_else(|| {
            format!(
                "{MERCHANT_RECONCILE_EVERY} must be a whole number of seconds from {} to {}",
                ReconcileEvery::SHORTEST_SECONDS,
                ReconcileEvery::LONGEST_SECONDS
            )
        })?;
    let payouts_designated_first = payouts.designate_first_accounts;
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
    let payments = Arc::new(payments(
        database.clone(),
        neighbours,
        flow,
        metrics.clone(),
        Policy {
            refund,
            negative_balance_overdue_after,
            webhook: WebhookPolicy {
                private_addresses_allowed,
                ..WebhookPolicy::default()
            },
            payouts,
            payouts_due: payouts_due(payouts.in_batches, &zone),
            merchant_reconcile_every: reconcile_every,
            ..Policy::default()
        },
        encryption,
    )?);
    let sent_before = payments
        .refunds_sent_before()
        .await
        .map_err(|StoreFailed| "the store failed while the refunds sent before were read")?;
    name_the_refunds_sent_before(&sent_before);
    let authority = payments
        .authority_after_its_first_control()
        .await
        .map_err(|StoreFailed| "the store failed while the authority over the payouts was read")?;
    starts_under(&authority)?;
    let gauges = SettlementGauges::new(&metrics);
    run_in_background(&payments, &metrics, &gauges, BACKGROUND);
    let workers = Workers::new(&metrics);
    let payouts = batch_payouts(&payments, &database, zone.clone(), &gauges, Pace::default());
    pay_by_batch_in_background(&workers, payouts.clone(), database.pool().clone());
    let first_accounts = payouts_designated_first
        .then(|| {
            first_payout_accounts(
                database.pool().clone(),
                banking.clone(),
                &metrics,
                instance(),
            )
        })
        .transpose()?;
    if let Some(accounts) = &first_accounts {
        designate_in_background(&workers, accounts.clone(), database.pool().clone());
    }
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
        payments.clone(),
        database.pool().clone(),
        &metrics,
        Duration::from_secs(u64::from(config::count_or(
            "APPROVAL_WAITS_AT_MOST_SECONDS",
            APPROVAL_WAITS_AT_MOST_SECONDS,
        )?)),
    );
    let gate = staff_gate(approving.clone(), tiers, money.clone(), &metrics)?;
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
    let old_payouts = old_payout_preview(database.pool().clone())
        .merge(old_payout_forecast(database.pool().clone(), zone));
    let seeded = payout_account_seed(
        database.pool().clone(),
        banking.clone(),
        &metrics,
        payouts_designated_first,
    )?;
    let named = first_payout_account_named(database.pool().clone(), banking.clone(), &metrics)?;
    let closure = old_payout_closure(
        database.pool().clone(),
        money.clone(),
        banking.clone(),
        &metrics,
    )?;
    let handovers = old_payout_handover(
        payments.clone(),
        database.pool().clone(),
        money,
        banking,
        &metrics,
    )?;
    Ok(App::with_database(
        router(
            payments,
            AMOUNT_MAX,
            approving,
            gate,
            read_model,
            database.pool().clone(),
            [checked.into(), payouts.into()]
                .into_iter()
                .chain(first_accounts.map(Into::into))
                .collect(),
        )
        .merge(previewed)
        .merge(old_payouts)
        .merge(closure)
        .merge(handovers)
        .merge(seeded)
        .merge(named),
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
    encryption: Aes,
) -> Result<Payments, reqwest::Error> {
    let payouts_stopped = metrics.gauge(PAYOUTS_STOPPED, PAYOUTS_STOPPED_HELP);
    let unpaid = UnpaidGauges::new(&metrics);
    let reconciliation = MerchantReconciliationGauges::new(&metrics);
    let client = HttpClient::new(NAME, metrics.clone(), policy.request_timeout)?;
    let direct = HttpClient::direct(NAME, metrics, policy.request_timeout)?;
    Ok(PaymentService::new(
        PgStore::new(database, payouts_stopped, unpaid, reconciliation)
            .with_payouts_due(policy.payouts_due),
        MembershipService::new(client.clone(), neighbours.membership),
        MoneyService::new(client, neighbours.money).with_direct_client(direct.clone()),
        BankingService::new(direct, neighbours.banking),
        Flow::new(flow, NAME),
        HttpWebhookSender::new(policy.webhook.private_addresses_allowed),
        encryption,
        Rules {
            fee_rate: policy.fee_rate,
            sweep: policy.sweep,
            reconcile_every: policy.merchant_reconcile_every,
        },
    )
    .with_webhook_policy(policy.webhook)
    .with_refund_policy(policy.refund)
    .with_negative_balance_overdue_after(policy.negative_balance_overdue_after)
    .with_payouts(policy.payouts))
}

fn payouts_due(in_batches: bool, zone: &BusinessZone) -> PayoutsDue {
    if in_batches {
        PayoutsDue::OnPayoutDays(zone.clone())
    } else {
        PayoutsDue::AtOnce
    }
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

pub async fn jobs(metrics: Metrics) -> Result<Database, Box<dyn Error>> {
    let money = config::url("SERVICE_MONEY_URL")?;
    let database = Database::from_env(&metrics).await?;
    upgrade(&database).await?;
    let pass = ledger_pass(
        database.pool().clone(),
        money,
        &metrics,
        instance(),
        PassTiming::default(),
    )?;
    check_the_payments(
        &Workers::new(&metrics),
        pass,
        database.pool().clone(),
        LOOK_FOR_THE_PASS_EVERY,
    );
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

pub type PaymentApprovals = Approvals<PaymentCarry<Payments>>;

pub fn approvals(
    payments: Arc<Payments>,
    pool: sqlx::PgPool,
    metrics: &Metrics,
    waits_at_most: Duration,
) -> Arc<PaymentApprovals> {
    Arc::new(Approvals {
        book: ApprovalBook::new(pool),
        carry: Arc::new(PaymentCarry {
            #[cfg(feature = "failpoints")]
            failpoints: payments.failpoints(),
            payments,
        }),
        gauges: ApprovalGauges::new(metrics),
        waits_at_most,
    })
}

pub fn staff_gate(
    approvals: Arc<PaymentApprovals>,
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
    payments: Arc<Payments>,
    amount_max: i64,
    approvals: Arc<PaymentApprovals>,
    gate: web::StaffGate,
    read_model: ReadModel,
    pool: sqlx::PgPool,
    scheduled: Vec<Scheduled>,
) -> Router {
    let pays_by_batch = payments.pays_by_batch();
    web::routes(payments, amount_max, gate)
        .merge(web::ledger_findings::routes(LedgerFindings::new(
            pool.clone(),
        )))
        .merge(web::payout_progress::routes(pool.clone(), pays_by_batch))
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

pub async fn watch_close_rules(payments: &Payments, disagree: &Gauge) {
    if let Ok(count) = payments.close_rules_disagree().await {
        disagree.set(count);
    }
}

pub struct Background {
    pub sweep_every: Duration,
    pub settle_every: Duration,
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
    settle_every: SETTLE_EVERY,
    merchant_reconcile_check_every: MERCHANT_RECONCILE_DUE_CHECK_EVERY,
    restart_after: RESTART_AFTER,
};

pub fn batch_payouts(
    payments: &Arc<Payments>,
    database: &Database,
    zone: BusinessZone,
    gauges: &SettlementGauges,
    pace: Pace,
) -> BatchPayouts {
    BatchPayouts::new(
        payments.clone(),
        database.pool().clone(),
        zone,
        instance(),
        pace,
        gauges.runs.clone(),
    )
}

pub fn pay_by_batch_in_background(workers: &Workers, payouts: BatchPayouts, pool: sqlx::PgPool) {
    workers.start(adapter::batch_payouts::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), payouts.clone(), LOOK_FOR_THE_BATCHES_EVERY)
    });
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
    switched_on: bool,
) -> Result<Router, reqwest::Error> {
    Ok(web::payout_account_seed::routes(PayoutAccountSeed::new(
        pool,
        BankingService::new(
            HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
            banking,
        ),
        switched_on,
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

pub fn old_payout_handover(
    payments: Arc<Payments>,
    pool: sqlx::PgPool,
    money: Url,
    banking: Url,
    metrics: &Metrics,
) -> Result<Router, reqwest::Error> {
    Ok(web::old_payout_handover::routes(OldPayoutHandovers::new(
        payments,
        pool,
        HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        money,
        HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        banking,
    )))
}

pub fn old_payout_closure(
    pool: sqlx::PgPool,
    money: Url,
    banking: Url,
    metrics: &Metrics,
) -> Result<Router, reqwest::Error> {
    Ok(web::old_payout_closure::routes(OldPayoutClosures::new(
        pool,
        HttpClient::new(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        money,
        HttpClient::direct(NAME, metrics.clone(), REQUEST_TIMEOUT)?,
        banking,
    )))
}

pub fn old_payout_forecast(pool: sqlx::PgPool, zone: BusinessZone) -> Router {
    web::old_payout_forecast::routes(OldPayoutForecast::new(pool, zone))
}

pub fn old_payout_preview(pool: sqlx::PgPool) -> Router {
    web::old_payout_preview::routes(OldPayoutPreview::new(pool))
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
    metrics: &Metrics,
    gauges: &SettlementGauges,
    background: Background,
) {
    let workers = Workers::new(metrics);
    let given_up = metrics.gauge(SWEEPS_GIVEN_UP, SWEEPS_GIVEN_UP_HELP);
    let disagree = metrics.gauge(CLOSE_RULES_DISAGREE, CLOSE_RULES_DISAGREE_HELP);
    let sweeping = payments.clone();
    workers.start("sweep", background.restart_after, move || {
        sweep_every(
            sweeping.clone(),
            given_up.clone(),
            disagree.clone(),
            background.sweep_every,
        )
    });
    let settling = payments.clone();
    let gauges = gauges.clone();
    workers.start("settle", background.restart_after, move || {
        settle_every(settling.clone(), gauges.clone(), background.settle_every)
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
    let reconciling = payments.clone();
    workers.start("reconcile-merchants", background.restart_after, move || {
        reconcile_merchants_on_schedule(
            reconciling.clone(),
            background.merchant_reconcile_check_every,
        )
    });
}

async fn sweep_every(payments: Arc<Payments>, given_up: Gauge, disagree: Gauge, every: Duration) {
    loop {
        sweep_once(&payments, &given_up).await;
        watch_close_rules(&payments, &disagree).await;
        sleep(every).await;
    }
}

#[derive(Clone)]
pub struct RefundGauges {
    requested: Gauge,
    requested_oldest: Gauge,
    no_wallet: Gauge,
    no_wallet_oldest: Gauge,
    awaiting_approval: Gauge,
    awaiting_approval_oldest: Gauge,
}

impl RefundGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            requested: metrics.gauge(REFUNDS_REQUESTED, REFUNDS_REQUESTED_HELP),
            requested_oldest: metrics
                .gauge(REFUNDS_REQUESTED_OLDEST, REFUNDS_REQUESTED_OLDEST_HELP),
            no_wallet: metrics.gauge(REFUNDS_NO_WALLET, REFUNDS_NO_WALLET_HELP),
            no_wallet_oldest: metrics
                .gauge(REFUNDS_NO_WALLET_OLDEST, REFUNDS_NO_WALLET_OLDEST_HELP),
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
        gauges.no_wallet.set(open.no_wallet_to_receive);
        gauges
            .no_wallet_oldest
            .set(open.oldest_no_wallet_age_seconds);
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
    runs: SettlementRuns,
}

impl SettlementGauges {
    pub fn new(metrics: &Metrics) -> Self {
        Self {
            negative: metrics.gauge(BALANCES_NEGATIVE, BALANCES_NEGATIVE_HELP),
            overdue: metrics.gauge(BALANCES_NEGATIVE_OVERDUE, BALANCES_NEGATIVE_OVERDUE_HELP),
            runs: SettlementRuns::new(metrics),
        }
    }
}

pub async fn settle_once(payments: &Payments, gauges: &SettlementGauges) {
    let run = payments
        .settle_paid_payments()
        .await
        .unwrap_or(SettlementRun::StoreFailed);
    if run == SettlementRun::StoreFailed {
        error!("Settlement stopped this run, because the payment store failed");
    }
    gauges.runs.count(run);
    let _ = payments.unpaid().await;
    if let Ok(negative) = payments.negative_balances().await {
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

async fn settle_every(payments: Arc<Payments>, gauges: SettlementGauges, every: Duration) {
    loop {
        settle_once(&payments, &gauges).await;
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
    fn a_payout_is_due_on_its_payout_day_only_while_the_batches_are_on() {
        let zone = BusinessZone::named("Asia/Tokyo").unwrap();
        assert_eq!(payouts_due(false, &zone), PayoutsDue::AtOnce);
        assert_eq!(
            payouts_due(true, &zone),
            PayoutsDue::OnPayoutDays(zone.clone())
        );
    }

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
