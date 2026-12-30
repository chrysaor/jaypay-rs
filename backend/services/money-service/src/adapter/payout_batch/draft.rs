use std::collections::HashMap;

use sqlx::{FromRow, PgConnection};
use time::{Date, OffsetDateTime};
use tracing::warn;
use uuid::Uuid;

use super::{
    BatchAsked, Recorded, keep_waiting, lock_merchant, standing_of,
    work::{commands_of, confirmations_of, is_the_payout, store},
};
use crate::{
    adapter::{
        payout_control::hold_for_a_batch,
        payout_records::{PayoutRecords, payouts_in},
    },
    application::RECORDED,
    domain::{
        CURRENCY, Entry, PayoutGate,
        payout_batch::{
            AccountNow, BatchWaits, DraftVerdict, DroppedBecause, Kept, PaymentSeen, Progress,
            Sending, StoppedBecause, WholeDraft,
        },
    },
    ledger::Command,
};

const RECORDED_BY: &str = "payment-service";

macro_rules! draft_columns {
    () => {
        "batch_id, merchant_id, payout_day, account_id, account_current_since, incarnation, through_order, \
         of_payments, of_amount, \
         passed_order, payments, amount, queued_at, served_at, dropped_because, stopped_at IS NOT NULL AS stopped, \
         clock_timestamp() < day_ends_at AS of_today"
    };
}

const CLOSE: &str = concat!(
    "INSERT INTO payout_batch_draft (batch_id, merchant_id, currency, payout_day, day_ends_at, account_id, \
         incarnation, through_order, of_payments, of_amount, account_current_since, queued_at, served_at) \
     VALUES ($1, $2, $3, $4, ($4::date + 1)::timestamp AT TIME ZONE $5, $6, $7, $8, $9, $10, $11, \
             clock_timestamp(), clock_timestamp()) RETURNING ",
    draft_columns!()
);

const OPEN: &str = concat!(
    "SELECT ",
    draft_columns!(),
    " FROM payout_batch_draft WHERE merchant_id = $1 AND sealed_at IS NULL AND emptied_at IS NULL"
);

const NEXT: &str = concat!(
    "SELECT ",
    draft_columns!(),
    " FROM payout_batch_draft \
     WHERE sealed_at IS NULL AND emptied_at IS NULL AND stopped_at IS NULL AND batch_id <> ALL($1) \
     ORDER BY served_at, batch_id LIMIT 1 FOR NO KEY UPDATE SKIP LOCKED"
);

const PAYMENTS: &str = "SELECT owed.payment_id, owed.batch_order, owed.debit_request_id, owed.merchant_id, \
         owed.owed, owed.offset_kept, owed.sent, owed.fee, \
         coalesce(owed.provenance = 'LIVE' AND owed.currency = $4 AND owed.control_incarnation = $5, false) \
           AS as_recorded, \
         mine.sent AS taken_in \
     FROM payout_obligation owed \
     LEFT JOIN payout_batch_item mine ON mine.batch_id = $7 AND mine.payment_id = owed.payment_id \
     WHERE owed.merchant_id = $1 AND owed.for_batch AND owed.sent > 0 \
       AND owed.batch_order > $2 AND owed.batch_order <= $3 \
       AND NOT EXISTS (SELECT 1 FROM payout_batch_item item \
                       WHERE item.payment_id = owed.payment_id AND item.batch_id <> $7 AND item.released_at IS NULL) \
     ORDER BY owed.batch_order LIMIT $6";

const PUT_IN: &str = "INSERT INTO payout_batch_item (batch_id, payment_id, sent, sent_again) \
     SELECT $1, item.payment_id, item.sent, EXISTS ( \
         SELECT 1 FROM payout_batch_item before JOIN payout_batch moved USING (batch_id) \
         WHERE before.payment_id = item.payment_id AND moved.closed_as = 'MOVED') \
     FROM unnest($2::bigint[], $3::bigint[]) AS item (payment_id, sent)";

const ADVANCE: &str = "UPDATE payout_batch_draft SET passed_order = $2, payments = $3, amount = $4, \
         served_at = clock_timestamp() WHERE batch_id = $1";

const STOP: &str = "UPDATE payout_batch_draft SET served_at = clock_timestamp(), stopped_at = clock_timestamp(), \
         stopped_because = $2, stopped_at_payment = $3 WHERE batch_id = $1";

const DROP: &str = "UPDATE payout_batch_draft SET served_at = clock_timestamp(), dropped_at = clock_timestamp(), \
         dropped_because = $2 WHERE batch_id = $1";

const TAKE_OUT: &str = "UPDATE payout_batch_item SET released_at = now() \
     WHERE batch_id = $1 AND released_at IS NULL AND payment_id IN ( \
         SELECT payment_id FROM payout_batch_item WHERE batch_id = $1 AND released_at IS NULL \
         ORDER BY payment_id LIMIT $2)";

const EMPTIED: &str = "UPDATE payout_batch_draft SET served_at = clock_timestamp(), \
         emptied_at = CASE WHEN $2 THEN clock_timestamp() END WHERE batch_id = $1";

const SEAL: &str = "WITH sealed AS ( \
         UPDATE payout_batch_draft SET served_at = clock_timestamp(), sealed_at = clock_timestamp() \
         WHERE batch_id = $1 RETURNING batch_id, merchant_id, currency, payout_day, amount, payments) \
     INSERT INTO payout_batch (batch_id, merchant_id, currency, payout_day, amount, payments, made_at) \
     SELECT batch_id, merchant_id, currency, payout_day, amount, payments, now() FROM sealed";

const PUT_BEHIND: &str = "UPDATE payout_batch_draft SET served_at = clock_timestamp() \
     WHERE batch_id = $1 AND sealed_at IS NULL AND emptied_at IS NULL AND stopped_at IS NULL";

#[derive(Clone, Debug, FromRow)]
pub struct Draft {
    pub batch_id: Uuid,
    pub merchant_id: i64,
    pub payout_day: Date,
    pub account_id: i64,
    pub account_current_since: Option<OffsetDateTime>,
    pub incarnation: Uuid,
    pub through_order: i64,
    pub of_payments: i64,
    pub of_amount: i64,
    pub passed_order: i64,
    pub payments: i64,
    pub amount: i64,
    pub queued_at: OffsetDateTime,
    pub served_at: OffsetDateTime,
    pub dropped_because: Option<String>,
    pub stopped: bool,
    of_today: bool,
}

#[derive(FromRow)]
struct Payment {
    payment_id: i64,
    batch_order: i64,
    debit_request_id: String,
    merchant_id: i64,
    owed: i64,
    offset_kept: i64,
    sent: i64,
    fee: Option<i64>,
    as_recorded: bool,
    taken_in: Option<i64>,
}

impl Payment {
    fn command(&self) -> (Command, String) {
        let id = self.payment_id.to_string();
        let command = Command::payout(
            Some(RECORDED_BY),
            &id,
            &self.debit_request_id,
            &self.merchant_id.to_string(),
            self.owed,
            self.offset_kept,
            self.fee,
        );
        (command, Entry::payout_key(&id))
    }

    fn seen(&self, records: Option<&PayoutRecords>, command: Kept) -> PaymentSeen {
        let of = |posted: bool| if posted { Kept::AsExpected } else { Kept::Not };
        let kept = records.and_then(|records| records.as_ref().ok());
        PaymentSeen {
            as_granted: self.as_recorded
                && kept.is_some_and(|kept| {
                    is_the_payout(kept, self.merchant_id, self.owed, self.offset_kept)
                }),
            released: false,
            confirmation: kept.map_or(Kept::Otherwise, |kept| of(kept.confirmed)),
            command,
            reversal: kept.map_or(Kept::Otherwise, |kept| of(kept.returned)),
        }
    }
}

pub(super) async fn close_the_target(
    tx: &mut PgConnection,
    zone: &str,
    asked: &BatchAsked,
    batch_id: Uuid,
    recorded: &Recorded,
    incarnation: Uuid,
) -> Result<Draft, sqlx::Error> {
    sqlx::query_as(CLOSE)
        .bind(batch_id)
        .bind(asked.merchant_id)
        .bind(CURRENCY)
        .bind(asked.payout_day)
        .bind(zone)
        .bind(asked.account_id)
        .bind(incarnation)
        .bind(recorded.through_order)
        .bind(recorded.payments)
        .bind(recorded.amount)
        .bind(asked.account_current_since)
        .fetch_one(tx)
        .await
}

pub(super) async fn open_draft(
    tx: &mut PgConnection,
    merchant_id: i64,
) -> Result<Option<Draft>, sqlx::Error> {
    sqlx::query_as(OPEN)
        .bind(merchant_id)
        .fetch_optional(tx)
        .await
}

pub(super) async fn next(
    tx: &mut PgConnection,
    besides: &[Uuid],
) -> Result<Option<Draft>, sqlx::Error> {
    sqlx::query_as(NEXT).bind(besides).fetch_optional(tx).await
}

pub(super) async fn put_behind(tx: &mut PgConnection, batch_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(PUT_BEHIND).bind(batch_id).execute(tx).await?;
    Ok(())
}

impl Draft {
    pub(super) async fn move_on(
        &self,
        tx: &mut PgConnection,
        payments_at_once: i64,
    ) -> Result<i64, sqlx::Error> {
        if self.dropped_because.is_some() {
            return self.take_out(tx, payments_at_once).await;
        }
        if self.passed_order < self.through_order {
            return self.put_in(tx, payments_at_once).await;
        }
        self.end(tx).await.map(|()| 0)
    }

    async fn put_in(
        &self,
        tx: &mut PgConnection,
        payments_at_once: i64,
    ) -> Result<i64, sqlx::Error> {
        let payments: Vec<Payment> = sqlx::query_as(PAYMENTS)
            .bind(self.merchant_id)
            .bind(self.passed_order)
            .bind(self.through_order)
            .bind(CURRENCY)
            .bind(self.incarnation)
            .bind(payments_at_once)
            .bind(self.batch_id)
            .fetch_all(&mut *tx)
            .await?;
        if payments.is_empty() {
            return self
                .stop(tx, StoppedBecause::TotalDiffers)
                .await
                .map(|()| 0);
        }
        let progress = match self.checked(tx, &payments).await? {
            Ok(progress) => progress,
            Err(because) => return self.stop(tx, because).await.map(|()| 0),
        };
        let (ids, amounts): (Vec<_>, Vec<_>) = payments
            .iter()
            .filter(|payment| payment.taken_in.is_none())
            .map(|payment| (payment.payment_id, payment.sent))
            .unzip();
        sqlx::query(PUT_IN)
            .bind(self.batch_id)
            .bind(ids)
            .bind(amounts)
            .execute(&mut *tx)
            .await?;
        sqlx::query(ADVANCE)
            .bind(self.batch_id)
            .bind(progress.through)
            .bind(progress.payments)
            .bind(progress.amount)
            .execute(tx)
            .await?;
        Ok(progress.payments - self.payments)
    }

    async fn checked(
        &self,
        tx: &mut PgConnection,
        payments: &[Payment],
    ) -> Result<Result<Progress, StoppedBecause>, sqlx::Error> {
        let ids: Vec<String> = payments
            .iter()
            .map(|payment| payment.payment_id.to_string())
            .collect();
        let names: Vec<&str> = ids.iter().map(String::as_str).collect();
        let records = payouts_in(tx, self.batch_id, &names).await.map_err(store)?;
        let asked: Vec<_> = payments.iter().map(Payment::command).collect();
        let commands: HashMap<String, Kept> = commands_of(tx, &asked, RECORDED).await?;
        let sent: Vec<_> = names
            .iter()
            .map(|id| {
                let again = matches!(records.get(*id), Some(Ok(kept)) if kept.sent_before > 0);
                let sending = Sending {
                    batch_id: self.batch_id,
                    again,
                };
                (*id, sending)
            })
            .collect();
        let confirmations = confirmations_of(tx, &sent).await?;
        let mut progress = Progress {
            through: self.passed_order,
            payments: self.payments,
            amount: self.amount,
        };
        for (payment, id) in payments.iter().zip(&ids) {
            let confirmation = confirmations.get(id).copied().unwrap_or(Kept::Not);
            let fits = payment.taken_in.is_none_or(|sent| sent == payment.sent)
                && commands.get(id) == Some(&Kept::AsExpected)
                && payment.seen(records.get(id), confirmation).is_untouched();
            let past = progress
                .past(payment.batch_order, payment.sent)
                .filter(|_| fits);
            let Some(past) = past else {
                return Ok(Err(StoppedBecause::PaymentDiffers {
                    payment_id: payment.payment_id,
                }));
            };
            progress = past;
        }
        Ok(Ok(progress))
    }

    async fn end(&self, tx: &mut PgConnection) -> Result<(), sqlx::Error> {
        let merchant = self.merchant_id.to_string();
        let Some((control, gate)) = hold_for_a_batch(tx, &merchant).await? else {
            return Err(sqlx::Error::Protocol(
                "The control row of the payouts was not read".into(),
            ));
        };
        lock_merchant(tx, self.merchant_id).await?;
        let recorded = Recorded {
            payments: self.payments,
            amount: self.amount,
            through_order: self.through_order,
            of_another_incarnation: self.incarnation != control.incarnation,
        };
        let account = AccountNow {
            id: self.account_id,
            current_since: self.account_current_since,
        };
        let (standing, _) = standing_of(
            tx,
            self.merchant_id,
            account,
            &recorded,
            Default::default(),
            Some(self.batch_id),
        )
        .await?;
        let whole = WholeDraft {
            payments: self.payments,
            amount: self.amount,
            of_payments: self.of_payments,
            of_amount: self.of_amount,
            of_today: self.of_today,
            gate_open: gate == PayoutGate::Open,
        };
        match whole.verdict(standing) {
            DraftVerdict::Seal => {
                sqlx::query(SEAL).bind(self.batch_id).execute(tx).await?;
                Ok(())
            }
            DraftVerdict::Drop(because) => self.give_up(tx, because).await,
            DraftVerdict::Differs => self.stop(tx, StoppedBecause::TotalDiffers).await,
        }
    }

    async fn give_up(
        &self,
        tx: &mut PgConnection,
        because: DroppedBecause,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(DROP)
            .bind(self.batch_id)
            .bind(because.name())
            .execute(&mut *tx)
            .await?;
        warn!(
            batch_id = %self.batch_id,
            merchant_id = self.merchant_id,
            because = because.name(),
            "The draft of a payout batch is dropped, and its payouts go into a later batch"
        );
        if let DroppedBecause::Waits(reason) = because {
            keep_waiting(tx, self.merchant_id, reason, self.amount).await?;
        }
        Ok(())
    }

    async fn take_out(
        &self,
        tx: &mut PgConnection,
        payments_at_once: i64,
    ) -> Result<i64, sqlx::Error> {
        let taken = sqlx::query(TAKE_OUT)
            .bind(self.batch_id)
            .bind(payments_at_once)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        let taken = i64::try_from(taken).unwrap_or(i64::MAX);
        sqlx::query(EMPTIED)
            .bind(self.batch_id)
            .bind(taken < payments_at_once)
            .execute(tx)
            .await?;
        Ok(taken)
    }

    async fn stop(
        &self,
        tx: &mut PgConnection,
        because: StoppedBecause,
    ) -> Result<(), sqlx::Error> {
        lock_merchant(tx, self.merchant_id).await?;
        sqlx::query(STOP)
            .bind(self.batch_id)
            .bind(because.name())
            .bind(because.payment_id())
            .execute(&mut *tx)
            .await?;
        warn!(
            batch_id = %self.batch_id,
            merchant_id = self.merchant_id,
            because = because.name(),
            payment_id = because.payment_id(),
            "The draft of a payout batch is stopped, and its merchant gets no batch until a person looked at it"
        );
        keep_waiting(
            tx,
            self.merchant_id,
            BatchWaits::DraftStopped,
            self.of_amount,
        )
        .await?;
        Ok(())
    }
}
