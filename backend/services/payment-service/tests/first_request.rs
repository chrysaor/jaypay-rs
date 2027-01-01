mod support;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, flow::FlowEvents, metrics::Metrics};
use payment_service::{Neighbours, Policy, adapter::persistence::migrations};
use reqwest::StatusCode;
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
    let neighbours = Neighbours {
        membership: knows_nobody.clone(),
        banking: knows_nobody.clone(),
        money: knows_nobody,
    };
    let policy = Policy::in_zone(support::batches::tokyo());
    let flow = FlowEvents::start(&kafka_that_never_answers().await, &Metrics::default());
    let store = payment_service::store(
        database,
        &metrics,
        policy.zone.clone(),
        payment_service::PayoutsRunIn::Service,
    );
    let settlement = payment_service::settlement(
        store.clone(),
        neighbours.of_the_payouts(),
        flow.clone(),
        metrics.clone(),
        &policy,
    )
    .unwrap();
    let payments = payment_service::payments(
        store,
        neighbours,
        flow,
        metrics,
        policy,
        support::test_encryption(),
    )
    .unwrap();
    let (router, _) = support::staffed_router(
        Arc::new(payments),
        Arc::new(settlement),
        pool,
        url(serve(axum::Router::new()).await),
        &Metrics::default(),
    );
    let service = serve(router).await;

    let started = Instant::now();
    let response = reqwest::Client::new()
        .post(format!("http://{service}/payment/request"))
        .header("content-type", "application/json")
        .body(r#"{"requestId":"first-request","requestMembershipId":"41","franchiseId":"42","requestPrice":1000}"#)
        .send()
        .await
        .unwrap();
    let took = started.elapsed();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.text().await.unwrap().contains("INVALID_PAYER"));
    assert!(took < WELL_UNDER_EVERY_KAFKA_TIMEOUT, "{took:?}");
}
