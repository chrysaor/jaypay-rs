mod support;

use money_service::domain::Entry;
use payment_service::adapter::ledger_pass::Stepped;
use serde_json::{Value, json};
use support::{
    beside::{FEE, PRICE, Terms},
    passes::{ENDS_WITHIN, Stack, Worker, count, counts, named},
};
use tokio::time::timeout;

const NO_PAYMENT_HAS_IT: i64 = 987_654;
const NONE: [i64; 0] = [];
const PAID_OUT: i64 = PRICE - FEE;

async fn a_settled_payment(stack: &Stack) -> i64 {
    let id = stack.beside.paid_to(&stack.beside.a_merchant().await).await;
    stack.beside.service.settle().await;
    assert_eq!(stack.beside.service.status_of(id).await, "SETTLED");
    id
}

async fn merchant_of(stack: &Stack, id: i64) -> String {
    sqlx::query_scalar::<_, i64>("SELECT franchise_id FROM payment WHERE payment_id = $1")
        .bind(id)
        .fetch_one(stack.pool())
        .await
        .unwrap()
        .to_string()
}

async fn agreed_to_its_end(stack: &Stack, worker: &Worker) {
    stack.compared(worker).await;
    let quiet = stack.ended(worker).await;
    assert_eq!(stack.findings().await, [], "{quiet}");
    assert_eq!(stack.entries_found().await, []);
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
    assert_eq!(count(&quiet, "payments_read"), 0, "{quiet}");
    assert_eq!(quiet["result"], "PASS", "{quiet}");
}

async fn payout_finding(stack: &Stack, id: i64) -> (String, String, i64) {
    sqlx::query_as(
        "SELECT payment_service, ledger, passes_seen FROM payment_ledger_finding \
         WHERE payment_id = $1 AND kind = 'ENTRY_OF_A_PAYOUT_NOT_MADE' AND cleared_at IS NULL",
    )
    .bind(id)
    .fetch_one(stack.pool())
    .await
    .unwrap()
}

async fn returns_to_the_bank(stack: &Stack, id: i64) -> String {
    let returned = format!("returned:payout:{id}");
    let mut together = stack.beside.money.pool().begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(&returned)
        .execute(&mut *together)
        .await
        .unwrap();
    let copied = sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         SELECT $1, account_type, account_owner, -amount FROM ledger_line WHERE entry_key = $2 \
         ORDER BY line_id",
    )
    .bind(&returned)
    .bind(format!("confirmed:payout:{id}"))
    .execute(&mut *together)
    .await
    .unwrap();
    assert_eq!(copied.rows_affected(), 2);
    together.commit().await.unwrap();
    returned
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_of_a_payout_whose_payment_does_not_exist_is_a_finding_of_that_payment_until_the_ledger_has_none()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let payout = Entry::payout(
        &NO_PAYMENT_HAS_IT.to_string(),
        &stack.terms.merchant,
        PAID_OUT,
        0,
    );
    stack.journals(&payout).await;
    stack.every_entry_is_behind_the_bound().await;

    for passes_seen in 1..=2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(
            stack.open().await,
            named(&[(NO_PAYMENT_HAS_IT, "ENTRY_OF_A_PAYOUT_NOT_MADE")]),
            "{pass}"
        );
        assert_eq!(pass["result"], "MISMATCH", "{pass}");
        assert_eq!(counts(&pass), [1, 0, 0, 1, 0], "{pass}");
        let (payment_service, ledger, seen) = payout_finding(&stack, NO_PAYMENT_HAS_IT).await;
        assert_eq!(payment_service, "no payment");
        assert_eq!(
            ledger,
            format!(
                "KEPT, merchant {}, owed {PAID_OUT}, offset 0, sent {PAID_OUT}, not confirmed, \
                 not returned",
                stack.terms.merchant
            )
        );
        assert_eq!(seen, passes_seen);
        assert_eq!(stack.waiting_for_their_payout().await, [NO_PAYMENT_HAS_IT]);
    }

    stack.is_taken_out_of_the_journal(payout.key()).await;
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open().await, [], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
    let quiet = stack.ended(&worker).await;
    assert_eq!(count(&quiet, "payments_read"), 0, "{quiet}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_of_a_payout_for_a_payment_that_started_none_is_found_by_the_pass_that_walks_it() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let paid = stack.beside.paid().await;
    let id = paid.payment_id;
    agreed_to_its_end(&stack, &worker).await;

    let terms = Terms {
        merchant: paid.merchant.clone(),
        ..stack.terms.clone()
    };
    stack.is_paid_out(id, &terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let pass = stack.ended(&worker).await;

    assert_eq!(
        stack.open().await,
        named(&[(id, "ENTRY_OF_A_PAYOUT_NOT_MADE")]),
        "{pass}"
    );
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    assert_eq!(counts(&pass), [1, 0, 0, 1, 0], "{pass}");
    let (payment_service, ledger, _) = payout_finding(&stack, id).await;
    assert_eq!(payment_service, "no payout");
    assert!(ledger.ends_with(", confirmed, not returned"), "{ledger}");
    assert_eq!(stack.waiting_for_their_payout().await, [id]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_transfer_booked_after_the_payout_agreed_is_read_again_and_is_no_finding() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = a_settled_payment(&stack).await;
    agreed_to_its_end(&stack, &worker).await;

    let claimed = stack
        .beside
        .asks(
            "/ledger/bank-claims/paid-twice",
            json!({
                "requestId": "second-transfer", "paymentId": id.to_string(),
                "merchantId": merchant_of(&stack, id).await, "amount": PAID_OUT,
            }),
        )
        .await;
    assert_eq!(claimed["status"], "RECOVERABLE", "{claimed}");
    stack.every_entry_is_behind_the_bound().await;
    let pass = stack.ended(&worker).await;

    assert_eq!(stack.open().await, [], "{pass}");
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(stack.waiting_for_their_payout().await, NONE);

    let recovered = stack
        .beside
        .asks(
            "/ledger/bank-claims/recover",
            json!({
                "requestId": "second-transfer", "staff": "operator-kim",
                "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                "reason": "The merchant sent the second payout back",
                "reference": "BANK-STATEMENT-1209",
            }),
        )
        .await;
    assert_eq!(recovered["status"], "RECOVERED", "{recovered}");
    stack.every_entry_is_behind_the_bound().await;
    let pass = stack.ended(&worker).await;

    assert_eq!(stack.open().await, [], "{pass}");
    assert_eq!(counts(&pass), [1, 1, 0, 0, 0], "{pass}");
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_return_booked_after_the_payout_of_the_old_sender_agreed_is_found_until_the_ledger_has_it_no_longer()
 {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let id = stack.settled_by_the_old_sender().await;
    agreed_to_its_end(&stack, &worker).await;

    let returned = returns_to_the_bank(&stack, id).await;
    stack.every_entry_is_behind_the_bound().await;
    let pass = stack.ended(&worker).await;

    assert_eq!(
        stack.open().await,
        named(&[(id, "ENTRY_OF_A_PAYOUT_NOT_MADE")]),
        "{pass}"
    );
    assert_eq!(pass["result"], "MISMATCH", "{pass}");
    let (_, ledger, _) = payout_finding(&stack, id).await;
    assert!(ledger.ends_with(", confirmed, returned"), "{ledger}");
    assert_eq!(stack.waiting_for_their_payout().await, [id]);

    stack.is_taken_out_of_the_journal(&returned).await;
    let pass = stack.ended(&worker).await;
    assert_eq!(stack.open().await, [], "{pass}");
    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payouts_that_go_their_way_stay_without_a_finding_while_their_entries_are_walked() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let first = a_settled_payment(&stack).await;
    for when in ["the payout is walked", "it was read again", "nothing moved"] {
        let pass = stack.ended(&worker).await;
        assert_eq!(stack.findings().await, [], "{when}: {pass}");
        assert_eq!(stack.entries_found().await, [], "{when}");
    }
    assert_eq!(stack.waiting_for_their_payout().await, NONE);

    let second = a_settled_payment(&stack).await;
    assert_eq!(stack.waiting_for_their_payout().await, [second]);
    for when in ["the second payout is walked", "it was read again"] {
        let pass = stack.ended(&worker).await;
        assert_eq!(stack.findings().await, [], "{when}: {pass}");
        assert_eq!(pass["result"], "PASS", "{when}: {pass}");
    }
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
    assert_eq!(stack.beside.service.status_of(first).await, "SETTLED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ledger_that_tells_no_entries_of_payouts_is_walked_and_hands_none_over() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let faults = &stack.beside.faults;
    faults.pages_follow(|_, page| {
        page.as_object_mut()
            .unwrap()
            .remove("payoutEntries")
            .expect("the ledger told no entries of payouts");
        None
    });
    let payout = Entry::payout(
        &NO_PAYMENT_HAS_IT.to_string(),
        &stack.terms.merchant,
        PAID_OUT,
        0,
    );
    stack.journals(&payout).await;
    stack.every_entry_is_behind_the_bound().await;

    let pass = stack.ended(&worker).await;

    assert_eq!(pass["result"], "PASS", "{pass}");
    assert_eq!(pass["walked"], true, "{pass}");
    assert_eq!(count(&pass, "entries_read"), 1, "{pass}");
    assert_eq!(stack.open().await, []);
    assert_eq!(stack.waiting_for_their_payout().await, NONE);

    faults.pages_are_right();
    let pass = stack.ended(&worker).await;
    assert_eq!(
        pass["result"], "PASS",
        "the walk went past the entry: {pass}"
    );
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entries_of_payouts_in_a_form_that_is_not_read_stop_the_walk_where_it_was() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    let before = stack.compared(&worker).await;
    let payout = Entry::payout(
        &NO_PAYMENT_HAS_IT.to_string(),
        &stack.terms.merchant,
        PAID_OUT,
        0,
    );
    stack.journals(&payout).await;
    stack.every_entry_is_behind_the_bound().await;
    let faults = &stack.beside.faults;
    let spoils: [fn(&mut Value); 5] = [
        |page| page["payoutEntries"] = Value::Null,
        |page| page["payoutEntries"] = json!("none"),
        |page| {
            page["payoutEntries"][0]
                .as_object_mut()
                .unwrap()
                .remove("paymentId")
                .unwrap();
        },
        |page| page["payoutEntries"][0]["postingXid"] = json!("1"),
        |page| {
            let again = page["payoutEntries"][0].clone();
            page["payoutEntries"].as_array_mut().unwrap().push(again);
        },
    ];

    for spoil in spoils {
        faults.pages_follow(move |_, page| {
            spoil(page);
            None
        });
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
        assert_eq!(pass["walked"], false, "{pass}");
        assert_eq!(pass["walk_from"], before["walk_until"], "{pass}");
        assert!(pass["walk_stopped_by"].is_string(), "{pass}");
        assert_eq!(count(&pass, "entries_read"), 0, "{pass}");
        assert_eq!(stack.waiting_for_their_payout().await, NONE);
    }

    faults.pages_are_right();
    let pass = stack.ended(&worker).await;
    assert_eq!(pass["walk_from"], before["walk_until"], "{pass}");
    assert_eq!(
        stack.open().await,
        named(&[(NO_PAYMENT_HAS_IT, "ENTRY_OF_A_PAYOUT_NOT_MADE")]),
        "{pass}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_of_a_payout_that_names_no_payment_is_a_finding_of_the_entry_until_it_is_gone() {
    let stack = Stack::start().await;
    let worker = stack.worker("a");
    stack.compared(&worker).await;
    let unread = [
        "confirmed:payout:1:again:",
        "payout:-5",
        "payout:0",
        "payout:007",
        "payout:seven",
    ];
    for key in unread {
        let lines = Entry::payout("1", &stack.terms.merchant, PAID_OUT, 0);
        stack
            .journals(&Entry::found(key, lines.lines().to_vec()).unwrap())
            .await;
    }
    stack.posts("returned:payout:x", &stack.terms).await;
    stack.every_entry_is_behind_the_bound().await;
    let mut all: Vec<String> = unread.map(str::to_owned).to_vec();
    all.push("returned:payout:x".to_owned());

    for passes_seen in 1..=2 {
        let pass = stack.ended(&worker).await;
        assert_eq!(pass["result"], "MISMATCH", "{pass}");
        assert_eq!(count(&pass, "findings"), 6, "{pass}");
        let found = stack.entries_found().await;
        let open: Vec<String> = found.iter().map(|(key, ..)| key.clone()).collect();
        assert_eq!(open, all);
        assert!(found.iter().all(|(_, seen, _)| *seen == passes_seen));
        assert_eq!(stack.open_payments().await, []);
        assert_eq!(stack.waiting_for_their_payout().await, NONE);
    }
    let said: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, payment_service FROM payment_ledger_finding \
         WHERE entry_key = ANY($1) ORDER BY entry_key COLLATE \"C\"",
    )
    .bind(&all)
    .fetch_all(stack.pool())
    .await
    .unwrap();
    let of_a_payout = (
        "DEBIT_WITHOUT_A_PAYMENT".to_owned(),
        "no payment, because the ledger gives no payout this key, so the entry names none"
            .to_owned(),
    );
    assert_eq!(said[..5], [(); 5].map(|()| of_a_payout.clone()));
    assert!(
        said[5]
            .1
            .contains("payment-service gives no debit this key")
    );

    stack.is_taken_out_of_the_journal("payout:seven").await;
    let pass = stack.ended(&worker).await;
    assert_eq!(count(&pass, "findings"), 5, "{pass}");
    all.retain(|key| key != "payout:seven");
    let found = stack.entries_found().await;
    let open: Vec<String> = found.into_iter().map(|(key, ..)| key).collect();
    assert_eq!(open, all);

    let faults = &stack.beside.faults;
    faults.pages_follow(|_, page| {
        page.as_object_mut().unwrap().remove("payoutEntries");
        None
    });
    let pass = stack.ended(&worker).await;
    assert_eq!(count(&pass, "entries_not_asked"), 4, "{pass}");
    assert_eq!(pass["result"], "INCOMPLETE", "{pass}");
    let found = stack.entries_found().await;
    let open: Vec<String> = found.into_iter().map(|(key, ..)| key).collect();
    assert_eq!(
        open, all,
        "a ledger that tells no payouts took the findings away"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_payment_of_an_entry_waits_for_its_payout_only_when_the_walk_moved_past_the_entry() {
    let stack = Stack::start().await;
    let (first, second) = (stack.worker("a"), stack.worker("b"));
    stack.compared(&first).await;
    let payout = Entry::payout(
        &NO_PAYMENT_HAS_IT.to_string(),
        &stack.terms.merchant,
        PAID_OUT,
        0,
    );
    stack.journals(&payout).await;
    stack.every_entry_is_behind_the_bound().await;

    let held = stack.leased(&first).await;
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
    answered.let_through();
    assert_eq!(stepping.await.unwrap().unwrap(), Stepped::Lost);
    assert_eq!(stack.waiting_for_their_payout().await, NONE);
    assert_eq!(stack.pass().await["walk_until"], Value::Null);

    let walked = match second.step(&taken).await.unwrap() {
        Stepped::Moved(pass) => *pass,
        other => panic!("{other:?}"),
    };
    assert_eq!(stack.waiting_for_their_payout().await, [NO_PAYMENT_HAS_IT]);
    assert!(stack.pass().await["walk_until"].is_string());
    let ended = stack.finished(&second, walked).await;
    assert_eq!(ended["result"], "MISMATCH", "{ended}");
}
