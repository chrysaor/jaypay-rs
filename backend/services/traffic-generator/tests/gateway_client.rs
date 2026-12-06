use axum::{Json, Router, http::HeaderMap, routing::get};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use traffic_generator::{NAME, adapter::gateway::client};

async fn caller(headers: HeaderMap) -> Json<Value> {
    Json(json!({
        "service": headers.get("x-jaypay-service").and_then(|name| name.to_str().ok()),
    }))
}

#[tokio::test]
async fn every_request_names_the_traffic_generator_as_its_caller() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/caller", get(caller)))
            .await
            .unwrap();
    });

    let reply: Value = client()
        .unwrap()
        .get(format!("http://{address}/caller"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(NAME, "traffic-generator");
    assert_eq!(reply, json!({"service": "traffic-generator"}));
}
