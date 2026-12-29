use std::{collections::HashMap, time::Duration};

use jaypay_common::database::Database;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use super::{begin, evidence::hold, lock_merchant};
use crate::{
    adapter::{
        payout_records::{PayoutKept, PayoutRecords, payouts_of},
        persistence::{post_all, record_new_commands},
    },
    application::{StoreFailed, posting},
    domain::{
        Entry,
        payout_batch::{
            BatchWork, HeldBecause, Kept, PaymentSeen, PaymentStep, Progress, StoppedBecause,
        },
    },
    ledger::{Command, FINGERPRINT_VERSION},
};

const CONFIRMED_BY: &str = "banking-service";
const CONFIRMED: &str = "CONFIRMED";

const HELD: &str = "UPDATE scheduled_job_run SET moved_at = clock_timestamp(), \
         leased_until = clock_timestamp() + make_interval(secs => $3), done = done + $4 \
     WHERE run_id = $1 AND lease_id = $2 AND ended_at IS NULL AND leased_until > clock_timestamp() \
     RETURNING stop_asked_by_change IS NOT NULL";

const NEXT: &str = "SELECT work.batch_id, work.kind, work.through_payment_id, work.payments, work.amount, \
         batch.merchant_id, batch.payments AS of_payments, batch.amount AS of_amount, \
         told.kind AS told_kind, told.transaction_number AS told_number \
     FROM payout_batch_work work JOIN payout_batch batch USING (batch_id) \
     JOIN payout_batch_evidence told ON told.batch_id = work.batch_id AND CASE work.kind \
       WHEN 'CONFIRMATION' THEN told.kind = 'MOVEMENT' WHEN 'REVERSAL' THEN told.kind = 'RETURN' \
       ELSE told.kind IN ('REFUSAL', 'CANCELLATION') END \
     WHERE work.done_at IS NULL AND work.stopped_at IS NULL AND work.batch_id <> ALL($1) \
       AND (work.kind <> 'REVERSAL' OR EXISTS ( \
         SELECT 1 FROM payout_batch_work first WHERE first.batch_id = work.batch_id \
           AND first.kind = 'CONFIRMATION' AND first.done_at IS NOT NULL)) \
     ORDER BY work.served_at, work.batch_id LIMIT 1 FOR UPDATE OF work SKIP LOCKED";

const PAYMENTS: &str = "SELECT item.payment_id, item.sent, item.released_at IS NOT NULL AS released, \
         coalesce(owed.merchant_id, 0) AS merchant_id, coalesce(owed.owed, 0) AS owed, \
         coalesce(owed.offset_kept, 0) AS offset_kept, \
         coalesce(owed.for_batch AND owed.provenance = 'LIVE' AND owed.merchant_id = batch.merchant_id \
           AND owed.sent = item.sent AND owed.currency = batch.currency \
           AND owed.control_incarnation = granted.incarnation \
           AND owed.control_revision <= granted.control_revision, false) AS as_granted \
     FROM payout_batch_item item JOIN payout_batch batch USING (batch_id) \
     LEFT JOIN payout_batch_reservation granted USING (batch_id) \
     LEFT JOIN payout_obligation owed USING (payment_id) \
     WHERE item.batch_id = $1 AND item.payment_id > $2 ORDER BY item.payment_id LIMIT $3";

const COMMANDS: &str = "SELECT command.business_id, coalesce(command.operation = $2 AND command.caller = $3 \
         AND command.result = $4 AND command.fingerprint_version = $5 AND command.fingerprint = asked.fingerprint \
         AND command.entry_keys = ARRAY[asked.entry_key], false) AS as_expected \
     FROM unnest($6::text[], $7::text[], $8::text[]) AS asked (business_id, fingerprint, entry_key) \
     JOIN ledger_command command ON command.scope = $1 AND command.business_id = asked.business_id";

const RELEASE: &str = "UPDATE payout_batch_item SET released_at = now() \
     WHERE batch_id = $1 AND payment_id = ANY($2) AND released_at IS NULL";

const ADVANCE: &str = "UPDATE payout_batch_work SET through_payment_id = $3, payments = $4, amount = $5, \
         served_at = clock_timestamp(), done_at = CASE WHEN $6 THEN clock_timestamp() END \
     WHERE batch_id = $1 AND kind = $2";

const STOP: &str = "UPDATE payout_batch_work SET served_at = clock_timestamp(), stopped_at = clock_timestamp(), \
         stopped_because = $3, stopped_at_payment = $4 \
     WHERE batch_id = $1 AND kind = $2";

const PUT_BEHIND: &str = "UPDATE payout_batch_work SET served_at = clock_timestamp() \
     WHERE batch_id = $1 AND done_at IS NULL AND stopped_at IS NULL";

pub(super) struct Fence {
    pub run_id: i64,
    pub lease_id: Uuid,
    pub lease: Duration,
}

impl Fence {
    pub(super) async fn held(&self, pool: &PgPool) -> Result<Option<bool>, sqlx::Error> {
        let mut connection = pool.acquire().await?;
        self.counts(&mut connection, 0).await
    }

    async fn counts(
        &self,
        connection: &mut PgConnection,
        payments: i64,
    ) -> Result<Option<bool>, sqlx::Error> {
        sqlx::query_scalar(HELD)
            .bind(self.run_id)
            .bind(self.lease_id)
            .bind(self.lease.as_secs_f64())
            .bind(payments)
            .fetch_optional(connection)
            .await
    }
}

pub(super) enum Turned {
    Moved,
    NothingLeft,
    LeaseLost,
    Failed {
        batch_id: Uuid,
        failure: sqlx::Error,
    },
}

#[derive(FromRow)]
struct Next {
    batch_id: Uuid,
    kind: String,
    through_payment_id: i64,
    payments: i64,
    amount: i64,
    merchant_id: i64,
    of_payments: i64,
    of_amount: i64,
    told_kind: String,
    told_number: i64,
}

#[derive(FromRow)]
struct Payment {
    payment_id: i64,
    sent: i64,
    released: bool,
    merchant_id: i64,
    owed: i64,
    offset_kept: i64,
    as_granted: bool,
}

impl Payment {
    fn id(&self) -> String {
        self.payment_id.to_string()
    }

    fn is_the_payout(&self, kept: &PayoutKept) -> bool {
        kept.merchant == self.merchant_id.to_string()
            && kept.amount == self.owed
            && kept.offset == self.offset_kept
            && kept.paid_again.is_empty()
    }

    fn seen(&self, records: Option<&PayoutRecords>, command: Kept) -> PaymentSeen {
        let of = |posted: bool| if posted { Kept::AsExpected } else { Kept::Not };
        let kept = records.and_then(|records| records.as_ref().ok());
        PaymentSeen {
            as_granted: self.as_granted && kept.is_some_and(|kept| self.is_the_payout(kept)),
            released: self.released,
            confirmation: kept.map_or(Kept::Otherwise, |kept| of(kept.confirmed)),
            command,
            reversal: kept.map_or(Kept::Otherwise, |kept| of(kept.returned)),
        }
    }

    fn confirmation(&self, batch_id: Uuid) -> Option<Entry> {
        Entry::payout(
            &self.id(),
            &self.merchant_id.to_string(),
            self.owed,
            self.offset_kept,
        )
        .confirmed_by_its_batch(&batch_id.to_string())
    }
}

fn store(_: StoreFailed) -> sqlx::Error {
    sqlx::Error::Protocol("The entries of a payout batch were not recorded".into())
}

pub(super) async fn put_behind(database: &Database, batch_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(PUT_BEHIND)
        .bind(batch_id)
        .execute(database.pool())
        .await?;
    Ok(())
}

pub(super) async fn post_a_part(
    database: &Database,
    fence: &Fence,
    payments_at_once: i64,
    besides: &[Uuid],
) -> Result<Turned, sqlx::Error> {
    let mut tx = begin(database).await?;
    let Some(next) = sqlx::query_as::<_, Next>(NEXT)
        .bind(besides)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(Turned::NothingLeft);
    };
    let batch_id = next.batch_id;
    let posted = async {
        let payments = next.post(&mut tx, payments_at_once).await?;
        if fence.counts(&mut tx, payments).await?.is_none() {
            return Ok(Turned::LeaseLost);
        }
        tx.commit().await?;
        Ok(Turned::Moved)
    };
    Ok(posted
        .await
        .unwrap_or_else(|failure| Turned::Failed { batch_id, failure }))
}

impl Next {
    async fn post(&self, tx: &mut PgConnection, payments_at_once: i64) -> Result<i64, sqlx::Error> {
        let work = BatchWork::named(&self.kind)
            .ok_or_else(|| sqlx::Error::Protocol("A payout batch has unknown work".into()))?;
        let payments: Vec<Payment> = sqlx::query_as(PAYMENTS)
            .bind(self.batch_id)
            .bind(self.through_payment_id)
            .bind(payments_at_once)
            .fetch_all(&mut *tx)
            .await?;
        let last = i64::try_from(payments.len()).is_ok_and(|read| read < payments_at_once);
        match self.checked(tx, work, &payments, last).await? {
            Err(because) => {
                self.stop(tx, because).await?;
                Ok(0)
            }
            Ok((progress, unwritten)) => {
                self.write(tx, work, &unwritten).await?;
                sqlx::query(ADVANCE)
                    .bind(self.batch_id)
                    .bind(&self.kind)
                    .bind(progress.through)
                    .bind(progress.payments)
                    .bind(progress.amount)
                    .bind(last)
                    .execute(tx)
                    .await?;
                Ok(progress.payments - self.payments)
            }
        }
    }

    async fn checked<'a>(
        &self,
        tx: &mut PgConnection,
        work: BatchWork,
        payments: &'a [Payment],
        last: bool,
    ) -> Result<Result<(Progress, Vec<&'a Payment>), StoppedBecause>, sqlx::Error> {
        let ids: Vec<String> = payments.iter().map(Payment::id).collect();
        let names: Vec<&str> = ids.iter().map(String::as_str).collect();
        let records = payouts_of(tx, &names).await.map_err(store)?;
        let commands = commands_of(tx, &names).await?;
        let mut progress = Progress {
            through: self.through_payment_id,
            payments: self.payments,
            amount: self.amount,
        };
        let mut unwritten = Vec::new();
        for (payment, id) in payments.iter().zip(&ids) {
            let differs = StoppedBecause::PaymentDiffers {
                payment_id: payment.payment_id,
            };
            let command = commands.get(id).copied().unwrap_or(Kept::Not);
            match work.step(payment.seen(records.get(id), command)) {
                PaymentStep::Write => unwritten.push(payment),
                PaymentStep::Written => {}
                PaymentStep::Differs => return Ok(Err(differs)),
            }
            let Some(past) = progress.past(payment.payment_id, payment.sent) else {
                return Ok(Err(differs));
            };
            progress = past;
        }
        if last && (progress.payments, progress.amount) != (self.of_payments, self.of_amount) {
            return Ok(Err(StoppedBecause::TotalDiffers));
        }
        Ok(Ok((progress, unwritten)))
    }

    async fn write(
        &self,
        tx: &mut PgConnection,
        work: BatchWork,
        payments: &[&Payment],
    ) -> Result<(), sqlx::Error> {
        if work == BatchWork::Release {
            sqlx::query(RELEASE)
                .bind(self.batch_id)
                .bind(
                    payments
                        .iter()
                        .map(|payment| payment.payment_id)
                        .collect::<Vec<_>>(),
                )
                .execute(tx)
                .await?;
            return Ok(());
        }
        let entries = payments
            .iter()
            .map(|payment| {
                let confirmation = payment.confirmation(self.batch_id)?;
                Some(match work {
                    BatchWork::Reversal => {
                        confirmation.reversed_as(&Entry::returned_payout_key(&payment.id()))
                    }
                    BatchWork::Confirmation | BatchWork::Release => confirmation,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| sqlx::Error::Protocol("A payout of a batch sends nothing".into()))?;
        post(tx, &entries).await?;
        if work == BatchWork::Confirmation {
            let commands: Vec<_> = payments
                .iter()
                .zip(&entries)
                .map(|(payment, entry)| {
                    let command = Command::payout_confirmation(Some(CONFIRMED_BY), &payment.id());
                    (command, entry.key())
                })
                .collect();
            record_new_commands(tx, &commands, CONFIRMED)
                .await
                .map_err(store)?;
        }
        Ok(())
    }

    async fn stop(
        &self,
        tx: &mut PgConnection,
        because: StoppedBecause,
    ) -> Result<(), sqlx::Error> {
        lock_merchant(tx, self.merchant_id).await?;
        sqlx::query(STOP)
            .bind(self.batch_id)
            .bind(&self.kind)
            .bind(because.name())
            .bind(because.payment_id())
            .execute(&mut *tx)
            .await?;
        hold(
            tx,
            self.batch_id,
            HeldBecause::PayoutsDoNotMatch,
            &self.told_kind,
            Some(self.told_number),
        )
        .await
    }
}

async fn commands_of(
    tx: &mut PgConnection,
    payment_ids: &[&str],
) -> Result<HashMap<String, Kept>, sqlx::Error> {
    let commands: Vec<_> = payment_ids
        .iter()
        .map(|id| Command::payout_confirmation(Some(CONFIRMED_BY), id))
        .collect();
    let Some(first) = commands.first() else {
        return Ok(HashMap::new());
    };
    let kept: Vec<(String, bool)> = sqlx::query_as(COMMANDS)
        .bind(first.operation().scope().name())
        .bind(first.operation().name())
        .bind(CONFIRMED_BY)
        .bind(CONFIRMED)
        .bind(FINGERPRINT_VERSION)
        .bind(payment_ids)
        .bind(
            commands
                .iter()
                .map(Command::fingerprint)
                .collect::<Vec<_>>(),
        )
        .bind(
            payment_ids
                .iter()
                .map(|id| Entry::confirmed_payout_key(id))
                .collect::<Vec<_>>(),
        )
        .fetch_all(tx)
        .await?;
    Ok(kept
        .into_iter()
        .map(|(id, as_expected)| {
            let kept = if as_expected {
                Kept::AsExpected
            } else {
                Kept::Otherwise
            };
            (id, kept)
        })
        .collect())
}

pub(super) async fn post(tx: &mut PgConnection, entries: &[Entry]) -> Result<(), sqlx::Error> {
    let postings = entries
        .iter()
        .map(posting)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| sqlx::Error::Protocol("An entry of a payout batch is not valid".into()))?;
    post_all(tx, &postings).await.map_err(store)
}

pub(super) async fn put_on_the_list(
    tx: &mut PgConnection,
    batch_id: Uuid,
    work: BatchWork,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payout_batch_work (batch_id, kind, queued_at, served_at) \
         VALUES ($1, $2, clock_timestamp(), clock_timestamp())",
    )
    .bind(batch_id)
    .bind(work.name())
    .execute(tx)
    .await?;
    Ok(())
}

pub(super) async fn unfinished_besides(
    tx: &mut PgConnection,
    merchant_id: i64,
    batch_id: Option<Uuid>,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT batch_id FROM payout_batch_work JOIN payout_batch USING (batch_id) \
         WHERE merchant_id = $1 AND done_at IS NULL AND batch_id IS DISTINCT FROM $2 \
         ORDER BY queued_at LIMIT 1",
    )
    .bind(merchant_id)
    .bind(batch_id)
    .fetch_optional(tx)
    .await
}
