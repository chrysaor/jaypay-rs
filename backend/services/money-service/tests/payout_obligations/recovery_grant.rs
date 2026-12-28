use super::{
    Money, PRICE, PayoutObligation, approve_limit,
    bank_binding::{attempt, limits, register},
    control, enforcing, fail_reservation_commit,
    first_grant::{BEFORE_RESERVATION, BUDGET_LOCK, overlap},
    grant_identity::identity,
    new_member, offset_payout, posted, recorded_usage, stop_every_payout,
};
use crate::support::request_ids::{booked_on, named_by_the_ledger};
use axum::http::HeaderMap;
use banking_service::{
    adapter::bank::{PROCESSING_ACCOUNT_SUFFIX, PretendBank},
    application::{Bank, BankAnswer},
    domain::{BankLookup, BankTransfer},
};
use jaypay_common::database::Database;
use money_service::adapter::payout_reservation::{Grant, Prepared, grant};
use money_service::adapter::payout_reservation::{
    confirm_movement, confirmed_movement, record_return, release_cancelled,
};
use money_service::domain::cash_match::expected::Unnamed;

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

#[tokio::test(flavor = "multi_thread")]
async fn the_first_grant_requires_a_proven_caller_positive_limits_and_net_terms() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    approve_limit(&money, None, 0).await;
    approve_limit(&money, Some(&payout.merchant_id), 0).await;
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    sqlx::query("UPDATE payout_budget_limit SET round_count = 1, unresolved_count = 1, round_amount = $1, unresolved_amount = $1")
        .bind(PRICE).execute(money.owner.pool()).await.unwrap();
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &HeaderMap::new())
            .await
            .unwrap(),
        Grant::Refused
    );
    let mut unknown = payout.clone();
    unknown.control_revision = None;

    assert_eq!(
        grant(db, seen, &unknown, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    for changed in [
        Prepared {
            amount: PRICE,
            ..attempt(&payout, account, &key)
        },
        Prepared {
            merchant_id: original.merchant_id + 1,
            ..attempt(&payout, account, &key)
        },
        Prepared {
            payment_id: original.payment_id + 1,
            ..attempt(&payout, account, &key)
        },
        Prepared {
            account_id: 0,
            ..attempt(&payout, account, &key)
        },
        Prepared {
            currency: "USD",
            ..attempt(&payout, account, &key)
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
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE / 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_callers_share_one_reservation_until_a_stop() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let peer = money.postgres.database().await;
    let (winner, late) = overlap(
        &money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        grant(&peer, seen, &payout, &original, &verifier, &headers),
        grant(db, seen, &payout, &original, &verifier, &headers),
    )
    .await;
    assert_eq!(winner.unwrap(), Grant::GrantedNow);
    assert_eq!(
        late.unwrap(),
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    stop_every_payout(&money).await;
    for observed in [seen, control(&money).await] {
        assert_eq!(
            grant(&peer, observed, &payout, &original, &verifier, &headers)
                .await
                .unwrap(),
            Grant::Refused
        );
    }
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
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    fail_reservation_commit(&money).await;
    let err = grant(db, seen, &payout, &original, &verifier, &headers)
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
        grant(&peer, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reservation_without_a_destination_is_never_turned_into_a_grant() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    assert_eq!(
        super::reserve(db, seen, &payout, &key).await.unwrap(),
        super::Reservation::Recorded
    );
    let (verifier, headers) = identity().await;
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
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

#[tokio::test(flavor = "multi_thread")]
async fn a_proven_cancellation_releases_only_outstanding_usage_once() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_cancellation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);

    let transfer = mock_transfer(&bank, &original, PROCESSING_ACCOUNT_SUFFIX).await;
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::NoAnswer);
    assert_eq!(mock.cancel(&key).await, Some(BankLookup::Cancelled));
    let number = booked_number(&bank, &key).await;
    assert!(
        !release_cancelled(db, &payout, &original, number, &verifier, &HeaderMap::new())
            .await
            .unwrap()
    );
    let mut stale = payout.clone();
    stale.control_revision = payout.control_revision.map(|revision| revision + 1);
    let mut wrong = payout.clone();
    wrong.entry_key = new_member();
    for changed in [stale, wrong] {
        assert!(
            !release_cancelled(db, &changed, &original, number, &verifier, &headers)
                .await
                .unwrap()
        );
    }
    let next = bound(&money, posted(&money, &payout.merchant_id).await).await;
    let next_key = new_member();
    let next_request = attempt(&next, account, &next_key);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_cancellation() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'cancellation commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_cancellation AFTER INSERT ON payout_cancellation
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_cancellation()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let failed = release_cancelled(db, &payout, &original, number, &verifier, &headers)
        .await
        .unwrap_err();
    assert_eq!(
        failed.as_database_error().unwrap().message(),
        "cancellation commit failed"
    );
    sqlx::query("DROP TRIGGER fail_cancellation ON payout_cancellation")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_cancellation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let peer = money.postgres.database().await;
    let (first, duplicate) = overlap(
        &money,
        (
            "LOCK TABLE payout_cancellation IN SHARE MODE",
            "INSERT INTO payout_cancellation",
        ),
        BUDGET_LOCK,
        release_cancelled(db, &payout, &original, number, &verifier, &headers),
        release_cancelled(&peer, &payout, &original, number, &verifier, &headers),
    )
    .await;
    assert!(first.unwrap());
    assert!(!duplicate.unwrap());
    let restarted = money.postgres.database().await;
    assert!(
        !release_cancelled(&restarted, &payout, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    assert_eq!(
        grant(&restarted, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    assert_eq!(
        grant(db, seen, &next, &next_request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        grant(db, seen, &next, &next_request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    assert!(
        !release_cancelled(db, &next, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_cancellation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(recorded_usage(&money).await, (2, 2 * PRICE));
    assert!(matches!(mock.send(&transfer).await, BankAnswer::Refused(_)));
    assert_eq!(mock.inquire(&key).await, Some(BankLookup::Cancelled));
}

async fn booked_number(bank: &Database, key: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT transaction_number FROM pretend_bank_received_transfer WHERE request_id = $1",
    )
    .bind(key)
    .fetch_one(bank.pool())
    .await
    .unwrap()
}

async fn mock_transfer(bank: &Database, request: &Prepared<'_>, suffix: &str) -> BankTransfer {
    let account = sqlx::query_scalar(
        "SELECT bank_account_number FROM registered_bank_account WHERE registered_bank_account_id = $1"
    ).bind(request.account_id).fetch_one(bank.pool()).await.unwrap();
    BankTransfer {
        request_id: request.attempt_key.to_owned(),
        from_bank_name: Some("Bank".into()),
        from_bank_account_number: Some(format!("{}{suffix}", new_member())),
        to_bank_name: Some("KB bank".into()),
        to_bank_account_number: Some(account),
        amount: request.amount,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn movement_proof_releases_only_outstanding_usage_once() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_movement")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let transfer = mock_transfer(&bank, &original, "").await;
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let number = booked_number(&bank, &key).await;
    let confirmation = format!("confirmed:{}", payout.entry_key);
    assert!(
        confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !confirm_movement(db, &payout, &original, number, &verifier, &HeaderMap::new())
            .await
            .unwrap()
    );
    let next = bound(&money, posted(&money, &payout.merchant_id).await).await;
    assert!(
        !confirm_movement(db, &next, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    let legacy_body = serde_json::json!({"paymentId": payout.payment_id}).to_string();
    let legacy = || money.post_json("/ledger/payouts/confirm", &legacy_body);
    assert_eq!(legacy().await.0, super::StatusCode::CONFLICT);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_movement() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'movement commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_movement AFTER INSERT ON payout_movement
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_movement()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let failed = confirm_movement(db, &payout, &original, number, &verifier, &headers)
        .await
        .unwrap_err();
    assert_eq!(
        failed.as_database_error().unwrap().message(),
        "movement commit failed"
    );
    sqlx::query("DROP TRIGGER fail_movement ON payout_movement")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1",
                &payout.entry_key
            )
            .await,
        0
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_movement")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(
        confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
            .await
            .unwrap()
            .is_none()
    );

    let peer = money.postgres.database().await;
    let (first, duplicate) = overlap(
        &money,
        (
            "LOCK TABLE payout_movement IN SHARE MODE",
            "INSERT INTO payout_movement",
        ),
        BUDGET_LOCK,
        confirm_movement(db, &payout, &original, number, &verifier, &headers),
        confirm_movement(&peer, &payout, &original, number, &verifier, &headers),
    )
    .await;
    assert!(first.unwrap());
    assert!(!duplicate.unwrap());
    let restarted = money.postgres.database().await;
    assert!(
        !confirm_movement(&restarted, &payout, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    {
        let mut reader = restarted.pool().acquire().await.unwrap();
        let linked = confirmed_movement(&mut reader, &confirmation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(linked.payment_id, original.payment_id);
        assert_eq!(linked.merchant_id, original.merchant_id);
        assert_eq!(linked.account_id, original.account_id);
        assert_eq!(linked.attempt_key, original.attempt_key);
        assert_eq!(linked.amount, original.amount);
        assert_eq!(linked.currency, original.currency);
        assert_eq!(linked.transaction_number, number);
        for wrong in [
            payout.entry_key.clone(),
            format!("confirmed:{}", next.entry_key),
        ] {
            assert!(
                confirmed_movement(&mut reader, &wrong)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
    assert_eq!(legacy().await.0, super::StatusCode::CONFLICT);
    assert_eq!(
        grant(&restarted, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    let lines: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT account_type, account_owner, amount FROM ledger_line
         WHERE entry_key = 'confirmed:' || $1 ORDER BY account_type",
    )
    .bind(&payout.entry_key)
    .fetch_all(restarted.pool())
    .await
    .unwrap();
    assert_eq!(
        lines,
        vec![
            ("BANK".into(), String::new(), -original.amount),
            (
                "BANK_TRANSFER_CLEARING".into(),
                payout.entry_key.clone(),
                original.amount
            )
        ]
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_movement")
        .fetch_one(restarted.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
    let next_key = new_member();
    let next_request = attempt(&next, account, &next_key);
    assert_eq!(
        grant(db, seen, &next, &next_request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        grant(db, seen, &next, &next_request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let next_transfer = mock_transfer(&bank, &next_request, "").await;
    assert_eq!(mock.send(&next_transfer).await, BankAnswer::Accepted);
    let next_number = booked_number(&bank, &next_key).await;
    sqlx::query(
        "INSERT INTO payout_cancellation(payment_id,transaction_number,outcome)
                 VALUES ($1,$2,'CANCELLED')",
    )
    .bind(next_request.payment_id)
    .bind(9999_i64)
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert!(
        !confirm_movement(db, &next, &next_request, next_number, &verifier, &headers)
            .await
            .unwrap()
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1",
                &next.entry_key
            )
            .await,
        0
    );
}

async fn return_receipt(mock: &PretendBank, original: &BankTransfer, amount: i64) -> String {
    let receipt = BankTransfer {
        request_id: new_member(),
        from_bank_name: original.to_bank_name.clone(),
        from_bank_account_number: original.to_bank_account_number.clone(),
        to_bank_name: original.from_bank_name.clone(),
        to_bank_account_number: original.from_bank_account_number.clone(),
        amount,
    };
    assert_eq!(mock.send(&receipt).await, BankAnswer::Accepted);
    receipt.request_id
}

async fn link_return(bank: &Database, original: &str, receipt: &str) {
    let result = sqlx::query(
        "INSERT INTO pretend_bank_return(original_number,return_number)
        SELECT a.transaction_number,b.transaction_number FROM pretend_bank_received_transfer a
        CROSS JOIN pretend_bank_received_transfer b WHERE a.request_id=$1 AND b.request_id=$2",
    )
    .bind(original)
    .bind(receipt)
    .execute(bank.pool())
    .await
    .unwrap();
    assert_eq!(result.rows_affected(), 1);
}

async fn confirmation_record(db: &Database, payout: &PayoutObligation) -> String {
    sqlx::query_scalar("SELECT row_to_json(c)::text FROM ledger_command c WHERE scope='PAYOUT_CONFIRMATION' AND business_id=$1")
        .bind(&payout.payment_id).fetch_one(db.pool()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn payout_return_reverses_only_the_confirmed_net_once() {
    let money = enforcing().await;
    let bank = money.postgres.banking_database().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let account = register(&bank, &payout.merchant_id).await;
    let key = new_member();
    let original = attempt(&payout, account, &key);
    let seen = control(&money).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    let transfer = mock_transfer(&bank, &original, "").await;
    let company = transfer.from_bank_account_number.as_deref().unwrap();
    let mock = PretendBank::new(bank.clone(), crate::support::business_zone());
    assert_eq!(mock.send(&transfer).await, BankAnswer::Accepted);
    let number = booked_number(&bank, &key).await;
    let receipt = return_receipt(&mock, &transfer, original.amount).await;
    link_return(&bank, &key, &receipt).await;
    let returned_number = booked_number(&bank, &receipt).await;
    assert!(
        !record_return(
            db,
            &payout,
            &original,
            number,
            returned_number,
            &verifier,
            &headers
        )
        .await
        .unwrap()
    );
    assert!(
        confirm_movement(db, &payout, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM payout_return")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let command = confirmation_record(db, &payout).await;
    let confirmation = format!("confirmed:{}", payout.entry_key);
    let linked = confirmed_movement(&mut db.pool().acquire().await.unwrap(), &confirmation)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(linked.amount, payout.owed - payout.offset);
    assert_eq!(linked.transaction_number, number);
    assert!(
        !record_return(
            db,
            &payout,
            &original,
            number,
            returned_number,
            &verifier,
            &HeaderMap::new()
        )
        .await
        .unwrap()
    );
    let returned = format!("returned:{}", payout.entry_key);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_return() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'return commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_return AFTER INSERT ON payout_return
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_return()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    let failure = record_return(
        db,
        &payout,
        &original,
        number,
        returned_number,
        &verifier,
        &headers,
    )
    .await
    .unwrap_err();
    assert_eq!(
        failure.as_database_error().unwrap().message(),
        "return commit failed"
    );
    sqlx::query("DROP TRIGGER fail_return ON payout_return")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key=$1",
                &returned
            )
            .await,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_return")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        0
    );
    let peer = money.postgres.database().await;
    let (first, duplicate) = overlap(
        &money,
        (
            "LOCK TABLE payout_return IN SHARE MODE",
            "INSERT INTO payout_return",
        ),
        BUDGET_LOCK,
        record_return(
            db,
            &payout,
            &original,
            number,
            returned_number,
            &verifier,
            &headers,
        ),
        record_return(
            &peer,
            &payout,
            &original,
            number,
            returned_number,
            &verifier,
            &headers,
        ),
    )
    .await;
    assert!(first.unwrap());
    assert!(!duplicate.unwrap());
    let restarted = money.postgres.database().await;
    assert!(
        !record_return(
            &restarted,
            &payout,
            &original,
            number,
            returned_number,
            &verifier,
            &headers
        )
        .await
        .unwrap()
    );
    assert!(
        !confirm_movement(&restarted, &payout, &original, number, &verifier, &headers)
            .await
            .unwrap()
    );
    assert_eq!(command, confirmation_record(&restarted, &payout).await);
    assert!(
        confirmed_movement(
            &mut restarted.pool().acquire().await.unwrap(),
            &confirmation
        )
        .await
        .unwrap()
        .is_none()
    );
    let rows: Vec<(String,String,i64)>=sqlx::query_as(
        "SELECT account_type,account_owner,amount FROM ledger_line WHERE entry_key=$1 ORDER BY account_type")
        .bind(&returned).fetch_all(restarted.pool()).await.unwrap();
    assert_eq!(
        rows,
        vec![
            ("BANK".into(), String::new(), original.amount),
            (
                "BANK_TRANSFER_CLEARING".into(),
                payout.entry_key.clone(),
                -original.amount
            )
        ]
    );
    assert_eq!(
        money
            .count(
                "SELECT count(*) FROM ledger_entry WHERE entry_key='confirmed:' || $1",
                &payout.entry_key
            )
            .await,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_return")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        1
    );
    assert_eq!(recorded_usage(&money).await, (1, original.amount));
    assert_eq!(
        grant(db, seen, &payout, &original, &verifier, &headers)
            .await
            .unwrap(),
        Grant::InquireOnly
    );
    let next = bound(&money, posted(&money, &payout.merchant_id).await).await;
    let next_key = new_member();
    let request = attempt(&next, account, &next_key);
    assert_eq!(
        grant(db, seen, &next, &request, &verifier, &headers)
            .await
            .unwrap(),
        Grant::Refused
    );
    let mut named = named_by_the_ledger(db).await;
    named.retain(|(key, ..)| key.starts_with("confirmed:") || *key == returned);
    assert_eq!(
        named,
        [
            (
                format!("confirmed:{}", payout.entry_key),
                Ok(key.clone()),
                -original.amount
            ),
            (
                returned,
                Err(Unnamed::FamilyNamesNoRequest),
                original.amount
            ),
        ]
    );
    let booked = booked_on(&bank, company).await;
    assert!(
        booked.contains(&(key.clone(), -original.amount)),
        "{booked:?}"
    );
    assert!(booked.contains(&(receipt, original.amount)), "{booked:?}");
}

#[path = "recovery_grant/dispatch.rs"]
mod dispatch;

#[path = "recovery_grant/ledger_hold.rs"]
mod ledger_hold;

#[path = "recovery_grant/receipt.rs"]
mod receipt;

#[path = "recovery_grant/cancellation.rs"]
mod cancellation;

#[path = "recovery_grant/refusal.rs"]
mod refusal;
