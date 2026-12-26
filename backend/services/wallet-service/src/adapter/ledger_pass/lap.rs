use std::collections::BTreeMap;

use sqlx::FromRow;
use tracing::{info, warn};

use super::{Counted, Evidence, Kept, LedgerPass, Moving, Pass, Stepped, log};
use crate::{
    adapter::{
        ledger::{ENTRIES_WALKED_AT_ONCE, Journal},
        top_up_reads::{own_among, read_by_the_lap},
    },
    domain::top_up_check::{Entry, Finding, Found},
};

pub(super) const GIVEN_UP_AS_THE_LEDGER_WENT_BACK: &str =
    "the ledger went back or is another ledger";

pub(super) const TO_BEGIN: &str = "SELECT (SELECT lap_id FROM top_up_ledger_lap WHERE ended_at IS NULL) AS open, \
         now() >= started_at + make_interval(secs => $2) AS too_old \
     FROM top_up_ledger_pass WHERE pass_id = $1";

pub(super) const BEGIN: &str = "INSERT INTO top_up_ledger_lap (after_the_ledger_went_back, top_ups_until) \
     SELECT $1, coalesce((SELECT max(request_id) FROM top_up), '') RETURNING lap_id";

pub(super) const READ_BY_THE_PASS: &str = concat!(
    "UPDATE top_up_ledger_pass SET lap_id = $2, lap_read_since = now() WHERE pass_id = $1 RETURNING ",
    leased!()
);

pub(super) const FOUND_BY_THE_LAP: &str = "INSERT INTO top_up_ledger_finding (request_id, kind, first_pass_id, last_pass_id, wallet_service, ledger) \
     SELECT found.request_id, 'ENTRY_WITHOUT_A_TOP_UP', $1, $1, found.wallet_service, found.ledger \
     FROM unnest($2::text[], $3::text[], $4::text[]) AS found (request_id, wallet_service, ledger) \
     ON CONFLICT (request_id, kind) WHERE cleared_at IS NULL DO NOTHING \
     RETURNING request_id, kind, true AS first_seen";

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Lap {
    pub(super) lap_id: i64,
    pub(super) top_ups_read_to: String,
    top_ups_until: String,
    pub(super) entries_read_to: Option<String>,
    pub(super) entries_until: Option<String>,
}

#[derive(Debug)]
pub(super) struct LapMoved {
    pub(super) from: Lap,
    pub(super) to: Lap,
    pub(super) ends: bool,
    pub(super) held_by: Option<String>,
}

impl Lap {
    fn moved_to(self, to: Self) -> LapMoved {
        LapMoved {
            from: self,
            to,
            ends: false,
            held_by: None,
        }
    }

    pub(super) fn past_top_up(self, last: String) -> LapMoved {
        let to = Self {
            top_ups_read_to: last,
            ..self.clone()
        };
        self.moved_to(to)
    }

    fn past_every_top_up(self) -> LapMoved {
        let until = self.top_ups_until.clone();
        self.past_top_up(until)
    }

    fn past_entries(self, until: Option<String>, next: Option<String>) -> LapMoved {
        let ends = next.is_none();
        let to = Self {
            entries_until: until,
            entries_read_to: next.or_else(|| self.entries_read_to.clone()),
            ..self.clone()
        };
        LapMoved {
            ends,
            ..self.moved_to(to)
        }
    }

    fn held_by(self, why: String) -> LapMoved {
        LapMoved {
            held_by: Some(why),
            ..self.clone().moved_to(self)
        }
    }

    fn has_read_every_top_up(&self) -> bool {
        self.top_ups_read_to == self.top_ups_until
    }
}

impl LedgerPass {
    pub(super) async fn begin_to_read_again(&self, pass: &Pass) -> Result<Stepped, sqlx::Error> {
        if self.timing.reads_again_for.is_zero() {
            return self.end(pass).await;
        }
        let (open, too_old): (Option<i64>, bool) = sqlx::query_as(TO_BEGIN)
            .bind(pass.pass_id)
            .bind(self.timing.reads_again_until_it_is.as_secs_f64())
            .fetch_one(&self.pool)
            .await?;
        if too_old {
            return self.end(pass).await;
        }
        let still_leased = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let mut transaction = self.pool.begin().await?;
        if self
            .moved(&mut transaction, &Moving::to(&still_leased))
            .await?
            .is_none()
        {
            return Ok(Stepped::Lost);
        }
        let lap_id = match open {
            Some(lap_id) => lap_id,
            None => {
                sqlx::query_scalar(BEGIN)
                    .bind(false)
                    .fetch_one(&mut *transaction)
                    .await?
            }
        };
        let reading: Pass = sqlx::query_as(READ_BY_THE_PASS)
            .bind(pass.pass_id)
            .bind(lap_id)
            .fetch_one(&mut *transaction)
            .await?;
        transaction.commit().await?;
        if open.is_none() {
            info!(
                pass_id = pass.pass_id,
                lap_id, "A lap over the old top-ups and the old entries of the ledger began"
            );
        }
        Ok(Stepped::Moved(reading))
    }

    pub(super) async fn read_again(
        &self,
        pass: &Pass,
        size: usize,
    ) -> Result<Stepped, sqlx::Error> {
        let read = read_by_the_lap(
            &self.pool,
            pass.pass_id,
            self.timing.reads_again_for,
            self.timing.reads_again_until_it_is,
            size,
        )
        .await?;
        if read.reads_no_more {
            return self.end(pass).await;
        }
        let lap = read.lap;
        if let Some((last, _)) = read.top_ups.last() {
            let last = last.clone();
            return self.compare(pass, read.top_ups, last, Some(lap)).await;
        }
        if !lap.has_read_every_top_up() {
            return self.lap_moves(pass, &lap.past_every_top_up()).await;
        }
        self.read_the_old_entries(pass, lap).await
    }

    async fn read_the_old_entries(&self, pass: &Pass, lap: Lap) -> Result<Stepped, sqlx::Error> {
        let asked = Journal {
            after: lap.entries_read_to.as_deref(),
            until: lap.entries_until.as_deref(),
            size: ENTRIES_WALKED_AT_ONCE,
        };
        let page = match self.ledger.old_entries(&asked).await {
            Ok(page) => page,
            Err(why) => return self.hold_the_lap(pass, lap, why.to_string()).await,
        };
        let mut shown: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for entry in &page.entries {
            shown
                .entry(entry.request_id.as_str())
                .or_default()
                .push(entry);
        }
        for entries in shown.values_mut() {
            entries.sort_by(|one, other| one.key.cmp(&other.key));
        }
        let ids: Vec<String> = shown.keys().map(|id| (*id).to_owned()).collect();
        let own = own_among(&self.pool, &ids).await?;
        let evidence: Evidence = shown
            .iter()
            .filter(|(id, _)| !own.contains(**id))
            .map(|(id, entries)| {
                (
                    ((*id).to_owned(), Finding::EntryWithoutATopUp),
                    Found::entries_without_a_top_up(entries),
                )
            })
            .collect();
        let counted = Counted {
            entries_walked: i64::try_from(page.read).unwrap_or(i64::MAX),
            entries_of_top_ups: i64::try_from(page.entries.len()).unwrap_or(i64::MAX),
            ..Counted::default()
        };
        let lap_id = lap.lap_id;
        let lap = lap.past_entries(page.until, page.next);
        let next = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let moving = Moving {
            watermark: Some(page.watermark),
            counted,
            lap: Some(&lap),
            ..Moving::to(&next)
        };
        let mut transaction = self.pool.begin().await?;
        let Some(moved) = self.moved(&mut transaction, &moving).await? else {
            return Ok(Stepped::Lost);
        };
        let (mut ids, mut wallet_service, mut ledger) = (Vec::new(), Vec::new(), Vec::new());
        for ((request_id, _), found) in &evidence {
            ids.push(request_id.as_str());
            wallet_service.push(found.wallet_service.as_str());
            ledger.push(found.ledger.as_str());
        }
        let kept: Vec<Kept> = sqlx::query_as(FOUND_BY_THE_LAP)
            .bind(pass.pass_id)
            .bind(ids)
            .bind(wallet_service)
            .bind(ledger)
            .fetch_all(&mut *transaction)
            .await?;
        transaction.commit().await?;
        log(pass.pass_id, &kept);
        if lap.ends {
            info!(
                pass_id = pass.pass_id,
                lap_id, "A lap over the old top-ups and the old entries of the ledger ended"
            );
        }
        Ok(Stepped::Moved(moved))
    }

    async fn lap_moves(&self, pass: &Pass, lap: &LapMoved) -> Result<Stepped, sqlx::Error> {
        let next = Pass {
            asks_failed: 0,
            ..pass.clone()
        };
        let moving = Moving {
            lap: Some(lap),
            ..Moving::to(&next)
        };
        self.commit(&moving, &Evidence::new(), &[]).await
    }

    pub(super) async fn hold_the_lap(
        &self,
        pass: &Pass,
        lap: Lap,
        why: String,
    ) -> Result<Stepped, sqlx::Error> {
        let lap_id = lap.lap_id;
        let held = match self.lap_moves(pass, &lap.held_by(why.clone())).await? {
            Stepped::Moved(held) => held,
            other => return Ok(other),
        };
        warn!(
            pass_id = pass.pass_id,
            lap_id,
            why,
            "The lap over the old top-ups and the old entries stays where it is, and the next pass reads from the same place"
        );
        self.end(&held).await
    }
}
