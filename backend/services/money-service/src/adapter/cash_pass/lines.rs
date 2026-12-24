use std::collections::{BTreeSet, HashMap, HashSet};

use sqlx::{FromRow, PgConnection};
use time::{Date, OffsetDateTime};
use tracing::info;

use super::{CashPass, Lease, Matching, ReadAgain, Start, issue_of, lock_day, newest_pin};
use crate::domain::{
    CURRENCY,
    cash_match::{
        inside::key_of_a_line,
        revised::{Booked, Change, Kept, listed, no_longer_listed},
    },
    statement::{
        Statement,
        intake::{Incomplete, Issue},
    },
};

const LINES_AT_ONCE: usize = 1000;

const NOT_TAKEN: &str = "SELECT pin.* FROM ( \
       SELECT DISTINCT ON (statement_day) statement_day, revision, document, digest, closing_balance AS closing \
       FROM cash_statement_pin WHERE account = $1 AND currency = $2 AND statement_day > $3 \
         AND statement_day <> ALL($4) \
       ORDER BY statement_day, revision DESC) pin \
     WHERE NOT EXISTS (SELECT 1 FROM cash_statement_taken taken \
       WHERE taken.account = $1 AND taken.currency = $2 AND taken.statement_day = pin.statement_day \
         AND taken.revision = pin.revision) \
     ORDER BY pin.statement_day LIMIT 1";

const TAKE: &str = "INSERT INTO cash_statement_taken (account, currency, statement_day, revision) \
     VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING";

const ITEMS: &str = "SELECT item_id, transaction_number, request_id, amount, occurred_at, statement_day, \
       closed_at IS NULL AS open \
     FROM cash_item WHERE account = $1 AND currency = $2 AND side = 'BANK' \
       AND (statement_day = $3 OR transaction_number = ANY($4)) ORDER BY item_id FOR UPDATE";

const ALLOCATED: &str = "SELECT line.transaction_number, line.request_id, line.amount, line.booked_second, \
       line.booked_nanosecond, allocation.statement_day \
     FROM cash_allocation allocation JOIN cash_allocation_bank line \
       USING (account, currency, request_id) \
     WHERE account = $1 AND currency = $2 AND allocation.statement_day = $3 \
     UNION \
     SELECT line.transaction_number, line.request_id, line.amount, line.booked_second, \
       line.booked_nanosecond, allocation.statement_day \
     FROM cash_allocation_bank line JOIN cash_allocation allocation USING (account, currency, request_id) \
     WHERE account = $1 AND currency = $2 AND line.transaction_number = ANY($4) \
     UNION \
     SELECT first_transaction_number, first_request_id, first_amount, first_booked_second, \
       first_booked_nanosecond, first_day \
     FROM cash_internal_pair WHERE account = $1 AND currency = $2 AND side = 'BANK' \
       AND (first_day = $3 OR first_transaction_number = ANY($4)) \
     UNION \
     SELECT second_transaction_number, second_request_id, second_amount, second_booked_second, \
       second_booked_nanosecond, second_day \
     FROM cash_internal_pair WHERE account = $1 AND currency = $2 AND side = 'BANK' \
       AND (second_day = $3 OR second_transaction_number = ANY($4))";

const PUT: &str = "INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
       statement_revision, request_id, amount, occurred_at, first_day, state, detail, pair_key) \
     SELECT $1, $2, 'BANK', line.transaction_number, $3, $4, line.request_id, line.amount, line.booked_at, $3, \
       CASE WHEN line.detail IS NULL THEN 'UNMATCHED' ELSE 'AMBIGUOUS' END, line.detail, line.pair_key \
     FROM unnest($5::bigint[], $6::text[], $7::bigint[], $8::timestamptz[], $9::text[], $10::text[]) \
       AS line (transaction_number, request_id, amount, booked_at, detail, pair_key) \
     ORDER BY line.transaction_number \
     ON CONFLICT (account, currency, transaction_number) DO UPDATE SET \
       statement_day = EXCLUDED.statement_day, statement_revision = EXCLUDED.statement_revision, \
       request_id = EXCLUDED.request_id, amount = EXCLUDED.amount, occurred_at = EXCLUDED.occurred_at, \
       first_day = EXCLUDED.first_day, state = EXCLUDED.state, detail = EXCLUDED.detail, \
       pair_key = EXCLUDED.pair_key, \
       judged_at = NULL, closed_at = NULL";

const CARRY: &str = "UPDATE cash_item SET statement_revision = $2 WHERE item_id = ANY($1)";

const WITHDRAW: &str = "UPDATE cash_item SET statement_revision = $2, state = 'UNMATCHED', \
       detail = 'LINE_WITHDRAWN', closed_at = now() WHERE item_id = ANY($1)";

pub(super) const JUDGE_AGAIN: &str = "UPDATE cash_item SET state = 'UNMATCHED', detail = NULL, judged_at = NULL \
     WHERE item_id IN (SELECT item_id FROM cash_item \
       WHERE account = $1 AND currency = $2 AND request_id = ANY($3) AND closed_at IS NULL \
         AND judged_at IS NOT NULL ORDER BY item_id FOR UPDATE)";

#[derive(FromRow)]
struct ItemRow {
    item_id: i64,
    transaction_number: i64,
    request_id: String,
    amount: i64,
    occurred_at: OffsetDateTime,
    statement_day: Date,
    open: bool,
}

#[derive(FromRow)]
struct AllocatedRow {
    transaction_number: i64,
    request_id: String,
    amount: i64,
    booked_second: i64,
    booked_nanosecond: i32,
    statement_day: Date,
}

impl AllocatedRow {
    fn booked(self) -> Result<Booked, sqlx::Error> {
        Ok(Booked {
            transaction_number: self.transaction_number,
            request_id: self.request_id,
            amount: self.amount,
            booked_at: OffsetDateTime::from_unix_timestamp(self.booked_second)
                .map_err(|error| sqlx::Error::Decode(error.into()))?
                + time::Duration::nanoseconds(i64::from(self.booked_nanosecond)),
        })
    }
}

#[derive(Default)]
struct Changes {
    put: Vec<(Booked, Option<&'static str>)>,
    carried: Vec<i64>,
    withdrawn: Vec<i64>,
    judged_again: HashSet<String>,
}

impl Changes {
    fn add(&mut self, change: Change, line: Option<Booked>, item: Option<&Kept>) {
        let changes_the_request = matches!(
            change,
            Change::Put | Change::ReviewChanged | Change::Withdraw | Change::ReviewWithdrawn(_)
        );
        if changes_the_request {
            self.judged_again.extend(
                [line.as_ref(), item.map(|item| &item.booked)]
                    .into_iter()
                    .flatten()
                    .map(|booked| booked.request_id.clone()),
            );
        }
        match (change, line, item) {
            (Change::Put, Some(line), _) => self.put.push((line, None)),
            (Change::ReviewChanged, Some(line), _) => {
                self.put.push((line, Some("ALLOCATED_LINE_CHANGED")))
            }
            (Change::ReviewWithdrawn(allocated), ..) => {
                self.put.push((allocated, Some("ALLOCATED_LINE_WITHDRAWN")))
            }
            (Change::Carry, _, Some(item)) => self.carried.push(item.item_id),
            (Change::Withdraw, _, Some(item)) => self.withdrawn.push(item.item_id),
            _ => {}
        }
    }
}

enum Taken {
    Lines(usize),
    Already,
    Overtaken,
    LeaseLost,
}

impl CashPass {
    pub(super) async fn lines_taken(
        &self,
        lease: Lease,
        start: &Start,
        not_in_force: &mut BTreeSet<Date>,
    ) -> Result<Matching, sqlx::Error> {
        let mut first_stop = None;
        loop {
            if !self.renewed(lease).await? {
                return Ok(Matching::LeaseLost);
            }
            let Some(row) = self
                .within(
                    sqlx::query(NOT_TAKEN)
                        .bind(&start.account)
                        .bind(CURRENCY)
                        .bind(start.issue.day)
                        .bind(not_in_force.iter().copied().collect::<Vec<_>>())
                        .fetch_optional(&self.pool),
                )
                .await?
            else {
                break;
            };
            let issue = issue_of(&row)?;
            let kept = match self.read_again(lease, start, &issue).await? {
                ReadAgain::Kept(kept) => kept,
                ReadAgain::Stopped(why) => {
                    not_in_force.insert(issue.day);
                    first_stop.get_or_insert((why, issue.day));
                    if why == Incomplete::BankingDidNotAnswer {
                        break;
                    }
                    continue;
                }
                ReadAgain::LeaseLost => return Ok(Matching::LeaseLost),
            };
            if !self.renewed(lease).await? {
                return Ok(Matching::LeaseLost);
            }
            match self
                .within(self.take(lease, start, &issue, kept.issued.statement))
                .await?
            {
                Taken::Lines(lines) => {
                    info!(day = %issue.day, lines, "Took the lines of a statement of the bank to be matched");
                }
                Taken::Already => {}
                Taken::Overtaken => return Ok(Matching::Overtaken),
                Taken::LeaseLost => return Ok(Matching::LeaseLost),
            }
        }
        Ok(first_stop.map_or(Matching::Done, |(why, day)| Matching::Stopped(why, day)))
    }

    async fn take(
        &self,
        lease: Lease,
        start: &Start,
        issue: &Issue,
        statement: Statement,
    ) -> Result<Taken, sqlx::Error> {
        let Some(mut transaction) = self.held(lease).await? else {
            return Ok(Taken::LeaseLost);
        };
        lock_day(&mut transaction, &start.account, issue.day).await?;
        if newest_pin(&mut transaction, &start.account, issue.day).await?
            != Some((issue.revision, issue.digest))
        {
            return Ok(Taken::Overtaken);
        }
        let taken = sqlx::query(TAKE)
            .bind(&start.account)
            .bind(CURRENCY)
            .bind(issue.day)
            .bind(issue.revision)
            .execute(&mut *transaction)
            .await?;
        if taken.rows_affected() == 0 {
            return Ok(Taken::Already);
        }
        let lines = statement.lines.len();
        let changes = changes(&mut transaction, &start.account, issue.day, statement).await?;
        write(&mut transaction, &start.account, issue, changes).await?;
        transaction.commit().await?;
        Ok(Taken::Lines(lines))
    }
}

async fn changes(
    connection: &mut PgConnection,
    account: &str,
    day: Date,
    statement: Statement,
) -> Result<Changes, sqlx::Error> {
    let numbers: Vec<i64> = statement
        .lines
        .iter()
        .map(|line| line.transaction_number)
        .collect();
    let items: HashMap<i64, Kept> = sqlx::query_as::<_, ItemRow>(ITEMS)
        .bind(account)
        .bind(CURRENCY)
        .bind(day)
        .bind(&numbers)
        .fetch_all(&mut *connection)
        .await?
        .into_iter()
        .map(|row| {
            let kept = Kept {
                item_id: row.item_id,
                booked: Booked {
                    transaction_number: row.transaction_number,
                    request_id: row.request_id,
                    amount: row.amount,
                    booked_at: row.occurred_at,
                },
                day: row.statement_day,
                open: row.open,
            };
            (row.transaction_number, kept)
        })
        .collect();
    let mut allocated = HashMap::new();
    let mut of_the_day = HashSet::new();
    for row in sqlx::query_as::<_, AllocatedRow>(ALLOCATED)
        .bind(account)
        .bind(CURRENCY)
        .bind(day)
        .bind(&numbers)
        .fetch_all(&mut *connection)
        .await?
    {
        if row.statement_day == day {
            of_the_day.insert(row.transaction_number);
        }
        allocated.insert(row.transaction_number, row.booked()?);
    }
    let mut changes = Changes::default();
    let mut in_the_statement = HashSet::with_capacity(numbers.len());
    for line in statement.lines {
        let number = line.transaction_number;
        in_the_statement.insert(number);
        let line = Booked {
            transaction_number: number,
            request_id: line.request_id,
            amount: line.amount,
            booked_at: line.booked_at,
        };
        let item = items.get(&number);
        let change = listed(day, &line, item, allocated.get(&number));
        changes.add(change, Some(line), item);
    }
    of_the_day.extend(
        items
            .iter()
            .filter(|(_, item)| item.day == day)
            .map(|(number, _)| number),
    );
    for number in of_the_day.difference(&in_the_statement) {
        let item = items.get(number);
        changes.add(
            no_longer_listed(day, item, allocated.get(number)),
            None,
            item,
        );
    }
    Ok(changes)
}

async fn write(
    connection: &mut PgConnection,
    account: &str,
    issue: &Issue,
    changes: Changes,
) -> Result<(), sqlx::Error> {
    for lines in changes.put.chunks(LINES_AT_ONCE) {
        sqlx::query(PUT)
            .bind(account)
            .bind(CURRENCY)
            .bind(issue.day)
            .bind(issue.revision)
            .bind(
                lines
                    .iter()
                    .map(|(line, _)| line.transaction_number)
                    .collect::<Vec<_>>(),
            )
            .bind(
                lines
                    .iter()
                    .map(|(line, _)| line.request_id.as_str())
                    .collect::<Vec<_>>(),
            )
            .bind(
                lines
                    .iter()
                    .map(|(line, _)| line.amount)
                    .collect::<Vec<_>>(),
            )
            .bind(
                lines
                    .iter()
                    .map(|(line, _)| line.booked_at)
                    .collect::<Vec<_>>(),
            )
            .bind(lines.iter().map(|(_, detail)| *detail).collect::<Vec<_>>())
            .bind(
                lines
                    .iter()
                    .map(|(line, _)| key_of_a_line(&line.request_id))
                    .collect::<Vec<_>>(),
            )
            .execute(&mut *connection)
            .await?;
    }
    for (statement, items) in [(CARRY, &changes.carried), (WITHDRAW, &changes.withdrawn)] {
        if !items.is_empty() {
            sqlx::query(statement)
                .bind(items)
                .bind(issue.revision)
                .execute(&mut *connection)
                .await?;
        }
    }
    if !changes.judged_again.is_empty() {
        let requests: Vec<&str> = changes.judged_again.iter().map(String::as_str).collect();
        sqlx::query(JUDGE_AGAIN)
            .bind(account)
            .bind(CURRENCY)
            .bind(requests)
            .execute(connection)
            .await?;
    }
    Ok(())
}
