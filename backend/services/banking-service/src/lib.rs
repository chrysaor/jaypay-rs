#[cfg(feature = "failpoints")]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {
        fail_parallel::fail_point!($banking.failpoints.clone(), $crate::failpoints::$name)
    };
}

#[cfg(not(feature = "failpoints"))]
macro_rules! failpoint {
    ($banking:expr, $name:ident) => {};
}

pub mod adapter;
pub mod application;
pub mod domain;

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
}

use std::{env, error::Error, sync::Arc, time::Duration};

use axum::Router;
use jaypay_common::{
    config,
    database::Database,
    http_client::{HttpClient, REQUEST_TIMEOUT, Url},
    metrics::Metrics,
    server::App,
};

use crate::{
    adapter::{
        bank::PretendBank,
        membership::MembershipService,
        persistence::{PgBanking, migrations},
        web,
    },
    application::{Bank, BankingService, SendTiming},
    domain::CompanyAccount,
};

pub const NAME: &str = "banking-service";
pub const AMOUNT_MAX: i64 = 10_000_000;
pub const COMPANY_BANK_NAME: &str = "jaypay-company";
pub const COMPANY_BANK_ACCOUNT_NUMBER: &str = "123-333-9999";
pub const BANK_ANSWER_SECONDS: &str = "BANKING_BANK_ANSWER_SECONDS";
pub const TRANSFER_LEASE_SECONDS: &str = "BANKING_TRANSFER_LEASE_SECONDS";
pub const REFUSED_BUT_MOVED: &str = "jaypay_bank_transfers_refused_but_moved";
pub const REFUSED_BUT_MOVED_HELP: &str =
    "Bank transfers the bank refused although their money moved, which are never sent again";
const LONGEST_SECONDS: u64 = 3600;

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

pub async fn app(metrics: Metrics) -> Result<App, Box<dyn Error>> {
    let membership = config::url("SERVICE_MEMBERSHIP_URL")?;
    let timing = send_timing(
        env::var(BANK_ANSWER_SECONDS).ok().as_deref(),
        env::var(TRANSFER_LEASE_SECONDS).ok().as_deref(),
    )?;
    let database = Database::from_env(&metrics).await?;
    database.migrate(migrations()).await?;
    let banking = banking(
        database.clone(),
        membership,
        PretendBank::new(database.clone()),
        metrics.clone(),
        REQUEST_TIMEOUT,
    )?
    .with_timing(timing);
    let _ = banking.recount_refused_but_moved().await;
    Ok(App::with_database(
        router(Arc::new(banking)),
        metrics,
        database,
    ))
}

pub fn banking<B: Bank>(
    database: Database,
    membership: Url,
    bank: B,
    metrics: Metrics,
    request_timeout: Duration,
) -> Result<web::Banking<B>, Box<dyn Error>> {
    Ok(BankingService::new(
        PgBanking::new(
            database,
            metrics.gauge(REFUSED_BUT_MOVED, REFUSED_BUT_MOVED_HELP),
        ),
        bank,
        MembershipService::new(HttpClient::new(NAME, metrics, request_timeout)?, membership),
        company_account(),
    ))
}

pub fn router<B: Bank + 'static>(banking: Arc<web::Banking<B>>) -> Router {
    web::routes(banking)
}

#[cfg(test)]
mod tests {
    use super::*;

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
