use std::collections::BTreeSet;

use sqlx::{FromRow, Postgres, Transaction};

use super::{
    Counts, Kind, LedgerPass, Looked, NOT_ASKED, Pass, Phase, SeenByTheStep, Shown, Stepped,
};
use crate::{
    adapter::{
        ledger::{REFUNDS_ASKED_AT_ONCE, RefundsRead},
        refund_reads::{RefundLook, read_refunds_after, read_these_refunds},
    },
    domain::{
        ledger_check::{Found, cut},
        refund_check::{
            RefundKept, RefundNamed, RefundSeen, RefundVerdict, evidence_of_refund, judge_refund,
            over_the_payment,
        },
    },
};

const LARGEST_NUMBER_THE_LEDGER_TAKES: i64 = 999_999_999_999_999_999;
const A_REFUND_NOBODY_HAS: RefundNamed = RefundNamed {
    payment_id: LARGEST_NUMBER_THE_LEDGER_TAKES,
    refund_id: LARGEST_NUMBER_THE_LEDGER_TAKES,
};

const KEPT_OPEN_REFUNDS: &str = "(SELECT refund_id, payment_id FROM payment_ledger_finding kept \
         WHERE cleared_at IS NULL AND refund_id > $1 AND (refund_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM refund WHERE refund.refund_id = kept.refund_id)) \
         GROUP BY refund_id, payment_id ORDER BY refund_id LIMIT $3) \
     UNION (SELECT first.refund_id, over.payment_id FROM payment_ledger_finding over \
         CROSS JOIN LATERAL (SELECT min(refund.refund_id) AS refund_id FROM refund \
             WHERE refund.payment_id = over.payment_id) first \
         WHERE over.cleared_at IS NULL AND over.kind = 'REFUNDS_OVER_THE_PAYMENT' \
             AND first.refund_id > $1 AND first.refund_id <= $2 \
         ORDER BY first.refund_id LIMIT $3) \
     ORDER BY refund_id LIMIT $3";

const REFUNDS_LEFT_BY_THE_PASS: &str = "SELECT refund_id, payment_id FROM payment_ledger_finding \
     WHERE kind = 'REFUND_NOT_COMPARED' AND cleared_at IS NULL AND refund_id > $1 AND last_pass_id = $2 \
     ORDER BY refund_id LIMIT $3";

const CLEAR_WHAT_A_JUDGED_REFUND_NO_LONGER_SHOWS: &str = "UPDATE payment_ledger_finding kept SET cleared_pass_id = $1, cleared_at = now() \
     WHERE cleared_at IS NULL \
     AND (refund_id = ANY($2) OR (payment_id = ANY($3) AND kind = 'REFUNDS_OVER_THE_PAYMENT')) \
     AND NOT EXISTS (SELECT 1 FROM unnest($4::bigint[], $5::bigint[], $6::text[]) \
             AS shown (payment_id, refund_id, kind) \
         WHERE shown.payment_id = kept.payment_id AND shown.kind = kept.kind \
             AND shown.refund_id IS NOT DISTINCT FROM kept.refund_id)";

#[derive(FromRow)]
struct RefundLeft {
    refund_id: i64,
    payment_id: i64,
}

type First = Vec<(RefundNamed, Option<RefundLook>)>;

#[derive(Debug, Default)]
pub(super) struct RefundsLooked {
    pub(super) counts: Counts,
    pub(super) shown: Vec<Shown>,
    judged: Vec<i64>,
    summed: BTreeSet<i64>,
}

impl RefundsLooked {
    fn matches(&mut self, named: RefundNamed) {
        self.counts.matches();
        self.judged.push(named.refund_id);
    }

    fn is_open(&mut self, shown: Shown) {
        self.counts.shows(Kind::RefundStillOpen);
        self.judged.extend(shown.refund_id);
        self.shown.push(shown);
    }

    fn differs(&mut self, named: RefundNamed, found: Vec<Found>) {
        self.counts.differs();
        self.judged.push(named.refund_id);
        self.shown.extend(
            found
                .into_iter()
                .map(|found| Shown::found(named.payment_id, Some(named.refund_id), found)),
        );
    }

    fn not_compared(&mut self, named: RefundNamed, payment_service: String, ledger: String) {
        self.counts.shows(Kind::RefundNotCompared);
        self.shown.push(Shown {
            payment_id: named.payment_id,
            refund_id: Some(named.refund_id),
            kind: Kind::RefundNotCompared,
            payment_service,
            ledger,
        });
    }

    fn compares(
        &mut self,
        named: RefundNamed,
        before: Option<RefundLook>,
        read: &RefundsRead,
        after: Option<RefundLook>,
    ) {
        let Some(kept) = read.refunds.get(&named) else {
            let why = before
                .and_then(Result::err)
                .map_or_else(String::new, |why| why.to_string());
            return self.not_compared(named, why, NOT_ASKED.to_owned());
        };
        let (before, after) = match (before.transpose(), after.transpose()) {
            (Ok(before), Ok(after)) => (before, after),
            (Err(why), _) | (_, Err(why)) => {
                return self.not_compared(named, why.to_string(), kept.evidence());
            }
        };
        match judge_refund(before.as_ref(), kept, after.as_ref()) {
            RefundVerdict::Deferred => {
                return self.not_compared(
                    named,
                    format!(
                        "{} before the ledger was asked and {} after it",
                        as_it_stood(before.as_ref()),
                        as_it_stood(after.as_ref())
                    ),
                    kept.evidence(),
                );
            }
            RefundVerdict::Agrees => self.matches(named),
            RefundVerdict::Open => self.is_open(Shown {
                payment_id: named.payment_id,
                refund_id: Some(named.refund_id),
                kind: Kind::RefundStillOpen,
                payment_service: evidence_of_refund(before.as_ref()),
                ledger: kept.evidence(),
            }),
            RefundVerdict::Differs(found) => self.differs(named, found),
        }
        if let (Some(refund), Some(total)) = (before, read.payments.get(&named.payment_id))
            && self.summed.insert(named.payment_id)
        {
            self.shown.extend(
                over_the_payment(refund.payment, *total)
                    .map(|found| Shown::found(named.payment_id, None, found)),
            );
        }
    }

    pub(super) async fn clear(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        pass_id: i64,
        seen: &SeenByTheStep<'_>,
    ) -> Result<(), sqlx::Error> {
        if self.judged.is_empty() {
            return Ok(());
        }
        let summed: Vec<i64> = self.summed.iter().copied().collect();
        sqlx::query(CLEAR_WHAT_A_JUDGED_REFUND_NO_LONGER_SHOWS)
            .bind(pass_id)
            .bind(&self.judged)
            .bind(summed)
            .bind(&seen.payment_ids)
            .bind(&seen.refund_ids)
            .bind(&seen.kinds)
            .execute(&mut **transaction)
            .await?;
        Ok(())
    }

    fn counted_once_in(self, phase: Phase) -> Self {
        match phase {
            Phase::LookingAgainAtRefunds => Self {
                counts: self.counts.of_a_second_look(),
                ..self
            },
            _ => self,
        }
    }
}

fn as_it_stood(refund: Option<&RefundSeen>) -> String {
    refund.map_or_else(
        || evidence_of_refund(None),
        |refund| {
            format!(
                "{} at attempt {}",
                refund.evidence(),
                refund.ledger_attempts
            )
        },
    )
}

impl LedgerPass {
    pub(super) async fn look_back_at_refunds(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let first = self
            .refunds_kept(pass, KEPT_OPEN_REFUNDS, pass.refund_compare_from)
            .await?;
        self.look_at_refunds(pass, first).await
    }

    pub(super) async fn compare_refunds(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let first = read_refunds_after(
            &self.pool,
            pass.refund_compared_to,
            pass.refund_compare_until,
            pass.asks_at_once(REFUNDS_ASKED_AT_ONCE),
        )
        .await?
        .into_iter()
        .map(|(named, look)| (named, Some(look)))
        .collect();
        self.look_at_refunds(pass, first).await
    }

    pub(super) async fn look_again_at_refunds(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let first = self
            .refunds_kept(pass, REFUNDS_LEFT_BY_THE_PASS, pass.pass_id)
            .await?;
        self.look_at_refunds(pass, first).await
    }

    async fn refunds_kept(
        &self,
        pass: &Pass,
        which: &'static str,
        within: i64,
    ) -> Result<First, sqlx::Error> {
        let at_once = pass.asks_at_once(REFUNDS_ASKED_AT_ONCE);
        let mut left: Vec<RefundLeft> = sqlx::query_as(which)
            .bind(pass.looked_after)
            .bind(within)
            .bind(i64::try_from(at_once).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await?;
        left.dedup_by_key(|left| left.refund_id);
        if left.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = left.iter().map(|left| left.refund_id).collect();
        let mut looks = read_these_refunds(&self.pool, &ids).await?;
        Ok(left
            .into_iter()
            .map(|left| match looks.remove(&left.refund_id) {
                Some((named, look)) => (named, Some(look)),
                None => (
                    RefundNamed {
                        payment_id: left.payment_id,
                        refund_id: left.refund_id,
                    },
                    None,
                ),
            })
            .collect())
    }

    async fn look_at_refunds(&self, pass: &Pass, first: First) -> Result<Stepped, sqlx::Error> {
        let Some((last, _)) = first.last() else {
            return self.next_phase(pass).await;
        };
        let last = last.refund_id;
        let asked: Vec<RefundNamed> = first
            .iter()
            .filter(|(_, look)| !matches!(look, Some(Err(_))))
            .map(|(named, _)| *named)
            .collect();
        let (mut read, mut second) = Default::default();
        if !asked.is_empty() {
            read = match self.ledger.refund_records(&asked).await {
                Ok(read) => read,
                Err(why) => {
                    return self
                        .refunds_not_answered(pass, first, why.to_string())
                        .await;
                }
            };
            let ids: Vec<i64> = asked.iter().map(|named| named.refund_id).collect();
            second = read_these_refunds(&self.pool, &ids).await?;
        }
        let mut refunds = RefundsLooked::default();
        for (named, before) in first {
            let after = second.remove(&named.refund_id).map(|(_, look)| look);
            refunds.compares(named, before, &read, after);
        }
        let next = Pass {
            asks_failed: 0,
            ..pass.past(last)
        };
        self.commit_refunds(&next, refunds).await
    }

    async fn refunds_not_answered(
        &self,
        pass: &Pass,
        first: First,
        why: String,
    ) -> Result<Stepped, sqlx::Error> {
        let [(alone, look)] = &first[..] else {
            return self.ask_for_half(pass).await;
        };
        if !self.the_ledger_answers_about_refunds().await {
            return self.wait_for_the_ledger(pass, why).await;
        }
        let mut refunds = RefundsLooked::default();
        let seen = look.as_ref().and_then(|look| look.as_ref().ok());
        refunds.not_compared(*alone, evidence_of_refund(seen), cut(why));
        self.commit_refunds(&pass.past(alone.refund_id), refunds)
            .await
    }

    async fn commit_refunds(
        &self,
        next: &Pass,
        refunds: RefundsLooked,
    ) -> Result<Stepped, sqlx::Error> {
        self.commit(
            next,
            &Looked {
                refunds: refunds.counted_once_in(next.phase),
                ..Looked::default()
            },
        )
        .await
    }

    async fn the_ledger_answers_about_refunds(&self) -> bool {
        self.ledger
            .refund_records(&[A_REFUND_NOBODY_HAS])
            .await
            .is_ok_and(|read| read.refunds.get(&A_REFUND_NOBODY_HAS) == Some(&RefundKept::Nothing))
    }
}
