mod support;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use jaypay_common::{jobs::Placement, metrics::Metrics, workers::Workers};
use payment_service::{
    adapter::{
        ledger::PAYMENTS_ASKED_AT_ONCE,
        ledger_pass::{
            CHECKED, FINDINGS, JOB, OLDEST_OPEN, PassGauges, PassTiming, Phase, Stepped,
        },
    },
    check_payments_against_the_ledger, check_the_payments,
    domain::debit_request_id,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::{
    beside::{PRICE, Terms},
    passes::{
        AT_ONCE, ENDS_WITHIN, FEE, Finding, Stack, count, counts, gauge, moved, named, range,
    },
};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

const TAKEN_FROM_EACH_OTHER: usize = 5;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payments_that_agree_end_a_pass_as_pass_and_each_is_compared_by_one_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");

    let empty = stack.ended(&worker).await;
    assert_eq!(empty["result"], "PASS");
    assert_eq!(range(&empty), [0; 4]);
    assert_eq!(counts(&empty), [0; 5]);

    let first = stack.debited("PAID").await;
    let settled = stack.debited("SETTLED").await;
    stack.is_paid_out(settled, &stack.terms).await;
    let last = stack.one("FAILED").await;
    let reads = stack.ended(&worker).await;
    assert_eq!(range(&reads), [0, 0, 0, last]);
    assert_eq!(counts(&reads), [0; 5]);
    let later = stack.debited("PAID").await;

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(range(&pass), [0, last, last, later]);
    assert_eq!(counts(&pass), [3, 3, 0, 0, 0]);
    assert!(first < last);
    let next = stack.ended(&worker).await;
    assert_eq!(range(&next), [last, later, later, later]);
    assert_eq!(counts(&next), [1, 1, 0, 0, 0]);
    let nothing_new = stack.ended(&worker).await;
    assert_eq!(range(&nothing_new), [later; 4]);
    assert_eq!(counts(&nothing_new), [0; 5]);
    assert_eq!(nothing_new["result"], "PASS");
    assert_eq!(stack.findings().await, []);
    assert!(!stack.sizes_asked().contains(&0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_starts_once_in_a_slot_of_its_schedule_and_compares_up_to_the_ceiling_the_last_one_read()
 {
    let stack = Stack::start().await;
    let hourly = stack.timed("a", stack.hourly().await);
    let id = stack.debited("PAID").await;

    stack.reads_the_ceiling(&hourly).await;
    assert_eq!(hourly.turn().await.unwrap(), None);
    stack.the_last_pass_was(1_500).await;
    assert_eq!(hourly.turn().await.unwrap(), None);
    stack.the_last_pass_was(600).await;
    let pass = stack.ended(&hourly).await;
    assert_eq!(range(&pass), [0, id, id, id]);
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0]);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ceiling_is_used_six_minutes_after_it_was_read_so_a_lower_id_committed_late_is_compared()
{
    let stack = Stack::start().await;
    let worker = stack.timed(
        "a",
        PassTiming {
            start_every: Duration::ZERO,
            ..PassTiming::default()
        },
    );
    let mut late = stack.pool().begin().await.unwrap();
    let lower: i64 = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at) \
         VALUES (gen_random_uuid()::text, 7, 8, 100, 300, 3, 97, 'PAID', now()) RETURNING payment_id",
    )
    .fetch_one(&mut *late)
    .await
    .unwrap();
    let higher = stack.debited("PAID").await;
    assert!(lower < higher);

    stack.reads_the_ceiling(&worker).await;
    for (seconds, compares) in [(0, false), (350, false), (11, true)] {
        if compares {
            late.commit().await.unwrap();
            late = stack.pool().begin().await.unwrap();
        }
        stack.the_last_pass_was(seconds).await;
        let pass = stack.ended_as_it_is(&worker).await;
        let until = if compares { higher } else { 0 };
        assert_eq!(range(&pass), [0, until, until, higher], "{seconds}");
        assert_eq!(count(&pass, "payments_read"), i64::from(compares) * 2);
        let kept: Vec<(i64, String)> = if compares {
            named(&[(lower, "PAYMENT_WITHOUT_A_DEBIT")])
        } else {
            Vec::new()
        };
        assert_eq!(stack.open().await, kept);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_whose_answer_was_lost_stays_open_and_is_looked_at_by_every_pass_until_it_ends() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let lost = stack.beside.dies_before_its_debit(&stack.terms).await;
    stack.beside.is_debited_as(lost, &stack.terms).await;
    let fails = stack.debited("REQUESTED").await;

    let pass = stack.compared(&worker).await;
    assert_eq!(pass["result"], "PASS");
    assert_eq!(counts(&pass), [2, 0, 2, 0, 0]);
    assert_eq!(count(&pass, "findings"), 0);
    assert_eq!(
        stack.open().await,
        named(&[(lost, "STILL_OPEN"), (fails, "STILL_OPEN")])
    );
    let (payment, ledger) = stack.evidence(lost).await;
    assert!(payment.starts_with("REQUESTED, "), "{payment}");
    assert!(ledger.starts_with("DEBITED, "), "{ledger}");

    let again = stack.ended(&worker).await;
    assert_eq!(counts(&again), [2, 0, 2, 0, 0]);
    assert!(
        stack
            .findings()
            .await
            .iter()
            .all(|kept| kept.passes_seen == 2)
    );

    stack.beside.service.sweep().await;
    assert_eq!(stack.beside.service.status_of(lost).await, "PAID");
    stack.become_(&[fails], "FAILED").await;
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [2, 1, 0, 1, 0]);
    assert_eq!(
        stack.open().await,
        named(&[(fails, "DEBIT_OF_A_FAILED_PAYMENT")])
    );
    assert_eq!(counts(&stack.ended(&worker).await), [1, 0, 0, 1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_payments_whose_amounts_the_ledger_exchanged_are_found_by_a_pass_while_the_totals_agree()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let dearer = Terms {
        price: 2 * PRICE,
        fee: 2 * FEE,
        ..stack.terms.clone()
    };
    let ids = [
        stack
            .beside
            .paid_but_debited_as(&dearer, &stack.terms)
            .await,
        stack
            .beside
            .paid_but_debited_as(&stack.terms, &dearer)
            .await,
    ];
    let agreeing = stack.debited("PAID").await;
    let service = &stack.beside.service;
    service.payments.reconcile_merchants().await.unwrap();
    let (status, totals) = service.get("/settlement/merchant-reconciliation").await;
    assert_eq!(status, StatusCode::OK, "{totals}");
    assert_eq!(totals["mismatches"], json!([]), "{totals}");

    let pass = stack.compared(&worker).await;

    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(counts(&pass), [3, 1, 0, 2, 0]);
    assert_eq!(count(&pass, "findings"), 2);
    assert_eq!(
        stack.open().await,
        named(&[(ids[0], "DEBIT_DIFFERS"), (ids[1], "DEBIT_DIFFERS")])
    );
    assert!(agreeing > ids[1]);
    let (payment, ledger) = stack.evidence(ids[0]).await;
    assert!(payment.contains("price 20000, fee 500"), "{payment}");
    assert!(ledger.contains("price 10000, fee 250"), "{ledger}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_is_seen_once_a_pass_cleared_once_mended_and_kept_anew_when_it_comes_back() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.one("PAID").await;
    let broken = stack.debited("PAID").await;
    let break_it = async || {
        sqlx::query("DELETE FROM ledger_command WHERE business_id = $1")
            .bind(debit_request_id(broken))
            .execute(stack.beside.money.pool())
            .await
            .unwrap();
    };
    break_it().await;
    let missing = |passes_seen, last_pass_id, cleared_pass_id| Finding {
        payment_id: id,
        kind: "PAYMENT_WITHOUT_A_DEBIT".to_owned(),
        passes_seen,
        first_pass_id: 2,
        last_pass_id,
        cleared_pass_id,
    };
    let of_the_missing = async || {
        stack
            .findings()
            .await
            .into_iter()
            .filter(|kept| kept.payment_id == id)
            .collect::<Vec<_>>()
    };

    let pass = stack.compared(&worker).await;
    assert_eq!(pass["result"], "MISMATCH");
    assert_eq!(count(&pass, "findings"), 2);
    assert_eq!(of_the_missing().await, [missing(1, 2, None)]);
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(of_the_missing().await, [missing(2, 3, None)]);
    let (_, ledger) = stack.evidence(broken).await;
    assert!(ledger.starts_with("DISAGREES, NO_COMMAND, {"), "{ledger}");

    stack.beside.is_debited_as(id, &stack.terms).await;
    assert_eq!(
        of_the_missing().await,
        [missing(2, 3, None)],
        "only a pass that looked clears it"
    );
    let mended = stack.ended(&worker).await;
    assert_eq!(counts(&mended), [2, 1, 0, 1, 0]);
    assert_eq!(of_the_missing().await, [missing(2, 3, Some(4))]);
    assert_eq!(
        stack.open().await,
        named(&[(broken, "LEDGER_EVIDENCE_BROKEN")])
    );

    stack.become_(&[broken], "FAILED").await;
    let other_kind = stack.ended(&worker).await;
    assert_eq!(count(&other_kind, "findings"), 1);
    assert_eq!(
        stack.open().await,
        named(&[(broken, "LEDGER_EVIDENCE_BROKEN")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_findings_than_one_question_holds_are_all_looked_at_again_by_the_next_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.these("PAID", 480).await;
    assert_eq!(counts(&stack.compared(&worker).await), [480, 0, 0, 480, 0]);
    stack.sizes_asked();

    let again = stack.ended(&worker).await;

    assert_eq!(counts(&again), [480, 0, 0, 480, 0]);
    assert_eq!(stack.sizes_asked(), [200, 200, 80]);
    let kept = stack.findings().await;
    assert_eq!(kept.len(), 480);
    assert!(kept.iter().all(|kept| kept.passes_seen == 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_gives_way_to_the_kind_the_payment_shows_now() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.one("PAID").await;
    stack.compared(&worker).await;
    assert_eq!(
        stack.open().await,
        named(&[(id, "PAYMENT_WITHOUT_A_DEBIT")])
    );

    let other = Terms {
        fee: FEE + 1,
        ..stack.terms.clone()
    };
    stack.beside.is_debited_as(id, &other).await;
    let pass = stack.ended(&worker).await;
    assert_eq!(count(&pass, "findings"), 1);
    assert_eq!(stack.open().await, named(&[(id, "DEBIT_DIFFERS")]));
    assert_eq!(stack.findings().await.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payments_settled_while_the_ledger_answers_are_judged_again_by_the_same_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let small = Terms {
        price: 100,
        fee: 3,
        ..stack.terms.clone()
    };
    let ids = stack.these_of(&small, "PAID", 200).await;
    for id in &ids {
        stack.beside.is_debited_as(*id, &small).await;
        stack.is_paid_out(*id, &small).await;
    }
    stack.reads_the_ceiling(&worker).await;

    let pass = stack.begun_comparing(&worker).await;
    let pass = stack
        .step_while_they_become(&worker, &pass, &ids, "SETTLED")
        .await;
    assert_eq!(counts(&stack.pass().await), [200, 0, 0, 0, 200]);
    let (payment, _) = stack.evidence(ids[199]).await;
    assert!(
        payment.starts_with("PAID, ") && payment.contains(" and SETTLED, "),
        "{payment}"
    );
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(counts(&ended), [200, 200, 0, 0, 0]);
    assert_eq!(ended["result"], "PASS");
    assert_eq!(stack.open().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_that_moves_at_both_looks_leaves_the_pass_incomplete_and_the_next_one_judges_it()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.debited("REQUESTED").await;
    stack.is_paid_out(id, &stack.terms).await;
    stack.reads_the_ceiling(&worker).await;

    let pass = stack.begun_comparing(&worker).await;
    let pass = stack
        .step_while_they_become(&worker, &pass, &[id], "PAID")
        .await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAgain);
    let pass = stack
        .step_while_they_become(&worker, &pass, &[id], "SETTLED")
        .await;
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [1, 0, 0, 0, 1]);
    assert_eq!(stack.open().await, named(&[(id, "NOT_COMPARED")]));

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS");
    assert_eq!(counts(&next), [1, 1, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_nobody_can_read_is_named_not_asked_for_and_holds_up_no_other() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let agreeing = stack.debited("PAID").await;
    let unknown = stack.debited("LOST").await;
    let missing = stack.one("PAID").await;
    stack.reads_the_ceiling(&worker).await;
    stack.sizes_asked();

    let pass = stack.ended(&worker).await;
    assert_eq!(pass["result"], "INCOMPLETE");
    assert_eq!(counts(&pass), [3, 1, 0, 1, 1]);
    assert_eq!(count(&pass, "findings"), 1);
    assert_eq!(
        stack.open().await,
        named(&[
            (unknown, "NOT_COMPARED"),
            (missing, "PAYMENT_WITHOUT_A_DEBIT")
        ])
    );
    let (why, _) = stack.evidence(unknown).await;
    assert!(why.contains("\"LOST\""), "{why}");
    assert_eq!(
        stack.beside.faults.asked(),
        [vec![debit_request_id(agreeing), debit_request_id(missing)]]
    );

    stack.beside.is_debited_as(missing, &stack.terms).await;
    assert_eq!(stack.ended(&worker).await["result"], "INCOMPLETE");
    stack.sizes_asked();
    assert_eq!(stack.ended(&worker).await["result"], "INCOMPLETE");
    assert_eq!(stack.sizes_asked(), Vec::<usize>::new());
    stack.become_(&[unknown], "PAID").await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payment_that_nobody_can_read_after_the_ledger_answered_is_not_compared() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.debited("PAID").await;
    stack.reads_the_ceiling(&worker).await;

    let pass = stack.begun_comparing(&worker).await;
    let pass = stack
        .step_while_they_become(&worker, &pass, &[id], "LOST")
        .await;
    assert_eq!(counts(&stack.pass().await), [1, 0, 0, 0, 1]);
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert!(stack.evidence(id).await.0.contains("\"LOST\""));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_stays_open_while_a_pass_cannot_compare_its_payment() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.one("PAID").await;
    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");

    stack.become_(&[id], "LOST").await;
    assert_eq!(stack.ended(&worker).await["result"], "INCOMPLETE");
    assert_eq!(
        stack.open().await,
        named(&[(id, "NOT_COMPARED"), (id, "PAYMENT_WITHOUT_A_DEBIT")])
    );

    stack.become_(&[id], "PAID").await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(
        stack.open().await,
        named(&[(id, "PAYMENT_WITHOUT_A_DEBIT")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_id_that_a_restored_database_gives_again_is_found_against_the_debit_of_the_first_payment()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.debited("PAID").await;
    assert_eq!(stack.compared(&worker).await["result"], "PASS");

    for statement in [
        "TRUNCATE payment_ledger_finding_action, payment_ledger_finding, payment_ledger_pass"
            .to_owned(),
        format!("DELETE FROM payment WHERE payment_id = {id}"),
        format!("ALTER TABLE payment ALTER COLUMN payment_id RESTART WITH {id}"),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(stack.pool())
            .await
            .unwrap();
    }
    let again: i64 = sqlx::query_scalar(
        "INSERT INTO payment (request_id, request_membership_id, franchise_id, request_price, \
         fee_rate_basis_points, fee, payout, payment_status, requested_at) \
         VALUES (gen_random_uuid()::text, 7, 8, 100, 300, 3, 97, 'PAID', now()) RETURNING payment_id",
    )
    .fetch_one(stack.pool())
    .await
    .unwrap();
    assert_eq!(again, id);

    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, named(&[(id, "DEBIT_DIFFERS")]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_that_keep_taking_the_pass_from_each_other_count_and_find_everything_once() {
    let stack = Stack::start().await;
    let agreeing = stack.these("FAILED", 1_500).await;
    let differing = stack.these("PAID", 300).await;
    let open = stack.these("REQUESTED", 200).await;
    stack.reads_the_ceiling(&stack.worker("a")).await;
    stack.beside.faults.take(Duration::from_millis(20));
    stack.the_last_pass_was(3601).await;
    let hourly = stack.hourly().await;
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
    let all = [agreeing.len(), open.len(), differing.len()].map(|many| many as i64);
    assert_eq!(counts(&pass), [2_000, all[0], all[1], all[2], 0]);
    assert_eq!(count(&pass, "findings"), 300);
    assert_eq!(stack.passes().await, 2);
    let kept = stack.findings().await;
    assert_eq!(kept.len(), 500);
    assert!(kept.iter().all(|kept| kept.passes_seen == 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_taken_twice_at_once_by_the_holder_of_the_lease_is_written_once() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.one("PAID").await;
    stack.reads_the_ceiling(&worker).await;
    let pass = stack.begun_comparing(&worker).await;

    let (one, other) = tokio::join!(worker.step(&pass), worker.step(&pass));
    let mut stepped = [one.unwrap(), other.unwrap()];
    stepped.sort_by_key(|stepped| *stepped == Stepped::Lost);
    let [first, second] = stepped;
    assert_eq!(second, Stepped::Lost);
    assert_eq!(worker.step(&pass).await.unwrap(), Stepped::Lost);
    assert_eq!(counts(&stack.pass().await), [1, 0, 0, 1, 0]);
    let ended = stack.finished(&worker, moved(first)).await;
    assert_eq!(counts(&ended), [1, 0, 0, 1, 0]);
    let kept = stack.findings().await;
    assert_eq!((kept.len(), kept[0].payment_id), (1, id));
    assert_eq!(kept[0].passes_seen, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_goes_on_from_its_last_step_when_an_instance_dies_in_the_middle_of_one() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    stack.these("FAILED", 200).await;
    let missing = stack.these("PAID", 150).await;
    stack.reads_the_ceiling(&first).await;
    let pass = stack.begun_comparing(&first).await;
    let pass = moved(first.step(&pass).await.unwrap());
    assert_eq!(counts(&stack.pass().await), [200, 200, 0, 0, 0]);

    let answered = &stack.beside.faults.answered;
    answered.hold_the_next();
    let dying = tokio::spawn({
        let (first, pass) = (first.clone(), pass.clone());
        async move { first.step(&pass).await }
    });
    timeout(ENDS_WITHIN, answered.reached())
        .await
        .expect("the step did not ask the ledger");
    dying.abort();
    assert!(dying.await.unwrap_err().is_cancelled());
    answered.let_through();
    assert_eq!(second.turn().await.unwrap(), None);
    stack.lease_runs_out().await;

    let turned = second.turn().await.unwrap();
    assert!(matches!(turned, Some(Stepped::Ended(_))), "{turned:?}");
    let ended = stack.pass().await;
    assert_eq!(stack.passes().await, 2);
    assert_eq!(counts(&ended), [350, 200, 0, 150, 0]);
    assert_eq!(count(&ended, "findings"), missing.len() as i64);
    assert_eq!(stack.open().await.len(), 150);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_handed_over_at_every_step_finds_what_one_instance_does() {
    let stack = Stack::start().await;
    let workers = [stack.worker("a"), stack.worker("b")];
    stack.these("FAILED", 250).await;
    stack.these("PAID", 3).await;
    stack.one("REQUESTED").await;
    stack.reads_the_ceiling(&workers[0]).await;

    let mut steps = 0;
    loop {
        let worker = &workers[steps % 2];
        let pass = worker.leased().await.unwrap().unwrap();
        assert_eq!(stack.pass().await["leased_by"], ["a", "b"][steps % 2]);
        steps += 1;
        match worker.step(&pass).await.unwrap() {
            Stepped::Moved(pass) => worker.release(&pass).await.unwrap(),
            Stepped::Ended(_) => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(steps >= 5, "{steps}");
    let pass = stack.pass().await;
    assert_eq!(stack.passes().await, 2);
    assert_eq!(counts(&pass), [254, 250, 1, 3, 0]);
    assert_eq!(pass["result"], "MISMATCH");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_one_pass_is_open_and_an_instance_whose_lease_was_taken_writes_nothing() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let mut starting = stack.pool().begin().await.unwrap();
    sqlx::query(
        "INSERT INTO payment_ledger_pass (lease_id, leased_by, leased_until, compare_from, \
         compared_to, compare_until, ceiling_id, ceiling_read_at) \
         VALUES (gen_random_uuid(), 'c', now() + interval '5 minutes', 0, 0, 0, 0, now())",
    )
    .execute(&mut *starting)
    .await
    .unwrap();
    let overlapping = tokio::spawn({
        let second = second.clone();
        async move { second.leased().await }
    });
    sleep(Duration::from_millis(500)).await;
    assert!(!overlapping.is_finished());
    starting.commit().await.unwrap();
    assert_eq!(overlapping.await.unwrap().unwrap(), None);
    assert_eq!(stack.passes().await, 1);
    stack.lease_runs_out().await;
    stack.ended(&first).await;
    stack.one("PAID").await;
    stack.compared(&first).await;
    stack.one("PAID").await;
    stack.reads_the_ceiling(&first).await;

    let held = stack.begun_comparing(&first).await;
    assert_eq!(second.leased().await.unwrap(), None);
    let answered = &stack.beside.faults.answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (first, held) = (first.clone(), held.clone());
        async move { first.step(&held).await }
    });
    timeout(ENDS_WITHIN, answered.reached())
        .await
        .expect("the step did not ask the ledger");
    stack.lease_runs_out().await;
    let taken = second.leased().await.unwrap().unwrap();
    let (before, found) = (stack.pass().await, stack.findings().await);
    answered.let_through();
    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    first.release(&held).await.unwrap();
    assert_eq!(stack.pass().await, before);
    assert_eq!(stack.findings().await, found);

    let last = moved(second.step(&taken).await.unwrap());
    let last = moved(second.step(&last).await.unwrap());
    stack.lease_runs_out().await;
    let taken_again = first.leased().await.unwrap().unwrap();
    let before = stack.pass().await;
    assert_eq!(second.step(&last).await.unwrap(), Stepped::Lost);
    assert_eq!(stack.pass().await, before);
    let ended = stack.finished(&first, taken_again).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "findings"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_ledger_is_asked_for_half_as_many_and_the_pass_goes_on_where_it_waited() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack
        .these("FAILED", i32::try_from(PAYMENTS_ASKED_AT_ONCE).unwrap() + 5)
        .await;
    stack.reads_the_ceiling(&worker).await;
    let faults = &stack.beside.faults;
    faults.fail_with(Some(StatusCode::SERVICE_UNAVAILABLE));

    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    assert_eq!(
        stack.sizes_asked(),
        [200, 100, 50, 25, 12, 6, 3, 1, 1],
        "the last is the question whether the ledger answers at all"
    );
    let stopped = stack.pass().await;
    assert_eq!(count(&stopped, "asks_failed"), 8);
    assert_eq!(stopped["lease_id"], Value::Null);
    assert_eq!(counts(&stopped), [0; 5]);
    let again = worker.turn().await.unwrap();
    assert!(matches!(again, Some(Stepped::Waits(_))), "{again:?}");
    assert_eq!(stack.pass().await, stopped);
    assert_eq!(stack.findings().await, []);

    faults.fail_with(None);
    stack.sizes_asked();
    let ended = stack.ended(&worker).await;
    assert_eq!(stack.sizes_asked(), [1, 200, 4]);
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [205, 205, 0, 0, 0]);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_the_ledger_leaves_waiting_too_long_ends_incomplete_and_the_next_one_goes_on() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids = stack.these("FAILED", 350).await;
    let missing = stack.one("PAID").await;
    stack.reads_the_ceiling(&worker).await;
    let faults = &stack.beside.faults;
    let pass = stack.begun_comparing(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    worker.release(&pass).await.unwrap();

    faults.fail_with(Some(StatusCode::NOT_FOUND));
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    stack.the_last_pass_was(1_790).await;
    let waiting = worker.turn().await.unwrap();
    assert!(matches!(waiting, Some(Stepped::Waits(_))), "{waiting:?}");
    stack.the_last_pass_was(11).await;
    let gave_up = stack.ended(&worker).await;
    assert_eq!(gave_up["result"], "INCOMPLETE");
    assert_eq!(gave_up["gave_up"], true);
    assert_eq!(range(&gave_up), [0, ids[199], missing, missing]);
    assert_eq!(counts(&gave_up), [200, 200, 0, 0, 0]);
    assert_eq!(count(&gave_up, "findings"), 0);
    assert_eq!(stack.findings().await, []);

    faults.fail_with(None);
    let next = stack.ended(&worker).await;
    assert_eq!(range(&next), [ids[199], missing, missing, missing]);
    assert_eq!(counts(&next), [151, 150, 0, 1, 0]);
    assert_eq!(next["result"], "MISMATCH");

    faults.fail_with(Some(StatusCode::NOT_FOUND));
    let impatient = stack.timed(
        "b",
        PassTiming {
            ledger_silent_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let looking_back = stack.ended(&impatient).await;
    assert_eq!(looking_back["result"], "INCOMPLETE");
    assert_eq!(count(&looking_back, "findings"), 0);
    assert_eq!(
        stack.open().await,
        named(&[(missing, "PAYMENT_WITHOUT_A_DEBIT")]),
        "a pass that did not look clears nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payments_the_ledger_fails_for_are_not_compared_and_the_others_of_the_batch_are_judged() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids = stack.these("FAILED", 200).await;
    stack.reads_the_ceiling(&worker).await;
    let failing = &ids[..3];
    stack
        .beside
        .faults
        .fail_for(failing.iter().map(|id| debit_request_id(*id)));

    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(counts(&ended), [200, 197, 0, 0, 3]);
    let left: Vec<(i64, &str)> = failing.iter().map(|id| (*id, "NOT_COMPARED")).collect();
    assert_eq!(stack.open().await, named(&left));
    assert!(stack.evidence(ids[0]).await.1.contains("503"));

    stack.beside.faults.fail_for([]);
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [3, 3, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gauges_tell_the_open_findings_by_kind_the_last_whole_pass_and_the_oldest_open_payment()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let metrics = Metrics::default();
    let gauges = PassGauges::new(&metrics);
    let read = async || gauges.read(stack.pool()).await.unwrap();
    let now = async || {
        sqlx::query_scalar::<_, i64>("SELECT floor(extract(epoch FROM now()))::bigint")
            .fetch_one(stack.pool())
            .await
            .unwrap()
    };
    let of = |kind: &str| gauge(&metrics, &format!("{FINDINGS}{{kind=\"{kind}\"}}"));

    read().await;
    assert_eq!(gauge(&metrics, CHECKED), 0);
    assert_eq!(gauge(&metrics, OLDEST_OPEN), 0);
    assert_eq!(of("DEBIT_OF_A_FAILED_PAYMENT"), 0);

    let unknown = stack.one("LOST").await;
    stack.compared(&worker).await;
    sqlx::query("UPDATE payment_ledger_pass SET result = 'INCOMPLETE', gave_up = true")
        .execute(stack.pool())
        .await
        .unwrap();
    stack.the_last_pass_was(3 * 3600).await;
    read().await;
    let three_hours_ago = now().await - 3 * 3600;
    let checked = gauge(&metrics, CHECKED);
    assert!(
        (three_hours_ago - 20..=three_hours_ago).contains(&checked),
        "{checked}"
    );
    assert_eq!(of("PAYMENT_WITHOUT_A_DEBIT"), 0);
    stack.become_(&[unknown], "FAILED").await;

    let missing = stack.these("PAID", 2).await;
    stack.debited("FAILED").await;
    let open = stack.these("REQUESTED", 2).await;
    sqlx::query(
        "UPDATE payment SET requested_at = now() - interval '2 hours' WHERE payment_id = $1",
    )
    .bind(open[1])
    .execute(stack.pool())
    .await
    .unwrap();
    let before = now().await;
    assert_eq!(stack.compared(&worker).await["result"], "MISMATCH");
    read().await;
    assert_eq!(of("PAYMENT_WITHOUT_A_DEBIT"), missing.len() as i64);
    assert_eq!(of("DEBIT_OF_A_FAILED_PAYMENT"), 1);
    assert_eq!(of("DEBIT_DIFFERS"), 0);
    assert!((before..=now().await).contains(&gauge(&metrics, CHECKED)));
    assert!((7_200..7_260).contains(&gauge(&metrics, OLDEST_OPEN)));

    stack.become_(&open, "FAILED").await;
    read().await;
    assert_eq!(gauge(&metrics, OLDEST_OPEN), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_workers_of_the_service_run_a_pass_and_read_its_gauges() {
    let stack = Stack::start().await;
    let metrics = Metrics::default();
    check_payments_against_the_ledger(
        &Workers::new(&metrics),
        Placement::Here,
        (*stack.worker("a")).clone(),
        PassGauges::new(&metrics),
        stack.pool().clone(),
        Duration::from_millis(50),
    );
    stack.one("PAID").await;

    let found = format!("{FINDINGS}{{kind=\"PAYMENT_WITHOUT_A_DEBIT\"}} 1");
    for _ in 0..200 {
        if metrics.encode().contains(&found) {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("{}", metrics.encode());
}

const WATCH: &str = "watch-the-check-against-the-ledger";

fn workers_of(metrics: &Metrics) -> Vec<String> {
    let mut workers: Vec<String> = metrics
        .encode()
        .lines()
        .filter(|line| line.starts_with("jaypay_worker_panics"))
        .filter_map(|line| line.split("worker=\"").nth(1))
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_owned)
        .collect();
    workers.sort();
    workers
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_whose_jobs_run_apart_starts_no_check_and_the_jobs_start_the_check_alone() {
    let stack = Stack::start().await;
    let every = Duration::from_secs(60);
    let started = |placement: Placement| {
        let metrics = Metrics::default();
        check_payments_against_the_ledger(
            &Workers::new(&metrics),
            placement,
            (*stack.worker("a")).clone(),
            PassGauges::new(&metrics),
            stack.pool().clone(),
            every,
        );
        workers_of(&metrics)
    };
    assert_eq!(started(Placement::Here), [JOB, WATCH]);
    assert_eq!(started(Placement::Apart), [WATCH]);

    let jobs = Metrics::default();
    check_the_payments(
        &Workers::new(&jobs),
        (*stack.worker("a")).clone(),
        stack.pool().clone(),
        every,
    );
    assert_eq!(workers_of(&jobs), [JOB]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tables_of_a_pass_refuse_a_result_the_pass_did_not_show() {
    let stack = Stack::start().await;
    let refused = async |sql: String| {
        let refused = sqlx::query(AssertSqlSafe(sql.clone()))
            .execute(stack.pool())
            .await;
        let error = refused.expect_err(&sql).to_string();
        assert!(error.contains("payment_ledger_"), "{sql}: {error}");
    };
    let columns = "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at";
    let ended = format!("{columns}, phase, ended_at, findings, result");
    for sql in [
        format!("{ended}) VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 0, 'MISMATCH')"),
        format!("{ended}) VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 1, 'PASS')"),
        format!("{ended}) VALUES (0, 0, 0, 0, now(), 'COMPARING', now(), 0, 'PASS')"),
        format!("{ended}) VALUES (0, 3, 5, 5, now(), 'ENDED', now(), 0, 'PASS')"),
        format!("{ended}, gave_up) VALUES (0, 3, 5, 5, now(), 'ENDED', now(), 0, 'PASS', true)"),
        format!(
            "{ended}, not_compared, payments_read) VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 0, 'PASS', 1, 1)"
        ),
        format!("{ended}, matched) VALUES (0, 0, 0, 0, now(), 'ENDED', now(), 0, 'PASS', 1)"),
        format!("{columns}, gave_up) VALUES (0, 0, 0, 0, now(), true)"),
        format!("{columns}, lease_id) VALUES (0, 0, 0, 0, now(), gen_random_uuid())"),
        format!("{columns}, asks_failed) VALUES (0, 0, 0, 0, now(), 9)"),
        format!("{columns}) VALUES (3, 2, 5, 5, now())"),
        format!("{columns}) VALUES (0, 6, 5, 6, now())"),
        format!("{columns}) VALUES (0, 0, 5, 4, now())"),
    ] {
        refused(sql).await;
    }
    let insert = async |sql: String| -> i64 {
        sqlx::query_scalar(AssertSqlSafe(sql))
            .fetch_one(stack.pool())
            .await
            .unwrap()
    };
    let before = insert(format!(
        "{ended}, gave_up) VALUES (0, 3, 5, 5, now(), 'ENDED', now(), 0, 'INCOMPLETE', true) RETURNING pass_id"
    ))
    .await;
    let open = insert(format!(
        "{columns}) VALUES (3, 3, 5, 5, now()) RETURNING pass_id"
    ))
    .await;
    refused(format!("{columns}) VALUES (0, 0, 0, 0, now())")).await;

    let found = "INSERT INTO payment_ledger_finding (ledger, payment_service, payment_id, kind, first_pass_id, last_pass_id";
    insert(format!(
        "{found}) VALUES (repeat('a', 4000), repeat('a', 2000), 1, 'DEBIT_DIFFERS', {before}, {open}) RETURNING finding_id"
    ))
    .await;
    for sql in [
        format!("{found}) VALUES ('', '', 1, 'DEBIT_DIFFERS', {open}, {open})"),
        format!("{found}) VALUES ('', '', 2, 'ANOTHER', {open}, {open})"),
        format!("{found}) VALUES ('', '', 2, 'DEBIT_DIFFERS', {open}, {before})"),
        format!("{found}) VALUES (repeat('a', 4001), '', 2, 'DEBIT_DIFFERS', {open}, {open})"),
        format!("{found}) VALUES ('', repeat('a', 2001), 2, 'DEBIT_DIFFERS', {open}, {open})"),
        format!("{found}, passes_seen) VALUES ('', '', 2, 'DEBIT_DIFFERS', {open}, {open}, 2)"),
        format!(
            "{found}, cleared_pass_id) VALUES ('', '', 2, 'DEBIT_DIFFERS', {open}, {open}, {open})"
        ),
        format!(
            "{found}, cleared_pass_id, cleared_at) VALUES ('', '', 2, 'DEBIT_DIFFERS', {open}, {open}, {before}, now())"
        ),
    ] {
        refused(sql).await;
    }
}
