use std::fmt::Write as _;

use sha2::{Digest, Sha256};

pub const FINDINGS_A_REQUEST: usize = 100;
pub const DIGEST_VERSION: i16 = 1;
pub const LONGEST_TRACKED_AT: usize = 200;
pub const LONGEST_EXPLANATION: usize = 1000;
pub const LONGEST_DISPOSITION: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    SettlementManager,
    SettlementAdmin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    ApproveCandidate,
    RecordFindingEvents,
    DisposeReads,
    RestartHistory,
    EndObligation,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Self::ApproveCandidate => "APPROVE_CANDIDATE",
            Self::RecordFindingEvents => "RECORD_FINDING_EVENTS",
            Self::DisposeReads => "DISPOSE_READS",
            Self::RestartHistory => "RESTART_HISTORY",
            Self::EndObligation => "END_OBLIGATION",
        }
    }

    pub fn needs(self) -> Grant {
        match self {
            Self::ApproveCandidate => Grant::SettlementManager,
            Self::RecordFindingEvents
            | Self::DisposeReads
            | Self::RestartHistory
            | Self::EndObligation => Grant::SettlementAdmin,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingEvent {
    Reported,
    AcceptedAsPosted,
}

impl FindingEvent {
    pub fn name(self) -> &'static str {
        match self {
            Self::Reported => "REPORTED",
            Self::AcceptedAsPosted => "ACCEPTED_AS_POSTED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Reported, Self::AcceptedAsPosted]
            .into_iter()
            .find(|event| event.name() == name)
    }

    pub fn closes(self) -> bool {
        self == Self::AcceptedAsPosted
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepSent {
    ApproveCandidate {
        candidate_id: i64,
    },
    RecordFindingEvents {
        event: FindingEvent,
        finding_ids: Vec<i64>,
        tracked_at: Option<String>,
        explanation: Option<String>,
    },
    DisposeReads {
        repair_id: i64,
        disposition: String,
    },
    RestartHistory,
    EndObligation {
        obligation_id: i64,
    },
}

impl StepSent {
    pub fn step(&self) -> Step {
        match self {
            Self::ApproveCandidate { .. } => Step::ApproveCandidate,
            Self::RecordFindingEvents { .. } => Step::RecordFindingEvents,
            Self::DisposeReads { .. } => Step::DisposeReads,
            Self::RestartHistory => Step::RestartHistory,
            Self::EndObligation { .. } => Step::EndObligation,
        }
    }

    pub fn target(&self) -> String {
        match self {
            Self::ApproveCandidate { candidate_id } => format!("candidate:{candidate_id}"),
            Self::RecordFindingEvents { finding_ids, .. } => {
                let mut target = String::from("findings:");
                for (index, finding_id) in finding_ids.iter().enumerate() {
                    if index > 0 {
                        target.push(',');
                    }
                    let _ = write!(target, "{finding_id}");
                }
                target
            }
            Self::DisposeReads { repair_id, .. } => format!("repair:{repair_id}"),
            Self::RestartHistory => "history".to_owned(),
            Self::EndObligation { obligation_id } => format!("obligation:{obligation_id}"),
        }
    }

    fn members(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::RecordFindingEvents {
                event,
                tracked_at,
                explanation,
                ..
            } => vec![
                ("event", event.name().to_owned()),
                ("trackedAt", tracked_at.clone().unwrap_or_default()),
                ("explanation", explanation.clone().unwrap_or_default()),
            ],
            Self::DisposeReads { disposition, .. } => vec![("disposition", disposition.clone())],
            Self::ApproveCandidate { .. } | Self::RestartHistory | Self::EndObligation { .. } => {
                Vec::new()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepAnswer {
    pub json: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepAsked {
    pub request_id: uuid::Uuid,
    pub staff: String,
    pub reason: String,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub staff: String,
    pub step: Step,
    pub target: String,
    pub digest: String,
}

impl Asked {
    pub fn of(asked: &StepAsked, sent: &StepSent) -> Self {
        let mut canonical = format!(
            "v{DIGEST_VERSION}\naction={}\ntarget={}\nrevision={}\nreason={}",
            sent.step().name(),
            sent.target(),
            asked.revision,
            escaped(&asked.reason)
        );
        for (name, value) in sent.members() {
            let _ = write!(canonical, "\n{name}={}", escaped(&value));
        }
        let digest = Sha256::digest(canonical.as_bytes());
        let mut hex = String::with_capacity(64);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        Self {
            staff: asked.staff.clone(),
            step: sent.step(),
            target: sent.target(),
            digest: hex,
        }
    }

    pub fn same_as(&self, staff: &str, digest: &str) -> bool {
        self.staff == staff && self.digest == digest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepRefused {
    Activated,
    Busy,
    RequestReused,
    StateMoved,
    NotFound(&'static str),
    Conflict(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepFailed {
    Refused(StepRefused),
    StoreFailed,
}

fn escaped(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\n', "\\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecountRun {
    AnotherInstance,
    NothingOwed,
    Covered,
    Inspected { revised: bool },
    NotRevisable,
    Waits,
    ReadAgain,
    NotRecorded,
    Superseded,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(reason: &str, revision: i64) -> StepAsked {
        StepAsked {
            request_id: uuid::Uuid::nil(),
            staff: "admin-lee".to_owned(),
            reason: reason.to_owned(),
            revision,
        }
    }

    fn events(explanation: &str) -> StepSent {
        StepSent::RecordFindingEvents {
            event: FindingEvent::AcceptedAsPosted,
            finding_ids: vec![3, 7],
            tracked_at: None,
            explanation: Some(explanation.to_owned()),
        }
    }

    #[test]
    fn the_approval_of_a_candidate_needs_a_settlement_manager_and_every_other_step_an_admin() {
        assert_eq!(Step::ApproveCandidate.needs(), Grant::SettlementManager);
        for step in [
            Step::RecordFindingEvents,
            Step::DisposeReads,
            Step::RestartHistory,
            Step::EndObligation,
        ] {
            assert_eq!(step.needs(), Grant::SettlementAdmin, "{step:?}");
        }
    }

    #[test]
    fn a_request_sent_again_has_the_digest_it_had_and_any_change_of_its_body_another() {
        let first = Asked::of(&asked("checked", 4), &events("posted on purpose"));
        assert_eq!(
            first,
            Asked::of(&asked("checked", 4), &events("posted on purpose"))
        );
        assert_eq!(first.target, "findings:3,7");
        for other in [
            Asked::of(&asked("checked again", 4), &events("posted on purpose")),
            Asked::of(&asked("checked", 5), &events("posted on purpose")),
            Asked::of(&asked("checked", 4), &events("posted by mistake")),
            Asked::of(&asked("checked\nexplanation=x", 4), &events("")),
        ] {
            assert_ne!(first.digest, other.digest);
        }
    }

    #[test]
    fn a_finding_event_is_named_and_only_an_acceptance_closes_its_finding() {
        assert_eq!(
            FindingEvent::named("REPORTED"),
            Some(FindingEvent::Reported)
        );
        assert_eq!(
            FindingEvent::named("ACCEPTED_AS_POSTED"),
            Some(FindingEvent::AcceptedAsPosted)
        );
        assert_eq!(FindingEvent::named("CLOSED"), None);
        assert!(!FindingEvent::Reported.closes());
        assert!(FindingEvent::AcceptedAsPosted.closes());
    }
}
