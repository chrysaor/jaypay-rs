use std::time::Duration;

use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use time::{Date, OffsetDateTime};
use tokio::time::timeout;
use uuid::Uuid;

use super::{
    banking_statements::StatementReads,
    cash_pass::{KEPT_OF_A_DAY, LEDGER_OF_THE_START, PINNED_THROUGH, issue_of},
};
use crate::domain::{
    CURRENCY,
    statement::intake::{Incomplete, Issue, Listed, Watch, a_person_takes_the_correction_of},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoppedFor {
    FinalDayCorrected,
    StartNotTheLedger,
}

impl StoppedFor {
    pub fn name(self) -> &'static str {
        match self {
            Self::FinalDayCorrected => Incomplete::FinalDayCorrected.name(),
            Self::StartNotTheLedger => Incomplete::StartNotTheLedger.name(),
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::FinalDayCorrected, Self::StartNotTheLedger]
            .into_iter()
            .find(|stopped| stopped.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartAsked {
    pub request_id: Uuid,
    pub generation: i32,
    pub stopped_for: StoppedFor,
    pub day: Date,
    pub listed_document: Option<String>,
    pub staff: String,
    pub reason_code: &'static str,
    pub reason: String,
    pub reference: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetBy {
    pub staff: String,
    pub reason_code: String,
    pub reason: String,
    pub reference: String,
    pub stopped_for: String,
    pub stopped_day: Date,
    pub stopped_document: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartOf {
    pub generation: i32,
    pub statement_day: Date,
    pub revision: i32,
    pub document: String,
    pub bank_close: i64,
    pub ledger_balance: i64,
    pub created_at: OffsetDateTime,
    pub set_by: Option<SetBy>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    Made(StartOf),
    Again(StartOf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotStarted {
    RequestReused,
    Changed,
    NotStoppedThere,
    BoundaryMoved,
    BankingDidNotAnswer,
    StoreFailed,
}

impl From<sqlx::Error> for NotStarted {
    fn from(error: sqlx::Error) -> Self {
        jaypay_common::database::noted(&error);
        tracing::warn!(%error, "The store of the starts of the matching of the bank failed");
        Self::StoreFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoppedAt {
    Corrected {
        kept: Option<Issue>,
        listed: Option<Listed>,
        new_start_day: Option<Date>,
    },
    Recounted {
        kept: i64,
        accepted: i64,
        same_boundary: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncompleteFor {
    pub reason: String,
    pub day: Option<Date>,
    pub since: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartsView {
    pub generation: Option<i32>,
    pub incomplete: Option<IncompleteFor>,
    pub stopped: Option<StoppedAt>,
    pub starts: Vec<StartOf>,
}

struct Current {
    generation: i32,
    account: String,
    issue: Issue,
    first_day: Date,
}

struct Ledger {
    day: Date,
    basis_id: i64,
    kept: i64,
    accepted: i64,
    same_boundary: bool,
}

const STARTS: &str = "SELECT generation, statement_day, revision, document, bank_close, ledger_balance, \
     created_at, staff, reason_code, reason, reference, stopped_for, stopped_day, stopped_document \
     FROM cash_genesis";

const CURRENT: &str = "SELECT generation, account, statement_day, revision, document, digest, \
     bank_close AS closing, \
     (SELECT statement_day FROM cash_genesis ORDER BY generation LIMIT 1) AS first_day \
     FROM cash_genesis ORDER BY generation DESC LIMIT 1";

const STOPPED: &str = "SELECT incomplete_reason, incomplete_day, incomplete_since FROM cash_pass";

const START_AT_THE_CORRECTION: &str = "INSERT INTO cash_genesis (generation, account, currency, source, \
     statement_day, revision, document, digest, bank_close, listed_at, basis_id, ledger_cut_off, \
     ledger_watermark, ledger_balance, walk_from, request_id, staff, reason_code, reason, reference, \
     stopped_for, stopped_day, stopped_document) \
     SELECT genesis.generation + 1, genesis.account, genesis.currency, genesis.source, $2, $3, $4, $5, \
       $6, $7, genesis.basis_id, genesis.ledger_cut_off, genesis.ledger_watermark, \
       genesis.ledger_balance, genesis.walk_from, $8, $9, $10, $11, $12, $13, $14, $15 \
     FROM cash_genesis genesis WHERE genesis.generation = $1";

const START_AT_THE_DAY_BEFORE: &str = "INSERT INTO cash_genesis (generation, account, currency, source, \
     statement_day, revision, document, digest, bank_close, listed_at, basis_id, ledger_cut_off, \
     ledger_watermark, ledger_balance, walk_from, request_id, staff, reason_code, reason, reference, \
     stopped_for, stopped_day, stopped_document) \
     SELECT genesis.generation + 1, genesis.account, genesis.currency, genesis.source, \
       before.statement_day, before.revision, before.document, before.digest, before.bank_close, \
       before.listed_at, genesis.basis_id, genesis.ledger_cut_off, genesis.ledger_watermark, \
       genesis.ledger_balance, genesis.walk_from, $3, $4, $5, $6, $7, $8, $9, $10 \
     FROM cash_genesis genesis \
     CROSS JOIN LATERAL ( \
       SELECT statement_day, revision, document, digest, bank_close, listed_at FROM ( \
         SELECT pin.statement_day, pin.revision, pin.document, pin.digest, \
           pin.closing_balance AS bank_close, pin.listed_at, true AS pinned \
         FROM cash_statement_pin pin \
         WHERE pin.account = genesis.account AND pin.currency = genesis.currency \
           AND pin.statement_day = $2 \
         UNION ALL \
         SELECT older.statement_day, older.revision, older.document, older.digest, \
           older.bank_close, older.listed_at, false \
         FROM cash_genesis older \
         WHERE older.account = genesis.account AND older.currency = genesis.currency \
           AND older.statement_day = $2) kept \
       ORDER BY kept.pinned DESC, kept.revision DESC LIMIT 1) before \
     WHERE genesis.generation = $1";

const START_AT_THE_RECOUNT: &str = "INSERT INTO cash_genesis (generation, account, currency, source, \
     statement_day, revision, document, digest, bank_close, listed_at, basis_id, ledger_cut_off, \
     ledger_watermark, ledger_balance, walk_from, request_id, staff, reason_code, reason, reference, \
     stopped_for, stopped_day) \
     SELECT genesis.generation + 1, genesis.account, genesis.currency, genesis.source, \
       genesis.statement_day, genesis.revision, genesis.document, genesis.digest, genesis.bank_close, \
       genesis.listed_at, $2, genesis.ledger_cut_off, genesis.ledger_watermark, $3, genesis.walk_from, \
       $4, $5, $6, $7, $8, $9, $10 \
     FROM cash_genesis genesis WHERE genesis.generation = $1";

fn start_of(row: &PgRow) -> Result<StartOf, sqlx::Error> {
    let staff: Option<String> = row.try_get("staff")?;
    let set_by = staff
        .map(|staff| {
            Ok::<_, sqlx::Error>(SetBy {
                staff,
                reason_code: row.try_get("reason_code")?,
                reason: row.try_get("reason")?,
                reference: row.try_get("reference")?,
                stopped_for: row.try_get("stopped_for")?,
                stopped_day: row.try_get("stopped_day")?,
                stopped_document: row.try_get("stopped_document")?,
            })
        })
        .transpose()?;
    Ok(StartOf {
        generation: row.try_get("generation")?,
        statement_day: row.try_get("statement_day")?,
        revision: row.try_get("revision")?,
        document: row.try_get("document")?,
        bank_close: row.try_get("bank_close")?,
        ledger_balance: row.try_get("ledger_balance")?,
        created_at: row.try_get("created_at")?,
        set_by,
    })
}

#[derive(Clone)]
pub struct CashStarts {
    pool: PgPool,
    banking: StatementReads,
    watch: Watch,
    a_step_takes_at_most: Duration,
}

impl CashStarts {
    pub fn new(
        pool: PgPool,
        banking: StatementReads,
        watch: Watch,
        a_step_takes_at_most: Duration,
    ) -> Self {
        Self {
            pool,
            banking,
            watch,
            a_step_takes_at_most,
        }
    }

    async fn within<T>(
        &self,
        step: impl Future<Output = Result<T, sqlx::Error>>,
    ) -> Result<T, sqlx::Error> {
        timeout(self.a_step_takes_at_most, step)
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
    }

    async fn listed(&self, account: Option<&str>, day: Date) -> Option<Option<Listed>> {
        let list = timeout(self.a_step_takes_at_most, self.banking.issues(day, day))
            .await
            .ok()
            .flatten()?;
        let mut of_the_day = list
            .issues
            .into_iter()
            .filter(|listed| listed.issue.day == day);
        let one = of_the_day.next().filter(|_| {
            of_the_day.next().is_none() && account.is_none_or(|account| account == list.account)
        });
        Some(one)
    }

    pub async fn view(&self) -> Result<StartsView, sqlx::Error> {
        let (starts, current, incomplete, ledger, pinned_through) = self
            .within(async {
                let mut reading = self.pool.begin().await?;
                sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
                    .execute(&mut *reading)
                    .await?;
                let starts =
                    sqlx::query(sqlx::AssertSqlSafe(format!("{STARTS} ORDER BY generation")))
                        .fetch_all(&mut *reading)
                        .await?
                        .iter()
                        .map(start_of)
                        .collect::<Result<Vec<_>, _>>()?;
                let current = current(&mut reading).await?;
                let row = sqlx::query(STOPPED).fetch_one(&mut *reading).await?;
                let reason: Option<String> = row.try_get("incomplete_reason")?;
                let incomplete = reason
                    .map(|reason| {
                        Ok::<_, sqlx::Error>(IncompleteFor {
                            reason,
                            day: row.try_get("incomplete_day")?,
                            since: row.try_get("incomplete_since")?,
                        })
                    })
                    .transpose()?;
                let ledger = ledger(&mut reading).await?;
                let pinned_through = pinned_through(&mut reading).await?;
                reading.commit().await?;
                Ok((starts, current, incomplete, ledger, pinned_through))
            })
            .await?;
        let stopped_for = incomplete
            .as_ref()
            .and_then(|incomplete| StoppedFor::named(&incomplete.reason).zip(incomplete.day));
        let stopped = match (stopped_for, &current, ledger) {
            (Some((StoppedFor::FinalDayCorrected, day)), Some(current), _) => {
                let kept = self
                    .within(async {
                        let mut reading = self.pool.acquire().await?;
                        kept_of(&mut reading, current, day).await
                    })
                    .await?;
                let listed = self.listed(Some(&current.account), day).await.flatten();
                let taken = a_person_takes_the_correction_of(
                    day,
                    current.issue.day,
                    pinned_through,
                    &self.watch,
                );
                let corrected_since = kept
                    .as_ref()
                    .zip(listed.as_ref())
                    .is_some_and(|(kept, listed)| listed.issue.revision > kept.revision);
                Some(StoppedAt::Corrected {
                    kept,
                    listed,
                    new_start_day: new_start_day(day, current.first_day)
                        .filter(|_| taken && corrected_since),
                })
            }
            (Some((StoppedFor::StartNotTheLedger, _)), _, Some(ledger)) => {
                Some(StoppedAt::Recounted {
                    kept: ledger.kept,
                    accepted: ledger.accepted,
                    same_boundary: ledger.same_boundary,
                })
            }
            _ => None,
        };
        Ok(StartsView {
            generation: current.map(|current| current.generation),
            incomplete,
            stopped,
            starts,
        })
    }

    pub async fn start_again(&self, asked: &StartAsked) -> Result<Started, NotStarted> {
        let listed = match asked.stopped_for {
            StoppedFor::FinalDayCorrected => Some(
                self.listed(None, asked.day)
                    .await
                    .ok_or(NotStarted::BankingDidNotAnswer)?,
            ),
            StoppedFor::StartNotTheLedger => None,
        };
        timeout(self.a_step_takes_at_most, self.decided(asked, listed))
            .await
            .unwrap_or_else(|_| Err(sqlx::Error::PoolTimedOut.into()))
    }

    async fn decided(
        &self,
        asked: &StartAsked,
        listed: Option<Option<Listed>>,
    ) -> Result<Started, NotStarted> {
        let mut deciding = self.pool.begin().await?;
        let pass = sqlx::query(sqlx::AssertSqlSafe(format!("{STOPPED} FOR UPDATE")))
            .fetch_one(&mut *deciding)
            .await?;
        let answered = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{STARTS} WHERE request_id = $1"
        )))
        .bind(asked.request_id)
        .fetch_optional(&mut *deciding)
        .await?;
        if let Some(row) = answered {
            let start = start_of(&row)?;
            return if asked.made(&start) {
                Ok(Started::Again(start))
            } else {
                Err(NotStarted::RequestReused)
            };
        }
        let current = current(&mut deciding)
            .await?
            .filter(|current| current.generation == asked.generation)
            .ok_or(NotStarted::Changed)?;
        let reason: Option<String> = pass.try_get("incomplete_reason")?;
        let day: Option<Date> = pass.try_get("incomplete_day")?;
        if reason.as_deref() != Some(asked.stopped_for.name()) || day != Some(asked.day) {
            return Err(NotStarted::NotStoppedThere);
        }
        let made = match (asked.stopped_for, listed) {
            (StoppedFor::FinalDayCorrected, Some(listed)) => {
                self.corrected(&mut deciding, asked, &current, listed)
                    .await?
            }
            (StoppedFor::StartNotTheLedger, None) => recounted(&mut deciding, asked).await?,
            _ => return Err(NotStarted::NotStoppedThere),
        };
        if made != 1 {
            return Err(NotStarted::NotStoppedThere);
        }
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{STARTS} WHERE request_id = $1"
        )))
        .bind(asked.request_id)
        .fetch_one(&mut *deciding)
        .await?;
        let start = start_of(&row)?;
        deciding.commit().await?;
        Ok(Started::Made(start))
    }

    async fn corrected(
        &self,
        deciding: &mut PgConnection,
        asked: &StartAsked,
        current: &Current,
        listed: Option<Listed>,
    ) -> Result<u64, NotStarted> {
        let kept = kept_of(deciding, current, asked.day).await?;
        let (Some(kept), Some(listed)) = (kept, listed) else {
            return Err(NotStarted::NotStoppedThere);
        };
        let taken = a_person_takes_the_correction_of(
            asked.day,
            current.issue.day,
            pinned_through(deciding).await?,
            &self.watch,
        );
        if listed.issue.revision <= kept.revision || !taken {
            return Err(NotStarted::NotStoppedThere);
        }
        if asked.listed_document.as_deref() != Some(listed.issue.document.as_str()) {
            return Err(NotStarted::Changed);
        }
        let by =
            |query: sqlx::query::Query<'static, sqlx::Postgres, sqlx::postgres::PgArguments>| {
                query
                    .bind(asked.request_id)
                    .bind(asked.staff.clone())
                    .bind(asked.reason_code)
                    .bind(asked.reason.clone())
                    .bind(asked.reference.clone())
                    .bind(asked.stopped_for.name())
                    .bind(asked.day)
                    .bind(listed.issue.document.clone())
            };
        let made = if asked.day == current.first_day {
            by(sqlx::query(START_AT_THE_CORRECTION)
                .bind(asked.generation)
                .bind(listed.issue.day)
                .bind(listed.issue.revision)
                .bind(listed.issue.document.clone())
                .bind(listed.issue.digest.to_vec())
                .bind(listed.issue.closing)
                .bind(listed.listed_at))
            .execute(&mut *deciding)
            .await?
        } else {
            let Some(before) = asked.day.previous_day() else {
                return Err(NotStarted::NotStoppedThere);
            };
            by(sqlx::query(START_AT_THE_DAY_BEFORE)
                .bind(asked.generation)
                .bind(before))
            .execute(&mut *deciding)
            .await?
        };
        Ok(made.rows_affected())
    }
}

impl StartAsked {
    fn made(&self, start: &StartOf) -> bool {
        start.generation.checked_sub(1) == Some(self.generation)
            && start.set_by.as_ref().is_some_and(|by| {
                by.staff == self.staff
                    && by.reason_code == self.reason_code
                    && by.reason == self.reason
                    && by.reference == self.reference
                    && by.stopped_for == self.stopped_for.name()
                    && by.stopped_day == self.day
                    && by.stopped_document == self.listed_document
            })
    }
}

fn new_start_day(corrected: Date, first_day: Date) -> Option<Date> {
    if corrected == first_day {
        Some(first_day)
    } else {
        corrected.previous_day()
    }
}

async fn current(reading: &mut PgConnection) -> Result<Option<Current>, sqlx::Error> {
    sqlx::query(CURRENT)
        .fetch_optional(reading)
        .await?
        .map(|row| {
            Ok(Current {
                generation: row.try_get("generation")?,
                account: row.try_get("account")?,
                issue: issue_of(&row)?,
                first_day: row.try_get("first_day")?,
            })
        })
        .transpose()
}

async fn kept_of(
    reading: &mut PgConnection,
    current: &Current,
    day: Date,
) -> Result<Option<Issue>, sqlx::Error> {
    if day < current.issue.day {
        return Ok(None);
    }
    sqlx::query(KEPT_OF_A_DAY)
        .bind(&current.account)
        .bind(CURRENCY)
        .bind(day)
        .fetch_optional(reading)
        .await?
        .map(|row| issue_of(&row))
        .transpose()
}

async fn pinned_through(reading: &mut PgConnection) -> Result<Option<Date>, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT {PINNED_THROUGH}")))
        .fetch_one(reading)
        .await
}

async fn ledger(reading: &mut PgConnection) -> Result<Option<Ledger>, sqlx::Error> {
    sqlx::query(LEDGER_OF_THE_START)
        .fetch_optional(reading)
        .await?
        .map(|row| {
            Ok(Ledger {
                day: row.try_get("ledger_day")?,
                basis_id: row.try_get("basis_id")?,
                kept: row.try_get("kept")?,
                accepted: row.try_get("accepted")?,
                same_boundary: row.try_get("same_boundary")?,
            })
        })
        .transpose()
}

async fn recounted(deciding: &mut PgConnection, asked: &StartAsked) -> Result<u64, NotStarted> {
    let Some(ledger) = ledger(deciding)
        .await?
        .filter(|ledger| ledger.day == asked.day)
    else {
        return Err(NotStarted::NotStoppedThere);
    };
    if !ledger.same_boundary {
        return Err(NotStarted::BoundaryMoved);
    }
    if ledger.accepted == ledger.kept {
        return Err(NotStarted::NotStoppedThere);
    }
    let made = sqlx::query(START_AT_THE_RECOUNT)
        .bind(asked.generation)
        .bind(ledger.basis_id)
        .bind(ledger.accepted)
        .bind(asked.request_id)
        .bind(&asked.staff)
        .bind(asked.reason_code)
        .bind(&asked.reason)
        .bind(&asked.reference)
        .bind(asked.stopped_for.name())
        .bind(asked.day)
        .execute(deciding)
        .await?;
    Ok(made.rows_affected())
}
