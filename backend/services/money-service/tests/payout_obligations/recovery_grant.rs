use super::{
    Money, PRICE, PayoutObligation, approve_limit,
    bank_binding::{attempt, limits, register},
    control, enforcing, fail_reservation_commit,
    first_grant::{BEFORE_RESERVATION, BUDGET_LOCK, overlap},
    grant_identity::identity,
    new_member, offset_payout, posted, recorded_usage, stop_every_payout,
};
use axum::http::HeaderMap;
use banking_service::adapter::payout_attempt::{Attempt, Outcome, record, recover_with};
use money_service::adapter::payout_reservation::{Grant, Prepared, grant};

async fn bound(money: &Money, mut payout: PayoutObligation) -> PayoutObligation {
    payout.control_revision =
        sqlx::query_scalar("SELECT control_revision FROM payout_obligation WHERE entry_key=$1")
            .bind(&payout.entry_key)
            .fetch_one(money.database.pool())
            .await
            .unwrap();
    assert!(payout.control_revision.is_some());
    payout
}

fn prepared<'a>(attempt: &Attempt<'a>) -> Prepared<'a> {
    Prepared {
        payment_id: attempt.payment_id,
        merchant_id: attempt.merchant_id,
        account_id: attempt.account_id,
        amount: attempt.amount,
        currency: attempt.currency,
        attempt_key: attempt.attempt_key,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_never_creates_an_attempt_or_uses_a_key_claimed_by_a_transfer() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let request = attempt(&payout, account, &key);
    assert!(
        recover_with(&bank, &request, async |_| Ok(()))
            .await
            .unwrap()
            .is_none()
    );
    let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_attempt")
        .fetch_one(bank.pool())
        .await
        .unwrap();
    assert_eq!(attempts, 0);
    assert_eq!(record(&bank, &request).await.unwrap(), Outcome::Recorded);
    assert!(
        recover_with(&bank, &request, async |_| Ok(()))
            .await
            .unwrap()
            .is_some()
    );
    sqlx::query("INSERT INTO bank_transfer(request_id,amount,requested_at,status) VALUES ($1,$2,now(),'PENDING')")
        .bind(&key).bind(PRICE).execute(bank.pool()).await.unwrap();
    assert!(
        recover_with(&bank, &request, async |_| Ok(()))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_keeps_the_original_account_and_refuses_any_changed_term() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let replacement = register(&bank, &payout.merchant_id).await;
    assert_ne!(account, replacement);
    let other_key = new_member();
    for changed in [
        attempt(&payout, replacement, &key),
        attempt(&payout, account, &other_key),
        Attempt {
            amount: PRICE,
            ..attempt(&payout, account, &key)
        },
        Attempt {
            merchant_id: original.merchant_id + 1,
            ..attempt(&payout, account, &key)
        },
        Attempt {
            payment_id: original.payment_id + 1,
            ..attempt(&payout, account, &key)
        },
        Attempt {
            currency: "USD",
            ..attempt(&payout, account, &key)
        },
    ] {
        assert!(
            recover_with(&bank, &changed, async |_| Ok(()))
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(recorded_usage(&money).await, (0, 0));
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let seen = control(&money).await;
    let request = prepared(&original);
    assert_eq!(
        recover_with(&bank, &original, async |stored: Attempt<'_>| {
            grant(db, seen, &payout, &prepared(&stored), &verifier, &headers).await
        })
        .await
        .unwrap(),
        Some(Grant::GrantedNow)
    );
    let changed = prepared(&attempt(&payout, replacement, &key));
    assert_eq!(
        grant(db, seen, &payout, &changed, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    let bindings: Vec<(i64, String, i64)> =
        sqlx::query_as("SELECT account_id, attempt_key, sent FROM payout_reservation")
            .fetch_all(money.database.pool())
            .await
            .unwrap();
    assert_eq!(bindings, [(account, key, PRICE / 2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_grant_requires_a_proven_caller_positive_limits_and_net_terms() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let request = prepared(&original);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    approve_limit(&money, None, 0).await;
    approve_limit(&money, Some(&payout.merchant_id), 0).await;
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    sqlx::query("UPDATE payout_budget_limit SET round_count = 1, unresolved_count = 1, round_amount = $1, unresolved_amount = $1")
        .bind(PRICE).execute(money.owner.pool()).await.unwrap();
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &HeaderMap::new())
            .await
            .unwrap(),
        Grant::Refused
    );
    let mut unknown = payout.clone();
    unknown.control_revision = None;

    assert_eq!(
        grant(db, seen, &unknown, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    for changed in [
        Prepared {
            amount: PRICE,
            ..prepared(&original)
        },
        Prepared {
            merchant_id: original.merchant_id + 1,
            ..prepared(&original)
        },
        Prepared {
            payment_id: original.payment_id + 1,
            ..prepared(&original)
        },
        Prepared {
            account_id: 0,
            ..prepared(&original)
        },
        Prepared {
            currency: "USD",
            ..prepared(&original)
        },
    ] {
        assert_eq!(
            grant(db, seen, &payout, &changed, &verifier, &headers)
                .await
                .unwrap(),
            Grant::Refused
        );
    }
    assert_eq!(recorded_usage(&money).await, (0, 0));
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_and_the_original_caller_can_win_only_one_first_grant() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let request = prepared(&original);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let peer = money.postgres.database().await;
    let recovery = recover_with(&bank, &original, async |stored: Attempt<'_>| {
        grant(
            &peer,
            seen,
            &payout,
            &prepared(&stored),
            &verifier,
            &headers,
        )
        .await
    });
    let (winner, late) = overlap(
        &money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        recovery,
        grant(db, seen, &payout, &request, &verifier, &headers),
    )
    .await;
    assert_eq!(winner.unwrap(), Some(Grant::GrantedNow));
    assert_eq!(late.unwrap(), Grant::InquireOnly);
    stop_every_payout(&money).await;
    assert_eq!(
        grant(&peer, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    let transfers: i64 = sqlx::query_scalar("SELECT count(*) FROM bank_transfer")
        .fetch_one(bank.pool())
        .await
        .unwrap();
    assert_eq!(transfers, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_commit_leaves_the_original_attempt_eligible_for_its_first_grant() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let request = prepared(&original);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    fail_reservation_commit(&money).await;
    let err = grant(db, seen, &payout, &request, &verifier, &headers)
        .await
        .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().message(),
        "reservation commit failed"
    );
    assert_eq!(recorded_usage(&money).await, (0, 0));
    sqlx::query("DROP TRIGGER fail_commit ON payout_reservation")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let peer = money.postgres.database().await;
    assert_eq!(
        recover_with(&bank, &original, async |stored: Attempt<'_>| {
            grant(
                &peer,
                seen,
                &payout,
                &prepared(&stored),
                &verifier,
                &headers,
            )
            .await
        })
        .await
        .unwrap(),
        Some(Grant::GrantedNow)
    );
    assert_eq!(
        grant(db, seen, &payout, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_cannot_turn_a_reservation_without_a_destination_into_a_grant() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
    let seen = control(&money).await;
    let db = &money.database;
    assert_eq!(
        super::reserve(db, seen, &payout, &key).await.unwrap(),
        super::Reservation::Recorded
    );
    let (verifier, headers) = identity().await;
    assert_eq!(
        recover_with(&bank, &original, async |stored: Attempt<'_>| {
            grant(db, seen, &payout, &prepared(&stored), &verifier, &headers).await
        })
        .await
        .unwrap(),
        Some(Grant::Refused)
    );
    let destination: Option<i64> =
        sqlx::query_scalar("SELECT account_id FROM payout_reservation WHERE attempt_key = $1")
            .bind(&key)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(destination, None);
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

async fn rejected_before_grant(missing: bool) {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let candidate = if missing {
        original
    } else {
        assert_eq!(record(&bank, &original).await.unwrap(), Outcome::Recorded);
        let replacement = register(&bank, &payout.merchant_id).await;
        assert_ne!(replacement, account);
        attempt(&payout, replacement, &key)
    };
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let result = recover_with(&bank, &candidate, async |stored: Attempt<'_>| {
        grant(db, seen, &payout, &prepared(&stored), &verifier, &headers).await
    })
    .await
    .unwrap();
    assert_eq!(result, None);
    assert_eq!(recorded_usage(&money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn composed_recovery_rejects_a_missing_attempt_before_grant() {
    rejected_before_grant(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn composed_recovery_rejects_a_replacement_account_before_grant() {
    rejected_before_grant(false).await;
}
