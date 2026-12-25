mod support;

use money_service::{
    application::{Held, TopUpAnswer, TopUpCommand, TopUpStep, carry_top_up, need_review},
    domain::ChangeStatus,
};
use serde_json::Value;
use support::ledger::{backend_pid, until_waiting, waiting_money};
use support::{Money, new_member, new_request_id};

const HOLD_REFUSED_CHARGE: TopUpStep = TopUpStep::Hold(Held::RefusedCharge);
const HOLD_REFUND_UNCONFIRMED: TopUpStep = TopUpStep::Hold(Held::RefundUnconfirmed);
const CREDIT_REFUSED_CHARGE: TopUpStep = TopUpStep::CreditHeld(Held::RefusedCharge);
const CREDIT_REFUND_UNCONFIRMED: TopUpStep = TopUpStep::CreditHeld(Held::RefundUnconfirmed);
const RELEASE_REFUSED_CHARGE: TopUpStep = TopUpStep::Release(Held::RefusedCharge);
const RELEASE_REFUND_UNCONFIRMED: TopUpStep = TopUpStep::Release(Held::RefundUnconfirmed);

async fn requested(money: &Money, member: &str, amount: i64) -> String {
    let request_id = format!("recharge-{}", new_request_id());
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ($1, $2::bigint, 'INCREASE', $3, 'PENDING', now())",
    )
    .bind(&request_id)
    .bind(member)
    .bind(amount)
    .execute(money.owner.pool())
    .await
    .unwrap();
    request_id
}

async fn status_of(money: &Money, request_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
        .bind(request_id)
        .fetch_optional(money.database.pool())
        .await
        .unwrap()
}

async fn carry(
    money: &Money,
    step: TopUpStep,
    request_id: &str,
    member: &str,
    amount: i64,
) -> TopUpAnswer {
    let mut transaction = money.database.pool().begin().await.unwrap();
    let answer = carry_top_up(
        &mut *transaction,
        &TopUpCommand::new(step, request_id, member, amount),
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    answer
}

fn status(answer: &TopUpAnswer) -> (&'static str, Option<ChangeStatus>) {
    match answer {
        TopUpAnswer::Now(change) => ("now", Some(change.status)),
        TopUpAnswer::Before(change) => ("before", Some(change.status)),
        TopUpAnswer::Refused(change) => ("refused", Some(change.status)),
        TopUpAnswer::OtherContent(change) => ("other content", Some(change.status)),
        TopUpAnswer::Unknown => ("unknown", None),
    }
}

fn statuses(answers: &[TopUpAnswer]) -> Vec<(&'static str, Option<ChangeStatus>)> {
    answers.iter().map(status).collect()
}

async fn suspense(money: &Money) -> Value {
    let (_, reconciled) = money.get("/ledger/reconciliation").await;
    assert_eq!(reconciled["difference"], 0, "{reconciled}");
    reconciled["rechargeSuspense"].clone()
}

#[tokio::test]
async fn a_top_up_the_bank_confirmed_moves_money_from_the_bank_into_the_wallet_once() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    let before = money.reconciliation().await;

    let first = carry(&money, TopUpStep::Credit, &request_id, &member, 700).await;
    let second = carry(&money, TopUpStep::Credit, &request_id, &member, 700).await;

    let TopUpAnswer::Now(change) = first else {
        panic!("{first:?}");
    };
    assert_eq!(change.request_id, request_id);
    assert_eq!(change.membership_id, member);
    assert_eq!(change.amount, 700);
    assert_eq!(change.status, ChangeStatus::Succeeded);
    assert_eq!(status(&second), ("before", Some(ChangeStatus::Succeeded)));
    assert_eq!(money.balance_of(&member).await, 700);
    let after = money.reconciliation().await;
    for (account, moved) in [
        ("bank", 700),
        ("wallets", 700),
        ("walletBalances", 700),
        ("difference", 0),
    ] {
        assert_eq!(
            after[account].as_i64().unwrap() - before[account].as_i64().unwrap(),
            moved,
            "{account}"
        );
    }
    assert_eq!(
        status_of(&money, &request_id).await.as_deref(),
        Some("SUCCEEDED")
    );
}

#[tokio::test]
async fn the_ledger_takes_a_top_up_it_never_saw_only_from_a_command_that_fits_a_new_top_up() {
    let money = Money::start().await;
    let credited_member = new_member();
    let taken: Vec<String> = (0..3)
        .map(|_| format!("recharge-{}", new_request_id()))
        .collect();
    let not_taken: Vec<String> = (0..3)
        .map(|_| format!("recharge-{}", new_request_id()))
        .collect();

    let answers = [
        carry(&money, TopUpStep::Credit, &taken[0], &credited_member, 700).await,
        carry(&money, TopUpStep::Void, &taken[1], &new_member(), 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &taken[2], &new_member(), 700).await,
        carry(
            &money,
            HOLD_REFUND_UNCONFIRMED,
            &not_taken[0],
            &new_member(),
            700,
        )
        .await,
        carry(
            &money,
            CREDIT_REFUSED_CHARGE,
            &not_taken[1],
            &new_member(),
            700,
        )
        .await,
        carry(
            &money,
            RELEASE_REFUND_UNCONFIRMED,
            &not_taken[2],
            &new_member(),
            700,
        )
        .await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("now", Some(ChangeStatus::Succeeded)),
            ("now", Some(ChangeStatus::Failed)),
            ("now", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("unknown", None),
            ("unknown", None),
            ("unknown", None),
        ]
    );
    assert_eq!(money.balance_of(&credited_member).await, 700);
    assert_eq!(suspense(&money).await["balance"], 700);
    for request_id in &not_taken {
        assert_eq!(status_of(&money, request_id).await, None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_commands_for_a_top_up_the_ledger_never_saw_wait_for_each_other_and_agree() {
    let money = waiting_money().await;
    let member = new_member();
    let request_id = format!("recharge-{}", new_request_id());
    let command = TopUpCommand::new(TopUpStep::Credit, &request_id, &member, 700);

    let mut first = money.database.pool().begin().await.unwrap();
    let answered_first = carry_top_up(&mut *first, &command).await.unwrap();
    let holder = backend_pid(&mut first).await;
    let pool = money.database.pool().clone();
    let second = tokio::spawn(async move {
        let mut transaction = pool.begin().await.unwrap();
        let answer = carry_top_up(&mut *transaction, &command).await.unwrap();
        transaction.commit().await.unwrap();
        answer
    });
    until_waiting(&money, 1, holder).await;
    first.commit().await.unwrap();
    let answered_second = second.await.unwrap();

    assert_eq!(
        statuses(&[answered_first, answered_second]),
        [
            ("now", Some(ChangeStatus::Succeeded)),
            ("before", Some(ChangeStatus::Succeeded)),
        ]
    );
    assert_eq!(money.balance_of(&member).await, 700);
}

#[tokio::test]
async fn a_voided_top_up_moves_no_money_and_is_not_credited_or_released_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Credit, &request_id, &member, 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &request_id, &member, 700).await,
        carry(
            &money,
            RELEASE_REFUND_UNCONFIRMED,
            &request_id,
            &member,
            700,
        )
        .await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("now", Some(ChangeStatus::Failed)),
            ("before", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
        ]
    );
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(
        status_of(&money, &request_id).await.as_deref(),
        Some("FAILED")
    );
    assert_eq!(money.reconciliation().await["bank"], 0);
}

#[tokio::test]
async fn a_credited_top_up_is_not_voided_held_released_or_credited_from_a_hold_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Credit, &request_id, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &request_id, &member, 700).await,
        carry(&money, HOLD_REFUND_UNCONFIRMED, &request_id, &member, 700).await,
        carry(&money, RELEASE_REFUSED_CHARGE, &request_id, &member, 700).await,
        carry(&money, CREDIT_REFUSED_CHARGE, &request_id, &member, 700).await,
    ];

    assert_eq!(
        statuses(&answers),
        [("refused", Some(ChangeStatus::Succeeded)); 5]
    );
    assert_eq!(money.balance_of(&member).await, 700);
    assert_eq!(suspense(&money).await["balance"], 0);
}

#[tokio::test]
async fn each_hold_keeps_the_amount_in_suspense_only_from_the_state_it_names() {
    let money = Money::start().await;
    let member = new_member();
    let pending = requested(&money, &member, 700).await;
    let voided = requested(&money, &member, 300).await;
    carry(&money, TopUpStep::Void, &voided, &member, 300).await;

    let answers = [
        carry(&money, HOLD_REFUND_UNCONFIRMED, &pending, &member, 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &voided, &member, 300).await,
        carry(&money, HOLD_REFUSED_CHARGE, &pending, &member, 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &pending, &member, 700).await,
        carry(&money, HOLD_REFUND_UNCONFIRMED, &voided, &member, 300).await,
        carry(&money, HOLD_REFUND_UNCONFIRMED, &voided, &member, 300).await,
        carry(&money, HOLD_REFUND_UNCONFIRMED, &pending, &member, 700).await,
        carry(&money, HOLD_REFUSED_CHARGE, &voided, &member, 300).await,
        carry(&money, TopUpStep::Void, &voided, &member, 300).await,
        carry(&money, TopUpStep::Void, &pending, &member, 700).await,
        carry(&money, TopUpStep::Credit, &pending, &member, 700).await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("refused", Some(ChangeStatus::Pending)),
            ("refused", Some(ChangeStatus::Failed)),
            ("now", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("before", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("now", Some(ChangeStatus::RollbackUnconfirmed)),
            ("before", Some(ChangeStatus::RollbackUnconfirmed)),
            ("refused", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("refused", Some(ChangeStatus::RollbackUnconfirmed)),
            ("before", Some(ChangeStatus::RollbackUnconfirmed)),
            ("refused", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("refused", Some(ChangeStatus::ChargeRefusedButMoved)),
        ]
    );
    let held = suspense(&money).await;
    assert_eq!(held["balance"], 1000, "{held}");
    assert_eq!(held["items"], 2, "{held}");
    assert_eq!(money.balance_of(&member).await, 0);
    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;
    let mut listed: Vec<&str> = top_ups["topUps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| top_up["status"].as_str().unwrap())
        .collect();
    listed.sort_unstable();
    assert_eq!(listed, ["CHARGE_REFUSED_BUT_MOVED", "ROLLBACK_UNCONFIRMED"]);
}

#[tokio::test]
async fn a_held_top_up_is_released_once_from_the_hold_it_names_and_is_not_held_again_or_credited_after()
 {
    let money = Money::start().await;
    let member = new_member();
    let held = requested(&money, &member, 700).await;
    let only_voided = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &held, &member, 700).await;
    carry(&money, TopUpStep::Void, &only_voided, &member, 700).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &held, &member, 700).await;

    let answers = [
        carry(&money, RELEASE_REFUSED_CHARGE, &held, &member, 700).await,
        carry(&money, RELEASE_REFUND_UNCONFIRMED, &held, &member, 700).await,
        carry(&money, RELEASE_REFUND_UNCONFIRMED, &held, &member, 700).await,
        carry(&money, HOLD_REFUND_UNCONFIRMED, &held, &member, 700).await,
        carry(&money, CREDIT_REFUND_UNCONFIRMED, &held, &member, 700).await,
        carry(
            &money,
            RELEASE_REFUND_UNCONFIRMED,
            &only_voided,
            &member,
            700,
        )
        .await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("refused", Some(ChangeStatus::RollbackUnconfirmed)),
            ("now", Some(ChangeStatus::Failed)),
            ("before", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
            ("refused", Some(ChangeStatus::Failed)),
        ]
    );
    let released = suspense(&money).await;
    assert_eq!(released["balance"], 0, "{released}");
    assert_eq!(released["items"], 0, "{released}");
    assert_eq!(money.reconciliation().await["bank"], 0);
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_held_top_up_reaches_the_wallet_only_by_a_credit_of_its_hold_and_leaves_the_suspense_once()
 {
    let money = Money::start().await;
    let member = new_member();
    let refund_unconfirmed = requested(&money, &member, 700).await;
    let refused_charge = requested(&money, &member, 300).await;
    carry(&money, TopUpStep::Void, &refund_unconfirmed, &member, 700).await;
    carry(
        &money,
        HOLD_REFUND_UNCONFIRMED,
        &refund_unconfirmed,
        &member,
        700,
    )
    .await;
    carry(&money, HOLD_REFUSED_CHARGE, &refused_charge, &member, 300).await;

    let answers = [
        carry(&money, TopUpStep::Credit, &refused_charge, &member, 300).await,
        carry(
            &money,
            CREDIT_REFUND_UNCONFIRMED,
            &refused_charge,
            &member,
            300,
        )
        .await,
        carry(
            &money,
            CREDIT_REFUND_UNCONFIRMED,
            &refund_unconfirmed,
            &member,
            700,
        )
        .await,
        carry(&money, CREDIT_REFUSED_CHARGE, &refused_charge, &member, 300).await,
        carry(&money, CREDIT_REFUSED_CHARGE, &refused_charge, &member, 300).await,
        carry(
            &money,
            RELEASE_REFUSED_CHARGE,
            &refused_charge,
            &member,
            300,
        )
        .await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("refused", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("refused", Some(ChangeStatus::ChargeRefusedButMoved)),
            ("now", Some(ChangeStatus::Succeeded)),
            ("now", Some(ChangeStatus::Succeeded)),
            ("before", Some(ChangeStatus::Succeeded)),
            ("refused", Some(ChangeStatus::Succeeded)),
        ]
    );
    assert_eq!(money.balance_of(&member).await, 1000);
    let credited = suspense(&money).await;
    assert_eq!(credited["balance"], 0, "{credited}");
    assert_eq!(money.reconciliation().await["bank"], 1000);
    assert_eq!(
        command_of(&money, &refused_charge).await.3,
        vec![
            format!("held:{refused_charge}"),
            format!("released:{refused_charge}"),
            refused_charge.clone(),
        ]
    );
}

#[tokio::test]
async fn a_command_with_another_member_or_amount_under_the_identity_of_a_top_up_changes_nothing() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Credit, &request_id, &member, 701).await,
        carry(&money, TopUpStep::Credit, &request_id, &new_member(), 700).await,
        carry(&money, TopUpStep::Void, &request_id, &member, 1).await,
        carry(&money, HOLD_REFUSED_CHARGE, &request_id, &member, 1).await,
        carry(&money, RELEASE_REFUND_UNCONFIRMED, &request_id, &member, 1).await,
    ];

    assert_eq!(
        statuses(&answers),
        [("other content", Some(ChangeStatus::Pending)); 5]
    );
    assert_eq!(
        status_of(&money, &request_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(money.reconciliation().await["bank"], 0);
}

async fn review_needed(money: &Money, request_id: &str) -> bool {
    sqlx::query_scalar(
        "SELECT review_needed_at IS NOT NULL FROM wallet_change WHERE request_id = $1",
    )
    .bind(request_id)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

async fn review(money: &Money, request_id: &str, member: &str, amount: i64) -> TopUpAnswer {
    let mut transaction = money.database.pool().begin().await.unwrap();
    let answer = need_review(
        &mut *transaction,
        &TopUpCommand::new(HOLD_REFUND_UNCONFIRMED, request_id, member, amount),
        5,
        "The bank refused the refund",
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    answer
}

#[tokio::test]
async fn a_top_up_that_needs_review_is_held_first_and_one_the_ledger_refuses_to_hold_is_not_reviewed()
 {
    let money = Money::start().await;
    let member = new_member();
    let voided = requested(&money, &member, 700).await;
    let credited = requested(&money, &member, 700).await;
    let pending = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &voided, &member, 700).await;
    carry(&money, TopUpStep::Credit, &credited, &member, 700).await;

    let answers = [
        review(&money, &voided, &member, 700).await,
        review(&money, &voided, &member, 700).await,
        review(&money, &credited, &member, 700).await,
        review(&money, &pending, &member, 700).await,
    ];

    assert_eq!(
        statuses(&answers),
        [
            ("now", Some(ChangeStatus::RollbackUnconfirmed)),
            ("before", Some(ChangeStatus::RollbackUnconfirmed)),
            ("refused", Some(ChangeStatus::Succeeded)),
            ("refused", Some(ChangeStatus::Pending)),
        ]
    );
    assert!(review_needed(&money, &voided).await);
    assert!(!review_needed(&money, &credited).await);
    assert!(!review_needed(&money, &pending).await);
    assert_eq!(suspense(&money).await["balance"], 700);
}

#[tokio::test]
async fn a_top_up_credited_in_a_transaction_that_rolls_back_leaves_no_trace() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    let never_seen = format!("recharge-{}", new_request_id());

    let mut transaction = money.database.pool().begin().await.unwrap();
    for request_id in [&request_id, &never_seen] {
        carry_top_up(
            &mut *transaction,
            &TopUpCommand::new(TopUpStep::Credit, request_id, &member, 700),
        )
        .await
        .unwrap();
    }
    transaction.rollback().await.unwrap();

    assert_eq!(
        status_of(&money, &request_id).await.as_deref(),
        Some("PENDING")
    );
    assert_eq!(status_of(&money, &never_seen).await, None);
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(money.reconciliation().await["bank"], 0);
    assert!(matches!(
        carry(&money, TopUpStep::Credit, &request_id, &member, 700).await,
        TopUpAnswer::Now(_)
    ));
}

async fn command_of(
    money: &Money,
    request_id: &str,
) -> (Option<String>, String, String, Vec<String>) {
    sqlx::query_as(
        "SELECT caller, operation, result, entry_keys FROM ledger_command \
         WHERE scope = 'CHANGE' AND business_id = $1",
    )
    .bind(request_id)
    .fetch_one(money.database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_top_up_has_one_record_of_its_command_that_follows_its_result_and_names_its_entries() {
    let money = Money::start().await;
    let member = new_member();
    let credited = requested(&money, &member, 700).await;
    let held = requested(&money, &member, 700).await;

    carry(&money, TopUpStep::Credit, &credited, &member, 700).await;
    carry(&money, TopUpStep::Credit, &credited, &member, 700).await;
    carry(&money, TopUpStep::Void, &held, &member, 700).await;
    let voided = command_of(&money, &held).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &held, &member, 700).await;
    let in_suspense = command_of(&money, &held).await;
    carry(&money, RELEASE_REFUND_UNCONFIRMED, &held, &member, 700).await;

    let by_the_flow = Some("money-service".to_owned());
    assert_eq!(
        command_of(&money, &credited).await,
        (
            by_the_flow.clone(),
            "TOP_UP".to_owned(),
            "SUCCEEDED".to_owned(),
            vec![credited.clone()]
        )
    );
    assert_eq!(voided.2, "FAILED");
    assert!(voided.3.is_empty());
    assert_eq!(in_suspense.2, "ROLLBACK_UNCONFIRMED");
    assert_eq!(in_suspense.3, vec![format!("held:{held}")]);
    assert_eq!(
        command_of(&money, &held).await,
        (
            by_the_flow,
            "TOP_UP".to_owned(),
            "FAILED".to_owned(),
            vec![format!("held:{held}"), format!("released:{held}")]
        )
    );
}

#[tokio::test]
async fn a_change_named_like_the_release_of_a_top_up_before_leaves_the_release_its_own_key() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    let named_like_its_release = format!("{failed}-released");
    carry(
        &money,
        TopUpStep::Credit,
        &named_like_its_release,
        &member,
        300,
    )
    .await;
    carry(&money, TopUpStep::Void, &failed, &member, 700).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    let released = carry(&money, RELEASE_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    assert_eq!(status(&released), ("now", Some(ChangeStatus::Failed)));
    assert_eq!(suspense(&money).await["balance"], 0);
    assert_eq!(money.balance_of(&member).await, 300);
    assert_eq!(
        command_of(&money, &failed).await.3,
        vec![format!("held:{failed}"), format!("released:{failed}")]
    );
}

async fn move_entry(money: &Money, from: &str, to: &str) {
    let mut transaction = money.owner.pool().begin().await.unwrap();
    sqlx::query(
        "INSERT INTO ledger_entry (entry_key, recorded_at) \
         SELECT $2, recorded_at FROM ledger_entry WHERE entry_key = $1",
    )
    .bind(from)
    .bind(to)
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query("UPDATE ledger_line SET entry_key = $2 WHERE entry_key = $1")
        .bind(from)
        .bind(to)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("UPDATE ledger_fact SET entry_key = $2 WHERE entry_key = $1")
        .bind(from)
        .bind(to)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("UPDATE ledger_command SET entry_keys = array_replace(entry_keys, $1, $2)")
        .bind(from)
        .bind(to)
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("DELETE FROM ledger_entry WHERE entry_key = $1")
        .bind(from)
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
}

#[tokio::test]
async fn a_top_up_held_by_the_release_before_is_released_under_the_new_key_and_held_once() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &failed, &member, 700).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    move_entry(&money, &format!("held:{failed}"), &format!("{failed}-held")).await;

    let again = carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    let released = carry(&money, RELEASE_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    assert_eq!(
        status(&again),
        ("before", Some(ChangeStatus::RollbackUnconfirmed))
    );
    assert_eq!(status(&released), ("now", Some(ChangeStatus::Failed)));
    assert_eq!(suspense(&money).await["balance"], 0);
    let mut keys: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT entry_key FROM ledger_line \
         WHERE account_type = 'RECHARGE_SUSPENSE' AND account_owner = $1",
    )
    .bind(&failed)
    .fetch_all(money.database.pool())
    .await
    .unwrap();
    keys.sort();
    assert_eq!(
        keys,
        [format!("{failed}-held"), format!("released:{failed}")]
    );
}

#[tokio::test]
async fn a_top_up_held_by_the_release_before_and_failed_without_its_release_is_not_held_again() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &failed, &member, 700).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    move_entry(&money, &format!("held:{failed}"), &format!("{failed}-held")).await;
    sqlx::query("UPDATE wallet_change SET status = 'FAILED' WHERE request_id = $1")
        .bind(&failed)
        .execute(money.owner.pool())
        .await
        .unwrap();

    let held = carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    assert_eq!(
        status(&held),
        ("now", Some(ChangeStatus::RollbackUnconfirmed))
    );
    assert_eq!(suspense(&money).await["balance"], 700);
    assert_eq!(
        command_of(&money, &failed).await.3,
        vec![format!("{failed}-held")]
    );
}

#[tokio::test]
async fn a_top_up_released_by_the_release_before_counts_as_released() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &failed, &member, 700).await;
    carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    carry(&money, RELEASE_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    move_entry(
        &money,
        &format!("released:{failed}"),
        &format!("{failed}-released"),
    )
    .await;

    let released = carry(&money, RELEASE_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    let held = carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    assert_eq!(status(&released), ("before", Some(ChangeStatus::Failed)));
    assert_eq!(status(&held), ("refused", Some(ChangeStatus::Failed)));
    assert_eq!(suspense(&money).await["balance"], 0);
}

#[tokio::test]
async fn a_top_up_released_under_the_key_of_the_next_release_counts_as_released() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &failed, &member, 700).await;
    let key = format!("released:{failed}");
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ($1, now())")
        .bind(&key)
        .execute(money.owner.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ($1, 'BANK', '', -700), ($1, 'RECHARGE_SUSPENSE', $2, 700)",
    )
    .bind(&key)
    .bind(&failed)
    .execute(money.owner.pool())
    .await
    .unwrap();

    let released = carry(&money, RELEASE_REFUND_UNCONFIRMED, &failed, &member, 700).await;
    let held = carry(&money, HOLD_REFUND_UNCONFIRMED, &failed, &member, 700).await;

    assert_eq!(status(&released), ("before", Some(ChangeStatus::Failed)));
    assert_eq!(status(&held), ("refused", Some(ChangeStatus::Failed)));
}

async fn wallets_of(money: &Money, member: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM wallet WHERE membership_id = $1::bigint")
        .bind(member)
        .fetch_one(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn only_a_credit_opens_the_wallet_of_a_top_up_the_ledger_never_saw() {
    let money = Money::start().await;
    let voided = new_member();
    let held = new_member();
    let lost = new_member();
    let credited = new_member();
    let claimed = format!("recharge-{}", new_request_id());
    carry(&money, TopUpStep::Void, &claimed, &voided, 700).await;

    carry(
        &money,
        HOLD_REFUSED_CHARGE,
        &format!("recharge-{}", new_request_id()),
        &held,
        700,
    )
    .await;
    let other = carry(&money, TopUpStep::Credit, &claimed, &lost, 700).await;
    carry(
        &money,
        TopUpStep::Credit,
        &format!("recharge-{}", new_request_id()),
        &credited,
        700,
    )
    .await;

    assert_eq!(
        status(&other),
        ("other content", Some(ChangeStatus::Failed))
    );
    assert_eq!(
        [
            wallets_of(&money, &voided).await,
            wallets_of(&money, &held).await,
            wallets_of(&money, &lost).await,
            wallets_of(&money, &credited).await,
        ],
        [0, 0, 0, 1]
    );
}
