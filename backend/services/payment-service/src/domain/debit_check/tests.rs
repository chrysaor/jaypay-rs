use super::*;
use crate::domain::{
    FeeRate, MembershipId, NewPayment, Payment, PaymentStatus, Price, Refunded, RequestId,
};
use time::OffsetDateTime;

fn boundary(generation: u64) -> Boundary {
    Boundary {
        cutoff: OffsetDateTime::UNIX_EPOCH,
        generation,
        watermark: generation + 5,
    }
}

fn check(payments: &[Payment], ledger: &[Entry]) -> Result<Report, Incomplete> {
    compare(
        Manifest {
            boundary: boundary(1),
            page_count: 1,
            item_count: payments.len(),
            pages: &[Page {
                boundary: boundary(1),
                number: 1,
                items: payments,
            }],
        },
        Manifest {
            boundary: boundary(2),
            page_count: 1,
            item_count: ledger.len(),
            pages: &[Page {
                boundary: boundary(2),
                number: 1,
                items: ledger,
            }],
        },
    )
}

#[test]
fn absence_is_proved_by_an_empty_page_from_each_side() {
    let report = check(&[], &[]).unwrap();
    assert_eq!(report.matched, 0);
    assert!(report.pending.is_empty() && report.findings.is_empty());
}

fn paid(id: i64, amount: i64) -> Payment {
    let price = Price::new(amount).unwrap();
    let fee_rate = FeeRate::new(300).unwrap();
    Payment {
        id,
        public_id: None,
        request: NewPayment {
            request_id: RequestId::parse(&format!("order-{id}")).unwrap(),
            payer: MembershipId::parse("7").unwrap(),
            merchant: MembershipId::parse("8").unwrap(),
            price,
        },
        fee_rate,
        charge: fee_rate.charge(price),
        status: PaymentStatus::Paid,
        requested_at: OffsetDateTime::UNIX_EPOCH - time::Duration::SECOND,
        approved_at: Some(OffsetDateTime::UNIX_EPOCH - time::Duration::SECOND),
        refunded: Refunded::default(),
        payout: None,
        order_id: None,
        sweep_attempts: 0,
    }
}

fn entry(id: i64, amount: i64, fee: i64) -> Entry {
    let lines = [
        ("WALLET", "7", amount),
        ("MERCHANT_PAYABLES", "8", fee - amount),
        ("FEE_REVENUE", "", -fee),
    ]
    .into_iter()
    .filter(|(_, _, value)| *value != 0)
    .map(|(account, owner, amount)| Line {
        account: account.into(),
        owner: owner.into(),
        currency: "KRW".into(),
        amount,
    })
    .collect();
    Entry {
        key: format!("payment-{id}-decrease"),
        merchant: "8".into(),
        lines,
    }
}

#[test]
fn equal_counts_and_totals_cannot_hide_a_missing_and_an_unexpected_debit() {
    let report = check(
        &[paid(1, 100), paid(2, 200)],
        &[entry(2, 200, 6), entry(3, 100, 3)],
    )
    .unwrap();
    assert_eq!(report.matched, 1);
    assert_eq!(
        report.findings,
        [
            ("payment-1-decrease".to_owned(), Finding::Missing),
            ("payment-3-decrease".to_owned(), Finding::Unexpected)
        ]
        .into()
    );
}

#[test]
fn the_original_lines_must_agree_even_after_refund_and_settlement() {
    let mut payment = paid(1, 100);
    payment.status = PaymentStatus::Settled;
    payment.refunded = Refunded {
        amount: 40,
        fee: 1,
        count: 1,
    };
    let payments = [payment];
    let mut good = entry(1, 100, 3);
    good.lines.reverse();
    assert_eq!(check(&payments, &[good]).unwrap().matched, 1);
    for change in [
        |e: &mut Entry| e.lines[0].owner = "9".into(),
        |e: &mut Entry| e.lines[1].owner = "9".into(),
        |e: &mut Entry| e.lines[2].currency = "USD".into(),
        |e: &mut Entry| e.lines[2].account = "WALLET".into(),
        |e: &mut Entry| {
            e.lines.pop();
        },
        |e: &mut Entry| {
            e.lines[1].amount += 1;
            e.lines[2].amount -= 1;
        },
        |e: &mut Entry| {
            e.lines[1].amount = -96;
            e.lines.push(Line {
                account: "MERCHANT_PAYABLES".into(),
                owner: "8".into(),
                currency: "KRW".into(),
                amount: -1,
            });
        },
    ] {
        let mut bad = entry(1, 100, 3);
        change(&mut bad);
        let report = check(&payments, &[bad]).unwrap();
        assert_eq!(report.findings["payment-1-decrease"], Finding::Mismatch);
        assert_eq!(report.matched, 0);
    }
}

#[test]
fn a_zero_payable_does_not_remove_the_need_for_the_merchant() {
    let mut full = paid(1, 100);
    full.fee_rate = FeeRate::new(10000).unwrap();
    full.charge = full.fee_rate.charge(full.request.price);
    let payments = [full, paid(2, 1)];
    assert_eq!(
        check(&payments, &[entry(1, 100, 100), entry(2, 1, 0)])
            .unwrap()
            .matched,
        2
    );
    let mut missing = entry(1, 100, 100);
    missing.merchant.clear();
    assert_eq!(
        check(&payments, &[missing]).unwrap().findings["payment-1-decrease"],
        Finding::Mismatch
    );
}

#[test]
fn failed_or_voided_payments_require_absence_and_pending_ones_are_never_confirmed() {
    let mut payments = [paid(1, 100), paid(2, 100), paid(3, 100)];
    for payment in &mut payments {
        payment.status = PaymentStatus::Requested;
        payment.approved_at = None;
    }
    payments[0].status = PaymentStatus::Failed;
    let before = check(&payments, &[]).unwrap();
    assert!(before.findings.is_empty());
    assert_eq!(
        before.pending,
        [
            "payment-2-decrease".to_owned(),
            "payment-3-decrease".to_owned()
        ]
        .into()
    );
    let after = check(
        &payments,
        &[entry(1, 100, 3), entry(2, 100, 3), entry(3, 101, 3)],
    )
    .unwrap();
    assert_eq!(after.matched, 0);
    assert!(after.pending.contains("payment-2-decrease"));
    assert_eq!(after.findings["payment-1-decrease"], Finding::Unexpected);
    assert_eq!(after.findings["payment-3-decrease"], Finding::Mismatch);
}

#[test]
fn duplicate_identities_on_either_side_leave_the_comparison_incomplete() {
    assert!(check(&[paid(1, 100), paid(1, 100)], &[entry(1, 100, 3)]).is_err());
    assert!(check(&[paid(1, 100)], &[entry(1, 100, 3), entry(1, 100, 3)]).is_err());
}

#[test]
fn both_sides_need_all_pages_of_their_own_generation_at_one_cutoff() {
    let payments = [paid(1, 100), paid(2, 200)];
    let entries = [entry(1, 100, 3), entry(2, 200, 6)];
    let first = || Page {
        number: 1,
        boundary: boundary(1),
        items: &payments[..1],
    };
    let second = || Page {
        number: 2,
        boundary: boundary(1),
        items: &payments[1..],
    };
    let run = |pages: &[Page<'_, Payment>], ledger_boundary: Boundary| {
        compare(
            Manifest {
                boundary: boundary(1),
                page_count: 2,
                item_count: 2,
                pages,
            },
            Manifest {
                boundary: ledger_boundary,
                page_count: 1,
                item_count: 2,
                pages: &[Page {
                    number: 1,
                    boundary: ledger_boundary,
                    items: &entries,
                }],
            },
        )
    };
    let report = run(&[second(), first()], boundary(2)).unwrap();
    assert_eq!(report.matched, 2);
    assert_eq!(run(&[first(), second()], boundary(2)).unwrap(), report);
    assert!(run(&[first()], boundary(2)).is_err());
    assert!(run(&[first(), first()], boundary(2)).is_err());
    let mut repeated = second();
    repeated.number = 1;
    assert!(run(&[first(), repeated], boundary(2)).is_err());
    let mut stale = second();
    stale.boundary.generation += 1;
    assert!(run(&[first(), stale], boundary(2)).is_err());
    let mut stale = second();
    stale.boundary.watermark += 1;
    assert!(run(&[first(), stale], boundary(2)).is_err());
    assert!(run(&[first(), second()], boundary(0)).is_err());
    assert!(
        run(
            &[first(), second()],
            Boundary {
                watermark: 0,
                ..boundary(2)
            }
        )
        .is_err()
    );
    let mut other = boundary(2);
    other.cutoff += time::Duration::SECOND;
    assert!(run(&[first(), second()], other).is_err());
}

#[test]
fn the_cutoff_is_exclusive_and_the_charge_must_agree_with_the_price_and_rate() {
    for change in [
        |p: &mut Payment| {
            p.requested_at = OffsetDateTime::UNIX_EPOCH;
            p.approved_at = None;
            p.status = PaymentStatus::Requested;
        },
        |p: &mut Payment| p.approved_at = Some(OffsetDateTime::UNIX_EPOCH),
        |p: &mut Payment| p.charge.fee = i64::MIN,
        |p: &mut Payment| p.charge.payout += 1,
        |p: &mut Payment| {
            p.charge.payout += 1;
            p.charge.fee -= 1;
        },
    ] {
        let mut invalid = paid(1, 100);
        change(&mut invalid);
        assert_eq!(check(&[invalid], &[entry(1, 100, 3)]), Err(Incomplete));
    }
}

#[test]
fn two_debits_cannot_prove_two_payments_with_the_same_request() {
    let mut payments = [paid(1, 100), paid(2, 100)];
    payments[1].request.request_id = payments[0].request.request_id.clone();
    assert_eq!(
        check(&payments, &[entry(1, 100, 3), entry(2, 100, 3)]),
        Err(Incomplete)
    );
}

#[test]
fn an_order_is_unique_within_the_merchant() {
    let mut payments = [paid(1, 100), paid(2, 100)];
    for p in &mut payments {
        p.order_id = crate::domain::OrderId::parse("order");
    }
    assert_eq!(check(&payments, &[]), Err(Incomplete));
    payments[1].request.merchant = MembershipId::parse("9").unwrap();
    assert_eq!(check(&payments, &[]).unwrap().findings.len(), 2);
}

#[test]
fn an_approval_timestamp_is_not_a_failed_or_pending_payment() {
    for state in [PaymentStatus::Failed, PaymentStatus::Requested] {
        let mut payment = paid(1, 100);
        payment.status = state;
        assert_eq!(check(&[payment], &[]), Err(Incomplete));
    }
    let mut legacy = paid(1, 100);
    legacy.approved_at = None;
    assert_eq!(check(&[legacy], &[entry(1, 100, 3)]).unwrap().matched, 1);
}

proptest::proptest! {
    #[test]
    fn every_prefix_balances_and_a_replaced_key_always_leaves_two_findings(
        amounts in proptest::collection::vec((1_i64..=i64::MAX, 0_i64..=10_000), 1..=16)
    ) {
        let mut payments = Vec::new();
        let mut entries = Vec::new();
        for (amount, rate) in amounts {
            let id = i64::try_from(payments.len()).unwrap() + 1;
            let mut payment = paid(id, amount);
            payment.fee_rate = FeeRate::new(rate).unwrap();
            payment.charge = payment.fee_rate.charge(payment.request.price);
            payments.push(payment);
            let fee = i64::try_from(i128::from(amount) * i128::from(rate) / 10_000).unwrap();
            entries.insert(0, entry(id, amount, fee));
            let report = check(&payments, &entries).unwrap();
            proptest::prop_assert_eq!(report.matched, payments.len());
            proptest::prop_assert!(report.pending.is_empty() && report.findings.is_empty());

            let extra = "payment-99-decrease".to_owned();
            let original = std::mem::replace(&mut entries[0].key, extra.clone());
            let report = check(&payments, &entries).unwrap();
            proptest::prop_assert_eq!(report.matched, payments.len() - 1);
            let expected = [(original.clone(), Finding::Missing), (extra, Finding::Unexpected)];
            proptest::prop_assert_eq!(report.findings, expected.into());
            entries[0].key = original;
        }
    }
}
