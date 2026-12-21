use super::*;
use Action::*;
use Fact::*;

const FACTS: [Fact; 10] = [
    Moved, Fenced, Timeout, NotFound, Closed, Ack, Refused, Bad, Returned, Twice,
];

fn conditions(bits: u8) -> Conditions {
    Conditions {
        issued: bits & 1 != 0,
        ledger_ready: bits & 2 != 0,
        gate_open: bits & 4 != 0,
        remaining_limit: bits & 8 != 0,
        binding_ok: bits & 16 != 0,
        successor_approved: bits & 32 != 0,
        positive: bits & 64 != 0,
    }
}

#[test]
fn each_outcome_requires_its_own_evidence_across_all_inputs() {
    let mut inputs = 0;
    for mask in 0..1 << FACTS.len() {
        let facts: Vec<_> = FACTS
            .iter()
            .enumerate()
            .filter_map(|(i, fact)| (mask & (1 << i) != 0).then_some(*fact))
            .collect();
        let has = |fact| facts.contains(&fact);
        let conflict = has(Bad) || has(Twice) || (has(Moved) && has(Fenced));
        for bits in 0..128 {
            let c = conditions(bits);
            let initial = !c.issued && facts.is_empty();
            let reliable = c.issued && !conflict;
            let unsettled = reliable && !has(Moved) && !has(Returned);
            let fenced = unsettled && has(Fenced);
            let bound = c.ledger_ready && c.binding_ok;
            let ready = bound && c.positive && c.gate_open && c.remaining_limit;
            let outcomes = [
                (First, initial && ready),
                (Next, fenced && c.successor_approved && ready),
                (NoBank, initial && bound && !c.positive),
                (InquireOnly, unsettled && !has(Fenced)),
                (ConfirmEvidence, reliable && has(Moved) && !has(Returned)),
                (ReturnCase, reliable && has(Moved) && has(Returned)),
                (
                    Case,
                    conflict
                        || (!c.issued && !facts.is_empty())
                        || (has(Returned) && !has(Moved))
                        || (fenced && bound && !c.positive),
                ),
            ];
            let actual = decide(&facts, c);
            for (action, required) in outcomes {
                assert_eq!(
                    actual == action,
                    required,
                    "{facts:?} {c:?} {actual:?} {action:?}"
                );
            }
            assert_eq!(
                actual == Hold,
                outcomes.iter().all(|(_, required)| !required)
            );
            inputs += 1;
        }
    }
    assert_eq!(inputs, 131_072);
}

#[test]
fn late_evidence_of_movement_survives_every_order_and_replay() {
    fn check_orders(order: &mut [Fact], start: usize) -> usize {
        if start == order.len() {
            let mut received = Vec::new();
            for fact in order.iter().chain(order.iter()) {
                received.push(*fact);
                let expected = if received.contains(&Moved) {
                    ConfirmEvidence
                } else {
                    InquireOnly
                };
                assert_eq!(decide(&received, conditions(127)), expected, "{received:?}");
            }
            return 1;
        }
        let mut count = 0;
        for i in start..order.len() {
            order.swap(start, i);
            count += check_orders(order, start + 1);
            order.swap(start, i);
        }
        count
    }

    let mut order = [Timeout, Closed, NotFound, Moved, Refused, Ack];
    assert_eq!(check_orders(&mut order, 0), 720);
}
