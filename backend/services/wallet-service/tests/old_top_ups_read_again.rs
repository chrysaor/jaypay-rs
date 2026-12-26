mod support;

use serde_json::{Value, json};
use support::passes::{READS_AGAIN, Stack, count, counts, moved, ordered};
use wallet_service::adapter::{
    ledger::TOP_UPS_ASKED_AT_ONCE,
    ledger_pass::{Phase, Stepped},
    top_up::{Failure, Stage},
};

const GIVEN_UP: &str = "the ledger went back or is another ledger";

fn found(id: &str, kind: &str) -> (String, String) {
    (id.to_owned(), kind.to_owned())
}

impl Stack {
    async fn the_ledger_loses_its_records(&self) {
        sqlx::raw_sql(
            "TRUNCATE ledger_entry, ledger_line, ledger_top_up_opened, wallet_change, ledger_command CASCADE",
        )
        .execute(&self.money.pool)
        .await
        .unwrap();
    }

    async fn forgets(&self, id: &str) {
        for statement in [
            "DELETE FROM outlast_saga WHERE id = $1",
            "DELETE FROM top_up WHERE request_id = $1",
        ] {
            let gone = sqlx::query(statement)
                .bind(id)
                .execute(&self.pool)
                .await
                .unwrap();
            assert_eq!(gone.rows_affected(), 1, "{statement}");
        }
    }

    async fn evidence(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('ledger', ledger, 'whole', ledger_walked_whole, 'passes', passes_seen, \
                 'last', last_pass_id) FROM top_up_ledger_finding ORDER BY finding_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn asked_for_old_entries(&self) -> usize {
        self.money.faults.reads.asked_for_old_entries()
    }
}

#[tokio::test]
async fn a_record_the_ledger_lost_of_a_top_up_that_agreed_is_found_by_the_lap_and_not_by_the_hour()
{
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 3).await;
    stack.the_ledger_loses_its_records().await;

    let before = stack.asked().await;
    let unseen = stack.ended(&hourly).await;
    assert_eq!(unseen["result"], "PASS");
    assert_eq!(counts(&unseen), [0; 6]);
    assert_eq!(stack.asked().await, before + 1);
    assert_eq!(stack.laps().await, 0);

    let seen = stack.ended(&reading).await;
    assert_eq!(seen["result"], "MISMATCH");
    assert_eq!(counts(&seen), [3, 0, 0, 0, 3, 0]);
    assert_eq!(count(&seen, "findings"), 3);
    let missing: Vec<(String, String)> = old.iter().map(|id| found(id, "MISSING")).collect();
    assert_eq!(stack.open().await, missing);
    assert_eq!(stack.listed().await, old);
    assert_eq!(seen["lap_id"], 1);
    let lap = stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["top_ups_read"], 3);
    assert_eq!(lap["top_ups_read_to"], lap["top_ups_until"]);
    assert_eq!(lap["top_ups_until"], json!(old.last()));
    assert_eq!(lap["after_the_ledger_went_back"], false);
    assert_eq!(lap["given_up_by"], Value::Null);

    let listed = stack.ended(&hourly).await;
    assert_eq!(listed["result"], "MISMATCH");
    assert_eq!(counts(&listed), [3, 0, 0, 0, 3, 0]);
    assert_eq!(listed["lap_id"], Value::Null);
    assert_eq!(stack.laps().await, 1);
}

#[tokio::test]
async fn an_entry_whose_top_up_is_gone_is_found_by_the_lap_and_what_a_finding_shows_is_left_to_the_hour()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 2).await;
    stack.journals("g", 1_500).await;
    stack.forgets(&old[0]).await;

    let unseen = stack.ended(&hourly).await;
    assert_eq!(unseen["result"], "PASS");
    assert_eq!(stack.open().await, []);

    let before = stack.asked_for_old_entries().await;
    let seen = stack.ended(&reading).await;
    assert_eq!(stack.asked_for_old_entries().await, before + 2);
    assert_eq!(seen["result"], "MISMATCH");
    assert_eq!(counts(&seen), [1, 1, 0, 0, 0, 0]);
    assert_eq!(count(&seen, "findings"), 1);
    assert_eq!(
        stack.open().await,
        [found(&old[0], "ENTRY_WITHOUT_A_TOP_UP")]
    );
    assert_eq!(stack.listed().await, Vec::<String>::new());
    let lap = stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["entries_read"], count(&seen, "entries_walked"));
    assert!(count(&seen, "entries_walked") > 1_500);
    assert_eq!(count(&seen, "entries_of_top_ups"), 2);
    let first = stack.evidence().await;
    assert_eq!(first[0]["whole"], Value::Null);
    assert_eq!(first[0]["passes"], 1);

    let asked = stack.ended(&hourly).await;
    assert_eq!(asked["result"], "MISMATCH");
    let by_the_hour = stack.evidence().await;
    assert_eq!(by_the_hour[0]["whole"], by_the_hour[0]["ledger"]);
    assert_eq!(by_the_hour[0]["ledger"], first[0]["ledger"]);
    assert_eq!(by_the_hour[0]["passes"], 2);

    let again = stack.ended(&reading).await;
    assert_eq!(again["result"], "MISMATCH");
    assert_eq!(again["lap_id"], 2);
    assert!(stack.lap().await["ended_at"].is_string());
    let after = stack.evidence().await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["ledger"], by_the_hour[0]["ledger"]);
    assert_eq!(after[0]["whole"], by_the_hour[0]["whole"]);
    assert_eq!(after[0]["passes"], 3);
    assert_eq!(after[0]["last"], again["pass_id"]);
}

#[tokio::test]
async fn a_pass_reads_the_lap_for_its_time_and_the_next_pass_goes_on_where_it_stopped() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 3).await;

    let mut pass = stack.reads_the_lap(&reading).await;
    assert_eq!(pass.phase, Phase::LookingAgain);
    let begun = stack.lap().await;
    assert_eq!(begun["top_ups_read_to"], "");
    assert_eq!(begun["ended_at"], Value::Null);
    pass = moved(reading.step(&pass).await.unwrap());
    let half = stack.lap().await;
    assert_eq!(half["top_ups_read_to"], json!(old.last()));
    assert_eq!(half["top_ups_read"], 3);
    assert_eq!(half["entries_until"], Value::Null);
    assert_eq!(half["ended_at"], Value::Null);

    let before = stack.asked().await;
    stack.the_pass_has_read_the_lap_for(21).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.asked().await, before);
    let stopped = stack.pass().await;
    assert_eq!(stopped["result"], "PASS");
    assert_eq!(counts(&stopped), [3, 3, 0, 0, 0, 0]);
    assert_eq!(stack.lap().await, half);

    let without_time = stack.ended(&hourly).await;
    assert_eq!(without_time["lap_id"], Value::Null);
    assert_eq!(stack.lap().await, half);

    let mut too_old = reading.leased().await.unwrap().unwrap();
    while too_old.phase != Phase::LookingAgain {
        too_old = moved(reading.step(&too_old).await.unwrap());
    }
    stack.the_pass_started(56).await;
    let stepped = reading.step(&too_old).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.pass().await["lap_id"], Value::Null);
    assert_eq!(stack.lap().await, half);

    let went_on = stack.ended(&reading).await;
    assert_eq!(went_on["result"], "PASS");
    assert_eq!(went_on["lap_id"], 1);
    assert_eq!(counts(&went_on), [0; 6]);
    let ended = stack.lap().await;
    assert!(ended["ended_at"].is_string(), "{ended}");
    assert_eq!(ended["top_ups_read"], 3);
    assert_eq!(ended["entries_read"], count(&went_on, "entries_walked"));
    assert_eq!(stack.laps().await, 1);

    let next = stack.ended(&reading).await;
    assert_eq!(next["lap_id"], 2);
    assert_eq!(counts(&next), [3, 3, 0, 0, 0, 0]);
    assert_eq!(stack.laps().await, 2);
}

#[tokio::test]
async fn a_top_up_that_moves_while_the_lap_reads_it_is_listed_and_compared_first_by_the_next_pass()
{
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 2).await;
    let moving = std::slice::from_ref(&old[0]);

    let pass = stack.reads_the_lap(&reading).await;
    let pass = stack.step_while_they_move(&reading, &pass, moving).await;
    assert_eq!(counts(&stack.pass().await), [2, 1, 0, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(&old[0], "NOT_COMPARED")]);
    assert_eq!(stack.listed().await, moving);
    assert_eq!(stack.lap().await["top_ups_read_to"], json!(old.last()));
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert!(stack.lap().await["ended_at"].is_string());

    let before = stack.asked().await;
    let next = stack.ended(&hourly).await;
    assert_eq!(stack.asked().await, before + 2);
    assert_eq!(next["result"], "PASS");
    assert_eq!(counts(&next), [1, 1, 0, 0, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_ledger_that_went_back_ends_the_lap_and_the_same_pass_reads_a_new_one_from_the_first_top_up()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 2).await;
    let running = stack.at(&Stage::Charging).await;
    let pass = stack.reads_the_lap(&reading).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    stack.the_pass_has_read_the_lap_for(21).await;
    assert!(matches!(
        reading.step(&pass).await.unwrap(),
        Stepped::Ended(_)
    ));
    let half = stack.lap().await;
    assert_eq!(half["top_ups_read"], 2);
    assert_eq!(half["ended_at"], Value::Null);
    assert_eq!(counts(&stack.pass().await), [3, 2, 1, 0, 0, 0]);

    stack.the_ledger_is_restored().await;
    let mut pass = reading.leased().await.unwrap().unwrap();
    pass = moved(reading.step(&pass).await.unwrap());
    assert_eq!(stack.place().await["walk_from"], Value::Null);
    assert_eq!(stack.laps().await, 2);
    let given_up: Value = sqlx::query_scalar(
        "SELECT to_jsonb(lap) - 'started_at' - 'moved_at' - 'ended_at' FROM top_up_ledger_lap lap WHERE lap_id = 1",
    )
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(given_up["given_up_by"], GIVEN_UP);
    assert_eq!(given_up["top_ups_read"], 2);
    let begun = stack.lap().await;
    assert_eq!(begun["lap_id"], 2);
    assert_eq!(begun["after_the_ledger_went_back"], true);
    assert_eq!(begun["top_ups_read_to"], "");
    assert_eq!(begun["ended_at"], Value::Null);

    while stack.pass().await["lap_id"].is_null() {
        pass = moved(reading.step(&pass).await.unwrap());
    }
    assert_eq!(counts(&stack.pass().await), [1, 0, 1, 0, 0, 0]);
    stack.the_pass_has_read_the_lap_for(21).await;
    pass = moved(reading.step(&pass).await.unwrap());
    assert_eq!(stack.lap().await["top_ups_read"], 2);
    stack.the_pass_has_read_the_lap_for(54).await;
    while stack.lap().await["ended_at"].is_null() {
        pass = moved(reading.step(&pass).await.unwrap());
    }
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert_eq!(ended["ledger_went_back"], true);
    assert_eq!(count(&ended, "differing"), 2);
    let mut missing: Vec<(String, String)> = old.iter().map(|id| found(id, "MISSING")).collect();
    missing.sort();
    assert_eq!(stack.open().await, missing);
    let mut listed = old.clone();
    listed.push(running);
    listed.sort();
    assert_eq!(stack.listed().await, listed);
}

#[tokio::test]
async fn a_lap_begun_after_the_ledger_went_back_stops_only_when_the_pass_is_too_old() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    stack.agreed_long_ago(&hourly, 1).await;
    stack.the_ledger_is_restored().await;
    assert_eq!(stack.ended(&hourly).await["result"], "INCOMPLETE");
    let begun = stack.lap().await;
    assert_eq!(begun["after_the_ledger_went_back"], true);
    assert_eq!(begun["top_ups_read"], 0);

    let pass = stack.reads_the_lap(&reading).await;
    stack.the_pass_has_read_the_lap_for(40).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    assert_eq!(stack.lap().await["top_ups_read"], 1);
    stack.the_pass_started(56).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    let stopped = stack.lap().await;
    assert_eq!(stopped["ended_at"], Value::Null);
    assert_eq!(stopped["entries_read"], 0);

    assert_eq!(stack.ended(&reading).await["lap_id"], 1);
    let ended = stack.lap().await;
    assert!(ended["ended_at"].is_string(), "{ended}");
    assert_eq!(ended["given_up_by"], Value::Null);

    let pass = stack.reads_the_lap(&reading).await;
    let usual = stack.lap().await;
    assert_eq!(usual["lap_id"], 2);
    assert_eq!(usual["after_the_ledger_went_back"], false);
    stack.the_pass_has_read_the_lap_for(21).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    assert_eq!(stack.lap().await, usual);
}

#[tokio::test]
async fn a_ledger_that_refuses_every_walk_gives_one_lap_up_and_the_next_passes_go_on_with_the_new_one()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("b", READS_AGAIN);
    let old = stack.agreed_long_ago(&stack.worker("a"), 2).await;
    assert_eq!(stack.ended(&reading).await["result"], "PASS");
    assert_eq!(stack.laps().await, 1);

    stack.money.faults.reads.walk_goes_back(true);
    let pass = stack.reads_the_lap(&reading).await;
    assert_eq!(stack.laps().await, 2);
    let pass = moved(reading.step(&pass).await.unwrap());
    stack.the_pass_started(56).await;
    assert!(matches!(
        reading.step(&pass).await.unwrap(),
        Stepped::Ended(_)
    ));
    let half = stack.lap().await;
    assert_eq!(half["lap_id"], 2);
    assert_eq!(half["top_ups_read_to"], json!(old.last()));
    assert_eq!(half["ended_at"], Value::Null);

    let refused_again = stack.ended(&reading).await;
    assert_eq!(refused_again["result"], "INCOMPLETE");
    assert_eq!(refused_again["ledger_went_back"], true);
    assert_eq!(refused_again["lap_id"], 2);
    assert_eq!(stack.laps().await, 2);
    let ended = stack.lap().await;
    assert_eq!(ended["lap_id"], 2);
    assert!(ended["ended_at"].is_string(), "{ended}");
    assert_eq!(ended["given_up_by"], Value::Null);
    assert_eq!(ended["top_ups_read"], 2);
}

#[tokio::test]
async fn a_step_of_the_lap_by_an_instance_that_lost_the_pass_moves_neither_the_lap_nor_a_finding() {
    let stack = Stack::start().await;
    let (reading, other) = (stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN));
    stack.agreed_long_ago(&stack.worker("c"), 2).await;
    stack.the_ledger_loses_its_records().await;

    let late = stack.reads_the_lap(&reading).await;
    let begun = stack.lap().await;
    stack.lease_runs_out().await;
    let taken = other.leased().await.unwrap().unwrap();
    assert_eq!(taken.pass_id, late.pass_id);

    assert_eq!(reading.step(&late).await.unwrap(), Stepped::Lost);
    assert_eq!(stack.lap().await, begun);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, Vec::<String>::new());
    assert_eq!(counts(&stack.pass().await), [0; 6]);

    let ended = stack.finished(&other, taken).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [2, 0, 0, 0, 2, 0]);
    assert_eq!(stack.lap().await["top_ups_read"], 2);
}

#[tokio::test]
async fn a_lap_handed_over_at_every_step_reads_each_top_up_and_each_entry_once() {
    let stack = Stack::start().await;
    let workers = [stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN)];
    let many = TOP_UPS_ASKED_AT_ONCE + 3;
    let old: Vec<String> = (0..many).map(|place| ordered(1, place)).collect();
    stack
        .these(&old, &Stage::Failed(Failure::RequestIdReused))
        .await;
    assert_eq!(stack.ended(&stack.worker("c")).await["result"], "PASS");
    assert_eq!(stack.listed().await, Vec::<String>::new());
    stack.journals("g", 2_300).await;
    stack.orphan().await;

    let mut turn = 0;
    let ended = loop {
        let worker = &workers[turn % 2];
        turn += 1;
        let pass = worker.leased().await.unwrap().unwrap();
        match worker.step(&pass).await.unwrap() {
            Stepped::Moved(_) => stack.lease_runs_out().await,
            Stepped::Ended(_) => break stack.pass().await,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(ended["result"], "MISMATCH");
    let many = i64::try_from(many).unwrap();
    assert_eq!(counts(&ended), [many, many, 0, 0, 0, 0]);
    let lap = stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["top_ups_read"], many);
    assert_eq!(lap["entries_read"], 2_301);
    assert_eq!(count(&ended, "entries_walked"), 2_301 + 2_301);
    assert_eq!(count(&ended, "entries_of_top_ups"), 2);
    assert_eq!(stack.evidence().await.len(), 1);
}

#[tokio::test]
async fn a_lap_the_ledger_does_not_answer_stays_where_it_is_says_why_and_is_read_on_by_the_next_pass()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old = stack.agreed_long_ago(&hourly, 3).await;
    let reads = &stack.money.faults.reads;

    reads.old_entries_fail(true);
    let held = stack.ended(&reading).await;
    assert_eq!(held["result"], "PASS");
    assert_eq!(counts(&held), [3, 3, 0, 0, 0, 0]);
    let lap = stack.lap().await;
    assert_eq!(lap["ended_at"], Value::Null);
    assert_eq!(lap["top_ups_read_to"], json!(old.last()));
    assert_eq!(lap["entries_read"], 0);
    let why = lap["held_by"].as_str().unwrap();
    assert!(
        why.contains("/ledger/top-up-entries") && why.contains("503"),
        "{why}"
    );

    reads.old_entries_fail(false);
    let read_on = stack.ended(&reading).await;
    assert_eq!(read_on["lap_id"], 1);
    let lap = stack.lap().await;
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["held_by"], Value::Null);

    reads.fail_for(std::slice::from_ref(&old[1]));
    let one_failed = stack.ended(&reading).await;
    assert_eq!(one_failed["result"], "INCOMPLETE");
    assert_eq!(counts(&one_failed), [3, 2, 0, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(&old[1], "NOT_COMPARED")]);
    assert_eq!(stack.listed().await, std::slice::from_ref(&old[1]));
    let lap = stack.lap().await;
    assert_eq!(lap["lap_id"], 2);
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(lap["top_ups_read"], 3);

    reads.fail_for(&[]);
    assert_eq!(stack.ended(&hourly).await["result"], "PASS");
    reads.records_fail(true);
    let silent = stack.ended(&reading).await;
    assert_eq!(silent["result"], "PASS");
    assert_eq!(counts(&silent), [0; 6]);
    let lap = stack.lap().await;
    assert_eq!(lap["lap_id"], 3);
    assert_eq!(lap["top_ups_read_to"], "");
    assert_eq!(lap["ended_at"], Value::Null);
    let why = lap["held_by"].as_str().unwrap();
    assert!(why.contains("/ledger/top-up-records"), "{why}");
}

#[tokio::test]
async fn a_lap_reads_the_top_ups_there_were_when_it_began() {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let old: Vec<String> = (0..3).map(|place| ordered(1, place)).collect();
    stack
        .these(&old, &Stage::Failed(Failure::RequestIdReused))
        .await;
    assert_eq!(stack.ended(&hourly).await["result"], "PASS");

    let pass = stack.reads_the_lap(&reading).await;
    let later: Vec<String> = (0..2).map(|place| ordered(2, place)).collect();
    stack
        .these(&later, &Stage::Failed(Failure::RequestIdReused))
        .await;
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "PASS");
    assert_eq!(counts(&ended), [3, 3, 0, 0, 0, 0]);
    let lap = stack.lap().await;
    assert_eq!(lap["top_ups_until"], json!(old.last()));
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(stack.listed().await, later);
}
