use std::collections::{BTreeSet, HashMap};

use jaypay_common::bank_ids::{RECHARGE_PREFIX, REFUND_SUFFIX};
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use time::{Date, OffsetDateTime};
use tracing::info;

use super::{
    CashPass, KeptStatement, Lease, Matching, ReadAgain, Start, lines::JUDGE_AGAIN, lock_day,
    newest_pin,
};
use crate::{
    domain::{
        Account, AccountType, CREDIT_PREFIX, CREDIT_SUFFIX, CURRENCY, ChangeStatus, ChangeType,
        DEBIT_SUFFIX, Entry, Line,
        cash_match::{
            inside::{
                Asked, Commanded, Kind, Leg, Open, Record, Said, credit_of_the_remittance,
                entry_keys_of_a_top_up, held_as, held_top_up, late_hold, refund_of_the_charge,
                refunded_top_up, released_as, remittance, remittance_of_the_debit,
                top_up_charged_as,
            },
            revised::Booked,
        },
        checkpoint::PostingXid,
        statement::intake::Incomplete,
    },
    ledger::{Operation, Scope},
};

const LEDGER: &str = "LEDGER";
const BANK: &str = "BANK";

const CANDIDATES: &str = "SELECT side, named FROM ( \
       SELECT 'LEDGER' AS side, named, max(newest) AS newest FROM ( \
         SELECT pair_key AS named, max(item_id) AS newest FROM cash_item \
         WHERE account = $1 AND side = 'LEDGER' AND closed_at IS NULL AND pair_key IS NOT NULL \
         GROUP BY pair_key HAVING count(*) >= 2 \
         UNION ALL \
         SELECT debit.pair_key, greatest(debit.item_id, credit.item_id) \
         FROM cash_item debit JOIN cash_item credit \
           ON credit.account = debit.account AND credit.side = 'LEDGER' AND credit.closed_at IS NULL \
             AND credit.pair_key = left(debit.pair_key, length(debit.pair_key) - length($7)) || $8 \
         WHERE debit.account = $1 AND debit.side = 'LEDGER' AND debit.closed_at IS NULL \
           AND starts_with(debit.pair_key, $6) AND right(debit.pair_key, length($7)) = $7 \
           AND length(debit.pair_key) > length($6) + length($7)) entries \
       GROUP BY named \
       UNION ALL \
       SELECT 'BANK', charge.request_id, max(greatest(charge.item_id, refund.item_id)) \
       FROM cash_item charge JOIN cash_item refund \
         ON refund.account = charge.account AND refund.currency = charge.currency \
           AND refund.side = 'BANK' AND refund.request_id = charge.request_id || $5 \
           AND refund.closed_at IS NULL AND refund.amount < 0 \
           AND (refund.detail IS NULL \
             OR refund.detail NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN')) \
       WHERE charge.account = $1 AND charge.currency = $2 AND charge.side = 'BANK' \
         AND charge.closed_at IS NULL AND charge.amount > 0 \
         AND starts_with(charge.request_id, $4) \
         AND (charge.detail IS NULL \
           OR charge.detail NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN')) \
       GROUP BY charge.request_id) candidate \
     ORDER BY newest DESC LIMIT $3";

const OPEN_ENTRIES: &str = "SELECT item_id, currency, line_id, entry_key, transaction_number, statement_day, \
       statement_revision, request_id, amount, occurred_at, first_day, pair_key \
     FROM cash_item WHERE account = $1 AND side = 'LEDGER' AND pair_key = ANY($2) AND closed_at IS NULL \
     ORDER BY item_id";

const OPEN_LINES: &str = "SELECT item_id, currency, line_id, entry_key, transaction_number, statement_day, \
       statement_revision, request_id, amount, occurred_at, first_day, pair_key \
     FROM cash_item WHERE account = $1 AND currency = $2 AND side = 'BANK' AND closed_at IS NULL \
       AND ((request_id = $3 AND amount > 0) OR (request_id = $3 || $4 AND amount < 0)) \
       AND (detail IS NULL OR detail NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN')) \
     ORDER BY item_id";

const CHANGE: &str = "SELECT request_id, membership_id::text AS membership_id, change_type, status, amount, \
       refunded_request_id \
     FROM wallet_change WHERE request_id = $1";

const CHANGE_HELD: &str = "SELECT request_id, membership_id::text AS membership_id, change_type, status, amount, \
       refunded_request_id \
     FROM wallet_change WHERE request_id = $1 FOR UPDATE";

const COMMAND: &str = "SELECT operation, result, entry_keys FROM ledger_command \
     WHERE scope = $1 AND business_id = $2";

const LINES_OF_AN_ENTRY: &str = "SELECT entry.posting_xid::text AS xid, line.line_id, line.account_type, \
       line.account_owner, line.amount \
     FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
     WHERE entry.entry_key = $1 ORDER BY line.line_id";

const ENTRIES_AMONG: &str = "SELECT count(*) FROM ledger_entry WHERE entry_key = ANY($1)";

const PAIR_OF_THE_REFUND: &str = "SELECT pair_id FROM cash_internal_pair \
     WHERE account = $1 AND currency = $2 AND kind = $3 AND business_id = $4";

const CLOSE: &str = "UPDATE cash_item SET closed_at = now(), judged_at = now(), state = 'UNMATCHED', \
       detail = NULL \
     WHERE closed_at IS NULL AND item_id IN (SELECT item_id FROM cash_item \
       WHERE item_id = ANY($1) ORDER BY item_id FOR UPDATE)";

const RECORD: &str = "INSERT INTO cash_internal_pair (account, currency, kind, business_id, \
       side, first_item, second_item, first_amount, second_amount, first_day, second_day, \
       first_entry_key, second_entry_key, first_line_id, second_line_id, first_xid, second_xid, \
       first_transaction_number, second_transaction_number, first_request_id, second_request_id, \
       first_revision, second_revision, first_booked_second, first_booked_nanosecond, \
       second_booked_second, second_booked_nanosecond, proven_by_pair) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
       $16::text::xid8, $17::text::xid8, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28) \
     ON CONFLICT DO NOTHING";

#[derive(Clone, FromRow)]
struct Item {
    item_id: i64,
    currency: String,
    line_id: Option<i64>,
    entry_key: Option<String>,
    transaction_number: Option<i64>,
    statement_day: Option<Date>,
    statement_revision: Option<i32>,
    request_id: Option<String>,
    amount: i64,
    occurred_at: OffsetDateTime,
    first_day: Date,
    pair_key: Option<String>,
}

impl Item {
    fn found_under(&self, key: &str) -> bool {
        self.pair_key.as_deref() == Some(key)
    }

    fn posted_under(&self, key: &str) -> bool {
        self.entry_key.as_deref() == Some(key)
    }

    fn posted_as(&self, entries: &[Entry; 2]) -> bool {
        entries
            .iter()
            .any(|entry| self.entry_key.as_deref() == Some(entry.key()))
    }
}

#[derive(FromRow)]
struct ChangeRow {
    request_id: String,
    membership_id: String,
    change_type: String,
    status: String,
    amount: i64,
    refunded_request_id: Option<String>,
    #[sqlx(skip)]
    command: Option<CommandRow>,
}

#[derive(FromRow)]
struct CommandRow {
    operation: String,
    result: String,
    entry_keys: Vec<String>,
}

impl ChangeRow {
    fn record(&self) -> Record<'_> {
        Record {
            request_id: &self.request_id,
            membership_id: &self.membership_id,
            change_type: ChangeType::named(&self.change_type),
            status: ChangeStatus::named(&self.status),
            amount: self.amount,
            refunds: self.refunded_request_id.as_deref(),
            command: self.command.as_ref().map(|command| Commanded {
                asked: match Operation::named(&command.operation) {
                    Some(Operation::TopUp) => Some(Asked::TopUp),
                    Some(Operation::Credit) => Some(Asked::Credit),
                    Some(Operation::DebitToBank) => Some(Asked::DebitToBank),
                    Some(Operation::Refund) => Some(Asked::Refund),
                    _ => None,
                },
                result: &command.result,
                entry_keys: &command.entry_keys,
            }),
        }
    }
}

#[derive(FromRow)]
struct PostedLine {
    xid: Option<String>,
    line_id: i64,
    account_type: String,
    account_owner: String,
    amount: i64,
}

struct Posted {
    item: Item,
    entry: Entry,
    line_id: i64,
    xid: PostingXid,
}

impl Posted {
    fn leg(&self) -> Leg<'_> {
        Leg {
            entry: &self.entry,
            amount: self.item.amount,
            currency: &self.item.currency,
            xid: Some(self.xid),
        }
    }

    fn side(&self) -> Side {
        Side {
            item_id: self.item.item_id,
            amount: self.item.amount,
            day: self.item.first_day,
            judged_as: self.item.request_id.clone(),
            entry_key: Some(self.entry.key().to_owned()),
            line_id: Some(self.line_id),
            xid: Some(self.xid.text()),
            listed: None,
        }
    }
}

struct Listed {
    revision: i32,
    booked: Booked,
}

struct Side {
    item_id: i64,
    amount: i64,
    day: Date,
    judged_as: Option<String>,
    entry_key: Option<String>,
    line_id: Option<i64>,
    xid: Option<String>,
    listed: Option<Listed>,
}

struct Proof {
    kind: Kind,
    business_id: String,
    side: &'static str,
    legs: [Side; 2],
    proven_by: Option<i64>,
}

enum Paired {
    Closed,
    Open,
    Overtaken,
    LeaseLost,
}

#[derive(Default)]
struct Read {
    statements: HashMap<Date, Option<Box<KeptStatement>>>,
    banking_did_not_answer: bool,
    first_stop: Option<(Incomplete, Date)>,
}

async fn open_entries(
    connection: &mut PgConnection,
    account: &str,
    key: &str,
) -> Result<Vec<Item>, sqlx::Error> {
    let keys: Vec<String> = [Some(key.to_owned()), credit_of_the_remittance(key)]
        .into_iter()
        .flatten()
        .collect();
    sqlx::query_as(OPEN_ENTRIES)
        .bind(account)
        .bind(keys)
        .fetch_all(connection)
        .await
}

async fn open_lines(
    connection: &mut PgConnection,
    account: &str,
    charge: &str,
) -> Result<Vec<Item>, sqlx::Error> {
    sqlx::query_as(OPEN_LINES)
        .bind(account)
        .bind(CURRENCY)
        .bind(charge)
        .bind(REFUND_SUFFIX)
        .fetch_all(connection)
        .await
}

async fn change_read(
    connection: &mut PgConnection,
    request_id: &str,
    read: &'static str,
) -> Result<Option<ChangeRow>, sqlx::Error> {
    let Some(mut change) = sqlx::query_as::<_, ChangeRow>(read)
        .bind(request_id)
        .fetch_optional(&mut *connection)
        .await?
    else {
        return Ok(None);
    };
    change.command = sqlx::query_as(COMMAND)
        .bind(Scope::Change.name())
        .bind(request_id)
        .fetch_optional(connection)
        .await?;
    Ok(Some(change))
}

async fn posted(connection: &mut PgConnection, item: &Item) -> Result<Option<Posted>, sqlx::Error> {
    let (Some(key), Some(line_id)) = (item.entry_key.as_deref(), item.line_id) else {
        return Ok(None);
    };
    let lines: Vec<PostedLine> = sqlx::query_as(LINES_OF_AN_ENTRY)
        .bind(key)
        .fetch_all(connection)
        .await?;
    let of_the_item = lines.iter().any(|line| {
        line.line_id == line_id
            && line.account_type == AccountType::Bank.name()
            && line.amount == item.amount
    });
    let xid = lines
        .first()
        .and_then(|line| line.xid.as_deref())
        .and_then(PostingXid::named);
    let entry = lines
        .into_iter()
        .map(|line| {
            AccountType::named(&line.account_type).map(|kind| Line {
                account: Account {
                    kind,
                    owner: line.account_owner,
                },
                amount: line.amount,
            })
        })
        .collect::<Option<Vec<_>>>()
        .and_then(|lines| Entry::found(key, lines));
    Ok(match (entry, xid, of_the_item) {
        (Some(entry), Some(xid), true) => Some(Posted {
            item: item.clone(),
            entry,
            line_id,
            xid,
        }),
        _ => None,
    })
}

async fn remittance_proven(
    connection: &mut PgConnection,
    debit_key: &str,
    items: &[Item],
) -> Result<Option<Proof>, sqlx::Error> {
    let (Some(remittance_id), Some(received_as)) = (
        remittance_of_the_debit(debit_key),
        credit_of_the_remittance(debit_key),
    ) else {
        return Ok(None);
    };
    let (held_shapes, released_shapes) = (held_as(debit_key, 1), released_as(debit_key, 1));
    let mut debits = items.iter().filter(|item| item.posted_under(debit_key));
    let mut others = items.iter().filter(|item| {
        item.posted_under(&received_as)
            || (item.found_under(debit_key)
                && !item.posted_under(debit_key)
                && !item.posted_as(&held_shapes)
                && !item.posted_as(&released_shapes))
    });
    let ((Some(debit), None), (Some(credit), None)) = (
        (debits.next(), debits.next()),
        (others.next(), others.next()),
    ) else {
        return Ok(None);
    };
    let Some(credit_key) = credit.entry_key.as_deref() else {
        return Ok(None);
    };
    let debited = change_read(connection, debit_key, CHANGE).await?;
    let credited = change_read(connection, credit_key, CHANGE).await?;
    let (Some(debit), Some(credit)) = (
        posted(connection, debit).await?,
        posted(connection, credit).await?,
    ) else {
        return Ok(None);
    };
    let judged = remittance(
        &debit.leg(),
        debited.as_ref().map(ChangeRow::record).as_ref(),
        &credit.leg(),
        credited.as_ref().map(ChangeRow::record).as_ref(),
    );
    Ok(judged.ok().map(|kind| Proof {
        kind,
        business_id: remittance_id.to_owned(),
        side: LEDGER,
        legs: [debit.side(), credit.side()],
        proven_by: None,
    }))
}

async fn top_up_proven(
    connection: &mut PgConnection,
    account: &str,
    top_up: &str,
    items: &[Item],
) -> Result<Option<Proof>, sqlx::Error> {
    let items: Vec<&Item> = items
        .iter()
        .filter(|item| item.found_under(top_up))
        .collect();
    let (held_shapes, released_shapes) = (held_as(top_up, 1), released_as(top_up, 1));
    let mut held = items.iter().filter(|item| item.posted_as(&held_shapes));
    let mut released = items.iter().filter(|item| item.posted_as(&released_shapes));
    let mut credit = items
        .iter()
        .filter(|item| item.entry_key.as_deref() == Some(top_up));
    let found = (
        (held.next(), held.next()),
        (released.next(), released.next()),
        (credit.next(), credit.next()),
    );
    let (first, second, credited) = match (found, items.len()) {
        (((None, _), (Some(released), None), (Some(credit), None)), 2)
        | (((Some(_), None), (Some(released), None), (Some(credit), None)), 3) => {
            (released, credit, true)
        }
        (((Some(held), None), (Some(released), None), (None, _)), 2) => (held, released, false),
        _ => return Ok(None),
    };
    let change = change_read(connection, top_up, CHANGE).await?;
    let (Some(first), Some(second)) = (
        posted(connection, first).await?,
        posted(connection, second).await?,
    ) else {
        return Ok(None);
    };
    let record = change.as_ref().map(ChangeRow::record);
    let (judged, proven_by) = if credited {
        (
            held_top_up(&first.leg(), &second.leg(), record.as_ref()),
            None,
        )
    } else {
        let pair: Option<i64> = sqlx::query_scalar(PAIR_OF_THE_REFUND)
            .bind(account)
            .bind(CURRENCY)
            .bind(Kind::TopUpRefundedBeforeAnyEntry.name())
            .bind(top_up)
            .fetch_optional(connection)
            .await?;
        (
            late_hold(&first.leg(), &second.leg(), record.as_ref(), pair.is_some()),
            pair,
        )
    };
    Ok(judged.ok().map(|kind| Proof {
        kind,
        business_id: top_up.to_owned(),
        side: LEDGER,
        legs: [first.side(), second.side()],
        proven_by,
    }))
}

fn charge_and_refund<'a>(charge: &str, items: &'a [Item]) -> Option<[&'a Item; 2]> {
    let [first, second] = items else {
        return None;
    };
    let is_the_charge = |item: &Item| item.request_id.as_deref() == Some(charge);
    match (is_the_charge(first), is_the_charge(second)) {
        (true, false) => Some([first, second]),
        (false, true) => Some([second, first]),
        _ => None,
    }
}

fn listed_as(item: &Item, statements: &Read) -> Option<Listed> {
    let kept = statements.statements.get(&item.statement_day?)?.as_ref()?;
    let statement = kept.verified()?.statement();
    let line = statement
        .lines
        .iter()
        .find(|line| Some(line.transaction_number) == item.transaction_number)?;
    let booked = Booked {
        transaction_number: line.transaction_number,
        request_id: line.request_id.clone(),
        amount: line.amount,
        booked_at: line.booked_at,
    };
    let kept_as = Booked {
        transaction_number: item.transaction_number?,
        request_id: item.request_id.clone()?,
        amount: item.amount,
        booked_at: item.occurred_at,
    };
    (statement.id.currency == item.currency
        && item.statement_revision == Some(statement.id.revision)
        && booked.same_to_the_microsecond(&kept_as))
    .then_some(Listed {
        revision: statement.id.revision,
        booked,
    })
}

async fn refund_proven(
    connection: &mut PgConnection,
    charge: &str,
    items: &[Item],
    statements: &Read,
) -> Result<Option<Proof>, sqlx::Error> {
    let (Some(top_up), Some([charged, refunded])) =
        (top_up_charged_as(charge), charge_and_refund(charge, items))
    else {
        return Ok(None);
    };
    let (Some(charge_listed), Some(refund_listed)) = (
        listed_as(charged, statements),
        listed_as(refunded, statements),
    ) else {
        return Ok(None);
    };
    let judged = refund_judged(
        connection,
        top_up,
        &said(charged, &charge_listed),
        &said(refunded, &refund_listed),
        CHANGE_HELD,
    )
    .await?;
    let side = |item: &Item, listed: Listed| {
        Some(Side {
            item_id: item.item_id,
            amount: item.amount,
            day: item.statement_day?,
            judged_as: item.request_id.clone(),
            entry_key: None,
            line_id: None,
            xid: None,
            listed: Some(listed),
        })
    };
    let (Ok(kind), Some(first), Some(second)) = (
        judged,
        side(charged, charge_listed),
        side(refunded, refund_listed),
    ) else {
        return Ok(None);
    };
    Ok(Some(Proof {
        kind,
        business_id: top_up.to_owned(),
        side: BANK,
        legs: [first, second],
        proven_by: None,
    }))
}

async fn refund_judged(
    connection: &mut PgConnection,
    top_up: &str,
    charge: &Said<'_>,
    refund: &Said<'_>,
    read: &'static str,
) -> Result<Result<Kind, Open>, sqlx::Error> {
    let change = change_read(connection, top_up, read).await?;
    let entries: i64 = sqlx::query_scalar(ENTRIES_AMONG)
        .bind(entry_keys_of_a_top_up(top_up))
        .fetch_one(connection)
        .await?;
    Ok(refunded_top_up(
        charge,
        refund,
        change.as_ref().map(ChangeRow::record).as_ref(),
        usize::try_from(entries).unwrap_or(usize::MAX),
    ))
}

async fn can_be_refund_proven(
    connection: &mut PgConnection,
    account: &str,
    pair: [&Item; 2],
) -> Result<bool, sqlx::Error> {
    let [charged, refunded] = pair;
    let (Some(charge), Some(refund)) = (
        charged.request_id.as_deref(),
        refunded.request_id.as_deref(),
    ) else {
        return Ok(false);
    };
    let Some(top_up) = top_up_charged_as(charge) else {
        return Ok(false);
    };
    let paired: Option<i64> = sqlx::query_scalar(PAIR_OF_THE_REFUND)
        .bind(account)
        .bind(CURRENCY)
        .bind(Kind::TopUpRefundedBeforeAnyEntry.name())
        .bind(top_up)
        .fetch_optional(&mut *connection)
        .await?;
    if paired.is_some() {
        return Ok(false);
    }
    let judged = refund_judged(
        connection,
        top_up,
        &kept_as(charged, charge),
        &kept_as(refunded, refund),
        CHANGE,
    )
    .await?;
    Ok(judged.is_ok())
}

fn kept_as<'a>(item: &'a Item, request_id: &'a str) -> Said<'a> {
    Said {
        request_id,
        amount: item.amount,
        currency: &item.currency,
    }
}

fn said<'a>(item: &'a Item, listed: &'a Listed) -> Said<'a> {
    Said {
        request_id: &listed.booked.request_id,
        amount: listed.booked.amount,
        currency: &item.currency,
    }
}

fn listed(side: &Side) -> Option<&Listed> {
    side.listed.as_ref()
}

async fn closed_as(
    mut transaction: Transaction<'static, Postgres>,
    account: &str,
    proof: Proof,
) -> Result<Paired, sqlx::Error> {
    let [first, second] = &proof.legs;
    let closed = sqlx::query(CLOSE)
        .bind([first.item_id, second.item_id])
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    if closed != 2 {
        return Ok(Paired::Open);
    }
    let booked = |side: &Side| {
        side.listed.as_ref().map(|listed| {
            (
                listed.booked.booked_at.unix_timestamp(),
                i32::try_from(listed.booked.booked_at.nanosecond()).unwrap_or(i32::MAX),
            )
        })
    };
    let recorded = sqlx::query(RECORD)
        .bind(account)
        .bind(CURRENCY)
        .bind(proof.kind.name())
        .bind(&proof.business_id)
        .bind(proof.side)
        .bind(first.item_id)
        .bind(second.item_id)
        .bind(first.amount)
        .bind(second.amount)
        .bind(first.day)
        .bind(second.day)
        .bind(&first.entry_key)
        .bind(&second.entry_key)
        .bind(first.line_id)
        .bind(second.line_id)
        .bind(&first.xid)
        .bind(&second.xid)
        .bind(listed(first).map(|listed| listed.booked.transaction_number))
        .bind(listed(second).map(|listed| listed.booked.transaction_number))
        .bind(listed(first).map(|listed| listed.booked.request_id.as_str()))
        .bind(listed(second).map(|listed| listed.booked.request_id.as_str()))
        .bind(listed(first).map(|listed| listed.revision))
        .bind(listed(second).map(|listed| listed.revision))
        .bind(booked(first).map(|(second, _)| second))
        .bind(booked(first).map(|(_, nanosecond)| nanosecond))
        .bind(booked(second).map(|(second, _)| second))
        .bind(booked(second).map(|(_, nanosecond)| nanosecond))
        .bind(proof.proven_by)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
    if recorded == 0 {
        return Ok(Paired::Open);
    }
    let judged_again: BTreeSet<&str> = proof
        .legs
        .iter()
        .filter_map(|side| side.judged_as.as_deref())
        .collect();
    if !judged_again.is_empty() {
        sqlx::query(JUDGE_AGAIN)
            .bind(account)
            .bind(CURRENCY)
            .bind(judged_again.into_iter().collect::<Vec<_>>())
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(Paired::Closed)
}

impl CashPass {
    pub(super) async fn inside_paired(
        &self,
        lease: Lease,
        start: &Start,
        not_in_force: &BTreeSet<Date>,
        left_some: &mut bool,
    ) -> Result<Matching, sqlx::Error> {
        let most = self.timing.most_pairs_of_a_look;
        let candidates: Vec<(String, String)> = self
            .within(
                sqlx::query_as(CANDIDATES)
                    .bind(&start.account)
                    .bind(CURRENCY)
                    .bind(i64::try_from(most).unwrap_or(i64::MAX))
                    .bind(RECHARGE_PREFIX)
                    .bind(REFUND_SUFFIX)
                    .bind(CREDIT_PREFIX)
                    .bind(DEBIT_SUFFIX)
                    .bind(CREDIT_SUFFIX)
                    .fetch_all(&self.pool),
            )
            .await?;
        if candidates.len() >= most {
            *left_some = true;
            info!(
                most,
                "More open items share a business than one look reads, so the oldest of them wait for a later look"
            );
        }
        let mut read = Read::default();
        let mut closed = 0;
        for (side, key) in &candidates {
            if !self.renewed(lease).await? {
                return Ok(Matching::LeaseLost);
            }
            let paired = if side == LEDGER {
                self.within(self.entries_paired(lease, start, key)).await?
            } else {
                self.lines_paired(lease, start, not_in_force, key, &mut read)
                    .await?
            };
            match paired {
                Paired::Closed => closed += 1,
                Paired::Open => {}
                Paired::Overtaken => return Ok(Matching::Overtaken),
                Paired::LeaseLost => return Ok(Matching::LeaseLost),
            }
        }
        if closed > 0 {
            info!(
                pairs = closed,
                "Closed items that the bank has no other side of by the records of their business"
            );
        }
        Ok(read.first_stop.map_or(Matching::Done, |(reason, day)| {
            Matching::Stopped(reason, day)
        }))
    }

    async fn entries_paired(
        &self,
        lease: Lease,
        start: &Start,
        key: &str,
    ) -> Result<Paired, sqlx::Error> {
        let Some(mut transaction) = self.held(lease).await? else {
            return Ok(Paired::LeaseLost);
        };
        let items = open_entries(&mut transaction, &start.account, key).await?;
        let proof = match remittance_proven(&mut transaction, key, &items).await? {
            Some(proof) => Some(proof),
            None => top_up_proven(&mut transaction, &start.account, key, &items).await?,
        };
        match proof {
            Some(proof) => closed_as(transaction, &start.account, proof).await,
            None => Ok(Paired::Open),
        }
    }

    async fn lines_paired(
        &self,
        lease: Lease,
        start: &Start,
        not_in_force: &BTreeSet<Date>,
        charge: &str,
        read: &mut Read,
    ) -> Result<Paired, sqlx::Error> {
        if read.banking_did_not_answer {
            return Ok(Paired::Open);
        }
        let mut connection = self.within(self.pool.acquire()).await?;
        let seen = self
            .within(open_lines(&mut connection, &start.account, charge))
            .await?;
        let Some(pair) = charge_and_refund(charge, &seen) else {
            return Ok(Paired::Open);
        };
        if pair[1].request_id.as_deref() != Some(refund_of_the_charge(charge).as_str())
            || !self
                .within(can_be_refund_proven(&mut connection, &start.account, pair))
                .await?
        {
            return Ok(Paired::Open);
        }
        drop(connection);
        let Some(days) = pair
            .iter()
            .map(|item| {
                item.statement_day
                    .filter(|day| *day > start.issue.day && !not_in_force.contains(day))
            })
            .collect::<Option<BTreeSet<Date>>>()
        else {
            return Ok(Paired::Open);
        };
        for day in &days {
            if read.statements.contains_key(day) {
                continue;
            }
            let kept = match self.kept_issue(start, *day).await? {
                Some(issue) => match self.read_again(lease, start, &issue).await? {
                    ReadAgain::Kept(kept) => Some(kept),
                    ReadAgain::Stopped(Incomplete::BankingDidNotAnswer) => {
                        read.banking_did_not_answer = true;
                        read.first_stop
                            .get_or_insert((Incomplete::BankingDidNotAnswer, *day));
                        return Ok(Paired::Open);
                    }
                    ReadAgain::Stopped(reason) => {
                        read.first_stop.get_or_insert((reason, *day));
                        None
                    }
                    ReadAgain::LeaseLost => return Ok(Paired::LeaseLost),
                },
                None => None,
            };
            read.statements.insert(*day, kept);
        }
        if !self.renewed(lease).await? {
            return Ok(Paired::LeaseLost);
        }
        let read = &*read;
        self.within(async {
            let Some(mut transaction) = self.held(lease).await? else {
                return Ok(Paired::LeaseLost);
            };
            for day in &days {
                let Some(kept) = read.statements.get(day).and_then(Option::as_ref) else {
                    return Ok(Paired::Open);
                };
                lock_day(&mut transaction, &start.account, *day).await?;
                if newest_pin(&mut transaction, &start.account, *day).await?
                    != Some((kept.expected.id.revision, kept.expected.digest))
                {
                    return Ok(Paired::Overtaken);
                }
            }
            let items = open_lines(&mut transaction, &start.account, charge).await?;
            match refund_proven(&mut transaction, charge, &items, read).await? {
                Some(proof) => closed_as(transaction, &start.account, proof).await,
                None => Ok(Paired::Open),
            }
        })
        .await
    }
}
