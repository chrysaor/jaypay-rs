use super::*;

const NAMED: RefundNamed = RefundNamed {
    payment_id: 7,
    refund_id: 3,
};

fn terms_of(payer: &str, merchant: &str, amount: i64, fee: i64, currency: &str) -> RefundTerms {
    RefundTerms::new(
        payer.to_owned(),
        merchant.to_owned(),
        amount,
        fee,
        currency.to_owned(),
    )
    .unwrap()
}

fn terms() -> RefundTerms {
    terms_of("1", "2", 100, 3, "KRW")
}

fn payment() -> PaymentTerms {
    PaymentTerms {
        price: Price::new(1_000).unwrap(),
        fee: 30,
    }
}

fn posted() -> RefundPosted {
    RefundPosted {
        debit: "payment-7-decrease".to_owned(),
        terms: terms(),
        after_payout: false,
        asked_after_payout: Some(false),
    }
}

fn seen(status: RefundStatus) -> RefundSeen {
    RefundSeen {
        named: NAMED,
        status,
        terms: terms(),
        entry_key: (status == RefundStatus::Succeeded).then(|| "refund:7:3".to_owned()),
        after_payout: false,
        asked_after_payout: Some(false),
        ledger_attempts: 1,
        payment: payment(),
    }
}

fn broken() -> RefundKept {
    RefundKept::Disagrees(Evidence {
        reason: "NO_COMMAND".to_owned(),
        shown: "{}".to_owned(),
    })
}

fn total(amount: i64, fee: i64, reversed_whole: bool) -> RefundTotal {
    RefundTotal {
        refunds: 2,
        amount,
        fee,
        reversed_whole,
    }
}

#[derive(Debug, PartialEq)]
enum Cell {
    Open,
    Agrees,
    Found(Vec<Finding>),
}

fn cell(refund: Option<&RefundSeen>, kept: &RefundKept) -> Cell {
    match judge_refund(refund, kept, refund) {
        RefundVerdict::Deferred => panic!("{refund:?} did not move"),
        RefundVerdict::Open => Cell::Open,
        RefundVerdict::Agrees => Cell::Agrees,
        RefundVerdict::Differs(found) => {
            Cell::Found(found.into_iter().map(|found| found.finding).collect())
        }
    }
}

#[test]
fn every_status_of_a_refund_is_judged_against_every_answer_of_the_ledger() {
    use Cell::{Agrees, Found, Open};
    use Finding::{
        EntryOfARefundNotMade, RefundDiffers, RefundEntryWithoutARefund, RefundEvidenceBroken,
        RefundWithoutAnEntry,
    };
    let other = RefundKept::Refunded(RefundPosted {
        terms: terms_of("9", "2", 100, 3, "KRW"),
        ..posted()
    });
    let answers = [
        RefundKept::Nothing,
        RefundKept::Refunded(posted()),
        other,
        broken(),
    ];
    let not_made = |of_nothing| {
        [
            of_nothing,
            Found(vec![EntryOfARefundNotMade]),
            Found(vec![EntryOfARefundNotMade, RefundDiffers]),
            Found(vec![RefundEvidenceBroken]),
        ]
    };
    for (status, expected) in [
        (
            Some(RefundStatus::Requested),
            [
                Open,
                Open,
                Found(vec![RefundDiffers]),
                Found(vec![RefundEvidenceBroken]),
            ],
        ),
        (Some(RefundStatus::AwaitingApproval), not_made(Open)),
        (Some(RefundStatus::NoWalletToReceive), not_made(Open)),
        (
            Some(RefundStatus::Succeeded),
            [
                Found(vec![RefundWithoutAnEntry]),
                Agrees,
                Found(vec![RefundDiffers]),
                Found(vec![RefundEvidenceBroken]),
            ],
        ),
        (Some(RefundStatus::Refused), not_made(Agrees)),
        (
            None,
            [
                Agrees,
                Found(vec![RefundEntryWithoutARefund]),
                Found(vec![RefundEntryWithoutARefund]),
                Found(vec![RefundEntryWithoutARefund]),
            ],
        ),
    ] {
        let refund = status.map(seen);
        let judged = answers.each_ref().map(|kept| cell(refund.as_ref(), kept));
        assert_eq!(judged, expected, "{status:?}");
    }
}

#[test]
fn a_refund_that_moved_between_the_two_looks_is_not_judged() {
    let before = seen(RefundStatus::NoWalletToReceive);
    let asked_again = RefundSeen {
        ledger_attempts: 2,
        ..before.clone()
    };
    for kept in [
        RefundKept::Nothing,
        RefundKept::Refunded(posted()),
        broken(),
    ] {
        for after in [
            Some(seen(RefundStatus::Refused)),
            Some(asked_again.clone()),
            None,
        ] {
            assert_eq!(
                judge_refund(Some(&before), &kept, after.as_ref()),
                RefundVerdict::Deferred
            );
        }
        assert_eq!(
            judge_refund(None, &kept, Some(&before)),
            RefundVerdict::Deferred
        );
    }
}

#[test]
fn each_value_that_differs_alone_makes_a_refund_differ() {
    let with = |terms: RefundTerms| RefundPosted { terms, ..posted() };
    let differs = Cell::Found(vec![Finding::RefundDiffers]);
    for (what, kept) in [
        ("payer", with(terms_of("9", "2", 100, 3, "KRW"))),
        ("merchant", with(terms_of("1", "9", 100, 3, "KRW"))),
        ("amount", with(terms_of("1", "2", 101, 3, "KRW"))),
        ("fee", with(terms_of("1", "2", 100, 4, "KRW"))),
        ("currency", with(terms_of("1", "2", 100, 3, "USD"))),
        (
            "debit",
            RefundPosted {
                debit: "payment-8-decrease".to_owned(),
                ..posted()
            },
        ),
        (
            "what was asked",
            RefundPosted {
                asked_after_payout: Some(true),
                ..posted()
            },
        ),
    ] {
        let kept = RefundKept::Refunded(kept);
        for status in [RefundStatus::Succeeded, RefundStatus::Requested] {
            assert_eq!(cell(Some(&seen(status)), &kept), differs, "{what}");
        }
    }
    let kept = RefundKept::Refunded(posted());
    for refund in [
        RefundSeen {
            entry_key: None,
            ..seen(RefundStatus::Succeeded)
        },
        RefundSeen {
            entry_key: Some("refund:7:4".to_owned()),
            ..seen(RefundStatus::Succeeded)
        },
        RefundSeen {
            after_payout: true,
            ..seen(RefundStatus::Succeeded)
        },
        RefundSeen {
            asked_after_payout: None,
            ..seen(RefundStatus::Succeeded)
        },
    ] {
        assert_eq!(cell(Some(&refund), &kept), differs, "{refund:?}");
    }
}

#[test]
fn a_refund_that_has_not_succeeded_does_not_know_the_side_and_one_of_before_the_question_was_not_asked()
 {
    let after = RefundKept::Refunded(RefundPosted {
        after_payout: true,
        ..posted()
    });
    assert_eq!(
        cell(Some(&seen(RefundStatus::Requested)), &after),
        Cell::Open
    );
    assert_eq!(
        cell(Some(&seen(RefundStatus::Refused)), &after),
        Cell::Found(vec![Finding::EntryOfARefundNotMade])
    );
    let not_asked = RefundKept::Refunded(RefundPosted {
        asked_after_payout: None,
        ..posted()
    });
    assert_eq!(
        cell(Some(&seen(RefundStatus::Succeeded)), &not_asked),
        Cell::Agrees
    );
}

#[test]
fn the_refunds_of_a_payment_give_back_no_more_than_its_price_and_its_fee() {
    for within in [
        total(0, 0, false),
        total(1_000, 30, false),
        total(0, 0, true),
    ] {
        assert_eq!(over_the_payment(payment(), within), None, "{within:?}");
    }
    for over in [
        total(1_001, 0, false),
        total(1_000, 31, false),
        total(1, 0, true),
        total(i64::MAX, 0, true),
        total(0, i64::MAX, false),
    ] {
        let found = over_the_payment(payment(), over).unwrap();
        assert_eq!(found.finding, Finding::RefundsOverThePayment, "{over:?}");
        assert_eq!(found.payment_service, "price 1000, fee 30");
        assert!(found.ledger.contains(&over.amount.to_string()), "{found:?}");
    }
}

#[test]
fn a_refund_of_nothing_is_read_and_one_whose_fee_does_not_fit_is_not() {
    let terms = |payer: &str, merchant: &str, amount, fee| {
        RefundTerms::new(
            payer.to_owned(),
            merchant.to_owned(),
            amount,
            fee,
            "KRW".to_owned(),
        )
    };
    assert!(terms("1", "2", 0, 0).is_some());
    for refused in [
        terms("", "2", 1, 0),
        terms("1", "", 1, 0),
        terms("1", "2", 1, 2),
        terms("1", "2", 1, -1),
        terms("1", "2", -1, 0),
    ] {
        assert_eq!(refused, None);
    }
}

#[test]
fn what_the_ledger_shows_of_a_broken_refund_is_cut_at_what_the_table_takes() {
    let kept = RefundKept::Disagrees(Evidence {
        reason: "NO_ENTRY".to_owned(),
        shown: "é".repeat(5_000),
    });
    assert_eq!(kept.evidence().chars().count(), 4_000);
}

#[test]
fn only_the_key_payment_service_gives_a_refund_names_one() {
    assert_eq!(RefundNamed::by("refund:7:3"), Some(NAMED));
    assert_eq!(RefundNamed::by(&NAMED.entry_key()), Some(NAMED));
    let largest = RefundNamed {
        payment_id: LARGEST_NUMBER_OF_A_REFUND,
        refund_id: LARGEST_NUMBER_OF_A_REFUND,
    };
    assert_eq!(RefundNamed::by(&largest.entry_key()), Some(largest));
    for key in [
        "refund:7",
        "refund:7:",
        "refund::3",
        "refund:7:3:1",
        "refund:07:3",
        "refund:7:+3",
        "refund:0:3",
        "refund:7:0",
        "refund:-7:3",
        "refund:7:1000000000000000000",
        "refund:1000000000000000000:3",
        "payment-7-decrease",
        "Refund:7:3",
    ] {
        assert_eq!(RefundNamed::by(key), None, "{key}");
    }
}
