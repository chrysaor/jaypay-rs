use super::{
    BUDGET_LOCK, Grant, PRICE, attempt, bound, control, enforcing, grant, identity, limits,
    new_member, offset_payout, overlap, posted, prepared, recorded_usage, stop_every_payout,
};
use crate::{grant_identity::identity_for, support::serve};
use axum::http::StatusCode;
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, guard},
};
use money_service::payout_routes;
use serde_json::{Value, json};
use std::net::SocketAddr;

#[tokio::test(flavor = "multi_thread")]
async fn only_a_proven_exact_cancellation_releases_the_reservation_once() {
    let money = enforcing().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    limits(&money, &payout).await;
    let key = format!("settlement-{}", payout.payment_id);
    let original = attempt(&payout, 31, &key);
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let seen = control(&money).await;
    let request = prepared(&original);
    let reserve = || grant(db, seen, &payout, &request, &verifier, &headers);
    let direct = Guard::proven("money-service", &Metrics::default(), verifier.clone());
    let first = serve(guard(payout_routes(db.clone(), true), direct.clone())).await;
    let second = serve(guard(
        payout_routes(money.postgres.database().await, true),
        direct,
    ))
    .await;
    let disabled = serve(payout_routes(db.clone(), false)).await;
    let declared = serve(payout_routes(db.clone(), true)).await;
    let body = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": original.account_id.to_string(), "attemptKey": key, "amount": original.amount,
        "currency": "KRW", "transactionNumber": "71", "outcome": "CANCELLED",
        "controlIncarnation": seen.incarnation.to_string(), "controlRevision": seen.revision,
        "obligationRevision": payout.control_revision
    });
    let send = async |address: SocketAddr, route: &str, body: &Value| {
        let response = money
            .client()
            .post(format!("http://{address}/ledger/payouts/{route}"))
            .headers(headers.clone())
            .json(body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        assert!(response.bytes().await.unwrap().is_empty());
        status
    };
    let cancel =
        async |address: SocketAddr, body: &Value| send(address, "cancellations", body).await;
    assert_eq!(cancel(disabled, &body).await, StatusCode::NOT_FOUND);
    assert_eq!(cancel(declared, &body).await, StatusCode::FORBIDDEN);
    assert_eq!(cancel(first, &body).await, StatusCode::CONFLICT);
    assert_eq!(reserve().await.unwrap(), Grant::GrantedNow);
    let (proof, payment) = identity_for("money-service", "payment-service").await;
    let payment_peer = serve(guard(
        payout_routes(db.clone(), true),
        Guard::proven("money-service", &Metrics::default(), proof),
    ))
    .await;
    let denied = money
        .client()
        .post(format!(
            "http://{payment_peer}/ledger/payouts/cancellations"
        ))
        .headers(payment)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let count = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM payout_cancellation")
            .fetch_one(db.pool())
    };
    assert_eq!(count().await.unwrap(), 0);
    for (field, value) in [
        ("transactionNumber", json!("0")),
        ("transactionNumber", json!("071")),
        ("transactionNumber", json!(71)),
        ("outcome", json!("LANDED")),
        ("currency", json!("USD")),
        ("controlIncarnation", json!(uuid::Uuid::nil().to_string())),
        ("controlRevision", json!(0)),
        ("obligationRevision", json!(0)),
        ("obligationRevision", json!(seen.revision + 1)),
        ("attemptKey", json!("")),
        ("amount", json!(0)),
        ("paymentId", json!(original.payment_id)),
        ("accountId", json!("031")),
        ("merchantId", json!("0")),
        ("callId", json!(new_member())),
    ] {
        let mut invalid = body.clone();
        invalid[field] = value;
        assert_eq!(
            cancel(first, &invalid).await,
            StatusCode::BAD_REQUEST,
            "{field}"
        );
    }
    let changed_terms = [
        ("merchantId", json!(new_member())),
        ("paymentId", json!(new_member())),
        ("accountId", json!("32")),
        ("amount", json!(payout.owed)),
        ("attemptKey", json!(new_member())),
        ("controlRevision", json!(seen.revision + 1)),
        (
            "controlIncarnation",
            json!(uuid::Uuid::new_v4().to_string()),
        ),
    ];
    for (field, value) in &changed_terms {
        let mut changed = body.clone();
        changed[*field] = value.clone();
        assert_eq!(
            cancel(first, &changed).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    let next = bound(&money, posted(&money, &payout.merchant_id).await).await;
    let next_key = new_member();
    let next_attempt = attempt(&next, 31, &next_key);
    let next_request = prepared(&next_attempt);
    let next_seen = control(&money).await;
    let another = || grant(db, next_seen, &next, &next_request, &verifier, &headers);
    sqlx::raw_sql(
        "CREATE FUNCTION fail_cancellation() RETURNS trigger LANGUAGE plpgsql AS $body$
         BEGIN RAISE EXCEPTION 'cancellation commit failed'; END; $body$;
         CREATE CONSTRAINT TRIGGER fail_cancellation AFTER INSERT ON payout_cancellation
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_cancellation()",
    )
    .execute(money.owner.pool())
    .await
    .unwrap();
    assert_eq!(cancel(first, &body).await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(count().await.unwrap(), 0);
    sqlx::query("DROP TRIGGER fail_cancellation ON payout_cancellation")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let (one, two) = overlap(
        &money,
        (
            "LOCK TABLE payout_cancellation IN SHARE MODE",
            "INSERT INTO payout_cancellation",
        ),
        BUDGET_LOCK,
        cancel(first, &body),
        cancel(second, &body),
    )
    .await;
    assert_eq!((one, two), (StatusCode::OK, StatusCode::OK));
    assert_eq!(reserve().await.unwrap(), Grant::InquireOnly);
    for (field, value) in changed_terms
        .into_iter()
        .chain([("transactionNumber", json!("72"))])
    {
        let mut changed = body.clone();
        changed[field] = value;
        assert_eq!(
            cancel(second, &changed).await,
            StatusCode::CONFLICT,
            "{field}"
        );
    }
    assert_eq!(count().await.unwrap(), 1);
    assert_eq!(recorded_usage(&money).await, (1, original.amount));
    assert_eq!(another().await.unwrap(), Grant::Refused);
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(another().await.unwrap(), Grant::GrantedNow);
    let mut landed = json!({
        "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
        "accountId": "32", "attemptKey": key, "amount": original.amount,
        "currency": "KRW", "transactionNumber": "71", "outcome": "LANDED"
    });
    assert_eq!(
        send(second, "movements", &landed).await,
        StatusCode::CONFLICT
    );
    assert_eq!(cancel(second, &body).await, StatusCode::OK);
    landed["accountId"] = json!("31");
    assert_eq!(
        send(second, "movements", &landed).await,
        StatusCode::CONFLICT
    );
    assert_eq!(cancel(first, &body).await, StatusCode::CONFLICT);
    let changes: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_evidence_hold WHERE prior_grant),
                (SELECT count(*) FROM payout_movement),
                (SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1)",
    )
    .bind(&payout.entry_key)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(changes, (1, 0, 0));
    assert_eq!(reserve().await.unwrap(), Grant::InquireOnly);
}

#[tokio::test(flavor = "multi_thread")]
async fn unverified_cancellations_never_release_capacity_or_acknowledge_a_retry() {
    let money = enforcing().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    limits(&money, &payout).await;
    let key = new_member();
    let original = attempt(&payout, 31, &key);
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let seen = control(&money).await;
    assert_eq!(
        grant(db, seen, &payout, &prepared(&original), &verifier, &headers)
            .await
            .unwrap(),
        Grant::GrantedNow
    );
    sqlx::query(
        "INSERT INTO payout_cancellation(payment_id, transaction_number, outcome)
         VALUES ($1, 71, 'CANCELLED')",
    )
    .bind(original.payment_id)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let next = bound(&money, posted(&money, &payout.merchant_id).await).await;
    let next_key = new_member();
    let next_attempt = attempt(&next, 31, &next_key);
    assert_eq!(
        grant(
            db,
            control(&money).await,
            &next,
            &prepared(&next_attempt),
            &verifier,
            &headers
        )
        .await
        .unwrap(),
        Grant::Refused
    );
    stop_every_payout(&money).await;
    let direct = Guard::proven("money-service", &Metrics::default(), verifier);
    let address = serve(guard(payout_routes(db.clone(), true), direct)).await;
    let response = money
        .client()
        .post(format!("http://{address}/ledger/payouts/cancellations"))
        .headers(headers)
        .json(&json!({
            "paymentId": payout.payment_id, "merchantId": payout.merchant_id,
            "accountId": "31", "attemptKey": key, "amount": original.amount,
            "currency": "KRW", "transactionNumber": "71", "outcome": "CANCELLED",
            "controlIncarnation": seen.incarnation.to_string(), "controlRevision": seen.revision,
            "obligationRevision": payout.control_revision
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(recorded_usage(&money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn numbers_stay_unique_and_contradictions_restore_outstanding_usage() {
    let money = enforcing().await;
    let merchant = new_member();
    super::approve_limit(&money, None, 3).await;
    super::approve_limit(&money, Some(&merchant), 3).await;
    let db = &money.database;
    let (verifier, headers) = identity().await;
    let direct = Guard::proven("money-service", &Metrics::default(), verifier.clone());
    let address = serve(guard(payout_routes(db.clone(), true), direct)).await;
    let send = async |path: &str, body: &Value| {
        money
            .client()
            .post(format!("http://{address}/ledger/payouts/{path}"))
            .headers(headers.clone())
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    };
    let reserve = async || {
        let payout = bound(&money, posted(&money, &merchant).await).await;
        let key = format!("settlement-{}", payout.payment_id);
        let original = attempt(&payout, 31, &key);
        sqlx::query("UPDATE payout_control SET revision = revision + 1")
            .execute(money.owner.pool())
            .await
            .unwrap();
        let seen = control(&money).await;
        let outcome = grant(db, seen, &payout, &prepared(&original), &verifier, &headers)
            .await
            .unwrap();
        let terms = json!({
            "paymentId": payout.payment_id, "merchantId": merchant,
            "accountId": "31", "attemptKey": key, "amount": original.amount, "currency": "KRW"
        });
        let mut receipt = terms.clone();
        receipt["transactionNumber"] = json!("71");
        receipt["outcome"] = json!("CANCELLED");
        receipt["controlIncarnation"] = json!(seen.incarnation.to_string());
        receipt["controlRevision"] = json!(seen.revision);
        receipt["obligationRevision"] = json!(payout.control_revision);
        (outcome, terms, receipt)
    };
    let (first, mut landed, cancelled) = reserve().await;
    let (second, terms, mut other) = reserve().await;
    let (third, _, mut duplicate) = reserve().await;
    assert_eq!(
        (first, second, third),
        (Grant::GrantedNow, Grant::GrantedNow, Grant::GrantedNow)
    );
    landed["outcome"] = json!("LANDED");
    landed["transactionNumber"] = json!("71");
    assert_eq!(send("movements", &landed).await, StatusCode::OK);
    landed["outcome"] = json!("RETURNED");
    landed["returnNumber"] = json!("72");
    assert_eq!(send("returns", &landed).await, StatusCode::OK);
    for number in ["71", "72"] {
        other["transactionNumber"] = json!(number);
        assert_eq!(send("cancellations", &other).await, StatusCode::CONFLICT);
    }
    other["transactionNumber"] = json!("73");
    let mut changed = other.clone();
    changed["obligationRevision"] = other["controlRevision"].clone();
    assert_eq!(send("cancellations", &changed).await, StatusCode::CONFLICT);
    assert_eq!(send("cancellations", &other).await, StatusCode::OK);
    duplicate["transactionNumber"] = json!("73");
    assert_eq!(
        send("cancellations", &duplicate).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        send("cancellations", &cancelled).await,
        StatusCode::CONFLICT
    );
    assert_eq!(send("evidence-holds", &terms).await, StatusCode::OK);
    assert_eq!(send("cancellations", &other).await, StatusCode::CONFLICT);
    let stored: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_cancellation), (SELECT count(*) FROM payout_movement),
                (SELECT count(*) FROM payout_return), (SELECT count(*) FROM payout_evidence_hold WHERE prior_grant)",
    ).fetch_one(db.pool()).await.unwrap();
    assert_eq!(stored, (1, 1, 1, 2));
    sqlx::query("UPDATE payout_budget_limit SET round_id = 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    assert_eq!(reserve().await.0, Grant::Refused);
}
