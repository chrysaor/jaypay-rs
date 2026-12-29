use std::time::Duration;

use jaypay_common::{database::Database, http_client::Reply, instant};
use serde::Deserialize;
use sqlx::{Connection, FromRow, Postgres, Transaction};
use time::{Date, Month, OffsetDateTime};
use tracing::{error, info, warn};

use crate::domain::checkpoint as rules;
use crate::{
    NAME,
    adapter::{
        banking::BankingService,
        checkpoint, checkpoint_steps, checkpoint_verification, checkpoint_view,
        metrics::{BankBalanceCounts, BankBalanceGauges},
        recount, repair,
        revision::{self, RevisionTiming},
        sum_verification::{self, Fence},
    },
    application::{
        BalanceActFailed, BalanceBooks, BankBalanceSource, BankingNotAnswered, StoreFailed,
    },
    domain::{
        BANK_BALANCE_REASON_CODE, BalanceComparison, BalanceDifference, BalanceDifferenceAction,
        BalanceDifferenceChange, BalanceDifferenceState, BankDay, BankSide, BuiltOn, ComparedDay,
        ComparisonOutcome, DayCompared, LedgerSide, Reason, SumsRun, SumsState, VerificationTiming,
        VerifyWhen,
        checkpoint::LedgerVector,
        compare_balances,
        repair::{CheckpointView, Owed, Owing, RepairRun},
    },
};

pub const IN_FLIGHT_WINDOW: time::Duration = time::Duration::days(2);
const A_PENDING_DAY_IS_WRITTEN_WITHIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub struct BalanceTiming {
    pub reads_the_ledger_for_at_most: Duration,
    pub verifies_the_sums: VerificationTiming,
    pub verifies_the_sums_for_at_most: Duration,
    pub a_verification_waits_for_a_comparison_for_at_most: Duration,
    pub revises: RevisionTiming,
}

#[derive(Clone, Copy)]
enum RevisionWork {
    Checks,
    Days,
}

impl RevisionWork {
    fn name(self) -> &'static str {
        match self {
            Self::Checks => "CHECK_LATE_ENTRIES",
            Self::Days => "REVISE_DAYS",
        }
    }
}

pub(super) fn failed(failure: sqlx::Error) -> StoreFailed {
    jaypay_common::database::noted(&failure);
    let constraint = failure
        .as_database_error()
        .and_then(|database| database.constraint());
    error!(error = %failure, constraint, "The store of the bank balance comparison failed");
    StoreFailed
}

pub(super) fn unknown(what: &str, value: &str) -> StoreFailed {
    error!(
        what,
        value, "The store of the bank balance comparison holds a value it does not know"
    );
    StoreFailed
}

pub fn day_named(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

pub fn day_text(day: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        day.year(),
        u8::from(day.month()),
        day.day()
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BalanceAnswer {
    state: String,
    day: Option<String>,
    revision: Option<i32>,
    cut_off: Option<String>,
    closing_balance: Option<i64>,
    statement_differences: Option<i64>,
    booked_after_the_cut_off: Option<i64>,
    before_the_first_statement: Option<i64>,
    moved_remittances: Option<i64>,
    moved_payouts: Option<i64>,
    moved_other: Option<i64>,
}

impl BalanceAnswer {
    fn bank_day(self) -> Option<BankDay> {
        let day = self.day.as_deref().and_then(day_named);
        match self.state.as_str() {
            "NOTHING_YET" => Some(BankDay::NothingYet),
            "NOT_DUE_YET" => Some(BankDay::NotDueYet),
            "NOT_RECONCILED" => day.map(BankDay::NotReconciled),
            "RECONCILED" => Some(BankDay::Reconciled {
                day: day?,
                cut_off: instant::parse(self.cut_off.as_deref()?)?,
                bank: BankSide {
                    statement_revision: self.revision?,
                    closing_balance: self.closing_balance?,
                    statement_differences: self.statement_differences?,
                    booked_after_the_cut_off: self.booked_after_the_cut_off?,
                    before_the_first_statement: self.before_the_first_statement?,
                    moved_remittances: self.moved_remittances?,
                    moved_payouts: self.moved_payouts?,
                    moved_other: self.moved_other?,
                },
            }),
            _ => None,
        }
    }
}

impl BankBalanceSource for BankingService {
    async fn balance_after(&self, after: Option<Date>) -> Result<BankDay, BankingNotAnswered> {
        let after = after.map(day_text);
        let query: Vec<(&str, &str)> = after.iter().map(|day| ("after", day.as_str())).collect();
        let reply: Reply<BalanceAnswer> = self
            .client()
            .get_with_query(
                self.base(),
                "/banking/statement-reconciliation/balance",
                &[],
                &query,
            )
            .await
            .map_err(|unanswered| {
                warn!(error = %unanswered, "banking-service did not answer the balance of its statement");
                BankingNotAnswered
            })?;
        let status = reply.status.as_u16();
        reply.body.and_then(BalanceAnswer::bank_day).ok_or_else(|| {
            warn!(
                status,
                "banking-service answered the balance of its statement with nothing readable"
            );
            BankingNotAnswered
        })
    }
}

#[derive(Clone)]
pub struct PgBalances {
    database: Database,
    gauges: BankBalanceGauges,
    timing: BalanceTiming,
}

impl PgBalances {
    fn repair_timing(&self) -> repair::RepairTiming {
        repair::RepairTiming {
            statements_take_at_most: self.timing.verifies_the_sums_for_at_most,
            waits_for_a_comparison_for_at_most: self
                .timing
                .a_verification_waits_for_a_comparison_for_at_most,
        }
    }

    pub fn new(database: Database, gauges: BankBalanceGauges, timing: BalanceTiming) -> Self {
        Self {
            database,
            gauges,
            timing,
        }
    }

    async fn ledger_not_read(
        &self,
        day: Date,
        built_on: Option<BuiltOn>,
    ) -> Result<(), StoreFailed> {
        let Some(mut transaction) = self.fenced("LEDGER_NOT_READ").await? else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, built_on_comparison_id, \
               built_on_sums_state, built_on_verification_id) \
             VALUES ($1, 'LEDGER_NOT_READ', 1, $2, $3, $4) \
             ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
               attempts = bank_balance_comparison.attempts + 1, last_tried_at = now(), \
               built_on_comparison_id = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
                 THEN bank_balance_comparison.built_on_comparison_id \
                 ELSE EXCLUDED.built_on_comparison_id END, \
               built_on_sums_state = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
                 THEN bank_balance_comparison.built_on_sums_state \
                 ELSE EXCLUDED.built_on_sums_state END, \
               built_on_verification_id = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
                 THEN bank_balance_comparison.built_on_verification_id \
                 ELSE EXCLUDED.built_on_verification_id END \
             WHERE bank_balance_comparison.compared_at IS NULL",
        )
        .bind(day)
        .bind(built_on.map(|on| on.comparison_id))
        .bind(built_on.map(|on| on.sums.name()))
        .bind(built_on.and_then(|on| on.verification_id))
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn fenced(
        &self,
        what: &str,
    ) -> Result<Option<Transaction<'static, Postgres>>, StoreFailed> {
        sum_verification::fenced(
            &self.database,
            A_PENDING_DAY_IS_WRITTEN_WITHIN,
            A_PENDING_DAY_IS_WRITTEN_WITHIN,
            what,
        )
        .await
    }

    async fn compared(
        &self,
        day: Date,
        cut_off: OffsetDateTime,
        bank: BankSide,
    ) -> Result<DayCompared, NotRead> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let fence = sum_verification::lock_of_the_comparison(
            &mut transaction,
            self.timing.reads_the_ledger_for_at_most,
            self.timing.reads_the_ledger_for_at_most,
        )
        .await
        .map_err(failed)?;
        if fence == Fence::Superseded {
            transaction.rollback().await.map_err(failed)?;
            return Ok(DayCompared::Superseded);
        }
        let compared: Option<bool> = sqlx::query_scalar(
            "SELECT compared_at IS NOT NULL FROM bank_balance_comparison WHERE day = $1",
        )
        .bind(day)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        if compared == Some(true) {
            return Ok(DayCompared::AlreadyCompared);
        }
        let before: Option<Summed> = sqlx::query_as(LAST_SUM)
            .bind(day)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?;
        let built_on = match &before {
            Some(before) => {
                sum_verification::state_of_the_kept_sums(
                    &mut *transaction,
                    Some(before.comparison_id),
                )
                .await?
                .built_on
            }
            None => None,
        };
        let before = before.unwrap_or_default();
        let quarantined = built_on.is_some_and(|on| on.sums.quarantines());
        let in_flight_since = cut_off - IN_FLIGHT_WINDOW;
        let since = if quarantined {
            Some(in_flight_since)
        } else {
            before.summed_until
        };
        let shadow = Self::shadow_read(&mut transaction, cut_off, in_flight_since, since).await;
        let read = match &shadow {
            Ok(shadow) if quarantined => {
                Read::Again(SummedAgainRow::of(&shadow.reference, &shadow.since))
            }
            Ok(shadow) => Read::Since(shadow.since),
            Err(_) => Self::read_alone(
                &mut transaction,
                cut_off,
                in_flight_since,
                since,
                quarantined,
            )
            .await
            .map_err(|StoreFailed| NotRead(built_on))?,
        };
        let figures = Figures::of(day, cut_off, &bank, before, built_on, read);
        let observation_id = Self::observed(
            &mut transaction,
            day,
            cut_off,
            &figures.ledger,
            shadow,
            quarantined,
        )
        .await
        .map_err(|StoreFailed| NotRead(built_on))?;
        let comparison = Self::compared_on(
            &mut transaction,
            Day { day, cut_off, bank },
            built_on,
            figures,
            observation_id,
        )
        .await
        .map_err(|StoreFailed| NotRead(built_on))?;
        revision::original_accepted(&mut transaction, day)
            .await
            .map_err(|failure| {
                warn!(%day, error = %failure.0, "The accepted basis of the day of the bank balance was not written, so the day is compared again");
                StoreFailed
            })
            .map_err(|StoreFailed| NotRead(built_on))?;
        Self::late_entries_checked(&mut transaction, day, observation_id)
            .await
            .map_err(|StoreFailed| NotRead(built_on))?;
        transaction
            .commit()
            .await
            .map_err(failed)
            .map_err(|StoreFailed| NotRead(built_on))?;
        Ok(DayCompared::Compared(comparison))
    }

    async fn late_entries_checked(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        observation_id: i64,
    ) -> Result<(), StoreFailed> {
        let mut savepoint = Connection::begin(&mut **transaction)
            .await
            .map_err(failed)?;
        match revision::checked_at_completion(&mut savepoint, observation_id).await {
            Ok(_) => savepoint.commit().await.map_err(failed),
            Err(failure) => {
                savepoint.rollback().await.map_err(failed)?;
                warn!(
                    %day,
                    error = %failure.0,
                    "The day of the bank balance completes without its check of late entries, which the revision worker writes later"
                );
                Ok(())
            }
        }
    }

    async fn revision_batch(&self, work: RevisionWork) -> rules::RevisionBatch {
        let budget = revision::Budget::from_now(
            self.timing.revises,
            self.timing.reads_the_ledger_for_at_most,
        );
        let mut transaction = match sum_verification::fenced(
            &self.database,
            A_PENDING_DAY_IS_WRITTEN_WITHIN,
            self.timing.reads_the_ledger_for_at_most,
            work.name(),
        )
        .await
        {
            Ok(Some(transaction)) => transaction,
            Ok(None) => return rules::RevisionBatch::NotRun,
            Err(StoreFailed) => {
                self.gauges.a_revision_batch_failed();
                return rules::RevisionBatch::Failed;
            }
        };
        let ran = match work {
            RevisionWork::Checks => revision::checks_caught_up(&mut transaction, budget).await,
            RevisionWork::Days => revision::days_revised(&mut transaction, budget).await,
        };
        let done = match ran {
            Ok(done) => done,
            Err(failure) => {
                error!(
                    batch = work.name(),
                    error = %failure.0,
                    "A batch of the revision of the bank balance failed and wrote nothing, so it runs again at the next look"
                );
                self.gauges.a_revision_batch_failed();
                return rules::RevisionBatch::Failed;
            }
        };
        match transaction.commit().await {
            Ok(()) => rules::RevisionBatch::Ran(done),
            Err(not_committed) => {
                failed(not_committed);
                self.gauges.a_revision_batch_failed();
                rules::RevisionBatch::Failed
            }
        }
    }

    async fn shadow_read(
        transaction: &mut Transaction<'_, Postgres>,
        cut_off: OffsetDateTime,
        in_flight_since: OffsetDateTime,
        since: Option<OffsetDateTime>,
    ) -> Result<checkpoint::Shadow, checkpoint::Failed> {
        let mut savepoint = Connection::begin(&mut **transaction).await?;
        match checkpoint::read_with_the_shadow(&mut savepoint, cut_off, in_flight_since, since)
            .await
        {
            Ok(shadow) => {
                savepoint.commit().await?;
                Ok(shadow)
            }
            Err(failure) => {
                savepoint.rollback().await?;
                Err(failure)
            }
        }
    }

    async fn read_alone(
        transaction: &mut Transaction<'_, Postgres>,
        cut_off: OffsetDateTime,
        in_flight_since: OffsetDateTime,
        since: Option<OffsetDateTime>,
        quarantined: bool,
    ) -> Result<Read, StoreFailed> {
        if quarantined {
            let summed_again: SummedAgainRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT again.openings, again.remittances, again.payouts, again.other, \
                   again.recharges_held, since.payouts_not_confirmed, since.remittances_not_sent, \
                   since.remittances_not_confirmed, since.top_ups_not_credited \
                 FROM ({}) again CROSS JOIN ({LEDGER_SINCE_THE_LAST_SUM}) since",
                sum_verification::LEDGER_SUMMED_FROM_ITS_START
            )))
            .bind(cut_off)
            .bind(in_flight_since)
            .bind(since)
            .fetch_one(&mut **transaction)
            .await
            .map_err(failed)?;
            Ok(Read::Again(summed_again))
        } else {
            let since: LedgerRow = sqlx::query_as(LEDGER_SINCE_THE_LAST_SUM)
                .bind(cut_off)
                .bind(in_flight_since)
                .bind(since)
                .fetch_one(&mut **transaction)
                .await
                .map_err(failed)?;
            Ok(Read::Since(since))
        }
    }

    async fn observed(
        transaction: &mut Transaction<'_, Postgres>,
        day: Date,
        cut_off: OffsetDateTime,
        ledger: &LedgerSide,
        shadow: Result<checkpoint::Shadow, checkpoint::Failed>,
        quarantined: bool,
    ) -> Result<i64, StoreFailed> {
        let failure = match shadow {
            Ok(shadow) => {
                let mut savepoint = Connection::begin(&mut **transaction)
                    .await
                    .map_err(failed)?;
                match checkpoint::recorded(
                    &mut savepoint,
                    day,
                    cut_off,
                    ledger,
                    &shadow,
                    quarantined,
                )
                .await
                {
                    Ok(observation_id) => {
                        savepoint.commit().await.map_err(failed)?;
                        return Ok(observation_id);
                    }
                    Err(failure) => {
                        savepoint.rollback().await.map_err(failed)?;
                        failure
                    }
                }
            }
            Err(failure) => failure,
        };
        let mut savepoint = Connection::begin(&mut **transaction)
            .await
            .map_err(failed)?;
        match checkpoint::not_observed(&mut savepoint, day, cut_off, ledger, &failure, quarantined)
            .await
        {
            Ok(observation_id) => {
                savepoint.commit().await.map_err(failed)?;
                Ok(observation_id)
            }
            Err(not_written) => {
                error!(
                    %day,
                    error = %not_written.0,
                    "The comparison of the bank balance kept no observation of its day, so the day is not completed and is tried again"
                );
                Err(StoreFailed)
            }
        }
    }

    async fn compared_on(
        transaction: &mut Transaction<'_, Postgres>,
        Day { day, cut_off, bank }: Day,
        built_on: Option<BuiltOn>,
        Figures {
            comparison, summed, ..
        }: Figures,
        observation_id: i64,
    ) -> Result<BalanceComparison, StoreFailed> {
        let sums = built_on.map(|on| on.sums);
        sqlx::query(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, ledger_balance, \
               bank_balance, opening_balances, statement_differences, booked_after_the_cut_off, \
               payouts_in_flight, remittances_in_flight, top_ups_in_flight, unexplained, compared_at, \
               statement_revision, summed_until, openings_summed, remittances_summed, payouts_summed, \
               other_summed, recharges_held_summed, held_summed_by_suspense, built_on_comparison_id, \
               built_on_sums_state, built_on_verification_id, completion_mode, observation_id) \
             VALUES ($1, $2, 1, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), $13, $14, $15, $16, \
               $17, $18, $19, true, $20, $21, $22, $23, $24) \
             ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
               attempts = bank_balance_comparison.attempts + 1, cut_off = EXCLUDED.cut_off, \
               ledger_balance = EXCLUDED.ledger_balance, bank_balance = EXCLUDED.bank_balance, \
               opening_balances = EXCLUDED.opening_balances, \
               statement_differences = EXCLUDED.statement_differences, \
               booked_after_the_cut_off = EXCLUDED.booked_after_the_cut_off, \
               payouts_in_flight = EXCLUDED.payouts_in_flight, \
               remittances_in_flight = EXCLUDED.remittances_in_flight, \
               top_ups_in_flight = EXCLUDED.top_ups_in_flight, unexplained = EXCLUDED.unexplained, \
               last_tried_at = now(), compared_at = now(), \
               statement_revision = EXCLUDED.statement_revision, \
               summed_until = EXCLUDED.summed_until, openings_summed = EXCLUDED.openings_summed, \
               remittances_summed = EXCLUDED.remittances_summed, \
               payouts_summed = EXCLUDED.payouts_summed, other_summed = EXCLUDED.other_summed, \
               recharges_held_summed = EXCLUDED.recharges_held_summed, \
               held_summed_by_suspense = EXCLUDED.held_summed_by_suspense, \
               built_on_comparison_id = EXCLUDED.built_on_comparison_id, \
               built_on_sums_state = EXCLUDED.built_on_sums_state, \
               built_on_verification_id = EXCLUDED.built_on_verification_id, \
               completion_mode = EXCLUDED.completion_mode, observation_id = EXCLUDED.observation_id",
        )
        .bind(day)
        .bind(comparison.outcome.name())
        .bind(cut_off)
        .bind(comparison.ledger_balance)
        .bind(comparison.bank_balance)
        .bind(comparison.opening_balances)
        .bind(comparison.statement_differences)
        .bind(comparison.booked_after_the_cut_off)
        .bind(comparison.payouts_in_flight)
        .bind(comparison.remittances_in_flight)
        .bind(comparison.top_ups_in_flight)
        .bind(comparison.unexplained)
        .bind(bank.statement_revision)
        .bind(summed.as_ref().and_then(|summed| summed.summed_until))
        .bind(summed.as_ref().map(|summed| summed.openings))
        .bind(summed.as_ref().map(|summed| summed.remittances))
        .bind(summed.as_ref().map(|summed| summed.payouts))
        .bind(summed.as_ref().map(|summed| summed.other))
        .bind(summed.as_ref().map(|summed| summed.recharges_held))
        .bind(built_on.map(|on| on.comparison_id))
        .bind(built_on.map(|on| on.sums.name()))
        .bind(built_on.and_then(|on| on.verification_id))
        .bind(checkpoint::LEGACY_WITH_SHADOW)
        .bind(observation_id)
        .execute(&mut **transaction)
        .await
        .map_err(failed)?;
        if comparison.unexplained != 0 {
            let difference_id: i64 = sqlx::query_scalar(
                "INSERT INTO bank_balance_difference (day, amount, state) VALUES ($1, $2, 'OPEN') \
                 RETURNING difference_id",
            )
            .bind(day)
            .bind(comparison.unexplained)
            .fetch_one(&mut **transaction)
            .await
            .map_err(failed)?;
            let reason = format!(
                "The BANK account of the ledger and the statement of {} differ by {} won that nothing in flight explains",
                day_text(day),
                comparison.unexplained
            );
            system_change(transaction, difference_id, "FOUND", None, "OPEN", &reason).await?;
        } else if SumsState::lets_a_day_close_differences(sums) {
            let closed: Vec<(i64, String)> = sqlx::query_as(
                "UPDATE bank_balance_difference later SET state = 'RESOLVED', \
                   resolution = 'CLOSED_BY_A_LATER_DAY', closed_by_day = $1, resolved_at = now() \
                 FROM bank_balance_difference earlier \
                 WHERE later.difference_id = earlier.difference_id \
                   AND earlier.state <> 'RESOLVED' AND earlier.day < $1 \
                 RETURNING later.difference_id, earlier.state",
            )
            .bind(day)
            .fetch_all(&mut **transaction)
            .await
            .map_err(failed)?;
            let reason = format!(
                "The balance of {} agrees once in-flight work is explained, and the balance carries every day before it",
                day_text(day)
            );
            for (difference_id, before) in closed {
                system_change(
                    transaction,
                    difference_id,
                    "CLOSED_BY_A_LATER_DAY",
                    Some(&before),
                    "RESOLVED",
                    &reason,
                )
                .await?;
            }
        } else {
            info!(
                %day,
                built_on = ?built_on,
                "The day agrees on sums that are not verified, so it closes no difference of an earlier day"
            );
        }
        Ok(comparison)
    }
}

struct Figures {
    ledger: LedgerSide,
    summed: Option<Summed>,
    comparison: BalanceComparison,
}

impl Figures {
    fn of(
        day: Date,
        cut_off: OffsetDateTime,
        bank: &BankSide,
        before: Summed,
        built_on: Option<BuiltOn>,
        read: Read,
    ) -> Self {
        let in_flight_since = cut_off - IN_FLIGHT_WINDOW;
        let (ledger, summed) = match read {
            Read::Again(summed_again) => {
                warn!(
                    %day,
                    built_on = ?built_on,
                    "The sums the comparison of the bank balance kept are a mismatch, so the day is compared with the whole ledger summed again and keeps no sums"
                );
                (summed_again.ledger(), None)
            }
            Read::Since(since) => {
                let summed = before.with_the_settled_of(
                    &since,
                    before
                        .summed_until
                        .map_or(in_flight_since, |until| until.max(in_flight_since)),
                );
                (before.ledger_with(&since), Some(summed))
            }
        };
        let comparison = compare_balances(bank, &ledger);
        Self {
            ledger,
            summed,
            comparison,
        }
    }
}

enum Read {
    Since(LedgerRow),
    Again(SummedAgainRow),
}

struct Day {
    day: Date,
    cut_off: OffsetDateTime,
    bank: BankSide,
}

struct NotRead(Option<BuiltOn>);

impl From<StoreFailed> for NotRead {
    fn from(StoreFailed: StoreFailed) -> Self {
        Self(None)
    }
}

#[derive(FromRow)]
struct SummedAgainRow {
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    payouts_not_confirmed: i64,
    remittances_not_sent: i64,
    remittances_not_confirmed: i64,
    top_ups_not_credited: i64,
}

impl SummedAgainRow {
    fn of(reference: &LedgerVector, since: &LedgerRow) -> Self {
        Self {
            openings: reference.sums.openings,
            remittances: reference.sums.remittances,
            payouts: reference.sums.payouts,
            other: reference.sums.other,
            recharges_held: reference.sums.recharges_held,
            payouts_not_confirmed: since.payouts_not_confirmed,
            remittances_not_sent: since.remittances_not_sent,
            remittances_not_confirmed: since.remittances_not_confirmed,
            top_ups_not_credited: since.top_ups_not_credited,
        }
    }

    fn ledger(&self) -> LedgerSide {
        LedgerSide {
            openings: self.openings,
            remittances: self.remittances,
            payouts: self.payouts,
            other: self.other,
            payouts_not_confirmed: self.payouts_not_confirmed,
            remittances_not_sent: self.remittances_not_sent,
            remittances_not_confirmed: self.remittances_not_confirmed,
            top_ups_not_credited: self.top_ups_not_credited,
            recharges_held: self.recharges_held,
        }
    }
}

#[derive(Clone, Copy, FromRow)]
pub(super) struct LedgerRow {
    openings: i64,
    openings_settled: i64,
    remittances: i64,
    remittances_settled: i64,
    payouts: i64,
    payouts_settled: i64,
    other: i64,
    other_settled: i64,
    recharges_held: i64,
    recharges_held_settled: i64,
    payouts_not_confirmed: i64,
    remittances_not_sent: i64,
    remittances_not_confirmed: i64,
    top_ups_not_credited: i64,
}

#[derive(Default, FromRow)]
struct Summed {
    comparison_id: i64,
    summed_until: Option<OffsetDateTime>,
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
}

impl Summed {
    fn with_the_settled_of(&self, row: &LedgerRow, until: OffsetDateTime) -> Self {
        Self {
            comparison_id: self.comparison_id,
            summed_until: Some(until),
            openings: self.openings + row.openings_settled,
            remittances: self.remittances + row.remittances_settled,
            payouts: self.payouts + row.payouts_settled,
            other: self.other + row.other_settled,
            recharges_held: self.recharges_held + row.recharges_held_settled,
        }
    }

    fn ledger_with(&self, row: &LedgerRow) -> LedgerSide {
        LedgerSide {
            openings: self.openings + row.openings,
            remittances: self.remittances + row.remittances,
            payouts: self.payouts + row.payouts,
            other: self.other + row.other,
            payouts_not_confirmed: row.payouts_not_confirmed,
            remittances_not_sent: row.remittances_not_sent,
            remittances_not_confirmed: row.remittances_not_confirmed,
            top_ups_not_credited: row.top_ups_not_credited,
            recharges_held: self.recharges_held + row.recharges_held,
        }
    }
}

const LAST_SUM: &str = "\
SELECT comparison_id, summed_until, openings_summed AS openings, remittances_summed AS remittances, \
  payouts_summed AS payouts, other_summed AS other, recharges_held_summed AS recharges_held \
FROM bank_balance_comparison WHERE summed_until IS NOT NULL AND held_summed_by_suspense AND day < $1 \
ORDER BY day DESC LIMIT 1";

pub(super) const LEDGER_SINCE_THE_LAST_SUM: &str = "\
WITH bank AS ( \
  SELECT line.entry_key, line.amount, entry.recorded_at < $2 AS settled, \
    CASE WHEN line.entry_key LIKE 'opening:%' THEN 'OPENING' \
      WHEN line.entry_key LIKE 'remittance-%' OR line.entry_key LIKE 'confirmed:remittance-%' THEN 'REMITTANCE' \
      WHEN line.entry_key LIKE 'confirmed:payout:%' OR line.entry_key LIKE 'confirmed:payout-batch:%' \
        OR line.entry_key LIKE 'returned:payout-batch:%' THEN 'PAYOUT' \
      ELSE 'OTHER' END AS kind, \
    EXISTS (SELECT 1 FROM ledger_line suspense WHERE suspense.entry_key = line.entry_key \
      AND suspense.account_type = 'RECHARGE_SUSPENSE') AND line.entry_key NOT LIKE 'adjustment:%' AS held \
  FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
  WHERE line.account_type = 'BANK' AND entry.recorded_at < $1 \
    AND ($3::timestamptz IS NULL OR entry.recorded_at >= $3) \
), recent AS ( \
  SELECT entry_key FROM ledger_entry WHERE recorded_at >= $2 AND recorded_at < $1 \
), debits AS ( \
  SELECT recent.entry_key, line.account_type, -line.amount AS amount \
  FROM recent JOIN ledger_line line ON line.entry_key = recent.entry_key \
  WHERE recent.entry_key LIKE 'remittance-%-decrease' \
    AND line.account_type IN ('BANK', 'BANK_TRANSFER_CLEARING') AND line.amount < 0 \
    AND NOT EXISTS (SELECT 1 FROM ledger_entry recorded \
      WHERE recorded.recorded_at < $1 AND recorded.entry_key IN ( \
        left(recent.entry_key, length(recent.entry_key) - length('-decrease')) || '-increase', \
        left(recent.entry_key, length(recent.entry_key) - length('-decrease')) || '-refund')) \
) \
SELECT \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'OPENING')::bigint AS openings, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'OPENING' AND settled)::bigint AS openings_settled, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'REMITTANCE')::bigint AS remittances, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'REMITTANCE' AND settled)::bigint AS remittances_settled, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'PAYOUT')::bigint AS payouts, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'PAYOUT' AND settled)::bigint AS payouts_settled, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'OTHER')::bigint AS other, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE kind = 'OTHER' AND settled)::bigint AS other_settled, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE held)::bigint AS recharges_held, \
  (SELECT coalesce(sum(amount), 0) FROM bank WHERE held AND settled)::bigint AS recharges_held_settled, \
  (SELECT coalesce(sum(-line.amount), 0) FROM recent \
     JOIN ledger_line line ON line.entry_key = recent.entry_key \
     WHERE recent.entry_key LIKE 'payout:%' AND line.account_type = 'BANK_TRANSFER_CLEARING' AND line.amount < 0 \
       AND NOT EXISTS (SELECT 1 FROM ledger_entry recorded \
         WHERE recorded.recorded_at < $1 AND recorded.entry_key = 'confirmed:' || recent.entry_key) \
       AND NOT EXISTS (SELECT 1 FROM payout_obligation owed \
         JOIN payout_batch_item item ON item.payment_id = owed.payment_id AND item.released_at IS NULL \
         JOIN ledger_entry moved ON moved.entry_key = 'confirmed:payout-batch:' || item.batch_id::text \
         WHERE owed.entry_key = recent.entry_key AND moved.recorded_at < $1) \
  )::bigint AS payouts_not_confirmed, \
  (SELECT coalesce(sum(amount), 0) FROM debits WHERE account_type = 'BANK')::bigint AS remittances_not_sent, \
  (SELECT coalesce(sum(amount), 0) FROM debits WHERE account_type = 'BANK_TRANSFER_CLEARING' \
     AND NOT EXISTS (SELECT 1 FROM ledger_entry recorded \
       WHERE recorded.recorded_at < $1 AND recorded.entry_key = 'confirmed:' || debits.entry_key) \
  )::bigint AS remittances_not_confirmed, \
  (SELECT coalesce(sum(change.amount), 0) FROM wallet_change change \
     WHERE change.change_type = 'INCREASE' AND change.request_id NOT LIKE 'remittance-%' \
       AND change.requested_at >= $2 AND change.requested_at < $1 \
       AND NOT EXISTS (SELECT 1 FROM ledger_entry recorded \
         WHERE recorded.recorded_at < $1 AND recorded.entry_key = change.request_id) \
  )::bigint AS top_ups_not_credited";

macro_rules! comparison_columns {
    () => {
        "comparison_id, day, outcome, attempts, cut_off, statement_revision, ledger_balance, bank_balance, \
         opening_balances, statement_differences, booked_after_the_cut_off, payouts_in_flight, \
         remittances_in_flight, top_ups_in_flight, unexplained, first_tried_at, last_tried_at, \
         compared_at, built_on_comparison_id, built_on_sums_state, built_on_verification_id"
    };
}

macro_rules! bound_original_columns {
    () => {
        "completion_mode, \
         (SELECT evidence FROM bank_balance_observation original \
           WHERE original.observation_id = bank_balance_comparison.observation_id) AS original_evidence, \
         (SELECT baseline_generation_id FROM bank_balance_observation original \
           WHERE original.observation_id = bank_balance_comparison.observation_id) \
           AS original_baseline_generation_id, \
         (SELECT observed_watermark::text FROM bank_balance_observation original \
           WHERE original.observation_id = bank_balance_comparison.observation_id) AS original_watermark"
    };
}

macro_rules! difference_columns {
    () => {
        "difference_id, day, amount, state, resolution, closed_by_day, found_at, resolved_at"
    };
}

#[derive(FromRow)]
struct ComparisonRow {
    comparison_id: i64,
    day: Date,
    outcome: String,
    attempts: i32,
    cut_off: Option<OffsetDateTime>,
    statement_revision: Option<i32>,
    ledger_balance: Option<i64>,
    bank_balance: Option<i64>,
    opening_balances: Option<i64>,
    statement_differences: Option<i64>,
    booked_after_the_cut_off: Option<i64>,
    payouts_in_flight: Option<i64>,
    remittances_in_flight: Option<i64>,
    top_ups_in_flight: Option<i64>,
    unexplained: Option<i64>,
    first_tried_at: OffsetDateTime,
    last_tried_at: OffsetDateTime,
    compared_at: Option<OffsetDateTime>,
    built_on_comparison_id: Option<i64>,
    built_on_sums_state: Option<String>,
    built_on_verification_id: Option<i64>,
    completion_mode: Option<String>,
    original_evidence: Option<String>,
    original_baseline_generation_id: Option<i64>,
    original_watermark: Option<String>,
}

impl TryFrom<ComparisonRow> for ComparedDay {
    type Error = StoreFailed;

    fn try_from(row: ComparisonRow) -> Result<Self, StoreFailed> {
        let outcome = ComparisonOutcome::named(&row.outcome)
            .ok_or_else(|| unknown("outcome", &row.outcome))?;
        let figures = (|| {
            Some(BalanceComparison {
                ledger_balance: row.ledger_balance?,
                bank_balance: row.bank_balance?,
                opening_balances: row.opening_balances?,
                statement_differences: row.statement_differences?,
                booked_after_the_cut_off: row.booked_after_the_cut_off?,
                payouts_in_flight: row.payouts_in_flight?,
                remittances_in_flight: row.remittances_in_flight?,
                top_ups_in_flight: row.top_ups_in_flight?,
                unexplained: row.unexplained?,
                outcome,
            })
        })();
        let built_on = match (row.built_on_comparison_id, row.built_on_sums_state) {
            (Some(comparison_id), Some(sums)) => Some(BuiltOn {
                comparison_id,
                sums: SumsState::named(&sums)
                    .ok_or_else(|| unknown("state of the sums a day is built on", &sums))?,
                verification_id: row.built_on_verification_id,
            }),
            _ => None,
        };
        let completion_mode = row
            .completion_mode
            .map(|mode| {
                rules::CompletionMode::named(&mode).ok_or_else(|| unknown("completion mode", &mode))
            })
            .transpose()?;
        let original = match row.original_evidence {
            Some(evidence) => Some(rules::BoundOriginal {
                evidence: rules::ShadowEvidence::named(&evidence)
                    .ok_or_else(|| unknown("evidence", &evidence))?,
                revisable: rules::revisable(
                    row.original_baseline_generation_id,
                    row.original_watermark
                        .as_deref()
                        .and_then(rules::PostingXid::named),
                ),
            }),
            None => None,
        };
        Ok(Self {
            comparison_id: row.comparison_id,
            day: row.day,
            outcome,
            attempts: row.attempts,
            cut_off: row.cut_off,
            statement_revision: row.statement_revision,
            figures,
            built_on,
            completion_mode,
            original,
            first_tried_at: row.first_tried_at,
            last_tried_at: row.last_tried_at,
            compared_at: row.compared_at,
        })
    }
}

#[derive(FromRow)]
struct DifferenceRow {
    difference_id: i64,
    day: Date,
    amount: i64,
    state: String,
    resolution: Option<String>,
    closed_by_day: Option<Date>,
    found_at: OffsetDateTime,
    resolved_at: Option<OffsetDateTime>,
}

impl TryFrom<DifferenceRow> for BalanceDifference {
    type Error = StoreFailed;

    fn try_from(row: DifferenceRow) -> Result<Self, StoreFailed> {
        Ok(Self {
            difference_id: row.difference_id,
            day: row.day,
            amount: row.amount,
            state: BalanceDifferenceState::named(&row.state)
                .ok_or_else(|| unknown("state", &row.state))?,
            resolution: row.resolution,
            closed_by_day: row.closed_by_day,
            found_at: row.found_at,
            resolved_at: row.resolved_at,
        })
    }
}

#[derive(FromRow)]
struct ChangeRow {
    change_id: i64,
    action: String,
    state_before: Option<String>,
    state_after: String,
    changed_by: String,
    staff: Option<String>,
    service: Option<String>,
    reason_code: String,
    reason: String,
    reference: Option<String>,
    changed_at: OffsetDateTime,
}

impl From<ChangeRow> for BalanceDifferenceChange {
    fn from(row: ChangeRow) -> Self {
        Self {
            change_id: row.change_id,
            action: row.action,
            state_before: row.state_before,
            state_after: row.state_after,
            changed_by: row.changed_by,
            staff: row.staff,
            service: row.service,
            reason_code: row.reason_code,
            reason: row.reason,
            reference: row.reference,
            changed_at: row.changed_at,
        }
    }
}

async fn system_change(
    transaction: &mut Transaction<'_, Postgres>,
    difference_id: i64,
    action: &str,
    state_before: Option<&str>,
    state_after: &str,
    reason: &str,
) -> Result<(), StoreFailed> {
    sqlx::query(
        "INSERT INTO bank_balance_difference_change \
         (difference_id, action, state_before, state_after, changed_by, service, reason_code, reason) \
         VALUES ($1, $2, $3, $4, 'SYSTEM', $5, $6, $7)",
    )
    .bind(difference_id)
    .bind(action)
    .bind(state_before)
    .bind(state_after)
    .bind(NAME)
    .bind(BANK_BALANCE_REASON_CODE)
    .bind(reason)
    .execute(&mut **transaction)
    .await
    .map_err(failed)?;
    Ok(())
}

impl BalanceBooks for PgBalances {
    async fn last_compared(&self) -> Result<Option<Date>, StoreFailed> {
        sqlx::query_scalar(
            "SELECT max(day) FROM bank_balance_comparison WHERE compared_at IS NOT NULL",
        )
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)
    }

    async fn not_reconciled(&self, day: Date) -> Result<(), StoreFailed> {
        let Some(mut transaction) = self.fenced("STATEMENT_NOT_RECONCILED").await? else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO bank_balance_comparison (day, outcome, attempts) \
             VALUES ($1, 'STATEMENT_NOT_RECONCILED', 1) \
             ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
               attempts = bank_balance_comparison.attempts + 1, last_tried_at = now() \
             WHERE bank_balance_comparison.compared_at IS NULL",
        )
        .bind(day)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn banking_did_not_answer(&self) -> Result<(), StoreFailed> {
        let Some(mut transaction) = self.fenced("BANKING_DID_NOT_ANSWER").await? else {
            return Ok(());
        };
        sqlx::query(
            "UPDATE bank_balance_comparison SET outcome = 'BANKING_DID_NOT_ANSWER', \
               attempts = attempts + 1, last_tried_at = now() \
             WHERE compared_at IS NULL",
        )
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)
    }

    async fn compare(
        &self,
        day: Date,
        cut_off: OffsetDateTime,
        bank: BankSide,
    ) -> Result<DayCompared, StoreFailed> {
        match self.compared(day, cut_off, bank).await {
            Err(NotRead(built_on)) => {
                self.ledger_not_read(day, built_on).await?;
                Err(StoreFailed)
            }
            Ok(compared) => Ok(compared),
        }
    }
    async fn recount(&self) -> Result<(), StoreFailed> {
        let (unresolved, not_compared, last_compared_seconds, superseded): (i64, i64, f64, bool) =
            sqlx::query_as(
            "SELECT (SELECT count(*) FROM bank_balance_difference WHERE state <> 'RESOLVED'), \
               (SELECT count(*) FROM bank_balance_comparison WHERE compared_at IS NULL), \
               greatest(coalesce( \
                 (SELECT extract(epoch FROM now() - max(cut_off)) FROM bank_balance_comparison \
                   WHERE compared_at IS NOT NULL), \
                 (SELECT extract(epoch FROM now() - min(first_tried_at)) FROM bank_balance_comparison \
                   WHERE compared_at IS NULL), \
                 0), 0)::float8, \
               EXISTS (SELECT 1 FROM bank_balance_checkpoint_activation)",
        )
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        let sums = sum_verification::state_of_the_kept_sums(self.database.pool(), None).await?;
        let revisions = revision::counted(self.database.pool(), checkpoint::DAYS_COUNTED)
            .await
            .inspect_err(|failure| {
                warn!(
                    error = %failure.0,
                    "The revisions of the bank balance were not counted, so their gauges are left out"
                );
            })
            .ok();
        let checkpoint = checkpoint::counted(self.database.pool())
            .await
            .inspect_err(|failure| {
                warn!(
                    error = %failure.0,
                    "The checkpoint of the bank balance was not counted, so its gauges are left out"
                );
            })
            .ok();
        self.gauges.counted(BankBalanceCounts {
            unresolved,
            not_compared,
            last_compared_seconds,
            superseded,
            sums: sums.built_on.map(|on| on.sums),
            sums_not_verified_seconds: sums.not_verified_seconds,
            checkpoint,
            revisions,
        });
        Ok(())
    }

    async fn revise(&self) -> rules::RevisionRun {
        rules::RevisionRun {
            checks: self.revision_batch(RevisionWork::Checks).await,
            days: self.revision_batch(RevisionWork::Days).await,
        }
    }

    async fn step(
        &self,
        asked: &crate::domain::steps::StepAsked,
        sent: &crate::domain::steps::StepSent,
    ) -> Result<crate::domain::steps::StepAnswer, crate::domain::steps::StepFailed> {
        use crate::domain::steps::{StepAnswer, StepFailed};
        match checkpoint_steps::taken(&self.database, self.repair_timing(), asked, sent).await {
            Ok(Ok(answer)) => Ok(StepAnswer {
                json: answer.to_string(),
            }),
            Ok(Err(refused)) => Err(StepFailed::Refused(refused)),
            Err(failure) => {
                warn!(
                    error = %failure.0,
                    action = sent.step().name(),
                    "A step of a person on the checkpoint of the bank balance was not taken"
                );
                Err(StepFailed::StoreFailed)
            }
        }
    }

    async fn days_recounted(&self) -> Result<crate::domain::steps::RecountRun, StoreFailed> {
        recount::recount(&self.database, self.repair_timing())
            .await
            .map_err(|failure| {
                warn!(
                    error = %failure.0,
                    "The days of the bank balance were not recounted, and the recount goes on at the next look"
                );
                StoreFailed
            })
    }

    async fn repair(&self) -> Result<RepairRun, StoreFailed> {
        repair::repair(&self.database, self.repair_timing())
        .await
        .map_err(|failure| {
            warn!(
                error = %failure.0,
                "The checkpoint of the bank balance was not repaired, and the repair goes on at the next look"
            );
            StoreFailed
        })
    }

    async fn verify_sums(&self, when: VerifyWhen) -> Result<SumsRun, StoreFailed> {
        let run = sum_verification::verify(
            &self.database,
            self.timing.verifies_the_sums,
            self.timing.verifies_the_sums_for_at_most,
            self.timing
                .a_verification_waits_for_a_comparison_for_at_most,
            when,
        )
        .await?;
        if run == SumsRun::Superseded {
            return Ok(run);
        }
        let due = matches!(run, SumsRun::Ended(_) | SumsRun::NothingKept)
            || checkpoint_verification::due(&self.database)
                .await
                .unwrap_or_else(|failure| {
                    warn!(
                        error = %failure.0,
                        "Could not read whether the checkpoint of the bank balance is due for a verification"
                    );
                    false
                });
        if !due {
            return Ok(run);
        }
        match checkpoint_verification::verify_head(
            &self.database,
            checkpoint_verification::HeadTiming {
                at_most: self.timing.verifies_the_sums_for_at_most,
                waits_for_a_comparison_for_at_most: self
                    .timing
                    .a_verification_waits_for_a_comparison_for_at_most,
                scans_again_under_the_lock_for_at_most: self.timing.reads_the_ledger_for_at_most
                    / 2,
            },
            if run == SumsRun::NothingKept {
                checkpoint_verification::SumsVerified::NothingKept
            } else {
                checkpoint_verification::SumsVerified::Yes
            },
        )
        .await
        {
            Ok(checkpoint_verification::HeadRun::NotRecorded) => {
                self.gauges.a_checkpoint_verification_not_recorded();
            }
            Ok(_) => {}
            Err(failure) => warn!(
                error = %failure.0,
                "The checkpoint of the bank balance was not verified, and it is verified again at the next look"
            ),
        }
        Ok(run)
    }

    async fn checkpoint(
        &self,
        findings_before: Option<i64>,
        findings_at_most: i64,
    ) -> Result<CheckpointView, StoreFailed> {
        checkpoint_view::viewed(&self.database, findings_before, findings_at_most)
            .await
            .map_err(|failure| {
                warn!(error = %failure.0, "Could not read the state of the checkpoint of the bank balance");
                StoreFailed
            })
    }

    async fn owed_works(
        &self,
        after: Option<(OffsetDateTime, Owing, i64)>,
        at_most: i64,
    ) -> Result<(Vec<Owed>, i64), StoreFailed> {
        checkpoint_view::owed(&self.database, after, at_most)
            .await
            .map_err(|failure| {
                warn!(error = %failure.0, "Could not read the works owed by the checkpoint of the bank balance");
                StoreFailed
            })
    }

    async fn comparisons(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ComparedDay>, StoreFailed> {
        sqlx::query_as::<_, ComparisonRow>(concat!(
            "SELECT ",
            comparison_columns!(),
            ", ",
            bound_original_columns!(),
            " FROM bank_balance_comparison WHERE $1::bigint IS NULL OR comparison_id < $1 \
             ORDER BY comparison_id DESC LIMIT $2"
        ))
        .bind(before)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?
        .into_iter()
        .map(ComparedDay::try_from)
        .collect()
    }

    async fn differences(
        &self,
        unresolved_only: bool,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Vec<BalanceDifference>, StoreFailed> {
        sqlx::query_as::<_, DifferenceRow>(concat!(
            "SELECT ",
            difference_columns!(),
            " FROM bank_balance_difference \
             WHERE (NOT $1 OR state <> 'RESOLVED') AND ($2::bigint IS NULL OR difference_id < $2) \
             ORDER BY difference_id DESC LIMIT $3"
        ))
        .bind(unresolved_only)
        .bind(before)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?
        .into_iter()
        .map(BalanceDifference::try_from)
        .collect()
    }

    async fn difference_changes(
        &self,
        difference_id: i64,
        before: Option<i64>,
        limit: i64,
    ) -> Result<Option<Vec<BalanceDifferenceChange>>, StoreFailed> {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM bank_balance_difference WHERE difference_id = $1)",
        )
        .bind(difference_id)
        .fetch_one(self.database.pool())
        .await
        .map_err(failed)?;
        if !exists {
            return Ok(None);
        }
        let rows = sqlx::query_as::<_, ChangeRow>(
            "SELECT change_id, action, state_before, state_after, changed_by, staff, service, \
               reason_code, reason, reference, changed_at \
             FROM bank_balance_difference_change \
             WHERE difference_id = $1 AND ($2::bigint IS NULL OR change_id < $2) \
             ORDER BY change_id DESC LIMIT $3",
        )
        .bind(difference_id)
        .bind(before)
        .bind(limit)
        .fetch_all(self.database.pool())
        .await
        .map_err(failed)?;
        Ok(Some(rows.into_iter().map(Into::into).collect()))
    }

    async fn act(
        &self,
        difference_id: i64,
        action: BalanceDifferenceAction,
        by: &Reason,
    ) -> Result<BalanceDifference, BalanceActFailed> {
        let mut transaction = self.database.begin().await.map_err(failed)?;
        let state: Option<String> = sqlx::query_scalar(
            "SELECT state FROM bank_balance_difference WHERE difference_id = $1 FOR UPDATE",
        )
        .bind(difference_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?;
        let Some(state) = state else {
            return Err(BalanceActFailed::NotFound);
        };
        let state =
            BalanceDifferenceState::named(&state).ok_or_else(|| unknown("state", &state))?;
        if !action.allowed_from(state) {
            return Err(BalanceActFailed::StateConflict);
        }
        let after = action.state_after();
        let row = sqlx::query_as::<_, DifferenceRow>(concat!(
            "UPDATE bank_balance_difference SET state = $2, \
               resolution = CASE WHEN $2 = 'RESOLVED' THEN 'RESOLVED_BY_STAFF' END, \
               resolved_at = CASE WHEN $2 = 'RESOLVED' THEN now() END \
             WHERE difference_id = $1 RETURNING ",
            difference_columns!()
        ))
        .bind(difference_id)
        .bind(after.name())
        .fetch_one(&mut *transaction)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO bank_balance_difference_change \
             (difference_id, action, state_before, state_after, changed_by, staff, reason_code, reason, reference) \
             VALUES ($1, $2, $3, $4, 'STAFF', $5, $6, $7, $8)",
        )
        .bind(difference_id)
        .bind(action.name())
        .bind(state.name())
        .bind(after.name())
        .bind(&by.staff)
        .bind(by.code.name())
        .bind(&by.note)
        .bind(&by.reference)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        transaction.commit().await.map_err(failed)?;
        Ok(BalanceDifference::try_from(row)?)
    }
}
