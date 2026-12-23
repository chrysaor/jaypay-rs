mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use jaypay_common::metrics::Metrics;
use payment_service::{
    adapter::ledger_pass::{
        LedgerPass, Pass, PassGauges, PassTiming, Phase, Stepped, WALK_HELD_BACK, WENT_BACK,
    },
    domain::debit_request_id,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::{
    Postgres,
    beside::{PRICE, Terms},
    faults::went_back,
    passes::{AT_ONCE, ENDS_WITHIN, FEE, Stack, count, counts, gauge, moved, named, range},
    request_id,
};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

const BEYOND_EVERY_CEILING: i64 = 987_654;
const A_PAGE: i64 = 1_000;
const TAKEN_FROM_EACH_OTHER: usize = 3;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_debit_that_arrives_after_its_payment_failed_and_agreed_is_found_by_the_walk() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    stack.debited("PAID").await;
    let agreed = stack.compared(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    assert_eq!(counts(&agreed), [2, 2, 0, 0, 0]);

    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let found = stack.ended(&worker).await;

    assert_eq!(found["result"], "MISMATCH");
    assert_eq!(counts(&found), [1, 0, 0, 1, 0]);
    assert_eq!(
        stack.open().await,
        named(&[(failed, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
    let (payment, ledger) = stack.evidence(failed).await;
    assert!(payment.starts_with("FAILED, "), "{payment}");
    assert!(ledger.starts_with("DEBITED, "), "{ledger}");
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.findings().await[0].passes_seen, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_debit_without_a_payment_is_found_and_asked_for_again_by_every_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let gone = stack.debited("PAID").await;
    assert_eq!(stack.compared(&worker).await["result"], "PASS");
    sqlx::query("DELETE FROM payment WHERE payment_id = $1")
        .bind(gone)
        .execute(stack.pool())
        .await
        .unwrap();
    stack
        .beside
        .is_debited_as(BEYOND_EVERY_CEILING, &stack.terms)
        .await;
    stack.every_entry_is_behind_the_bound().await;

    for passes_seen in 1..=2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "MISMATCH");
        assert_eq!(count(&pass, "findings"), 1);
        assert_eq!(
            stack.open().await,
            named(&[(BEYOND_EVERY_CEILING, "DEBIT_WITHOUT_A_PAYMENT")])
        );
        assert_eq!(stack.findings().await[0].passes_seen, passes_seen);
    }
    let (payment, ledger) = stack.evidence(BEYOND_EVERY_CEILING).await;
    assert_eq!(payment, "no payment");
    let merchant = format!("merchant {}", stack.terms.merchant);
    assert!(ledger.contains(&merchant), "{ledger}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_with_the_lines_of_a_payment_under_another_key_stays_found_until_it_is_asked_for_and_gone()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack
        .beside
        .ledger(
            "/money/decrease",
            json!({
                "requestId": "order-77", "targetMembershipId": stack.terms.payer,
                "amount": PRICE, "merchantId": stack.terms.merchant, "fee": FEE,
            }),
        )
        .await;
    let keys = [
        "payment-007-decrease",
        "payment-0-decrease",
        "payment-99999999999999999999-decrease",
        "payment--5-decrease",
        "paid:by hand",
    ];
    for key in keys {
        stack.posts(key, &stack.terms).await;
    }
    stack.every_entry_is_behind_the_bound().await;
    let mut all: Vec<String> = keys.map(str::to_owned).to_vec();
    all.push("order-77".to_owned());
    all.sort();

    for passes_seen in 1..=2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "MISMATCH");
        assert_eq!(count(&pass, "findings"), 6);
        let found = stack.entries_found().await;
        let open: Vec<String> = found.iter().map(|(key, ..)| key.clone()).collect();
        assert_eq!(open, all);
        assert!(found.iter().all(|(_, seen, _)| *seen == passes_seen));
        assert!(
            found
                .iter()
                .all(|(.., ledger)| ledger.contains(&stack.terms.merchant)),
            "{found:?}"
        );
    }

    stack.is_taken_out_of_the_journal("paid:by hand").await;
    let pass = stack.ended(&worker).await;
    assert_eq!(count(&pass, "findings"), 5);
    all.retain(|key| key != "paid:by hand");
    let found = stack.entries_found().await;
    let open: Vec<String> = found.into_iter().map(|(key, ..)| key).collect();
    assert_eq!(open, all);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payments_refunds_payouts_holds_and_adjustments_are_no_finding() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let beside = &stack.beside;
    let refunded_first = beside.paid().await;
    beside.refunded(&refunded_first).await;
    let refunded_later = beside.paid().await;
    beside.service.settle().await;
    beside.refunded(&refunded_later).await;
    assert_eq!(
        beside.service.status_of(refunded_first.payment_id).await,
        "SETTLED"
    );
    let Terms {
        payer, merchant, ..
    } = &stack.terms;
    beside
        .asks(
            "/ledger/holds",
            json!({
                "holdKey": "held-1", "accountType": "WALLET", "accountOwner": payer,
                "amount": 300, "expiresInSeconds": 600,
                "counterLines": [
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 270},
                    {"accountType": "FEE_REVENUE", "amount": 30},
                ],
            }),
        )
        .await;
    beside.asks("/ledger/holds/held-1/capture", json!({})).await;
    beside
        .asks(
            "/ledger/adjustment-requests",
            json!({
                "requestId": request_id(),
                "lines": [
                    {"accountType": "WALLET", "accountOwner": payer, "amount": 100},
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": -100},
                ],
                "incident": "INC-8", "reasonCode": "SYSTEM_FAULT",
                "reason": "The merchant credit was missing", "reference": "ticket 8",
            }),
        )
        .await;
    stack.every_entry_is_behind_the_bound().await;

    for result in ["PASS", "PASS", "PASS"] {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], result, "{pass}");
        assert_eq!(count(&pass, "findings"), 0);
    }
    assert_eq!(stack.open().await, []);
    let read: i64 = sqlx::query_scalar("SELECT sum(entries_read)::bigint FROM payment_ledger_pass")
        .fetch_one(stack.pool())
        .await
        .unwrap();
    assert_eq!(read, stack.entries_in_the_journal().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_went_back_is_walked_and_compared_again_from_the_start() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    let lost = stack.debited("PAID").await;
    assert_eq!(stack.compared(&worker).await["result"], "PASS");

    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.was_posted_first(failed).await;
    stack.loses_every_record_of(lost).await;
    stack.every_entry_is_behind_the_bound().await;
    let overlooked = stack.ended(&worker).await;
    assert_eq!(overlooked["result"], "PASS");
    stack.beside.faults.walked();
    stack.beside.faults.pages_follow(|query, page| {
        query.contains("after=").then(|| {
            *page = went_back();
            StatusCode::CONFLICT
        })
    });

    let pass = stack.ended(&worker).await;

    assert_eq!(pass["result"], "INCOMPLETE");
    assert_eq!(pass["ledger_went_back"], true);
    assert_eq!(range(&pass)[0], 0);
    let asked = stack.beside.faults.walked();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(!asked[1].contains("after="), "{asked:?}");
    assert_eq!(
        stack.open().await,
        named(&[
            (failed, "DEBIT_OF_A_FAILED_PAYMENT"),
            (lost, "PAYMENT_WITHOUT_A_DEBIT"),
        ])
    );
    stack.beside.faults.pages_are_right();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(next["ledger_went_back"], false);
    assert_eq!(next["walk_from"], pass["walk_until"]);
}

struct Gauges<'a> {
    stack: &'a Stack,
    metrics: Metrics,
    read: PassGauges,
}

impl<'a> Gauges<'a> {
    fn of(stack: &'a Stack) -> Self {
        let metrics = Metrics::default();
        let read = PassGauges::new(&metrics);
        Self {
            stack,
            metrics,
            read,
        }
    }

    async fn now(&self, name: &str) -> i64 {
        self.read.read(self.stack.pool()).await.unwrap();
        gauge(&self.metrics, name)
    }

    async fn held_back_since_hours(&self, hours: i64) {
        let since = self.now(WALK_HELD_BACK).await;
        let hour = 3_600;
        let slow = 1_200;
        assert!(
            (hours * hour..hours * hour + slow).contains(&since),
            "{since}"
        );
    }
}

fn every_hour(stack: &Stack) -> LedgerPass {
    stack.timed(
        "a",
        PassTiming {
            start_every: Duration::from_secs(3_600),
            ..AT_ONCE
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_walk_that_a_transaction_holds_back_leaves_no_whole_pass_and_passes_nothing_over() {
    let stack = Stack::start().await;
    let hourly = every_hour(&stack);
    let gauges = Gauges::of(&stack);
    assert_eq!(gauges.now(WALK_HELD_BACK).await, 0);
    let missing = stack.one("PAID").await;
    let mut late = stack.a_transaction_that_stays_open().await;
    stack.posts_in(&mut late, "late", &stack.terms).await;
    stack.posts("after-it", &stack.terms).await;

    let first = stack.ended_as_it_is(&hourly).await;
    assert_eq!(first["result"], "PASS");
    assert_eq!(gauges.now(WALK_HELD_BACK).await, 0);
    for hours in 1..=2 {
        stack.the_last_pass_was(3_600).await;
        let held = stack.ended_as_it_is(&hourly).await;
        assert_eq!(held["result"], "INCOMPLETE");
        assert_eq!(held["walked"], true);
        assert_eq!(held["walk_until"], first["walk_until"]);
        assert_eq!(held["walk_from"], first["walk_until"]);
        assert_eq!(count(&held, "entries_read"), 0);
        assert_eq!(count(&held, "findings"), 1);
        gauges.held_back_since_hours(hours).await;
    }
    assert_eq!(
        stack.open().await,
        named(&[(missing, "PAYMENT_WITHOUT_A_DEBIT")])
    );

    late.commit().await.unwrap();
    stack.every_entry_is_behind_the_bound().await;
    stack.the_last_pass_was(3_600).await;
    let found = stack.ended(&hourly).await;
    assert_eq!(found["result"], "MISMATCH");
    assert_eq!(keys_of(&stack).await, ["after-it", "late"]);
    assert_eq!(gauges.now(WALK_HELD_BACK).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transaction_that_is_open_for_one_pass_only_and_a_quiet_ledger_leave_it_whole() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let gauges = Gauges::of(&stack);
    let mut before = stack.ended(&worker).await;
    for _ in 0..3 {
        let quiet = stack.ended(&worker).await;
        assert_eq!(quiet["result"], "PASS");
        assert_ne!(quiet["walk_until"], before["walk_until"]);
        before = quiet;
    }

    let mut brief = stack.a_transaction_that_stays_open().await;
    stack.posts_in(&mut brief, "brief", &stack.terms).await;
    let beside_it = stack.ended(&worker).await;
    assert_eq!(beside_it["result"], "PASS");
    assert_ne!(beside_it["walk_until"], beside_it["walk_from"]);
    assert_eq!(gauges.now(WALK_HELD_BACK).await, 0);
    brief.commit().await.unwrap();
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(keys_of(&stack).await, ["brief"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_time_a_walk_is_held_back_goes_on_over_a_stopped_walk_and_ends_with_its_place() {
    let stack = Stack::start().await;
    let hourly = every_hour(&stack);
    let gauges = Gauges::of(&stack);
    let faults = &stack.beside.faults;
    let mut open = stack.a_transaction_that_stays_open().await;
    stack.posts_in(&mut open, "open", &stack.terms).await;
    for _ in 0..2 {
        stack.ended_as_it_is(&hourly).await;
        stack.the_last_pass_was(3_600).await;
    }

    faults.pages_follow(|_, page| {
        page["counted"] = json!(77);
        None
    });
    let stopped = stack.ended_as_it_is(&hourly).await;
    assert_eq!(stopped["walked"], false);
    faults.pages_are_right();
    stack.the_last_pass_was(3_600).await;
    stack.ended_as_it_is(&hourly).await;
    gauges.held_back_since_hours(3).await;

    faults.pages_follow(|_, page| {
        *page = went_back();
        Some(StatusCode::CONFLICT)
    });
    for _ in 0..2 {
        stack.the_last_pass_was(3_600).await;
        stack.ended_as_it_is(&hourly).await;
        assert_eq!(gauges.now(WALK_HELD_BACK).await, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_went_back_shows_until_a_pass_finds_it_where_it_was() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let gauges = Gauges::of(&stack);
    assert_eq!(gauges.now(WENT_BACK).await, 0);
    stack.ended(&worker).await;
    assert_eq!(gauges.now(WENT_BACK).await, 0);
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(stack.beside.money.pool())
        .await
        .unwrap();

    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(gauges.now(WENT_BACK).await, 1, "before the pass ends");
    stack.finished(&worker, pass).await;
    assert_eq!(gauges.now(WENT_BACK).await, 1);
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(gauges.now(WENT_BACK).await, 0);
}

async fn keys_of(stack: &Stack) -> Vec<String> {
    stack
        .entries_found()
        .await
        .into_iter()
        .map(|(key, ..)| key)
        .collect()
}

async fn debited_late(stack: &Stack) -> Vec<i64> {
    sqlx::query_scalar("SELECT payment_id FROM payment_ledger_late_debit ORDER BY payment_id")
        .fetch_all(stack.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_debit_of_a_payment_the_pass_does_not_compare_yet_is_no_finding_and_no_second_question()
{
    let stack = Stack::start().await;
    let worker = stack.timed(
        "a",
        PassTiming {
            start_every: Duration::ZERO,
            ..PassTiming::default()
        },
    );
    let young = [
        stack.debited("REQUESTED").await,
        stack.debited("PAID").await,
        stack.debited("FAILED").await,
    ];
    stack.every_entry_is_behind_the_bound().await;

    for _ in 0..2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "PASS");
        assert_eq!(counts(&pass), [0; 5]);
        assert_eq!(debited_late(&stack).await, Vec::<i64>::new());
    }
    assert_eq!(stack.open().await, []);

    stack.the_last_pass_was(361).await;
    stack.sizes_asked();
    let compared = stack.ended(&worker).await;
    assert_eq!(counts(&compared), [3, 1, 1, 1, 0]);
    assert_eq!(stack.sizes_asked(), [3]);
    assert_eq!(
        stack.open().await,
        named(&[
            (young[0], "STILL_OPEN"),
            (young[2], "DEBIT_OF_A_FAILED_PAYMENT")
        ])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_incarnation_of_the_ledger_gives_up_the_place_also_where_there_was_none_before() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    let faults = &stack.beside.faults;
    faults.pages_follow(|_, page| {
        page["incarnation"] = Value::Null;
        None
    });
    assert_eq!(stack.compared(&worker).await["result"], "PASS");
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.was_posted_first(failed).await;
    stack.every_entry_is_behind_the_bound().await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");

    faults.pages_are_right();
    let first_named = stack.ended(&worker).await;
    assert_eq!(first_named["result"], "INCOMPLETE");
    assert_eq!(first_named["ledger_went_back"], true);
    assert_eq!(first_named["walked"], true);
    assert_eq!(first_named["walk_from"], Value::Null);
    let found = named(&[(failed, "DEBIT_OF_A_FAILED_PAYMENT")]);
    assert_eq!(stack.open().await, found);
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");

    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(stack.beside.money.pool())
        .await
        .unwrap();
    faults.walked();
    let replaced = stack.ended(&worker).await;
    assert_eq!(replaced["result"], "INCOMPLETE");
    assert_eq!(range(&replaced)[0], 0);
    assert_ne!(
        replaced["ledger_incarnation"],
        first_named["ledger_incarnation"]
    );
    let asked = faults.walked();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(!asked[1].contains("after="), "{asked:?}");
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, found);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_stays_behind_its_journal_leaves_passes_incomplete_that_still_compare() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let kept = stack.debited("PAID").await;
    let failed = stack.one("FAILED").await;
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.compared(&worker).await;
    assert_eq!(keys_of(&stack).await, ["order-77"]);
    stack
        .in_the_ledger(
            "UPDATE ledger_entry SET posting_xid = '900000000'::xid8 WHERE entry_key = $1",
            &debit_request_id(kept),
        )
        .await;

    let first = stack.ended(&worker).await;
    assert_eq!(first["result"], "INCOMPLETE");
    assert_eq!(range(&first)[0], 0, "everything is compared once");
    assert_eq!(counts(&first), [2, 2, 0, 0, 0]);
    let missing = stack.one("PAID").await;
    for look in 0..3 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "INCOMPLETE");
        assert_eq!(pass["ledger_went_back"], true);
        assert_eq!(pass["walked"], false);
        assert_eq!(pass["walk_from"], Value::Null);
        assert_eq!(
            range(&pass)[0],
            failed.max(if look == 2 { missing } else { 0 })
        );
        let why = pass["walk_stopped_by"].as_str().unwrap();
        assert!(why.contains("LEDGER_WENT_BACK"), "{why}");
    }
    assert_eq!(
        stack.open_payments().await,
        named(&[(missing, "PAYMENT_WITHOUT_A_DEBIT")])
    );
    assert_eq!(
        keys_of(&stack).await,
        ["order-77"],
        "nobody could ask for it"
    );

    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.was_posted_first(kept).await;
    stack.every_entry_is_behind_the_bound().await;
    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    assert_eq!(
        debited_late(&stack).await,
        Vec::<i64>::new(),
        "the comparison that follows reads them all"
    );
    let again = stack.finished(&worker, pass).await;
    assert_eq!(again["result"], "MISMATCH");
    assert_eq!(range(&again)[0], 0, "everything is compared once more");
    assert_eq!(count(&again, "findings"), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_changes_twice_in_one_pass_is_walked_by_the_next_one() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let faults = &stack.beside.faults;
    let pages = Arc::new(AtomicUsize::new(0));
    stack.fills_the_journal(A_PAGE + 1).await;
    faults.pages_follow(move |_, page| {
        page["incarnation"] = json!(pages.fetch_add(1, Ordering::SeqCst).to_string());
        None
    });
    faults.walked();

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "INCOMPLETE");
    assert_eq!(pass["walked"], false);
    assert_eq!(pass["walk_until"], Value::Null);
    assert!(pass["walk_stopped_by"].is_string());
    assert_eq!(faults.walked().len(), 3);

    faults.pages_are_right();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(next["walk_from"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_walk_goes_on_from_its_last_page_when_an_instance_dies_in_the_middle_of_it() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let failed = stack.one("FAILED").await;
    stack.compared(&first).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.fills_the_journal(2 * A_PAGE).await;
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    faults.walked();

    let pass = stack.leased(&first).await;
    let pass = moved(first.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::Walking);
    let half = stack.pass().await;
    assert_eq!(count(&half, "entries_read"), A_PAGE);
    assert_eq!(debited_late(&stack).await, [failed]);
    faults.page_answered.hold_the_next();
    let dying = tokio::spawn({
        let (first, pass) = (first.clone(), pass.clone());
        async move { first.step(&pass).await }
    });
    timeout(ENDS_WITHIN, faults.page_answered.reached())
        .await
        .expect("the step did not ask for a page");
    dying.abort();
    assert!(dying.await.unwrap_err().is_cancelled());
    faults.page_answered.let_through();
    stack.posts("behind-the-bound", &stack.terms).await;
    stack.lease_runs_out().await;

    let turned = timeout(ENDS_WITHIN, second.turn())
        .await
        .expect("the pass did not end")
        .unwrap();
    assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    let ended = stack.pass().await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "entries_read"), 2 * A_PAGE + 2);
    assert_eq!(count(&ended, "payment_entries"), 2);
    assert_eq!(ended["walk_until"], half["walk_until"]);
    let asked = faults.walked();
    assert_eq!(asked.len(), 4, "{asked:?}");
    let place = half["walk_after"].as_str().unwrap();
    assert!(
        asked[1..3]
            .iter()
            .all(|asked| asked.contains(&format!("after={place}"))),
        "{asked:?}"
    );
    assert_eq!(keys_of(&stack).await, ["order-77"]);
    assert_eq!(
        stack.open_payments().await,
        named(&[(failed, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
    assert_eq!(debited_late(&stack).await, Vec::<i64>::new());
    stack.every_entry_is_behind_the_bound().await;
    stack.ended(&first).await;
    assert_eq!(keys_of(&stack).await, ["behind-the-bound", "order-77"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_that_does_not_add_up_is_thrown_away_and_the_next_pass_walks_from_the_same_place() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    let before = stack.compared(&worker).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    let spoils: [fn(&mut Value); 5] = [
        |page| page["entries"] = json!([]),
        |page| page["counted"] = json!(page["counted"].as_i64().unwrap() + 1),
        |page| page["after"] = Value::Null,
        |page| page["until"] = json!("3"),
        |page| page["next"] = page["after"].clone(),
    ];
    for spoil in spoils {
        faults.pages_follow(move |_, page| {
            spoil(page);
            None
        });
        let missing = stack.one("PAID").await;
        stack.ended(&worker).await;
        faults.walked();
        let pass = stack.ended(&worker).await;
        assert_eq!(
            faults.walked().len(),
            1,
            "a wrong page is not asked for again"
        );
        assert_eq!(pass["result"], "INCOMPLETE");
        assert_eq!(pass["walked"], false);
        assert_eq!(pass["ledger_went_back"], false);
        assert_eq!(pass["walk_from"], before["walk_until"]);
        assert_eq!(count(&pass, "entries_read"), 0);
        let why = pass["walk_stopped_by"].as_str().unwrap();
        assert!(why.contains("wrongly"), "{why}");
        assert!(
            stack
                .open()
                .await
                .contains(&(missing, "PAYMENT_WITHOUT_A_DEBIT".to_owned())),
            "the payments are compared all the same"
        );
        assert_eq!(debited_late(&stack).await, Vec::<i64>::new());
    }

    faults.pages_are_right();
    let right = stack.ended(&worker).await;
    assert_eq!(right["result"], "MISMATCH");
    assert_eq!(right["walk_from"], before["walk_until"]);
    assert!(
        stack
            .open()
            .await
            .contains(&(failed, "DEBIT_OF_A_FAILED_PAYMENT".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_walk_that_stops_after_its_first_page_leaves_its_place_where_it_began() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    let before = stack.compared(&worker).await;
    stack.fills_the_journal(A_PAGE).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    let pages = Arc::new(AtomicUsize::new(0));
    faults.pages_follow(move |_, page| {
        if pages.fetch_add(1, Ordering::SeqCst) > 0 {
            page["entries"] = json!([]);
        }
        None
    });

    let stopped = stack.ended(&worker).await;
    assert_eq!(stopped["result"], "INCOMPLETE");
    assert_eq!(count(&stopped, "entries_read"), A_PAGE);
    assert_ne!(stopped["walk_until"], before["walk_until"]);
    assert_eq!(stack.open().await, []);

    faults.pages_are_right();
    let next = stack.ended(&worker).await;
    assert_eq!(next["walk_from"], before["walk_until"]);
    assert_eq!(count(&next, "entries_read"), A_PAGE + 1);
    assert_eq!(
        stack.open().await,
        named(&[(failed, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_walk_that_alone_is_not_answered_stops_and_a_silent_ledger_holds_the_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let missing = stack.one("PAID").await;
    let faults = &stack.beside.faults;
    faults.walked();
    faults.pages_follow(|_, _| Some(StatusCode::SERVICE_UNAVAILABLE));

    let stopped = stack.compared(&worker).await;
    assert_eq!(stopped["result"], "INCOMPLETE");
    assert!(stopped["walk_stopped_by"].as_str().unwrap().contains("503"));
    assert_eq!(
        stack.open().await,
        named(&[(missing, "PAYMENT_WITHOUT_A_DEBIT")])
    );
    let sizes: Vec<String> = faults
        .walked()
        .iter()
        .take(8)
        .map(|asked| asked.split('&').next().unwrap().replace("size=", ""))
        .collect();
    assert_eq!(sizes, ["1000", "500", "250", "125", "62", "31", "15", "7"]);

    faults.fail_with(Some(StatusCode::SERVICE_UNAVAILABLE));
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    let waits = stack.pass().await;
    assert_eq!(waits["phase"], "WALKING");
    assert_eq!(count(&waits, "asks_failed"), 8);
    stack.the_last_pass_was(1_801).await;
    let gave_up = stack.ended(&worker).await;
    assert_eq!(gave_up["result"], "INCOMPLETE");
    assert_eq!(gave_up["gave_up"], true);
    assert_eq!(gave_up["walk_from"], stopped["walk_from"]);

    faults.fail_with(None);
    faults.pages_are_right();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(next["walk_from"], stopped["walk_from"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_whose_command_names_it_again_is_cleared_and_one_nobody_could_ask_for_is_not() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let Terms {
        payer, merchant, ..
    } = &stack.terms;
    let adjusted = stack
        .beside
        .asks(
            "/ledger/adjustment-requests",
            json!({
                "requestId": request_id(),
                "lines": [
                    {"accountType": "WALLET", "accountOwner": payer, "amount": 100},
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": -100},
                ],
                "incident": "INC-8", "reasonCode": "SYSTEM_FAULT",
                "reason": "The merchant credit was missing", "reference": "ticket 8",
            }),
        )
        .await;
    let adjustment = adjusted["entryKey"].as_str().unwrap().to_owned();
    stack
        .in_the_ledger(
            "UPDATE ledger_command SET result = 'REFUSED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            &adjustment,
        )
        .await;
    stack.every_entry_is_behind_the_bound().await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(keys_of(&stack).await, std::slice::from_ref(&adjustment));

    let faults = &stack.beside.faults;
    let unasked: [fn(&str, &mut Value) -> Option<StatusCode>; 2] = [
        |_, _| Some(StatusCode::INTERNAL_SERVER_ERROR),
        |_, page| {
            page["counted"] = json!(7);
            None
        },
    ];
    for unasked in unasked {
        let pass = stack.leased(&worker).await;
        let pass = moved(worker.step(&pass).await.unwrap());
        assert_eq!(pass.phase, Phase::LookingAtEntries);
        faults.pages_follow(unasked);
        let pass = stack.finished(&worker, pass).await;
        assert_eq!(pass["result"], "INCOMPLETE");
        assert_eq!(count(&pass, "entries_not_asked"), 1);
        assert_eq!(count(&pass, "findings"), 0);
        assert_eq!(keys_of(&stack).await, std::slice::from_ref(&adjustment));
        faults.pages_are_right();
    }
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");

    stack
        .in_the_ledger(
            "UPDATE ledger_command SET result = 'RECORDED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
            &adjustment,
        )
        .await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert!(stack.entries_found().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_goes_back_while_an_entry_is_asked_for_gives_up_the_place_too() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let failed = stack.one("FAILED").await;
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.compared(&worker).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.was_posted_first(failed).await;
    stack.every_entry_is_behind_the_bound().await;

    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    stack.beside.faults.pages_follow(|query, page| {
        query.contains("after=").then(|| {
            *page = went_back();
            StatusCode::CONFLICT
        })
    });
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::Walking);
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["ledger_went_back"], true);
    assert_eq!(count(&ended, "findings"), 2);
    assert_eq!(
        stack.open_payments().await,
        named(&[(failed, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_behind_a_page_of_its_own_transaction_is_asked_for_to_the_end_of_it() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let mut together = stack.beside.money.pool().begin().await.unwrap();
    stack.fills(&mut together, 2 * A_PAGE).await;
    for key in ["order-77", "order-78"] {
        stack.posts_in(&mut together, key, &stack.terms).await;
    }
    together.commit().await.unwrap();
    stack.every_entry_is_behind_the_bound().await;
    stack.ended(&first).await;
    assert_eq!(keys_of(&stack).await, ["order-77", "order-78"]);

    let faults = &stack.beside.faults;
    faults.walked();
    let asked = stack.ended(&first).await;
    assert_eq!(asked["result"], "MISMATCH");
    assert_eq!(count(&asked, "findings"), 2);
    assert_eq!(count(&asked, "entries_not_asked"), 0);
    assert_eq!(faults.walked().len(), 1 + 3 + 3);

    stack.is_taken_out_of_the_journal("order-78").await;
    let pass = stack.leased(&first).await;
    let pass = moved(first.step(&pass).await.unwrap());
    let pass = moved(first.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    let pass = writes_nothing_once_its_lease_was_taken(&stack, &first, &second, pass).await;
    let gone = stack.finished(&second, pass).await;
    assert_eq!(gone["result"], "MISMATCH");
    assert_eq!(count(&gone, "findings"), 1);
    assert_eq!(keys_of(&stack).await, ["order-77"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_posted_again_after_a_restore_is_asked_for_by_its_new_transaction() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.ended(&worker).await;
    stack.is_taken_out_of_the_journal("order-77").await;
    stack.posts("order-77", &stack.terms).await;
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(stack.beside.money.pool())
        .await
        .unwrap();
    stack.every_entry_is_behind_the_bound().await;

    let restored = stack.ended(&worker).await;
    assert_eq!(restored["ledger_went_back"], true);
    for passes_seen in 3..=4 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "MISMATCH");
        let found = stack.entries_found().await;
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0.as_str(), found[0].1), ("order-77", passes_seen));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_of_a_transaction_the_ledger_did_not_reach_again_is_not_said_to_be_gone() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.ended(&worker).await;
    sqlx::query("UPDATE payment_ledger_finding SET posting_xid = '900000000'")
        .execute(stack.pool())
        .await
        .unwrap();

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "INCOMPLETE");
    assert_eq!(pass["ledger_went_back"], false);
    assert_eq!(count(&pass, "entries_not_asked"), 1);
    assert_eq!(keys_of(&stack).await, ["order-77"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entries_without_a_transaction_id_are_noted_in_the_pass_and_do_not_hold_its_result() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.posts("order-77", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    sqlx::raw_sql(
        "ALTER TABLE ledger_entry DROP CONSTRAINT ledger_entry_posted_under_a_transaction_id; \
         UPDATE ledger_entry SET posting_xid = NULL WHERE entry_key = 'order-77'; \
         ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id \
           CHECK (posting_xid IS NOT NULL) NOT VALID",
    )
    .execute(stack.beside.money.pool())
    .await
    .unwrap();

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(pass["entries_without_a_transaction_id"], true);
    assert!(stack.entries_found().await.is_empty());
}

async fn writes_nothing_once_its_lease_was_taken(
    stack: &Stack,
    first: &LedgerPass,
    second: &LedgerPass,
    held: Pass,
) -> Pass {
    let answered = &stack.beside.faults.page_answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (first, held) = (first.clone(), held.clone());
        async move { first.step(&held).await }
    });
    timeout(ENDS_WITHIN, answered.reached())
        .await
        .expect("the step did not ask for a page");
    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    let before = stack.everything_kept().await;
    answered.let_through();
    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    assert_eq!(stack.everything_kept().await, before);
    taken
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_step_of_the_walk_is_written_by_an_instance_whose_lease_was_taken() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let failed = stack.one("FAILED").await;
    stack.compared(&first).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.posts("order-77", &stack.terms).await;
    stack.posts("order-78", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    let lost = async |by: &LedgerPass, to: &LedgerPass, held: Pass| {
        writes_nothing_once_its_lease_was_taken(&stack, by, to, held).await
    };

    let walking = stack.leased(&first).await;
    let taken = lost(&first, &second, walking).await;
    faults.pages_follow(|_, page| {
        page["counted"] = json!(77);
        None
    });
    let taken = lost(&second, &first, taken).await;
    faults.pages_follow(|_, page| {
        *page = went_back();
        Some(StatusCode::CONFLICT)
    });
    let taken = lost(&first, &second, taken).await;
    faults.pages_are_right();
    let ended = stack.finished(&second, taken).await;
    assert_eq!(count(&ended, "findings"), 3);

    stack.is_taken_out_of_the_journal("order-78").await;
    let pass = stack.leased(&first).await;
    let pass = moved(first.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    let pass = lost(&first, &second, pass).await;
    let pass = moved(second.step(&pass).await.unwrap());
    let pass = lost(&second, &first, pass).await;
    let ended = stack.finished(&first, pass).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "findings"), 2);
    assert_eq!(keys_of(&stack).await, ["order-77"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_that_keep_taking_the_walk_from_each_other_read_each_entry_once() {
    let stack = Stack::start().await;
    let failed = stack.these("FAILED", 20).await;
    stack.compared(&stack.worker("a")).await;
    for id in &failed[..10] {
        stack.posts(&debit_request_id(*id), &stack.terms).await;
    }
    stack.fills_the_journal(4 * A_PAGE).await;
    for order in 0..10 {
        stack.posts(&format!("order-{order}"), &stack.terms).await;
    }
    stack.every_entry_is_behind_the_bound().await;
    stack.the_last_pass_was(3_601).await;
    let hourly = PassTiming {
        start_every: Duration::from_secs(3_600),
        ..AT_ONCE
    };
    let walked_before = stack.passes().await;
    let lost = Arc::new(AtomicUsize::new(0));
    stack.beside.faults.pages_take(Duration::from_millis(100));

    let mut turning = JoinSet::new();
    for instance in ["a", "b"] {
        let (worker, lost) = (stack.timed(instance, hourly), lost.clone());
        turning.spawn(async move {
            loop {
                match worker.turn().await.unwrap() {
                    Some(Stepped::Ended(_)) => return,
                    Some(Stepped::Lost) => _ = lost.fetch_add(1, Ordering::SeqCst),
                    None => sleep(Duration::from_millis(5)).await,
                    Some(other) => panic!("{other:?}"),
                }
            }
        });
    }
    timeout(ENDS_WITHIN, async {
        while lost.load(Ordering::SeqCst) < TAKEN_FROM_EACH_OTHER {
            sqlx::query(
                "UPDATE payment_ledger_pass SET leased_until = now() - interval '1 second' \
                 WHERE lease_id IS NOT NULL",
            )
            .execute(stack.pool())
            .await
            .unwrap();
            sleep(Duration::from_millis(60)).await;
        }
        turning.join_next().await.unwrap().unwrap();
    })
    .await
    .expect("the two instances did not end the pass");
    turning.abort_all();

    let pass = stack.pass().await;
    assert_eq!(stack.passes().await, walked_before + 1);
    assert_eq!(count(&pass, "entries_read"), 4 * A_PAGE + 20);
    assert_eq!(count(&pass, "payment_entries"), 20);
    assert_eq!(count(&pass, "findings"), 20);
    assert_eq!(counts(&pass), [10, 0, 0, 10, 0]);
    assert!(
        stack
            .entries_found()
            .await
            .iter()
            .all(|(_, seen, _)| *seen == 1)
    );
}

const THE_TABLES_OF_BEFORE_THE_WALK: i64 = 50;

#[tokio::test]
async fn a_pass_of_before_the_walk_is_no_longer_said_to_be_whole() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_TABLES_OF_BEFORE_THE_WALK, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, \
             ceiling_read_at, phase, ended_at, findings, result, gave_up) VALUES \
             (0, 5, 5, 5, now(), 'ENDED', now(), 0, 'PASS', false), \
             (5, 7, 7, 7, now(), 'ENDED', now(), 1, 'MISMATCH', false), \
             (7, 7, 9, 9, now(), 'ENDED', now(), 0, 'INCOMPLETE', true); \
         INSERT INTO payment_ledger_finding (payment_id, kind, first_pass_id, last_pass_id, \
             payment_service, ledger) VALUES (6, 'DEBIT_DIFFERS', 2, 2, '', ''); \
         INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, \
             ceiling_read_at, phase) VALUES (7, 8, 9, 9, now(), 'COMPARING')",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let results: Vec<(Option<String>, bool, String)> =
        sqlx::query_as("SELECT result, walked, phase FROM payment_ledger_pass ORDER BY pass_id")
            .fetch_all(&mut connection)
            .await
            .unwrap();
    let ended = (Some("INCOMPLETE".to_owned()), false, "ENDED".to_owned());
    assert_eq!(
        results,
        [
            ended.clone(),
            ended.clone(),
            ended,
            (None, false, "COMPARING".to_owned())
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tables_of_the_walk_refuse_a_whole_pass_that_did_not_walk_to_its_bound() {
    let stack = Stack::start().await;
    let refused = async |sql: String| {
        let refused = sqlx::query(AssertSqlSafe(sql.clone()))
            .execute(stack.pool())
            .await;
        let error = refused.expect_err(&sql).to_string();
        assert!(error.contains("payment_ledger_"), "{sql}: {error}");
    };
    let pass = "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at";
    let whole =
        format!("{pass}, walk_until, walk_bound_since, phase, ended_at, findings, result, walked");
    let ended = "VALUES (0, 0, 0, 0, now(), '9', now(), 'ENDED', now(), 0";
    for sql in [
        format!("{whole}) {ended}, 'PASS', false)"),
        format!("{whole}, ledger_went_back) {ended}, 'PASS', true, true)"),
        format!("{whole}, walk_from) {ended}, 'PASS', true, '9')"),
        format!("{whole}, entries_not_asked) {ended}, 'PASS', true, 1)"),
        format!("{whole}) {ended}, 'INCOMPLETE', true)"),
        format!("{whole}, walk_after) {ended}, 'PASS', true, '8.61')"),
        format!("{whole}, walk_stopped_by) {ended}, 'PASS', true, 'why')"),
        format!("{pass}, walked) VALUES (0, 0, 0, 0, now(), true)"),
        format!("{pass}, walk_after) VALUES (0, 0, 0, 0, now(), '8.61')"),
        format!("{pass}, walk_until) VALUES (0, 0, 0, 0, now(), '9')"),
        format!("{pass}, walk_from) VALUES (0, 0, 0, 0, now(), '9.61')"),
    ] {
        refused(sql).await;
    }
    let pass_id: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "{whole}) {ended}, 'PASS', true) RETURNING pass_id"
    )))
    .fetch_one(stack.pool())
    .await
    .unwrap();

    let found = "INSERT INTO payment_ledger_finding (payment_service, ledger, first_pass_id, last_pass_id, kind, payment_id, entry_key, posting_xid)";
    let entry = format!(
        "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_WITHOUT_A_PAYMENT', NULL, 'order-77', '9')"
    );
    sqlx::query(AssertSqlSafe(entry.clone()))
        .execute(stack.pool())
        .await
        .unwrap();
    for sql in [
        entry,
        format!(
            "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_WITHOUT_A_PAYMENT', NULL, NULL, NULL)"
        ),
        format!(
            "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_WITHOUT_A_PAYMENT', 1, 'order-78', '9')"
        ),
        format!(
            "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_WITHOUT_A_PAYMENT', NULL, 'order-78', NULL)"
        ),
        format!(
            "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_DIFFERS', NULL, 'order-78', '9')"
        ),
        format!(
            "{found} VALUES ('', '', {pass_id}, {pass_id}, 'DEBIT_WITHOUT_A_PAYMENT', NULL, repeat('a', 256), '9')"
        ),
    ] {
        refused(sql).await;
    }
}
