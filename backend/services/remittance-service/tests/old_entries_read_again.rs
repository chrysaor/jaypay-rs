mod support;

use remittance_service::adapter::{
    ledger::ENTRIES_WALKED_AT_ONCE,
    ledger_pass::{Phase, Stepped},
};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::passes::{
    ALONE, READS_AGAIN, Stack, count, counts, credit_of, cursor_of, debit_of, moved,
};
use uuid::Uuid;

const NONE: [Uuid; 0] = [];
const AMOUNT: i64 = 24_000;
const AT_ONCE: i64 = ENTRIES_WALKED_AT_ONCE as i64;
const NOT_A_UUID: &str = "not-a-uuid";

fn found(id: impl ToString, kind: &str) -> (String, String) {
    (id.to_string(), kind.to_owned())
}

fn walked(keys: &[String]) -> String {
    format!("entries walked {}", keys.join("; "))
}

fn many(journal: &[String]) -> i64 {
    i64::try_from(journal.len()).unwrap()
}

impl Stack {
    async fn three_pages_with_two_entries_alone_on_the_second(&self) -> (Vec<String>, [String; 2]) {
        self.fills_the_journal("a-filler-", 1_200).await;
        let alone = [self.orphan().await, self.orphan().await];
        self.fills_the_journal("zz-filler-", 1_100).await;
        let journal = self.journal().await;
        assert_eq!(journal.len() / ENTRIES_WALKED_AT_ONCE, 2);
        for id in &alone {
            let place = journal
                .iter()
                .position(|key| *key == credit_of(id))
                .unwrap();
            assert_eq!(place / ENTRIES_WALKED_AT_ONCE, 1);
        }
        (journal, alone)
    }

    async fn alone(&self, ids: &[String]) -> Vec<(String, String)> {
        let mut alone: Vec<(String, String)> = ids.iter().map(|id| found(id, ALONE)).collect();
        alone.sort();
        alone
    }
}

#[tokio::test]
async fn an_entry_posted_before_the_place_of_the_walk_that_names_no_remittance_is_found_by_the_lap_and_not_by_the_hour()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let alone = stack.orphan().await;
    let sent = stack.completed(AMOUNT).await;
    stack.posts(&debit_of(NOT_A_UUID), &[]).await;
    let journal = stack.journal().await;

    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.money.reads.asked_for_old_entries(), 0);

    let ended = stack.ended(&reading).await;

    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(
        stack.open().await,
        stack.alone(&[alone.clone(), NOT_A_UUID.to_owned()]).await
    );
    assert_eq!(
        stack.evidence(&alone).await,
        (
            "no remittance has this id".to_owned(),
            walked(&[credit_of(&alone)])
        )
    );
    assert_eq!(
        stack.evidence(NOT_A_UUID).await.1,
        walked(&[debit_of(NOT_A_UUID)])
    );
    assert_eq!(stack.listed().await, NONE);
    assert_eq!(counts(&ended), [1, 1, 0, 0, 0]);
    assert_eq!(count(&ended, "entries_walked"), many(&journal));
    assert_eq!(count(&ended, "entries_of_remittances"), 4);
    assert_eq!(stack.money.reads.asked_for_old_entries(), 1);
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read_to"], json!(sent.id.to_string()));
    assert_eq!(lap["entries_read"], many(&journal));
    assert_eq!(
        lap["entries_until"],
        json!(cursor_of(journal.last().unwrap()))
    );
    assert_eq!(lap["entries_read_to"], Value::Null);
    assert!(lap["ended_at"].is_string(), "{lap}");

    let asked = stack.ended(&hourly).await;
    assert_eq!(asked["result"], "MISMATCH", "{asked}");
    let whole = stack.evidence(&alone).await.1;
    assert!(whole.starts_with("entries "), "{whole}");
    assert!(!whole.starts_with("entries walked "), "{whole}");

    let again = stack.ended(&reading).await;
    assert_eq!(again["lap_id"], 2);
    assert_eq!(stack.lap().await["entries_read"], many(&journal));
    assert_eq!(stack.evidence(&alone).await.1, whole);
    assert_eq!(stack.kept().await.len(), 2);
}

#[tokio::test]
async fn a_lap_reads_the_journal_there_was_when_it_began_page_by_page_over_the_passes_and_keeps_each_entry_alone_once()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let (journal, alone) = stack
        .three_pages_with_two_entries_alone_on_the_second()
        .await;
    let until = json!(cursor_of(journal.last().unwrap()));

    let mut pass = stack.reads_the_lap(&reading).await;
    assert_eq!(pass.phase, Phase::LookingAgain);
    pass = moved(reading.step(&pass).await.unwrap());
    let part = stack.lap().await;
    assert_eq!(part["entries_read"], AT_ONCE);
    assert_eq!(part["entries_until"], until);
    assert_eq!(part["entries_read_to"], json!(cursor_of(&journal[999])));
    assert_eq!(part["ended_at"], Value::Null);
    assert_eq!(stack.open().await, []);

    stack.the_pass_has_read_the_lap_for(21).await;
    let stepped = reading.step(&pass).await.unwrap();
    assert!(matches!(stepped, Stepped::Ended(_)), "{stepped:?}");
    let stopped = stack.pass().await;
    assert_eq!(stopped["result"], "PASS", "{stopped}");
    assert_eq!(count(&stopped, "entries_walked"), AT_ONCE);
    assert_eq!(stack.lap().await, part);
    assert_eq!(stack.money.reads.asked_for_old_entries(), 1);

    let late = stack.orphan().await;
    stack.fills_the_journal("zzz-posted-later-", 1).await;
    let with_the_late = stack.journal().await;
    let went_on = stack.ended(&reading).await;

    assert_eq!(went_on["result"], "MISMATCH", "{went_on}");
    assert_eq!(went_on["lap_id"], 1);
    let ended = stack.lap().await;
    assert!(ended["ended_at"].is_string(), "{ended}");
    assert_eq!(ended["entries_until"], until);
    assert_eq!(
        ended["entries_read_to"],
        json!(cursor_of(&with_the_late[1_999]))
    );
    assert_eq!(stack.money.reads.asked_for_old_entries(), 3);
    let between: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ledger_entry WHERE entry_key <= convert_from(decode($1, 'hex'), 'UTF8')",
    )
    .bind(until.as_str().unwrap())
    .fetch_one(&stack.money.pool)
    .await
    .unwrap();
    assert_eq!(between, many(&journal) + 1);
    assert_eq!(ended["entries_read"], between);
    let mut every = alone.to_vec();
    every.push(late.clone());
    assert_eq!(stack.open().await, stack.alone(&every).await);
    let kept = stack.kept().await;

    let next = stack.ended(&reading).await;
    assert_eq!(next["lap_id"], 2);
    let second = stack.lap().await;
    assert_eq!(second["entries_read"], many(&stack.journal().await));
    assert!(second["ended_at"].is_string(), "{second}");
    assert_eq!(stack.open().await, stack.alone(&every).await);
    let kept_after: Vec<(String, i64)> = stack
        .kept()
        .await
        .into_iter()
        .map(|kept| (kept.named_id, kept.first_pass_id))
        .collect();
    assert_eq!(
        kept_after,
        kept.into_iter()
            .map(|kept| (kept.named_id, kept.first_pass_id))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_step_over_the_old_entries_by_an_instance_that_lost_the_pass_moves_neither_the_lap_nor_a_finding()
 {
    let stack = Stack::start().await;
    let (a, b) = (stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN));
    let alone = stack.orphan().await;
    let journal = stack.journal().await;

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
    assert_eq!(stack.money.reads.asked_for_old_entries(), 1);
    assert_eq!(stack.pass().await, pass);
    assert_eq!(stack.lap().await, lap);
    assert_eq!(lap["entries_read"], 0);
    assert_eq!(stack.kept().await, []);

    let ended = stack.finished(&b, taken_over).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(stack.open().await, [found(alone, ALONE)]);
    assert_eq!(count(&ended, "entries_walked"), many(&journal));
    assert_eq!(stack.lap().await["entries_read"], many(&journal));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_step_at_once_at_every_handover_move_the_lap_once_and_read_each_old_entry_once()
 {
    let stack = Stack::start().await;
    let instances = [stack.timed("a", READS_AGAIN), stack.timed("b", READS_AGAIN)];
    let (journal, alone) = stack
        .three_pages_with_two_entries_alone_on_the_second()
        .await;

    let mut held = stack.reads_the_lap(&instances[0]).await;
    let mut steps = 0;
    let ended = loop {
        let (holder, other) = (&instances[steps % 2], &instances[(steps + 1) % 2]);
        stack.lease_runs_out().await;
        let taken_over = other.leased().await.unwrap().unwrap();
        let before = count(&stack.lap().await, "entries_read");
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
                let read = count(&lap, "entries_read") - before;
                assert!(
                    [AT_ONCE, many(&journal) % AT_ONCE].contains(&read),
                    "step {steps}: {lap}"
                );
                assert_eq!(lap["entries_read"], stack.pass().await["entries_walked"]);
                held = next;
            }
            Stepped::Ended(_) => break stack.pass().await,
            other => panic!("{other:?}"),
        }
    };

    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(count(&ended, "entries_walked"), many(&journal));
    assert_eq!(count(&ended, "entries_of_remittances"), 2);
    let lap = stack.lap().await;
    assert_eq!(lap["entries_read"], many(&journal));
    assert!(lap["ended_at"].is_string(), "{lap}");
    assert_eq!(stack.open().await, stack.alone(&alone).await);
    assert_eq!(stack.kept().await.len(), 2);
    assert_eq!(stack.laps().await, 1);
    assert_eq!(steps, 4);
}

#[tokio::test]
async fn a_lap_the_ledger_does_not_answer_about_the_old_entries_stays_where_it_is_says_why_and_is_read_on_by_the_next_pass()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let (journal, alone) = stack
        .three_pages_with_two_entries_alone_on_the_second()
        .await;
    let reads = &stack.money.reads;

    let mut pass = stack.reads_the_lap(&reading).await;
    pass = moved(reading.step(&pass).await.unwrap());
    let part = stack.lap().await;
    reads.old_entries_fail(true);
    let ended = stack.finished(&reading, pass).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(count(&ended, "entries_walked"), AT_ONCE);
    assert_eq!(stack.open().await, []);
    let held = stack.lap().await;
    assert_eq!(held["entries_read_to"], part["entries_read_to"]);
    assert_eq!(held["entries_until"], part["entries_until"]);
    assert_eq!(held["entries_read"], AT_ONCE);
    assert_eq!(held["ended_at"], Value::Null);
    assert!(
        held["held_by"]
            .as_str()
            .is_some_and(|why| why.contains("/ledger/remittance-entries") && why.contains("503")),
        "{held}"
    );

    let still = stack.ended(&reading).await;
    assert_eq!(still["lap_id"], 1);
    assert_eq!(count(&still, "entries_walked"), 0);
    assert_eq!(stack.lap().await["entries_read"], AT_ONCE);

    reads.old_entries_fail(false);
    let went_on = stack.ended(&reading).await;
    assert_eq!(went_on["result"], "MISMATCH", "{went_on}");
    assert_eq!(count(&went_on, "entries_walked"), many(&journal) - AT_ONCE);
    let read = stack.lap().await;
    assert_eq!(read["held_by"], Value::Null);
    assert_eq!(read["entries_read"], many(&journal));
    assert!(read["ended_at"].is_string(), "{read}");
    assert_eq!(stack.open().await, stack.alone(&alone).await);
    assert_eq!(stack.laps().await, 1);
}

#[tokio::test]
async fn a_money_service_that_does_not_know_the_old_entries_yet_holds_the_lap_after_its_remittances_and_the_hour_goes_on()
 {
    let stack = Stack::start().await;
    let (hourly, reading) = (stack.worker("a"), stack.timed("b", READS_AGAIN));
    let alone = stack.orphan().await;
    let sent = stack.completed(AMOUNT).await;
    let journal = stack.journal().await;
    let reads = &stack.money.reads;
    reads.old_entries_are_unknown(true);

    let ended = stack.ended(&reading).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [2, 2, 0, 0, 0]);
    assert_eq!(count(&ended, "entries_walked"), 0);
    assert_eq!(stack.open().await, []);
    let held = stack.lap().await;
    assert_eq!(held["remittances_read_to"], json!(sent.id.to_string()));
    assert_eq!(held["remittances_read"], 1);
    assert_eq!(held["entries_read"], 0);
    assert_eq!(held["entries_until"], Value::Null);
    assert_eq!(held["ended_at"], Value::Null);
    assert_eq!(
        held["held_by"],
        "money-service answered /ledger/remittance-entries with the status 404"
    );

    let by_the_hour = stack.ended(&hourly).await;
    assert_eq!(by_the_hour["result"], "PASS", "{by_the_hour}");
    let again = stack.ended(&reading).await;
    assert_eq!(again["result"], "PASS", "{again}");
    assert_eq!(again["lap_id"], 1);
    assert_eq!(counts(&again), [0; 5]);
    assert_eq!(stack.laps().await, 1);
    assert_eq!(reads.asked_for_old_entries(), 2);

    reads.old_entries_are_unknown(false);
    let known = stack.ended(&reading).await;
    assert_eq!(known["result"], "MISMATCH", "{known}");
    assert_eq!(known["lap_id"], 1);
    assert_eq!(stack.open().await, [found(alone, ALONE)]);
    let read = stack.lap().await;
    assert_eq!(read["held_by"], Value::Null);
    assert_eq!(read["entries_read"], many(&journal));
    assert!(read["ended_at"].is_string(), "{read}");
}

#[tokio::test]
async fn a_step_over_the_old_entries_that_cannot_move_the_lap_counts_and_keeps_nothing_and_the_step_after_counts_each_entry_once()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    let alone = stack.orphan().await;
    let journal = stack.journal().await;
    let pass = stack.reads_the_lap(&reading).await;
    let (before, lap) = (stack.pass().await, stack.lap().await);
    sqlx::raw_sql(
        "ALTER TABLE remittance_ledger_lap ADD CONSTRAINT no_lap_moves CHECK (entries_read = 0) NOT VALID",
    )
    .execute(&stack.pool)
    .await
    .unwrap();

    let failed = reading.step(&pass).await;

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(stack.money.reads.asked_for_old_entries(), 1);
    let open = stack.pass().await;
    assert_eq!(count(&open, "entries_walked"), 0);
    assert_eq!(open["moved_at"], before["moved_at"]);
    assert_eq!(stack.lap().await, lap);
    assert_eq!(stack.kept().await, []);
    sqlx::raw_sql("ALTER TABLE remittance_ledger_lap DROP CONSTRAINT no_lap_moves")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.finished(&reading, pass).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(count(&ended, "entries_walked"), many(&journal));
    assert_eq!(stack.lap().await["entries_read"], many(&journal));
    assert_eq!(stack.open().await, [found(alone, ALONE)]);
}

#[tokio::test]
async fn the_table_of_the_laps_refuses_a_place_among_the_old_entries_before_the_remittances_are_read_or_without_an_end()
 {
    let stack = Stack::start().await;
    let reading = stack.timed("a", READS_AGAIN);
    stack.at_rest_long_ago(3, 450).await;
    let pass = stack.reads_the_lap(&reading).await;
    let pass = moved(reading.step(&pass).await.unwrap());
    let moves = |set: &str| format!("UPDATE remittance_ledger_lap SET {set} WHERE lap_id = 1");
    let before = "reads_the_remittances_before_the_entries";
    let refused = [
        (moves("entries_until = '61'"), before),
        (moves("entries_read = 1"), before),
        (
            moves("entries_until = '62', entries_read_to = '61'"),
            before,
        ),
        (
            moves("remittances_read_to = remittances_until, entries_read_to = '61'"),
            "reads_entries_up_to_an_end",
        ),
        (
            moves("remittances_read_to = remittances_until, entries_until = ''"),
            "entries_until_check",
        ),
        (
            moves(
                "remittances_read_to = remittances_until, entries_until = '62', entries_read_to = ''",
            ),
            "entries_read_to_check",
        ),
        (
            moves("remittances_read_to = remittances_until, entries_read = -1"),
            "entries_read_check",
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
    let lap = stack.lap().await;
    assert_eq!(lap["remittances_read"], 450);
    assert_eq!(lap["entries_read"], many(&stack.journal().await));
    assert!(lap["ended_at"].is_string(), "{lap}");
}
