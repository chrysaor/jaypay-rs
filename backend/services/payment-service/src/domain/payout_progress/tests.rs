use super::{
    super::PaymentStatus::{Failed, Paid, Requested, Settled},
    *,
};

const WHOLE: PayoutAmounts = PayoutAmounts {
    owed: 9_700,
    offset: 0,
    fee: Some(300),
};
const ALL_OFFSET: PayoutAmounts = PayoutAmounts {
    offset: 9_700,
    ..WHOLE
};
const AFTER_A_REFUND: PayoutAmounts = PayoutAmounts {
    owed: 5_820,
    offset: 0,
    fee: Some(180),
};
const NOTHING: PayoutAmounts = PayoutAmounts {
    owed: 0,
    offset: 0,
    fee: None,
};
const WITHOUT_AMOUNTS: PayoutRecords = PayoutRecords {
    started: false,
    in_the_ledger: false,
    amounts: WHOLE,
    prepared: false,
    old_payout_paid: false,
    batch: None,
    came_back_before: 0,
};
const QUOTED: PayoutRecords = PayoutRecords {
    started: true,
    prepared: true,
    ..WITHOUT_AMOUNTS
};
const RECORDED: PayoutRecords = PayoutRecords {
    in_the_ledger: true,
    ..QUOTED
};
const OLD: PayoutRecords = PayoutRecords {
    prepared: false,
    old_payout_paid: true,
    ..RECORDED
};
const SETTLED_BY_IT: LatestBatch = LatestBatch::SettledThePayment {
    transaction_number: 41,
};
const RETURNED: LatestBatch = LatestBatch::Returned {
    transaction_number: 41,
    return_number: 42,
};

const fn in_a_batch(batch: LatestBatch, came_back_before: usize) -> PayoutRecords {
    PayoutRecords {
        batch: Some(batch),
        came_back_before,
        ..RECORDED
    }
}

const fn of(amounts: PayoutAmounts, records: PayoutRecords) -> PayoutRecords {
    PayoutRecords { amounts, ..records }
}

const fn leaving(moved_by_the_bank: bool, came_back_before: usize) -> PayoutProgress {
    PayoutProgress::InABatch {
        amounts: WHOLE,
        moved_by_the_bank,
        came_back_before,
    }
}

const fn returned(came_back_before: usize) -> PayoutProgress {
    PayoutProgress::Returned {
        amounts: WHOLE,
        transaction_number: 41,
        return_number: 42,
        came_back_before,
    }
}

const fn unproven(amounts: PayoutAmounts, missing: MissingProof) -> PayoutProgress {
    PayoutProgress::Unproven { amounts, missing }
}

fn table() -> Vec<(&'static str, PaymentStatus, PayoutRecords, PayoutProgress)> {
    use PayoutProgress::{
        AllOffset, NotStarted, NothingToPay as Nothing, PaidAgain, PaidByAnOldPayout, PaidOut,
        Quoted, Recorded,
    };
    let without = |records: PayoutRecords| PayoutRecords {
        batch: None,
        ..records
    };
    vec![
        (
            "asked for",
            Requested,
            WITHOUT_AMOUNTS,
            Nothing(NothingToPay::NotReceived),
        ),
        (
            "refused",
            Failed,
            WITHOUT_AMOUNTS,
            Nothing(NothingToPay::NotReceived),
        ),
        ("received", Paid, WITHOUT_AMOUNTS, NotStarted),
        (
            "refunded in part",
            Paid,
            of(AFTER_A_REFUND, WITHOUT_AMOUNTS),
            NotStarted,
        ),
        (
            "refunded whole",
            Paid,
            of(NOTHING, WITHOUT_AMOUNTS),
            Nothing(NothingToPay::NothingLeft),
        ),
        ("quoted", Paid, QUOTED, Quoted),
        (
            "in the ledger",
            Paid,
            RECORDED,
            Recorded {
                amounts: WHOLE,
                prepared: true,
            },
        ),
        (
            "in the ledger and in no work of the batches",
            Paid,
            PayoutRecords {
                prepared: false,
                ..RECORDED
            },
            Recorded {
                amounts: WHOLE,
                prepared: false,
            },
        ),
        (
            "offset whole and not settled yet",
            Paid,
            of(ALL_OFFSET, RECORDED),
            Recorded {
                amounts: ALL_OFFSET,
                prepared: true,
            },
        ),
        (
            "offset whole",
            Settled,
            of(ALL_OFFSET, RECORDED),
            AllOffset {
                owed: 9_700,
                fee: Some(300),
                prepared: true,
            },
        ),
        (
            "in an open batch",
            Paid,
            in_a_batch(LatestBatch::Open, 0),
            leaving(false, 0),
        ),
        (
            "moved by the bank",
            Paid,
            in_a_batch(LatestBatch::Moved, 0),
            leaving(true, 0),
        ),
        (
            "paid out",
            Settled,
            in_a_batch(SETTLED_BY_IT, 0),
            PaidOut {
                amounts: WHOLE,
                transaction_number: 41,
            },
        ),
        (
            "paid out after a refund",
            Settled,
            of(AFTER_A_REFUND, in_a_batch(SETTLED_BY_IT, 0)),
            PaidOut {
                amounts: AFTER_A_REFUND,
                transaction_number: 41,
            },
        ),
        ("returned", Settled, in_a_batch(RETURNED, 0), returned(0)),
        (
            "returned before it settled",
            Paid,
            in_a_batch(RETURNED, 0),
            returned(0),
        ),
        (
            "returned twice",
            Settled,
            in_a_batch(RETURNED, 1),
            returned(1),
        ),
        (
            "leaving again",
            Settled,
            in_a_batch(LatestBatch::Open, 1),
            leaving(false, 1),
        ),
        (
            "moved again",
            Settled,
            in_a_batch(LatestBatch::Moved, 1),
            leaving(true, 1),
        ),
        (
            "paid again",
            Settled,
            in_a_batch(SETTLED_BY_IT, 1),
            PaidAgain {
                amounts: WHOLE,
                transaction_number: 41,
                came_back_before: NonZeroUsize::MIN,
            },
        ),
        (
            "paid by an old payout",
            Settled,
            OLD,
            PaidByAnOldPayout(WHOLE),
        ),
        (
            "paid by an old payout and not settled",
            Paid,
            OLD,
            PaidByAnOldPayout(WHOLE),
        ),
        (
            "paid by an old payout of before the amounts were kept",
            Settled,
            PayoutRecords {
                started: false,
                in_the_ledger: false,
                ..OLD
            },
            PaidByAnOldPayout(WHOLE),
        ),
        (
            "an old payout the ledger does not have",
            Paid,
            PayoutRecords {
                in_the_ledger: false,
                ..OLD
            },
            unproven(WHOLE, MissingProof::OldPayoutNotInTheLedger),
        ),
        (
            "settled and nothing else",
            Settled,
            WITHOUT_AMOUNTS,
            unproven(
                WHOLE,
                MissingProof::SettledWithoutAMovement { prepared: false },
            ),
        ),
        (
            "settled and in no batch",
            Settled,
            without(RECORDED),
            unproven(
                WHOLE,
                MissingProof::SettledWithoutAMovement { prepared: true },
            ),
        ),
        (
            "settled while its batch is open",
            Settled,
            in_a_batch(LatestBatch::Open, 0),
            unproven(WHOLE, MissingProof::SettledBeforeItsBatch),
        ),
        (
            "settled while its batch moved and did not come to it",
            Settled,
            in_a_batch(LatestBatch::Moved, 0),
            unproven(WHOLE, MissingProof::SettledBeforeItsBatch),
        ),
        (
            "offset whole without the entry",
            Settled,
            PayoutRecords {
                in_the_ledger: false,
                ..of(ALL_OFFSET, RECORDED)
            },
            unproven(
                ALL_OFFSET,
                MissingProof::OffsetNotInTheLedger { prepared: true },
            ),
        ),
        (
            "settled with nothing owed",
            Settled,
            of(NOTHING, WITHOUT_AMOUNTS),
            unproven(
                NOTHING,
                MissingProof::OffsetNotInTheLedger { prepared: false },
            ),
        ),
        (
            "in a batch beside an old payout",
            Settled,
            PayoutRecords {
                prepared: false,
                ..in_a_batch(RETURNED, 0)
            },
            unproven(
                WHOLE,
                MissingProof::BatchWithoutAPreparation {
                    old_payout_paid: false,
                },
            ),
        ),
    ]
}

#[test]
fn every_kind_of_payment_is_read_as_what_its_records_prove_of_its_payout() {
    for (name, status, records, progress) in table() {
        assert_eq!(PayoutProgress::read(status, &records), progress, "{name}");
    }
}

#[test]
fn a_return_changes_the_payout_and_leaves_what_the_customer_paid() {
    for status in [Paid, Settled] {
        assert_eq!(status.customer_payment(), CustomerPayment::Received);
        assert_eq!(
            PayoutProgress::read(status, &in_a_batch(RETURNED, 0)),
            returned(0)
        );
    }
    assert_eq!(Requested.customer_payment(), CustomerPayment::Requested);
    assert_eq!(Failed.customer_payment(), CustomerPayment::Failed);
}

#[test]
fn a_settled_payment_names_a_movement_of_the_bank_only_where_a_batch_or_an_old_payout_holds_one() {
    let bools = [false, true];
    for (started, in_the_ledger) in bools.into_iter().flat_map(|a| bools.map(|b| (a, b))) {
        for (prepared, amounts) in bools
            .into_iter()
            .flat_map(|prepared| [WHOLE, ALL_OFFSET, NOTHING].map(|amounts| (prepared, amounts)))
        {
            let records = PayoutRecords {
                started,
                in_the_ledger,
                amounts,
                prepared,
                ..WITHOUT_AMOUNTS
            };
            let read = PayoutProgress::read(Settled, &records);
            assert!(
                matches!(
                    read,
                    PayoutProgress::Unproven { .. } | PayoutProgress::AllOffset { .. }
                ),
                "{records:?} {read:?}"
            );
            assert_eq!(
                matches!(read, PayoutProgress::AllOffset { .. }),
                in_the_ledger && amounts == ALL_OFFSET,
                "{records:?} {read:?}"
            );
        }
    }
}

#[test]
fn what_the_ledger_cannot_tell_apart_is_told_to_it_as_one() {
    for (step, told) in [
        (
            PayoutProgress::NothingToPay(NothingToPay::NothingLeft),
            PayoutProgress::NotStarted,
        ),
        (
            leaving(false, 0),
            PayoutProgress::Recorded {
                amounts: WHOLE,
                prepared: true,
            },
        ),
        (
            leaving(true, 0),
            PayoutProgress::Recorded {
                amounts: WHOLE,
                prepared: true,
            },
        ),
        (leaving(true, 1), leaving(false, 1)),
        (returned(0), returned(0)),
    ] {
        assert_eq!(step.as_the_ledger_can_tell(), told);
    }
}
