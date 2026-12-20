use time::{Date, OffsetDateTime};

use super::checkpoint::{Boundary, Eligibility, Facts, LedgerVector};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Increment {
    pub closed_since: LedgerVector,
    pub dated_since: LedgerVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub checkpoint_id: i64,
    pub built_on: Option<i64>,
    pub root: Option<i64>,
    pub generation_id: i64,
    pub algorithm_version: i32,
    pub boundary: Boundary,
    pub summed: LedgerVector,
    pub increment: Option<Increment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recounted {
    Root(LedgerVector),
    Increment(Increment),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broken {
    Lineage,
    Overflow,
    Unreadable,
    NothingFound,
    Disposed,
}

impl Broken {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lineage => "LINEAGE_BROKEN",
            Self::Overflow => "SUMS_OVERFLOW",
            Self::Unreadable => "STEP_UNREADABLE",
            Self::NothingFound => "NOTHING_FOUND",
            Self::Disposed => "READS_DISPOSED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walked {
    Valid(LedgerVector),
    Invalid,
    Broken(Broken),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    FromStep(i64),
    Root(Broken),
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Self::FromStep(_) => "FROM_STEP",
            Self::Root(_) => "ROOT",
        }
    }

    pub fn located(self) -> (Option<i64>, Option<&'static str>) {
        match self {
            Self::FromStep(step) => (Some(step), None),
            Self::Root(broken) => (None, Some(broken.name())),
        }
    }
}

impl Link {
    fn follows(&self, parent: &Self) -> bool {
        self.built_on == Some(parent.checkpoint_id)
            && self.root == Some(parent.root.unwrap_or(parent.checkpoint_id))
            && self.generation_id == parent.generation_id
            && self.algorithm_version == parent.algorithm_version
            && self.boundary.watermark >= parent.boundary.watermark
            && self.boundary.cut_off >= parent.boundary.cut_off
    }

    pub fn walked(&self, parent: Option<(&Self, LedgerVector)>, recounted: Recounted) -> Walked {
        match (parent, self.increment, recounted) {
            (None, None, Recounted::Root(counted)) if self.built_on.is_none() => {
                if self.summed == counted {
                    Walked::Valid(counted)
                } else {
                    Walked::Invalid
                }
            }
            (Some((parent, prefix)), Some(kept), Recounted::Increment(now))
                if self.follows(parent) =>
            {
                let Some(expected) = prefix
                    .plus(now.closed_since)
                    .and_then(|sum| sum.plus(now.dated_since))
                else {
                    return Walked::Broken(Broken::Overflow);
                };
                if kept == now && self.summed == expected {
                    Walked::Valid(expected)
                } else {
                    Walked::Invalid
                }
            }
            _ => Walked::Broken(Broken::Lineage),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairState {
    Locating,
    Reading,
    Confirmed,
    ReadsDiffer,
}

impl RepairState {
    pub const OPEN: [Self; 4] = [
        Self::Locating,
        Self::Reading,
        Self::Confirmed,
        Self::ReadsDiffer,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Locating => "LOCATING",
            Self::Reading => "READING",
            Self::Confirmed => "CONFIRMED",
            Self::ReadsDiffer => "READS_DIFFER",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::OPEN.into_iter().find(|state| state.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairRun {
    NothingToRepair,
    AnotherInstance,
    Fenced,
    Stopped,
    Superseded,
    Locating,
    Located(Scope),
    Reading,
    Confirmed,
    ReadsDiffer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadView {
    pub checkpoint_id: i64,
    pub origin: String,
    pub watermark: String,
    pub cut_off: OffsetDateTime,
    pub summed: Option<LedgerVector>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadView {
    pub ordinal: i32,
    pub vector: Option<LedgerVector>,
    pub complete: bool,
    pub scan_finished: bool,
    pub lines_not_of_their_entry: Option<i64>,
    pub lines_unseen: Option<i64>,
    pub findings_unsettled: Option<i64>,
    pub failure: Option<String>,
    pub read_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateView {
    pub candidate_id: i64,
    pub vector: LedgerVector,
    pub pending_revision: i64,
    pub confirmed_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairView {
    pub repair_id: i64,
    pub state: RepairState,
    pub quarantined_from: i64,
    pub scope: Option<String>,
    pub scope_reason: Option<String>,
    pub earliest_invalid_checkpoint_id: Option<i64>,
    pub cursor_checkpoint_id: Option<i64>,
    pub last_failure: Option<String>,
    pub started_at: OffsetDateTime,
    pub changed_at: OffsetDateTime,
    pub reads_kept: i64,
    pub reads: Vec<ReadView>,
    pub candidate: Option<CandidateView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrityEvent {
    pub event: String,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrityFinding {
    pub finding_id: i64,
    pub line_id: i64,
    pub entry_key: String,
    pub account_type: String,
    pub amount: i64,
    pub found_by: String,
    pub found_at: OffsetDateTime,
    pub settled: bool,
    pub events: Vec<IntegrityEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owing {
    Coverage,
    Revision,
    Recount,
}

impl Owing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Coverage => "COVERAGE",
            Self::Revision => "REVISION",
            Self::Recount => "RECOUNT",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Coverage, Self::Revision, Self::Recount]
            .into_iter()
            .find(|owing| owing.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owed {
    pub id: i64,
    pub owing: Owing,
    pub reason: String,
    pub generation_id: i64,
    pub first_day: Option<Date>,
    pub next_day: Option<Date>,
    pub last_day: Option<Date>,
    pub since: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointView {
    pub revision: i64,
    pub eligibility: Eligibility,
    pub facts: Facts,
    pub head: Option<HeadView>,
    pub repair: Option<RepairView>,
    pub findings: Vec<IntegrityFinding>,
    pub works_open: i64,
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::domain::checkpoint::PostingXid;

    fn vector(total: i64) -> LedgerVector {
        LedgerVector::from_columns(&[total, 0, 0, 0, 0, 0, 0]).unwrap()
    }

    fn root(summed: i64) -> Link {
        Link {
            checkpoint_id: 1,
            built_on: None,
            root: None,
            generation_id: 7,
            algorithm_version: 1,
            boundary: Boundary {
                watermark: PostingXid::new(100),
                cut_off: datetime!(2026-01-10 15:00 UTC),
            },
            summed: vector(summed),
            increment: None,
        }
    }

    fn step(parent: &Link, summed: i64, closed: i64, dated: i64) -> Link {
        Link {
            checkpoint_id: parent.checkpoint_id + 1,
            built_on: Some(parent.checkpoint_id),
            root: Some(parent.root.unwrap_or(parent.checkpoint_id)),
            boundary: Boundary {
                watermark: PostingXid::new(200),
                cut_off: datetime!(2026-01-11 15:00 UTC),
            },
            summed: vector(summed),
            increment: Some(Increment {
                closed_since: vector(closed),
                dated_since: vector(dated),
            }),
            ..*parent
        }
    }

    fn now(closed: i64, dated: i64) -> Recounted {
        Recounted::Increment(Increment {
            closed_since: vector(closed),
            dated_since: vector(dated),
        })
    }

    #[test]
    fn a_root_is_valid_when_it_kept_what_its_closed_set_counts_now() {
        assert_eq!(
            root(100).walked(None, Recounted::Root(vector(100))),
            Walked::Valid(vector(100))
        );
        assert_eq!(
            root(105).walked(None, Recounted::Root(vector(100))),
            Walked::Invalid
        );
    }

    #[test]
    fn an_increment_is_valid_only_on_the_validated_prefix_and_what_it_adds_now() {
        let parent = root(100);
        let valid = step(&parent, 110, 7, 3);
        let prefix_kept_wrong = step(&parent, 115, 7, 3);
        let part_kept_wrong = step(&parent, 110, 8, 2);

        assert_eq!(
            valid.walked(Some((&parent, vector(100))), now(7, 3)),
            Walked::Valid(vector(110))
        );
        assert_eq!(
            prefix_kept_wrong.walked(Some((&parent, vector(100))), now(7, 3)),
            Walked::Invalid
        );
        assert_eq!(
            part_kept_wrong.walked(Some((&parent, vector(100))), now(7, 3)),
            Walked::Invalid
        );
    }

    #[test]
    fn a_step_on_another_parent_root_generation_or_an_earlier_boundary_breaks_the_lineage() {
        let parent = root(100);
        let valid = step(&parent, 110, 7, 3);
        let broken = [
            Link {
                built_on: Some(9),
                ..valid
            },
            Link {
                root: Some(9),
                ..valid
            },
            Link {
                generation_id: 8,
                ..valid
            },
            Link {
                boundary: Boundary {
                    watermark: PostingXid::new(99),
                    ..valid.boundary
                },
                ..valid
            },
            Link {
                increment: None,
                ..valid
            },
        ];

        for link in broken {
            assert_eq!(
                link.walked(Some((&parent, vector(100))), now(7, 3)),
                Walked::Broken(Broken::Lineage),
                "{link:?}"
            );
        }
        assert_eq!(
            valid.walked(None, Recounted::Root(vector(110))),
            Walked::Broken(Broken::Lineage)
        );
    }
}
