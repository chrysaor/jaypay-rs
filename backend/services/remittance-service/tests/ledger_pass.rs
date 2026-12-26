mod support;

use std::time::Duration;

use jaypay_common::{jobs::Job, metrics::Metrics};
use remittance_service::adapter::{
    ledger::{LONGEST_ID_ASKED, REMITTANCES_ASKED_AT_ONCE},
    ledger_pass::{
        ACCEPTED, CHECKED, FINDINGS, JOB, PassGauges, PassTiming, Phase, RUNNING_TOO_LONG, Stepped,
    },
};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use support::passes::{
    ALONE, AMOUNT, AT_ONCE, Stack, Swapped, count, counts, credit_of, debit_of, member, moved,
    ordered, refund_of,
};
use time::OffsetDateTime;
use uuid::Uuid;

type KeyOf = fn(&str) -> String;

const NONE: [Uuid; 0] = [];
const SMALL: i64 = 24_000;
const LARGE: i64 = 76_000;

fn gauge(metrics: &Metrics, name: &str) -> i64 {
    let text = metrics.encode();
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{name} ")))
        .unwrap_or_else(|| panic!("{name} in {text}"));
    line.rsplit(' ').next().unwrap().parse().unwrap()
}

fn found(id: impl ToString, kind: &str) -> (String, String) {
    (id.to_string(), kind.to_owned())
}

fn sorted(mut found: Vec<(String, String)>) -> Vec<(String, String)> {
    found.sort();
    found
}

#[tokio::test]
async fn remittances_that_agree_end_a_pass_as_pass_and_only_those_at_rest_leave_the_list() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let completed = stack.completed(SMALL).await;
    let to_a_bank = stack.completed_to_a_bank_account(LARGE).await;
    let debited = stack.to_a_member(AMOUNT).await;
    stack
        .debited(&debited.id.to_string(), debited.sender, AMOUNT, false)
        .await;
    stack.stored(&debited, "DEBITED").await;
    let requested = stack.requested().await;
    let before = stack.kept_by_both().await;

    let first = stack.ended(&worker).await;

    assert_eq!(first["result"], "PASS", "{first}");
    assert_eq!(first["started_by"], "TIMER");
    assert_eq!(counts(&first), [4, 2, 2, 0, 0]);
    assert_eq!(count(&first, "findings"), 0);
    assert_eq!(first["walked"], true);
    assert_eq!(stack.kept().await, []);
    let mut open = vec![debited.id, requested];
    open.sort();
    assert_eq!(stack.listed().await, open);
    assert_eq!(stack.place().await["walk_from"], first["entries_until"]);
    assert_eq!(stack.kept_by_both().await, before);

    stack
        .credited(&debited.id.to_string(), debited.receiver.unwrap(), AMOUNT)
        .await;
    stack.stands(debited.id, "COMPLETED").await;
    let second = stack.ended(&worker).await;

    assert_eq!(second["result"], "PASS", "{second}");
    assert_eq!(second["entries_from"], first["entries_until"]);
    assert_eq!(count(&second, "entries_of_remittances"), 1);
    assert_eq!(counts(&second), [2, 1, 1, 0, 0]);
    assert_eq!(stack.listed().await, [requested]);
    assert!(!stack.listed().await.contains(&completed.id));
    assert!(!stack.listed().await.contains(&to_a_bank.id));
}

async fn swapped_remittances_are_both_found(to_a_bank_account: bool, swapped: &[(KeyOf, Swapped)]) {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let (a, b) = if to_a_bank_account {
        (
            stack.completed_to_a_bank_account(SMALL).await,
            stack.completed_to_a_bank_account(LARGE).await,
        )
    } else {
        (stack.completed(SMALL).await, stack.completed(LARGE).await)
    };
    let whole = stack.journal_of_the_remittances().await;
    assert_eq!(whole, (4, 2 * (SMALL + LARGE)));

    for (key_of, swapped) in swapped {
        stack
            .swaps(
                &key_of(&a.id.to_string()),
                &key_of(&b.id.to_string()),
                *swapped,
            )
            .await;
    }

    assert_eq!(stack.journal_of_the_remittances().await, whole);
    let ended = stack.ended(&worker).await;
    for sent in [&a, &b] {
        let (remittance_service, ledger) = stack.evidence(&sent.id.to_string()).await;
        println!("{} {remittance_service} | {ledger}", sent.amount);
        assert!(
            remittance_service.contains(&format!("amount {}", sent.amount)),
            "{remittance_service}"
        );
        assert!(
            remittance_service.contains("has other lines"),
            "{remittance_service}"
        );
        assert!(ledger.contains(&debit_of(&sent.id.to_string())), "{ledger}");
    }
    assert_eq!(
        stack.open().await,
        sorted(vec![found(a.id, "MISMATCH"), found(b.id, "MISMATCH")])
    );
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(counts(&ended), [2, 0, 0, 2, 0]);
    assert_eq!(count(&ended, "findings"), 2);
    let mut listed = vec![a.id, b.id];
    listed.sort();
    assert_eq!(stack.listed().await, listed);
}

#[tokio::test]
async fn two_remittances_whose_debits_were_swapped_in_the_ledger_are_both_found_though_count_and_sum_are_the_same()
 {
    swapped_remittances_are_both_found(false, &[(debit_of, Swapped::Lines)]).await;
}

#[tokio::test]
async fn two_remittances_whose_credits_were_swapped_in_the_ledger_are_both_found() {
    swapped_remittances_are_both_found(false, &[(credit_of, Swapped::Lines)]).await;
}

#[tokio::test]
async fn two_remittances_whose_amounts_were_swapped_under_the_same_members_are_both_found() {
    swapped_remittances_are_both_found(false, &[(debit_of, Swapped::Amounts)]).await;
}

#[tokio::test]
async fn two_remittances_to_a_bank_whose_waiting_items_were_swapped_are_both_found() {
    swapped_remittances_are_both_found(
        true,
        &[(debit_of, Swapped::OwnersOf("BANK_TRANSFER_CLEARING"))],
    )
    .await;
}

#[tokio::test]
async fn two_remittances_whose_debits_and_credits_were_both_swapped_are_both_found() {
    swapped_remittances_are_both_found(
        false,
        &[(debit_of, Swapped::Lines), (credit_of, Swapped::Lines)],
    )
    .await;
}

#[tokio::test]
async fn a_remittance_that_moved_between_the_two_looks_is_judged_by_the_second_look_of_the_pass_and_the_pass_ends_as_pass()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.to_a_member(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, false).await;
    stack.credited(&id, sent.receiver.unwrap(), AMOUNT).await;
    stack.stored(&sent, "DEBITED").await;

    let comparing = stack.walked(&worker).await;
    assert_eq!(comparing.phase, Phase::Comparing);
    let answered = &stack.money.reads.answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, comparing) = (worker.clone(), comparing.clone());
        async move { worker.step(&comparing).await }
    });
    answered.reached().await;
    stack.stands(sent.id, "COMPLETED").await;
    answered.let_through();
    let left = moved(stepping.await.unwrap().unwrap());

    let pass = stack.pass().await;
    assert_eq!(counts(&pass), [1, 0, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(sent.id, "NOT_COMPARED")]);
    assert_eq!(
        stack.evidence(&id).await.0,
        "the remittance moved between the two looks at it"
    );
    assert_eq!(stack.listed().await, [sent.id]);

    let ended = stack.finished(&worker, left).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [1, 1, 0, 0, 0]);
    assert_eq!(count(&ended, "findings"), 0);
    assert_eq!(stack.open().await, []);
    assert_eq!(
        stack.kept().await[0].cleared_pass_id,
        ended["pass_id"].as_i64()
    );
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_remittance_that_moves_at_both_looks_leaves_the_pass_incomplete_and_the_next_pass_judges_it()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.completed(AMOUNT).await;
    let still = stack.requested().await;

    let comparing = stack.walked(&worker).await;
    let left = stack
        .step_while_they_move(&worker, &comparing, &[sent.id])
        .await;
    let mut again = moved(worker.step(&left).await.unwrap());
    assert_eq!(again.phase, Phase::LookingAgain);
    again = stack
        .step_while_they_move(&worker, &again, &[sent.id])
        .await;
    let ended = stack.finished(&worker, again).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [2, 0, 1, 0, 1]);
    assert_eq!(count(&ended, "findings"), 0);
    assert_eq!(stack.open().await, [found(sent.id, "NOT_COMPARED")]);
    let mut listed = vec![sent.id, still];
    listed.sort();
    assert_eq!(stack.listed().await, listed);

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(counts(&next), [2, 1, 1, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, [still]);
}

#[tokio::test]
async fn an_action_of_a_person_kept_between_the_two_looks_defers_the_remittance_though_its_row_did_not_move()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.to_a_bank_account(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, true).await;
    stack.refunded(&refund_of(&id), &id).await;
    stack.stored(&sent, "REFUNDED").await;

    let comparing = stack.walked(&worker).await;
    let answered = &stack.money.reads.answered;
    answered.hold_the_next();
    let stepping = tokio::spawn({
        let (worker, comparing) = (worker.clone(), comparing.clone());
        async move { worker.step(&comparing).await }
    });
    answered.reached().await;
    stack
        .acted(
            sent.id,
            "CLOSE_AS_NOT_PAID",
            Some("CLOSED_WITHOUT_THE_BANK"),
        )
        .await;
    answered.let_through();
    moved(stepping.await.unwrap().unwrap());

    assert_eq!(counts(&stack.pass().await), [1, 0, 0, 0, 1]);
    assert_eq!(stack.open().await, [found(sent.id, "NOT_COMPARED")]);
    assert_eq!(stack.listed().await, [sent.id]);
}

#[tokio::test]
async fn a_remittance_that_changes_after_it_was_judged_at_rest_and_before_it_is_taken_off_the_list_stays_listed()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let untouched = stack.completed(AMOUNT).await;
    let mut refunded = Vec::new();
    for _ in 0..3 {
        let sent = stack.to_a_bank_account(AMOUNT).await;
        let id = sent.id.to_string();
        stack.debited(&id, sent.sender, AMOUNT, true).await;
        stack.refunded(&refund_of(&id), &id).await;
        stack.stored(&sent, "REFUNDED").await;
        refunded.push(sent.id);
    }
    let [paid, closed, acknowledged] = refunded[..] else {
        panic!("{refunded:?}");
    };

    let comparing = stack.walked(&worker).await;
    stack
        .step_while_its_writes_wait(&worker, &comparing, async {
            sqlx::query("UPDATE remittance SET paid_after_refund = true WHERE remittance_id = $1")
                .bind(paid)
                .execute(&stack.pool)
                .await
                .unwrap();
            stack
                .acted(closed, "CLOSE_AS_NOT_PAID", Some("CLOSED_WITHOUT_THE_BANK"))
                .await;
            stack
                .acted(acknowledged, "ACKNOWLEDGE_REFUNDED_BUT_PAID", None)
                .await;
        })
        .await;

    let pass = stack.pass().await;
    assert_eq!(counts(&pass), [4, 4, 0, 0, 0]);
    let mut listed = refunded.clone();
    listed.sort();
    assert_eq!(stack.listed().await, listed);
    assert!(!listed.contains(&untouched.id));
}

#[tokio::test]
async fn an_instance_that_lost_its_lease_in_a_step_writes_nothing_and_the_pass_is_the_one_of_the_holder()
 {
    let stack = Stack::start().await;
    let (a, b) = (stack.worker("a"), stack.worker("b"));
    let sent = stack.completed(SMALL).await;
    let other = stack.completed(LARGE).await;
    stack
        .swaps(
            &debit_of(&sent.id.to_string()),
            &debit_of(&other.id.to_string()),
            Swapped::Amounts,
        )
        .await;

    let comparing = stack.walked(&a).await;
    let asked = &stack.money.reads.asked;
    asked.hold_the_next();
    let stepping = tokio::spawn({
        let (a, comparing) = (a.clone(), comparing.clone());
        async move { a.step(&comparing).await }
    });
    asked.reached().await;
    stack.lease_runs_out().await;
    let ended = stack.ended(&b).await;
    let (kept, listed, place) = (
        stack.kept().await,
        stack.listed().await,
        stack.place().await,
    );
    asked.let_through();
    let late = stepping.await.unwrap().unwrap();

    assert_eq!(late, Stepped::Lost);
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(counts(&ended), [2, 0, 0, 2, 0]);
    assert_eq!(stack.pass().await, ended);
    assert_eq!(stack.kept().await, kept);
    assert_eq!(kept.len(), 2);
    assert_eq!(stack.listed().await, listed);
    assert_eq!(stack.place().await, place);
    assert_eq!(stack.passes().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_turn_at_once_hold_one_pass_and_end_each_pass_once() {
    let stack = Stack::start().await;
    let instances = [stack.worker("a"), stack.worker("b")];
    let ids: Vec<Uuid> = (0..450).map(|place| ordered(7, place)).collect();
    stack.these(&ids, "REQUESTED").await;

    for round in 1..=3 {
        let turning: Vec<_> = instances
            .iter()
            .cloned()
            .map(|instance| tokio::spawn(async move { instance.turn().await }))
            .collect();
        let mut ended = 0;
        for turned in turning {
            if let Some(Stepped::Ended(_)) = turned.await.unwrap().unwrap() {
                ended += 1;
            }
        }
        assert!(ended >= 1, "round {round}");
        let passes: Vec<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(pass) FROM remittance_ledger_pass pass ORDER BY pass_id",
        )
        .fetch_all(&stack.pool)
        .await
        .unwrap();
        for pass in passes.iter().filter(|pass| pass["phase"] == "ENDED") {
            assert_eq!(pass["result"], "PASS", "{pass}");
            assert_eq!(counts(pass), [450, 0, 450, 0, 0], "{pass}");
        }
        assert!(
            passes
                .iter()
                .filter(|pass| pass["phase"] != "ENDED")
                .count()
                <= 1
        );
    }
    assert_eq!(stack.listed().await.len(), 450);
}

#[tokio::test]
async fn a_ledger_that_is_behind_the_place_of_the_walk_costs_the_place_and_the_next_pass_starts_where_the_ledger_tells()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.completed(AMOUNT).await;
    let first = stack.ended(&worker).await;
    assert_eq!(first["result"], "PASS");
    let later = stack.completed(AMOUNT).await;

    sqlx::query("UPDATE remittance_ledger_place SET walk_from = '900000000000'")
        .execute(&stack.pool)
        .await
        .unwrap();
    let behind = stack.ended(&worker).await;

    assert_eq!(behind["result"], "INCOMPLETE", "{behind}");
    assert_eq!(behind["ledger_went_back"], true);
    assert_eq!(behind["walked"], true);
    assert_eq!(count(&behind, "entries_of_remittances"), 0);
    assert_eq!(counts(&behind), [1, 1, 0, 0, 0]);
    let told = stack.place().await;
    assert_ne!(told["walk_from"], "900000000000");
    assert_eq!(told["walk_from"], behind["entries_until"]);
    assert_eq!(stack.listed().await, NONE);

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(next["ledger_went_back"], false);
    assert_eq!(next["entries_from"], told["walk_from"]);
    assert_eq!(stack.place().await["walk_from"], next["entries_until"]);
    assert!(!stack.listed().await.contains(&sent.id));
    assert!(!stack.listed().await.contains(&later.id));
}

#[tokio::test]
async fn a_ledger_of_another_incarnation_costs_the_walk_its_place_and_the_pass_still_compares() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let first = stack.ended(&worker).await;
    assert_eq!(first["result"], "PASS");
    let incarnation = stack.place().await["ledger_incarnation"].clone();
    assert_ne!(incarnation, Value::Null);
    let sent = stack.completed(AMOUNT).await;

    stack.the_ledger_is_restored().await;
    let mut pass = worker.leased().await.unwrap().unwrap();
    pass = moved(worker.step(&pass).await.unwrap());
    let dropped = stack.pass().await;
    assert_eq!(dropped["ledger_went_back"], true);
    assert_eq!(dropped["entries_from"], Value::Null);
    assert_eq!(
        stack.place().await,
        json!({"only_row": true, "walk_from": null, "ledger_incarnation": null})
    );
    let restored = stack.finished(&worker, pass).await;

    assert_eq!(restored["result"], "INCOMPLETE", "{restored}");
    assert_eq!(restored["ledger_went_back"], true);
    assert_eq!(restored["walked"], true);
    assert_eq!(counts(&restored), [1, 0, 0, 1, 0]);
    assert_eq!(count(&restored, "findings"), 1);
    assert_eq!(stack.open().await, [found(sent.id, "MISSING")]);
    let place = stack.place().await;
    assert_eq!(place["walk_from"], restored["entries_until"]);
    assert_ne!(place["ledger_incarnation"], incarnation);
    assert!(place["ledger_incarnation"].is_string());
    assert_eq!(stack.listed().await, [sent.id]);

    let next = stack.ended(&worker).await;
    assert_eq!(next["ledger_went_back"], false);
    assert_eq!(next["result"], "MISMATCH", "{next}");
    assert_eq!(next["entries_from"], place["walk_from"]);
}

#[tokio::test]
async fn a_ledger_that_refuses_every_walk_leaves_no_place_and_the_listed_remittances_are_still_compared()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let reads = &stack.money.reads;
    let sent = stack.completed(AMOUNT).await;
    let still = stack.requested().await;
    let no_place = json!({"only_row": true, "walk_from": null, "ledger_incarnation": null});

    reads.walk_goes_back(true);
    let pages = reads.asked_for_entries();
    let pass = stack.ended(&worker).await;

    assert_eq!(reads.asked_for_entries(), pages + 2);
    assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
    assert_eq!(pass["ledger_went_back"], true);
    assert_eq!(pass["walked"], false);
    assert_eq!(pass["entries_from"], Value::Null);
    assert_eq!(counts(&pass), [2, 1, 1, 0, 0]);
    assert_eq!(stack.place().await, no_place);
    assert_eq!(stack.listed().await, [still]);
    assert!(!stack.listed().await.contains(&sent.id));

    reads.walk_goes_back(false);
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(stack.place().await["walk_from"], next["entries_until"]);
}

#[tokio::test]
async fn an_entry_without_a_remittance_is_found_by_the_walk_and_cleared_only_by_a_step_that_asked_about_it()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");

    let id = stack.orphan().await;
    let first = stack.ended(&worker).await;

    assert_eq!(first["result"], "MISMATCH", "{first}");
    assert_eq!(count(&first, "findings"), 1);
    assert_eq!(count(&first, "entries_of_remittances"), 1);
    assert_eq!(counts(&first), [0, 0, 0, 0, 0]);
    assert_eq!(stack.open().await, [found(&id, ALONE)]);
    let (remittance_service, ledger) = stack.evidence(&id).await;
    assert_eq!(remittance_service, "no remittance has this id");
    assert!(
        ledger.starts_with(&format!("entries CREDIT {}", credit_of(&id))),
        "{ledger}"
    );
    assert_eq!(stack.listed().await, NONE);

    let second = stack.ended(&worker).await;
    assert_eq!(count(&second, "entries_of_remittances"), 0);
    assert_eq!(second["result"], "MISMATCH", "{second}");
    assert_eq!(count(&second, "findings"), 1);
    let kept = stack.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].passes_seen, 2);
    assert_eq!(Some(kept[0].last_pass_id), second["pass_id"].as_i64());

    let reads = &stack.money.reads;
    reads.by_id_fail(true);
    let silent = stack.timed(
        "a",
        PassTiming {
            ledger_waited_for_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let unasked = stack.ended(&silent).await;
    assert_eq!(unasked["result"], "INCOMPLETE", "{unasked}");
    assert_eq!(count(&unasked, "entries_not_asked"), 1);
    assert_eq!(stack.open().await, [found(&id, ALONE)]);
    assert_eq!(stack.kept().await[0].passes_seen, 2);
    reads.by_id_fail(false);

    stack.erased(&credit_of(&id)).await;
    let cleared = stack.ended(&worker).await;
    assert_eq!(cleared["result"], "PASS", "{cleared}");
    assert_eq!(stack.open().await, []);
    assert_eq!(
        stack.kept().await[0].cleared_pass_id,
        cleared["pass_id"].as_i64()
    );
}

#[tokio::test]
async fn an_id_that_is_no_uuid_as_the_service_writes_it_is_an_entry_without_a_remittance_and_a_long_one_stops_no_pass()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.completed(AMOUNT).await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let receiver = sent.receiver.unwrap().to_string();
    let lines = [
        (("BANK", ""), AMOUNT),
        (("WALLET", receiver.as_str()), -AMOUNT),
    ];
    let upper = sent.id.to_string().to_uppercase();
    let simple = sent.id.simple().to_string();
    let braced = sent.id.braced().to_string();
    let long = "x".repeat(LONGEST_ID_ASKED + 1);
    let named = [upper, simple, braced, "not-a-uuid".to_owned(), long.clone()];
    for id in &named {
        stack.posts(&refund_of(id), &lines).await;
    }
    stack.posts(&credit_of("not-a-uuid"), &lines).await;

    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(count(&ended, "entries_of_remittances"), 6);
    assert_eq!(count(&ended, "findings"), 5);
    assert_eq!(counts(&ended), [0, 0, 0, 0, 0]);
    assert_eq!(
        stack.open().await,
        sorted(named.iter().map(|id| found(id, ALONE)).collect())
    );
    let (_, both) = stack.evidence("not-a-uuid").await;
    assert!(both.contains(&credit_of("not-a-uuid")), "{both}");
    assert!(both.contains(&refund_of("not-a-uuid")), "{both}");
    let (_, walked) = stack.evidence(&long).await;
    assert_eq!(walked, format!("entries walked {}", refund_of(&long)));
    assert_eq!(stack.listed().await, NONE);

    let asked = stack.money.reads.asked_by_id();
    let next = stack.ended(&worker).await;
    assert_eq!(stack.money.reads.asked_by_id(), asked + 1);
    assert_eq!(next["result"], "MISMATCH", "{next}");
    assert_eq!(count(&next, "findings"), 5);
    assert_eq!(count(&next, "entries_not_asked"), 0);
    assert!(stack.kept().await.iter().all(|kept| kept.passes_seen == 2));
    assert_eq!(stack.evidence(&long).await.1, walked);

    stack.posts(&credit_of(&long), &lines).await;
    stack.ended(&worker).await;
    assert_eq!(
        stack.evidence(&long).await.1,
        format!("{walked}; entries walked {}", credit_of(&long))
    );
}

#[tokio::test]
async fn a_refund_of_one_remittance_under_the_request_of_another_is_judged_for_both() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let a = stack.to_a_member(SMALL).await;
    stack
        .debited(&a.id.to_string(), a.sender, SMALL, false)
        .await;
    stack.stored(&a, "DEBITED").await;
    let b = stack.completed(LARGE).await;
    let by = refund_of(&b.id.to_string());
    stack.refunded(&by, &a.id.to_string()).await;

    let unknown = stack.ended(&worker).await;

    assert_eq!(unknown["result"], "MISMATCH", "{unknown}");
    assert_eq!(counts(&unknown), [2, 0, 0, 2, 0]);
    assert_eq!(
        stack.open().await,
        sorted(vec![found(a.id, "UNEXPECTED"), found(b.id, "UNEXPECTED")])
    );
    let (of_a, ledger_of_a) = stack.evidence(&a.id.to_string()).await;
    assert!(
        of_a.ends_with("REFUND_BY_ANOTHER is not expected"),
        "{of_a}"
    );
    assert!(
        ledger_of_a.contains(&format!("REFUND_BY_ANOTHER {by}")),
        "{ledger_of_a}"
    );
    let (of_b, ledger_of_b) = stack.evidence(&b.id.to_string()).await;
    assert!(of_b.ends_with("REFUND is not expected"), "{of_b}");
    assert!(
        ledger_of_b.contains(&format!("REFUND {by}")),
        "{ledger_of_b}"
    );

    sqlx::query(
        "UPDATE remittance SET remittance_status = 'REFUNDED', refunded_by_request_id = $2, updated_at = now() \
         WHERE remittance_id = $1",
    )
    .bind(a.id)
    .bind(&by)
    .execute(&stack.pool)
    .await
    .unwrap();
    let known = stack.ended(&worker).await;

    assert_eq!(known["result"], "MISMATCH", "{known}");
    assert_eq!(counts(&known), [2, 1, 0, 1, 0]);
    assert_eq!(stack.open().await, [found(b.id, "UNEXPECTED")]);
    assert_eq!(stack.listed().await, [b.id]);
}

#[tokio::test]
async fn a_remittance_the_ledger_fails_for_is_not_compared_and_the_others_of_the_batch_are_judged()
{
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<Uuid> = (0..REMITTANCES_ASKED_AT_ONCE)
        .map(|place| ordered(3, place))
        .collect();
    stack.these(&ids, "REQUESTED").await;
    let refused = ids[77];
    let reads = &stack.money.reads;
    reads.fail_for(&[refused.to_string()]);

    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [200, 0, 199, 0, 1]);
    assert_eq!(stack.open().await, [found(refused, "NOT_COMPARED")]);
    let (remittance_service, ledger) = stack.evidence(&refused.to_string()).await;
    assert_eq!(remittance_service, "");
    assert!(ledger.contains("503"), "{ledger}");
    assert_eq!(stack.listed().await.len(), 200);

    reads.fail_for(&[]);
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(counts(&next), [200, 0, 200, 0, 0]);
    assert_eq!(stack.open().await, []);
}

#[tokio::test]
async fn a_ledger_that_does_not_answer_the_walk_for_too_long_ends_the_pass_incomplete_and_the_next_pass_compares()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.completed(AMOUNT).await;
    let reads = &stack.money.reads;
    reads.entries_fail(true);

    let waits = worker.turn().await.unwrap();
    assert!(matches!(waits, Some(Stepped::Waits(_))), "{waits:?}");
    let waiting = stack.pass().await;
    assert_eq!(waiting["phase"], "WALKING");
    assert_eq!(waiting["lease_id"], Value::Null);
    let again = worker.turn().await.unwrap();
    assert!(matches!(again, Some(Stepped::Waits(_))), "{again:?}");
    assert_eq!(stack.passes().await, 1);

    sqlx::query("UPDATE remittance_ledger_pass SET moved_at = moved_at - interval '31 minutes'")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(ended["walked"], false);
    assert_eq!(counts(&ended), [1, 1, 0, 0, 0]);
    assert_eq!(stack.listed().await, NONE);
    assert_eq!(stack.place().await["walk_from"], Value::Null);

    reads.entries_fail(false);
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(stack.passes().await, 2);
    assert!(!stack.listed().await.contains(&sent.id));
}

#[tokio::test]
async fn a_pass_waits_where_it_is_while_the_ledger_is_silent_and_after_too_long_ends_incomplete_with_the_rest_not_compared()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<Uuid> = (0..REMITTANCES_ASKED_AT_ONCE + 50)
        .map(|place| ordered(5, place))
        .collect();
    stack.these(&ids, "REQUESTED").await;
    let comparing = stack.walked(&worker).await;
    let after_a_batch = moved(worker.step(&comparing).await.unwrap());
    worker.release(&after_a_batch).await.unwrap();
    let reads = &stack.money.reads;
    reads.by_id_fail(true);

    let waits = worker.turn().await.unwrap();
    assert!(matches!(waits, Some(Stepped::Waits(_))), "{waits:?}");
    let waiting = stack.pass().await;
    assert_eq!(waiting["phase"], "COMPARING");
    assert_eq!(waiting["looked_after"], json!(ids[199].to_string()));
    assert_eq!(counts(&waiting), [200, 0, 200, 0, 0]);
    let asked = stack.asked();
    let still = worker.turn().await.unwrap();
    assert!(matches!(still, Some(Stepped::Waits(_))), "{still:?}");
    assert_eq!(stack.asked(), asked + 2);
    assert_eq!(
        stack.pass().await["looked_after"],
        json!(ids[199].to_string())
    );

    reads.by_id_fail(false);
    let went_on = stack.ended(&worker).await;
    assert_eq!(went_on["result"], "PASS", "{went_on}");
    assert_eq!(counts(&went_on), [250, 0, 250, 0, 0]);

    let comparing = stack.walked(&worker).await;
    let after_a_batch = moved(worker.step(&comparing).await.unwrap());
    worker.release(&after_a_batch).await.unwrap();
    reads.by_id_fail(true);
    let waits = worker.turn().await.unwrap();
    assert!(matches!(waits, Some(Stepped::Waits(_))), "{waits:?}");
    sqlx::query("UPDATE remittance_ledger_pass SET moved_at = moved_at - interval '31 minutes' WHERE ended_at IS NULL")
        .execute(&stack.pool)
        .await
        .unwrap();
    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "INCOMPLETE", "{ended}");
    assert_eq!(counts(&ended), [250, 0, 200, 0, 50]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await.len(), 250);
    assert_eq!(stack.passes().await, 2);
}

#[tokio::test]
async fn a_pass_that_gives_the_ledger_up_counts_what_is_left_only_when_it_ends() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let ids: Vec<Uuid> = (0..REMITTANCES_ASKED_AT_ONCE + 50)
        .map(|place| ordered(5, place))
        .collect();
    stack.these(&ids, "REQUESTED").await;
    let comparing = stack.walked(&worker).await;
    let after_a_batch = moved(worker.step(&comparing).await.unwrap());
    worker.release(&after_a_batch).await.unwrap();
    let reads = &stack.money.reads;
    reads.by_id_fail(true);
    let waits = worker.turn().await.unwrap();
    assert!(matches!(waits, Some(Stepped::Waits(_))), "{waits:?}");
    sqlx::raw_sql(
        "UPDATE remittance_ledger_pass SET moved_at = moved_at - interval '31 minutes' WHERE ended_at IS NULL; \
         ALTER TABLE remittance_ledger_pass ADD CONSTRAINT no_pass_ends CHECK (ended_at IS NULL) NOT VALID",
    )
    .execute(&stack.pool)
    .await
    .unwrap();

    let failed = worker.turn().await;

    assert!(failed.is_err(), "{failed:?}");
    let open = stack.pass().await;
    assert_eq!(open["ended_at"], Value::Null);
    assert_eq!(counts(&open), [200, 0, 200, 0, 0]);
    sqlx::raw_sql("ALTER TABLE remittance_ledger_pass DROP CONSTRAINT no_pass_ends")
        .execute(&stack.pool)
        .await
        .unwrap();
    reads.by_id_fail(false);
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [250, 0, 250, 0, 0]);
}

#[tokio::test]
async fn an_entry_posted_between_the_walk_and_the_question_is_judged_from_the_answer_and_walked_by_the_next_pass()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.to_a_member(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, false).await;
    stack.stored(&sent, "COMPLETED").await;

    let comparing = stack.walked(&worker).await;
    let walked = stack.pass().await;
    assert_eq!(count(&walked, "entries_of_remittances"), 0);
    stack.credited(&id, sent.receiver.unwrap(), AMOUNT).await;
    let ended = stack.finished(&worker, comparing).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [1, 1, 0, 0, 0]);
    let watermark = |pass: &Value| {
        pass["ledger_watermark"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    assert!(watermark(&ended) > watermark(&walked), "{ended} {walked}");
    let told = stack.money.reads.answers();
    let (_, by_id) = told
        .iter()
        .rev()
        .find(|(path, _)| path.ends_with("by-id"))
        .unwrap();
    assert_eq!(by_id["watermark"], ended["ledger_watermark"]);
    assert_eq!(
        by_id["remittances"][0]["entries"].as_array().unwrap().len(),
        2
    );
    assert_eq!(stack.listed().await, NONE);

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(count(&next, "entries_of_remittances"), 1);
    assert_eq!(counts(&next), [1, 1, 0, 0, 0]);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_remittance_stored_by_0_22_0_is_listed_by_the_walk_and_judged_by_the_same_pass() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let agrees = stack.to_a_member(SMALL).await;
    let differs = stack.to_a_member(LARGE).await;
    for sent in [&agrees, &differs] {
        let id = sent.id.to_string();
        stack.debited(&id, sent.sender, sent.amount, false).await;
        stack
            .credited(&id, sent.receiver.unwrap(), sent.amount)
            .await;
    }
    stack.stored_by_0_22_0(&agrees, "COMPLETED").await;
    stack.stored_by_0_22_0(&differs, "FAILED").await;
    assert_eq!(stack.listed().await, NONE);

    let ended = stack.ended(&worker).await;

    assert_eq!(count(&ended, "entries_of_remittances"), 4);
    assert_eq!(counts(&ended), [2, 1, 0, 1, 0]);
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(stack.open().await, [found(differs.id, "UNEXPECTED")]);
    assert_eq!(stack.listed().await, [differs.id]);
}

#[tokio::test]
async fn an_entry_alone_whose_remittance_is_there_when_asked_again_is_cleared_and_judged_by_that_pass()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let sent = stack.to_a_member(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, false).await;
    let alone = stack.ended(&worker).await;
    assert_eq!(alone["result"], "MISMATCH");
    assert_eq!(stack.open().await, [found(&id, ALONE)]);

    stack.stored_by_0_22_0(&sent, "DEBITED").await;
    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "PASS", "{ended}");
    assert_eq!(counts(&ended), [1, 0, 1, 0, 0]);
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, [sent.id]);
}

#[tokio::test]
async fn an_id_that_is_listed_and_has_no_remittance_leaves_the_list_and_what_the_ledger_keeps_under_it_is_found()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let (nothing, something) = (Uuid::now_v7(), Uuid::now_v7());
    let receiver = member();
    stack.wallet_of(receiver, 0).await;
    stack
        .credited(&something.to_string(), receiver, AMOUNT)
        .await;
    stack.lists(&[nothing, something]).await;

    let ended = stack.ended(&worker).await;

    assert_eq!(ended["result"], "MISMATCH", "{ended}");
    assert_eq!(counts(&ended), [0, 0, 0, 0, 0]);
    assert_eq!(stack.open().await, [found(something, ALONE)]);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_finding_is_seen_again_by_the_next_pass_and_cleared_once_the_ledger_is_mended() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent = stack.to_a_member(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, false).await;
    stack.stored(&sent, "COMPLETED").await;

    let first = stack.ended(&worker).await;
    let second = stack.ended(&worker).await;

    assert_eq!(first["result"], "MISMATCH");
    assert_eq!(second["result"], "MISMATCH");
    let kept = stack.kept().await;
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].kind.as_str(), kept[0].passes_seen), ("MISSING", 2));
    assert_eq!(Some(kept[0].first_pass_id), first["pass_id"].as_i64());
    assert_eq!(stack.listed().await, [sent.id]);

    stack.credited(&id, sent.receiver.unwrap(), AMOUNT).await;
    let mended = stack.ended(&worker).await;

    assert_eq!(mended["result"], "PASS", "{mended}");
    assert_eq!(counts(&mended), [1, 1, 0, 0, 0]);
    assert_eq!(
        stack.kept().await[0].cleared_pass_id,
        mended["pass_id"].as_i64()
    );
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn a_remittance_at_rest_stays_listed_while_an_entry_alone_under_its_id_is_open() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    let sent = stack.to_a_member(AMOUNT).await;
    let id = sent.id.to_string();
    stack.debited(&id, sent.sender, AMOUNT, false).await;
    stack.credited(&id, sent.receiver.unwrap(), AMOUNT).await;
    assert_eq!(stack.ended(&worker).await["result"], "MISMATCH");
    assert_eq!(stack.open().await, [found(&id, ALONE)]);
    stack.stored(&sent, "COMPLETED").await;

    let reads = &stack.money.reads;
    reads.by_id_fail(true);
    let impatient = stack.timed(
        "a",
        PassTiming {
            ledger_waited_for_at_most: Duration::ZERO,
            ..AT_ONCE
        },
    );
    let comparing = stack.walked(&impatient).await;
    reads.by_id_fail(false);
    let unasked = stack.finished(&impatient, comparing).await;

    assert_eq!(unasked["result"], "INCOMPLETE", "{unasked}");
    assert_eq!(count(&unasked, "entries_not_asked"), 1);
    assert_eq!(counts(&unasked), [1, 1, 0, 0, 0]);
    assert_eq!(stack.open().await, [found(&id, ALONE)]);
    assert_eq!(stack.listed().await, [sent.id]);

    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "PASS", "{next}");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.listed().await, NONE);
}

#[tokio::test]
async fn the_gauges_tell_the_open_findings_the_last_whole_pass_and_a_pass_that_runs_too_long() {
    let stack = Stack::start().await;
    let hourly = PassTiming {
        start_every: Duration::from_secs(3600),
        ..AT_ONCE
    };
    let worker = stack.worker("a");
    let metrics = Metrics::default();
    let gauges = PassGauges::new(&metrics, hourly);

    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, CHECKED), 0);
    assert_eq!(gauge(&metrics, FINDINGS), 0);

    let sent = stack.to_a_member(AMOUNT).await;
    stack
        .debited(&sent.id.to_string(), sent.sender, AMOUNT, false)
        .await;
    stack.stored(&sent, "COMPLETED").await;
    let moving = stack.completed(AMOUNT).await;
    let comparing = stack.walked(&worker).await;
    let mut pass = stack
        .step_while_they_move(&worker, &comparing, &[moving.id])
        .await;
    pass = moved(worker.step(&pass).await.unwrap());
    pass = stack
        .step_while_they_move(&worker, &pass, &[moving.id])
        .await;
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, RUNNING_TOO_LONG), 0);
    let started: i64 = sqlx::query_scalar(
        "SELECT floor(extract(epoch FROM started_at))::bigint FROM remittance_ledger_pass",
    )
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(gauge(&metrics, CHECKED), started);
    sqlx::query(
        "UPDATE remittance_ledger_pass SET started_at = started_at - interval '61 minutes'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, RUNNING_TOO_LONG), 1);
    assert_eq!(gauge(&metrics, CHECKED), started - 61 * 60);

    let incomplete = stack.finished(&worker, pass).await;
    assert_eq!(incomplete["result"], "INCOMPLETE", "{incomplete}");
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(gauge(&metrics, RUNNING_TOO_LONG), 0);
    assert_eq!(gauge(&metrics, FINDINGS), 1);
    assert_eq!(gauge(&metrics, ACCEPTED), 0);
    assert_eq!(gauge(&metrics, CHECKED), started - 61 * 60);

    let whole = stack.ended(&worker).await;
    assert_eq!(whole["result"], "MISMATCH", "{whole}");
    gauges.read(&stack.pool).await.unwrap();
    let ended: i64 = sqlx::query_scalar(
        "SELECT floor(extract(epoch FROM max(ended_at)))::bigint FROM remittance_ledger_pass",
    )
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    assert_eq!(gauge(&metrics, CHECKED), ended);

    sqlx::query(
        "INSERT INTO remittance_ledger_finding_action \
             (finding_id, action, staff, reason_code, reason, reference, remittance_service, ledger) \
         SELECT finding_id, 'ACCEPT', 'operator-kim', 'OTHER', 'the credit follows by hand', 'OPS-899', \
             remittance_service, ledger \
         FROM remittance_ledger_finding WHERE cleared_at IS NULL AND kind = 'MISSING'",
    )
    .execute(&stack.pool)
    .await
    .unwrap();
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(
        (gauge(&metrics, FINDINGS), gauge(&metrics, ACCEPTED)),
        (0, 1)
    );

    sqlx::query("UPDATE remittance_ledger_finding SET ledger = ledger || ' and more' WHERE cleared_at IS NULL")
        .execute(&stack.pool)
        .await
        .unwrap();
    gauges.read(&stack.pool).await.unwrap();
    assert_eq!(
        (gauge(&metrics, FINDINGS), gauge(&metrics, ACCEPTED)),
        (1, 0)
    );
}

#[tokio::test]
async fn the_tables_of_a_pass_refuse_a_result_the_pass_did_not_show() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let pass = stack.walked(&worker).await;
    let change: i64 = sqlx::query_scalar(
        "INSERT INTO scheduled_job_change (job_name, action, staff, reason_code, reason, request_key, paused_until) \
         VALUES ('check-remittances-against-the-ledger', 'PAUSE', 'operator-kim', 'OTHER', 'a reason', $1, now() + interval '1 hour') \
         RETURNING change_id",
    )
    .bind(Uuid::now_v7().to_string())
    .fetch_one(&stack.pool)
    .await
    .unwrap();
    let ends = |shown: &str, result: &str| {
        let counted = if shown.contains("findings") {
            ""
        } else {
            "findings = 0, "
        };
        format!(
            "UPDATE remittance_ledger_pass SET {counted}phase = 'ENDED', ended_at = now(), result = '{result}', \
             lease_id = NULL, leased_by = NULL, leased_until = NULL, {shown} WHERE pass_id = {}",
            pass.pass_id
        )
    };
    let shown = "result_says_what_was_shown";
    let refused = [
        (ends(&format!("stop_asked_by_change = {change}"), "PASS"), shown),
        (ends(&format!("stop_asked_by_change = {change}, findings = 1"), "MISMATCH"), shown),
        (ends("ledger_went_back = true", "PASS"), shown),
        (ends("walked = false", "PASS"), shown),
        (ends("entries_until = entries_from", "PASS"), shown),
        (ends("entries_not_asked = 1", "PASS"), shown),
        (ends("remittances_read = 1, not_compared = 1", "PASS"), shown),
        (ends("remittances_read = 1, not_compared = 1, findings = 1", "MISMATCH"), shown),
        (ends("findings = 1", "PASS"), shown),
        (ends("findings = 0", "MISMATCH"), shown),
        (ends("findings = 0", "INCOMPLETE"), shown),
        (ends("remittances_read = 2, matched = 1", "PASS"), "counts_each_remittance_once"),
        (ends("entries_of_remittances = entries_walked + 1", "PASS"), "counts_entries_it_walked"),
        (
            format!("UPDATE remittance_ledger_pass SET phase = 'ENDED' WHERE pass_id = {}", pass.pass_id),
            "ends_whole",
        ),
        (
            "INSERT INTO remittance_ledger_pass (started_at, moved_at, started_by) VALUES (now(), now(), 'STAFF')".to_owned(),
            "staff_start_has_its_change",
        ),
        (
            "INSERT INTO remittance_ledger_pass (started_at, moved_at, started_by) VALUES (now(), now(), 'TIMER')".to_owned(),
            "remittance_ledger_pass_one_open",
        ),
        (
            "INSERT INTO remittance_ledger_place DEFAULT VALUES".to_owned(),
            "remittance_ledger_place",
        ),
        (
            format!(
                "INSERT INTO remittance_ledger_finding (named_id, kind, first_pass_id, last_pass_id, remittance_service, ledger) \
                 VALUES ('x', 'LOST', {0}, {0}, '', '')",
                pass.pass_id
            ),
            "remittance_ledger_finding",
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

    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "PASS", "{ended}");
}

#[tokio::test]
async fn a_pass_starts_once_in_a_slot_of_its_schedule_and_a_slot_starts_a_quarter_past_the_hour() {
    let stack = Stack::start().await;
    let hourly = stack.timed("a", PassTiming::default());
    let schedule = hourly.definition().schedule;
    let at = |seconds: i64| OffsetDateTime::from_unix_timestamp(seconds).unwrap();
    const AN_HOUR_BEGINS: i64 = 1_800_000_000;
    assert_eq!(AN_HOUR_BEGINS % 3600, 0);
    assert_eq!(hourly.definition().name, JOB);
    assert_eq!(schedule.period, Duration::from_secs(3600));
    assert_eq!(
        schedule.slot_of(at(AN_HOUR_BEGINS + 899)),
        at(AN_HOUR_BEGINS - 2700)
    );
    assert_eq!(
        schedule.slot_of(at(AN_HOUR_BEGINS + 900)),
        at(AN_HOUR_BEGINS + 900)
    );

    let first = stack.ended(&hourly).await;
    assert_eq!(first["result"], "PASS");
    let started = |at: &'static str| {
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE remittance_ledger_pass SET started_at = now() {at}"
        )))
        .execute(&stack.pool)
    };
    started("+ interval '10 minutes'").await.unwrap();
    assert_eq!(hourly.turn().await.unwrap(), None);
    assert_eq!(stack.passes().await, 1);

    started("- interval '61 minutes'").await.unwrap();
    let second = stack.ended(&hourly).await;
    assert_eq!(second["result"], "PASS");
    assert_eq!(stack.passes().await, 2);
}
