use super::*;

fn totals(count: u64, amount: i64) -> Totals {
    Totals { count, amount }
}

fn bucket(merchant: Option<&str>) -> Bucket<'_> {
    Bucket {
        scope: Scope {
            currency: "X",
            merchant,
        },
        round: 7,
        used: Usage::default(),
        limits: Some(Usage {
            round: totals(2, 3),
            unresolved: totals(2, 3),
        }),
    }
}

fn project(global: Bucket<'_>, local: Bucket<'_>) -> Option<(Usage, Usage)> {
    propose("X", "A", 7, 2, global, local)
}

#[test]
fn the_exact_remaining_room_can_be_taken_in_all_four_buckets_together() {
    let mut global = bucket(None);
    let local = bucket(Some("A"));
    global.used = Usage {
        round: totals(1, 1),
        unresolved: totals(1, 1),
    };
    let expected = (
        Usage {
            round: totals(2, 3),
            unresolved: totals(2, 3),
        },
        Usage {
            round: totals(1, 2),
            unresolved: totals(1, 2),
        },
    );
    assert_eq!(project(global, local), Some(expected));
    assert_eq!(project(global, local), Some(expected));
    global.used = expected.0;
    assert_eq!(propose("X", "B", 7, 1, global, bucket(Some("B"))), None);
}

#[test]
fn each_limit_alone_can_refuse_the_whole_projection() {
    for merchant in [false, true] {
        for outstanding in [false, true] {
            for cap in [totals(1, 3), totals(2, 2), totals(0, 3), totals(2, 0)] {
                let mut global = bucket(None);
                let mut local = bucket(Some("A"));
                global.used = Usage {
                    round: totals(1, 1),
                    unresolved: totals(1, 1),
                };
                local.used = global.used;
                let limits = if merchant {
                    &mut local.limits
                } else {
                    &mut global.limits
                };
                let limits = limits.as_mut().unwrap();
                if outstanding {
                    limits.unresolved = cap;
                } else {
                    limits.round = cap;
                }
                assert_eq!(project(global, local), None);
            }
        }
    }
}

#[test]
fn old_unresolved_payments_survive_a_new_round_and_resolved_payments_still_count_this_round() {
    let mut global = bucket(None);
    let local = bucket(Some("A"));
    global.used.unresolved = totals(1, 2);
    assert_eq!(project(global, local), None);
    global.used.unresolved = Totals::default();
    global.used.round = totals(1, 2);
    assert_eq!(project(global, local), None);
    global.used.round = Totals::default();
    assert!(project(global, local).is_some());
}

#[test]
fn a_limit_for_another_round_currency_or_merchant_cannot_be_borrowed() {
    let global = bucket(None);
    let local = bucket(Some("A"));
    assert_eq!(project(local, global), None);
    assert_eq!(project(global, bucket(Some("B"))), None);
    assert_eq!(project(global, global), None);
    assert_eq!(project(local, local), None);
    for merchant in [false, true] {
        let mut pair = (global, local);
        let wrong = if merchant { &mut pair.1 } else { &mut pair.0 };
        wrong.scope.currency = "Y";
        assert_eq!(project(pair.0, pair.1), None);
        let mut pair = (global, local);
        let wrong = if merchant { &mut pair.1 } else { &mut pair.0 };
        wrong.round = 6;
        assert_eq!(project(pair.0, pair.1), None);
        let mut pair = (global, local);
        let wrong = if merchant { &mut pair.1 } else { &mut pair.0 };
        wrong.limits = None;
        assert_eq!(project(pair.0, pair.1), None);
    }
}

#[test]
fn invalid_inputs_and_overflow_leave_no_projection() {
    let mut global = bucket(None);
    let mut local = bucket(Some("A"));
    for sent in [0, -1, i64::MIN] {
        assert_eq!(propose("X", "A", 7, sent, global, local), None);
    }
    let unlimited = totals(u64::MAX, i64::MAX);
    global.limits = Some(Usage {
        round: unlimited,
        unresolved: unlimited,
    });
    for invalid in [
        totals(1, i64::MAX),
        totals(u64::MAX, 1),
        totals(0, 1),
        totals(1, 0),
        totals(1, -1),
        totals(2, 1),
    ] {
        global.used.round = invalid;
        assert_eq!(project(global, local), None);
    }
    global = bucket(None);
    global.round = 0;
    local.round = 0;
    assert_eq!(propose("X", "A", 0, 2, global, local), None);
}

#[test]
fn a_merchant_and_the_rest_of_its_currency_must_each_hold_possible_totals() {
    for outstanding in [true, false] {
        for (all, one) in [
            (totals(1, 1), totals(1, 2)),
            (totals(1, 2), totals(1, 1)),
            (totals(1, 2), totals(2, 2)),
            (totals(2, 2), totals(1, 2)),
        ] {
            let mut global = bucket(None);
            let mut local = bucket(Some("A"));
            global.limits = Some(Usage {
                round: totals(3, 3),
                unresolved: totals(3, 3),
            });
            local.limits = global.limits;
            if outstanding {
                global.used.unresolved = all;
                local.used.unresolved = one;
            } else {
                global.used.round = all;
                local.used.round = one;
            }
            assert_eq!(propose("X", "A", 7, 1, global, local), None);
        }
    }
}

#[test]
fn blank_scopes_do_not_identify_a_budget_even_when_they_match() {
    for blank in ["", " "] {
        let mut global = bucket(None);
        let mut local = bucket(Some("A"));
        assert_eq!(propose("X", blank, 7, 1, global, bucket(Some(blank))), None);
        global.scope.currency = blank;
        local.scope.currency = blank;
        assert_eq!(propose(blank, "A", 7, 1, global, local), None);
    }
}
