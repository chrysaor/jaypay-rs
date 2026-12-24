use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};

use super::cash_pass::days::{MATCHED_BEFORE, REVIEWED, Review, STARTS_AS_ACCEPTED, reviews};
use crate::domain::{
    CURRENCY,
    cash_day::{Known, OfADay, Waits, last_day_a_statement_can_be_missing_of, waits},
    cash_match::expected::keys_of_confirmed_payouts_begin_with,
    statement::intake::Watch,
};

pub const MOST_DAYS_AT_ONCE: i64 = 100;

const AS_OF_ONE_MOMENT: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";

fn known() -> String {
    format!(
        "SELECT pass.looked_at, pass.incomplete_reason, pass.incomplete_day, pass.incomplete_since, \
           pass.walked_incarnation::text AS walked_incarnation, \
           genesis.account, genesis.statement_day, genesis.bank_close, genesis.ledger_balance, \
           (SELECT closing_balance FROM cash_statement_pin pin WHERE pin.account = genesis.account \
              AND pin.currency = genesis.currency AND pin.statement_day = genesis.statement_day \
            ORDER BY revision DESC LIMIT 1) AS bank_close_listed_now, \
           (SELECT max(statement_day) FROM cash_statement_pin pin WHERE pin.account = genesis.account \
              AND pin.currency = genesis.currency) AS settled, \
           {STARTS_AS_ACCEPTED} AS is_the_ledger \
         FROM cash_pass pass LEFT JOIN cash_genesis genesis ON genesis.currency = $1"
    )
}

const FIRST_DAY_NOT_TAKEN: &str = "SELECT day.day::date AS day, newest.revision IS NOT NULL AS pinned \
     FROM generate_series($3::date + 1, $4::date, interval '1 day') AS day (day) \
     LEFT JOIN LATERAL (SELECT revision FROM cash_statement_pin pin \
       WHERE pin.account = $1 AND pin.currency = $2 AND pin.statement_day = day.day::date \
       ORDER BY revision DESC LIMIT 1) newest ON true \
     WHERE NOT EXISTS (SELECT 1 FROM cash_statement_taken taken \
       WHERE taken.account = $1 AND taken.currency = $2 AND taken.statement_day = day.day::date \
         AND taken.revision = newest.revision) \
     ORDER BY day.day LIMIT 1";

const RESULT: &str = "result.number, result.statement_revision, result.basis_id, \
     result.ledger_incarnation::text AS ledger_incarnation, \
     result.walked_through::text AS walked_through, result.outcome, \
     result.ledger_balance, result.bank_close, result.ledger_at_start, result.bank_at_start, \
     result.ledger_only, result.bank_only, result.gap, result.timing_items, result.exceptions, \
     result.reviews, result.payouts, result.aggregate_outcome, result.aggregate_unexplained, \
     result.aggregate_statement_revision, result.agreement, result.judged_at, \
     basis.cut_off AS judged_cut_off, basis.watermark::text AS judged_watermark, \
     pin.document AS judged_document, encode(pin.digest, 'hex') AS judged_digest, \
     pin.kept_revision AS judged_kept_revision \
     FROM cash_bridge_result result \
     JOIN bank_balance_accepted_basis basis USING (basis_id) \
     JOIN cash_statement_pin pin ON pin.account = result.account AND pin.currency = result.currency \
       AND pin.statement_day = result.statement_day AND pin.revision = result.statement_revision";

fn days_shown() -> String {
    format!(
        "SELECT day.day::date AS day, pin.revision AS pinned_revision, pin.kept_revision, pin.document, \
           encode(pin.digest, 'hex') AS digest, pin.listed_at, pin.pinned_at, pin.closing_balance, \
           (SELECT count(*) FROM cash_statement_pin every WHERE every.account = $1 \
              AND every.currency = $2 AND every.statement_day = day.day::date) AS pins, \
           EXISTS (SELECT 1 FROM cash_statement_taken taken WHERE taken.account = $1 \
              AND taken.currency = $2 AND taken.statement_day = day.day::date \
              AND taken.revision = pin.revision) AS lines_taken, \
           accepted.basis_id AS accepted_basis, \
           (SELECT count(*) FROM cash_bridge_result every WHERE every.account = $1 \
              AND every.currency = $2 AND every.statement_day = day.day::date) AS results, \
           first.outcome AS first_outcome, first.gap AS first_gap, first.exceptions AS first_exceptions, \
           first.judged_at AS first_judged_at, first.statement_revision AS first_revision, latest.* \
         FROM generate_series($3::date, $4::date, interval '1 day') AS day (day) \
         LEFT JOIN LATERAL (SELECT * FROM cash_statement_pin pin WHERE pin.account = $1 \
           AND pin.currency = $2 AND pin.statement_day = day.day::date \
           ORDER BY revision DESC LIMIT 1) pin ON true \
         LEFT JOIN LATERAL (SELECT basis_id FROM bank_balance_accepted_basis \
           WHERE day = day.day::date ORDER BY number DESC LIMIT 1) accepted ON true \
         LEFT JOIN LATERAL (SELECT {RESULT} \
           WHERE result.account = $1 AND result.currency = $2 AND result.statement_day = day.day::date \
           ORDER BY result.number DESC LIMIT 1) latest ON true \
         LEFT JOIN cash_bridge_result first ON first.account = $1 AND first.currency = $2 \
           AND first.statement_day = day.day::date AND first.number = 1 \
         ORDER BY day.day"
    )
}

fn history_of_a_day() -> String {
    format!(
        "SELECT {RESULT} WHERE result.account = $1 AND result.currency = $2 \
           AND result.statement_day = $3 ORDER BY result.number"
    )
}

const ACCEPTED_ON: &str = "SELECT basis_id, cut_off, watermark::text AS watermark \
     FROM bank_balance_accepted_basis WHERE day = $1 ORDER BY number DESC LIMIT 1";

fn open_items() -> String {
    format!(
        "SELECT item.item_id, item.side, item.currency, item.amount, item.state, item.detail, \
           item.request_id, item.entry_key, item.transaction_number, item.statement_day, \
           item.statement_revision, item.first_day, item.occurred_at, item.ledger_xid::text AS ledger_xid, \
           coalesce(starts_with(item.entry_key, $2), false) AS payout, \
           matched.amount AS matched_amount, matched.day AS matched_day, matched.closed_by \
         FROM cash_item item \
         LEFT JOIN LATERAL ({MATCHED_BEFORE}) matched \
           ON item.side = 'BANK' AND item.detail IN ({REVIEWED}) \
         WHERE item.account = $1 AND item.closed_at IS NULL AND item.item_id > $3 \
           AND ($4::date IS NULL OR CASE \
             WHEN item.side = 'BANK' THEN item.statement_day <= $4 OR matched.day <= $4 \
             WHEN $5::timestamptz IS NULL THEN item.first_day <= $4 \
             ELSE item.occurred_at < $5 AND item.ledger_xid < $6::text::xid8 END) \
         ORDER BY item.item_id LIMIT $7"
    )
}

fn at(moment: Option<OffsetDateTime>) -> Value {
    json!(moment.and_then(|moment| moment.format(&Rfc3339).ok()))
}

fn amount(row: &PgRow, column: &str) -> Result<Value, sqlx::Error> {
    Ok(json!(
        row.try_get::<Option<i64>, _>(column)?
            .map(|amount| amount.to_string())
    ))
}

fn day(row: &PgRow, column: &str) -> Result<Value, sqlx::Error> {
    Ok(json!(
        row.try_get::<Option<Date>, _>(column)?
            .map(|day| day.to_string())
    ))
}

fn judged(row: &PgRow) -> Result<Value, sqlx::Error> {
    Ok(json!({
        "number": row.try_get::<i32, _>("number")?,
        "result": row.try_get::<String, _>("outcome")?,
        "judgedAt": at(row.try_get("judged_at")?),
        "statement": {
            "revision": row.try_get::<i32, _>("statement_revision")?,
            "keptRevision": row.try_get::<Option<i32>, _>("judged_kept_revision")?,
            "document": row.try_get::<String, _>("judged_document")?,
            "digest": row.try_get::<String, _>("judged_digest")?,
        },
        "ledger": {
            "basisId": row.try_get::<i64, _>("basis_id")?.to_string(),
            "cutOff": at(row.try_get("judged_cut_off")?),
            "watermark": row.try_get::<String, _>("judged_watermark")?,
            "incarnation": row.try_get::<Option<String>, _>("ledger_incarnation")?,
            "walkedThrough": row.try_get::<String, _>("walked_through")?,
        },
        "ledgerBalance": amount(row, "ledger_balance")?,
        "bankClose": amount(row, "bank_close")?,
        "ledgerAtStart": amount(row, "ledger_at_start")?,
        "bankAtStart": amount(row, "bank_at_start")?,
        "ledgerOnly": amount(row, "ledger_only")?,
        "bankOnly": amount(row, "bank_only")?,
        "gap": amount(row, "gap")?,
        "timingItems": row.try_get::<i32, _>("timing_items")?,
        "exceptions": row.try_get::<i32, _>("exceptions")?,
        "reviews": row.try_get::<i32, _>("reviews")?,
        "payouts": row.try_get::<i32, _>("payouts")?,
        "aggregate": row.try_get::<Option<String>, _>("aggregate_outcome")?.map(|outcome| {
            Ok::<_, sqlx::Error>(json!({
                "outcome": outcome,
                "unexplained": amount(row, "aggregate_unexplained")?,
                "statementRevision": row.try_get::<Option<i32>, _>("aggregate_statement_revision")?,
            }))
        }).transpose()?,
        "agreement": row.try_get::<String, _>("agreement")?,
    }))
}

struct Start {
    account: String,
    day: Date,
}

pub struct CashDays {
    pool: PgPool,
    watch: Watch,
}

impl CashDays {
    pub fn new(pool: PgPool, watch: Watch) -> Self {
        Self { pool, watch }
    }

    pub async fn days(&self, from: Date, to: Date, history: bool) -> Result<Value, sqlx::Error> {
        let mut read = self.pool.begin_with(AS_OF_ONE_MOMENT).await?;
        let pass = sqlx::query(sqlx::AssertSqlSafe(known()))
            .bind(CURRENCY)
            .fetch_one(&mut *read)
            .await?;
        let start = match pass.try_get::<Option<String>, _>("account")? {
            Some(account) => Some(Start {
                account,
                day: pass.try_get("statement_day")?,
            }),
            None => None,
        };
        let reason: Option<String> = pass.try_get("incomplete_reason")?;
        let stopped_from: Option<Date> = pass.try_get("incomplete_day")?;
        let is_the_ledger: bool = pass.try_get("is_the_ledger")?;
        let stopped_from =
            stopped_from.filter(|_| reason.as_deref() != Some("START_NOT_THE_LEDGER"));
        let mut known = Known {
            start: start.as_ref().map(|start| start.day),
            start_is_the_ledger: is_the_ledger,
            ledger_went_back: reason.as_deref() == Some("LEDGER_WENT_BACK"),
            stopped_from,
            first_day_not_taken: None,
        };
        let incarnation: Option<String> = pass.try_get("walked_incarnation")?;
        let mut days = Vec::new();
        let mut read_from = None;
        if let Some(start) = &start {
            let settled: Option<Date> = pass.try_get("settled")?;
            let kept_from =
                self.watch
                    .kept_from(start.day, settled.unwrap_or(start.day), stopped_from);
            read_from = Some(kept_from);
            known.first_day_not_taken = sqlx::query(FIRST_DAY_NOT_TAKEN)
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(start.day)
                .bind(last_day_a_statement_can_be_missing_of(
                    to,
                    settled.unwrap_or(start.day),
                ))
                .fetch_optional(&mut *read)
                .await?
                .map(|row| Ok::<_, sqlx::Error>((row.try_get("day")?, row.try_get("pinned")?)))
                .transpose()?;
            let rows = sqlx::query(sqlx::AssertSqlSafe(days_shown()))
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(from)
                .bind(to)
                .fetch_all(&mut *read)
                .await?;
            for row in &rows {
                let mut shown =
                    self.day_shown(row, &known, kept_from, reason.as_deref(), &incarnation)?;
                if history {
                    shown["history"] = self.history(&mut read, start, row.try_get("day")?).await?;
                }
                days.push(shown);
            }
        } else {
            let mut day = Some(from);
            while let Some(on) = day.filter(|on| *on <= to) {
                days.push(json!({
                    "day": on.to_string(),
                    "result": null,
                    "waitsFor": { "reason": reason.as_deref().unwrap_or(Waits::NoStart.name()), "day": null },
                    "statement": null,
                }));
                day = on.next_day();
            }
        }
        read.commit().await?;
        Ok(json!({
            "start": start.as_ref().map(|start| Ok::<_, sqlx::Error>(json!({
                "account": start.account,
                "currency": CURRENCY,
                "day": start.day.to_string(),
                "bankAtStart": amount(&pass, "bank_close")?,
                "bankCloseListedNow": match pass.try_get::<Option<i64>, _>("bank_close_listed_now")? {
                    Some(_) => amount(&pass, "bank_close_listed_now")?,
                    None => amount(&pass, "bank_close")?,
                },
                "ledgerAtStart": amount(&pass, "ledger_balance")?,
                "isTheLedger": is_the_ledger,
            }))).transpose()?,
            "pass": {
                "lookedAt": at(pass.try_get("looked_at")?),
                "incompleteReason": reason,
                "incompleteDay": day(&pass, "incomplete_day")?,
                "incompleteSince": at(pass.try_get("incomplete_since")?),
                "statementsReadFrom": read_from.map(|day| day.to_string()),
            },
            "days": days,
        }))
    }

    fn day_shown(
        &self,
        row: &PgRow,
        known: &Known,
        read_from: Date,
        stopped_for: Option<&str>,
        walked_in: &Option<String>,
    ) -> Result<Value, sqlx::Error> {
        let on: Date = row.try_get("day")?;
        let pinned: Option<i32> = row.try_get("pinned_revision")?;
        let accepted: Option<i64> = row.try_get("accepted_basis")?;
        let judged_on: Option<(i32, i64)> = row
            .try_get::<Option<i32>, _>("statement_revision")?
            .zip(row.try_get::<Option<i64>, _>("basis_id")?);
        let waits = waits(
            known,
            &OfADay {
                day: on,
                accepted: accepted.is_some(),
                judged_as_it_is: judged_on.is_some()
                    && judged_on == pinned.zip(accepted)
                    && row.try_get::<Option<String>, _>("ledger_incarnation")? == *walked_in,
            },
        );
        let statement = match pinned {
            None => Value::Null,
            Some(revision) => json!({
                "revision": revision,
                "keptRevision": row.try_get::<Option<i32>, _>("kept_revision")?,
                "pins": row.try_get::<i64, _>("pins")?,
                "document": row.try_get::<String, _>("document")?,
                "digest": row.try_get::<String, _>("digest")?,
                "listedAtWhenPinned": at(row.try_get("listed_at")?),
                "pinnedAt": at(row.try_get("pinned_at")?),
                "closingBalance": amount(row, "closing_balance")?,
                "linesTaken": row.try_get::<bool, _>("lines_taken")?,
                "stillRead": on >= read_from,
            }),
        };
        let mut shown = json!({
            "day": on.to_string(),
            "result": null,
            "waitsFor": null,
            "statement": statement,
            "results": row.try_get::<i64, _>("results")?,
        });
        match waits {
            Some((why, since)) => {
                let reason = match why {
                    Waits::PassStopped => stopped_for.unwrap_or(why.name()),
                    other => other.name(),
                };
                shown["waitsFor"] = json!({
                    "reason": reason,
                    "day": since.map(|day| day.to_string()),
                });
            }
            None => {
                let judged = judged(row)?;
                shown["result"] = judged["result"].clone();
                shown["judged"] = judged;
                shown["corrected"] = json!(
                    row.try_get::<Option<i32>, _>("first_revision")?
                        != row.try_get::<Option<i32>, _>("statement_revision")?
                );
                shown["first"] = json!({
                    "result": row.try_get::<Option<String>, _>("first_outcome")?,
                    "gap": amount(row, "first_gap")?,
                    "exceptions": row.try_get::<Option<i32>, _>("first_exceptions")?,
                    "judgedAt": at(row.try_get("first_judged_at")?),
                });
            }
        }
        Ok(shown)
    }

    async fn history(
        &self,
        read: &mut PgConnection,
        start: &Start,
        on: Date,
    ) -> Result<Value, sqlx::Error> {
        sqlx::query(sqlx::AssertSqlSafe(history_of_a_day()))
            .bind(&start.account)
            .bind(CURRENCY)
            .bind(on)
            .fetch_all(read)
            .await?
            .iter()
            .map(judged)
            .collect::<Result<Vec<Value>, _>>()
            .map(Value::from)
    }

    pub async fn open_items(
        &self,
        on: Option<Date>,
        after: Option<i64>,
        at_most: i64,
    ) -> Result<(Value, Vec<(i64, Value)>), sqlx::Error> {
        let mut read = self.pool.begin_with(AS_OF_ONE_MOMENT).await?;
        let Some(account) =
            sqlx::query_scalar::<_, String>("SELECT account FROM cash_genesis WHERE currency = $1")
                .bind(CURRENCY)
                .fetch_optional(&mut *read)
                .await?
        else {
            return Ok((
                json!({ "started": false, "day": null, "ledgerOfTheDay": null }),
                Vec::new(),
            ));
        };
        let accepted = match on {
            Some(on) => {
                sqlx::query(ACCEPTED_ON)
                    .bind(on)
                    .fetch_optional(&mut *read)
                    .await?
            }
            None => None,
        };
        let cut_off: Option<OffsetDateTime> = accepted
            .as_ref()
            .map(|basis| basis.try_get("cut_off"))
            .transpose()?;
        let watermark: Option<String> = accepted
            .as_ref()
            .map(|basis| basis.try_get("watermark"))
            .transpose()?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(open_items()))
            .bind(&account)
            .bind(keys_of_confirmed_payouts_begin_with())
            .bind(after.unwrap_or(0))
            .bind(on)
            .bind(cut_off)
            .bind(&watermark)
            .bind(at_most)
            .fetch_all(&mut *read)
            .await?;
        let reviewed = reviews(&mut read, &account).await?.len();
        read.commit().await?;
        let counted_on = on.unwrap_or(Date::MAX);
        let items = rows
            .iter()
            .map(|row| {
                let detail: Option<String> = row.try_get("detail")?;
                let review = match detail.as_deref() {
                    Some(reviewed @ ("ALLOCATED_LINE_CHANGED" | "ALLOCATED_LINE_WITHDRAWN")) => {
                        let review = Review::of(
                            reviewed,
                            row.try_get("amount")?,
                            row.try_get("statement_day")?,
                            row.try_get("matched_amount")?,
                            row.try_get("matched_day")?,
                        );
                        json!({
                            "matchedAmount": amount(row, "matched_amount")?,
                            "matchedDay": day(row, "matched_day")?,
                            "matchedBy": row.try_get::<Option<String>, _>("closed_by")?,
                            "addsToBankOnly": review.adds_on(counted_on).to_string(),
                        })
                    }
                    _ => Value::Null,
                };
                let item_id: i64 = row.try_get("item_id")?;
                Ok((
                    item_id,
                    json!({
                        "itemId": item_id.to_string(),
                        "side": row.try_get::<String, _>("side")?,
                        "currency": row.try_get::<String, _>("currency")?,
                        "amount": amount(row, "amount")?,
                        "state": row.try_get::<String, _>("state")?,
                        "detail": detail,
                        "requestId": row.try_get::<Option<String>, _>("request_id")?,
                        "entryKey": row.try_get::<Option<String>, _>("entry_key")?,
                        "ledgerXid": row.try_get::<Option<String>, _>("ledger_xid")?,
                        "transactionNumber": row.try_get::<Option<i64>, _>("transaction_number")?
                            .map(|number| number.to_string()),
                        "statementDay": day(row, "statement_day")?,
                        "statementRevision": row.try_get::<Option<i32>, _>("statement_revision")?,
                        "firstDay": day(row, "first_day")?,
                        "occurredAt": at(row.try_get("occurred_at")?),
                        "payout": row.try_get::<bool, _>("payout")?,
                        "review": review,
                    }),
                ))
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()?;
        Ok((
            json!({
                "started": true,
                "day": on.map(|day| day.to_string()),
                "ledgerOfTheDay": accepted.as_ref().map(|basis| Ok::<_, sqlx::Error>(json!({
                    "basisId": basis.try_get::<i64, _>("basis_id")?.to_string(),
                    "cutOff": at(cut_off),
                    "watermark": watermark,
                }))).transpose()?,
                "openReviews": reviewed,
            }),
            items,
        ))
    }
}
