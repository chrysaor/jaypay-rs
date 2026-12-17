#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefundObserved {
    Requested,
    Finished,
    Refused,
    RefusedUnproven,
    Unconfirmed,
    NotAnswered,
    Unrecognized,
}

impl RefundObserved {
    pub const ALL: [Self; 7] = [
        Self::Requested,
        Self::Finished,
        Self::Refused,
        Self::RefusedUnproven,
        Self::Unconfirmed,
        Self::NotAnswered,
        Self::Unrecognized,
    ];

    pub const KEPT: [Self; 6] = [
        Self::Requested,
        Self::Finished,
        Self::Refused,
        Self::Unconfirmed,
        Self::NotAnswered,
        Self::Unrecognized,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Requested => "REQUESTED",
            Self::Finished => "FINISHED",
            Self::Refused => "REFUSED",
            Self::RefusedUnproven => "REFUSED_UNPROVEN",
            Self::Unconfirmed => "UNCONFIRMED",
            Self::NotAnswered => "NOT_ANSWERED",
            Self::Unrecognized => "UNRECOGNIZED",
        }
    }

    pub fn kept(name: &str) -> Self {
        Self::KEPT
            .into_iter()
            .find(|observed| observed.name() == name)
            .unwrap_or(Self::Unrecognized)
    }

    pub fn answered_by_the_bank(outcome: &str) -> Self {
        match outcome {
            "FINISHED" => Self::Finished,
            "REFUSED" => Self::Refused,
            "UNCONFIRMED" => Self::Unconfirmed,
            _ => Self::Unrecognized,
        }
    }

    pub fn kept_by_money_service_without_evidence(outcome: &str) -> Self {
        match outcome {
            "REFUNDED" => Self::Finished,
            "REFUSED" => Self::RefusedUnproven,
            "UNCONFIRMED" => Self::Unconfirmed,
            "NOT_ANSWERED" => Self::NotAnswered,
            _ => Self::Unrecognized,
        }
    }

    pub fn completes_the_rollback(self) -> bool {
        self == Self::Finished
    }

    pub fn ends_the_refund_without_money(self) -> bool {
        self == Self::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::RefundObserved::{self, *};

    #[test]
    fn every_kept_name_reads_back_as_what_was_kept() {
        for observed in RefundObserved::KEPT {
            assert_eq!(RefundObserved::kept(observed.name()), observed);
        }
    }

    #[test]
    fn a_name_nobody_knows_is_unrecognized_and_never_a_refusal() {
        for name in [
            "",
            "refused",
            "REFUSED ",
            "DECLINED",
            "REFUSED_UNPROVEN",
            "FINISHED_V2",
        ] {
            assert_eq!(RefundObserved::kept(name), Unrecognized, "{name:?}");
            assert_eq!(
                RefundObserved::answered_by_the_bank(name),
                Unrecognized,
                "{name:?}"
            );
            assert_eq!(
                RefundObserved::kept_by_money_service_without_evidence(name),
                Unrecognized,
                "{name:?}"
            );
        }
    }

    #[test]
    fn the_bank_answers_three_outcomes_and_only_those() {
        assert_eq!(RefundObserved::answered_by_the_bank("FINISHED"), Finished);
        assert_eq!(RefundObserved::answered_by_the_bank("REFUSED"), Refused);
        assert_eq!(
            RefundObserved::answered_by_the_bank("UNCONFIRMED"),
            Unconfirmed
        );
        for name in ["REQUESTED", "NOT_ANSWERED", "UNRECOGNIZED", "REFUNDED"] {
            assert_eq!(
                RefundObserved::answered_by_the_bank(name),
                Unrecognized,
                "{name}"
            );
        }
    }

    #[test]
    fn a_row_money_service_kept_before_it_kept_evidence_never_ends_the_refund_without_money() {
        assert_eq!(
            RefundObserved::kept_by_money_service_without_evidence("REFUNDED"),
            Finished
        );
        assert_eq!(
            RefundObserved::kept_by_money_service_without_evidence("REFUSED"),
            RefusedUnproven
        );
        for outcome in [
            "REFUNDED",
            "REFUSED",
            "UNCONFIRMED",
            "NOT_ANSWERED",
            "EXPIRED",
            "CHARGED",
        ] {
            assert!(
                !RefundObserved::kept_by_money_service_without_evidence(outcome)
                    .ends_the_refund_without_money(),
                "{outcome}"
            );
        }
    }
}
