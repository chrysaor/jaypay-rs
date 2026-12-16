use std::collections::{BTreeSet, HashSet, VecDeque};

use jaypay_top_up_review::{
    Approval, ChargeEvidence, Entered, Facts, OnTheLedger, Owner, Pending, RefundObserved,
    RefundSafety, Resolution, Review, decide, refund_safety,
};

const AMOUNT: i64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Refund {
    Absent,
    Pending,
    Failed,
    Moved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Ledger {
    Held,
    Credited,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Kind {
    Ask,
    Charge,
    Refund,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Worker {
    AsksTheBank,
    Records(RefundObserved),
    Credits,
    Releases,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    refund: Refund,
    ledger: Ledger,
    review_open: bool,
    observed: BTreeSet<RefundObserved>,
    action: Option<(Kind, bool)>,
    workers: Vec<Worker>,
    started: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rules {
    one_action_at_a_time: bool,
    an_expired_lease_lets_any_action_start: bool,
    the_intent_is_kept: bool,
}

const WALLET_SERVICE: Rules = Rules {
    one_action_at_a_time: true,
    an_expired_lease_lets_any_action_start: false,
    the_intent_is_kept: true,
};

const MONEY_SERVICE: Rules = Rules {
    one_action_at_a_time: false,
    an_expired_lease_lets_any_action_start: false,
    the_intent_is_kept: true,
};

fn facts(world: &World, entered: Entered, kind: Kind, rules: Rules) -> Facts {
    let pending = match world.action {
        None => Pending::Nothing,
        Some((_, false)) if rules.an_expired_lease_lets_any_action_start => Pending::Nothing,
        Some((running, false)) if running == kind => Pending::ThisAction,
        Some(_) => Pending::AnotherAction,
    };
    Facts {
        amount: AMOUNT,
        owner: Owner::Here,
        review: if world.review_open {
            Review::Open
        } else {
            Review::Closed
        },
        pending,
        approval: Approval::Given,
        refund: refund_safety(entered, world.observed.iter().copied()),
        charge: ChargeEvidence::Moved { amount: AMOUNT },
        ledger: match world.ledger {
            Ledger::Held => OnTheLedger::Held { amount: AMOUNT },
            Ledger::Credited => OnTheLedger::Credited { amount: AMOUNT },
            Ledger::Released => OnTheLedger::Released { amount: AMOUNT },
        },
    }
}

fn with(world: &World, change: impl FnOnce(&mut World)) -> World {
    let mut next = world.clone();
    change(&mut next);
    next.workers.sort();
    next
}

fn without(world: &World, index: usize, change: impl FnOnce(&mut World)) -> World {
    with(world, |next| {
        next.workers.remove(index);
        change(next);
    })
}

fn may_start(world: &World, entered: Entered, kind: Kind, rules: Rules) -> bool {
    if world.started >= 4 {
        return false;
    }
    let facts = facts(world, entered, kind, rules);
    match kind {
        Kind::Charge => decide(Resolution::Charged, &facts).is_ok(),
        Kind::Refund => decide(Resolution::Refunded, &facts).is_ok(),
        Kind::Ask => {
            facts.review == Review::Open
                && facts.pending != Pending::AnotherAction
                && facts.refund != RefundSafety::Conflict
        }
    }
}

fn steps(world: &World, entered: Entered, rules: Rules) -> Vec<World> {
    let mut next = Vec::new();
    let locked = rules.one_action_at_a_time;
    for kind in [Kind::Ask, Kind::Charge, Kind::Refund] {
        if !may_start(world, entered, kind, rules) {
            continue;
        }
        if kind != Kind::Ask && !locked {
            next.push(with(world, |world| {
                world.started += 1;
                world.ledger = match kind {
                    Kind::Charge => Ledger::Credited,
                    _ => Ledger::Released,
                };
                world.review_open = false;
            }));
            continue;
        }
        next.push(with(world, |world| {
            world.started += 1;
            if locked {
                world.action = Some((kind, true));
            }
            world.workers.push(match kind {
                Kind::Ask => Worker::AsksTheBank,
                Kind::Charge => Worker::Credits,
                Kind::Refund => Worker::Releases,
            });
            if kind == Kind::Ask && rules.the_intent_is_kept {
                world.observed.insert(RefundObserved::Requested);
            }
        }));
    }
    if matches!(world.action, Some((_, true))) {
        next.push(with(world, |world| {
            world.action = world.action.map(|(kind, _)| (kind, false));
        }));
    }
    for (index, worker) in world.workers.iter().enumerate() {
        next.push(without(world, index, |_| {}));
        match worker {
            Worker::AsksTheBank => {
                let answers: &[(Refund, RefundObserved)] = match world.refund {
                    Refund::Absent | Refund::Pending => &[
                        (Refund::Pending, RefundObserved::Unconfirmed),
                        (Refund::Failed, RefundObserved::Refused),
                        (Refund::Moved, RefundObserved::Finished),
                    ],
                    Refund::Failed => &[(Refund::Failed, RefundObserved::Refused)],
                    Refund::Moved => &[(Refund::Moved, RefundObserved::Finished)],
                };
                for (refund, answer) in answers {
                    for heard in [*answer, RefundObserved::NotAnswered] {
                        next.push(without(world, index, |world| {
                            world.refund = *refund;
                            world.workers.push(Worker::Records(heard));
                        }));
                    }
                }
            }
            Worker::Records(answer) => {
                let asked = matches!(world.action, Some((Kind::Ask, _)));
                let releases = *answer == RefundObserved::Finished
                    && world.review_open
                    && world.ledger == Ledger::Held
                    && (asked || !locked);
                if releases {
                    next.push(without(world, index, |world| {
                        world.observed.insert(*answer);
                        world.ledger = Ledger::Released;
                        world.review_open = false;
                        world.action = None;
                    }));
                }
                next.push(without(world, index, |world| {
                    world.observed.insert(*answer);
                    if asked && *answer != RefundObserved::Finished {
                        world.action = None;
                    }
                }));
            }
            Worker::Credits => {
                next.push(without(world, index, |world| {
                    if world.ledger == Ledger::Held {
                        world.ledger = Ledger::Credited;
                    }
                    if world.ledger == Ledger::Credited
                        && matches!(world.action, Some((Kind::Charge, _)))
                    {
                        world.review_open = false;
                        world.action = None;
                    }
                }));
                next.push(without(world, index, |world| {
                    if world.ledger == Ledger::Held {
                        world.ledger = Ledger::Credited;
                    }
                }));
            }
            Worker::Releases => {
                next.push(without(world, index, |world| {
                    if world.ledger == Ledger::Held {
                        world.ledger = Ledger::Released;
                    }
                    if world.ledger == Ledger::Released
                        && matches!(world.action, Some((Kind::Refund, _)))
                    {
                        world.review_open = false;
                        world.action = None;
                    }
                }));
                next.push(without(world, index, |world| {
                    if world.ledger == Ledger::Held {
                        world.ledger = Ledger::Released;
                    }
                }));
            }
        }
    }
    next
}

fn first(entered: Entered) -> World {
    World {
        refund: Refund::Absent,
        ledger: Ledger::Held,
        review_open: true,
        observed: BTreeSet::new(),
        action: None,
        workers: if entered == Entered::ChargeRefusedButMoved {
            Vec::new()
        } else {
            vec![Worker::AsksTheBank]
        },
        started: 0,
    }
}

fn refunded_and_credited(entered: Entered, rules: Rules) -> (usize, Option<World>) {
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([first(entered)]);
    while let Some(world) = queue.pop_front() {
        if !seen.insert(world.clone()) {
            continue;
        }
        if world.refund == Refund::Moved && world.ledger == Ledger::Credited {
            return (seen.len(), Some(world));
        }
        queue.extend(steps(&world, entered, rules));
    }
    (seen.len(), None)
}

#[test]
fn no_schedule_refunds_a_top_up_at_the_bank_and_credits_it_on_the_ledger() {
    for rules in [WALLET_SERVICE, MONEY_SERVICE] {
        for entered in Entered::ALL {
            let (explored, both) = refunded_and_credited(entered, rules);
            assert!(
                explored > 100,
                "{rules:?} {entered:?} explored only {explored}"
            );
            assert_eq!(both, None, "{rules:?} {entered:?}");
        }
    }
}

#[test]
fn a_lease_that_is_read_as_evidence_refunds_and_credits_the_same_top_up() {
    let rules = Rules {
        an_expired_lease_lets_any_action_start: true,
        ..WALLET_SERVICE
    };
    let (_, both) = refunded_and_credited(Entered::ChargeRefusedButMoved, rules);
    assert!(both.is_some());
}

#[test]
fn an_ask_that_keeps_no_intent_before_the_bank_refunds_and_credits_the_same_top_up() {
    let rules = Rules {
        the_intent_is_kept: false,
        ..MONEY_SERVICE
    };
    let (_, both) = refunded_and_credited(Entered::ChargeRefusedButMoved, rules);
    assert!(both.is_some());
}
