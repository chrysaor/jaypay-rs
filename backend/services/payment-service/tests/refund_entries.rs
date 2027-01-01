mod support;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use payment_service::{
    adapter::{
        ledger_findings::{LedgerFindings, Sides, counted},
        ledger_pass::{LONGEST_STEPS, Pass, Phase, StepTaken, Stepped},
    },
    domain::debit_request_id,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use support::{
    Postgres,
    beside::Terms,
    faults::went_back,
    passes::{ENDS_WITHIN, Stack, Worker, count, counts, moved, named, range},
    refunds::{EntryFinding, kinds, refund_counts, refund_range},
    request_id,
};
use tokio::time::timeout;
use tracing::{
    Dispatch, Event, Metadata, Subscriber,
    field::{Field, Visit},
    instrument::WithSubscriber,
    span,
};

const WITHOUT: &str = "REFUND_ENTRY_WITHOUT_A_REFUND";
const THE_TABLES_OF_BEFORE_THE_ENTRIES_OF_REFUNDS: i64 = 53;

fn keys(found: &[EntryFinding]) -> Vec<&str> {
    found.iter().map(|found| found.entry_key.as_str()).collect()
}

impl Stack {
    async fn becomes_another_ledger(&self) {
        sqlx::query("UPDATE payout_control SET incarnation = gen_random_uuid()")
            .execute(self.beside.money.pool())
            .await
            .unwrap();
    }

    async fn ended_behind_every_entry(&self, worker: &Worker) -> Value {
        self.every_entry_is_behind_the_bound().await;
        self.ended(worker).await
    }
}

type SpoilThePage = fn(&mut Value);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_that_arrives_after_its_refund_was_refused_and_agreed_is_found() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "AWAITING_APPROVAL").await;
    stack.compared(&worker).await;
    stack.refund_becomes(refund, "REFUSED").await;
    let agreed = stack.ended(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    assert_eq!(refund_counts(&agreed), [1, 1, 0, 0, 0]);

    stack.refund_is_recorded(refund).await;
    for passes_seen in 1..=2 {
        let found = stack.ended_behind_every_entry(&worker).await;
        assert_eq!(found["result"], "MISMATCH");
        assert_eq!(refund_counts(&found), [1, 0, 0, 1, 0]);
        assert_eq!(
            stack.open_of_refunds().await,
            kinds(&[(refund, "ENTRY_OF_A_REFUND_NOT_MADE")])
        );
        let kept = stack.refund_findings().await;
        assert_eq!(kept.last().unwrap().passes_seen, passes_seen);
        assert_eq!(stack.refunded_late().await, Vec::<i64>::new());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_of_a_refund_that_is_compared_later_is_not_noted_and_one_of_before_is() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let before = stack.refund(payment, "REFUSED").await;
    stack.compared(&worker).await;
    let later = stack.refunded(payment, "SUCCEEDED").await;
    stack.refund_is_recorded(before).await;
    stack.every_entry_is_behind_the_bound().await;

    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    assert_eq!(stack.refunded_late().await, [before]);
    assert_eq!(count(&stack.pass().await, "refund_entries"), 2);
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(refund_counts(&ended), [1, 0, 0, 1, 0]);
    assert!(before < later);
    assert_eq!(refund_counts(&stack.ended(&worker).await), [2, 1, 0, 1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_whose_refund_does_not_exist_is_one_finding_that_is_accepted_once() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let (refund, key) = stack.recorded_without_a_row(payment).await;

    let first = stack.ended_behind_every_entry(&worker).await;
    assert_eq!(first["result"], "MISMATCH", "{first}");
    assert_eq!(count(&first, "findings"), 1);
    let found = stack.open_entries().await.pop().unwrap();
    assert_eq!(
        found,
        EntryFinding {
            finding_id: found.finding_id,
            payment_id: Some(payment),
            refund_id: Some(refund),
            entry_key: key.clone(),
            kind: WITHOUT.to_owned(),
            passes_seen: 1,
        }
    );
    let (payment_service, ledger) = stack.refund_evidence(refund, WITHOUT).await;
    assert_eq!(payment_service, "no refund");
    assert!(ledger.starts_with("REFUNDED, "), "{ledger}");
    LedgerFindings::new(stack.pool().clone())
        .accept(
            found.finding_id,
            &Sides {
                payment_service: Some(payment_service),
                ledger: Some(ledger),
            },
            &jaypay_common::staff::StaffReason {
                code: "OTHER",
                note: "Known".to_owned(),
                reference: Some("INC-7".to_owned()),
                staff: "operator-kim".to_owned(),
            },
            None,
        )
        .await
        .unwrap();

    for passes_seen in 2..=4 {
        if passes_seen == 3 {
            stack.becomes_another_ledger().await;
        }
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["ledger_went_back"], passes_seen == 3);
        assert_eq!(count(&pass, "findings"), 1);
        assert_eq!(count(&pass, "entries_not_asked"), 0);
        let again = stack.open_entries().await;
        assert_eq!(
            (again.len(), again[0].finding_id, again[0].passes_seen),
            (1, found.finding_id, passes_seen)
        );
        let counted = counted(stack.pool()).await.unwrap();
        assert_eq!(counted.len(), 1, "{counted:?}");
        assert_eq!((counted[0].open, counted[0].accepted), (0, 1));
    }

    stack.the_ledger_loses(&key).await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open_entries().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refund_that_took_the_id_of_a_lost_one_neither_hides_nor_clears_its_entry() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let other = stack.debited("PAID").await;
    let (lost, key) = stack.recorded_without_a_row(payment).await;
    let next = stack.refund(other, "REFUSED").await;
    stack.refund_takes_the_id(next, lost).await;

    let found = stack.ended_behind_every_entry(&worker).await;
    assert_eq!(found["result"], "MISMATCH");
    for (result, read) in [("MISMATCH", 2), ("MISMATCH", 1)] {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], result);
        assert_eq!(refund_counts(&pass), [read, read - 1, 0, 1, 0]);
        assert_eq!(keys(&stack.open_entries().await), [key.as_str()]);
        assert_eq!(stack.open_of_refunds().await, kinds(&[(lost, WITHOUT)]));
    }

    stack.refund_is_recorded(lost).await;
    let both = stack.ended_behind_every_entry(&worker).await;
    assert_eq!(refund_counts(&both), [2, 0, 0, 2, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[(lost, "ENTRY_OF_A_REFUND_NOT_MADE"), (lost, WITHOUT)])
    );
    assert_eq!(stack.open_payments().await.len(), 2);

    let waiting = stack.refund(other, "REQUESTED").await;
    assert_eq!(
        refund_counts(&stack.compared(&worker).await),
        [3, 0, 1, 2, 0]
    );
    stack
        .refund_is_changed(lost, "refund_status = 'LOST'")
        .await;
    let failing = &stack.beside.faults.refunds;
    failing.fail_for([lost.to_string()]);
    let unread = stack.ended(&worker).await;
    assert_eq!(unread["result"], "INCOMPLETE");
    assert_eq!(refund_counts(&unread), [3, 0, 1, 0, 2]);
    let shown: Vec<String> = sqlx::query_scalar(
        "SELECT payment_service FROM payment_ledger_finding \
         WHERE kind = 'REFUND_NOT_COMPARED' AND cleared_at IS NULL ORDER BY payment_id",
    )
    .fetch_all(stack.pool())
    .await
    .unwrap();
    assert_eq!(shown[0], "no refund");
    assert!(shown[1].contains("\"LOST\""), "{shown:?}");
    failing.fail_for([]);
    stack
        .refund_is_changed(lost, "refund_status = 'REFUSED'")
        .await;
    let again = stack.ended(&worker).await;
    assert_eq!(again["result"], "MISMATCH");
    assert_eq!(refund_counts(&again), [3, 0, 1, 2, 0]);
    assert_eq!(
        stack.open_of_refunds().await,
        kinds(&[
            (lost, "ENTRY_OF_A_REFUND_NOT_MADE"),
            (lost, WITHOUT),
            (waiting, "REFUND_STILL_OPEN"),
        ])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_entries_that_name_one_refund_number_than_the_ledger_answers_at_once_are_all_judged() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let many = 201;
    for payment in 1..=many {
        stack.gives_back(&format!("refund:{payment}:9")).await;
    }

    let judged = stack.ended_behind_every_entry(&worker).await;

    assert_eq!(judged["result"], "MISMATCH");
    assert_eq!(refund_counts(&judged), [many, 0, 0, many, 0]);
    let payments: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT payment_id) FROM payment_ledger_finding WHERE cleared_at IS NULL",
    )
    .fetch_one(stack.pool())
    .await
    .unwrap();
    assert_eq!(payments, many);
    let again = stack.ended(&worker).await;
    assert_eq!(refund_counts(&again), [many, 0, 0, many, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_that_gives_back_under_a_key_no_refund_can_have_is_asked_for_until_it_is_gone() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    stack
        .beside
        .ledger(
            "/money/refund",
            json!({
                "requestId": "given-back", "refundedRequestId": debit_request_id(payment),
            }),
        )
        .await;
    let strange = [
        "refund:007:1",
        "refund:0:1",
        "refund:1:0",
        "refund:7:1000000000000000000",
        "refund:99999999999999999999:1",
        "refunded by hand",
    ];
    for key in strange {
        stack.gives_back(key).await;
    }
    stack.posts("paid by hand", &stack.terms).await;
    let mut all = strange.to_vec();
    all.extend(["given-back", "paid by hand"]);
    all.sort_unstable();

    for passes_seen in 1..=2 {
        let pass = stack.ended_behind_every_entry(&worker).await;
        assert_eq!(pass["result"], "MISMATCH");
        assert_eq!(count(&pass, "findings"), 8);
        assert_eq!(count(&pass, "entries_not_asked"), 0);
        let found = stack.open_entries().await;
        assert_eq!(keys(&found), all);
        for found in &found {
            let kind = if found.entry_key == "paid by hand" {
                "DEBIT_WITHOUT_A_PAYMENT"
            } else {
                WITHOUT
            };
            assert_eq!(found.kind, kind, "{found:?}");
            assert_eq!((found.payment_id, found.refund_id), (None, None));
            assert_eq!(found.passes_seen, passes_seen);
        }
    }
    let shown: String = sqlx::query_scalar(
        "SELECT payment_service || ledger FROM payment_ledger_finding WHERE entry_key = 'given-back'",
    )
    .fetch_one(stack.pool())
    .await
    .unwrap();
    assert!(shown.starts_with("no refund, "), "{shown}");
    assert!(shown.contains(&stack.terms.payer), "{shown}");

    stack.is_taken_out_of_the_journal("refunded by hand").await;
    let pass = stack.ended(&worker).await;
    assert_eq!(count(&pass, "findings"), 7);
    all.retain(|key| *key != "refunded by hand");
    assert_eq!(keys(&stack.open_entries().await), all);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_adjustment_that_gives_back_is_a_finding_only_while_its_command_does_not_name_it() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let Terms {
        payer, merchant, ..
    } = &stack.terms;
    stack.debited("PAID").await;
    let adjusted = stack
        .beside
        .asks(
            "/ledger/adjustment-requests",
            json!({
                "requestId": request_id(),
                "lines": [
                    {"accountType": "WALLET", "accountOwner": payer, "amount": -100},
                    {"accountType": "MERCHANT_PAYABLES", "accountOwner": merchant, "amount": 100},
                ],
                "incident": "INC-8", "reasonCode": "SYSTEM_FAULT",
                "reason": "The payer was charged twice", "reference": "ticket 8",
            }),
        )
        .await;
    let key = adjusted["entryKey"].as_str().unwrap().to_owned();
    let result_is = async |sql: &'static str| stack.in_the_ledger(sql, &key).await;
    result_is(
        "UPDATE ledger_command SET result = 'REFUSED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
    )
    .await;
    assert_eq!(
        stack.ended_behind_every_entry(&worker).await["result"],
        "MISMATCH"
    );
    let found = stack.open_entries().await;
    assert_eq!(keys(&found), [key.as_str()]);
    assert_eq!(found[0].kind, WITHOUT);

    result_is(
        "UPDATE ledger_command SET result = 'RECORDED' WHERE scope = 'ADJUSTMENT' AND business_id = $1",
    )
    .await;
    assert_eq!(stack.ended(&worker).await["result"], "PASS");
    assert_eq!(stack.open_entries().await, []);
    stack.becomes_another_ledger().await;
    stack.ended(&worker).await;
    assert_eq!(stack.open_entries().await, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_ledger_went_back_the_refunds_are_compared_from_the_first_one_too() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let lost = stack.refunded(payment, "SUCCEEDED").await;
    let kept = stack.refunded(payment, "SUCCEEDED").await;
    let agreed = stack.compared(&worker).await;
    assert_eq!(agreed["result"], "PASS");
    let key = stack.refund_key(lost).await;
    stack.the_ledger_loses(&key).await;
    let overlooked = stack.ended(&worker).await;
    assert_eq!(overlooked["result"], "PASS");
    assert_eq!(refund_counts(&overlooked), [0; 5]);

    stack.beside.faults.pages_follow(|query, page| {
        query.contains("after=").then(|| {
            *page = went_back();
            StatusCode::CONFLICT
        })
    });
    let back = stack.ended(&worker).await;
    assert_eq!(back["result"], "INCOMPLETE");
    assert_eq!(back["ledger_went_back"], true);
    assert_eq!(refund_range(&back), [0, kept, kept, kept]);
    assert_eq!(refund_counts(&back), [2, 1, 0, 1, 0]);
    let found = kinds(&[(lost, "REFUND_WITHOUT_AN_ENTRY")]);
    assert_eq!(stack.open_of_refunds().await, found);
    stack.beside.faults.pages_are_right();
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(refund_range(&next)[0], kept);
    assert_eq!(stack.open_of_refunds().await, found);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_walk_from_the_first_entry_compares_the_refunds_from_the_first_one() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "REFUSED").await;
    stack.beside.faults.pages_follow(|_, page| {
        *page = went_back();
        Some(StatusCode::CONFLICT)
    });
    let refused = stack.compared(&worker).await;
    assert_eq!(refused["walked"], false);
    assert_eq!(refund_counts(&refused), [1, 1, 0, 0, 0]);
    stack.refund_is_recorded(refund).await;
    stack.every_entry_is_behind_the_bound().await;
    stack.beside.faults.pages_are_right();

    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    assert_eq!(pass.phase, Phase::LookingAtEntries);
    assert_eq!(stack.refunded_late().await, Vec::<i64>::new());
    let ended = stack.finished(&worker, pass).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(refund_range(&ended)[0], 0);
    assert_eq!(refund_counts(&ended), [1, 0, 0, 1, 0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_does_not_tell_the_entries_of_refunds_leaves_the_walk_unfinished() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let before = stack.compared(&worker).await;
    assert_eq!(before["result"], "PASS");
    let (refund, _) = stack.recorded_without_a_row(payment).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    let spoils: [(SpoilThePage, &str); 4] = [
        (
            |page| {
                let page = page.as_object_mut().unwrap();
                page.remove("refundEntries");
                page.remove("countedOfRefunds");
            },
            "refundEntries",
        ),
        (
            |page| _ = page.as_object_mut().unwrap().remove("countedOfRefunds"),
            "countedOfRefunds",
        ),
        (|page| page["refundEntries"] = json!([]), "wrongly"),
        (|page| page["countedOfRefunds"] = json!(0), "wrongly"),
    ];
    for (spoil, says) in spoils {
        faults.pages_follow(move |_, page| {
            spoil(page);
            None
        });
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "INCOMPLETE");
        assert_eq!(pass["walked"], false);
        assert_eq!(pass["ledger_went_back"], false);
        assert_eq!(pass["walk_from"], before["walk_until"]);
        assert_eq!(count(&pass, "refund_entries"), 0);
        let why = pass["walk_stopped_by"].as_str().unwrap();
        assert!(why.contains(says), "{why}");
        assert_eq!(stack.open_entries().await, []);
        assert_eq!(stack.refunded_late().await, Vec::<i64>::new());
    }

    faults.pages_are_right();
    let right = stack.ended(&worker).await;
    assert_eq!(right["result"], "MISMATCH");
    assert_eq!(right["walk_from"], before["walk_until"]);
    assert_eq!(count(&right, "refund_entries"), 1);
    assert_eq!(stack.open_entries().await[0].refund_id, Some(refund));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_whose_lease_was_taken_notes_no_entry_of_a_refund() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    let payment = stack.debited("PAID").await;
    let refused = stack.refund(payment, "REFUSED").await;
    stack.compared(&first).await;
    stack.refund_is_recorded(refused).await;
    stack.gives_back("given by hand").await;
    let (lost, _) = stack.recorded_without_a_row(payment).await;
    stack.every_entry_is_behind_the_bound().await;
    let lose = async |by: &Worker, to: &Worker, held: Pass, of_refunds: bool| -> Pass {
        let faults = &stack.beside.faults;
        let answered = if of_refunds {
            &faults.refunds.answered
        } else {
            &faults.page_answered
        };
        answered.hold_the_next();
        let stepping = tokio::spawn({
            let by = by.clone();
            async move { by.step(&held).await }
        });
        timeout(ENDS_WITHIN, answered.reached())
            .await
            .expect("the step did not ask the ledger");
        stack.lease_runs_out().await;
        let taken = to.leased().await.unwrap().unwrap();
        let before = stack.everything_kept().await;
        answered.let_through();
        assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
        assert_eq!(stack.everything_kept().await, before);
        taken
    };

    let pass = stack.leased(&first).await;
    let pass = lose(&first, &second, pass, false).await;
    let mut pass = moved(second.step(&pass).await.unwrap());
    assert_eq!(stack.refunded_late().await, [refused, lost]);
    while pass.phase != Phase::LookingBackAtRefunds {
        pass = moved(second.step(&pass).await.unwrap());
    }
    let pass = lose(&second, &first, pass, true).await;
    assert_eq!(stack.refunded_late().await, [refused, lost]);
    let ended = stack.finished(&first, pass).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(count(&ended, "findings"), 3);
    assert_eq!(refund_counts(&ended), [2, 0, 0, 2, 0]);
    assert_eq!(stack.refunded_late().await, Vec::<i64>::new());
}

#[derive(Default)]
struct Asked {
    reads: AtomicU64,
    written: AtomicU64,
    questions: AtomicU64,
    moves: AtomicU64,
    spans: AtomicU64,
}

#[derive(Default)]
struct StatementOf(String);

impl Visit for StatementOf {
    fn record_str(&mut self, field: &Field, value: &str) {
        if ["summary", "db.statement"].contains(&field.name()) {
            self.0.push_str(value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.record_str(field, &format!("{value:?}"));
    }
}

#[derive(Clone, Default)]
struct Counting(Arc<Asked>);

impl Subscriber for Counting {
    fn enabled(&self, of: &Metadata<'_>) -> bool {
        of.target() == "sqlx::query" || of.name() == "http client"
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        self.0.questions.fetch_add(1, Ordering::SeqCst);
        span::Id::from_u64(1 + self.0.spans.fetch_add(1, Ordering::SeqCst))
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut statement = StatementOf::default();
        event.record(&mut statement);
        let statement = statement.0;
        if ["BEGIN", "COMMIT", "ROLLBACK"]
            .iter()
            .any(|ends| statement.starts_with(ends))
        {
            return;
        }
        if statement.contains("steps = steps + 1") {
            self.0.moves.fetch_add(1, Ordering::SeqCst);
        }
        let counted = if self.0.moves.load(Ordering::SeqCst) == 0 {
            &self.0.reads
        } else {
            &self.0.written
        };
        counted.fetch_add(1, Ordering::SeqCst);
    }

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
}

struct Longest {
    counting: Counting,
    into: Dispatch,
    _second_so_that_no_thread_without_one_decides_what_is_enabled: Dispatch,
    took: Vec<(Phase, [u64; 3])>,
    written: u64,
    taken: Vec<StepTaken>,
}

impl Longest {
    fn new() -> Self {
        let counting = Counting::default();
        Self {
            into: Dispatch::new(counting.clone()),
            _second_so_that_no_thread_without_one_decides_what_is_enabled: Dispatch::new(
                Counting::default(),
            ),
            counting,
            took: Vec::new(),
            written: 1,
            taken: Vec::new(),
        }
    }

    async fn turn(&mut self, stack: &Stack, worker: &Worker) -> Option<Value> {
        let mut pass = stack.leased(worker).await;
        self.written = 1;
        loop {
            self.counting.0.moves.store(0, Ordering::SeqCst);
            let stepped = worker
                .step(&pass)
                .with_subscriber(self.into.clone())
                .await
                .unwrap();
            let [reads, questions, written] = [
                &self.counting.0.reads,
                &self.counting.0.questions,
                &self.counting.0.written,
            ]
            .map(|counted| counted.swap(0, Ordering::SeqCst));
            self.taken.push(StepTaken {
                written_by_the_step_before: self.written,
                reads,
                questions,
            });
            self.took.push((pass.phase, [reads, questions, written]));
            self.written = written;
            match stepped {
                Stepped::Moved(next) => pass = *next,
                Stepped::Ended(_) => return Some(stack.pass().await),
                Stepped::Waits(_) => {
                    worker.release(&pass).await.unwrap();
                    return None;
                }
                Stepped::Lost => panic!("the lease was lost"),
            }
        }
    }

    fn of(&self, phase: Phase) -> [u64; 3] {
        let of = |at: usize| {
            self.took
                .iter()
                .filter(|(of, _)| *of == phase)
                .map(|(_, took)| took[at])
                .max()
                .unwrap()
        };
        [of(0), of(1), of(2)]
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_step_reads_asks_or_writes_more_than_the_lease_of_a_pass_counts() {
    let mut steps = Longest::new();
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let sent_back = stack.settled_by_the_new_sender().await;
    let payment = stack.debited("PAID").await;
    let failed = stack.one("FAILED").await;
    let refused = stack.refund(payment, "REFUSED").await;
    stack.compared(&worker).await;
    stack.the_ledger_booked_the_return(sent_back, 0).await;
    stack.beside.is_debited_as(failed, &stack.terms).await;
    stack.refund_is_recorded(refused).await;
    stack.gives_back("given by hand").await;
    stack.posts("paid by hand", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;

    assert_eq!(
        steps.turn(&stack, &worker).await.unwrap()["result"],
        "MISMATCH"
    );
    assert_eq!(steps.of(Phase::Walking), [2, 1, 5]);
    assert_eq!(steps.of(Phase::LookingBack), [4, 1, 4]);
    assert_eq!(steps.of(Phase::LookingBackAtRefunds), [3, 1, 4]);
    let faults = &stack.beside.faults;
    faults.fail_for([debit_request_id(failed)]);
    faults.refunds.fail_for([refused.to_string()]);
    steps.turn(&stack, &worker).await.unwrap();
    faults.fail_for([]);
    faults.refunds.fail_for([]);
    faults.pages_follow(|_, _| Some(StatusCode::SERVICE_UNAVAILABLE));
    steps.turn(&stack, &worker).await.unwrap();
    faults.pages_are_right();
    let pass = stack.leased(&worker).await;
    let pass = moved(worker.step(&pass).await.unwrap());
    worker.release(&pass).await.unwrap();
    faults.pages_follow(|_, _| Some(StatusCode::SERVICE_UNAVAILABLE));
    steps.turn(&stack, &worker).await.unwrap();
    faults.pages_are_right();
    let failing = Some(StatusCode::SERVICE_UNAVAILABLE);
    faults.refunds.fail_with(failing);
    assert!(steps.turn(&stack, &worker).await.is_none());
    stack.the_last_pass_was(1_801).await;
    steps.turn(&stack, &worker).await.unwrap();

    for taken in &steps.taken {
        assert!(
            LONGEST_STEPS.iter().any(|longest| {
                taken.written_by_the_step_before <= longest.written_by_the_step_before
                    && taken.reads <= longest.reads
                    && taken.questions <= longest.questions
            }),
            "the lease does not count {taken:?}"
        );
    }
    for StepTaken {
        reads, questions, ..
    } in LONGEST_STEPS
    {
        assert!(
            steps
                .took
                .iter()
                .any(|(_, took)| took[..2] == [reads, questions]),
            "no step read {reads} times and asked {questions} times"
        );
    }
}

#[tokio::test]
async fn a_pass_that_did_not_look_at_the_entries_of_refunds_is_not_said_to_be_whole() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_TABLES_OF_BEFORE_THE_ENTRIES_OF_REFUNDS, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at, \
             phase, ended_at, findings, result, walked, walk_until, walk_bound_since, ledger_incarnation) VALUES \
             (0, 5, 5, 5, now(), 'ENDED', now(), 0, 'PASS', true, '9', now(), 'one'), \
             (5, 7, 7, 7, now(), 'ENDED', now(), 1, 'MISMATCH', true, '12', now(), 'one'); \
         INSERT INTO payment_ledger_pass (compare_from, compared_to, compare_until, ceiling_id, ceiling_read_at, \
             phase, walked, walk_from, walk_until, walk_bound_since, ledger_incarnation, steps) \
             VALUES (7, 8, 9, 9, now(), 'COMPARING', true, '12', '15', now(), 'one', 3); \
         INSERT INTO payment_ledger_finding (payment_id, refund_id, entry_key, posting_xid, kind, first_pass_id, \
             last_pass_id, payment_service, ledger) VALUES \
             (7, 3, NULL, NULL, 'REFUND_ENTRY_WITHOUT_A_REFUND', 2, 2, 'no refund', 'l'), \
             (7, 4, NULL, NULL, 'REFUND_DIFFERS', 2, 2, 'p', 'l'), \
             (NULL, NULL, 'a', '8', 'DEBIT_WITHOUT_A_PAYMENT', 2, 2, 'p', 'l')",
    )
    .execute(&mut connection)
    .await
    .unwrap();

    postgres.migrations().run(&mut connection).await.unwrap();

    let passes: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(jsonb_build_array(result, walked, walk_from, walk_until, walk_stopped_by IS NOT NULL, \
             phase, steps, compared_to, refund_entries) ORDER BY pass_id) FROM payment_ledger_pass",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(
        passes,
        json!([
            ["INCOMPLETE", false, null, "9", true, "ENDED", 0, 5, 0],
            ["INCOMPLETE", false, null, "12", true, "ENDED", 0, 7, 0],
            [null, false, null, null, true, "COMPARING", 4, 8, 0],
        ])
    );
    let found: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(jsonb_build_array(payment_id, refund_id, entry_key, posting_xid) ORDER BY finding_id) \
         FROM payment_ledger_finding",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(
        found,
        json!([
            [7, 3, "refund:7:3", null],
            [7, 4, null, null],
            [null, null, "a", "8"],
        ])
    );
}

async fn the_migration_takes_the_place(stack: &Stack) {
    let migration = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/migrations/0054_payment_ledger_refund_entries.sql"
    ))
    .unwrap();
    let taking_the_place = migration
        .split(";\n")
        .find(|sql| sql.contains("steps = steps + 1"))
        .unwrap()
        .to_owned();
    sqlx::raw_sql(sqlx::AssertSqlSafe(taking_the_place))
        .execute(stack.pool())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_whose_place_the_migration_took_ends_incomplete_and_the_next_one_reads_everything() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let failed = stack.one("FAILED").await;
    let refund = stack.refund(payment, "REFUSED").await;
    stack.compared(&worker).await;
    let held = stack.begun(&worker, Phase::Comparing).await;
    stack.refund_is_recorded(refund).await;
    the_migration_takes_the_place(&stack).await;

    assert_eq!(worker.step(&held).await.unwrap(), Stepped::Lost);
    stack.lease_runs_out().await;
    let ended = stack.ended_behind_every_entry(&worker).await;
    assert_eq!(ended["result"], "INCOMPLETE");
    assert!(ended["walk_stopped_by"].is_string());
    let next = stack.ended(&worker).await;
    assert_eq!(next["result"], "MISMATCH");
    assert_eq!(next["walk_from"], Value::Null);
    assert_eq!([range(&next)[0], refund_range(&next)[0]], [0, 0]);
    assert_eq!(counts(&next), [2, 2, 0, 0, 0]);
    assert_eq!(
        stack.open_payments().await,
        named(&[(payment, "ENTRY_OF_A_REFUND_NOT_MADE")])
    );
    assert!(payment < failed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_that_was_walking_when_the_migration_took_its_place_walks_from_the_start_and_ends() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let payment = stack.debited("PAID").await;
    let refund = stack.refund(payment, "REFUSED").await;
    stack.compared(&worker).await;
    let held = stack.begun(&worker, Phase::Walking).await;
    stack.refund_is_recorded(refund).await;

    the_migration_takes_the_place(&stack).await;

    assert_eq!(worker.step(&held).await.unwrap(), Stepped::Lost);
    stack.lease_runs_out().await;
    let ended = stack.ended(&worker).await;
    assert_eq!(ended["result"], "MISMATCH");
    assert_eq!(
        [&ended["walk_from"], &ended["walk_stopped_by"]],
        [&Value::Null, &Value::Null]
    );
    assert_eq!([range(&ended)[0], refund_range(&ended)[0]], [0, 0]);
    assert_eq!(
        stack.open_payments().await,
        named(&[(payment, "ENTRY_OF_A_REFUND_NOT_MADE")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tables_refuse_an_entry_of_a_refund_under_the_key_of_another() {
    let stack = Stack::start().await;
    stack.ended(&stack.worker("a")).await;
    let done = async |payment: &str, refund: &str, key: &str, xid: &str, kind: &str| {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "INSERT INTO payment_ledger_finding (payment_service, ledger, first_pass_id, last_pass_id, payment_id, \
                 refund_id, entry_key, posting_xid, kind) \
             SELECT '', '', max(pass_id), max(pass_id), {payment}, {refund}, {key}, {xid}, '{kind}' \
             FROM payment_ledger_pass"
        )))
        .execute(stack.pool())
        .await
    };
    done("7", "3", "'refund:7:3'", "NULL", WITHOUT)
        .await
        .unwrap();
    done("NULL", "NULL", "'by hand'", "'9'", WITHOUT)
        .await
        .unwrap();
    for (payment, refund, key, xid, kind) in [
        ("7", "4", "NULL", "NULL", WITHOUT),
        ("7", "4", "'refund:7:3'", "NULL", WITHOUT),
        ("7", "4", "'refund:7:4'", "'9'", WITHOUT),
        ("7", "NULL", "'refund:7:4'", "NULL", WITHOUT),
        ("NULL", "4", "'refund:7:4'", "'9'", WITHOUT),
        ("NULL", "NULL", "'refund:7:3'", "'9'", WITHOUT),
        ("NULL", "NULL", "'other'", "NULL", WITHOUT),
        ("7", "4", "'refund:7:4'", "NULL", "REFUND_DIFFERS"),
        (
            "7",
            "NULL",
            "'refund:7:4'",
            "NULL",
            "DEBIT_WITHOUT_A_PAYMENT",
        ),
    ] {
        let refused = done(payment, refund, key, xid, kind).await;
        let error = refused.expect_err(key).to_string();
        assert!(error.contains("payment_ledger_finding"), "{key}: {error}");
    }
}
