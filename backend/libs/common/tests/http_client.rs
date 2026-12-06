use std::time::Duration;

use axum::{Json, Router, http::HeaderMap, routing::get};
use jaypay_common::{
    http_client::{HttpClient, Url},
    metrics::Metrics,
    staff::SERVICE_HEADER,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn caller(headers: HeaderMap) -> Json<Value> {
    Json(json!({
        "service": headers.get(SERVICE_HEADER).and_then(|name| name.to_str().ok()),
    }))
}

#[tokio::test]
async fn every_request_names_the_service_that_sends_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/caller", get(caller)))
            .await
            .unwrap();
    });
    let client = HttpClient::new(
        "payment-service",
        Metrics::default(),
        Duration::from_secs(2),
    )
    .unwrap();
    let base = Url::parse(&format!("http://{address}")).unwrap();

    let reply = client.get::<Value>(&base, "/caller", &[]).await.unwrap();

    assert_eq!(SERVICE_HEADER, "x-jaypay-service");
    assert_eq!(reply.body, Some(json!({"service": "payment-service"})));
}
