use std::time::Duration;

use jaypay_common::{database::Database, metrics::Gauge};
use sqlx::{Row, migrate::Migrator, postgres::PgRow};
use tracing::error;

use crate::{
    application::{Merchants, Payments, PayoutStops, Payouts, StoreFailed, Swept},
    domain::{
        BankAccount, Charge, FeeRate, Lift, MembershipId, Merchant, MerchantStatus, NewPayment,
        Payment, PaymentStatus, PayoutAttempt, PayoutStatus, PayoutStop, Price, RequestId,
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

pub struct PgStore {
    database: Database,
    payouts_stopped: Gauge,
}

impl PgStore {
    pub fn new(database: Database, payouts_stopped: Gauge) -> Self {
        Self {
            database,
            payouts_stopped,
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

    async fn sweep(&self, retry_after: Duration, attempts: i32) -> Result<Vec<Swept>, StoreFailed> {
        let rows = self
            .rows(
                sqlx::query(concat!(
                    "UPDATE payment SET sweep_attempts = sweep_attempts + 1 \
                     WHERE payment_id IN (SELECT payment_id FROM payment \
                                          WHERE payment_status = 'REQUESTED' AND sweep_attempts < $1 \
                                            AND requested_at < now() - make_interval(secs => $2 * (sweep_attempts + 1)) \
                                          FOR UPDATE SKIP LOCKED) \
                     RETURNING ",
                    columns!()
                ))
                .bind(attempts)
                .bind(retry_after.as_secs_f64()),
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
    ) -> Result<PayoutAttempt, StoreFailed> {
        self.changed(
            sqlx::query(
                "WITH claimed AS ( \
                     INSERT INTO payout (request_id, merchant_id, amount, bank_name, bank_account_number, payout_status, requested_at) \
                     VALUES ($1, $2, $3, $4, $5, 'UNCONFIRMED', now()) \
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
            .bind(attempt.attempt),
        )
        .await?;
        let row = self
            .row(
                sqlx::query(
                    "SELECT payout_payment.attempt, payout.bank_name, payout.bank_account_number \
                     FROM payout_payment JOIN payout ON payout.payout_id = payout_payment.payout_id \
                     WHERE payout_payment.payment_id = $1 \
                     ORDER BY payout_payment.attempt DESC LIMIT 1",
                )
                .bind(attempt.payment_id),
            )
            .await?
            .ok_or_else(|| unreadable("payout_payment"))?;
        Ok(PayoutAttempt {
            payment_id: attempt.payment_id,
            attempt: row.try_get("attempt").map_err(failed)?,
            account: BankAccount {
                bank_name: row.try_get("bank_name").map_err(failed)?,
                account_number: row.try_get("bank_account_number").map_err(failed)?,
            },
        })
    }

    async fn answered(
        &self,
        attempt: &PayoutAttempt,
        answer: PayoutStatus,
    ) -> Result<(), StoreFailed> {
        self.changed(
            sqlx::query(
                "UPDATE payout SET payout_status = $2, answered_at = now() \
                 WHERE request_id = $1 AND payout_status = 'UNCONFIRMED'",
            )
            .bind(attempt.request_id())
            .bind(answer.as_str()),
        )
        .await?;
        Ok(())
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
