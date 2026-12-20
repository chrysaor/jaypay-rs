use time::OffsetDateTime;

use super::BankSums;

pub const ALGORITHM_VERSION: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PostingXid(u64);

impl PostingXid {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn named(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }

    pub fn text(self) -> String {
        self.0.to_string()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedgerVector {
    pub sums: BankSums,
    pub entries: i64,
    pub lines: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Opening,
    Remittance,
    Payout,
    Other,
}

impl LedgerVector {
    pub fn of_entry(category: Category, held: bool, moved: i64, lines: i64) -> Self {
        let mut sums = BankSums::default();
        match category {
            Category::Opening => sums.openings = moved,
            Category::Remittance => sums.remittances = moved,
            Category::Payout => sums.payouts = moved,
            Category::Other => sums.other = moved,
        }
        if held {
            sums.recharges_held = moved;
        }
        Self {
            sums,
            entries: 1,
            lines,
        }
    }

    pub fn from_columns(columns: &[i64]) -> Option<Self> {
        let [
            openings,
            remittances,
            payouts,
            other,
            recharges_held,
            entries,
            lines,
        ] = <[i64; 7]>::try_from(columns).ok()?;
        Some(Self {
            sums: BankSums {
                openings,
                remittances,
                payouts,
                other,
                recharges_held,
            },
            entries,
            lines,
        })
    }

    pub fn columns(&self) -> [i64; 7] {
        [
            self.sums.openings,
            self.sums.remittances,
            self.sums.payouts,
            self.sums.other,
            self.sums.recharges_held,
            self.entries,
            self.lines,
        ]
    }

    pub fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            sums: BankSums {
                openings: self.sums.openings.checked_add(other.sums.openings)?,
                remittances: self.sums.remittances.checked_add(other.sums.remittances)?,
                payouts: self.sums.payouts.checked_add(other.sums.payouts)?,
                other: self.sums.other.checked_add(other.sums.other)?,
                recharges_held: self
                    .sums
                    .recharges_held
                    .checked_add(other.sums.recharges_held)?,
            },
            entries: self.entries.checked_add(other.entries)?,
            lines: self.lines.checked_add(other.lines)?,
        })
    }
}

impl LedgerVector {
    pub fn minus(self, other: Self) -> Option<Self> {
        Some(Self {
            sums: BankSums {
                openings: self.sums.openings.checked_sub(other.sums.openings)?,
                remittances: self.sums.remittances.checked_sub(other.sums.remittances)?,
                payouts: self.sums.payouts.checked_sub(other.sums.payouts)?,
                other: self.sums.other.checked_sub(other.sums.other)?,
                recharges_held: self
                    .sums
                    .recharges_held
                    .checked_sub(other.sums.recharges_held)?,
            },
            entries: self.entries.checked_sub(other.entries)?,
            lines: self.lines.checked_sub(other.lines)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LateEntryCheck {
    First,
    NoChange,
    LateEntry,
}

impl LateEntryCheck {
    pub fn of(before: LedgerVector, now: LedgerVector) -> Self {
        if before == now {
            Self::NoChange
        } else {
            Self::LateEntry
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::First => "FIRST",
            Self::NoChange => "NO_CHANGE",
            Self::LateEntry => "LATE_ENTRY",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevisionBatch {
    NotRun,
    Ran(u32),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevisionRun {
    pub checks: RevisionBatch,
    pub days: RevisionBatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Basis {
    pub total: LedgerVector,
    pub tail: LedgerVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revised {
    pub total: LedgerVector,
    pub changed_from_the_original: LedgerVector,
    pub changed_from_the_last_accepted: LedgerVector,
}

impl Revised {
    pub fn of(original: LedgerVector, accepted: Basis, tail_now: LedgerVector) -> Option<Self> {
        let total = accepted.total.minus(accepted.tail)?.plus(tail_now)?;
        Some(Self {
            total,
            changed_from_the_original: total.minus(original)?,
            changed_from_the_last_accepted: total.minus(accepted.total)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recounted {
    pub basis: Basis,
    pub revised: Option<Revised>,
}

impl Recounted {
    pub fn of(
        original: LedgerVector,
        accepted: Basis,
        closed: LedgerVector,
        tail: LedgerVector,
    ) -> Option<Self> {
        let total = closed.plus(tail)?;
        let revised = if total == accepted.total {
            None
        } else {
            Some(Revised {
                total,
                changed_from_the_original: total.minus(original)?,
                changed_from_the_last_accepted: total.minus(accepted.total)?,
            })
        };
        Some(Self {
            basis: Basis { total, tail },
            revised,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub watermark: PostingXid,
    pub cut_off: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Prefix,
    ClosedSince,
    DatedSince,
    Tail,
    AfterTheCutOff,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Self::Prefix => "PREFIX",
            Self::ClosedSince => "CLOSED_SINCE",
            Self::DatedSince => "DATED_SINCE",
            Self::Tail => "TAIL",
            Self::AfterTheCutOff => "AFTER_THE_CUT_OFF",
        }
    }
}

pub fn part_of(
    posting_xid: Option<PostingXid>,
    recorded_at: OffsetDateTime,
    head: Option<Boundary>,
    watermark: PostingXid,
    cut_off: OffsetDateTime,
) -> Part {
    if recorded_at >= cut_off {
        return Part::AfterTheCutOff;
    }
    if posting_xid.is_some_and(|xid| xid >= watermark) {
        return Part::Tail;
    }
    match head {
        None => Part::Prefix,
        Some(head) if posting_xid.is_some_and(|xid| xid >= head.watermark) => Part::ClosedSince,
        Some(head) if recorded_at >= head.cut_off => Part::DatedSince,
        Some(_) => Part::Prefix,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eligibility {
    Verified,
    Unverified,
    VerificationFailed,
    SumMismatch,
    RebuildPending,
    IntegrityFinding,
    WatermarkRegressed,
    GenerationUnknown,
}

impl Eligibility {
    pub const ALL: [Self; 8] = [
        Self::Verified,
        Self::Unverified,
        Self::VerificationFailed,
        Self::SumMismatch,
        Self::RebuildPending,
        Self::IntegrityFinding,
        Self::WatermarkRegressed,
        Self::GenerationUnknown,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Verified => "VERIFIED",
            Self::Unverified => "UNVERIFIED",
            Self::VerificationFailed => "VERIFICATION_FAILED",
            Self::SumMismatch => "SUM_MISMATCH",
            Self::RebuildPending => "REBUILD_PENDING",
            Self::IntegrityFinding => "INTEGRITY_FINDING",
            Self::WatermarkRegressed => "WATERMARK_REGRESSED",
            Self::GenerationUnknown => "GENERATION_UNKNOWN",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    WatermarkRegressed,
    GenerationUnknown,
}

impl Stop {
    pub fn eligibility(self) -> Eligibility {
        match self {
            Self::WatermarkRegressed => Eligibility::WatermarkRegressed,
            Self::GenerationUnknown => Eligibility::GenerationUnknown,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::WatermarkRegressed, Self::GenerationUnknown]
            .into_iter()
            .find(|stop| stop.eligibility().name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Verified,
    Unverified,
    VerificationFailed,
}

impl Standing {
    pub fn eligibility(self) -> Eligibility {
        match self {
            Self::Verified => Eligibility::Verified,
            Self::Unverified => Eligibility::Unverified,
            Self::VerificationFailed => Eligibility::VerificationFailed,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Verified, Self::Unverified, Self::VerificationFailed]
            .into_iter()
            .find(|standing| standing.eligibility().name() == name)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Incident {
    pub lines_unseen: i64,
    pub findings_unsettled: i64,
    pub reads_differ: bool,
}

impl Incident {
    pub fn open(self) -> bool {
        self.lines_unseen > 0 || self.findings_unsettled > 0 || self.reads_differ
    }

    pub fn holds_lines(self) -> bool {
        self.lines_unseen > 0 || self.findings_unsettled > 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub stopped: Option<Stop>,
    pub quarantined_from: Option<i64>,
    pub incident: Incident,
    pub candidate_confirmed: bool,
    pub standing: Standing,
    pub verification_owed_for: Option<i64>,
}

impl Facts {
    pub const FIRST: Self = Self {
        stopped: None,
        quarantined_from: None,
        incident: Incident {
            lines_unseen: 0,
            findings_unsettled: 0,
            reads_differ: false,
        },
        candidate_confirmed: false,
        standing: Standing::Unverified,
        verification_owed_for: None,
    };

    pub fn eligibility(&self) -> Eligibility {
        if let Some(stop) = self.stopped {
            stop.eligibility()
        } else if self.incident.open() {
            Eligibility::IntegrityFinding
        } else if self.quarantined_from.is_some() {
            if self.candidate_confirmed {
                Eligibility::RebuildPending
            } else {
                Eligibility::SumMismatch
            }
        } else {
            self.standing.eligibility()
        }
    }

    pub fn extends_the_chain(&self) -> bool {
        self.stopped.is_none() && self.quarantined_from.is_none()
    }

    pub fn repairs(&self) -> bool {
        self.quarantined_from.is_some() && self.stopped.is_none() && !self.incident.open()
    }

    pub fn blockers(&self) -> Vec<&'static str> {
        let mut blockers = Vec::new();
        if self.stopped.is_some() {
            blockers.push("HISTORY_STOPPED");
        }
        if self.incident.findings_unsettled > 0 {
            blockers.push("FINDINGS_UNSETTLED");
        }
        if self.incident.lines_unseen > 0 {
            blockers.push("LINES_UNSEEN");
        }
        if self.incident.reads_differ {
            blockers.push("READS_DIFFER");
        }
        match (self.quarantined_from, self.candidate_confirmed) {
            (Some(_), true) => blockers.push("CANDIDATE_WAITS_FOR_APPROVAL"),
            (Some(_), false) => blockers.push("QUARANTINED"),
            (None, _) => {}
        }
        if self.verification_owed_for.is_some() {
            blockers.push("VERIFICATION_OWED");
        }
        match self.standing {
            Standing::Verified => {}
            Standing::Unverified => blockers.push("HEAD_NOT_VERIFIED"),
            Standing::VerificationFailed => blockers.push("VERIFICATION_FAILED"),
        }
        blockers
    }

    pub fn trusted(&self) -> bool {
        self.eligibility() == Eligibility::Verified
    }

    pub fn after_a_root(self, head: i64) -> Self {
        Self {
            quarantined_from: None,
            candidate_confirmed: false,
            standing: Standing::Unverified,
            verification_owed_for: self.verification_owed_for.map(|_| head),
            ..self
        }
    }

    pub fn after_an_increment(self, head: i64) -> Self {
        Self {
            standing: Standing::Unverified,
            verification_owed_for: self.verification_owed_for.map(|_| head),
            ..self
        }
    }

    pub fn after_held(self, held: Held) -> Self {
        match held.stops() {
            Some(stop) if self.stopped.is_none() => Self {
                stopped: Some(stop),
                candidate_confirmed: false,
                ..self
            },
            _ => self,
        }
    }

    pub fn after_verification(
        self,
        checkpoint_id: i64,
        verdict: Verdict,
        read: Option<Lineage>,
        head: Option<Lineage>,
    ) -> Self {
        let of_the_head = head.is_some_and(|head| head.checkpoint_id == checkpoint_id);
        let held_by_the_head = match (head, read) {
            (Some(head), Some(read)) => head.holds(read),
            (_, None) => of_the_head,
            (None, Some(_)) => false,
        };
        if !held_by_the_head {
            return self;
        }
        match verdict {
            Verdict::Differs => {
                let boundary = self
                    .quarantined_from
                    .map_or(checkpoint_id, |from| from.min(checkpoint_id));
                Self {
                    quarantined_from: Some(boundary),
                    candidate_confirmed: self.candidate_confirmed
                        && self.quarantined_from == Some(boundary),
                    ..self
                }
            }
            Verdict::Matches if of_the_head => Self {
                standing: Standing::Verified,
                verification_owed_for: self
                    .verification_owed_for
                    .filter(|owed| *owed != checkpoint_id),
                ..self
            },
            Verdict::Failed if of_the_head => Self {
                standing: Standing::VerificationFailed,
                ..self
            },
            Verdict::Matches | Verdict::Failed => self,
        }
    }

    pub fn with_incident(self, incident: Incident) -> Self {
        Self {
            incident,
            candidate_confirmed: self.candidate_confirmed && !incident.open(),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Matches,
    Differs,
    Failed,
}

impl Verdict {
    pub fn of(kept: LedgerVector, counted: LedgerVector) -> Self {
        if kept == counted {
            Self::Matches
        } else {
            Self::Differs
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Matches => "VERIFIED",
            Self::Differs => "SUM_MISMATCH",
            Self::Failed => "VERIFICATION_FAILED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lineage {
    pub root_checkpoint_id: i64,
    pub checkpoint_id: i64,
}

impl Lineage {
    pub fn holds(self, ancestor: Self) -> bool {
        self.root_checkpoint_id == ancestor.root_checkpoint_id
            && ancestor.checkpoint_id <= self.checkpoint_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generation {
    pub incarnation: String,
    pub system_identifier: Option<String>,
    pub timeline: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenerationSeen {
    Same,
    Changed,
    Unreadable,
}

impl Generation {
    pub fn seen_against(&self, known: Option<&Self>) -> GenerationSeen {
        let Some(known) = known else {
            return GenerationSeen::Changed;
        };
        let lost = (known.system_identifier.is_some() && self.system_identifier.is_none())
            || (known.timeline.is_some() && self.timeline.is_none());
        if lost {
            GenerationSeen::Unreadable
        } else if self == known {
            GenerationSeen::Same
        } else {
            GenerationSeen::Changed
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub checkpoint_id: i64,
    pub boundary: Boundary,
    pub vector: LedgerVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    Open(Head),
    Quarantined {
        checkpoint_id: i64,
        boundary: Boundary,
    },
}

impl Tip {
    pub fn checkpoint_id(self) -> i64 {
        match self {
            Self::Open(head) => head.checkpoint_id,
            Self::Quarantined { checkpoint_id, .. } => checkpoint_id,
        }
    }

    pub fn boundary(self) -> Boundary {
        match self {
            Self::Open(head) => head.boundary,
            Self::Quarantined { boundary, .. } => boundary,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainState {
    pub head: Option<Tip>,
    pub facts: Facts,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Stopped(Stop),
    Quarantined,
    CutOffBehind,
    GenerationUnreadable,
    GenerationChanged,
    WatermarkRegressed,
}

impl Held {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stopped(_) => "CHAIN_STOPPED",
            Self::Quarantined => "QUARANTINED",
            Self::CutOffBehind => "CUT_OFF_BEHIND",
            Self::GenerationUnreadable => "GENERATION_UNREADABLE",
            Self::GenerationChanged => "GENERATION_CHANGED",
            Self::WatermarkRegressed => "WATERMARK_REGRESSED",
        }
    }

    pub fn stops(self) -> Option<Stop> {
        match self {
            Self::Stopped(_) | Self::Quarantined | Self::CutOffBehind => None,
            Self::GenerationUnreadable | Self::GenerationChanged => Some(Stop::GenerationUnknown),
            Self::WatermarkRegressed => Some(Stop::WatermarkRegressed),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Root { new_generation: bool },
    Extend(Head),
    Behind(Head),
    Quarantined(Boundary),
    Observe(Held),
}

impl Plan {
    pub fn of(chain: &ChainState, seen: GenerationSeen, cut_off: OffsetDateTime) -> Self {
        if let (Some(_), Some(stop)) = (chain.head, chain.facts.stopped) {
            return Self::Observe(Held::Stopped(stop));
        }
        match (seen, chain.head) {
            (GenerationSeen::Unreadable, _) => Self::Observe(Held::GenerationUnreadable),
            (GenerationSeen::Changed, Some(Tip::Quarantined { .. })) => {
                Self::Observe(Held::GenerationChanged)
            }
            (GenerationSeen::Changed, _) => Self::Root {
                new_generation: true,
            },
            (GenerationSeen::Same, None) => Self::Root {
                new_generation: false,
            },
            (GenerationSeen::Same, Some(Tip::Quarantined { boundary, .. })) => {
                Self::Quarantined(boundary)
            }
            (GenerationSeen::Same, Some(Tip::Open(head))) if cut_off < head.boundary.cut_off => {
                Self::Behind(head)
            }
            (GenerationSeen::Same, Some(Tip::Open(head))) => Self::Extend(head),
        }
    }

    pub fn head(self) -> Option<Boundary> {
        match self {
            Self::Extend(head) => Some(head.boundary),
            Self::Root { .. } | Self::Behind(_) | Self::Quarantined(_) | Self::Observe(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub prefix: LedgerVector,
    pub closed_since: LedgerVector,
    pub dated_since: LedgerVector,
    pub tail: LedgerVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Root {
        vector: LedgerVector,
        new_generation: bool,
    },
    Increment {
        on: Head,
        closed_since: LedgerVector,
        dated_since: LedgerVector,
        vector: LedgerVector,
    },
    Held(Held),
}

impl Step {
    pub fn settled(plan: Plan, watermark: PostingXid, parts: &Parts) -> Result<Self, Overflow> {
        Ok(match plan {
            Plan::Root { new_generation } => Self::Root {
                vector: parts.prefix,
                new_generation,
            },
            Plan::Extend(head) | Plan::Behind(head) if watermark < head.boundary.watermark => {
                Self::Held(Held::WatermarkRegressed)
            }
            Plan::Quarantined(boundary) if watermark < boundary.watermark => {
                Self::Held(Held::WatermarkRegressed)
            }
            Plan::Quarantined(_) => Self::Held(Held::Quarantined),
            Plan::Behind(_) => Self::Held(Held::CutOffBehind),
            Plan::Extend(head) => Self::Increment {
                on: head,
                closed_since: parts.closed_since,
                dated_since: parts.dated_since,
                vector: head
                    .vector
                    .plus(parts.closed_since)
                    .and_then(|vector| vector.plus(parts.dated_since))
                    .ok_or(Overflow)?,
            },
            Plan::Observe(held) => Self::Held(held),
        })
    }

    pub fn total_with(&self, tail: LedgerVector) -> Result<Option<LedgerVector>, Overflow> {
        match self {
            Self::Root { vector, .. } | Self::Increment { vector, .. } => {
                vector.plus(tail).map(Some).ok_or(Overflow)
            }
            Self::Held(_) => Ok(None),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Original {
    pub step: Step,
    pub seen: GenerationSeen,
    pub generation_id: Option<i64>,
    pub watermark: PostingXid,
    pub last_trusted: Option<PostingXid>,
}

impl Original {
    pub fn baseline_generation(&self) -> Option<i64> {
        let read_its_generation = match self.step {
            Step::Root { .. } => true,
            Step::Increment { .. }
            | Step::Held(Held::Stopped(_) | Held::Quarantined | Held::CutOffBehind) => {
                self.seen == GenerationSeen::Same
            }
            Step::Held(
                Held::GenerationUnreadable | Held::GenerationChanged | Held::WatermarkRegressed,
            ) => false,
        };
        let not_behind = self.last_trusted.is_none_or(|last| self.watermark >= last);
        self.generation_id
            .filter(|_| read_its_generation && not_behind)
    }
}

pub fn revisable(baseline_generation_id: Option<i64>, watermark: Option<PostingXid>) -> bool {
    baseline_generation_id.is_some() && watermark.is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowEvidence {
    BothMatch,
    OldDiffers,
    NewDiffers,
    NotComparable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionMode {
    BeforeTheFence,
    LegacyWithShadow,
    Checkpoint,
    FullReference,
}

impl CompletionMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::BeforeTheFence => "BEFORE_THE_FENCE",
            Self::LegacyWithShadow => "LEGACY_WITH_SHADOW",
            Self::Checkpoint => "CHECKPOINT",
            Self::FullReference => "FULL_REFERENCE",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [
            Self::BeforeTheFence,
            Self::LegacyWithShadow,
            Self::Checkpoint,
            Self::FullReference,
        ]
        .into_iter()
        .find(|mode| mode.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundOriginal {
    pub evidence: ShadowEvidence,
    pub revisable: bool,
}

impl ShadowEvidence {
    pub fn named(name: &str) -> Option<Self> {
        [
            Self::BothMatch,
            Self::OldDiffers,
            Self::NewDiffers,
            Self::NotComparable,
        ]
        .into_iter()
        .find(|evidence| evidence.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::BothMatch => "BOTH_MATCH",
            Self::OldDiffers => "OLD_DIFFERS",
            Self::NewDiffers => "NEW_DIFFERS",
            Self::NotComparable => "NOT_COMPARABLE",
        }
    }

    pub fn of(old: &BankSums, new: Option<LedgerVector>, reference: Option<LedgerVector>) -> Self {
        match (new, reference) {
            (_, None) | (None, _) => Self::NotComparable,
            (Some(new), Some(reference)) if new != reference => Self::NewDiffers,
            (Some(_), Some(reference)) if *old != reference.sums => Self::OldDiffers,
            (Some(_), Some(_)) => Self::BothMatch,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines_whose_findings_were_all_settled_hold_no_incident_of_lines() {
        let settled = Incident {
            lines_unseen: 0,
            findings_unsettled: 0,
            reads_differ: true,
        };

        assert!(!settled.holds_lines());
        assert!(
            Incident {
                findings_unsettled: 1,
                ..settled
            }
            .holds_lines()
        );
        assert!(
            Incident {
                lines_unseen: 1,
                ..settled
            }
            .holds_lines()
        );
    }

    #[test]
    fn a_late_entry_is_any_change_of_the_seven_values_even_when_the_sums_cancel() {
        let before = vector([10, 0, 0, 5, 0, 2, 3]);
        let cancelled = vector([10, 0, 0, 5, 0, 4, 5]);

        assert_eq!(LateEntryCheck::of(before, before), LateEntryCheck::NoChange);
        assert_eq!(
            LateEntryCheck::of(before, cancelled),
            LateEntryCheck::LateEntry
        );
    }

    #[test]
    fn a_revision_adds_the_tail_of_now_to_the_closed_part_of_the_accepted_basis() {
        let reference = vector([100, 20, -30, 7, 4, 10, 15]);
        let tail = vector([10, 0, 0, 2, 0, 1, 2]);
        let original = Basis {
            total: reference,
            tail,
        };
        let now = vector([25, 0, -5, 2, 1, 3, 5]);

        let revised = Revised::of(reference, original, now).unwrap();

        assert_eq!(revised.total, vector([115, 20, -35, 7, 5, 12, 18]));
        assert_eq!(
            revised.changed_from_the_original,
            vector([15, 0, -5, 0, 1, 2, 3])
        );
        assert_eq!(
            revised.changed_from_the_last_accepted,
            vector([15, 0, -5, 0, 1, 2, 3])
        );

        let again = Revised::of(
            reference,
            Basis {
                total: revised.total,
                tail: now,
            },
            vector([30, 0, -5, 2, 1, 4, 6]),
        )
        .unwrap();

        assert_eq!(again.total, vector([120, 20, -35, 7, 5, 13, 19]));
        assert_eq!(
            again.changed_from_the_original,
            vector([20, 0, -5, 0, 1, 3, 4])
        );
        assert_eq!(
            again.changed_from_the_last_accepted,
            vector([5, 0, 0, 0, 0, 1, 1])
        );
    }

    #[test]
    fn a_revision_after_a_recount_starts_from_the_recounted_pair_and_not_from_the_original() {
        let original = Basis {
            total: vector([100, 0, 0, 0, 0, 1, 1]),
            tail: vector([0, 0, 0, 0, 0, 0, 0]),
        };
        let recounted = Basis {
            total: vector([107, 0, 0, 0, 0, 2, 2]),
            tail: vector([10, 0, 0, 0, 0, 1, 1]),
        };

        let revised =
            Revised::of(original.total, recounted, vector([15, 0, 0, 0, 0, 2, 2])).unwrap();

        assert_eq!(revised.total, vector([112, 0, 0, 0, 0, 3, 3]));
        assert_eq!(
            revised.changed_from_the_original,
            vector([12, 0, 0, 0, 0, 2, 2])
        );
        assert_eq!(
            revised.changed_from_the_last_accepted,
            vector([5, 0, 0, 0, 0, 1, 1])
        );
    }

    #[test]
    fn a_recount_whose_total_is_the_same_keeps_a_new_pair_and_writes_no_revision() {
        let original = Basis {
            total: vector([100, 0, 0, 0, 0, 2, 2]),
            tail: vector([10, 0, 0, 0, 0, 1, 1]),
        };

        let recounted = Recounted::of(
            original.total,
            original,
            vector([97, 0, 0, 0, 0, 1, 1]),
            vector([3, 0, 0, 0, 0, 1, 1]),
        )
        .unwrap();

        assert_eq!(recounted.revised, None);
        assert_eq!(recounted.basis.total, original.total);
        assert_eq!(recounted.basis.tail, vector([3, 0, 0, 0, 0, 1, 1]));
        let later = vector([8, 0, 0, 0, 0, 1, 1]);
        assert_eq!(
            Revised::of(original.total, recounted.basis, later)
                .unwrap()
                .total,
            vector([105, 0, 0, 0, 0, 2, 2])
        );
        assert_eq!(
            Revised::of(original.total, original, later).unwrap().total,
            vector([98, 0, 0, 0, 0, 2, 2])
        );
    }

    #[test]
    fn a_recount_whose_total_differs_is_a_revision_from_the_original_and_the_last_accepted() {
        let original = Basis {
            total: vector([100, 0, 0, 0, 0, 1, 1]),
            tail: vector([0, 0, 0, 0, 0, 0, 0]),
        };
        let accepted = Basis {
            total: vector([104, 0, 0, 0, 0, 2, 2]),
            tail: vector([4, 0, 0, 0, 0, 1, 1]),
        };

        let recounted = Recounted::of(
            original.total,
            accepted,
            vector([97, 0, 0, 0, 0, 1, 1]),
            vector([10, 0, 0, 0, 0, 1, 1]),
        )
        .unwrap();

        assert_eq!(
            recounted.revised,
            Some(Revised {
                total: vector([107, 0, 0, 0, 0, 2, 2]),
                changed_from_the_original: vector([7, 0, 0, 0, 0, 1, 1]),
                changed_from_the_last_accepted: vector([3, 0, 0, 0, 0, 0, 0]),
            })
        );
        assert_eq!(
            recounted.basis,
            Basis {
                total: vector([107, 0, 0, 0, 0, 2, 2]),
                tail: vector([10, 0, 0, 0, 0, 1, 1]),
            }
        );
    }

    #[test]
    fn a_revision_that_does_not_fit_in_a_bigint_is_not_written() {
        let reference = vector([i64::MAX, 0, 0, 0, 0, 1, 1]);
        let tail = vector([-1, 0, 0, 0, 0, 0, 0]);

        assert_eq!(
            Revised::of(
                reference,
                Basis {
                    total: reference,
                    tail
                },
                vector([1, 0, 0, 0, 0, 0, 0])
            ),
            None
        );
    }

    fn vector(columns: [i64; 7]) -> LedgerVector {
        LedgerVector::from_columns(&columns).unwrap()
    }

    use std::collections::BTreeSet;

    use proptest::{collection::vec, prelude::*};
    use time::{Duration, OffsetDateTime};

    use super::*;

    #[derive(Clone, Debug)]
    struct Transaction {
        starts: u32,
        takes_an_id_after: u32,
        lasts: u32,
        commits: bool,
        entries: Vec<(i64, u8, bool, i64)>,
    }

    #[derive(Clone, Debug)]
    struct Assigned {
        xid: Option<PostingXid>,
        id_at: u32,
        ends: u32,
        commits: bool,
        entries: Vec<(OffsetDateTime, LedgerVector)>,
    }

    const LEGACY: u32 = 0;
    const FIRST_ID: u64 = 1000;

    fn at(minute: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::minutes(minute)
    }

    fn category(drawn: u8) -> Category {
        match drawn % 4 {
            0 => Category::Opening,
            1 => Category::Remittance,
            2 => Category::Payout,
            _ => Category::Other,
        }
    }

    fn assigned(legacy: &[(i64, u8, bool, i64)], drawn: &[Transaction]) -> Vec<Assigned> {
        let mut ordered: Vec<&Transaction> = drawn.iter().collect();
        ordered.sort_by_key(|transaction| transaction.starts + transaction.takes_an_id_after);
        let mut all = vec![Assigned {
            xid: None,
            id_at: LEGACY,
            ends: LEGACY,
            commits: true,
            entries: legacy
                .iter()
                .map(|(minute, kind, held, moved)| {
                    (
                        at(*minute),
                        LedgerVector::of_entry(category(*kind), *held, *moved, 1),
                    )
                })
                .collect(),
        }];
        for (number, transaction) in ordered.into_iter().enumerate() {
            let id_at = transaction.starts + transaction.takes_an_id_after;
            all.push(Assigned {
                xid: Some(PostingXid::new(FIRST_ID + number as u64)),
                id_at,
                ends: id_at + transaction.lasts,
                commits: transaction.commits,
                entries: transaction
                    .entries
                    .iter()
                    .map(|(minute, kind, held, moved)| {
                        (
                            at(i64::from(transaction.starts) + minute),
                            LedgerVector::of_entry(category(*kind), *held, *moved, 2),
                        )
                    })
                    .collect(),
            });
        }
        all
    }

    fn watermark_at(all: &[Assigned], time: u32) -> PostingXid {
        let running = all
            .iter()
            .filter(|transaction| transaction.id_at <= time && time < transaction.ends)
            .filter_map(|transaction| transaction.xid)
            .min();
        running.unwrap_or_else(|| {
            let next = all
                .iter()
                .filter(|transaction| transaction.id_at <= time)
                .filter_map(|transaction| transaction.xid)
                .max()
                .map_or(FIRST_ID, |xid| xid.0 + 1);
            PostingXid::new(next)
        })
    }

    fn visible_at(
        all: &[Assigned],
        time: u32,
    ) -> Vec<(Option<PostingXid>, OffsetDateTime, LedgerVector)> {
        all.iter()
            .filter(|transaction| transaction.commits && transaction.ends <= time)
            .flat_map(|transaction| {
                transaction
                    .entries
                    .iter()
                    .map(|(recorded_at, vector)| (transaction.xid, *recorded_at, *vector))
            })
            .collect()
    }

    fn read(
        all: &[Assigned],
        time: u32,
        head: Option<Boundary>,
        cut_off: OffsetDateTime,
    ) -> (PostingXid, Parts, LedgerVector) {
        let watermark = watermark_at(all, time);
        let mut parts = Parts::default();
        let mut reference = LedgerVector::default();
        for (xid, recorded_at, vector) in visible_at(all, time) {
            if recorded_at < cut_off {
                reference = reference.plus(vector).unwrap();
            }
            let part = match part_of(xid, recorded_at, head, watermark, cut_off) {
                Part::Prefix => &mut parts.prefix,
                Part::ClosedSince => &mut parts.closed_since,
                Part::DatedSince => &mut parts.dated_since,
                Part::Tail => &mut parts.tail,
                Part::AfterTheCutOff => continue,
            };
            *part = part.plus(vector).unwrap();
        }
        (watermark, parts, reference)
    }

    fn entry() -> impl Strategy<Value = (i64, u8, bool, i64)> {
        (-30i64..60, any::<u8>(), any::<bool>(), -500i64..500)
    }

    fn transaction() -> impl Strategy<Value = Transaction> {
        (
            1u32..200,
            0u32..20,
            0u32..80,
            prop_oneof![4 => Just(true), 1 => Just(false)],
            vec(entry(), 1..4),
        )
            .prop_map(
                |(starts, takes_an_id_after, lasts, commits, entries)| Transaction {
                    starts,
                    takes_an_id_after,
                    lasts,
                    commits,
                    entries,
                },
            )
    }

    fn comparisons() -> impl Strategy<Value = Vec<(u32, i64)>> {
        vec((1u32..320, -10i64..300), 1..8).prop_map(|mut drawn| {
            drawn.sort_by_key(|(time, _)| *time);
            drawn
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        #[test]
        fn the_head_and_the_tail_of_each_comparison_are_the_whole_ledger_before_its_cut_off(
            legacy in vec(entry(), 0..4),
            drawn in vec(transaction(), 0..14),
            comparisons in comparisons(),
        ) {
            let all = assigned(&legacy, &drawn);
            let mut chain = ChainState { head: None, facts: Facts::FIRST, revision: 0 };
            let mut watermarks = Vec::new();
            for (number, (time, cut_off)) in comparisons.into_iter().enumerate() {
                let cut_off = at(cut_off);
                let plan = Plan::of(&chain, GenerationSeen::Same, cut_off);
                let (watermark, parts, reference) = read(&all, time, plan.head(), cut_off);
                watermarks.push(watermark);
                let step = Step::settled(plan, watermark, &parts).unwrap();
                match step {
                    Step::Root { vector, .. } | Step::Increment { vector, .. } => {
                        prop_assert_eq!(vector.plus(parts.tail), Some(reference), "comparison {}", number);
                        prop_assert_eq!(step.total_with(parts.tail), Ok(Some(reference)));
                        chain.head = Some(Tip::Open(Head {
                            checkpoint_id: number as i64,
                            boundary: Boundary { watermark, cut_off },
                            vector,
                        }));
                        chain.revision += 1;
                    }
                    Step::Held(held) => {
                        prop_assert_eq!(held, Held::CutOffBehind);
                        prop_assert!(chain.head.is_some_and(|head| cut_off < head.boundary().cut_off));
                    }
                }
                if let Plan::Extend(head) = plan {
                    prop_assert_eq!(parts.prefix, head.vector, "the prefix of a head does not change");
                }
            }
            prop_assert!(watermarks.windows(2).all(|pair| pair[0] <= pair[1]));
        }

        #[test]
        fn every_visible_entry_before_the_cut_off_is_in_exactly_one_part(
            xid in proptest::option::of(0u64..50),
            recorded in -10i64..10,
            head in proptest::option::of((0u64..50, -10i64..10)),
            watermark in 0u64..50,
            cut_off in -10i64..10,
        ) {
            let head = head.map(|(watermark, cut_off)| Boundary {
                watermark: PostingXid::new(watermark),
                cut_off: at(cut_off),
            });
            let part = part_of(xid.map(PostingXid::new), at(recorded), head, PostingXid::new(watermark), at(cut_off));
            let before_the_cut_off = recorded < cut_off;
            prop_assert_eq!(part == Part::AfterTheCutOff, !before_the_cut_off);
            if before_the_cut_off {
                let below = xid.is_none_or(|xid| xid < watermark);
                prop_assert_eq!(part == Part::Tail, !below);
                if let Some(head) = head {
                    let closed = xid.is_none_or(|xid| xid < head.watermark.0) && at(recorded) < head.cut_off;
                    prop_assert_eq!(part == Part::Prefix, below && closed);
                }
            }
        }
    }

    fn original(step: Step, seen: GenerationSeen, last_trusted: Option<u64>) -> Original {
        Original {
            step,
            seen,
            generation_id: Some(7),
            watermark: PostingXid::new(500),
            last_trusted: last_trusted.map(PostingXid::new),
        }
    }

    #[test]
    fn an_original_trusts_its_generation_only_when_it_read_it_and_is_not_behind_the_last_trusted_one()
     {
        let root = Step::Root {
            vector: LedgerVector::default(),
            new_generation: true,
        };
        let stopped = Step::Held(Held::Stopped(Stop::WatermarkRegressed));
        let quarantined = Step::Held(Held::Quarantined);
        let changed = Step::Held(Held::GenerationChanged);
        let unreadable = Step::Held(Held::GenerationUnreadable);
        let regressed = Step::Held(Held::WatermarkRegressed);

        assert_eq!(
            [
                original(root, GenerationSeen::Changed, None).baseline_generation(),
                original(stopped, GenerationSeen::Same, Some(500)).baseline_generation(),
                original(stopped, GenerationSeen::Changed, None).baseline_generation(),
                original(stopped, GenerationSeen::Unreadable, None).baseline_generation(),
                original(stopped, GenerationSeen::Same, Some(501)).baseline_generation(),
                original(unreadable, GenerationSeen::Unreadable, None).baseline_generation(),
                original(regressed, GenerationSeen::Same, None).baseline_generation(),
                original(quarantined, GenerationSeen::Same, Some(500)).baseline_generation(),
                original(changed, GenerationSeen::Changed, None).baseline_generation(),
                Original {
                    generation_id: None,
                    ..original(root, GenerationSeen::Same, None)
                }
                .baseline_generation(),
            ],
            [
                Some(7),
                Some(7),
                None,
                None,
                None,
                None,
                None,
                Some(7),
                None,
                None
            ]
        );
        assert!(revisable(Some(7), Some(PostingXid::new(500))));
        assert!(!revisable(None, Some(PostingXid::new(500))));
        assert!(!revisable(Some(7), None));
    }

    #[test]
    fn a_watermark_behind_the_head_holds_the_chain() {
        let head = Head {
            checkpoint_id: 1,
            boundary: Boundary {
                watermark: PostingXid::new(100),
                cut_off: at(0),
            },
            vector: LedgerVector::default(),
        };
        let chain = ChainState {
            head: Some(Tip::Open(head)),
            facts: Facts {
                standing: Standing::Verified,
                ..Facts::FIRST
            },
            revision: 3,
        };
        let plan = Plan::of(&chain, GenerationSeen::Same, at(10));

        let step = Step::settled(plan, PostingXid::new(99), &Parts::default()).unwrap();

        assert_eq!(step, Step::Held(Held::WatermarkRegressed));
        assert_eq!(
            chain
                .facts
                .after_held(Held::WatermarkRegressed)
                .eligibility(),
            Eligibility::WatermarkRegressed
        );
        assert_eq!(step.total_with(LedgerVector::default()), Ok(None));
        let behind = Plan::of(&chain, GenerationSeen::Same, at(-10));
        assert_eq!(behind, Plan::Behind(head));
        assert_eq!(
            Step::settled(behind, PostingXid::new(99), &Parts::default()),
            Ok(Step::Held(Held::WatermarkRegressed))
        );
        assert_eq!(
            Step::settled(behind, PostingXid::new(100), &Parts::default()),
            Ok(Step::Held(Held::CutOffBehind))
        );
    }

    #[test]
    fn sums_that_do_not_fit_are_an_overflow_and_no_step() {
        let full = LedgerVector::of_entry(Category::Other, false, i64::MAX, 1);
        let one = LedgerVector::of_entry(Category::Other, false, 1, 1);
        let chain = ChainState {
            head: Some(Tip::Open(Head {
                checkpoint_id: 1,
                boundary: Boundary {
                    watermark: PostingXid::new(100),
                    cut_off: at(0),
                },
                vector: full,
            })),
            facts: Facts::FIRST,
            revision: 1,
        };
        let plan = Plan::of(&chain, GenerationSeen::Same, at(10));
        let parts = Parts {
            closed_since: one,
            ..Parts::default()
        };
        let root = Step::Root {
            vector: full,
            new_generation: false,
        };

        assert_eq!(full.plus(one), None);
        assert_eq!(
            Step::settled(plan, PostingXid::new(100), &parts),
            Err(Overflow)
        );
        assert_eq!(root.total_with(one), Err(Overflow));
    }

    #[test]
    fn a_generation_that_cannot_be_read_any_more_stops_the_chain_and_a_new_one_starts_a_root() {
        let known = Generation {
            incarnation: "a".to_owned(),
            system_identifier: Some("7".to_owned()),
            timeline: Some(1),
        };
        let unreadable = Generation {
            system_identifier: None,
            ..known.clone()
        };
        let promoted = Generation {
            timeline: Some(2),
            ..known.clone()
        };
        let first_seen = Generation {
            system_identifier: None,
            timeline: None,
            ..known.clone()
        };
        let chain = ChainState {
            head: None,
            facts: Facts::FIRST,
            revision: 0,
        };

        assert_eq!(known.seen_against(Some(&known)), GenerationSeen::Same);
        assert_eq!(
            unreadable.seen_against(Some(&known)),
            GenerationSeen::Unreadable
        );
        assert_eq!(promoted.seen_against(Some(&known)), GenerationSeen::Changed);
        assert_eq!(
            known.seen_against(Some(&first_seen)),
            GenerationSeen::Changed
        );
        assert_eq!(known.seen_against(None), GenerationSeen::Changed);
        assert_eq!(
            Plan::of(&chain, GenerationSeen::Unreadable, at(0)),
            Plan::Observe(Held::GenerationUnreadable)
        );
        assert_eq!(
            Plan::of(&chain, GenerationSeen::Changed, at(0)),
            Plan::Root {
                new_generation: true
            }
        );
        let stopped = ChainState {
            head: Some(Tip::Open(Head {
                checkpoint_id: 1,
                boundary: Boundary {
                    watermark: PostingXid::new(100),
                    cut_off: at(0),
                },
                vector: LedgerVector::default(),
            })),
            facts: Facts {
                stopped: Some(Stop::WatermarkRegressed),
                ..Facts::FIRST
            },
            revision: 2,
        };
        assert_eq!(
            Plan::of(&stopped, GenerationSeen::Changed, at(10)),
            Plan::Observe(Held::Stopped(Stop::WatermarkRegressed))
        );
    }

    #[test]
    fn only_a_new_total_equal_to_the_reference_of_its_snapshot_is_evidence() {
        let reference = LedgerVector::of_entry(Category::Other, false, 10, 1);
        let wrong = LedgerVector::of_entry(Category::Payout, false, 10, 1);

        assert_eq!(
            ShadowEvidence::of(&reference.sums, Some(reference), Some(reference)),
            ShadowEvidence::BothMatch
        );
        assert_eq!(
            ShadowEvidence::of(&wrong.sums, Some(reference), Some(reference)),
            ShadowEvidence::OldDiffers
        );
        assert_eq!(
            ShadowEvidence::of(&reference.sums, Some(wrong), Some(reference)),
            ShadowEvidence::NewDiffers
        );
        assert_eq!(
            ShadowEvidence::of(&reference.sums, None, Some(reference)),
            ShadowEvidence::NotComparable
        );
        assert_eq!(
            ShadowEvidence::of(&reference.sums, Some(reference), None),
            ShadowEvidence::NotComparable
        );
        let entries: BTreeSet<_> = Eligibility::ALL.iter().map(|state| state.name()).collect();
        assert_eq!(entries.len(), 8);
    }

    fn lineage(root_checkpoint_id: i64, checkpoint_id: i64) -> Lineage {
        Lineage {
            root_checkpoint_id,
            checkpoint_id,
        }
    }

    #[test]
    fn a_verification_certifies_only_the_head_it_read_and_a_mismatch_holds_whatever_the_head() {
        let kept = LedgerVector::of_entry(Category::Other, false, 10, 1);
        let moved = LedgerVector::of_entry(Category::Payout, false, 10, 1);
        assert_eq!(Verdict::of(kept, kept), Verdict::Matches);
        assert_eq!(Verdict::of(kept, moved), Verdict::Differs);
        let head = Some(lineage(1, 3));
        let unverified = Facts::FIRST;
        let verified = Facts {
            standing: Standing::Verified,
            ..Facts::FIRST
        };

        let after = |facts: Facts, checkpoint_id: i64, verdict: Verdict| {
            facts
                .after_verification(
                    checkpoint_id,
                    verdict,
                    Some(lineage(1, checkpoint_id)),
                    head,
                )
                .eligibility()
        };
        assert_eq!(
            after(unverified, 3, Verdict::Matches),
            Eligibility::Verified
        );
        assert_eq!(
            after(unverified, 2, Verdict::Matches),
            Eligibility::Unverified
        );
        assert_eq!(
            after(verified, 3, Verdict::Failed),
            Eligibility::VerificationFailed
        );
        assert_eq!(after(verified, 2, Verdict::Failed), Eligibility::Verified);
        assert_eq!(
            after(unverified, 2, Verdict::Differs),
            Eligibility::SumMismatch
        );
        assert_eq!(after(verified, 4, Verdict::Differs), Eligibility::Verified);
        let quarantined =
            unverified.after_verification(3, Verdict::Differs, Some(lineage(1, 3)), head);
        assert_eq!(quarantined.quarantined_from, Some(3));
        assert_eq!(
            after(quarantined, 3, Verdict::Matches),
            Eligibility::SumMismatch
        );
        assert_eq!(
            unverified
                .after_verification(3, Verdict::Failed, None, head)
                .eligibility(),
            Eligibility::VerificationFailed
        );
    }

    #[test]
    fn a_mismatch_at_the_same_boundary_keeps_the_candidate_and_one_at_an_ancestor_moves_the_boundary_and_drops_it()
     {
        let head = Some(lineage(1, 5));
        let pending = Facts {
            quarantined_from: Some(4),
            candidate_confirmed: true,
            ..Facts::FIRST
        };
        assert_eq!(pending.eligibility(), Eligibility::RebuildPending);

        let again = pending.after_verification(5, Verdict::Differs, Some(lineage(1, 5)), head);
        let earlier = pending.after_verification(2, Verdict::Differs, Some(lineage(1, 2)), head);

        assert_eq!(again, pending);
        assert_eq!(earlier.quarantined_from, Some(2));
        assert!(!earlier.candidate_confirmed);
        assert_eq!(earlier.eligibility(), Eligibility::SumMismatch);
    }

    #[test]
    fn a_state_names_every_fact_that_keeps_it_from_trust_and_a_verified_head_names_none() {
        let everything = Facts {
            stopped: Some(Stop::WatermarkRegressed),
            quarantined_from: Some(3),
            incident: Incident {
                lines_unseen: 1,
                findings_unsettled: 2,
                reads_differ: true,
            },
            candidate_confirmed: false,
            standing: Standing::VerificationFailed,
            verification_owed_for: Some(4),
        };
        let pending = Facts {
            quarantined_from: Some(3),
            candidate_confirmed: true,
            standing: Standing::Unverified,
            ..Facts::FIRST
        };
        let verified = Facts {
            standing: Standing::Verified,
            ..Facts::FIRST
        };

        assert_eq!(
            everything.blockers(),
            [
                "HISTORY_STOPPED",
                "FINDINGS_UNSETTLED",
                "LINES_UNSEEN",
                "READS_DIFFER",
                "QUARANTINED",
                "VERIFICATION_OWED",
                "VERIFICATION_FAILED"
            ]
        );
        assert_eq!(
            pending.blockers(),
            ["CANDIDATE_WAITS_FOR_APPROVAL", "HEAD_NOT_VERIFIED"]
        );
        assert!(verified.blockers().is_empty());
        assert!(verified.trusted());
    }

    #[test]
    fn the_eligibility_is_the_first_fact_that_applies() {
        let finding = Incident {
            findings_unsettled: 1,
            ..Incident::default()
        };
        let stopped_with_a_finding = Facts {
            stopped: Some(Stop::GenerationUnknown),
            incident: finding,
            quarantined_from: Some(1),
            ..Facts::FIRST
        };
        let pending = Facts {
            quarantined_from: Some(1),
            candidate_confirmed: true,
            ..Facts::FIRST
        };
        let quarantined_with_a_finding = pending.with_incident(finding);

        assert_eq!(
            stopped_with_a_finding.eligibility(),
            Eligibility::GenerationUnknown
        );
        assert!(!stopped_with_a_finding.extends_the_chain());
        assert!(!stopped_with_a_finding.repairs());
        assert_eq!(
            quarantined_with_a_finding.eligibility(),
            Eligibility::IntegrityFinding
        );
        assert!(!quarantined_with_a_finding.repairs());
        let closed = quarantined_with_a_finding.with_incident(Incident::default());
        assert_eq!(closed.quarantined_from, Some(1));
        assert_eq!(closed.eligibility(), Eligibility::SumMismatch);
        assert!(closed.repairs());
        assert!(!closed.extends_the_chain());
        assert_eq!(
            Facts {
                incident: Incident {
                    lines_unseen: 1,
                    ..Incident::default()
                },
                standing: Standing::Verified,
                ..Facts::FIRST
            }
            .eligibility(),
            Eligibility::IntegrityFinding
        );
        assert!(
            Facts {
                incident: finding,
                ..Facts::FIRST
            }
            .extends_the_chain()
        );
        assert!(
            stopped_with_a_finding
                .with_incident(Incident::default())
                .stopped
                .is_some()
        );
    }

    #[test]
    fn a_quarantined_chain_is_observed_and_not_extended_and_a_writer_that_changed_stops_it() {
        let boundary = Boundary {
            watermark: PostingXid::new(100),
            cut_off: at(0),
        };
        let quarantined = ChainState {
            head: Some(Tip::Quarantined {
                checkpoint_id: 4,
                boundary,
            }),
            facts: Facts {
                quarantined_from: Some(4),
                ..Facts::FIRST
            },
            revision: 5,
        };
        let plan = Plan::of(&quarantined, GenerationSeen::Same, at(10));

        assert_eq!(plan, Plan::Quarantined(boundary));
        assert_eq!(
            Step::settled(plan, PostingXid::new(100), &Parts::default()),
            Ok(Step::Held(Held::Quarantined))
        );
        assert_eq!(
            Step::settled(plan, PostingXid::new(99), &Parts::default()),
            Ok(Step::Held(Held::WatermarkRegressed))
        );
        assert_eq!(plan.head(), None);
        assert_eq!(
            Plan::of(&quarantined, GenerationSeen::Changed, at(10)),
            Plan::Observe(Held::GenerationChanged)
        );
        assert_eq!(
            Plan::of(&quarantined, GenerationSeen::Unreadable, at(10)),
            Plan::Observe(Held::GenerationUnreadable)
        );
        assert_eq!(
            quarantined
                .facts
                .after_held(Held::GenerationChanged)
                .eligibility(),
            Eligibility::GenerationUnknown
        );
        assert_eq!(
            quarantined.facts.after_held(Held::Quarantined),
            quarantined.facts
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum Event {
        Root,
        Increment,
        Held(Held),
        Verified(Verdict, u8),
        Incident(Incident),
        Confirmed,
    }

    fn event() -> impl Strategy<Value = Event> {
        prop_oneof![
            Just(Event::Root),
            Just(Event::Increment),
            prop_oneof![
                Just(Held::Quarantined),
                Just(Held::CutOffBehind),
                Just(Held::GenerationUnreadable),
                Just(Held::GenerationChanged),
                Just(Held::WatermarkRegressed),
            ]
            .prop_map(Event::Held),
            (
                prop_oneof![
                    Just(Verdict::Matches),
                    Just(Verdict::Differs),
                    Just(Verdict::Failed)
                ],
                0..3u8
            )
                .prop_map(|(verdict, back)| Event::Verified(verdict, back)),
            (0..2i64, 0..2i64, any::<bool>()).prop_map(
                |(lines_unseen, findings_unsettled, reads_differ)| {
                    Event::Incident(Incident {
                        lines_unseen,
                        findings_unsettled,
                        reads_differ,
                    })
                }
            ),
            Just(Event::Confirmed),
        ]
    }

    proptest! {
        #[test]
        fn verified_is_reached_only_by_a_verification_of_the_head_since_its_last_step(
            events in vec(event(), 1..40)
        ) {
            let mut facts = Facts::FIRST;
            let mut head: Option<i64> = None;
            let mut next_id = 1;
            let mut verified_head: Option<i64> = None;
            for event in events {
                match event {
                    Event::Root if facts.stopped.is_none() => {
                        head = Some(next_id);
                        facts = facts.after_a_root(next_id);
                        next_id += 1;
                        verified_head = None;
                    }
                    Event::Increment if head.is_some() && facts.extends_the_chain() => {
                        head = Some(next_id);
                        facts = facts.after_an_increment(next_id);
                        next_id += 1;
                        verified_head = None;
                    }
                    Event::Root | Event::Increment => {}
                    Event::Held(held) => facts = facts.after_held(held),
                    Event::Verified(verdict, back) => {
                        let Some(current) = head else { continue };
                        let checkpoint_id = (current - i64::from(back)).max(1);
                        facts = facts.after_verification(
                            checkpoint_id,
                            verdict,
                            Some(lineage(1, checkpoint_id)),
                            Some(lineage(1, current)),
                        );
                        if verdict == Verdict::Matches && checkpoint_id == current {
                            verified_head = Some(current);
                        }
                        if verdict == Verdict::Failed && checkpoint_id == current {
                            verified_head = None;
                        }
                    }
                    Event::Incident(incident) => facts = facts.with_incident(incident),
                    Event::Confirmed if facts.repairs() => {
                        facts = Facts { candidate_confirmed: true, ..facts };
                    }
                    Event::Confirmed => {}
                }
                if facts.trusted() {
                    prop_assert_eq!(verified_head, head);
                    prop_assert!(facts.extends_the_chain());
                }
                if facts.eligibility() == Eligibility::RebuildPending {
                    prop_assert!(facts.quarantined_from.is_some());
                    prop_assert!(!facts.incident.open());
                }
                if let Some(owed) = facts.verification_owed_for {
                    prop_assert_eq!(Some(owed), head);
                }
            }
        }
    }

    #[test]
    fn a_checkpoint_holds_its_ancestors_of_the_same_root_only() {
        let head = Lineage {
            root_checkpoint_id: 3,
            checkpoint_id: 7,
        };
        assert!(head.holds(head));
        assert!(head.holds(Lineage {
            root_checkpoint_id: 3,
            checkpoint_id: 3
        }));
        assert!(!head.holds(Lineage {
            root_checkpoint_id: 3,
            checkpoint_id: 8
        }));
        assert!(!head.holds(Lineage {
            root_checkpoint_id: 1,
            checkpoint_id: 2
        }));
    }
}
