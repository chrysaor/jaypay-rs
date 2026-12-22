use super::*;

const POSTINGS: [Posting; 3] = [Posting::Hold, Posting::Release, Posting::Credit];

const STANDINGS: [Standing; 16] = [
    Standing::NothingAsked,
    Standing::Crediting,
    Standing::HoldingARefusedCharge,
    Standing::HoldingARefund,
    Standing::HeldForARefund,
    Standing::Releasing,
    Standing::InReview(Hold::RefusedCharge),
    Standing::Settling(Hold::RefusedCharge, Resolution::Charged),
    Standing::Settling(Hold::RefusedCharge, Resolution::Refunded),
    Standing::Credited,
    Standing::CreditedAfterReview,
    Standing::Failed,
    Standing::RolledBack,
    Standing::RefundedAfterReview,
    Standing::Refused(Asked::Credit),
    Standing::Refused(Asked::Release(Hold::RefusedCharge)),
];

fn boundary(generation: u64) -> Boundary {
    Boundary {
        cutoff: OffsetDateTime::UNIX_EPOCH,
        generation,
        watermark: generation + 5,
    }
}

fn before() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH - time::Duration::seconds(1)
}

fn top_up(id: &str, amount: i64, standing: Standing) -> TopUp {
    TopUp {
        request_id: id.to_owned(),
        member: "7".to_owned(),
        amount,
        standing,
        requested_at: before(),
    }
}

fn line(account: &str, owner: &str, amount: i64) -> Line {
    Line {
        account: account.to_owned(),
        owner: owner.to_owned(),
        currency: CURRENCY.to_owned(),
        amount,
    }
}

fn entry(id: &str, key: &str, lines: Vec<Line>) -> Entry {
    Entry {
        key: key.to_owned(),
        request_id: id.to_owned(),
        lines,
        recorded_at: before(),
    }
}

fn posted(id: &str, amount: i64, posting: Posting) -> Entry {
    let bank = |amount| line(BANK, "", amount);
    let suspense = |amount| line(RECHARGE_SUSPENSE, id, amount);
    match posting {
        Posting::Hold => entry(
            id,
            &format!("held:{id}"),
            vec![bank(amount), suspense(-amount)],
        ),
        Posting::Release => entry(
            id,
            &format!("released:{id}"),
            vec![suspense(amount), bank(-amount)],
        ),
        Posting::Credit => entry(id, id, vec![bank(amount), line(WALLET, "7", -amount)]),
    }
}

fn one_page<T>(controls: &Controls, items: &[T]) -> [Page<'static, T>; 1]
where
    T: Clone,
{
    [Page {
        boundary: controls.boundary,
        number: 1,
        items: Vec::leak(items.to_vec()),
    }]
}

fn controlled(
    top_ups: &[TopUp],
    ledger: &[Entry],
    wallet: &Controls,
    postings: &Controls,
) -> Result<Report, Incomplete> {
    compare(
        Manifest {
            controls: wallet,
            page_count: 1,
            pages: &one_page(wallet, top_ups),
        },
        Manifest {
            controls: postings,
            page_count: 1,
            pages: &one_page(postings, ledger),
        },
    )
}

fn check(top_ups: &[TopUp], ledger: &[Entry]) -> Result<Report, Incomplete> {
    controlled(
        top_ups,
        ledger,
        &Controls::of(boundary(1), top_ups)?,
        &Controls::of(boundary(2), ledger)?,
    )
}

fn finding(top_up: TopUp, ledger: &[Entry]) -> Option<Finding> {
    let id = top_up.request_id.clone();
    check(&[top_up], ledger).unwrap().findings.remove(&id)
}

#[test]
fn an_empty_page_from_each_side_proves_that_neither_holds_a_top_up() {
    assert_eq!(check(&[], &[]), Ok(Report::default()));
}

#[test]
fn every_set_of_postings_is_judged_by_where_the_top_up_stands() {
    use Finding::{Mismatch, Missing, Unexpected};
    let sets = |standing: Standing| -> [Option<Finding>; 8] {
        std::array::from_fn(|chosen| {
            let ledger: Vec<Entry> = POSTINGS
                .into_iter()
                .enumerate()
                .filter(|(place, _)| chosen & (1 << place) != 0)
                .map(|(_, posting)| posted("r-1", 7000, posting))
                .collect();
            finding(top_up("r-1", 7000, standing), &ledger)
        })
    };
    let (ok, missing, extra, other) = (None, Some(Missing), Some(Unexpected), Some(Mismatch));
    let nothing = [ok, extra, extra, extra, extra, extra, extra, extra];
    let held = [missing, ok, other, extra, other, extra, other, extra];
    let released = [missing, missing, missing, ok, other, other, other, extra];
    let maybe_released = [missing, ok, missing, ok, other, extra, other, extra];
    for (standing, expected) in [
        (Standing::NothingAsked, nothing),
        (Standing::Failed, nothing),
        (Standing::Refused(Asked::Credit), nothing),
        (
            Standing::Crediting,
            [ok, extra, extra, extra, ok, extra, extra, extra],
        ),
        (
            Standing::HoldingARefund,
            [ok, ok, extra, extra, extra, extra, extra, extra],
        ),
        (Standing::HeldForARefund, held),
        (Standing::InReview(Hold::RefusedCharge), held),
        (Standing::Refused(Asked::Release(Hold::RefusedCharge)), held),
        (Standing::Releasing, maybe_released),
        (
            Standing::Settling(Hold::RefusedCharge, Resolution::Refunded),
            maybe_released,
        ),
        (
            Standing::Settling(Hold::RefusedCharge, Resolution::Charged),
            [missing, ok, missing, missing, missing, missing, missing, ok],
        ),
        (
            Standing::Credited,
            [missing, other, other, other, ok, extra, extra, extra],
        ),
        (
            Standing::CreditedAfterReview,
            [
                missing, missing, missing, missing, missing, missing, missing, ok,
            ],
        ),
        (
            Standing::RolledBack,
            [ok, missing, missing, ok, extra, extra, extra, extra],
        ),
        (Standing::RefundedAfterReview, released),
    ] {
        assert_eq!(sets(standing), expected, "{standing:?}");
    }
}

#[test]
fn a_top_up_is_matched_open_or_refused_and_only_one_of_them() {
    for standing in STANDINGS {
        let ledger: Vec<Entry> = standing.allowed()[0]
            .postings()
            .iter()
            .map(|posting| posted("r-1", 7000, *posting))
            .collect();
        let report = check(&[top_up("r-1", 7000, standing)], &ledger).unwrap();
        assert_eq!(
            report.matched + report.open.len() + report.refused.len(),
            1,
            "{standing:?}"
        );
        assert!(report.findings.is_empty(), "{standing:?}");
        assert_eq!(
            report.refused.len(),
            usize::from(matches!(standing, Standing::Refused(_))),
            "{standing:?}"
        );
    }
}

#[test]
fn equal_counts_and_totals_do_not_hide_amounts_that_changed_places() {
    let top_ups = [
        top_up("r-1", 100, Standing::Credited),
        top_up("r-2", 200, Standing::Credited),
    ];
    let ledger = [
        posted("r-1", 200, Posting::Credit),
        posted("r-2", 100, Posting::Credit),
    ];
    let (wallet, postings) = (
        Controls::of(boundary(1), &top_ups).unwrap(),
        Controls::of(boundary(2), &ledger).unwrap(),
    );
    assert_eq!((wallet.credited, postings.credited), (300, 300));
    let report = controlled(&top_ups, &ledger, &wallet, &postings).unwrap();
    assert_eq!(report.matched, 0);
    assert_eq!(
        report.findings,
        BTreeMap::from([
            ("r-1".to_owned(), Finding::Mismatch),
            ("r-2".to_owned(), Finding::Mismatch),
        ])
    );
}

#[test]
fn a_posting_under_another_top_up_is_missing_on_one_side_and_unexpected_on_the_other() {
    let report = check(
        &[top_up("r-1", 7000, Standing::Credited)],
        &[posted("r-2", 7000, Posting::Credit)],
    )
    .unwrap();
    assert_eq!(
        report.findings,
        BTreeMap::from([
            ("r-1".to_owned(), Finding::Missing),
            ("r-2".to_owned(), Finding::Unexpected),
        ])
    );
}

#[test]
fn a_finding_leaves_the_other_top_ups_matched() {
    let report = check(
        &[
            top_up("r-1", 7000, Standing::Credited),
            top_up("r-2", 500, Standing::Credited),
            top_up("r-3", 900, Standing::Failed),
        ],
        &[posted("r-2", 500, Posting::Credit)],
    )
    .unwrap();
    assert_eq!(report.matched, 2);
    assert_eq!(
        report.findings,
        BTreeMap::from([("r-1".to_owned(), Finding::Missing)])
    );
}

#[test]
fn an_open_top_up_is_still_checked() {
    let report = check(
        &[top_up("r-1", 7000, Standing::Crediting)],
        &[posted("r-1", 6000, Posting::Credit)],
    )
    .unwrap();
    assert_eq!(report.open, BTreeSet::from(["r-1".to_owned()]));
    assert_eq!(
        report.findings,
        BTreeMap::from([("r-1".to_owned(), Finding::Mismatch)])
    );
}

#[test]
fn a_posting_of_another_content_is_a_mismatch() {
    let credit = || posted("r-1", 7000, Posting::Credit);
    let change = |change: fn(&mut Entry)| {
        let mut entry = credit();
        change(&mut entry);
        finding(top_up("r-1", 7000, Standing::Credited), &[entry])
    };
    for changed in [
        change(|entry| entry.lines[1].owner = "8".to_owned()),
        change(|entry| entry.lines[1].currency = "USD".to_owned()),
        change(|entry| entry.lines[0].owner = "x".to_owned()),
        change(|entry| entry.lines[0].account = "DIRECT_TOP_UP_CLEARING".to_owned()),
        change(|entry| entry.lines.iter_mut().for_each(|line| line.amount *= -1)),
        change(|entry| entry.lines.push(line(WALLET, "7", 1))),
        change(|entry| entry.key = "r-1-increase".to_owned()),
        change(|entry| entry.key = "held:r-1".to_owned()),
    ] {
        assert_eq!(changed, Some(Finding::Mismatch));
    }
    let mut turned = credit();
    turned.lines.reverse();
    assert_eq!(
        finding(top_up("r-1", 7000, Standing::Credited), &[turned]),
        None
    );
}

#[test]
fn a_hold_of_the_release_before_counts_once() {
    let mut before = posted("r-1", 7000, Posting::Hold);
    before.key = "r-1-held".to_owned();
    assert_eq!(
        finding(
            top_up("r-1", 7000, Standing::InReview(Hold::RefusedCharge)),
            std::slice::from_ref(&before)
        ),
        None
    );
    assert_eq!(
        finding(
            top_up("r-1", 7000, Standing::InReview(Hold::RefusedCharge)),
            &[before, posted("r-1", 7000, Posting::Hold)]
        ),
        Some(Finding::Mismatch)
    );
}

#[test]
fn an_id_that_reads_like_the_key_of_a_hold_is_still_the_credit_of_its_own_top_up() {
    let report = check(
        &[
            top_up("r-1", 7000, Standing::InReview(Hold::RefusedCharge)),
            top_up("r-1-held", 7000, Standing::Credited),
        ],
        &[
            posted("r-1", 7000, Posting::Hold),
            posted("r-1-held", 7000, Posting::Credit),
        ],
    )
    .unwrap();
    assert_eq!(report.matched, 2);
}

#[test]
fn an_item_left_out_of_the_pages_is_caught_by_the_controls_of_its_source() {
    let top_ups = [
        top_up("r-1", 7000, Standing::Credited),
        top_up("r-2", 500, Standing::Credited),
    ];
    let ledger = [
        posted("r-1", 7000, Posting::Credit),
        posted("r-2", 500, Posting::Credit),
    ];
    let wallet = Controls::of(boundary(1), &top_ups).unwrap();
    let postings = Controls::of(boundary(2), &ledger).unwrap();
    assert_eq!(
        controlled(&top_ups, &ledger, &wallet, &postings)
            .unwrap()
            .matched,
        2
    );
    assert_eq!(
        controlled(&top_ups[..1], &ledger[..1], &wallet, &postings),
        Err(Incomplete)
    );
    let mut moved = top_ups.clone();
    moved[0].standing = Standing::Failed;
    assert_eq!(
        controlled(&moved, &ledger, &wallet, &postings),
        Err(Incomplete)
    );
}

#[test]
fn a_page_that_is_missing_repeated_or_of_another_snapshot_is_incomplete() {
    let top_ups = [
        top_up("r-1", 7000, Standing::Failed),
        top_up("r-2", 500, Standing::Failed),
    ];
    let wallet = Controls::of(boundary(1), &top_ups).unwrap();
    let postings = Controls::of::<Entry>(boundary(2), []).unwrap();
    let judged = |page_count: usize, pages: &[(u64, usize, &[TopUp])]| {
        let pages: Vec<_> = pages
            .iter()
            .map(|(generation, number, items)| Page {
                boundary: boundary(*generation),
                number: *number,
                items,
            })
            .collect();
        compare(
            Manifest {
                controls: &wallet,
                page_count,
                pages: &pages,
            },
            Manifest {
                controls: &postings,
                page_count: 1,
                pages: &one_page(&postings, &[]),
            },
        )
        .map(|report| report.matched)
    };
    let (one, two) = top_ups.split_at(1);
    assert_eq!(judged(2, &[(1, 1, one), (1, 2, two)]), Ok(2));
    assert_eq!(judged(2, &[(1, 2, two), (1, 1, one)]), Ok(2));
    assert_eq!(judged(2, &[(1, 1, one)]), Err(Incomplete));
    assert_eq!(judged(1, &[(1, 1, one)]), Err(Incomplete));
    assert_eq!(judged(2, &[(1, 1, one), (1, 1, two)]), Err(Incomplete));
    assert_eq!(judged(2, &[(1, 1, one), (1, 3, two)]), Err(Incomplete));
    assert_eq!(judged(2, &[(1, 1, one), (3, 2, two)]), Err(Incomplete));
    assert_eq!(judged(2, &[(1, 1, &top_ups), (1, 2, &[])]), Err(Incomplete));
    assert_eq!(judged(0, &[]), Err(Incomplete));
}

#[test]
fn both_sides_need_a_known_boundary_with_the_same_cutoff() {
    let judged = |wallet: Boundary, ledger: Boundary| {
        let (wallet, postings) = (
            Controls::of::<TopUp>(wallet, []).unwrap(),
            Controls::of::<Entry>(ledger, []).unwrap(),
        );
        controlled(&[], &[], &wallet, &postings)
    };
    let later = Boundary {
        cutoff: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        ..boundary(2)
    };
    assert!(judged(boundary(1), boundary(2)).is_ok());
    assert_eq!(judged(boundary(1), later), Err(Incomplete));
    for unknown in [
        Boundary {
            generation: 0,
            ..boundary(1)
        },
        Boundary {
            watermark: 0,
            ..boundary(1)
        },
    ] {
        assert_eq!(judged(unknown, boundary(2)), Err(Incomplete));
        assert_eq!(judged(boundary(2), unknown), Err(Incomplete));
    }
}

#[test]
fn an_item_that_is_repeated_unreadable_or_not_before_the_cutoff_has_no_controls() {
    let good = || top_up("r-1", 7000, Standing::Credited);
    let of = |top_up: TopUp| Controls::of(boundary(1), &[top_up]).err();
    assert_eq!(of(good()), None);
    assert_eq!(
        Controls::of(boundary(1), &[good(), good()]).err(),
        Some(Incomplete)
    );
    for wrong in [
        top_up(" ", 7000, Standing::Credited),
        top_up("r-1", 0, Standing::Credited),
        top_up("r-1", -1, Standing::Credited),
        TopUp {
            member: String::new(),
            ..good()
        },
        TopUp {
            requested_at: OffsetDateTime::UNIX_EPOCH,
            ..good()
        },
    ] {
        assert_eq!(of(wrong), Some(Incomplete));
    }
    let posting = posted("r-1", 7000, Posting::Credit);
    for wrong in [
        Entry {
            recorded_at: OffsetDateTime::UNIX_EPOCH,
            ..posting.clone()
        },
        Entry {
            request_id: String::new(),
            ..posting.clone()
        },
        Entry {
            lines: Vec::new(),
            ..posting
        },
    ] {
        assert_eq!(Controls::of(boundary(1), &[wrong]).err(), Some(Incomplete));
    }
}

#[test]
fn a_released_hold_leaves_nothing_held_in_the_totals_of_the_ledger() {
    let ledger = [
        posted("r-1", 7000, Posting::Hold),
        posted("r-1", 7000, Posting::Release),
        posted("r-1", 7000, Posting::Credit),
        posted("r-2", 500, Posting::Hold),
    ];
    let controls = Controls::of(boundary(1), &ledger).unwrap();
    assert_eq!((controls.credited, controls.held), (7000, 500));
}

#[test]
fn the_digest_of_an_item_covers_every_field_of_it() {
    let earlier = before() - time::Duration::seconds(1);
    let kept = || top_up("r-1", 7000, Standing::Failed);
    let mut top_ups: Vec<TopUp> = STANDINGS
        .into_iter()
        .map(|standing| top_up("r-1", 7000, standing))
        .collect();
    top_ups.extend([
        top_up("r-2", 7000, Standing::Failed),
        top_up("r-1", 7001, Standing::Failed),
        TopUp {
            member: "8".to_owned(),
            ..kept()
        },
        TopUp {
            requested_at: earlier,
            ..kept()
        },
    ]);
    let digests: BTreeSet<_> = top_ups.iter().map(Item::digest).collect();
    assert_eq!(digests.len(), top_ups.len());

    let credit = || posted("r-1", 7000, Posting::Credit);
    let with = |change: fn(&mut Entry)| {
        let mut entry = credit();
        change(&mut entry);
        entry
    };
    let entries = [
        credit(),
        with(|entry| entry.key = "r-2".to_owned()),
        with(|entry| entry.request_id = "r-2".to_owned()),
        with(|entry| entry.recorded_at -= time::Duration::seconds(1)),
        with(|entry| entry.lines[0].account = WALLET.to_owned()),
        with(|entry| entry.lines[0].owner = "x".to_owned()),
        with(|entry| entry.lines[0].currency = "USD".to_owned()),
        with(|entry| entry.lines[0].amount += 1),
        with(|entry| entry.lines.truncate(1)),
    ];
    let digests: BTreeSet<_> = entries.iter().map(Item::digest).collect();
    assert_eq!(digests.len(), entries.len());
    assert_eq!(
        with(|entry| entry.lines.reverse()).digest(),
        credit().digest()
    );
}
