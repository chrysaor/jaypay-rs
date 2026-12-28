use std::collections::BTreeSet;

use sqlx::FromRow;
use time::{Date, OffsetDateTime};
use tokio::time::Instant;
use tracing::{info, warn};

use super::{CashPass, Lease, Matching, ReadAgain, Start, lock_day};
use crate::{
    adapter::cash_allocation::{Evidence, Recorded, allocate},
    domain::{
        CURRENCY,
        cash_match::{Expected, Problem, match_request},
        payout_batch::BatchStep,
        statement::{Verified, intake::Incomplete},
    },
};

const WITHOUT_A_LOOP_OVER_BOTH_SIDES: &str = "SET LOCAL enable_nestloop = off";

const GROUPS: &str = "SELECT request_id, min(bank.statement_day) AS first_day, \
       array_agg(DISTINCT bank.statement_day) AS days, array_agg(DISTINCT (bank.item_id, bank.statement_revision)) AS bank_items, \
       array_agg(DISTINCT ledger.item_id) AS ledger_items, min(ledger.entry_key) AS entry_key, \
       min(ledger.line_id) AS line_id, min(ledger.amount) AS amount, min(ledger.occurred_at) AS occurred_at \
     FROM cash_item bank JOIN cash_item ledger USING (request_id) \
     WHERE bank.account = $1 AND bank.currency = $2 AND bank.side = 'BANK' \
       AND ledger.account = $1 AND ledger.currency = $2 AND ledger.side = 'LEDGER' \
       AND bank.closed_at IS NULL AND bank.request_id IS NOT NULL \
       AND ledger.closed_at IS NULL AND ledger.request_id IS NOT NULL \
       AND (bank.detail IS NULL OR bank.detail NOT IN ('ALLOCATED_LINE_CHANGED', 'ALLOCATED_LINE_WITHDRAWN')) \
     GROUP BY request_id \
     HAVING (bool_or(bank.judged_at IS NULL) OR bool_or(ledger.judged_at IS NULL)) \
       AND min(bank.statement_day) >= $3 AND NOT bool_or(bank.statement_day = ANY($4)) \
     ORDER BY first_day, request_id LIMIT $5";

const JUDGE: &str = "UPDATE cash_item SET state = $2, detail = $3, judged_at = now() \
     WHERE closed_at IS NULL AND request_id = $4 AND item_id IN (SELECT item_id FROM cash_item \
       WHERE item_id = ANY($1) ORDER BY item_id FOR UPDATE) \
       AND (side = 'LEDGER' OR (item_id, statement_revision) IN \
         (SELECT * FROM unnest($5::bigint[], $6::integer[]))) \
       AND NOT EXISTS (SELECT 1 FROM cash_statement_pin pin \
         WHERE pin.account = cash_item.account AND pin.currency = cash_item.currency \
           AND pin.statement_day = cash_item.statement_day AND pin.revision > cash_item.statement_revision)";

#[derive(FromRow)]
pub(super) struct Group {
    pub(super) request_id: String,
    first_day: Date,
    days: Vec<Date>,
    bank_items: Vec<(i64, i32)>,
    pub(super) ledger_items: Vec<i64>,
    pub(super) entry_key: String,
    line_id: i64,
    amount: i64,
    occurred_at: OffsetDateTime,
}

impl Group {
    fn may_match(&self) -> bool {
        self.bank_items.len() == 1
            && (self.ledger_items.len() == 1 || BatchStep::that_posted(&self.entry_key).is_some())
    }

    pub(super) fn its_one_entry(&self, account: &str) -> Expected {
        Expected {
            movement: self.entry_key.clone(),
            account: account.to_owned(),
            currency: CURRENCY.to_owned(),
            request_id: self.request_id.clone(),
            line_id: self.line_id,
            entry_key: self.entry_key.clone(),
            amount: self.amount,
        }
    }

    fn items(&self) -> Vec<i64> {
        let bank = self.bank_items.iter().map(|(item, _)| *item);
        bank.chain(self.ledger_items.iter().copied()).collect()
    }
}

#[derive(Clone, Copy)]
struct Judgement {
    state: &'static str,
    detail: Option<&'static str>,
}

const SEVERAL_CANDIDATES: Judgement = Judgement {
    state: "AMBIGUOUS",
    detail: Some("SEVERAL_CANDIDATES"),
};

const ALLOCATION_CONFLICT: Judgement = Judgement {
    state: "AMBIGUOUS",
    detail: Some("ALLOCATION_CONFLICT"),
};

impl From<Problem> for Judgement {
    fn from(problem: Problem) -> Self {
        let state = match problem {
            Problem::Ambiguous => return SEVERAL_CANDIDATES,
            Problem::AmountMismatch => "AMOUNT_MISMATCH",
            Problem::Unmatched => "UNMATCHED",
            Problem::SourceIncomplete => "SOURCE_INCOMPLETE",
        };
        Self {
            state,
            detail: None,
        }
    }
}

enum Paired {
    Matched,
    Judged,
    Overtaken,
    LeaseLost,
}

impl CashPass {
    pub(super) async fn pairs_matched(
        &self,
        lease: Lease,
        start: &Start,
        not_in_force: &BTreeSet<Date>,
        left_some: &mut bool,
    ) -> Result<Matching, sqlx::Error> {
        let not_in_force: Vec<Date> = not_in_force.iter().copied().collect();
        let mut from = Date::MIN;
        let mut left = self.timing.most_pairs_of_a_look;
        let mut first_stop: Option<(Incomplete, Date)> = None;
        while left > 0 {
            if !self.renewed(lease).await? {
                return Ok(Matching::LeaseLost);
            }
            let mut groups = self.groups(start, from, &not_in_force, left).await?;
            let Some(day) = groups.first().map(|group| group.first_day) else {
                break;
            };
            groups.retain(|group| group.first_day == day);
            let of_the_day = groups.len();
            match self.day_paired(lease, start, day, &groups).await? {
                Matching::Done => left = left.saturating_sub(of_the_day),
                Matching::Stopped(Incomplete::BankingDidNotAnswer, day) => {
                    first_stop.get_or_insert((Incomplete::BankingDidNotAnswer, day));
                    break;
                }
                Matching::Stopped(reason, day) => {
                    first_stop.get_or_insert((reason, day));
                }
                stopped => return Ok(stopped),
            }
            let Some(next) = day.next_day() else {
                break;
            };
            from = next;
        }
        *left_some |= left == 0;
        Ok(first_stop.map_or(Matching::Done, |(reason, day)| {
            Matching::Stopped(reason, day)
        }))
    }

    async fn groups(
        &self,
        start: &Start,
        from: Date,
        not_in_force: &[Date],
        most: usize,
    ) -> Result<Vec<Group>, sqlx::Error> {
        let from = from.max(start.issue.day);
        self.within(async {
            let mut transaction = self.pool.begin().await?;
            sqlx::query(WITHOUT_A_LOOP_OVER_BOTH_SIDES)
                .execute(&mut *transaction)
                .await?;
            sqlx::query_as(GROUPS)
                .bind(&start.account)
                .bind(CURRENCY)
                .bind(from)
                .bind(not_in_force)
                .bind(i64::try_from(most).unwrap_or(i64::MAX))
                .fetch_all(&mut *transaction)
                .await
        })
        .await
    }

    async fn day_paired(
        &self,
        lease: Lease,
        start: &Start,
        day: Date,
        groups: &[Group],
    ) -> Result<Matching, sqlx::Error> {
        let mut renewed_at = Instant::now();
        let mut stopped = None;
        let mut kept = None;
        if groups.iter().any(Group::may_match) {
            let Some(issue) = self.kept_issue(start, day).await? else {
                return Ok(Matching::Stopped(Incomplete::ChainNotVerified, day));
            };
            match self.read_again(lease, start, &issue).await? {
                ReadAgain::Kept(statement) => kept = Some(statement),
                ReadAgain::Stopped(why) => stopped = Some(why),
                ReadAgain::LeaseLost => return Ok(Matching::LeaseLost),
            }
            if !self.renewed(lease).await? {
                return Ok(Matching::LeaseLost);
            }
            renewed_at = Instant::now();
        }
        let kept = kept.as_ref().and_then(|kept| {
            let verified = kept.verified()?;
            Some((verified, kept.expected.digest))
        });
        if kept.is_none() && stopped.is_none() && groups.iter().any(Group::may_match) {
            stopped = Some(Incomplete::ChainNotVerified);
        }
        let mut matched = 0;
        for group in groups {
            if renewed_at.elapsed() >= self.timing.a_step_takes_at_most {
                if !self.renewed(lease).await? {
                    return Ok(Matching::LeaseLost);
                }
                renewed_at = Instant::now();
            }
            let paired = match (kept, group.may_match()) {
                (_, false) => self.judged(lease, start, group, SEVERAL_CANDIDATES).await?,
                (Some(kept), true) => self.pair(lease, start, group, kept).await?,
                (None, true) => continue,
            };
            match paired {
                Paired::Matched => matched += 1,
                Paired::Judged => {}
                Paired::Overtaken => return Ok(Matching::Overtaken),
                Paired::LeaseLost => return Ok(Matching::LeaseLost),
            }
        }
        if matched > 0 {
            info!(%day, matched, "Matched lines of the bank to entries of the ledger by their request");
        }
        Ok(stopped.map_or(Matching::Done, |why| Matching::Stopped(why, day)))
    }

    async fn pair(
        &self,
        lease: Lease,
        start: &Start,
        group: &Group,
        (verified, digest): (Verified<'_>, [u8; 32]),
    ) -> Result<Paired, sqlx::Error> {
        let (expected, of_a_batch) = self.entries_of(start, group).await?;
        let allocation = match match_request(
            Some(verified),
            &group.request_id,
            &expected,
            of_a_batch.as_ref().map(|of_a_batch| &of_a_batch.batch),
        ) {
            Ok(allocation) => allocation,
            Err(problem) => return self.judged(lease, start, group, problem.into()).await,
        };
        let evidence = Evidence {
            digest,
            ledger_day: self
                .zone
                .day_of(group.occurred_at)
                .ok_or_else(|| sqlx::Error::Decode("a time without a day".into()))?,
            items: &group.items(),
            step: of_a_batch
                .as_ref()
                .map(|of_a_batch| (of_a_batch.id, of_a_batch.step)),
        };
        let recorded = self
            .within(async {
                match self.held(lease).await? {
                    Some(transaction) => allocate(transaction, &allocation, &evidence)
                        .await
                        .map(Some),
                    None => Ok(None),
                }
            })
            .await?;
        let Some(recorded) = recorded else {
            return Ok(Paired::LeaseLost);
        };
        match recorded {
            Recorded::Added => Ok(Paired::Matched),
            Recorded::Superseded => Ok(Paired::Overtaken),
            refused @ (Recorded::Replay
            | Recorded::Conflict
            | Recorded::PostingMismatch
            | Recorded::PayoutEvidenceMismatch) => {
                let judged = self
                    .judged(lease, start, group, ALLOCATION_CONFLICT)
                    .await?;
                if matches!(judged, Paired::Judged) {
                    warn!(request = %group.request_id, entry = %group.entry_key, ?refused, "An entry of the ledger and a line of the bank name the same request, and their match is refused");
                }
                Ok(judged)
            }
        }
    }

    async fn judged(
        &self,
        lease: Lease,
        start: &Start,
        group: &Group,
        Judgement { state, detail }: Judgement,
    ) -> Result<Paired, sqlx::Error> {
        let items = group.items();
        let (bank, revisions): (Vec<i64>, Vec<i32>) = group.bank_items.iter().copied().unzip();
        self.within(async {
            let Some(mut transaction) = self.held(lease).await? else {
                return Ok(Paired::LeaseLost);
            };
            for day in &group.days {
                lock_day(&mut transaction, &start.account, *day).await?;
            }
            let judged = sqlx::query(JUDGE)
                .bind(&items)
                .bind(state)
                .bind(detail)
                .bind(&group.request_id)
                .bind(&bank)
                .bind(&revisions)
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            if usize::try_from(judged).is_ok_and(|judged| judged == items.len()) {
                transaction.commit().await?;
                Ok(Paired::Judged)
            } else {
                Ok(Paired::Overtaken)
            }
        })
        .await
    }
}
