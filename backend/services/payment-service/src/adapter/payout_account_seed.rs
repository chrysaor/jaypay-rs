use std::{collections::BTreeMap, sync::Arc};

use jaypay_common::paging::KeyPage;
use sqlx::{FromRow, PgPool};
use tracing::info;
use uuid::Uuid;

use super::banking::BankingService;
use crate::{
    application::Bank,
    domain::{AccountOnFile, MembershipId, Reason},
};

const NO_FUNDING_ACCOUNT: &str = "NO_FUNDING_ACCOUNT";

const ADMITTED: &str = "SELECT merchant_id, EXISTS (SELECT 1 FROM first_payout_account noted \
         WHERE noted.merchant_id = merchant_admission.merchant_id) AS noted \
     FROM merchant_admission WHERE merchant_id > $1 ORDER BY merchant_id LIMIT $2";
const NOTE: &str = "INSERT INTO first_payout_account \
       (merchant_id, account_registration, source, outcome, last_answer, concluded_at, \
        seed_run, staff, reason_code, reason, reference) \
     VALUES ($1, $2, 'SEED', \
        CASE WHEN $2::bigint IS NULL THEN 'REFUSED' END, \
        CASE WHEN $2::bigint IS NULL THEN $3 END, \
        CASE WHEN $2::bigint IS NULL THEN clock_timestamp() END, \
        $4, $5, $6, $7, $8) \
     ON CONFLICT (merchant_id) DO NOTHING";

#[derive(FromRow)]
struct Admitted {
    merchant_id: i64,
    noted: bool,
}

enum Found {
    Registration(i64),
    NoFundingAccount,
    NotAnswered,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seeded {
    pub fixed: u64,
    pub refused: BTreeMap<&'static str, u64>,
    pub skipped: u64,
    pub noted_before: u64,
    pub next_after: Option<String>,
}

#[derive(Clone)]
pub struct PayoutAccountSeed {
    pool: PgPool,
    bank: Arc<BankingService>,
    switched_on: bool,
}

impl PayoutAccountSeed {
    pub fn new(pool: PgPool, bank: BankingService, switched_on: bool) -> Self {
        Self {
            pool,
            bank: Arc::new(bank),
            switched_on,
        }
    }

    pub fn switched_on(&self) -> bool {
        self.switched_on
    }

    pub async fn page(
        &self,
        page: &KeyPage,
        run_id: Uuid,
        reason: &Reason,
    ) -> Result<Seeded, sqlx::Error> {
        let admitted: Vec<Admitted> = sqlx::query_as(ADMITTED)
            .bind(page.after.unwrap_or_default())
            .bind(page.one_more())
            .fetch_all(&self.pool)
            .await?;
        let listed = page.cut(admitted, |merchant| merchant.merchant_id);
        let mut seeded = Seeded {
            next_after: listed.next_after,
            ..Seeded::default()
        };
        for merchant in &listed.items {
            if merchant.noted {
                seeded.noted_before += 1;
                continue;
            }
            let registration = match self.funding_account_of(merchant.merchant_id).await {
                Found::NotAnswered => {
                    seeded.skipped += 1;
                    continue;
                }
                Found::Registration(registration) => Some(registration),
                Found::NoFundingAccount => None,
            };
            let written = sqlx::query(NOTE)
                .bind(merchant.merchant_id)
                .bind(registration)
                .bind(NO_FUNDING_ACCOUNT)
                .bind(run_id)
                .bind(&reason.staff)
                .bind(reason.code.as_str())
                .bind(&reason.note)
                .bind(reason.reference.as_deref())
                .execute(&self.pool)
                .await?
                .rows_affected();
            match (written, registration) {
                (0, _) => seeded.noted_before += 1,
                (_, Some(_)) => seeded.fixed += 1,
                (_, None) => *seeded.refused.entry(NO_FUNDING_ACCOUNT).or_default() += 1,
            }
            if written > 0 {
                info!(
                    merchant_id = merchant.merchant_id,
                    run = %run_id,
                    staff = reason.staff,
                    account_registration = registration,
                    "The seed noted the first payout account of merchant {}",
                    merchant.merchant_id
                );
            }
        }
        Ok(seeded)
    }

    async fn funding_account_of(&self, merchant_id: i64) -> Found {
        let Some(merchant) = MembershipId::parse(&merchant_id.to_string()) else {
            return Found::NotAnswered;
        };
        match self.bank.registered_account(&merchant).await {
            Ok(AccountOnFile::Valid(_, Some(registration))) => Found::Registration(registration),
            Ok(AccountOnFile::Missing) => Found::NoFundingAccount,
            Ok(AccountOnFile::Valid(_, None)) | Err(_) => Found::NotAnswered,
        }
    }
}
