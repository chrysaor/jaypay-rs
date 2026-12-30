#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {
        fail_parallel::fail_point_async!($banking.failpoints.clone(), $crate::failpoints::$name)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

pub use adapter::web::remittance_router;

#[cfg(feature = "failpoints")]
pub mod failpoints {
    pub use fail_parallel::FailPointRegistry;

    pub const TRANSFER_BEFORE_BANK: &str = "transfer-before-bank";
    pub const TRANSFER_AFTER_BANK: &str = "transfer-after-bank";
    pub const TRANSFER_AFTER_SETTLE: &str = "transfer-after-settle";

    pub const OF_A_TRANSFER: &[&str] = &[
        TRANSFER_BEFORE_BANK,
        TRANSFER_AFTER_BANK,
        TRANSFER_AFTER_SETTLE,
    ];

    pub const INQUIRY_BEFORE_BANK: &str = "inquiry-before-bank";
    pub const INQUIRY_AFTER_BANK: &str = "inquiry-after-bank";
    pub const INQUIRY_AFTER_NOTE: &str = "inquiry-after-note";

    pub const OF_AN_INQUIRY: &[&str] =
        &[INQUIRY_BEFORE_BANK, INQUIRY_AFTER_BANK, INQUIRY_AFTER_NOTE];

    pub const REGISTER_AFTER_STORE: &str = "register-after-store";
}

use std::{env, error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_business_zone::BusinessZone;
use jaypay_common::{
    business_zone, config,
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    jobs::{self, Every},
    metrics::Metrics,
    server::App,
    workers::{RESTART_AFTER, Workers},
};

use time::Time;
use tokio::time::sleep;
use tracing::warn;

use crate::{
    adapter::{
        account_notices::{AccountNotices, Pace},
        bank::PretendBank,
        membership::MembershipService,
        payout_delivery::Delivery,
        payout_designation::PgDesignations,
        persistence::{PgBanking, migrations},
        remittance::RemittanceService,
        statements::{PgStatements, StatementGauges},
        web,
    },
    application::{
        Bank, BankingService, SendTiming, StatementReconciliation, StatementSchedule, Statements,
        payout_accounts::PayoutAccounts,
    },
    domain::{CompanyAccount, time_of_day_named},
};

pub const NAME: &str = "banking-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const PAYOUT_BATCH_AMOUNT_MAX: i64 = 100_000_000_000;
pub const COMPANY_BANK_NAME: &str = "jaypay-company";
pub const COMPANY_BANK_ACCOUNT_NUMBER: &str = "123-333-9999";
pub const BANK_ANSWER_SECONDS: &str = "BANKING_BANK_ANSWER_SECONDS";
pub const TRANSFER_LEASE_SECONDS: &str = "BANKING_TRANSFER_LEASE_SECONDS";
pub const REFUSED_BUT_MOVED: &str = "jaypay_bank_transfers_refused_but_moved";
pub const REFUSED_BUT_MOVED_HELP: &str =
    "Bank transfers the bank refused although their money moved, which are never sent again";
pub const STATEMENT_RECONCILE_AT: &str = "BANKING_STATEMENT_RECONCILE_AT";
pub const STATEMENT_RECONCILE_AT_UNSET: &str = "06:00";
pub const STATEMENT_RECHECK_DAYS: &str = "BANKING_STATEMENT_RECHECK_DAYS";
pub const STATEMENT_RECHECK_DAYS_UNSET: u32 = 5;
pub const STATEMENT_RECHECK_DAYS_MOST: u32 = 31;
pub const STATEMENT_DUE_CHECK_EVERY: Duration = Duration::from_secs(60);
pub const DIFFERENCES_UNRESOLVED: &str = "jaypay_bank_statement_differences_unresolved";
pub const DIFFERENCES_UNRESOLVED_HELP: &str =
    "Differences between the statement of the bank and the bank transfers that nobody has resolved";
pub const DISAGREEMENTS_OPEN: &str = "jaypay_bank_statement_disagreements_open";
pub const DISAGREEMENTS_OPEN_HELP: &str =
    "Open disagreements between what the bank said of its statements and what is kept";
pub const DAYS_NOT_RECONCILED: &str = "jaypay_bank_statement_days_not_reconciled";
pub const DAYS_NOT_RECONCILED_HELP: &str =
    "Closed days whose statement of the bank has not been reconciled with the bank transfers";
pub const TELL_EVERY: Duration = Duration::from_secs(10 * 60);
pub const TELL_OF_THE_LAST: Duration = Duration::from_secs(24 * 60 * 60);
pub const TELL_AT_ONCE: u32 = 100;
pub const TELL_LEASE: Duration = Duration::from_secs(300);
pub const LOOK_TO_TELL_EVERY: Duration = Duration::from_secs(60);
pub const ACCOUNT_NOTICES: Pace = Pace {
    of_the_last: TELL_OF_THE_LAST,
    every: Every {
        period: TELL_EVERY,
        offset: Duration::ZERO,
    },
    at_once: TELL_AT_ONCE,
    lease: TELL_LEASE,
};
const LONGEST_SECONDS: u64 = 3600;

pub type Reconciliation = web::Reconciliation<PretendBank>;

pub type Banking = web::Banking<PretendBank>;

pub fn company_account() -> CompanyAccount {
    CompanyAccount {
        bank_name: COMPANY_BANK_NAME.to_owned(),
        bank_account_number: COMPANY_BANK_ACCOUNT_NUMBER.to_owned(),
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

pub fn send_timing(bank_answer: Option<&str>, lease: Option<&str>) -> Result<SendTiming, String> {
    let unset = SendTiming::default();
    let bank_answer = seconds(BANK_ANSWER_SECONDS, bank_answer, unset.bank_answer)?;
    let lease = seconds(TRANSFER_LEASE_SECONDS, lease, unset.lease)?;
    if lease <= bank_answer {
        return Err(format!(
            "{TRANSFER_LEASE_SECONDS} is {} and must be more than {BANK_ANSWER_SECONDS}, {}",
            lease.as_secs(),
            bank_answer.as_secs()
        ));
    }
    Ok(SendTiming {
        lease,
        bank_answer,
        ..unset
    })
}

pub fn reconcile_at(set: Option<&str>) -> Result<Time, String> {
    let set = set.unwrap_or(STATEMENT_RECONCILE_AT_UNSET);
    time_of_day_named(set).ok_or_else(|| {
        format!("{STATEMENT_RECONCILE_AT} is {set}, not a time of day written as HH:MM")
    })
}

pub fn recheck_days(set: Option<&str>) -> Result<u32, String> {
    let Some(set) = set else {
        return Ok(STATEMENT_RECHECK_DAYS_UNSET);
    };
    set.parse::<u32>()
        .ok()
        .filter(|days| *days <= STATEMENT_RECHECK_DAYS_MOST)
        .ok_or_else(|| {
            format!(
                "{STATEMENT_RECHECK_DAYS} is {set}, not a whole number of days from 0 to {STATEMENT_RECHECK_DAYS_MOST}"
            )
        })
}

pub fn reconciliation<T: Statements>(
    database: Database,
    bank: T,
    zone: BusinessZone,
    reconcile_at: Time,
    recheck_days: u32,
    metrics: &Metrics,
) -> web::Reconciliation<T> {
    StatementReconciliation::new(
        PgStatements::new(
            database,
            zone.clone(),
            StatementGauges {
                differences_open: metrics
                    .gauge(DIFFERENCES_UNRESOLVED, DIFFERENCES_UNRESOLVED_HELP),
                disagreements_open: metrics.gauge(DISAGREEMENTS_OPEN, DISAGREEMENTS_OPEN_HELP),
                days_not_reconciled: metrics.gauge(DAYS_NOT_RECONCILED, DAYS_NOT_RECONCILED_HELP),
            },
        ),
        bank,
        COMPANY_BANK_ACCOUNT_NUMBER,
        StatementSchedule {
            reconcile_at,
            bank_answer: SendTiming::default().bank_answer,
            recheck_days,
            zone,
        },
    )
}

pub async fn reconcile_statements_once<T: Statements>(reconciliation: &web::Reconciliation<T>) {
    if reconciliation.reconcile_due_days().await.is_err() {
        warn!(
            "The statements of the bank were not reconciled in this check, because the banking store failed"
        );
    }
}

pub fn reconcile_statements_in_background<T: Statements + 'static>(
    reconciliation: &Arc<web::Reconciliation<T>>,
    metrics: &Metrics,
    every: Duration,
    restart_after: Duration,
) {
    let reconciling = reconciliation.clone();
    Workers::new(metrics).start("reconcile-bank-statements", restart_after, move || {
        reconcile_statements_on_schedule(reconciling.clone(), every)
    });
}

async fn reconcile_statements_on_schedule<T: Statements>(
    reconciliation: Arc<web::Reconciliation<T>>,
    every: Duration,
) {
    loop {
        reconcile_statements_once(&reconciliation).await;
        sleep(every).await;
    }
}

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let money = config::url("SERVICE_MONEY_URL")?;
    let prepare_payouts = config::switch("BANKING_PREPARE_PAYOUTS")?;
    let remittance = prepare_payouts
        .then(|| config::url("SERVICE_REMITTANCE_URL"))
        .transpose()?;
    let simulate_payouts = config::switch("BANKING_SIMULATE_PAYOUTS")?;
    if simulate_payouts && !prepare_payouts {
        return Err("BANKING_SIMULATE_PAYOUTS requires BANKING_PREPARE_PAYOUTS".into());
    }
    let deliver_evidence = config::switch("BANKING_DELIVER_PAYOUT_EVIDENCE")?;
    let keep_payout_accounts = config::switch("BANKING_PAYOUT_ACCOUNTS")?;
    if prepare_payouts && !keep_payout_accounts {
        return Err("BANKING_PREPARE_PAYOUTS requires BANKING_PAYOUT_ACCOUNTS".into());
    }
    let timing = send_timing(
        env::var(BANK_ANSWER_SECONDS).ok().as_deref(),
        env::var(TRANSFER_LEASE_SECONDS).ok().as_deref(),
    )?;
    let reconcile_at = reconcile_at(env::var(STATEMENT_RECONCILE_AT).ok().as_deref())?;
    let recheck_days = recheck_days(env::var(STATEMENT_RECHECK_DAYS).ok().as_deref())?;
    let zone = business_zone::from_env()?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    business_zone::known_to(database.pool(), &zone).await?;
    let statements = Arc::new(reconciliation(
        database.clone(),
        PretendBank::new(database.clone(), zone.clone()),
        zone.clone(),
        reconcile_at,
        recheck_days,
        &metrics,
    ));
    reconcile_statements_in_background(
        &statements,
        &metrics,
        STATEMENT_DUE_CHECK_EVERY,
        RESTART_AFTER,
    );
    let notices = account_notices(
        &database,
        membership.clone(),
        metrics.clone(),
        REQUEST_TIMEOUT,
        ACCOUNT_NOTICES,
    )?;
    tell_of_confirmed_accounts_in_background(&database, notices.clone(), &metrics);
    let banking = banking_with_remittance(
        database.clone(),
        membership,
        PretendBank::new(database.clone(), zone.clone()),
        metrics.clone(),
        REQUEST_TIMEOUT,
        remittance,
    )?
    .with_timing(timing);
    let _ = banking.recount_refused_but_moved().await;
    let dispatch = if prepare_payouts {
        let client = adapter::dispatch_grant::Client::new(
            database.clone(),
            metrics.clone(),
            money.clone(),
            zone.clone(),
        )?;
        Some(if simulate_payouts {
            client.with_simulated_payouts()
        } else {
            client
        })
    } else {
        None
    };
    let payout_accounts = if keep_payout_accounts {
        payout_account_routes(
            database.clone(),
            zone.clone(),
            PretendBank::new(database.clone(), zone.clone()),
        )
    } else {
        Router::new()
    };
    if deliver_evidence {
        let delivery = Delivery::new(database.clone(), metrics.clone(), money, zone)?;
        Workers::new(&metrics).start("deliver-payout-evidence", RESTART_AFTER, move || {
            delivery.clone().run()
        });
    }
    Ok(App::with_database(
        banking_routes(Arc::new(banking), dispatch)
            .merge(web::statement_routes(statements))
            .merge(job_routes(&database, notices))
            .merge(payout_accounts),
        metrics,
        database,
    ))
}

fn instance() -> String {
    env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().chars().take(200).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{NAME}-{}", std::process::id()))
}

pub fn account_notices(
    database: &Database,
    membership: Url,
    metrics: Metrics,
    request_timeout: Duration,
    pace: Pace,
) -> Result<AccountNotices<MembershipService>, Box<dyn Error>> {
    Ok(AccountNotices::new(
        database.pool().clone(),
        MembershipService::new(HttpClient::new(NAME, metrics, request_timeout)?, membership),
        instance(),
        pace,
    ))
}

pub fn tell_of_confirmed_accounts_in_background(
    database: &Database,
    notices: AccountNotices<MembershipService>,
    metrics: &Metrics,
) {
    let pool = database.pool().clone();
    Workers::new(metrics).start(adapter::account_notices::JOB, RESTART_AFTER, move || {
        jobs::look_every(pool.clone(), notices.clone(), LOOK_TO_TELL_EVERY)
    });
}

pub fn job_routes(database: &Database, notices: AccountNotices<MembershipService>) -> Router {
    jobs::routes("/banking", database.pool().clone(), notices)
}

pub fn banking<B: Bank>(
    database: Database,
    membership: Url,
    bank: B,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<web::Banking<B>, Box<dyn Error>> {
    banking_with_remittance(database, membership, bank, metrics, request_timeout, None)
}

pub fn banking_with_remittance<B: Bank>(
    database: Database,
    membership: Url,
    bank: B,
    metrics: Metrics,
    request_timeout: Duration,
    remittance: Option<Url>,
) -> Result<web::Banking<B>, Box<dyn Error>> {
    let remittances = remittance
        .map(|url| {
            HttpClient::direct(NAME, metrics.clone(), request_timeout)
                .map(|client| RemittanceService::new(client, url))
        })
        .transpose()?;
    Ok(BankingService::new(
        PgBanking::new(
            database,
            metrics.gauge(REFUSED_BUT_MOVED, REFUSED_BUT_MOVED_HELP),
        ),
        bank,
        MembershipService::new(HttpClient::new(NAME, metrics, request_timeout)?, membership),
        company_account(),
        remittances,
    ))
}

pub fn banking_routes<B: Bank + 'static>(
    banking: Arc<web::Banking<B>>,
    dispatch: Option<adapter::dispatch_grant::Client>,
) -> Router {
    match dispatch {
        Some(client) => {
            remittance_router(banking).merge(adapter::payout_preparation::routes(client))
        }
        None => router(banking),
    }
}

pub fn payout_account_routes<B: Bank + 'static>(
    database: Database,
    zone: BusinessZone,
    bank: B,
) -> Router {
    adapter::payout_account::routes(Arc::new(PayoutAccounts::new(
        PgDesignations::new(database, zone),
        bank,
        company_account(),
    )))
}

pub fn router<B: Bank + 'static>(banking: Arc<web::Banking<B>>) -> Router {
    web::routes(banking)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statement_is_reconciled_at_six_unless_another_time_of_day_is_set() {
        assert_eq!(reconcile_at(None), Ok(Time::from_hms(6, 0, 0).unwrap()));
        assert_eq!(
            reconcile_at(Some("23:30")),
            Ok(Time::from_hms(23, 30, 0).unwrap())
        );
        assert_eq!(
            reconcile_at(Some("6")),
            Err(
                "BANKING_STATEMENT_RECONCILE_AT is 6, not a time of day written as HH:MM"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_reconciled_day_is_asked_again_for_5_days_unless_set_from_0_to_31() {
        assert_eq!(recheck_days(None), Ok(5));
        assert_eq!(recheck_days(Some("0")), Ok(0));
        assert_eq!(recheck_days(Some("31")), Ok(31));
        assert_eq!(
            recheck_days(Some("32")),
            Err(
                "BANKING_STATEMENT_RECHECK_DAYS is 32, not a whole number of days from 0 to 31"
                    .to_owned()
            )
        );
        assert!(recheck_days(Some("a week")).is_err());
    }

    #[test]
    fn the_bank_gets_30_seconds_and_the_lease_60_when_nothing_is_set() {
        let timing = send_timing(None, None).unwrap();

        assert_eq!(timing.bank_answer, Duration::from_secs(30));
        assert_eq!(timing.lease, Duration::from_secs(60));
        assert_eq!(timing, SendTiming::default());
    }

    #[test]
    fn the_wait_for_the_bank_and_the_lease_are_read_as_whole_seconds() {
        let timing = send_timing(Some("45"), Some("90")).unwrap();

        assert_eq!(timing.bank_answer, Duration::from_secs(45));
        assert_eq!(timing.lease, Duration::from_secs(90));
        assert_eq!(
            send_timing(Some("5"), None).unwrap().lease,
            Duration::from_secs(60)
        );
    }

    #[test]
    fn a_time_that_is_not_a_whole_number_of_seconds_from_1_to_an_hour_is_refused() {
        for refused in ["", "0", "-1", "1.5", "soon", "3601"] {
            assert_eq!(
                send_timing(Some(refused), Some("3600")),
                Err(format!(
                    "{BANK_ANSWER_SECONDS} is {refused}, not a whole number of seconds from 1 to 3600"
                )),
            );
            assert!(send_timing(None, Some(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_lease_that_does_not_outlast_the_wait_for_the_bank_is_refused() {
        assert_eq!(
            send_timing(Some("30"), Some("30")),
            Err(
                "BANKING_TRANSFER_LEASE_SECONDS is 30 and must be more than BANKING_BANK_ANSWER_SECONDS, 30"
                    .to_owned()
            )
        );
        assert!(send_timing(Some("61"), None).is_err());
        assert!(send_timing(None, Some("20")).is_err());
    }
}
