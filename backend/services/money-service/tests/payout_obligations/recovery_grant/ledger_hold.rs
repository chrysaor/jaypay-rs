use super::{
    BEFORE_RESERVATION, BUDGET_LOCK, Bank, BankAnswer, Database, Grant, HeaderMap, Money, PRICE,
    PayoutObligation, PretendBank, attempt, booked_number, bound, confirm_movement, control,
    enforcing, grant, identity, limits, mock_transfer, new_member, overlap, posted, recorded_usage,
};
use money_service::adapter::payout_reservation::{HoldResult, apply_evidence_hold};

async fn setup() -> (Money, Database, PayoutObligation, i64, String) {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = super::register(&bank, &payout.merchant_id).await;
    let key = new_member();
    (money, bank, payout, account, key)
}

async fn holds(db: &Database) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM payout_evidence_hold")
        .fetch_one(db.pool())
        .await
        .unwrap()
}

async fn unresolved(money: &Money, payout: &PayoutObligation) {
    let count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM payout_movement)
              + (SELECT count(*) FROM payout_cancellation)",
    )
    .fetch_one(money.database.pool())
    .await
    .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1",
                &payout.entry_key
            )
            .await,
        0
    );
    assert_eq!(holds(&money.database).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn hold_wins_against_a_grant_asked_beside_it_and_survives_restart() {
    let (money, _, payout, account, key) = setup().await;
    let request = attempt(&payout, account, &key);
    let db = &money.database;
    let seen = control(&money).await;
    let (verifier, headers) = identity().await;
    assert_eq!(
        apply_evidence_hold(db, &payout, &request, &verifier, &HeaderMap::new())
            .await
            .unwrap(),
        HoldResult::Refused
    );
    assert_eq!(holds(db).await, 0);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_hold() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'hold commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_hold AFTER INSERT ON payout_evidence_hold
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_hold()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let failed = apply_evidence_hold(db, &payout, &request, &verifier, &headers)
        .await
        .unwrap_err();
    assert_eq!(
        failed.as_database_error().unwrap().message(),
        "hold commit failed"
    );
    sqlx::query("DROP TRIGGER fail_hold ON payout_evidence_hold")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(holds(db).await, 0);
    let peer = money.postgres.database().await;
    let (hold, first) = overlap(
        &money,
        (
            "LOCK TABLE payout_evidence_hold IN SHARE MODE",
            "INSERT INTO payout_evidence_hold",
        ),
        BUDGET_LOCK,
        apply_evidence_hold(db, &payout, &request, &verifier, &headers),
        grant(&peer, seen, &payout, &request, &verifier, &headers),
    )
    .await;
    assert_eq!(hold.unwrap(), HoldResult::Held);
    assert_eq!(first.unwrap(), Grant::Refused);
    let restarted = money.postgres.database().await;
    let other_key = new_member();
    for candidate in [&request, &attempt(&payout, account, &other_key)] {
        assert_eq!(
            grant(&restarted, seen, &payout, candidate, &verifier, &headers)
                .await
                .unwrap(),
            Grant::Refused
        );
    }
    assert_eq!(
        apply_evidence_hold(&restarted, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        HoldResult::Held
    );
    let (status, body) = money
        .post_json(
            "/ledger/payouts/confirm",
            &serde_json::json!({"paymentId": payout.payment_id}).to_string(),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    unresolved(&money, &payout).await;
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn grant_wins_but_hold_keeps_the_charge_and_blocks_stale_proof() {
    let (money, bank, payout, account, key) = setup().await;
    let request = attempt(&payout, account, &key);
    let transfer = mock_transfer(&bank, &request, "").await;
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let number = booked_number(&bank, &key).await;
    let (verifier, headers) = identity().await;
    let seen = control(&money).await;
    let peer = money.postgres.database().await;
    let (first, hold) = overlap(
        &money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        grant(
            &money.database,
            seen,
            &payout,
            &request,
            &verifier,
            &headers,
        ),
        apply_evidence_hold(&peer, &payout, &request, &verifier, &headers),
    )
    .await;
    assert_eq!(first.unwrap(), Grant::GrantedNow);
    assert_eq!(hold.unwrap(), HoldResult::PriorGrant);
    let restarted = money.postgres.database().await;
    assert_eq!(
        apply_evidence_hold(&restarted, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        HoldResult::PriorGrant
    );
    assert_eq!(
        grant(&restarted, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    let other_key = new_member();
    let replacement = attempt(&payout, account, &other_key);
    assert_eq!(
        grant(&restarted, seen, &payout, &replacement, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    assert!(
        !confirm_movement(&restarted, &payout, &request, number, &verifier, &headers)
            .await
            .unwrap()
    );
    unresolved(&money, &payout).await;
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn late_case_cannot_block_replay_after_a_lost_legacy_confirmation_response() {
    let (money, _, payout, account, key) = setup().await;
    let request = attempt(&payout, account, &key);
    let db = &money.database;
    let seen = control(&money).await;
    let (verifier, headers) = identity().await;
    let path = "/ledger/payouts/confirm";
    let body = serde_json::json!({"paymentId": payout.payment_id}).to_string();
    assert_eq!(
        money.post_json(path, &body).await.0,
        reqwest::StatusCode::OK
    );

    assert_eq!(
        apply_evidence_hold(db, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        HoldResult::Refused
    );
    assert_eq!(holds(db).await, 0);
    assert_eq!(
        money.post_json(path, &body).await.0,
        reqwest::StatusCode::OK
    );
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1",
                &payout.entry_key
            )
            .await,
        1
    );
    assert_eq!(recorded_usage(&money).await, (0, 0));
}
