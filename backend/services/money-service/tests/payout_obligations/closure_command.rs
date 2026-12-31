use super::{
    Money, enforcing, first_grant::overlap, generated, grant_identity::identity_for, lift_the_stop,
    new_member, stop_every_payout, support,
};
use axum::http::HeaderMap;
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, guard},
};
use money_service::adapter::payout_reservation::{
    ClosedUnderTheStop, Closing, close_single_grants_under_the_stop,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

const CLOSURE: &str = "/ledger/payouts/single-grant-closure";
const RUN: &str = "0198f6a0-0000-7000-8000-000000000001";
const ROWS: &str = "SELECT staff || ' ' || reason_code || ' ' || coalesce(reference, '-') \
                    FROM single_payout_grant_closure";
const CLOSURE_ROW: (&str, &str) = (
    "LOCK TABLE single_payout_grant_closure IN SHARE MODE",
    "INSERT INTO single_payout_grant_closure ",
);
const LIFT_OF_THE_BLOCK: (&str, &str) = (
    "LOCK TABLE payout_block IN SHARE MODE",
    "UPDATE payout_block SET closed_at",
);
const CONTROL_ALONE: &str = "pg_advisory_xact_lock(hashtext('payout_control'))";
const CONTROL_SHARED: &str = "pg_advisory_xact_lock_shared(hashtext('payout_control'))";

struct Caller {
    address: String,
    headers: HeaderMap,
}

impl Caller {
    async fn of(money: &Money, service: &str) -> Self {
        let (verifier, headers) = identity_for("money-service", service).await;
        let direct = Guard::proven("money-service", &Metrics::default(), verifier);
        let routes = money_service::payout_routes(money.database.clone(), false);
        let address = support::serve(guard(routes, direct)).await;
        Self {
            address: format!("http://{address}"),
            headers,
        }
    }

    async fn closes(&self, money: &Money, body: &Value) -> (StatusCode, Value) {
        money
            .send_once(
                money
                    .client()
                    .post(format!("{}{CLOSURE}", self.address))
                    .headers(self.headers.clone())
                    .json(body),
            )
            .await
    }

    async fn reads(&self, money: &Money) -> (StatusCode, Value) {
        money
            .send_once(
                money
                    .client()
                    .get(format!("{}{CLOSURE}", self.address))
                    .headers(self.headers.clone()),
            )
            .await
    }
}

fn by(staff: &str, reference: &str) -> Value {
    json!({
        "runId": RUN, "staff": staff, "reasonCode": "SYSTEM_FAULT",
        "reason": "The payouts leave in batches from now on", "reference": reference,
    })
}

fn cutover() -> Closing<'static> {
    Closing {
        staff: "operator-kim",
        reason_code: "SYSTEM_FAULT",
        reason: "The payouts leave in batches from now on",
        reference: Some("cutover-1073"),
        service: "payment-service",
    }
}

async fn rows(money: &Money) -> Vec<String> {
    sqlx::query_scalar(ROWS)
        .fetch_all(money.database.pool())
        .await
        .unwrap()
}

async fn stop_one_merchant(money: &Money) {
    let (status, answer) = money
        .send_once(
            money
                .client()
                .post(format!("{}/ledger/payout-blocks", money.service))
                .header("content-type", "application/json")
                .header("x-jaypay-service", "payment-service")
                .body(
                    json!({
                        "commandKey": generated(12), "merchantId": new_member(), "staff": "kim",
                        "reasonCode": "OTHER", "reason": "One merchant is looked at.",
                    })
                    .to_string(),
                ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_closed_while_the_staff_did_not_stop_every_payout() {
    let money = enforcing().await;
    let payment = Caller::of(&money, "payment-service").await;

    let (status, answer) = payment
        .closes(&money, &by("operator-kim", "cutover-1073"))
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({"decision": "REFUSED", "reason": "PAYOUTS_NOT_STOPPED"})
    );
    stop_one_merchant(&money).await;
    let (_, answer) = payment
        .closes(&money, &by("operator-kim", "cutover-1073"))
        .await;
    assert_eq!(answer["reason"], "PAYOUTS_NOT_STOPPED", "{answer}");
    assert_eq!(rows(&money).await, Vec::<String>::new());
    let (status, read) = payment.reads(&money).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read,
        json!({"closed": false, "payoutsStoppedByTheStaff": false})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_closure_under_the_stop_is_kept_and_told_to_everyone_who_asks_later() {
    let money = enforcing().await;
    let payment = Caller::of(&money, "payment-service").await;
    let stopped = stop_every_payout(&money).await;

    let (status, first) = payment
        .closes(&money, &by("operator-kim", "cutover-1073"))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["decision"], "CLOSED", "{first}");
    assert_eq!(first["staff"], "operator-kim");
    assert_eq!(first["reasonCode"], "SYSTEM_FAULT");
    assert_eq!(first["reference"], "cutover-1073");
    assert_eq!(first["service"], "payment-service");
    assert!(first["closedAt"].is_string(), "{first}");

    let (_, again) = payment
        .closes(&money, &by("operator-kim", "cutover-1073"))
        .await;
    let (_, other) = payment.closes(&money, &by("operator-lee", "another")).await;
    lift_the_stop(&money, &stopped).await;
    let (status, after_the_lift) = payment.closes(&money, &by("operator-lee", "another")).await;

    assert_eq!(again, first);
    assert_eq!(other, first);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_the_lift, first);
    assert_eq!(
        rows(&money).await,
        ["operator-kim SYSTEM_FAULT cutover-1073"]
    );
    let (_, read) = payment.reads(&money).await;
    assert_eq!(read["closed"], true, "{read}");
    assert_eq!(read["closedAt"], first["closedAt"]);
    assert_eq!(read["staff"], "operator-kim");
    assert_eq!(read["refused"], 0);
    assert_eq!(read["lastRefusedAt"], Value::Null);
    assert_eq!(read["payoutsStoppedByTheStaff"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_payment_service_with_a_proven_identity_closes_the_single_grant_or_reads_the_closure()
{
    let money = enforcing().await;
    let payment = Caller::of(&money, "payment-service").await;
    let banking = Caller::of(&money, "banking-service").await;
    stop_every_payout(&money).await;

    let (closing, _) = banking
        .closes(&money, &by("operator-kim", "cutover-1073"))
        .await;
    let (reading, _) = banking.reads(&money).await;
    let named_only = support::serve(guard(
        money_service::payout_routes(money.database.clone(), false),
        Guard::declared("money-service", &Metrics::default()),
    ))
    .await;
    let declared = money
        .client()
        .post(format!("http://{named_only}{CLOSURE}"))
        .header("x-jaypay-service", "payment-service")
        .json(&by("operator-kim", "cutover-1073"))
        .send()
        .await
        .unwrap()
        .status();

    assert_eq!(closing, StatusCode::FORBIDDEN);
    assert_eq!(reading, StatusCode::FORBIDDEN);
    assert_eq!(declared, StatusCode::FORBIDDEN);
    for unreadable in [
        json!({"runId": "not-a-run", "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
        json!({"runId": RUN, "staff": " ", "reasonCode": "SYSTEM_FAULT", "reason": "r"}),
        json!({"runId": RUN, "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": ""}),
        json!({"runId": RUN, "staff": "kim", "reasonCode": "SYSTEM_FAULT", "reason": "r", "more": 1}),
    ] {
        let (status, _) = payment.closes(&money, &unreadable).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unreadable}");
    }
    assert_eq!(rows(&money).await, Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lift_of_the_stop_waits_for_a_closure_under_way_which_is_kept() {
    let money = enforcing().await;
    let stopped = stop_every_payout(&money).await;
    let peer = money.postgres.database().await;

    let (closed, ()) = overlap(
        &money,
        CLOSURE_ROW,
        CONTROL_ALONE,
        close_single_grants_under_the_stop(&peer, &cutover()),
        lift_the_stop(&money, &stopped),
    )
    .await;

    assert!(
        matches!(closed.unwrap(), ClosedUnderTheStop::Closed(kept) if kept.staff == "operator-kim")
    );
    assert_eq!(
        rows(&money).await,
        ["operator-kim SYSTEM_FAULT cutover-1073"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closure_that_waits_for_a_lift_of_the_stop_under_way_closes_nothing() {
    let money = enforcing().await;
    let stopped = stop_every_payout(&money).await;
    let peer = money.postgres.database().await;

    let ((), closed) = overlap(
        &money,
        LIFT_OF_THE_BLOCK,
        CONTROL_SHARED,
        lift_the_stop(&money, &stopped),
        close_single_grants_under_the_stop(&peer, &cutover()),
    )
    .await;

    assert_eq!(closed.unwrap(), ClosedUnderTheStop::PayoutsNotStopped);
    assert_eq!(rows(&money).await, Vec::<String>::new());
}
