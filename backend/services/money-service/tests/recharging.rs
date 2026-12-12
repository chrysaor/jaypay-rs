mod support;

use money_service::{
    application::{TopUpAnswer, TopUpCommand, TopUpStep, carry_top_up, need_review},
    domain::ChangeStatus,
};
use serde_json::Value;
use support::{Money, new_member, new_request_id};

async fn requested(money: &Money, member: &str, amount: i64) -> String {
    let request_id = format!("recharge-{}", new_request_id());
    sqlx::query(
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ($1, $2::bigint, 'INCREASE', $3, 'PENDING', now())",
    )
    .bind(&request_id)
    .bind(member)
    .bind(amount)
    .execute(money.database.pool())
    .await
    .unwrap();
    request_id
}

async fn status_of(money: &Money, request_id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
        .bind(request_id)
        .fetch_one(money.database.pool())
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

fn status(answer: &TopUpAnswer) -> (&'static str, ChangeStatus) {
    match answer {
        TopUpAnswer::Now(change) => ("now", change.status),
        TopUpAnswer::Before(change) => ("before", change.status),
        TopUpAnswer::Refused(change) => ("refused", change.status),
        TopUpAnswer::OtherContent(change) => ("other content", change.status),
        TopUpAnswer::Unknown => panic!("{answer:?}"),
    }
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
    assert_eq!(status(&second), ("before", ChangeStatus::Succeeded));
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
    assert_eq!(status_of(&money, &request_id).await, "SUCCEEDED");
}

#[tokio::test]
async fn the_ledger_takes_a_top_up_it_never_saw_from_its_command_and_releases_nothing_it_never_held()
 {
    let money = Money::start().await;
    let credited_member = new_member();
    let credited = format!("recharge-{}", new_request_id());
    let voided = format!("recharge-{}", new_request_id());
    let held = format!("recharge-{}", new_request_id());
    let released = format!("recharge-{}", new_request_id());

    let answers = [
        carry(&money, TopUpStep::Credit, &credited, &credited_member, 700).await,
        carry(&money, TopUpStep::Void, &voided, &new_member(), 700).await,
        carry(&money, TopUpStep::Hold, &held, &new_member(), 700).await,
    ];
    let unknown = carry(&money, TopUpStep::Release, &released, &new_member(), 700).await;

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::Succeeded),
            ("now", ChangeStatus::Failed),
            ("now", ChangeStatus::ChargeRefusedButMoved),
        ]
    );
    assert_eq!(unknown, TopUpAnswer::Unknown);
    assert_eq!(money.balance_of(&credited_member).await, 700);
    assert_eq!(suspense(&money).await["balance"], 700);
    let found: Option<String> =
        sqlx::query_scalar("SELECT status FROM wallet_change WHERE request_id = $1")
            .bind(&released)
            .fetch_optional(money.database.pool())
            .await
            .unwrap();
    assert_eq!(found, None);
}

#[tokio::test]
async fn a_voided_top_up_moves_no_money_and_is_not_credited_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Credit, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Release, &request_id, &member, 700).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::Failed),
            ("before", ChangeStatus::Failed),
            ("refused", ChangeStatus::Failed),
            ("refused", ChangeStatus::Failed),
        ]
    );
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(status_of(&money, &request_id).await, "FAILED");
    assert_eq!(money.reconciliation().await["bank"], 0);
}

#[tokio::test]
async fn a_credited_top_up_is_not_voided_held_or_released_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Credit, &request_id, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Void, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Hold, &request_id, &member, 700).await,
        carry(&money, TopUpStep::Release, &request_id, &member, 700).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [("refused", ChangeStatus::Succeeded); 3]
    );
    assert_eq!(money.balance_of(&member).await, 700);
    assert_eq!(suspense(&money).await["balance"], 0);
}

#[tokio::test]
async fn a_hold_keeps_the_amount_in_suspense_as_a_refund_unconfirmed_after_a_void_and_as_a_refused_charge_before()
 {
    let money = Money::start().await;
    let member = new_member();
    let pending = requested(&money, &member, 700).await;
    let voided = requested(&money, &member, 300).await;
    carry(&money, TopUpStep::Void, &voided, &member, 300).await;

    let answers = [
        carry(&money, TopUpStep::Hold, &pending, &member, 700).await,
        carry(&money, TopUpStep::Hold, &pending, &member, 700).await,
        carry(&money, TopUpStep::Hold, &voided, &member, 300).await,
        carry(&money, TopUpStep::Hold, &voided, &member, 300).await,
        carry(&money, TopUpStep::Void, &voided, &member, 300).await,
        carry(&money, TopUpStep::Void, &pending, &member, 700).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::ChargeRefusedButMoved),
            ("before", ChangeStatus::ChargeRefusedButMoved),
            ("now", ChangeStatus::RollbackUnconfirmed),
            ("before", ChangeStatus::RollbackUnconfirmed),
            ("before", ChangeStatus::RollbackUnconfirmed),
            ("refused", ChangeStatus::ChargeRefusedButMoved),
        ]
    );
    let held = suspense(&money).await;
    assert_eq!(held["balance"], 1000, "{held}");
    assert_eq!(held["items"], 2, "{held}");
    assert_eq!(money.balance_of(&member).await, 0);
    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;
    let mut statuses: Vec<&str> = top_ups
        .as_array()
        .unwrap()
        .iter()
        .map(|top_up| top_up["status"].as_str().unwrap())
        .collect();
    statuses.sort_unstable();
    assert_eq!(
        statuses,
        ["CHARGE_REFUSED_BUT_MOVED", "ROLLBACK_UNCONFIRMED"]
    );
}

#[tokio::test]
async fn a_held_top_up_is_released_once_and_is_not_held_again_or_credited_after() {
    let money = Money::start().await;
    let member = new_member();
    let held = requested(&money, &member, 700).await;
    let only_voided = requested(&money, &member, 700).await;
    carry(&money, TopUpStep::Void, &held, &member, 700).await;
    carry(&money, TopUpStep::Void, &only_voided, &member, 700).await;
    carry(&money, TopUpStep::Hold, &held, &member, 700).await;

    let answers = [
        carry(&money, TopUpStep::Release, &held, &member, 700).await,
        carry(&money, TopUpStep::Release, &held, &member, 700).await,
        carry(&money, TopUpStep::Hold, &held, &member, 700).await,
        carry(&money, TopUpStep::Credit, &held, &member, 700).await,
        carry(&money, TopUpStep::Release, &only_voided, &member, 700).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::Failed),
            ("before", ChangeStatus::Failed),
            ("refused", ChangeStatus::Failed),
            ("refused", ChangeStatus::Failed),
            ("refused", ChangeStatus::Failed),
        ]
    );
    let released = suspense(&money).await;
    assert_eq!(released["balance"], 0, "{released}");
    assert_eq!(released["items"], 0, "{released}");
    assert_eq!(money.reconciliation().await["bank"], 0);
    assert_eq!(money.balance_of(&member).await, 0);
}

#[tokio::test]
async fn a_held_top_up_that_is_credited_leaves_the_suspense_and_reaches_the_wallet_once() {
    let money = Money::start().await;
    let member = new_member();
    let refund_unconfirmed = requested(&money, &member, 700).await;
    let refused_charge = requested(&money, &member, 300).await;
    carry(&money, TopUpStep::Void, &refund_unconfirmed, &member, 700).await;
    carry(&money, TopUpStep::Hold, &refund_unconfirmed, &member, 700).await;
    carry(&money, TopUpStep::Hold, &refused_charge, &member, 300).await;

    let answers = [
        carry(&money, TopUpStep::Credit, &refund_unconfirmed, &member, 700).await,
        carry(&money, TopUpStep::Credit, &refused_charge, &member, 300).await,
        carry(&money, TopUpStep::Credit, &refused_charge, &member, 300).await,
        carry(&money, TopUpStep::Release, &refused_charge, &member, 300).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::Succeeded),
            ("now", ChangeStatus::Succeeded),
            ("before", ChangeStatus::Succeeded),
            ("refused", ChangeStatus::Succeeded),
        ]
    );
    assert_eq!(money.balance_of(&member).await, 1000);
    let credited = suspense(&money).await;
    assert_eq!(credited["balance"], 0, "{credited}");
    assert_eq!(money.reconciliation().await["bank"], 1000);
    assert_eq!(
        command_of(&money, &refused_charge).await.3,
        vec![
            format!("{refused_charge}-held"),
            format!("{refused_charge}-released"),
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
        carry(&money, TopUpStep::Hold, &request_id, &member, 1).await,
        carry(&money, TopUpStep::Release, &request_id, &member, 1).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [("other content", ChangeStatus::Pending); 5]
    );
    assert_eq!(status_of(&money, &request_id).await, "PENDING");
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
        &TopUpCommand::new(TopUpStep::Hold, request_id, member, amount),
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
    carry(&money, TopUpStep::Void, &voided, &member, 700).await;
    carry(&money, TopUpStep::Credit, &credited, &member, 700).await;

    let answers = [
        review(&money, &voided, &member, 700).await,
        review(&money, &voided, &member, 700).await,
        review(&money, &credited, &member, 700).await,
    ];

    assert_eq!(
        answers.iter().map(status).collect::<Vec<_>>(),
        [
            ("now", ChangeStatus::RollbackUnconfirmed),
            ("before", ChangeStatus::RollbackUnconfirmed),
            ("refused", ChangeStatus::Succeeded),
        ]
    );
    assert!(review_needed(&money, &voided).await);
    assert!(!review_needed(&money, &credited).await);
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

    assert_eq!(status_of(&money, &request_id).await, "PENDING");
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
    carry(&money, TopUpStep::Hold, &held, &member, 700).await;
    let in_suspense = command_of(&money, &held).await;
    carry(&money, TopUpStep::Release, &held, &member, 700).await;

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
    assert_eq!(in_suspense.3, vec![format!("{held}-held")]);
    assert_eq!(
        command_of(&money, &held).await,
        (
            by_the_flow,
            "TOP_UP".to_owned(),
            "FAILED".to_owned(),
            vec![format!("{held}-held"), format!("{held}-released")]
        )
    );
}
