use jaypay_top_up_review::Resolution::{Charged, Refunded};
use time::OffsetDateTime;

use super::{super::*, *};
use Hold::{RefundUnconfirmed, RefusedCharge};

const ID: &str = "r-1";
const MEMBER: &str = "7";
const AMOUNT: i64 = 7_000;
const EARLIER_SEND: &str = "an earlier send of it may have been kept";

const EVERY_KEPT: [Kept; 7] = [
    Kept::Nothing,
    Kept::Voided,
    Kept::Credited,
    Kept::Held(RefusedCharge),
    Kept::Held(RefundUnconfirmed),
    Kept::Released,
    Kept::CreditedFromHold,
];

fn line(account: &str, owner: &str, amount: i64) -> Line {
    Line {
        account: account.to_owned(),
        owner: owner.to_owned(),
        currency: CURRENCY.to_owned(),
        amount,
    }
}

fn posted(posting: Posting, amount: i64) -> Entry {
    let bank = |amount| line(BANK, "", amount);
    let suspense = |amount| line(RECHARGE_SUSPENSE, ID, amount);
    let (key, lines) = match posting {
        Posting::Hold => (format!("held:{ID}"), vec![bank(amount), suspense(-amount)]),
        Posting::Release => (
            format!("released:{ID}"),
            vec![suspense(amount), bank(-amount)],
        ),
        Posting::Credit => (
            ID.to_owned(),
            vec![bank(amount), line(WALLET, MEMBER, -amount)],
        ),
    };
    Entry {
        key,
        request_id: ID.to_owned(),
        lines,
        recorded_at: OffsetDateTime::UNIX_EPOCH,
    }
}

fn answer(result: TopUpResult, postings: &[Posting]) -> Answer {
    answer_of(result, postings, AMOUNT)
}

fn answer_of(result: TopUpResult, postings: &[Posting], amount: i64) -> Answer {
    Answer {
        member: MEMBER.to_owned(),
        amount,
        result,
        entries: postings
            .iter()
            .map(|posting| posted(*posting, amount))
            .collect(),
    }
}

fn records(kept: Kept) -> Records {
    use Posting::{Credit, Hold, Release};
    use TopUpResult as R;
    Records::Agrees(match kept {
        Kept::Nothing => return Records::Nothing,
        Kept::Voided => answer(R::Failed, &[]),
        Kept::Credited => answer(R::Succeeded, &[Credit]),
        Kept::Held(RefusedCharge) => answer(R::ChargeRefusedButMoved, &[Hold]),
        Kept::Held(RefundUnconfirmed) => answer(R::RollbackUnconfirmed, &[Hold]),
        Kept::Released => answer(R::Failed, &[Release, Hold]),
        Kept::CreditedFromHold => answer(R::Succeeded, &[Credit, Hold, Release]),
    })
}

fn seen(standing: Standing) -> Seen {
    Seen {
        top_up: TopUp {
            request_id: ID.to_owned(),
            member: MEMBER.to_owned(),
            amount: AMOUNT,
            standing,
        },
        mark: Mark {
            version: 5,
            lease: None,
        },
    }
}

fn unmoved(standing: Standing, ledger: &Records) -> Verdict {
    let look = Look::Read(seen(standing));
    judge(&look, ledger, Some(&look))
}

fn finding(verdict: Verdict) -> Option<Finding> {
    match verdict {
        Verdict::Differs(found) => Some(found.finding),
        Verdict::Agrees(_) => None,
        Verdict::Deferred => panic!("the top-up was put off"),
    }
}

#[test]
fn what_the_ledger_keeps_is_judged_by_where_the_top_up_stands() {
    for (standing, expected) in [
        (Standing::ClaimRefused, "= + + + + + +"),
        (Standing::NothingAsked, "= + + + + + +"),
        (Standing::Voiding, "= = + + + + +"),
        (Standing::RollingBack, "- = + + + + +"),
        (Standing::Crediting, "= - = + + + +"),
        (Standing::HoldingARefusedCharge, "= - + = x + +"),
        (Standing::HoldingARefund, "- = + x = + +"),
        (Standing::HeldForARefund, "- - x x = + +"),
        (Standing::Releasing, "- - x x = = +"),
        (Standing::InReview(RefusedCharge), "- - x = x + +"),
        (Standing::InReview(RefundUnconfirmed), "- - x x = + +"),
        (Standing::Settling(RefusedCharge, Refunded), "- - x = x = +"),
        (
            Standing::Settling(RefundUnconfirmed, Refunded),
            "- - x x = = +",
        ),
        (Standing::Settling(RefusedCharge, Charged), "- - - = x - ="),
        (
            Standing::Settling(RefundUnconfirmed, Charged),
            "- - - x = - =",
        ),
        (Standing::Credited, "- - = x x x +"),
        (Standing::CreditedAfterReview, "- - - - - - ="),
        (Standing::Failed, "- = + + + + +"),
        (Standing::RolledBack, "- = + - - = +"),
        (Standing::RefundedAfterReview, "- - x - - = +"),
        (Standing::Refused(Asked::Credit), "= + + + + + +"),
        (Standing::Refused(Asked::Void), "= + + + + + +"),
        (
            Standing::Refused(Asked::Hold(RefusedCharge)),
            "= + + + + + +",
        ),
        (
            Standing::Refused(Asked::Hold(RefundUnconfirmed)),
            "- = + x = + +",
        ),
        (
            Standing::Refused(Asked::Release(RefusedCharge)),
            "- - x = x + +",
        ),
        (
            Standing::Refused(Asked::Release(RefundUnconfirmed)),
            "- - x x = + +",
        ),
    ] {
        let judged: Vec<&str> = EVERY_KEPT
            .into_iter()
            .map(|kept| match finding(unmoved(standing, &records(kept))) {
                None => "=",
                Some(Finding::Missing) => "-",
                Some(Finding::Unexpected) => "+",
                Some(Finding::Mismatch) => "x",
                Some(other) => other.name(),
            })
            .collect();
        assert_eq!(judged.join(" "), expected, "{standing:?}");
    }
}

#[test]
fn a_top_up_that_agrees_is_open_settled_or_refused() {
    use Progress::{Open, Refused, Settled};
    for (standing, kept, progress) in [
        (Standing::NothingAsked, Kept::Nothing, Open),
        (Standing::Voiding, Kept::Voided, Open),
        (Standing::RollingBack, Kept::Voided, Open),
        (Standing::Crediting, Kept::Credited, Open),
        (Standing::HoldingARefusedCharge, Kept::Nothing, Open),
        (Standing::HoldingARefund, Kept::Voided, Open),
        (
            Standing::HeldForARefund,
            Kept::Held(RefundUnconfirmed),
            Open,
        ),
        (Standing::Releasing, Kept::Released, Open),
        (
            Standing::Settling(RefusedCharge, Charged),
            Kept::CreditedFromHold,
            Open,
        ),
        (
            Standing::InReview(RefusedCharge),
            Kept::Held(RefusedCharge),
            Settled,
        ),
        (Standing::Credited, Kept::Credited, Settled),
        (
            Standing::CreditedAfterReview,
            Kept::CreditedFromHold,
            Settled,
        ),
        (Standing::Failed, Kept::Voided, Settled),
        (Standing::RolledBack, Kept::Voided, Settled),
        (Standing::RefundedAfterReview, Kept::Released, Settled),
        (Standing::Refused(Asked::Credit), Kept::Nothing, Refused),
    ] {
        assert_eq!(
            unmoved(standing, &records(kept)),
            Verdict::Agrees(progress),
            "{standing:?}"
        );
    }
}

#[test]
fn a_void_leaves_a_record_that_an_ended_top_up_must_have_and_one_not_sent_must_not() {
    for (standing, kept, expected) in [
        (Standing::Failed, Kept::Nothing, Finding::Missing),
        (Standing::RolledBack, Kept::Nothing, Finding::Missing),
        (Standing::NothingAsked, Kept::Voided, Finding::Unexpected),
    ] {
        assert_eq!(
            finding(unmoved(standing, &records(kept))),
            Some(expected),
            "{standing:?}"
        );
    }
}

#[test]
fn a_step_refused_after_an_earlier_send_was_kept_differs_and_says_so() {
    for (asked, really_refused, kept_before) in [
        (Asked::Credit, Kept::Nothing, Kept::Credited),
        (Asked::Void, Kept::Nothing, Kept::Voided),
        (
            Asked::Hold(RefusedCharge),
            Kept::Nothing,
            Kept::Held(RefusedCharge),
        ),
        (
            Asked::Release(RefusedCharge),
            Kept::Held(RefusedCharge),
            Kept::Released,
        ),
        (
            Asked::Release(RefundUnconfirmed),
            Kept::Held(RefundUnconfirmed),
            Kept::Released,
        ),
    ] {
        let standing = Standing::Refused(asked);
        assert_eq!(
            unmoved(standing, &records(really_refused)),
            Verdict::Agrees(Progress::Refused),
            "{asked:?}"
        );
        let Verdict::Differs(found) = unmoved(standing, &records(kept_before)) else {
            panic!("{asked:?} was kept and still agrees");
        };
        assert_eq!(found.finding, Finding::Unexpected, "{asked:?}");
        assert!(
            found.wallet_service.contains(&format!(
                "refused {asked:?}; the ledger keeps what {asked:?} leaves"
            )) && found.wallet_service.contains(EARLIER_SEND),
            "{}",
            found.wallet_service
        );
    }
    for kept in [Kept::Voided, Kept::Held(RefundUnconfirmed)] {
        assert_eq!(
            unmoved(
                Standing::Refused(Asked::Hold(RefundUnconfirmed)),
                &records(kept)
            ),
            Verdict::Agrees(Progress::Refused),
            "a refused hold does not tell whether an earlier one was kept"
        );
    }
    let Verdict::Differs(other) = unmoved(Standing::Refused(Asked::Credit), &records(Kept::Voided))
    else {
        panic!("a void nobody asked for agrees");
    };
    assert!(!other.wallet_service.contains(EARLIER_SEND));
}

#[test]
fn another_member_amount_or_line_is_a_mismatch_even_without_an_entry() {
    let changed = |kept: Kept, change: fn(&mut Answer)| {
        let Records::Agrees(mut answer) = records(kept) else {
            panic!("{kept:?} has no answer");
        };
        change(&mut answer);
        Records::Agrees(answer)
    };
    for (standing, ledger) in [
        (
            Standing::Failed,
            changed(Kept::Voided, |answer| answer.member = "8".to_owned()),
        ),
        (
            Standing::Failed,
            changed(Kept::Voided, |answer| answer.amount = 5_000),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| answer.member = "8".to_owned()),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| answer.amount = 5_000),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| {
                answer.entries[0].lines[1].owner = "8".to_owned()
            }),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| {
                answer.entries[0].lines[1].currency = "USD".to_owned()
            }),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| {
                answer.entries[0].lines[0].account = "DIRECT_TOP_UP_CLEARING".to_owned()
            }),
        ),
        (
            Standing::Credited,
            changed(Kept::Credited, |answer| {
                answer.entries[0].lines.push(line(WALLET, MEMBER, 1))
            }),
        ),
        (
            Standing::RefundedAfterReview,
            changed(Kept::Released, |answer| {
                answer.entries[0].lines[0].owner = "r-2".to_owned()
            }),
        ),
        (
            Standing::Credited,
            Records::Agrees(answer_of(TopUpResult::Succeeded, &[Posting::Credit], 5_000)),
        ),
    ] {
        assert_eq!(
            finding(unmoved(standing, &ledger)),
            Some(Finding::Mismatch),
            "{ledger:?}"
        );
    }
}

#[test]
fn a_top_up_that_moved_between_the_two_looks_is_put_off_whatever_the_ledger_says() {
    let first = seen(Standing::Credited);
    let another_version = Seen {
        mark: Mark {
            version: 6,
            ..first.mark
        },
        ..first.clone()
    };
    let another_lease = Seen {
        mark: Mark {
            lease: Some(Uuid::new_v4()),
            ..first.mark
        },
        ..first.clone()
    };
    let another_top_up = seen(Standing::Crediting);
    for second in [another_version, another_lease, another_top_up] {
        for ledger in [
            records(Kept::Credited),
            Records::Nothing,
            Records::Disagrees {
                entries: Vec::new(),
                opened_elsewhere: false,
            },
        ] {
            assert_eq!(
                judge(
                    &Look::Read(first.clone()),
                    &ledger,
                    Some(&Look::Read(second.clone()))
                ),
                Verdict::Deferred,
                "{second:?} {ledger:?}"
            );
        }
    }
    assert_eq!(
        judge(
            &Look::Unreadable("broken".to_owned()),
            &records(Kept::Credited),
            Some(&Look::Read(first))
        ),
        Verdict::Deferred
    );
}

#[test]
fn a_top_up_that_is_gone_or_cannot_be_read_twice_is_a_defect_of_wallet_service() {
    let read = Look::Read(seen(Standing::Credited));
    let broken = Look::Unreadable("the top-up r-1 has no saga".to_owned());
    for (first, second) in [(&read, None), (&broken, None), (&broken, Some(&broken))] {
        for ledger in [
            records(Kept::Credited),
            Records::Disagrees {
                entries: Vec::new(),
                opened_elsewhere: false,
            },
        ] {
            assert_eq!(
                finding(judge(first, &ledger, second)),
                Some(Finding::WalletRecordsDisagree)
            );
        }
    }
    let Verdict::Differs(found) = judge(&broken, &Records::Nothing, Some(&broken)) else {
        panic!("a top-up nobody can read agrees");
    };
    assert_eq!(found.wallet_service, "the top-up r-1 has no saga");
    assert_eq!(found.ledger, "NOTHING");
}

#[test]
fn records_that_agree_with_each_other_and_carry_another_result_are_a_defect_of_the_ledger() {
    use Posting::{Credit, Hold, Release};
    let sets: [&[Posting]; 10] = [
        &[],
        &[Hold],
        &[Release],
        &[Credit],
        &[Hold, Release],
        &[Hold, Credit],
        &[Release, Credit],
        &[Hold, Release, Credit],
        &[Hold, Hold],
        &[Credit, Credit],
    ];
    let mut carried = 0;
    for result in TopUpResult::ALL {
        for postings in sets {
            let ledger = Records::Agrees(answer(result, postings));
            if result == TopUpResult::Pending && postings.is_empty() {
                assert_eq!(
                    unmoved(Standing::NothingAsked, &ledger),
                    Verdict::Agrees(Progress::Open)
                );
                assert_eq!(
                    finding(unmoved(Standing::ClaimRefused, &ledger)),
                    Some(Finding::Unexpected)
                );
                continue;
            }
            if EVERY_KEPT.into_iter().any(|kept| {
                let Records::Agrees(known) = records(kept) else {
                    return false;
                };
                known.result == result
                    && known.entries.len() == postings.len()
                    && postings
                        .iter()
                        .all(|posting| known.entries.contains(&posted(*posting, AMOUNT)))
            }) && postings != [Hold, Hold]
                && postings != [Credit, Credit]
            {
                carried += 1;
                continue;
            }
            assert_eq!(
                finding(unmoved(Standing::Credited, &ledger)),
                Some(Finding::LedgerRecordsDisagree),
                "{result:?} {postings:?}"
            );
        }
    }
    assert_eq!(carried, 6);
    let mut stray = answer(TopUpResult::Succeeded, &[Credit]);
    stray.entries[0].key = "r-1-increase".to_owned();
    for ledger in [
        Records::Agrees(stray),
        Records::Disagrees {
            entries: Vec::new(),
            opened_elsewhere: false,
        },
    ] {
        assert_eq!(
            finding(unmoved(Standing::Credited, &ledger)),
            Some(Finding::LedgerRecordsDisagree)
        );
    }
}

#[test]
fn two_top_ups_whose_entries_changed_places_both_differ_while_the_totals_agree() {
    assert_eq!(
        [
            (Standing::Credited, Kept::Voided),
            (Standing::Failed, Kept::Credited)
        ]
        .map(|(standing, kept)| finding(unmoved(standing, &records(kept)))),
        [Some(Finding::Missing), Some(Finding::Unexpected)]
    );
    let ledger = |amount| {
        Records::Agrees(answer_of(
            TopUpResult::Succeeded,
            &[Posting::Credit],
            amount,
        ))
    };
    let judged = |amount: i64, kept: i64| {
        let mut top_up = seen(Standing::Credited);
        top_up.top_up.amount = amount;
        let look = Look::Read(top_up);
        finding(judge(&look, &ledger(kept), Some(&look)))
    };
    assert_eq!((judged(100, 100), judged(200, 200)), (None, None));
    assert_eq!(
        (judged(100, 200), judged(200, 100)),
        (Some(Finding::Mismatch), Some(Finding::Mismatch))
    );
}

#[test]
fn a_hold_under_the_key_of_the_release_before_is_the_same_hold() {
    let mut hold = answer(TopUpResult::ChargeRefusedButMoved, &[Posting::Hold]);
    hold.entries[0].key = "r-1-held".to_owned();
    assert_eq!(
        unmoved(Standing::InReview(RefusedCharge), &Records::Agrees(hold)),
        Verdict::Agrees(Progress::Settled)
    );
}

#[test]
fn an_entry_is_told_by_its_key_and_by_its_lines_in_either_order() {
    let credit = || answer(TopUpResult::Succeeded, &[Posting::Credit]);
    let mut turned = credit();
    turned.entries[0].lines.reverse();
    assert_eq!(
        unmoved(Standing::Credited, &Records::Agrees(turned)),
        Verdict::Agrees(Progress::Settled)
    );
    let mut backwards = credit();
    for line in &mut backwards.entries[0].lines {
        line.amount *= -1;
    }
    assert_eq!(
        finding(unmoved(Standing::Credited, &Records::Agrees(backwards))),
        Some(Finding::Mismatch)
    );
    let named_like_a_hold = "r-1-held";
    let mut own = seen(Standing::Credited);
    own.top_up.request_id = named_like_a_hold.to_owned();
    let mut kept = credit();
    kept.entries[0].key = named_like_a_hold.to_owned();
    kept.entries[0].request_id = named_like_a_hold.to_owned();
    let look = Look::Read(own);
    assert_eq!(
        judge(&look, &Records::Agrees(kept), Some(&look)),
        Verdict::Agrees(Progress::Settled)
    );
}

#[test]
fn what_was_not_compared_and_an_entry_alone_say_why_and_fit_their_columns() {
    let moved = Found::moved_between_the_two_looks();
    let alone = Found::not_answered_for(&"é".repeat(LONGEST_LEDGER_EVIDENCE));
    assert_eq!(
        (moved.finding, alone.finding),
        (Finding::NotCompared, Finding::NotCompared)
    );
    assert_ne!(moved.wallet_service, alone.wallet_service);
    assert!(alone.ledger.starts_with("answers for other top-ups"));
    assert_eq!(alone.ledger.chars().count(), LONGEST_LEDGER_EVIDENCE);

    let posted: Vec<Entry> = vec![posted(Posting::Credit, AMOUNT); 200];
    let entries: Vec<&Entry> = posted.iter().collect();
    let orphan = Found::entries_without_a_top_up(&entries);
    assert_eq!(orphan.finding, Finding::EntryWithoutATopUp);
    assert!(orphan.ledger.starts_with("r-1 [BANK \"\" 7000 KRW"));
    assert_eq!(orphan.ledger.chars().count(), LONGEST_LEDGER_EVIDENCE);
}

#[test]
fn the_evidence_shows_both_sides_and_fits_its_columns() {
    let mut first = seen(Standing::InReview(RefusedCharge));
    first.mark.lease = Some(Uuid::new_v4());
    let look = Look::Read(first);
    let Verdict::Differs(found) = judge(&look, &records(Kept::Credited), Some(&look)) else {
        panic!("a hold and a credit agree");
    };
    assert_eq!(
        found.wallet_service,
        "InReview(RefusedCharge), member 7, amount 7000, version 5, an action in progress"
    );
    assert_eq!(
        found.ledger,
        "AGREES, SUCCEEDED, member 7, amount 7000, entries r-1 [BANK \"\" 7000 KRW, WALLET \"7\" -7000 KRW]"
    );

    let many = Records::Disagrees {
        entries: vec![posted(Posting::Hold, AMOUNT); 200],
        opened_elsewhere: false,
    };
    let broken = Look::Unreadable("é".repeat(LONGEST_WALLET_EVIDENCE + 1));
    let Verdict::Differs(found) = judge(&broken, &many, Some(&broken)) else {
        panic!("a top-up nobody can read agrees");
    };
    assert_eq!(
        found.wallet_service.chars().count(),
        LONGEST_WALLET_EVIDENCE
    );
    assert_eq!(found.ledger.chars().count(), LONGEST_LEDGER_EVIDENCE);
}

#[test]
fn every_finding_has_a_name_of_its_own() {
    assert_eq!(
        Finding::ALL.map(Finding::name),
        [
            "MISSING",
            "UNEXPECTED",
            "MISMATCH",
            "LEDGER_RECORDS_DISAGREE",
            "WALLET_RECORDS_DISAGREE",
            "NOT_COMPARED",
            "ENTRY_WITHOUT_A_TOP_UP",
        ]
    );
}

#[test]
fn only_a_refused_claim_may_agree_with_a_different_owner() {
    for (standing, opened_elsewhere) in [
        (Standing::ClaimRefused, false),
        (Standing::Credited, true),
        (Standing::Failed, true),
    ] {
        let records = Records::Disagrees {
            entries: Vec::new(),
            opened_elsewhere,
        };
        assert_eq!(
            finding(unmoved(standing, &records)),
            Some(Finding::LedgerRecordsDisagree)
        );
    }
}
