use std::collections::{HashMap, HashSet};

use sqlx::{FromRow, PgConnection};

use super::{
    payout_batch::lock_the_order,
    persistence::{
        ObligationRow, entries_found, failed, member_number, number, obligation_columns, post_all,
        record_new_commands,
    },
};
use crate::{
    application::{DebitKept, KeptPayout, NewPayout, PayoutsAtOnce, RECORDED, StoreFailed},
    domain::{Entry, ObligationProvenance, PayoutObligation},
    ledger::{Recorded, Scope},
};

const COMMANDS: &str = "SELECT business_id, fingerprint, fingerprint_version, result \
     FROM ledger_command WHERE scope = $1 AND business_id = ANY($2)";

const OBLIGATIONS: &str = concat!(
    "SELECT ",
    obligation_columns!(),
    " FROM payout_obligation WHERE payment_id = ANY($1)"
);

const LOCK_DEBITS: &str = "SELECT request_id FROM wallet_change WHERE request_id = ANY($1) ORDER BY request_id FOR UPDATE";

const PAID_UNDER: &str =
    "SELECT debit_request_id, payment_id FROM payout_obligation WHERE debit_request_id = ANY($1)";

const REFUNDS_BEFORE_THE_PAYOUT: &str = "SELECT debit_request_id, entry_key FROM payment_refund \
     WHERE debit_request_id = ANY($1) AND NOT after_payout ORDER BY entry_key";

const NOTE_OBLIGATIONS: &str = "WITH noted AS ( \
       INSERT INTO payout_obligation \
           (payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, sent, fee, provenance, \
            control_incarnation, control_revision) \
       SELECT payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, owed - offset_kept, fee, $1, \
              control.incarnation, control.revision \
       FROM unnest($2::bigint[], $3::text[], $4::text[], $5::bigint[], $6::bigint[], $7::bigint[], $8::bigint[]) \
         AS new (payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, fee) \
       CROSS JOIN payout_control control \
       ON CONFLICT DO NOTHING \
       RETURNING payment_id, debit_request_id, entry_key, merchant_id, owed, offset_kept, \
                 control_incarnation, control_revision), \
     listed AS ( \
       INSERT INTO payout_batch_input (payment_id, merchant_id, batch_order) \
       SELECT payment_id, merchant_id, nextval('payout_batch_order') FROM noted \
       RETURNING payment_id) \
     SELECT noted.*, true AS in_batch_input FROM noted JOIN listed USING (payment_id)";

#[derive(FromRow)]
struct CommandRow {
    business_id: String,
    fingerprint: String,
    fingerprint_version: i16,
    result: String,
}

impl PayoutsAtOnce for PgConnection {
    async fn lock_the_order_of(&mut self, merchant_id: &str) -> Result<(), StoreFailed> {
        lock_the_order(self, member_number(merchant_id)?)
            .await
            .map_err(failed)
    }

    async fn payouts_kept(
        &mut self,
        payment_ids: &[&str],
    ) -> Result<HashMap<String, KeptPayout>, StoreFailed> {
        let keys: Vec<String> = payment_ids.iter().copied().map(Entry::payout_key).collect();
        let mut entries = entries_found(self, &keys).await?;
        if entries.is_empty() {
            return Ok(HashMap::new());
        }
        let mut commands: HashMap<String, Recorded> = sqlx::query_as(COMMANDS)
            .bind(Scope::Payout.name())
            .bind(payment_ids)
            .fetch_all(&mut *self)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|row: CommandRow| {
                let recorded = Recorded {
                    fingerprint: row.fingerprint,
                    fingerprint_version: row.fingerprint_version,
                    result: row.result,
                };
                (row.business_id, recorded)
            })
            .collect();
        let numbers = payment_ids
            .iter()
            .copied()
            .map(number)
            .collect::<Result<Vec<_>, _>>()?;
        let mut obligations: HashMap<String, PayoutObligation> = sqlx::query_as(OBLIGATIONS)
            .bind(numbers)
            .fetch_all(&mut *self)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|row: ObligationRow| (row.payment_id.to_string(), row.into()))
            .collect();
        Ok(payment_ids
            .iter()
            .zip(&keys)
            .filter_map(|(payment_id, key)| {
                let kept = KeptPayout {
                    entry: entries.remove(key)?,
                    command: commands.remove(*payment_id),
                    obligation: obligations.remove(*payment_id),
                };
                Some(((*payment_id).to_owned(), kept))
            })
            .collect())
    }

    async fn lock_debits(
        &mut self,
        debit_request_ids: &[&str],
    ) -> Result<HashSet<String>, StoreFailed> {
        let locked: Vec<String> = sqlx::query_scalar(LOCK_DEBITS)
            .bind(debit_request_ids)
            .fetch_all(self)
            .await
            .map_err(failed)?;
        Ok(locked.into_iter().collect())
    }

    async fn payments_paid_under(
        &mut self,
        debit_request_ids: &[&str],
    ) -> Result<HashMap<String, String>, StoreFailed> {
        let paid: Vec<(String, i64)> = sqlx::query_as(PAID_UNDER)
            .bind(debit_request_ids)
            .fetch_all(self)
            .await
            .map_err(failed)?;
        Ok(paid
            .into_iter()
            .map(|(debit, payment_id)| (debit, payment_id.to_string()))
            .collect())
    }

    async fn debits_kept(
        &mut self,
        debit_request_ids: &[&str],
    ) -> Result<HashMap<String, DebitKept>, StoreFailed> {
        let refunds: Vec<(String, String)> = sqlx::query_as(REFUNDS_BEFORE_THE_PAYOUT)
            .bind(debit_request_ids)
            .fetch_all(&mut *self)
            .await
            .map_err(failed)?;
        let keys: Vec<&str> = debit_request_ids
            .iter()
            .copied()
            .chain(refunds.iter().map(|(_, key)| key.as_str()))
            .collect();
        let mut entries = entries_found(self, &keys).await?;
        let mut kept: HashMap<String, DebitKept> = debit_request_ids
            .iter()
            .filter_map(|debit| {
                let kept = DebitKept {
                    debit: entries.remove(*debit)?,
                    refunds: Vec::new(),
                };
                Some(((*debit).to_owned(), kept))
            })
            .collect();
        for (debit, key) in &refunds {
            let refund = entries.remove(key).ok_or_else(|| {
                tracing::error!(
                    entry_key = key,
                    "A refund of a payment names a ledger entry that holds no line"
                );
                StoreFailed
            })?;
            if let Some(kept) = kept.get_mut(debit) {
                kept.refunds.push(refund);
            }
        }
        Ok(kept)
    }

    async fn record_payouts(
        &mut self,
        payouts: &[NewPayout<'_>],
    ) -> Result<Vec<PayoutObligation>, StoreFailed> {
        if payouts.is_empty() {
            return Ok(Vec::new());
        }
        let postings: Vec<_> = payouts.iter().map(|payout| payout.posting).collect();
        post_all(self, &postings).await?;
        let mut noted = note_obligations(self, payouts).await?;
        let commands: Vec<_> = payouts
            .iter()
            .map(|payout| (payout.command, payout.obligation.entry_key.as_str()))
            .collect();
        record_new_commands(self, &commands, RECORDED).await?;
        payouts
            .iter()
            .map(|payout| {
                noted.remove(&payout.obligation.payment_id).ok_or_else(|| {
                    tracing::error!(
                        payment_id = payout.obligation.payment_id,
                        "A payout for a batch got no obligation, so none of its request is recorded"
                    );
                    StoreFailed
                })
            })
            .collect()
    }
}

async fn note_obligations(
    connection: &mut PgConnection,
    payouts: &[NewPayout<'_>],
) -> Result<HashMap<String, PayoutObligation>, StoreFailed> {
    fn of<'a, T>(payouts: &[NewPayout<'a>], read: impl Fn(&'a PayoutObligation) -> T) -> Vec<T> {
        payouts
            .iter()
            .map(|payout| read(payout.obligation))
            .collect()
    }
    let payments = of(payouts, |kept| number(&kept.payment_id))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let merchants = of(payouts, |kept| member_number(&kept.merchant_id))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let keys = of(payouts, |kept| kept.entry_key.as_str());
    let noted: Vec<ObligationRow> = sqlx::query_as(NOTE_OBLIGATIONS)
        .bind(ObligationProvenance::Live.name())
        .bind(payments)
        .bind(of(payouts, |kept| kept.debit_request_id.as_str()))
        .bind(&keys)
        .bind(merchants)
        .bind(of(payouts, |kept| kept.owed))
        .bind(of(payouts, |kept| kept.offset))
        .bind(payouts.iter().map(|payout| payout.fee).collect::<Vec<_>>())
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
    sqlx::query("DELETE FROM payout_obligation_unproven WHERE entry_key = ANY($1)")
        .bind(&keys)
        .execute(connection)
        .await
        .map_err(failed)?;
    Ok(noted
        .into_iter()
        .map(|row| (row.payment_id.to_string(), row.into()))
        .collect())
}
