mod support;

use reqwest::StatusCode;
use support::EventFlow;

async fn get(flows: &EventFlow, path: &str) -> (StatusCode, serde_json::Value) {
    let response = flows
        .client()
        .get(format!("{}{path}", flows.management))
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_default())
}

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let flows = EventFlow::start().await;

    for path in [
        "/actuator/health",
        "/actuator/health/liveness",
        "/actuator/health/readiness",
    ] {
        let (status, body) = get(&flows, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    flows.postgres.container.stop().await.unwrap();

    let (status, body) = get(&flows, "/actuator/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
    for path in ["/actuator/health/liveness", "/actuator/health/readiness"] {
        let (status, body) = get(&flows, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
}

#[tokio::test]
async fn the_management_port_answers_the_pool_and_the_request_timings_under_the_names_the_dashboards_read()
 {
    let flows = EventFlow::start().await;
    flows.get("/flows?status=FAILED").await;
    flows.get("/flows/PAYMENT/p-1").await;

    let text = flows
        .client()
        .get(format!("{}/actuator/prometheus", flows.management))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    for name in [
        "hikaricp_connections_active ",
        "hikaricp_connections_idle ",
        "hikaricp_connections_pending 0",
        "hikaricp_connections_max 3",
    ] {
        assert!(
            text.lines().any(|line| line.starts_with(name)),
            "{name}: {text}"
        );
    }
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="/flows",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="/flows/{flowType}/{flowId}",status="404",outcome="CLIENT_ERROR"} 1"#), "{text}");
}
