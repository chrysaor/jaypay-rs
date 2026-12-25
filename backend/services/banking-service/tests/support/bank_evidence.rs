pub use banking_service::adapter::bank_evidence::*;

use banking_service::{
    adapter::{bank_evidence, payout_attempt::Attempt},
    domain::BankLookup,
};
use jaypay_common::database::Database;
use time::OffsetDateTime;

use super::business_zone;

pub async fn observe(
    database: &Database,
    attempt: &Attempt<'_>,
    answer: Option<&BankLookup>,
) -> Result<bool, sqlx::Error> {
    bank_evidence::observe(database, attempt, answer, &business_zone()).await
}

pub async fn inspect_movement<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<MovementEvidence<'a>, sqlx::Error> {
    bank_evidence::inspect_movement(database, attempt, company_account, &business_zone()).await
}

pub async fn open_evidence_case(
    database: &Database,
    attempt: &Attempt<'_>,
    company_account: &str,
    assignee: &str,
    review_at: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    bank_evidence::open_evidence_case(
        database,
        attempt,
        company_account,
        &business_zone(),
        assignee,
        review_at,
    )
    .await
}

pub async fn prove_movement<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<Option<Movement<'a>>, sqlx::Error> {
    bank_evidence::prove_movement(database, attempt, company_account, &business_zone()).await
}

pub async fn prove_return<'a>(
    database: &Database,
    attempt: &'a Attempt<'a>,
    company_account: &str,
) -> Result<Option<Return<'a>>, sqlx::Error> {
    bank_evidence::prove_return(database, attempt, company_account, &business_zone()).await
}
