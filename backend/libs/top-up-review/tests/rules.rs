use jaypay_top_up_review::{
    Approval, ChargeEvidence, Entered, Facts, OnTheLedger, Owner, Pending, RefundObserved,
    RefundSafety, Refusal, Resolution, Review, decide, refund_safety,
};
use proptest::prelude::*;

const AMOUNT: i64 = 7_000;

fn every_fact() -> Vec<Facts> {
    let mut facts = Vec::new();
    for owner in [Owner::Here, Owner::Elsewhere] {
        for review in [Review::Open, Review::Closed] {
            for pending in [
                Pending::Nothing,
                Pending::ThisAction,
                Pending::AnotherAction,
            ] {
                for approval in [Approval::NotNeeded, Approval::Given, Approval::Missing] {
                    for refund in RefundSafety::ALL {
                        for charge in [
                            ChargeEvidence::Moved { amount: AMOUNT },
                            ChargeEvidence::Moved { amount: AMOUNT + 1 },
                            ChargeEvidence::NotMoved,
                            ChargeEvidence::Unknown,
                        ] {
                            for ledger in [
                                OnTheLedger::Held { amount: AMOUNT },
                                OnTheLedger::Held { amount: AMOUNT - 1 },
                                OnTheLedger::Credited { amount: AMOUNT },
                                OnTheLedger::Released { amount: AMOUNT },
                                OnTheLedger::Unknown,
                            ] {
                                facts.push(Facts {
                                    amount: AMOUNT,
                                    owner,
                                    review,
                                    pending,
                                    approval,
                                    refund,
                                    charge,
                                    ledger,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    facts
}

#[test]
fn charged_is_allowed_only_when_all_five_conditions_hold() {
    let mut allowed = 0;
    for facts in every_fact() {
        if decide(Resolution::Charged, &facts).is_err() {
            continue;
        }
        allowed += 1;
        assert_eq!(
            facts.charge,
            ChargeEvidence::Moved { amount: AMOUNT },
            "{facts:?}"
        );
        assert!(
            matches!(
                facts.refund,
                RefundSafety::NeverRequested | RefundSafety::TerminalNoRefund
            ),
            "{facts:?}"
        );
        assert_ne!(facts.pending, Pending::AnotherAction, "{facts:?}");
        assert_eq!(
            (facts.owner, facts.review),
            (Owner::Here, Review::Open),
            "{facts:?}"
        );
        assert_ne!(facts.approval, Approval::Missing, "{facts:?}");
        match facts.ledger {
            OnTheLedger::Held { amount } => assert_eq!(amount, AMOUNT, "{facts:?}"),
            OnTheLedger::Credited { amount } => {
                assert_eq!(
                    (amount, facts.pending),
                    (AMOUNT, Pending::ThisAction),
                    "{facts:?}"
                )
            }
            other => panic!("{other:?} is no ledger state to credit from: {facts:?}"),
        }
    }
    assert!(allowed > 0);
}

#[test]
fn an_outcome_of_the_refund_nobody_knows_never_allows_charged() {
    for facts in every_fact() {
        if matches!(
            facts.refund,
            RefundSafety::Unknown | RefundSafety::Conflict | RefundSafety::RollbackCompleted
        ) {
            assert!(decide(Resolution::Charged, &facts).is_err(), "{facts:?}");
        }
    }
}

#[test]
fn an_outcome_of_the_refund_nobody_knows_allows_no_resolution_at_all() {
    for facts in every_fact() {
        if facts.refund == RefundSafety::Unknown {
            for resolution in Resolution::ALL {
                assert!(
                    decide(resolution, &facts).is_err(),
                    "{resolution:?} {facts:?}"
                );
            }
        }
    }
    assert_eq!(
        decide(Resolution::Refunded, &open(RefundSafety::Unknown)),
        Err(Refusal::RefundNotSettled)
    );
    for settled in [
        RefundSafety::NeverRequested,
        RefundSafety::TerminalNoRefund,
        RefundSafety::RollbackCompleted,
    ] {
        assert_eq!(decide(Resolution::Refunded, &open(settled)), Ok(()));
    }
}

#[test]
fn evidence_that_conflicts_blocks_both_resolutions() {
    for facts in every_fact() {
        if facts.refund == RefundSafety::Conflict {
            for resolution in Resolution::ALL {
                assert!(
                    decide(resolution, &facts).is_err(),
                    "{resolution:?} {facts:?}"
                );
            }
        }
    }
    let quarantined = Facts {
        amount: AMOUNT,
        owner: Owner::Here,
        review: Review::Open,
        pending: Pending::Nothing,
        approval: Approval::Given,
        refund: RefundSafety::Conflict,
        charge: ChargeEvidence::Moved { amount: AMOUNT },
        ledger: OnTheLedger::Held { amount: AMOUNT },
    };
    for resolution in Resolution::ALL {
        assert_eq!(
            decide(resolution, &quarantined),
            Err(Refusal::EvidenceConflicts)
        );
    }
}

#[test]
fn an_approval_changes_nothing_about_what_the_bank_must_have_said() {
    for facts in every_fact() {
        let approved = Facts {
            approval: Approval::Given,
            ..facts
        };
        let alone = Facts {
            approval: Approval::NotNeeded,
            ..facts
        };
        for resolution in Resolution::ALL {
            assert_eq!(
                decide(resolution, &approved),
                decide(resolution, &alone),
                "{facts:?}"
            );
        }
    }
}

#[test]
fn a_top_up_that_is_owned_elsewhere_or_not_in_review_is_never_resolved() {
    for facts in every_fact() {
        if facts.owner == Owner::Elsewhere || facts.review == Review::Closed {
            for resolution in Resolution::ALL {
                assert!(
                    decide(resolution, &facts).is_err(),
                    "{resolution:?} {facts:?}"
                );
            }
        }
    }
}

fn observed() -> impl Strategy<Value = RefundObserved> {
    proptest::sample::select(RefundObserved::ALL.to_vec())
}

fn entered() -> impl Strategy<Value = Entered> {
    proptest::sample::select(Entered::ALL.to_vec())
}

fn open(refund: RefundSafety) -> Facts {
    Facts {
        amount: AMOUNT,
        owner: Owner::Here,
        review: Review::Open,
        pending: Pending::Nothing,
        approval: Approval::Given,
        refund,
        charge: ChargeEvidence::Moved { amount: AMOUNT },
        ledger: OnTheLedger::Held { amount: AMOUNT },
    }
}

proptest! {
    #[test]
    fn the_order_of_what_was_observed_changes_nothing(
        entered in entered(),
        seen in proptest::collection::vec(observed(), 0..8),
        seed in any::<u64>(),
    ) {
        let mut shuffled = seen.clone();
        let mut state = seed | 1;
        for index in (1..shuffled.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            shuffled.swap(index, (state % (index as u64 + 1)) as usize);
        }
        prop_assert_eq!(refund_safety(entered, seen), refund_safety(entered, shuffled));
    }

    #[test]
    fn a_completed_rollback_absorbs_whatever_is_observed_before_or_after(
        entered in entered(),
        before in proptest::collection::vec(observed(), 0..6),
        after in proptest::collection::vec(observed(), 0..6),
    ) {
        let seen: Vec<_> = before
            .into_iter()
            .chain([RefundObserved::Finished])
            .chain(after)
            .collect();
        let safety = refund_safety(entered, seen);
        prop_assert!(matches!(safety, RefundSafety::RollbackCompleted | RefundSafety::Conflict));
        prop_assert!(decide(Resolution::Charged, &open(safety)).is_err());
    }

    #[test]
    fn evidence_that_conflicts_stays_a_conflict_whatever_is_observed_later(
        entered in entered(),
        seen in proptest::collection::vec(observed(), 0..6),
        later in proptest::collection::vec(observed(), 0..6),
    ) {
        if refund_safety(entered, seen.clone()) == RefundSafety::Conflict {
            let all: Vec<_> = seen.into_iter().chain(later).collect();
            prop_assert_eq!(refund_safety(entered, all), RefundSafety::Conflict);
        }
    }

    #[test]
    fn charged_needs_a_refusal_of_the_bank_or_a_refund_that_was_never_asked(
        entered in entered(),
        seen in proptest::collection::vec(observed(), 0..8),
    ) {
        let safety = refund_safety(entered, seen.clone());
        if decide(Resolution::Charged, &open(safety)).is_ok() {
            let never_asked = entered == Entered::ChargeRefusedButMoved && seen.is_empty();
            let refused = seen.contains(&RefundObserved::Refused)
                && !seen.contains(&RefundObserved::Finished)
                && !seen.contains(&RefundObserved::Unrecognized);
            prop_assert!(never_asked || refused);
        }
    }

    #[test]
    fn what_was_never_proven_never_settles_the_refund(
        entered in entered(),
        seen in proptest::collection::vec(
            proptest::sample::select(vec![
                RefundObserved::Requested,
                RefundObserved::RefusedUnproven,
                RefundObserved::Unconfirmed,
                RefundObserved::NotAnswered,
                RefundObserved::Unrecognized,
            ]),
            1..8,
        ),
    ) {
        prop_assert_eq!(refund_safety(entered, seen), RefundSafety::Unknown);
    }
}
