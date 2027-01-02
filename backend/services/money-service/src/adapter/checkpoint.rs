use std::sync::LazyLock;

use sqlx::{FromRow, PgConnection};
use time::{Date, OffsetDateTime};
use tracing::{error, info, warn};

use crate::{
    adapter::{
        bank_balance::{LEDGER_SINCE_THE_LAST_SUM, LedgerRow},
        checkpoint_state::{self, Moved, Stored},
        metrics::CheckpointCounts,
        revision,
        sum_verification::LEDGER_SUMMED_FROM_ITS_START,
    },
    domain::{
        BankSums, LedgerSide,
        checkpoint::{
            ALGORITHM_VERSION, Boundary, ChainState, Eligibility, Generation, GenerationSeen, Head,
            LedgerVector, Original, Overflow, Part, Parts, Plan, PostingXid, ShadowEvidence, Step,
            Tip,
        },
        repair::RepairState,
    },
};

const LONGEST_FAILURE: usize = 1000;
pub(super) const DAYS_COUNTED: i32 = 35;
pub(super) const LEGACY_WITH_SHADOW: &str = "LEGACY_WITH_SHADOW";
pub(super) const FINDINGS_KEPT_AT_ONCE: i64 = 1000;

const FINDINGS_KEPT: &str = "\
INSERT INTO bank_balance_integrity_finding (line_id, entry_key, line_posting_xid, entry_posting_xid, \
  account_type, amount, found_by, found_in_checkpoint_id, found_by_verification_id) \
SELECT line.line_id, line.entry_key, line.posting_xid, entry.posting_xid, line.account_type, line.amount, \
  $2, $3, $4 \
FROM ledger_line line JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
WHERE line.line_id = ANY($1) AND line.posting_xid IS DISTINCT FROM entry.posting_xid \
ON CONFLICT (line_id) DO NOTHING";

#[derive(Clone, Copy, Debug)]
pub(super) enum FoundBy {
    Step(Option<i64>),
    Verification(i64),
    Revision,
}

pub(super) async fn findings_kept(
    connection: &mut PgConnection,
    line_ids: &[i64],
    by: FoundBy,
) -> Result<u64, Failed> {
    if line_ids.is_empty() {
        return Ok(0);
    }
    let (name, checkpoint_id, verification_id) = match by {
        FoundBy::Step(checkpoint_id) => ("STEP", checkpoint_id, None),
        FoundBy::Verification(verification_id) => ("VERIFICATION", None, Some(verification_id)),
        FoundBy::Revision => ("REVISION", None, None),
    };
    Ok(sqlx::query(FINDINGS_KEPT)
        .bind(line_ids)
        .bind(name)
        .bind(checkpoint_id)
        .bind(verification_id)
        .execute(connection)
        .await?
        .rows_affected())
}

#[derive(Debug)]
pub(super) struct Failed(pub String);

impl From<sqlx::Error> for Failed {
    fn from(failure: sqlx::Error) -> Self {
        jaypay_common::database::noted(&failure);
        Self(failure.to_string())
    }
}

impl Failed {
    pub(super) fn reason(&self) -> String {
        self.0.chars().take(LONGEST_FAILURE).collect()
    }
}

const WRITER: &str = "\
SELECT state.generation_id, \
  generation.incarnation::text AS known_incarnation, \
  generation.system_identifier AS known_system_identifier, generation.timeline AS known_timeline, \
  (SELECT incarnation::text FROM payout_control) AS incarnation \
FROM bank_balance_checkpoint_state state \
LEFT JOIN bank_balance_generation generation ON generation.generation_id = state.generation_id";

#[derive(FromRow)]
struct WriterRow {
    generation_id: Option<i64>,
    known_incarnation: Option<String>,
    known_system_identifier: Option<String>,
    known_timeline: Option<i64>,
    incarnation: Option<String>,
}

struct Writer {
    generation_id: Option<i64>,
    observed: Option<Generation>,
    seen: GenerationSeen,
}

impl Writer {
    async fn read(connection: &mut PgConnection) -> Result<Self, Failed> {
        let row: WriterRow = sqlx::query_as(WRITER).fetch_one(&mut *connection).await?;
        let known = row.known_incarnation.map(|incarnation| Generation {
            incarnation,
            system_identifier: row.known_system_identifier,
            timeline: row.known_timeline,
        });
        let observed = match row.incarnation {
            Some(incarnation) => Some(generation_here(&mut *connection, incarnation).await?),
            None => None,
        };
        Ok(Self {
            generation_id: row.generation_id,
            seen: observed
                .as_ref()
                .map_or(GenerationSeen::Unreadable, |observed| {
                    observed.seen_against(known.as_ref())
                }),
            observed,
        })
    }
}

const CHAIN: &str = "\
SELECT state.generation_id, head.checkpoint_id, head.watermark::text AS watermark, head.cut_off, head.summed, \
  coalesce(head.root_checkpoint_id, head.checkpoint_id) AS root_checkpoint_id \
FROM bank_balance_checkpoint_state state \
LEFT JOIN bank_balance_checkpoint head ON head.checkpoint_id = state.head_checkpoint_id";

#[derive(FromRow)]
struct ChainRow {
    generation_id: Option<i64>,
    checkpoint_id: Option<i64>,
    watermark: Option<String>,
    cut_off: Option<OffsetDateTime>,
    summed: Option<Vec<Option<i64>>>,
    root_checkpoint_id: Option<i64>,
}

const SYSTEM_IDENTIFIER: &str = "SELECT system_identifier::text FROM pg_control_system()";
const TIMELINE: &str = "SELECT timeline_id::bigint FROM pg_control_checkpoint()";
const READS_THE_SYSTEM_AND_THE_CHECKPOINT: &str = "\
SELECT has_function_privilege('pg_control_system()', 'EXECUTE'), \
  has_function_privilege('pg_control_checkpoint()', 'EXECUTE')";

pub(super) async fn generation_here(
    connection: &mut PgConnection,
    incarnation: String,
) -> Result<Generation, sqlx::Error> {
    let (reads_the_system, reads_the_checkpoint): (bool, bool) =
        sqlx::query_as(READS_THE_SYSTEM_AND_THE_CHECKPOINT)
            .fetch_one(&mut *connection)
            .await?;
    let system_identifier = if reads_the_system {
        Some(
            sqlx::query_scalar(SYSTEM_IDENTIFIER)
                .fetch_one(&mut *connection)
                .await?,
        )
    } else {
        None
    };
    let timeline = if reads_the_checkpoint {
        Some(
            sqlx::query_scalar(TIMELINE)
                .fetch_one(&mut *connection)
                .await?,
        )
    } else {
        None
    };
    Ok(Generation {
        incarnation,
        system_identifier,
        timeline,
    })
}

#[derive(Clone, Debug)]
pub(super) struct Chain {
    state: ChainState,
    stored: Stored,
    generation_id: Option<i64>,
    root_of_the_head: Option<i64>,
    observed: Generation,
    seen: GenerationSeen,
    plan: Plan,
}

impl Chain {
    async fn read(connection: &mut PgConnection, cut_off: OffsetDateTime) -> Result<Self, Failed> {
        let writer = Writer::read(&mut *connection).await?;
        let observed = writer
            .observed
            .ok_or_else(|| Failed("the control of the payouts names no incarnation".to_owned()))?;
        let row: ChainRow = sqlx::query_as(CHAIN).fetch_one(&mut *connection).await?;
        let stored = checkpoint_state::read(&mut *connection).await?;
        let head = match (row.checkpoint_id, row.watermark, row.cut_off, row.summed) {
            (Some(checkpoint_id), Some(watermark), Some(head_cut_off), Some(summed)) => {
                let boundary = Boundary {
                    watermark: PostingXid::named(&watermark)
                        .ok_or_else(|| Failed(format!("watermark {watermark}")))?,
                    cut_off: head_cut_off,
                };
                Some(if stored.facts.quarantined_from.is_some() {
                    Tip::Quarantined {
                        checkpoint_id,
                        boundary,
                    }
                } else {
                    let summed: Option<Vec<i64>> = summed.into_iter().collect();
                    Tip::Open(Head {
                        checkpoint_id,
                        boundary,
                        vector: summed
                            .as_deref()
                            .and_then(LedgerVector::from_columns)
                            .ok_or_else(|| Failed(format!("sums of checkpoint {checkpoint_id}")))?,
                    })
                })
            }
            _ => None,
        };
        let state = ChainState {
            head,
            facts: stored.facts,
            revision: stored.revision,
        };
        let plan = Plan::of(&state, writer.seen, cut_off);
        Ok(Self {
            state,
            stored,
            generation_id: row.generation_id,
            root_of_the_head: row.root_checkpoint_id,
            observed,
            seen: writer.seen,
            plan,
        })
    }
}

pub(super) async fn generation_seen_now(
    connection: &mut PgConnection,
) -> Result<GenerationSeen, Failed> {
    Ok(Writer::read(connection).await?.seen)
}

pub(super) async fn generation_trusted_now(
    connection: &mut PgConnection,
) -> Result<Option<i64>, Failed> {
    let writer = Writer::read(connection).await?;
    Ok(match writer.seen {
        GenerationSeen::Same => writer.generation_id,
        GenerationSeen::Changed | GenerationSeen::Unreadable => None,
    })
}

fn vector_of(part: Part) -> String {
    let part = part.name();
    format!(
        "ARRAY[coalesce(sum(moved) FILTER (WHERE part = '{part}' AND opening), 0), \
           coalesce(sum(moved) FILTER (WHERE part = '{part}' AND remittance), 0), \
           coalesce(sum(moved) FILTER (WHERE part = '{part}' AND payout), 0), \
           coalesce(sum(moved) FILTER (WHERE part = '{part}' AND NOT (opening OR remittance OR payout)), 0), \
           coalesce(sum(moved) FILTER (WHERE part = '{part}' AND held), 0), \
           count(*) FILTER (WHERE part = '{part}'), \
           coalesce(sum(lines) FILTER (WHERE part = '{part}'), 0)]::bigint[]"
    )
}

fn of_the_bank(filter: &str) -> String {
    format!(
        "SELECT entry.entry_key, entry.posting_xid, entry.recorded_at, \
           sum(line.amount) FILTER (WHERE line.account_type = 'BANK') AS moved, \
           count(*) FILTER (WHERE line.account_type = 'BANK') AS lines, \
           bool_or(line.account_type = 'RECHARGE_SUSPENSE') AS moves_the_suspense \
         FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
         WHERE {filter} AND line.account_type IN ('BANK', 'RECHARGE_SUSPENSE') \
         GROUP BY entry.entry_key, entry.posting_xid, entry.recorded_at \
         HAVING count(*) FILTER (WHERE line.account_type = 'BANK') > 0"
    )
}

const PLACED: &str = "moved, lines, recorded_at, \
  starts_with(entry_key, 'opening:') AS opening, \
  starts_with(entry_key, 'remittance-') OR starts_with(entry_key, 'confirmed:remittance-') AS remittance, \
  starts_with(entry_key, 'confirmed:payout:') OR starts_with(entry_key, 'confirmed:payout-batch:') \
    OR starts_with(entry_key, 'returned:payout-batch:') AS payout, \
  moves_the_suspense AND NOT starts_with(entry_key, 'adjustment:') AS held";

pub(super) static TAIL_OF_AN_ORIGINAL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH of_the_bank AS ({of_the_bank}), \
         placed AS (SELECT {PLACED}, '{tail}' AS part FROM of_the_bank) \
         SELECT {tail_vector} AS tail, min(recorded_at) AS earliest_recorded_at, \
           (SELECT coalesce(array_agg(line.line_id ORDER BY line.line_id), '{{}}') \
             FROM ledger_entry entry JOIN ledger_line line ON line.entry_key = entry.entry_key \
             WHERE entry.posting_xid >= $1::text::xid8 AND entry.recorded_at < $2 \
               AND line.posting_xid IS DISTINCT FROM entry.posting_xid \
               AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
                 JOIN bank_balance_integrity_event event ON event.finding_id = found.finding_id \
                 WHERE found.line_id = line.line_id AND event.closes)) AS lines_added_later, \
           pg_snapshot_xmin(pg_current_snapshot())::text AS read_xmin, statement_timestamp() AS read_at \
         FROM placed",
        of_the_bank = of_the_bank("entry.posting_xid >= $1::text::xid8 AND entry.recorded_at < $2"),
        tail = Part::Tail.name(),
        tail_vector = vector_of(Part::Tail),
    )
});

pub(super) static INCREMENT_COUNTED_NOW: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH of_the_bank AS ({of_the_bank}), placed AS ( \
           SELECT {PLACED}, \
             CASE WHEN posting_xid >= $1::text::xid8 THEN '{closed}' \
               WHEN recorded_at >= $2 THEN '{dated}' ELSE '{prefix}' END AS part \
           FROM of_the_bank) \
         SELECT {closed_vector} AS closed_since, {dated_vector} AS dated_since FROM placed",
        of_the_bank = of_the_bank(
            "entry.recorded_at < $4 \
             AND (entry.posting_xid IS NULL OR entry.posting_xid < $3::text::xid8) \
             AND (entry.posting_xid >= $1::text::xid8 OR entry.recorded_at >= $2)"
        ),
        closed = Part::ClosedSince.name(),
        dated = Part::DatedSince.name(),
        prefix = Part::Prefix.name(),
        closed_vector = vector_of(Part::ClosedSince),
        dated_vector = vector_of(Part::DatedSince),
    )
});

static READ_WITH_THE_SHADOW: LazyLock<String> = LazyLock::new(|| {
    let parts = format!(
        "WITH seen AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS watermark), \
         of_the_bank AS ({of_the_bank}), placed AS ( \
           SELECT {PLACED}, \
             CASE WHEN posting_xid >= (SELECT watermark FROM seen) THEN '{tail}' \
               WHEN $4::text IS NULL THEN '{prefix}' \
               WHEN posting_xid >= $4::text::xid8 THEN '{closed}' \
               WHEN recorded_at >= $5::timestamptz THEN '{dated}' \
               ELSE '{prefix}' END AS part \
           FROM of_the_bank \
         ) \
         SELECT (SELECT watermark FROM seen)::text AS watermark, statement_timestamp() AS read_at, \
           {prefix_vector} AS prefix, {closed_vector} AS closed_since, \
           {dated_vector} AS dated_since, {tail_vector} AS tail \
         FROM placed",
        of_the_bank = of_the_bank("entry.recorded_at < $1"),
        tail = Part::Tail.name(),
        prefix = Part::Prefix.name(),
        closed = Part::ClosedSince.name(),
        dated = Part::DatedSince.name(),
        prefix_vector = vector_of(Part::Prefix),
        closed_vector = vector_of(Part::ClosedSince),
        dated_vector = vector_of(Part::DatedSince),
        tail_vector = vector_of(Part::Tail),
    );
    format!(
        "SELECT (SELECT incarnation::text FROM payout_control) AS incarnation, \
           parts.watermark, parts.read_at, parts.prefix, parts.closed_since, parts.dated_since, \
           parts.tail, found.lines_not_of_their_entry, found.lines_unseen, ARRAY[reference.openings, reference.remittances, reference.payouts, \
             reference.other, reference.recharges_held, reference.entries, reference.lines]::bigint[] \
             AS reference, \
           since.* \
         FROM ({parts}) parts CROSS JOIN ({LEDGER_SUMMED_FROM_ITS_START}) reference \
         CROSS JOIN ({LEDGER_SINCE_THE_LAST_SUM}) since \
         CROSS JOIN (SELECT coalesce(array_agg(line_id ORDER BY line_id) \
             FILTER (WHERE closed AND ordinal <= {FINDINGS_KEPT_AT_ONCE}), '{{}}') AS lines_not_of_their_entry, \
           count(*) AS lines_unseen \
           FROM (SELECT line.line_id, closed.closed, \
               row_number() OVER (PARTITION BY closed.closed ORDER BY line.line_id) AS ordinal \
             FROM ledger_line line \
             JOIN ledger_entry entry ON entry.entry_key = line.entry_key \
             CROSS JOIN LATERAL (SELECT coalesce(line.posting_xid < pg_snapshot_xmin(pg_current_snapshot()), \
               false) AS closed) closed \
             WHERE line.posting_xid IS DISTINCT FROM entry.posting_xid \
               AND NOT EXISTS (SELECT 1 FROM bank_balance_integrity_finding found \
                 WHERE found.line_id = line.line_id)) closed) found"
    )
});

#[derive(FromRow)]
struct ShadowRow {
    incarnation: Option<String>,
    watermark: String,
    read_at: OffsetDateTime,
    prefix: Vec<i64>,
    closed_since: Vec<i64>,
    dated_since: Vec<i64>,
    tail: Vec<i64>,
    lines_not_of_their_entry: Vec<i64>,
    lines_unseen: i64,
    reference: Vec<i64>,
    #[sqlx(flatten)]
    since: LedgerRow,
}

pub(super) struct Shadow {
    chain: Chain,
    watermark: PostingXid,
    read_at: OffsetDateTime,
    parts: Parts,
    lines_not_of_their_entry: Vec<i64>,
    lines_unseen: i64,
    pub(super) reference: LedgerVector,
    pub(super) since: LedgerRow,
}

fn vector(columns: &[i64], what: &str) -> Result<LedgerVector, Failed> {
    LedgerVector::from_columns(columns).ok_or_else(|| Failed(format!("{what} of the shadow read")))
}

pub(super) async fn read_with_the_shadow(
    connection: &mut PgConnection,
    cut_off: OffsetDateTime,
    in_flight_since: OffsetDateTime,
    since: Option<OffsetDateTime>,
) -> Result<Shadow, Failed> {
    let chain = Chain::read(&mut *connection, cut_off).await?;
    let head = chain.plan.head();
    let row: ShadowRow = sqlx::query_as(sqlx::AssertSqlSafe(READ_WITH_THE_SHADOW.as_str()))
        .bind(cut_off)
        .bind(in_flight_since)
        .bind(since)
        .bind(head.map(|head| head.watermark.text()))
        .bind(head.map(|head| head.cut_off))
        .fetch_one(connection)
        .await?;
    if row.incarnation.as_ref() != Some(&chain.observed.incarnation) {
        return Err(Failed(format!(
            "the incarnation changed from {} to {:?} between the read of the chain and the read of the ledger",
            chain.observed.incarnation, row.incarnation
        )));
    }
    Ok(Shadow {
        watermark: PostingXid::named(&row.watermark)
            .ok_or_else(|| Failed(format!("watermark {}", row.watermark)))?,
        read_at: row.read_at,
        parts: Parts {
            prefix: vector(&row.prefix, "prefix")?,
            closed_since: vector(&row.closed_since, "ids closed since the head")?,
            dated_since: vector(&row.dated_since, "entries dated since the head")?,
            tail: vector(&row.tail, "tail")?,
        },
        reference: vector(&row.reference, "reference")?,
        lines_unseen: row.lines_unseen,
        lines_not_of_their_entry: row.lines_not_of_their_entry,
        since: row.since,
        chain,
    })
}

const GENERATION_SEEN: &str = "\
INSERT INTO bank_balance_generation (incarnation, system_identifier, timeline) \
VALUES ($1::uuid, $2, $3) RETURNING generation_id";

const CHECKPOINT_WRITTEN: &str = "\
INSERT INTO bank_balance_checkpoint (root_checkpoint_id, built_on_checkpoint_id, origin, watermark, \
  cut_off, generation_id, algorithm_version, summed, closed_since, dated_since, read_at) \
VALUES ($1, $2, $3, $4::text::xid8, $5, $6, $7, $8, $9, $10, $11) RETURNING checkpoint_id";

const OBSERVED: &str = "\
INSERT INTO bank_balance_observation (day, mode, chain, checkpoint_id, observed_watermark, cut_off, \
  generation_id, algorithm_version, compared, new_total, tail, reference, payouts_not_confirmed, \
  remittances_not_sent, remittances_not_confirmed, top_ups_not_credited, evidence, failure, observed_at, \
  baseline_generation_id, legacy_sums_quarantined) \
VALUES ($1, $2, $3, $4, $5::text::xid8, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, \
  coalesce($19, statement_timestamp()), $20, $21) \
RETURNING observation_id";

const LAST_TRUSTED: &str = "\
SELECT max(observed_watermark)::text FROM bank_balance_observation WHERE baseline_generation_id = $1";

pub(super) fn unseen_after_the_scan(unseen: i64, kept: &[i64]) -> i64 {
    unseen
        .saturating_sub(i64::try_from(kept.len()).unwrap_or(i64::MAX))
        .max(0)
}

fn sums_of(ledger: &LedgerSide) -> BankSums {
    BankSums {
        openings: ledger.openings,
        remittances: ledger.remittances,
        payouts: ledger.payouts,
        other: ledger.other,
        recharges_held: ledger.recharges_held,
    }
}

fn compared_columns(sums: &BankSums) -> [i64; 5] {
    [
        sums.openings,
        sums.remittances,
        sums.payouts,
        sums.other,
        sums.recharges_held,
    ]
}

pub(super) async fn recorded(
    connection: &mut PgConnection,
    day: Date,
    cut_off: OffsetDateTime,
    ledger: &LedgerSide,
    shadow: &Shadow,
    legacy_sums_quarantined: bool,
) -> Result<i64, Failed> {
    let chain = &shadow.chain;
    let step = Step::settled(chain.plan, shadow.watermark, &shadow.parts).map_err(|Overflow| {
        Failed("the sums of the checkpoint do not fit in a bigint".to_owned())
    })?;
    let new_total = step.total_with(shadow.parts.tail).map_err(|Overflow| {
        Failed("the checkpoint and its tail do not fit in a bigint".to_owned())
    })?;
    let boundary = Boundary {
        watermark: shadow.watermark,
        cut_off,
    };
    let before = &chain.stored;
    let (checkpoint_id, generation_id, moved) = match step {
        Step::Root {
            vector,
            new_generation,
        } => {
            let generation_id = match chain.generation_id {
                Some(generation_id) if !new_generation => generation_id,
                left => {
                    if let Some(abandoned) = left {
                        revision::history_abandoned(&mut *connection, abandoned).await?;
                    }
                    sqlx::query_scalar(GENERATION_SEEN)
                        .bind(&chain.observed.incarnation)
                        .bind(&chain.observed.system_identifier)
                        .bind(chain.observed.timeline)
                        .fetch_one(&mut *connection)
                        .await?
                }
            };
            let checkpoint_id = checkpoint_written(
                connection,
                None,
                boundary,
                generation_id,
                vector,
                None,
                shadow.read_at,
            )
            .await?;
            info!(
                %day,
                checkpoint_id,
                generation_id,
                new_generation,
                watermark = %shadow.watermark.text(),
                "The checkpoint of the bank balance starts again from a root summed from the whole ledger"
            );
            (
                Some(checkpoint_id),
                Some(generation_id),
                Moved {
                    head: Some(checkpoint_id),
                    generation_id: Some(generation_id),
                    facts: before.facts.after_a_root(checkpoint_id),
                    findings_added: 0,
                },
            )
        }
        Step::Increment {
            on,
            closed_since,
            dated_since,
            vector,
        } => {
            let generation_id = chain
                .generation_id
                .ok_or_else(|| Failed("a head without a generation".to_owned()))?;
            let checkpoint_id = checkpoint_written(
                connection,
                Some((
                    on.checkpoint_id,
                    chain.root_of_the_head.unwrap_or(on.checkpoint_id),
                )),
                boundary,
                generation_id,
                vector,
                Some((closed_since, dated_since)),
                shadow.read_at,
            )
            .await?;
            (
                Some(checkpoint_id),
                Some(generation_id),
                Moved {
                    head: Some(checkpoint_id),
                    generation_id: Some(generation_id),
                    facts: before.facts.after_an_increment(checkpoint_id),
                    findings_added: 0,
                },
            )
        }
        Step::Held(held) => (
            chain.state.head.map(Tip::checkpoint_id),
            chain.generation_id,
            Moved {
                facts: before.facts.after_held(held),
                ..before.unmoved()
            },
        ),
    };
    let found = findings_kept(
        connection,
        &shadow.lines_not_of_their_entry,
        FoundBy::Step(checkpoint_id),
    )
    .await?;
    let lines_unseen = shadow
        .lines_unseen
        .saturating_sub(i64::try_from(found).unwrap_or(i64::MAX))
        .max(0);
    let mut moved = moved;
    moved.facts.incident.lines_unseen = lines_unseen;
    moved.findings_added = found;
    let after = checkpoint_state::written(connection, before, moved, chain_name(step)).await?;
    if let Step::Held(held) = step {
        if after.facts.stopped != before.facts.stopped {
            error!(
                %day,
                held = held.name(),
                eligibility = after.eligibility.name(),
                watermark = %shadow.watermark.text(),
                head = ?chain.state.head,
                observed = ?chain.observed,
                "The checkpoint of the bank balance stops here until a person looks at why"
            );
        } else {
            warn!(
                %day,
                held = held.name(),
                eligibility = after.eligibility.name(),
                "The checkpoint of the bank balance does not move for this day"
            );
        }
    }
    if found > 0 || lines_unseen > 0 {
        error!(
            %day,
            lines = found,
            lines_unseen,
            checkpoint_id = ?checkpoint_id,
            "Lines of the ledger closed by this step carry a transaction id other than the one of their entry, so they were added to an entry after it was posted; the checkpoint is not trusted until a person looks"
        );
    }
    let compared = sums_of(ledger);
    let evidence = ShadowEvidence::of(&compared, new_total, Some(shadow.reference));
    match evidence {
        ShadowEvidence::NewDiffers => error!(
            %day,
            new_total = ?new_total,
            reference = ?shadow.reference,
            tail = ?shadow.parts.tail,
            "The checkpoint of the bank balance and the tail do not add up to the whole ledger of the same snapshot"
        ),
        ShadowEvidence::OldDiffers => warn!(
            %day,
            compared = ?compared,
            reference = ?shadow.reference,
            "The sums the comparison of the bank balance used are not the whole ledger of the same snapshot, and the checkpoint is"
        ),
        ShadowEvidence::BothMatch | ShadowEvidence::NotComparable => {}
    }
    let last_trusted = match generation_id {
        Some(generation_id) => {
            let last: Option<String> = sqlx::query_scalar(LAST_TRUSTED)
                .bind(generation_id)
                .fetch_one(&mut *connection)
                .await?;
            last.map(|last| {
                PostingXid::named(&last)
                    .ok_or_else(|| Failed(format!("watermark {last} of a trusted original")))
            })
            .transpose()?
        }
        None => None,
    };
    let baseline_generation_id = Original {
        step,
        seen: chain.seen,
        generation_id,
        watermark: shadow.watermark,
        last_trusted,
    }
    .baseline_generation();
    if baseline_generation_id.is_none() {
        warn!(
            %day,
            seen = ?chain.seen,
            chain = chain_name(step),
            generation_id = ?generation_id,
            watermark = %shadow.watermark.text(),
            last_trusted = ?last_trusted.map(PostingXid::text),
            "The observation of the bank balance does not trust its generation, so it cannot lend evidence to a revision"
        );
    }
    let observation_id = sqlx::query_scalar(OBSERVED)
        .bind(day)
        .bind(LEGACY_WITH_SHADOW)
        .bind(Some(chain_name(step)))
        .bind(checkpoint_id)
        .bind(Some(shadow.watermark.text()))
        .bind(cut_off)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(compared_columns(&compared).to_vec())
        .bind(new_total.map(|total| total.columns().to_vec()))
        .bind(Some(shadow.parts.tail.columns().to_vec()))
        .bind(Some(shadow.reference.columns().to_vec()))
        .bind(ledger.payouts_not_confirmed)
        .bind(ledger.remittances_not_sent)
        .bind(ledger.remittances_not_confirmed)
        .bind(ledger.top_ups_not_credited)
        .bind(evidence.name())
        .bind(None::<String>)
        .bind(Some(shadow.read_at))
        .bind(baseline_generation_id)
        .bind(legacy_sums_quarantined)
        .fetch_one(connection)
        .await?;
    Ok(observation_id)
}

fn chain_name(step: Step) -> &'static str {
    match step {
        Step::Root { .. } => "ROOT",
        Step::Increment { .. } => "INCREMENT",
        Step::Held(held) => held.name(),
    }
}

pub(super) async fn checkpoint_written(
    connection: &mut PgConnection,
    built_on: Option<(i64, i64)>,
    boundary: Boundary,
    generation_id: i64,
    vector: LedgerVector,
    parts: Option<(LedgerVector, LedgerVector)>,
    read_at: OffsetDateTime,
) -> Result<i64, Failed> {
    Ok(sqlx::query_scalar(CHECKPOINT_WRITTEN)
        .bind(built_on.map(|(_, root)| root))
        .bind(built_on.map(|(parent, _)| parent))
        .bind(if built_on.is_some() {
            "INCREMENT"
        } else {
            "REBUILT"
        })
        .bind(boundary.watermark.text())
        .bind(boundary.cut_off)
        .bind(generation_id)
        .bind(ALGORITHM_VERSION)
        .bind(vector.columns().to_vec())
        .bind(parts.map(|(closed, _)| closed.columns().to_vec()))
        .bind(parts.map(|(_, dated)| dated.columns().to_vec()))
        .bind(read_at)
        .fetch_one(connection)
        .await?)
}

pub(super) async fn not_observed(
    connection: &mut PgConnection,
    day: Date,
    cut_off: OffsetDateTime,
    ledger: &LedgerSide,
    failure: &Failed,
    legacy_sums_quarantined: bool,
) -> Result<i64, Failed> {
    warn!(
        %day,
        failure = %failure.0,
        "The shadow of the checkpoint of the bank balance was not read or not written, so the day is compared by the sums alone and gives no evidence"
    );
    Ok(sqlx::query_scalar(OBSERVED)
        .bind(day)
        .bind(LEGACY_WITH_SHADOW)
        .bind(None::<&str>)
        .bind(None::<i64>)
        .bind(None::<String>)
        .bind(cut_off)
        .bind(None::<i64>)
        .bind(ALGORITHM_VERSION)
        .bind(compared_columns(&sums_of(ledger)).to_vec())
        .bind(None::<Vec<i64>>)
        .bind(None::<Vec<i64>>)
        .bind(None::<Vec<i64>>)
        .bind(ledger.payouts_not_confirmed)
        .bind(ledger.remittances_not_sent)
        .bind(ledger.remittances_not_confirmed)
        .bind(ledger.top_ups_not_credited)
        .bind(ShadowEvidence::NotComparable.name())
        .bind(Some(failure.reason()))
        .bind(None::<OffsetDateTime>)
        .bind(None::<i64>)
        .bind(legacy_sums_quarantined)
        .fetch_one(connection)
        .await?)
}

#[derive(FromRow)]
struct CountedRow {
    eligibility: String,
    history_stopped: bool,
    quarantined: bool,
    reads_differ: bool,
    candidate_confirmed: bool,
    verification_owed: bool,
    lines_unseen: i64,
    repair_state: Option<String>,
    repair_without_progress_seconds: f64,
    candidate_seconds: f64,
    verification_owed_seconds: f64,
    recount_work_open: i64,
    recount_work_oldest_seconds: f64,
    both_match: i64,
    old_differs: i64,
    new_differs: i64,
    not_comparable: i64,
    failed: i64,
    integrity_findings: i64,
}

pub(super) async fn counted(pool: &sqlx::PgPool) -> Result<CheckpointCounts, Failed> {
    let row: CountedRow = sqlx::query_as(
        "WITH latest AS ( \
           SELECT original.evidence, original.failure FROM bank_balance_comparison comparison \
           JOIN bank_balance_observation original ON original.observation_id = comparison.observation_id \
           WHERE original.observed_at >= now() - make_interval(days => $1) \
         ) \
         SELECT state.eligibility, state.history_stopped IS NOT NULL AS history_stopped, \
           state.quarantined_from_checkpoint_id IS NOT NULL AS quarantined, \
           coalesce(run.state = 'READS_DIFFER', false) AS reads_differ, \
           coalesce(run.state = 'CONFIRMED', false) AS candidate_confirmed, \
           state.verification_owed_for_checkpoint_id IS NOT NULL AS verification_owed, \
           greatest(state.lines_unseen, coalesce((SELECT read.lines_unseen \
             FROM bank_balance_checkpoint_repair_read read \
             WHERE read.repair_id = run.repair_id AND read.lines_unseen IS NOT NULL \
             ORDER BY read.read_id DESC LIMIT 1), 0)) AS lines_unseen, \
           run.state AS repair_state, \
           coalesce(extract(epoch FROM now() - run.progressed_at), 0)::float8 AS repair_without_progress_seconds, \
           coalesce(extract(epoch FROM now() - candidate.confirmed_at), 0)::float8 AS candidate_seconds, \
           coalesce(extract(epoch FROM now() - state.verification_owed_since), 0)::float8 AS verification_owed_seconds, \
           (SELECT count(*) FROM bank_balance_recount_work WHERE ended_at IS NULL) AS recount_work_open, \
           coalesce((SELECT extract(epoch FROM now() - min(detected_at)) FROM bank_balance_recount_work \
             WHERE ended_at IS NULL), 0)::float8 AS recount_work_oldest_seconds, \
           (SELECT count(*) FROM bank_balance_integrity_finding found \
             WHERE NOT EXISTS (SELECT 1 FROM bank_balance_integrity_event event \
               WHERE event.finding_id = found.finding_id AND event.closes)) AS integrity_findings, \
           count(*) FILTER (WHERE evidence = 'BOTH_MATCH') AS both_match, \
           count(*) FILTER (WHERE evidence = 'OLD_DIFFERS') AS old_differs, \
           count(*) FILTER (WHERE evidence = 'NEW_DIFFERS') AS new_differs, \
           count(*) FILTER (WHERE evidence = 'NOT_COMPARABLE') AS not_comparable, \
           count(*) FILTER (WHERE failure IS NOT NULL) AS failed \
         FROM bank_balance_checkpoint_state state \
         LEFT JOIN bank_balance_checkpoint_repair run ON run.ended_at IS NULL \
         LEFT JOIN bank_balance_checkpoint_candidate candidate \
           ON candidate.repair_id = run.repair_id AND run.state = 'CONFIRMED' \
         LEFT JOIN latest ON true \
         GROUP BY state.eligibility, state.history_stopped, state.quarantined_from_checkpoint_id, \
           state.verification_owed_for_checkpoint_id, state.lines_unseen, run.repair_id, run.state, \
           run.progressed_at, \
           candidate.confirmed_at, state.verification_owed_since",
    )
    .bind(DAYS_COUNTED)
    .fetch_one(pool)
    .await?;
    Ok(CheckpointCounts {
        eligibility: Eligibility::named(&row.eligibility),
        days_by_evidence: [
            (ShadowEvidence::BothMatch, row.both_match),
            (ShadowEvidence::OldDiffers, row.old_differs),
            (ShadowEvidence::NewDiffers, row.new_differs),
            (ShadowEvidence::NotComparable, row.not_comparable),
        ],
        days_failed: row.failed,
        integrity_findings: row.integrity_findings,
        lines_unseen: row.lines_unseen,
        facts: [
            ("HISTORY_STOPPED", row.history_stopped),
            ("QUARANTINED", row.quarantined),
            ("READS_DIFFER", row.reads_differ),
            ("CANDIDATE_CONFIRMED", row.candidate_confirmed),
            ("VERIFICATION_OWED", row.verification_owed),
        ],
        repair_state: row.repair_state.as_deref().and_then(RepairState::named),
        repair_without_progress_seconds: row.repair_without_progress_seconds,
        candidate_seconds: row.candidate_seconds,
        verification_owed_seconds: row.verification_owed_seconds,
        recount_work_open: row.recount_work_open,
        recount_work_oldest_seconds: row.recount_work_oldest_seconds,
    })
}
