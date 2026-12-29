use std::time::Duration;

use jaypay_common::database::Database;
use sqlx::FromRow;
use time::OffsetDateTime;
use tracing::{error, info, warn};

use crate::{
    adapter::bank_balance::{failed, unknown},
    application::StoreFailed,
    domain::{
        BankSums, BuiltOn, LastVerification, SumsRun, SumsState, VerificationTiming, VerifyWhen,
    },
};

const LONGEST_FAILURE: usize = 1000;
const STATEMENT_ENDED: &str = "57014";
const LOCK_NOT_GIVEN: &str = "55P03";

#[derive(Clone, Copy, Debug)]
pub struct KeptSumsState {
    pub built_on: Option<BuiltOn>,
    pub not_verified_seconds: f64,
}

#[derive(FromRow)]
struct Kept {
    comparison_id: i64,
    summed_until: OffsetDateTime,
    held_summed_by_suspense: bool,
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    started_at: OffsetDateTime,
}

impl Kept {
    fn sums(&self) -> BankSums {
        BankSums {
            openings: self.openings,
            remittances: self.remittances,
            payouts: self.payouts,
            other: self.other,
            recharges_held: self.recharges_held,
        }
    }
}

#[derive(FromRow)]
struct SummedAgain {
    openings: i64,
    remittances: i64,
    payouts: i64,
    other: i64,
    recharges_held: i64,
    entries: i64,
    lines: i64,
}

impl SummedAgain {
    fn sums(&self) -> BankSums {
        BankSums {
            openings: self.openings,
            remittances: self.remittances,
            payouts: self.payouts,
            other: self.other,
            recharges_held: self.recharges_held,
        }
    }
}

pub(super) fn waited_too_long(failure: &sqlx::Error) -> bool {
    failure
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code == STATEMENT_ENDED || code == LOCK_NOT_GIVEN)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fence {
    Ours,
    Superseded,
}

const ACTIVATED: &str = "SELECT EXISTS (SELECT 1 FROM bank_balance_checkpoint_activation)";

pub(super) async fn lock_of_the_comparison(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    waits_for_at_most: Duration,
    statements_then_take_at_most: Duration,
) -> Result<Fence, sqlx::Error> {
    sqlx::query(
        "SELECT set_config('statement_timeout', $1, true), set_config('lock_timeout', $1, true)",
    )
    .bind(waits_for_at_most.as_millis().to_string())
    .execute(&mut **transaction)
    .await?;
    sqlx::query(LOCK_OF_THE_COMPARISON)
        .execute(&mut **transaction)
        .await?;
    sqlx::query("SET LOCAL lock_timeout TO DEFAULT")
        .execute(&mut **transaction)
        .await?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(statements_then_take_at_most.as_millis().to_string())
        .execute(&mut **transaction)
        .await?;
    let activated: bool = sqlx::query_scalar(ACTIVATED)
        .fetch_one(&mut **transaction)
        .await?;
    if activated {
        error!(
            "The checkpoint of the bank balance was activated by a newer release, so this one writes nothing to the comparison of the bank balance; replace this instance with the newer release"
        );
        return Ok(Fence::Superseded);
    }
    Ok(Fence::Ours)
}

pub(super) async fn fenced(
    database: &Database,
    waits_for_at_most: Duration,
    statements_then_take_at_most: Duration,
    what: &str,
) -> Result<Option<sqlx::Transaction<'static, sqlx::Postgres>>, StoreFailed> {
    let mut transaction = database.begin().await.map_err(failed)?;
    match lock_of_the_comparison(
        &mut transaction,
        waits_for_at_most,
        statements_then_take_at_most,
    )
    .await
    {
        Ok(Fence::Ours) => Ok(Some(transaction)),
        Ok(Fence::Superseded) => {
            transaction.rollback().await.map_err(failed)?;
            Ok(None)
        }
        Err(not_locked) if waited_too_long(&not_locked) => {
            warn!(
                what,
                "The lock of the comparison of the bank balance was held for too long, so nothing is written and it is tried again at the next look"
            );
            transaction.rollback().await.map_err(failed)?;
            Ok(None)
        }
        Err(not_locked) => Err(failed(not_locked)),
    }
}

const LOCK_OF_THE_COMPARISON: &str =
    "SELECT pg_advisory_xact_lock(hashtext('bank_balance_comparison'))";

const KEPT_SUMS: &str = "\
SELECT comparison_id, summed_until, held_summed_by_suspense, openings_summed AS openings, \
  remittances_summed AS remittances, payouts_summed AS payouts, other_summed AS other, \
  recharges_held_summed AS recharges_held, clock_timestamp() AS started_at \
FROM bank_balance_comparison WHERE summed_until IS NOT NULL AND held_summed_by_suspense \
ORDER BY day DESC LIMIT 1";

const LAST_VERIFICATION: &str = "\
SELECT state, comparison_id = $1 AS of_the_same_sums, \
  greatest(extract(epoch FROM clock_timestamp() - started_at), 0)::float8 AS seconds_ago \
FROM bank_balance_sum_verification ORDER BY verification_id DESC LIMIT 1";

macro_rules! ledger_summed_where {
    ($closed:literal) => {
        concat!(
            "\
WITH entry_of_the_bank AS ( \
  SELECT entry.entry_key, \
    sum(line.amount) FILTER (WHERE line.account_type = 'BANK') AS moved, \
    count(*) FILTER (WHERE line.account_type = 'BANK') AS lines, \
    bool_or(line.account_type = 'RECHARGE_SUSPENSE') AS moves_the_suspense \
  FROM ledger_entry entry JOIN ledger_line line USING (entry_key) \
  WHERE ", $closed, " AND line.account_type IN ('BANK', 'RECHARGE_SUSPENSE') \
  GROUP BY entry.entry_key \
  HAVING count(*) FILTER (WHERE line.account_type = 'BANK') > 0 \
), named AS ( \
  SELECT moved, lines, \
    starts_with(entry_key, 'opening:') AS opening, \
    starts_with(entry_key, 'remittance-') OR starts_with(entry_key, 'confirmed:remittance-') AS remittance, \
    starts_with(entry_key, 'confirmed:payout:') OR starts_with(entry_key, 'confirmed:payout-batch:') \
    OR starts_with(entry_key, 'returned:payout-batch:') AS payout, \
    moves_the_suspense AND NOT starts_with(entry_key, 'adjustment:') AS held \
  FROM entry_of_the_bank \
) \
SELECT \
  coalesce(sum(moved) FILTER (WHERE opening), 0)::bigint AS openings, \
  coalesce(sum(moved) FILTER (WHERE remittance), 0)::bigint AS remittances, \
  coalesce(sum(moved) FILTER (WHERE payout), 0)::bigint AS payouts, \
  coalesce(sum(moved) FILTER (WHERE NOT (opening OR remittance OR payout)), 0)::bigint AS other, \
  coalesce(sum(moved) FILTER (WHERE held), 0)::bigint AS recharges_held, \
  count(*) AS entries, \
  coalesce(sum(lines), 0)::bigint AS lines \
FROM named"
        )
    };
}

pub(super) const LEDGER_SUMMED_FROM_ITS_START: &str =
    ledger_summed_where!("entry.recorded_at < $1");

pub(super) const LEDGER_CLOSED_AT_A_CHECKPOINT: &str = ledger_summed_where!(
    "entry.recorded_at < $1 AND (entry.posting_xid IS NULL OR entry.posting_xid < $2::text::xid8)"
);

const RECORDED: &str = "\
INSERT INTO bank_balance_sum_verification (comparison_id, summed_until, held_summed_by_suspense, state, \
  openings_kept, remittances_kept, payouts_kept, other_kept, recharges_held_kept, openings_counted, \
  remittances_counted, payouts_counted, other_counted, recharges_held_counted, entries_counted, \
  lines_counted, failure, started_at, ended_at) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, greatest(clock_timestamp(), $18))";

const STATE_OF_THE_KEPT_SUMS: &str = "\
WITH kept AS ( \
  SELECT comparison_id, day FROM bank_balance_comparison \
  WHERE summed_until IS NOT NULL AND held_summed_by_suspense \
    AND ($1::bigint IS NULL OR comparison_id = $1) \
  ORDER BY day DESC LIMIT 1 \
), run AS ( \
  SELECT verified.verification_id, verified.state, verified.comparison_id \
  FROM bank_balance_sum_verification verified \
  JOIN bank_balance_comparison compared USING (comparison_id) \
  WHERE compared.day <= (SELECT day FROM kept) \
) \
SELECT (SELECT comparison_id FROM kept) AS comparison_id, \
  of_them.state AS last_run_of_them, of_them.verification_id AS last_run_of_them_id, \
  summed.state AS last_run_that_summed_the_ledger, \
  summed.verification_id AS last_run_that_summed_the_ledger_id, \
  coalesce(greatest(extract(epoch FROM clock_timestamp() - coalesce( \
    (SELECT max(started_at) FROM bank_balance_sum_verification WHERE state = 'VERIFIED'), \
    (SELECT min(compared_at) FROM bank_balance_comparison \
       WHERE summed_until IS NOT NULL AND held_summed_by_suspense))), 0), 0)::float8 AS not_verified_seconds \
FROM (SELECT 1) once \
LEFT JOIN LATERAL (SELECT state, verification_id FROM run \
  WHERE comparison_id = (SELECT comparison_id FROM kept) \
  ORDER BY verification_id DESC LIMIT 1) of_them ON true \
LEFT JOIN LATERAL (SELECT state, verification_id FROM run WHERE state <> 'VERIFICATION_FAILED' \
  ORDER BY verification_id DESC LIMIT 1) summed ON true";

#[derive(FromRow)]
struct StateRow {
    comparison_id: Option<i64>,
    last_run_of_them: Option<String>,
    last_run_of_them_id: Option<i64>,
    last_run_that_summed_the_ledger: Option<String>,
    last_run_that_summed_the_ledger_id: Option<i64>,
    not_verified_seconds: f64,
}

fn state_named(name: &str) -> Result<SumsState, StoreFailed> {
    SumsState::named(name).ok_or_else(|| unknown("state of a verification", name))
}

pub(super) async fn state_of_the_kept_sums(
    executor: impl sqlx::PgExecutor<'_>,
    of_comparison: Option<i64>,
) -> Result<KeptSumsState, StoreFailed> {
    let row: StateRow = sqlx::query_as(STATE_OF_THE_KEPT_SUMS)
        .bind(of_comparison)
        .fetch_one(executor)
        .await
        .map_err(failed)?;
    let built_on = match row.comparison_id {
        Some(comparison_id) => {
            let sums = SumsState::of_kept_sums(
                row.last_run_of_them
                    .as_deref()
                    .map(state_named)
                    .transpose()?,
                row.last_run_that_summed_the_ledger
                    .as_deref()
                    .map(state_named)
                    .transpose()?,
            );
            Some(BuiltOn {
                comparison_id,
                sums,
                verification_id: match sums {
                    SumsState::Unverified => None,
                    SumsState::SumMismatch => row
                        .last_run_that_summed_the_ledger_id
                        .or(row.last_run_of_them_id),
                    SumsState::Verified | SumsState::VerificationFailed => row.last_run_of_them_id,
                },
            })
        }
        None => None,
    };
    Ok(KeptSumsState {
        built_on,
        not_verified_seconds: row.not_verified_seconds,
    })
}

async fn record(
    executor: impl sqlx::PgExecutor<'_>,
    kept: &Kept,
    state: SumsState,
    summed_again: Option<&SummedAgain>,
    failure: Option<&str>,
) -> Result<(), StoreFailed> {
    sqlx::query(RECORDED)
        .bind(kept.comparison_id)
        .bind(kept.summed_until)
        .bind(kept.held_summed_by_suspense)
        .bind(state.name())
        .bind(kept.openings)
        .bind(kept.remittances)
        .bind(kept.payouts)
        .bind(kept.other)
        .bind(kept.recharges_held)
        .bind(summed_again.map(|again| again.openings))
        .bind(summed_again.map(|again| again.remittances))
        .bind(summed_again.map(|again| again.payouts))
        .bind(summed_again.map(|again| again.other))
        .bind(summed_again.map(|again| again.recharges_held))
        .bind(summed_again.map(|again| again.entries))
        .bind(summed_again.map(|again| again.lines))
        .bind(failure)
        .bind(kept.started_at)
        .execute(executor)
        .await
        .map_err(failed)?;
    Ok(())
}

pub(super) async fn verify(
    database: &Database,
    timing: VerificationTiming,
    at_most: Duration,
    waits_for_a_comparison_for_at_most: Duration,
    when: VerifyWhen,
) -> Result<SumsRun, StoreFailed> {
    let mut transaction = database.begin().await.map_err(failed)?;
    sqlx::query("SELECT set_config('statement_timeout', $1, true)")
        .bind(at_most.as_millis().to_string())
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
    let alone: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtext('bank_balance_sum_verification'))",
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(failed)?;
    if !alone {
        transaction.rollback().await.map_err(failed)?;
        return Ok(SumsRun::AnotherRuns);
    }
    let Some(kept) = sqlx::query_as::<_, Kept>(KEPT_SUMS)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(failed)?
    else {
        transaction.rollback().await.map_err(failed)?;
        return Ok(SumsRun::NothingKept);
    };
    if when == VerifyWhen::WhenDue {
        let last: Option<(String, bool, f64)> = sqlx::query_as(LAST_VERIFICATION)
            .bind(kept.comparison_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(failed)?;
        let last = match last {
            Some((state, of_the_same_sums, seconds_ago)) => Some(LastVerification {
                state: state_named(&state)?,
                of_the_same_sums,
                ago: Duration::try_from_secs_f64(seconds_ago).unwrap_or_default(),
            }),
            None => None,
        };
        if !timing.due(last) {
            transaction.rollback().await.map_err(failed)?;
            return Ok(SumsRun::NotDue);
        }
    }
    let summed_again = sqlx::query_as::<_, SummedAgain>(LEDGER_SUMMED_FROM_ITS_START)
        .bind(kept.summed_until)
        .fetch_one(&mut *transaction)
        .await;
    match summed_again {
        Ok(summed_again) => {
            match lock_of_the_comparison(
                &mut transaction,
                waits_for_a_comparison_for_at_most,
                at_most,
            )
            .await
            {
                Ok(Fence::Ours) => {}
                Ok(Fence::Superseded) => {
                    transaction.rollback().await.map_err(failed)?;
                    return Ok(SumsRun::Superseded);
                }
                Err(not_locked) if waited_too_long(&not_locked) => {
                    warn!(
                        comparison_id = kept.comparison_id,
                        summed_until = %kept.summed_until,
                        "The whole ledger was summed again, and the result was not written because a comparison of the bank balance held its lock for too long; the sums are verified again at the next look"
                    );
                    transaction.rollback().await.map_err(failed)?;
                    return Ok(SumsRun::ComparisonRuns);
                }
                Err(not_locked) => return Err(failed(not_locked)),
            }
            let state = SumsState::counted_again(&kept.sums(), &summed_again.sums());
            if state == SumsState::SumMismatch {
                error!(
                    comparison_id = kept.comparison_id,
                    summed_until = %kept.summed_until,
                    kept = ?kept.sums(),
                    summed_again = ?summed_again.sums(),
                    entries = summed_again.entries,
                    lines = summed_again.lines,
                    "The sums a comparison of the bank balance kept are not what the whole ledger sums to"
                );
            } else {
                info!(
                    comparison_id = kept.comparison_id,
                    summed_until = %kept.summed_until,
                    entries = summed_again.entries,
                    lines = summed_again.lines,
                    "Verified the sums a comparison of the bank balance kept against the whole ledger"
                );
            }
            record(&mut *transaction, &kept, state, Some(&summed_again), None).await?;
            transaction.commit().await.map_err(failed)?;
            Ok(SumsRun::Ended(state))
        }
        Err(failure) => {
            jaypay_common::database::noted(&failure);
            error!(
                comparison_id = kept.comparison_id,
                summed_until = %kept.summed_until,
                error = %failure,
                "The whole ledger was not summed again, so the sums a comparison of the bank balance kept are not verified"
            );
            if let Err(not_rolled_back) = transaction.rollback().await {
                failed(not_rolled_back);
            }
            let mut transaction = database.begin().await.map_err(failed)?;
            let reason: String = failure.to_string().chars().take(LONGEST_FAILURE).collect();
            let fence = lock_of_the_comparison(
                &mut transaction,
                waits_for_a_comparison_for_at_most,
                at_most,
            )
            .await;
            match fence {
                Ok(Fence::Ours) => {}
                Ok(Fence::Superseded) => {
                    transaction.rollback().await.map_err(failed)?;
                    return Ok(SumsRun::Superseded);
                }
                Err(not_locked) if waited_too_long(&not_locked) => {
                    warn!(
                        comparison_id = kept.comparison_id,
                        "The failure of a verification of the sums was not written because a comparison of the bank balance held its lock for too long; the sums are verified again at the next look"
                    );
                    transaction.rollback().await.map_err(failed)?;
                    return Ok(SumsRun::ComparisonRuns);
                }
                Err(not_locked) => return Err(failed(not_locked)),
            }
            record(
                &mut *transaction,
                &kept,
                SumsState::VerificationFailed,
                None,
                Some(&reason),
            )
            .await?;
            transaction.commit().await.map_err(failed)?;
            Ok(SumsRun::Ended(SumsState::VerificationFailed))
        }
    }
}
