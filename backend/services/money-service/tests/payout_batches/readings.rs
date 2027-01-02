use std::time::Instant;

use payment_service::{application::SettlementRun, failpoints::BATCH_AFTER_LINK};
use reqwest::StatusCode;
use serde_json::json;
use tokio::task::JoinSet;

use super::{
    paying::{Answered, FRIDAY, Fault, Instance, MONDAY, MOST, Paying, TEN, THURSDAY},
    payment_pays::{
        MAKE, NET, PREPARE, PRICE, RECORD, Unleased, all, moved, paid_to, the_held_batch_of, waits,
    },
};
use crate::support::business_zone;

const READING: &str = "/ledger/reconciliation";
const CONTROL: &str = "/ledger/payout-control";
const INQUIRE: &str = "/banking/payout-batches/inquire";
const ACCOUNT: &str = "/banking/payout-accounts/1042";
const MANY_TIMES: usize = 50;
const AN_ENTRY_THAT_DOES_NOT_ADD_UP: &str = "\
    INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('lopsided', now()); \
    INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) \
    VALUES ('lopsided', 'BANK', '', 1, 'KRW')";
const OLD_BY_EVERY_CLOCK: &str = "60 days";
const OLD_BY_THE_CLOCK_OF_THE_LEDGER_ALONE: &str = "10 minutes";
const TOO_OLD_TO_SHARE_AND_YOUNG_ENOUGH_TO_PROVE: &str = "2 minutes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToMove {
    TheBatchOfTheRunBefore,
    TheDay,
}

#[derive(Clone, Copy, Debug)]
enum NoReading {
    NotReached,
    AnswerLost,
    TimedOut,
}

impl Paying {
    async fn run_of(&self, instance: &Instance) -> SettlementRun {
        self.begins().await;
        instance.payouts.turn().await.unwrap().unwrap()
    }

    async fn readings(&self) -> i64 {
        self.batches()
            .total("SELECT count(*) FROM ledger_reconciliation_run WHERE reason = 'ON_DEMAND'")
            .await
    }

    async fn blocks(&self) -> i64 {
        self.batches()
            .total("SELECT count(*) FROM payout_block WHERE closed_at IS NULL")
            .await
    }

    async fn every_reading_is_older_by(&self, age: &str) {
        self.batches()
            .money
            .execute(&format!(
                "UPDATE payout_control SET evidence_max_age_seconds = 300; \
                 UPDATE ledger_reconciliation_run SET started_at = started_at - interval '{age}', \
                     deadline_at = deadline_at - interval '{age}', read_at = read_at - interval '{age}', \
                     ended_at = ended_at - interval '{age}'"
            ))
            .await;
    }

    async fn stops_only(&self, merchant: &str) {
        self.batches()
            .money
            .execute(&format!(
                "INSERT INTO payout_block \
                     (scope, merchant_id, cause, opened_incarnation, opened_at, opened_revision, \
                      last_observed_incarnation, last_observed_revision) \
                 SELECT 'MERCHANT', '{merchant}', 'STAFF', incarnation, now(), revision, incarnation, revision \
                 FROM payout_control; \
                 UPDATE payout_control SET revision = revision + 1"
            ))
            .await;
    }

    fn requests_that_move_money(&self) -> [usize; 3] {
        [
            self.ledger.asked(RECORD),
            self.ledger.asked(MAKE),
            self.bank.asked(PREPARE),
        ]
    }

    async fn with_something(to_move: ToMove) -> (Self, String, Vec<i64>) {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
        if to_move == ToMove::TheBatchOfTheRunBefore {
            assert!(paying.dies_at(BATCH_AFTER_LINK).await);
            assert_eq!(paying.bank.asked(PREPARE), 0);
        }
        paying
            .every_reading_is_older_by(TOO_OLD_TO_SHARE_AND_YOUNG_ENOUGH_TO_PROVE)
            .await;
        (paying, merchant, ids)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_found_just_before_the_money_moves_keeps_the_run_from_moving_any() {
    for to_move in [ToMove::TheBatchOfTheRunBefore, ToMove::TheDay] {
        let (paying, _, ids) = Paying::with_something(to_move).await;
        let instance = paying.instance().await;
        let before = paying.requests_that_move_money();
        paying
            .batches()
            .money
            .execute(AN_ENTRY_THAT_DOES_NOT_ADD_UP)
            .await;

        assert_eq!(
            paying.run_of(&instance).await,
            SettlementRun::LedgerNotReconciled,
            "{to_move:?}"
        );
        assert_eq!(paying.requests_that_move_money(), before, "{to_move:?}");
        assert_eq!(paying.blocks().await, 1, "{to_move:?}");

        assert_eq!(
            paying.run_of(&instance).await,
            SettlementRun::PayoutsStopped,
            "{to_move:?}"
        );
        assert_eq!(paying.requests_that_move_money(), before, "{to_move:?}");
        paying.sent_once_to(&[]).await;
        assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_without_a_reading_moves_no_money_and_the_next_one_pays_with_nobody_in_between() {
    for (to_move, no_reading) in [
        (ToMove::TheBatchOfTheRunBefore, NoReading::NotReached),
        (ToMove::TheBatchOfTheRunBefore, NoReading::AnswerLost),
        (ToMove::TheBatchOfTheRunBefore, NoReading::TimedOut),
        (ToMove::TheDay, NoReading::NotReached),
        (ToMove::TheDay, NoReading::AnswerLost),
    ] {
        let named = format!("{to_move:?} {no_reading:?}");
        let (paying, merchant, ids) = Paying::with_something(to_move).await;
        let instance = paying.instance().await;
        let before = paying.requests_that_move_money();
        let inquired = paying.bank.asked(INQUIRE);

        let run = match no_reading {
            NoReading::NotReached | NoReading::AnswerLost => {
                let fault = match no_reading {
                    NoReading::AnswerLost => Fault::AnswerLost,
                    _ => Fault::NotReached,
                };
                paying.ledger.fails(READING, fault, MANY_TIMES);
                let run = paying.run_of(&instance).await;
                paying.ledger.works_again();
                run
            }
            NoReading::TimedOut => {
                let mut locked = paying.batches().money.owner.pool().begin().await.unwrap();
                sqlx::query("LOCK TABLE ledger_line IN ACCESS EXCLUSIVE MODE")
                    .execute(&mut *locked)
                    .await
                    .unwrap();
                let run = paying.run_of(&instance).await;
                locked.rollback().await.unwrap();
                run
            }
        };

        assert_eq!(run, SettlementRun::LedgerUnread, "{named}");
        assert_eq!(paying.requests_that_move_money(), before, "{named}");
        assert_eq!(paying.blocks().await, 0, "{named}");
        assert_eq!(
            paying.bank.asked(INQUIRE) - inquired,
            usize::from(to_move == ToMove::TheBatchOfTheRunBefore),
            "{named}"
        );
        paying.sent_once_to(&[]).await;

        assert_eq!(
            paying.run_of(&instance).await,
            match to_move {
                ToMove::TheBatchOfTheRunBefore => SettlementRun::NothingToPay,
                ToMove::TheDay => SettlementRun::PaidOut,
            },
            "{named}"
        );
        if to_move == ToMove::TheDay {
            paying.batches().post_the_payments().await;
            paying.run_of(&instance).await;
        }
        paying.sent_once_to(&[("1001", NET)]).await;
        paying.pays_out(&instance).await;
        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{named}");
        assert_eq!(paying.kept().await, [moved(&merchant, NET, 1, false)]);
        paying.sent_once_to(&[("1001", NET)]).await;
        paying.books_agree(&instance).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_soon_after_a_reading_that_passed_sends_on_that_reading_and_makes_no_other() {
    let (paying, _, ids) = Paying::with_something(ToMove::TheBatchOfTheRunBefore).await;
    let instance = paying.instance().await;
    let (answered, _) = paying
        .batches()
        .money
        .get("/ledger/reconciliation?freshness=strict")
        .await;
    assert_eq!(answered, StatusCode::OK);
    let readings = paying.readings().await;
    let asked = paying.ledger.asked(READING);

    paying.run_of(&instance).await;

    assert_eq!(paying.ledger.asked(READING), asked + 1);
    assert_eq!(paying.readings().await, readings);
    paying.sent_once_to(&[("1001", NET)]).await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_reads_the_ledger_by_itself_when_every_reading_before_it_is_too_old() {
    for (to_move, age) in [
        (ToMove::TheBatchOfTheRunBefore, OLD_BY_EVERY_CLOCK),
        (
            ToMove::TheBatchOfTheRunBefore,
            OLD_BY_THE_CLOCK_OF_THE_LEDGER_ALONE,
        ),
        (ToMove::TheDay, OLD_BY_EVERY_CLOCK),
        (ToMove::TheDay, OLD_BY_THE_CLOCK_OF_THE_LEDGER_ALONE),
    ] {
        let (paying, _, ids) = Paying::with_something(to_move).await;
        let instance = paying.instance().await;
        paying.every_reading_is_older_by(age).await;
        let readings = paying.readings().await;

        paying.run_of(&instance).await;

        assert_eq!(paying.readings().await, readings + 1, "{to_move:?}");
        if to_move == ToMove::TheDay {
            assert_eq!(paying.requests_that_move_money(), [1, 1, 0]);
            assert_eq!(paying.waits().await, waits("1042", "BATCH_BEING_MADE", NET));
            paying.batches().post_the_payments().await;
            paying.every_reading_is_older_by(age).await;
            paying.run_of(&instance).await;
            assert_eq!(paying.readings().await, readings + 2);
        }
        paying.sent_once_to(&[("1001", NET)]).await;
        paying.pays_out(&instance).await;
        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{to_move:?}");
        paying.sent_once_to(&[("1001", NET)]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_nothing_it_can_send_does_not_read_the_ledger() {
    let paying = Paying::start().await;
    let merchant = paying.merchant("1042", "1001").await;
    let instance = paying.instance().await;
    let reads_nothing = async |named: &str, run: SettlementRun| {
        let (asked, before) = (
            paying.ledger.asked(READING),
            paying.requests_that_move_money(),
        );
        assert_eq!(paying.run_of(&instance).await, run, "{named}");
        assert_eq!(paying.ledger.asked(READING), asked, "{named}");
        assert_eq!(paying.requests_that_move_money(), before, "{named}");
    };
    paying.shows(FRIDAY, TEN).await;
    reads_nothing("nobody is due", SettlementRun::NothingToPay).await;

    paying.shows(THURSDAY, TEN).await;
    let id = paying.pays(&merchant, PRICE).await;
    paying.shows(FRIDAY, TEN).await;

    paying.bank.fails(ACCOUNT, Fault::NotReached, MANY_TIMES);
    for age in ["0 days", OLD_BY_EVERY_CLOCK] {
        paying.every_reading_is_older_by(age).await;
        reads_nothing(
            "the account is not answered",
            SettlementRun::AccountsUnanswered,
        )
        .await;
        assert_eq!(
            paying.waits().await,
            waits(&merchant, "ACCOUNT_NOT_ANSWERED", NET)
        );
    }
    paying.bank.works_again();

    paying.shows(FRIDAY, TEN).await;
    paying.batches().limits(MOST, MOST, NET - 1).await;
    for age in ["0 days", OLD_BY_EVERY_CLOCK] {
        paying.every_reading_is_older_by(age).await;
        reads_nothing("the amount is over the maximum", SettlementRun::PaidOut).await;
        assert_eq!(
            paying.waits().await,
            waits(&merchant, "OVER_THE_MAXIMUM", NET)
        );
    }
    paying.batches().limits(MOST, MOST, MOST).await;

    paying.stops_only(&merchant).await;
    for age in ["0 days", OLD_BY_EVERY_CLOCK] {
        paying.every_reading_is_older_by(age).await;
        reads_nothing("the merchant is stopped", SettlementRun::PaidOut).await;
        assert_eq!(paying.waits().await, waits(&merchant, "BLOCKED", NET));
    }
    paying.batches().lift().await;

    paying.batches().stop().await;
    for age in ["0 days", OLD_BY_EVERY_CLOCK] {
        paying.every_reading_is_older_by(age).await;
        reads_nothing("every merchant is stopped", SettlementRun::PayoutsStopped).await;
    }
    paying.batches().lift().await;

    paying.shows(FRIDAY, TEN).await;
    paying.runs(&instance).await;
    paying.delivered().await;
    reads_nothing("the run only settles", SettlementRun::NothingToPay).await;
    assert_eq!(paying.statuses().await, all(&[id], "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_dropped_while_it_was_made_for_a_reading_too_old_is_made_again_with_nobody_in_between()
 {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.run_of(&instance).await;
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "BATCH_BEING_MADE", NET)
    );
    paying.every_reading_is_older_by(OLD_BY_EVERY_CLOCK).await;
    let (readings, asked) = (paying.readings().await, paying.ledger.asked(READING));

    paying.run_of(&instance).await;
    assert_eq!(paying.ledger.asked(READING), asked);

    paying.batches().post_the_payments().await;
    assert_eq!(
        paying
            .batches()
            .total("SELECT count(*) FROM payout_batch_draft WHERE dropped_because IS NOT NULL")
            .await,
        1
    );
    paying.run_of(&instance).await;
    assert_eq!(paying.readings().await, readings + 1);
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_over_its_maximum_asks_for_no_reading_however_old_the_last_one_is_and_is_paid_after_a_raise()
 {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.batches().limits(MOST, MOST, NET - 1).await;
    paying.every_reading_is_older_by(OLD_BY_EVERY_CLOCK).await;
    let (readings, before) = (paying.readings().await, paying.requests_that_move_money());

    for _ in 0..3 {
        assert_eq!(paying.run_of(&instance).await, SettlementRun::PaidOut);
        assert_eq!(paying.readings().await, readings);
        assert_eq!(paying.requests_that_move_money(), before);
        assert_eq!(
            paying.waits().await,
            waits(&merchant, "OVER_THE_MAXIMUM", NET)
        );
    }
    paying.batches().limits(MOST, MOST, NET).await;
    paying.run_of(&instance).await;
    assert_eq!(paying.readings().await, readings + 1);
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_a_stop_holds_is_asked_about_without_a_reading_and_leaves_after_the_lift() {
    let (paying, merchant, ids) = Paying::with_something(ToMove::TheBatchOfTheRunBefore).await;
    let instance = paying.instance().await;
    for of_every_merchant in [true, false] {
        if of_every_merchant {
            paying.batches().stop().await;
        } else {
            paying.stops_only(&merchant).await;
        }
        let (asked, inquired) = (paying.ledger.asked(READING), paying.bank.asked(INQUIRE));
        paying.run_of(&instance).await;
        assert_eq!(paying.ledger.asked(READING), asked);
        assert_eq!(paying.bank.asked(PREPARE), 0);
        assert_eq!(paying.bank.asked(INQUIRE), inquired + 1);
        paying.batches().lift().await;
    }
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_and_a_merchant_that_wait_for_a_person_are_followed_without_a_reading() {
    let (paying, merchant, _) = paid_to("100-1-processing", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    let batch = the_held_batch_of(&paying).await;
    let asked = reqwest::Client::new()
        .post(format!(
            "{}/banking/payout-batches/{}/cancel-requests",
            paying.joined.console_of_banking().await,
            batch["batchId"].as_str().unwrap()
        ))
        .header("x-jaypay-staff", "ops-1")
        .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank never proved it"}))
        .send()
        .await
        .unwrap();
    assert_eq!(asked.status(), StatusCode::CREATED);
    paying.delivered().await;
    paying.pays(&merchant, PRICE).await;
    paying.shows(MONDAY, TEN).await;
    let (asked, before, inquired) = (
        paying.ledger.asked(READING),
        paying.requests_that_move_money(),
        paying.bank.asked(INQUIRE),
    );

    assert_eq!(paying.run_of(&instance).await, SettlementRun::PaidOut);

    assert_eq!(paying.waits().await, waits(&merchant, "OPEN_BATCH", NET));
    assert_eq!(paying.ledger.asked(READING), asked);
    assert_eq!(paying.requests_that_move_money(), before);
    assert_eq!(paying.bank.asked(INQUIRE), inquired + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_reads_the_ledger_once_and_then_the_control_before_anything_that_moves_money() {
    let (paying, _, _) = Paying::with_something(ToMove::TheBatchOfTheRunBefore).await;
    paying.shows(THURSDAY, TEN).await;
    for (other, account) in [("1043", "1002"), ("1044", "1003")] {
        let other = paying.merchant(other, account).await;
        paying.pays(&other, PRICE).await;
    }
    paying.shows(FRIDAY, TEN).await;
    let instance = paying.instance().await;
    paying
        .every_reading_is_older_by(TOO_OLD_TO_SHARE_AND_YOUNG_ENOUGH_TO_PROVE)
        .await;
    let readings = paying.readings().await;
    paying.ledger.answers_since_the_last_look();
    paying.bank.answers_since_the_last_look();

    assert_eq!(paying.run_of(&instance).await, SettlementRun::PaidOut);

    assert_eq!(paying.readings().await, readings + 1);
    let asked = [
        paying.ledger.answers_since_the_last_look(),
        paying.bank.answers_since_the_last_look(),
    ]
    .concat();
    let of = |paths: &[&str]| -> Vec<Answered> {
        asked
            .iter()
            .filter(|answered| paths.contains(&answered.path.as_str()))
            .cloned()
            .collect()
    };
    let moves = of(&[RECORD, MAKE, PREPARE]);
    assert_eq!(moves.len(), 5);
    let first: Instant = moves.iter().map(|answered| answered.asked).min().unwrap();
    let read = of(&[READING]);
    assert_eq!(read.len(), 1);
    let read_by = read[0].asked + read[0].took;
    assert!(read_by <= first);
    assert!(
        of(&[CONTROL])
            .iter()
            .any(|control| read_by <= control.asked && control.asked + control.took <= first)
    );
    paying.sent_once_to(&[("1001", NET)]).await;
    paying.pays_out(&instance).await;
    paying
        .sent_once_to(&[("1001", NET), ("1002", NET), ("1003", NET)])
        .await;
    assert_eq!(paying.kept().await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_run_at_once_read_at_most_once_each_and_send_once() {
    let (paying, _, ids) = Paying::with_something(ToMove::TheBatchOfTheRunBefore).await;
    paying.every_reading_is_older_by(OLD_BY_EVERY_CLOCK).await;
    let instances = [paying.instance().await, paying.instance().await];
    let readings = paying.readings().await;

    let mut together = JoinSet::new();
    for instance in &instances {
        let settlement = instance.settlement.clone();
        together.spawn(async move {
            settlement
                .pay_merchants_by_batch(&business_zone(), &Unleased)
                .await
                .unwrap()
        });
    }
    together.join_all().await;

    let read = paying.readings().await - readings;
    assert!((1..=2).contains(&read), "{read}");
    paying.sent_once_to(&[("1001", NET)]).await;
    paying.pays_out(&instances[0]).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}
