#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotHandedOver {
    HandedOverOtherwise,
    SingleGrantsNotClosed,
    PayoutsNotStopped,
    NoPayoutRecorded,
    PayoutDiffers,
    RecordedForABatch,
    OfAnotherIncarnation,
    CommandDiffers,
    HasAGrant,
    Settled,
    ClaimedAsPaidTwice,
}

impl NotHandedOver {
    pub fn name(self) -> &'static str {
        match self {
            Self::HandedOverOtherwise => "HANDED_OVER_OTHERWISE",
            Self::SingleGrantsNotClosed => "SINGLE_GRANTS_NOT_CLOSED",
            Self::PayoutsNotStopped => "PAYOUTS_NOT_STOPPED",
            Self::NoPayoutRecorded => "NO_PAYOUT_RECORDED",
            Self::PayoutDiffers => "PAYOUT_DIFFERS",
            Self::RecordedForABatch => "RECORDED_FOR_A_BATCH",
            Self::OfAnotherIncarnation => "OF_ANOTHER_INCARNATION",
            Self::CommandDiffers => "COMMAND_DIFFERS",
            Self::HasAGrant => "HAS_A_GRANT",
            Self::Settled => "SETTLED",
            Self::ClaimedAsPaidTwice => "CLAIMED_AS_PAID_TWICE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandedOverBefore {
    Never,
    AsAsked,
    Otherwise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayoutToHandOver {
    pub as_asked: bool,
    pub listed: bool,
    pub live_now: bool,
    pub command_as_a_batch_expects: bool,
    pub granted: bool,
    pub settled: bool,
    pub claimed_as_paid_twice: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandoverSeen {
    pub before: HandedOverBefore,
    pub single_grants_closed: bool,
    pub payouts_stopped: bool,
    pub payout: Option<PayoutToHandOver>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handover {
    Kept,
    ToKeep,
    Refused(NotHandedOver),
}

impl HandoverSeen {
    pub fn judged(self) -> Handover {
        match self.before {
            HandedOverBefore::AsAsked => return Handover::Kept,
            HandedOverBefore::Otherwise => {
                return Handover::Refused(NotHandedOver::HandedOverOtherwise);
            }
            HandedOverBefore::Never => {}
        }
        let refusal = if !self.single_grants_closed {
            Some(NotHandedOver::SingleGrantsNotClosed)
        } else if !self.payouts_stopped {
            Some(NotHandedOver::PayoutsNotStopped)
        } else {
            match self.payout {
                None => Some(NotHandedOver::NoPayoutRecorded),
                Some(payout) => payout.refusal(),
            }
        };
        refusal.map_or(Handover::ToKeep, Handover::Refused)
    }
}

impl PayoutToHandOver {
    fn refusal(self) -> Option<NotHandedOver> {
        [
            (!self.as_asked, NotHandedOver::PayoutDiffers),
            (self.listed, NotHandedOver::RecordedForABatch),
            (!self.live_now, NotHandedOver::OfAnotherIncarnation),
            (
                !self.command_as_a_batch_expects,
                NotHandedOver::CommandDiffers,
            ),
            (self.granted, NotHandedOver::HasAGrant),
            (self.settled, NotHandedOver::Settled),
            (
                self.claimed_as_paid_twice,
                NotHandedOver::ClaimedAsPaidTwice,
            ),
        ]
        .into_iter()
        .find_map(|(holds, refusal)| holds.then_some(refusal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNTOUCHED: PayoutToHandOver = PayoutToHandOver {
        as_asked: true,
        listed: false,
        live_now: true,
        command_as_a_batch_expects: true,
        granted: false,
        settled: false,
        claimed_as_paid_twice: false,
    };

    const READY: HandoverSeen = HandoverSeen {
        before: HandedOverBefore::Never,
        single_grants_closed: true,
        payouts_stopped: true,
        payout: Some(UNTOUCHED),
    };

    #[test]
    fn an_untouched_payout_is_handed_over_only_after_the_closure_and_during_a_stop() {
        assert_eq!(READY.judged(), Handover::ToKeep);
        let open = HandoverSeen {
            single_grants_closed: false,
            ..READY
        };
        assert_eq!(
            open.judged(),
            Handover::Refused(NotHandedOver::SingleGrantsNotClosed)
        );
        let running = HandoverSeen {
            payouts_stopped: false,
            ..READY
        };
        assert_eq!(
            running.judged(),
            Handover::Refused(NotHandedOver::PayoutsNotStopped)
        );
        let unknown = HandoverSeen {
            payout: None,
            ..READY
        };
        assert_eq!(
            unknown.judged(),
            Handover::Refused(NotHandedOver::NoPayoutRecorded)
        );
    }

    #[test]
    fn a_handover_that_was_kept_answers_the_same_whatever_changed_since() {
        let since = HandoverSeen {
            before: HandedOverBefore::AsAsked,
            single_grants_closed: true,
            payouts_stopped: false,
            payout: Some(PayoutToHandOver {
                listed: true,
                settled: true,
                ..UNTOUCHED
            }),
        };
        assert_eq!(since.judged(), Handover::Kept);
        let otherwise = HandoverSeen {
            before: HandedOverBefore::Otherwise,
            ..READY
        };
        assert_eq!(
            otherwise.judged(),
            Handover::Refused(NotHandedOver::HandedOverOtherwise)
        );
    }

    #[test]
    fn every_trace_of_another_way_of_paying_refuses_the_handover() {
        let of = |payout| {
            HandoverSeen {
                payout: Some(payout),
                ..READY
            }
            .judged()
        };
        for (payout, refusal) in [
            (
                PayoutToHandOver {
                    as_asked: false,
                    ..UNTOUCHED
                },
                NotHandedOver::PayoutDiffers,
            ),
            (
                PayoutToHandOver {
                    listed: true,
                    ..UNTOUCHED
                },
                NotHandedOver::RecordedForABatch,
            ),
            (
                PayoutToHandOver {
                    live_now: false,
                    ..UNTOUCHED
                },
                NotHandedOver::OfAnotherIncarnation,
            ),
            (
                PayoutToHandOver {
                    command_as_a_batch_expects: false,
                    ..UNTOUCHED
                },
                NotHandedOver::CommandDiffers,
            ),
            (
                PayoutToHandOver {
                    granted: true,
                    ..UNTOUCHED
                },
                NotHandedOver::HasAGrant,
            ),
            (
                PayoutToHandOver {
                    settled: true,
                    ..UNTOUCHED
                },
                NotHandedOver::Settled,
            ),
            (
                PayoutToHandOver {
                    claimed_as_paid_twice: true,
                    ..UNTOUCHED
                },
                NotHandedOver::ClaimedAsPaidTwice,
            ),
        ] {
            assert_eq!(of(payout), Handover::Refused(refusal));
        }
    }
}
