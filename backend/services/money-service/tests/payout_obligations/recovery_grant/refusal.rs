use super::{
    Grant, Money, PRICE, PayoutObligation, attempt, bound, control, enforcing, grant, identity,
    limits, new_member, offset_payout, posted, prepared, recorded_usage, stop_every_payout,
};
use crate::{
    grant_identity::identity_for,
    support::{Postgres, serve},
};
use axum::http::{HeaderMap, StatusCode};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, Verifier, guard},
};
use money_service::{adapter::payout_control::Control, payout_routes};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::net::SocketAddr;

const ACCOUNT: i64 = 31;
const THE_MIGRATION: &str =
    include_str!("../../../migrations/0087_payout_cancellation_outcome.sql");
const THE_MIGRATION_BEFORE: i64 = 86;
const A_CANCELLATION_OF_BEFORE: &str = "\
SET session_replication_role = replica; \
INSERT INTO payout_cancellation (payment_id, transaction_number, verified_control_revision) \
VALUES (7, 71, 3)";

struct Reserved {
    money: Money,
    payout: PayoutObligation,
    key: String,
    seen: Control,
    verifier: Verifier,
    bank: HeaderMap,
    payment: HeaderMap,
    writer: SocketAddr,
    reader: SocketAddr,
}

impl Reserved {
    async fn of(money: Money, payout: PayoutObligation) -> Self {
        limits(&money, &payout).await;
        let key = format!("settlement-{}", payout.payment_id);
        let seen = control(&money).await;
        let (verifier, bank) = identity().await;
        let routes = payout_routes(money.database.clone(), true);
        let metrics = Metrics::default();
        let writer = serve(guard(
            routes.clone(),
            Guard::proven("money-service", &metrics, verifier.clone()),
        ))
        .await;
        let (proof, payment) = identity_for("money-service", "payment-service").await;
        let reader = serve(guard(
            routes,
            Guard::proven("money-service", &metrics, proof),
        ))
        .await;
        let reserved = Self {
            money,
            payout,
            key,
            seen,
            verifier,
            bank,
            payment,
            writer,
            reader,
        };
        assert_eq!(reserved.asks_again().await, Grant::GrantedNow);
        reserved
    }

    async fn asks_again(&self) -> Grant {
        let original = attempt(&self.payout, ACCOUNT, &self.key);
        grant(
            &self.money.database,
            self.seen,
            &self.payout,
            &prepared(&original),
            &self.verifier,
            &self.bank,
        )
        .await
        .unwrap()
    }

    fn amount(&self) -> i64 {
        attempt(&self.payout, ACCOUNT, &self.key).amount
    }

    fn terms(&self) -> Value {
        json!({
            "paymentId": self.payout.payment_id, "merchantId": self.payout.merchant_id,
            "accountId": ACCOUNT.to_string(), "attemptKey": self.key, "amount": self.amount(),
            "currency": "KRW"
        })
    }

    fn closing(&self, outcome: &str, number: &str) -> Value {
        let mut body = self.terms();
        body["transactionNumber"] = json!(number);
        body["outcome"] = json!(outcome);
        body["controlIncarnation"] = json!(self.seen.incarnation.to_string());
        body["controlRevision"] = json!(self.seen.revision);
        body["obligationRevision"] = json!(self.payout.control_revision);
        body
    }

    async fn tells(&self, route: &str, body: &Value) -> StatusCode {
        self.money
            .client()
            .post(format!("http://{}/ledger/payouts/{route}", self.writer))
            .headers(self.bank.clone())
            .json(body)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn outcome(&self) -> (StatusCode, Value) {
        self.money
            .send_once(
                self.money
                    .client()
                    .post(format!("http://{}/ledger/payouts/outcome", self.reader))
                    .headers(self.payment.clone())
                    .json(&json!({"paymentId": self.payout.payment_id})),
            )
            .await
    }

    async fn closed_as(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT outcome FROM payout_cancellation")
            .fetch_all(self.money.database.pool())
            .await
            .unwrap()
    }

    async fn the_next_payout_of_the_merchant_in_a_new_round(&self) -> Grant {
        sqlx::query("UPDATE payout_budget_limit SET round_id = round_id + 1")
            .execute(self.money.owner.pool())
            .await
            .unwrap();
        let next = bound(
            &self.money,
            posted(&self.money, &self.payout.merchant_id).await,
        )
        .await;
        let key = new_member();
        let request = attempt(&next, ACCOUNT, &key);
        grant(
            &self.money.database,
            control(&self.money).await,
            &next,
            &prepared(&request),
            &self.verifier,
            &self.bank,
        )
        .await
        .unwrap()
    }
}

async fn reserved() -> Reserved {
    let money = enforcing().await;
    let payout = bound(&money, offset_payout(&money, PRICE / 2).await).await;
    Reserved::of(money, payout).await
}

async fn closes_once_and_tells_how(outcome: &str, the_other: &str) {
    let payout = reserved().await;
    assert_eq!(payout.outcome().await.0, StatusCode::CONFLICT);
    let body = payout.closing(outcome, "71");

    assert_eq!(payout.tells("cancellations", &body).await, StatusCode::OK);
    assert_eq!(payout.tells("cancellations", &body).await, StatusCode::OK);

    assert_eq!(payout.closed_as().await, [outcome]);
    for changed in [
        payout.closing(outcome, "72"),
        payout.closing(the_other, "71"),
    ] {
        assert_eq!(
            payout.tells("cancellations", &changed).await,
            StatusCode::CONFLICT,
            "{changed}"
        );
    }
    assert_eq!(payout.closed_as().await, [outcome]);
    assert_eq!(recorded_usage(&payout.money).await, (1, payout.amount()));
    assert_eq!(payout.asks_again().await, Grant::InquireOnly);
    let mut told = payout.terms();
    told["transactionNumber"] = json!("71");
    told["outcome"] = json!(outcome);
    told["controlIncarnation"] = json!(payout.seen.incarnation.to_string());
    told["obligationRevision"] = json!(payout.payout.control_revision);
    assert_eq!(payout.outcome().await, (StatusCode::OK, told));
    assert_eq!(
        payout
            .the_next_payout_of_the_merchant_in_a_new_round()
            .await,
        Grant::GrantedNow
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_closes_the_reservation_once_and_the_outcome_says_refused() {
    closes_once_and_tells_how("REFUSED", "CANCELLED").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancellation_closes_the_reservation_once_and_the_outcome_says_cancelled() {
    closes_once_and_tells_how("CANCELLED", "REFUSED").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_after_the_refusal_counts_the_payout_as_unresolved_again_and_the_outcome_is_gone() {
    let payout = reserved().await;
    let body = payout.closing("REFUSED", "71");
    assert_eq!(payout.tells("cancellations", &body).await, StatusCode::OK);
    assert_eq!(payout.outcome().await.0, StatusCode::OK);

    assert_eq!(
        payout.tells("evidence-holds", &payout.terms()).await,
        StatusCode::OK
    );

    assert_eq!(payout.outcome().await, (StatusCode::CONFLICT, Value::Null));
    assert_eq!(
        payout.tells("cancellations", &body).await,
        StatusCode::CONFLICT
    );
    assert_eq!(payout.asks_again().await, Grant::InquireOnly);
    assert_eq!(
        payout
            .the_next_payout_of_the_merchant_in_a_new_round()
            .await,
        Grant::Refused
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_is_taken_during_a_stop_and_only_with_the_revision_of_the_reservation() {
    let money = enforcing().await;
    let payout = bound(&money, posted(&money, &new_member()).await).await;
    sqlx::query("UPDATE payout_control SET revision = revision + 2")
        .execute(money.owner.pool())
        .await
        .unwrap();
    let payout = Reserved::of(money, payout).await;
    assert!(Some(payout.seen.revision) > payout.payout.control_revision);
    stop_every_payout(&payout.money).await;
    let body = payout.closing("REFUSED", "71");
    let mut of_the_attempt_before = body.clone();
    of_the_attempt_before["controlRevision"] = json!(payout.payout.control_revision);

    assert_eq!(
        payout.tells("cancellations", &of_the_attempt_before).await,
        StatusCode::CONFLICT
    );
    assert_eq!(payout.closed_as().await, [""; 0]);
    assert_eq!(payout.tells("cancellations", &body).await, StatusCode::OK);

    assert_eq!(payout.closed_as().await, ["REFUSED"]);
    assert_eq!(payout.outcome().await.1["outcome"], "REFUSED");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_a_payout_that_landed_is_refused_and_holds_it() {
    let payout = reserved().await;
    let mut landed = payout.terms();
    landed["transactionNumber"] = json!("71");
    landed["outcome"] = json!("LANDED");
    assert_eq!(payout.tells("movements", &landed).await, StatusCode::OK);
    assert_eq!(payout.outcome().await.1["outcome"], "CONFIRMED");

    for number in ["71", "72"] {
        assert_eq!(
            payout
                .tells("cancellations", &payout.closing("REFUSED", number))
                .await,
            StatusCode::CONFLICT
        );
    }

    let kept: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM payout_cancellation),
                (SELECT count(*) FROM payout_evidence_hold WHERE prior_grant),
                (SELECT count(*) FROM payout_movement),
                (SELECT count(*) FROM ledger_entry WHERE entry_key = 'confirmed:' || $1)",
    )
    .bind(&payout.payout.entry_key)
    .fetch_one(payout.money.database.pool())
    .await
    .unwrap();
    assert_eq!(kept, (0, 1, 1, 1));
    assert_eq!(payout.outcome().await.0, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_told_of_the_same_refusal_at_once_close_it_once() {
    let payout = reserved().await;
    let peer = serve(guard(
        payout_routes(payout.money.postgres.database().await, true),
        Guard::proven(
            "money-service",
            &Metrics::default(),
            payout.verifier.clone(),
        ),
    ))
    .await;
    let body = payout.closing("REFUSED", "71");
    let from_the_peer = async {
        payout
            .money
            .client()
            .post(format!("http://{peer}/ledger/payouts/cancellations"))
            .headers(payout.bank.clone())
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    };

    let both = tokio::join!(payout.tells("cancellations", &body), from_the_peer);

    assert_eq!(both, (StatusCode::OK, StatusCode::OK));
    assert_eq!(payout.closed_as().await, ["REFUSED"]);
    assert_eq!(recorded_usage(&payout.money).await, (1, payout.amount()));
}

#[tokio::test]
async fn the_migration_names_every_closing_of_before_a_cancellation_and_takes_no_closing_without_a_name()
 {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    postgres
        .migrations()
        .run_to(THE_MIGRATION_BEFORE, &mut connection)
        .await
        .unwrap();
    sqlx::raw_sql(A_CANCELLATION_OF_BEFORE)
        .execute(&mut connection)
        .await
        .unwrap();

    let mut work = connection.begin().await.unwrap();
    sqlx::raw_sql(THE_MIGRATION)
        .execute(&mut *work)
        .await
        .unwrap();
    work.commit().await.unwrap();

    let named: Vec<String> = sqlx::query_scalar("SELECT outcome FROM payout_cancellation")
        .fetch_all(&mut connection)
        .await
        .unwrap();
    assert_eq!(named, ["CANCELLED"]);
    for (unnamed, constraint) in [
        ("(8, 72)", "outcome"),
        ("(8, 72, 'LANDED')", "payout_cancellation_outcome_check"),
    ] {
        let columns = if unnamed.contains('\'') {
            "(payment_id, transaction_number, outcome)"
        } else {
            "(payment_id, transaction_number)"
        };
        let refused = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO payout_cancellation {columns} VALUES {unnamed}"
        )))
        .execute(&mut connection)
        .await
        .unwrap_err()
        .to_string();
        assert!(refused.contains(constraint), "{refused}");
    }
}
