use super::{
    BatchStanding, BatchVerdict,
    BatchVerdict::{NothingToSend, Ready},
    BatchWaits::{
        self, HeldByEvidence, LastBatchUnfinished, LimitNotApproved, NewAccountNeeded,
        OfAnotherIncarnation, OverTheMaximum, OwesMore, ReturnNotOnTheStatement, TooManyPayments,
    },
    Exposure, MOST_PAYMENTS_OF_A_BATCH, ReturnWaits,
};

fn waits(reason: BatchWaits, amount: i64) -> BatchVerdict {
    BatchVerdict::Waits { reason, amount }
}

const OPEN: BatchStanding = BatchStanding {
    payments: 1,
    recorded: 100,
    coming: 0,
    receivable: 0,
    maximum: 100,
    refused_for_this_account: false,
    returned: None,
    of_another_incarnation: false,
    held: false,
    last_unfinished: false,
};

#[test]
fn a_batch_is_made_up_to_the_maximum_and_waits_above_it_or_without_one() {
    assert_eq!(OPEN.verdict(), Ready { amount: 100 });
    let over = BatchStanding {
        recorded: 101,
        ..OPEN
    };
    assert_eq!(over.verdict(), waits(OverTheMaximum, 101));
    let unapproved = BatchStanding { maximum: 0, ..OPEN };
    assert_eq!(unapproved.verdict(), waits(LimitNotApproved, 100));
}

#[test]
fn a_batch_above_the_most_payments_waits_whatever_its_amount_and_its_limits() {
    let most = BatchStanding {
        payments: MOST_PAYMENTS_OF_A_BATCH,
        ..OPEN
    };
    assert_eq!(most.verdict(), Ready { amount: 100 });
    let over = BatchStanding {
        payments: MOST_PAYMENTS_OF_A_BATCH + 1,
        maximum: 0,
        refused_for_this_account: true,
        ..OPEN
    };
    assert_eq!(over.verdict(), waits(TooManyPayments, 100));
}

#[test]
fn what_is_still_to_be_recorded_counts_after_its_offset() {
    let coming = BatchStanding {
        recorded: 60,
        coming: 50,
        receivable: 10,
        ..OPEN
    };
    assert_eq!(coming.verdict(), Ready { amount: 100 });
    assert_eq!(
        BatchStanding {
            coming: 51,
            ..coming
        }
        .verdict(),
        waits(OverTheMaximum, 101)
    );
}

#[test]
fn a_merchant_that_owes_more_than_it_is_sent_waits_and_an_equal_debt_does_not() {
    let owing = BatchStanding {
        receivable: 101,
        ..OPEN
    };
    assert_eq!(owing.verdict(), waits(OwesMore, 100));
    let even = BatchStanding {
        receivable: 100,
        ..OPEN
    };
    assert_eq!(even.verdict(), Ready { amount: 100 });
    let not_covered = BatchStanding {
        recorded: 0,
        coming: 30,
        receivable: 31,
        ..OPEN
    };
    assert_eq!(not_covered.verdict(), waits(OwesMore, 0));
}

#[test]
fn a_day_offset_in_full_needs_no_limit_and_no_account_and_an_empty_day_sends_nothing() {
    let offset = BatchStanding {
        recorded: 0,
        coming: 30,
        receivable: 30,
        maximum: 0,
        refused_for_this_account: true,
        ..OPEN
    };
    assert_eq!(offset.verdict(), Ready { amount: 0 });
    let empty = BatchStanding {
        recorded: 0,
        receivable: 5,
        ..OPEN
    };
    assert_eq!(empty.verdict(), NothingToSend);
}

#[test]
fn a_refused_account_a_restored_ledger_and_held_evidence_keep_the_batch_waiting() {
    let refused = BatchStanding {
        refused_for_this_account: true,
        ..OPEN
    };
    assert_eq!(refused.verdict(), waits(NewAccountNeeded, 100));
    let restored = BatchStanding {
        of_another_incarnation: true,
        ..refused
    };
    assert_eq!(restored.verdict(), waits(OfAnotherIncarnation, 100));
    let held = BatchStanding {
        held: true,
        ..restored
    };
    assert_eq!(held.verdict(), waits(HeldByEvidence, 100));
}

#[test]
fn returned_money_keeps_the_batch_waiting_for_its_statement_and_then_for_a_new_account() {
    let unproven = BatchStanding {
        returned: Some(ReturnWaits::ForTheStatement),
        refused_for_this_account: true,
        maximum: 0,
        ..OPEN
    };
    assert_eq!(unproven.verdict(), waits(ReturnNotOnTheStatement, 100));
    let proven = BatchStanding {
        returned: Some(ReturnWaits::ForANewAccount),
        maximum: 0,
        ..OPEN
    };
    assert_eq!(proven.verdict(), waits(NewAccountNeeded, 100));
    let owing = BatchStanding {
        receivable: 101,
        ..unproven
    };
    assert_eq!(owing.verdict(), waits(OwesMore, 100));
    let held = BatchStanding {
        held: true,
        ..unproven
    };
    assert_eq!(held.verdict(), waits(HeldByEvidence, 100));
    let answered = BatchStanding {
        returned: None,
        ..proven
    };
    assert_eq!(answered.verdict(), waits(LimitNotApproved, 100));
}

#[test]
fn an_unfinished_last_batch_keeps_even_an_empty_one_waiting_and_a_hold_goes_before_it() {
    let unfinished = BatchStanding {
        last_unfinished: true,
        of_another_incarnation: true,
        ..OPEN
    };
    assert_eq!(unfinished.verdict(), waits(LastBatchUnfinished, 100));
    let nothing_seen_yet = BatchStanding {
        recorded: 0,
        ..unfinished
    };
    assert_eq!(nothing_seen_yet.verdict(), waits(LastBatchUnfinished, 0));
    let held = BatchStanding {
        held: true,
        ..unfinished
    };
    assert_eq!(held.verdict(), waits(HeldByEvidence, 100));
}

#[test]
fn a_sum_that_does_not_fit_is_over_every_maximum() {
    let whole = BatchStanding {
        recorded: i64::MAX,
        coming: 1,
        maximum: i64::MAX - 1,
        ..OPEN
    };
    assert_eq!(whole.verdict(), waits(OverTheMaximum, i64::MAX));
}

#[test]
fn a_grant_takes_the_last_won_of_both_limits_and_nothing_more() {
    let used = Exposure {
        round: 70,
        unresolved: 40,
    };
    let limit = Exposure {
        round: 100,
        unresolved: 70,
    };
    assert_eq!(
        used.charged(30, limit),
        Some(Exposure {
            round: 100,
            unresolved: 70
        })
    );
    assert_eq!(used.charged(31, limit), None);
    let round_only = Exposure {
        unresolved: 69,
        ..limit
    };
    assert_eq!(used.charged(30, round_only), None);
    assert_eq!(used.charged(0, limit), None);
    let full = Exposure {
        round: i64::MAX,
        unresolved: 0,
    };
    assert_eq!(
        full.charged(
            1,
            Exposure {
                round: i64::MAX,
                unresolved: i64::MAX
            }
        ),
        None
    );
}
