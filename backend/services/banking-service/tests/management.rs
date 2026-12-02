mod support;

use reqwest::StatusCode;
use support::{Banking, new_request_id};

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let service = Banking::start().await;
    let health = |path: &'static str| {
        let request = service
            .client()
            .get(format!("{}{path}", service.management));
        async { service.send(request).await }
    };

    for path in [
        "/actuator/health",
        "/actuator/health/liveness",
        "/actuator/health/readiness",
    ] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    service.postgres.container.stop().await.unwrap();

    let (status, body) = health("/actuator/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
}

#[tokio::test]
async fn the_management_port_answers_the_request_timings_the_dashboards_read() {
    let service = Banking::start().await;
    service.transfer(&new_request_id(), "1", "1000").await;
    service.get("/banking/account/7").await;

    let text = service
        .client()
        .get(format!("{}/actuator/prometheus", service.management))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(
        text.lines()
            .any(|line| line.starts_with("hikaricp_connections_max 3")),
        "{text}"
    );
    assert!(text.contains(r#"http_server_requests_seconds_count{method="POST",uri="/banking/firmbanking/request",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_server_requests_seconds_count{method="GET",uri="/banking/account/{membershipId}",status="404",outcome="CLIENT_ERROR"} 1"#), "{text}");
}
