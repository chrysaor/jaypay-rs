mod support;

use reqwest::StatusCode;
use serde_json::json;
use support::{Aggregation, Services, assert_default_error};

async fn aggregation() -> Aggregation {
    let services = Services::default();
    services.member("Seocho", "7", 3000);
    let url = services.start().await;
    Aggregation::start(url.clone(), url).await
}

#[tokio::test]
async fn the_management_port_answers_health_liveness_and_readiness() {
    let aggregation = aggregation().await;

    for path in [
        "/actuator/health",
        "/actuator/health/liveness",
        "/actuator/health/readiness",
    ] {
        let (status, body) = aggregation
            .send(
                aggregation
                    .client()
                    .get(format!("{}{path}", aggregation.management)),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
}

#[tokio::test]
async fn the_management_port_answers_the_request_timings_under_the_names_the_dashboards_read() {
    let aggregation = aggregation().await;
    aggregation.sum(json!({"address": "Seocho"})).await;
    aggregation
        .client()
        .get(format!("{}/nowhere", aggregation.service))
        .send()
        .await
        .unwrap();

    let response = aggregation
        .client()
        .get(format!("{}/actuator/prometheus", aggregation.management))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let text = response.text().await.unwrap();
    assert!(text.contains(r#"http_server_requests_seconds_count{method="POST",uri="/money/aggregation/get-money-sum-by-address",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="NOT_FOUND",status="404",outcome="CLIENT_ERROR"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="GET",uri="/memberships/address/{addressName}",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="POST",uri="/money/member-money",status="200",outcome="SUCCESS"} 1"#), "{text}");
}

#[tokio::test]
async fn the_management_port_answers_nothing_else() {
    let aggregation = aggregation().await;

    for path in [
        "/actuator",
        "/actuator/env",
        "/actuator/beans",
        "/actuator/info",
        "/v3/api-docs",
        "/swagger-ui/index.html",
        "/unmapped",
    ] {
        let (status, body) = aggregation
            .send(
                aggregation
                    .client()
                    .get(format!("{}{path}", aggregation.management)),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_default_error(&body, 404, "Not Found", path);
    }
}

#[tokio::test]
async fn the_service_port_answers_no_management_endpoint() {
    let aggregation = aggregation().await;

    for path in [
        "/actuator",
        "/actuator/health",
        "/actuator/prometheus",
        "/actuator/env",
        "/v3/api-docs",
        "/v3/api-docs/swagger-config",
        "/swagger-ui/index.html",
        "/unmapped",
    ] {
        let (status, body) = aggregation
            .send(
                aggregation
                    .client()
                    .get(format!("{}{path}", aggregation.service)),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_default_error(&body, 404, "Not Found", path);
    }
}
