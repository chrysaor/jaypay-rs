use super::*;
use crate::domain::{
    Currency, PaymentStatus, Price,
    ledger_check::Debit,
    payout_progress::{LatestBatch, PayoutRecords},
};

const CURRENCY: &str = Currency::Krw.as_str();
const MERCHANT: &str = "8";
const OWED: i64 = 9_700;
const FEE: i64 = 300;

fn payment(status: PaymentStatus, payout: PayoutRecords) -> PaymentSeen {
    PaymentSeen {
        id: 71,
        status,
        debit: Debit::new(
            "7".to_owned(),
            MERCHANT.to_owned(),
            Price::new(10_000).unwrap(),
            FEE,
            CURRENCY.to_owned(),
        )
        .unwrap(),
        payout: PayoutProgress::read(status, &payout),
    }
}

#[derive(Clone, Copy, Debug)]
struct Transfer {
    prepared: bool,
    old_payout_paid: bool,
    batch: Option<LatestBatch>,
}

const NOT_STARTED: PayoutRecords = PayoutRecords {
    started: false,
    in_the_ledger: false,
    amounts: PayoutAmounts {
        owed: OWED,
        offset: 0,
        fee: Some(FEE),
    },
    prepared: false,
    old_payout_paid: false,
    batch: None,
    came_back_before: 0,
};
const QUOTED: PayoutRecords = PayoutRecords {
    started: true,
    ..NOT_STARTED
};

fn recorded(offset: i64, transfer: Transfer) -> PayoutRecords {
    PayoutRecords {
        started: true,
        in_the_ledger: true,
        amounts: PayoutAmounts {
            owed: OWED,
            offset,
            fee: Some(FEE),
        },
        prepared: transfer.prepared,
        old_payout_paid: transfer.old_payout_paid,
        batch: transfer.batch,
        came_back_before: 0,
    }
}

fn by_attempts(paid: bool) -> Transfer {
    Transfer {
        prepared: false,
        old_payout_paid: paid,
        batch: None,
    }
}

fn waiting() -> Transfer {
    Transfer {
        prepared: true,
        old_payout_paid: false,
        batch: None,
    }
}

fn in_an_open_batch() -> Transfer {
    Transfer {
        batch: Some(LatestBatch::Open),
        ..waiting()
    }
}

fn moved() -> Transfer {
    Transfer {
        batch: Some(LatestBatch::SettledThePayment {
            transaction_number: 41,
        }),
        ..waiting()
    }
}

fn given_back() -> Transfer {
    Transfer {
        batch: Some(LatestBatch::Returned {
            transaction_number: 41,
            return_number: 42,
        }),
        ..waiting()
    }
}

fn kept(offset: i64) -> PayoutKept {
    PayoutKept {
        merchant: MERCHANT.to_owned(),
        amount: OWED,
        offset,
        fee: Some(FEE),
        confirmed: false,
        returned: false,
        sent_before: 0,
        paid_again: 0,
    }
}

fn confirmed(offset: i64) -> PayoutKept {
    PayoutKept {
        confirmed: true,
        ..kept(offset)
    }
}

fn returned() -> PayoutKept {
    PayoutKept {
        returned: true,
        ..confirmed(0)
    }
}

fn judged(status: PaymentStatus, payout: PayoutRecords, told: PayoutTold) -> PayoutVerdict {
    let seen = payment(status, payout);
    judge(Some(&seen), &told, ReturnEntry::CanStillBeRead, Some(&seen))
}

fn found(verdict: PayoutVerdict) -> (Finding, String, String) {
    match verdict {
        PayoutVerdict::Differs(found) => (found.finding, found.payment_service, found.ledger),
        verdict => panic!("{verdict:?}"),
    }
}

fn finding(verdict: PayoutVerdict) -> Finding {
    found(verdict).0
}

use PaymentStatus::{Failed, Paid, Requested, Settled};
use PayoutVerdict::{Agrees, CanStillStart, InProgress, NotJudged};

#[test]
fn a_payout_the_ledger_was_not_asked_about_is_not_judged_whatever_the_service_keeps() {
    for (status, payout) in [
        (Paid, NOT_STARTED),
        (Paid, QUOTED),
        (Paid, recorded(0, by_attempts(true))),
        (Settled, recorded(0, by_attempts(true))),
        (Failed, NOT_STARTED),
    ] {
        assert_eq!(judged(status, payout, PayoutTold::NotTold), NotJudged);
    }
    assert_eq!(
        judge(
            None,
            &PayoutTold::NotTold,
            ReturnEntry::CanStillBeRead,
            None
        ),
        NotJudged
    );
}

#[test]
fn a_payout_that_moved_between_the_two_reads_is_not_judged() {
    let before = payment(Paid, recorded(0, by_attempts(true)));
    let after = payment(Settled, recorded(0, by_attempts(true)));
    let attempted = payment(Paid, recorded(0, by_attempts(false)));
    let told = PayoutTold::Kept(confirmed(0));

    assert_eq!(
        judge(
            Some(&before),
            &told,
            ReturnEntry::CanStillBeRead,
            Some(&after)
        ),
        NotJudged
    );
    assert_eq!(
        judge(
            Some(&attempted),
            &told,
            ReturnEntry::CanStillBeRead,
            Some(&before)
        ),
        NotJudged
    );
    assert_eq!(
        judge(Some(&before), &told, ReturnEntry::CanStillBeRead, None),
        NotJudged
    );
    assert_eq!(
        judge(None, &told, ReturnEntry::CanStillBeRead, Some(&before)),
        NotJudged
    );
}

#[test]
fn a_payment_without_a_payout_agrees_with_a_ledger_that_keeps_none() {
    for (status, verdict) in [
        (Requested, CanStillStart),
        (Paid, CanStillStart),
        (Failed, Agrees),
    ] {
        assert_eq!(judged(status, NOT_STARTED, PayoutTold::Nothing), verdict);
    }
    assert_eq!(
        judge(
            None,
            &PayoutTold::Nothing,
            ReturnEntry::CanStillBeRead,
            None
        ),
        Agrees
    );
}

#[test]
fn an_entry_of_a_payout_that_was_not_started_is_found() {
    for told in [kept(0), confirmed(0), returned()] {
        assert_eq!(
            finding(judged(Paid, NOT_STARTED, PayoutTold::Kept(told.clone()))),
            Finding::EntryOfAPayoutNotMade
        );
        assert_eq!(
            finding(judge(
                None,
                &PayoutTold::Kept(told),
                ReturnEntry::CanStillBeRead,
                None
            )),
            Finding::EntryOfAPayoutNotMade
        );
    }
}

#[test]
fn an_entry_of_a_payout_of_a_payment_that_failed_or_is_still_asked_is_found() {
    for (status, without_an_entry) in [(Failed, Agrees), (Requested, CanStillStart)] {
        for payout in [NOT_STARTED, QUOTED, recorded(0, by_attempts(true))] {
            assert_eq!(
                found(judged(status, payout, PayoutTold::Kept(confirmed(0)))),
                (
                    Finding::EntryOfAPayoutNotMade,
                    "no payout".to_owned(),
                    "KEPT, merchant 8, owed 9700, offset 0, sent 9700, confirmed, not returned"
                        .to_owned()
                )
            );
            assert_eq!(
                judged(status, payout, PayoutTold::Nothing),
                without_an_entry
            );
        }
    }
}

#[test]
fn a_payout_that_is_started_and_not_yet_recorded_is_in_progress_whatever_the_ledger_keeps() {
    for told in [
        PayoutTold::Nothing,
        PayoutTold::Kept(kept(0)),
        PayoutTold::Kept(kept(700)),
        PayoutTold::Kept(confirmed(0)),
        PayoutTold::Kept(PayoutKept {
            merchant: "9".to_owned(),
            ..kept(0)
        }),
    ] {
        assert_eq!(judged(Paid, QUOTED, told), InProgress);
    }
}

#[test]
fn a_recorded_payout_without_its_entry_is_found() {
    for (status, offset, transfer) in [
        (Paid, 0, by_attempts(false)),
        (Paid, 0, by_attempts(true)),
        (Settled, 0, by_attempts(true)),
        (Settled, OWED, by_attempts(false)),
        (Paid, 0, waiting()),
        (Settled, 0, moved()),
    ] {
        assert_eq!(
            found(judged(
                status,
                recorded(offset, transfer),
                PayoutTold::Nothing
            )),
            (
                Finding::PayoutWithoutAnEntry,
                format!(
                    "merchant 8, owed 9700, offset {offset}, sent {}",
                    OWED - offset
                ),
                "NOTHING".to_owned()
            )
        );
    }
}

#[test]
fn a_recorded_payout_that_waits_for_the_bank_is_in_progress() {
    for offset in [0, 700, OWED] {
        assert_eq!(
            judged(
                Paid,
                recorded(offset, by_attempts(false)),
                PayoutTold::Kept(kept(offset))
            ),
            InProgress
        );
    }
}

#[test]
fn a_payout_with_a_fee_agrees_on_what_the_merchant_was_owed_and_not_on_the_fee() {
    assert_eq!(
        judged(
            Settled,
            recorded(0, by_attempts(true)),
            PayoutTold::Kept(confirmed(0))
        ),
        Agrees
    );
}

#[test]
fn a_payout_that_keeps_back_a_part_agrees_once_the_rest_is_confirmed() {
    assert_eq!(
        judged(
            Settled,
            recorded(700, by_attempts(true)),
            PayoutTold::Kept(confirmed(700))
        ),
        Agrees
    );
}

#[test]
fn a_settled_payout_that_keeps_back_all_of_it_agrees_without_a_confirmation() {
    assert_eq!(
        judged(
            Settled,
            recorded(OWED, by_attempts(false)),
            PayoutTold::Kept(kept(OWED))
        ),
        Agrees
    );
}

#[test]
fn a_confirmation_of_a_payout_that_had_nothing_to_send_is_found() {
    assert_eq!(
        found(judged(
            Settled,
            recorded(OWED, by_attempts(false)),
            PayoutTold::Kept(confirmed(OWED))
        )),
        (
            Finding::EntryOfAPayoutNotMade,
            "merchant 8, owed 9700, offset 9700, sent 0, nothing for the bank to pay".to_owned(),
            "KEPT, merchant 8, owed 9700, offset 9700, sent 0, confirmed, not returned".to_owned()
        )
    );
}

#[test]
fn a_payout_the_bank_paid_is_in_progress_until_the_payment_is_settled() {
    for told in [kept(0), confirmed(0)] {
        assert_eq!(
            judged(Paid, recorded(0, by_attempts(true)), PayoutTold::Kept(told)),
            InProgress
        );
    }
}

#[test]
fn a_settled_payout_without_its_confirmation_is_found() {
    for transfer in [by_attempts(true), by_attempts(false), moved(), waiting()] {
        assert_eq!(
            found(judged(
                Settled,
                recorded(700, transfer),
                PayoutTold::Kept(kept(700))
            )),
            (
                Finding::PayoutWithoutAnEntry,
                "merchant 8, owed 9700, offset 700, sent 9000, paid by the bank".to_owned(),
                "KEPT, merchant 8, owed 9700, offset 700, sent 9000, not confirmed, not returned"
                    .to_owned()
            )
        );
    }
}

#[test]
fn a_payout_that_was_refused_and_then_paid_by_a_later_attempt_agrees() {
    assert_eq!(
        judged(
            Paid,
            recorded(0, by_attempts(false)),
            PayoutTold::Kept(kept(0))
        ),
        InProgress
    );
    assert_eq!(
        judged(
            Settled,
            recorded(0, by_attempts(true)),
            PayoutTold::Kept(confirmed(0))
        ),
        Agrees
    );
}

#[test]
fn a_confirmation_of_a_payout_that_no_attempt_paid_is_found() {
    assert_eq!(
        found(judged(
            Paid,
            recorded(0, by_attempts(false)),
            PayoutTold::Kept(confirmed(0))
        )),
        (
            Finding::EntryOfAPayoutNotMade,
            "merchant 8, owed 9700, offset 0, sent 9700, not paid by the bank".to_owned(),
            "KEPT, merchant 8, owed 9700, offset 0, sent 9700, confirmed, not returned".to_owned()
        )
    );
}

#[test]
fn a_ledger_one_step_ahead_of_a_prepared_payout_is_in_progress() {
    let waiting = waiting();
    for (payout, told) in [
        (QUOTED, kept(0)),
        (recorded(0, waiting), kept(0)),
        (recorded(0, waiting), confirmed(0)),
        (recorded(0, waiting), returned()),
    ] {
        assert_eq!(judged(Paid, payout, PayoutTold::Kept(told)), InProgress);
    }
    assert_eq!(
        judged(Settled, recorded(0, moved()), PayoutTold::Kept(returned())),
        InProgress
    );
}

#[test]
fn a_return_the_service_should_have_read_by_now_is_found_only_while_it_keeps_the_movement_alone() {
    let should_have_been_read = |status: PaymentStatus, transfer: Transfer| {
        let seen = payment(status, recorded(0, transfer));
        judge(
            Some(&seen),
            &PayoutTold::Kept(returned()),
            ReturnEntry::ShouldHaveBeenRead,
            Some(&seen),
        )
    };
    assert_eq!(
        found(should_have_been_read(Settled, moved())),
        (
            Finding::EntryOfAPayoutNotMade,
            "merchant 8, owed 9700, offset 0, sent 9700, paid by the bank".to_owned(),
            "KEPT, merchant 8, owed 9700, offset 0, sent 9700, confirmed, returned".to_owned()
        )
    );
    assert_eq!(should_have_been_read(Settled, given_back()), Agrees);
    assert_eq!(should_have_been_read(Paid, waiting()), InProgress);
}

#[test]
fn a_prepared_payout_agrees_with_its_confirmation_and_with_its_return() {
    assert_eq!(
        judged(
            Settled,
            recorded(0, moved()),
            PayoutTold::Kept(confirmed(0))
        ),
        Agrees
    );
    assert_eq!(
        judged(
            Settled,
            recorded(0, given_back()),
            PayoutTold::Kept(returned())
        ),
        Agrees
    );
}

#[test]
fn a_return_that_the_service_kept_and_the_ledger_does_not_is_found() {
    for told in [confirmed(0), kept(0)] {
        assert_eq!(
            found(judged(
                Settled,
                recorded(0, given_back()),
                PayoutTold::Kept(told.clone())
            )),
            (
                Finding::PayoutWithoutAnEntry,
                "merchant 8, owed 9700, offset 0, sent 9700, paid by the bank and returned to it"
                    .to_owned(),
                format!(
                    "KEPT, merchant 8, owed 9700, offset 0, sent 9700, {}, not returned",
                    if told.confirmed {
                        "confirmed"
                    } else {
                        "not confirmed"
                    }
                )
            )
        );
    }
}

#[test]
fn a_return_of_a_payout_that_was_not_prepared_is_found() {
    for status in [Paid, Settled] {
        assert_eq!(
            finding(judged(
                status,
                recorded(0, by_attempts(true)),
                PayoutTold::Kept(returned())
            )),
            Finding::EntryOfAPayoutNotMade
        );
    }
}

#[test]
fn an_old_settled_payment_that_kept_no_payout_columns_is_read_as_recorded_and_agrees() {
    let read_from_empty_columns = recorded(0, by_attempts(true));
    assert_eq!(
        judged(
            Settled,
            read_from_empty_columns,
            PayoutTold::Kept(confirmed(0))
        ),
        Agrees
    );
}

#[test]
fn a_payout_the_bank_paid_twice_agrees_whether_the_second_was_recovered_or_not() {
    for paid_again in [1, 3] {
        let told = PayoutKept {
            paid_again,
            ..confirmed(0)
        };
        assert_eq!(
            judged(
                Settled,
                recorded(0, by_attempts(true)),
                PayoutTold::Kept(told.clone())
            ),
            Agrees
        );
        assert_eq!(
            judged(Paid, recorded(0, by_attempts(true)), PayoutTold::Kept(told)),
            InProgress
        );
    }
}

#[test]
fn a_second_payment_of_a_payout_that_is_not_confirmed_is_found() {
    assert_eq!(
        found(judged(
            Paid,
            recorded(0, by_attempts(true)),
            PayoutTold::Kept(PayoutKept {
                paid_again: 2,
                ..kept(0)
            })
        )),
        (
            Finding::PayoutDiffers,
            "merchant 8, owed 9700, offset 0, sent 9700".to_owned(),
            "KEPT, merchant 8, owed 9700, offset 0, sent 9700, not confirmed, not returned, paid again"
                .to_owned()
        )
    );
}

#[test]
fn a_payout_of_another_merchant_another_amount_or_another_offset_alone_is_found() {
    let others = [
        PayoutKept {
            merchant: "9".to_owned(),
            ..confirmed(700)
        },
        PayoutKept {
            amount: OWED + 1,
            ..confirmed(700)
        },
        confirmed(701),
        confirmed(0),
    ];
    for told in others {
        for status in [Paid, Settled] {
            let (finding, payment_service, ledger) = found(judged(
                status,
                recorded(700, by_attempts(true)),
                PayoutTold::Kept(told.clone()),
            ));
            assert_eq!(finding, Finding::PayoutDiffers);
            assert_eq!(
                payment_service,
                "merchant 8, owed 9700, offset 700, sent 9000"
            );
            assert_eq!(
                ledger,
                format!(
                    "KEPT, merchant {}, owed {}, offset {}, sent {}",
                    told.merchant,
                    told.amount,
                    told.offset,
                    told.amount - told.offset
                )
            );
        }
    }
}

fn with_the_fee(fee: Option<i64>, payout: PayoutRecords) -> PayoutRecords {
    PayoutRecords {
        amounts: PayoutAmounts {
            fee,
            ..payout.amounts
        },
        ..payout
    }
}

fn told_the_fee(fee: Option<i64>, told: PayoutKept) -> PayoutTold {
    PayoutTold::Kept(PayoutKept { fee, ..told })
}

#[test]
fn a_payout_of_another_fee_alone_is_found_at_every_step_and_shows_both_fees() {
    for (status, transfer, told) in [
        (Paid, by_attempts(false), kept(0)),
        (Paid, by_attempts(true), confirmed(0)),
        (Settled, by_attempts(true), confirmed(0)),
        (Paid, waiting(), kept(0)),
        (Settled, moved(), confirmed(0)),
        (Settled, given_back(), returned()),
    ] {
        assert_eq!(
            found(judged(
                status,
                recorded(0, transfer),
                told_the_fee(Some(FEE - 1), told)
            )),
            (
                Finding::PayoutDiffers,
                "merchant 8, owed 9700, offset 0, sent 9700, fee 300".to_owned(),
                "KEPT, merchant 8, owed 9700, offset 0, sent 9700, fee 299".to_owned()
            ),
            "{status:?} {transfer:?}"
        );
    }
}

#[test]
fn a_payout_of_another_amount_and_another_fee_shows_the_fees_beside_the_amounts() {
    let other = PayoutKept {
        amount: OWED + 1,
        fee: Some(FEE - 1),
        ..confirmed(0)
    };
    assert_eq!(
        found(judged(
            Settled,
            recorded(0, by_attempts(true)),
            PayoutTold::Kept(other)
        )),
        (
            Finding::PayoutDiffers,
            "merchant 8, owed 9700, offset 0, sent 9700, fee 300".to_owned(),
            "KEPT, merchant 8, owed 9701, offset 0, sent 9701, fee 299".to_owned()
        )
    );
}

#[test]
fn a_fee_that_only_one_side_keeps_is_not_compared_and_changes_nothing_that_is_judged_or_shown() {
    let cases = [
        (Paid, recorded(0, by_attempts(false)), kept(0)),
        (Paid, recorded(0, by_attempts(false)), confirmed(0)),
        (Paid, recorded(0, by_attempts(true)), kept(0)),
        (Settled, recorded(0, by_attempts(true)), kept(0)),
        (Settled, recorded(0, by_attempts(true)), confirmed(0)),
        (Settled, recorded(700, by_attempts(true)), confirmed(0)),
        (Settled, recorded(0, moved()), kept(0)),
        (Settled, recorded(0, moved()), confirmed(0)),
        (Settled, recorded(0, given_back()), returned()),
        (Settled, recorded(OWED, by_attempts(false)), confirmed(OWED)),
    ];
    for (status, payout, told) in cases {
        let with_both = judged(status, payout, PayoutTold::Kept(told.clone()));
        for (ours, theirs) in [
            (None, Some(FEE - 1)),
            (Some(FEE), None),
            (None, None),
            (None, Some(FEE)),
        ] {
            assert_eq!(
                judged(
                    status,
                    with_the_fee(ours, payout),
                    told_the_fee(theirs, told.clone())
                ),
                with_both,
                "{status:?} {payout:?} {told:?} {ours:?} {theirs:?}"
            );
        }
    }
}

#[test]
fn what_is_shown_of_a_payout_that_differs_does_not_change_while_the_payout_goes_on() {
    let other = PayoutKept {
        amount: OWED + 1,
        ..kept(0)
    };
    let shown: Vec<PayoutVerdict> = [
        (Paid, by_attempts(false), other.clone()),
        (Paid, by_attempts(true), other.clone()),
        (
            Settled,
            by_attempts(true),
            PayoutKept {
                confirmed: true,
                paid_again: 1,
                ..other
            },
        ),
    ]
    .into_iter()
    .map(|(status, transfer, told)| judged(status, recorded(0, transfer), PayoutTold::Kept(told)))
    .collect();

    assert!(matches!(shown[0], PayoutVerdict::Differs(_)));
    assert_eq!(shown[0], shown[1]);
    assert_eq!(shown[0], shown[2]);
}

#[test]
fn entries_of_a_payout_that_do_not_hold_together_are_found_whatever_the_service_keeps() {
    let broken = || {
        PayoutTold::Disagrees(Evidence {
            reason: "NO_CONFIRMATION".to_owned(),
            shown: "entry returned:payout:71".to_owned(),
        })
    };
    for (status, payout, payment_service) in [
        (Paid, NOT_STARTED, "no payout"),
        (Paid, QUOTED, "no payout"),
        (
            Settled,
            recorded(0, by_attempts(true)),
            "merchant 8, owed 9700, offset 0, sent 9700",
        ),
        (Failed, NOT_STARTED, "no payout"),
    ] {
        assert_eq!(
            found(judged(status, payout, broken())),
            (
                Finding::PayoutDiffers,
                payment_service.to_owned(),
                "DISAGREES, NO_CONFIRMATION, entry returned:payout:71".to_owned()
            )
        );
    }
    assert_eq!(
        found(judge(None, &broken(), ReturnEntry::CanStillBeRead, None)).1,
        "no payment".to_owned()
    );
}

#[test]
fn what_the_ledger_shows_of_a_payout_is_cut_like_the_rest_of_its_evidence() {
    let long = PayoutTold::Disagrees(Evidence {
        reason: "ENTRY_OF_OTHER_LINES".to_owned(),
        shown: "x".repeat(2 * crate::domain::ledger_check::LONGEST_LEDGER_EVIDENCE),
    });
    let (_, _, ledger) = found(judge(None, &long, ReturnEntry::CanStillBeRead, None));
    assert_eq!(
        ledger.chars().count(),
        crate::domain::ledger_check::LONGEST_LEDGER_EVIDENCE
    );
}

fn sent_again(transfer: Transfer, came_back_before: usize) -> PayoutRecords {
    PayoutRecords {
        came_back_before,
        ..recorded(0, transfer)
    }
}

fn told_after(sent_before: usize, kept: PayoutKept) -> PayoutTold {
    PayoutTold::Kept(PayoutKept {
        sent_before,
        ..kept
    })
}

#[test]
fn a_payout_sent_again_is_judged_like_the_first_one_when_both_count_the_same_returns() {
    let waiting = in_an_open_batch();
    for (transfer, told, verdict) in [
        (waiting, kept(0), InProgress),
        (waiting, confirmed(0), InProgress),
        (moved(), confirmed(0), Agrees),
        (given_back(), returned(), Agrees),
    ] {
        assert_eq!(
            judged(Settled, sent_again(transfer, 1), told_after(1, told)),
            verdict,
            "{transfer:?}"
        );
    }
    assert_eq!(
        finding(judged(
            Settled,
            sent_again(moved(), 1),
            told_after(1, kept(0))
        )),
        Finding::PayoutWithoutAnEntry
    );
    assert_eq!(
        finding(judged(
            Settled,
            sent_again(given_back(), 1),
            told_after(1, confirmed(0))
        )),
        Finding::PayoutWithoutAnEntry
    );
}

#[test]
fn a_ledger_and_a_service_that_count_other_returns_of_a_payout_are_between_two_steps() {
    for (transfer, ours, told, theirs) in [
        (given_back(), 0, kept(0), 1),
        (given_back(), 0, confirmed(0), 1),
        (in_an_open_batch(), 1, returned(), 0),
        (moved(), 2, confirmed(0), 1),
    ] {
        assert_eq!(
            judged(
                Settled,
                sent_again(transfer, ours),
                told_after(theirs, told)
            ),
            InProgress,
            "{transfer:?}"
        );
    }
    assert_eq!(
        finding(judged(
            Settled,
            sent_again(by_attempts(true), 0),
            told_after(1, kept(0))
        )),
        Finding::PayoutWithoutAnEntry
    );
}

#[test]
fn a_batch_that_takes_a_payment_and_is_moved_by_the_bank_between_the_two_reads_is_judged_as_before()
{
    let in_a_batch = |batch: LatestBatch| Transfer {
        batch: Some(batch),
        ..waiting()
    };
    let steps = [
        recorded(0, waiting()),
        recorded(0, in_an_open_batch()),
        recorded(0, in_a_batch(LatestBatch::Moved)),
    ]
    .map(|payout| payment(Paid, payout));
    for before in &steps {
        for after in &steps {
            assert_eq!(
                judge(
                    Some(before),
                    &PayoutTold::Kept(confirmed(0)),
                    ReturnEntry::CanStillBeRead,
                    Some(after)
                ),
                InProgress,
                "{before:?} {after:?}"
            );
        }
    }
    let settled = payment(Settled, recorded(0, moved()));
    assert_eq!(
        judge(
            Some(&steps[2]),
            &PayoutTold::Kept(confirmed(0)),
            ReturnEntry::CanStillBeRead,
            Some(&settled)
        ),
        NotJudged
    );
}
