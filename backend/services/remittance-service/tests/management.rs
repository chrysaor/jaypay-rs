mod support;

use reqwest::StatusCode;
use support::{Remittance, request_id, to_member};

#[tokio::test]
async fn the_health_reports_the_database_and_liveness_and_readiness_do_not() {
    let remittance = Remittance::start().await;
    let health = |path: &'static str| {
        let request = remittance
            .client()
            .get(format!("{}{path}", remittance.management));
        async { remittance.send(request).await }
    };

    for path in [
        "/health",
        "/health/live",
        "/health/ready",
    ] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }

    remittance.postgres.container.stop().await.unwrap();

    let (status, body) = health("/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "DOWN");
    for path in ["/health/live", "/health/ready"] {
        let (status, body) = health(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body["status"], "UP", "{path}");
    }
}

#[tokio::test]
async fn the_management_port_answers_the_pool_and_the_request_timings_under_the_names_the_dashboards_read()
 {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);
    remittance
        .remit(&to_member(&request_id(), &sender, &receiver, "1000"))
        .await;

    let text = remittance
        .client()
        .get(format!("{}/metrics", remittance.management))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    for name in [
        "db_pool_connections_active ",
        "db_pool_connections_idle ",
        "db_pool_connections_pending 0",
        "db_pool_connections_max 3",
    ] {
        assert!(
            text.lines().any(|line| line.starts_with(name)),
            "{name}: {text}"
        );
    }
    assert!(text.contains(r#"http_server_requests_seconds_count{method="POST",uri="/remittance/request",status="200",outcome="SUCCESS"} 1"#), "{text}");
    assert!(text.contains(r#"http_client_requests_seconds_count{method="POST",uri="/money/decrease",status="200",outcome="SUCCESS"} 1"#), "{text}");
}
