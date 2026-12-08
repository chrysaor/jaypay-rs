mod support;

use remittance_service::failpoints::{
    CLAIM_BEFORE_COMMIT, CLOSE_BY_HAND_AFTER_CALL, CONFIRMATION_AFTER_CALL,
    CONFIRMATION_BEFORE_CALL, CREDIT_BEFORE_CALL, OF_A_CLOSING_BY_HAND, OF_A_REVIEW, OF_A_VOID,
    OF_AN_APPROVAL, OF_AN_INQUIRY, OF_THE_ACCOUNT_CHECK, OF_THE_CLAIM, OF_THE_CREDIT, OF_THE_DEBIT,
    OF_THE_RECEIVER_CHECK, OF_THE_REFUND, OF_THE_SENDER_CHECK, OF_THE_SWEEP, OF_THE_TRANSFER,
    REVIEW_AFTER_COMMIT, REVIEW_BEFORE_COMMIT, SWEEP_AFTER_COMMIT, SWEEP_BEFORE_COMMIT,
    TRANSFER_AFTER_COMMIT, TRANSFER_BEFORE_COMMIT, VOID_AFTER_CALL, all,
};
use reqwest::StatusCode;
use serde_json::json;
use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

use jaypay_common::metrics::Metrics;
use remittance_service::run_in_background;
use support::{Remittance, request_id, status, to_bank, to_member};

const OPENING: i64 = 10_000;
const AMOUNT: i64 = 2_500;
const BANK: &str = "jay-bank";
const STAFF: &str = "operator-kim";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    MemberTakesIt,
    BankTakesIt,
    MemberRefusesTheCredit,
    BankRefusesTheTransfer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CarriedOnBy {
    ARepeat,
    TheSweep,
}

struct Asked {
    request_id: String,
    sender: String,
    receiver: String,
    account: String,
    body: String,
}

impl Flow {
    fn points(self) -> Vec<&'static str> {
        let to_a_member = [
            OF_THE_SENDER_CHECK,
            OF_THE_RECEIVER_CHECK,
            OF_THE_CLAIM,
            OF_THE_DEBIT,
            OF_THE_CREDIT,
        ];
        let to_an_account = [
            OF_THE_SENDER_CHECK,
            OF_THE_ACCOUNT_CHECK,
            OF_THE_CLAIM,
            OF_THE_DEBIT,
            OF_THE_TRANSFER,
        ];
        match self {
            Flow::MemberTakesIt => to_a_member.concat(),
            Flow::BankTakesIt => to_an_account.concat(),
            Flow::MemberRefusesTheCredit => [to_a_member.concat(), OF_THE_REFUND.to_vec()].concat(),
            Flow::BankRefusesTheTransfer => [to_an_account.concat(), OF_THE_REFUND.to_vec()]
                .concat()
                .into_iter()
                .filter(|point| {
                    ![CONFIRMATION_BEFORE_CALL, CONFIRMATION_AFTER_CALL].contains(point)
                })
                .collect(),
        }
    }

    fn to_a_member(self) -> bool {
        matches!(self, Flow::MemberTakesIt | Flow::MemberRefusesTheCredit)
    }

    fn ends(self) -> &'static str {
        match self {
            Flow::MemberTakesIt | Flow::BankTakesIt => "COMPLETED",
            Flow::MemberRefusesTheCredit | Flow::BankRefusesTheTransfer => "REFUNDED",
        }
    }

    fn ask(self, remittance: &Remittance, turn: usize) -> Asked {
        let request_id = request_id();
        let sender = remittance.jaypay.member_with_balance(OPENING);
        let receiver = remittance.jaypay.member_with_balance(0);
        let account = format!("1002-{self:?}-{turn}");
        remittance.jaypay.with(|ledger| match self {
            Flow::MemberRefusesTheCredit => {
                ledger.credit_refused.insert(receiver.clone());
            }
            Flow::BankRefusesTheTransfer => {
                ledger.refused_accounts.insert(account.clone());
            }
            Flow::MemberTakesIt | Flow::BankTakesIt => {}
        });
        let amount = AMOUNT.to_string();
        let body = if self.to_a_member() {
            to_member(&request_id, &sender, &receiver, &amount)
        } else {
            to_bank(&request_id, &sender, BANK, &account, &amount)
        };
        Asked {
            request_id,
            sender,
            receiver,
            account,
            body,
        }
    }
}

async fn the_process_dies_answering(remittance: &Remittance, body: &str, point: &str) {
    fail_parallel::cfg(remittance.failpoints.clone(), point, "panic").unwrap();
    let answer = remittance
        .client()
        .post(format!("{}/remittance/request", remittance.service))
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await;
    fail_parallel::remove(remittance.failpoints.clone(), point);
    assert!(answer.is_err(), "the process did not die at {point}");
}

async fn stored(remittance: &Remittance, request_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT remittance_status FROM remittance WHERE request_id = $1")
        .bind(request_id)
        .fetch_optional(remittance.database.pool())
        .await
        .unwrap()
}

fn moves_of(remittance: &Remittance, id: &str) -> Vec<String> {
    let prefix = format!("remittance-{id}-");
    let mut moves: Vec<String> = remittance
        .jaypay
        .money_calls()
        .iter()
        .filter_map(|call| call.strip_prefix(&prefix).map(str::to_owned))
        .collect();
    moves.sort();
    moves.dedup();
    moves
}

fn points_before_the_remittance_is_stored() -> Vec<&'static str> {
    [
        OF_THE_SENDER_CHECK,
        OF_THE_RECEIVER_CHECK,
        OF_THE_ACCOUNT_CHECK,
        &[CLAIM_BEFORE_COMMIT],
    ]
    .concat()
}

async fn dies_at_every_point_and_is_carried_on(flow: Flow) {
    let remittance = Remittance::start().await;
    let not_stored = points_before_the_remittance_is_stored();
    let mut turn = 0;
    for point in flow.points() {
        for carried_on_by in [CarriedOnBy::ARepeat, CarriedOnBy::TheSweep] {
            turn += 1;
            let said = format!("{flow:?} dies at {point} and is carried on by {carried_on_by:?}");
            let asked = flow.ask(&remittance, turn);

            the_process_dies_answering(&remittance, &asked.body, point).await;
            let left_by_the_dead = stored(&remittance, &asked.request_id).await;
            match carried_on_by {
                CarriedOnBy::ARepeat => {
                    let answer = remittance.remit(&asked.body).await;
                    assert_eq!(status(&answer), flow.ends(), "{said}");
                }
                CarriedOnBy::TheSweep => remittance.sweep().await,
            }

            assert_eq!(
                left_by_the_dead.is_none(),
                not_stored.contains(&point),
                "{said}"
            );
            let reached = stored(&remittance, &asked.request_id).await;
            if carried_on_by == CarriedOnBy::TheSweep && left_by_the_dead.is_none() {
                assert_eq!(reached, None, "{said}");
                assert_eq!(remittance.jaypay.balance(&asked.sender), OPENING, "{said}");
                assert_eq!(remittance.jaypay.balance(&asked.receiver), 0, "{said}");
                assert!(
                    remittance.jaypay.asked_ids(&asked.account).is_empty(),
                    "{said}"
                );
                continue;
            }
            assert_eq!(reached.as_deref(), Some(flow.ends()), "{said}");
            let id = remittance.stored_remittance_id(&asked.request_id).await;
            let moves = moves_of(&remittance, &id);
            let landed = remittance.jaypay.transfers_to(&asked.account);
            let asked_of_the_bank = remittance.jaypay.asked_ids(&asked.account);
            let confirmed = remittance
                .jaypay
                .confirmed_transfers()
                .iter()
                .filter(|debit| **debit == format!("remittance-{id}-decrease"))
                .count();
            let (sender, receiver) = (
                remittance.jaypay.balance(&asked.sender),
                remittance.jaypay.balance(&asked.receiver),
            );
            assert!(
                asked_of_the_bank
                    .iter()
                    .all(|transfer| *transfer == format!("remittance-{id}-transfer")),
                "{said}: {asked_of_the_bank:?}"
            );
            match flow {
                Flow::MemberTakesIt => {
                    assert_eq!(moves, ["decrease", "increase"], "{said}");
                    assert_eq!((sender, receiver), (OPENING - AMOUNT, AMOUNT), "{said}");
                    assert!(asked_of_the_bank.is_empty(), "{said}");
                }
                Flow::BankTakesIt => {
                    assert_eq!(moves, ["decrease"], "{said}");
                    assert_eq!(sender, OPENING - AMOUNT, "{said}");
                    assert_eq!(landed.len(), 1, "{said}");
                    assert_eq!(landed[0]["moneyAmount"], AMOUNT, "{said}");
                    assert_eq!(confirmed, 1, "{said}");
                }
                Flow::MemberRefusesTheCredit => {
                    assert_eq!(moves, ["decrease", "increase", "refund"], "{said}");
                    assert_eq!((sender, receiver), (OPENING, 0), "{said}");
                }
                Flow::BankRefusesTheTransfer => {
                    assert_eq!(moves, ["decrease", "refund"], "{said}");
                    assert_eq!(sender, OPENING, "{said}");
                    assert!(landed.is_empty(), "{said}");
                    assert_eq!(confirmed, 0, "{said}");
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_remittance_whose_process_dies_at_any_point_moves_the_money_once() {
    dies_at_every_point_and_is_carried_on(Flow::MemberTakesIt).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bank_remittance_whose_process_dies_at_any_point_lands_once_and_is_confirmed_once() {
    dies_at_every_point_and_is_carried_on(Flow::BankTakesIt).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_credit_whose_process_dies_at_any_point_is_refunded_once() {
    dies_at_every_point_and_is_carried_on(Flow::MemberRefusesTheCredit).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_transfer_whose_process_dies_at_any_point_is_refunded_once_and_never_lands() {
    dies_at_every_point_and_is_carried_on(Flow::BankRefusesTheTransfer).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_first_copies_of_a_request_that_meet_at_the_claim_publish_the_request_once() {
    let remittance = Remittance::start().await;
    let asked = Flow::MemberTakesIt.ask(&remittance, 0);
    let both_found_no_remittance = Arc::new(Barrier::new(2));
    let meets_the_other_copy = both_found_no_remittance.clone();
    fail_parallel::cfg_callback(
        remittance.failpoints.clone(),
        CLAIM_BEFORE_COMMIT,
        move || {
            tokio::task::block_in_place(|| meets_the_other_copy.wait());
        },
    )
    .unwrap();

    let (one, other) = tokio::join!(remittance.post(&asked.body), remittance.post(&asked.body));
    fail_parallel::remove(remittance.failpoints.clone(), CLAIM_BEFORE_COMMIT);

    assert!(
        [&one, &other]
            .iter()
            .any(|(answered, _)| *answered == StatusCode::OK),
        "{one:?} {other:?}"
    );
    assert_eq!(status(&remittance.remit(&asked.body).await), "COMPLETED");
    let mut in_any_order = remittance.steps_and_outcomes(&asked.request_id);
    in_any_order.sort();
    assert_eq!(
        in_any_order,
        [
            "RECEIVER_CREDITED SUCCEEDED",
            "REMITTANCE_REQUESTED SUCCEEDED",
            "SENDER_DEBITED SUCCEEDED"
        ]
    );
    assert_eq!(remittance.jaypay.balance(&asked.sender), OPENING - AMOUNT);
    assert_eq!(remittance.jaypay.balance(&asked.receiver), AMOUNT);
}

struct Waiting {
    asked: Asked,
    id: String,
}

async fn waits_for_its_credit(remittance: &Remittance, turn: usize) -> Waiting {
    let asked = Flow::MemberTakesIt.ask(remittance, turn);
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.insert(asked.receiver.clone()));
    let (code, _) = remittance.post(&asked.body).await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    let id = remittance.stored_remittance_id(&asked.request_id).await;
    Waiting { asked, id }
}

fn the_credit_answers_again(remittance: &Remittance, waiting: &Waiting) {
    remittance
        .jaypay
        .with(|ledger| ledger.money_silent.remove(&waiting.asked.receiver));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_process_dies_around_its_count_is_carried_on_by_the_next_sweep() {
    let remittance = std::sync::Arc::new(Remittance::start().await);
    for (turn, point) in OF_THE_SWEEP.iter().enumerate() {
        let waiting = waits_for_its_credit(&remittance, turn).await;
        the_credit_answers_again(&remittance, &waiting);

        fail_parallel::cfg(remittance.failpoints.clone(), *point, "panic").unwrap();
        let sweeping = remittance.clone();
        let died = tokio::spawn(async move { sweeping.sweep().await }).await;
        fail_parallel::remove(remittance.failpoints.clone(), *point);
        let left_by_the_dead = stored(&remittance, &waiting.asked.request_id).await;
        remittance.sweep().await;

        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the process did not die at {point}"
        );
        assert_eq!(left_by_the_dead.as_deref(), Some("DEBITED"), "{point}");
        assert_eq!(
            stored(&remittance, &waiting.asked.request_id)
                .await
                .as_deref(),
            Some("COMPLETED"),
            "{point}"
        );
        assert_eq!(
            moves_of(&remittance, &waiting.id),
            ["decrease", "increase"],
            "{point}"
        );
        assert_eq!(
            remittance.jaypay.balance(&waiting.asked.sender),
            OPENING - AMOUNT,
            "{point}"
        );
        assert_eq!(
            remittance.jaypay.balance(&waiting.asked.receiver),
            AMOUNT,
            "{point}"
        );
    }
}

async fn sweeps_counted(remittance: &Remittance, waiting: &[Waiting]) -> Vec<i32> {
    let mut counted = Vec::new();
    for one in waiting {
        counted.push(
            sqlx::query_scalar("SELECT sweep_attempts FROM remittance WHERE request_id = $1")
                .bind(&one.asked.request_id)
                .fetch_one(remittance.database.pool())
                .await
                .unwrap(),
        );
    }
    counted.sort();
    counted
}

async fn statuses(remittance: &Remittance, waiting: &[Waiting]) -> Vec<String> {
    let mut statuses = Vec::new();
    for one in waiting {
        statuses.push(remittance.stored_status(&one.asked.request_id).await);
    }
    statuses.sort();
    statuses
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_process_dies_counts_no_attempt_for_a_remittance_it_did_not_drive() {
    let remittance = std::sync::Arc::new(Remittance::start().await);
    for (turn, point) in [SWEEP_AFTER_COMMIT, CREDIT_BEFORE_CALL].iter().enumerate() {
        let waiting = [
            waits_for_its_credit(&remittance, 2 * turn).await,
            waits_for_its_credit(&remittance, 2 * turn + 1).await,
        ];
        for one in &waiting {
            the_credit_answers_again(&remittance, one);
        }

        fail_parallel::cfg(remittance.failpoints.clone(), *point, "panic").unwrap();
        let sweeping = remittance.clone();
        let died = tokio::spawn(async move { sweeping.sweep().await }).await;
        fail_parallel::remove(remittance.failpoints.clone(), *point);
        let counted_by_the_dead = sweeps_counted(&remittance, &waiting).await;
        let left_by_the_dead = statuses(&remittance, &waiting).await;
        remittance.sweep().await;

        assert!(
            died.is_err_and(|death| death.is_panic()),
            "the process did not die at {point}"
        );
        assert_eq!(left_by_the_dead, ["DEBITED", "DEBITED"], "{point}");
        assert_eq!(counted_by_the_dead, [0, 1], "{point}");
        assert_eq!(
            statuses(&remittance, &waiting).await,
            ["COMPLETED", "COMPLETED"],
            "{point}"
        );
        assert_eq!(
            sweeps_counted(&remittance, &waiting).await,
            [1, 2],
            "{point}"
        );
        for one in &waiting {
            assert_eq!(
                moves_of(&remittance, &one.id),
                ["decrease", "increase"],
                "{point}"
            );
            assert_eq!(
                remittance.jaypay.balance(&one.asked.receiver),
                AMOUNT,
                "{point}"
            );
        }
    }
}

async fn the_store_fails_the_next_status_change(remittance: &Remittance) {
    for statement in [
        "CREATE SEQUENCE status_changes",
        "CREATE FUNCTION fail_the_first_status_change() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN \
             IF nextval('status_changes') = 1 THEN RAISE EXCEPTION 'the store fails'; END IF; \
             RETURN NEW; \
         END $$",
        "CREATE TRIGGER fails_the_first_status_change BEFORE UPDATE OF remittance_status \
         ON remittance FOR EACH ROW EXECUTE FUNCTION fail_the_first_status_change()",
    ] {
        sqlx::query(statement)
            .execute(remittance.database.pool())
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_store_fails_for_one_remittance_still_drives_the_others() {
    let remittance = Remittance::start().await;
    let waiting = [
        waits_for_its_credit(&remittance, 0).await,
        waits_for_its_credit(&remittance, 1).await,
    ];
    for one in &waiting {
        the_credit_answers_again(&remittance, one);
    }
    the_store_fails_the_next_status_change(&remittance).await;

    let swept = remittance.remittances.sweep().await;
    let left_by_the_failure = statuses(&remittance, &waiting).await;
    let counted = sweeps_counted(&remittance, &waiting).await;
    remittance.sweep().await;

    assert!(swept.is_err());
    assert_eq!(left_by_the_failure, ["COMPLETED", "DEBITED"]);
    assert_eq!(counted, [1, 1]);
    assert_eq!(
        statuses(&remittance, &waiting).await,
        ["COMPLETED", "COMPLETED"]
    );
    assert_eq!(sweeps_counted(&remittance, &waiting).await, [1, 2]);
    for one in &waiting {
        assert_eq!(moves_of(&remittance, &one.id), ["decrease", "increase"]);
        assert_eq!(remittance.jaypay.balance(&one.asked.receiver), AMOUNT);
        assert_eq!(
            remittance.jaypay.balance(&one.asked.sender),
            OPENING - AMOUNT
        );
    }
}

async fn acts(remittance: &Remittance, id: &str, action: &str) -> Option<StatusCode> {
    remittance
        .client()
        .post(format!(
            "{}/remittance/reviews/{id}/{action}",
            remittance.service
        ))
        .header("content-type", "application/json")
        .header("x-jaypay-staff", STAFF)
        .body(
            json!({"reasonCode": "SYSTEM_FAULT", "reason": "the wallet did not answer", "reference": "CASE-9"})
                .to_string(),
        )
        .send()
        .await
        .ok()
        .map(|answer| answer.status())
}

async fn actions_on(remittance: &Remittance, id: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM review_action WHERE remittance_id = $1::uuid")
        .bind(id)
        .fetch_one(remittance.database.pool())
        .await
        .unwrap()
}

async fn waits_in_review(remittance: &Remittance, turn: usize) -> Waiting {
    let waiting = waits_for_its_credit(remittance, turn).await;
    for _ in 0..support::TEST_SWEEP.attempts {
        remittance.sweep().await;
    }
    waiting
}

async fn dies_refunding_by_hand(remittance: &Remittance, waiting: &Waiting, point: &str) {
    fail_parallel::cfg(remittance.failpoints.clone(), point, "panic").unwrap();
    let died = acts(remittance, &waiting.id, "refund").await;
    fail_parallel::remove(remittance.failpoints.clone(), point);
    assert_eq!(died, None, "the process did not die at {point}");
}

async fn is_refunded_once(remittance: &Remittance, waiting: &Waiting, point: &str) {
    assert_eq!(
        stored(remittance, &waiting.asked.request_id)
            .await
            .as_deref(),
        Some("REFUNDED"),
        "{point}"
    );
    assert_eq!(
        moves_of(remittance, &waiting.id),
        ["decrease", "increase", "refund"],
        "{point}"
    );
    assert_eq!(
        remittance.jaypay.balance(&waiting.asked.sender),
        OPENING,
        "{point}"
    );
    assert_eq!(
        remittance.jaypay.balance(&waiting.asked.receiver),
        0,
        "{point}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refund_by_hand_whose_process_dies_around_its_void_or_its_commit_refunds_once_when_it_is_sent_again()
 {
    let remittance = Remittance::start().await;
    let points = [OF_A_VOID, OF_A_REVIEW].concat();
    for (turn, point) in points.iter().enumerate() {
        let waiting = waits_in_review(&remittance, turn).await;

        dies_refunding_by_hand(&remittance, &waiting, point).await;
        let left_by_the_dead = stored(&remittance, &waiting.asked.request_id).await;
        let recorded_by_the_dead = actions_on(&remittance, &waiting.id).await;
        let again = acts(&remittance, &waiting.id, "refund").await;

        let after_the_commit = *point == REVIEW_AFTER_COMMIT;
        assert_eq!(
            left_by_the_dead.as_deref(),
            Some(if after_the_commit {
                "REFUNDING"
            } else {
                "DEBITED"
            }),
            "{point}"
        );
        assert_eq!(
            recorded_by_the_dead,
            if after_the_commit { 2 } else { 1 },
            "{point}"
        );
        assert_eq!(again, Some(StatusCode::OK), "{point}");
        assert_eq!(
            actions_on(&remittance, &waiting.id).await,
            recorded_by_the_dead + if after_the_commit { 1 } else { 2 },
            "{point}"
        );
        is_refunded_once(&remittance, &waiting, point).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credit_tried_again_after_a_refund_by_hand_died_past_its_void_is_refused_and_the_sender_is_refunded()
 {
    let remittance = Remittance::start().await;
    let waiting = waits_in_review(&remittance, 0).await;

    dies_refunding_by_hand(&remittance, &waiting, VOID_AFTER_CALL).await;
    the_credit_answers_again(&remittance, &waiting);
    let retried = acts(&remittance, &waiting.id, "retry").await;

    assert_eq!(retried, Some(StatusCode::OK));
    is_refunded_once(&remittance, &waiting, VOID_AFTER_CALL).await;
    let recorded: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT action, outcome, voided_request_id FROM review_action \
         WHERE remittance_id = $1::uuid ORDER BY action_id",
    )
    .bind(&waiting.id)
    .fetch_all(remittance.database.pool())
    .await
    .unwrap();
    assert_eq!(
        recorded,
        [
            (
                "REFUND".to_owned(),
                "STARTED".to_owned(),
                Some(format!("remittance-{}-increase", waiting.id))
            ),
            ("RETRY".to_owned(), "ACCEPTED".to_owned(), None),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_whose_process_dies_around_an_inquiry_or_between_its_answer_and_the_commit_settles_the_transfer_once()
 {
    let remittance = std::sync::Arc::new(Remittance::start().await);
    let points = [
        OF_AN_INQUIRY,
        &[TRANSFER_BEFORE_COMMIT, TRANSFER_AFTER_COMMIT],
    ]
    .concat();
    let mut turn = 0;
    for (answer, ends) in [("APPLIED", "COMPLETED"), ("REFUSED", "REFUNDED")] {
        for point in &points {
            turn += 1;
            let said = format!("{answer} dies at {point}");
            let asked = Flow::BankTakesIt.ask(&remittance, 100 + turn);
            remittance.jaypay.with(|ledger| {
                ledger
                    .accounts_the_bank_is_silent_about
                    .insert(asked.account.clone())
            });
            let (code, _) = remittance.post(&asked.body).await;
            assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{said}");
            remittance
                .jaypay
                .answers_inquiries_about(&asked.account, answer);

            fail_parallel::cfg(remittance.failpoints.clone(), *point, "panic").unwrap();
            let sweeping = remittance.clone();
            let died = tokio::spawn(async move { sweeping.sweep().await }).await;
            fail_parallel::remove(remittance.failpoints.clone(), *point);
            let left_by_the_dead = stored(&remittance, &asked.request_id).await;
            remittance.sweep().await;

            assert!(
                died.is_err_and(|death| death.is_panic()),
                "the process did not die at {said}"
            );
            let after_the_commit = *point == TRANSFER_AFTER_COMMIT;
            assert_eq!(
                left_by_the_dead.as_deref(),
                Some(match (after_the_commit, ends) {
                    (false, _) => "TRANSFERRING",
                    (true, "COMPLETED") => "COMPLETED",
                    (true, _) => "REFUNDING",
                }),
                "{said}"
            );
            assert_eq!(
                stored(&remittance, &asked.request_id).await.as_deref(),
                Some(ends),
                "{said}"
            );
            let id = remittance.stored_remittance_id(&asked.request_id).await;
            assert_eq!(
                remittance.jaypay.asked_ids(&asked.account).len(),
                1,
                "{said}"
            );
            let landed = remittance.jaypay.transfers_to(&asked.account).len();
            let moves = moves_of(&remittance, &id);
            let sender = remittance.jaypay.balance(&asked.sender);
            if ends == "COMPLETED" {
                assert_eq!((landed, sender), (1, OPENING - AMOUNT), "{said}");
                assert_eq!(moves, ["decrease"], "{said}");
            } else {
                assert_eq!((landed, sender), (0, OPENING), "{said}");
                assert_eq!(moves, ["decrease", "refund"], "{said}");
            }
        }
    }
}

async fn waits_to_be_closed_by_hand(remittance: &Remittance) -> (String, String, String, String) {
    let sender = remittance.jaypay.member_with_balance(OPENING);
    let account = format!("1002-{}", request_id());
    remittance.jaypay.with(|ledger| {
        ledger
            .accounts_the_bank_is_silent_about
            .insert(account.clone());
        ledger.cancels_unanswered = true;
    });
    remittance
        .jaypay
        .answers_inquiries_about(&account, "STILL_PROCESSING");
    let asked = request_id();
    remittance
        .post(&to_bank(
            &asked,
            &sender,
            BANK,
            &account,
            &AMOUNT.to_string(),
        ))
        .await;
    let id = remittance.stored_remittance_id(&asked).await;
    remittance.sweep().await;
    sqlx::query(
        "UPDATE remittance SET bank_processing_since = bank_processing_since - interval '2 hours' \
         WHERE request_id = $1",
    )
    .bind(&asked)
    .execute(remittance.database.pool())
    .await
    .unwrap();
    (sender, account, asked, id)
}

fn closes_as_not_paid(
    remittance: &Remittance,
    id: &str,
) -> impl Future<Output = reqwest::Result<reqwest::Response>> {
    remittance
        .client()
        .post(format!(
            "{}/remittance/reviews/{id}/close-as-not-paid",
            remittance.service
        ))
        .header("content-type", "application/json")
        .header("x-jaypay-staff", STAFF)
        .body(
            json!({"reasonCode": "OTHER", "reason": "the bank does not answer", "reference": "CALL-1"})
                .to_string(),
        )
        .send()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closing_whose_process_dies_after_the_bank_closed_it_leaves_who_closed_it_and_why_with_banking()
 {
    let remittance = Remittance::start().await;
    for (point, calls) in [
        (VOID_AFTER_CALL, &["void"][..]),
        (CLOSE_BY_HAND_AFTER_CALL, &["void", "close-as-not-paid"][..]),
        (REVIEW_BEFORE_COMMIT, &["void", "close-as-not-paid"][..]),
    ] {
        let (_, _, _, id) = waits_to_be_closed_by_hand(&remittance).await;

        fail_parallel::cfg(remittance.failpoints.clone(), point, "panic").unwrap();
        let died = closes_as_not_paid(&remittance, &id).await;
        fail_parallel::remove(remittance.failpoints.clone(), point);

        assert!(died.is_err(), "the process did not die at {point}");
        let (transfer, outcome): (String, String) = sqlx::query_as(
            "SELECT voided_request_id, outcome FROM review_action WHERE remittance_id = $1::uuid",
        )
        .bind(&id)
        .fetch_one(remittance.database.pool())
        .await
        .unwrap();
        assert_eq!(outcome, "STARTED", "{point}");
        let recorded: Vec<String> = remittance.jaypay.with(|ledger| {
            ledger
                .closings
                .iter()
                .filter(|closing| closing.contains(&transfer))
                .cloned()
                .collect()
        });
        assert_eq!(
            recorded,
            calls
                .iter()
                .map(|call| format!(
                    "{call} {transfer} {STAFF} OTHER the bank does not answer CALL-1"
                ))
                .collect::<Vec<_>>(),
            "{point}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closing_without_the_bank_whose_process_dies_around_its_call_refunds_once_when_it_is_sent_again()
 {
    let remittance = Remittance::start().await;
    for point in OF_A_CLOSING_BY_HAND.iter().copied() {
        let (sender, account, asked, id) = waits_to_be_closed_by_hand(&remittance).await;
        let close = || closes_as_not_paid(&remittance, &id);

        fail_parallel::cfg(remittance.failpoints.clone(), point, "panic").unwrap();
        let died = close().await;
        fail_parallel::remove(remittance.failpoints.clone(), point);
        let again = close().await.unwrap();

        assert!(died.is_err(), "the process did not die at {point}");
        assert_eq!(again.status(), StatusCode::OK, "{point}");
        assert_eq!(
            stored(&remittance, &asked).await.as_deref(),
            Some("REFUNDED"),
            "{point}"
        );
        assert_eq!(remittance.jaypay.balance(&sender), OPENING, "{point}");
        assert_eq!(
            moves_of(&remittance, &id),
            ["decrease", "refund"],
            "{point}"
        );
        assert!(
            remittance.jaypay.transfers_to(&account).is_empty(),
            "{point}"
        );
    }
}

#[test]
fn every_fail_point_is_stopped_at_by_a_test() {
    let stopped_at: Vec<&str> = [
        Flow::MemberTakesIt.points(),
        Flow::BankTakesIt.points(),
        Flow::MemberRefusesTheCredit.points(),
        Flow::BankRefusesTheTransfer.points(),
        OF_THE_SWEEP.to_vec(),
        OF_A_REVIEW.to_vec(),
        OF_A_VOID.to_vec(),
        OF_A_CLOSING_BY_HAND.to_vec(),
        OF_AN_INQUIRY.to_vec(),
        OF_AN_APPROVAL.to_vec(),
    ]
    .concat();
    for point in all() {
        assert!(stopped_at.contains(&point), "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_that_panics_once_runs_again_and_is_counted() {
    let remittance = Remittance::start().await;
    let waiting = waits_for_its_credit(&remittance, 0).await;
    the_credit_answers_again(&remittance, &waiting);
    fail_parallel::cfg(
        remittance.failpoints.clone(),
        SWEEP_BEFORE_COMMIT,
        "1*panic",
    )
    .unwrap();
    let metrics = Metrics::default();

    run_in_background(
        &remittance.remittances,
        &metrics,
        Duration::from_millis(50),
        Duration::from_millis(10),
    );

    let mut left = None;
    for _ in 0..300 {
        left = stored(&remittance, &waiting.asked.request_id).await;
        if left.as_deref() == Some("COMPLETED") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let served = metrics.encode();
    assert_eq!(
        left.as_deref(),
        Some("COMPLETED"),
        "the sweep never ran again"
    );
    assert!(
        served.contains("\njaypay_worker_panics_total{worker=\"sweep\"} 1\n"),
        "{served}"
    );
}
