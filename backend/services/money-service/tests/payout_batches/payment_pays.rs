use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use banking_service::{adapter::bank::PretendBank, application::Bank};
use money_service::domain::payout_batch::MOST_PAYMENTS_OF_A_RECORDING;
use payment_service::{
    Policy,
    adapter::batch_payouts::{JOB, Pace},
    application::{HeldRun, SettlementRun, StoreFailed},
    failpoints::{
        BATCH_AFTER_LINKED_PAGE, BATCH_AFTER_QUOTE, BATCH_AFTER_SETTLED_PAGE, BATCH_BEFORE_MAKE,
        OF_A_BATCH,
    },
};
use reqwest::StatusCode;
use serde_json::json;
use time::{Month, Time, macros::time};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::paying::{A_BATCH, FRIDAY, Fault, Instance, MONDAY, MOST, Paying, TEN, TUESDAY, day};
use crate::support::business_zone;

const NET: i64 = 9_700;
const PRICE: i64 = 10_000;
const RECORD: &str = "/ledger/payout-batches/payouts";
const READINESS: &str = "/ledger/payout-batches/readiness";
const MAKE: &str = "/ledger/payout-batches";
const PREPARE: &str = "/banking/payout-batches/prepare";
const ACCOUNT_OF_JAYPAY: &str = "123-333-9999";
const BEFORE_THE_BATCH: usize = 8;
const NINE: Time = time!(9:00);

struct Unleased;

impl HeldRun for Unleased {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        Ok(true)
    }

    fn recorded_payouts(&self, _: usize) {}
}

fn all(ids: &[i64], status: &str) -> Vec<(i64, String)> {
    ids.iter().map(|id| (*id, status.to_owned())).collect()
}

fn moved(merchant: &str, amount: i64, payments: i64, returned: bool) -> Kept {
    ended(merchant, amount, payments, "MOVED", returned)
}

const MANY: i64 = 1_000 * PRICE;

type Kept = (String, i64, i64, Option<String>, bool, bool);

fn ended(merchant: &str, amount: i64, payments: i64, outcome: &str, returned: bool) -> Kept {
    let outcome = Some(outcome.to_owned());
    (
        merchant.to_owned(),
        amount,
        payments,
        outcome,
        true,
        returned,
    )
}

fn waits(merchant: &str, reason: &str, amount: i64) -> Vec<(String, String, i64)> {
    vec![(merchant.to_owned(), reason.to_owned(), amount)]
}

async fn paid_to(account: &str, prices: &[i64]) -> (Paying, String, Vec<i64>) {
    let paying = Paying::start().await;
    let merchant = paying.merchant("1042", account).await;
    let mut ids = Vec::new();
    for price in prices {
        ids.push(paying.pays(&merchant, *price).await);
    }
    paying.shows(FRIDAY, TEN).await;
    (paying, merchant, ids)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_is_paid_once_for_the_payments_of_the_day_before() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, 2 * PRICE, 3 * PRICE]).await;
    let instance = paying.instance().await;

    assert_eq!(paying.runs(&instance).await, SettlementRun::PaidOut);
    assert_eq!(
        paying.kept().await,
        [(merchant.clone(), 6 * NET, 3, None, true, false)]
    );
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    for payment in paying.shown_to(&merchant).await {
        assert_eq!(payment["unpaidReason"], "PAYOUT_UNCONFIRMED", "{payment}");
    }
    paying.sent_once_to(&[("1001", 6 * NET)]).await;
    paying.books_agree(&instance).await;

    paying.delivered().await;
    assert_eq!(paying.runs(&instance).await, SettlementRun::NothingToPay);
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.kept().await, [moved(&merchant, 6 * NET, 3, false)]);
    paying.runs(&instance).await;
    paying.sent_once_to(&[("1001", 6 * NET)]).await;
    assert_eq!(paying.entries_named("confirmed:payout:").await, 3);
    assert_eq!(paying.waits().await, []);
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_passes_over_a_batch_that_is_being_made_and_the_next_one_sends_it() {
    let paying = Paying::start().await;
    let (one, other) = (
        paying.merchant("1042", "1001").await,
        paying.merchant("1043", "1002").await,
    );
    let ids = [
        paying.pays(&one, PRICE).await,
        paying.pays(&other, PRICE).await,
        paying.pays(&other, PRICE).await,
    ];
    paying.shows(FRIDAY, TEN).await;
    let instance = paying.instance().await;
    let being_made = [
        waits(&one, "BATCH_BEING_MADE", NET),
        waits(&other, "BATCH_BEING_MADE", 2 * NET),
    ]
    .concat();
    let mut since = Vec::new();

    for _ in 0..2 {
        assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);
        assert_eq!(paying.waits().await, being_made);
        since.push(
            paying
                .count("SELECT sum(extract(epoch FROM since) * 1000000)::bigint FROM payout_batch_wait")
                .await,
        );
        assert_eq!(paying.kept().await, []);
        paying.sent_once_to(&[]).await;
    }
    assert_eq!(since[0], since[1]);
    assert_eq!(
        paying
            .count("SELECT count(*) FROM scheduled_job_run WHERE result = 'FAILED'")
            .await,
        0
    );
    assert_eq!(paying.ledger.asked(MAKE), 2);
    paying.books_agree(&instance).await;

    paying.batches().post_the_payments().await;
    assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);
    assert_eq!(paying.waits().await, []);
    paying
        .sent_once_to(&[("1001", NET), ("1002", 2 * NET)])
        .await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_of_a_draft_the_day_passed_or_a_stop_dropped_leave_in_the_next_batch() {
    for (stopped, sent_on) in [(false, MONDAY), (true, FRIDAY)] {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE; 3]).await;
        let instance = paying.instance().await;
        paying.runs_once(&instance).await;
        if stopped {
            paying.batches().stop().await;
        } else {
            paying.shows(MONDAY, TEN).await;
        }

        paying.batches().post_the_payments().await;

        let dropped: Vec<(String, bool)> = sqlx::query_as(
            "SELECT dropped_because, emptied_at IS NOT NULL FROM payout_batch_draft",
        )
        .fetch_all(paying.batches().money.database.pool())
        .await
        .unwrap();
        let because = if stopped { "BLOCKED" } else { "DAY_PASSED" };
        assert_eq!(dropped, [(because.to_owned(), true)]);
        paying.sent_once_to(&[]).await;
        assert_eq!(paying.kept().await, []);
        if stopped {
            paying.batches().lift().await;
        }
        paying.pays_out(&instance).await;

        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{because}");
        assert_eq!(paying.kept().await, [moved(&merchant, 3 * NET, 3, false)]);
        let day: time::Date = sqlx::query_scalar("SELECT payout_day FROM payout_batch")
            .fetch_one(paying.pay.pool())
            .await
            .unwrap();
        assert_eq!(day, sent_on);
        paying.sent_once_to(&[("1001", 3 * NET)]).await;
        assert_eq!(paying.waits().await, []);
        paying.books_agree(&instance).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_that_stopped_keeps_only_its_merchant_waiting_and_says_why() {
    let paying = Paying::start().await;
    let (stopped, other) = (
        paying.merchant("1042", "1001").await,
        paying.merchant("1043", "1002").await,
    );
    let ids = [
        paying.pays(&stopped, PRICE).await,
        paying.pays(&other, PRICE).await,
    ];
    paying.shows(FRIDAY, TEN).await;
    let instance = paying.instance().await;
    paying.runs_once(&instance).await;
    paying
        .batches()
        .money
        .execute(&format!(
            "UPDATE ledger_command SET fingerprint = 'another' \
             WHERE scope = 'PAYOUT' AND business_id = '{}'",
            ids[0]
        ))
        .await;
    paying.batches().post_the_payments().await;

    for _ in 0..2 {
        assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);
        assert_eq!(paying.waits().await, waits(&stopped, "DRAFT_STOPPED", NET));
    }

    paying.sent_once_to(&[("1002", NET)]).await;
    assert_eq!(paying.kept().await, [(other, NET, 1, None, true, false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_confirmations_stopped_settles_only_once_a_recheck_passed_every_payment() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, 2 * PRICE, 3 * PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    let spoils = async |by: i64| {
        paying
            .batches()
            .money
            .execute(&format!(
                "UPDATE payout_obligation SET control_revision = control_revision + {by} WHERE payment_id = {}",
                ids[1]
            ))
            .await;
    };
    spoils(1_000_000).await;
    paying.delivered().await;
    let batch: Uuid = sqlx::query_scalar("SELECT batch_id FROM payout_batch")
        .fetch_one(paying.pay.pool())
        .await
        .unwrap();
    let batch = json!({"batchId": batch.to_string()});
    let settles_nothing = async || {
        paying.runs_once(&instance).await;
        assert_eq!(paying.statuses().await, all(&ids, "PAID"));
        assert_eq!(linked_and_settled(&paying).await, (3, 0));
    };
    settles_nothing().await;

    spoils(-1_000_000).await;
    paying.batches().checks_again(&batch, "again-1").await;
    settles_nothing().await;
    paying.batches().post_the_payments().await;

    paying.runs_once(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.kept().await, [moved(&merchant, 6 * NET, 3, false)]);
    paying.sent_once_to(&[("1001", 6 * NET)]).await;
    assert_eq!(paying.entries_named("confirmed:payout:").await, 3);
    paying.books_agree(&instance).await;
}

async fn a_run_dies_at_each_of(points: &[&'static str]) {
    for point in points {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE; 5]).await;
        assert!(paying.dies_at(point).await, "no run reached {point}");
        let instance = paying.instance().await;
        paying.books_agree(&instance).await;
        paying.pays_out(&instance).await;

        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{point}");
        assert_eq!(
            paying.kept().await,
            [moved(&merchant, 5 * NET, 5, false)],
            "{point}"
        );
        paying.sent_once_to(&[("1001", 5 * NET)]).await;
        assert_eq!(paying.entries_named("confirmed:payout:").await, 5);
        paying.books_agree(&instance).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_before_its_batch_is_made_is_finished_by_the_next() {
    a_run_dies_at_each_of(&OF_A_BATCH[..BEFORE_THE_BATCH]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_dies_after_its_batch_is_made_is_finished_by_the_next() {
    a_run_dies_at_each_of(&OF_A_BATCH[BEFORE_THE_BATCH..]).await;
}

fn query_of_the_runbook(naming: &str) -> String {
    let runbook = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../docs/runbooks/payout-sender-cutover.md"
    ))
    .unwrap();
    runbook
        .split("```sql\n")
        .filter_map(|block| block.split_once("```"))
        .map(|(query, _)| query)
        .find(|query| query.contains(naming))
        .unwrap()
        .trim()
        .trim_end_matches(';')
        .to_owned()
}

async fn how_far(paying: &Paying) -> Vec<(i64, i64, i64, i64, i64)> {
    sqlx::query_as(sqlx::AssertSqlSafe(query_of_the_runbook("to_be_quoted")))
        .fetch_all(paying.pay.pool())
        .await
        .unwrap()
}

async fn linked_and_settled(paying: &Paying) -> (i64, i64) {
    sqlx::query_as("SELECT linked_payments, settled_payments FROM payout_batch")
        .fetch_one(paying.pay.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn how_far_a_merchant_is_can_be_read_after_every_step_a_run_died_in() {
    let (paying, merchant, _) = paid_to("1001", &[PRICE; 5]).await;
    let merchant: i64 = merchant.parse().unwrap();
    assert_eq!(how_far(&paying).await, [(merchant, 5, 0, 0, 0)]);
    assert!(paying.dies_at(BATCH_AFTER_QUOTE).await);
    assert_eq!(how_far(&paying).await, [(merchant, 3, 2, 0, 0)]);
    assert!(paying.dies_at(BATCH_BEFORE_MAKE).await);
    assert_eq!(how_far(&paying).await, [(merchant, 0, 0, 5, 0)]);
    assert!(paying.dies_at(BATCH_AFTER_LINKED_PAGE).await);
    assert_eq!(linked_and_settled(&paying).await, (2, 0));
    assert!(paying.dies_at(BATCH_AFTER_SETTLED_PAGE).await);
    assert_eq!(how_far(&paying).await, []);
    assert_eq!(linked_and_settled(&paying).await, (5, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_both_believe_they_hold_the_run_pay_each_merchant_once() {
    let paying = Paying::start().await;
    let mut ids = Vec::new();
    for (merchant, account) in [("1042", "1001"), ("1043", "1002"), ("1044", "1003")] {
        let merchant = paying.merchant(merchant, account).await;
        for _ in 0..7 {
            ids.push(paying.pays(&merchant, PRICE).await);
        }
    }
    paying.shows(FRIDAY, TEN).await;
    let instances = [
        paying.instance().await,
        paying.instance().await,
        paying.instance().await,
    ];
    for _ in 0..3 {
        let mut together = JoinSet::new();
        for instance in &instances {
            let payments = instance.payments.clone();
            together.spawn(async move {
                payments
                    .pay_merchants_by_batch(&business_zone(), &Unleased)
                    .await
                    .unwrap()
            });
        }
        together.join_all().await;
        paying.delivered().await;
    }
    paying.pays_out(&instances[0]).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying
        .sent_once_to(&[("1001", 7 * NET), ("1002", 7 * NET), ("1003", 7 * NET)])
        .await;
    assert_eq!(paying.entries_named("confirmed:payout:").await, 21);
    paying.books_agree(&instances[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_two_instances_takes_the_run_of_a_slot() {
    let (paying, _, ids) = paid_to("1001", &[PRICE]).await;
    let (one, other) = (paying.instance().await, paying.instance().await);
    paying.begins().await;

    let (first, second) = tokio::join!(one.payouts.turn(), other.payouts.turn());

    let ran = [first.unwrap(), second.unwrap()];
    assert_eq!(ran.iter().flatten().count(), 1, "{ran:?}");
    paying.delivered().await;
    paying.pays_out(&other).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_lost_is_asked_for_again_and_nothing_is_sent_twice() {
    for (path, fault, waiting) in [
        (READINESS, Fault::NotReached, Some("LEDGER_NOT_ANSWERED")),
        (RECORD, Fault::NotReached, Some("PAYOUTS_NOT_RECORDED")),
        (RECORD, Fault::AnswerLost, Some("PAYOUTS_NOT_RECORDED")),
        (MAKE, Fault::NotReached, Some("LEDGER_NOT_ANSWERED")),
        (MAKE, Fault::AnswerLost, Some("LEDGER_NOT_ANSWERED")),
        (A_BATCH, Fault::NotReached, None),
        (PREPARE, Fault::NotReached, None),
        (PREPARE, Fault::AnswerLost, None),
    ] {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
        let instance = paying.instance().await;
        let line = if path == PREPARE {
            &paying.bank
        } else {
            &paying.ledger
        };
        line.fails(path, fault, 50);

        paying.runs(&instance).await;

        let expected = waiting.map_or(Vec::new(), |reason| waits(&merchant, reason, 2 * NET));
        assert_eq!(paying.waits().await, expected, "{path} {fault:?}");
        assert_eq!(paying.statuses().await, all(&ids, "PAID"));
        assert!(line.asked(path) > 0, "{path}");
        line.works_again();
        paying.runs(&instance).await;
        paying.pays_out(&instance).await;
        assert_eq!(
            paying.statuses().await,
            all(&ids, "SETTLED"),
            "{path} {fault:?}"
        );
        paying.sent_once_to(&[("1001", 2 * NET)]).await;
        assert_eq!(paying.waits().await, []);
        paying.books_agree(&instance).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payouts_of_a_day_leave_from_nine_on_a_banking_day_and_hold_what_was_paid_before_midnight()
 {
    let paying = Paying::start().await;
    let merchant = paying.merchant("1042", "1001").await;
    let last = paying.pays(&merchant, PRICE).await;
    let first_of_the_next = paying.pays(&merchant, PRICE).await;
    paying
        .in_payment(&format!(
            "UPDATE payment SET approved_at = '2027-01-15T00:00:00+09:00'::timestamptz \
               - CASE WHEN payment_id = {last} THEN interval '1 microsecond' ELSE interval '0' END"
        ))
        .await;
    let instance = paying.instance().await;
    paying.shows(FRIDAY, time!(8:59:30)).await;
    assert_eq!(paying.runs(&instance).await, SettlementRun::NotAPayoutTime);
    assert_eq!(paying.ledger.asked(READINESS), 0);

    paying.shows(FRIDAY, NINE).await;
    paying.pays_out(&instance).await;
    assert_eq!(
        paying.statuses().await,
        [
            (last, "SETTLED".to_owned()),
            (first_of_the_next, "PAID".to_owned())
        ]
    );

    for (closed, at) in [
        (day(Month::January, 16), TEN),
        (day(Month::January, 17), TEN),
        (day(Month::February, 8), TEN),
        (day(Month::February, 9), TEN),
        (day(Month::February, 10), time!(0:00)),
    ] {
        paying.shows(closed, at).await;
        assert_eq!(
            paying.runs(&instance).await,
            SettlementRun::NotAPayoutTime,
            "{closed} {at}"
        );
    }
    paying.sent_once_to(&[("1001", NET)]).await;
    paying.shows(day(Month::February, 10), NINE).await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.waits().await, []);
    paying.sent_once_to(&[("1001", NET), ("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_year_without_its_holidays_holds_the_payouts_back_and_says_since_when() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    let first = time::Date::from_calendar_date(2028, Month::January, 3).unwrap();
    paying.shows(first, TEN).await;
    let mut since = Vec::new();
    for _ in 0..2 {
        assert_eq!(
            paying.runs(&instance).await,
            SettlementRun::HolidaysNotListed
        );
        assert_eq!(
            paying.waits().await,
            waits(&merchant, "HOLIDAYS_NOT_LISTED", NET)
        );
        since.push(
            paying
                .count("SELECT extract(epoch FROM since)::bigint FROM payout_batch_wait")
                .await,
        );
        paying.shows(first.next_day().unwrap(), TEN).await;
    }
    assert_eq!(since[0], since[1]);
    assert_eq!(paying.ledger.asked(RECORD), 0);
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_year_without_its_holidays_still_reads_the_outcome_of_a_batch_that_was_sent() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    let unlisted = time::Date::from_calendar_date(2028, Month::January, 3).unwrap();
    paying.shows(unlisted, TEN).await;

    paying.runs(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.kept().await, [moved(&merchant, NET, 1, false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_of_a_refused_batch_leave_in_the_next_one_to_a_new_account() {
    let (paying, merchant, ids) = paid_to("100-1-refused", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    let refused = ended(&merchant, 2 * NET, 2, "REFUSED", false);
    assert_eq!(paying.kept().await, std::slice::from_ref(&refused));
    paying.books_agree(&instance).await;
    assert_eq!(paying.runs(&instance).await, SettlementRun::NothingToPay);

    paying.joined.register(&merchant, "1002").await;
    paying.shows(MONDAY, TEN).await;
    paying.pays_out(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(
        paying.kept().await,
        [refused, moved(&merchant, 2 * NET, 2, false)]
    );
    assert_eq!(paying.entries_named("payout:").await, 2);
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_of_a_cancelled_batch_leave_in_the_next_one() {
    let (paying, merchant, ids) = paid_to("100-1-processing", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    assert_eq!(
        paying.kept().await,
        [(merchant.clone(), NET, 1, None, true, false)]
    );
    let key: String = sqlx::query_scalar("SELECT 'payout-batch-' || batch_id FROM payout_batch")
        .fetch_one(paying.pay.pool())
        .await
        .unwrap();
    PretendBank::new(paying.joined.bank.clone(), business_zone())
        .cancel(&key)
        .await
        .unwrap();
    paying.pays_out(&instance).await;
    let cancelled = ended(&merchant, NET, 1, "CANCELLED", false);
    assert_eq!(paying.kept().await, std::slice::from_ref(&cancelled));
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));

    paying.joined.register(&merchant, "1002").await;
    paying.shows(MONDAY, TEN).await;
    paying.pays_out(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(
        paying.kept().await,
        [cancelled, moved(&merchant, NET, 1, false)]
    );
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_the_account_before_is_not_sent_and_its_payments_leave_to_the_next_one() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.batches().limits(1, MANY, MANY).await;
    paying.runs(&instance).await;
    assert_eq!(
        paying.kept().await,
        [(merchant.clone(), 2 * NET, 2, None, true, false)]
    );
    paying.sent_once_to(&[]).await;
    paying.joined.register(&merchant, "1002").await;
    paying.batches().limits(MANY, MANY, MANY).await;

    paying.pays_out(&instance).await;

    let not_sent = ended(&merchant, 2 * NET, 2, "NOT_SENT", false);
    assert_eq!(paying.kept().await, std::slice::from_ref(&not_sent));
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    paying.sent_once_to(&[]).await;
    paying.books_agree(&instance).await;

    paying.shows(MONDAY, TEN).await;
    paying.pays_out(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(
        paying.kept().await,
        [not_sent, moved(&merchant, 2 * NET, 2, false)]
    );
    paying.sent_once_to(&[("1002", 2 * NET)]).await;
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_whose_day_passed_is_not_sent_and_its_payments_leave_with_the_later_ones() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.batches().limits(1, MANY, MANY).await;
    paying.runs(&instance).await;
    paying.shows(MONDAY, TEN).await;
    paying.batches().limits(MANY, MANY, MANY).await;

    paying.pays_out(&instance).await;
    paying.shows(TUESDAY, TEN).await;
    paying.pays_out(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(
        paying.kept().await,
        [
            ended(&merchant, 2 * NET, 2, "NOT_SENT", false),
            moved(&merchant, 2 * NET, 2, false)
        ]
    );
    paying.sent_once_to(&[("1001", 2 * NET)]).await;
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_that_was_returned_after_it_was_settled_reads_as_returned_and_waits() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    assert_eq!(
        paying.shown_to(&merchant).await[0]["payoutReturned"],
        json!(null)
    );
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    paying.runs(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    is_returned_and_waits_for_its_statement(&paying, &instance, &merchant, 2).await;
}

async fn is_returned_and_waits_for_its_statement(
    paying: &Paying,
    instance: &Instance,
    merchant: &str,
    payments: i64,
) {
    let returned = [moved(merchant, payments * NET, payments, true)];
    let statuses = paying.statuses().await;
    assert_eq!(paying.kept().await, returned);
    for shown in paying.shown_to(merchant).await {
        assert_eq!(shown["payoutReturned"], true, "{shown}");
    }
    paying.books_agree(instance).await;
    paying.shows(MONDAY, TEN).await;
    paying.batches().post_the_payments().await;
    waits_for(paying, instance, "RETURN_NOT_ON_THE_STATEMENT").await;
    assert_eq!(paying.kept().await, returned);
    assert_eq!(paying.statuses().await, statuses);
    let amount = payments * NET;
    paying
        .sent_once_to(&[("1001", amount), (ACCOUNT_OF_JAYPAY, amount)])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_payments_of_a_batch_that_moved_stay_paid_until_the_ledger_confirmed_each() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE; 3]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.told_to_the_ledger().await;

    for _ in 0..2 {
        paying.runs(&instance).await;
        assert_eq!(paying.statuses().await, all(&ids, "PAID"));
        assert_eq!(paying.kept().await, [moved(&merchant, 3 * NET, 3, false)]);
        paying.books_agree(&instance).await;
    }

    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_payment_is_settled_when_the_batch_was_returned_before_its_payments_were_confirmed() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.told_to_the_ledger().await;
    paying.the_bank_returns(2 * NET).await;
    paying.told_to_the_ledger().await;
    paying.runs(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));

    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    is_returned_and_waits_for_its_statement(&paying, &instance, &merchant, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_payment_is_settled_when_the_batch_was_returned_before_a_run_settled_one() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    paying.runs(&instance).await;

    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    is_returned_and_waits_for_its_statement(&paying, &instance, &merchant, 2).await;
}

struct ReturnedOnceTwoAreSettled<'a> {
    paying: &'a Paying,
    amount: i64,
}

impl HeldRun for ReturnedOnceTwoAreSettled<'_> {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        let settled = "SELECT count(*) FROM payment WHERE payment_status = 'SETTLED'";
        if self.paying.count(settled).await == 2 {
            self.paying.the_bank_returns(self.amount).await;
            self.paying.delivered().await;
        }
        Ok(true)
    }

    fn recorded_payouts(&self, _: usize) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_return_or_a_hold_between_two_pages_leaves_the_payments_after_it_paid() {
    for returned in [true, false] {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE; 5]).await;
        let instance = paying.instance().await;
        paying.runs(&instance).await;
        paying.delivered().await;
        let amount = 5 * NET - i64::from(!returned);
        let between = ReturnedOnceTwoAreSettled {
            paying: &paying,
            amount,
        };

        instance
            .payments
            .pay_merchants_by_batch(&business_zone(), &between)
            .await
            .unwrap();

        let halfway: Vec<_> = [all(&ids[..2], "SETTLED"), all(&ids[2..], "PAID")].concat();
        assert_eq!(paying.statuses().await, halfway, "returned {returned}");
        assert_eq!(linked_and_settled(&paying).await, (5, 2));
        paying.runs(&instance).await;
        assert_eq!(paying.statuses().await, halfway, "returned {returned}");
        if returned {
            is_returned_and_waits_for_its_statement(&paying, &instance, &merchant, 5).await;
        } else {
            assert_eq!(paying.kept().await, [moved(&merchant, 5 * NET, 5, false)]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_payment_of_a_held_batch_is_settled_and_none_is_in_a_later_batch() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    paying.the_bank_returns(2 * NET - 1).await;
    paying.delivered().await;
    let next = paying.pays(&merchant, PRICE).await;
    let paid = [ids, vec![next]].concat();
    for day in [FRIDAY, MONDAY] {
        paying.shows(day, TEN).await;
        paying.runs(&instance).await;
        assert_eq!(paying.statuses().await, all(&paid, "PAID"));
        assert_eq!(paying.kept().await, [moved(&merchant, 2 * NET, 2, false)]);
    }
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "HELD_BY_EVIDENCE", NET)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_the_bank_never_proves_is_cancelled_at_the_bank_closed_by_two_people_and_paid_next()
 {
    let (paying, merchant, ids) = paid_to("100-1-processing", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    let open = [(merchant.clone(), NET, 1, None, true, false)];
    assert_eq!(paying.kept().await, open);
    let held = the_held_batch_of(&paying).await;
    let batches = paying.batches();
    let cancel_requests = format!(
        "{}/banking/payout-batches/{}/cancel-requests",
        paying.joined.console_of_banking().await,
        held["batchId"].as_str().unwrap()
    );

    let asked = reqwest::Client::new()
        .post(&cancel_requests)
        .header("x-jaypay-staff", "ops-1")
        .json(&json!({"reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE", "reason": "The bank never proved it"}))
        .send()
        .await
        .unwrap();

    assert_eq!(asked.status(), StatusCode::CREATED);
    let asked: serde_json::Value = asked.json().await.unwrap();
    assert_eq!(asked["answer"], "CANCELLED", "{asked}");
    let number = asked["cancelledNumber"].as_str().unwrap().to_owned();
    let paid = [ids, vec![paying.pays(&merchant, PRICE).await]].concat();
    for day in [FRIDAY, MONDAY] {
        paying.shows(day, TEN).await;
        paying.pays_out(&instance).await;
        assert_eq!(paying.kept().await, open);
        assert_eq!(paying.statuses().await, all(&paid, "PAID"));
    }
    assert_eq!(paying.waits().await, waits(&merchant, "OPEN_BATCH", NET));
    assert_eq!(
        json!(batches.ended(&held).await),
        json!([[1, "TOLD_BY_BANKING", null]])
    );
    assert_eq!(
        batches.unmet(&held).await,
        json!(["STATEMENT_NOT_COMPLETE"])
    );
    batches.every_statement_is_taken().await;
    assert_eq!(batches.releasable(&held).await["closesAs"], "CANCELLED");

    batches.releases(&held, "close-1").await;

    let read = batches.read(&held).await;
    assert_eq!(
        json!([read["state"], read["transactionNumber"]]),
        json!(["CANCELLED", number]),
        "{read}"
    );
    paying.joined.register(&merchant, "1002").await;
    paying.pays_out(&instance).await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&paid, "SETTLED"));
    assert_eq!(
        paying.kept().await,
        [
            ended(&merchant, NET, 1, "CANCELLED", false),
            moved(&merchant, 2 * NET, 2, false)
        ]
    );
    assert_eq!(paying.waits().await, []);
    paying
        .sent_once_to(&[("100-1-processing", NET), ("1002", 2 * NET)])
        .await;
    let cancelled: Vec<(String, bool)> = sqlx::query_as(
        "SELECT to_account, cancelled FROM pretend_bank_received_transfer ORDER BY transaction_number",
    )
    .fetch_all(paying.joined.bank.pool())
    .await
    .unwrap();
    assert_eq!(
        cancelled,
        [
            ("100-1-processing".to_owned(), true),
            ("1002".to_owned(), false)
        ]
    );
    paying.books_agree(&instance).await;
}

async fn the_held_batch_of(paying: &Paying) -> serde_json::Value {
    let held: Uuid =
        sqlx::query_scalar("SELECT batch_id FROM payout_batch ORDER BY made_at LIMIT 1")
            .fetch_one(paying.pay.pool())
            .await
            .unwrap();
    json!({"batchId": held.to_string()})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_that_two_people_release_lets_the_batch_settle_and_the_next_batch_pay_once() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    paying
        .the_bank_corrects_what_it_booked_for_the_batches()
        .await;
    paying.delivered().await;
    let next = paying.pays(&merchant, PRICE).await;
    for day in [FRIDAY, MONDAY] {
        paying.shows(day, TEN).await;
        paying.runs(&instance).await;
    }
    assert_eq!(
        paying.statuses().await,
        all(&[ids.clone(), vec![next]].concat(), "PAID")
    );
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "HELD_BY_EVIDENCE", NET)
    );
    let held = the_held_batch_of(&paying).await;
    let batches = paying.batches();
    batches.movement_matches_a_line(&held).await;

    batches.releases(&held, "release-1").await;

    paying.sent_once_to(&[("1001", 2 * NET)]).await;
    paying.pays_out(&instance).await;
    assert_eq!(
        paying.statuses().await,
        all(&[ids, vec![next]].concat(), "SETTLED")
    );
    assert_eq!(paying.waits().await, []);
    paying
        .sent_once_to(&[("1001", 2 * NET), ("1001", NET)])
        .await;

    paying.the_bank_returns(2 * NET - 1).await;
    paying.delivered().await;
    paying.delivered().await;

    assert_eq!(
        json!(batches.ended(&held).await),
        json!([
            [1, "TOLD_BY_BANKING", "RELEASED"],
            [2, "TOLD_BY_BANKING", null]
        ])
    );
    assert_eq!(batches.unmet(&held).await, json!(["RETURN_NOT_PROVEN"]));
    paying.pays(&merchant, PRICE).await;
    paying.shows(TUESDAY, TEN).await;
    paying.runs(&instance).await;
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "HELD_BY_EVIDENCE", NET)
    );
    paying
        .sent_once_to(&[
            ("1001", 2 * NET),
            ("1001", NET),
            (ACCOUNT_OF_JAYPAY, 2 * NET - 1),
        ])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn money_that_comes_back_again_after_the_ledger_booked_the_return_keeps_the_batch_held() {
    let (paying, _, _) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    let held = the_held_batch_of(&paying).await;
    let batches = paying.batches();
    let returned = "SELECT count(*) FROM payout_batch_evidence WHERE kind = 'RETURN'";
    assert_eq!(batches.total(returned).await, 1);
    batches.movement_matches_a_line(&held).await;
    let id = held["batchId"].as_str().unwrap();
    batches
        .matches_a_line(&format!("returned-payout-batch-{id}"), 2)
        .await;

    paying.the_bank_returns_again(2 * NET).await;
    paying.delivered().await;
    paying.delivered().await;

    assert_eq!(batches.total(returned).await, 1);
    assert_eq!(
        json!(batches.ended(&held).await),
        json!([[1, "TOLD_BY_BANKING", null]])
    );
    assert_eq!(batches.unmet(&held).await, json!(["RETURN_NOT_PROVEN"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_which_a_part_came_back_is_not_released_and_none_of_it_is_settled() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.delivered().await;
    paying.the_bank_returns(2 * NET - 1).await;
    paying.delivered().await;
    paying.delivered().await;
    let held = the_held_batch_of(&paying).await;
    let batches = paying.batches();
    batches.movement_matches_a_line(&held).await;

    assert_eq!(batches.unmet(&held).await, json!(["RETURN_NOT_PROVEN"]));

    let next = paying.pays(&merchant, PRICE).await;
    for day in [FRIDAY, MONDAY] {
        paying.shows(day, TEN).await;
        paying.runs(&instance).await;
    }
    assert_eq!(
        paying.statuses().await,
        all(&[ids, vec![next]].concat(), "PAID")
    );
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "HELD_BY_EVIDENCE", NET)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_waits_for_the_batch_whose_payments_the_ledger_did_not_confirm_yet() {
    let (paying, merchant, _) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.told_to_the_ledger().await;
    paying.pays(&merchant, PRICE).await;
    paying.shows(MONDAY, TEN).await;
    paying.runs(&instance).await;

    assert_eq!(
        paying.waits().await,
        waits(&merchant, "LAST_BATCH_UNFINISHED", NET)
    );
    let batch: Uuid = sqlx::query_scalar("SELECT batch_id FROM payout_batch")
        .fetch_one(paying.pay.pool())
        .await
        .unwrap();
    assert_eq!(paying.waits_for_the_batch().await, Some(batch));

    paying.delivered().await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.waits().await, []);
    paying.sent_once_to(&[("1001", NET), ("1001", NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_bank_returned_in_part_keeps_the_next_payouts_of_its_merchant_waiting() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    let next = paying.pays(&merchant, PRICE).await;
    paying.the_bank_returns(NET - 1).await;
    paying.delivered().await;
    paying.shows(MONDAY, TEN).await;
    paying.runs(&instance).await;

    assert_eq!(
        paying.statuses().await,
        [(ids[0], "SETTLED".to_owned()), (next, "PAID".to_owned())]
    );
    assert_eq!(paying.kept().await, [moved(&merchant, NET, 1, false)]);
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "HELD_BY_EVIDENCE", NET)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_that_an_offset_takes_whole_is_settled_without_a_transfer() {
    let (paying, merchant, first) = paid_to("1001", &[PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    let taken = paying.pays(&merchant, PRICE).await;
    let sent = paying.pays(&merchant, PRICE).await;
    paying.refunded(first[0], PRICE).await;
    paying.shows(MONDAY, TEN).await;

    paying.runs(&instance).await;
    assert_eq!(
        paying.statuses().await[1..],
        [(taken, "SETTLED".to_owned()), (sent, "PAID".to_owned())]
    );
    paying.pays_out(&instance).await;

    assert_eq!(paying.kept().await[1].1, NET);
    assert_eq!(paying.kept().await[1].2, 1);
    assert_eq!(paying.statuses().await[2], (sent, "SETTLED".to_owned()));
    paying.sent_once_to(&[("1001", NET), ("1001", NET)]).await;
    paying.books_agree(&instance).await;
}

async fn records_alone(paying: &Paying, merchant: &str, payment: i64) {
    let payout = json!({
        "paymentId": payment.to_string(), "debitRequestId": format!("payment-{payment}-decrease"),
        "merchantId": merchant, "amount": NET, "fee": PRICE - NET, "offset": 0
    });
    let (status, answer) = paying
        .batches()
        .money
        .post_json("/ledger/payouts", &payout.to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_payout_of_a_hundred_that_the_ledger_refuses_is_held_and_the_others_leave() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE; 100]).await;
    let refused = ids[41];
    records_alone(&paying, &merchant, refused).await;
    let instance = paying.instance_of(true, 1_000, Pace::default()).await;

    assert_eq!(paying.runs_once(&instance).await, SettlementRun::PaidOut);

    assert_eq!(paying.ledger.asked(RECORD), 1);
    let held: Vec<(i64, String, bool)> = sqlx::query_as(
        "SELECT payment_id, settlement_hold, payout_posted_at IS NULL FROM payment \
         WHERE settlement_hold IS NOT NULL OR payout_posted_at IS NULL",
    )
    .fetch_all(paying.pay.pool())
    .await
    .unwrap();
    assert_eq!(held, [(refused, "LEDGER_REFUSED".to_owned(), true)]);
    assert_eq!(
        paying
            .count("SELECT count(*) FROM payout_effect_permit WHERE closed_at IS NULL")
            .await,
        0
    );
    assert_eq!(
        paying
            .count("SELECT done FROM scheduled_job_run WHERE result = 'DONE'")
            .await,
        99
    );

    paying.pays_out(&instance).await;
    assert_eq!(paying.kept().await, [moved(&merchant, 99 * NET, 99, false)]);
    let expected: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                *id,
                if *id == refused { "PAID" } else { "SETTLED" }.to_owned(),
            )
        })
        .collect();
    assert_eq!(paying.statuses().await, expected);
    paying.sent_once_to(&[("1001", 99 * NET)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_name_each_payout_that_was_asked_is_no_answer() {
    for fault in [
        Fault::LastPayoutLeftOut,
        Fault::PayoutsTurned,
        Fault::AnotherPayoutTold,
    ] {
        let (paying, merchant, ids) = paid_to("1001", &[PRICE; 2]).await;
        let instance = paying.instance().await;
        paying.ledger.fails(RECORD, fault, 1);

        paying.runs_once(&instance).await;

        assert_eq!(
            paying.waits().await,
            waits(&merchant, "PAYOUTS_NOT_RECORDED", 2 * NET),
            "{fault:?}"
        );
        let untouched = "SELECT count(*) FROM payment \
             WHERE payout_posted_at IS NULL AND settlement_hold IS NULL AND payout_owed IS NOT NULL";
        assert_eq!(paying.count(untouched).await, 2, "{fault:?}");
        assert_eq!(paying.ledger.asked(MAKE), 0);

        paying.pays_out(&instance).await;
        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{fault:?}");
        assert_eq!(paying.entries_named("payout:").await, 2);
        paying.sent_once_to(&[("1001", 2 * NET)]).await;
        assert_eq!(paying.waits().await, []);
        paying.books_agree(&instance).await;
    }
}

struct StoppedOnceTwoAreRecorded<'a> {
    paying: &'a Paying,
    recorded: AtomicUsize,
}

impl HeldRun for StoppedOnceTwoAreRecorded<'_> {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        if self.recorded.swap(0, SeqCst) == 2 {
            self.paying.batches().stop().await;
        }
        Ok(true)
    }

    fn recorded_payouts(&self, payouts: usize) {
        self.recorded.fetch_add(payouts, SeqCst);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_between_two_requests_leaves_the_payouts_after_it_for_the_run_after_the_lift() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE; 5]).await;
    let instance = paying.instance().await;
    let stopped = StoppedOnceTwoAreRecorded {
        paying: &paying,
        recorded: AtomicUsize::new(0),
    };
    for _ in 0..50 {
        instance
            .payments
            .pay_merchants_by_batch(&business_zone(), &stopped)
            .await
            .unwrap();
        if paying.ledger.asked(RECORD) > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    assert_eq!(paying.ledger.asked(RECORD), 2);
    assert_eq!(
        paying
            .count("SELECT count(*) FROM payment WHERE payout_posted_at IS NOT NULL")
            .await,
        2
    );
    assert_eq!(
        paying.waits().await,
        waits(&merchant, "PAYOUTS_NOT_RECORDED", 5 * NET)
    );
    assert_eq!(
        paying
            .count("SELECT count(*) FROM payment WHERE settlement_hold IS NOT NULL")
            .await,
        0
    );
    assert_eq!(paying.ledger.asked(MAKE), 0);
    paying.runs(&instance).await;
    paying.sent_once_to(&[]).await;

    paying.batches().lift().await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.kept().await, [moved(&merchant, 5 * NET, 5, false)]);
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying.sent_once_to(&[("1001", 5 * NET)]).await;
}

#[test]
fn payment_service_records_no_more_payouts_in_a_request_than_the_ledger_takes() {
    let most = Policy::default().payouts.payouts_a_request;
    assert_eq!(usize::from(most), MOST_PAYMENTS_OF_A_RECORDING);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_holds_every_step_that_sends_and_the_lift_lets_the_same_batch_leave() {
    for point in ["batch-before-make", "batch-after-link"] {
        let (paying, _, ids) = paid_to("1001", &[PRICE]).await;
        assert!(paying.dies_at(point).await);
        paying.batches().stop().await;
        let instance = paying.instance().await;
        for _ in 0..2 {
            paying.runs(&instance).await;
        }
        paying.sent_once_to(&[]).await;
        assert_eq!(paying.bank.asked(PREPARE), 0, "{point}");

        paying.batches().lift().await;
        paying.pays_out(&instance).await;

        assert_eq!(paying.statuses().await, all(&ids, "SETTLED"), "{point}");
        paying.sent_once_to(&[("1001", NET)]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_over_the_limit_of_its_merchant_records_nothing_until_there_is_room() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    paying.batches().limits(MOST, MOST, 2 * NET - 1).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    let waiting = paying.waits().await;
    assert_eq!((waiting[0].0.as_str(), waiting[0].2), (&*merchant, 2 * NET));
    assert_eq!(waiting[0].1, "OVER_THE_MAXIMUM");
    assert_eq!(paying.ledger.asked(RECORD), 0);

    paying.batches().limits(MOST, MOST, 2 * NET).await;
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.waits().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payment_without_its_approval_and_one_the_old_way_started_are_in_no_batch() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE]).await;
    let old = paying.instance_that(false).await;
    paying
        .bank
        .fails("/banking/firmbanking/request", Fault::NotReached, 50);
    old.payments.settle_paid_payments().await.unwrap();
    paying.bank.works_again();
    paying.shows(MONDAY, TEN).await;
    let without = paying.pays(&merchant, PRICE).await;
    let taken = paying.pays(&merchant, PRICE).await;
    paying
        .in_payment(&format!(
            "UPDATE payment SET approved_at = NULL WHERE payment_id = {without}"
        ))
        .await;
    paying.shows(TUESDAY, TEN).await;
    let instance = paying.instance().await;

    paying.pays_out(&instance).await;

    assert_eq!(paying.kept().await, [moved(&merchant, NET, 1, false)]);
    assert_eq!(
        paying.statuses().await,
        [
            (ids[0], "PAID".to_owned()),
            (without, "PAID".to_owned()),
            (taken, "SETTLED".to_owned())
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_the_job_pays_nobody_and_0_22_0_pays_each_payment() {
    let (paying, _, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance_that(false).await;

    assert_eq!(paying.runs(&instance).await, SettlementRun::NothingToPay);
    assert_eq!(paying.ledger.asked(READINESS), 0);
    assert_eq!(paying.waits().await, []);
    instance.payments.settle_paid_payments().await.unwrap();

    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.kept().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_stops_a_run_between_two_payouts_and_the_run_after_it_goes_on() {
    let (paying, _, ids) = paid_to("1001", &[PRICE; 3]).await;
    let instance = paying.instance().await;
    paying.begins().await;
    paying
        .in_payment(&format!(
            "INSERT INTO scheduled_job_change (job_name, action, staff, reason_code, reason, reference, request_key, paused_until) \
             VALUES ('{JOB}', 'PAUSE', 'manager-kim', 'MAINTENANCE', 'The ledger is restored', 'OPS-1', gen_random_uuid()::text, now() + interval '1 hour'); \
             UPDATE scheduled_job_run SET stop_asked_by_change = (SELECT max(change_id) FROM scheduled_job_change) \
             WHERE ended_at IS NULL"
        ))
        .await;

    assert_eq!(
        instance.payouts.turn().await.unwrap(),
        Some(SettlementRun::Stopped)
    );
    assert_eq!(paying.ledger.asked(RECORD), 0);
    paying.pays_out(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(
        paying
            .count("SELECT sum(done)::bigint FROM scheduled_job_run WHERE result = 'DONE'")
            .await,
        3
    );
}

async fn the_return_is_on_a_statement(paying: &Paying) {
    let returns: Vec<(String, i64)> = sqlx::query_as(
        "SELECT told.return_request_id, told.transaction_number FROM payout_batch_evidence told \
         WHERE told.kind = 'RETURN' AND NOT EXISTS (SELECT 1 FROM cash_allocation matched \
           WHERE matched.request_id = told.return_request_id) ORDER BY told.recorded_at",
    )
    .fetch_all(paying.batches().money.database.pool())
    .await
    .unwrap();
    assert_eq!(returns.len(), 1);
    for (request, number) in returns {
        paying.batches().matches_a_line(&request, number).await;
    }
}

async fn waits_for(paying: &Paying, instance: &Instance, reason: &str) {
    paying.runs(instance).await;
    let waits: Vec<_> = paying
        .waits()
        .await
        .into_iter()
        .map(|(_, reason, _)| reason)
        .collect();
    assert_eq!(waits, [reason]);
}

#[tokio::test(flavor = "multi_thread")]
async fn money_the_bank_returned_leaves_again_to_another_account_and_not_to_the_one_it_came_back_from()
 {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    paying.runs(&instance).await;
    paying.batches().post_the_payments().await;
    let returned = moved(&merchant, 2 * NET, 2, true);
    paying.shows(MONDAY, TEN).await;

    waits_for(&paying, &instance, "RETURN_NOT_ON_THE_STATEMENT").await;
    the_return_is_on_a_statement(&paying).await;
    waits_for(&paying, &instance, "NEW_ACCOUNT_NEEDED").await;
    let came_back_from = paying.payout_account_at_the_bank(&merchant).await;
    assert_eq!(paying.wait_is_of_the_account().await, Some(came_back_from));
    assert_eq!(paying.kept().await, std::slice::from_ref(&returned));
    paying.books_agree(&instance).await;
    let first = paying.joined.register(&merchant, "1002").await;
    assert_ne!(first, came_back_from);
    assert_eq!(
        came_back_from,
        paying.joined.register(&merchant, "1001").await
    );
    waits_for(&paying, &instance, "NEW_ACCOUNT_NEEDED").await;
    assert_eq!(paying.wait_is_of_the_account().await, Some(came_back_from));
    assert_eq!(first, paying.joined.register(&merchant, "1002").await);

    paying.runs(&instance).await;
    paying.books_agree(&instance).await;
    paying.delivered().await;
    paying.books_agree(&instance).await;
    paying.runs(&instance).await;
    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;

    assert_eq!(
        paying.kept().await,
        [returned.clone(), moved(&merchant, 2 * NET, 2, false)]
    );
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    assert_eq!(paying.waits().await, []);
    for shown in paying.shown_to(&merchant).await {
        assert_ne!(shown["payoutReturned"], true, "{shown}");
    }
    paying
        .sent_once_to(&[
            ("1001", 2 * NET),
            (ACCOUNT_OF_JAYPAY, 2 * NET),
            ("1002", 2 * NET),
        ])
        .await;
    assert_eq!(paying.batches().confirmed().await, 4);
    assert_eq!(paying.batches().returned().await, 2);
    paying.books_agree(&instance).await;
    paying.shows(TUESDAY, TEN).await;
    assert_eq!(paying.runs(&instance).await, SettlementRun::NothingToPay);
    assert_eq!(paying.kept().await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn money_the_bank_returned_leaves_to_an_account_chosen_before_the_return() {
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    paying.joined.register(&merchant, "1002").await;
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    paying.runs(&instance).await;
    paying.batches().post_the_payments().await;
    paying.shows(MONDAY, TEN).await;
    waits_for(&paying, &instance, "RETURN_NOT_ON_THE_STATEMENT").await;
    the_return_is_on_a_statement(&paying).await;

    paying.pays_out(&instance).await;

    assert_eq!(
        paying.kept().await,
        [
            moved(&merchant, 2 * NET, 2, true),
            moved(&merchant, 2 * NET, 2, false)
        ]
    );
    assert_eq!(paying.statuses().await, all(&ids, "SETTLED"));
    paying
        .sent_once_to(&[
            ("1001", 2 * NET),
            (ACCOUNT_OF_JAYPAY, 2 * NET),
            ("1002", 2 * NET),
        ])
        .await;
    paying.books_agree(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn money_returned_before_its_payments_settled_leaves_again_with_the_payments_of_the_next_day()
{
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.runs(&instance).await;
    paying.the_bank_returns(2 * NET).await;
    paying.delivered().await;
    paying.runs(&instance).await;
    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;
    assert_eq!(paying.statuses().await, all(&ids, "PAID"));
    the_return_is_on_a_statement(&paying).await;
    let later = paying.pays(&merchant, PRICE).await;
    paying.joined.register(&merchant, "1002").await;
    paying.shows(MONDAY, TEN).await;

    paying.pays_out(&instance).await;
    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;

    assert_eq!(
        paying.kept().await,
        [
            moved(&merchant, 2 * NET, 2, true),
            moved(&merchant, 3 * NET, 3, false)
        ]
    );
    let mut all_three = ids.clone();
    all_three.push(later);
    assert_eq!(paying.statuses().await, all(&all_three, "SETTLED"));
    paying
        .sent_once_to(&[
            ("1001", 2 * NET),
            (ACCOUNT_OF_JAYPAY, 2 * NET),
            ("1002", 3 * NET),
        ])
        .await;
    paying.books_agree(&instance).await;
}

const JOURNAL: &str = "/ledger/payment-entries";

async fn the_batches_of_the_ledger(paying: &Paying) -> Vec<(i64, i64, bool)> {
    sqlx::query_as(
        "SELECT batch.payments, batch.amount, bool_or(item.sent_again) FROM payout_batch batch \
         JOIN payout_batch_item item USING (batch_id) GROUP BY batch.batch_id ORDER BY batch.made_at",
    )
    .fetch_all(paying.batches().money.database.pool())
    .await
    .unwrap()
}

struct ReturnedWhileAnotherMerchantIsPaid<'a> {
    paying: &'a Paying,
    merchant: &'a str,
    told: AtomicBool,
}

impl HeldRun for ReturnedWhileAnotherMerchantIsPaid<'_> {
    async fn goes_on(&self) -> Result<bool, StoreFailed> {
        let started =
            "SELECT count(*) FROM payment WHERE franchise_id = 1041 AND payout_owed IS NOT NULL";
        if self.paying.count(started).await == 1 && !self.told.swap(true, SeqCst) {
            self.paying.the_bank_returns(2 * NET).await;
            self.paying.delivered().await;
            the_return_is_on_a_statement(self.paying).await;
            self.paying.joined.register(self.merchant, "1002").await;
            self.paying.ledger.fails(JOURNAL, Fault::NotReached, 50);
        }
        Ok(true)
    }

    fn recorded_payouts(&self, _: usize) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_ledger_makes_of_returned_money_before_settlement_read_the_return_leaves_once()
{
    let (paying, merchant, ids) = paid_to("1001", &[PRICE, PRICE]).await;
    let instance = paying.instance().await;
    paying.pays_out(&instance).await;
    let another = paying.merchant("1041", "200-1").await;
    let of_another = paying.pays(&another, PRICE).await;
    let later = paying.pays(&merchant, PRICE).await;
    paying.shows(MONDAY, TEN).await;
    let between = ReturnedWhileAnotherMerchantIsPaid {
        paying: &paying,
        merchant: &merchant,
        told: AtomicBool::new(false),
    };
    let first = moved(&merchant, 2 * NET, 2, false);
    let made_by_the_ledger = [(2, 2 * NET, false), (1, NET, false), (3, 3 * NET, true)];

    instance
        .payments
        .pay_merchants_by_batch(&business_zone(), &between)
        .await
        .unwrap();
    paying.batches().post_the_payments().await;

    assert_eq!(the_batches_of_the_ledger(&paying).await, made_by_the_ledger);
    assert_eq!(paying.kept().await, std::slice::from_ref(&first));
    for _ in 0..2 {
        let run = instance
            .payments
            .pay_merchants_by_batch(&business_zone(), &Unleased)
            .await
            .unwrap();
        assert_eq!(run, SettlementRun::ReturnsUnread);
        paying.delivered().await;
        let kept = paying.kept().await;
        assert_eq!(kept[0], first);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(kept[1].0, another);
    }
    assert_eq!(
        paying.statuses().await,
        [
            all(&ids, "SETTLED"),
            all(&[of_another], "SETTLED"),
            all(&[later], "PAID")
        ]
        .concat()
    );

    paying.ledger.works_again();
    paying.runs(&instance).await;
    paying.books_agree(&instance).await;
    paying.pays_out(&instance).await;
    paying.batches().post_the_payments().await;
    paying.runs(&instance).await;

    assert_eq!(
        paying.kept().await,
        [
            moved(&merchant, 2 * NET, 2, true),
            moved(&another, NET, 1, false),
            moved(&merchant, 3 * NET, 3, false)
        ]
    );
    assert_eq!(the_batches_of_the_ledger(&paying).await, made_by_the_ledger);
    assert_eq!(
        paying.statuses().await,
        all(&[ids[0], ids[1], of_another, later], "SETTLED")
    );
    assert_eq!(paying.waits().await, []);
    paying
        .sent_once_to(&[
            ("1001", 2 * NET),
            (ACCOUNT_OF_JAYPAY, 2 * NET),
            ("200-1", NET),
            ("1002", 3 * NET),
        ])
        .await;
    paying.books_agree(&instance).await;
}
