mod support;

use remittance_service::adapter::{
    ledger::REMITTANCES_ASKED_AT_ONCE,
    ledger_pass::{Phase, Stepped},
};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::passes::{
    AMOUNT, READS_AGAIN, Sent, Stack, Swapped, count, counts, credit_of, debit_of, moved,
};
use uuid::Uuid;

const NONE: [Uuid; 0] = [];
const SMALL: i64 = 24_000;
const LARGE: i64 = 76_000;
const GIVEN_UP: &str = "the ledger went back or is another ledger";
const AT_ONCE: i64 = REMITTANCES_ASKED_AT_ONCE as i64;

fn found(id: impl ToString, kind: &str) -> (String, String) {
    (id.to_string(), kind.to_owned())
}

fn sorted<Kept: Ord>(mut kept: Vec<Kept>) -> Vec<Kept> {
    kept.sort();
    kept
}

impl Stack {
    async fn agreed_long_ago(&self, amounts: &[i64]) -> Vec<Sent> {
        let mut sent = Vec::new();
        for amount in amounts {
            sent.push(self.completed(*amount).await);
        }
        let pass = self.ended(&self.worker("the-hour")).await;
        assert_eq!(pass["result"], "PASS", "{pass}");
        assert_eq!(self.listed().await, NONE);
        sent
    }

    async fn lap_numbered(&self, lap_id: i64) -> Value {
        sqlx::query_scalar(
            "SELECT to_jsonb(lap) - 'started_at' - 'moved_at' FROM remittance_ledger_lap lap WHERE lap_id = $1",
        )
        .bind(lap_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn two_remittances_that_left_the_list_and_whose_debits_were_swapped_in_the_ledger_are_both_found_by_the_lap_though_count_and_sum_are_the_same()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let sent = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    let [a, b] = [sent[0].id.to_string(), sent[1].id.to_string()];
    let whole = stack.journal_of_the_remittances().await;
    assert_eq!(whole, (4, 2 * (SMALL + LARGE)));

    stack
        .swaps(&debit_of(&a), &debit_of(&b), Swapped::Lines)
        .await;

    assert_eq!(stack.journal_of_the_remittances().await, whole);
    let asked = stack.money.reads.asked_by_id();
    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    assert_eq!(counts(&by_the_hour), [0; 5]);
    assert_eq!(by_the_hour["lap_id"], Value::Null);
    assert_eq!(stack.money.reads.asked_by_id(), asked);
    assert_eq!(stack.laps().await, 0);

    let by_the_lap = stack.ended(&reading).await;

    assert_eq!(by_the_lap["result"], "MISMATCH", "{by_the_lap}");
    assert_eq!(by_the_lap["lap_id"], 1);
    assert_eq!(counts(&by_the_lap), [2, 0, 0, 2, 0]);
    assert_eq!(count(&by_the_lap, "findings"), 2);
    let both = sorted(vec![found(&a, "MISMATCH"), found(&b, "MISMATCH")]);
    assert_eq!(stack.open().await, both);
    for sent in &sent {
        let (remittance_service, ledger) = stack.evidence(&sent.id.to_string()).await;
        assert!(
            remittance_service.contains(&format!("amount {}", sent.amount)),
            "{remittance_service}"
        );
        assert!(ledger.contains(&debit_of(&sent.id.to_string())), "{ledger}");
    }
    let listed = sorted(vec![sent[0].id, sent[1].id]);
    assert_eq!(stack.listed().await, listed);
    let lap = stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["remittances_read"], 2);

    let again = stack.ended(&hourly).await;
    assert_eq!(again["result"], "MISMATCH", "{again}");
    assert_eq!(counts(&again), [2, 0, 0, 2, 0]);
    assert!(stack.kept().await.iter().all(|kept| kept.passes_seen == 2));

    stack
        .swaps(&debit_of(&a), &debit_of(&b), Swapped::Lines)
        .await;
    let mended = stack.ended(&hourly).await;
    assert_eq!(mended["result"], "PASS", "{mended}");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_debit_the_ledger_lost_of_a_remittance_at_rest_is_found_by_the_lap_and_not_by_the_hour() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let sent = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    let lost = sent[0].id;

    stack.erased(&debit_of(&lost.to_string())).await;

    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    assert_eq!(stack.open().await, []);

    let by_the_lap = stack.ended(&reading).await;

    assert_eq!(by_the_lap["result"], "MISMATCH", "{by_the_lap}");
    assert_eq!(counts(&by_the_lap), [2, 1, 0, 1, 0]);
    assert_eq!(stack.open().await, [found(lost, "MISSING")]);
    assert_eq!(stack.listed().await, [lost]);
}

#[tokio::test]
async fn remittances_stored_by_0_22_0_that_no_pass_listed_are_read_by_the_lap_and_those_that_differ_or_still_move_are_listed()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let agrees = stack.to_a_member(SMALL).await;
    let differs = stack.to_a_member(LARGE).await;
    let moves = stack.to_a_member(AMOUNT).await;
    for sent in [&agrees, &differs, &moves] {
        stack
            .debited(&sent.id.to_string(), sent.sender, sent.amount, false)
            .await;
    }
    stack
        .credited(&agrees.id.to_string(), agrees.receiver.unwrap(), SMALL)
        .await;
    assert_eq!(stack.ended(&hourly).await["result"], "PASS");
    stack.stored_by_0_22_0(&agrees, "COMPLETED").await;
    stack.stored_by_0_22_0(&differs, "COMPLETED").await;
    stack.stored_by_0_22_0(&moves, "DEBITED").await;

    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    assert_eq!(counts(&by_the_hour), [0; 5]);
    assert_eq!(count(&by_the_hour, "entries_of_remittances"), 0);
    assert_eq!(stack.listed().await, NONE);

    let by_the_lap = stack.ended(&reading).await;

    assert_eq!(by_the_lap["result"], "MISMATCH", "{by_the_lap}");
    assert_eq!(counts(&by_the_lap), [3, 1, 1, 1, 0]);
    assert_eq!(stack.open().await, [found(differs.id, "MISSING")]);
    assert_eq!(stack.listed().await, sorted(vec![differs.id, moves.id]));

    stack
        .credited(&moves.id.to_string(), moves.receiver.unwrap(), AMOUNT)
        .await;
    stack
        .credited(&differs.id.to_string(), differs.receiver.unwrap(), LARGE)
        .await;
    stack.stands(moves.id, "COMPLETED").await;
    let next = stack.ended(&hourly).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(counts(&next), [2, 2, 0, 0, 0]);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_pass_reads_the_lap_for_its_time_the_next_pass_goes_on_where_it_stopped_and_the_pass_after_a_whole_lap_begins_a_new_one()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.at_rest_long_ago(3, 450).await;
    let asked = stack.money.reads.asked_by_id();
    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    assert_eq!(counts(&by_the_hour), [0; 5]);
    assert_eq!(stack.money.reads.asked_by_id(), asked);

    let mut pass = stack.reads_the_lap(&reading).await;
    assert_eq!(pass.phase, Phase::LookingAgain);
    let begun = stack.lap().await;
    assert_eq!(begun["remittances_read_to"], Value::Null);
    assert_eq!(begun["remittances_until"], json!(old[449].to_string()));
    assert_eq!(begun["after_the_ledger_went_back"], false);
    assert_eq!(begun["ended_at"], Value::Null);
    pass = moved(reading.step(&pass).await.unwrap());
    let part = stack.lap().await;
    assert_eq!(part["remittances_read_to"], json!(old[199].to_string()));
    assert_eq!(part["remittances_read"], AT_ONCE);
    assert_eq!(part["ended_at"], Value::Null);

    let before = stack.asked();
    stack.the_pass_has_read_the_lap_for(21).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.asked(), before);
    let stopped = stack.pass().await;
    assert_eq!(stopped["result"], "PASS", "{stopped}");
    assert_eq!(counts(&stopped), [AT_ONCE, AT_ONCE, 0, 0, 0]);
    assert_eq!(stack.lap().await, part);
    assert_eq!(stack.listed().await, NONE);

    let without_time = stack.ended(&hourly).await;
    assert_eq!(without_time["lap_id"], Value::Null);
    assert_eq!(stack.lap().await, part);

    let mut too_old = reading.leased().await.unwrap().unwrap();
    while too_old.phase != Phase::LookingAgain {
        too_old = moved(reading.step(&too_old).await.unwrap());
    }
    stack.the_pass_started(56).await;
    let stepped = reading.step(&too_old).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.pass().await["lap_id"], Value::Null);
    assert_eq!(stack.lap().await, part);

    let went_on = stack.ended(&reading).await;
    assert_eq!(went_on["result"], "PASS", "{went_on}");
    assert_eq!(went_on["lap_id"], 1);
    assert_eq!(counts(&went_on), [250, 250, 0, 0, 0]);
    let ended = stack.lap().await;
    assert!(ended["ended_at"].is_string(), "{ended}");
    assert_eq!(ended["remittances_read"], 450);
    assert_eq!(ended["remittances_read_to"], ended["remittances_until"]);
    assert_eq!(stack.laps().await, 1);

    let next = stack.ended(&reading).await;
    assert_eq!(next["lap_id"], 2);
    assert_eq!(counts(&next), [450, 450, 0, 0, 0]);
    assert_eq!(stack.laps().await, 2);
    assert!(stack.lap().await["ended_at"].is_string());
}

#[tokio::test]
async fn a_lap_reads_the_remittances_there_were_when_it_began() {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.at_rest_long_ago(3, 250).await;

    let mut pass = stack.reads_the_lap(&reading).await;
    pass = moved(reading.step(&pass).await.unwrap());
    let behind = stack.at_rest_long_ago(1, 1).await;
    let ahead = stack.at_rest_long_ago(9, 1).await;
    assert!(behind[0] < old[0] && old[249] < ahead[0]);
    let ended = stack.finished(&reading, pass).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [250, 250, 0, 0, 0]);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_until"], json!(old[249].to_string()));
    assert_eq!(lap["remittances_read"], 250);
    assert!(lap["ended_at"].is_string(), "{lap}");

    let next = stack.ended(&reading).await;
    assert_eq!(counts(&next), [252, 252, 0, 0, 0]);
    assert_eq!(
        stack.lap().await["remittances_until"],
        json!(ahead[0].to_string())
    );
}

#[tokio::test]
async fn a_lap_over_no_remittance_ends_at_once_and_a_listed_remittance_is_left_to_the_hour() {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);

    let empty = stack.ended(&reading).await;
    assert_eq!(empty["result"], "PASS", "{empty}");
    assert_eq!(empty["lap_id"], 1);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_until"], Value::Null);
    assert!(lap["ended_at"].is_string(), "{lap}");

    let listed = stack.requested().await;
    let asked = stack.money.reads.asked_by_id();
    let next = stack.ended(&reading).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(counts(&next), [1, 0, 1, 0, 0]);
    assert_eq!(stack.money.reads.asked_by_id(), asked + 1);
    let lap = stack.lap().await;
    assert_eq!(lap["lap_id"], 2);
    assert_eq!(lap["remittances_until"], json!(listed.to_string()));
    assert_eq!(lap["remittances_read"], 0);
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(stack.listed().await, [listed]);
}

#[tokio::test]
async fn a_remittance_that_moves_while_the_lap_reads_it_is_listed_and_compared_by_the_next_pass() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    let moving = [old[0].id];

    let pass = stack.reads_the_lap(&reading).await;
    let pass = stack.step_while_they_move(&reading, &pass, &moving).await;

    assert_eq!(counts(&stack.pass().await), [2, 1, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(moving[0], "NOT_COMPARED")]);
    assert_eq!(stack.listed().await, moving);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read_to"], lap["remittances_until"]);
    assert_eq!(lap["ended_at"], Value::Null);
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert!(stack.lap().await["ended_at"].is_string());

    let before = stack.money.reads.asked_by_id();
    let next = stack.ended(&hourly).await;
    assert_eq!(stack.money.reads.asked_by_id(), before + 1);
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(counts(&next), [1, 1, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_step_of_the_lap_by_an_instance_that_lost_the_pass_moves_neither_the_lap_nor_a_finding_nor_the_list()
 {
    let stack = Stack::start().await;
    let (a, b) = (stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    stack
        .swaps(
            &credit_of(&old[0].id.to_string()),
            &credit_of(&old[1].id.to_string()),
            Swapped::Lines,
        )
        .await;

    let reading = stack.reads_the_lap(&a).await;
    let asked = &stack.money.reads.asked;
    asked.hold_the_next();
    let stepping = tokio::spawn({
        let (a, reading) = (a.clone(), reading.clone());
        async move { a.step(&reading).await }
    });
    asked.reached().await;
    stack.lease_runs_out().await;
    let taken_over = b.leased().await.unwrap().unwrap();
    let (pass, lap) = (stack.pass().await, stack.lap().await);
    asked.let_through();
    let late = stepping.await.unwrap().unwrap();

    assert_eq!(late, Stepped::Lost);
    assert_eq!(stack.pass().await, pass);
    assert_eq!(stack.lap().await, lap);
    assert_eq!(lap["remittances_read"], 0);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.listed().await, NONE);

    let ended = stack.finished(&b, taken_over).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(counts(&ended), [2, 0, 0, 2, 0]);
    assert_eq!(stack.kept().await.len(), 2);
    assert_eq!(stack.lap().await["remittances_read"], 2);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_step_at_once_at_every_handover_move_the_lap_once_and_read_each_remittance_once()
 {
    let stack = Stack::start().await;
    let instances = [stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN)];
    let old = stack.at_rest_long_ago(3, 450).await;

    let mut held = stack.reads_the_lap(&instances[0]).await;
    let mut steps = 0;
    let ended = loop {
        let (holder, other) = (&instances[steps % 2], &instances[(steps + 1) % 2]);
        stack.lease_runs_out().await;
        let taken_over = other.leased().await.unwrap().unwrap();
        let before = count(&stack.lap().await, "remittances_read");
        let late = tokio::spawn({
            let (holder, held) = (holder.clone(), held.clone());
            async move { holder.step(&held).await }
        });
        let stepped = other.step(&taken_over).await.unwrap();
        assert_eq!(late.await.unwrap().unwrap(), Stepped::Lost, "step {steps}");
        steps += 1;
        let lap = stack.lap().await;
        match stepped {
            Stepped::Moved(next) => {
                let read = count(&lap, "remittances_read") - before;
                let reads_the_journal = lap["ended_at"].is_string();
                assert_eq!(
                    [AT_ONCE, 50].contains(&read),
                    !reads_the_journal,
                    "step {steps}: {lap}"
                );
                assert_eq!(read == 0, reads_the_journal, "step {steps}: {lap}");
                assert_eq!(
                    lap["remittances_read"],
                    stack.pass().await["remittances_read"]
                );
                held = next;
            }
            Stepped::Ended(_) => break stack.pass().await,
            other => panic!("{other:?}"),
        }
    };

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [450, 450, 0, 0, 0]);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read"], 450);
    assert_eq!(lap["remittances_read_to"], json!(old[449].to_string()));
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(stack.laps().await, 1);
    assert_eq!(steps, 5);
}

#[tokio::test]
async fn a_lap_the_ledger_does_not_answer_stays_where_it_is_says_why_and_is_read_on_by_the_next_pass()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.at_rest_long_ago(3, 450).await;
    let reads = &stack.money.reads;

    let mut pass = stack.reads_the_lap(&reading).await;
    pass = moved(reading.step(&pass).await.unwrap());
    reads.by_id_fail(true);
    let ended = stack.finished(&reading, pass).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [AT_ONCE, AT_ONCE, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, NONE);
    let held = stack.lap().await;
    assert_eq!(held["remittances_read_to"], json!(old[199].to_string()));
    assert_eq!(held["remittances_read"], AT_ONCE);
    assert_eq!(held["ended_at"], Value::Null);
    assert!(
        held["held_by"].as_str().is_some_and(|why| !why.is_empty()),
        "{held}"
    );

    let still = stack.ended(&reading).await;
    assert_eq!(still["lap_id"], 1);
    assert_eq!(counts(&still), [0; 5]);
    assert_eq!(
        stack.lap().await["remittances_read_to"],
        json!(old[199].to_string())
    );

    reads.by_id_fail(false);
    let went_on = stack.ended(&reading).await;
    assert_eq!(went_on["result"], "PASS", "{went_on}");
    assert_eq!(counts(&went_on), [250, 250, 0, 0, 0]);
    let read = stack.lap().await;
    assert_eq!(read["held_by"], Value::Null);
    assert_eq!(read["remittances_read"], 450);
    assert!(read["ended_at"].is_string(), "{read}");
    assert_eq!(stack.laps().await, 1);
}

#[tokio::test]
async fn a_remittance_the_ledger_fails_for_is_not_compared_by_the_lap_and_the_lap_goes_past_it() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.at_rest_long_ago(3, 3).await;
    let reads = &stack.money.reads;
    reads.fail_for(&[old[1].to_string()]);

    let ended = stack.ended(&reading).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [3, 2, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(old[1], "NOT_COMPARED")]);
    assert_eq!(stack.listed().await, [old[1]]);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read"], 3);
    assert_eq!(lap["held_by"], Value::Null);
    assert!(lap["ended_at"].is_string(), "{lap}");

    reads.fail_for(&[]);
    let next = stack.ended(&hourly).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_ledger_that_went_back_ends_the_lap_and_the_pass_that_saw_it_reads_a_new_one_from_the_first_remittance_past_its_twenty_minutes()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let at_rest = stack.at_rest_long_ago(3, 450).await;
    let agreed = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    let pass = stack.reads_the_lap(&reading).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    stack.the_pass_has_read_the_lap_for(21).await;
    assert!(matches!(
        reading.step(&pass).await.unwrap(),
        Stepped::Ended(_)
    ));
    let part = stack.lap().await;
    assert_eq!(part["remittances_read"], AT_ONCE);
    assert_eq!(part["ended_at"], Value::Null);

    stack.the_ledger_is_restored().await;
    let mut pass = reading.leased().await.unwrap().unwrap();
    pass = moved(reading.step(&pass).await.unwrap());

    assert_eq!(stack.place().await["walk_from"], Value::Null);
    assert_eq!(stack.laps().await, 2);
    let given_up = stack.lap_numbered(1).await;
    assert_eq!(given_up["given_up_by"], GIVEN_UP);
    assert_eq!(given_up["remittances_read"], AT_ONCE);
    assert_eq!(
        given_up["remittances_read_to"],
        json!(at_rest[199].to_string())
    );
    assert!(given_up["ended_at"].is_string(), "{given_up}");
    let begun = stack.lap().await;
    assert_eq!(begun["lap_id"], 2);
    assert_eq!(begun["after_the_ledger_went_back"], true);
    assert_eq!(begun["remittances_read_to"], Value::Null);
    assert_eq!(begun["ended_at"], Value::Null);

    while stack.pass().await["lap_id"].is_null() {
        pass = moved(reading.step(&pass).await.unwrap());
    }
    assert_eq!(stack.pass().await["lap_id"], 2);
    stack.the_pass_has_read_the_lap_for(21).await;
    pass = moved(reading.step(&pass).await.unwrap());
    assert_eq!(stack.lap().await["remittances_read"], AT_ONCE);
    stack.the_pass_has_read_the_lap_for(54).await;
    while stack.lap().await["ended_at"].is_null() {
        pass = moved(reading.step(&pass).await.unwrap());
    }
    let ended = stack.finished(&reading, pass).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(ended["ledger_went_back"], true);
    assert_eq!(counts(&ended), [452, 450, 0, 2, 0]);
    assert_eq!(
        stack.open().await,
        sorted(vec![
            found(agreed[0].id, "MISSING"),
            found(agreed[1].id, "MISSING")
        ])
    );
    assert_eq!(
        stack.listed().await,
        sorted(vec![agreed[0].id, agreed[1].id])
    );
    assert_eq!(stack.lap().await["remittances_read"], 452);
}

#[tokio::test]
async fn a_lap_begun_after_the_ledger_went_back_stops_only_when_the_pass_is_too_old_and_the_next_pass_reads_it_on()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    stack.at_rest_long_ago(3, 450).await;
    assert_eq!(stack.ended(&reading).await["result"], "PASS");
    assert_eq!(stack.laps().await, 1);
    stack.the_ledger_is_restored().await;

    let mut pass = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.laps().await, 2);
    pass = moved(reading.step(&pass).await.unwrap());
    stack.the_pass_started(56).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    let part = stack.lap().await;
    assert_eq!(part["lap_id"], 2);
    assert_eq!(part["after_the_ledger_went_back"], true);
    assert_eq!(part["remittances_read"], AT_ONCE);
    assert_eq!(part["ended_at"], Value::Null);

    let mut next = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.pass().await["lap_id"], 2);
    stack.the_pass_has_read_the_lap_for(40).await;
    next = moved(reading.step(&next).await.unwrap());
    assert_eq!(stack.lap().await["remittances_read"], 2 * AT_ONCE);
    let ended = stack.finished(&reading, next).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
    let whole = stack.lap().await;
    assert_eq!(whole["remittances_read"], 450);
    assert!(whole["ended_at"].is_string(), "{whole}");

    let usual = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.lap().await["after_the_ledger_went_back"], false);
    stack.the_pass_has_read_the_lap_for(21).await;
    let stepped = reading.step(&usual).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.lap().await["remittances_read"], 0);
}

#[tokio::test]
async fn a_ledger_that_refuses_every_walk_gives_one_lap_up_and_the_next_passes_go_on_with_the_new_one()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    stack.at_rest_long_ago(3, 450).await;
    let pass = stack.reads_the_lap(&reading).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    stack.the_pass_has_read_the_lap_for(21).await;
    assert!(matches!(
        reading.step(&pass).await.unwrap(),
        Stepped::Ended(_)
    ));
    stack.money.reads.walk_goes_back(true);

    let refused = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.laps().await, 2);
    assert_eq!(stack.lap_numbered(1).await["given_up_by"], GIVEN_UP);
    let refused = moved(reading.step(&refused).await.unwrap());
    stack.the_pass_started(56).await;
    assert!(matches!(
        reading.step(&refused).await.unwrap(),
        Stepped::Ended(_)
    ));
    assert_eq!(stack.pass().await["result"], "INCOMPLETE");

    let again = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.laps().await, 2);
    assert_eq!(stack.pass().await["lap_id"], 2);
    let ended = stack.finished(&reading, again).await;
    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read"], 450);
    assert_eq!(lap["given_up_by"], Value::Null);
    assert!(lap["ended_at"].is_string(), "{lap}");
}

#[tokio::test]
async fn a_step_of_the_lap_that_cannot_move_the_lap_counts_and_keeps_nothing_and_the_step_after_counts_each_remittance_once()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.agreed_long_ago(&[SMALL, LARGE]).await;
    stack
        .swaps(
            &debit_of(&old[0].id.to_string()),
            &debit_of(&old[1].id.to_string()),
            Swapped::Amounts,
        )
        .await;
    let pass = stack.reads_the_lap(&reading).await;
    let (before, lap) = (stack.pass().await, stack.lap().await);
    sqlx::raw_sql(
        "ALTER TABLE remittance_ledger_lap ADD CONSTRAINT no_lap_moves CHECK (remittances_read = 0) NOT VALID",
    )
    .execute(&stack.pool)
    .await
    .unwrap();

    let failed = reading.step(&pass).await;

    assert!(failed.is_err(), "{failed:?}");
    let open = stack.pass().await;
    assert_eq!(counts(&open), [0; 5]);
    assert_eq!(open["moved_at"], before["moved_at"]);
    assert_eq!(stack.lap().await, lap);
    assert_eq!(stack.kept().await, []);
    assert_eq!(stack.listed().await, NONE);
    sqlx::raw_sql("ALTER TABLE remittance_ledger_lap DROP CONSTRAINT no_lap_moves")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(counts(&ended), [2, 0, 0, 2, 0]);
    assert_eq!(stack.lap().await["remittances_read"], 2);
    assert_eq!(stack.kept().await.len(), 2);
}

#[tokio::test]
async fn a_lap_is_held_only_in_the_transaction_that_ends_its_pass() {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    stack.at_rest_long_ago(3, 450).await;
    let mut pass = stack.reads_the_lap(&reading).await;
    pass = moved(reading.step(&pass).await.unwrap());
    stack.money.reads.by_id_fail(true);
    sqlx::raw_sql(
        "ALTER TABLE remittance_ledger_pass ADD CONSTRAINT no_pass_ends CHECK (ended_at IS NULL) NOT VALID",
    )
    .execute(&stack.pool)
    .await
    .unwrap();

    let failed = loop {
        match reading.step(&pass).await {
            Ok(Stepped::Moved(next)) => pass = next,
            other => break other,
        }
    };

    assert!(failed.is_err(), "{failed:?}");
    let open = stack.pass().await;
    assert_eq!(open["ended_at"], Value::Null);
    assert_eq!(counts(&open), [AT_ONCE, AT_ONCE, 0, 0, 0]);
    let lap = stack.lap().await;
    assert_eq!(lap["held_by"], Value::Null);
    assert_eq!(lap["remittances_read"], AT_ONCE);
    sqlx::raw_sql("ALTER TABLE remittance_ledger_pass DROP CONSTRAINT no_pass_ends")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [AT_ONCE, AT_ONCE, 0, 0, 0]);
    let held = stack.lap().await;
    assert!(held["held_by"].is_string(), "{held}");
    assert_eq!(held["remittances_read"], AT_ONCE);
}

#[tokio::test]
async fn the_table_of_the_laps_refuses_a_second_open_lap_and_a_lap_that_ends_without_having_read_its_range()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let old = stack.at_rest_long_ago(3, 450).await;
    let pass = stack.reads_the_lap(&reading).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    let moves = |set: &str| format!("UPDATE remittance_ledger_lap SET {set} WHERE lap_id = 1");
    let refused = [
        (
            "INSERT INTO remittance_ledger_lap DEFAULT VALUES".to_owned(),
            "remittance_ledger_lap_one_open",
        ),
        (
            moves("remittances_read_to = 'ffffffff-ffff-4fff-8fff-ffffffffffff'"),
            "stays_in_its_range",
        ),
        (moves("remittances_until = NULL"), "stays_in_its_range"),
        (moves("ended_at = now()"), "ends_read_or_given_up"),
        (
            moves("given_up_by = 'the ledger went back'"),
            "ends_read_or_given_up",
        ),
        (
            format!(
                "UPDATE remittance_ledger_lap SET ended_at = now(), remittances_read_to = '{}', held_by = 'silent' \
                 WHERE lap_id = 1",
                old[449]
            ),
            "is_not_held_once_ended",
        ),
        (moves("remittances_read = -1"), "remittances_read"),
        (
            "UPDATE remittance_ledger_pass SET lap_read_since = NULL WHERE ended_at IS NULL"
                .to_owned(),
            "reads_a_lap_since",
        ),
        (
            "UPDATE remittance_ledger_pass SET lap_id = 7 WHERE ended_at IS NULL".to_owned(),
            "lap_id_fkey",
        ),
    ];
    for (statement, constraint) in refused {
        let failure = sqlx::query(AssertSqlSafe(statement.clone()))
            .execute(&stack.pool)
            .await
            .unwrap_err()
            .to_string();
        assert!(failure.contains(constraint), "{statement}: {failure}");
    }

    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(stack.lap().await["remittances_read"], 450);
}
