mod support;

use payment_service::{
    adapter::ledger_pass::{LedgerPass, PassTiming, Phase, Stepped},
    domain::debit_request_id,
};
use serde_json::Value;
use support::{
    beside::Paid,
    passes::{ENDS_WITHIN, READS_AGAIN, Stack, count, counts, moved, named, range},
    refunds::{kinds, refund_counts},
};
use tokio::time::timeout;

const A_STEP_READS: i64 = 200;
const ANOTHER_MERCHANT: &str = "UPDATE ledger_line SET account_owner = '987654' \
     WHERE entry_key = $1 AND account_type = 'MERCHANT_PAYABLES'";

async fn a_settled_payment(stack: &Stack) -> i64 {
    let id = stack.beside.paid_to(&stack.beside.a_merchant()).await;
    stack.beside.service.settle().await;
    assert_eq!(stack.beside.service.status_of(id).await, "SETTLED");
    id
}

async fn agreed(stack: &Stack, worker: &LedgerPass) -> Value {
    let pass = stack.compared(worker).await;
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(stack.findings().await, [], "{pass}");
    pass
}

fn place(lap: &Value) -> [i64; 4] {
    [
        "payments_read_to",
        "payments_until",
        "refunds_read_to",
        "refunds_until",
    ]
    .map(|column| count(lap, column))
}

fn read(lap: &Value) -> [i64; 2] {
    ["payments_read", "refunds_read"].map(|column| count(lap, column))
}

async fn the_incarnation_of_the_ledger_changes(stack: &Stack) {
    sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .execute(stack.beside.money.pool())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entries_of_an_old_payment_that_change_are_found_by_the_lap_and_not_by_what_a_pass_compares_of_the_new_payments()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let old = a_settled_payment(&stack).await;
    agreed(&stack, &hourly).await;
    stack
        .in_the_ledger(ANOTHER_MERCHANT, &debit_request_id(old))
        .await;
    stack
        .in_the_ledger(ANOTHER_MERCHANT, &format!("payout:{old}"))
        .await;

    let of_the_new = stack.ended(&hourly).await;

    assert_eq!(of_the_new["result"], "PASS", "{of_the_new}");
    assert_eq!(stack.findings().await, []);
    assert_eq!(stack.laps().await, [] as [Value; 0]);

    let pass = stack.ended(&reader).await;

    assert_eq!(
        stack.open_payments().await,
        named(&[(old, "LEDGER_EVIDENCE_BROKEN"), (old, "PAYOUT_DIFFERS")]),
        "{pass}"
    );
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    assert_eq!(count(&pass, "findings"), 2, "{pass}");
    assert_eq!(counts(&pass), [1, 0, 0, 1, 0], "{pass}");
    assert_eq!(range(&pass)[..2], [old, old], "{pass}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lap_over_payments_and_refunds_that_agree_finds_nothing_says_when_it_ended_and_the_next_one_begins_at_the_start()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let paid = stack.beside.paid().await;
    let before = stack.beside.refunded(&paid).await;
    stack.beside.service.settle().await;
    let after = stack.beside.refunded(&paid).await;
    let settled = a_settled_payment(&stack).await;
    let failed = stack.one("FAILED").await;
    agreed(&stack, &hourly).await;
    let refunds = [&before, &after].map(|refund| refund["refundId"].as_i64().unwrap());

    for lap_id in 1..=2 {
        let pass = stack.ended(&reader).await;

        assert_eq!(pass["result"], "PASS", "{pass}");
        assert_eq!(stack.findings().await, [], "{pass}");
        assert_eq!(counts(&pass), [3, 3, 0, 0, 0], "{pass}");
        assert_eq!(refund_counts(&pass), [2, 2, 0, 0, 0], "{pass}");
        assert_eq!(count(&pass, "lap_id"), lap_id, "{pass}");
        let laps = stack.laps().await;
        assert_eq!(laps.len() as i64, lap_id, "{laps:?}");
        let lap = &laps[laps.len() - 1];
        assert_eq!(place(lap), [failed, failed, refunds[1], refunds[1]]);
        assert_eq!(read(lap), [3, 2], "{lap}");
        assert!(
            lap["started_at"].as_str() <= lap["ended_at"].as_str(),
            "{lap}"
        );
        assert!(lap["ended_at"].is_string(), "{lap}");
        assert_eq!(lap["held_by"], Value::Null, "{lap}");
    }
    assert!(paid.payment_id < settled && settled < failed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_whose_time_for_the_old_payments_is_spent_ends_and_the_next_pass_goes_on_from_its_place()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let old = stack.these("FAILED", 450).await;
    agreed(&stack, &hourly).await;

    let pass = stack.leased(&reader).await;
    let pass = stack.reads_of_the_lap(&reader, pass, A_STEP_READS).await;
    stack.time_for_the_old_is_spent().await;
    let first = stack.finished(&reader, pass).await;

    assert_eq!(first["result"], "PASS", "{first}");
    assert_eq!(counts(&first), [200, 200, 0, 0, 0], "{first}");
    let lap = stack.lap().await;
    assert_eq!(place(&lap), [old[199], old[449], 0, 0]);
    assert_eq!(lap["ended_at"], Value::Null, "{lap}");

    let pass = stack.leased(&reader).await;
    let pass = stack.reads_of_the_lap(&reader, pass, A_STEP_READS).await;
    stack.time_for_the_old_is_spent().await;
    let second = stack.finished(&reader, pass).await;

    assert_eq!(counts(&second), [200, 200, 0, 0, 0], "{second}");
    assert_eq!(place(&stack.lap().await)[0], old[399]);

    let third = stack.ended(&reader).await;

    assert_eq!(counts(&third), [50, 50, 0, 0, 0], "{third}");
    let laps = stack.laps().await;
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(place(&laps[0]), [old[449], old[449], 0, 0]);
    assert_eq!(read(&laps[0]), [450, 0]);
    assert!(laps[0]["ended_at"].is_string());
    assert_eq!(
        [&first, &second, &third].map(|pass| count(pass, "lap_id")),
        [1, 1, 1]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_new_payments_are_compared_before_an_old_one_is_read_and_also_by_a_pass_that_has_no_time_for_the_old()
 {
    let stack = Stack::start().await;
    let hourly = stack.worker("a");
    let old = stack.these("FAILED", 450).await;
    agreed(&stack, &hourly).await;
    let reader = stack.reader("b");
    let late = stack.timed(
        "c",
        PassTiming {
            reads_again_until_it_is: std::time::Duration::ZERO,
            ..READS_AGAIN
        },
    );

    let new = stack.debited("FAILED").await;
    stack.reads_the_ceiling(&hourly).await;
    let mut pass = stack.leased(&reader).await;
    while stack.pass().await["lap_id"].is_null() {
        assert_eq!(stack.laps().await, [] as [Value; 0]);
        if pass.phase == Phase::LookingAgainAtRefunds {
            let compared = stack.pass().await;
            assert_eq!(range(&compared)[..3], [old[449], new, new], "{compared}");
            assert_eq!(counts(&compared), [1, 0, 0, 1, 0], "{compared}");
            assert_eq!(
                stack.open_payments().await,
                named(&[(new, "DEBIT_OF_A_FAILED_PAYMENT")])
            );
        }
        pass = moved(reader.step(&pass).await.unwrap());
    }
    assert_eq!(pass.phase, Phase::LookingAgainAtRefunds);
    stack.time_for_the_old_is_spent().await;
    let ended = stack.finished(&reader, pass).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(place(&stack.lap().await)[0], 0);

    for (worker, another) in [(&hourly, "PAID"), (&late, "REQUESTED")] {
        let new = stack.debited(another).await;
        let pass = stack.compared(worker).await;
        assert_eq!(range(&pass)[1..3], [new, new], "{pass}");
        assert_eq!(pass["lap_id"], Value::Null, "{pass}");
        assert_eq!(place(&stack.lap().await)[0], 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_of_the_lap_by_an_instance_whose_lease_was_taken_writes_nothing_and_each_old_payment_is_read_once()
 {
    let stack = Stack::start().await;
    let (first, second) = (stack.reader("a"), stack.reader("b"));
    let old = stack.these("FAILED", 450).await;
    agreed(&stack, &stack.worker("c")).await;

    let pass = stack.leased(&first).await;
    let held = stack.reads_of_the_lap(&first, pass, A_STEP_READS).await;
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
    let taken = moved(second.step(&taken).await.unwrap());
    let before = stack.everything_kept().await;
    answered.let_through();

    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    assert_eq!(stack.everything_kept().await, before);
    assert_eq!(place(&stack.lap().await)[0], old[399]);

    let ended = stack.finished(&second, taken).await;
    assert_eq!(counts(&ended), [450, 450, 0, 0, 0], "{ended}");
    assert_eq!(read(&stack.lap().await), [450, 0]);
    assert_eq!(stack.findings().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_an_instance_without_the_lap_ends_or_runs_alone_leaves_the_place_and_compares_the_new_payments()
 {
    let stack = Stack::start().await;
    let (of_the_release_before, reader) = (stack.worker("a"), stack.reader("b"));
    let old = stack.these("FAILED", 450).await;
    agreed(&stack, &of_the_release_before).await;

    let pass = stack.leased(&reader).await;
    stack.reads_of_the_lap(&reader, pass, A_STEP_READS).await;
    stack.lease_runs_out().await;
    let taken_over = stack.ended_as_it_is(&of_the_release_before).await;

    assert_eq!(taken_over["result"], "PASS", "{taken_over}");
    assert_eq!(counts(&taken_over), [200, 200, 0, 0, 0], "{taken_over}");
    assert_eq!(place(&stack.lap().await)[0], old[199]);

    let new = stack.debited("PAID").await;
    let alone = stack.compared(&of_the_release_before).await;

    assert_eq!(range(&alone), [old[449], new, new, new], "{alone}");
    assert_eq!(counts(&alone), [1, 1, 0, 0, 0], "{alone}");
    assert_eq!(alone["lap_id"], Value::Null, "{alone}");
    assert_eq!(place(&stack.lap().await)[0], old[199]);

    let goes_on = stack.ended(&reader).await;

    assert_eq!(counts(&goes_on), [250, 250, 0, 0, 0], "{goes_on}");
    let laps = stack.laps().await;
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(place(&laps[0])[..2], [old[449], old[449]]);
    assert_eq!(read(&laps[0]), [450, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_went_back_is_compared_from_the_start_by_the_pass_that_sees_it_and_the_lap_keeps_its_place()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let settled = a_settled_payment(&stack).await;
    let old = stack.these("FAILED", 450).await;
    agreed(&stack, &hourly).await;
    let pass = stack.leased(&reader).await;
    let pass = stack.reads_of_the_lap(&reader, pass, A_STEP_READS).await;
    stack.time_for_the_old_is_spent().await;
    stack.finished(&reader, pass).await;
    let before = stack.lap().await;
    assert_eq!(place(&before)[..2], [old[198], old[449]]);

    the_incarnation_of_the_ledger_changes(&stack).await;
    stack
        .in_the_ledger(ANOTHER_MERCHANT, &format!("payout:{settled}"))
        .await;
    let pass = stack.leased(&reader).await;
    let mut pass = moved(reader.step(&pass).await.unwrap());
    while pass.phase != Phase::LookingAgainAtRefunds {
        pass = moved(reader.step(&pass).await.unwrap());
    }

    let seen = stack.pass().await;
    assert_eq!(seen["ledger_went_back"], true, "{seen}");
    assert_eq!(range(&seen)[..2], [0, old[449]], "{seen}");
    assert_eq!(counts(&seen), [451, 450, 0, 1, 0], "{seen}");
    assert_eq!(
        stack.open_payments().await,
        named(&[(settled, "PAYOUT_DIFFERS")])
    );
    assert_eq!(stack.lap().await, before);

    let ended = stack.finished(&reader, pass).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [702, 701, 0, 1, 0], "{ended}");
    let laps = stack.laps().await;
    assert_eq!(laps.len(), 1, "{laps:?}");
    assert_eq!(place(&laps[0])[..2], [old[449], old[449]]);
    assert_eq!(read(&laps[0]), [451, 0]);
    assert_eq!(laps[0]["started_at"], before["started_at"]);

    let next = stack.ended(&reader).await;
    assert_eq!(count(&next, "lap_id"), 2, "{next}");
    assert_eq!(range(&next)[0], old[449], "{next}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_does_not_tell_the_payouts_holds_the_lap_where_it_is_until_it_tells_them() {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let old = [
        a_settled_payment(&stack).await,
        a_settled_payment(&stack).await,
    ];
    agreed(&stack, &hourly).await;
    stack.beside.faults.answers_follow(|answer| {
        for payment in answer["payments"].as_array_mut().unwrap() {
            payment.as_object_mut().unwrap().remove("payout");
        }
    });

    for _ in 0..2 {
        let held = stack.ended(&reader).await;

        assert_eq!(held["result"], "PASS", "{held}");
        assert_eq!(counts(&held), [0; 5], "{held}");
        let lap = stack.lap().await;
        assert_eq!(place(&lap)[..2], [0, old[1]]);
        assert_eq!(
            lap["held_by"], "the ledger did not tell the payouts of the payments",
            "{lap}"
        );
        assert_eq!(count(&held, "lap_id"), 1, "{held}");
    }

    stack.beside.faults.answers_are_right();
    let read_again = stack.ended(&reader).await;

    assert_eq!(counts(&read_again), [2, 2, 0, 0, 0], "{read_again}");
    let lap = stack.lap().await;
    assert_eq!(place(&lap)[..2], [old[1], old[1]]);
    assert_eq!(lap["held_by"], Value::Null, "{lap}");
    assert!(lap["ended_at"].is_string(), "{lap}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_payment_that_moves_while_the_lap_reads_it_is_left_not_compared_and_the_next_pass_reads_it_first()
 {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let old = stack.these("FAILED", 3).await;
    agreed(&stack, &hourly).await;

    let mut pass = stack.leased(&reader).await;
    while stack.pass().await["lap_id"].is_null() {
        pass = moved(reader.step(&pass).await.unwrap());
    }
    let pass = stack
        .step_while_they_become(&reader, &pass, &old[1..2], "PAID")
        .await;
    let ended = stack.finished(&reader, pass).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [3, 2, 0, 0, 1], "{ended}");
    assert_eq!(
        stack.open_payments().await,
        named(&[(old[1], "NOT_COMPARED")])
    );
    assert_eq!(place(&stack.lap().await)[..2], [old[2], old[2]]);

    let next = stack.ended(&hourly).await;

    assert_eq!(next["result"], "MISMATCH", "{next}");
    assert_eq!(
        stack.open_payments().await,
        named(&[(old[1], "PAYMENT_WITHOUT_A_DEBIT")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_entry_of_an_old_refund_that_is_lost_is_found_by_the_lap_after_the_payments() {
    let stack = Stack::start().await;
    let (hourly, reader) = (stack.worker("a"), stack.reader("b"));
    let paid = stack.beside.paid().await;
    let kept = stack.beside.refunded(&paid).await["refundId"]
        .as_i64()
        .unwrap();
    let lost = stack
        .beside
        .refunded(&Paid {
            merchant: paid.merchant.clone(),
            credential: paid.credential.clone(),
            payment_id: paid.payment_id,
        })
        .await["refundId"]
        .as_i64()
        .unwrap();
    agreed(&stack, &hourly).await;
    stack.the_ledger_loses(&stack.refund_key(lost).await).await;

    let of_the_new = stack.ended(&hourly).await;
    assert_eq!(of_the_new["result"], "PASS", "{of_the_new}");
    assert_eq!(stack.open_of_refunds().await, []);

    let pass = stack.ended(&reader).await;

    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    assert_eq!(refund_counts(&pass), [2, 1, 0, 1, 0], "{pass}");
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(lost, "REFUND_WITHOUT_AN_ENTRY")])
    );
    let lap = stack.lap().await;
    assert_eq!(place(&lap), [paid.payment_id, paid.payment_id, lost, lost]);
    assert_eq!(read(&lap), [1, 2]);
    assert!(kept < lost);
}
