use super::*;
use crate::domain::{Currency, FeeRate, payout_progress::PayoutProgress};

const CURRENCY: &str = Currency::Krw.as_str();

fn price(amount: i64) -> Price {
    Price::new(amount).unwrap()
}

fn debit_of(payer: &str, merchant: &str, amount: i64, fee: i64, currency: &str) -> Debit {
    Debit::new(
        payer.to_owned(),
        merchant.to_owned(),
        price(amount),
        fee,
        currency.to_owned(),
    )
    .unwrap()
}

fn debit(amount: i64, fee: i64) -> Debit {
    debit_of("7", "8", amount, fee, CURRENCY)
}

fn payment(id: i64, status: PaymentStatus, debit: Debit) -> PaymentSeen {
    PaymentSeen {
        id,
        status,
        debit,
        payout: PayoutProgress::NotStarted,
    }
}

fn not_debited() -> NotDebited {
    NotDebited {
        payer: "7".to_owned(),
        price: price(100),
        currency: CURRENCY.to_owned(),
    }
}

fn broken() -> Kept {
    Kept::Disagrees(Evidence {
        reason: "NO_ENTRY".to_owned(),
        shown: "{}".to_owned(),
    })
}

fn every_answer() -> [Kept; 5] {
    [
        Kept::Nothing,
        Kept::Debited(debit(100, 3)),
        Kept::Failed(not_debited()),
        Kept::Voided(not_debited()),
        broken(),
    ]
}

#[derive(Debug, PartialEq)]
enum Cell {
    Open,
    Agrees,
    Found(Finding),
}

fn cell(payment: Option<&PaymentSeen>, kept: &Kept) -> Cell {
    match judge(payment, kept, payment) {
        Verdict::Deferred => panic!("{payment:?} did not move"),
        Verdict::Open => Cell::Open,
        Verdict::Agrees => Cell::Agrees,
        Verdict::Differs(found) => Cell::Found(found.finding),
    }
}

#[test]
fn every_status_of_a_payment_is_judged_against_every_answer_of_the_ledger() {
    use Cell::{Agrees, Found, Open};
    use Finding::{
        DebitOfAFailedPayment, DebitWithoutAPayment, LedgerEvidenceBroken, PaymentWithoutADebit,
    };
    let of_a_paid_one = || {
        [
            Found(PaymentWithoutADebit),
            Agrees,
            Found(PaymentWithoutADebit),
            Found(PaymentWithoutADebit),
            Found(LedgerEvidenceBroken),
        ]
    };
    for (status, expected) in [
        (
            Some(PaymentStatus::Requested),
            [Open, Open, Open, Open, Found(LedgerEvidenceBroken)],
        ),
        (Some(PaymentStatus::Paid), of_a_paid_one()),
        (Some(PaymentStatus::Settled), of_a_paid_one()),
        (
            Some(PaymentStatus::Failed),
            [
                Agrees,
                Found(DebitOfAFailedPayment),
                Agrees,
                Agrees,
                Found(LedgerEvidenceBroken),
            ],
        ),
        (
            None,
            [
                Agrees,
                Found(DebitWithoutAPayment),
                Agrees,
                Agrees,
                Found(DebitWithoutAPayment),
            ],
        ),
    ] {
        let seen = status.map(|status| payment(1, status, debit(100, 3)));
        let judged = every_answer().map(|kept| cell(seen.as_ref(), &kept));
        assert_eq!(judged, expected, "{status:?}");
    }
}

#[test]
fn equal_counts_and_totals_do_not_hide_two_debits_whose_amounts_were_exchanged() {
    let payments = [
        payment(1, PaymentStatus::Paid, debit(100, 3)),
        payment(2, PaymentStatus::Settled, debit(200, 6)),
    ];
    let ledger = [debit(200, 6), debit(100, 3)];
    let totals = |debits: &[&Debit]| {
        debits.iter().fold((0, 0), |(gross, fees), debit| {
            (gross + debit.price.amount(), fees + debit.fee)
        })
    };
    assert_eq!(
        totals(&payments.each_ref().map(|payment| &payment.debit)),
        totals(&ledger.each_ref())
    );
    for (payment, kept) in payments.iter().zip(ledger) {
        assert_eq!(
            cell(Some(payment), &Kept::Debited(kept)),
            Cell::Found(Finding::DebitDiffers)
        );
    }
}

fn each_other_content() -> [(&'static str, Debit); 5] {
    [
        ("payer", debit_of("9", "8", 100, 3, CURRENCY)),
        ("merchant", debit_of("7", "9", 100, 3, CURRENCY)),
        ("price", debit(101, 3)),
        ("fee", debit(100, 4)),
        ("currency", debit_of("7", "8", 100, 3, "USD")),
    ]
}

#[test]
fn a_debit_that_differs_in_one_field_alone_is_found() {
    for status in [PaymentStatus::Paid, PaymentStatus::Settled] {
        let seen = payment(1, status, debit(100, 3));
        for (field, other) in each_other_content() {
            assert_eq!(
                cell(Some(&seen), &Kept::Debited(other)),
                Cell::Found(Finding::DebitDiffers),
                "{field}"
            );
        }
    }
}

#[test]
fn a_payment_that_moved_between_the_two_reads_is_not_judged_whatever_the_ledger_keeps() {
    let before = payment(1, PaymentStatus::Requested, debit(100, 3));
    let mut moved: Vec<PaymentSeen> = [PaymentStatus::Paid, PaymentStatus::Failed]
        .map(|status| payment(1, status, debit(100, 3)))
        .into();
    moved
        .extend(each_other_content().map(|(_, other)| payment(1, PaymentStatus::Requested, other)));
    moved.push(payment(2, PaymentStatus::Requested, debit(100, 3)));
    for kept in every_answer() {
        for after in moved.iter().map(Some).chain([None]) {
            assert_eq!(
                judge(Some(&before), &kept, after),
                Verdict::Deferred,
                "{after:?}"
            );
            assert_eq!(
                judge(after, &kept, Some(&before)),
                Verdict::Deferred,
                "{after:?}"
            );
        }
    }
}

#[test]
fn a_debit_names_a_payer_and_a_merchant_and_a_fee_within_the_price() {
    let named = |payer: &str, merchant: &str, fee: i64| {
        Debit::new(
            payer.to_owned(),
            merchant.to_owned(),
            price(100),
            fee,
            CURRENCY.to_owned(),
        )
    };
    for fee in [0, 3, 100] {
        assert!(named("7", "8", fee).is_some(), "{fee}");
    }
    for (payer, merchant, fee) in [("", "8", 3), ("7", "", 3), ("7", "8", -1), ("7", "8", 101)] {
        assert_eq!(named(payer, merchant, fee), None);
    }
}

fn found(payment: Option<&PaymentSeen>, kept: &Kept) -> Found {
    match judge(payment, kept, payment) {
        Verdict::Differs(found) => found,
        verdict => panic!("{verdict:?}"),
    }
}

#[test]
fn a_finding_shows_what_each_side_holds() {
    let paid = payment(1, PaymentStatus::Paid, debit(100, 3));
    let of_the_payment = "PAID, payer 7, merchant 8, price 100, fee 3, currency KRW";
    for (kept, ledger) in [
        (Kept::Nothing, "NOTHING"),
        (
            Kept::Debited(debit_of("9", "8", 100, 0, CURRENCY)),
            "DEBITED, payer 9, merchant 8, price 100, fee 0, currency KRW",
        ),
        (
            Kept::Failed(not_debited()),
            "FAILED, payer 7, price 100, currency KRW",
        ),
        (
            Kept::Voided(not_debited()),
            "VOIDED, payer 7, price 100, currency KRW",
        ),
        (broken(), "DISAGREES, NO_ENTRY, {}"),
    ] {
        let found = found(Some(&paid), &kept);
        assert_eq!(found.payment_service, of_the_payment);
        assert_eq!(found.ledger, ledger);
    }
    assert_eq!(found(None, &broken()).payment_service, "no payment");
}

#[test]
fn a_long_answer_of_the_ledger_is_cut_between_two_characters() {
    let kept = Kept::Disagrees(Evidence {
        reason: "ANOTHER_FLOW".to_owned(),
        shown: "₩".repeat(LONGEST_LEDGER_EVIDENCE),
    });
    let shown = found(None, &kept).ledger;
    assert_eq!(shown.chars().count(), LONGEST_LEDGER_EVIDENCE);
    assert!(shown.starts_with("DISAGREES, ANOTHER_FLOW, ₩"));
}

proptest::proptest! {
    #[test]
    fn a_paid_payment_agrees_with_its_own_debit_and_with_no_other_one(
        amount in 1_i64..=i64::MAX, rate in 0_i64..=10_000,
        other in 1_i64..=i64::MAX, other_rate in 0_i64..=10_000,
    ) {
        let charged = |amount: i64, rate: i64| {
            debit(amount, FeeRate::new(rate).unwrap().charge(price(amount)).fee)
        };
        let paid = payment(1, PaymentStatus::Paid, charged(amount, rate));
        let own = i64::try_from(i128::from(amount) * i128::from(rate) / 10_000).unwrap();
        proptest::prop_assert_eq!(
            cell(Some(&paid), &Kept::Debited(debit(amount, own))),
            Cell::Agrees
        );
        let another = charged(other, other_rate);
        let expected = if (another.price, another.fee) == (price(amount), own) {
            Cell::Agrees
        } else {
            Cell::Found(Finding::DebitDiffers)
        };
        proptest::prop_assert_eq!(cell(Some(&paid), &Kept::Debited(another)), expected);
    }
}

#[test]
fn only_the_key_payment_service_gives_a_debit_names_a_payment() {
    for id in [1, 42, i64::MAX] {
        assert_eq!(payment_of(&debit_request_id(id)), Some(id));
    }
    for key in [
        "payment-0-decrease",
        "payment-007-decrease",
        "payment--5-decrease",
        "payment-+5-decrease",
        "payment-9223372036854775808-decrease",
        "payment-99999999999999999999-decrease",
        "payment-٣-decrease",
        "payment--decrease",
        "payment-decrease",
        "payment-5",
        "payment-5-decrease ",
        "Payment-5-decrease",
        "hold:payment-5-decrease",
        "order-77",
    ] {
        assert_eq!(payment_of(key), None, "{key}");
    }
}
