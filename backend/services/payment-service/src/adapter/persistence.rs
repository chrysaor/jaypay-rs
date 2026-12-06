use std::time::Duration;

use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use time::OffsetDateTime;
use tracing::error;

use crate::{
    adapter::metrics::UnpaidGauges,
    application::{
        ApiKeys, Merchants, Payments, PayoutStops, Payouts, Sessions, StoreFailed, Swept,
    },
    domain::{
        BankAccount, BankAnswer, BankRefusal, Charge, CheckoutSession, FeeRate, IssuedKey,
        KeyDigest, Lift, MembershipId, Merchant, MerchantStatus, NewPayment, NewSession, OrderId,
        Payment, PaymentStatus, Payout, PayoutAttempt, PayoutSituation, PayoutStatus, PayoutStop,
        PayoutsToHandle, Price, Reason, RequestId, ReturnUrl, SessionId, SettlementHold,
        UnpaidPayment, UnpaidReason, unpaid_by_reason,
    },
};

pub fn migrations() -> Migrator {
    sqlx::migrate!()
}

pub const PAYOUTS_STOPPED: &str = "jaypay_settlement_payouts_stopped";
pub const PAYOUTS_STOPPED_HELP: &str =
    "1 while settlement pays nothing out until an admin lifts the payout stop, 0 while it pays out";

macro_rules! columns {
    () => {
        "payment_id, request_id, request_membership_id, franchise_id, request_price, fee_rate_basis_points, \
         fee, payout, payment_status, requested_at, approved_at, sweep_attempts"
    };
}

macro_rules! select_where {
    ($condition:literal) => {
        concat!("SELECT ", columns!(), " FROM payment WHERE ", $condition)
    };
}

macro_rules! select_payouts_where {
    ($condition:literal) => {
        concat!(
            "SELECT payout.payout_id, payout.merchant_id, payout.amount, payout.bank_name, \
             payout.bank_account_number, payout.payout_status, payout.requested_at, payout.answered_at, \
             payout.refusal_code, payout.refusal_message, payout.acknowledged_at, \
             payout_payment.payment_id, payout_payment.attempt, payment.payment_status, \
             NOT EXISTS (SELECT 1 FROM payout_payment later \
                         WHERE later.payment_id = payout_payment.payment_id \
                           AND later.attempt > payout_payment.attempt) AS last_attempt \
             FROM payout \
             JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             JOIN payment ON payment.payment_id = payout_payment.payment_id WHERE ",
            $condition
        )
    };
}

macro_rules! last_attempt_of_payment {
    () => {
        "SELECT payout_payment.attempt, payout.bank_name, payout.bank_account_number, payout.payout_status \
         FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
         WHERE payout_payment.payment_id = $1 \
         ORDER BY payout_payment.attempt DESC LIMIT 1"
    };
}

macro_rules! answered_status {
    ($change:literal) => {
        concat!(
            "WITH changed AS (UPDATE payout SET ",
            $change,
            " WHERE request_id = $1 AND payout_status = ANY($2) RETURNING payout_status) \
             SELECT payout_status FROM changed UNION ALL \
             SELECT payout_status FROM payout WHERE request_id = $1 AND NOT EXISTS (SELECT 1 FROM changed)"
        )
    };
}

macro_rules! the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on {
    () => {
        "NOT EXISTS (SELECT 1 FROM payout_payment later \
                     WHERE later.payment_id = payout_payment.payment_id \
                       AND later.attempt > payout_payment.attempt) \
         AND EXISTS (SELECT 1 FROM payment \
                     WHERE payment.payment_id = payout_payment.payment_id \
                       AND payment.payment_status = 'PAID' \
                       AND NOT EXISTS (SELECT 1 FROM merchant \
                                       WHERE merchant.merchant_id = payment.franchise_id \
                                         AND merchant.merchant_status <> 'ACTIVE'))"
    };
}

macro_rules! key_columns {
    () => {
        "key_id, merchant_id, key_prefix, created_at, revoked_at"
    };
}

macro_rules! select_session_where {
    ($condition:literal) => {
        concat!(
            "SELECT session_id, merchant_id, order_id, order_name, amount, return_url, created_at, \
             expires_at, expires_at <= now() AS lapsed FROM checkout_session WHERE ",
            $condition
        )
    };
}

pub struct PgStore {
    database: Database,
    payouts_stopped: Gauge,
    unpaid: UnpaidGauges,
}

impl PgStore {
    pub fn new(database: Database, payouts_stopped: Gauge, unpaid: UnpaidGauges) -> Self {
        Self {
            database,
            payouts_stopped,
            unpaid,
        }
    }

    async fn rows(&self, query: SqlQuery<'_>) -> Result<Vec<PgRow>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        query.fetch_all(&mut *connection).await.map_err(failed)
    }

    async fn row(&self, query: SqlQuery<'_>) -> Result<Option<PgRow>, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        query.fetch_optional(&mut *connection).await.map_err(failed)
    }

    async fn changed(&self, query: SqlQuery<'_>) -> Result<bool, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        let done = query.execute(&mut *connection).await.map_err(failed)?;
        Ok(done.rows_affected() > 0)
    }

    async fn payment(&self, query: SqlQuery<'_>) -> Result<Option<Payment>, StoreFailed> {
        self.row(query).await?.as_ref().map(payment).transpose()
    }

    async fn payments(&self, query: SqlQuery<'_>) -> Result<Vec<Payment>, StoreFailed> {
        self.rows(query).await?.iter().map(payment).collect()
    }

    fn report(&self, stop: &Option<PayoutStop>) {
        self.payouts_stopped
            .set(i64::from(stop.as_ref().is_some_and(PayoutStop::active)));
    }
}

type SqlQuery<'q> = sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>;

fn failed(failure: sqlx::Error) -> StoreFailed {
    error!(error = %failure, "The payment store failed");
    StoreFailed
}

fn unreadable(column: &str) -> StoreFailed {
    error!(
        column,
        "A stored payment holds a value this version does not read"
    );
    StoreFailed
}

fn member(row: &PgRow, column: &str) -> Result<MembershipId, StoreFailed> {
    let number: i64 = row.try_get(column).map_err(failed)?;
    MembershipId::parse(&number.to_string()).ok_or_else(|| unreadable(column))
}

fn fee_rate(row: &PgRow) -> Result<FeeRate, StoreFailed> {
    let basis_points: i32 = row.try_get("fee_rate_basis_points").map_err(failed)?;
    FeeRate::new(i64::from(basis_points)).ok_or_else(|| unreadable("fee_rate_basis_points"))
}

fn payment(row: &PgRow) -> Result<Payment, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    let whole = |column: &str| row.try_get::<i64, _>(column).map_err(failed);
    Ok(Payment {
        id: whole("payment_id")?,
        request: NewPayment {
            request_id: RequestId::parse(&text("request_id")?)
                .ok_or_else(|| unreadable("request_id"))?,
            payer: member(row, "request_membership_id")?,
            merchant: member(row, "franchise_id")?,
            price: Price::new(whole("request_price")?)
                .ok_or_else(|| unreadable("request_price"))?,
        },
        fee_rate: fee_rate(row)?,
        charge: Charge {
            fee: whole("fee")?,
            payout: whole("payout")?,
        },
        status: PaymentStatus::parse(&text("payment_status")?)
            .ok_or_else(|| unreadable("payment_status"))?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        approved_at: row.try_get("approved_at").map_err(failed)?,
    })
}

fn payout_status(row: &PgRow, column: &str) -> Result<Option<PayoutStatus>, StoreFailed> {
    row.try_get::<Option<String>, _>(column)
        .map_err(failed)?
        .map(|status| PayoutStatus::parse(&status).ok_or_else(|| unreadable(column)))
        .transpose()
}

fn unpaid_payment(row: &PgRow) -> Result<UnpaidPayment, StoreFailed> {
    let switched_on = row
        .try_get::<Option<String>, _>("merchant_status")
        .map_err(failed)?
        .is_none_or(|status| status == MerchantStatus::Active.as_str());
    let hold = row
        .try_get::<Option<String>, _>("settlement_hold")
        .map_err(failed)?
        .and_then(|hold| SettlementHold::parse(&hold));
    let last_payout_id: Option<i64> = row.try_get("last_payout_id").map_err(failed)?;
    let last_payout = last_payout_id.zip(payout_status(row, "last_payout_status")?);
    Ok(UnpaidPayment {
        payment: payment(row)?,
        reason: UnpaidReason::of(switched_on, last_payout.map(|(_, status)| status), hold),
        last_payout,
    })
}

fn payout(row: &PgRow) -> Result<Payout, StoreFailed> {
    let payment_status: String = row.try_get("payment_status").map_err(failed)?;
    Ok(Payout {
        id: row.try_get("payout_id").map_err(failed)?,
        attempt: PayoutAttempt {
            payment_id: row.try_get("payment_id").map_err(failed)?,
            attempt: row.try_get("attempt").map_err(failed)?,
            account: BankAccount {
                bank_name: row.try_get("bank_name").map_err(failed)?,
                account_number: row.try_get("bank_account_number").map_err(failed)?,
            },
        },
        merchant: member(row, "merchant_id")?,
        amount: row.try_get("amount").map_err(failed)?,
        status: payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
        refusal: row
            .try_get::<Option<String>, _>("refusal_code")
            .map_err(failed)?
            .map(|code| -> Result<BankRefusal, StoreFailed> {
                Ok(BankRefusal {
                    code,
                    message: row
                        .try_get::<Option<String>, _>("refusal_message")
                        .map_err(failed)?
                        .unwrap_or_default(),
                })
            })
            .transpose()?,
        requested_at: row.try_get("requested_at").map_err(failed)?,
        answered_at: row.try_get("answered_at").map_err(failed)?,
        acknowledged_at: row.try_get("acknowledged_at").map_err(failed)?,
        payment_status: PaymentStatus::parse(&payment_status)
            .ok_or_else(|| unreadable("payment_status"))?,
        last_attempt: row.try_get("last_attempt").map_err(failed)?,
    })
}

fn statuses(statuses: &[PayoutStatus]) -> Vec<&'static str> {
    statuses.iter().map(|status| status.as_str()).collect()
}

fn attempt_of(payment_id: i64, row: &PgRow) -> Result<(PayoutAttempt, PayoutStatus), StoreFailed> {
    Ok((
        PayoutAttempt {
            payment_id,
            attempt: row.try_get("attempt").map_err(failed)?,
            account: BankAccount {
                bank_name: row.try_get("bank_name").map_err(failed)?,
                account_number: row.try_get("bank_account_number").map_err(failed)?,
            },
        },
        payout_status(row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))?,
    ))
}

async fn insert_action(
    transaction: &mut sqlx::PgConnection,
    payment_id: i64,
    payout_id: Option<i64>,
    action: &str,
    status_before: &str,
    reason: &Reason,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO review_action \
         (payment_id, payout_id, action, status_before, reason_code, reason, reference, staff) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(payment_id)
    .bind(payout_id)
    .bind(action)
    .bind(status_before)
    .bind(reason.code.as_str())
    .bind(&reason.note)
    .bind(&reason.reference)
    .bind(&reason.staff)
    .execute(transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

fn merchant(row: &PgRow) -> Result<Merchant, StoreFailed> {
    Ok(Merchant {
        id: member(row, "merchant_id")?,
        fee_rate: fee_rate(row)?,
        status: MerchantStatus::parse(
            &row.try_get::<String, _>("merchant_status")
                .map_err(failed)?,
        )
        .ok_or_else(|| unreadable("merchant_status"))?,
    })
}

fn payout_stop(row: &PgRow) -> Result<PayoutStop, StoreFailed> {
    let lifted_at = row.try_get("lifted_at").map_err(failed)?;
    let lift = match lifted_at {
        Some(lifted_at) => Some(Lift {
            lifted_by: row.try_get("lifted_by").map_err(failed)?,
            reason: row.try_get("lift_reason").map_err(failed)?,
            lifted_at,
        }),
        None => None,
    };
    Ok(PayoutStop {
        reason: row.try_get("reason").map_err(failed)?,
        stopped_at: row.try_get("stopped_at").map_err(failed)?,
        lift,
    })
}

fn issued_key(row: &PgRow) -> Result<IssuedKey, StoreFailed> {
    Ok(IssuedKey {
        id: row.try_get("key_id").map_err(failed)?,
        merchant: member(row, "merchant_id")?,
        prefix: row.try_get("key_prefix").map_err(failed)?,
        created_at: row.try_get("created_at").map_err(failed)?,
        revoked_at: row.try_get("revoked_at").map_err(failed)?,
    })
}

fn checkout_session(row: &PgRow) -> Result<CheckoutSession, StoreFailed> {
    let text = |column: &str| row.try_get::<String, _>(column).map_err(failed);
    Ok(CheckoutSession {
        id: SessionId::parse(&text("session_id")?).ok_or_else(|| unreadable("session_id"))?,
        order: NewSession {
            merchant: member(row, "merchant_id")?,
            order_id: OrderId::parse(&text("order_id")?).ok_or_else(|| unreadable("order_id"))?,
            order_name: text("order_name")?,
            price: Price::new(row.try_get("amount").map_err(failed)?)
                .ok_or_else(|| unreadable("amount"))?,
            return_url: ReturnUrl::parse(&text("return_url")?)
                .ok_or_else(|| unreadable("return_url"))?,
        },
        created_at: row.try_get("created_at").map_err(failed)?,
        expires_at: row.try_get("expires_at").map_err(failed)?,
        lapsed: row.try_get("lapsed").map_err(failed)?,
    })
}

impl ApiKeys for PgStore {
    async fn issue(
        &self,
        merchant: &MembershipId,
        prefix: &str,
        digest: &KeyDigest,
    ) -> Result<IssuedKey, StoreFailed> {
        self.row(
            sqlx::query(concat!(
                "INSERT INTO merchant_api_key (merchant_id, key_prefix, key_hash, created_at) \
                 VALUES ($1, $2, $3, now()) RETURNING ",
                key_columns!()
            ))
            .bind(merchant.number())
            .bind(prefix)
            .bind(digest.as_bytes()),
        )
        .await?
        .as_ref()
        .map(issued_key)
        .transpose()?
        .ok_or_else(|| unreadable("key_id"))
    }

    async fn keys_of(&self, merchant: &MembershipId) -> Result<Vec<IssuedKey>, StoreFailed> {
        self.rows(
            sqlx::query(concat!(
                "SELECT ",
                key_columns!(),
                " FROM merchant_api_key WHERE merchant_id = $1 ORDER BY key_id"
            ))
            .bind(merchant.number()),
        )
        .await?
        .iter()
        .map(issued_key)
        .collect()
    }

    async fn revoke(
        &self,
        merchant: &MembershipId,
        key_id: i64,
    ) -> Result<Option<IssuedKey>, StoreFailed> {
        self.row(
            sqlx::query(concat!(
                "UPDATE merchant_api_key SET revoked_at = coalesce(revoked_at, now()) \
                 WHERE key_id = $1 AND merchant_id = $2 RETURNING ",
                key_columns!()
            ))
            .bind(key_id)
            .bind(merchant.number()),
        )
        .await?
        .as_ref()
        .map(issued_key)
        .transpose()
    }

    async fn holder(&self, digest: &KeyDigest) -> Result<Option<MembershipId>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id FROM merchant_api_key \
                 WHERE key_hash = $1 AND revoked_at IS NULL",
            )
            .bind(digest.as_bytes()),
        )
        .await?
        .as_ref()
        .map(|row| member(row, "merchant_id"))
        .transpose()
    }
}

impl Sessions for PgStore {
    async fn open(
        &self,
        id: &SessionId,
        order: &NewSession,
        lifetime: Duration,
    ) -> Result<CheckoutSession, StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO checkout_session (session_id, merchant_id, order_id, order_name, amount, \
                 return_url, created_at, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, now(), now() + make_interval(secs => $7)) \
                 ON CONFLICT (merchant_id, order_id) DO NOTHING",
            )
            .bind(id.as_str())
            .bind(order.merchant.number())
            .bind(order.order_id.as_str())
            .bind(&order.order_name)
            .bind(order.price.amount())
            .bind(order.return_url.as_str())
            .bind(lifetime.as_secs_f64()),
        )
        .await?;
        self.row(
            sqlx::query(select_session_where!("merchant_id = $1 AND order_id = $2"))
                .bind(order.merchant.number())
                .bind(order.order_id.as_str()),
        )
        .await?
        .as_ref()
        .map(checkout_session)
        .transpose()?
        .ok_or_else(|| unreadable("session_id"))
    }

    async fn session(&self, id: &SessionId) -> Result<Option<CheckoutSession>, StoreFailed> {
        self.row(sqlx::query(select_session_where!("session_id = $1")).bind(id.as_str()))
            .await?
            .as_ref()
            .map(checkout_session)
            .transpose()
    }
}

impl Payments for PgStore {
    async fn find_by_request_id(
        &self,
        request_id: &RequestId,
    ) -> Result<Option<Payment>, StoreFailed> {
        self.payment(sqlx::query(select_where!("request_id = $1")).bind(request_id.as_str()))
            .await
    }

    async fn claim(
        &self,
        request: &NewPayment,
        fee_rate: FeeRate,
        charge: Charge,
    ) -> Result<Payment, StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
                 fee_rate_basis_points, fee, payout, payment_status, requested_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'REQUESTED', now()) \
                 ON CONFLICT (request_id) DO NOTHING",
            )
            .bind(request.request_id.as_str())
            .bind(request.payer.number())
            .bind(request.merchant.number())
            .bind(request.price.amount())
            .bind(fee_rate.basis_points())
            .bind(charge.fee)
            .bind(charge.payout),
        )
        .await?;
        self.find_by_request_id(&request.request_id)
            .await?
            .ok_or_else(|| unreadable("request_id"))
    }

    async fn conclude(&self, id: i64, outcome: PaymentStatus) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = $2, \
                 approved_at = CASE WHEN $2 = 'PAID' THEN now() END \
                 WHERE payment_id = $1 AND payment_status = 'REQUESTED'",
            )
            .bind(id)
            .bind(outcome.as_str()),
        )
        .await
    }

    async fn find(&self, id: i64) -> Result<Option<Payment>, StoreFailed> {
        self.payment(sqlx::query(select_where!("payment_id = $1")).bind(id))
            .await
    }

    async fn paid_by(
        &self,
        membership_id: &MembershipId,
        limit: i64,
    ) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(
            sqlx::query(select_where!(
                "request_membership_id = $1 ORDER BY requested_at DESC, payment_id DESC LIMIT $2"
            ))
            .bind(membership_id.number())
            .bind(limit),
        )
        .await
    }

    async fn given_up(&self, attempts: i32) -> Result<i64, StoreFailed> {
        let mut connection = self.database.acquire().await.map_err(failed)?;
        sqlx::query_scalar(
            "SELECT count(*) FROM payment \
             WHERE payment_status = 'REQUESTED' AND sweep_attempts >= $1",
        )
        .bind(attempts)
        .fetch_one(&mut *connection)
        .await
        .map_err(failed)
    }

    async fn reviews(&self, attempts: i32) -> Result<Vec<Swept>, StoreFailed> {
        let rows = self
            .rows(
                sqlx::query(concat!(
                    select_where!("payment_status = 'REQUESTED' AND sweep_attempts >= $1"),
                    " ORDER BY requested_at, payment_id"
                ))
                .bind(attempts),
            )
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Swept {
                    payment: payment(row)?,
                    attempt: row.try_get("sweep_attempts").map_err(failed)?,
                })
            })
            .collect()
    }

    async fn note_retry(
        &self,
        id: i64,
        attempts: i32,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(row) = sqlx::query(concat!(
            select_where!(
                "payment_id = $1 AND payment_status = 'REQUESTED' AND sweep_attempts >= $2"
            ),
            " FOR UPDATE"
        ))
        .bind(id)
        .bind(attempts)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        sqlx::query(
            "INSERT INTO review_action \
             (payment_id, action, status_before, reason_code, reason, reference, staff) \
             VALUES ($1, 'RETRY', 'REQUESTED', $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(reason.code.as_str())
        .bind(&reason.note)
        .bind(&reason.reference)
        .bind(&reason.staff)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        payment(&row).map(Some)
    }

    async fn sweep_next(
        &self,
        retry_after: Duration,
        attempts: i32,
        swept: &[i64],
    ) -> Result<Option<Swept>, StoreFailed> {
        let row = self
            .row(
                sqlx::query(concat!(
                    "UPDATE payment SET sweep_attempts = sweep_attempts + 1 \
                     WHERE payment_id = (SELECT payment_id FROM payment \
                                         WHERE payment_status = 'REQUESTED' AND sweep_attempts < $1 \
                                           AND requested_at < now() - make_interval(secs => $2 * (sweep_attempts + 1)) \
                                           AND payment_id <> ALL($3) \
                                         LIMIT 1 FOR UPDATE SKIP LOCKED) \
                     RETURNING ",
                    columns!()
                ))
                .bind(attempts)
                .bind(retry_after.as_secs_f64())
                .bind(swept),
            )
            .await?;
        row.map(|row| {
            Ok(Swept {
                payment: payment(&row)?,
                attempt: row.try_get("sweep_attempts").map_err(failed)?,
            })
        })
        .transpose()
    }

    async fn payable(&self) -> Result<Vec<Payment>, StoreFailed> {
        self.payments(sqlx::query(select_where!(
            "payment_status = 'PAID' AND NOT EXISTS (SELECT 1 FROM merchant \
             WHERE merchant.merchant_id = payment.franchise_id AND merchant.merchant_status <> 'ACTIVE') \
             ORDER BY payment_id"
        )))
        .await
    }

    async fn settle(&self, id: i64) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID'",
            )
            .bind(id),
        )
        .await
    }
}

impl Merchants for PgStore {
    async fn enroll(&self, id: &MembershipId, fee_rate: FeeRate) -> Result<Merchant, StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                 VALUES ($1, $2, 'ACTIVE') ON CONFLICT (merchant_id) DO NOTHING",
            )
            .bind(id.number())
            .bind(fee_rate.basis_points()),
        )
        .await?;
        self.merchant(id)
            .await?
            .ok_or_else(|| unreadable("merchant_id"))
    }

    async fn merchant(&self, id: &MembershipId) -> Result<Option<Merchant>, StoreFailed> {
        self.row(
            sqlx::query(
                "SELECT merchant_id, fee_rate_basis_points, merchant_status FROM merchant \
                 WHERE merchant_id = $1",
            )
            .bind(id.number()),
        )
        .await?
        .as_ref()
        .map(merchant)
        .transpose()
    }

    async fn save_merchant(&self, saved: &Merchant) -> Result<Merchant, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
                     VALUES ($1, $2, $3) \
                     ON CONFLICT (merchant_id) DO UPDATE \
                     SET fee_rate_basis_points = excluded.fee_rate_basis_points, \
                         merchant_status = excluded.merchant_status \
                     RETURNING merchant_id, fee_rate_basis_points, merchant_status",
                )
                .bind(saved.id.number())
                .bind(saved.fee_rate.basis_points())
                .bind(saved.status.as_str()),
            )
            .await?;
        row.as_ref()
            .map(merchant)
            .transpose()?
            .ok_or_else(|| unreadable("merchant_id"))
    }
}

impl Payouts for PgStore {
    async fn attempt(
        &self,
        attempt: &PayoutAttempt,
        merchant: &MembershipId,
        amount: i64,
    ) -> Result<(PayoutAttempt, PayoutStatus), StoreFailed> {
        self.changed(
            sqlx::query(
                "WITH previous AS ( \
                     SELECT payout_payment.attempt, payout.payout_status \
                     FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                     WHERE payout_payment.payment_id = $6 \
                     ORDER BY payout_payment.attempt DESC LIMIT 1), \
                 claimed AS ( \
                     INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at) \
                     SELECT $1, $2, $3, $4, $5, 'UNCONFIRMED', now() \
                     WHERE coalesce((SELECT attempt FROM previous), 0) = $7 - 1 \
                       AND coalesce((SELECT payout_status = ANY($8) FROM previous), true) \
                     ON CONFLICT (request_id) DO NOTHING \
                     RETURNING payout_id) \
                 INSERT INTO payout_payment (payout_id, payment_id, attempt) \
                 SELECT payout_id, $6, $7 FROM claimed",
            )
            .bind(attempt.request_id())
            .bind(merchant.number())
            .bind(amount)
            .bind(&attempt.account.bank_name)
            .bind(&attempt.account.account_number)
            .bind(attempt.payment_id)
            .bind(attempt.attempt)
            .bind(statuses(&PayoutStatus::BEFORE_A_NEW_ATTEMPT)),
        )
        .await?;
        self.last_attempt(attempt.payment_id)
            .await?
            .ok_or_else(|| unreadable("payout_payment"))
    }

    async fn last_attempt(
        &self,
        payment_id: i64,
    ) -> Result<Option<(PayoutAttempt, PayoutStatus)>, StoreFailed> {
        self.row(sqlx::query(last_attempt_of_payment!()).bind(payment_id))
            .await?
            .as_ref()
            .map(|row| attempt_of(payment_id, row))
            .transpose()
    }

    async fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: &BankAnswer,
        review_after: Duration,
    ) -> Result<PayoutStatus, StoreFailed> {
        let open = statuses(&PayoutStatus::OPEN);
        let query = match (answer.status(), answer) {
            (Some(status), _) => sqlx::query(answered_status!(
                "payout_status = $3, refusal_code = $4, refusal_message = $5, unanswered_since = NULL, \
                 answered_at = CASE WHEN $3 = 'PROCESSING' THEN answered_at ELSE now() END"
            ))
            .bind(attempt.request_id())
            .bind(open)
            .bind(status.as_str())
            .bind(answer.refusal().map(|refusal| refusal.code.clone()))
            .bind(answer.refusal().map(|refusal| refusal.message.clone())),
            (None, BankAnswer::NotAnswered) => sqlx::query(answered_status!(
                "unanswered_since = coalesce(unanswered_since, now()), \
                 payout_status = CASE WHEN coalesce(unanswered_since, now()) <= now() - make_interval(secs => $3) \
                                      THEN 'NEEDS_REVIEW' ELSE payout_status END"
            ))
            .bind(attempt.request_id())
            .bind(open)
            .bind(review_after.as_secs_f64()),
            (None, _) => sqlx::query("SELECT payout_status FROM payout WHERE request_id = $1")
                .bind(attempt.request_id()),
        };
        let row = self.row(query).await?.ok_or_else(|| unreadable("payout"))?;
        payout_status(&row, "payout_status")?.ok_or_else(|| unreadable("payout_status"))
    }

    async fn hold(&self, payment_id: i64, hold: SettlementHold) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payment SET settlement_hold = $2, settlement_held_at = now() \
                 WHERE payment_id = $1 AND payment_status = 'PAID' \
                   AND settlement_hold IS DISTINCT FROM $2",
            )
            .bind(payment_id)
            .bind(hold.as_str()),
        )
        .await?;
        Ok(())
    }

    async fn release(&self, payment_id: i64, held: &[SettlementHold]) -> Result<(), StoreFailed> {
        let held: Vec<&str> = held.iter().map(|hold| hold.as_str()).collect();
        self.changed(
            sqlx::query(
                "UPDATE payment SET settlement_hold = NULL, settlement_held_at = NULL \
                 WHERE payment_id = $1 AND settlement_hold = ANY($2)",
            )
            .bind(payment_id)
            .bind(held),
        )
        .await?;
        Ok(())
    }

    async fn unpaid(&self) -> Result<Vec<UnpaidPayment>, StoreFailed> {
        let unpaid = self
            .rows(sqlx::query(concat!(
                "SELECT paid.*, payout.payout_status AS last_payout_status FROM (SELECT ",
                columns!(),
                ", settlement_hold, \
                 (SELECT merchant.merchant_status FROM merchant \
                  WHERE merchant.merchant_id = payment.franchise_id) AS merchant_status, \
                 (SELECT payout_payment.payout_id FROM payout_payment \
                  WHERE payout_payment.payment_id = payment.payment_id \
                  ORDER BY payout_payment.attempt DESC LIMIT 1) AS last_payout_id \
                 FROM payment WHERE payment_status = 'PAID') paid \
                 LEFT JOIN payout ON payout.payout_id = paid.last_payout_id \
                 ORDER BY paid.payment_id"
            )))
            .await?
            .iter()
            .map(unpaid_payment)
            .collect::<Result<Vec<_>, _>>()?;
        self.unpaid
            .report(unpaid_by_reason(&unpaid, OffsetDateTime::now_utc()));
        Ok(unpaid)
    }

    async fn to_handle(
        &self,
        processing_alert: Duration,
    ) -> Result<Vec<PayoutsToHandle>, StoreFailed> {
        let row = self
            .row(
                sqlx::query(
                    "SELECT \
                     count(*) FILTER (WHERE payout_status = 'PROCESSING' \
                                        AND requested_at <= now() - make_interval(secs => $1)) AS processing_overdue, \
                     count(*) FILTER (WHERE payout_status = 'NEEDS_REVIEW') AS needs_review, \
                     count(*) FILTER (WHERE payout_status = 'PAID_DESPITE_REFUSAL' \
                                        AND acknowledged_at IS NULL) AS paid_despite_refusal \
                     FROM payout WHERE payout_status IN ('PROCESSING', 'NEEDS_REVIEW', 'PAID_DESPITE_REFUSAL')",
                )
                .bind(processing_alert.as_secs_f64()),
            )
            .await?
            .ok_or_else(|| unreadable("payout"))?;
        let to_handle = PayoutSituation::ALL
            .into_iter()
            .map(|situation| {
                Ok(PayoutsToHandle {
                    situation,
                    payouts: row
                        .try_get(situation.as_str().to_lowercase().as_str())
                        .map_err(failed)?,
                })
            })
            .collect::<Result<Vec<_>, StoreFailed>>()?;
        self.unpaid.report_to_handle(to_handle.clone());
        Ok(to_handle)
    }

    async fn payouts(&self, status: PayoutStatus, limit: i64) -> Result<Vec<Payout>, StoreFailed> {
        self.rows(
            sqlx::query(select_payouts_where!(
                "payout.payout_status = $1 ORDER BY payout.payout_id DESC LIMIT $2"
            ))
            .bind(status.as_str())
            .bind(limit),
        )
        .await?
        .iter()
        .map(payout)
        .collect()
    }

    async fn payout(&self, id: i64) -> Result<Option<Payout>, StoreFailed> {
        self.row(sqlx::query(select_payouts_where!("payout.payout_id = $1")).bind(id))
            .await?
            .as_ref()
            .map(payout)
            .transpose()
    }

    async fn note_ask(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> Result<Option<(PayoutAttempt, Payment)>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(waiting) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = ANY($2) AND ",
            the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on!(),
            " FOR UPDATE OF payout"
        ))
        .bind(payout_id)
        .bind(statuses(&PayoutStatus::OPEN))
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let payment_id: i64 = waiting.try_get("payment_id").map_err(failed)?;
        let (attempt, status) = attempt_of(payment_id, &waiting)?;
        let Some(paid) = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?
        else {
            return Ok(None);
        };
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            "ASK_BANK_AGAIN",
            status.as_str(),
            reason,
        )
        .await?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some((attempt, payment(&paid)?)))
    }

    async fn note_new_attempt(
        &self,
        payout_id: i64,
        reason: &Reason,
    ) -> Result<Option<(i64, PayoutAttempt, Payment)>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(refused) = sqlx::query(concat!(
            "SELECT payout_payment.payment_id, payout_payment.attempt, payout.bank_name, \
             payout.bank_account_number, payout.payout_status, payout.merchant_id, payout.amount \
             FROM payout JOIN payout_payment ON payout_payment.payout_id = payout.payout_id \
             WHERE payout.payout_id = $1 AND payout.payout_status = 'REFUSED' AND ",
            the_last_attempt_of_a_paid_payment_of_a_merchant_switched_on!(),
            " FOR UPDATE OF payout"
        ))
        .bind(payout_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let payment_id: i64 = refused.try_get("payment_id").map_err(failed)?;
        let (previous, _) = attempt_of(payment_id, &refused)?;
        let next = PayoutAttempt {
            attempt: previous.attempt + 1,
            ..previous
        };
        let Some(new_payout) = sqlx::query_scalar::<_, i64>(
            "INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at) \
             VALUES ($1, $2, $3, $4, $5, 'UNCONFIRMED', now()) \
             ON CONFLICT (request_id) DO NOTHING RETURNING payout_id",
        )
        .bind(next.request_id())
        .bind(refused.try_get::<i64, _>("merchant_id").map_err(failed)?)
        .bind(refused.try_get::<i64, _>("amount").map_err(failed)?)
        .bind(&next.account.bank_name)
        .bind(&next.account.account_number)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        sqlx::query(
            "INSERT INTO payout_payment (payout_id, payment_id, attempt) VALUES ($1, $2, $3)",
        )
        .bind(new_payout)
        .bind(payment_id)
        .bind(next.attempt)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            "NEW_ATTEMPT",
            PayoutStatus::Refused.as_str(),
            reason,
        )
        .await?;
        let paid = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some((new_payout, next, payment(&paid)?)))
    }

    async fn acknowledge(&self, payout_id: i64, reason: &Reason) -> Result<bool, StoreFailed> {
        self.changed(
            sqlx::query(
                "WITH acknowledged AS ( \
                     UPDATE payout SET acknowledged_at = now() \
                     WHERE payout_id = $1 AND payout_status = 'PAID_DESPITE_REFUSAL' AND acknowledged_at IS NULL \
                     RETURNING payout_id) \
                 INSERT INTO review_action \
                 (payment_id, payout_id, action, status_before, reason_code, reason, reference, staff) \
                 SELECT payout_payment.payment_id, $1, 'ACKNOWLEDGE', 'PAID_DESPITE_REFUSAL', $2, $3, $4, $5 \
                 FROM acknowledged JOIN payout_payment ON payout_payment.payout_id = acknowledged.payout_id",
            )
            .bind(payout_id)
            .bind(reason.code.as_str())
            .bind(&reason.note)
            .bind(&reason.reference)
            .bind(&reason.staff),
        )
        .await
    }

    async fn close(
        &self,
        payout_id: i64,
        closed_as: PayoutStatus,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(payment_id) = sqlx::query_scalar::<_, i64>(
            "UPDATE payout SET payout_status = $2, answered_at = now(), unanswered_since = NULL \
             FROM payout_payment \
             WHERE payout.payout_id = $1 AND payout.payout_status = 'NEEDS_REVIEW' \
               AND payout_payment.payout_id = payout.payout_id \
               AND NOT EXISTS (SELECT 1 FROM payout_payment later \
                               WHERE later.payment_id = payout_payment.payment_id \
                                 AND later.attempt > payout_payment.attempt) \
             RETURNING payout_payment.payment_id",
        )
        .bind(payout_id)
        .bind(closed_as.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let action = match closed_as {
            PayoutStatus::ClosedAsPaid => "CLOSE_AS_PAID",
            _ => "CLOSE_AS_NOT_PAID",
        };
        insert_action(
            &mut transaction,
            payment_id,
            Some(payout_id),
            action,
            PayoutStatus::NeedsReview.as_str(),
            reason,
        )
        .await?;
        let paid = sqlx::query(select_where!("payment_id = $1"))
            .bind(payment_id)
            .fetch_one(&mut *transaction)
            .await
            .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(payment(&paid)?))
    }

    async fn note_settle_again(
        &self,
        payment_id: i64,
        reason: &Reason,
    ) -> Result<Option<Payment>, StoreFailed> {
        let ledger_holds: Vec<&str> = SettlementHold::ALL
            .into_iter()
            .filter(|hold| hold.from_the_ledger())
            .map(SettlementHold::as_str)
            .collect();
        let mut transaction = self.database.pool().begin().await.map_err(failed)?;
        let Some(held) = sqlx::query_scalar::<_, String>(
            "SELECT settlement_hold FROM payment \
             WHERE payment_id = $1 AND payment_status = 'PAID' AND settlement_hold = ANY($2) \
               AND NOT EXISTS (SELECT 1 FROM merchant \
                               WHERE merchant.merchant_id = payment.franchise_id \
                                 AND merchant.merchant_status <> 'ACTIVE') \
             FOR UPDATE",
        )
        .bind(payment_id)
        .bind(ledger_holds)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
        else {
            return Ok(None);
        };
        insert_action(
            &mut transaction,
            payment_id,
            None,
            "SETTLE_AGAIN",
            &held,
            reason,
        )
        .await?;
        let released = sqlx::query(concat!(
            "UPDATE payment SET settlement_hold = NULL, settlement_held_at = NULL \
             WHERE payment_id = $1 RETURNING ",
            columns!()
        ))
        .bind(payment_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(Some(payment(&released)?))
    }
}

impl PayoutStops for PgStore {
    async fn latest(&self) -> Result<Option<PayoutStop>, StoreFailed> {
        let latest = self
            .row(sqlx::query(
                "SELECT reason, stopped_at, lifted_by, lift_reason, lifted_at FROM payout_stop \
                 ORDER BY stop_id DESC LIMIT 1",
            ))
            .await?
            .as_ref()
            .map(payout_stop)
            .transpose()?;
        self.report(&latest);
        Ok(latest)
    }

    async fn stop(&self, reason: &str) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "INSERT INTO payout_stop (reason, stopped_at) VALUES ($1, now()) ON CONFLICT DO NOTHING",
            )
            .bind(reason),
        )
        .await?;
        self.payouts_stopped.set(1);
        Ok(())
    }

    async fn lift(&self, lifted_by: &str, reason: &str) -> Result<Option<PayoutStop>, StoreFailed> {
        let lifted = self
            .row(
                sqlx::query(
                    "UPDATE payout_stop SET lifted_by = $1, lift_reason = $2, lifted_at = now() \
                     WHERE lifted_at IS NULL \
                     RETURNING reason, stopped_at, lifted_by, lift_reason, lifted_at",
                )
                .bind(lifted_by)
                .bind(reason),
            )
            .await?
            .as_ref()
            .map(payout_stop)
            .transpose()?;
        self.payouts_stopped.set(0);
        Ok(lifted)
    }
}
