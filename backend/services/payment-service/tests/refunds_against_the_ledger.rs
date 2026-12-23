mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use jaypay_common::metrics::Metrics;
use payment_service::adapter::ledger_pass::{
    OLDEST_OPEN, OLDEST_OPEN_REFUND, PassGauges, PassTiming, Phase, Stepped,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use support::{
    Postgres,
    passes::{AT_ONCE, ENDS_WITHIN, Stack, count, counts, gauge, moved, named},
    refunds::{kinds, refund_counts, refund_range},
};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

const THE_TABLES_OF_BEFORE_THE_REFUNDS: i64 = 52;
const TAKEN_FROM_EACH_OTHER: usize = 5;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refunds_that_agree_end_a_pass_as_pass_and_only_the_open_ones_are_read_again() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refunded = stack.refunded(payment, "SUCCEEDED").await;
    stack.refund(payment, "REFUSED").await;
    let requested = stack.refund(payment, "REQUESTED").await;
    let waiting = stack.refund(payment, "AWAITING_APPROVAL").await;
    let homeless = stack.refund(payment, "NO_WALLET_TO_RECEIVE").await;
    let unheard = stack.refunded(payment, "REQUESTED").await;

    let first = stack.ended(&worker).await;
    assert_eq!(refund_range(&first), [0, 0, 0, unheard]);
    assert_eq!(refund_counts(&first), [0; 5]);
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(refund_range(&pass), [0, unheard, unheard, unheard]);
    assert_eq!(refund_counts(&pass), [6, 2, 4, 0, 0]);
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[
            (requested, "REFUND_STILL_OPEN"),
            (waiting, "REFUND_STILL_OPEN"),
            (homeless, "REFUND_STILL_OPEN"),
            (unheard, "REFUND_STILL_OPEN"),
        ])
    );

    stack.beside.faults.refunds.asked();
    stack.refund_becomes(unheard, "SUCCEEDED").await;
    stack.refund_becomes(requested, "REFUSED").await;
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(refund_range(&next), [unheard; 4]);
    assert_eq!(refund_counts(&next), [4, 2, 2, 0, 0]);
    assert_eq!(
        stack.beside.faults.refunds.asked(),
        [[requested, waiting, homeless, unheard].map(|id| id.to_string())]
    );
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[
            (waiting, "REFUND_STILL_OPEN"),
            (homeless, "REFUND_STILL_OPEN"),
        ])
    );
    assert!(refunded < requested);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refunds_that_the_service_made_before_and_after_the_payout_agree() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let paid = stack.beside.paid().await;
    let before = stack.beside.refunded(&paid).await;
    stack.beside.service.settle().await;
    let after = stack.beside.refunded(&paid).await;
    assert_eq!(
        [&before["afterPayout"], &after["afterPayout"]],
        [&json!(false), &json!(true)]
    );

    let pass = stack.compared(&worker).await;

    assert_eq!(
        pass["result"],
        "PASS",
        "{:?}",
        stack.open_of_refunds().await
    );
    assert_eq!(refund_counts(&pass), [2, 2, 0, 0, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_differs_between_a_refund_and_the_ledger_is_found_by_its_kind() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let missing = stack.refund(payment, "SUCCEEDED").await;
    let refused = stack.refunded(payment, "REFUSED").await;
    let homeless = stack.refunded(payment, "NO_WALLET_TO_RECEIVE").await;
    let waiting = stack.refunded(payment, "AWAITING_APPROVAL").await;
    let differing = stack.refunded(payment, "SUCCEEDED").await;
    stack
        .refund_is_changed(differing, "after_payout = true")
        .await;
    let both = stack.refunded(payment, "REFUSED").await;
    stack
        .refund_is_changed(
            both,
            "amount = amount + 1, merchant_share = merchant_share + 1",
        )
        .await;
    let old = stack.refunded(payment, "SUCCEEDED").await;
    stack
        .in_the_ledger(
            "DELETE FROM ledger_command WHERE business_id = $1",
            &stack.refund_key(old).await,
        )
        .await;

    let pass = stack.compared(&worker).await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "findings"), 8);
    assert_eq!(refund_counts(&pass), [7, 0, 0, 7, 0]);
    let found = kinds(&[
        (missing, "REFUND_WITHOUT_AN_ENTRY"),
        (refused, "ENTRY_OF_A_REFUND_NOT_MADE"),
        (homeless, "ENTRY_OF_A_REFUND_NOT_MADE"),
        (waiting, "ENTRY_OF_A_REFUND_NOT_MADE"),
        (differing, "REFUND_DIFFERS"),
        (both, "ENTRY_OF_A_REFUND_NOT_MADE"),
        (both, "REFUND_DIFFERS"),
        (old, "REFUND_EVIDENCE_BROKEN"),
    ]);
    assert_eq!(stack.open_of_refunds().await, found);
    let (of_payment, of_ledger) = stack
        .refund_evidence(missing, "REFUND_WITHOUT_AN_ENTRY")
        .await;
    assert!(of_payment.starts_with("SUCCEEDED, "), "{of_payment}");
    assert_eq!(of_ledger, "NOTHING");
    let (_, of_ledger) = stack.refund_evidence(old, "REFUND_EVIDENCE_BROKEN").await;
    assert!(
        of_ledger.starts_with("DISAGREES, NO_COMMAND, "),
        "{of_ledger}"
    );

    let again = stack.ended(&worker).await;
    assert_eq!(again["result"], "MISMATCH");
    assert_eq!(count(&again, "findings"), 8);
    assert_eq!(refund_counts(&again), [7, 0, 0, 7, 0]);
    let kept = stack.refund_findings().await;
    assert_eq!(kept.len(), 8, "{kept:?}");
    assert!(kept.iter().all(|kept| kept.passes_seen == 2), "{kept:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_that_arrives_before_a_refund_without_a_wallet_is_closed_stays_the_same_finding() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "NO_WALLET_TO_RECEIVE").await;
    assert_eq!(stack.compared(&worker).await["result"], "PASS");

    stack.refund_is_recorded(refund).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let found = kinds(&[(refund, "ENTRY_OF_A_REFUND_NOT_MADE")]);
    assert_eq!(stack.open_of_refunds().await, found);
    let first = stack.refund_findings().await.pop().unwrap();

    stack.refund_becomes(refund, "REFUSED").await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let after = stack.refund_findings().await.pop().unwrap();
    assert_eq!(
        (after.finding_id, after.first_pass_id, after.passes_seen),
        (first.finding_id, first.first_pass_id, 2)
    );
    let (shown, _) = stack
        .refund_evidence(refund, "ENTRY_OF_A_REFUND_NOT_MADE")
        .await;
    assert!(shown.starts_with("REFUSED, "), "{shown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_that_moves_while_the_ledger_answers_is_judged_only_once_it_stands_still() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "REQUESTED").await;
    stack.reads_the_ceiling(&worker).await;

    let pass = stack.begun(&worker, Phase::ComparingRefunds).await;
    let pass = stack
        .step_of_the_refunds_while(&worker, &pass, async || {
            stack.refund_is_recorded(refund).await;
            stack.refund_becomes(refund, "SUCCEEDED").await;
        })
        .await;
    assert_eq!(refund_counts(&stack.pass().await), [1, 0, 0, 0, 1]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(refund, "REFUND_NOT_COMPARED")])
    );
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(refund_counts(&ended), [1, 1, 0, 0, 0]);
    let kept = stack.refund_findings().await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].cleared);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_that_was_asked_again_and_came_back_to_its_state_was_not_standing_still() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "NO_WALLET_TO_RECEIVE").await;
    stack.reads_the_ceiling(&worker).await;

    let pass = stack.begun(&worker, Phase::ComparingRefunds).await;
    let pass = stack
        .step_of_the_refunds_while(&worker, &pass, async || {
            stack
                .refund_is_changed(refund, "ledger_attempts = ledger_attempts + 1")
                .await;
        })
        .await;
    assert_eq!(refund_counts(&stack.pass().await), [1, 0, 0, 0, 1]);
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(refund_counts(&ended), [1, 0, 1, 0, 0]);
    assert_eq!(ended["result"], "PASS");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_is_not_judged_by_what_moves_it_in_no_way_and_is_deferred_by_what_does() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refunded(payment, "SUCCEEDED").await;
    for (change, moves) in [
        (
            "sweep_attempts = sweep_attempts + 1, last_tried_at = now()",
            false,
        ),
        (
            "memo = 'x', concluded_at = now(), public_id = gen_random_uuid()",
            false,
        ),
        ("payer_id = payer_id + 1", true),
        (
            "payer_id = payer_id - 1, merchant_id = merchant_id + 1",
            true,
        ),
        (
            "merchant_id = merchant_id - 1, amount = 1001, merchant_share = 976",
            true,
        ),
        ("amount = 1000, fee_back = 24, merchant_share = 976", true),
        (
            "fee_back = 25, merchant_share = 975, ledger_entry_key = 'other'",
            true,
        ),
        ("after_payout = true", true),
        ("asked_after_payout = true", true),
        ("refund_status = 'REFUSED'", true),
    ] {
        sqlx::query(
            "TRUNCATE payment_ledger_finding_action, payment_ledger_finding, payment_ledger_pass",
        )
        .execute(stack.pool())
        .await
        .unwrap();
        stack.reads_the_ceiling(&worker).await;
        let pass = stack.begun(&worker, Phase::ComparingRefunds).await;
        let pass = stack
            .step_of_the_refunds_while(&worker, &pass, async || {
                stack.refund_is_changed(refund, change).await;
            })
            .await;
        assert_eq!(
            count(&stack.pass().await, "refunds_not_compared"),
            i64::from(moves),
            "{change}"
        );
        worker.release(&pass).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_phases_of_the_payments_and_of_the_refunds_each_clear_only_what_they_judge() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.one("PAID").await;
    let refund = stack.refund(payment, "SUCCEEDED").await;
    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");
    let found = stack.refund_findings().await;
    assert_eq!(found.len(), 2, "{found:?}");
    let [of_payment, of_refund] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(of_payment.kind, "PAYMENT_WITHOUT_A_DEBIT");
    assert_eq!(of_refund.kind, "REFUND_WITHOUT_AN_ENTRY");

    stack.beside.is_debited_as(payment, &stack.terms).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    let kept = stack.refund_findings().await;
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert_eq!([kept[0].cleared, kept[1].cleared], [true, false]);
    assert_eq!(kept[1].first_pass_id, of_refund.first_pass_id);
    assert_eq!(kept[1].passes_seen, 2);

    stack.become_(&[payment], "FAILED").await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    sqlx::query(
        "INSERT INTO payment_ledger_finding (payment_id, kind, first_pass_id, last_pass_id, \
             payment_service, ledger) \
         SELECT $1, 'DEBIT_DIFFERS', max(pass_id), max(pass_id), '', '' FROM payment_ledger_pass",
    )
    .bind(payment)
    .execute(stack.pool())
    .await
    .unwrap();
    stack.refund_is_recorded(refund).await;
    stack.refund_becomes(refund, "SUCCEEDED").await;
    let pass = stack.begun(&worker, Phase::LookingBackAtRefunds).await;
    assert_eq!(
        stack.open_payments().await,
        named(&[
            (payment, "DEBIT_OF_A_FAILED_PAYMENT"),
            (payment, "REFUND_WITHOUT_AN_ENTRY")
        ])
    );
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(
        stack.open_payments().await,
        named(&[(payment, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_that_agrees_is_not_read_again_for_a_finding_of_its_refund() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "SUCCEEDED").await;
    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");
    let faults = &stack.beside.faults;
    faults.asked();
    faults.refunds.asked();

    let next = stack.ended(&worker).await;

    assert_eq!(counts(&next), [0; 5]);
    assert_eq!(faults.asked(), Vec::<Vec<String>>::new());
    assert_eq!(faults.refunds.asked(), [[refund.to_string()]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_refunds_of_one_payment_have_a_finding_each_and_one_mended_clears_one() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let missing = stack.refunds(payment, "SUCCEEDED", 2).await;
    for id in &missing {
        stack.refund_becomes(*id, "SUCCEEDED").await;
    }
    assert_eq!(count(&stack.compared(&worker).await, "findings"), 2);

    stack.refund_is_recorded(missing[0]).await;
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "findings"), 1);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(missing[1], "REFUND_WITHOUT_AN_ENTRY")])
    );
    assert_eq!(stack.refund_findings().await.len(), 2);

    stack.refund_is_recorded(missing[1]).await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open_of_refunds().await, []);
}

fn say(field: &'static str, value: Value) -> impl Fn(&mut Value) {
    move |answer| {
        for payment in answer["payments"].as_array_mut().unwrap() {
            payment[field] = value.clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refunds_that_give_back_more_than_the_payment_are_one_finding_of_the_payment() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let first = stack.refunded(payment, "SUCCEEDED").await;
    let second = stack.refunded(payment, "SUCCEEDED").await;
    let answers = &stack.beside.faults.refunds;
    answers.answers_follow(say("amount", json!(i64::MAX)));

    let pass = stack.compared(&worker).await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "findings"), 1);
    assert_eq!(refund_counts(&pass), [2, 2, 0, 0, 0]);
    let over = [(None, "REFUNDS_OVER_THE_PAYMENT".to_owned())];
    assert_eq!(stack.open_of_refunds().await, over);

    let later = stack.refunded(payment, "SUCCEEDED").await;
    stack.beside.faults.refunds.asked();
    stack.reads_the_ceiling(&worker).await;
    assert_eq!(answers.asked(), [[first.to_string()]]);
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(
        answers.asked(),
        [[first.to_string()], [later.to_string()]],
        "{second} agreed and is not read again"
    );
    let kept = stack.refund_findings().await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].passes_seen, 3);

    answers.answers_follow(say("reversedWhole", json!(true)));
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    answers.answers_follow(say("fee", json!(251)));
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    answers.answers_are_right();
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open_of_refunds().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_of_a_refund_whose_row_is_gone_is_found_until_the_ledger_has_nothing_of_it() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let gone = stack.refunded(payment, "REFUSED").await;
    let never = stack.refund(payment, "REQUESTED").await;
    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");

    sqlx::query("DELETE FROM refund")
        .execute(stack.pool())
        .await
        .unwrap();
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(refund_counts(&ended), [2, 1, 0, 1, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(gone, "REFUND_ENTRY_WITHOUT_A_REFUND")])
    );
    assert_eq!(
        stack
            .refund_evidence(gone, "REFUND_ENTRY_WITHOUT_A_REFUND")
            .await
            .0,
        "no refund"
    );
    assert!(gone < never);

    sqlx::query(
        "UPDATE payment_ledger_pass SET refund_compare_from = 0, refund_compared_to = 0, refund_compare_until = 0 \
         WHERE pass_id = (SELECT max(pass_id) FROM payment_ledger_pass)",
    )
    .execute(stack.pool())
    .await
    .unwrap();
    let from_the_start = stack.ended(&worker).await;
    assert_eq!(from_the_start["result"], "MISMATCH");
    assert_eq!(refund_counts(&from_the_start), [1, 0, 0, 1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_does_not_know_the_question_is_waited_for_and_never_read_as_nothing() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refunds = stack.refunds(payment, "SUCCEEDED", 3).await;
    stack.reads_the_ceiling(&worker).await;
    let answers = &stack.beside.faults.refunds;
    answers.fail_with(Some(StatusCode::NOT_FOUND));

    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    let pass = stack.pass().await;
    assert_eq!(pass["phase"], "COMPARING_REFUNDS");
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0]);
    assert_eq!(refund_counts(&pass), [0; 5]);
    stack.the_last_pass_was(1_801).await;
    let gave_up = stack.ended_as_it_is(&worker).await;
    assert_eq!(gave_up["result"], "INCOMPLETE");
    assert_eq!(gave_up["gave_up"], true);
    assert_eq!(refund_range(&gave_up), [0, 0, refunds[2], refunds[2]]);
    assert_eq!(stack.refund_findings().await, []);

    answers.fail_with(None);
    for id in &refunds {
        stack.refund_is_recorded(*id).await;
        stack.refund_becomes(*id, "SUCCEEDED").await;
    }
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(refund_counts(&next), [3, 3, 0, 0, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refunds_the_ledger_fails_for_are_not_compared_and_the_others_of_the_batch_are_judged() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let failing = stack.refund(payment, "SUCCEEDED").await;
    stack.refunds(payment, "REFUSED", 20).await;
    let answers = &stack.beside.faults.refunds;
    answers.fail_for([failing.to_string()]);

    let ended = stack.compared(&worker).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(refund_counts(&ended), [21, 20, 0, 0, 1]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(failing, "REFUND_NOT_COMPARED")])
    );
    let (_, why) = stack.refund_evidence(failing, "REFUND_NOT_COMPARED").await;
    assert!(why.contains("503"), "{why}");

    answers.fail_for([]);
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(failing, "REFUND_WITHOUT_AN_ENTRY")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_nobody_can_read_is_told_by_name_and_holds_up_no_other() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let missing = stack.refund(payment, "SUCCEEDED").await;
    let unknown = stack.refund(payment, "LOST").await;
    stack.reads_the_ceiling(&worker).await;

    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(refund_counts(&ended), [2, 0, 0, 1, 1]);
    assert_eq!(
        stack.beside.faults.refunds.asked(),
        [[missing.to_string()]],
        "a refund nobody can read is not asked for"
    );
    let (why, _) = stack.refund_evidence(unknown, "REFUND_NOT_COMPARED").await;
    assert!(
        why.contains("\"LOST\"") && why.contains(&unknown.to_string()),
        "{why}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_whose_lower_id_is_committed_late_is_compared_once_the_ceiling_has_waited() {
    let stack = Stack::start().await;
    let worker = stack.timed(
        "a",
        PassTiming {
            start_every: Duration::ZERO,
            ..PassTiming::default()
        },
    );
    let payment = stack.debited("PAID").await;
    let mut late = stack.pool().begin().await.unwrap();
    let lower: i64 = sqlx::query_scalar(
        "INSERT INTO refund (payment_id, merchant_id, payer_id, idempotency_key, amount, fee_back, \
             merchant_share, reason, requester_kind, requester, refund_status, requested_at) \
         SELECT payment_id, franchise_id, request_membership_id, 'late', 100, 0, 100, 'DUPLICATE', \
             'MERCHANT', 'key', 'SUCCEEDED', now() FROM payment WHERE payment_id = $1 RETURNING refund_id",
    )
    .bind(payment)
    .fetch_one(&mut *late)
    .await
    .unwrap();
    let higher = stack.refund(payment, "REFUSED").await;
    assert!(lower < higher);

    stack.reads_the_ceiling(&worker).await;
    stack.the_last_pass_was(350).await;
    let early = stack.ended_as_it_is(&worker).await;
    assert_eq!(refund_range(&early), [0, 0, 0, higher]);
    late.commit().await.unwrap();
    stack.the_last_pass_was(11).await;
    let pass = stack.ended(&worker).await;
    assert_eq!(refund_range(&pass), [0, higher, higher, higher]);
    assert_eq!(refund_counts(&pass), [2, 1, 0, 1, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(lower, "REFUND_WITHOUT_AN_ENTRY")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_that_keep_taking_the_refunds_from_each_other_count_each_once() {
    let stack = Stack::start().await;
    let payment = stack.debited("PAID").await;
    stack.refunds(payment, "REFUSED", 1_500).await;
    stack.refunds(payment, "SUCCEEDED", 300).await;
    stack.refunds(payment, "AWAITING_APPROVAL", 200).await;
    stack.reads_the_ceiling(&stack.worker("a")).await;
    stack.the_last_pass_was(3_601).await;
    let hourly = PassTiming {
        start_every: Duration::from_secs(3_600),
        ..AT_ONCE
    };
    let first = stack.timed("a", hourly);
    let pass = stack.begun(&first, Phase::ComparingRefunds).await;
    first.release(&pass).await.unwrap();
    stack.beside.faults.refunds.take(Duration::from_millis(20));
    let lost = Arc::new(AtomicUsize::new(0));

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
            sleep(Duration::from_millis(10)).await;
        }
        turning.join_next().await.unwrap().unwrap();
    })
    .await
    .expect("the two instances did not end the pass");
    turning.abort_all();

    let pass = stack.pass().await;
    assert_eq!(refund_counts(&pass), [2_000, 1_500, 200, 300, 0]);
    assert_eq!(count(&pass, "findings"), 300);
    assert_eq!(stack.passes().await, 2);
    let kept = stack.refund_findings().await;
    assert_eq!(kept.len(), 500);
    assert!(kept.iter().all(|kept| kept.passes_seen == 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_whose_lease_was_taken_while_the_ledger_answered_writes_no_refund() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "SUCCEEDED").await;
    stack.reads_the_ceiling(&first).await;
    let held = stack.begun(&first, Phase::ComparingRefunds).await;
    let answered = &stack.beside.faults.refunds.answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (first, held) = (first.clone(), held.clone());
        async move { first.step(&held).await }
    });
    timeout(ENDS_WITHIN, answered.reached())
        .await
        .expect("the step did not ask the ledger about refunds");
    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    let before = stack.everything_kept().await;
    answered.let_through();
    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    assert_eq!(stack.everything_kept().await, before);

    let (one, other) = tokio::join!(second.step(&taken), second.step(&taken));
    let mut stepped = [one.unwrap(), other.unwrap()];
    stepped.sort_by_key(|stepped| *stepped == Stepped::Lost);
    let [next, lost] = stepped;
    assert_eq!(lost, Stepped::Lost);
    let ended = stack.finished(&second, moved(next)).await;
    assert_eq!(refund_counts(&ended), [1, 0, 0, 1, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(refund, "REFUND_WITHOUT_AN_ENTRY")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_changes_no_refund_no_payment_and_no_record_of_the_ledger() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    stack.refund(payment, "SUCCEEDED").await;
    stack.refunded(payment, "NO_WALLET_TO_RECEIVE").await;
    stack.refund(payment, "REQUESTED").await;
    let kept = async || -> [Value; 2] {
        [
            sqlx::query_scalar(
                "SELECT jsonb_build_array((SELECT jsonb_agg(refund ORDER BY refund_id) FROM refund), \
                     (SELECT jsonb_agg(payment ORDER BY payment_id) FROM payment))",
            )
            .fetch_one(stack.pool())
            .await
            .unwrap(),
            sqlx::query_scalar(
                "SELECT jsonb_build_array((SELECT jsonb_agg(entry ORDER BY entry_key) FROM ledger_entry entry), \
                     (SELECT jsonb_agg(refund ORDER BY entry_key) FROM payment_refund refund))",
            )
            .fetch_one(stack.beside.money.pool())
            .await
            .unwrap(),
        ]
    };
    let before = kept().await;

    let pass = stack.compared(&worker).await;

    assert_eq!(refund_counts(&pass), [3, 0, 1, 2, 0]);
    assert_eq!(kept().await, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gauges_tell_the_age_of_the_oldest_open_refund_apart_from_that_of_a_payment() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let metrics = Metrics::default();
    let gauges = PassGauges::new(&metrics);
    let read = async || gauges.read(stack.pool()).await.unwrap();
    read().await;
    assert_eq!(gauge(&metrics, OLDEST_OPEN_REFUND), 0);

    let payment = stack.debited("PAID").await;
    for (status, hours) in [("NO_WALLET_TO_RECEIVE", 2), ("AWAITING_APPROVAL", 1)] {
        let id = stack.refund(payment, status).await;
        stack
            .refund_is_changed(
                id,
                &format!("requested_at = now() - interval '{hours} hours'"),
            )
            .await;
    }
    stack.compared(&worker).await;
    read().await;
    assert!((7_200..7_260).contains(&gauge(&metrics, OLDEST_OPEN_REFUND)));
    assert_eq!(gauge(&metrics, OLDEST_OPEN), 0);

    sqlx::query(
        "UPDATE refund SET refund_status = 'REFUSED' WHERE refund_status = 'NO_WALLET_TO_RECEIVE'",
    )
    .execute(stack.pool())
    .await
    .unwrap();
    read().await;
    assert!((3_600..3_660).contains(&gauge(&metrics, OLDEST_OPEN_REFUND)));
}

#[tokio::test]
async fn the_passes_and_findings_of_before_the_refunds_are_kept_as_they_were() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_TABLES_OF_BEFORE_THE_REFUNDS, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at, \
             phase, ended_at, findings, result, walked, walk_until, walk_bound_since, payments_read, not_compared) VALUES \
             (0, 5, 5, 5, now(), 'ENDED', now(), 0, 'PASS', true, '9', now(), 0, 0), \
             (5, 7, 7, 7, now(), 'ENDED', now(), 1, 'MISMATCH', true, '9', now(), 0, 0), \
             (7, 7, 7, 7, now(), 'ENDED', now(), 0, 'INCOMPLETE', true, '9', now(), 1, 1); \
         INSERT INTO payment_ledger_finding (payment_id, entry_key, posting_xid, kind, first_pass_id, \
             last_pass_id, payment_service, ledger) VALUES \
             (6, NULL, NULL, 'DEBIT_DIFFERS', 2, 2, 'p', 'l'), \
             (7, NULL, NULL, 'NOT_COMPARED', 3, 3, 'p', 'l'), \
             (NULL, 'a', '8', 'DEBIT_WITHOUT_A_PAYMENT', 2, 3, 'p', 'l'), \
             (NULL, 'b', '8', 'DEBIT_WITHOUT_A_PAYMENT', 2, 3, 'p', 'l'); \
         INSERT INTO payment_ledger_finding_action (finding_id, action, staff, reason_code, reason, \
             reference, payment_service, ledger) VALUES (1, 'ACCEPT', 's', 'OTHER', 'r', 'e', 'p', 'l'); \
         INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, \
             ceiling_read_at, phase) VALUES (7, 8, 9, 9, now(), 'COMPARING')",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let kept = "SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(kept) - 'refund_id' ORDER BY finding_id) \
             FROM payment_ledger_finding kept), \
         (SELECT jsonb_agg(taken ORDER BY action_id) FROM payment_ledger_finding_action taken), \
         (SELECT jsonb_agg(jsonb_build_array(result, phase, compared_to, payments_read) ORDER BY pass_id) \
             FROM payment_ledger_pass))";
    let before: Value = sqlx::query_scalar(kept)
        .fetch_one(&mut connection)
        .await
        .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let after: Value = sqlx::query_scalar(kept)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tables_refuse_a_finding_of_a_refund_without_its_refund_and_a_pass_that_hides_one() {
    let stack = Stack::start().await;
    let done = async |sql: String| {
        sqlx::query(AssertSqlSafe(sql))
            .execute(stack.pool())
            .await
            .map(|_| ())
    };
    let refused = async |sql: String| {
        let error = done(sql.clone()).await.expect_err(&sql).to_string();
        assert!(error.contains("payment_ledger_"), "{sql}: {error}");
    };
    let pass = "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at";
    let whole =
        format!("{pass}, walk_until, walk_bound_since, walked, phase, ended_at, findings, result");
    let ended = "VALUES (0, 0, 0, 0, now(), '9', now(), true, 'ENDED', now(), 0";
    for sql in [
        format!("{whole}, refunds_read, refunds_not_compared) {ended}, 'PASS', 1, 1)"),
        format!("{whole}, refunds_read) {ended}, 'PASS', 1)"),
        format!("{whole}, refund_compare_until, refund_ceiling_id) {ended}, 'PASS', 3, 3)"),
        format!(
            "{pass}, refund_compare_until, refund_ceiling_id) VALUES (0, 0, 0, 0, now(), 3, 2)"
        ),
        format!("{pass}, refund_compared_to) VALUES (0, 0, 0, 0, now(), 3)"),
    ] {
        refused(sql).await;
    }
    let pass_id: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "{whole}, refunds_read, refunds_matched) {ended}, 'PASS', 1, 1) RETURNING pass_id"
    )))
    .fetch_one(stack.pool())
    .await
    .unwrap();

    let found = |payment: &str, refund: &str, entry: &str, kind: &str| {
        let xid = if entry == "NULL" { "NULL" } else { "'9'" };
        format!(
            "INSERT INTO payment_ledger_finding (payment_service, ledger, first_pass_id, last_pass_id, \
             payment_id, refund_id, entry_key, posting_xid, kind) \
             VALUES ('', '', {pass_id}, {pass_id}, {payment}, {refund}, {entry}, {xid}, '{kind}')"
        )
    };
    for of_a_refund in [
        "REFUND_WITHOUT_AN_ENTRY",
        "ENTRY_OF_A_REFUND_NOT_MADE",
        "REFUND_DIFFERS",
        "REFUND_EVIDENCE_BROKEN",
        "REFUND_STILL_OPEN",
        "REFUND_NOT_COMPARED",
    ] {
        for refund in ["3", "4"] {
            done(found("7", refund, "NULL", of_a_refund)).await.unwrap();
            refused(found("7", refund, "NULL", of_a_refund)).await;
        }
        refused(found("7", "NULL", "NULL", of_a_refund)).await;
        refused(found("NULL", "3", "NULL", of_a_refund)).await;
        refused(found("NULL", "NULL", "'key'", of_a_refund)).await;
    }
    for of_a_payment in ["REFUNDS_OVER_THE_PAYMENT", "DEBIT_DIFFERS", "NOT_COMPARED"] {
        done(found("7", "NULL", "NULL", of_a_payment))
            .await
            .unwrap();
        refused(found("7", "NULL", "NULL", of_a_payment)).await;
        refused(found("7", "3", "NULL", of_a_payment)).await;
        refused(found("NULL", "NULL", "'key'", of_a_payment)).await;
    }
    let without = "REFUND_ENTRY_WITHOUT_A_REFUND";
    done(found("7", "3", "NULL", without)).await.unwrap();
    done(found("NULL", "NULL", "'key'", without)).await.unwrap();
    done(found("NULL", "NULL", "'other'", without))
        .await
        .unwrap();
    refused(found("NULL", "NULL", "'key'", without)).await;
    refused(found("7", "NULL", "NULL", without)).await;
    refused(found("7", "3", "'more'", without)).await;
    refused(found("NULL", "3", "'more'", without)).await;
}
