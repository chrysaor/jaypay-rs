mod support;

use money_service::{
    application::{
        Recharging, fail_recharging, finish_recharging, hold_in_suspense, need_review,
        release_from_suspense,
    },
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
async fn a_recharge_is_held_in_suspense_only_after_it_failed_and_its_amount_waits_in_the_ledger() {
    let money = Money::start().await;
    let member = new_member();
    let pending = requested(&money, &member, 700).await;
    let failed = requested(&money, &member, 700).await;
    fail(&money, &failed).await;

    let mut transaction = money.database.pool().begin().await.unwrap();
    for request_id in [&pending, &failed, &"never-requested".to_owned()] {
        hold_in_suspense(&mut *transaction, request_id)
            .await
            .unwrap();
        hold_in_suspense(&mut *transaction, request_id)
            .await
            .unwrap();
    }
    transaction.commit().await.unwrap();

    assert_eq!(status_of(&money, &pending).await, "PENDING");
    assert_eq!(status_of(&money, &failed).await, "ROLLBACK_UNCONFIRMED");
    let (_, held) = money.get("/ledger/reconciliation").await;
    assert_eq!(held["rechargeSuspense"]["balance"], 700, "{held}");
    assert_eq!(held["rechargeSuspense"]["items"], 1, "{held}");
    assert_eq!(held["difference"], 0, "{held}");
    assert!(!review_needed(&money, &failed).await);
    let (_, top_ups) = money.get(&format!("/money/top-ups/{member}")).await;
    assert!(
        top_ups
            .as_array()
            .unwrap()
            .iter()
            .any(|top_up| top_up["status"] == "ROLLBACK_UNCONFIRMED")
    );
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

#[tokio::test]
async fn a_held_recharge_the_bank_confirms_late_fails_again_and_its_amount_leaves_the_suspense_once()
 {
    let money = Money::start().await;
    let member = new_member();
    let held = requested(&money, &member, 700).await;
    let failed = requested(&money, &member, 700).await;
    fail(&money, &held).await;
    fail(&money, &failed).await;

    let mut transaction = money.database.pool().begin().await.unwrap();
    hold_in_suspense(&mut *transaction, &held).await.unwrap();
    let released = [
        release_from_suspense(&mut *transaction, &held)
            .await
            .unwrap(),
        release_from_suspense(&mut *transaction, &held)
            .await
            .unwrap(),
        release_from_suspense(&mut *transaction, &failed)
            .await
            .unwrap(),
    ];
    transaction.commit().await.unwrap();

    assert_eq!(released, [true, false, false]);
    assert_eq!(status_of(&money, &held).await, "FAILED");
    let (_, reconciled) = money.get("/ledger/reconciliation").await;
    assert_eq!(reconciled["rechargeSuspense"]["balance"], 0, "{reconciled}");
    assert_eq!(reconciled["rechargeSuspense"]["items"], 0, "{reconciled}");
    assert_eq!(reconciled["bank"], 0, "{reconciled}");
    assert_eq!(reconciled["difference"], 0, "{reconciled}");
}

#[tokio::test]
async fn a_recharge_that_needs_review_is_held_in_suspense_even_when_it_was_not_held_before() {
    let money = Money::start().await;
    let member = new_member();
    let failed = requested(&money, &member, 700).await;
    let pending = requested(&money, &member, 700).await;
    fail(&money, &failed).await;

    let mut transaction = money.database.pool().begin().await.unwrap();
    need_review(&mut *transaction, &failed, 5, "The bank refused the refund")
        .await
        .unwrap();
    need_review(&mut *transaction, &failed, 5, "The bank refused the refund")
        .await
        .unwrap();
    need_review(
        &mut *transaction,
        &pending,
        5,
        "The bank refused the refund",
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();

    assert_eq!(status_of(&money, &failed).await, "ROLLBACK_UNCONFIRMED");
    assert!(review_needed(&money, &failed).await);
    assert_eq!(status_of(&money, &pending).await, "PENDING");
    assert!(!review_needed(&money, &pending).await);
    let (_, reconciled) = money.get("/ledger/reconciliation").await;
    assert_eq!(
        reconciled["rechargeSuspense"]["balance"], 700,
        "{reconciled}"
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

    finish(&money, &credited).await;
    finish(&money, &credited).await;
    fail(&money, &held).await;
    let failed = command_of(&money, &held).await;
    let mut transaction = money.database.pool().begin().await.unwrap();
    hold_in_suspense(&mut *transaction, &held).await.unwrap();
    transaction.commit().await.unwrap();
    let in_suspense = command_of(&money, &held).await;
    let mut transaction = money.database.pool().begin().await.unwrap();
    release_from_suspense(&mut *transaction, &held)
        .await
        .unwrap();
    transaction.commit().await.unwrap();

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
    assert_eq!(failed.2, "FAILED");
    assert!(failed.3.is_empty());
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
