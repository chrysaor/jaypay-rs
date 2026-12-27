use super::{
    Control, Money, PRICE, PayoutObligation, Reservation, approve_limit, blocked_by, control,
    enforcing, fail_reservation_commit, new_member, offset_payout, posted, recorded_usage, reserve,
    stop_every_payout,
};
use banking_service::{
    adapter::{
        payout_attempt::{self, Attempt, Payout},
        persistence::PgBanking,
    },
    application::Accounts,
    domain::{ChangedBy, Registration},
};
use jaypay_common::{database::Database, metrics::Metrics};

pub(super) async fn register(bank: &Database, merchant: &str) -> i64 {
    PgBanking::new(
        bank.clone(),
        Metrics::default().gauge("refused_but_moved", "Refused transfers that moved"),
    )
    .add(
        &Registration {
            membership_id: Some(merchant.to_owned()),
            bank_name: Some("KB bank".to_owned()),
            bank_account_number: Some(new_member()),
        },
        &ChangedBy::Member,
    )
    .await
    .unwrap()
    .registered_bank_account_id
}

pub(super) async fn admit(payment: std::net::SocketAddr, merchant: &str) {
    let digits: Vec<u32> = format!("{merchant:0>9}")
        .chars()
        .map(|digit| digit.to_digit(10).unwrap())
        .collect();
    let weighted: u32 = digits
        .iter()
        .zip([1, 3, 7, 1, 3, 7, 1, 3, 5])
        .map(|(digit, weight)| digit * weight)
        .sum();
    let check = (10 - (weighted + digits[8] * 5 / 10) % 10) % 10;
    let response = reqwest::Client::new()
        .put(format!("http://{payment}/merchants/{merchant}/admission"))
        .header("x-jaypay-customer-site", "1")
        .header("x-jaypay-member-id", merchant)
        .json(&serde_json::json!({
            "businessNumber": format!("{merchant:0>9}{check}"),
            "representativeName": "Kim Representative",
            "termsAccepted": true
        }))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let admitted: serde_json::Value = response.json().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK, "{admitted}");
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Recorded,
    Same,
    Refused,
}

pub(super) fn terms_of<'a>(attempt: &Attempt<'a>) -> Payout<'a> {
    Payout {
        payment_id: attempt.payment_id,
        merchant_id: attempt.merchant_id,
        amount: attempt.amount,
        currency: attempt.currency,
        attempt_key: attempt.attempt_key,
    }
}

pub(super) async fn record(bank: &Database, attempt: &Attempt<'_>) -> Result<Outcome, sqlx::Error> {
    let bound = |account_id| assert_eq!(account_id, attempt.account_id);
    Ok(
        match payout_attempt::record(bank, &terms_of(attempt)).await? {
            payout_attempt::Outcome::Recorded { account_id } => {
                bound(account_id);
                Outcome::Recorded
            }
            payout_attempt::Outcome::Same { account_id } => {
                bound(account_id);
                Outcome::Same
            }
            payout_attempt::Outcome::Refused => Outcome::Refused,
        },
    )
}

pub(super) fn attempt<'a>(payout: &PayoutObligation, account_id: i64, key: &'a str) -> Attempt<'a> {
    Attempt {
        payment_id: payout.payment_id.parse().unwrap(),
        merchant_id: payout.merchant_id.parse().unwrap(),
        account_id,
        amount: payout.owed.checked_sub(payout.offset).unwrap(),
        currency: "KRW",
        attempt_key: key,
    }
}

pub(super) async fn limits(money: &Money, payout: &PayoutObligation) {
    approve_limit(money, None, 1).await;
    approve_limit(money, Some(&payout.merchant_id), 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_net_request_conflicts_with_an_existing_gross_attempt() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = offset_payout(&money, PRICE / 2).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let gross = Attempt {
        amount: PRICE,
        ..attempt(&payout, account, &key)
    };
    assert_eq!(record(&bank, &gross).await.unwrap(), Outcome::Recorded);
    let result = bind(
        &bank,
        &money.database,
        control(&money).await,
        &payout,
        account,
        &key,
    )
    .await
    .unwrap();
    assert_eq!(result, Step::Bank(Outcome::Refused));
    assert_attempt(&bank, &gross).await;
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Bank(Outcome),
    Ledger(Reservation),
}

async fn bind(
    bank: &Database,
    ledger: &Database,
    seen: Control,
    payout: &PayoutObligation,
    account: i64,
    key: &str,
) -> Result<Step, sqlx::Error> {
    let request = attempt(payout, account, key);
    match record(bank, &request).await? {
        Outcome::Recorded => reserve(ledger, seen, payout, key).await.map(Step::Ledger),
        other => Ok(Step::Bank(other)),
    }
}

async fn assert_attempt(bank: &Database, expected: &Attempt<'_>) {
    let rows: Vec<(i64, i64, i64, String, i64, String)> = sqlx::query_as(
        "SELECT payment_id, merchant_id, account_id, attempt_key, amount, currency FROM payout_attempt",
    ).fetch_all(bank.pool()).await.unwrap();
    assert_eq!(
        rows,
        [(
            expected.payment_id,
            expected.merchant_id,
            expected.account_id,
            expected.attempt_key.to_owned(),
            expected.amount,
            expected.currency.to_owned()
        )]
    );
    let transfers: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_transfer")
        .fetch_one(bank.pool())
        .await
        .unwrap();
    assert_eq!(transfers, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn competing_requests_keep_one_destination_and_take_the_net_amount_once() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let ledger_peer = money.postgres.database().await;
    let payout = offset_payout(&money, PRICE / 2).await;
    limits(&money, &payout).await;
    let seen = control(&money).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let mut hold = bank.begin().await.unwrap();
    sqlx::query("LOCK TABLE payout_attempt IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *hold)
        .await
        .unwrap();
    let first = bind(&bank, &money.database, seen, &payout, account, &key);
    tokio::pin!(first);
    let worker = tokio::select! {
        result = &mut first => panic!("first attempt bypassed the lock {result:?}"),
        pid = blocked_by(bank.pool(), blocker) => pid,
    };
    let second = bind(&bank, &ledger_peer, seen, &payout, account, &key);
    tokio::pin!(second);
    tokio::select! {
        result = &mut second => panic!("second attempt bypassed the first {result:?}"),
        _ = blocked_by(bank.pool(), worker) => {}
    }
    hold.commit().await.unwrap();
    assert_eq!(first.await.unwrap(), Step::Ledger(Reservation::Recorded));
    assert_eq!(second.await.unwrap(), Step::Bank(Outcome::Same));
    let replacement = register(&bank, &payout.merchant_id).await;
    assert_ne!(account, replacement);
    for (destination, id, expected) in [
        (account, key.clone(), Step::Bank(Outcome::Same)),
        (account, new_member(), Step::Bank(Outcome::Refused)),
    ] {
        assert_eq!(
            bind(&bank, &ledger_peer, seen, &payout, destination, &id)
                .await
                .unwrap(),
            expected
        );
    }
    assert_attempt(&bank, &attempt(&payout, account, &key)).await;
    let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT payment_id::text, merchant_id::text, attempt_key, currency, sent FROM payout_reservation",
    ).fetch_all(money.database.pool()).await.unwrap();
    assert_eq!(
        rows,
        [(
            payout.payment_id.clone(),
            payout.merchant_id.clone(),
            key.clone(),
            "KRW".to_owned(),
            PRICE / 2
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_the_bank_commit_keeps_the_entry_and_blocks_the_reservation() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = posted(&money, &new_member()).await;
    limits(&money, &payout).await;
    let seen = control(&money).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let request = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &request).await.unwrap(), Outcome::Recorded);
    stop_every_payout(&money).await;
    for observed in [seen, control(&money).await] {
        assert_eq!(
            reserve(&money.database, observed, &payout, &key)
                .await
                .unwrap(),
            Reservation::Refused
        );
    }
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM payout_obligation WHERE entry_key = $1",
                &payout.entry_key
            )
            .await,
        1
    );
    assert_attempt(&bank, &request).await;
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_between_commits_does_not_let_a_repeat_start_the_reservation() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = posted(&money, &new_member()).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let request = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &request).await.unwrap(), Outcome::Recorded);
    let peer = money.postgres.database().await;
    assert_eq!(
        bind(&bank, &peer, control(&money).await, &payout, account, &key)
            .await
            .unwrap(),
        Step::Bank(Outcome::Same)
    );
    assert_attempt(&bank, &request).await;
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_reservation_answer_stays_charged_across_rounds() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let merchant = new_member();
    let first = posted(&money, &merchant).await;
    let second = posted(&money, &merchant).await;
    limits(&money, &first).await;
    let seen = control(&money).await;
    let account = register(&bank, &merchant).await;
    let key = new_member();
    assert_eq!(
        bind(&bank, &money.database, seen, &first, account, &key)
            .await
            .unwrap(),
        Step::Ledger(Reservation::Recorded)
    );
    sqlx::query("UPDATE payout_budget_limit SET round_id = round_id + 1")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let peer = money.postgres.database().await;
    assert_eq!(
        bind(&bank, &peer, seen, &first, account, &key)
            .await
            .unwrap(),
        Step::Bank(Outcome::Same)
    );
    assert_attempt(&bank, &attempt(&first, account, &key)).await;
    let next = new_member();
    assert_eq!(
        bind(&bank, &peer, seen, &second, account, &next)
            .await
            .unwrap(),
        Step::Ledger(Reservation::Refused)
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    sqlx::query("UPDATE payout_budget_limit SET unresolved_count = 2, unresolved_amount = $1")
        .bind(2 * PRICE)
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        bind(&bank, &peer, seen, &second, account, &next)
            .await
            .unwrap(),
        Step::Bank(Outcome::Same)
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    let third = posted(&money, &merchant).await;
    assert_eq!(
        bind(&bank, &peer, seen, &third, account, &new_member())
            .await
            .unwrap(),
        Step::Ledger(Reservation::Recorded)
    );
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_ledger_commit_leaves_only_the_bank_attempt_even_after_recovery() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = posted(&money, &new_member()).await;
    limits(&money, &payout).await;
    let seen = control(&money).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    fail_reservation_commit(&money).await;
    let error = bind(&bank, &money.database, seen, &payout, account, &key)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().message(),
        "reservation commit failed"
    );
    assert_eq!(recorded_usage(&money).await, (0, 0));
    sqlx::query("DROP TRIGGER fail_commit ON payout_reservation")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let peer = money.postgres.database().await;
    assert_eq!(
        bind(&bank, &peer, seen, &payout, account, &key)
            .await
            .unwrap(),
        Step::Bank(Outcome::Same)
    );
    assert_attempt(&bank, &attempt(&payout, account, &key)).await;
    assert_eq!(recorded_usage(&money).await, (0, 0));
}
