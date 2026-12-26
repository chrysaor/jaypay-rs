use time::OffsetDateTime;
use uuid::Uuid;

use super::*;
use ClaimStatus::{Open, Recoverable, Recovered, Settled};

const FROM: &str = "1";
const TO: &str = "2";
const AMOUNT: i64 = 24_000;
const ANOTHER_REFUND: &str = "refund-by-hand-7";
const NOT_TOLD: Told = Told {
    bank_paid: false,
    ledger_told: false,
    acknowledged: false,
};

struct Case {
    name: &'static str,
    standing: Standing,
    wants: &'static str,
    claim: Option<ClaimStatus>,
    progress: Progress,
}

fn id() -> Uuid {
    Uuid::from_u128(0x0193_a4f0_7c1e_7000_8000_0000_0000_0001)
}

fn member(number: &str) -> MembershipId {
    MembershipId::parse(number).unwrap()
}

fn key(move_name: &str) -> String {
    format!("remittance-{}-{move_name}", id())
}

fn seen(standing: Standing) -> Seen {
    seen_of(id(), FROM, AMOUNT, standing)
}

fn seen_of(id: Uuid, from: &str, amount: i64, standing: Standing) -> Seen {
    Seen {
        id,
        from: member(from),
        amount,
        standing,
        updated_at: OffsetDateTime::UNIX_EPOCH,
    }
}

fn to_member(at: ToMember) -> Standing {
    Standing::ToMember(member(TO), at)
}

fn to_bank(at: ToBank) -> Standing {
    Standing::ToBank(at)
}

fn closed(debit_stands: bool) -> Closed {
    Closed {
        debit_stands,
        refunded_by: None,
    }
}

fn told(bank_paid: bool, ledger_told: bool, acknowledged: bool) -> Told {
    Told {
        bank_paid,
        ledger_told,
        acknowledged,
    }
}

fn ahead_of_bank(told: Told) -> Standing {
    to_bank(ToBank::Refunded(BankRefund::AheadOfBank(told)))
}

fn line(account: &str, owner: &str, amount: i64) -> Line {
    Line {
        account: account.to_owned(),
        owner: owner.to_owned(),
        currency: CURRENCY.to_owned(),
        amount,
    }
}

fn moved(
    role: Role,
    key: &str,
    debited: (&str, &str),
    credited: (&str, &str),
    amount: i64,
) -> Entry {
    Entry {
        role,
        key: key.to_owned(),
        lines: vec![
            line(debited.0, debited.1, amount),
            line(credited.0, credited.1, -amount),
        ],
        line_count: 2,
        refunds: None,
    }
}

fn entry(role: Role, seen: &Seen) -> Entry {
    let debit = format!("remittance-{}-decrease", seen.id);
    let own = |move_name: &str| format!("remittance-{}-{move_name}", seen.id);
    let bank = (BANK, "");
    let sender = (WALLET, seen.from.as_str());
    let item = (BANK_TRANSFER_CLEARING, debit.as_str());
    let claimed = (PAID_AHEAD_OF_BANK, debit.as_str());
    let (receiver, refunded_ahead) = match &seen.standing {
        Standing::ToMember(receiver, _) => (Some(receiver.as_str()), false),
        Standing::ToBank(at) => (
            None,
            matches!(
                at,
                ToBank::Refunding(Refunding::AheadOfBank(_))
                    | ToBank::Refunded(BankRefund::AheadOfBank(_))
            ),
        ),
    };
    let waits = if receiver.is_some() { bank } else { item };
    let amount = seen.amount;
    match role {
        Role::Debit => moved(role, &debit, sender, waits, amount),
        Role::Credit => moved(
            role,
            &own("increase"),
            bank,
            (WALLET, receiver.unwrap_or(TO)),
            amount,
        ),
        Role::Refund if refunded_ahead => moved(role, &own("refund"), claimed, sender, amount),
        Role::Refund => moved(role, &own("refund"), waits, sender, amount),
        Role::RefundByAnother => Entry {
            refunds: Some(debit.clone()),
            ..moved(role, ANOTHER_REFUND, waits, sender, amount)
        },
        Role::Confirmed => moved(role, &format!("confirmed:{debit}"), item, bank, amount),
        Role::NotPaid => moved(role, &format!("not-paid:{debit}"), item, claimed, amount),
        Role::Recovered => moved(role, &format!("recovered:{debit}"), bank, claimed, amount),
    }
}

fn claim(status: ClaimStatus) -> Claim {
    Claim {
        status,
        refund_request_id: Some(key("refund")),
        amount: AMOUNT,
    }
}

fn cases() -> Vec<Case> {
    use Progress::{Open as Goes, Settled as Ends};
    let another = || RefundedBy::Another(ANOTHER_REFUND.to_owned());
    let case = |name, standing, wants, claim, progress| Case {
        name,
        standing,
        wants,
        claim,
        progress,
    };
    vec![
        case(
            "member REQUESTED",
            to_member(ToMember::Requested),
            "? - - - - - -",
            None,
            Goes,
        ),
        case(
            "member DEBITED",
            to_member(ToMember::Debited),
            "! ? - - - - -",
            None,
            Goes,
        ),
        case(
            "member COMPLETED",
            to_member(ToMember::Completed),
            "! ! - - - - -",
            None,
            Ends,
        ),
        case(
            "member FAILED",
            to_member(ToMember::Failed),
            "- - - - - - -",
            None,
            Ends,
        ),
        case(
            "member REFUNDING",
            to_member(ToMember::Refunding),
            "! - ? - - - -",
            None,
            Goes,
        ),
        case(
            "member REFUNDED",
            to_member(ToMember::Refunded(RefundedBy::ItsOwnRequest)),
            "! - ! - - - -",
            None,
            Ends,
        ),
        case(
            "member REFUNDED by another request",
            to_member(ToMember::Refunded(another())),
            "! - - ! - - -",
            None,
            Ends,
        ),
        case(
            "member REFUND_CLOSED, debit stands",
            to_member(ToMember::RefundClosed(closed(true))),
            "! - - - - - -",
            None,
            Ends,
        ),
        case(
            "member REFUND_CLOSED, no debit",
            to_member(ToMember::RefundClosed(closed(false))),
            "- - - - - - -",
            None,
            Ends,
        ),
        case(
            "bank REQUESTED",
            to_bank(ToBank::Requested),
            "? - - - - - -",
            None,
            Goes,
        ),
        case(
            "bank DEBITED",
            to_bank(ToBank::Debited),
            "! - - - - - -",
            None,
            Goes,
        ),
        case(
            "bank TRANSFERRING",
            to_bank(ToBank::Transferring),
            "! - - - ? - -",
            None,
            Goes,
        ),
        case(
            "bank COMPLETED",
            to_bank(ToBank::Completed),
            "! - - - ! - -",
            None,
            Ends,
        ),
        case(
            "bank FAILED",
            to_bank(ToBank::Failed),
            "- - - - - - -",
            None,
            Ends,
        ),
        case(
            "bank REFUNDING",
            to_bank(ToBank::Refunding(Refunding::Usual)),
            "! - ? - - - -",
            None,
            Goes,
        ),
        case(
            "bank REFUNDED",
            to_bank(ToBank::Refunded(BankRefund::Usual(
                RefundedBy::ItsOwnRequest,
            ))),
            "! - ! - - - -",
            None,
            Ends,
        ),
        case(
            "bank REFUNDED by another request",
            to_bank(ToBank::Refunded(BankRefund::Usual(another()))),
            "! - - ! - - -",
            None,
            Ends,
        ),
        case(
            "bank REFUNDED ahead of the bank, the bank not asked yet",
            ahead_of_bank(NOT_TOLD),
            "! - ! - - - -",
            Some(Open),
            Goes,
        ),
        case(
            "bank REFUNDED ahead of the bank, the bank paid and the ledger not told yet",
            ahead_of_bank(told(true, false, false)),
            "! - ! - - - -",
            Some(Open),
            Goes,
        ),
        case(
            "bank REFUNDED ahead of the bank, the ledger settled and the row not marked yet",
            ahead_of_bank(NOT_TOLD),
            "! - ! - - ! -",
            Some(Settled),
            Goes,
        ),
        case(
            "bank REFUNDED ahead of the bank, the bank did not pay",
            ahead_of_bank(told(false, true, false)),
            "! - ! - - ! -",
            Some(Settled),
            Ends,
        ),
        case(
            "bank REFUNDED ahead of the bank, the bank paid and a person has not acknowledged",
            ahead_of_bank(told(true, true, false)),
            "! - ! - ! - -",
            Some(Recoverable),
            Goes,
        ),
        case(
            "bank REFUNDED ahead of the bank, recovered in the ledger and the action not recorded yet",
            ahead_of_bank(told(true, true, false)),
            "! - ! - ! - !",
            Some(Recovered),
            Goes,
        ),
        case(
            "bank REFUNDED ahead of the bank, recovered and acknowledged",
            ahead_of_bank(told(true, true, true)),
            "! - ! - ! - !",
            Some(Recovered),
            Ends,
        ),
        case(
            "bank REFUND_CLOSED, debit stands",
            to_bank(ToBank::RefundClosed(closed(true))),
            "! - - - - - -",
            None,
            Ends,
        ),
        case(
            "bank REFUND_CLOSED, no debit",
            to_bank(ToBank::RefundClosed(closed(false))),
            "- - - - - - -",
            None,
            Ends,
        ),
    ]
}

impl Case {
    fn roles(&self, mark: char) -> Vec<Role> {
        let marks: Vec<char> = self
            .wants
            .split(' ')
            .map(|want| want.chars().next().unwrap())
            .collect();
        assert_eq!(marks.len(), Role::ALL.len(), "{}", self.name);
        Role::ALL
            .into_iter()
            .zip(marks)
            .filter(|(_, want)| *want == mark)
            .map(|(role, _)| role)
            .collect()
    }

    fn seen(&self) -> Seen {
        seen(self.standing.clone())
    }

    fn ledger(&self, with_what_may_be_there: bool) -> Ledger {
        let seen = self.seen();
        let mut roles = self.roles('!');
        if with_what_may_be_there {
            roles.extend(self.roles('?'));
        }
        Ledger {
            entries: roles.into_iter().map(|role| entry(role, &seen)).collect(),
            claim: self.claim.map(claim),
        }
    }
}

type Change = Box<dyn Fn(&mut Entry)>;

fn unmoved(seen: &Seen, ledger: &Ledger) -> Verdict {
    let look = Look::Read(seen.clone());
    judge(&look, ledger, &look)
}

fn finding(verdict: Verdict) -> Option<Finding> {
    match verdict {
        Verdict::Differs(found) => Some(found.finding),
        Verdict::Agrees(_) => None,
        Verdict::Deferred => panic!("the remittance was put off"),
    }
}

fn changed(ledger: &Ledger, role: Role, change: impl Fn(&mut Entry)) -> Ledger {
    let mut ledger = ledger.clone();
    let entry = ledger
        .entries
        .iter_mut()
        .find(|entry| entry.role == role)
        .unwrap();
    change(entry);
    ledger
}

#[test]
fn a_remittance_agrees_with_the_entries_its_state_asks_for_and_tells_whether_it_still_moves() {
    for case in cases() {
        for with_what_may_be_there in [false, true] {
            let ledger = case.ledger(with_what_may_be_there);

            assert_eq!(
                unmoved(&case.seen(), &ledger),
                Verdict::Agrees(case.progress),
                "{}, {ledger:?}",
                case.name
            );
            assert_eq!(case.seen().progress(), case.progress, "{}", case.name);
        }
    }
}

#[test]
fn an_entry_or_a_claim_the_state_asks_for_and_the_ledger_lacks_is_missing() {
    for case in cases() {
        let whole = case.ledger(true);
        for role in case.roles('!') {
            let mut ledger = whole.clone();
            ledger.entries.retain(|entry| entry.role != role);

            assert_eq!(
                finding(unmoved(&case.seen(), &ledger)),
                Some(Finding::Missing),
                "{} without {role:?}",
                case.name
            );
        }
        if case.claim.is_some() {
            let ledger = Ledger {
                claim: None,
                ..whole.clone()
            };

            assert_eq!(
                finding(unmoved(&case.seen(), &ledger)),
                Some(Finding::Missing),
                "{} without its claim",
                case.name
            );
        }
    }
}

#[test]
fn an_entry_or_a_claim_the_state_forbids_is_unexpected_also_while_the_remittance_still_moves() {
    for case in cases() {
        let whole = case.ledger(true);
        for role in case.roles('-') {
            let mut ledger = whole.clone();
            ledger.entries.push(entry(role, &case.seen()));

            assert_eq!(
                finding(unmoved(&case.seen(), &ledger)),
                Some(Finding::Unexpected),
                "{} with {role:?}",
                case.name
            );
        }
        if case.claim.is_none() {
            let ledger = Ledger {
                claim: Some(claim(Open)),
                ..whole.clone()
            };

            assert_eq!(
                finding(unmoved(&case.seen(), &ledger)),
                Some(Finding::Unexpected),
                "{} with a claim",
                case.name
            );
        }
    }
}

#[test]
fn an_entry_that_is_there_with_another_line_is_a_mismatch() {
    let fee = || line("FEE_REVENUE", "", 0);
    let changes: Vec<(&str, Change)> = vec![
        (
            "owner of the first line",
            Box::new(|entry| entry.lines[0].owner.push('9')),
        ),
        (
            "owner of the second line",
            Box::new(|entry| entry.lines[1].owner.push('9')),
        ),
        (
            "amount",
            Box::new(|entry| {
                entry.lines[0].amount += 1;
                entry.lines[1].amount -= 1;
            }),
        ),
        (
            "direction",
            Box::new(|entry| {
                entry.lines[0].amount *= -1;
                entry.lines[1].amount *= -1;
            }),
        ),
        (
            "account of the first line",
            Box::new(|entry| entry.lines[0].account = "ADJUSTMENTS".to_owned()),
        ),
        (
            "account of the second line",
            Box::new(|entry| entry.lines[1].account = "ADJUSTMENTS".to_owned()),
        ),
        (
            "currency",
            Box::new(|entry| entry.lines[1].currency = "USD".to_owned()),
        ),
        (
            "a third line of a fee",
            Box::new(move |entry| {
                entry.lines.push(fee());
                entry.line_count = 3;
            }),
        ),
        (
            "more lines than shown",
            Box::new(|entry| entry.line_count = 5),
        ),
        (
            "one line",
            Box::new(|entry| {
                entry.lines.pop();
                entry.line_count = 1;
            }),
        ),
        ("key", Box::new(|entry| entry.key.push_str("-again"))),
    ];
    for case in cases() {
        let whole = case.ledger(true);
        for role in [case.roles('!'), case.roles('?')].concat() {
            for (what, change) in &changes {
                assert_eq!(
                    finding(unmoved(&case.seen(), &changed(&whole, role, change))),
                    Some(Finding::Mismatch),
                    "{}, {role:?} with another {what}",
                    case.name
                );
            }
            let turned = changed(&whole, role, |entry| entry.lines.reverse());

            assert_eq!(
                finding(unmoved(&case.seen(), &turned)),
                None,
                "{}, {role:?} with its lines in the other order",
                case.name
            );
        }
    }
}

#[test]
fn the_line_of_the_bank_has_no_owner() {
    let seen = seen(to_member(ToMember::Completed));
    let ledger = Ledger {
        entries: vec![entry(Role::Debit, &seen), entry(Role::Credit, &seen)],
        claim: None,
    };

    for role in [Role::Debit, Role::Credit] {
        let bank = entry(role, &seen)
            .lines
            .into_iter()
            .find(|line| line.account == BANK)
            .unwrap();
        assert_eq!(bank.owner, "");
    }
    let owned = changed(&ledger, Role::Debit, |entry| {
        entry.lines[1].owner = FROM.to_owned()
    });
    assert_eq!(finding(unmoved(&seen, &owned)), Some(Finding::Mismatch));
}

#[test]
fn a_credit_that_went_to_the_clearing_of_direct_top_ups_is_a_mismatch() {
    for at in [ToMember::Debited, ToMember::Completed] {
        let seen = seen(to_member(at));
        let credit = moved(
            Role::Credit,
            &key("increase"),
            ("DIRECT_TOP_UP_CLEARING", &key("increase")),
            (WALLET, TO),
            AMOUNT,
        );
        let ledger = Ledger {
            entries: vec![entry(Role::Debit, &seen), credit],
            claim: None,
        };

        assert_eq!(finding(unmoved(&seen, &ledger)), Some(Finding::Mismatch));
    }
}

#[test]
fn the_refund_of_another_request_counts_only_when_the_ledger_says_it_refunded_this_debit() {
    for standing in [
        to_member(ToMember::Refunded(RefundedBy::Another(
            ANOTHER_REFUND.to_owned(),
        ))),
        to_bank(ToBank::Refunded(BankRefund::Usual(RefundedBy::Another(
            ANOTHER_REFUND.to_owned(),
        )))),
    ] {
        let seen = seen(standing);
        let ledger = Ledger {
            entries: vec![
                entry(Role::Debit, &seen),
                entry(Role::RefundByAnother, &seen),
            ],
            claim: None,
        };
        assert_eq!(seen.refunded_by_another(), Some(ANOTHER_REFUND));
        assert_eq!(finding(unmoved(&seen, &ledger)), None);

        for refunds in [None, Some("remittance-other-decrease".to_owned())] {
            let of_another = changed(&ledger, Role::RefundByAnother, |entry| {
                entry.refunds = refunds.clone()
            });
            assert_eq!(
                finding(unmoved(&seen, &of_another)),
                Some(Finding::Mismatch),
                "{refunds:?}"
            );
        }
        let with_its_own_too = Ledger {
            entries: [ledger.entries.clone(), vec![entry(Role::Refund, &seen)]].concat(),
            claim: None,
        };
        assert_eq!(
            finding(unmoved(&seen, &with_its_own_too)),
            Some(Finding::Unexpected)
        );
    }
    assert_eq!(
        seen(to_member(ToMember::Refunded(RefundedBy::ItsOwnRequest))).refunded_by_another(),
        None
    );
}

#[test]
fn a_refund_ahead_of_the_bank_that_is_still_asked_for_comes_with_its_claim_or_not_at_all() {
    let seen = seen(to_bank(ToBank::Refunding(Refunding::AheadOfBank(NOT_TOLD))));
    let debit = || entry(Role::Debit, &seen);
    let refund = || entry(Role::Refund, &seen);
    let ledger = |entries: Vec<Entry>, claim: Option<ClaimStatus>| Ledger {
        entries,
        claim: claim.map(self::claim),
    };
    let usual = seen_of(
        id(),
        FROM,
        AMOUNT,
        to_bank(ToBank::Refunding(Refunding::Usual)),
    );

    for (name, ledger, expected) in [
        ("only the debit", ledger(vec![debit()], None), None),
        (
            "the refund and its open claim",
            ledger(vec![debit(), refund()], Some(Open)),
            None,
        ),
        (
            "the bank confirmed meanwhile",
            ledger(
                vec![debit(), refund(), entry(Role::Confirmed, &seen)],
                Some(Recoverable),
            ),
            None,
        ),
        (
            "the refund without a claim",
            ledger(vec![debit(), refund()], None),
            Some(Finding::Missing),
        ),
        (
            "a claim without the refund",
            ledger(vec![debit()], Some(Open)),
            Some(Finding::Unexpected),
        ),
        (
            "confirmed without the refund",
            ledger(vec![debit(), entry(Role::Confirmed, &seen)], None),
            Some(Finding::Unexpected),
        ),
        (
            "the refund of the usual shape",
            ledger(vec![debit(), entry(Role::Refund, &usual)], Some(Open)),
            Some(Finding::Mismatch),
        ),
        (
            "no debit",
            ledger(vec![refund()], Some(Open)),
            Some(Finding::Missing),
        ),
    ] {
        let verdict = unmoved(&seen, &ledger);
        if expected.is_none() {
            assert_eq!(verdict, Verdict::Agrees(Progress::Open), "{name}");
        }
        assert_eq!(finding(verdict), expected, "{name}");
    }
}

#[test]
fn the_claim_on_the_bank_is_judged_against_what_the_row_says_the_bank_and_a_person_did() {
    let entries_of = |status: ClaimStatus| match status {
        Open => vec![],
        Settled => vec![Role::NotPaid],
        Recoverable => vec![Role::Confirmed],
        Recovered => vec![Role::Confirmed, Role::Recovered],
    };
    for (status, expected) in [
        (Open, "o x x x o x x x"),
        (Settled, "o x s x o x x x"),
        (Recoverable, "o x x x o x o x"),
        (Recovered, "o o x x o o o s"),
    ] {
        for (bits, expected) in expected.split(' ').enumerate() {
            let told = told(bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
            let seen = seen(ahead_of_bank(told));
            let roles = [vec![Role::Debit, Role::Refund], entries_of(status)].concat();
            let ledger = Ledger {
                entries: roles.into_iter().map(|role| entry(role, &seen)).collect(),
                claim: Some(claim(status)),
            };
            let expected = match expected {
                "o" => Ok(Progress::Open),
                "s" => Ok(Progress::Settled),
                _ => Err(Finding::Mismatch),
            };
            let judged = match unmoved(&seen, &ledger) {
                Verdict::Agrees(progress) => Ok(progress),
                Verdict::Differs(found) => Err(found.finding),
                Verdict::Deferred => panic!("put off"),
            };

            assert_eq!(judged, expected, "{status:?} {told:?}");
        }
    }
}

#[test]
fn a_claim_of_another_refund_or_another_amount_is_a_mismatch() {
    let seen = seen(ahead_of_bank(NOT_TOLD));
    let ledger = |claim: Claim| Ledger {
        entries: vec![entry(Role::Debit, &seen), entry(Role::Refund, &seen)],
        claim: Some(claim),
    };
    assert_eq!(finding(unmoved(&seen, &ledger(claim(Open)))), None);

    for other in [
        Claim {
            amount: AMOUNT + 1,
            ..claim(Open)
        },
        Claim {
            refund_request_id: Some(ANOTHER_REFUND.to_owned()),
            ..claim(Open)
        },
        Claim {
            refund_request_id: None,
            ..claim(Open)
        },
    ] {
        assert_eq!(
            finding(unmoved(&seen, &ledger(other.clone()))),
            Some(Finding::Mismatch),
            "{other:?}"
        );
    }
}

#[test]
fn two_entries_under_one_role_are_a_mismatch() {
    let seen = seen(to_member(ToMember::Debited));
    let ledger = Ledger {
        entries: vec![entry(Role::Debit, &seen), entry(Role::Debit, &seen)],
        claim: None,
    };

    assert_eq!(finding(unmoved(&seen, &ledger)), Some(Finding::Mismatch));
}

#[test]
fn two_remittances_whose_debits_are_swapped_both_differ_though_counts_and_totals_are_the_same() {
    let one = seen_of(
        Uuid::from_u128(1),
        "1",
        24_000,
        to_member(ToMember::Completed),
    );
    let other = seen_of(
        Uuid::from_u128(2),
        "3",
        76_000,
        Standing::ToMember(member("4"), ToMember::Completed),
    );
    let entries = |seen: &Seen| vec![entry(Role::Debit, seen), entry(Role::Credit, seen)];
    let (mut of_one, mut of_other) = (entries(&one), entries(&other));
    let total = |entries: &[Entry]| -> i64 {
        entries
            .iter()
            .flat_map(|entry| &entry.lines)
            .map(|line| line.amount.abs())
            .sum()
    };
    let before = (
        of_one.len() + of_other.len(),
        total(&of_one) + total(&of_other),
    );

    let lines = std::mem::take(&mut of_one[0].lines);
    of_one[0].lines = std::mem::replace(&mut of_other[0].lines, lines);

    assert_eq!(
        before,
        (
            of_one.len() + of_other.len(),
            total(&of_one) + total(&of_other)
        )
    );
    for (seen, entries) in [(one, of_one), (other, of_other)] {
        let ledger = Ledger {
            entries,
            claim: None,
        };
        assert_eq!(finding(unmoved(&seen, &ledger)), Some(Finding::Mismatch));
    }
}

#[test]
fn a_remittance_that_moved_between_the_two_looks_is_put_off() {
    let first = seen(to_member(ToMember::Debited));
    let ledger = Ledger {
        entries: vec![entry(Role::Debit, &first)],
        claim: None,
    };
    let later = Seen {
        updated_at: OffsetDateTime::UNIX_EPOCH + time::Duration::SECOND,
        ..first.clone()
    };
    let completed = seen(to_member(ToMember::Completed));

    for second in [
        Look::Read(later),
        Look::Read(completed),
        Look::Unreadable("gone".to_owned()),
    ] {
        assert_eq!(
            judge(&Look::Read(first.clone()), &ledger, &second),
            Verdict::Deferred
        );
    }
}

#[test]
fn a_row_this_version_cannot_read_is_not_compared_and_says_why() {
    let look = Look::Unreadable("the status PAUSED is not one this version reads".to_owned());

    let Verdict::Differs(found) = judge(&look, &Ledger::default(), &look) else {
        panic!("judged");
    };

    assert_eq!(found.finding, Finding::NotCompared);
    assert!(found.remittance_service.contains("PAUSED"));
    assert_eq!(found.ledger, "no entries, no claim");
}

#[test]
fn a_finding_shows_both_sides_and_what_differs_within_the_lengths_of_its_columns() {
    let seen = seen(to_member(ToMember::Completed));
    let ledger = Ledger {
        entries: vec![entry(Role::Debit, &seen)],
        claim: None,
    };

    let Verdict::Differs(found) = unmoved(&seen, &ledger) else {
        panic!("agreed");
    };

    assert_eq!(found.finding, Finding::Missing);
    for part in ["Completed", "from 1", "amount 24000", "CREDIT is missing"] {
        assert!(
            found.remittance_service.contains(part),
            "{part}: {}",
            found.remittance_service
        );
    }
    for part in [
        key("decrease").as_str(),
        "WALLET \"1\" 24000 KRW",
        "no claim",
    ] {
        assert!(found.ledger.contains(part), "{part}: {}", found.ledger);
    }

    let long = changed(&ledger, Role::Debit, |entry| {
        entry.key = "k".repeat(3 * LONGEST_LEDGER_EVIDENCE)
    });
    let Verdict::Differs(found) = unmoved(&seen, &long) else {
        panic!("agreed");
    };
    assert_eq!(found.ledger.chars().count(), LONGEST_LEDGER_EVIDENCE);
    assert!(found.remittance_service.chars().count() <= LONGEST_REMITTANCE_EVIDENCE);
}

fn row(kind: &str, status: &str) -> Row {
    Row {
        id: id(),
        kind: kind.to_owned(),
        status: status.to_owned(),
        from: 1,
        to: (kind == MEMBER).then_some(2),
        amount: AMOUNT,
        closed_without_the_bank: false,
        acknowledged_as_paid_after_the_refund: false,
        refund_refusal: None,
        refunded_by: None,
        paid_after_refund: false,
        bank_claim_answered_at: None,
        updated_at: OffsetDateTime::UNIX_EPOCH,
    }
}

fn standing(row: Row) -> Standing {
    match row.clone().look() {
        Look::Read(seen) => {
            assert_eq!(
                (seen.id, seen.from.as_str(), seen.amount, seen.updated_at),
                (row.id, FROM, row.amount, row.updated_at)
            );
            seen.standing
        }
        Look::Unreadable(why) => panic!("{row:?} is unreadable: {why}"),
    }
}

#[test]
fn a_row_is_read_as_where_the_remittance_stands() {
    let refunded_by = || Some(ANOTHER_REFUND.to_owned());
    let another = || RefundedBy::Another(ANOTHER_REFUND.to_owned());
    for (status, to_a_member, to_a_bank) in [
        ("REQUESTED", Some(ToMember::Requested), ToBank::Requested),
        ("DEBITED", Some(ToMember::Debited), ToBank::Debited),
        ("TRANSFERRING", None, ToBank::Transferring),
        ("COMPLETED", Some(ToMember::Completed), ToBank::Completed),
        ("FAILED", Some(ToMember::Failed), ToBank::Failed),
        (
            "REFUNDING",
            Some(ToMember::Refunding),
            ToBank::Refunding(Refunding::Usual),
        ),
        (
            "REFUNDED",
            Some(ToMember::Refunded(RefundedBy::ItsOwnRequest)),
            ToBank::Refunded(BankRefund::Usual(RefundedBy::ItsOwnRequest)),
        ),
        (
            "REFUND_CLOSED",
            Some(ToMember::RefundClosed(closed(true))),
            ToBank::RefundClosed(closed(true)),
        ),
    ] {
        match to_a_member {
            Some(at) => assert_eq!(standing(row(MEMBER, status)), to_member(at), "{status}"),
            None => assert!(
                matches!(row(MEMBER, status).look(), Look::Unreadable(why) if why.contains(status)),
                "{status}"
            ),
        }
        assert_eq!(
            standing(row(BANK_ACCOUNT, status)),
            to_bank(to_a_bank),
            "{status}"
        );
    }
    for kind in [MEMBER, BANK_ACCOUNT] {
        let refunded = Row {
            refunded_by: refunded_by(),
            refund_refusal: Some("ALREADY_REFUNDED".to_owned()),
            closed_without_the_bank: kind == BANK_ACCOUNT,
            ..row(kind, "REFUNDED")
        };
        let expected = match kind {
            MEMBER => to_member(ToMember::Refunded(another())),
            _ => to_bank(ToBank::Refunded(BankRefund::Usual(another()))),
        };
        assert_eq!(standing(refunded), expected, "{kind}");
    }
    let answered = OffsetDateTime::UNIX_EPOCH + time::Duration::HOUR;
    for (paid, answered_at, acknowledged) in [
        (false, None, false),
        (true, None, false),
        (false, Some(answered), false),
        (true, Some(answered), false),
        (true, Some(answered), true),
    ] {
        let told = told(paid, answered_at.is_some(), acknowledged);
        let closed_by_hand = |status: &str| Row {
            closed_without_the_bank: true,
            paid_after_refund: paid,
            bank_claim_answered_at: answered_at,
            acknowledged_as_paid_after_the_refund: acknowledged,
            ..row(BANK_ACCOUNT, status)
        };
        assert_eq!(
            standing(closed_by_hand("REFUNDING")),
            to_bank(ToBank::Refunding(Refunding::AheadOfBank(told)))
        );
        assert_eq!(standing(closed_by_hand("REFUNDED")), ahead_of_bank(told));
        assert_eq!(
            standing(closed_by_hand("REFUND_CLOSED")),
            to_bank(ToBank::RefundClosed(closed(true)))
        );
    }
}

#[test]
fn a_row_with_a_name_or_a_number_this_version_does_not_read_is_unreadable() {
    for (what, unreadable) in [
        ("PAUSED", row(MEMBER, "PAUSED")),
        ("CARD", row("CARD", "REQUESTED")),
        (
            "no receiver",
            Row {
                to: None,
                ..row(MEMBER, "DEBITED")
            },
        ),
        (
            "-2",
            Row {
                to: Some(-2),
                ..row(MEMBER, "DEBITED")
            },
        ),
        (
            "-1",
            Row {
                from: -1,
                ..row(BANK_ACCOUNT, "DEBITED")
            },
        ),
    ] {
        assert!(
            matches!(unreadable.clone().look(), Look::Unreadable(why) if why.contains(what)),
            "{unreadable:?}"
        );
    }
}

#[test]
fn a_closed_refund_expects_the_debit_unless_the_ledger_refused_for_lack_of_one() {
    for (refusal, debit_stands) in [
        (Some(RefundRefusal::NoDecrease), false),
        (Some(RefundRefusal::DecreaseNotApplied), false),
        (Some(RefundRefusal::AlreadyRefunded), true),
        (Some(RefundRefusal::RefundedInPart), true),
        (Some(RefundRefusal::NotWaitingForTheBank), true),
        (Some(RefundRefusal::NotRefundable), true),
        (Some(RefundRefusal::EntryNotPostable), true),
        (None, true),
    ] {
        for kind in [MEMBER, BANK_ACCOUNT] {
            let closed_row = Row {
                refund_refusal: refusal.map(|refusal| refusal.as_str().to_owned()),
                ..row(kind, "REFUND_CLOSED")
            };
            let Look::Read(seen) = closed_row.look() else {
                panic!("unreadable");
            };
            let with_the_debit = Ledger {
                entries: vec![entry(Role::Debit, &seen)],
                claim: None,
            };
            let (with, without) = if debit_stands {
                (None, Some(Finding::Missing))
            } else {
                (Some(Finding::Unexpected), None)
            };

            assert_eq!(
                finding(unmoved(&seen, &with_the_debit)),
                with,
                "{refusal:?}"
            );
            assert_eq!(
                finding(unmoved(&seen, &Ledger::default())),
                without,
                "{refusal:?}"
            );
            for refund in [Role::Refund, Role::RefundByAnother] {
                let refunded = Ledger {
                    entries: [with_the_debit.entries.clone(), vec![entry(refund, &seen)]].concat(),
                    claim: None,
                };
                assert!(
                    matches!(
                        finding(unmoved(&seen, &refunded)),
                        Some(Finding::Unexpected)
                    ),
                    "{refusal:?} {refund:?}"
                );
            }
        }
    }
    let closed_though_refunded = Row {
        refund_refusal: Some("ALREADY_REFUNDED".to_owned()),
        refunded_by: Some(ANOTHER_REFUND.to_owned()),
        ..row(MEMBER, "REFUND_CLOSED")
    };
    let Look::Read(seen) = closed_though_refunded.look() else {
        panic!("unreadable");
    };
    assert_eq!(seen.refunded_by_another(), Some(ANOTHER_REFUND));
}

#[test]
fn the_names_are_those_of_the_ledger_and_of_the_findings() {
    for role in Role::ALL {
        assert_eq!(Role::named(role.name()), Some(role));
    }
    for status in ClaimStatus::ALL {
        assert_eq!(ClaimStatus::named(status.name()), Some(status));
    }
    assert_eq!(Role::named("PAYOUT"), None);
    assert_eq!(ClaimStatus::named("CLOSED"), None);
    assert_eq!(
        Finding::ALL.map(Finding::name),
        [
            "MISSING",
            "UNEXPECTED",
            "MISMATCH",
            "ENTRY_WITHOUT_A_REMITTANCE",
            "NOT_COMPARED"
        ]
    );
}
