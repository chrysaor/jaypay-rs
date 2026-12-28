use std::collections::{BTreeMap, BTreeSet};

use sqlx::{FromRow, Postgres, Transaction};
use time::OffsetDateTime;
use tracing::{error, warn};

use super::{
    ASKS_FAILED_AND_THE_LEDGER_IS_SILENT, FINDINGS_LOGGED_AT_ONCE, LedgerPass, Looked, Pass, Phase,
    Stepped, refunds::numbers_of,
};
use crate::{
    adapter::ledger::{ENTRIES_READ_AT_ONCE, EntriesRead, EntryRead, NotWalked, Walk},
    domain::{
        ledger_check::{Finding, cut, payment_of},
        refund_check::RefundNamed,
    },
};

const ASKS_FAILED_BEFORE_THE_LEDGER_IS_ASKED_ABOUT_PAYMENTS: i16 =
    ASKS_FAILED_AND_THE_LEDGER_IS_SILENT - 1;
const OF_ANOTHER_LEDGER: &str =
    "the incarnation of the ledger is not the one its place was told with";
const NO_PAYMENT_CAN_HAVE_IT: &str =
    "no payment, because payment-service gives no debit this key, so the entry names none";
const NO_REFUND_CAN_HAVE_IT: &str =
    "no refund, because payment-service gives no refund this key, so the entry names none";
const NO_PAYOUT_CAN_HAVE_IT: &str =
    "no payment, because the ledger gives no payout this key, so the entry names none";

const THERE_IS_A_PAYMENT: &str = "SELECT payment_id FROM payment WHERE payment_id = ANY($1)";

const THESE_REFUNDS: &str = "SELECT payment_id, refund_id FROM refund WHERE refund_id = ANY($1)";

const ENTRY_TO_ASK_FOR: &str = "SELECT finding_id, entry_key, posting_xid, kind, payment_service FROM payment_ledger_finding \
     WHERE cleared_at IS NULL AND entry_key IS NOT NULL AND payment_id IS NULL AND last_pass_id < $1 AND finding_id > $2 \
     ORDER BY finding_id LIMIT 1";

const SEEN_ENTRIES: &str = "INSERT INTO payment_ledger_finding \
     (entry_key, posting_xid, kind, first_pass_id, last_pass_id, payment_service, ledger) \
     SELECT shown.entry_key, shown.posting_xid, shown.kind, $1, $1, shown.payment_service, shown.ledger \
     FROM unnest($2::text[], $3::text[], $4::text[], $5::text[], $6::text[]) \
         AS shown (kind, payment_service, entry_key, posting_xid, ledger) \
     ON CONFLICT (entry_key) WHERE cleared_at IS NULL AND entry_key IS NOT NULL DO UPDATE SET \
         passes_seen = payment_ledger_finding.passes_seen \
             + (payment_ledger_finding.last_pass_id < EXCLUDED.last_pass_id)::int, \
         last_pass_id = EXCLUDED.last_pass_id, last_seen_at = now(), \
         posting_xid = EXCLUDED.posting_xid, ledger = EXCLUDED.ledger \
     RETURNING entry_key, kind, (xmax = 0) AS first_seen";

const CLEAR_AN_ENTRY_THE_LEDGER_NO_LONGER_HAS: &str = "UPDATE payment_ledger_finding SET cleared_pass_id = $1, cleared_at = now() \
     WHERE finding_id = $2 AND cleared_at IS NULL";

const DEBITED_LATE: &str = "INSERT INTO payment_ledger_late_debit (payment_id) \
     SELECT unnest($1::bigint[]) ON CONFLICT DO NOTHING";

const REFUNDED_LATE: &str = "INSERT INTO payment_ledger_late_refund (payment_id, refund_id) \
     SELECT * FROM unnest($1::bigint[], $2::bigint[]) ON CONFLICT DO NOTHING";

const PAID_OUT_LATE: &str = "INSERT INTO payment_ledger_late_payout AS late (payment_id, returned_at) \
     SELECT * FROM unnest($1::bigint[], $2::timestamptz[]) \
     ON CONFLICT (payment_id) DO UPDATE SET returned_at = EXCLUDED.returned_at \
         WHERE EXCLUDED.returned_at IS NOT NULL";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Payments,
    Refunds,
    Payouts,
}

impl Flow {
    fn of(kept: &EntryKept) -> Self {
        if kept.kind == Finding::RefundEntryWithoutARefund.name() {
            Self::Refunds
        } else if kept.payment_service == NO_PAYOUT_CAN_HAVE_IT {
            Self::Payouts
        } else {
            Self::Payments
        }
    }

    fn finding(self) -> Finding {
        match self {
            Self::Payments | Self::Payouts => Finding::DebitWithoutAPayment,
            Self::Refunds => Finding::RefundEntryWithoutARefund,
        }
    }

    fn nobody_can_have_it(self) -> &'static str {
        match self {
            Self::Payments => NO_PAYMENT_CAN_HAVE_IT,
            Self::Refunds => NO_REFUND_CAN_HAVE_IT,
            Self::Payouts => NO_PAYOUT_CAN_HAVE_IT,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Walked {
    pub(super) entries_read: i64,
    pub(super) payment_entries: i64,
    pub(super) refund_entries: i64,
    pub(super) entries_not_asked: i64,
    pub(super) some_have_no_transaction_id: bool,
    of_nobody: Vec<(Flow, EntryRead)>,
    debited_late: Vec<i64>,
    refunded_late: Vec<RefundNamed>,
    paid_out_late: BTreeMap<i64, Option<OffsetDateTime>>,
    gone: Option<i64>,
}

#[derive(Debug, FromRow)]
pub(super) struct EntryWritten {
    entry_key: String,
    kind: String,
    first_seen: bool,
}

#[derive(FromRow)]
struct EntryKept {
    finding_id: i64,
    entry_key: String,
    posting_xid: String,
    kind: String,
    payment_service: String,
}

impl Walked {
    pub(super) async fn write(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        pass_id: i64,
    ) -> Result<Vec<EntryWritten>, sqlx::Error> {
        let mut written = Vec::new();
        if !self.of_nobody.is_empty() {
            let flow = |field: fn(Flow) -> &'static str| -> Vec<&'static str> {
                self.of_nobody
                    .iter()
                    .map(|(flow, _)| field(*flow))
                    .collect()
            };
            let of = |field: fn(&EntryRead) -> String| -> Vec<String> {
                self.of_nobody
                    .iter()
                    .map(|(_, entry)| field(entry))
                    .collect()
            };
            written = sqlx::query_as(SEEN_ENTRIES)
                .bind(pass_id)
                .bind(flow(|flow| flow.finding().name()))
                .bind(flow(Flow::nobody_can_have_it))
                .bind(of(|entry| entry.key.clone()))
                .bind(of(|entry| entry.posting_xid.to_string()))
                .bind(of(|entry| entry.shown.clone()))
                .fetch_all(&mut **transaction)
                .await?;
        }
        if !self.debited_late.is_empty() {
            sqlx::query(DEBITED_LATE)
                .bind(&self.debited_late)
                .execute(&mut **transaction)
                .await?;
        }
        if !self.refunded_late.is_empty() {
            let (payment_ids, refund_ids) = numbers_of(&self.refunded_late);
            sqlx::query(REFUNDED_LATE)
                .bind(payment_ids)
                .bind(refund_ids)
                .execute(&mut **transaction)
                .await?;
        }
        if !self.paid_out_late.is_empty() {
            let (payment_ids, returned_at): (Vec<i64>, Vec<Option<OffsetDateTime>>) =
                self.paid_out_late.iter().unzip();
            sqlx::query(PAID_OUT_LATE)
                .bind(payment_ids)
                .bind(returned_at)
                .execute(&mut **transaction)
                .await?;
        }
        if let Some(finding_id) = self.gone {
            sqlx::query(CLEAR_AN_ENTRY_THE_LEDGER_NO_LONGER_HAS)
                .bind(pass_id)
                .bind(finding_id)
                .execute(&mut **transaction)
                .await?;
        }
        Ok(written)
    }
}

pub(super) fn log_entries(pass_id: i64, written: &[EntryWritten]) {
    let first_seen: Vec<&EntryWritten> = written
        .iter()
        .filter(|written| written.first_seen)
        .collect();
    let (named, others) = first_seen.split_at(first_seen.len().min(FINDINGS_LOGGED_AT_ONCE));
    for EntryWritten {
        entry_key, kind, ..
    } in named
    {
        error!(
            pass_id,
            entry_key,
            kind,
            "The journal has an entry of a payment, a refund or a payout under a key that none has"
        );
    }
    if !others.is_empty() {
        error!(
            pass_id,
            others = others.len(),
            "More entries of no payment and no refund were found for the first time in the same step and are in payment_ledger_finding"
        );
    }
}

impl Pass {
    fn has_a_place(&self) -> bool {
        self.walk_from.is_some() || self.walk_until.is_some()
    }

    fn is_of_another_ledger(&self, incarnation: Option<&String>) -> bool {
        self.has_a_place() && self.ledger_incarnation.as_ref() != incarnation
    }

    fn without_its_place(&self, why: String) -> Self {
        let had_a_place = self.has_a_place();
        let walks_again = had_a_place && !self.ledger_went_back;
        let agreed_with_this_ledger = |to: i64| if had_a_place { 0 } else { to };
        Self {
            phase: if walks_again {
                Phase::Walking
            } else {
                Phase::LookingBack
            },
            compare_from: agreed_with_this_ledger(self.compare_from),
            compared_to: agreed_with_this_ledger(self.compared_to),
            refund_compare_from: agreed_with_this_ledger(self.refund_compare_from),
            refund_compared_to: agreed_with_this_ledger(self.refund_compared_to),
            looked_after: 0,
            looked_after_payment: 0,
            asks_failed: 0,
            walk_from: None,
            walk_until: None,
            walk_after: None,
            entry_asked_after: None,
            ledger_incarnation: None,
            walked: false,
            walk_stopped_by: (!walks_again).then(|| cut(why)),
            ledger_went_back: true,
            ..self.clone()
        }
    }

    fn walked_past(&self, page: &EntriesRead) -> Self {
        let next = Self {
            walk_until: Some(page.until.clone()),
            walk_after: page.next.clone(),
            ledger_incarnation: page.incarnation.clone(),
            asks_failed: 0,
            ..self.clone()
        };
        if page.next.is_some() {
            return next;
        }
        let compares_everything = self.walk_from.is_none();
        let from = |from: i64| if compares_everything { 0 } else { from };
        Self {
            phase: Phase::LookingAtEntries,
            walked: true,
            compare_from: from(self.compare_from),
            compared_to: from(self.compared_to),
            refund_compare_from: from(self.refund_compare_from),
            refund_compared_to: from(self.refund_compared_to),
            looked_after: 0,
            looked_after_payment: 0,
            ..next
        }
    }

    fn compares_later(&self, payment_id: i64) -> bool {
        self.walk_from.is_none() || payment_id > self.compare_from
    }

    fn compares_the_refund_later(&self, refund_id: i64) -> bool {
        self.walk_from.is_none() || refund_id > self.refund_compare_from
    }
}

impl LedgerPass {
    pub(super) async fn walk(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let asked = Walk {
            after: pass.walk_after.as_deref().or(pass.walk_from.as_deref()),
            until: pass.walk_until.as_deref(),
            size: (ENTRIES_READ_AT_ONCE >> pass.asks_failed).max(1),
        };
        let page = match self.ledger.entries_after(&asked).await {
            Ok(page) if pass.is_of_another_ledger(page.incarnation.as_ref()) => {
                return self
                    .give_up_the_place(pass, OF_ANOTHER_LEDGER.to_owned())
                    .await;
            }
            Ok(page) => page,
            Err(why @ NotWalked::WentBack) => {
                return self.give_up_the_place(pass, why.to_string()).await;
            }
            Err(why @ NotWalked::Wrong(_)) => {
                return self.stop_the_walk(pass, why.to_string()).await;
            }
            Err(why @ NotWalked::NotAnswered(_)) => {
                return self.walk_not_answered(pass, why.to_string()).await;
            }
        };
        let walked = self.sorted(pass, &page).await?;
        self.commit(
            &pass.walked_past(&page),
            &Looked {
                walked,
                ..Looked::default()
            },
        )
        .await
    }

    async fn sorted(&self, pass: &Pass, page: &EntriesRead) -> Result<Walked, sqlx::Error> {
        let counted = |many: usize| i64::try_from(many).unwrap_or(i64::MAX);
        let mut named = BTreeSet::new();
        let mut refunds = BTreeSet::new();
        let mut of_nobody = Vec::new();
        for entry in &page.of_payments {
            match payment_of(&entry.key) {
                Some(payment_id) => _ = named.insert(payment_id),
                None => of_nobody.push((Flow::Payments, entry.clone())),
            }
        }
        for entry in &page.of_refunds {
            match RefundNamed::by(&entry.key) {
                Some(refund) => _ = refunds.insert(refund),
                None => of_nobody.push((Flow::Refunds, entry.clone())),
            }
        }
        let mut paid_out: BTreeMap<i64, Option<OffsetDateTime>> = BTreeMap::new();
        for told in page.of_payouts.iter().flatten() {
            match told.payment_id {
                Some(payment_id) => {
                    let returned_at = paid_out.entry(payment_id).or_default();
                    if told.is_a_return() {
                        *returned_at = Some(told.recorded_at);
                    }
                }
                None if of_nobody
                    .iter()
                    .any(|(_, entry)| entry.key == told.entry.key) => {}
                None => of_nobody.push((Flow::Payouts, told.entry.clone())),
            }
        }
        let named: Vec<i64> = named.into_iter().collect();
        let paid: BTreeSet<i64> = if named.is_empty() {
            BTreeSet::new()
        } else {
            sqlx::query_scalar::<_, i64>(THERE_IS_A_PAYMENT)
                .bind(&named)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect()
        };
        let made: BTreeSet<RefundNamed> = if refunds.is_empty() {
            BTreeSet::new()
        } else {
            let ids: Vec<i64> = refunds.iter().map(|refund| refund.refund_id).collect();
            sqlx::query_as::<_, (i64, i64)>(THESE_REFUNDS)
                .bind(ids)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|(payment_id, refund_id)| RefundNamed {
                    payment_id,
                    refund_id,
                })
                .collect()
        };
        Ok(Walked {
            entries_read: counted(page.read),
            payment_entries: counted(page.of_payments.len()),
            refund_entries: counted(page.of_refunds.len()),
            some_have_no_transaction_id: page.some_have_no_transaction_id,
            of_nobody,
            debited_late: named
                .into_iter()
                .filter(|id| !(paid.contains(id) && pass.compares_later(*id)))
                .collect(),
            refunded_late: refunds
                .into_iter()
                .filter(|refund| {
                    !(made.contains(refund) && pass.compares_the_refund_later(refund.refund_id))
                })
                .collect(),
            paid_out_late: paid_out,
            ..Walked::default()
        })
    }

    async fn walk_not_answered(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        if pass.asks_failed < ASKS_FAILED_BEFORE_THE_LEDGER_IS_ASKED_ABOUT_PAYMENTS {
            return self.ask_for_half(pass).await;
        }
        if self.was_asked_to_stop(pass).await? {
            return self.end(pass, true).await;
        }
        if self.the_ledger_answers().await {
            self.stop_the_walk(pass, why).await
        } else {
            self.wait_for_the_ledger(pass, why).await
        }
    }

    async fn stop_the_walk(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let stopped = Pass {
            phase: Phase::LookingBack,
            looked_after: 0,
            looked_after_payment: 0,
            asks_failed: 0,
            walk_stopped_by: Some(cut(why.clone())),
            ..pass.clone()
        };
        let stepped = self.commit(&stopped, &Looked::default()).await?;
        if stepped != Stepped::Lost {
            warn!(
                pass_id = pass.pass_id,
                why,
                "The walk of the new entries stopped, so the pass over the payments ends INCOMPLETE and the next one walks from the same place"
            );
        }
        Ok(stepped)
    }

    async fn give_up_the_place(&self, pass: &Pass, why: String) -> Result<Stepped, sqlx::Error> {
        let stepped = self
            .commit(&pass.without_its_place(why.clone()), &Looked::default())
            .await?;
        if stepped != Stepped::Lost {
            error!(
                pass_id = pass.pass_id,
                why,
                had_a_place = pass.has_a_place(),
                "The ledger went back, so a place in its journal is given up for good and the payments and refunds are walked and compared from the start"
            );
        }
        Ok(stepped)
    }

    pub(super) async fn ask_for_an_entry(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        let kept: Option<EntryKept> = sqlx::query_as(ENTRY_TO_ASK_FOR)
            .bind(pass.pass_id)
            .bind(pass.looked_after)
            .fetch_optional(&self.pool)
            .await?;
        let Some(kept) = kept else {
            return self.next_phase(pass).await;
        };
        let number = |id: &str| id.parse::<u64>().ok();
        let bound = pass.walk_until.as_deref().and_then(number);
        let posted = number(&kept.posting_xid).filter(|posted| Some(*posted) < bound);
        let asked = match posted {
            Some(posted) => {
                self.ledger
                    .entry(&kept.entry_key, posted, pass.entry_asked_after.as_deref())
                    .await
            }
            None => Err(NotWalked::Wrong(format!(
                "the ledger did not get to the transaction {} again",
                kept.posting_xid
            ))),
        };
        let mut walked = Walked::default();
        match asked {
            Ok(told) if pass.is_of_another_ledger(told.incarnation.as_ref()) => {
                return self
                    .give_up_the_place(pass, OF_ANOTHER_LEDGER.to_owned())
                    .await;
            }
            Ok(told) => match (told.entry, told.next) {
                (Some(entry), _) => walked.of_nobody.push((Flow::of(&kept), entry)),
                (None, _) if told.of_the_payout_of.is_some() => {
                    walked
                        .paid_out_late
                        .extend(told.of_the_payout_of.map(|payment_id| (payment_id, None)));
                    walked.gone = Some(kept.finding_id);
                }
                (None, None) if Flow::of(&kept) == Flow::Payouts && !told.tells_the_payouts => {
                    warn!(
                        pass_id = pass.pass_id,
                        entry_key = kept.entry_key,
                        "The ledger tells no entries of payouts, so an entry of a payout that names no payment could not be asked for again and its finding stays open"
                    );
                    walked.entries_not_asked = 1;
                }
                (None, None) => walked.gone = Some(kept.finding_id),
                (None, next) => {
                    let goes_on = Pass {
                        asks_failed: 0,
                        entry_asked_after: next,
                        ..pass.clone()
                    };
                    return self.commit(&goes_on, &Looked::default()).await;
                }
            },
            Err(why @ NotWalked::WentBack) => {
                return self.give_up_the_place(pass, why.to_string()).await;
            }
            Err(why) => {
                if matches!(why, NotWalked::NotAnswered(_)) {
                    if self.was_asked_to_stop(pass).await? {
                        return self.end(pass, true).await;
                    }
                    if !self.the_ledger_answers().await {
                        return self.wait_for_the_ledger(pass, why.to_string()).await;
                    }
                }
                warn!(
                    pass_id = pass.pass_id,
                    entry_key = kept.entry_key,
                    %why,
                    "An entry of no payment and no refund could not be asked for again, so its finding stays open"
                );
                walked.entries_not_asked = 1;
            }
        }
        let next = Pass {
            asks_failed: 0,
            entry_asked_after: None,
            ..pass.past(kept.finding_id)
        };
        self.commit(
            &next,
            &Looked {
                walked,
                ..Looked::default()
            },
        )
        .await
    }
}
