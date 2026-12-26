use std::collections::BTreeMap;

use sqlx::{FromRow, PgConnection, PgPool, types::Json};

use super::{
    facts::PostedLine,
    new_entries::{self, NewEntries, NewEntry, NotWalked, Place, Walk, entries_between},
    payment_records::MOST_SHOWN,
    top_up_entries::failed,
};
use crate::{
    application::StoreFailed,
    domain::{Entry, PayoutEntryOf, canonical_number},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryShown {
    pub entry: NewEntry,
    pub lines: Vec<PostedLine>,
    pub line_count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutEntryShown {
    pub shown: EntryShown,
    pub payment_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counted {
    pub entries: i64,
    pub of_payments: i64,
    pub of_refunds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntriesRead {
    pub of_payments: Vec<EntryShown>,
    pub of_refunds: Vec<EntryShown>,
    pub of_payouts: Vec<PayoutEntryShown>,
    pub of_another_flow: usize,
    pub read: usize,
    pub counted: Counted,
    pub walked: NewEntries,
}

macro_rules! named_of {
    ($entries:expr) => {
        concat!(
            "WITH entry AS (",
            $entries,
            "), shaped AS ( \
             SELECT entry.*, entry.entry_key ~ '^payment-[0-9]+-decrease$' AS keyed, \
             entry.entry_key ~ '^refund:[0-9]+:[0-9]+$' AS keyed_as_a_refund, \
             moved.line_count, moved.of_a_merchant, moved.pays, moved.gives_back \
             FROM entry CROSS JOIN LATERAL ( \
                 SELECT count(*) AS line_count, \
                 coalesce(bool_or(account_type IN ('MERCHANT_PAYABLES', 'MERCHANT_RECEIVABLES', 'FEE_REVENUE')), false) AS of_a_merchant, \
                 coalesce(bool_or(account_type = 'WALLET' AND amount > 0), false) \
                 AND coalesce(bool_or(account_type IN ('MERCHANT_PAYABLES', 'FEE_REVENUE') AND amount < 0), false) AS pays, \
                 coalesce(bool_or(account_type = 'WALLET' AND amount < 0), false) \
                 AND coalesce(bool_or(account_type IN ('MERCHANT_PAYABLES', 'MERCHANT_RECEIVABLES', 'FEE_REVENUE') AND amount > 0), false) AS gives_back \
                 FROM ledger_line WHERE entry_key = entry.entry_key) moved \
             ), linked AS ( \
             SELECT shaped.*, NOT keyed AND (pays OR (gives_back AND NOT keyed_as_a_refund)) AND ( \
                 (SELECT count(*) > 0 FROM ledger_adjustment adjustment JOIN ledger_command command \
                     ON command.scope = 'ADJUSTMENT' AND command.business_id = adjustment.entry_key \
                     WHERE adjustment.entry_key = shaped.entry_key \
                     AND command.operation = 'ADJUSTMENT' AND command.result = 'RECORDED' \
                     AND command.entry_keys = ARRAY[shaped.entry_key]::text[]) \
                 OR (SELECT count(*) > 0 FROM ledger_hold hold JOIN ledger_command command \
                     ON command.scope = 'HOLD_END' AND command.business_id = hold.hold_key \
                     WHERE shaped.entry_key = 'hold:' || hold.hold_key AND hold.hold_key = substr(shaped.entry_key, 6) \
                     AND hold.entry_key = shaped.entry_key AND hold.status = 'CAPTURED' \
                     AND command.operation = 'HOLD_CAPTURE' AND command.result = 'CAPTURED' \
                     AND command.entry_keys = ARRAY[shaped.entry_key]::text[])) AS of_another_flow \
             FROM shaped \
             ), named AS ( \
             SELECT linked.*, (keyed OR pays) AND NOT of_another_flow AS of_a_payment, \
             (keyed_as_a_refund OR gives_back) AND NOT (keyed OR pays) AND NOT of_another_flow AS of_a_refund \
             FROM linked) "
        )
    };
}

const NAMED_AMONG: &str = concat!(
    named_of!(
        "SELECT entry_key, place FROM unnest($1::text[]) WITH ORDINALITY AS asked (entry_key, place)"
    ),
    "SELECT named.of_a_payment, named.of_a_refund, named.of_another_flow, \
     named.line_count, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = named.entry_key AND named.of_a_merchant \
         ORDER BY line_id LIMIT $2) line) AS lines \
     FROM named ORDER BY named.place"
);

const COUNTED_BETWEEN: &str = concat!(
    named_of!(entries_between!()),
    "SELECT count(*), count(*) FILTER (WHERE of_a_payment), count(*) FILTER (WHERE of_a_refund) FROM named"
);

const PAYMENTS_PAID_TWICE_BY: &str = "SELECT debit_request_id, payment_id FROM bank_claim \
     WHERE kind = 'PAYOUT_PAID_TWICE' AND debit_request_id = ANY($1)";

#[derive(FromRow)]
struct NamedRow {
    of_a_payment: bool,
    of_a_refund: bool,
    of_another_flow: bool,
    line_count: i64,
    lines: Json<Vec<PostedLine>>,
}

pub async fn counted_between(
    snapshot: &mut PgConnection,
    from: &Place,
    to: &Place,
) -> Result<Counted, StoreFailed> {
    let (entries, of_payments, of_refunds) =
        new_entries::counted(snapshot, COUNTED_BETWEEN, from, to).await?;
    Ok(Counted {
        entries,
        of_payments,
        of_refunds,
    })
}

async fn payments_paid_twice_by(
    snapshot: &mut PgConnection,
    entries: &[NewEntry],
) -> Result<BTreeMap<String, Option<String>>, StoreFailed> {
    let transfers: Vec<&str> = entries
        .iter()
        .filter_map(|entry| match Entry::named_as_of_a_payout(&entry.key)? {
            PayoutEntryOf::SecondTransfer(transfer) => Some(transfer),
            _ => None,
        })
        .collect();
    if transfers.is_empty() {
        return Ok(BTreeMap::new());
    }
    let claimed: Vec<(String, Option<String>)> = sqlx::query_as(PAYMENTS_PAID_TWICE_BY)
        .bind(&transfers)
        .fetch_all(snapshot)
        .await
        .map_err(failed)?;
    Ok(claimed.into_iter().collect())
}

fn payment_of_the_payout(
    entry_key: &str,
    paid_twice_by: &BTreeMap<String, Option<String>>,
) -> Option<Option<String>> {
    match Entry::named_as_of_a_payout(entry_key)? {
        PayoutEntryOf::Payment(payment_id) => Some(Some(payment_id.to_owned())),
        PayoutEntryOf::NoPayment => Some(None),
        PayoutEntryOf::SecondTransfer(transfer) => paid_twice_by.get(transfer).map(|payment_id| {
            payment_id
                .clone()
                .filter(|payment_id| canonical_number(payment_id))
        }),
    }
}

pub async fn entries_after(pool: &PgPool, walk: &Walk) -> Result<EntriesRead, NotWalked> {
    let (mut snapshot, mut walked) = new_entries::read(pool, walk).await?;
    let entries = std::mem::take(&mut walked.entries);
    let keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
    let rows: Vec<NamedRow> = sqlx::query_as(NAMED_AMONG)
        .bind(&keys)
        .bind(MOST_SHOWN)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let counted = counted_between(&mut snapshot, &walked.from, &walked.read_to()).await?;
    let paid_twice_by = payments_paid_twice_by(&mut snapshot, &entries).await?;
    snapshot.commit().await.map_err(failed)?;
    let read = entries.len();
    let of_another_flow = rows.iter().filter(|row| row.of_another_flow).count();
    let (mut of_payments, mut of_refunds, mut of_payouts) = (Vec::new(), Vec::new(), Vec::new());
    for (entry, row) in entries.into_iter().zip(rows) {
        let of_a_payout = payment_of_the_payout(&entry.key, &paid_twice_by);
        let shown = EntryShown {
            entry,
            lines: row.lines.0,
            line_count: row.line_count,
        };
        if let Some(payment_id) = of_a_payout {
            of_payouts.push(PayoutEntryShown {
                shown: shown.clone(),
                payment_id,
            });
        }
        match (row.of_a_payment, row.of_a_refund) {
            (true, _) => of_payments.push(shown),
            (false, true) => of_refunds.push(shown),
            (false, false) => {}
        }
    }
    Ok(EntriesRead {
        of_payments,
        of_refunds,
        of_payouts,
        of_another_flow,
        read,
        counted,
        walked,
    })
}
