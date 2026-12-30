use jaypay_common::{
    http_client::{HttpClient, Method, Url},
    paging::{KeyPage, Queued},
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use tracing::warn;

const ROUTE: &str = "/banking/payout-accounts/{merchantId}/designation/preview";
const ADMITTED: &str = "SELECT merchant_id, business_number FROM merchant_admission \
     WHERE merchant_id > $1 ORDER BY merchant_id LIMIT $2";

#[derive(FromRow)]
struct Admitted {
    merchant_id: i64,
    business_number: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Asked<'a> {
    holder_business_number: &'a str,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Previewed {
    pub merchant_id: String,
    pub outcome: String,
    pub account_registration: Option<String>,
}

#[derive(Debug)]
pub enum NotPreviewed {
    Store(sqlx::Error),
    BankingDidNotAnswer,
}

#[derive(Clone)]
pub struct PayoutAccountPreview {
    pool: PgPool,
    client: HttpClient,
    banking: Url,
}

impl PayoutAccountPreview {
    pub fn new(pool: PgPool, client: HttpClient, banking: Url) -> Self {
        Self {
            pool,
            client,
            banking,
        }
    }

    pub async fn page(&self, page: &KeyPage) -> Result<Queued<Previewed>, NotPreviewed> {
        let admitted: Vec<Admitted> = sqlx::query_as(ADMITTED)
            .bind(page.after.unwrap_or_default())
            .bind(page.one_more())
            .fetch_all(&self.pool)
            .await
            .map_err(NotPreviewed::Store)?;
        let listed = page.cut(admitted, |merchant| merchant.merchant_id);
        let mut items = Vec::with_capacity(listed.items.len());
        for merchant in &listed.items {
            items.push(self.of(merchant).await?);
        }
        Ok(Queued {
            items,
            next_after: listed.next_after,
        })
    }

    async fn of(&self, merchant: &Admitted) -> Result<Previewed, NotPreviewed> {
        let number = merchant.merchant_id.to_string();
        let reply = self
            .client
            .exchange(Method::POST, &self.banking, ROUTE, &[&number], |builder| {
                builder.json(&Asked {
                    holder_business_number: &merchant.business_number,
                })
            })
            .await
            .map_err(|unanswered| {
                warn!(merchant_id = merchant.merchant_id, error = %unanswered, "banking-service did not answer the preview of a payout account");
                NotPreviewed::BankingDidNotAnswer
            })?;
        serde_json::from_slice::<Previewed>(&reply.body)
            .ok()
            .filter(|answer| reply.status.is_success() && answer.merchant_id == number)
            .ok_or_else(|| {
                warn!(
                    merchant_id = merchant.merchant_id,
                    status = reply.status.as_u16(),
                    "banking-service answered the preview of a payout account with nothing this version reads"
                );
                NotPreviewed::BankingDidNotAnswer
            })
    }
}
