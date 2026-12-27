use std::sync::Arc;

use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    routing::post,
};
use jaypay_business_zone::BusinessZone;
use jaypay_common::{body, database::Database, service_identity::DirectPeer};
use serde::{Deserialize, de::DeserializeOwned};
use sqlx::{PgConnection, Postgres, Transaction, types::Uuid};

use super::{
    bank::PretendBank,
    bank_evidence::observe_in,
    dispatch_grant::{Client, Decision, Fence},
    payout_attempt::{Attempt, Payout},
    persistence::lock_request,
};
use crate::{
    AMOUNT_MAX, NAME,
    application::BankAnswer,
    company_account,
    domain::{BankDecision, BankLookup, BankTransfer, CURRENCY},
};

pub fn routes(client: Client) -> Router {
    Router::new()
        .route("/banking/payouts/prepare", post(prepare))
        .route("/banking/payouts/inquire", post(inquire))
        .with_state(Arc::new(client))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preparation {
    payment_id: String,
    merchant_id: String,
    amount: i64,
    currency: String,
    attempt_key: String,
    control_incarnation: String,
    control_revision: i64,
    obligation_revision: i64,
}

fn positive(value: &str) -> Result<i64, StatusCode> {
    value
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .ok_or(StatusCode::BAD_REQUEST)
}

impl Preparation {
    fn terms(&self) -> Result<(Payout<'_>, Fence), StatusCode> {
        if self.currency != CURRENCY
            || !(1..=AMOUNT_MAX).contains(&self.amount)
            || self.attempt_key != format!("settlement-{}", self.payment_id)
            || self.obligation_revision <= 0
            || self.control_revision < self.obligation_revision
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let incarnation = Uuid::parse_str(&self.control_incarnation)
            .ok()
            .filter(|id| !id.is_nil() && id.to_string() == self.control_incarnation)
            .ok_or(StatusCode::BAD_REQUEST)?;
        Ok((
            Payout {
                payment_id: positive(&self.payment_id)?,
                merchant_id: positive(&self.merchant_id)?,
                amount: self.amount,
                currency: &self.currency,
                attempt_key: &self.attempt_key,
            },
            Fence {
                incarnation,
                revision: self.control_revision,
                obligation_revision: self.obligation_revision,
            },
        ))
    }
}

async fn payment_request<T: DeserializeOwned>(request: Request) -> Result<T, StatusCode> {
    if !request
        .extensions()
        .get::<DirectPeer>()
        .is_some_and(|peer| peer.matches(NAME, "payment-service"))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 4096)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    body::read(&parts.headers, &bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

async fn prepare(
    State(client): State<Arc<Client>>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let preparation: Preparation = payment_request(request).await?;
    let (payout, fence) = preparation.terms()?;
    let settled = match client.prepare(&payout, fence).await {
        Ok(Decision::Granted {
            reservation_revision,
        }) if client.simulate_payouts => {
            let reservation = Fence {
                revision: reservation_revision,
                ..fence
            };
            book(&client.database, &payout, reservation, &client.zone).await
        }
        Ok(Decision::Granted { .. }) => Ok(()),
        Ok(Decision::InquireOnly) => inquire_about_a_record(&client, &payout).await,
        Ok(Decision::Refused) => return Err(StatusCode::CONFLICT),
        Err(failure) => Err(failure),
    };
    settled
        .map(|()| StatusCode::ACCEPTED)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inquiry {
    attempt_key: String,
}

async fn inquire(
    State(client): State<Arc<Client>>,
    request: Request,
) -> Result<StatusCode, StatusCode> {
    let inquiry: Inquiry = payment_request(request).await?;
    let key = &inquiry.attempt_key;
    let payment = positive(
        key.strip_prefix("settlement-")
            .ok_or(StatusCode::BAD_REQUEST)?,
    )?;
    record_inquiry(&client.database, key, payment, &client.zone)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn lock_attempt(
    database: &Database,
    key: &str,
) -> Result<Option<Transaction<'static, Postgres>>, sqlx::Error> {
    let mut tx = lock_request(database, key).await?;
    let locked =
        sqlx::query("SELECT attempt_key FROM payout_attempt WHERE attempt_key = $1 FOR UPDATE")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?;
    if locked.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    Ok(Some(tx))
}

#[derive(sqlx::FromRow)]
struct Stored {
    merchant_id: i64,
    account_id: i64,
    amount: i64,
    bank_name: String,
    bank_account_number: String,
    control_incarnation: Option<Uuid>,
    obligation_revision: Option<i64>,
}

impl Stored {
    async fn read(
        db: &mut PgConnection,
        key: &str,
        payment: i64,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT a.merchant_id, a.account_id, a.amount, b.bank_name, b.bank_account_number,
                    a.control_incarnation, a.obligation_revision
             FROM payout_attempt a
             JOIN registered_bank_account b ON b.registered_bank_account_id = a.account_id
             WHERE a.attempt_key = $1 AND a.payment_id = $2 AND a.currency = $3
               AND a.amount BETWEEN 1 AND $4 AND b.membership_id = a.merchant_id::text
               AND NOT EXISTS (SELECT 1 FROM bank_transfer WHERE request_id = $1)
             FOR SHARE OF b",
        )
        .bind(key)
        .bind(payment)
        .bind(CURRENCY)
        .bind(AMOUNT_MAX)
        .fetch_optional(db)
        .await
    }

    fn matches(&self, payout: &Payout<'_>, fence: Fence) -> bool {
        self.merchant_id == payout.merchant_id
            && self.amount == payout.amount
            && self.control_incarnation == Some(fence.incarnation)
            && self.obligation_revision == Some(fence.obligation_revision)
    }

    fn transfer(self, key: &str) -> BankTransfer {
        company_account().send(
            key,
            Some(self.bank_name),
            Some(self.bank_account_number),
            self.amount,
        )
    }
}

async fn book(
    database: &Database,
    payout: &Payout<'_>,
    reservation: Fence,
    zone: &BusinessZone,
) -> Result<(), sqlx::Error> {
    let key = payout.attempt_key;
    let Some(mut tx) = lock_attempt(database, key).await? else {
        return Ok(());
    };
    let Some(stored) = Stored::read(&mut tx, key, payout.payment_id).await? else {
        return tx.rollback().await;
    };
    if !stored.matches(payout, reservation) || !Client::clear(&mut tx, key).await? {
        return tx.rollback().await;
    }
    let attempt = payout.to(stored.account_id);
    let Some(answer) = PretendBank::book_payout(&mut tx, &stored.transfer(key)).await? else {
        return tx.rollback().await;
    };
    sqlx::query("UPDATE payout_attempt SET control_revision = $2 WHERE attempt_key = $1")
        .bind(key)
        .bind(reservation.revision)
        .execute(&mut *tx)
        .await?;
    let response = match answer {
        BankAnswer::NoAnswer => None,
        BankAnswer::Accepted => Some(BankLookup::Received {
            decision: BankDecision::Accepted,
            money_moved: true,
        }),
        BankAnswer::Refused(refusal) => Some(BankLookup::Received {
            decision: BankDecision::Refused(refusal),
            money_moved: false,
        }),
    };
    if !observe_in(&mut tx, &attempt, response.as_ref(), zone).await? {
        return tx.rollback().await;
    }
    tx.commit().await
}

async fn inquire_about_a_record(client: &Client, payout: &Payout<'_>) -> Result<(), sqlx::Error> {
    let key = payout.attempt_key;
    let Some(mut tx) = lock_attempt(&client.database, key).await? else {
        return Ok(());
    };
    if Client::clear(&mut tx, key).await? {
        return tx.rollback().await;
    }
    inquire_in(tx, key, payout.payment_id, &client.zone).await?;
    Ok(())
}

async fn record_inquiry(
    database: &Database,
    key: &str,
    payment_id: i64,
    zone: &BusinessZone,
) -> Result<StatusCode, sqlx::Error> {
    let Some(tx) = lock_attempt(database, key).await? else {
        return Ok(StatusCode::NOT_FOUND);
    };
    inquire_in(tx, key, payment_id, zone).await
}

async fn inquire_in(
    mut tx: Transaction<'static, Postgres>,
    key: &str,
    payment_id: i64,
    zone: &BusinessZone,
) -> Result<StatusCode, sqlx::Error> {
    let Some(stored) = Stored::read(&mut tx, key, payment_id).await? else {
        tx.rollback().await?;
        return Ok(StatusCode::CONFLICT);
    };
    let confirmed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM payout_movement_delivery
                        WHERE attempt_key = $1 AND state = 'ACKNOWLEDGED')",
    )
    .bind(key)
    .fetch_one(&mut *tx)
    .await?;
    if confirmed {
        tx.rollback().await?;
        return Ok(StatusCode::ACCEPTED);
    }
    let attempt = Attempt {
        payment_id,
        merchant_id: stored.merchant_id,
        account_id: stored.account_id,
        amount: stored.amount,
        currency: CURRENCY,
        attempt_key: key,
    };
    if let Some(answer) = PretendBank::inquire_payout(&mut tx, &stored.transfer(key)).await?
        && observe_in(&mut tx, &attempt, Some(&answer), zone).await?
    {
        tx.commit().await?;
        return Ok(StatusCode::ACCEPTED);
    }
    tx.rollback().await?;
    Ok(StatusCode::CONFLICT)
}
