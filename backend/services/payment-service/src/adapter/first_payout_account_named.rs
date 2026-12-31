use jaypay_common::http_client::{HttpClient, Method, Url};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use tracing::{info, warn};

const ROUTE: &str = "/banking/payout-accounts/{merchantId}/designation";
const SOURCE: &str = "MERCHANT";
const ANOTHER_ACCOUNT_KEPT: &str = "PAYOUT_ACCOUNT_CHANGED";
const OLD_SENDER_OPEN: &str = "OLD_PAYOUT_SENDER_NOT_CLOSED";
const REFUSALS_OF_THE_ACCOUNT: [&str; 6] = [
    "BANK_ACCOUNT_HOLDER_MISMATCH",
    "BANK_ACCOUNT_NOT_CONFIRMED",
    "BANK_ACCOUNT_SUSPENDED",
    "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
    "INVALID_BANK_ACCOUNT",
    "INVALID_PAYOUT_ACCOUNT",
];

const STANDING: &str = "SELECT merchant_admission.business_number, noted.outcome, \
       noted.merchant_named_at IS NOT NULL AS named \
     FROM merchant JOIN merchant_admission USING (merchant_id) \
     LEFT JOIN first_payout_account noted USING (merchant_id) \
     WHERE merchant_id = $1";
const ASKED: &str = "UPDATE first_payout_account \
     SET merchant_asks_open = merchant_asks_open + 1, merchant_asked_at = clock_timestamp() \
     WHERE merchant_id = $1 AND outcome = 'REFUSED'";
const NOT_KEPT: &str = "UPDATE first_payout_account \
     SET merchant_asks_open = merchant_asks_open - 1 \
     WHERE merchant_id = $1 AND outcome = 'REFUSED' AND merchant_asks_open > 0";
const NAMED: &str = "UPDATE first_payout_account \
     SET outcome = 'DESIGNATED', concluded_at = clock_timestamp(), \
         merchant_named_at = clock_timestamp(), merchant_asks_open = 0 \
     WHERE merchant_id = $1 AND outcome = 'REFUSED'";

#[derive(FromRow)]
struct Standing {
    business_number: String,
    outcome: Option<String>,
    named: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Asked<'a> {
    bank_code: &'a str,
    bank_account_number: &'a str,
    holder_business_number: &'a str,
    source: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refused {
    error: String,
    #[serde(default)]
    payout_account: Option<Value>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Named {
    Kept(Value),
    AlreadyDesignated(Option<Value>),
    BeingDesignated,
    NotOpen,
    AccountRefused(&'static str),
    NotAnswered,
    NoMerchant,
}

#[derive(Clone)]
pub struct FirstPayoutAccountNamed {
    pool: PgPool,
    client: HttpClient,
    banking: Url,
}

pub(crate) async fn ended_by_its_merchant(
    pool: &PgPool,
    merchant_id: i64,
) -> Result<bool, sqlx::Error> {
    let ended = sqlx::query(NAMED)
        .bind(merchant_id)
        .execute(pool)
        .await?
        .rows_affected()
        > 0;
    if ended {
        info!(
            merchant_id,
            "Merchant {merchant_id} named its first payout account itself"
        );
    }
    Ok(ended)
}

fn of_the_merchant(account: Value, merchant: &str) -> Option<Value> {
    let named = account.get("merchantId").and_then(Value::as_str) == Some(merchant);
    let revised = account
        .get("revision")
        .and_then(Value::as_i64)
        .is_some_and(|revision| revision > 0);
    (named && revised).then_some(account)
}

impl FirstPayoutAccountNamed {
    pub fn new(pool: PgPool, client: HttpClient, banking: Url) -> Self {
        Self {
            pool,
            client,
            banking,
        }
    }

    pub async fn name(
        &self,
        merchant_id: i64,
        bank_code: &str,
        account_number: &str,
    ) -> Result<Named, sqlx::Error> {
        let standing: Option<Standing> = sqlx::query_as(STANDING)
            .bind(merchant_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(standing) = standing else {
            return Ok(Named::NoMerchant);
        };
        match (standing.outcome.as_deref(), standing.named) {
            (Some("REFUSED"), _) | (Some("DESIGNATED"), true) => {}
            (Some("DESIGNATED"), false) => return Ok(Named::AlreadyDesignated(None)),
            _ => return Ok(Named::BeingDesignated),
        }
        let marked = sqlx::query(ASKED)
            .bind(merchant_id)
            .execute(&self.pool)
            .await?
            .rows_affected()
            > 0;
        let named = self
            .asked(merchant_id, bank_code, account_number, &standing)
            .await?;
        if marked && matches!(named, Named::NotOpen | Named::AccountRefused(_)) {
            sqlx::query(NOT_KEPT)
                .bind(merchant_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(named)
    }

    async fn asked(
        &self,
        merchant_id: i64,
        bank_code: &str,
        account_number: &str,
        standing: &Standing,
    ) -> Result<Named, sqlx::Error> {
        let merchant = merchant_id.to_string();
        let asked = Asked {
            bank_code,
            bank_account_number: account_number,
            holder_business_number: &standing.business_number,
            source: SOURCE,
        };
        let reply = match self
            .client
            .exchange(
                Method::POST,
                &self.banking,
                ROUTE,
                &[&merchant],
                |builder| builder.json(&asked),
            )
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(merchant_id, error = %unanswered, "banking-service did not answer the first payout account a merchant named");
                return Ok(Named::NotAnswered);
            }
        };
        if reply.status.is_success() {
            let kept = serde_json::from_slice::<Value>(&reply.body)
                .ok()
                .and_then(|account| of_the_merchant(account, &merchant));
            let Some(kept) = kept else {
                warn!(
                    merchant_id,
                    "banking-service answered the first payout account a merchant named with nothing this version reads"
                );
                return Ok(Named::NotAnswered);
            };
            ended_by_its_merchant(&self.pool, merchant_id).await?;
            return Ok(Named::Kept(kept));
        }
        let refused = serde_json::from_slice::<Refused>(&reply.body).ok();
        let code = refused
            .as_ref()
            .map_or("", |refused| refused.error.as_str());
        if reply.status == StatusCode::CONFLICT && code == ANOTHER_ACCOUNT_KEPT {
            ended_by_its_merchant(&self.pool, merchant_id).await?;
            return Ok(Named::AlreadyDesignated(
                refused
                    .and_then(|refused| refused.payout_account)
                    .and_then(|account| of_the_merchant(account, &merchant)),
            ));
        }
        if reply.status == StatusCode::CONFLICT && code == OLD_SENDER_OPEN {
            return Ok(Named::NotOpen);
        }
        if let Some(known) = REFUSALS_OF_THE_ACCOUNT
            .into_iter()
            .find(|known| *known == code)
        {
            return Ok(Named::AccountRefused(known));
        }
        warn!(
            merchant_id,
            status = reply.status.as_u16(),
            answer = code,
            "banking-service did not take the first payout account a merchant named"
        );
        Ok(Named::NotAnswered)
    }
}
