mod support;

use std::time::{Duration, Instant};

use jaypay_common::{database::Database, flow::FlowEvents, metrics::Metrics};
use remittance_service::{AMOUNT_MAX, Neighbours, SWEEP, adapter::persistence::migrations};
use reqwest::StatusCode;
use std::sync::Arc;
use support::{Postgres, serve, url};

const WELL_UNDER_EVERY_KAFKA_TIMEOUT: Duration = Duration::from_secs(3);

async fn kafka_that_never_answers() -> String {
    let listener = support::listener().await;
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((connection, _)) = listener.accept().await {
            held.push(connection);
        }
    });
    address.to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_a_first_request_that_sends_a_flow_step_without_waiting_for_kafka() {
    let postgres = Postgres::start().await;
    let metrics = Metrics::default();
    let database = Database::connect(&postgres.url, None, &metrics)
        .await
        .unwrap();
    database.migrate(migrations()).await.unwrap();
    let knows_nobody = url(serve(axum::Router::new()).await);
    let pool = database.pool().clone();
    let remittances = Arc::new(
        remittance_service::remittances(
            database,
            Neighbours {
                membership: knows_nobody.clone(),
                banking: knows_nobody.clone(),
                money: knows_nobody,
            },
            FlowEvents::start(&kafka_that_never_answers().await, &Metrics::default()),
            metrics,
            SWEEP,
        )
        .unwrap(),
    );
    let approvals = remittance_service::approvals(
        remittances.clone(),
        pool.clone(),
        &Metrics::default(),
        Duration::from_secs(60),
    );
    let gate = remittance_service::staff_gate(
        approvals.clone(),
        support::owner_tiers(),
        url(serve(axum::Router::new()).await),
        &Metrics::default(),
    )
    .unwrap();
    let service = serve(remittance_service::router(
        remittances,
        AMOUNT_MAX,
        approvals,
        gate,
        false,
        pool.clone(),
        remittance_service::ledger_pass(
            pool,
            url(serve(axum::Router::new()).await),
            &Metrics::default(),
        )
        .unwrap(),
    ))
    .await;

    let started = Instant::now();
    let response = reqwest::Client::new()
        .post(format!("http://{service}/remittance/request"))
        .header("content-type", "application/json")
        .body(r#"{"requestId":"first-request","fromMembershipId":"41","toMembershipId":"42","remittanceType":0,"amount":1000}"#)
        .send()
        .await
        .unwrap();
    let took = started.elapsed();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.text().await.unwrap().contains("INVALID_SENDER"));
    assert!(took < WELL_UNDER_EVERY_KAFKA_TIMEOUT, "{took:?}");
}
