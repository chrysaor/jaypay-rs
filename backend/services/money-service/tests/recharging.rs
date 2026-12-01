mod support;

use money_service::{
    application::{Recharging, fail_recharging, finish_recharging, leave_rollback_unconfirmed},
    domain::ChangeStatus,
};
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

async fn finish(money: &Money, request_id: &str) -> Recharging {
    let mut transaction = money.database.pool().begin().await.unwrap();
    let finished = finish_recharging(&mut *transaction, request_id)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    finished
}

async fn fail(money: &Money, request_id: &str) -> Recharging {
    let mut transaction = money.database.pool().begin().await.unwrap();
    let failed = fail_recharging(&mut *transaction, request_id)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    failed
}

#[tokio::test]
async fn a_recharge_the_bank_confirmed_moves_money_from_the_bank_into_the_wallet_once() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    let before = money.reconciliation().await;

    let first = finish(&money, &request_id).await;
    let second = finish(&money, &request_id).await;

    let Recharging::SettledNow(change) = first else {
        panic!("{first:?}");
    };
    assert_eq!(change.request_id, request_id);
    assert_eq!(change.membership_id, member);
    assert_eq!(change.amount, 700);
    assert_eq!(change.status, ChangeStatus::Succeeded);
    assert!(
        matches!(second, Recharging::SettledBefore(ref earlier) if earlier.status == ChangeStatus::Succeeded)
    );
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
async fn finishing_a_recharge_nobody_requested_changes_nothing() {
    let money = Money::start().await;

    assert_eq!(finish(&money, "never-requested").await, Recharging::Unknown);
    assert_eq!(fail(&money, "never-requested").await, Recharging::Unknown);
    assert_eq!(money.reconciliation().await["bank"], 0);
}

#[tokio::test]
async fn a_failed_recharge_moves_no_money_and_is_not_finished_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;

    let failed = fail(&money, &request_id).await;
    let again = fail(&money, &request_id).await;
    let finished_late = finish(&money, &request_id).await;

    assert!(
        matches!(failed, Recharging::SettledNow(ref change) if change.status == ChangeStatus::Failed)
    );
    assert!(
        matches!(again, Recharging::SettledBefore(ref change) if change.status == ChangeStatus::Failed)
    );
    assert!(
        matches!(finished_late, Recharging::SettledBefore(ref change) if change.status == ChangeStatus::Failed)
    );
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(status_of(&money, &request_id).await, "FAILED");
    assert_eq!(money.reconciliation().await["bank"], 0);
}

#[tokio::test]
async fn a_finished_recharge_is_not_failed_later() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;
    finish(&money, &request_id).await;

    let failed_late = fail(&money, &request_id).await;

    assert!(
        matches!(failed_late, Recharging::SettledBefore(ref change) if change.status == ChangeStatus::Succeeded)
    );
    assert_eq!(money.balance_of(&member).await, 700);
}

#[tokio::test]
async fn a_recharge_whose_rollback_was_not_confirmed_is_left_so_only_after_it_failed() {
    let money = Money::start().await;
    let member = new_member();
    let pending = requested(&money, &member, 700).await;
    let failed = requested(&money, &member, 700).await;
    fail(&money, &failed).await;

    let mut transaction = money.database.pool().begin().await.unwrap();
    for request_id in [&pending, &failed, &"never-requested".to_owned()] {
        leave_rollback_unconfirmed(&mut *transaction, request_id)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();

    assert_eq!(status_of(&money, &pending).await, "PENDING");
    assert_eq!(status_of(&money, &failed).await, "ROLLBACK_UNCONFIRMED");
    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;
    assert!(
        top_ups
            .as_array()
            .unwrap()
            .iter()
            .any(|top_up| top_up["status"] == "ROLLBACK_UNCONFIRMED")
    );
}

#[tokio::test]
async fn a_recharge_finished_in_a_transaction_that_rolls_back_leaves_no_trace() {
    let money = Money::start().await;
    let member = new_member();
    let request_id = requested(&money, &member, 700).await;

    let mut transaction = money.database.pool().begin().await.unwrap();
    finish_recharging(&mut *transaction, &request_id)
        .await
        .unwrap();
    transaction.rollback().await.unwrap();

    assert_eq!(status_of(&money, &request_id).await, "PENDING");
    assert_eq!(money.balance_of(&member).await, 0);
    assert_eq!(money.reconciliation().await["bank"], 0);
    assert!(matches!(
        finish(&money, &request_id).await,
        Recharging::SettledNow(_)
    ));
}
