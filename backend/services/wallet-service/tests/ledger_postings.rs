use money_service::{
    adapter::{facts::PostedLine, top_up_entries::TopUpEntry},
    domain::Entry as Journal,
};
use time::OffsetDateTime;
use wallet_service::domain::top_up_check::{
    Boundary, Controls, Entry, Item, Line, Manifest, Page, Standing, TopUp, compare,
};

const ID: &str = "r-1";
const MEMBER: &str = "7";
const AMOUNT: i64 = 7000;

fn boundary(generation: u64) -> Boundary {
    Boundary {
        cutoff: OffsetDateTime::UNIX_EPOCH,
        generation,
        watermark: 1,
    }
}

fn posted(journal: &Journal) -> Entry {
    Entry {
        key: journal.key().to_owned(),
        request_id: ID.to_owned(),
        lines: journal
            .lines()
            .iter()
            .map(|line| Line {
                account: line.account.kind.name().to_owned(),
                owner: line.account.owner.clone(),
                currency: money_service::domain::CURRENCY.to_owned(),
                amount: line.amount,
            })
            .collect(),
        recorded_at: OffsetDateTime::UNIX_EPOCH - time::Duration::seconds(1),
    }
}

fn matches(standing: Standing, journal: &[Journal]) -> bool {
    let top_ups = [TopUp {
        request_id: ID.to_owned(),
        member: MEMBER.to_owned(),
        amount: AMOUNT,
        standing,
        requested_at: OffsetDateTime::UNIX_EPOCH - time::Duration::seconds(2),
    }];
    let entries: Vec<Entry> = journal.iter().map(posted).collect();
    let wallet = Controls::of(boundary(1), &top_ups).unwrap();
    let ledger = Controls::of(boundary(2), &entries).unwrap();
    let report = compare(
        Manifest {
            controls: &wallet,
            page_count: 1,
            pages: &[Page {
                boundary: boundary(1),
                number: 1,
                items: &top_ups,
            }],
        },
        Manifest {
            controls: &ledger,
            page_count: 1,
            pages: &[Page {
                boundary: boundary(2),
                number: 1,
                items: &entries,
            }],
        },
    )
    .unwrap();
    report.matched == 1 && report.findings.is_empty()
}

#[test]
fn the_entries_money_service_builds_are_the_ones_wallet_service_expects() {
    let credit = || Journal::bank_to_wallet(ID, MEMBER, AMOUNT);
    for (held, released) in [
        (
            Journal::recharge_held(ID, AMOUNT),
            Journal::recharge_released(ID, AMOUNT),
        ),
        (
            Journal::recharge_held_by_the_release_before(ID, AMOUNT),
            Journal::recharge_released_by_the_release_before(ID, AMOUNT),
        ),
    ] {
        assert!(matches(Standing::Credited, &[credit()]));
        assert!(matches(Standing::InReview, std::slice::from_ref(&held)));
        assert!(matches(
            Standing::RefundedAfterReview,
            &[held.clone(), released.clone()]
        ));
        assert!(matches(
            Standing::CreditedAfterReview,
            &[held, released, credit()]
        ));
    }
    assert!(!matches(
        Standing::Credited,
        &[Journal::direct_top_up(ID, MEMBER, AMOUNT)]
    ));
    assert!(!matches(
        Standing::Credited,
        &[Journal::wallet_to_bank(ID, MEMBER, AMOUNT)]
    ));
}

#[test]
fn both_services_give_an_entry_the_same_digest() {
    for journal in [
        Journal::bank_to_wallet(ID, MEMBER, AMOUNT),
        Journal::recharge_held(ID, AMOUNT),
        Journal::recharge_released(ID, AMOUNT),
    ] {
        let expected = posted(&journal);
        let of_the_ledger = TopUpEntry {
            key: expected.key.clone(),
            request_id: expected.request_id.clone(),
            lines: expected
                .lines
                .iter()
                .map(|line| PostedLine {
                    account_type: line.account.clone(),
                    account_owner: line.owner.clone(),
                    currency: line.currency.clone(),
                    amount: line.amount,
                })
                .collect(),
            recorded_at: expected.recorded_at,
        };
        assert_eq!(of_the_ledger.digest(), expected.digest());
    }
}
