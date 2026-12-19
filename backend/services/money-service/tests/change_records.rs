mod support;

use std::sync::Arc;

use axum::{Json, Router, extract::Query, routing::get};
use jaypay_common::{http_client::Url, metrics::Metrics};
use money_service::{
    DEADLINE_ATTEMPTS, Settings,
    adapter::{metrics::BankBalanceGauges, web},
};
use serde_json::{Value, json};
use support::{NOWHERE, Postgres, RECHARGE_TIMING, TEST_TIMEOUT, serve, url};

const STAFF: &str = "operator-kim";
const DAY: &str = "2026-01-10";

const RECORDED: &[(&str, &str)] = &[
    (
        "POST",
        "/ledger/bank-balance/differences/{differenceId}/investigate",
    ),
    (
        "POST",
        "/ledger/bank-balance/differences/{differenceId}/resolve",
    ),
];

async fn balance_the_ledger_does_not_hold(
    Query(pairs): Query<Vec<(String, String)>>,
) -> Json<Value> {
    if pairs.iter().any(|(key, _)| key == "after") {
        return Json(json!({ "state": "NOT_DUE_YET", "day": null }));
    }
    Json(json!({
        "state": "RECONCILED",
        "day": DAY,
        "outcome": null,
        "revision": 1,
        "cutOff": format!("{DAY}T15:00:00Z"),
        "closingBalance": 500,
        "statementDifferences": 0,
        "bookedAfterTheCutOff": 0,
        "beforeTheFirstStatement": 0,
        "movedRemittances": 0,
        "movedPayouts": 0,
        "movedOther": 500,
    }))
}

async fn staff_rows(
    database: &jaypay_common::database::Database,
) -> Vec<(String, String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT action, staff, reason, reference FROM bank_balance_difference_change \
         WHERE changed_by = 'STAFF' ORDER BY change_id",
    )
    .fetch_all(database.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn every_route_that_moves_a_bank_balance_difference_writes_a_row_that_names_the_staff_member()
{
    let postgres = Postgres::start().await;
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    let banking = url(serve(Router::new().route(
        "/banking/statement-reconciliation/balance",
        get(balance_the_ledger_does_not_hold),
    ))
    .await);
    let settings = Settings {
        membership: Url::parse(NOWHERE).unwrap(),
        banking,
        request_timeout: TEST_TIMEOUT,
        recharge: RECHARGE_TIMING,
        deadline_attempts: DEADLINE_ATTEMPTS,
        tiers: support::owner_tiers(),
        approval_waits_at_most: support::APPROVAL_WAITS_AT_MOST,
        holds_open: true,
        top_ups_open: true,
        starts_top_ups: true,
        compares_bank_balances: true,
        failpoints: Arc::default(),
    };
    let metrics = Metrics::default();
    let balances = Arc::new(
        money_service::bank_balances(
            database.clone(),
            &settings,
            BankBalanceGauges::new(&metrics),
            metrics.clone(),
            money_service::BALANCE_TIMING,
        )
        .unwrap(),
    );
    let service = format!(
        "http://{}",
        serve(web::bank_balance_routes(balances.clone())).await
    );
    balances.compare_due_days().await.unwrap();
    let difference: i64 = sqlx::query_scalar(
        "SELECT difference_id FROM bank_balance_difference WHERE state = 'OPEN'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    let client = reqwest::Client::new();

    for (method, path) in RECORDED {
        let path = path.replace("{differenceId}", &difference.to_string());
        let before = staff_rows(&database).await.len();
        let response = match *method {
            "POST" => client
                .post(format!("{service}{path}"))
                .header("x-jaypay-staff", STAFF)
                .json(&json!({
                    "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
                    "reason": "The bank confirmed its balance",
                    "reference": "BANK-ADVICE-1",
                }))
                .send()
                .await
                .unwrap(),
            other => panic!("{other} {path} has no request in this test"),
        };
        let status = response.status();
        let body = response.text().await.unwrap();

        assert_eq!(status, reqwest::StatusCode::OK, "{method} {path}: {body}");
        let rows = staff_rows(&database).await;
        assert_eq!(rows.len(), before + 1, "{method} {path} wrote no row");
        let (_, staff, reason, _) = rows.last().unwrap();
        assert_eq!(staff, STAFF);
        assert_eq!(reason, "The bank confirmed its balance");
    }
    assert_eq!(
        staff_rows(&database)
            .await
            .into_iter()
            .map(|(action, _, _, reference)| (action, reference))
            .collect::<Vec<_>>(),
        [
            ("INVESTIGATE".to_owned(), Some("BANK-ADVICE-1".to_owned())),
            ("RESOLVE".to_owned(), Some("BANK-ADVICE-1".to_owned())),
        ]
    );
}
