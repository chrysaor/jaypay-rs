use sqlx::{PgConnection, Row, postgres::PgRow};
use time::{Date, OffsetDateTime};
use tracing::info;

use super::{CashPass, Lease};
use crate::domain::{
    CURRENCY,
    cash_day::{Aggregate, Agreement, Boundary, DayResult, Matched, Sides, a_review_adds},
    cash_match::expected::keys_of_confirmed_payouts_begin_with,
    checkpoint::PostingXid,
};

pub(crate) const STARTS_AS_ACCEPTED: &str = "coalesce((SELECT basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
         - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4] = genesis.ledger_balance \
       AND basis.cut_off = genesis.ledger_cut_off AND basis.watermark = genesis.ledger_watermark \
     FROM cash_genesis genesis JOIN LATERAL ( \
       SELECT total, tail, cut_off, watermark FROM bank_balance_accepted_basis \
       WHERE day = genesis.statement_day ORDER BY number DESC LIMIT 1) basis ON true), false)";

pub(crate) const REVIEWED: &str = "'ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN'";

pub(crate) const MATCHED_BEFORE: &str = "SELECT bank.amount, allocation.statement_day AS day, 'ALLOCATION' AS closed_by \
       FROM cash_allocation_bank bank JOIN cash_allocation allocation USING (account, currency, request_id) \
       WHERE bank.account = item.account AND bank.currency = item.currency \
         AND bank.transaction_number = item.transaction_number \
     UNION ALL \
     SELECT first_amount, first_day, 'PAIR' FROM cash_internal_pair pair \
       WHERE pair.account = item.account AND pair.currency = item.currency \
         AND pair.first_transaction_number = item.transaction_number \
     UNION ALL \
     SELECT second_amount, second_day, 'PAIR' FROM cash_internal_pair pair \
       WHERE pair.account = item.account AND pair.currency = item.currency \
         AND pair.second_transaction_number = item.transaction_number";

fn days_as_they_are() -> String {
    format!(
        "WITH pass AS ( \
           SELECT $6::text::xid8 AS walked_through, walked_incarnation FROM cash_pass), \
         start AS ( \
           SELECT statement_day, bank_close, ledger_balance, {STARTS_AS_ACCEPTED} AS is_the_ledger \
           FROM cash_genesis WHERE account = $1 AND currency = $2), \
         pin AS ( \
           SELECT DISTINCT ON (pin.statement_day) pin.statement_day, pin.revision, pin.kept_revision, \
             pin.closing_balance, \
             EXISTS (SELECT 1 FROM cash_statement_taken taken \
               WHERE taken.account = pin.account AND taken.currency = pin.currency \
                 AND taken.statement_day = pin.statement_day AND taken.revision = pin.revision) AS taken \
           FROM cash_statement_pin pin \
           WHERE pin.account = $1 AND pin.currency = $2 \
             AND pin.statement_day > (SELECT statement_day FROM start) \
           ORDER BY pin.statement_day, pin.revision DESC), \
         joined AS ( \
           SELECT pin.*, bool_and(pin.taken AND pin.statement_day - start.statement_day = pin.nth) \
             OVER (ORDER BY pin.statement_day) AS whole \
           FROM (SELECT pin.*, row_number() OVER (ORDER BY statement_day) AS nth FROM pin) pin \
           CROSS JOIN start), \
         day AS ( \
           SELECT joined.statement_day AS day, joined.revision, joined.kept_revision, \
             joined.closing_balance AS bank_close, basis.basis_id, basis.number = 1 AS first_basis, \
             basis.cut_off, basis.watermark, \
             basis.total[1] + basis.total[2] + basis.total[3] + basis.total[4] \
               - basis.tail[1] - basis.tail[2] - basis.tail[3] - basis.tail[4] AS ledger_balance \
           FROM joined CROSS JOIN start CROSS JOIN pass \
           JOIN LATERAL (SELECT basis_id, number, cut_off, watermark, total, tail \
             FROM bank_balance_accepted_basis WHERE day = joined.statement_day \
             ORDER BY number DESC LIMIT 1) basis ON true \
           WHERE joined.whole AND start.is_the_ledger AND joined.statement_day >= $3 \
             AND ($4::date IS NULL OR joined.statement_day < $4) \
             AND pass.walked_through >= basis.watermark), \
         edge AS MATERIALIZED ( \
           SELECT array_agg(day ORDER BY day) AS days, array_agg(cut_off ORDER BY cut_off) AS cut_offs, \
             array_agg(watermark ORDER BY watermark) AS watermarks \
           FROM day), \
         open_entries AS MATERIALIZED ( \
           SELECT min(item.occurred_at) AS occurred_at, min(item.ledger_xid) AS ledger_xid, \
             sum(item.amount) AS amount, count(*) AS items, \
             count(*) FILTER (WHERE starts_with(item.entry_key, $5)) AS payouts \
           FROM cash_item item CROSS JOIN edge \
           WHERE item.account = $1 AND item.side = 'LEDGER' AND item.closed_at IS NULL \
           GROUP BY width_bucket(item.occurred_at, edge.cut_offs), \
             width_bucket(item.ledger_xid, edge.watermarks)), \
         open_ledger AS MATERIALIZED ( \
           SELECT day.day, sum(entries.amount)::bigint AS amount, sum(entries.items)::bigint AS items, \
             sum(entries.payouts)::bigint AS payouts \
           FROM day JOIN open_entries entries ON entries.occurred_at < day.cut_off \
             AND entries.ledger_xid < day.watermark \
           GROUP BY day.day), \
         open_lines AS MATERIALIZED ( \
           SELECT item.statement_day, sum(item.amount) AS amount, count(*) AS items \
           FROM cash_item item \
           WHERE item.account = $1 AND item.side = 'BANK' AND item.closed_at IS NULL \
             AND coalesce(item.detail, '') NOT IN ({REVIEWED}) \
           GROUP BY item.statement_day), \
         open_bank AS MATERIALIZED ( \
           SELECT day.day, sum(lines.amount)::bigint AS amount, sum(lines.items)::bigint AS items \
           FROM day JOIN open_lines lines ON lines.statement_day <= day.day \
           GROUP BY day.day), \
         near AS (SELECT min(day) AS day FROM day), \
         side AS MATERIALIZED ( \
           SELECT 'a:' || allocation.request_id AS closed_by, 'LEDGER' AS side, movement.amount, \
             item.occurred_at, item.ledger_xid, NULL::date AS bank_day \
           FROM cash_allocation allocation CROSS JOIN near \
           JOIN expected_cash_movement movement USING (account, currency, request_id) \
           LEFT JOIN cash_item item ON item.line_id = movement.line_id \
           WHERE allocation.account = $1 AND allocation.currency = $2 \
             AND (allocation.statement_day >= near.day OR allocation.ledger_day >= near.day) \
           UNION ALL \
           SELECT 'a:' || allocation.request_id, 'BANK', bank.amount, NULL, NULL, allocation.statement_day \
           FROM cash_allocation allocation CROSS JOIN near \
           JOIN cash_allocation_bank bank USING (account, currency, request_id) \
           WHERE allocation.account = $1 AND allocation.currency = $2 \
             AND (allocation.statement_day >= near.day OR allocation.ledger_day >= near.day) \
           UNION ALL \
           SELECT 'p:' || pair.pair_id, pair.side, leg.amount, item.occurred_at, item.ledger_xid, \
             CASE WHEN pair.side = 'BANK' THEN leg.day END \
           FROM cash_internal_pair pair CROSS JOIN near \
           CROSS JOIN LATERAL (VALUES (pair.first_item, pair.first_amount, pair.first_day), \
             (pair.second_item, pair.second_amount, pair.second_day)) AS leg (item_id, amount, day) \
           JOIN cash_item item ON item.item_id = leg.item_id \
           WHERE pair.account = $1 AND pair.currency = $2 \
             AND (pair.first_day >= near.day OR pair.second_day >= near.day)), \
         leg AS MATERIALIZED ( \
           SELECT side.*, CASE \
             WHEN side.side = 'BANK' THEN 'b' || width_bucket(side.bank_day, edge.days) \
             WHEN side.ledger_xid IS NULL THEN 'n' \
             ELSE 'l' || width_bucket(side.occurred_at, edge.cut_offs) || '.' \
               || width_bucket(side.ledger_xid, edge.watermarks) END AS among \
           FROM side CROSS JOIN edge), \
         kind AS MATERIALIZED ( \
           SELECT among, min(side) AS side, min(bank_day) AS bank_day, min(occurred_at) AS occurred_at, \
             min(ledger_xid) AS ledger_xid \
           FROM leg GROUP BY among), \
         counted AS MATERIALIZED ( \
           SELECT kind.among, string_agg(CASE WHEN CASE WHEN kind.side = 'BANK' THEN kind.bank_day <= day.day \
               ELSE coalesce(kind.occurred_at < day.cut_off AND kind.ledger_xid < day.watermark, false) END \
             THEN '1' ELSE '0' END, '' ORDER BY day.day) AS on_the_days \
           FROM kind CROSS JOIN day GROUP BY kind.among), \
         across AS MATERIALIZED ( \
           SELECT leg.closed_by FROM leg JOIN counted USING (among) \
           GROUP BY leg.closed_by HAVING min(counted.on_the_days) <> max(counted.on_the_days)), \
         straddling AS ( \
           SELECT day.day, \
             coalesce(sum(leg.amount) FILTER (WHERE leg.side = 'LEDGER' AND inside.the_day), 0) \
               AS ledger_only, \
             coalesce(sum(leg.amount) FILTER (WHERE leg.side = 'BANK' AND inside.the_day), 0) \
               AS bank_only \
           FROM across JOIN leg USING (closed_by) CROSS JOIN day \
           CROSS JOIN LATERAL (SELECT CASE WHEN leg.side = 'BANK' THEN leg.bank_day <= day.day \
             ELSE coalesce(leg.occurred_at < day.cut_off AND leg.ledger_xid < day.watermark, false) END) \
             AS inside (the_day) \
           GROUP BY day.day, leg.closed_by \
           HAVING bool_or(inside.the_day) AND NOT bool_and(inside.the_day)), \
         timing AS ( \
           SELECT day, sum(ledger_only)::bigint AS ledger_only, sum(bank_only)::bigint AS bank_only, \
             count(*) AS items \
           FROM straddling GROUP BY day) \
         SELECT day.day, day.revision, day.kept_revision, day.bank_close, day.basis_id, day.first_basis, \
           day.cut_off, day.ledger_balance, start.bank_close AS bank_at_start, \
           start.ledger_balance AS ledger_at_start, pass.walked_incarnation, \
           coalesce(open_ledger.amount, 0) AS open_ledger, coalesce(open_ledger.items, 0) AS open_ledger_items, \
           coalesce(open_ledger.payouts, 0) AS payouts, \
           coalesce(open_bank.amount, 0) AS open_bank, coalesce(open_bank.items, 0) AS open_bank_items, \
           coalesce(timing.ledger_only, 0) AS timing_ledger, coalesce(timing.bank_only, 0) AS timing_bank, \
           coalesce(timing.items, 0) AS timing_items, \
           comparison.outcome AS aggregate_outcome, comparison.unexplained AS aggregate_unexplained, \
           comparison.statement_revision AS aggregate_statement_revision, \
           comparison.cut_off AS aggregate_cut_off, \
           latest.number, latest.statement_revision AS judged_revision, latest.basis_id AS judged_basis, \
           latest.ledger_incarnation AS judged_incarnation, latest.outcome AS judged_outcome, \
           latest.ledger_balance AS judged_ledger_balance, latest.bank_close AS judged_bank_close, \
           latest.ledger_only AS judged_ledger_only, latest.bank_only AS judged_bank_only, \
           latest.timing_items AS judged_timing_items, latest.exceptions AS judged_exceptions, \
           latest.reviews AS judged_reviews, latest.payouts AS judged_payouts, \
           latest.aggregate_outcome AS judged_aggregate_outcome, \
           latest.aggregate_unexplained AS judged_aggregate_unexplained, \
           latest.aggregate_statement_revision AS judged_aggregate_statement_revision, \
           latest.agreement AS judged_agreement \
         FROM day CROSS JOIN start CROSS JOIN pass \
         LEFT JOIN open_ledger USING (day) LEFT JOIN open_bank USING (day) LEFT JOIN timing USING (day) \
         LEFT JOIN bank_balance_comparison comparison ON comparison.day = day.day \
         LEFT JOIN LATERAL (SELECT * FROM cash_bridge_result result \
           WHERE result.account = $1 AND result.currency = $2 AND result.statement_day = day.day \
           ORDER BY result.number DESC LIMIT 1) latest ON true \
         ORDER BY day.day"
    )
}

fn open_reviews() -> String {
    format!(
        "SELECT item.detail, item.amount, item.statement_day, matched.amount AS matched_amount, \
           matched.day AS matched_day \
         FROM cash_item item LEFT JOIN LATERAL ({MATCHED_BEFORE}) matched ON true \
         WHERE item.account = $1 AND item.currency = $2 AND item.side = 'BANK' \
           AND item.closed_at IS NULL AND item.detail IN ({REVIEWED})"
    )
}

const JUDGE: &str = "INSERT INTO cash_bridge_result (account, currency, statement_day, number, \
       statement_revision, basis_id, ledger_incarnation, walked_through, outcome, ledger_balance, bank_close, \
       ledger_at_start, bank_at_start, ledger_only, bank_only, gap, timing_items, exceptions, reviews, \
       payouts, aggregate_outcome, aggregate_unexplained, aggregate_statement_revision, agreement) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::xid8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, \
       $21, $22, $23, $24)";

pub(crate) struct Review {
    pub(crate) listed_now: Option<Matched>,
    pub(crate) matched: Option<Matched>,
}

impl Review {
    pub(crate) fn of(
        detail: &str,
        amount: i64,
        day: Date,
        matched_amount: Option<i64>,
        matched_day: Option<Date>,
    ) -> Self {
        Self {
            listed_now: (detail == "ALLOCATED_LINE_CHANGED").then_some(Matched { amount, day }),
            matched: matched_amount
                .zip(matched_day)
                .map(|(amount, day)| Matched { amount, day }),
        }
    }

    pub(crate) fn counts_on(&self, on: Date) -> bool {
        [self.listed_now, self.matched]
            .into_iter()
            .flatten()
            .any(|line| line.day <= on)
    }

    pub(crate) fn adds_on(&self, on: Date) -> i128 {
        match self.matched {
            Some(matched) => a_review_adds(self.listed_now, matched, on),
            None => self
                .listed_now
                .filter(|line| line.day <= on)
                .map_or(0, |line| i128::from(line.amount)),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Judged {
    statement_revision: i32,
    basis_id: i64,
    incarnation: Option<uuid::Uuid>,
    outcome: String,
    ledger_balance: i64,
    bank_close: i64,
    ledger_only: i64,
    bank_only: i64,
    timing_items: i32,
    exceptions: i32,
    reviews: i32,
    payouts: i32,
    aggregate_outcome: Option<String>,
    aggregate_unexplained: Option<i64>,
    aggregate_statement_revision: Option<i32>,
    agreement: String,
}

fn unreadable(what: &str) -> sqlx::Error {
    sqlx::Error::Decode(what.into())
}

fn counted(count: i64) -> Result<i32, sqlx::Error> {
    i32::try_from(count).map_err(|_| unreadable("more items of a day than a result counts"))
}

fn judged_before(row: &PgRow) -> Result<Option<Judged>, sqlx::Error> {
    let Some(statement_revision) = row.try_get::<Option<i32>, _>("judged_revision")? else {
        return Ok(None);
    };
    Ok(Some(Judged {
        statement_revision,
        basis_id: row.try_get("judged_basis")?,
        incarnation: row.try_get("judged_incarnation")?,
        outcome: row.try_get("judged_outcome")?,
        ledger_balance: row.try_get("judged_ledger_balance")?,
        bank_close: row.try_get("judged_bank_close")?,
        ledger_only: row.try_get("judged_ledger_only")?,
        bank_only: row.try_get("judged_bank_only")?,
        timing_items: row.try_get("judged_timing_items")?,
        exceptions: row.try_get("judged_exceptions")?,
        reviews: row.try_get("judged_reviews")?,
        payouts: row.try_get("judged_payouts")?,
        aggregate_outcome: row.try_get("judged_aggregate_outcome")?,
        aggregate_unexplained: row.try_get("judged_aggregate_unexplained")?,
        aggregate_statement_revision: row.try_get("judged_aggregate_statement_revision")?,
        agreement: row.try_get("judged_agreement")?,
    }))
}

struct Start {
    ledger: i64,
    bank: i64,
}

fn judged_now(row: &PgRow, reviews: &[Review]) -> Result<(Judged, Start, i64), sqlx::Error> {
    let day: Date = row.try_get("day")?;
    let too_wide = || unreadable("amounts of a day too wide to add");
    let added = |one: &str, other: &str| -> Result<i128, sqlx::Error> {
        Ok(i128::from(row.try_get::<i64, _>(one)?) + i128::from(row.try_get::<i64, _>(other)?))
    };
    let reviewed: Vec<&Review> = reviews
        .iter()
        .filter(|review| review.counts_on(day))
        .collect();
    let of_the_reviews: i128 = reviewed.iter().map(|review| review.adds_on(day)).sum();
    let sides = Sides {
        ledger_balance: row.try_get("ledger_balance")?,
        ledger_at_start: row.try_get("ledger_at_start")?,
        bank_close: row.try_get("bank_close")?,
        bank_at_start: row.try_get("bank_at_start")?,
        ledger_only: i64::try_from(added("open_ledger", "timing_ledger")?)
            .map_err(|_| too_wide())?,
        bank_only: i64::try_from(added("open_bank", "timing_bank")? + of_the_reviews)
            .map_err(|_| too_wide())?,
    };
    let gap = sides.gap().ok_or_else(too_wide)?;
    let reviews = i64::try_from(reviewed.len()).map_err(|_| too_wide())?;
    let exceptions = row.try_get::<i64, _>("open_ledger_items")?
        + row.try_get::<i64, _>("open_bank_items")?
        + reviews;
    let result = DayResult::of(gap, exceptions);
    let cut_off: OffsetDateTime = row.try_get("cut_off")?;
    let aggregate_outcome: Option<String> = row.try_get("aggregate_outcome")?;
    let aggregate_statement_revision: Option<i32> = row.try_get("aggregate_statement_revision")?;
    let aggregate_cut_off: Option<OffsetDateTime> = row.try_get("aggregate_cut_off")?;
    let aggregate =
        aggregate_outcome
            .as_deref()
            .zip(aggregate_cut_off)
            .map(|(outcome, cut_off)| Aggregate {
                outcome,
                boundary: Boundary {
                    statement_revision: aggregate_statement_revision,
                    cut_off,
                },
            });
    let agreement = Agreement::of(
        result,
        Boundary {
            statement_revision: row.try_get("kept_revision")?,
            cut_off,
        },
        row.try_get("first_basis")?,
        aggregate,
    );
    let judged = Judged {
        statement_revision: row.try_get("revision")?,
        basis_id: row.try_get("basis_id")?,
        incarnation: row.try_get("walked_incarnation")?,
        outcome: result.name().to_owned(),
        ledger_balance: sides.ledger_balance,
        bank_close: sides.bank_close,
        ledger_only: sides.ledger_only,
        bank_only: sides.bank_only,
        timing_items: counted(row.try_get("timing_items")?)?,
        exceptions: counted(exceptions)?,
        reviews: counted(reviews)?,
        payouts: counted(row.try_get("payouts")?)?,
        aggregate_outcome,
        aggregate_unexplained: row.try_get("aggregate_unexplained")?,
        aggregate_statement_revision,
        agreement: agreement.name().to_owned(),
    };
    let start = Start {
        ledger: sides.ledger_at_start,
        bank: sides.bank_at_start,
    };
    Ok((judged, start, gap))
}

pub(crate) async fn reviews(
    connection: &mut PgConnection,
    account: &str,
) -> Result<Vec<Review>, sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(open_reviews()))
        .bind(account)
        .bind(CURRENCY)
        .fetch_all(connection)
        .await?
        .iter()
        .map(|row| {
            Ok(Review::of(
                row.try_get("detail")?,
                row.try_get("amount")?,
                row.try_get("statement_day")?,
                row.try_get("matched_amount")?,
                row.try_get("matched_day")?,
            ))
        })
        .collect()
}

impl CashPass {
    pub(super) async fn days_judged(
        &self,
        lease: Lease,
        account: &str,
        from: Date,
        before: Option<Date>,
        walked_through: PostingXid,
    ) -> Result<Option<usize>, sqlx::Error> {
        let Some(mut held) = self.held(lease).await? else {
            return Ok(None);
        };
        let rows = sqlx::query(sqlx::AssertSqlSafe(days_as_they_are()))
            .bind(account)
            .bind(CURRENCY)
            .bind(from)
            .bind(before)
            .bind(keys_of_confirmed_payouts_begin_with())
            .bind(walked_through.text())
            .fetch_all(&mut *held)
            .await?;
        let reviews = reviews(&mut held, account).await?;
        let mut written = 0;
        for row in &rows {
            let (now, start, gap) = judged_now(row, &reviews)?;
            if judged_before(row)?.as_ref() == Some(&now) {
                continue;
            }
            let number = row.try_get::<Option<i32>, _>("number")?.unwrap_or(0) + 1;
            sqlx::query(JUDGE)
                .bind(account)
                .bind(CURRENCY)
                .bind(row.try_get::<Date, _>("day")?)
                .bind(number)
                .bind(now.statement_revision)
                .bind(now.basis_id)
                .bind(now.incarnation)
                .bind(walked_through.text())
                .bind(&now.outcome)
                .bind(now.ledger_balance)
                .bind(now.bank_close)
                .bind(start.ledger)
                .bind(start.bank)
                .bind(now.ledger_only)
                .bind(now.bank_only)
                .bind(gap)
                .bind(now.timing_items)
                .bind(now.exceptions)
                .bind(now.reviews)
                .bind(now.payouts)
                .bind(&now.aggregate_outcome)
                .bind(now.aggregate_unexplained)
                .bind(now.aggregate_statement_revision)
                .bind(&now.agreement)
                .execute(&mut *held)
                .await?;
            written += 1;
        }
        held.commit().await?;
        if written > 0 {
            info!(days = written, "Judged days of the bank against the ledger");
        }
        Ok(Some(written))
    }
}
