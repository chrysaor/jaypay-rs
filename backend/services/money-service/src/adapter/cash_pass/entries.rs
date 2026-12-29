use std::collections::{BTreeMap, HashMap};

use sqlx::{FromRow, PgConnection, Row};
use time::{Date, OffsetDateTime};
use tokio::time::timeout;
use tracing::{info, warn};
use uuid::Uuid;

use super::{CashPass, Lease, Reached, Walked};
use crate::{
    adapter::new_entries::{self, NotWalked, Place, Walk},
    domain::{
        Account, AccountType, BatchStep, Entry, Line,
        cash_match::{
            expected::{Posted, Unnamed, payout_confirmed_by, request_of},
            inside::key_of_an_entry,
        },
        checkpoint::PostingXid,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movement {
    pub line_id: i64,
    pub entry_key: String,
    pub currency: String,
    pub amount: i64,
    pub recorded_at: OffsetDateTime,
    pub request: Result<String, Unnamed>,
    pub pair_key: Option<String>,
}

#[derive(FromRow)]
struct PostedLine {
    entry_key: String,
    recorded_at: OffsetDateTime,
    line_id: i64,
    account_type: String,
    account_owner: String,
    amount: i64,
    currency: String,
}

struct Ground {
    account: String,
    cut_off: OffsetDateTime,
    watermark: PostingXid,
    place: Place,
    incarnation: Option<String>,
}

const GROUND: &str = "SELECT genesis.account, genesis.ledger_cut_off, \
     genesis.ledger_watermark::text AS watermark, genesis.walk_from::text AS walk_from, pass.walked_to, \
     pass.walked_incarnation::text AS walked_incarnation \
     FROM cash_genesis genesis CROSS JOIN cash_pass pass";

const LINES_OF_THE_BANK_ENTRIES: &str = "SELECT entry.entry_key, entry.recorded_at, line.line_id, \
       line.account_type, line.account_owner, line.amount, line.currency \
     FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
     WHERE entry.entry_key = ANY($1) AND EXISTS (SELECT 1 FROM ledger_line bank \
       WHERE bank.entry_key = entry.entry_key AND bank.account_type = 'BANK') \
     ORDER BY line.line_id";

const RESERVED: &str = "SELECT payment_id::text AS payment_id, attempt_key FROM payout_reservation \
     WHERE payment_id = ANY($1)";

const RETURNED: &str = "SELECT batch_id, return_request_id FROM payout_batch_evidence \
     WHERE batch_id = ANY($1) AND kind = 'RETURN'";

const REFUNDS: &str = "SELECT request_id, refunded_request_id FROM wallet_change \
     WHERE request_id = ANY($1) AND refunded_request_id IS NOT NULL";

const MOVE: &str = "UPDATE cash_pass SET walked_to = $2 WHERE lease_id = $1";

const WALKED_IN: &str =
    "UPDATE cash_pass SET walked_incarnation = $2::text::uuid WHERE lease_id = $1";

const GIVE_UP_THE_PLACE: &str = "UPDATE cash_pass SET walked_to = $2, \
       walked_incarnation = coalesce($3::text::uuid, walked_incarnation) \
     WHERE lease_id = $1";

const ADD: &str = "INSERT INTO cash_item (account, currency, side, line_id, entry_key, request_id, amount, \
       occurred_at, first_day, state, detail, pair_key, ledger_xid) \
     SELECT $1, posted.currency, 'LEDGER', posted.line_id, posted.entry_key, posted.request_id, posted.amount, \
       posted.occurred_at, posted.first_day, \
       CASE WHEN posted.request_id IS NULL THEN 'SOURCE_INCOMPLETE' ELSE 'UNMATCHED' END, posted.detail, posted.pair_key, \
       posted.ledger_xid::xid8 \
     FROM unnest($2::text[], $3::bigint[], $4::text[], $5::text[], $6::bigint[], $7::timestamptz[], \
       $8::date[], $9::text[], $10::text[], $11::text[]) \
       AS posted (currency, line_id, entry_key, request_id, amount, occurred_at, first_day, detail, \
         pair_key, ledger_xid) \
     ORDER BY posted.line_id \
     ON CONFLICT (line_id) DO NOTHING";

pub async fn bank_movements(
    connection: &mut PgConnection,
    entry_keys: &[String],
) -> Result<Vec<Movement>, sqlx::Error> {
    let lines: Vec<PostedLine> = sqlx::query_as(LINES_OF_THE_BANK_ENTRIES)
        .bind(entry_keys)
        .fetch_all(&mut *connection)
        .await?;
    let mut entries: BTreeMap<&str, Vec<Option<Line>>> = BTreeMap::new();
    for line in &lines {
        entries.entry(&line.entry_key).or_default().push(
            AccountType::named(&line.account_type).map(|kind| Line {
                account: Account {
                    kind,
                    owner: line.account_owner.clone(),
                },
                amount: line.amount,
            }),
        );
    }
    let payments: Vec<i64> = entries
        .keys()
        .filter_map(|key| payout_confirmed_by(key)?.parse().ok())
        .collect();
    let reserved: HashMap<String, String> = sqlx::query_as(RESERVED)
        .bind(&payments)
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .collect();
    let batches: Vec<Uuid> = entries
        .keys()
        .filter_map(|key| Entry::bank_step_of_a_batch(key))
        .filter_map(|(step, batch_id)| (step == BatchStep::Return).then_some(batch_id))
        .collect();
    let returned: HashMap<Uuid, String> = sqlx::query_as(RETURNED)
        .bind(&batches)
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .collect();
    let keys: Vec<&str> = entries.keys().copied().collect();
    let refunds: HashMap<String, String> = sqlx::query_as(REFUNDS)
        .bind(&keys)
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .collect();
    let found: HashMap<&str, (Result<String, Unnamed>, Option<String>)> = entries
        .into_iter()
        .map(|(key, lines)| {
            let entry = lines
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .and_then(|lines| Entry::found(key, lines));
            let found = entry.map_or((Err(Unnamed::FamilyNamesNoRequest), None), |entry| {
                let posted = Posted {
                    entry: &entry,
                    reserved_as: payout_confirmed_by(key)
                        .and_then(|payment_id| reserved.get(payment_id))
                        .map(String::as_str),
                    refunds: refunds.get(key).map(String::as_str),
                    returned_as: Entry::bank_step_of_a_batch(key)
                        .and_then(|(_, batch_id)| returned.get(&batch_id))
                        .map(String::as_str),
                };
                (request_of(&posted), key_of_an_entry(&posted))
            });
            (key, found)
        })
        .collect();
    Ok(lines
        .iter()
        .filter(|line| line.account_type == AccountType::Bank.name())
        .map(|line| {
            let (request, pair_key) = found
                .get(line.entry_key.as_str())
                .cloned()
                .unwrap_or((Err(Unnamed::FamilyNamesNoRequest), None));
            Movement {
                line_id: line.line_id,
                entry_key: line.entry_key.clone(),
                currency: line.currency.clone(),
                amount: line.amount,
                recorded_at: line.recorded_at,
                request,
                pair_key,
            }
        })
        .collect())
}

fn unreadable(what: &str) -> sqlx::Error {
    sqlx::Error::Decode(what.into())
}

impl CashPass {
    pub(super) async fn entries_walked(&self, lease: Lease) -> Result<Walked, sqlx::Error> {
        for _ in 0..self.timing.most_pages_of_a_look {
            if !self.renewed(lease).await? {
                return Ok(Walked::LeaseLost);
            }
            let ground = self.ground().await?;
            let walk = Walk {
                after: Some(ground.place.clone()),
                until: None,
                size: self.timing.entries_of_a_page,
            };
            let read = timeout(
                self.timing.a_step_takes_at_most,
                new_entries::read(&self.pool, &walk),
            )
            .await
            .unwrap_or(Err(NotWalked::StoreFailed));
            let (mut snapshot, read) = match read {
                Ok(read) => read,
                Err(NotWalked::LedgerWentBack) => {
                    return Ok(if self.place_given_up(lease, &ground, None).await? {
                        Walked::LedgerWentBack
                    } else {
                        Walked::LeaseLost
                    });
                }
                Err(NotWalked::StoreFailed | NotWalked::EndsBeforeItStarts) => {
                    return Err(sqlx::Error::Protocol(
                        "the new entries of the ledger were not read".into(),
                    ));
                }
            };
            if let Some(incarnation) = &read.incarnation
                && ground.incarnation.as_ref() != Some(incarnation)
            {
                let kept = if ground.incarnation.is_none() {
                    self.walks_in(lease, incarnation).await?
                } else {
                    self.place_given_up(lease, &ground, Some(incarnation))
                        .await?
                };
                if !kept {
                    return Ok(Walked::LeaseLost);
                }
                continue;
            }
            if read.entries.is_empty() {
                return Ok(Walked::To(Reached::TheEnd(read.until)));
            }
            let not_in_the_start: Vec<String> = read
                .entries
                .iter()
                .filter(|entry| {
                    entry.recorded_at >= ground.cut_off || entry.posting_xid >= ground.watermark
                })
                .map(|entry| entry.key.clone())
                .collect();
            let movements = self
                .within(bank_movements(&mut snapshot, &not_in_the_start))
                .await?;
            drop(snapshot);
            let place = read.read_to().text();
            let posted_in: HashMap<&str, String> = read
                .entries
                .iter()
                .map(|entry| (entry.key.as_str(), entry.posting_xid.text()))
                .collect();
            let Some(added) = self
                .within(self.add_movements(lease, &ground, &place, &movements, &posted_in))
                .await?
            else {
                return Ok(Walked::LeaseLost);
            };
            if added > 0 {
                info!(
                    movements = added,
                    "Found new movements of the bank in the ledger"
                );
            }
            if read.next.is_none() {
                return Ok(Walked::To(Reached::TheEnd(read.until)));
            }
        }
        info!(
            "The walk of the matching has entries left, so nothing is matched before a look reads the last of them"
        );
        Ok(Walked::To(Reached::TheMostPages))
    }

    async fn walks_in(&self, Lease(lease): Lease, incarnation: &str) -> Result<bool, sqlx::Error> {
        let written = self
            .within(
                sqlx::query(WALKED_IN)
                    .bind(lease)
                    .bind(incarnation)
                    .execute(&self.pool),
            )
            .await?;
        Ok(written.rows_affected() > 0)
    }

    async fn place_given_up(
        &self,
        Lease(lease): Lease,
        ground: &Ground,
        incarnation: Option<&str>,
    ) -> Result<bool, sqlx::Error> {
        let first = Place::before(PostingXid::new(0));
        if incarnation.is_none() && ground.place == first {
            return Ok(true);
        }
        warn!(
            place = ground.place.text(),
            incarnation,
            "The ledger was restored or moved, so the walk of the matching gives up its place and begins at the first entry"
        );
        let written = self
            .within(
                sqlx::query(GIVE_UP_THE_PLACE)
                    .bind(lease)
                    .bind(first.text())
                    .bind(incarnation)
                    .execute(&self.pool),
            )
            .await?;
        Ok(written.rows_affected() > 0)
    }

    async fn ground(&self) -> Result<Ground, sqlx::Error> {
        let row = self
            .within(sqlx::query(GROUND).fetch_one(&self.pool))
            .await?;
        let transaction = |column: &str| {
            PostingXid::named(&row.try_get::<String, _>(column)?)
                .ok_or_else(|| unreadable("a transaction id that is none"))
        };
        let walked_to: Option<String> = row.try_get("walked_to")?;
        Ok(Ground {
            account: row.try_get("account")?,
            cut_off: row.try_get("ledger_cut_off")?,
            watermark: transaction("watermark")?,
            place: match walked_to {
                Some(place) => {
                    Place::named(&place).ok_or_else(|| unreadable("a place that is none"))?
                }
                None => Place::before(transaction("walk_from")?),
            },
            incarnation: row.try_get("walked_incarnation")?,
        })
    }

    async fn add_movements(
        &self,
        Lease(lease): Lease,
        ground: &Ground,
        place: &str,
        movements: &[Movement],
        posted_in: &HashMap<&str, String>,
    ) -> Result<Option<u64>, sqlx::Error> {
        let transactions = movements
            .iter()
            .map(|movement| {
                posted_in
                    .get(movement.entry_key.as_str())
                    .map(String::as_str)
            })
            .collect::<Option<Vec<&str>>>()
            .ok_or_else(|| unreadable("a movement of an entry that was not read"))?;
        let days = movements
            .iter()
            .map(|movement| self.zone.day_of(movement.recorded_at))
            .collect::<Option<Vec<Date>>>()
            .ok_or_else(|| unreadable("a time without a day"))?;
        let mut transaction = self.pool.begin().await?;
        let moved = sqlx::query(MOVE)
            .bind(lease)
            .bind(place)
            .execute(&mut *transaction)
            .await?;
        if moved.rows_affected() == 0 {
            return Ok(None);
        }
        let column = |of: fn(&Movement) -> &str| movements.iter().map(of).collect::<Vec<_>>();
        let requests: Vec<Option<&str>> = movements
            .iter()
            .map(|movement| movement.request.as_deref().ok())
            .collect();
        let details: Vec<Option<&str>> = movements
            .iter()
            .map(|movement| {
                movement
                    .request
                    .as_ref()
                    .err()
                    .map(|unnamed| unnamed.name())
            })
            .collect();
        let added = sqlx::query(ADD)
            .bind(&ground.account)
            .bind(column(|movement| &movement.currency))
            .bind(movements.iter().map(|m| m.line_id).collect::<Vec<_>>())
            .bind(column(|movement| &movement.entry_key))
            .bind(requests)
            .bind(movements.iter().map(|m| m.amount).collect::<Vec<_>>())
            .bind(movements.iter().map(|m| m.recorded_at).collect::<Vec<_>>())
            .bind(days)
            .bind(details)
            .bind(
                movements
                    .iter()
                    .map(|movement| movement.pair_key.as_deref())
                    .collect::<Vec<_>>(),
            )
            .bind(transactions)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Some(added.rows_affected()))
    }
}
