use money_service::domain::Entry as Journal;
use time::OffsetDateTime;
use wallet_service::domain::top_up_check::{
    Answer, Entry, Finding, Hold, Line, Look, Mark, Progress, Records, Seen, Standing, TopUp,
    TopUpResult, Verdict, judge,
};

const ID: &str = "r-1";
const MEMBER: &str = "7";
const AMOUNT: i64 = 7000;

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
        recorded_at: OffsetDateTime::UNIX_EPOCH,
    }
}

fn judged(standing: Standing, result: TopUpResult, journal: &[Journal]) -> Verdict {
    let look = Look::Read(Seen {
        top_up: TopUp {
            request_id: ID.to_owned(),
            member: MEMBER.to_owned(),
            amount: AMOUNT,
            standing,
        },
        mark: Mark {
            version: 1,
            lease: None,
        },
    });
    let kept = Records::Agrees(Answer {
        member: MEMBER.to_owned(),
        amount: AMOUNT,
        result,
        entries: journal.iter().map(posted).collect(),
    });
    judge(&look, &kept, Some(&look))
}

fn finding(verdict: Verdict) -> Option<Finding> {
    match verdict {
        Verdict::Differs(found) => Some(found.finding),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_entries_money_service_builds_are_the_ones_wallet_service_expects() {
    use TopUpResult::{ChargeRefusedButMoved, Failed, Succeeded};
    let settled = Verdict::Agrees(Progress::Settled);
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
        assert_eq!(judged(Standing::Credited, Succeeded, &[credit()]), settled);
        assert_eq!(
            judged(
                Standing::InReview(Hold::RefusedCharge),
                ChargeRefusedButMoved,
                std::slice::from_ref(&held)
            ),
            settled
        );
        assert_eq!(
            judged(
                Standing::RefundedAfterReview,
                Failed,
                &[held.clone(), released.clone()]
            ),
            settled
        );
        assert_eq!(
            judged(
                Standing::CreditedAfterReview,
                Succeeded,
                &[held, released, credit()]
            ),
            settled
        );
    }
    assert_eq!(
        finding(judged(
            Standing::Credited,
            Succeeded,
            &[Journal::direct_top_up(ID, MEMBER, AMOUNT)]
        )),
        Some(Finding::Mismatch)
    );
    assert_eq!(
        finding(judged(
            Standing::Credited,
            Succeeded,
            &[Journal::wallet_to_bank(ID, MEMBER, AMOUNT)]
        )),
        Some(Finding::Mismatch)
    );
}
