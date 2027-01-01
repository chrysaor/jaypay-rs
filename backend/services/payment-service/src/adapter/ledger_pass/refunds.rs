use std::collections::BTreeSet;

use sqlx::{FromRow, Postgres, Transaction};

use super::{
    Counts, Kind, LedgerPass, Looked, NOT_ASKED, Pass, Phase, SeenByTheStep, Shown, Stepped,
    lap::Lap,
};
use crate::{
    adapter::{
        ledger::{REFUNDS_ASKED_AT_ONCE, RefundsRead},
        refund_reads::{RefundLook, read_refunds_after, read_these_refunds},
    },
    domain::{
        ledger_check::{Found, cut},
        refund_check::{
            LARGEST_NUMBER_OF_A_REFUND, RefundKept, RefundNamed, RefundSeen, RefundVerdict,
            evidence_of_refund, judge_refund, over_the_payment,
        },
    },
};

const A_REFUND_NOBODY_HAS: RefundNamed = RefundNamed {
    payment_id: LARGEST_NUMBER_OF_A_REFUND,
    refund_id: LARGEST_NUMBER_OF_A_REFUND,
};

const KEPT_OPEN_OR_RECORDED_LATE: &str = "(SELECT refund_id, payment_id FROM payment_ledger_finding kept \
         WHERE cleared_at IS NULL AND (refund_id, payment_id) > ($1, $4) AND (refund_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM refund \
                 WHERE refund.refund_id = kept.refund_id AND refund.payment_id = kept.payment_id)) \
         GROUP BY refund_id, payment_id ORDER BY refund_id, payment_id LIMIT $3) \
     UNION (SELECT refund_id, payment_id FROM payment_ledger_late_refund late \
         WHERE (refund_id, payment_id) > ($1, $4) AND (refund_id <= $2 \
             OR NOT EXISTS (SELECT 1 FROM refund \
                 WHERE refund.refund_id = late.refund_id AND refund.payment_id = late.payment_id)) \
         ORDER BY refund_id, payment_id LIMIT $3) \
     UNION (SELECT first.refund_id, over.payment_id FROM payment_ledger_finding over \
         CROSS JOIN LATERAL (SELECT min(refund.refund_id) AS refund_id FROM refund \
             WHERE refund.payment_id = over.payment_id) first \
         WHERE over.cleared_at IS NULL AND over.kind = 'REFUNDS_OVER_THE_PAYMENT' \
             AND (first.refund_id, over.payment_id) > ($1, $4) AND first.refund_id <= $2 \
         ORDER BY first.refund_id, over.payment_id LIMIT $3) \
     ORDER BY refund_id, payment_id LIMIT $3";

const REFUNDS_LEFT_BY_THE_PASS: &str = "SELECT refund_id, payment_id FROM payment_ledger_finding \
     WHERE kind = 'REFUND_NOT_COMPARED' AND cleared_at IS NULL AND (refund_id, payment_id) > ($1, $4) AND last_pass_id = $2 \
     ORDER BY refund_id, payment_id LIMIT $3";

const REFUND_NO_LONGER_LATE: &str = "DELETE FROM payment_ledger_late_refund late \
     USING unnest($1::bigint[], $2::bigint[]) AS looked (payment_id, refund_id) \
     WHERE late.refund_id = looked.refund_id AND late.payment_id = looked.payment_id";

const CLEAR_WHAT_A_JUDGED_REFUND_NO_LONGER_SHOWS: &str = "UPDATE payment_ledger_finding kept SET cleared_pass_id = $1, cleared_at = now() \
     WHERE cleared_at IS NULL \
     AND ((refund_id = ANY($3) AND (payment_id, refund_id) IN (SELECT judged.payment_id, judged.refund_id \
             FROM unnest($2::bigint[], $3::bigint[]) AS judged (payment_id, refund_id))) \
         OR (payment_id = ANY($4) AND kind = 'REFUNDS_OVER_THE_PAYMENT')) \
     AND NOT EXISTS (SELECT 1 FROM unnest($5::bigint[], $6::bigint[], $7::text[]) \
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
    judged: Vec<RefundNamed>,
    looked_at: Vec<RefundNamed>,
    summed: BTreeSet<i64>,
}

impl RefundsLooked {
    fn of(first: &First) -> Self {
        Self {
            looked_at: first.iter().map(|(named, _)| *named).collect(),
            ..Self::default()
        }
    }

    fn matches(&mut self, named: RefundNamed) {
        self.counts.matches();
        self.judged.push(named);
    }

    fn is_open(&mut self, named: RefundNamed, shown: Shown) {
        self.counts.shows(Kind::RefundStillOpen);
        self.judged.push(named);
        self.shown.push(shown);
    }

    fn differs(&mut self, named: RefundNamed, found: Vec<Found>) {
        self.counts.differs();
        self.judged.push(named);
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
            ledger_merchant: None,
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
            RefundVerdict::Open => self.is_open(
                named,
                Shown {
                    payment_id: named.payment_id,
                    refund_id: Some(named.refund_id),
                    kind: Kind::RefundStillOpen,
                    payment_service: evidence_of_refund(before.as_ref()),
                    ledger: kept.evidence(),
                    ledger_merchant: None,
                },
            ),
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
        if !self.judged.is_empty() {
            let (payment_ids, refund_ids) = numbers_of(&self.judged);
            let summed: Vec<i64> = self.summed.iter().copied().collect();
            sqlx::query(CLEAR_WHAT_A_JUDGED_REFUND_NO_LONGER_SHOWS)
                .bind(pass_id)
                .bind(payment_ids)
                .bind(refund_ids)
                .bind(summed)
                .bind(&seen.payment_ids)
                .bind(&seen.refund_ids)
                .bind(&seen.kinds)
                .execute(&mut **transaction)
                .await?;
        }
        if !self.looked_at.is_empty() {
            let (payment_ids, refund_ids) = numbers_of(&self.looked_at);
            sqlx::query(REFUND_NO_LONGER_LATE)
                .bind(payment_ids)
                .bind(refund_ids)
                .execute(&mut **transaction)
                .await?;
        }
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

pub(super) fn numbers_of(refunds: &[RefundNamed]) -> (Vec<i64>, Vec<i64>) {
    refunds
        .iter()
        .map(|named| (named.payment_id, named.refund_id))
        .unzip()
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
            .refunds_kept(pass, KEPT_OPEN_OR_RECORDED_LATE, pass.refund_compare_from)
            .await?;
        self.look_at_refunds(pass, first, None).await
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
        self.look_at_refunds(pass, first, None).await
    }

    pub(super) async fn look_again_at_refunds(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let first = self
            .refunds_kept(pass, REFUNDS_LEFT_BY_THE_PASS, pass.pass_id)
            .await?;
        self.look_at_refunds(pass, first, None).await
    }

    async fn refunds_kept(
        &self,
        pass: &Pass,
        which: &'static str,
        within: i64,
    ) -> Result<First, sqlx::Error> {
        let at_once = pass.asks_at_once(REFUNDS_ASKED_AT_ONCE);
        let left: Vec<RefundLeft> = sqlx::query_as(which)
            .bind(pass.looked_after)
            .bind(within)
            .bind(i64::try_from(at_once).unwrap_or(i64::MAX))
            .bind(pass.looked_after_payment)
            .fetch_all(&self.pool)
            .await?;
        if left.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = left.iter().map(|left| left.refund_id).collect();
        let mut looks = read_these_refunds(&self.pool, &ids).await?;
        Ok(left
            .into_iter()
            .map(|left| {
                let named = RefundNamed {
                    payment_id: left.payment_id,
                    refund_id: left.refund_id,
                };
                (named, looks.remove(&named))
            })
            .collect())
    }

    pub(super) async fn look_at_refunds(
        &self,
        pass: &Pass,
        first: First,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let Some((last, _)) = first.last() else {
            return self.next_phase(pass).await;
        };
        let last = *last;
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
                        .refunds_not_answered(pass, first, why.to_string(), lap)
                        .await;
                }
            };
            let ids: Vec<i64> = asked.iter().map(|named| named.refund_id).collect();
            second = read_these_refunds(&self.pool, &ids).await?;
        }
        let mut refunds = RefundsLooked::of(&first);
        for (named, before) in first {
            let after = second.remove(&named);
            refunds.compares(named, before, &read, after);
        }
        self.commit_refunds(pass, (last, 0), refunds, lap).await
    }

    async fn refunds_not_answered(
        &self,
        pass: &Pass,
        first: First,
        why: String,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let [(alone, _)] = first[..] else {
            return self.ask_for_half(pass).await;
        };
        if self.was_asked_to_stop(pass).await? {
            return self.end(pass, true).await;
        }
        if !self.the_ledger_answers_about_refunds().await {
            return self.wait_for_the_ledger(pass, why).await;
        }
        let mut refunds = RefundsLooked::of(&first);
        for (named, look) in &first {
            let seen = match look {
                Some(Err(unreadable)) => unreadable.to_string(),
                Some(Ok(refund)) => evidence_of_refund(Some(refund)),
                None => evidence_of_refund(None),
            };
            refunds.not_compared(*named, seen, cut(why.clone()));
        }
        self.commit_refunds(pass, (alone, pass.asks_failed), refunds, lap)
            .await
    }

    async fn commit_refunds(
        &self,
        pass: &Pass,
        (last, asks_failed): (RefundNamed, i16),
        refunds: RefundsLooked,
        lap: Option<Lap>,
    ) -> Result<Stepped, sqlx::Error> {
        let asks_again = |next: Pass| Pass {
            asks_failed,
            ..next
        };
        let Some(lap) = lap else {
            let looked = Looked {
                refunds: refunds.counted_once_in(pass.phase),
                ..Looked::default()
            };
            return self
                .commit(&asks_again(pass.past_refund(last)), &looked)
                .await;
        };
        let read_again = Looked {
            refunds,
            lap: Some(lap.past_refund(last.refund_id)),
            ..Looked::default()
        };
        self.commit(&asks_again(pass.clone()), &read_again).await
    }

    async fn the_ledger_answers_about_refunds(&self) -> bool {
        self.ledger
            .refund_records(&[A_REFUND_NOBODY_HAS])
            .await
            .is_ok_and(|read| read.refunds.get(&A_REFUND_NOBODY_HAS) == Some(&RefundKept::Nothing))
    }
}
