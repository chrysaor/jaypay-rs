use super::*;

const SENDER: &str = "7";
const RECEIVER: &str = "8";
const DEBIT: &str = "remittance-41-decrease";
const CREDIT: &str = "remittance-41-increase";
const REFUND: &str = "refund-of-41";
const TOP_UP: &str = "top-up-9";
const CHARGE: &str = "recharge-top-up-9";
const CHARGE_REFUND: &str = "recharge-top-up-9-refund";

fn keys(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

fn record<'a>(
    request_id: &'a str,
    membership_id: &'a str,
    change_type: ChangeType,
    status: ChangeStatus,
    asked: Asked,
    entry_keys: &'a [String],
) -> Record<'a> {
    Record {
        request_id,
        membership_id,
        change_type: Some(change_type),
        status: Some(status),
        amount: 500,
        refunds: None,
        command: Some(Commanded {
            asked: Some(asked),
            result: status.name(),
            entry_keys,
        }),
    }
}

fn leg(entry: &Entry, amount: i64) -> Leg<'_> {
    Leg {
        entry,
        amount,
        currency: CURRENCY,
        xid: Some(PostingXid::new(77)),
    }
}

fn commanded<'a>(record: &Record<'a>) -> Commanded<'a> {
    record.command.unwrap()
}

struct Remittance {
    debit: Entry,
    credit: Entry,
    debit_keys: Vec<String>,
    credit_keys: Vec<String>,
}

impl Remittance {
    fn received() -> Self {
        Self {
            debit: Entry::wallet_to_bank(DEBIT, SENDER, 500),
            credit: Entry::bank_to_wallet(CREDIT, RECEIVER, 500),
            debit_keys: keys(&[DEBIT]),
            credit_keys: keys(&[CREDIT]),
        }
    }

    fn refunded() -> Self {
        let debit = Entry::wallet_to_bank(DEBIT, SENDER, 500);
        Self {
            credit: debit.reversed_as(REFUND),
            debit,
            debit_keys: keys(&[DEBIT]),
            credit_keys: keys(&[REFUND]),
        }
    }

    fn debited(&self) -> Record<'_> {
        record(
            DEBIT,
            SENDER,
            ChangeType::Decrease,
            ChangeStatus::Succeeded,
            Asked::DebitToBank,
            &self.debit_keys,
        )
    }

    fn credited(&self) -> Record<'_> {
        if self.credit.key() == REFUND {
            Record {
                refunds: Some(DEBIT),
                ..record(
                    REFUND,
                    SENDER,
                    ChangeType::Increase,
                    ChangeStatus::Succeeded,
                    Asked::Refund,
                    &self.credit_keys,
                )
            }
        } else {
            record(
                CREDIT,
                RECEIVER,
                ChangeType::Increase,
                ChangeStatus::Succeeded,
                Asked::Credit,
                &self.credit_keys,
            )
        }
    }

    fn judged(&self, debited: &Record<'_>, credited: &Record<'_>) -> Result<Kind, Open> {
        remittance(
            &leg(&self.debit, -500),
            Some(debited),
            &leg(&self.credit, 500),
            Some(credited),
        )
    }
}

fn both() -> [(Remittance, Kind); 2] {
    [
        (Remittance::received(), Kind::MemberRemittanceReceived),
        (Remittance::refunded(), Kind::MemberRemittanceRefunded),
    ]
}

#[test]
fn a_remittance_between_members_is_closed_by_the_records_of_both_legs() {
    for (flow, kind) in both() {
        assert_eq!(flow.judged(&flow.debited(), &flow.credited()), Ok(kind));
    }
}

#[test]
fn a_remittance_whose_second_leg_is_of_another_business_stays_open() {
    let flow = Remittance::received();
    let other = Entry::bank_to_wallet("remittance-42-increase", RECEIVER, 500);
    let other_keys = keys(&[other.key()]);
    let credited = record(
        other.key(),
        RECEIVER,
        ChangeType::Increase,
        ChangeStatus::Succeeded,
        Asked::Credit,
        &other_keys,
    );
    assert_eq!(
        remittance(
            &leg(&flow.debit, -500),
            Some(&flow.debited()),
            &leg(&other, 500),
            Some(&credited),
        ),
        Err(Open::AnotherBusiness)
    );

    let flow = Remittance::refunded();
    let credited = Record {
        refunds: Some("remittance-42-decrease"),
        ..flow.credited()
    };
    assert_eq!(
        flow.judged(&flow.debited(), &credited),
        Err(Open::AnotherBusiness)
    );
    let credited = Record {
        refunds: None,
        ..flow.credited()
    };
    assert_eq!(
        flow.judged(&flow.debited(), &credited),
        Err(Open::AnotherBusiness)
    );
}

#[test]
fn a_debit_that_is_of_no_remittance_stays_open() {
    let debit = Entry::wallet_to_bank("withdrawal-41", SENDER, 500);
    let credit = debit.reversed_as(REFUND);
    let (debit_keys, credit_keys) = (keys(&[debit.key()]), keys(&[REFUND]));
    let debited = record(
        debit.key(),
        SENDER,
        ChangeType::Decrease,
        ChangeStatus::Succeeded,
        Asked::DebitToBank,
        &debit_keys,
    );
    let credited = Record {
        refunds: Some(debit.key()),
        ..record(
            REFUND,
            SENDER,
            ChangeType::Increase,
            ChangeStatus::Succeeded,
            Asked::Refund,
            &credit_keys,
        )
    };
    assert_eq!(
        remittance(
            &leg(&debit, -500),
            Some(&debited),
            &leg(&credit, 500),
            Some(&credited)
        ),
        Err(Open::AnotherBusiness)
    );
}

#[test]
fn a_remittance_whose_legs_do_not_add_up_to_nothing_stays_open() {
    for (flow, _) in both() {
        let more = if flow.credit.key() == REFUND {
            Entry::wallet_to_bank(DEBIT, SENDER, 501).reversed_as(REFUND)
        } else {
            Entry::bank_to_wallet(CREDIT, RECEIVER, 501)
        };
        let credited = Record {
            amount: 501,
            ..flow.credited()
        };
        assert_eq!(
            remittance(
                &leg(&flow.debit, -500),
                Some(&flow.debited()),
                &leg(&more, 501),
                Some(&credited),
            ),
            Err(Open::NotZero)
        );
    }
}

#[test]
fn a_remittance_with_a_leg_in_another_currency_stays_open() {
    for (flow, _) in both() {
        for foreign in [0, 1] {
            let mut legs = [leg(&flow.debit, -500), leg(&flow.credit, 500)];
            legs[foreign].currency = "USD";
            assert_eq!(
                remittance(
                    &legs[0],
                    Some(&flow.debited()),
                    &legs[1],
                    Some(&flow.credited())
                ),
                Err(Open::AnotherCurrency)
            );
        }
    }
}

#[test]
fn a_remittance_of_another_kind_or_shape_stays_open() {
    for (flow, _) in both() {
        let (debited, credited) = (flow.debited(), flow.credited());
        let cases = [
            (
                Record {
                    change_type: Some(ChangeType::Increase),
                    ..debited
                },
                credited,
            ),
            (
                Record {
                    change_type: None,
                    ..debited
                },
                credited,
            ),
            (
                debited,
                Record {
                    change_type: Some(ChangeType::Decrease),
                    ..credited
                },
            ),
            (
                Record {
                    command: Some(Commanded {
                        asked: Some(Asked::Credit),
                        ..commanded(&debited)
                    }),
                    ..debited
                },
                credited,
            ),
            (
                debited,
                Record {
                    command: Some(Commanded {
                        asked: Some(Asked::TopUp),
                        ..commanded(&credited)
                    }),
                    ..credited
                },
            ),
            (
                debited,
                Record {
                    command: Some(Commanded {
                        asked: None,
                        ..commanded(&credited)
                    }),
                    ..credited
                },
            ),
            (
                Record {
                    membership_id: "70",
                    ..debited
                },
                credited,
            ),
            (
                debited,
                Record {
                    membership_id: "80",
                    ..credited
                },
            ),
            (
                Record {
                    amount: 400,
                    ..debited
                },
                credited,
            ),
            (
                debited,
                Record {
                    amount: 400,
                    ..credited
                },
            ),
        ];
        for (debited, credited) in cases {
            assert_eq!(
                flow.judged(&debited, &credited),
                Err(Open::AnotherShape),
                "{debited:?} {credited:?}"
            );
        }
    }
}

#[test]
fn a_remittance_with_a_fee_line_stays_open() {
    let flow = Remittance::received();
    let with_a_fee = Entry::found(
        CREDIT,
        [
            flow.credit.lines().to_vec(),
            Entry::bank_to_wallet(CREDIT, "fees", 10).lines().to_vec(),
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(
        remittance(
            &leg(&flow.debit, -500),
            Some(&flow.debited()),
            &leg(&with_a_fee, 500),
            Some(&flow.credited()),
        ),
        Err(Open::AnotherShape)
    );
}

#[test]
fn a_remittance_whose_records_do_not_say_it_ended_stays_open() {
    let none: Vec<String> = Vec::new();
    for (flow, _) in both() {
        let (debited, credited) = (flow.debited(), flow.credited());
        for status in [
            ChangeStatus::Pending,
            ChangeStatus::Failed,
            ChangeStatus::RollbackUnconfirmed,
            ChangeStatus::Voided,
            ChangeStatus::ChargeRefusedButMoved,
        ] {
            let unfinished = Record {
                status: Some(status),
                ..debited
            };
            assert_eq!(flow.judged(&unfinished, &credited), Err(Open::NotFinal));
            let unfinished = Record {
                status: Some(status),
                ..credited
            };
            assert_eq!(flow.judged(&debited, &unfinished), Err(Open::NotFinal));
        }
        let cases = [
            Record {
                status: None,
                ..credited
            },
            Record {
                command: None,
                ..credited
            },
            Record {
                command: Some(Commanded {
                    result: "PENDING",
                    ..commanded(&credited)
                }),
                ..credited
            },
            Record {
                command: Some(Commanded {
                    entry_keys: &none,
                    ..commanded(&credited)
                }),
                ..credited
            },
        ];
        for unfinished in cases {
            assert_eq!(
                flow.judged(&debited, &unfinished),
                Err(Open::NotFinal),
                "{unfinished:?}"
            );
        }
        let unfinished = Record {
            command: Some(Commanded {
                entry_keys: &none,
                ..commanded(&debited)
            }),
            ..debited
        };
        assert_eq!(flow.judged(&unfinished, &credited), Err(Open::NotFinal));
        assert_eq!(
            remittance(
                &leg(&flow.debit, -500),
                None,
                &leg(&flow.credit, 500),
                Some(&credited)
            ),
            Err(Open::NotFinal)
        );
        assert_eq!(
            remittance(
                &leg(&flow.debit, -500),
                Some(&debited),
                &leg(&flow.credit, 500),
                None
            ),
            Err(Open::NotFinal)
        );
    }
}

struct Held {
    held: Entry,
    released: Entry,
    credit: Entry,
    named: Vec<String>,
}

impl Held {
    fn of_this_release() -> Self {
        Self::of(
            Entry::recharge_held(TOP_UP, 500),
            Entry::recharge_released(TOP_UP, 500),
        )
    }

    fn of_the_release_before() -> Self {
        Self::of(
            Entry::recharge_held_by_the_release_before(TOP_UP, 500),
            Entry::recharge_released_by_the_release_before(TOP_UP, 500),
        )
    }

    fn of(held: Entry, released: Entry) -> Self {
        Self {
            named: keys(&[held.key(), released.key(), TOP_UP]),
            held,
            released,
            credit: Entry::bank_to_wallet(TOP_UP, RECEIVER, 500),
        }
    }

    fn credited(&self) -> Record<'_> {
        record(
            TOP_UP,
            RECEIVER,
            ChangeType::Increase,
            ChangeStatus::Succeeded,
            Asked::TopUp,
            &self.named,
        )
    }

    fn given_up(&self) -> Record<'_> {
        record(
            TOP_UP,
            RECEIVER,
            ChangeType::Increase,
            ChangeStatus::Failed,
            Asked::TopUp,
            &self.named[..2],
        )
    }
}

fn holds() -> [Held; 2] {
    [Held::of_this_release(), Held::of_the_release_before()]
}

#[test]
fn a_held_top_up_that_was_credited_leaves_nothing_open() {
    for flow in holds() {
        assert_eq!(
            held_top_up(
                &leg(&flow.released, -500),
                &leg(&flow.credit, 500),
                Some(&flow.credited())
            ),
            Ok(Kind::HeldTopUpCredited)
        );
    }
}

#[test]
fn a_release_and_a_credit_of_two_top_ups_stay_open() {
    let flow = Held::of_this_release();
    let other = Entry::bank_to_wallet("top-up-10", RECEIVER, 500);
    assert_eq!(
        held_top_up(
            &leg(&flow.released, -500),
            &leg(&other, 500),
            Some(&flow.credited())
        ),
        Err(Open::AnotherBusiness)
    );
    let other = Entry::recharge_released("top-up-10", 500);
    assert_eq!(
        held_top_up(
            &leg(&other, -500),
            &leg(&flow.credit, 500),
            Some(&flow.credited())
        ),
        Err(Open::AnotherBusiness)
    );
    assert_eq!(
        held_top_up(
            &leg(&flow.held, 500),
            &leg(&flow.credit, 500),
            Some(&flow.credited())
        ),
        Err(Open::AnotherBusiness)
    );
}

#[test]
fn a_held_top_up_credited_with_another_amount_stays_open() {
    let flow = Held::of_this_release();
    let more = Entry::bank_to_wallet(TOP_UP, RECEIVER, 501);
    assert_eq!(
        held_top_up(
            &leg(&flow.released, -500),
            &leg(&more, 501),
            Some(&flow.credited())
        ),
        Err(Open::NotZero)
    );
}

#[test]
fn a_held_top_up_with_a_leg_in_another_currency_stays_open() {
    let flow = Held::of_this_release();
    for foreign in [0, 1] {
        let mut legs = [leg(&flow.released, -500), leg(&flow.credit, 500)];
        legs[foreign].currency = "USD";
        assert_eq!(
            held_top_up(&legs[0], &legs[1], Some(&flow.credited())),
            Err(Open::AnotherCurrency)
        );
    }
}

#[test]
fn a_held_top_up_of_another_kind_or_shape_stays_open() {
    let flow = Held::of_this_release();
    let credited = flow.credited();
    let judged = |top_up: &Record<'_>| {
        held_top_up(
            &leg(&flow.released, -500),
            &leg(&flow.credit, 500),
            Some(top_up),
        )
    };
    let cases = [
        Record {
            change_type: Some(ChangeType::Decrease),
            ..credited
        },
        Record {
            command: Some(Commanded {
                asked: Some(Asked::Credit),
                ..commanded(&credited)
            }),
            ..credited
        },
        Record {
            membership_id: SENDER,
            ..credited
        },
        Record {
            amount: 400,
            ..credited
        },
    ];
    for top_up in cases {
        assert_eq!(judged(&top_up), Err(Open::AnotherShape), "{top_up:?}");
    }
    let later = Leg {
        xid: Some(PostingXid::new(78)),
        ..leg(&flow.credit, 500)
    };
    assert_eq!(
        held_top_up(&leg(&flow.released, -500), &later, Some(&credited)),
        Err(Open::AnotherShape)
    );
    let unknown = Leg {
        xid: None,
        ..leg(&flow.credit, 500)
    };
    let also_unknown = Leg {
        xid: None,
        ..leg(&flow.released, -500)
    };
    assert_eq!(
        held_top_up(&also_unknown, &unknown, Some(&credited)),
        Err(Open::AnotherShape)
    );
}

#[test]
fn a_held_top_up_whose_record_does_not_say_it_was_credited_stays_open() {
    let flow = Held::of_this_release();
    let credited = flow.credited();
    let judged = |top_up: Option<&Record<'_>>| {
        held_top_up(&leg(&flow.released, -500), &leg(&flow.credit, 500), top_up)
    };
    let without_the_credit = keys(&[flow.held.key(), flow.released.key()]);
    let without_the_release = keys(&[flow.held.key(), TOP_UP]);
    let cases = [
        Record {
            status: Some(ChangeStatus::Pending),
            ..credited
        },
        Record {
            status: Some(ChangeStatus::Failed),
            ..credited
        },
        Record {
            status: None,
            ..credited
        },
        Record {
            command: None,
            ..credited
        },
        Record {
            command: Some(Commanded {
                result: "FAILED",
                ..commanded(&credited)
            }),
            ..credited
        },
        Record {
            command: Some(Commanded {
                entry_keys: &without_the_credit,
                ..commanded(&credited)
            }),
            ..credited
        },
        Record {
            command: Some(Commanded {
                entry_keys: &without_the_release,
                ..commanded(&credited)
            }),
            ..credited
        },
    ];
    for top_up in cases {
        assert_eq!(judged(Some(&top_up)), Err(Open::NotFinal), "{top_up:?}");
    }
    assert_eq!(judged(None), Err(Open::NotFinal));
}

fn said(request_id: &str, amount: i64) -> Said<'_> {
    Said {
        request_id,
        amount,
        currency: CURRENCY,
    }
}

fn never_posted(named: &[String]) -> Record<'_> {
    record(
        TOP_UP,
        RECEIVER,
        ChangeType::Increase,
        ChangeStatus::Failed,
        Asked::TopUp,
        named,
    )
}

#[test]
fn a_top_up_refunded_before_any_entry_leaves_nothing_open() {
    let none = Vec::new();
    assert_eq!(
        refunded_top_up(
            &said(CHARGE, 500),
            &said(CHARGE_REFUND, -500),
            Some(&never_posted(&none)),
            0
        ),
        Ok(Kind::TopUpRefundedBeforeAnyEntry)
    );
}

#[test]
fn a_charge_and_a_refund_of_two_top_ups_stay_open() {
    let none = Vec::new();
    let top_up = never_posted(&none);
    for (charge, refund) in [
        (CHARGE, "recharge-top-up-10-refund"),
        ("recharge-top-up-10", CHARGE_REFUND),
        (CHARGE, CHARGE),
        ("top-up-9", "top-up-9-refund"),
    ] {
        assert_eq!(
            refunded_top_up(&said(charge, 500), &said(refund, -500), Some(&top_up), 0),
            Err(Open::AnotherBusiness),
            "{charge} {refund}"
        );
    }
}

#[test]
fn a_top_up_refunded_with_another_amount_stays_open() {
    let none = Vec::new();
    assert_eq!(
        refunded_top_up(
            &said(CHARGE, 500),
            &said(CHARGE_REFUND, -499),
            Some(&never_posted(&none)),
            0
        ),
        Err(Open::NotZero)
    );
}

#[test]
fn a_top_up_refunded_in_another_currency_stays_open() {
    let none = Vec::new();
    let foreign = Said {
        currency: "USD",
        ..said(CHARGE_REFUND, -500)
    };
    assert_eq!(
        refunded_top_up(&said(CHARGE, 500), &foreign, Some(&never_posted(&none)), 0),
        Err(Open::AnotherCurrency)
    );
}

#[test]
fn a_refunded_top_up_of_another_kind_or_shape_stays_open() {
    let none = Vec::new();
    let top_up = never_posted(&none);
    let judged = |top_up: &Record<'_>, charged: i64| {
        refunded_top_up(
            &said(CHARGE, charged),
            &said(CHARGE_REFUND, -charged),
            Some(top_up),
            0,
        )
    };
    let cases = [
        Record {
            change_type: Some(ChangeType::Decrease),
            ..top_up
        },
        Record {
            command: Some(Commanded {
                asked: Some(Asked::Refund),
                ..commanded(&top_up)
            }),
            ..top_up
        },
        Record {
            amount: 400,
            ..top_up
        },
    ];
    for top_up in cases {
        assert_eq!(judged(&top_up, 500), Err(Open::AnotherShape), "{top_up:?}");
    }
    let backwards = Record {
        amount: -500,
        ..top_up
    };
    assert_eq!(judged(&backwards, -500), Err(Open::AnotherShape));
}

#[test]
fn a_top_up_still_pending_keeps_both_lines_of_the_bank_open() {
    let none = Vec::new();
    let top_up = never_posted(&none);
    let judged = |top_up: Option<&Record<'_>>, entries: usize| {
        refunded_top_up(
            &said(CHARGE, 500),
            &said(CHARGE_REFUND, -500),
            top_up,
            entries,
        )
    };
    let held = keys(&["held:top-up-9"]);
    let cases = [
        Record {
            status: Some(ChangeStatus::Pending),
            ..top_up
        },
        Record {
            status: Some(ChangeStatus::Succeeded),
            ..top_up
        },
        Record {
            status: Some(ChangeStatus::RollbackUnconfirmed),
            ..top_up
        },
        Record {
            status: None,
            ..top_up
        },
        Record {
            command: None,
            ..top_up
        },
        Record {
            command: Some(Commanded {
                result: "PENDING",
                ..commanded(&top_up)
            }),
            ..top_up
        },
        Record {
            command: Some(Commanded {
                entry_keys: &held,
                ..commanded(&top_up)
            }),
            ..top_up
        },
    ];
    for top_up in cases {
        assert_eq!(judged(Some(&top_up), 0), Err(Open::NotFinal), "{top_up:?}");
    }
    assert_eq!(judged(None, 0), Err(Open::NotFinal));
    assert_eq!(judged(Some(&top_up), 1), Err(Open::NotFinal));
}

#[test]
fn a_hold_released_after_its_refund_was_paired_leaves_nothing_open() {
    for flow in holds() {
        assert_eq!(
            late_hold(
                &leg(&flow.held, 500),
                &leg(&flow.released, -500),
                Some(&flow.given_up()),
                true
            ),
            Ok(Kind::HoldReleasedAfterItsRefund)
        );
    }
}

#[test]
fn a_late_hold_stays_open_when_one_thing_is_not_as_recorded() {
    let flow = Held::of_this_release();
    let given_up = flow.given_up();
    let other = Entry::recharge_released("top-up-10", 500);
    assert_eq!(
        late_hold(
            &leg(&flow.held, 500),
            &leg(&other, -500),
            Some(&given_up),
            true
        ),
        Err(Open::AnotherBusiness)
    );
    let less = Entry::recharge_released(TOP_UP, 499);
    assert_eq!(
        late_hold(
            &leg(&flow.held, 500),
            &leg(&less, -499),
            Some(&given_up),
            true
        ),
        Err(Open::NotZero)
    );
    let foreign = Leg {
        currency: "USD",
        ..leg(&flow.released, -500)
    };
    assert_eq!(
        late_hold(&leg(&flow.held, 500), &foreign, Some(&given_up), true),
        Err(Open::AnotherCurrency)
    );
    let judged = |top_up: Option<&Record<'_>>, paired: bool| {
        late_hold(
            &leg(&flow.held, 500),
            &leg(&flow.released, -500),
            top_up,
            paired,
        )
    };
    for top_up in [
        Record {
            change_type: Some(ChangeType::Decrease),
            ..given_up
        },
        Record {
            command: Some(Commanded {
                asked: Some(Asked::Credit),
                ..commanded(&given_up)
            }),
            ..given_up
        },
        Record {
            amount: 400,
            ..given_up
        },
    ] {
        assert_eq!(
            judged(Some(&top_up), true),
            Err(Open::AnotherShape),
            "{top_up:?}"
        );
    }
    let only_held = keys(&[flow.held.key()]);
    for top_up in [
        Record {
            status: Some(ChangeStatus::Pending),
            ..given_up
        },
        Record {
            status: Some(ChangeStatus::Succeeded),
            ..given_up
        },
        Record {
            command: None,
            ..given_up
        },
        Record {
            command: Some(Commanded {
                result: "SUCCEEDED",
                ..commanded(&given_up)
            }),
            ..given_up
        },
        Record {
            command: Some(Commanded {
                entry_keys: &only_held,
                ..commanded(&given_up)
            }),
            ..given_up
        },
        Record {
            command: Some(Commanded {
                entry_keys: &flow.named,
                ..commanded(&given_up)
            }),
            ..given_up
        },
    ] {
        assert_eq!(
            judged(Some(&top_up), true),
            Err(Open::NotFinal),
            "{top_up:?}"
        );
    }
    assert_eq!(judged(None, true), Err(Open::NotFinal));
    assert_eq!(judged(Some(&given_up), false), Err(Open::NotFinal));
}

fn posted(entry: &Entry) -> Posted<'_> {
    Posted {
        entry,
        reserved_as: None,
        refunds: None,
        returned_as: None,
    }
}

#[test]
fn the_items_of_one_business_are_found_under_one_key() {
    let flow = Held::of_this_release();
    for entry in [&flow.held, &flow.released, &flow.credit] {
        assert_eq!(key_of_an_entry(&posted(entry)).as_deref(), Some(TOP_UP));
    }
    let remittance = Remittance::refunded();
    assert_eq!(
        key_of_an_entry(&posted(&remittance.debit)).as_deref(),
        Some(DEBIT)
    );
    assert_eq!(
        key_of_an_entry(&posted(&Remittance::received().credit)).as_deref(),
        Some(CREDIT)
    );
    assert_eq!(credit_of_the_remittance(DEBIT).as_deref(), Some(CREDIT));
    assert_eq!(credit_of_the_remittance(CREDIT), None);
    assert_eq!(credit_of_the_remittance(TOP_UP), None);
    let named_like_a_credit = Held {
        credit: Entry::bank_to_wallet(CREDIT, RECEIVER, 500),
        ..Held::of_this_release()
    };
    assert_eq!(
        key_of_an_entry(&posted(&named_like_a_credit.credit)).as_deref(),
        Some(CREDIT)
    );
    assert_eq!(
        key_of_an_entry(&Posted {
            refunds: Some(DEBIT),
            ..posted(&remittance.credit)
        })
        .as_deref(),
        Some(DEBIT)
    );
    assert_eq!(
        key_of_an_entry(&Posted {
            refunds: Some("withdrawal-3"),
            ..posted(&remittance.credit)
        }),
        None
    );
    let payout = Entry::wallet_to_bank("payout:12", SENDER, 500);
    assert_eq!(key_of_an_entry(&posted(&payout)), None);
}

#[test]
fn a_remittance_whose_items_carry_another_amount_than_its_records_stays_open() {
    for (flow, _) in both() {
        assert_eq!(
            remittance(
                &leg(&flow.debit, -400),
                Some(&flow.debited()),
                &leg(&flow.credit, 400),
                Some(&flow.credited()),
            ),
            Err(Open::AnotherShape)
        );
    }
}

fn keyed_like(entry: &Entry, lines_of: &Entry) -> Entry {
    Entry::found(entry.key(), lines_of.lines().to_vec()).unwrap()
}

#[test]
fn a_top_up_whose_items_or_entries_are_not_those_of_its_record_stays_open() {
    let flow = Held::of_this_release();
    assert_eq!(
        held_top_up(
            &leg(&flow.released, -400),
            &leg(&flow.credit, 400),
            Some(&flow.credited())
        ),
        Err(Open::AnotherShape)
    );
    assert_eq!(
        late_hold(
            &leg(&flow.held, 400),
            &leg(&flow.released, -400),
            Some(&flow.given_up()),
            true
        ),
        Err(Open::AnotherShape)
    );
    let payout = Entry::wallet_to_bank("payout", RECEIVER, 500);
    let not_a_release = keyed_like(&flow.released, &payout);
    let not_a_hold = keyed_like(&flow.held, &flow.credit);
    assert_eq!(
        held_top_up(
            &leg(&not_a_release, -500),
            &leg(&flow.credit, 500),
            Some(&flow.credited())
        ),
        Err(Open::AnotherShape)
    );
    assert_eq!(
        late_hold(
            &leg(&flow.held, 500),
            &leg(&not_a_release, -500),
            Some(&flow.given_up()),
            true
        ),
        Err(Open::AnotherShape)
    );
    assert_eq!(
        late_hold(
            &leg(&not_a_hold, 500),
            &leg(&flow.released, -500),
            Some(&flow.given_up()),
            true
        ),
        Err(Open::AnotherShape)
    );
}

#[test]
fn a_debit_whose_item_carries_another_amount_than_its_record_stays_open() {
    let flow = Remittance::received();
    let less = Entry::wallet_to_bank(DEBIT, SENDER, 400);
    let debited = Record {
        amount: 400,
        ..flow.debited()
    };
    assert_eq!(
        remittance(
            &leg(&less, -500),
            Some(&debited),
            &leg(&flow.credit, 500),
            Some(&flow.credited()),
        ),
        Err(Open::AnotherShape)
    );
}
